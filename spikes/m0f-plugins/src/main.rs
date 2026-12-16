//! Spike M0f (issue #885): VST3 hosting from Rust on Windows through the `vst3` crate's raw bindings.
//! `m0f-plugins` scans the VST3 folders, then proves TONE3000 and the free effects found:
//! load, process in a simulated real-time callback under `assert_no_alloc`, editor in its own window
//! (a screenshot), save state and restore it into a second instance. Never opens an audio device.
//! `m0f-plugins <bundle.vst3>...` proves only those.

mod com;

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::ptr;
use std::time::{Duration, Instant};

use assert_no_alloc::{assert_no_alloc, AllocDisabler};
use com::*;
use vst3::Steinberg::Vst::*;
use vst3::Steinberg::*;
use vst3::{ComPtr, ComWrapper, Interface};

#[cfg(debug_assertions)]
#[global_allocator]
static A: AllocDisabler = AllocDisabler;

const RATE: f64 = 48_000.0;
const BLOCK: usize = 128;

type Res<T> = Result<T, String>;

fn ok(r: tresult, what: &str) -> Res<()> {
    if r == kResultOk {
        Ok(())
    } else {
        Err(format!("{what} returned {r:#x}"))
    }
}

fn cstr(b: &[i8]) -> String {
    let bytes: Vec<u8> = b
        .iter()
        .take_while(|&&c| c != 0)
        .map(|&c| c as u8)
        .collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

fn wstr(b: &[u16]) -> String {
    String::from_utf16_lossy(&b[..b.iter().position(|&c| c == 0).unwrap_or(b.len())])
}

// ---- scanning ----

/// The standard VST3 folders on Windows: per user, then system-wide (Steinberg's "Plug-in Locations").
fn vst3_dirs() -> Vec<PathBuf> {
    let mut d = Vec::new();
    if let Some(l) = std::env::var_os("LOCALAPPDATA") {
        d.push(Path::new(&l).join("Programs/Common/VST3"));
    }
    if let Some(c) = std::env::var_os("CommonProgramFiles") {
        d.push(Path::new(&c).join("VST3"));
    }
    d
}

fn find_bundles(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.extension()
            .is_some_and(|x| x.eq_ignore_ascii_case("vst3"))
        {
            out.push(p); // a bundle folder (or an old single-file .vst3): don't look inside
        } else if p.is_dir() {
            find_bundles(&p, out);
        }
    }
}

// ---- a loaded module ----

struct Module {
    factory: Option<ComPtr<IPluginFactory>>,
    lib: libloading::Library,
}

impl Module {
    fn load(bundle: &Path) -> Res<Module> {
        let dll = if bundle.is_dir() {
            let name = bundle.file_name().ok_or("bad bundle path")?;
            bundle.join("Contents/x86_64-win").join(name)
        } else {
            bundle.to_path_buf()
        };
        // SAFETY: loading runs the plug-in's DllMain; the user installed it and the app trusts it the same way
        // (a real scan runs out of process so a crash here can't take the app down).
        let lib = unsafe { libloading::Library::new(&dll) }
            .map_err(|e| format!("load {}: {e}", dll.display()))?;
        // SAFETY: `InitDll` and `GetPluginFactory` are the SDK's documented Windows exports with these signatures.
        unsafe {
            if let Ok(init) = lib.get::<unsafe extern "C" fn() -> bool>(b"InitDll") {
                if !init() {
                    return Err("InitDll failed".into());
                }
            }
            let get = lib
                .get::<unsafe extern "system" fn() -> *mut IPluginFactory>(b"GetPluginFactory")
                .map_err(|e| e.to_string())?;
            // GetPluginFactory hands over one reference, which ComPtr now owns.
            let factory = ComPtr::from_raw(get()).ok_or("GetPluginFactory returned null")?;
            Ok(Module {
                factory: Some(factory),
                lib,
            })
        }
    }

    fn factory(&self) -> Res<&ComPtr<IPluginFactory>> {
        self.factory
            .as_ref()
            .ok_or_else(|| "module unloaded".into())
    }

