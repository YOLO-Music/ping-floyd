//! The device callback in the engine process: pf-audio's engine, then the call bus and the instrument track out
//! to shared memory and friends' audio in from it, in the same block. ADR-032: nothing here allocates, locks or
//! makes a syscall.

use std::sync::Arc;
use std::sync::atomic::{
    AtomicU64, AtomicUsize,
    Ordering::{Acquire, Relaxed, Release},
};

use pf_audio::{AudioCallback, Engine, Planar};
use rtrb::Consumer;

use crate::os::Mapping;
use crate::shm::Ring;

/// Friends' audio queued past this (100 ms, interleaved stereo) is a backlog: the app fell behind or an engine
/// restarted under it.
const FRIENDS_MAX: usize = 2 * 4_800;
/// What's kept of a backlog: 20 ms, the call's jitter target.
const FRIENDS_KEEP: usize = 2 * 960;

/// The round trip's impulse: one sample at −6 dBFS.
const IMPULSE: f32 = 0.5;
/// What counts as it coming back on the input: half of it.
const FOUND: f32 = IMPULSE / 2.0;
/// No click back within this many frames (a second at 48 kHz): nothing's looped.
const GIVE_UP: u64 = 48_000;
/// [`Probe::answer`] while nothing's waiting to be read.
pub(crate) const IDLE: u64 = u64::MAX;
/// [`Probe::answer`] when no click came back.
pub(crate) const NONE_BACK: u64 = u64::MAX - 1;

/// The measured round trip (#934), shared by the host and the callback: an impulse out on one channel, found
/// again on an input, counted in frames on the device's own clock, so driver hints play no part.
pub(crate) struct Probe {
    /// 0: nothing asked. Else the output channel + 1 in the high half, the input + 1 in the low half; the
    /// callback takes it when it sends the impulse.
    pub(crate) ask: AtomicU64,
    /// The answer in frames, [`NONE_BACK`], or [`IDLE`].
    pub(crate) answer: AtomicU64,
}

impl Default for Probe {
    fn default() -> Self {
        Self {
            ask: AtomicU64::new(0),
            answer: AtomicU64::new(IDLE),
        }
    }
}

impl Probe {
    /// Asks for one measurement.
    pub(crate) fn ask(&self, output: usize, input: usize) {
        self.answer.store(IDLE, Relaxed);
        let ask = ((output as u64 + 1) << 32) | (input as u64 + 1);
        self.ask.store(ask, Release);
    }
}

/// What the device backend runs.
pub(crate) struct Callback {
    engine: Engine,
    call: Consumer<f32>,
    instrument: Consumer<f32>,
    shared: Arc<Mapping>,
    /// The monitor pair's first output, which friends' audio joins.
    first_output: Arc<AtomicUsize>,
    probe: Arc<Probe>,
    /// Frames since the device opened: the round trip's clock.
    clock: u64,
    /// The impulse in flight: when it went out, and the input it's looked for on.
    sent: Option<(u64, usize)>,
}

impl Callback {
    pub(crate) fn new(
        engine: Engine,
        [call, instrument]: [Consumer<f32>; 2],
        shared: Arc<Mapping>,
        first_output: Arc<AtomicUsize>,
        probe: Arc<Probe>,
    ) -> Self {
        Self {
            engine,
            call,
            instrument,
            shared,
            first_output,
            probe,
            clock: 0,
            sent: None,
        }
    }
}

/// Everything waiting in `from`, on to `to`: no added latency.
fn forward(from: &mut Consumer<f32>, to: &Ring) {
    if let Ok(chunk) = from.read_chunk(from.slots()) {
        let (a, b) = chunk.as_slices();
        to.push_parts([a, b]); // a full ring counts its drop
        chunk.commit_all();
    }
}

