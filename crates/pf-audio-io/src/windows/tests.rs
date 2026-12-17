//! Device loops on this PC's virtual devices, silence only: `cargo test -p pf-audio-io -- --ignored`.
//! Never the owner's interface in exclusive mode, never a sound.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Duration;

use pf_audio::{AudioCallback, Planar, StreamConfig};
#[cfg(feature = "asio")]
use pf_audio::{BufferSize, SampleRate};

use super::{Wasapi, WasapiMode};
use crate::{Backend, DeviceInfo};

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

#[cfg(feature = "asio")]
#[test]
#[ignore = "needs a virtual ASIO driver (Voicemeeter Virtual ASIO here)"]
fn asio_loop() {
    let backend = super::Asio;
    let name = env("PF_TEST_ASIO", "Voicemeeter Virtual ASIO");
    // Only this driver is loaded: listing them all would load the owner's interface too.
    let sizes = [BufferSize::F64, BufferSize::F128, BufferSize::F256];
    // open() refuses a size the driver doesn't offer, so the first it takes is one it does
    let size = sizes
        .into_iter()
        .find(|&b| {
            let config = StreamConfig {
                sample_rate: SampleRate::ENGINE,
                buffer: b,
                inputs: 0,
                outputs: 2,
            };
            let calls = Arc::new(AtomicU64::new(0));
            backend
                .open(
                    &crate::DeviceId(name.clone()),
                    config,
                    Box::new(Count { calls, config }),
                )
                .inspect_err(|e| eprintln!("{name}: {e}"))
                .is_ok()
        })
        .unwrap_or_else(|| panic!("{name} takes none of {sizes:?}"));
    let info = DeviceInfo {
        id: crate::DeviceId(name),
        name: String::new(),
        inputs: 2,
        outputs: 2,
        sample_rates: vec![SampleRate::ENGINE],
        buffer_sizes: vec![size],
    };
    run(&backend, &info);
}
