//! The null device: no hardware, a thread that calls the engine at the device's pace with a 440 Hz tone on
//! input 1, its output thrown away. Tests and the bench run on it, so nothing ever plays (pf-host's null device).

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, OnceLock};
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
/// One whose driver asks to be reset 300 ms after its first open (ASIO's reset request).
pub(crate) const RESETS_ONCE: &str = "null-resets-once";
/// One that takes 500 ms to open, as Windows audio's exclusive check blocks (~2.2 s).
pub(crate) const SLOW_OPEN: &str = "null-slow-open";
/// One whose inputs are its outputs one block later and carry no tone: a loopback cable, for the round trip
/// (#934): it measures exactly one block.
pub(crate) const LOOPBACK: &str = "null-loopback";
/// One that makes listing devices fail as busy while it's open, as an ASIO driver does.
pub(crate) const LISTS_BUSY: &str = "null-lists-busy";

/// A null device whose id ends so runs only at 44.1 kHz (a driver another app holds there): asked for 48 it refuses
/// with its rate, and the engine converts (#1078). `null-44k`, `null-loopback-44k`.
pub(crate) const AT_44K: &str = "-44k";

/// Open [`LISTS_BUSY`] streams.
static BUSY: AtomicUsize = AtomicUsize::new(0);

/// `--null-silent <file>` (tests, test copies): while that file exists, input 1 carries no tone, so the jam room's
/// No signal can be seen and cleared.
static SILENT: OnceLock<PathBuf> = OnceLock::new();

/// Sets [`SILENT`]'s file (once per process).
pub(crate) fn silent_while(file: PathBuf) {
    let _ = SILENT.set(file);
}

fn silent() -> bool {
    SILENT.get().is_some_and(|f| f.exists())
}

struct NullStream {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    /// When it "goes": the device-gone test.
    ends: Option<Instant>,
    /// When its driver "resets": the reset test.
    resets: Option<Instant>,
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
        let device = |id: &str, name: &str, inputs: u16, outputs: u16| DeviceInfo {
            id: DeviceId(id.into()),
            name: name.into(),
            inputs,
            outputs,
            sample_rates: vec![SampleRate::ENGINE],
            buffer_sizes: vec![BufferSize::F64, BufferSize::F128, BufferSize::F256],
            input_names: vec!["In 1 (tone)".into(), "In 2".into()],
        };
        // test copies: `PF_NULL_DEVICES` names a file of made-up devices (`id|name|inputs|outputs` a line), listed
        // after this one, so the pickers can be seen with a full computer's (they all play nothing)
        let made_up = std::env::var_os("PF_NULL_DEVICES").and_then(|f| std::fs::read_to_string(f).ok());
        let more = made_up.iter().flat_map(|text| text.lines()).filter_map(|line| {
            let mut f = line.split('|');
            let (id, name) = (f.next()?, f.next()?);
            Some(device(id, name, f.next()?.parse().ok()?, f.next()?.parse().ok()?))
        });
        Ok(std::iter::once(device("null", "Null (test)", 2, 2))
            .chain(more)
            .collect())
    }

    fn open(
        &self,
        device: &DeviceId,
        config: StreamConfig,
        mut callback: Box<dyn AudioCallback>,
    ) -> Result<Box<dyn Stream>, Error> {
        static ENDED: AtomicBool = AtomicBool::new(false);
        static RATED: AtomicBool = AtomicBool::new(false);
        static RESET: AtomicBool = AtomicBool::new(false);
        let once = |id: &str, done: &AtomicBool| {
            (device.0 == id && !done.swap(true, Relaxed)).then(|| Instant::now() + Duration::from_millis(300))
        };
        let (ends, resets, rate_changes) = (
            once(ENDS_ONCE, &ENDED),
            once(RESETS_ONCE, &RESET),
            once(RATE_ONCE, &RATED),
        );
        if device.0 == SLOW_OPEN {
            std::thread::sleep(Duration::from_millis(500));
        }
        if device.0.ends_with(AT_44K) && config.sample_rate.0 != 44_100 {
            return Err(Error::Rate(Some(44_100)));
        }
        let busy = device.0 == LISTS_BUSY;
        let loopback = device.0.starts_with(LOOPBACK);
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
                let (mut hushed, mut looked) = (silent(), Instant::now());
                while !quit.load(Relaxed) {
                    // a file check on this thread, not the callback's: a few times a second
                    if looked.elapsed() > Duration::from_millis(200) {
                        (hushed, looked) = (silent(), Instant::now());
                    }
                    if loopback {
                        let n = input.len().min(output.len());
                        input[..n].copy_from_slice(&output[..n]);
                    } else {
                        let level = if hushed { 0.0 } else { TONE };
                        for x in input.iter_mut().take(frames) {
                            *x = level * phase.sin();
                            phase = (phase + step) % std::f32::consts::TAU;
                        }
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
            resets,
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
        let past = |t: &Instant| Instant::now() >= *t;
        if self.resets.is_some_and(|t| past(&t)) {
            return Some(Error::Reset);
        }
        self.ends.filter(past).map(|_| Error::DeviceGone)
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
