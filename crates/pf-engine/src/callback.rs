//! The device callback in the engine process: pf-audio's engine, then the call bus and the instrument track out
//! to shared memory and friends' audio in from it, in the same block. ADR-032: nothing here allocates, locks or
//! makes a syscall.

use std::sync::Arc;
use std::sync::atomic::{
    AtomicU64, AtomicUsize,
    Ordering::{Acquire, Relaxed, Release},
};

use pf_audio::{AudioCallback, Engine, MAX_BLOCK, Planar};
use rtrb::Consumer;

use crate::jam::{Player, STEM_BASE, STEM_FRAMES, STEMS};
use crate::os::Mapping;
use crate::shm::{FRIEND_RING, FRIENDS, OFF, PLAY, PRIME_FRAMES, Ring, STALL_FRAMES};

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
    /// Per friend slot: playing, or waiting for its ring to fill again.
    primed: [bool; FRIENDS],
    probe: Arc<Probe>,
    /// Frames since the device opened: the round trip's clock.
    clock: u64,
    /// The impulse in flight: when it went out, and the input it's looked for on.
    sent: Option<(u64, usize)>,
    /// The jam song and its transport (`None` in tests that don't play one).
    jam: Option<Player>,
    /// Our own monitor, set aside while friends and the jam are mixed (left, then right; [`MAX_BLOCK`] each).
    own: Box<[f32]>,
    /// The song's pair for a block (rendered before the strips), its stems after the inputs, the (frames, inputs)
    /// their silent channels were laid out for, and the playhead it left.
    jam_pair: Box<[f32]>,
    ins: Box<[f32]>,
    laid: (usize, usize),
    jam_played: (u64, bool),
    /// The backing track (`None` in tests that don't play one).
    backing: Option<crate::backing::Player>,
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
            primed: [false; FRIENDS],
            probe,
            clock: 0,
            sent: None,
            jam: None,
            own: vec![0.0; 2 * MAX_BLOCK].into_boxed_slice(),
            jam_pair: Box::default(),
            ins: Box::default(),
            laid: (0, 0),
            jam_played: (0, false),
            backing: None,
        }
    }

    /// Plays the backing track too.
    pub(crate) fn with_backing(mut self, player: crate::backing::Player) -> Self {
        self.backing = Some(player);
        self
    }

    /// Plays the jam song too.
    pub(crate) fn with_jam(mut self, player: Player) -> Self {
        self.jam = Some(player);
        self.jam_pair = vec![0.0; 2 * STEM_FRAMES].into_boxed_slice();
        self.ins = vec![0.0; (STEM_BASE + 2 * STEMS) * STEM_FRAMES].into_boxed_slice();
        self
    }
}

