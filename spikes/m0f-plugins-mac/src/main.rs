//! Spike M0f (Mac half, #885): host an Audio Unit from Rust.
//! Scan, load, offline render (no output device), state save/restore, Cocoa editor.
//! Usage: m0f-plugins-mac [tone3000|delay|reverb] [--no-editor]
//! Throwaway code: every unsafe call is a straight AudioToolbox/AppKit FFI call.

use std::{
    ffi::c_void,
    ptr::{self, NonNull},
    time::Instant,
};

use objc2::{MainThreadMarker, MainThreadOnly, msg_send, rc::Retained, runtime::AnyObject};
use objc2_app_kit::*;
use objc2_audio_toolbox::*;
use objc2_core_audio_kit::AUGenericView;
use objc2_core_audio_types::*;
use objc2_core_foundation::*;
type OSStatus = i32;
use objc2_foundation::*;

#[cfg(debug_assertions)] // assert_no_alloc only exists in debug builds
#[global_allocator]
static ALLOC: assert_no_alloc::AllocDisabler = assert_no_alloc::AllocDisabler;

const SR: f64 = 48_000.0;
const N: usize = 128;

fn fourcc(x: u32) -> String {
    x.to_be_bytes().iter().map(|&b| b as char).collect()
}

fn ok(st: OSStatus, what: &str) {
    assert!(st == 0, "{what} failed: OSStatus {st} ('{}')", fourcc(st as u32));
}

unsafe fn set<T>(au: AudioUnit, id: u32, scope: u32, v: &T) -> OSStatus {
    unsafe { AudioUnitSetProperty(au, id, scope, 0, (v as *const T).cast(), size_of::<T>() as u32) }
}

unsafe fn get<T: Copy>(au: AudioUnit, id: u32, scope: u32) -> Result<T, OSStatus> {
    let mut v = std::mem::MaybeUninit::<T>::zeroed();
    let mut sz = size_of::<T>() as u32;
    let st = unsafe {
        AudioUnitGetProperty(au, id, scope, 0, NonNull::new_unchecked(v.as_mut_ptr().cast()), NonNull::from(&mut sz))
    };
    if st == 0 { Ok(unsafe { v.assume_init() }) } else { Err(st) }
}

// ---------- 1. scan ----------

struct Found {
    comp: AudioComponent,
    desc: AudioComponentDescription,
    name: String,
}

fn scan() -> Vec<Found> {
    let mut any = AudioComponentDescription {
        componentType: 0,
        componentSubType: 0,
        componentManufacturer: 0,
        componentFlags: 0,
        componentFlagsMask: 0,
    };
    let mut out = Vec::new();
    let mut c: AudioComponent = ptr::null_mut();
    loop {
        c = unsafe { AudioComponentFindNext(c, NonNull::from(&mut any)) };
        if c.is_null() {
            break;
        }
        let mut desc = any;
        unsafe { AudioComponentGetDescription(c, NonNull::from(&mut desc)) };
        let mut name: *const CFString = ptr::null();
        let name = if unsafe { AudioComponentCopyName(c, NonNull::from(&mut name)) } == 0 && !name.is_null() {
            unsafe { CFRetained::from_raw(NonNull::new_unchecked(name as *mut CFString)) }.to_string()
        } else {
            "?".into()
        };
        out.push(Found { comp: c, desc, name });
    }
    out
}

// ---------- 3. offline render ----------

/// Input source the AU pulls from: a 220 Hz sine at -12 dBFS, continuous across blocks.
struct Src {
    phase: f32,
    buf: [f32; N],
}

