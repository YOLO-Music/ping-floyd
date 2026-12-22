//! Device loops on this PC's virtual devices, silence only: `cargo test -p pf-audio-io -- --ignored`.
//! Never a sound, and never the owner's interface in exclusive mode, except `hardware_soak` when the owner says so.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::time::{Duration, Instant};

use ::windows::Win32::Media::Audio::AUDCLNT_E_ENGINE_PERIODICITY_LOCKED;
use pf_audio::{AudioCallback, Planar, StreamConfig};
use pf_audio::{BufferSize, SampleRate};

use super::{Wasapi, WasapiMode};
use crate::policy::Attempt;
use crate::{Backend, DeviceId, DeviceInfo, Error, Stream, StreamStats};

/// Counts periods, checks their shape and outputs silence, without allocating.
struct Count {
    calls: Arc<AtomicU64>,
    config: StreamConfig,
}

impl AudioCallback for Count {
    fn process(&mut self, input: &Planar<'_>, output: &mut Planar<'_>) {
        assert_no_alloc::assert_no_alloc(|| {
            assert_eq!(input.frames(), self.config.buffer.frames());
            assert_eq!(input.channels(), usize::from(self.config.inputs));
            assert_eq!(output.channels(), usize::from(self.config.outputs));
            output.silence();
            self.calls.fetch_add(1, Relaxed);
        });
    }
}

fn pick(backend: &dyn Backend, name: &str) -> DeviceInfo {
    let all = backend.devices().unwrap();
    all.iter()
        .find(|d| d.name.contains(name))
        .cloned()
        .unwrap_or_else(|| panic!("no {name:?} in {all:#?}"))
}

/// Runs `device` for 2 s on its first buffer size and checks every period came.
fn run(backend: &dyn Backend, device: &DeviceInfo) {
    assert!(
        !device.name.contains("Focusrite") || backend.name() != "WASAPI exclusive",
        "never the owner's interface"
    );
    let config = StreamConfig {
        sample_rate: device.sample_rates[0],
        buffer: *device
            .buffer_sizes
            .first()
            .unwrap_or_else(|| panic!("{device:#?} offers no buffer size")),
        inputs: device.inputs.min(2),
        outputs: device.outputs.min(2),
    };
    let calls = Arc::new(AtomicU64::new(0));
    let stream = backend
        .open(
            &device.id,
            config,
            Box::new(Count {
                calls: calls.clone(),
                config,
            }),
        )
        .unwrap();
    std::thread::sleep(Duration::from_secs(2));
    let stats = stream.stats();
    let latency = stream.reported_latency_frames();
    drop(stream);
    let want = 2 * u64::from(config.sample_rate.0) / config.buffer.frames() as u64;
    let got = calls.load(Relaxed);
    eprintln!(
        "{} {}: {config:?} {got}/{want} periods, {stats:?}, latency {latency:?}",
        backend.name(),
        device.name
    );
    assert!(
        got * 10 >= want * 9 && got <= want * 11 / 10,
        "{got} periods, expected about {want}"
    );
    assert_eq!(stats.faults, 0);
}

fn env(key: &str, default: &str) -> String {
    std::env::var(key).unwrap_or_else(|_| default.into())
}

#[test]
#[ignore = "needs this PC's devices"]
fn lists_every_endpoint_in_both_modes() {
    for mode in [WasapiMode::Shared, WasapiMode::Exclusive] {
        for d in (Wasapi { mode }).devices().unwrap() {
            eprintln!(
                "{mode:?} {}: {}/{} {:?} {:?}",
                d.name, d.inputs, d.outputs, d.sample_rates, d.buffer_sizes
            );
        }
    }
}

#[test]
#[ignore = "needs a virtual render endpoint (Voicemeeter Input here)"]
fn shared_render_loop() {
    let backend = Wasapi {
        mode: WasapiMode::Shared,
    };
    run(
        &backend,
        &pick(&backend, &env("PF_TEST_WASAPI_OUT", "Voicemeeter Input")),
    );
}

#[test]
#[ignore = "needs a virtual capture endpoint (Voicemeeter Out B1 here)"]
fn shared_capture_loop() {
    let backend = Wasapi {
        mode: WasapiMode::Shared,
    };
    run(
        &backend,
        &pick(&backend, &env("PF_TEST_WASAPI_IN", "Voicemeeter Out B1")),
    );
}

#[test]
#[ignore = "takes a device over: set PF_TEST_WASAPI_EXCLUSIVE to a virtual endpoint nobody uses"]
fn exclusive_loop() {
    let Ok(name) = std::env::var("PF_TEST_WASAPI_EXCLUSIVE") else {
        return;
    };
    let backend = Wasapi {
        mode: WasapiMode::Exclusive,
    };
    run(&backend, &pick(&backend, &name));
}

#[test]
#[ignore = "needs a virtual ASIO driver (Voicemeeter Virtual ASIO here)"]
fn asio_loop() {
    let name = env("PF_TEST_ASIO", "Voicemeeter Virtual ASIO");
    // Only this driver is loaded: listing them all would load the owner's interface too.
    let info = listed_at_48k(&name);
    assert!(!info.buffer_sizes.is_empty(), "{info:#?}");
    for &size in &info.buffer_sizes {
        run(
            &super::Asio,
            &DeviceInfo {
                buffer_sizes: vec![size],
                ..info.clone()
            },
        );
    }
}