    /// (cid, category, name) of every class.
    fn classes(&self) -> Res<Vec<(TUID, String, String)>> {
        let f = self.factory()?;
        // SAFETY: `f` is a live factory; PClassInfo is plain data the call fills in.
        unsafe {
            (0..f.countClasses())
                .filter_map(|i| {
                    let mut info: PClassInfo = std::mem::zeroed();
                    (f.getClassInfo(i, &mut info) == kResultOk)
                        .then(|| (info.cid, cstr(&info.category), cstr(&info.name)))
                })
                .map(Ok)
                .collect()
        }
    }

    fn create<I: Interface>(&self, cid: &TUID) -> Res<ComPtr<I>> {
        let mut obj: *mut c_void = ptr::null_mut();
        // SAFETY: cid and IID are 16-byte ids; on success `obj` holds one reference to an `I`, which ComPtr owns.
        unsafe {
            ok(
                self.factory()?.createInstance(
                    cid.as_ptr(),
                    I::IID.as_ptr() as FIDString,
                    &mut obj,
                ),
                "createInstance",
            )?;
            ComPtr::from_raw(obj as *mut I).ok_or_else(|| "createInstance gave null".into())
        }
    }
}

impl Drop for Module {
    fn drop(&mut self) {
        self.factory = None; // release the factory before ExitDll
                             // SAFETY: the SDK's documented Windows export; every object from this module is released by now
                             // (plug-ins are declared after their module, so they drop first).
        unsafe {
            if let Ok(exit) = self.lib.get::<unsafe extern "C" fn() -> bool>(b"ExitDll") {
                exit();
            }
        }
    }
}

// ---- an instance ----

// Fields drop in this order after Drop::drop: the extra interface references first, the component last
// (DPF warns when a component goes while its processor or connection point is still referenced).
struct Plugin {
    points: Option<(ComPtr<IConnectionPoint>, ComPtr<IConnectionPoint>)>,
    processor: ComPtr<IAudioProcessor>,
    controller: ComPtr<IEditController>,
    component: ComPtr<IComponent>,
    separate: bool,
    handler: ComWrapper<Handler>,
    ins: i32,  // channels on the main input bus (0: none)
    outs: i32, // channels on the main output bus
    active: bool,
}

fn funknown<I: Interface, C: vst3::Class>(w: &ComWrapper<C>) -> *mut FUnknown
where
    C::Interfaces: vst3::com_scrape_types::MakeHeader<C, ComWrapper<C>>,
{
    w.as_com_ref::<I>()
        .map_or(ptr::null_mut(), |r| r.as_ptr() as *mut FUnknown)
}

fn channels(arr: SpeakerArrangement) -> i32 {
    arr.count_ones() as i32
}

impl Plugin {
    fn new(m: &Module, cid: &TUID, host: &ComWrapper<HostApp>) -> Res<Plugin> {
        let ctx = funknown::<IHostApplication, _>(host);
        let component: ComPtr<IComponent> = m.create(cid)?;
        // SAFETY: every call below is on live COM pointers from this module, on the thread that made them
        // (the SDK's "UI thread"), with pointers to locals that outlive the call.
        unsafe {
            ok(component.initialize(ctx), "component.initialize")?;
            let processor = component
                .cast::<IAudioProcessor>()
                .ok_or("no IAudioProcessor")?;
            let (controller, separate) = match component.cast::<IEditController>() {
                Some(c) => (c, false),
                None => {
                    let mut ccid: TUID = [0; 16];
                    ok(
                        component.getControllerClassId(&mut ccid),
                        "getControllerClassId",
                    )?;
                    let c: ComPtr<IEditController> = m.create(&ccid)?;
                    ok(c.initialize(ctx), "controller.initialize")?;
                    (c, true)
                }
            };
            let points = match (
                component.cast::<IConnectionPoint>(),
                controller.cast::<IConnectionPoint>(),
            ) {
                (Some(a), Some(b)) if separate => {
                    a.connect(b.as_ptr());
                    b.connect(a.as_ptr());
                    Some((a, b))
                }
                _ => None,
            };
            let handler = ComWrapper::new(Handler::default());
            controller.setComponentHandler(
                handler
                    .as_com_ref::<IComponentHandler>()
                    .map_or(ptr::null_mut(), |r| r.as_ptr()),
            );
            let mut p = Plugin {
                component,
                processor,
                controller,
                separate,
                points,
                handler,
                ins: 0,
                outs: 0,
                active: false,
            };
            let s = p.component_state()?;
            p.sync_controller(&s)?;
            Ok(p)
        }
    }

