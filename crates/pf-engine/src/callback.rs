//! The device callback in the engine process: pf-audio's engine, then the call bus and the instrument track out
//! to shared memory and friends' audio in from it, in the same block. ADR-032: nothing here allocates, locks or
//! makes a syscall.

use std::sync::Arc;
use std::sync::atomic::{
    AtomicBool, AtomicU32, AtomicU64, AtomicUsize,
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

/// The track bus's Send (the backing track and the jam song onto the instrument track to friends), shared by the
/// host and the callback.
#[derive(Default)]
pub(crate) struct TrackSend {
    pub(crate) on: AtomicBool,
    /// Frames it waits first: the device's round trip, so friends get it in time with what you play to it.
    pub(crate) delay: AtomicUsize,
}

/// Frames the track's delay line holds (a power of two): the most [`TrackSend::delay`] can be is this less a block.
const LINE: usize = 1 << 14;
/// The longest delay the track takes (about 300 ms).
pub(crate) const MAX_TRACK_DELAY: usize = LINE - MAX_BLOCK;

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
    /// Its tracks with a rack, as their strips play them (heard on our monitor already): only for friends.
    racks: Consumer<f32>,
    /// The backing track (`None` in tests that don't play one).
    backing: Option<crate::backing::Player>,
    /// The track bus: the song and the backing track, a piece's pair (left, then right; [`MAX_BLOCK`] each), its
    /// delay line (interleaved) and where it writes next, its Send and its gain now (it glides on and off).
    track: Box<[f32]>,
    line: Box<[f32]>,
    line_at: usize,
    track_send: Arc<TrackSend>,
    track_gain: f32,
    /// The song's level (f32 bits: its pair and its racks, never the click or the backing track), and where it is now.
    song_out: Arc<AtomicU32>,
    song_gain: f32,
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
            racks: rtrb::RingBuffer::new(0).1,
            backing: None,
            track: vec![0.0; 2 * MAX_BLOCK].into_boxed_slice(),
            line: vec![0.0; 2 * LINE].into_boxed_slice(),
            line_at: 0,
            track_send: Arc::default(),
            track_gain: 0.0,
            song_out: Arc::new(AtomicU32::new(1f32.to_bits())),
            song_gain: 1.0,
        }
    }

    /// Sends the track bus as `send` says.
    pub(crate) fn with_track_send(mut self, send: Arc<TrackSend>) -> Self {
        self.track_send = send;
        self
    }

    /// Plays the song at the level `gain` (f32 bits) holds, from the first block.
    pub(crate) fn with_song_out(mut self, gain: Arc<AtomicU32>) -> Self {
        self.song_gain = f32::from_bits(gain.load(Relaxed));
        self.song_out = gain;
        self
    }

    /// Plays the backing track too.
    pub(crate) fn with_backing(mut self, player: crate::backing::Player) -> Self {
        self.backing = Some(player);
        self
    }

    /// Sends friends the jam tracks' `racks` ([`pf_audio::Controller::take_jam_out`]) with the song.
    pub(crate) fn with_racks(mut self, racks: Consumer<f32>) -> Self {
        self.racks = racks;
        self
    }

    /// Plays the jam song too.
    pub(crate) fn with_jam(mut self, player: Player) -> Self {
        self.jam = Some(player.clicks_apart());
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
                self.engine.swap_taps(&mut taps.taps);
                jam.give_back(taps);
            }
            tapping = on;
        }
        self.engine.set_tapping(tapping);
        // a new layout first: the song is mixed for the strips that play it
        let owners = self.engine.begin_block();
        if let Some(jam) = &mut self.jam {
            jam.route(owners);
        }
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
        // the song's level glides over the first piece, on its pair (below) and on its racks alike
        let song_to = f32::from_bits(self.song_out.load(Relaxed));
        self.engine.glide_jam(self.song_gain, song_to);
        self.engine.process(stems.as_ref().unwrap_or(input), output);
        self.round_trip(input, output);
        forward(&mut self.call, &self.shared.call);

        // Friends' audio and the jam song onto the monitor pair, a piece at a time. Each piece's own monitor is set
        // aside first, so the played ring (voice mode's echo reference) holds only what isn't our input: with Hear
        // yourself on, the canceller took our own voice out of what friends got (#1109).
        let private = self.jam.as_ref().is_some_and(Player::is_private);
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
            // the track bus (the song, the backing track) in its own pair: heard, and sent when its Send is on. Only
            // heard: the song's clicks, and in Mix the song itself (it's ours alone; today's `dryOut`)
            let (tl, tr) = self.track[..2 * n].split_at_mut(n);
            tl.fill(0.0);
            tr.fill(0.0);
            let mut heard = [None, None];
            // the song's piece in its pair: at `from` of `span` frames a side
            let (from, span) = if early { (at, block) } else { (0, n) };
            if let Some(jam) = &mut self.jam {
                let (sl, sr) = self.jam_pair[..2 * span].split_at_mut(span);
                if !early {
                    sl.fill(0.0);
                    sr.fill(0.0);
                    self.jam_played = jam.render(Some(&mut *sl), Some(&mut *sr), None, n);
                }
                let (sl, sr) = (&mut sl[from..from + n], &mut sr[from..from + n]);
                let step = (song_to - self.song_gain) / n as f32;
                for side in [&mut *sl, &mut *sr] {
                    for (i, x) in side.iter_mut().enumerate() {
                        *x *= self.song_gain + step * (i + 1) as f32;
                    }
                }
                if private {
                    heard[0] = Some((&*sl, &*sr));
                } else {
                    tl.copy_from_slice(sl);
                    tr.copy_from_slice(sr);
                }
                heard[1] = (jam.clicks(span)).map(|(a, b)| (&a[from..from + n], &b[from..from + n]));
            }
            self.song_gain = song_to;
            if let Some(b) = &mut self.backing {
                b.render(Some(&mut *tl), Some(&mut *tr), n, &self.shared);
            }
            for (side, t, right) in [(&mut pl, &*tl, false), (&mut pr, &*tr, true)] {
                for (i, x) in side.iter_mut().flat_map(|c| c.iter_mut()).enumerate() {
                    let only: f32 = heard
                        .iter()
                        .flatten()
                        .map(|h| if right { h.1[i] } else { h.0[i] })
                        .sum();
                    *x = (*x + t[i] + only).clamp(-1.0, 1.0);
                }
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
            // the song's tracks with a rack are heard through their strips: here for friends only
            if let Ok(chunk) = self.racks.read_chunk(self.racks.slots().min(2 * n)) {
                let parts = chunk.as_slices();
                for (i, s) in parts.0.iter().chain(parts.1).enumerate() {
                    if !private {
                        self.track[i % 2 * n + i / 2] += s;
                    }
                    if let Some(x) = self.jam_pair.get_mut(i % 2 * span + from + i / 2) {
                        *x += s; // the pair has been heard: only the level below reads it now
                    }
                }
                chunk.commit_all();
            }
            if self.jam.is_some() {
                let (l, r) = self.jam_pair[..2 * span].split_at(span);
                let sides = l[from..from + n].iter().chain(&r[from..from + n]);
                self.shared.meters.put_song(sides.fold(0.0, |p, x| p.max(x.abs())));
            }
            self.send_track(n);
            at += n;
        }
        forward(&mut self.instrument, &self.shared.instrument); // whatever's left: nothing, as the engine writes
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
    /// The instrument track's next `n` frames to friends, the track bus (this piece's, in `self.track`) through
    /// its delay onto it while its Send is on, gliding over the piece as it turns on or off.
    fn send_track(&mut self, n: usize) {
        let (tl, tr) = self.track[..2 * n].split_at(n);
        for (i, (left, right)) in tl.iter().zip(tr).enumerate() {
            let at = 2 * ((self.line_at + i) % LINE);
            self.line[at] = *left;
            self.line[at + 1] = *right;
        }
        let target = if self.track_send.on.load(Relaxed) { 1.0 } else { 0.0 };
        let (from, step) = (self.track_gain, (target - self.track_gain) / n as f32);
        let back = LINE - self.track_send.delay.load(Relaxed).min(MAX_TRACK_DELAY);
        let (line, line_at) = (&self.line, self.line_at);
        if let Ok(chunk) = self.instrument.read_chunk(self.instrument.slots().min(2 * n)) {
            let (head, tail) = chunk.as_slices();
            if from == 0.0 && target == 0.0 {
                self.shared.instrument.push_parts([head, tail]); // off: the instrument track as it is
            } else {
                self.shared.instrument.push_with(2 * n, |i| {
                    let own = head.get(i).or_else(|| tail.get(i - head.len())).copied().unwrap_or(0.0);
                    let gain = from + step * (i / 2 + 1) as f32;
                    let track = line[2 * ((line_at + i / 2 + back) % LINE) + i % 2];
                    (own + gain * track).clamp(-1.0, 1.0)
                });
            }
            chunk.commit_all();
        }
        self.line_at = (self.line_at + n) % LINE;
        self.track_gain = target;
    }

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
    use std::sync::atomic::{
        AtomicU32, AtomicUsize,
        Ordering::{Acquire, Relaxed},
    };

    use assert_no_alloc::assert_no_alloc;
    use pf_audio::{AudioCallback, Command, Engine, Graph, InputRoute, Insert, Mix, Planar, Strip};

    use super::{Callback, IDLE, NONE_BACK, Probe, TrackSend};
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

    /// Into the call: the track bus (here the backing track) joins the instrument track only while its Send is on,
    /// the round trip later (in time with a guitar played to it), gliding; off, it is the guitar alone again. Heard
    /// either way.
    #[test]
    fn the_track_bus_reaches_the_instrument_track_only_while_sent_a_round_trip_late() {
        let (_, shared) = crate::os::create_fresh().unwrap();
        let shared = Arc::new(shared);
        let (engine, mut controller) = Engine::new();
        let outs = [controller.take_call_out(), controller.take_instrument_out()];
        let ramp: Vec<f32> = (1..48_000).map(|i| i as f32 / 4_800_000.0).collect();
        let (backing, player) = crate::backing::loaded_player(ramp, &shared);
        backing.set(true, true, 1.0);
        let track = Arc::new(TrackSend::default());
        track.delay.store(3, Relaxed);
        let mut cb = Callback::new(
            engine,
            outs,
            Arc::clone(&shared),
            Arc::new(AtomicUsize::new(0)),
            Arc::default(),
        )
        .with_backing(player)
        .with_track_send(Arc::clone(&track));
        let guitar = Strip::new(InputRoute::Mono(0), Mix::default()).on_instrument_track();
        let graph = Graph::try_new(vec![guitar]).unwrap();
        assert!(controller.send(Command::Graph(Box::new(graph))).is_ok());
        let mut input = vec![0.4_f32; 2 * N];
        let (mut output, mut sent) = (vec![0.0_f32; 2 * N], vec![0.0_f32; 2 * N]);
        let mut block = |cb: &mut Callback, output: &mut Vec<f32>, sent: &mut Vec<f32>| {
            output.fill(0.0);
            assert_no_alloc(|| {
                let input = Planar::try_new(&mut input, N).unwrap();
                let mut output = Planar::try_new(output, N).unwrap();
                cb.process(&input, &mut output);
            });
            assert_eq!(shared.instrument.pop(sent), 2 * N, "a block each callback, sent or not");
        };
        for _ in 0..3 {
            block(&mut cb, &mut output, &mut sent);
        }
        assert!(sent.iter().all(|&s| s == 0.4), "off: the guitar alone {:?}", &sent[..4]);
        assert!(output[..N].iter().all(|&s| s > 0.0), "heard anyway");
        track.on.store(true, Relaxed);
        block(&mut cb, &mut output, &mut sent); // gliding up
        block(&mut cb, &mut output, &mut sent);
        for i in 3..N {
            let track = sent[2 * i] - 0.4;
            assert!(
                (track - output[i - 3]).abs() < 1e-6,
                "frame {i}: {track} vs {}",
                output[i - 3]
            );
            assert!((sent[2 * i + 1] - sent[2 * i]).abs() < 1e-7, "both sides");
        }
        track.on.store(false, Relaxed);
        block(&mut cb, &mut output, &mut sent); // gliding down
        block(&mut cb, &mut output, &mut sent);
        assert!(
            sent.iter().all(|&s| s == 0.4),
            "Send off silences it on the track {:?}",
            &sent[..4]
        );
        assert!(output[..N].iter().all(|&s| s > 0.0), "and it's still heard");
    }

    /// #1368's review: a jam track with a rack (its strip, apart from the song's pair) goes Into the call with the
    /// rest, as it's heard, and once in each.
    #[test]
    fn a_jam_tracks_rack_goes_into_the_call_as_heard() {
        let (_, shared) = crate::os::create_fresh().unwrap();
        let shared = Arc::new(shared);
        let (engine, mut controller) = Engine::new();
        let outs = [controller.take_call_out(), controller.take_instrument_out()];
        let track = Arc::new(TrackSend::default());
        track.on.store(true, Relaxed);
        let mut cb = Callback::new(
            engine,
            outs,
            Arc::clone(&shared),
            Arc::new(AtomicUsize::new(0)),
            Arc::default(),
        )
        .with_racks(controller.take_jam_out())
        .with_track_send(track);
        let half = Marked {
            inner: Box::new(Half(Arc::clone(&shared))),
            shared: Arc::clone(&shared),
            id: 7,
        };
        let heard = Mix {
            listen: true,
            ..Mix::default()
        };
        let guitar = Strip::new(InputRoute::Mono(0), Mix::default()).on_instrument_track();
        let rack = Strip::new(InputRoute::Mono(1), heard)
            .with_insert(0, Box::new(half))
            .on_jam_track();
        let graph = Graph::try_new(vec![guitar, rack]).unwrap();
        assert!(controller.send(Command::Graph(Box::new(graph))).is_ok());
        let mut input = [vec![0.25_f32; N], vec![0.5_f32; N]].concat();
        let (mut output, mut sent) = (vec![0.0_f32; 2 * N], vec![0.0_f32; 2 * N]);
        for _ in 0..6 {
            output.fill(0.0);
            assert_no_alloc(|| {
                let input = Planar::try_new(&mut input, N).unwrap();
                let mut output = Planar::try_new(&mut output, N).unwrap();
                cb.process(&input, &mut output);
            });
            assert_eq!(shared.instrument.pop(&mut sent), 2 * N);
        }
        assert!(
            output.iter().all(|&s| (s - 0.25).abs() < 1e-6),
            "heard once, through its insert: {}",
            output[0]
        );
        assert!(
            sent.iter().all(|&s| (s - 0.5).abs() < 1e-6),
            "the guitar and the rack, once: {}",
            sent[0]
        );
    }

    /// The song's own level: its pair and its racks, heard and Into the call, gliding over a block, its peak after it.
    /// The guitar, the backing track and the click stay as they are.
    #[test]
    fn the_songs_level_moves_the_song_alone_and_its_peak_is_read_after_it() {
        let (_, shared) = crate::os::create_fresh().unwrap();
        let shared = Arc::new(shared);
        let (engine, mut controller) = Engine::new();
        let outs = [controller.take_call_out(), controller.take_instrument_out()];
        let (backing, player) = crate::backing::loaded_player(vec![0.05; 48_000], &shared);
        backing.set(true, true, 1.0);
        let into_call = Arc::new(TrackSend::default());
        into_call.on.store(true, Relaxed);
        let level = Arc::new(AtomicU32::new(1f32.to_bits()));
        let (_ends, song) = crate::jam::song_player(0.2, false);
        let mut cb = Callback::new(
            engine,
            outs,
            Arc::clone(&shared),
            Arc::new(AtomicUsize::new(0)),
            Arc::default(),
        )
        .with_jam(song)
        .with_racks(controller.take_jam_out())
        .with_backing(player)
        .with_track_send(into_call)
        .with_song_out(Arc::clone(&level));
        let heard = Mix {
            listen: true,
            ..Mix::default()
        };
        let guitar = Strip::new(InputRoute::Mono(0), Mix::default()).on_instrument_track();
        let rack = Strip::new(InputRoute::Mono(1), heard).on_jam_track();
        let graph = Graph::try_new(vec![guitar, rack]).unwrap();
        assert!(controller.send(Command::Graph(Box::new(graph))).is_ok());
        let mut run = |blocks: usize, n: usize| {
            let mut input = [vec![0.3_f32; n], vec![0.1_f32; n]].concat();
            let (mut output, mut sent) = (vec![0.0_f32; 2 * n], vec![0.0_f32; 2 * n]);
            for _ in 0..blocks {
                output.fill(0.0);
                assert_no_alloc(|| {
                    let input = Planar::try_new(&mut input, n).unwrap();
                    let mut output = Planar::try_new(&mut output, n).unwrap();
                    cb.process(&input, &mut output);
                });
                assert_eq!(shared.instrument.pop(&mut sent), 2 * n);
            }
            (output, sent)
        };
        let is = |x: f32, want: f32, what: &str| assert!((x - want).abs() < 1e-5, "{what}: {x}, not {want}");
        run(6, N);
        shared.meters.song_peak();
        // N, and a block in more than one piece
        for n in [N, 3_000] {
            for (gain, song) in [(1.0_f32, 0.3), (0.5, 0.15), (2.0, 0.6), (0.0, 0.0)] {
                let was = 0.3 * f32::from_bits(level.swap(gain.to_bits(), Relaxed));
                let (glide, _) = run(1, n);
                let piece = n.min(pf_audio::MAX_BLOCK);
                is(
                    glide[piece / 2 - 1],
                    f32::midpoint(was, song) + 0.05,
                    "halfway through the glide",
                );
                is(glide[piece - 1], song + 0.05, "there at its end");
                shared.meters.song_peak();
                let (output, sent) = run(2, n);
                for i in 0..n {
                    is(output[i], song + 0.05, "heard");
                    is(output[n + i], song + 0.05, "heard, right");
                    is(sent[2 * i], 0.3 + song + 0.05, "sent, with the guitar");
                }
                is(shared.meters.song_peak(), song, "its peak");
                is(shared.meters.song_peak(), 0.0, "read once");
            }
            level.store(1f32.to_bits(), Relaxed);
            run(1, n);
        }
    }

    #[test]
    fn a_muted_songs_click_is_still_heard_and_a_new_device_starts_muted() {
        let (_, shared) = crate::os::create_fresh().unwrap();
        let shared = Arc::new(shared);
        let (engine, mut controller) = Engine::new();
        let outs = [controller.take_call_out(), controller.take_instrument_out()];
        let (_ends, song) = crate::jam::song_player(0.2, true);
        let mut cb = Callback::new(
            engine,
            outs,
            Arc::clone(&shared),
            Arc::new(AtomicUsize::new(0)),
            Arc::default(),
        )
        .with_jam(song)
        .with_song_out(Arc::new(AtomicU32::new(0)));
        let mut output = vec![0.0_f32; 2 * N];
        cb.process(
            &Planar::try_new(&mut [], N).unwrap(),
            &mut Planar::try_new(&mut output, N).unwrap(),
        );
        assert!(output.iter().any(|x| x.abs() > 0.1), "the click");
        assert_eq!(
            shared.meters.song_peak(),
            0.0,
            "none of the song from the first block on"
        );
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
