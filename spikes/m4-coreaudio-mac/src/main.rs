//! Spike M4 (Mac): CoreAudio AUHAL from Rust via objc2-core-audio / objc2-audio-toolbox.
//! `list`                 devices with rates and latency terms
//! `loop <frames> <secs>` VB-Cable duplex: buffer size, workgroup join, callback jitter under CPU load, click round trip
//! `mic <frames> <secs>`  MacBook Pro Microphone input (+ VB-Cable output of zeros): callback jitter under CPU load
//! Safety: output only ever opens a device whose name contains "VB-Cable" (checked after AUHAL is initialised too).
//! It never sets a nominal sample rate or a default device; the only write is the per-process IO buffer size.

use mach2::mach_time::{mach_absolute_time, mach_timebase_info, mach_timebase_info_data_t};
use mach2::semaphore::{semaphore_create, semaphore_signal, semaphore_wait};
use mach2::thread_policy::*;
use objc2_audio_toolbox::*;
use objc2_core_audio::*;
use objc2_core_audio_types::*;
use objc2_core_foundation::{CFRetained, CFString};
use std::ffi::c_void;
use std::ptr::{null, null_mut, NonNull};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::*};
use std::sync::Arc;
use std::time::Duration;

// The crates have the selector (kAudioDevicePropertyIOThreadOSWorkgroup) but no os_workgroup API: declared here.
#[repr(C)]
struct JoinToken { sig: u32, opaque: [u8; 36] }
unsafe extern "C" {
    fn os_workgroup_join(wg: *mut c_void, token: *mut JoinToken) -> i32;
    fn os_workgroup_leave(wg: *mut c_void, token: *mut JoinToken);
    fn os_workgroup_max_parallel_threads(wg: *mut c_void, attr: *mut c_void) -> i32;
    fn os_release(obj: *mut c_void);
}

fn addr(sel: u32, scope: u32) -> AudioObjectPropertyAddress {
    AudioObjectPropertyAddress { mSelector: sel, mScope: scope, mElement: kAudioObjectPropertyElementMain }
}
fn get<T: Copy>(obj: u32, sel: u32, scope: u32, init: T) -> Option<T> {
    let mut v = init;
    let mut n = size_of::<T>() as u32;
    let a = addr(sel, scope);
    let r = unsafe { AudioObjectGetPropertyData(obj, NonNull::from(&a), 0, null(), NonNull::from(&mut n), NonNull::from(&mut v).cast()) };
    (r == 0).then_some(v)
}
fn devices() -> Vec<u32> {
    let a = addr(kAudioHardwarePropertyDevices, kAudioObjectPropertyScopeGlobal);
    let mut n = 0u32;
    unsafe { AudioObjectGetPropertyDataSize(kAudioObjectSystemObject as u32, NonNull::from(&a), 0, null(), NonNull::from(&mut n)) };
    let mut ids = vec![0u32; n as usize / 4];
    unsafe { AudioObjectGetPropertyData(kAudioObjectSystemObject as u32, NonNull::from(&a), 0, null(), NonNull::from(&mut n), NonNull::new(ids.as_mut_ptr()).unwrap().cast()) };
    ids
}
fn name(id: u32) -> String {
    match get::<*const CFString>(id, kAudioObjectPropertyName, kAudioObjectPropertyScopeGlobal, null()) {
        Some(p) if !p.is_null() => unsafe { CFRetained::from_raw(NonNull::new_unchecked(p as *mut CFString)) }.to_string(),
        _ => String::new(),
    }
}
fn find(n: &str) -> u32 {
    *devices().iter().find(|&&d| name(d) == n).unwrap_or_else(|| panic!("no device named {n}"))
}
fn rate(id: u32) -> f64 { get(id, kAudioDevicePropertyNominalSampleRate, kAudioObjectPropertyScopeGlobal, 0f64).unwrap_or(0.0) }
fn channels(id: u32, scope: u32) -> u32 {
    let a = addr(kAudioDevicePropertyStreams, scope);
    let mut n = 0u32;
    unsafe { AudioObjectGetPropertyDataSize(id, NonNull::from(&a), 0, null(), NonNull::from(&mut n)) };
    n / 4
}
/// (device latency, safety offset, first stream's latency) in device frames, as pf-host's pfMacLatency reads them.
fn terms(id: u32, scope: u32) -> (u32, u32, u32) {
    let lat = get(id, kAudioDevicePropertyLatency, scope, 0u32).unwrap_or(0);
    let safety = get(id, kAudioDevicePropertySafetyOffset, scope, 0u32).unwrap_or(0);
    let a = addr(kAudioDevicePropertyStreams, scope);
    let (mut streams, mut n) = ([0u32; 16], 64u32);
    unsafe { AudioObjectGetPropertyData(id, NonNull::from(&a), 0, null(), NonNull::from(&mut n), NonNull::from(&mut streams).cast()) };
    let stream = if n > 0 { get(streams[0], kAudioStreamPropertyLatency, kAudioObjectPropertyScopeGlobal, 0u32).unwrap_or(0) } else { 0 };
    (lat, safety, stream)
}
fn buffer(id: u32) -> u32 { get(id, kAudioDevicePropertyBufferFrameSize, kAudioObjectPropertyScopeGlobal, 0u32).unwrap_or(0) }