    fn sync_controller(&mut self, component_state: &[u8]) -> Res<()> {
        if !self.separate {
            return Ok(());
        }
        let s = ComWrapper::new(MemStream::from_bytes(component_state));
        // SAFETY: a live controller and a stream that lives through the call.
        let r = unsafe {
            self.controller
                .setComponentState(funknown::<IBStream, _>(&s) as *mut IBStream)
        };
        // Some JUCE builds (BYOD, CHOWTapeModel, Surge XT Effects) keep the two halves in step themselves
        // and answer kNotImplemented: not an error.
        if r == kNotImplemented {
            Ok(())
        } else {
            ok(r, "setComponentState")
        }
    }

    fn component_state(&self) -> Res<Vec<u8>> {
        let s = ComWrapper::new(MemStream::default());
        // SAFETY: as above.
        unsafe {
            ok(
                self.component
                    .getState(funknown::<IBStream, _>(&s) as *mut IBStream),
                "component.getState",
            )?
        };
        let v = s.data.borrow().clone();
        Ok(v)
    }

    fn controller_state(&self) -> Res<Vec<u8>> {
        let s = ComWrapper::new(MemStream::default());
        // SAFETY: as above. A controller with no state of its own may return kNotImplemented.
        let r = unsafe {
            self.controller
                .getState(funknown::<IBStream, _>(&s) as *mut IBStream)
        };
        if r != kResultOk && r != kNotImplemented {
            return Err(format!("controller.getState returned {r:#x}"));
        }
        let v = s.data.borrow().clone();
        Ok(v)
    }

    /// Restore a saved state: the component, then the controller from the component's state and its own.
    fn restore(&mut self, comp: &[u8], ctrl: &[u8]) -> Res<()> {
        let s = ComWrapper::new(MemStream::from_bytes(comp));
        // SAFETY: as above.
        unsafe {
            ok(
                self.component
                    .setState(funknown::<IBStream, _>(&s) as *mut IBStream),
                "component.setState",
            )?
        };
        self.sync_controller(comp)?;
        if !ctrl.is_empty() {
            let s = ComWrapper::new(MemStream::from_bytes(ctrl));
            // SAFETY: as above.
            unsafe {
                ok(
                    self.controller
                        .setState(funknown::<IBStream, _>(&s) as *mut IBStream),
                    "controller.setState",
                )?
            };
        }
        Ok(())
    }

    /// Main buses only, stereo if it takes it, then prepare and start processing (off the audio thread).
    fn activate(&mut self) -> Res<()> {
        use BusDirections_::*;
        use MediaTypes_::*;
        // SAFETY: live pointers, locals outlive the calls; done before any process() call, as the SDK orders it.
        unsafe {
            let n_in = self.component.getBusCount(kAudio, kInput);
            let n_out = self.component.getBusCount(kAudio, kOutput);
            if n_out < 1 {
                return Err("no audio output bus".into());
            }
            for (dir, n) in [(kInput, n_in), (kOutput, n_out)] {
                for i in 0..n {
                    self.component.activateBus(kAudio, dir, i, (i == 0) as u8);
                }
            }
            let mut i_arr = [SpeakerArr::kStereo];
            let mut o_arr = [SpeakerArr::kStereo];
            // A plug-in may refuse stereo (a mono amp): then it keeps its own, read back below.
            let _ = self.processor.setBusArrangements(
                i_arr.as_mut_ptr(),
                n_in.min(1),
                o_arr.as_mut_ptr(),
                1,
            );
            let mut a: SpeakerArrangement = 0;
            if n_in > 0 && self.processor.getBusArrangement(kInput, 0, &mut a) == kResultOk {
                self.ins = channels(a);
            }
            a = 0;
            ok(
                self.processor.getBusArrangement(kOutput, 0, &mut a),
                "getBusArrangement",
            )?;
            self.outs = channels(a);
            ok(
                self.processor
                    .canProcessSampleSize(SymbolicSampleSizes_::kSample32),
                "canProcessSampleSize(32)",
            )?;
            let mut setup = ProcessSetup {
                processMode: ProcessModes_::kRealtime,
                symbolicSampleSize: SymbolicSampleSizes_::kSample32,
                maxSamplesPerBlock: BLOCK as i32,
                sampleRate: RATE,
            };
            ok(
                self.processor.setupProcessing(&mut setup),
                "setupProcessing",
            )?;
            ok(self.component.setActive(1), "setActive")?;
            // Some plug-ins return kNotImplemented here and process anyway.
            let _ = self.processor.setProcessing(1);
        }
        self.active = true;
        Ok(())
    }

