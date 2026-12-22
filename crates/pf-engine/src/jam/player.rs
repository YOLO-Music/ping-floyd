//! The audio thread's side: the transport, the playhead, the click and the mix. Nothing here allocates or frees.

#[cfg(test)]
use super::Piece;
use super::{
    BUS, CLICK_LEN, Click, Ends, GARBAGE, Lanes, MESSAGES, Msg, Notes, Player, Recording, STEM_FRAMES, STEMS, Song,
    Taps, Track, sample,
};
use crate::stream::CHUNK;
#[cfg(test)]
use crate::stream::Source;
use pf_audio::Tags;
use rtrb::RingBuffer;
use std::sync::Arc;
use std::sync::atomic::{Ordering::Relaxed, Ordering::Release};

/// A player and its main-thread ends (tests; the host's comes from [`Control::player`]).
#[cfg(test)]
pub(crate) fn player() -> (Ends, Player) {
    player_with(Arc::default(), Arc::default())
}

/// A player with ten seconds of `level` on one track, playing (tests), its metronome on with `click`.
#[cfg(test)]
pub(crate) fn song_player(level: f32, click: bool) -> (Ends, Player) {
    let (mut ends, player) = player();
    let piece = Piece {
        audio: Source::Whole(Arc::new(vec![vec![level; 480_000]])),
        start: 0,
        at: 0,
        len: 480_000,
        gain: 1.0,
        fade_in: 0,
        fade_out: 0,
    };
    let track = Track {
        gain: 1.0,
        bal: [1.0, 1.0],
        mono: false,
        pieces: vec![piece],
        stem: None,
        rack: 0,
        notes: Arc::default(),
    };
    let song = Song {
        tracks: vec![track],
        ..Song::default()
    };
    let _ = ends.tx.push(Msg::Song(Arc::new(song)));
    let _ = ends.tx.push(Msg::Click(click.then_some(Click {
        on: true,
        beat: 24_000.0,
        beats: 4,
        level: 0.5,
    })));
    let _ = ends.tx.push(Msg::Play(0.0, 0.0));
    (ends, player)
}

pub(super) fn player_with(rec: Arc<Recording>, lanes: Arc<Lanes>) -> (Ends, Player) {
    let (tx, rx) = RingBuffer::new(MESSAGES);
    let (garbage, old) = RingBuffer::new(GARBAGE);
    let (taps_back, taps) = RingBuffer::new(GARBAGE);
    let player = Player {
        rx,
        garbage,
        taps_back,
        song: None,
        pos: 0,
        playing: false,
        cycle: None,
        lead: 0,
        click: None,
        group: None,
        pending: None,
        rendered: 0,
        anchor: None,
        late: 0,
        started: 0,
        run: 0,
        taps: None,
        record: false,
        stop: None,
        tapping: false,
        rec,
        take: Arc::default(),
        ahead: [0; STEMS],
        owners: Tags::default(),
        notes: Notes::new(lanes),
        clicks: Box::default(),
    };
    (Ends { tx, garbage: old, taps }, player)
}

impl Player {
    /// Takes the transport's messages, then mixes `frames` frames of the song into the pair (when playing); returns
    /// the playhead as heard after them and whether it plays.
    #[cfg(test)]
    pub(crate) fn process(&mut self, l: Option<&mut [f32]>, r: Option<&mut [f32]>, frames: usize) -> (u64, bool) {
        self.take_messages();
        self.render(l, r, None, frames)
    }

    /// Renders the clicks apart from the song (blocks up to [`STEM_FRAMES`]): the song goes to friends with the
    /// track bus, the click stays ours (today's: "the click stays monitor-only").
    pub(crate) fn clicks_apart(mut self) -> Self {
        self.clicks = vec![0.0; 2 * STEM_FRAMES].into_boxed_slice();
        self
    }

    /// The last render's clicks, left and right (`frames` each), when kept apart.
    pub(crate) fn clicks(&self, frames: usize) -> Option<(&[f32], &[f32])> {
        self.clicks.get(..2 * frames).map(|c| c.split_at(frames))
    }

    /// Whether the song plays into stems, so the callback lays them out.
    pub(crate) fn has_stems(&self) -> bool {
        self.song.as_ref().is_some_and(|s| s.stems)
    }