fn ns_per_tick() -> f64 {
    let mut tb = mach_timebase_info_data_t { numer: 0, denom: 0 };
    unsafe { mach_timebase_info(&mut tb) };
    tb.numer as f64 / tb.denom as f64
}
fn ck(r: i32, what: &str) { assert!(r == 0, "{what} failed: OSStatus {r}"); }

const MAXF: usize = 4096;
/// Everything the IO callback touches, allocated before start.
struct State {
    unit: AudioUnit,
    input: bool,      // pull bus 1 (input) in this callback
    clicks: bool,     // write a click every CLICK frames to channel 0 (VB-Cable only)
    ch: u32,
    times: Vec<u64>,  // callback entry, mach ticks
    leads: Vec<i64>,  // entry - inTimeStamp.mHostTime (ticks)
    n: AtomicUsize,
    pos: usize,       // frames since start
    last_sample: f64,
    gaps: AtomicU32,  // mSampleTime discontinuities
    in_buf: Vec<f32>,
    in_rec: Vec<f32>,
    out_rec: Vec<f32>,
    sem: u32,
    signalled: AtomicU64,
    render_err: AtomicU32,
}
const CLICK: usize = 24_000; // 0.5 s at 48 kHz
const REC: usize = 48_000 * 10;

unsafe extern "C-unwind" fn cb(refcon: NonNull<c_void>, flags: NonNull<AudioUnitRenderActionFlags>, ts: NonNull<AudioTimeStamp>, _bus: u32, frames: u32, io: *mut AudioBufferList) -> i32 {
    let now = unsafe { mach_absolute_time() };
    let s = unsafe { &mut *(refcon.as_ptr() as *mut State) };
    let ts_ref = unsafe { ts.as_ref() };
    let i = s.n.load(Relaxed);
    if i < s.times.len() {
        s.times[i] = now;
        s.leads[i] = now as i64 - ts_ref.mHostTime as i64;
        s.n.store(i + 1, Relaxed);
    }
    if s.last_sample != 0.0 && ts_ref.mSampleTime != s.last_sample { s.gaps.fetch_add(1, Relaxed); }
    s.last_sample = ts_ref.mSampleTime + frames as f64;
    let f = frames as usize;
    if s.input {
        let mut abl = AudioBufferList { mNumberBuffers: 1, mBuffers: [AudioBuffer { mNumberChannels: s.ch, mDataByteSize: frames * s.ch * 4, mData: s.in_buf.as_mut_ptr().cast() }] };
        let r = unsafe { AudioUnitRender(s.unit, flags.as_ptr(), ts, 1, frames, NonNull::from(&mut abl)) };
        if r != 0 { s.render_err.store(r as u32, Relaxed); }
        for k in 0..f { if s.pos + k < REC { s.in_rec[s.pos + k] = s.in_buf[k * s.ch as usize]; } }
    }
    if !io.is_null() {
        let b = unsafe { &mut (*io).mBuffers[0] };
        let out = unsafe { std::slice::from_raw_parts_mut(b.mData as *mut f32, f * b.mNumberChannels as usize) };
        out.fill(0.0);
        if s.clicks {
            for k in 0..f {
                let p = s.pos + k;
                if p >= 48_000 && p % CLICK == 0 { out[k * b.mNumberChannels as usize] = 0.5; }
                if p < REC { s.out_rec[p] = out[k * b.mNumberChannels as usize]; }
            }
        }
    }
    s.pos += f;
    s.signalled.store(now, Relaxed);
    unsafe { semaphore_signal(s.sem) };
    0
}

