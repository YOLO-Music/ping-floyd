//! The device callback in the engine process: pf-audio's engine, then the call bus out to shared memory and
//! friends' audio in from it, in the same block. ADR-032: nothing here allocates, locks or makes a syscall.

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
    shared: Arc<Mapping>,
    /// The monitor pair's first output, which friends' audio joins.
    first_output: Arc<AtomicUsize>,
    /// Per friend slot: playing, or waiting for its ring to fill again.
    primed: [bool; FRIENDS],
}

impl Callback {
    pub(crate) fn new(
        engine: Engine,
        call: Consumer<f32>,
        shared: Arc<Mapping>,
        first_output: Arc<AtomicUsize>,
    ) -> Self {
        Self {
            engine,
            call,
            shared,
            first_output,
            primed: [false; FRIENDS],
        }
    }
}

impl AudioCallback for Callback {
    fn process(&mut self, input: &Planar<'_>, output: &mut Planar<'_>) {
        self.engine.process(input, output);

        // The call bus, as the engine just wrote it, straight on to the app: no added latency.
        if let Ok(chunk) = self.call.read_chunk(self.call.slots()) {
            let (a, b) = chunk.as_slices();
            self.shared.call.push_parts([a, b]); // a full ring counts its drop
            chunk.commit_all();
        }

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
    let mut available = ring.available();
    if available > 2 * STALL_FRAMES {
        available -= ring.pop_with(available - 2 * PRIME_FRAMES, |_, _| {}); // missed callbacks: don't stay late
    }
    *primed |= available >= 2 * PRIME_FRAMES;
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
    use std::sync::atomic::AtomicUsize;

    use assert_no_alloc::assert_no_alloc;
    use pf_audio::{AudioCallback, Command, Engine, Graph, InputRoute, Mix, Planar, Strip};

    use super::Callback;
    use crate::os::Mapping;
    use crate::shm::PRIME_FRAMES;

    const N: usize = 128;

    fn stereo(frames: usize, l: f32, r: f32) -> Vec<f32> {
        (0..2 * frames).map(|i| if i % 2 == 0 { l } else { r }).collect()
    }

    #[test]
    fn the_callback_feeds_shared_memory_without_allocating() {
        let shared = Arc::new(Mapping::create(&crate::os::unique_name()).unwrap());
        let (engine, mut controller) = Engine::new();
        let call = controller.take_call_out();
        let mut cb = Callback::new(engine, call, Arc::clone(&shared), Arc::new(AtomicUsize::new(0)));
        let graph = Graph::try_new(vec![Strip::new(InputRoute::Mono(0), Mix::default())]).unwrap();
        assert!(controller.send(Command::Graph(Box::new(graph))).is_ok());
        let (voice, instrument) = (&shared.friends[0], &shared.friends[5]);
        voice.gain.store(1f32.to_bits(), std::sync::atomic::Ordering::Relaxed);
        instrument
            .gain
            .store(0.5f32.to_bits(), std::sync::atomic::Ordering::Relaxed);
        // the voice is primed from the start; the instrument holds less than the prime, so it waits
        assert!(voice.ring.push(&stereo(PRIME_FRAMES, 0.25, -0.5)));
        assert!(instrument.ring.push(&stereo(PRIME_FRAMES - 1, 0.5, 0.5)));

        let mut input = vec![0.5_f32; 2 * N];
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

        // the call bus: every block, stereo, the strip's 0.5 input once its send has glided up
        assert_eq!(shared.call.available(), 4 * 2 * N);
        let mut call = vec![0.0; 4 * 2 * N];
        assert_eq!(shared.call.pop(&mut call), call.len());
        assert!(call[2 * N..].iter().all(|&s| s == 0.5), "{:?}", &call[2 * N..2 * N + 4]);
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
        assert_eq!(instrument.ring.available(), 2 * (PRIME_FRAMES - 1));

        // one frame more primes the instrument: it plays at its half gain beside the voice
        assert!(instrument.ring.push(&stereo(1, 0.5, 0.5)));
        block(&mut cb, &mut output);
        assert!(output[..N].iter().all(|&s| s == 0.25 + 0.25));
        // the voice runs dry inside a block: the rest is silence, and a frame alone doesn't restart it
        instrument.gain.store(0, std::sync::atomic::Ordering::Relaxed);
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