    /// Whether only we hear the song (Mix mode).
    pub(crate) fn is_private(&self) -> bool {
        self.song.as_ref().is_some_and(|s| s.private)
    }

    /// A block's start: the messages, then whether the armed strips are tapped this block (a take records while
    /// the song plays, its count-in too), and taps new since the last block for the engine.
    pub(crate) fn begin(&mut self) -> (Option<Taps>, bool) {
        self.take_messages();
        // the punch-out: frames tapped after the count-in, counted from where the take began (a cycle's wrap
        // can't hide it), have reached the stop; the main thread closes the files
        if self.tapping
            && let Some(stop) = self.stop
        {
            let take = &self.take;
            let past = take.frames.load(Relaxed).saturating_sub(take.head.load(Relaxed));
            if take.at.load(Relaxed) + past >= stop {
                self.record = false;
                self.stop = None;
                self.rec.ended.store(self.rec.acked.load(Relaxed), Release);
            }
        }
        let want = self.record && self.playing;
        if want != self.tapping {
            if want {
                self.take.at.store(self.pos, Relaxed);
                self.take.head.store(self.lead, Relaxed);
                self.take.frames.store(0, Relaxed);
                self.take.begun.store(true, Release);
            }
            self.tapping = want;
            self.take.on.store(want, Release);
        }
        (self.taps.take(), self.tapping)
    }

    /// The engine's old taps, to be dropped on the main thread.
    pub(crate) fn give_back(&mut self, taps: Taps) {
        if let Err(rtrb::PushError::Full(taps)) = self.taps_back.push(taps) {
            std::mem::forget(taps); // only past 16 arms between two main-thread rounds; never free it here
        }
    }

    /// Who reads each stem in the layout that renders this block: after the messages, before the song. A stem that
    /// changes hands lets go of its notes.
    pub(crate) fn route(&mut self, owners: Tags) {
        for (k, (was, now)) in self.owners.iter().zip(&owners).enumerate() {
            if was != now {
                self.notes.rest(k, 0);
            }
        }
        self.owners = owners;
    }

    /// Mixes `frames` frames of the song and the click into the pair (when playing), and its stem tracks into
    /// `stems` (planar, two channels a stem, written whole: silence where nothing plays); the heard playhead after
    /// them and whether it plays.
    pub(crate) fn render(
        &mut self,
        l: Option<&mut [f32]>,
        r: Option<&mut [f32]>,
        stems: Option<&mut [f32]>,
        frames: usize,
    ) -> (u64, bool) {
        let t0 = self.heard_at(wall_ms());
        let out = self.render_at(t0, l, r, stems, frames);
        self.rendered += frames as u64;
        out
    }

    /// The wall time (ms since the epoch) at which this block's first frame is heard. The device's frames are the
    /// clock; the wall time at a callback only says where they sit against it, and a late callback says too much, so
    /// the anchor drops at once to an earlier reading and rises only slowly (a quiet low percentile of the jitter).
    pub(super) fn heard_at(&mut self, wall: f64) -> f64 {
        let frames_ms = self.rendered as f64 / 48.0;
        let off = wall - frames_ms;
        let anchor = match self.anchor {
            Some(a) if off >= a => a + (off - a) * 0.002,
            _ => off,
        };
        self.anchor = Some(anchor);
        anchor + frames_ms + self.late as f64 / 48.0
    }

    /// [`Self::render`] for a block whose first frame is heard at `t0` (ms since the epoch).
    pub(crate) fn render_at(
        &mut self,
        t0: f64,
        l: Option<&mut [f32]>,
        r: Option<&mut [f32]>,
        stems: Option<&mut [f32]>,
        frames: usize,
    ) -> (u64, bool) {
        let mut clicks = std::mem::take(&mut self.clicks); // an empty box: nothing allocated or freed
        let out = self.render_parts(t0, l, r, &mut clicks, stems, frames);
        self.clicks = clicks;
        out
    }

