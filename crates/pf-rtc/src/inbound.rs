//! A friend's received audio onto the engine's clock (ADR-013, ADR-014).
//!
//! WebRTC hands over 10 ms frames on its own timer; the engine pulls per device callback on the sound card's
//! clock. An SPSC ring sits between them, held near [`TARGET`] by steering a resampler's ratio from how full it
//! is, like today's app-audio.js worklet (there: 20 ms, ±0.2%). The ring is a [`Sink`]: in-process [`ring`],
//! or pf-engine's shared memory (#947), whose reader should prime and fall silent as [`Incoming::read`] does.

use rtrb::{Consumer, Producer, RingBuffer};

use crate::audio::Sink;
use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Adjustable, Async, FixedAsync, PolynomialDegree, Resampler};

use crate::Error;
use crate::frame::{CHANNELS, FRAME, SAMPLES};

/// Frames the ring is held at: one 10 ms frame plus the WebRTC timer's jitter. Measured with `tests/latency.rs`
/// (5 runs, 2.5 min, Windows, localhost): never dry, and the lowest fill seen just before a read was 259 frames,
/// so the jitter took up to 461 of these 720; lower it only with a measurement that says so.
pub const TARGET: usize = 720;
/// Past this many frames the ring is a stall's backlog (100 ms): the writer drops new frames, and the reader skips
/// back to [`TARGET`] at once, as today's worklet does, rather than staying late while the steering drains it.
pub const STALL: usize = 4_800;
const MAX: usize = STALL;
/// How far the steering may move the rate: ±0.2%, as today.
const STEER: f64 = 0.002;
/// Frames off the target at which the steering is at its full ±0.2% (today's worklet: 240).
const SPAN: f64 = 240.0;
/// How quickly the fill estimate follows the ring (per 10 ms frame); smooths the bursty fill.
const SMOOTH: f64 = 0.05;

/// The engine's side, for its real-time callback: no allocating, locking or blocking.
pub struct Incoming {
    ring: Consumer<f32>,
    primed: bool,
}

/// WebRTC's side: each received 10 ms frame goes in through the steered resampler.
pub struct Inbound {
    ring: Box<dyn Sink>,
    resampler: Async<f32>,
    input: Vec<f32>,
    output: Vec<f32>,
    fill: f64,
    dropped: u64,
}

/// An in-process ring for one received track: its [`Sink`] end for [`Inbound::new`], its engine end.
pub fn ring() -> (Producer<f32>, Incoming) {
    let (ring, consumer) = RingBuffer::new(RING);
    (
        ring,
        Incoming {
            ring: consumer,
            primed: false,
        },
    )
}

/// Samples a received track's ring should hold: twice the stall limit.
pub const RING: usize = 2 * MAX * CHANNELS;

impl Inbound {
    /// Steers one received track into `ring`.
    pub fn new(ring: Box<dyn Sink>) -> Result<Self, Error> {
        let resampler = Async::new_poly(
            1.0,
            1.0 + 4.0 * STEER,
            PolynomialDegree::Cubic,
            FRAME,
            CHANNELS,
            FixedAsync::Input,
        )
        .map_err(|e| Error::Resampler(e.to_string()))?;
        let output = vec![0.0; resampler.output_frames_max() * CHANNELS];
        Ok(Self {
            ring,
            resampler,
            input: vec![0.0; SAMPLES],
            output,
            fill: TARGET as f64,
            dropped: 0,
        })
    }

    /// One received frame: 10 ms of interleaved stereo at 48 kHz. Anything else is dropped (WebRTC is asked for
    /// exactly that). Runs on a WebRTC or runtime thread, never the audio thread.
    pub fn push(&mut self, frame: &[i16]) {
        if frame.len() != SAMPLES {
            self.dropped += 1;
            return;
        }
        let filled = self.ring.filled();
        if filled > MAX * CHANNELS {
            self.dropped += 1; // the engine stalled or stopped pulling: let it catch up
            return;
        }
        self.fill += SMOOTH * ((filled / CHANNELS) as f64 - self.fill);
        // emptier than the target: make a little more (ratio > 1), fuller: a little less
        let error = ((TARGET as f64 - self.fill) / SPAN).clamp(-1.0, 1.0);
        let _ = self.resampler.set_resample_ratio_relative(1.0 + STEER * error, true);
        for (i, s) in self.input.iter_mut().zip(frame) {
            *i = f32::from(*s) / 32768.0;
        }
        let max = self.resampler.output_frames_max();
        let (Ok(input), Ok(mut output)) = (
            InterleavedSlice::new(&self.input[..], CHANNELS, FRAME),
            InterleavedSlice::new_mut(&mut self.output[..], CHANNELS, max),
        ) else {
            return;
        };
        let Ok((_, frames)) = self.resampler.process_into_buffer(&input, &mut output, None) else {
            self.dropped += 1;
            return;
        };
        let samples = &self.output[..frames * CHANNELS];
        if !self.ring.write(samples) {
            self.dropped += 1;
        }
    }

    /// Frames dropped so far: malformed, or arriving while the ring held a stall's backlog.
    pub fn dropped(&self) -> u64 {
        self.dropped
    }
}