impl AudioCallback for Callback {
    fn process(&mut self, input: &Planar<'_>, output: &mut Planar<'_>) {
        self.shared.blocks.fetch_add(1, Relaxed);
        self.engine.process(input, output);
        self.round_trip(input, output);
        forward(&mut self.call, &self.shared.call);
        forward(&mut self.instrument, &self.shared.instrument);

        // Friends' audio onto the monitor pair, clamped like the monitor itself.
        let friends = &self.shared.friends;
        if friends.available() > FRIENDS_MAX {
            friends.skip_to(FRIENDS_KEEP);
        }
        let first = self.first_output.load(Relaxed);
        let mut pair = output.channels_mut().skip(first);
        let (mut l, mut r) = (pair.next(), pair.next());
        let frames = l.as_ref().map_or(0, |c| c.len());
        friends.pop_with(2 * frames, |i, s| {
            let side = if i % 2 == 0 { &mut l } else { &mut r };
            if let Some(x) = side.as_mut().and_then(|c| c.get_mut(i / 2)) {
                *x = (*x + s).clamp(-1.0, 1.0);
            }
        });
    }
}

impl Callback {
    /// Sends an asked-for impulse, or looks for the one in flight on its input; then counts the block.
    fn round_trip(&mut self, input: &Planar<'_>, output: &mut Planar<'_>) {
        let frames = output.frames() as u64;
        if let Some((at, ch)) = self.sent {
            let back = input.channel(ch).and_then(|c| c.iter().position(|x| x.abs() >= FOUND));
            if let Some(i) = back {
                self.probe.answer.store(self.clock + i as u64 - at, Release);
                self.sent = None;
            } else if self.clock + frames - at > GIVE_UP {
                self.probe.answer.store(NONE_BACK, Release);
                self.sent = None;
            }
        } else if self.probe.ask.load(Relaxed) != 0 {
            let ask = self.probe.ask.swap(0, Acquire);
            let (out, inp) = ((ask >> 32) as usize, (ask & 0xffff_ffff) as usize);
            match output.channel_mut(out.wrapping_sub(1)).and_then(|c| c.first_mut()) {
                Some(x) if inp > 0 => {
                    *x = IMPULSE;
                    self.sent = Some((self.clock, inp - 1));
                }
                _ => self.probe.answer.store(NONE_BACK, Release),
            }
        }
        self.clock += frames;
    }
}
#[cfg(test)]
#[allow(clippy::float_cmp)] // exact values are the point
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering::Acquire};

    use assert_no_alloc::assert_no_alloc;
    use pf_audio::{AudioCallback, Command, Engine, Graph, InputRoute, Insert, Mix, Planar, Strip};

    use super::{Callback, FRIENDS_KEEP, FRIENDS_MAX, IDLE, NONE_BACK, Probe};
    use crate::insert::Marked;
    use crate::os::Mapping;

    const N: usize = 128;

    /// Halves the signal, and checks the crash marker names it while it runs.
    struct Half(Arc<Mapping>);

    impl Insert for Half {
        fn process(&mut self, audio: &mut Planar<'_>) {
            assert_eq!(self.0.running.load(Acquire), 7);
            for c in audio.channels_mut() {
                for s in c.iter_mut() {
                    *s *= 0.5;
                }
            }
        }

        fn set_bypass(&mut self, _: bool) {}
    }

    #[test]
    fn the_callback_feeds_shared_memory_through_a_marked_insert_without_allocating() {
        let (_, shared) = crate::os::create_fresh().unwrap();
        let shared = Arc::new(shared);
        let (engine, mut controller) = Engine::new();
        let outs = [controller.take_call_out(), controller.take_instrument_out()];
        let mut cb = Callback::new(
            engine,
            outs,
            Arc::clone(&shared),
            Arc::new(AtomicUsize::new(0)),
            Arc::default(),
        );
        let marked = Marked {
            inner: Box::new(Half(Arc::clone(&shared))),
            shared: Arc::clone(&shared),
            id: 7,
        };
        let voice = Strip::new(InputRoute::Mono(0), Mix::default()).with_insert(3, Box::new(marked));
        let guitar = Strip::new(InputRoute::Mono(1), Mix::default()).on_instrument_track();
        let graph = Graph::try_new(vec![voice, guitar]).unwrap();
        assert!(controller.send(Command::Graph(Box::new(graph))).is_ok());
        let friends: Vec<f32> = (0..2 * N).map(|i| if i % 2 == 0 { 0.25 } else { -0.5 }).collect();

        let mut input = [vec![0.5_f32; N], vec![0.4_f32; N]].concat();
        let mut output = vec![0.0_f32; 2 * N];
        for _ in 0..4 {
            assert!(shared.friends.push(&friends));
            output.fill(0.0);
            assert_no_alloc(|| {
                let input = Planar::try_new(&mut input, N).unwrap();
                let mut output = Planar::try_new(&mut output, N).unwrap();
                cb.process(&input, &mut output);
            });
        }
        controller.collect_garbage();
        assert_eq!(
            shared.running.load(Acquire),
            0,
            "the marker is cleared after the insert"
        );
        assert_eq!(shared.blocks.load(Acquire), 4);

        // every block, stereo, each strip on its own track once its send has glided up
        let mut call = vec![0.0; 4 * 2 * N];
        assert_eq!(shared.call.pop(&mut call), call.len());
        assert!(
            call[2 * N..].iter().all(|&s| s == 0.25),
            "{:?}",
            &call[2 * N..2 * N + 4]
        );
        let mut instrument = vec![0.0; 4 * 2 * N];
        assert_eq!(shared.instrument.pop(&mut instrument), instrument.len());
        assert!(
            instrument[2 * N..].iter().all(|&s| s == 0.4),
            "{:?}",
            &instrument[2 * N..2 * N + 4]
        );
        // the monitor is off, so the output pair is friends' audio alone, left and right
        assert!(output[..N].iter().all(|&s| s == 0.25));
        assert!(output[N..].iter().all(|&s| s == -0.5));
        assert_eq!(shared.friends.available(), 0);
    }

    #[test]
    fn a_friends_backlog_is_dropped_down_to_the_jitter_target() {
        let (_, shared) = crate::os::create_fresh().unwrap();
        let shared = Arc::new(shared);
        let (engine, mut controller) = Engine::new();
        let outs = [controller.take_call_out(), controller.take_instrument_out()];
        let mut cb = Callback::new(
            engine,
            outs,
            Arc::clone(&shared),
            Arc::new(AtomicUsize::new(0)),
            Arc::default(),
        );
        assert!(shared.friends.push(&vec![0.1; FRIENDS_MAX + 2 * N + 64]));
        let (mut input, mut output) = (vec![0.0_f32; 2 * N], vec![0.0_f32; 2 * N]);
        let input = Planar::try_new(&mut input, N).unwrap();
        let mut output = Planar::try_new(&mut output, N).unwrap();
        assert_no_alloc(|| cb.process(&input, &mut output));
        assert_eq!(shared.friends.available(), FRIENDS_KEEP - 2 * N);
    }

    /// Runs `blocks` blocks with output 0 fed back to input 1 `delay` frames later; the probe's answer.
    fn measure(delay: usize, blocks: usize, input: usize) -> u64 {
        let (_, shared) = crate::os::create_fresh().unwrap();
        let (engine, mut controller) = Engine::new();
        let outs = [controller.take_call_out(), controller.take_instrument_out()];
        let probe = std::sync::Arc::new(Probe::default());
        let mut cb = Callback::new(
            engine,
            outs,
            Arc::new(shared),
            Arc::new(AtomicUsize::new(0)),
            Arc::clone(&probe),
        );
        probe.ask(0, input);
        let mut line = vec![0.0_f32; delay + blocks * N]; // what output 0 played, by frame
        for k in 0..blocks {
            let mut input = vec![0.0_f32; 2 * N];
            for (i, x) in input[N..].iter_mut().enumerate() {
                *x = (k * N + i).checked_sub(delay).map_or(0.0, |t| line[t]);
            }
            let mut output = vec![0.0_f32; 2 * N];
            assert_no_alloc(|| {
                let input = Planar::try_new(&mut input, N).unwrap();
                let mut output = Planar::try_new(&mut output, N).unwrap();
                cb.process(&input, &mut output);
            });
            line[k * N..(k + 1) * N].copy_from_slice(&output[..N]);
        }
        probe.answer.load(Acquire)
    }

    #[test]
    fn the_round_trip_is_counted_in_frames_on_the_device_clock() {
        assert_eq!(measure(N + 37, 4, 1), (N + 37) as u64);
        assert_eq!(measure(3 * N, 5, 1), 3 * N as u64, "a block boundary");
        assert_eq!(measure(N, 1, 1), IDLE, "still in flight");
        // nothing looped to input 0: given up after a second
        assert_eq!(measure(N, 48_000 / N + 2, 0), NONE_BACK);
    }
}