    fn latency(&self) -> u32 {
        // SAFETY: a live processor.
        unsafe { self.processor.getLatencySamples() }
    }

    /// A parameter to change for the state check: automatable, not bypass, not read-only, continuous (a stepped one snaps, so the read-back would differ).
    fn pick_param(&self) -> Option<(ParamID, String, f64)> {
        // SAFETY: a live controller; ParameterInfo is plain data.
        unsafe {
            (0..self.controller.getParameterCount()).find_map(|i| {
                let mut info: ParameterInfo = std::mem::zeroed();
                if self.controller.getParameterInfo(i, &mut info) != kResultOk {
                    return None;
                }
                let f = info.flags;
                let want = f & ParameterInfo_::ParameterFlags_::kCanAutomate != 0
                    && f & ParameterInfo_::ParameterFlags_::kIsBypass == 0
                    && f & ParameterInfo_::ParameterFlags_::kIsReadOnly == 0
                    && info.stepCount == 0;
                want.then(|| (info.id, wstr(&info.title), info.defaultNormalizedValue))
            })
        }
    }
}

impl Drop for Plugin {
    fn drop(&mut self) {
        // SAFETY: the SDK's teardown order on live pointers: stop, deactivate, disconnect, terminate.
        unsafe {
            if self.active {
                self.processor.setProcessing(0);
                self.component.setActive(0);
            }
            if let Some((a, b)) = &self.points {
                a.disconnect(b.as_ptr());
                b.disconnect(a.as_ptr());
            }
            self.controller.setComponentHandler(ptr::null_mut());
            if self.separate {
                self.controller.terminate();
            }
            self.component.terminate();
        }
    }
}

// ---- the simulated real-time callback ----

struct RtReport {
    blocks: u32,
    max_us: u128,
    avg_us: f64,
    in_rms: f64,
    out_rms: f64,
    finite: bool,
    process_errors: u32,
    out_params: u32,
}