/// An AUHAL on `dev`. `input`/`output` say which sides; output is refused unless the device is VB-Cable.
unsafe fn open(dev: u32, input: bool, output: bool, ch: u32, sr: f64, frames: u32, st: *mut State) -> AudioUnit {
    assert!(!output || name(dev).contains("VB-Cable"), "refusing output on {}", name(dev));
    let desc = AudioComponentDescription { componentType: kAudioUnitType_Output, componentSubType: kAudioUnitSubType_HALOutput, componentManufacturer: kAudioUnitManufacturer_Apple, componentFlags: 0, componentFlagsMask: 0 };
    let comp = unsafe { AudioComponentFindNext(null_mut(), NonNull::from(&desc)) };
    let mut unit: AudioUnit = null_mut();
    ck(unsafe { AudioComponentInstanceNew(comp, NonNull::from(&mut unit)) }, "InstanceNew");
    let set = |id: u32, scope: u32, el: u32, p: *const c_void, n: usize, what: &str| ck(unsafe { AudioUnitSetProperty(unit, id, scope, el, p, n as u32) }, what);
    let (i, o) = (input as u32, output as u32);
    set(kAudioOutputUnitProperty_EnableIO, kAudioUnitScope_Input, 1, (&i as *const u32).cast(), 4, "EnableIO in");
    set(kAudioOutputUnitProperty_EnableIO, kAudioUnitScope_Output, 0, (&o as *const u32).cast(), 4, "EnableIO out");
    set(kAudioOutputUnitProperty_CurrentDevice, kAudioUnitScope_Global, 0, (&dev as *const u32).cast(), 4, "CurrentDevice");
    set(kAudioDevicePropertyBufferFrameSize, kAudioUnitScope_Global, 0, (&frames as *const u32).cast(), 4, "BufferFrameSize");
    let fmt = AudioStreamBasicDescription { mSampleRate: sr, mFormatID: kAudioFormatLinearPCM, mFormatFlags: kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked, mBytesPerPacket: 4 * ch, mFramesPerPacket: 1, mBytesPerFrame: 4 * ch, mChannelsPerFrame: ch, mBitsPerChannel: 32, mReserved: 0 };
    let rcs = AURenderCallbackStruct { inputProc: Some(cb), inputProcRefCon: st.cast() };
    if input { set(kAudioUnitProperty_StreamFormat, kAudioUnitScope_Output, 1, (&fmt as *const AudioStreamBasicDescription).cast(), size_of_val(&fmt), "format in"); }
    if output {
        set(kAudioUnitProperty_StreamFormat, kAudioUnitScope_Input, 0, (&fmt as *const AudioStreamBasicDescription).cast(), size_of_val(&fmt), "format out");
        set(kAudioUnitProperty_SetRenderCallback, kAudioUnitScope_Input, 0, (&rcs as *const AURenderCallbackStruct).cast(), size_of_val(&rcs), "render cb");
    } else {
        set(kAudioOutputUnitProperty_SetInputCallback, kAudioUnitScope_Global, 0, (&rcs as *const AURenderCallbackStruct).cast(), size_of_val(&rcs), "input cb");
    }
    ck(unsafe { AudioUnitInitialize(unit) }, "Initialize");
    // Re-check what AUHAL actually bound before any sound can flow.
    let (mut cur, mut n) = (0u32, 4u32);
    ck(unsafe { AudioUnitGetProperty(unit, kAudioOutputUnitProperty_CurrentDevice, kAudioUnitScope_Global, 0, NonNull::from(&mut cur).cast(), NonNull::from(&mut n)) }, "get CurrentDevice");
    assert!(cur == dev, "AUHAL bound device {cur}, wanted {dev}");
    unsafe { (*st).unit = unit };
    unit
}