/// ASIO driver `name` alone; never one at another rate, as opening it at 48 kHz would leave it there.
fn listed_at_48k(name: &str) -> DeviceInfo {
    let (info, rate) = super::asio::listed(name).unwrap_or_else(|e| panic!("{name}: {e}"));
    assert!((rate - 48_000.0).abs() < 1.0, "{name} runs at {rate} Hz: left alone");
    info
}

/// Windows audio while another app holds the device at 256 frames.
struct Locked(Error);

struct Open;
impl Stream for Open {
    fn stats(&self) -> StreamStats {
        StreamStats::default()
    }
}

impl Backend for Locked {
    fn name(&self) -> &'static str {
        "WASAPI"
    }

    fn devices(&self) -> Result<Vec<DeviceInfo>, Error> {
        Ok(Vec::new())
    }

    fn open(&self, _: &DeviceId, config: StreamConfig, _: Box<dyn AudioCallback>) -> Result<Box<dyn Stream>, Error> {
        if config.buffer == BufferSize::F256 {
            Ok(Box::new(Open))
        } else {
            Err(self.0.clone())
        }
    }
}

#[test]
fn a_period_another_app_locked_is_opened_at_that_period() {
    let config = StreamConfig {
        sample_rate: SampleRate::ENGINE,
        buffer: BufferSize::F128,
        inputs: 1,
        outputs: 0,
    };
    let busy = Locked(Error::DeviceBusy);
    let open = |error: Error, current: Option<BufferSize>, exclusive_first: bool| {
        let backend = Locked(error);
        let attempt = |backend| Attempt {
            backend,
            config,
            must_run_clean: false,
        };
        let mut tries = vec![attempt(&backend)];
        if exclusive_first {
            tries.insert(0, attempt(&busy));
        }
        let mut make = || -> Box<dyn AudioCallback> {
            Box::new(Count {
                calls: Arc::default(),
                config,
            })
        };
        super::open_or_at_current(&DeviceId("mic".into()), &tries, &mut make, &|_| {}, &|| current)
    };
    let locked: Error = ::windows::core::Error::from(AUDCLNT_E_ENGINE_PERIODICITY_LOCKED).into();
    let o = open(locked.clone(), Some(BufferSize::F256), false).unwrap();
    assert!(
        locked.to_string().contains("0x88890028"),
        "Windows has no words for it: {locked}"
    );
    assert_eq!(o.config.buffer, BufferSize::F256, "what it runs at");
    assert_eq!(o.refused, None, "exclusive was never tried: nothing to say of it");
    let o = open(locked.clone(), Some(BufferSize::F256), true).unwrap();
    assert_eq!(o.refused, Some(Error::DeviceBusy.to_string()), "exclusive's own reason");
    for current in [None, Some(BufferSize::F128)] {
        assert!(matches!(
            open(locked.clone(), current, false),
            Err(Error::Unsupported(_))
        ));
    }
    assert!(
        matches!(
            open(Error::DeviceBusy, Some(BufferSize::F256), false),
            Err(Error::DeviceBusy)
        ),
        "only a refused period is tried again"
    );
}

/// When each callback came, in ns since the start; silence out. Preallocated, so nothing allocates.
struct Times {
    start: Instant,
    at: Arc<[AtomicU64]>,
    n: Arc<AtomicUsize>,
}

impl AudioCallback for Times {
    fn process(&mut self, _: &Planar<'_>, output: &mut Planar<'_>) {
        output.silence();
        if let Some(t) = self.at.get(self.n.fetch_add(1, Relaxed)) {
            t.store(self.start.elapsed().as_nanos() as u64, Relaxed);
        }
    }
}

/// #934's real-hardware numbers, silence only: `PF_HW_API` is `asio`, `shared` or `exclusive`, `PF_HW_DEVICE` a
/// part of the name (the driver's whole name for ASIO), `PF_HW_FRAMES` one size (default: each listed),
/// `PF_HW_SECONDS` how long each runs. Fails if nothing ran, and on an ASIO driver at another rate than 48 kHz.
#[test]
#[ignore = "takes a real interface: ask its owner first"]
fn hardware_soak() {
    let name = env("PF_HW_DEVICE", "");
    assert!(!name.is_empty(), "set PF_HW_DEVICE"); // empty would match, and take over, every device
    let seconds: u64 = env("PF_HW_SECONDS", "10").parse().unwrap();
    let api = env("PF_HW_API", "asio");
    let (backend, devices): (Box<dyn Backend>, Vec<DeviceInfo>) = if api == "asio" {
        (Box::new(super::Asio), vec![listed_at_48k(&name)])
    } else {
        let mode = if api == "shared" {
            WasapiMode::Shared
        } else {
            WasapiMode::Exclusive
        };
        let b = Wasapi { mode };
        let all = b.devices().unwrap();
        (
            Box::new(b),
            all.into_iter().filter(|d| d.name.contains(&name)).collect(),
        )
    };
    let only = std::env::var("PF_HW_FRAMES").ok().and_then(|f| f.parse::<u32>().ok());
    let mut ran = 0;
    for d in devices {
        eprintln!(
            "DEVICE {api} {}: {} in / {} out, rates {:?}, sizes {:?}",
            d.name, d.inputs, d.outputs, d.sample_rates, d.buffer_sizes
        );
        let sizes = match only.and_then(super::format::own) {
            Some(b) => vec![b],
            None => d.buffer_sizes.clone(),
        };
        for buffer in sizes {
            ran += u32::from(soak(backend.as_ref(), &d, buffer, seconds));
        }
    }
    assert!(ran > 0, "no {api} stream opened on {name:?}");
}

