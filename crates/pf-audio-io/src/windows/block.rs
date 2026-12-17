//! One device period's planar buffers and the callback, shared by ASIO and WASAPI.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use pf_audio::{AudioCallback, Planar};

use crate::{Error, StreamStats};

/// What a stream counts, shared between its audio thread and the [`crate::Stream`].
#[derive(Debug, Default)]
pub(crate) struct Counters {
    pub(crate) dropouts: AtomicU64,
    pub(crate) faults: AtomicU64,
    pub(crate) rate_changes: AtomicU64,
    /// Why the stream's own thread stopped (WASAPI), set once it has.
    pub(crate) ended: OnceLock<Error>,
    /// The ASIO driver asked for a reset: a flag on the driver's thread, the error built when asked.
    pub(crate) reset: AtomicBool,
}

impl Counters {
    pub(crate) fn stats(&self) -> StreamStats {
        StreamStats {
            dropouts: self.dropouts.load(Relaxed),
            faults: self.faults.load(Relaxed),
            rate_changes: self.rate_changes.load(Relaxed),
        }
    }

    /// [`crate::Stream::ended`].
    pub(crate) fn ended(&self) -> Option<Error> {
        self.ended.get().cloned().or_else(|| {
            self.reset
                .load(Relaxed)
                .then(|| Error::Driver("the driver asked to be reset".into()))
        })
    }
}

/// Everything the audio thread touches per period, allocated before the stream starts (ADR-032).
pub(crate) struct Block {
    callback: Box<dyn AudioCallback>,
    frames: usize,
    input: Vec<f32>,
    output: Vec<f32>,
    /// Set where a period late by a whole period is a lost one (no slack in the buffer).
    period: Option<Duration>,
    last: Option<Instant>,
    /// The callback panicked; it isn't called again (ADR-024: the supervisor restarts the engine).
    faulted: bool,
    counters: Arc<Counters>,
}

impl Block {
    pub(crate) fn new(
        callback: Box<dyn AudioCallback>,
        frames: usize,
        late_at: Option<u32>,
        (inputs, outputs): (usize, usize),
        counters: Arc<Counters>,
    ) -> Self {
        Self {
            callback,
            frames,
            input: vec![0.0; frames * inputs],
            output: vec![0.0; frames * outputs],
            period: late_at.map(|rate| Duration::from_secs_f64(frames as f64 / f64::from(rate))),
            last: None,
            faulted: false,
            counters,
        }
    }

    /// Frames per period.
    pub(crate) fn frames(&self) -> usize {
        self.frames
    }

    /// Input channels the callback gets.
    pub(crate) fn inputs(&self) -> usize {
        self.input.len() / self.frames
    }

    /// Output channels the callback fills.
    pub(crate) fn outputs(&self) -> usize {
        self.output.len() / self.frames
    }

    /// Input channel `c`'s plane, to fill before [`Block::run`].
    pub(crate) fn input_mut(&mut self, c: usize) -> &mut [f32] {
        self.input.chunks_exact_mut(self.frames).nth(c).unwrap_or_default()
    }

    /// Output channel `c`'s plane, filled by [`Block::run`].
    pub(crate) fn output(&self, c: usize) -> &[f32] {
        self.output.chunks_exact(self.frames).nth(c).unwrap_or_default()
    }

    /// Calls back once; a late period counts a dropout and a panic outputs silence.
    pub(crate) fn run(&mut self) {
        let now = Instant::now();
        // late: a whole period past when this call was due
        if let Some(period) = self.period
            && self.last.replace(now).is_some_and(|t| now - t > period * 2)
        {
            self.counters.dropouts.fetch_add(1, Relaxed);
        }
        if !self.faulted
            && let (Some(input), Some(mut output)) = (
                Planar::try_new(&mut self.input, self.frames),
                Planar::try_new(&mut self.output, self.frames),
            )
        {
            let callback = &mut self.callback;
            if let Err(payload) =
                crate::denormals::flushed(|| catch_unwind(AssertUnwindSafe(|| callback.process(&input, &mut output))))
            {
                std::mem::forget(payload); // freeing on the audio thread is forbidden; one fault leaks one box
                self.faulted = true;
                self.counters.faults.fetch_add(1, Relaxed);
            }
        }
        if self.faulted {
            self.output.fill(0.0);
        }
    }
}

#[cfg(test)]
#[allow(clippy::float_cmp)]
mod tests {
    use super::*;
    use crate::windows::format::SampleFormat;

    /// Doubles input 0 into every output.
    struct Double;
    impl AudioCallback for Double {
        fn process(&mut self, input: &Planar<'_>, output: &mut Planar<'_>) {
            let i = input.channel(0).unwrap_or_default();
            for o in output.channels_mut() {
                for (o, i) in o.iter_mut().zip(i) {
                    *o = i * 2.0;
                }
            }
        }
    }

    struct Panics;
    impl AudioCallback for Panics {
        fn process(&mut self, _: &Planar<'_>, output: &mut Planar<'_>) {
            output.channels_mut().for_each(|c| c.fill(1.0));
            panic!("a plug-in fell over");
        }
    }

    #[test]
    fn a_period_of_any_size_decodes_calls_back_and_encodes_without_allocating() {
        for n in [64, 480, pf_audio::MAX_BLOCK] {
            let counters = Arc::new(Counters::default());
            let mut block = Block::new(Box::new(Double), n, Some(48_000), (1, 2), counters.clone());
            let fmt = SampleFormat::I16;
            let mut device_in = vec![0u8; n * 2 * fmt.bytes()]; // a stereo capture endpoint
            fmt.encode(&vec![0.25; n], &mut device_in, 2, 0);
            let mut device_out = vec![0u8; n * 2 * fmt.bytes()];
            assert_no_alloc::assert_no_alloc(|| {
                fmt.decode(&device_in, 2, 0, block.input_mut(0));
                block.run();
                for c in 0..2 {
                    fmt.encode(block.output(c), &mut device_out, 2, c);
                }
            });
            let mut back = vec![0.0; n];
            fmt.decode(&device_out, 2, 1, &mut back);
            assert!(back.iter().all(|&x| x == 0.5), "{n} frames");
            assert_eq!(counters.stats(), StreamStats::default());
        }
    }

    #[test]
    fn a_stream_ends_with_why_its_thread_stopped_or_a_reset() {
        let counters = Counters::default();
        assert!(counters.ended().is_none());
        counters.reset.store(true, Relaxed);
        assert!(matches!(counters.ended(), Some(Error::Driver(_))));
        let _ = counters.ended.set(Error::DeviceGone);
        assert!(
            matches!(counters.ended(), Some(Error::DeviceGone)),
            "the thread's own reason first"
        );
    }

    #[test]
    fn a_panic_outputs_silence_counts_a_fault_and_stops_calling_back() {
        let counters = Arc::new(Counters::default());
        let mut block = Block::new(Box::new(Panics), 8, None, (0, 2), counters.clone());
        block.run();
        block.run();
        assert_eq!(block.output(1), [0.0; 8]);
        assert_eq!(counters.stats().faults, 1);
    }

    #[test]
    fn a_late_period_counts_a_dropout() {
        let counters = Arc::new(Counters::default());
        let mut block = Block::new(Box::new(Double), 480, Some(48_000), (1, 1), counters.clone()); // 10 ms
        block.run();
        block.run();
        assert_eq!(counters.stats().dropouts, 0);
        std::thread::sleep(Duration::from_millis(30));
        block.run();
        assert_eq!(counters.stats().dropouts, 1);
    }
}