fn state(input: bool, clicks: bool, ch: u32, cap: usize) -> *mut State {
    let mut sem = 0u32;
    unsafe { semaphore_create(mach2::traps::mach_task_self(), &mut sem, mach2::sync_policy::SYNC_POLICY_FIFO, 0) };
    Box::into_raw(Box::new(State {
        unit: null_mut(), input, clicks, ch, times: vec![0; cap], leads: vec![0; cap], n: AtomicUsize::new(0), pos: 0, last_sample: 0.0,
        gaps: AtomicU32::new(0), in_buf: vec![0.0; MAXF * ch as usize], in_rec: vec![0.0; REC], out_rec: vec![0.0; REC], sem,
        signalled: AtomicU64::new(0), render_err: AtomicU32::new(0),
    }))
}

/// A real-time worker that joins the device's IO workgroup, then wakes on every callback. Returns (join rc, max threads, wake latencies).
fn worker(dev: u32, st: *mut State, period_ns: f64, stop: Arc<AtomicBool>) -> std::thread::JoinHandle<(i32, i32, Vec<u64>)> {
    let (sem, sig) = unsafe { ((*st).sem, &(*st).signalled as *const AtomicU64 as usize) };
    std::thread::spawn(move || unsafe {
        let tick = ns_per_tick();
        let p = (period_ns / tick) as u32;
        let mut pol = thread_time_constraint_policy { period: p, computation: p / 4, constraint: p / 2, preemptible: 1 };
        thread_policy_set(mach2::mach_init::mach_thread_self(), THREAD_TIME_CONSTRAINT_POLICY, (&mut pol as *mut thread_time_constraint_policy).cast(), THREAD_TIME_CONSTRAINT_POLICY_COUNT);
        let wg = get::<*mut c_void>(dev, kAudioDevicePropertyIOThreadOSWorkgroup, kAudioObjectPropertyScopeGlobal, null_mut()).unwrap_or(null_mut());
        let mut tok = JoinToken { sig: 0, opaque: [0; 36] };
        let rc = if wg.is_null() { -1 } else { os_workgroup_join(wg, &mut tok) };
        let maxp = if wg.is_null() { -1 } else { os_workgroup_max_parallel_threads(wg, null_mut()) };
        let sig = &*(sig as *const AtomicU64);
        let mut wakes = Vec::with_capacity(200_000);
        while !stop.load(Relaxed) {
            semaphore_wait(sem);
            let now = mach_absolute_time();
            if wakes.len() < wakes.capacity() { wakes.push(now.saturating_sub(sig.load(Relaxed))); }
        }
        wakes.pop(); // the wake from main's final signal
        if rc == 0 { os_workgroup_leave(wg, &mut tok); }
        if !wg.is_null() { os_release(wg); }
        (rc, maxp, wakes)
    })
}

fn load(on: bool, stop: Arc<AtomicBool>) -> Vec<std::thread::JoinHandle<()>> {
    if !on { return vec![]; }
    (0..std::thread::available_parallelism().unwrap().get()).map(|_| {
        let stop = stop.clone();
        std::thread::spawn(move || { let mut x = 1.0f64; while !stop.load(Relaxed) { for _ in 0..1000 { x = std::hint::black_box(x.mul_add(1.000_000_1, 1e-9)); } } })
    }).collect()
}

