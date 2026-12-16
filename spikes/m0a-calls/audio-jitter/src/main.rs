// Spike M0a #883 item 5: callback jitter at 128 frames, cpal (realtime) vs direct WASAPI IAudioClient3.
// Renders silence only on the default output device; never opens an input.
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::core::w;
use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Threading::*;

const CAP: usize = 1 << 20;

// Preallocated log: (nanos since start << 24) | frames. Written lock-free from the audio thread.
struct Log { t0: Instant, n: AtomicUsize, v: Vec<AtomicU64> }
impl Log {
    fn new() -> Arc<Self> { Arc::new(Log { t0: Instant::now(), n: AtomicUsize::new(0), v: (0..CAP).map(|_| AtomicU64::new(0)).collect() }) }
    fn hit(&self, frames: usize) {
        let i = self.n.fetch_add(1, Relaxed);
        if i < CAP { self.v[i].store(((self.t0.elapsed().as_nanos() as u64) << 24) | frames as u64, Relaxed) }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mode = args.get(1).map(String::as_str).unwrap_or("wasapi");
    let secs: u64 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(10);
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap() };
    let log = Log::new();
    let rate = match mode {
        "cpal" => run_cpal(&log, secs),
        "probe" => return unsafe { probe() },
        _ => unsafe { run_wasapi(&log, secs) },
    };
    report(&log, rate);
}

// Lists every active render endpoint's shared-mode engine periods (no stream is opened).
unsafe fn probe() {
    use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
    use windows::Win32::System::Com::STGM_READ;
    let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).unwrap();
    let def = en.GetDefaultAudioEndpoint(eRender, eConsole).unwrap().GetId().unwrap().to_string().unwrap();
    let col = en.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE).unwrap();
    for i in 0..col.GetCount().unwrap() {
        let dev = col.Item(i).unwrap();
        let name = dev.OpenPropertyStore(STGM_READ).unwrap().GetValue(&PKEY_Device_FriendlyName).unwrap().to_string();
        let is_def = dev.GetId().unwrap().to_string().unwrap() == def;
        let c: IAudioClient3 = dev.Activate(CLSCTX_ALL, None).unwrap();
        let fmt = c.GetMixFormat().unwrap();
        let (mut d, mut fu, mut mn, mut mx) = (0, 0, 0, 0);
        let r = c.GetSharedModeEnginePeriod(fmt, &mut d, &mut fu, &mut mn, &mut mx);
        println!("{}{name}: rate={} ch={} period default={d} fund={fu} min={mn} max={mx} {r:?}", if is_def { "* " } else { "  " }, { (*fmt).nSamplesPerSec }, { (*fmt).nChannels });
        CoTaskMemFree(Some(fmt as _));
    }
}

unsafe fn client3() -> (IAudioClient3, *mut WAVEFORMATEX) {
    let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).unwrap();
    // AJ_DEVICE=<name substring> picks another render endpoint (wasapi mode); default otherwise.
    let dev = match std::env::var("AJ_DEVICE") {
        Ok(want) => {
            use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
            let col = en.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE).unwrap();
            (0..col.GetCount().unwrap()).map(|i| col.Item(i).unwrap())
                .find(|d| d.OpenPropertyStore(STGM_READ).unwrap().GetValue(&PKEY_Device_FriendlyName).unwrap().to_string().contains(&want))
                .expect("AJ_DEVICE: no render endpoint matches")
        }
        Err(_) => en.GetDefaultAudioEndpoint(eRender, eConsole).unwrap(),
    };
    let c: IAudioClient3 = dev.Activate(CLSCTX_ALL, None).unwrap();
    let fmt = c.GetMixFormat().unwrap();
    let f = &*fmt;
    let (tag, ch, sr, bits) = (f.wFormatTag, f.nChannels, f.nSamplesPerSec, f.wBitsPerSample);
    let (mut d, mut fu, mut mn, mut mx) = (0, 0, 0, 0);
    c.GetSharedModeEnginePeriod(fmt, &mut d, &mut fu, &mut mn, &mut mx).unwrap();
    println!("mix format: tag=0x{tag:x} ch={ch} rate={sr} bits={bits}");
    println!("engine period frames: default={d} fundamental={fu} min={mn} max={mx}");
    (c, fmt)
}