unsafe extern "C-unwind" fn input_cb(
    refcon: NonNull<c_void>,
    _flags: NonNull<AudioUnitRenderActionFlags>,
    _ts: NonNull<AudioTimeStamp>,
    _bus: u32,
    frames: u32,
    io: *mut AudioBufferList,
) -> OSStatus {
    let src = unsafe { refcon.cast::<Src>().as_mut() };
    for s in &mut src.buf[..frames as usize] {
        *s = 0.25 * (src.phase * std::f32::consts::TAU).sin();
        src.phase = (src.phase + 220.0 / SR as f32).fract();
    }
    let io = unsafe { &mut *io };
    let bufs = unsafe { std::slice::from_raw_parts_mut(io.mBuffers.as_mut_ptr(), io.mNumberBuffers as usize) };
    for b in bufs {
        if b.mData.is_null() {
            b.mData = src.buf.as_mut_ptr().cast(); // AU asked us to supply the memory
        } else {
            unsafe { ptr::copy_nonoverlapping(src.buf.as_ptr(), b.mData.cast(), frames as usize) };
        }
        b.mDataByteSize = frames * 4;
    }
    0
}

#[repr(C)]
struct Abl2 {
    n: u32,
    bufs: [AudioBuffer; 2],
}

struct Plug {
    au: AudioUnit,
    src: Box<Src>,
    out: Box<[[f32; N]; 2]>,
    abl: Box<Abl2>,
    ts: AudioTimeStamp,
}

impl Plug {
    fn open(comp: AudioComponent) -> Plug {
        let mut au: AudioUnit = ptr::null_mut();
        ok(unsafe { AudioComponentInstanceNew(comp, NonNull::from(&mut au)) }, "AudioComponentInstanceNew");
        let mut p = Plug {
            au,
            src: Box::new(Src { phase: 0.0, buf: [0.0; N] }),
            out: Box::new([[0.0; N]; 2]),
            abl: Box::new(Abl2 { n: 2, bufs: [AudioBuffer { mNumberChannels: 1, mDataByteSize: 0, mData: ptr::null_mut() }; 2] }),
            ts: unsafe { std::mem::zeroed() },
        };
        p.ts.mFlags = AudioTimeStampFlags::SampleTimeValid;
        let asbd = AudioStreamBasicDescription {
            mSampleRate: SR,
            mFormatID: kAudioFormatLinearPCM,
            mFormatFlags: kAudioFormatFlagsNativeFloatPacked | kAudioFormatFlagIsNonInterleaved,
            mBytesPerPacket: 4,
            mFramesPerPacket: 1,
            mBytesPerFrame: 4,
            mChannelsPerFrame: 2,
            mBitsPerChannel: 32,
            mReserved: 0,
        };
        unsafe {
            ok(set(au, kAudioUnitProperty_StreamFormat, kAudioUnitScope_Input, &asbd), "input format");
            ok(set(au, kAudioUnitProperty_StreamFormat, kAudioUnitScope_Output, &asbd), "output format");
            ok(set(au, kAudioUnitProperty_MaximumFramesPerSlice, kAudioUnitScope_Global, &(N as u32)), "max frames");
            let cb = AURenderCallbackStruct {
                inputProc: Some(input_cb),
                inputProcRefCon: (&mut *p.src as *mut Src).cast(),
            };
            ok(set(au, kAudioUnitProperty_SetRenderCallback, kAudioUnitScope_Input, &cb), "render callback");
            ok(AudioUnitInitialize(au), "AudioUnitInitialize");
        }
        p
    }

    /// One 128-frame block. Allocation-free (checked by assert_no_alloc in debug builds).
    fn render(&mut self) {
        for (i, b) in self.abl.bufs.iter_mut().enumerate() {
            *b = AudioBuffer { mNumberChannels: 1, mDataByteSize: (N * 4) as u32, mData: self.out[i].as_mut_ptr().cast() };
        }
        let mut flags = AudioUnitRenderActionFlags(0);
        let st = unsafe {
            AudioUnitRender(self.au, &mut flags, NonNull::from(&mut self.ts), 0, N as u32, NonNull::from(&mut *self.abl).cast())
        };
        assert!(st == 0, "AudioUnitRender failed: {st}");
        for i in 0..2 {
            let p = self.abl.bufs[i].mData as *const f32;
            if p != self.out[i].as_ptr() {
                unsafe { ptr::copy_nonoverlapping(p, self.out[i].as_mut_ptr(), N) }; // AU rendered in place elsewhere
            }
        }
        self.ts.mSampleTime += N as f64;
    }