fn pct(v: &[f64], q: f64) -> f64 { v[((v.len() - 1) as f64 * q).round() as usize] }
fn stats(label: &str, s: &State, sr: f64, frames: u32) {
    let tick = ns_per_tick() / 1000.0; // us per tick
    let n = s.n.load(Relaxed);
    let nominal = frames as f64 / sr * 1e6;
    let mut iv: Vec<f64> = s.times[1..n].windows(2).map(|w| (w[1] - w[0]) as f64 * tick).collect(); // skip the first callback
    let mean = iv.iter().sum::<f64>() / iv.len() as f64;
    let sd = (iv.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / iv.len() as f64).sqrt();
    let late = iv.iter().filter(|&&x| x > 1.5 * nominal).count();
    iv.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let mut ld: Vec<f64> = s.leads[1..n].iter().map(|&x| x as f64 * tick).collect();
    ld.sort_by(|a, b| a.partial_cmp(b).unwrap());
    println!("{label}: callbacks {n}, nominal period {nominal:.1} us");
    println!("  interval us: min {:.1} p1 {:.1} p50 {:.1} p99 {:.1} p99.9 {:.1} max {:.1}, sd {sd:.1}, >1.5x period {late}",
        iv[0], pct(&iv, 0.01), pct(&iv, 0.5), pct(&iv, 0.99), pct(&iv, 0.999), iv[iv.len() - 1]);
    println!("  wake vs HAL timestamp us (entry - mHostTime): p0 {:.1} p50 {:.1} p99 {:.1} p99.9 {:.1} max {:.1}  (spread p50->max {:.1})",
        ld[0], pct(&ld, 0.5), pct(&ld, 0.99), pct(&ld, 0.999), ld[ld.len() - 1], ld[ld.len() - 1] - pct(&ld, 0.5));
    println!("  sample-time gaps {}, render error {}", s.gaps.load(Relaxed), s.render_err.load(Relaxed) as i32);
}
fn wake_stats(rc: i32, maxp: i32, w: &[u64]) {
    let tick = ns_per_tick() / 1000.0;
    let mut v: Vec<f64> = w.iter().skip(10).map(|&x| x as f64 * tick).collect();
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    println!("  workgroup: os_workgroup_join rc {rc} ({}), max parallel threads {maxp}; worker wake us: p50 {:.1} p99 {:.1} p99.9 {:.1} max {:.1} (n {})",
        if rc == 0 { "joined" } else { "NOT joined" }, pct(&v, 0.5), pct(&v, 0.99), pct(&v, 0.999), v[v.len() - 1], v.len());
}

