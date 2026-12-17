//! The device callback in the engine process: pf-audio's engine, then the call bus and the instrument track out
//! to shared memory and friends' audio in from it, in the same block. ADR-032: nothing here allocates, locks or
//! makes a syscall.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use pf_audio::{AudioCallback, Engine, Planar};
use rtrb::Consumer;

use crate::os::Mapping;
use crate::shm::{FRIEND_RING, FRIENDS, PRIME_FRAMES, Ring, STALL_FRAMES};

/// What the device backend runs.
pub(crate) struct Callback {
    engine: Engine,
    call: Consumer<f32>,
    instrument: Consumer<f32>,
    shared: Arc<Mapping>,
    /// The monitor pair's first output, which friends' audio joins.
    first_output: Arc<AtomicUsize>,
    /// Per friend slot: playing, or waiting for its ring to fill again.
    primed: [bool; FRIENDS],
}

impl Callback {
    pub(crate) fn new(
        engine: Engine,
        [call, instrument]: [Consumer<f32>; 2],
        shared: Arc<Mapping>,
        first_output: Arc<AtomicUsize>,
    ) -> Self {
        Self {
            engine,
            call,
            instrument,
            shared,
            first_output,
            primed: [false; FRIENDS],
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
        forward(&mut self.call, &self.shared.call);
        forward(&mut self.instrument, &self.shared.instrument);

        // Friends' audio onto the monitor pair, each track at its gain, clamped like the monitor itself.
        let first = self.first_output.load(Relaxed);
        let mut pair = output.channels_mut().skip(first);
        let (mut l, mut r) = (pair.next(), pair.next());
        let frames = l.as_ref().map_or(0, |c| c.len());
        for (friend, primed) in self.shared.friends.iter().zip(&mut self.primed) {
            let gain = f32::from_bits(friend.gain.load(Relaxed));
            let mut peak = 0f32;
            play(&friend.ring, primed, 2 * frames, |i, s| {
                peak = peak.max(s.abs());
                let side = if i % 2 == 0 { &mut l } else { &mut r };
                if let Some(x) = side.as_mut().and_then(|c| c.get_mut(i / 2)) {
                    *x = (*x + gain * s).clamp(-1.0, 1.0);
                }
            });
            friend.peak.fetch_max(peak.to_bits(), Relaxed);
        }

        // What the pair played, for voice mode's echo cancelling; nobody reading it just fills it (dropped).
        if let (Some(l), Some(r)) = (&l, &r) {
            self.shared
                .played
                .push_with(2 * frames, |i| if i % 2 == 0 { l[i / 2] } else { r[i / 2] });
        }
    }
}

/// Reads one friend's ring as pf-rtc's `Incoming::read` does: nothing until it holds [`PRIME_FRAMES`], then up
/// to `n` samples; running dry waits for [`PRIME_FRAMES`] again, so one late frame doesn't crackle on and off.
fn play(ring: &Ring<FRIEND_RING>, primed: &mut bool, n: usize, f: impl FnMut(usize, f32)) {
    if ring.available() > 2 * STALL_FRAMES {
        ring.skip_to(2 * PRIME_FRAMES); // missed callbacks, or an engine restarted under it: don't stay late
    }
    *primed |= ring.available() >= 2 * PRIME_FRAMES;
    if !*primed {
        return;
    }
    if ring.pop_with(n, f) < n {
        *primed = false;
    }
}

#[cfg(test)]
#[allow(clippy::float_cmp)] // exact values are the point
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering::Acquire};

    use assert_no_alloc::assert_no_alloc;
    use pf_audio::{AudioCallback, Command, Engine, Graph, InputRoute, Insert, Mix, Planar, Strip};

    use super::Callback;
    use crate::insert::Marked;
    use crate::os::Mapping;
    use crate::shm::PRIME_FRAMES;

    const N: usize = 128;

    fn stereo(frames: usize, l: f32, r: f32) -> Vec<f32> {
        (0..2 * frames).map(|i| if i % 2 == 0 { l } else { r }).collect()
    }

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
        let mut cb = Callback::new(engine, outs, Arc::clone(&shared), Arc::new(AtomicUsize::new(0)));
        let marked = Marked {
            inner: Box::new(Half(Arc::clone(&shared))),
            shared: Arc::clone(&shared),
            id: 7,
        };
        let voice = Strip::new(InputRoute::Mono(0), Mix::default()).with_insert(3, Box::new(marked));
        let guitar = Strip::new(InputRoute::Mono(1), Mix::default()).on_instrument_track();
        let graph = Graph::try_new(vec![voice, guitar]).unwrap();
        assert!(controller.send(Command::Graph(Box::new(graph))).is_ok());
        let (voice, theirs) = (&shared.friends[0], &shared.friends[5]);
        voice.gain.store(1f32.to_bits(), std::sync::atomic::Ordering::Relaxed);
        theirs
            .gain
            .store(0.5f32.to_bits(), std::sync::atomic::Ordering::Relaxed);
        // their voice is primed from the start; their instrument holds less than the prime, so it waits
        assert!(voice.ring.push(&stereo(PRIME_FRAMES, 0.25, -0.5)));
        assert!(theirs.ring.push(&stereo(PRIME_FRAMES - 1, 0.5, 0.5)));

        let mut input = [vec![0.5_f32; N], vec![0.8_f32; N]].concat();
        let mut output = vec![0.0_f32; 2 * N];
        let mut block = |cb: &mut Callback, output: &mut Vec<f32>| {
            output.fill(0.0);
            assert_no_alloc(|| {
                let input = Planar::try_new(&mut input, N).unwrap();
                let mut output = Planar::try_new(output, N).unwrap();
                cb.process(&input, &mut output);
            });
        };
        for _ in 0..4 {
            assert!(voice.ring.push(&stereo(N, 0.25, -0.5)));
            block(&mut cb, &mut output);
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
            instrument[2 * N..].iter().all(|&s| s == 0.8),
            "{:?}",
            &instrument[2 * N..2 * N + 4]
        );
        // the monitor is off, so the output pair is the voice alone, left and right; the played ring has it too
        assert!(output[..N].iter().all(|&s| s == 0.25));
        assert!(output[N..].iter().all(|&s| s == -0.5));
        let mut played = vec![0.0; 2 * N];
        assert_eq!(shared.played.available(), 4 * 2 * N);
        shared.played.pop_with(3 * 2 * N, |_, _| {});
        shared.played.pop(&mut played);
        assert_eq!(&played[..4], &[0.25, -0.5, 0.25, -0.5]);
        assert_eq!(
            f32::from_bits(voice.peak.swap(0, std::sync::atomic::Ordering::Relaxed)),
            0.5
        );
        assert_eq!(theirs.ring.available(), 2 * (PRIME_FRAMES - 1));

        // one frame more primes their instrument: it plays at its half gain beside the voice
        assert!(theirs.ring.push(&stereo(1, 0.5, 0.5)));
        block(&mut cb, &mut output);
        assert!(output[..N].iter().all(|&s| s == 0.25 + 0.25));
        // the voice runs dry inside a block: the rest is silence, and a frame alone doesn't restart it
        theirs.gain.store(0, std::sync::atomic::Ordering::Relaxed);
        while voice.ring.available() >= 2 * N {
            block(&mut cb, &mut output);
        }
        let left = voice.ring.available() / 2;
        assert!(left > 0);
        block(&mut cb, &mut output);
        assert_eq!(output[left - 1], 0.25);
        assert!(output[left..N].iter().all(|&s| s == 0.0));
        assert!(voice.ring.push(&stereo(1, 0.25, -0.5)));
        block(&mut cb, &mut output);
        assert!(output.iter().all(|&s| s == 0.0));
        assert_eq!(voice.ring.available(), 2);

        // a stall's backlog is skipped back to the prime at once, then played on
        assert!(voice.ring.push(&stereo(crate::shm::STALL_FRAMES + 100, 0.25, -0.5)));
        block(&mut cb, &mut output);
        assert_eq!(voice.ring.available(), 2 * (PRIME_FRAMES - N));
        assert!(output[..N].iter().all(|&s| s == 0.25));
    }
}