unsafe fn run_wasapi(log: &Log, secs: u64) -> f64 {
    let (c, fmt) = client3();
    let (mut d, mut fu, mut mn, mut mx) = (0, 0, 0, 0);
    c.GetSharedModeEnginePeriod(fmt, &mut d, &mut fu, &mut mn, &mut mx).unwrap();
    let rate = (*fmt).nSamplesPerSec as f64;
    let want = if mn <= 128 && 128 % fu == 0 { 128 } else { mn };
    c.InitializeSharedAudioStream(AUDCLNT_STREAMFLAGS_EVENTCALLBACK, want, fmt, None).unwrap();
    let (mut _f2, mut cur) = (std::ptr::null_mut(), 0u32);
    c.GetCurrentSharedModeEnginePeriod(&mut _f2, &mut cur).unwrap();
    let ev = CreateEventW(None, false, false, None).unwrap();
    c.SetEventHandle(ev).unwrap();
    let buf = c.GetBufferSize().unwrap();
    println!("wasapi: requested period={want} current engine period={cur} buffer={buf} frames");
    let rc: IAudioRenderClient = c.GetService().unwrap();
    rc.GetBuffer(buf).unwrap();
    rc.ReleaseBuffer(buf, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32).unwrap();
    let mut task = 0u32;
    let mm = AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut task);
    println!("MMCSS Pro Audio: {}", if mm.is_ok() { "ok" } else { "FAILED" });
    c.Start().unwrap();
    let end = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < end {
        if WaitForSingleObject(ev, 2000) != WAIT_OBJECT_0 { println!("wait timeout"); break; }
        let avail = buf - c.GetCurrentPadding().unwrap();
        log.hit(avail as usize);
        if avail > 0 {
            rc.GetBuffer(avail).unwrap();
            rc.ReleaseBuffer(avail, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32).unwrap(); // silence only
        }
    }
    c.Stop().unwrap();
    if let Ok(h) = mm { let _ = AvRevertMmThreadCharacteristics(h); }
    let _ = CloseHandle(ev);
    CoTaskMemFree(Some(fmt as _));
    rate
}

fn run_cpal(log: &Arc<Log>, secs: u64) -> f64 {
    use cpal::traits::*;
    unsafe { client3(); }
    println!("cpal realtime feature: on (Cargo.toml; audio_thread_priority -> MMCSS \"Audio\")");
    let dev = cpal::default_host().default_output_device().unwrap();
    let def = dev.default_output_config().unwrap();
    println!("cpal default config: {def:?}");
    let mut cfg = cpal::StreamConfig { channels: def.channels(), sample_rate: 48_000, buffer_size: cpal::BufferSize::Fixed(128) };
    let mk = |cfg: &cpal::StreamConfig| {
        let l = log.clone();
        let ch = cfg.channels as usize;
        dev.build_output_stream::<f32, _, _>(cfg.clone(), move |d, _| { l.hit(d.len() / ch); d.fill(0.0) }, |e| eprintln!("cpal err: {e}"), None)
    };
    let s = match mk(&cfg) {
        Ok(s) => { println!("cpal: Fixed(128) accepted"); s }
        Err(e) => {
            println!("cpal: Fixed(128) rejected: {e}; falling back to Default");
            cfg.buffer_size = cpal::BufferSize::Default;
            mk(&cfg).unwrap()
        }
    };
    s.play().unwrap();
    std::thread::sleep(Duration::from_secs(secs));
    drop(s);
    cfg.sample_rate as f64
}

fn report(log: &Log, rate: f64) {
    let n = log.n.load(Relaxed).min(CAP);
    let raw: Vec<u64> = log.v[..n].iter().map(|a| a.load(Relaxed)).collect();
    // Skip the first 50 wakes (startup) for interval stats.
    let skip = 50.min(n.saturating_sub(2));
    let t: Vec<f64> = raw[skip..].iter().map(|x| (x >> 24) as f64 / 1e3).collect(); // us
    let mut fr: Vec<u64> = raw[skip..].iter().map(|x| x & 0xFF_FFFF).collect();
    fr.sort_unstable();
    let fmed = fr[fr.len() / 2];
    let zero = fr.iter().filter(|&&f| f == 0).count();
    let nominal = fmed as f64 / rate * 1e6;
    let mut iv: Vec<f64> = t.windows(2).map(|w| w[1] - w[0]).collect();
    let m = iv.iter().sum::<f64>() / iv.len() as f64;
    let sd = (iv.iter().map(|x| (x - m).powi(2)).sum::<f64>() / iv.len() as f64).sqrt();
    let late = iv.iter().filter(|&&x| x > 1.5 * nominal).count();
    iv.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let p = |q: f64| iv[((iv.len() - 1) as f64 * q) as usize];
    println!("wakes={n} frames/wake min={} med={fmed} max={} zero-frame wakes={zero}", fr[0], fr[fr.len() - 1]);
    println!("nominal={nominal:.0}us mean={m:.0} sd={sd:.0} p50={:.0} p99={:.0} p99.9={:.0} max={:.0} late(>1.5x)={late}/{}", p(0.5), p(0.99), p(0.999), iv[iv.len() - 1], iv.len());
}