/// Drives `process()` like a 128-frame, 48 kHz device callback for `secs`, on the calling thread, which plays
/// the audio thread. Everything is allocated first; each callback body runs inside `assert_no_alloc`.
fn run_realtime(
    proc_: &ComPtr<IAudioProcessor>,
    ins: i32,
    outs: i32,
    secs: f64,
    change: Option<(ParamID, f64)>,
) -> RtReport {
    let (ins, outs) = (ins.max(0) as usize, outs.max(1) as usize);
    let mut inb = vec![[0f32; BLOCK]; ins.max(1)];
    let mut outb = vec![[0f32; BLOCK]; outs];
    let mut in_ptrs: Vec<*mut f32> = inb.iter_mut().map(|b| b.as_mut_ptr()).collect();
    let mut out_ptrs: Vec<*mut f32> = outb.iter_mut().map(|b| b.as_mut_ptr()).collect();
    let mut in_bus = AudioBusBuffers {
        numChannels: ins as i32,
        silenceFlags: 0,
        __field0: AudioBusBuffers__type0 {
            channelBuffers32: in_ptrs.as_mut_ptr(),
        },
    };
    let mut out_bus = AudioBusBuffers {
        numChannels: outs as i32,
        silenceFlags: 0,
        __field0: AudioBusBuffers__type0 {
            channelBuffers32: out_ptrs.as_mut_ptr(),
        },
    };
    let changes = ComWrapper::new(Changes::new(64));
    let out_changes = ComWrapper::new(Changes::new(64));
    if let Some((id, v)) = change {
        changes.add(id, 0, v);
    }
    // SAFETY: ProcessContext is plain data; all-zero is a valid "nothing valid" context.
    let mut ctx: ProcessContext = unsafe { std::mem::zeroed() };
    ctx.sampleRate = RATE;
    ctx.tempo = 120.0;
    ctx.state = ProcessContext_::StatesAndFlags_::kTempoValid as u32
        | ProcessContext_::StatesAndFlags_::kPlaying as u32;
    let mut data = ProcessData {
        processMode: ProcessModes_::kRealtime,
        symbolicSampleSize: SymbolicSampleSizes_::kSample32,
        numSamples: BLOCK as i32,
        numInputs: (ins > 0) as i32,
        numOutputs: 1,
        inputs: if ins > 0 {
            &mut in_bus
        } else {
            ptr::null_mut()
        },
        outputs: &mut out_bus,
        inputParameterChanges: funknown::<IParameterChanges, _>(&changes) as *mut IParameterChanges,
        outputParameterChanges: funknown::<IParameterChanges, _>(&out_changes)
            as *mut IParameterChanges,
        inputEvents: ptr::null_mut(),
        outputEvents: ptr::null_mut(),
        processContext: &mut ctx,
    };

    let blocks = (secs * RATE / BLOCK as f64) as u32;
    let period = Duration::from_secs_f64(BLOCK as f64 / RATE);
    let (mut max_us, mut sum_us, mut in_sq, mut out_sq, mut finite, mut errs, mut n) =
        (0u128, 0u128, 0f64, 0f64, true, 0u32, 0u64);
    let mut out_sent = 0u32;
    let start = Instant::now();
    for b in 0..blocks {
        let t0 = Instant::now();
        // The callback: fill the input, process, read the output. No allocation, lock, I/O or logging.
        assert_no_alloc(|| {
            for i in 0..BLOCK {
                let t = (b as usize * BLOCK + i) as f64 / RATE;
                let x = (0.25 * (2.0 * std::f64::consts::PI * 110.0 * t).sin()) as f32; // a guitar's A string
                for &c in &in_ptrs[..ins] {
                    // SAFETY: each pointer is a live BLOCK-sized buffer owned by this function.
                    unsafe { *c.add(i) = x };
                }
                in_sq += (x * x) as f64;
            }
            // SAFETY: points at `ctx`, alive for the whole loop and only touched through this pointer now.
            unsafe {
                (*data.processContext).projectTimeSamples = (b as i64) * BLOCK as i64;
                (*data.processContext).continousTimeSamples = (b as i64) * BLOCK as i64;
            }
            // SAFETY: `data` points at buffers, bus structs, the context and changes that all outlive the call;
            // process() is called from one thread only, after activate().
            if unsafe { proc_.process(&mut data) } != kResultOk {
                errs += 1;
            }
            changes.clear(); // the change went in the first block only
            out_sent += out_changes.len() as u32; // the app would forward these to the controller and the UI
            out_changes.clear();
            for &c in &out_ptrs {
                for i in 0..BLOCK {
                    // SAFETY: as above.
                    let y = unsafe { *c.add(i) };
                    finite &= y.is_finite();
                    out_sq += (y * y) as f64;
                }
            }
            n += BLOCK as u64;
        });
        let us = t0.elapsed().as_micros();
        max_us = max_us.max(us);
        sum_us += us;
        // the device's clock: wait for the next period (outside the callback)
        if let Some(wait) = (start + period * (b + 1)).checked_duration_since(Instant::now()) {
            std::thread::sleep(wait);
        }
    }
    RtReport {
        blocks,
        max_us,
        avg_us: sum_us as f64 / blocks.max(1) as f64,
        in_rms: (in_sq / (n as f64).max(1.0)).sqrt(),
        out_rms: (out_sq / (n as f64 * outs as f64).max(1.0)).sqrt(),
        finite,
        process_errors: errs,
        out_params: out_sent,
    }
}

// ---- the editor in its own window ----

