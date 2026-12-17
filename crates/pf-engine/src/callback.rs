//! The device callback in the engine process: pf-audio's engine, then the call bus and the instrument track out
//! to shared memory and friends' audio in from it, in the same block. ADR-032: nothing here allocates, locks or
//! makes a syscall.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use pf_audio::{AudioCallback, Engine, Planar};
use rtrb::Consumer;

use crate::os::Mapping;
use crate::shm::Ring;

/// Friends' audio queued past this (100 ms, interleaved stereo) is a backlog: the app fell behind or an engine
/// restarted under it.
const FRIENDS_MAX: usize = 2 * 4_800;
/// What's kept of a backlog: 20 ms, the call's jitter target.
const FRIENDS_KEEP: usize = 2 * 960;

/// What the device backend runs.
pub(crate) struct Callback {
    engine: Engine,
    call: Consumer<f32>,
    instrument: Consumer<f32>,
    shared: Arc<Mapping>,
    /// The monitor pair's first output, which friends' audio joins.
    first_output: Arc<AtomicUsize>,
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

#[cfg(test)]
#[allow(clippy::float_cmp)] // exact values are the point
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering::Acquire};

    use assert_no_alloc::assert_no_alloc;
    use pf_audio::{AudioCallback, Command, Engine, Graph, InputRoute, Insert, Mix, Planar, Strip};

    use super::{Callback, FRIENDS_KEEP, FRIENDS_MAX};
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
        let friends: Vec<f32> = (0..2 * N).map(|i| if i % 2 == 0 { 0.25 } else { -0.5 }).collect();

        // under 0.5, where the bus's soft clip passes samples bit-exact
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
        let mut cb = Callback::new(engine, outs, Arc::clone(&shared), Arc::new(AtomicUsize::new(0)));
        assert!(shared.friends.push(&vec![0.1; FRIENDS_MAX + 2 * N + 64]));
        let (mut input, mut output) = (vec![0.0_f32; 2 * N], vec![0.0_f32; 2 * N]);
        let input = Planar::try_new(&mut input, N).unwrap();
        let mut output = Planar::try_new(&mut output, N).unwrap();
        assert_no_alloc(|| cb.process(&input, &mut output));
        assert_eq!(shared.friends.available(), FRIENDS_KEEP - 2 * N);
    }
}