/// Cross-correlation of the recorded output against the recorded input (both on the callback's frame count).
/// Returns (best lag, per-click lags min..max, clicks found).
fn xcorr(out: &[f32], inp: &[f32], max_lag: usize) -> (usize, usize, usize, usize) {
    let nz: Vec<usize> = (0..out.len()).filter(|&i| out[i] != 0.0).collect();
    let r = |lag: usize| nz.iter().filter(|&&i| i + lag < inp.len()).map(|&i| out[i] as f64 * inp[i + lag] as f64).sum::<f64>();
    let best = (0..max_lag).max_by(|&a, &b| r(a).abs().partial_cmp(&r(b).abs()).unwrap()).unwrap();
    // per click: the input's peak after it (clicks whose echo fell after the run ended have none)
    let per: Vec<usize> = nz.iter().filter(|&&i| i + max_lag < inp.len()).filter_map(|&i| {
        let k = (0..max_lag).max_by(|&a, &b| inp[i + a].abs().partial_cmp(&inp[i + b].abs()).unwrap()).unwrap();
        (inp[i + k] != 0.0).then_some(k)
    }).collect();
    (best, *per.iter().min().unwrap_or(&0), *per.iter().max().unwrap_or(&0), per.len())
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mode = args.get(1).map(String::as_str).unwrap_or("list");
    let frames: u32 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(128);
    let secs: u64 = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(60);
    let cpu = !args.iter().any(|a| a == "--no-load");
    if mode == "list" {
        for d in devices() {
            let (i, o) = (channels(d, kAudioObjectPropertyScopeInput), channels(d, kAudioObjectPropertyScopeOutput));
            println!("{d:4} {:28} rate {:6} in-streams {i} out-streams {o} buf {} in {:?} out {:?}", name(d), rate(d), buffer(d),
                terms(d, kAudioObjectPropertyScopeInput), terms(d, kAudioObjectPropertyScopeOutput));
        }
        return;
    }
    let vb = find("VB-Cable");
    assert!(rate(vb) == 48_000.0, "VB-Cable runs at {} Hz; this spike never changes a device's rate", rate(vb));
    let stop = Arc::new(AtomicBool::new(false));
    let cap = (secs as usize + 5) * 48_000 / 64 * 2;
    unsafe {
        match mode {
            "loop" => {
                let st = state(true, true, 2, cap);
                let u = open(vb, true, true, 2, 48_000.0, frames, st);
                let (lin, lout) = (terms(vb, kAudioObjectPropertyScopeInput), terms(vb, kAudioObjectPropertyScopeOutput));
                ck(AudioOutputUnitStart(u), "start");
                let buf = buffer(vb);
                println!("VB-Cable id {vb}: asked {frames} frames, device buffer {buf}; in terms (dev,safety,stream) {lin:?} out {lout:?}; CPU load {cpu}");
                let w = worker(vb, st, buf as f64 / 48_000.0 * 1e9, stop.clone());
                let l = load(cpu, stop.clone());
                std::thread::sleep(Duration::from_secs(secs));
                stop.store(true, Relaxed);
                l.into_iter().for_each(|h| h.join().unwrap());
                AudioOutputUnitStop(u);
                semaphore_signal((*st).sem);
                let (rc, maxp, wakes) = w.join().unwrap();
                AudioUnitUninitialize(u);
                AudioComponentInstanceDispose(u);
                let s = &*st;
                stats(&format!("VB-Cable duplex {frames}"), s, 48_000.0, frames);
                wake_stats(rc, maxp, &wakes);
                let (best, lo, hi, nclicks) = xcorr(&s.out_rec, &s.in_rec, 8192);
                let reported = lin.0 + lin.1 + lin.2 + lout.0 + lout.1 + lout.2 + 2 * buf;
                println!("  round trip: xcorr lag {best} frames ({:.2} ms); per click {lo}..{hi} over {nclicks} clicks; reported in+out (dev+safety+stream+buffer) {reported} ({:.2} ms); measured - reported {}",
                    best as f64 / 48.0, reported as f64 / 48.0, best as i64 - reported as i64);
                println!("  input peak {:.3}", s.in_rec.iter().fold(0f32, |m, x| m.max(x.abs())));
            }
            "mic" => {
                let mic = find("MacBook Pro Microphone");
                let mr = rate(mic);
                let sm = state(true, false, 1, cap);
                let so = state(false, false, 2, cap);
                let um = open(mic, true, false, 1, mr, frames, sm);
                let uo = open(vb, false, true, 2, 48_000.0, frames, so); // zeros only (clicks off)
                ck(AudioOutputUnitStart(um), "start mic");
                ck(AudioOutputUnitStart(uo), "start vb");
                println!("Mic id {mic} at {mr} Hz (rate left as is): asked {frames}, device buffer {}; in terms {:?}; VB-Cable out (zeros) buffer {}; CPU load {cpu}",
                    buffer(mic), terms(mic, kAudioObjectPropertyScopeInput), buffer(vb));
                let w = worker(mic, sm, buffer(mic) as f64 / mr * 1e9, stop.clone());
                let l = load(cpu, stop.clone());
                std::thread::sleep(Duration::from_secs(secs));
                stop.store(true, Relaxed);
                l.into_iter().for_each(|h| h.join().unwrap());
                AudioOutputUnitStop(um);
                AudioOutputUnitStop(uo);
                semaphore_signal((*sm).sem);
                let (rc, maxp, wakes) = w.join().unwrap();
                for u in [um, uo] { AudioUnitUninitialize(u); AudioComponentInstanceDispose(u); }
                stats(&format!("Mic input {frames}"), &*sm, mr, frames);
                wake_stats(rc, maxp, &wakes);
                println!("  mic peak over first 10 s {:.4} (0 = no signal or no mic permission)", (*sm).in_rec.iter().fold(0f32, |m, x| m.max(x.abs())));
                stats(&format!("VB-Cable zeros out {frames}"), &*so, 48_000.0, frames);
            }
            _ => panic!("modes: list | loop <frames> <secs> | mic <frames> <secs> [--no-load]"),
        }
    }
}

#[test]
fn xcorr_finds_a_known_delay() {
    let mut out = vec![0f32; 20_000];
    let mut inp = vec![0f32; 20_000];
    for p in [1000, 5000, 9000] { out[p] = 0.5; inp[p + 321] = 0.5; }
    assert_eq!(xcorr(&out, &inp, 2000), (321, 321, 321, 3));
}