mod editor {
    use super::*;
    use windows_sys::Win32::Foundation::*;
    use windows_sys::Win32::Graphics::Gdi::*;
    use windows_sys::Win32::Storage::Xps::PrintWindow;
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    pub struct Shot {
        pub w: i32,
        pub h: i32,
        pub colours: usize,
        pub resizes: u32,
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    unsafe extern "system" fn wndproc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        DefWindowProcW(h, m, w, l)
    }

    fn pump(d: Duration) {
        let end = Instant::now() + d;
        // SAFETY: a standard message loop on this (the UI) thread; MSG is plain data.
        unsafe {
            let mut msg: MSG = std::mem::zeroed();
            while Instant::now() < end {
                // time-bounded too: a child window that never validates its WM_PAINT keeps the queue non-empty
                while Instant::now() < end
                    && PeekMessageW(&mut msg, ptr::null_mut(), 0, 0, PM_REMOVE) != 0
                {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    /// Opens the plug-in's editor in a top-level window of our own, keeps it up for `secs` while the caller's
    /// audio thread runs, saves the client area to `shot` (a BMP), then closes it.
    pub fn show(p: &Plugin, title: &str, secs: f64, shot: &Path) -> Res<Shot> {
        // SAFETY: Win32 and VST3 calls on the UI thread with live handles; the view is removed and released
        // before its window is destroyed, as the SDK requires.
        unsafe {
            let view = ComPtr::<IPlugView>::from_raw(p.controller.createView(ViewType::kEditor))
                .ok_or("no editor (createView gave null)")?;
            ok(
                view.isPlatformTypeSupported(kPlatformTypeHWND),
                "isPlatformTypeSupported(HWND)",
            )?;
            let mut r: ViewRect = std::mem::zeroed();
            ok(view.getSize(&mut r), "getSize")?;
            let (w, h) = (r.right - r.left, r.bottom - r.top);

            let inst = GetModuleHandleW(ptr::null());
            let class = wide("PfM0fEditor");
            let wc = WNDCLASSW {
                lpfnWndProc: Some(wndproc),
                hInstance: inst,
                lpszClassName: class.as_ptr(),
                hCursor: LoadCursorW(ptr::null_mut(), IDC_ARROW),
                ..std::mem::zeroed()
            };
            RegisterClassW(&wc); // fails harmlessly when already registered
            let mut wr = RECT {
                left: 0,
                top: 0,
                right: w,
                bottom: h,
            };
            AdjustWindowRect(&mut wr, WS_OVERLAPPEDWINDOW, 0);
            let hwnd = CreateWindowExW(
                0,
                class.as_ptr(),
                wide(title).as_ptr(),
                WS_OVERLAPPEDWINDOW,
                80,
                80,
                wr.right - wr.left,
                wr.bottom - wr.top,
                ptr::null_mut(),
                ptr::null_mut(),
                inst,
                ptr::null(),
            );
            if hwnd.is_null() {
                return Err("CreateWindowExW failed".into());
            }
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let frame = ComWrapper::new(Frame::default());
            frame.hwnd.set(hwnd as isize);
            view.setFrame(funknown::<IPlugFrame, _>(&frame) as *mut IPlugFrame);
            let attached = view.attached(hwnd, kPlatformTypeHWND);
            if attached != kResultOk {
                view.setFrame(ptr::null_mut());
                DestroyWindow(hwnd);
                return Err(format!("attached returned {attached:#x}"));
            }
            pump(Duration::from_secs_f64(secs));
            let colours = capture(hwnd, shot).unwrap_or(0);
            let mut cr: RECT = std::mem::zeroed();
            GetClientRect(hwnd, &mut cr);
            view.removed();
            view.setFrame(ptr::null_mut());
            drop(view);
            DestroyWindow(hwnd);
            pump(Duration::from_millis(100));
            Ok(Shot {
                w: cr.right,
                h: cr.bottom,
                colours,
                resizes: frame.resizes.get(),
            })
        }
    }

    /// The window's client area as a 32-bit BMP; returns how many distinct colours it holds (1 = blank).
    unsafe fn capture(hwnd: HWND, path: &Path) -> Res<usize> {
        let mut cr: RECT = std::mem::zeroed();
        GetClientRect(hwnd, &mut cr);
        let (w, h) = (cr.right, cr.bottom);
        let wdc = GetDC(hwnd);
        let mdc = CreateCompatibleDC(wdc);
        let bmp = CreateCompatibleBitmap(wdc, w, h);
        let old = SelectObject(mdc, bmp);
        // PW_CLIENTONLY | PW_RENDERFULLCONTENT: also catches GPU-drawn child windows
        PrintWindow(hwnd, mdc, 3);
        let mut bi: BITMAPINFO = std::mem::zeroed();
        bi.bmiHeader = BITMAPINFOHEADER {
            biSize: 40,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..std::mem::zeroed()
        };
        let mut px = vec![0u8; (w * h * 4) as usize];
        GetDIBits(
            mdc,
            bmp,
            0,
            h as u32,
            px.as_mut_ptr() as *mut c_void,
            &mut bi,
            DIB_RGB_COLORS,
        );
        SelectObject(mdc, old);
        DeleteObject(bmp);
        DeleteDC(mdc);
        ReleaseDC(hwnd, wdc);
        let mut f = Vec::with_capacity(54 + px.len());
        f.extend_from_slice(b"BM");
        f.extend_from_slice(&(54 + px.len() as u32).to_le_bytes());
        f.extend_from_slice(&[0; 4]);
        f.extend_from_slice(&54u32.to_le_bytes());
        f.extend_from_slice(&40u32.to_le_bytes());
        f.extend_from_slice(&w.to_le_bytes());
        f.extend_from_slice(&(-h).to_le_bytes());
        f.extend_from_slice(&1u16.to_le_bytes());
        f.extend_from_slice(&32u16.to_le_bytes());
        f.extend_from_slice(&[0; 24]);
        f.extend_from_slice(&px);
        std::fs::write(path, f).map_err(|e| e.to_string())?;
        let mut c: Vec<u32> = px
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| u32::from_le_bytes([p[0], p[1], p[2], 0]))
            .collect();
        c.sort_unstable();
        c.dedup();
        Ok(c.len())
    }
}

// ---- the proof for one bundle ----

fn prove(bundle: &Path, out_dir: &Path) -> Res<()> {
    let name = bundle
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    println!("\n=== {name} ({})", bundle.display());
    let host = ComWrapper::new(HostApp);
    let t = Instant::now();
    let module = Module::load(bundle)?;
    let classes = module.classes()?;
    let (cid, _, cname) = classes
        .iter()
        .find(|c| c.1 == "Audio Module Class")
        .ok_or("no Audio Module Class")?
        .clone();

    let mut a = Plugin::new(&module, &cid, &host)?;
    a.activate()?;
    println!(
        "load+init+activate: {:.0} ms; class \"{cname}\", separate controller: {}, connected: {}",
        t.elapsed().as_secs_f64() * 1e3,
        a.separate,
        a.points.is_some()
    );
    // SAFETY: a live controller.
    let nparams = unsafe { a.controller.getParameterCount() };
    println!(
        "buses: in {} ch, out {} ch; latency {} samples; {} parameters",
        a.ins,
        a.outs,
        a.latency(),
        nparams
    );

    let param = a.pick_param();
    let change = param.as_ref().map(|(id, title, def)| {
        let v = if *def < 0.5 { 0.83 } else { 0.17 };
        println!("state check: parameter {id} \"{title}\" {def:.3} -> {v:.3}");
        (*id, v)
    });
    if let Some((id, v)) = change {
        // the host keeps the controller in step with what it sends the processor
        // SAFETY: a live controller.
        unsafe { a.controller.setParamNormalized(id, v) };
    }

    // The audio thread runs while the UI thread shows the editor: VST3's two-thread model.
    let shot = out_dir.join(format!("{name}-editor.bmp"));
    let (rt, ed) = std::thread::scope(|s| {
        let (pr, ins, outs) = (&a.processor, a.ins, a.outs);
        let rt = s.spawn(move || run_realtime(pr, ins, outs, 4.0, change));
        std::thread::sleep(Duration::from_millis(200));
        let ed = editor::show(&a, &format!("M0f spike: {cname}"), 3.0, &shot);
        (rt.join(), ed)
    });
    let rt = rt.map_err(|_| "audio thread panicked")?;
    println!(
        "callback: {} blocks of {BLOCK} @ 48 kHz, no allocation; avg {:.0} us, max {} us (budget {} us); in RMS {:.3}, out RMS {:.3}, finite {}, process errors {}, output parameter changes {}",
        rt.blocks, rt.avg_us, rt.max_us, (BLOCK as f64 / RATE * 1e6) as u32, rt.in_rms, rt.out_rms, rt.finite, rt.process_errors, rt.out_params
    );
    match &ed {
        Ok(e) => println!("editor: {}x{} in its own window, {} colours on screen, {} resize requests; screenshot {}", e.w, e.h, e.colours, e.resizes, shot.display()),
        Err(e) => println!("editor: FAILED: {e}"),
    }
    println!(
        "editor edits seen by the handler: {}, restarts: {}",
        a.handler.edits.get(),
        a.handler.restarts.get()
    );

    // Save, then restore into a fresh instance.
    let comp = a.component_state()?;
    let ctrl = a.controller_state()?;
    let mut b = Plugin::new(&module, &cid, &host)?;
    let fresh = b.component_state()?;
    b.restore(&comp, &ctrl)?;
    b.activate()?;
    let back = b.component_state()?;
    let rt_b = run_realtime(&b.processor, b.ins, b.outs, 0.25, None);
    println!(
        "state: component {} B, controller {} B; differs from a fresh instance: {}; restored instance saves the same bytes: {}",
        comp.len(),
        ctrl.len(),
        fresh != comp,
        back == comp
    );
    if let Some((id, v)) = change {
        // SAFETY: live controllers.
        let (got_a, got_b) = unsafe {
            (
                a.controller.getParamNormalized(id),
                b.controller.getParamNormalized(id),
            )
        };
        println!(
            "parameter {id}: original {got_a:.4} (sent {v:.4}), restored {got_b:.4}; match: {}",
            (got_a - got_b).abs() < 1e-6
        );
    }
    println!(
        "restored instance processes: out RMS {:.3}, finite {}",
        rt_b.out_rms, rt_b.finite
    );
    drop(b);
    drop(a);
    let t = Instant::now();
    drop(module);
    println!(
        "released and unloaded in {:.0} ms",
        t.elapsed().as_secs_f64() * 1e3
    );
    ed.map(|_| ())
}

fn main() {
    let out_dir = std::env::temp_dir().join("m0f-plugins");
    let _ = std::fs::create_dir_all(&out_dir);
    let args: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();

    let targets = if args.is_empty() {
        // scan
        let t = Instant::now();
        let mut bundles = Vec::new();
        for d in vst3_dirs() {
            println!("scanning {}", d.display());
            find_bundles(&d, &mut bundles);
        }
        let mut effects = Vec::new();
        for b in &bundles {
            let t1 = Instant::now();
            match Module::load(b).and_then(|m| m.classes()) {
                Ok(cs) => {
                    let fx: Vec<_> = cs
                        .iter()
                        .filter(|c| c.1 == "Audio Module Class")
                        .map(|c| c.2.clone())
                        .collect();
                    println!(
                        "  {} ({:.0} ms): {}",
                        b.display(),
                        t1.elapsed().as_secs_f64() * 1e3,
                        fx.join(", ")
                    );
                    if !fx.is_empty() {
                        effects.push(b.clone());
                    }
                }
                Err(e) => println!("  {}: {e}", b.display()),
            }
        }
        println!(
            "scan: {} bundles in {:.0} ms",
            bundles.len(),
            t.elapsed().as_secs_f64() * 1e3
        );
        // TONE3000 first, then the free effects
        effects.sort_by_key(|p| !p.to_string_lossy().contains("TONE3000"));
        effects
    } else {
        args
    };

    let mut failed = 0;
    for b in &targets {
        if let Err(e) = prove(b, &out_dir) {
            println!("FAILED: {e}");
            failed += 1;
        }
    }
    println!("\n{} proved, {failed} failed", targets.len() - failed);
    std::process::exit(failed.min(1) as i32);
}