/// Renders a block of the song before the strips: its pair into `pair`, and when it has stems, the inputs then
/// the stems into `ins` (`laid`: the layout its silent channels were cleared for), returned as the strips' input.
fn jam_first<'a>(
    jam: &mut Player,
    pair: &mut [f32],
    ins: &'a mut [f32],
    laid: &mut (usize, usize),
    input: &Planar<'_>,
    block: usize,
) -> ((u64, bool), Option<Planar<'a>>) {
    let pair = &mut pair[..2 * block];
    pair.fill(0.0);
    let (l, r) = pair.split_at_mut(block);
    if !jam.has_stems() {
        return (jam.render(Some(l), Some(r), None, block), None);
    }
    let mine = input.channels().min(STEM_BASE);
    let buf = &mut ins[..(STEM_BASE + 2 * STEMS) * block];
    if *laid != (block, mine) {
        buf.fill(0.0); // nothing else writes the channels between the inputs and the stems
        *laid = (block, mine);
    }
    for c in 0..mine {
        if let Some(from) = input.channel(c) {
            buf[c * block..(c + 1) * block].copy_from_slice(from);
        }
    }
    let (_, stems) = buf.split_at_mut(STEM_BASE * block);
    let played = jam.render(Some(l), Some(r), Some(stems), block);
    (played, Planar::try_new(buf, block))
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
    #[allow(clippy::too_many_lines, reason = "one block's order, read top to bottom")]
    fn process(&mut self, input: &Planar<'_>, output: &mut Planar<'_>) {
        self.shared.blocks.fetch_add(1, Relaxed);
        // a take's taps start and end on this block's edge, with the transport's messages
        let mut tapping = false;
        if let Some(jam) = &mut self.jam {
            let (taps, on) = jam.begin();
            if let Some(mut taps) = taps {
                self.engine.swap_taps(&mut taps);
                jam.give_back(taps);
            }
            tapping = on;
        }
        self.engine.set_tapping(tapping);
        let block = output.frames();
        // The song first, its stems laid after the inputs for their strips (Mix mode); a longer block plays it on
        // the pair below, as before.
        let early = block <= STEM_FRAMES && self.jam.is_some();
        let mut stems = None;
        if let Some(jam) = self.jam.as_mut().filter(|_| early) {
            let (played, s) = jam_first(jam, &mut self.jam_pair, &mut self.ins, &mut self.laid, input, block);
            self.jam_played = played;
            stems = s;
        }
        self.engine.process(stems.as_ref().unwrap_or(input), output);
        self.round_trip(input, output);
        forward(&mut self.call, &self.shared.call);
        forward(&mut self.instrument, &self.shared.instrument);

        // Friends' audio and the jam song onto the monitor pair, a piece at a time. Each piece's own monitor is set
        // aside first, so the played ring (voice mode's echo reference) holds only what isn't our input: with Hear
        // yourself on, the canceller took our own voice out of what friends got (#1109).
        let first = self.first_output.load(Relaxed);
        let mut pair = output.channels_mut().skip(first);
        let (mut l, mut r) = (pair.next(), pair.next());
        let mut at = 0;
        while at < block {
            let n = (block - at).min(MAX_BLOCK);
            let mut pl = l.as_deref_mut().map(|c| &mut c[at..at + n]);
            let mut pr = r.as_deref_mut().map(|c| &mut c[at..at + n]);
            let (own_l, own_r) = self.own[..2 * n].split_at_mut(n);
            for (side, own) in [(&mut pl, &mut *own_l), (&mut pr, &mut *own_r)] {
                own.fill(0.0);
                if let Some(c) = side {
                    own.copy_from_slice(c);
                    c.fill(0.0);
                }
            }
            let frames = pl.as_ref().map_or(0, |c| c.len());
            for (friend, primed) in self.shared.friends.iter().zip(&mut self.primed) {
                let gain = f32::from_bits(friend.gain.load(Relaxed));
                let mut peak = 0f32;
                play(&friend.ring, primed, 2 * frames, |i, s| {
                    peak = peak.max(s.abs());
                    let side = if i % 2 == 0 { &mut pl } else { &mut pr };
                    if let Some(x) = side.as_mut().and_then(|c| c.get_mut(i / 2)) {
                        *x = (*x + gain * s).clamp(-1.0, 1.0);
                    }
                });
                friend.peak.fetch_max(peak.to_bits(), Relaxed);
            }
            // the app's sounds (cues, riffs, the soundboard), as the app's voices module says
            for voice in &self.shared.voices {
                let cmd = voice.cmd.load(Acquire);
                match cmd & 3 {
                    PLAY => {
                        voice.ring.pop_with(2 * frames, |i, s| {
                            let side = if i % 2 == 0 { &mut pl } else { &mut pr };
                            if let Some(x) = side.as_mut().and_then(|c| c.get_mut(i / 2)) {
                                *x = (*x + s).clamp(-1.0, 1.0);
                            }
                        });
                    }
                    // once per Off, then the app may fill it again
                    OFF if voice.took.load(Relaxed) != cmd => {
                        voice.ring.skip_to(0);
                        voice.took.store(cmd, Release);
                    }
                    _ => {}
                }
            }
            if early {
                for (side, from) in [
                    (&mut pl, &self.jam_pair[at..at + n]),
                    (&mut pr, &self.jam_pair[block + at..block + at + n]),
                ] {
                    for (x, s) in side.iter_mut().flat_map(|c| c.iter_mut()).zip(from) {
                        *x = (*x + s).clamp(-1.0, 1.0);
                    }
                }
            } else if let Some(jam) = &mut self.jam {
                self.jam_played = jam.render(pl.as_deref_mut(), pr.as_deref_mut(), None, n);
            }
            if let Some(b) = &mut self.backing {
                b.render(pl.as_deref_mut(), pr.as_deref_mut(), n, &self.shared);
            }
            // nobody reading it just fills it (dropped)
            if let (Some(pl), Some(pr)) = (&pl, &pr) {
                self.shared
                    .played
                    .push_with(2 * n, |i| if i % 2 == 0 { pl[i / 2] } else { pr[i / 2] });
            }
            // and our monitor back under them, clamped like the monitor itself
            for (side, own) in [(pl, &*own_l), (pr, &*own_r)] {
                for (x, o) in side.into_iter().flatten().zip(own) {
                    *x = (*x + o).clamp(-1.0, 1.0);
                }
            }
            at += n;
        }
        if self.jam.is_some() {
            let (pos, playing) = self.jam_played;
            self.shared.jam_pos.store(pos, Relaxed);
            self.shared.jam_playing.store(u32::from(playing), Relaxed);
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

    use super::{Callback, IDLE, NONE_BACK, Probe};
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
        let (voice, theirs) = (&shared.friends[0], &shared.friends[5]);
        voice.gain.store(1f32.to_bits(), std::sync::atomic::Ordering::Relaxed);
        theirs
            .gain
            .store(0.5f32.to_bits(), std::sync::atomic::Ordering::Relaxed);
        // their voice is primed from the start; their instrument holds less than the prime, so it waits
        assert!(voice.ring.push(&stereo(PRIME_FRAMES, 0.25, -0.5)));
        assert!(theirs.ring.push(&stereo(PRIME_FRAMES - 1, 0.5, 0.5)));

        let mut input = [vec![0.5_f32; N], vec![0.4_f32; N]].concat();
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
            instrument[2 * N..].iter().all(|&s| s == 0.4),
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

    /// #1109: Hear yourself on, the output pair has our voice and the friend's, but the played ring (the echo
    /// canceller's reference) only the friend's, or voice mode would cancel our own voice for friends.
    #[test]
    fn the_played_ring_leaves_out_our_own_monitor() {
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
        let mix = Mix {
            listen: true,
            ..Mix::default()
        };
        let graph = Graph::try_new(vec![Strip::new(InputRoute::Mono(0), mix)]).unwrap();
        assert!(controller.send(Command::Graph(Box::new(graph))).is_ok());
        assert!(
            controller
                .send(Command::Monitor {
                    on: true,
                    first_output: 0
                })
                .is_ok()
        );
        let friend = &shared.friends[0];
        friend.gain.store(1f32.to_bits(), std::sync::atomic::Ordering::Relaxed);
        assert!(friend.ring.push(&stereo(PRIME_FRAMES, 0.25, 0.25)));
        let mut input = vec![0.5_f32; 2 * N];
        let mut output = vec![0.0_f32; 2 * N];
        for _ in 0..3 {
            assert!(friend.ring.push(&stereo(N, 0.25, 0.25)));
            output.fill(0.0);
            assert_no_alloc(|| {
                let input = Planar::try_new(&mut input, N).unwrap();
                let mut output = Planar::try_new(&mut output, N).unwrap();
                cb.process(&input, &mut output);
            });
        }
        // past the monitor's glide: we hear both
        assert!(output.iter().all(|&s| s == 0.75), "{:?}", &output[..4]);
        let mut played = vec![0.0; 2 * N];
        shared.played.pop_with(2 * 2 * N, |_, _| {});
        assert_eq!(shared.played.pop(&mut played), 2 * N);
        assert!(played.iter().all(|&s| s == 0.25), "{:?}", &played[..4]);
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