    /// [`Self::render_at`], the clicks into `clicks` when it has room for them (else onto the pair).
    #[allow(clippy::too_many_lines, reason = "one block's order, read top to bottom")]
    fn render_parts<'a>(
        &mut self,
        t0: f64,
        mut l: Option<&'a mut [f32]>,
        mut r: Option<&'a mut [f32]>,
        clicks: &'a mut [f32],
        mut stems: Option<&mut [f32]>,
        frames: usize,
    ) -> (u64, bool) {
        let split = clicks.len() >= 2 * frames;
        let (mut cl, mut cr) = if split {
            let pair = &mut clicks[..2 * frames];
            pair.fill(0.0);
            let (left, right) = pair.split_at_mut(frames);
            (Some(left), Some(right))
        } else {
            (None, None)
        };
        macro_rules! click_out {
            () => {
                if split {
                    (&mut cl, &mut cr)
                } else {
                    (&mut l, &mut r)
                }
            };
        }
        if let Some(s) = stems.as_deref_mut() {
            s.fill(0.0);
            if !self.playing || self.lead > 0 {
                self.notes.rest_all();
            }
        }
        if self.tapping {
            self.take.frames.fetch_add(frames as u64, Relaxed);
        }
        if let Some(g) = self.group {
            let c = Click {
                on: true,
                beat: g.beat_ms * 48.0,
                beats: g.beats,
                level: g.level,
            };
            let v0 = ((t0 - g.at) * 48.0).round() as i64;
            let (kl, kr) = click_out!();
            wave(c, v0, frames, 0, kl, kr, false);
        }
        let mut done = 0;
        if let Some((from, at)) = self.pending {
            let first = ((at - t0) * 48.0).ceil();
            if first < frames as f64 {
                // its moment is in this block (or past: it starts at once, that much further on)
                self.pending = None;
                self.pos = sample(from + (-first).max(0.0));
                self.lead = 0;
                self.started = self.pos;
                self.run = 0;
                self.playing = true;
                done = first.max(0.0) as usize;
            }
        }
        if !self.playing {
            return (self.pos, false);
        }
        if self.lead > 0 {
            let n = self.lead.min(frames as u64);
            let (kl, kr) = click_out!();
            self.click_into(
                self.pos.cast_signed() - self.lead.cast_signed(),
                n as usize,
                0,
                kl,
                kr,
                true,
            );
            self.lead -= n;
            done = n as usize;
        }
        while done < frames {
            let mut n = (frames - done) as u64;
            let wrap = self.cycle.filter(|&(a, b)| b > a && self.pos < b);
            if let Some((_, b)) = wrap {
                n = n.min(b - self.pos);
            }
            if let Some(song) = self.song.take() {
                mix(&song, self.pos, n as usize, done, &mut l, &mut r, stems.is_some());
                if let Some(s) = stems.as_deref_mut() {
                    self.mix_stems(&song, n as usize, done, frames, s);
                }
                self.song = Some(song);
            }
            let (kl, kr) = click_out!();
            self.click_into(self.pos.cast_signed(), n as usize, done, kl, kr, false);
            self.pos += n;
            self.run += n;
            done += n as usize;
            if let Some((a, b)) = wrap
                && self.pos >= b
            {
                self.pos = a;
            }
        }
        for x in l.into_iter().flatten().chain(r.into_iter().flatten()) {
            *x = x.clamp(-1.0, 1.0);
        }
        (self.heard(), true)
    }

    /// The stem tracks' `n` frames from the playhead into `stems` from `offset` (blocks of `frames`), each read its
    /// `ahead` further on, wrapping at the cycle's end as the playhead will; and their notes to their instruments.
    fn mix_stems(&mut self, song: &Song, count: usize, offset: usize, frames: usize, stems: &mut [f32]) {
        let wrap = self.cycle.filter(|&(a, b)| b > a && self.pos < b);
        for track in &song.tracks {
            let Some(stem) = stem_of(track, &self.owners) else {
                continue;
            };
            // a group's bus: the tracks without a rack of their own, mixed here; no instrument reads it
            let bus = self.owners[stem] & BUS != 0;
            let Some(pair) = stems.get_mut(2 * stem * frames..2 * (stem + 1) * frames) else {
                continue;
            };
            let (left, right) = pair.split_at_mut(frames);
            let (mut left, mut right) = (Some(left), Some(right));
            let mut done = 0;
            while done < count {
                let mut at = self.pos + self.ahead[stem] + done as u64;
                let mut m = count - done;
                if let Some((a, b)) = wrap {
                    if at >= b {
                        at = a + (at - b) % (b - a);
                    }
                    m = m.min((b - at) as usize);
                }
                mix_track(track, at, m, offset + done, &mut left, &mut right, !bus);
                if !bus && !track.notes.is_empty() {
                    let heard = self.pos + done as u64;
                    self.notes.play(stem, &track.notes, heard, at, m, offset + done);
                }
                done += m;
            }
        }
    }

    /// The playhead as heard: `late` behind, back across the cycle's wrap once it has wrapped, never before where
    /// it started.
    pub(super) fn heard(&self) -> u64 {
        let h = self.pos.cast_signed() - self.late.cast_signed();
        let wrapped = self.run > self.pos.saturating_sub(self.started);
        match self.cycle {
            Some((a, b)) if wrapped && b > a && h < a.cast_signed() => {
                (b.cast_signed() - (a.cast_signed() - h)).max(0) as u64
            }
            _ if wrapped => h.max(0) as u64,
            _ => h.max(self.started.cast_signed()).max(0) as u64,
        }
    }

    /// The click over `n` frames from `offset`, its beat grid at `v0` (signed: a count-in before 0); `counting`:
    /// a count-in, which clicks with the metronome off.
    fn click_into(
        &self,
        v0: i64,
        frames: usize,
        offset: usize,
        left: &mut Option<&mut [f32]>,
        right: &mut Option<&mut [f32]>,
        counting: bool,
    ) {
        let Some(c) = self.click.filter(|c| c.on || counting) else {
            return;
        };
        wave(c, v0, frames, offset, left, right, counting);
    }

    pub(super) fn take_messages(&mut self) {
        self.notes.begin();
        while let Ok(m) = self.rx.peek() {
            // a song swaps in only when the old one has a way back to the main thread: never freed here
            if matches!(m, Msg::Song(_)) && self.song.is_some() && self.garbage.slots() == 0 {
                return;
            }
            let Ok(m) = self.rx.pop() else { return };
            match m {
                Msg::Song(s) => {
                    // an instrument whose notes changed (or that is gone) lets go of the old ones
                    for stem in 0..STEMS {
                        let old = self.song.as_ref().and_then(|s| s.notes(stem, &self.owners));
                        let same = match (old, s.notes(stem, &self.owners)) {
                            (Some(old), Some(new)) => Arc::ptr_eq(old, new),
                            (old, new) => old.is_none() && new.is_none(),
                        };
                        if !same {
                            self.notes.rest(stem, 0);
                        }
                    }
                    if let Some(old) = self.song.replace(s) {
                        let _ = self.garbage.push(old); // room was checked above
                    }
                }
                Msg::Play(from, lead) => {
                    self.pending = None;
                    self.pos = sample(from);
                    self.lead = sample(lead);
                    self.started = self.pos;
                    self.run = 0;
                    self.playing = true;
                }
                Msg::PlayAt(from, at) => {
                    self.pending = Some((from, at));
                    self.playing = false;
                }
                Msg::Group(g) => self.group = g,
                Msg::Stop => {
                    self.playing = false;
                    self.pending = None;
                }
                Msg::Seek(to) => {
                    self.pos = sample(to);
                    self.started = self.pos;
                    self.run = 0;
                }
                Msg::Loop(span) => self.cycle = span.map(|(a, b)| (sample(a), sample(b))),
                Msg::Click(c) => self.click = c,
                Msg::Late(frames) => self.late = frames,
                Msg::Taps(mut t) => {
                    // a take under way ends here: what's tapped from this block on is the new one's
                    if std::mem::take(&mut self.tapping) {
                        self.take.on.store(false, Release);
                    }
                    std::mem::swap(&mut self.take, &mut t.take);
                    if let Some(old) = self.taps.replace(t) {
                        self.give_back(old); // two arms in one block: the first never reached the engine
                    }
                }
                Msg::Record(on, seq, stop) => {
                    self.record = on;
                    self.stop = stop;
                    self.rec.acked.store(seq, Release);
                }
                Msg::Ahead(ahead) => self.ahead = ahead,
                Msg::Key(stem, key, velocity) => self.notes.live(stem, key, velocity),
                Msg::KeysUp => self.notes.live_up(),
            }
        }
    }
}