    /// Reset DSP state and the input phase, then render `blocks` blocks of the left channel.
    fn take(&mut self, blocks: usize) -> Vec<f32> {
        unsafe { AudioUnitReset(self.au, kAudioUnitScope_Global, 0) };
        self.src.phase = 0.0;
        self.ts.mSampleTime = 0.0;
        let mut v = Vec::with_capacity(blocks * N);
        for _ in 0..blocks {
            self.render();
            v.extend_from_slice(&self.out[0]);
        }
        v
    }

    fn params(&self) -> Vec<u32> {
        let (mut sz, mut w) = (0u32, 0u8);
        if unsafe { AudioUnitGetPropertyInfo(self.au, kAudioUnitProperty_ParameterList, kAudioUnitScope_Global, 0, &mut sz, &mut w) } != 0 || sz == 0 {
            return vec![];
        }
        let mut ids = vec![0u32; sz as usize / 4];
        unsafe {
            AudioUnitGetProperty(self.au, kAudioUnitProperty_ParameterList, kAudioUnitScope_Global, 0, NonNull::new_unchecked(ids.as_mut_ptr().cast()), NonNull::from(&mut sz))
        };
        ids
    }

    fn param(&self, id: u32) -> f32 {
        let mut v = 0.0f32;
        ok(unsafe { AudioUnitGetParameter(self.au, id, kAudioUnitScope_Global, 0, NonNull::from(&mut v)) }, "get param");
        v
    }

    fn param_info(&self, id: u32) -> Option<AudioUnitParameterInfo> {
        let mut sz = size_of::<AudioUnitParameterInfo>() as u32;
        let mut i = std::mem::MaybeUninit::<AudioUnitParameterInfo>::zeroed();
        let st = unsafe {
            AudioUnitGetProperty(self.au, kAudioUnitProperty_ParameterInfo, kAudioUnitScope_Global, id, NonNull::new_unchecked(i.as_mut_ptr().cast()), NonNull::from(&mut sz))
        };
        (st == 0).then(|| unsafe { i.assume_init() })
    }

    // ---------- 4. state ----------

    /// kAudioUnitProperty_ClassInfo as binary-plist bytes: what a host would write to disk.
    fn save_state(&self) -> Vec<u8> {
        let pl: *const CFPropertyList = unsafe { get(self.au, kAudioUnitProperty_ClassInfo, kAudioUnitScope_Global) }.expect("get ClassInfo");
        let pl = unsafe { CFRetained::from_raw(NonNull::new_unchecked(pl as *mut CFPropertyList)) };
        let data = unsafe { CFPropertyListCreateData(None, Some(&pl), CFPropertyListFormat::BinaryFormat_v1_0, 0, ptr::null_mut()) }.expect("serialise state");
        data.to_vec()
    }

    fn load_state(&self, bytes: &[u8]) {
        let data = CFData::from_bytes(bytes);
        let pl = unsafe { CFPropertyListCreateWithData(None, Some(&data), 0, ptr::null_mut(), ptr::null_mut()) }.expect("parse state");
        let raw: *const CFPropertyList = &*pl;
        ok(unsafe { set(self.au, kAudioUnitProperty_ClassInfo, kAudioUnitScope_Global, &raw) }, "set ClassInfo");
    }
}

impl Drop for Plug {
    fn drop(&mut self) {
        unsafe {
            AudioUnitUninitialize(self.au);
            AudioComponentInstanceDispose(self.au);
        }
    }
}