impl Incoming {
    /// Fills `out` (interleaved stereo) with the friend's audio, or silence while there's none.
    /// After running dry it waits for [`TARGET`] again, so one late frame doesn't crackle on and off.
    /// A backlog past [`STALL`] (the engine missed callbacks) is skipped down to [`TARGET`] first.
    pub fn read(&mut self, out: &mut [f32]) {
        let mut available = self.ring.slots();
        if available > MAX * CHANNELS {
            let skip = available - TARGET * CHANNELS;
            if let Ok(chunk) = self.ring.read_chunk(skip) {
                chunk.commit_all();
                available -= skip;
            }
        }
        if !self.primed && available >= TARGET * CHANNELS {
            self.primed = true;
        }
        let take = if self.primed { available.min(out.len()) } else { 0 };
        let (got, rest) = out.split_at_mut(take);
        if let Ok(chunk) = self.ring.read_chunk(take) {
            let (a, b) = chunk.as_slices();
            got[..a.len()].copy_from_slice(a);
            got[a.len()..].copy_from_slice(b);
            chunk.commit_all();
        }
        if !rest.is_empty() {
            rest.fill(0.0);
            self.primed = false;
        }
    }

    /// Frames waiting.
    pub fn frames(&self) -> usize {
        self.ring.slots() / CHANNELS
    }
}

#[cfg(test)]
mod tests {
    use super::{CHANNELS, FRAME, Inbound, MAX, SAMPLES, TARGET, ring};

    /// Two simulated minutes with WebRTC's clock `drift` off the sound card's: after priming the engine never runs
    /// dry and the ring ends near its target (today's host.test.js checks its worklet at ±0.1% the same way).
    fn holds_against(drift: f64) {
        let (sink, mut incoming) = ring();
        let mut inbound = Inbound::new(Box::new(sink)).unwrap();
        let frame = [1000i16; SAMPLES];
        let mut out = [0f32; 128 * CHANNELS];
        let block = 128.0 / 48_000.0;
        let period = FRAME as f64 / 48_000.0 / (1.0 + drift);
        let (mut now, mut next, mut dry, mut started) = (0.0, 0.0, 0, false);
        while now < 120.0 {
            while next <= now {
                inbound.push(&frame);
                next += period;
            }
            assert_no_alloc::assert_no_alloc(|| incoming.read(&mut out));
            if started && out[out.len() - 1] == 0.0 {
                dry += 1;
            }
            started |= out[0] != 0.0;
            now += block;
        }
        assert!(started);
        assert_eq!(dry, 0, "ran dry at drift {drift}");
        assert_eq!(inbound.dropped(), 0);
        let frames = incoming.frames();
        assert!(
            frames < TARGET + FRAME + 128 && frames + FRAME > TARGET / 2,
            "{frames} frames waiting at drift {drift}"
        );
    }

    #[test]
    fn steers_to_the_engine_clock() {
        holds_against(0.001);
        holds_against(-0.001);
        holds_against(0.0);
    }

    #[test]
    fn a_stall_drops_new_frames_and_bad_frames_are_counted() {
        let (sink, mut incoming) = ring();
        let mut inbound = Inbound::new(Box::new(sink)).unwrap();
        for _ in 0..2 * MAX / FRAME {
            inbound.push(&[1i16; SAMPLES]);
        }
        assert!(incoming.frames() <= MAX + FRAME);
        let stalled = inbound.dropped();
        assert!(stalled > 0);
        inbound.push(&[0i16; 10]);
        assert_eq!(inbound.dropped(), stalled + 1, "the short frame is counted");
        let mut out = vec![0f32; 2 * MAX * CHANNELS];
        incoming.read(&mut out); // skips to the target, plays it, then silence
        assert_eq!(incoming.frames(), 0);
        assert!(out[..TARGET * CHANNELS - 8].iter().all(|s| *s != 0.0));
        assert_eq!(out[out.len() - 1], 0.0);
    }

    /// The #951 review's case: the engine misses 300 ms of callbacks, then reads normally. The call must be back
    /// near its target at once, not about 80 ms late for the 40 s the steering alone would take.
    #[test]
    fn a_stall_does_not_leave_the_call_late() {
        let (sink, mut incoming) = ring();
        let mut inbound = Inbound::new(Box::new(sink)).unwrap();
        let frame = [1000i16; SAMPLES];
        let mut out = [0f32; 128 * CHANNELS];
        let block = 128.0 / 48_000.0;
        let period = FRAME as f64 / 48_000.0;
        let (mut now, mut next) = (0.0, 0.0);
        let mut worst_after = 0;
        while now < 7.0 {
            while next <= now {
                inbound.push(&frame);
                next += period;
            }
            let stalled = (0.3..0.6).contains(&now);
            if !stalled {
                incoming.read(&mut out);
            }
            if now > 0.7 {
                worst_after = worst_after.max(incoming.frames());
            }
            now += block;
        }
        assert!(
            worst_after < TARGET + FRAME + 128,
            "{worst_after} frames still queued after the stall"
        );
    }
}