/// The stem `track` plays into now: the one its rack reads in the running layout, or none while that isn't in it.
pub(super) fn stem_of(track: &Track, owners: &Tags) -> Option<usize> {
    let k = track.stem?;
    // a strip's id is in the low half
    let of = |k: usize| owners[k] as u32;
    if track.rack == 0 || of(k) == track.rack {
        return Some(k);
    }
    (0..STEMS).find(|&k| of(k) == track.rack)
}

/// The click over `frames` frames from `offset`, its beat grid at `v0` (signed: a count-in before 0; any other
/// grid starts at its first beat).
fn wave(
    c: Click,
    v0: i64,
    frames: usize,
    offset: usize,
    left: &mut Option<&mut [f32]>,
    right: &mut Option<&mut [f32]>,
    counting: bool,
) {
    for k in 0..frames {
        let v = v0 as f64 + k as f64;
        if v < 0.0 && !counting {
            continue;
        }
        let beat = (v / c.beat).floor();
        let phase = v - beat * c.beat;
        if phase >= CLICK_LEN {
            continue;
        }
        let hz = if (beat as i64).rem_euclid(i64::from(c.beats)) == 0 {
            1_500.0
        } else {
            1_000.0
        };
        let env = (1.0 - phase / CLICK_LEN).powi(2);
        let s = c.level * (env * (phase * hz * std::f64::consts::TAU / 48_000.0).sin()) as f32;
        if let Some(x) = left.as_deref_mut().and_then(|ch| ch.get_mut(offset + k)) {
            *x += s;
        }
        if let Some(x) = right.as_deref_mut().and_then(|ch| ch.get_mut(offset + k)) {
            *x += s;
        }
    }
}