fn soak(backend: &dyn Backend, d: &DeviceInfo, buffer: BufferSize, seconds: u64) -> bool {
    let config = StreamConfig {
        sample_rate: SampleRate::ENGINE,
        buffer,
        inputs: d.inputs.min(2),
        outputs: d.outputs.min(2),
    };
    let what = format!("{} {} @{}", backend.name(), d.name, buffer.frames());
    let expect = seconds * 48_000 / buffer.frames() as u64;
    let at: Arc<[AtomicU64]> = (0..expect * 11 / 10 + 100).map(|_| AtomicU64::new(0)).collect();
    let n = Arc::new(AtomicUsize::new(0));
    let start = Instant::now();
    let times = Times {
        start,
        at: at.clone(),
        n: n.clone(),
    };
    let stream = match backend.open(&d.id, config, Box::new(times)) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("RESULT {what}: didn't open: {e:?}");
            return false;
        }
    };
    let (mut ended, mut starting) = (None, 0);
    while start.elapsed() < Duration::from_secs(seconds) && ended.is_none() {
        std::thread::sleep(Duration::from_millis(100));
        if start.elapsed() < Duration::from_secs(2) {
            starting = stream.stats().dropouts;
        }
        ended = stream.ended().map(|e| (start.elapsed(), e));
    }
    let (stats, latency, out) = (
        stream.stats(),
        stream.reported_latency_frames(),
        stream.reported_output_latency_frames(),
    );
    drop(stream);
    let got = n.load(Relaxed).min(at.len());
    let t: Vec<u64> = at[..got].iter().map(|a| a.load(Relaxed)).collect();
    // the first second is the driver starting up
    let mut gaps: Vec<f64> = t
        .windows(2)
        .filter(|w| w[0] > t[0] + 1_000_000_000)
        .map(|w| (w[1] - w[0]) as f64 / 1e6)
        .collect();
    gaps.sort_by(f64::total_cmp);
    let period = buffer.frames() as f64 / 48.0;
    let mean = gaps.iter().sum::<f64>() / gaps.len().max(1) as f64;
    let sd = (gaps.iter().map(|g| (g - mean).powi(2)).sum::<f64>() / gaps.len().max(1) as f64).sqrt();
    let q = |p: f64| {
        gaps.get(((gaps.len().max(1) - 1) as f64 * p) as usize)
            .copied()
            .unwrap_or(0.0)
    };
    let late = gaps.iter().filter(|g| **g > 1.5 * period).count();
    eprintln!(
        "RESULT {what}: {got} callbacks (about {expect}), latency {latency:?} (out {out:?}), interval ms: nominal \
         {period:.3} mean {mean:.3} sd {sd:.3} p0.1 {:.3} p50 {:.3} p99.9 {:.3} max {:.3}, {late} over 1.5 periods, \
         {stats:?} ({starting} of the dropouts while starting), ended {ended:?}",
        q(0.001),
        q(0.5),
        q(0.999),
        q(1.0),
    );
    true
}

/// Whatever period Windows holds the endpoint at for a first stream, a second one at another still opens.
#[test]
#[ignore = "needs a virtual render endpoint (Voicemeeter Input here)"]
fn a_second_shared_stream_opens_beside_one_at_another_period() {
    let backend = Wasapi {
        mode: WasapiMode::Shared,
    };
    let device = pick(&backend, &env("PF_TEST_WASAPI_OUT", "Voicemeeter Input"));
    let open = |buffer| {
        let config = StreamConfig {
            sample_rate: device.sample_rates[0],
            buffer,
            inputs: 0,
            outputs: 2,
        };
        super::open_windows_audio(&device.id, config, true, &mut || {
            Box::new(Times {
                start: Instant::now(),
                at: Arc::new([]),
                n: Arc::default(),
            })
        })
        .unwrap()
    };
    for (first, second) in [(0, device.buffer_sizes.len() - 1), (device.buffer_sizes.len() - 1, 0)] {
        let a = open(device.buffer_sizes[first]);
        let now = super::wasapi::current_period(&device.id);
        let b = open(device.buffer_sizes[second]);
        eprintln!(
            "{:?} open (Windows at {now:?}), then {:?}: runs at {:?}, refused {:?}",
            a.config.buffer, device.buffer_sizes[second], b.config.buffer, b.refused
        );
    }
}