fn rms(v: &[f32]) -> f64 {
    (v.iter().map(|&x| (x as f64).powi(2)).sum::<f64>() / v.len() as f64).sqrt()
}

fn max_abs_diff(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| (x - y).abs()).fold(0.0, f32::max)
}

// ---------- 5. editor ----------

fn open_editor(p: &Plug, mtm: MainThreadMarker, png: &str) {
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    unsafe { app.finishLaunching() };

    let t0 = Instant::now();
    let view: Retained<NSView> = match unsafe { get::<AudioUnitCocoaViewInfo>(p.au, kAudioUnitProperty_CocoaUI, kAudioUnitScope_Global) } {
        Ok(info) => {
            // Both fields come back +1 retained: take ownership so they are released.
            let url = unsafe { CFRetained::from_raw(info.mCocoaAUViewBundleLocation) };
            let cls = unsafe { CFRetained::from_raw(info.mCocoaAUViewClass[0]) };
            let url: &NSURL = unsafe { &*(&*url as *const CFURL).cast() };
            let bundle = NSBundle::bundleWithURL(url).expect("view bundle");
            let class = bundle.classNamed(&NSString::from_str(&cls.to_string())).expect("view factory class");
            println!("editor: custom Cocoa view, factory {} in {}", cls, url.path().unwrap());
            let factory: Retained<AnyObject> = unsafe { msg_send![class, new] };
            // shortcut: AUCocoaUIBase in objc2-audio-toolbox 0.3.2 lacks uiViewForAudioUnit:withSize:, so raw msg_send.
            let v: Option<Retained<NSView>> = unsafe { msg_send![&factory, uiViewForAudioUnit: p.au, withSize: NSSize::new(800.0, 600.0)] };
            v.expect("uiViewForAudioUnit returned nil")
        }
        Err(st) => {
            println!("editor: no custom view (OSStatus {st}), using CoreAudioKit AUGenericView");
            let v = unsafe { AUGenericView::initWithAudioUnit(AUGenericView::alloc(mtm), p.au) };
            Retained::into_super(v)
        }
    };
    let frame = view.frame();
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            frame,
            NSWindowStyleMask::Titled | NSWindowStyleMask::Closable,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    unsafe { window.setReleasedWhenClosed(false) };
    window.setTitle(&NSString::from_str("M0f AU editor (spike)"));
    window.setContentView(Some(&view));
    window.center();
    window.makeKeyAndOrderFront(None);
    println!("editor: window {}x{} open in {:.0} ms", frame.size.width, frame.size.height, t0.elapsed().as_secs_f64() * 1e3);

    // Pump events for 3 s so the plug-in draws.
    let until = Instant::now() + std::time::Duration::from_secs(3);
    while Instant::now() < until {
        let date = NSDate::dateWithTimeIntervalSinceNow(0.05);
        if let Some(ev) = unsafe { app.nextEventMatchingMask_untilDate_inMode_dequeue(NSEventMask::Any, Some(&date), NSDefaultRunLoopMode, true) } {
            app.sendEvent(&ev);
        }
    }

    // Evidence: what the view drew, captured off-screen (no Screen Recording permission needed).
    let b = view.bounds();
    if let Some(rep) = view.bitmapImageRepForCachingDisplayInRect(b) {
        view.cacheDisplayInRect_toBitmapImageRep(b, &rep);
        if let Some(data) = unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new()) } {
            data.writeToFile_atomically(&NSString::from_str(png), true);
            println!("editor: snapshot written to {png}");
        }
    }

    window.close();
    view.removeFromSuperview();
    drop(view);
    drop(window);
    // Let AppKit finish tearing down before the AU is disposed.
    let date = NSDate::dateWithTimeIntervalSinceNow(0.2);
    NSRunLoop::currentRunLoop().runUntilDate(&date);
    println!("editor: window closed, view released, visible windows left = {}", app.windows().iter().filter(|w| w.isVisible()).count());
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let which = args.get(1).map(String::as_str).unwrap_or("tone3000");
    let editor = !args.iter().any(|a| a == "--no-editor");
    let mtm = MainThreadMarker::new().expect("main thread");

    // 1. Scan.
    let t0 = Instant::now();
    let all = scan();
    let scan_ms = t0.elapsed().as_secs_f64() * 1e3;
    let au_types = ["aufx", "aumf", "aumu", "aumi", "augn", "aufc", "auou", "aumx", "aupn", "auol"];
    let aus: Vec<&Found> = all.iter().filter(|f| au_types.contains(&fourcc(f.desc.componentType).as_str())).collect();
    let fx = aus.iter().filter(|f| matches!(fourcc(f.desc.componentType).as_str(), "aufx" | "aumf")).count();
    let v3 = aus.iter().filter(|f| f.desc.componentFlags & 4 != 0).count(); // kAudioComponentFlag_IsV3AudioUnit
    let third = aus.iter().filter(|f| f.desc.componentManufacturer != kAudioUnitManufacturer_Apple).count();
    println!("scan: {} components, {} Audio Units ({} effects/music effects, {} third-party, {} AUv3) in {:.1} ms", all.len(), aus.len(), fx, third, v3, scan_ms);
    for f in aus.iter().filter(|f| f.desc.componentManufacturer != kAudioUnitManufacturer_Apple) {
        println!("  {} {} {}  {}", fourcc(f.desc.componentType), fourcc(f.desc.componentSubType), fourcc(f.desc.componentManufacturer), f.name);
    }

    // 2. Pick the plug-in.
    let want: (u32, u32, u32) = match which {
        "tone3000" => (u32::from_be_bytes(*b"aumf"), u32::from_be_bytes(*b"T3K0"), u32::from_be_bytes(*b"TFTF")),
        "delay" => (kAudioUnitType_Effect, kAudioUnitSubType_Delay, kAudioUnitManufacturer_Apple),
        "reverb" => (kAudioUnitType_Effect, kAudioUnitSubType_MatrixReverb, kAudioUnitManufacturer_Apple),
        o => panic!("unknown plug-in {o}"),
    };
    let found = aus
        .iter()
        .find(|f| (f.desc.componentType, f.desc.componentSubType, f.desc.componentManufacturer) == want)
        .or_else(|| {
            println!("load: {which} not installed, falling back to Apple AUDelay as a stand-in");
            aus.iter().find(|f| f.desc.componentSubType == kAudioUnitSubType_Delay && f.desc.componentManufacturer == kAudioUnitManufacturer_Apple)
        })
        .expect("no plug-in to load");
    let t0 = Instant::now();
    let mut p = Plug::open(found.comp);
    let latency: f64 = unsafe { get(p.au, kAudioUnitProperty_Latency, kAudioUnitScope_Global) }.unwrap_or(-1.0);
    let tail: f64 = unsafe { get(p.au, kAudioUnitProperty_TailTime, kAudioUnitScope_Global) }.unwrap_or(-1.0);
    println!("load: '{}' ({} {} {}) instantiated + initialised in {:.1} ms; latency {} s, tail {} s; {} parameters",
        found.name, fourcc(want.0), fourcc(want.1), fourcc(want.2), t0.elapsed().as_secs_f64() * 1e3, latency, tail, p.params().len());

    // 3. Offline render: 1 s through the plug-in vs. the dry input.
    let wet = p.take(375);
    let dry: Vec<f32> = (0..wet.len()).map(|i| 0.25 * ((i as f32 * 220.0 / SR as f32).fract() * std::f32::consts::TAU).sin()).collect();
    let diff: Vec<f32> = wet.iter().zip(&dry).map(|(w, d)| w - d).collect();
    let finite = wet.iter().all(|x| x.is_finite());
    println!("render: 1 s at 48 kHz / {N} frames: dry rms {:.4}, wet rms {:.4}, rms(wet-dry) {:.4} ({:.1} dB re dry), all finite {}",
        rms(&dry), rms(&wet), rms(&diff), 20.0 * (rms(&diff) / rms(&dry)).log10(), finite);
    println!("render: output {} the input", if rms(&diff) > 1e-3 { "CHANGES" } else { "does NOT change" });

    // Cost: 10 s of audio in 128-frame blocks, host side under assert_no_alloc.
    let blocks = 3750; // 10 s
    let mut per = Vec::with_capacity(blocks);
    unsafe { AudioUnitReset(p.au, kAudioUnitScope_Global, 0) };
    let t0 = Instant::now();
    for _ in 0..blocks {
        let b = Instant::now();
        assert_no_alloc::assert_no_alloc(|| p.render());
        per.push(b.elapsed().as_secs_f64());
    }
    let total = t0.elapsed().as_secs_f64();
    per.sort_by(f64::total_cmp);
    let budget = N as f64 / SR;
    println!("cost: {:.2}% of real time (10 s audio in {:.1} ms); per block mean {:.1} us, p99 {:.1} us, max {:.1} us vs {:.0} us budget ({})",
        100.0 * total / 10.0, total * 1e3, total / blocks as f64 * 1e6, per[blocks * 99 / 100] * 1e6, per[blocks - 1] * 1e6, budget * 1e6,
        if cfg!(debug_assertions) { "debug build, assert_no_alloc active" } else { "release build" });

    // 4. State: change a parameter, save, restore into a fresh instance, compare.
    let ids = p.params();
    let pick = ids.iter().copied().find_map(|id| {
        let i = p.param_info(id)?;
        let writable = i.flags.0 & (1 << 31) != 0; // kAudioUnitParameterFlag_IsWritable
        (writable && i.maxValue > i.minValue).then_some((id, i))
    });
    let mut changed = None;
    if let Some((id, i)) = pick {
        let before = p.param(id);
        let mut v = i.minValue + 0.37 * (i.maxValue - i.minValue);
        if (v - before).abs() < 1e-6 {
            v = i.minValue + 0.73 * (i.maxValue - i.minValue);
        }
        ok(unsafe { AudioUnitSetParameter(p.au, id, kAudioUnitScope_Global, 0, v, 0) }, "set param");
        let name = if i.cfNameString.is_null() { "?".into() } else { unsafe { &*i.cfNameString }.to_string() };
        println!("state: param {id} '{name}' {before} -> {}", p.param(id));
        changed = Some(id);
    }
    let saved = p.save_state();
    let path = std::env::temp_dir().join(format!("m0f-{which}-state.plist"));
    std::fs::write(&path, &saved).unwrap();
    // Second take of each, so parameter smoothing has settled in both instances.
    p.take(100);
    let ref_out = p.take(100);
    drop(p);

    let restored = std::fs::read(&path).unwrap();
    let mut q = Plug::open(found.comp);
    let fresh = changed.map(|id| q.param(id));
    let fresh_out = q.take(100);
    q.load_state(&restored);
    let after = changed.map(|id| q.param(id));
    q.take(100);
    let q_out = q.take(100);
    let resaved = q.save_state();
    std::fs::write(path.with_extension("resaved.plist"), &resaved).unwrap();
    println!("state: saved {} bytes to {}; fresh instance param {:?} -> after restore {:?}", saved.len(), path.display(), fresh, after);
    println!("state: render max |diff| vs original: fresh instance {:.2e}, restored instance {:.2e}; re-saved state identical: {}",
        max_abs_diff(&fresh_out, &ref_out), max_abs_diff(&q_out, &ref_out), resaved == saved);

    // 5. Editor.
    if editor {
        let png = std::env::temp_dir().join(format!("m0f-{which}-editor.png"));
        open_editor(&q, mtm, png.to_str().unwrap());
    }
    drop(q);
    println!("done");
}