/// Milliseconds since the epoch, as the app's clock reads it.
pub(super) fn wall_ms() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64() * 1000.0)
}

/// Adds song samples `[from, from + frames)` into the pair's frames from `offset` on.
fn mix(
    song: &Song,
    from: u64,
    frames: usize,
    offset: usize,
    left: &mut Option<&mut [f32]>,
    right: &mut Option<&mut [f32]>,
    stems: bool,
) {
    // without stems (a block past STEM_FRAMES) a stem track plays on the pair, dry, rather than not at all
    for track in song.tracks.iter().filter(|t| !stems || t.stem.is_none()) {
        mix_track(track, from, frames, offset, left, right, false);
    }
}

/// Adds `track`'s samples `[from, from + frames)` into the pair's frames from `offset` on.
fn mix_track(
    track: &Track,
    from: u64,
    frames: usize,
    offset: usize,
    left: &mut Option<&mut [f32]>,
    right: &mut Option<&mut [f32]>,
    unity: bool,
) {
    // into its own rack's stem at unity: its gain and pan are that strip's fader and pan, after the rack
    let (gain, bal) = if unity {
        (1.0, [1.0, 1.0])
    } else {
        (track.gain, track.bal)
    };
    {
        for piece in &track.pieces {
            let end = piece.start + piece.len;
            let (mut at, hi) = (piece.start.max(from), end.min(from + frames as u64));
            let mut buf = [[0f32; CHUNK]; 2];
            let (mut k, mut stereo) = (CHUNK, false);
            while at < hi {
                if k == CHUNK {
                    let n = ((hi - at) as usize).min(CHUNK);
                    stereo = piece.audio.read(piece.at + (at - piece.start), n, &mut buf) == 2;
                    k = 0;
                }
                let (into, to_end) = (at - piece.start, end - at);
                let mut level = piece.gain;
                if into < piece.fade_in {
                    level *= into as f64 / piece.fade_in as f64;
                }
                if to_end < piece.fade_out {
                    level *= to_end as f64 / piece.fade_out as f64;
                }
                let level = level as f32 * gain;
                let first = buf[0][k] * level;
                let second = stereo.then(|| buf[1][k] * level);
                k += 1;
                let pair = if track.mono {
                    let both = second.map_or(first, |second| f32::midpoint(first, second));
                    [both, both]
                } else {
                    [first, second.unwrap_or(first)]
                };
                let frame = offset + (at - from) as usize;
                if let Some(out) = left.as_deref_mut().and_then(|side| side.get_mut(frame)) {
                    *out += pair[0] * bal[0];
                }
                if let Some(out) = right.as_deref_mut().and_then(|side| side.get_mut(frame)) {
                    *out += pair[1] * bal[1];
                }
                at += 1;
            }
        }
    }
}
