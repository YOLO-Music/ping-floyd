//! The null device: no hardware, a thread that calls the engine at the device's pace with a 440 Hz tone on
//! input 1, its output thrown away. Tests and the bench run on it, so nothing ever plays (pf-host's null device).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use pf_audio::{AudioCallback, BufferSize, Planar, SampleRate, StreamConfig};
use pf_audio_io::{Backend, DeviceId, DeviceInfo, Error, Stream, StreamStats};

/// The tone's level: −12 dBFS.
const TONE: f32 = 0.25;

/// The null backend.
pub(crate) struct Null;

/// The device id of a null device that's "unplugged" 300 ms after its first open in this process (the device-gone
/// test); every later open runs on.
pub(crate) const ENDS_ONCE: &str = "null-ends-once";
/// One whose sample rate is "changed" (its driver's control panel) 300 ms after its first open.
pub(crate) const RATE_ONCE: &str = "null-rate-once";
/// One that makes listing devices fail as busy while it's open, as an ASIO driver does.
pub(crate) const LISTS_BUSY: &str = "null-lists-busy";

/// Open [`LISTS_BUSY`] streams.
static BUSY: AtomicUsize = AtomicUsize::new(0);

struct NullStream {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    /// When it "goes": the device-gone test.
    ends: Option<Instant>,
    /// When its rate "changes": the rate-change test.
    rate_changes: Option<Instant>,
    busy: bool,
}

impl Backend for Null {
    fn name(&self) -> &'static str {
        "Null (test)"
    }

    fn devices(&self) -> Result<Vec<DeviceInfo>, Error> {
        if BUSY.load(Relaxed) > 0 {
            return Err(Error::DeviceBusy);
        }
        Ok(vec![DeviceInfo {
            id: DeviceId("null".into()),
            name: "Null (test)".into(),
            inputs: 2,
            outputs: 2,
            sample_rates: vec![SampleRate::ENGINE],
            buffer_sizes: vec![BufferSize::F64, BufferSize::F128, BufferSize::F256],
        }])
    }

    fn open(
        &self,
        device: &DeviceId,
        config: StreamConfig,
        mut callback: Box<dyn AudioCallback>,
    ) -> Result<Box<dyn Stream>, Error> {
        static ENDED: AtomicBool = AtomicBool::new(false);
        static RATED: AtomicBool = AtomicBool::new(false);
        let once = |id: &str, done: &AtomicBool| {
            (device.0 == id && !done.swap(true, Relaxed)).then(|| Instant::now() + Duration::from_millis(300))
        };
        let (ends, rate_changes) = (once(ENDS_ONCE, &ENDED), once(RATE_ONCE, &RATED));
        let busy = device.0 == LISTS_BUSY;
        let frames = config.buffer.frames();
        let rate = config.sample_rate.0.max(1);
        let halt = Arc::new(AtomicBool::new(false));
        let quit = Arc::clone(&halt);
        let thread = std::thread::Builder::new()
            .name("pf-null".into())
            .spawn(move || {
                // at least one channel each, so a block is never empty
                let mut input = vec![0.0; frames * usize::from(config.inputs.max(1))];
                let mut output = vec![0.0; frames * usize::from(config.outputs.max(1))];
                let period = Duration::from_secs_f64(frames as f64 / f64::from(rate));
                let step = 440.0 * std::f32::consts::TAU / rate as f32;
                let (mut phase, mut next) = (0.0_f32, Instant::now());
                while !quit.load(Relaxed) {
                    for x in input.iter_mut().take(frames) {
                        *x = TONE * phase.sin();
                        phase = (phase + step) % std::f32::consts::TAU;
                    }
                    if let (Some(i), Some(mut o)) = (
                        Planar::try_new(&mut input, frames),
                        Planar::try_new(&mut output, frames),
                    ) {
                        callback.process(&i, &mut o);
                    }
                    next += period;
                    if let Some(wait) = next.checked_duration_since(Instant::now()) {
                        std::thread::sleep(wait);
                    }
                }
            })
            .map_err(|e| Error::Driver(e.to_string()))?;
        if busy {
            BUSY.fetch_add(1, Relaxed);
        }
        Ok(Box::new(NullStream {
            stop: halt,
            thread: Some(thread),
            ends,
            rate_changes,
            busy,
        }))
    }
}

impl Stream for NullStream {
    fn stats(&self) -> StreamStats {
        StreamStats {
            rate_changes: u64::from(self.rate_changes.is_some_and(|t| Instant::now() >= t)),
            ..StreamStats::default()
        }
    }

    fn ended(&self) -> Option<Error> {
        self.ends.filter(|t| Instant::now() >= *t).map(|_| Error::DeviceGone)
    }
}

impl Drop for NullStream {
    fn drop(&mut self) {
        if self.busy {
            BUSY.fetch_sub(1, Relaxed);
        }
        self.stop.store(true, Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}
