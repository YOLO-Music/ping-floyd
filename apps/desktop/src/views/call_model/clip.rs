//! The clip buffer (#1011, today's clip.ts and clip-ring.ts): the last few minutes of each person in our call, kept on
//! this computer only, 16-bit mono at 48 kHz (5.76 MB a minute a person). Nobody is recorded without knowing: no ring
//! fills until the roster shows our "● clip buffer on" to everyone, and the buffer turns off when it can't.
//! The call's audio reaches [`Taps`], whose thread keeps a `Ring` per track; Clip that asks it for every person's
//! last stretch, lined up (`align`), and saves them (`wav16`).
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Instant;

use pf_proto::MemberId;
use pf_rtc::TrackKind;

/// The rate the rings keep.
pub const RATE: u32 = 48_000;
/// The most people kept at once (us and five friends): at 5 min, ~173 MB.
/// shortcut: each track keeps its own ring, so friends who send an instrument too double theirs (~346 MB at worst);
/// sum a person's tracks into one clock-indexed ring if that shows.
pub const STREAMS: usize = 6;
/// A gap in a track longer than this (200 ms) is kept as silence, so its older audio stays where it happened.
const GAP: u64 = RATE as u64 / 5;
/// How long the roster has to show our clip before the buffer gives up.
pub const CONFIRM_MS: u64 = 5_000;

/// One person's ring: the last `capacity` samples of their tracks summed to mono, as 16-bit.
#[derive(Debug, Clone)]
pub struct Ring {
    pcm: Vec<i16>,
    /// The next write.
    w: usize,
    filled: usize,
    /// The clock frame just after the newest sample, so rings made at different times line up.
    end: u64,
}

/// A ring's answer: its last samples, oldest first, and the frame just after the newest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Take {
    pub end: u64,
    pub pcm: Vec<i16>,
}

impl Ring {
    /// A ring of `minutes` at [`RATE`].
    #[must_use]
    pub fn new(minutes: u32) -> Self {
        Self::with_capacity(minutes as usize * 60 * RATE as usize)
    }

    fn with_capacity(n: usize) -> Self {
        Self {
            pcm: vec![0; n.max(1)],
            w: 0,
            filled: 0,
            end: 0,
        }
    }

    /// A block of 1–2 channels ending at clock frame `end`, as `(L + R) / 2` clamped; no channels keeps time with
    /// silence (their track went).
    pub fn put(&mut self, chans: &[&[f32]], frames: usize, end: u64) {
        for i in 0..frames {
            let v = match chans {
                [l] => l[i],
                [l, r, ..] => f32::midpoint(l[i], r[i]),
                [] => 0.0,
            };
            self.pcm[self.w] = (v.clamp(-1.0, 1.0) * 32767.0).round() as i16;
            self.w = (self.w + 1) % self.pcm.len();
        }
        self.filled = (self.filled + frames).min(self.pcm.len());
        self.end = end;
    }

    /// The last `n` samples it has (fewer when it hasn't filled yet), oldest first.
    #[must_use]
    pub fn last(&self, n: usize) -> Take {
        let n = n.min(self.filled);
        let len = self.pcm.len();
        let from = (self.w + len - n) % len;
        let pcm = (0..n).map(|i| self.pcm[(from + i) % len]).collect();
        Take { end: self.end, pcm }
    }
}

/// Rings' takes as one window: ending at the earliest end, as long as the longest and at most `frames`; a shorter one
/// (a friend who joined later) is padded with silence at the start, so every track starts at the same instant.
#[must_use]
pub fn align(takes: &[Take], frames: usize) -> Vec<Vec<i16>> {
    let Some(end) = takes.iter().map(|t| t.end).min() else {
        return Vec::new();
    };
    let upto: Vec<&[i16]> = takes
        .iter()
        .map(|t| {
            let extra = usize::try_from(t.end - end).unwrap_or(usize::MAX);
            &t.pcm[..t.pcm.len().saturating_sub(extra)]
        })
        .collect();
    let length = upto.iter().map(|u| u.len()).max().unwrap_or(0).min(frames);
    upto.iter()
        .map(|u| {
            let take = &u[u.len().saturating_sub(length)..];
            let mut out = vec![0; length - take.len()];
            out.extend_from_slice(take);
            out
        })
        .collect()
}

/// A 16-bit mono WAV of the samples.
#[must_use]
pub fn wav16(pcm: &[i16], rate: u32) -> Vec<u8> {
    let bytes = u32::try_from(pcm.len() * 2).unwrap_or(u32::MAX);
    let mut out = Vec::with_capacity(44 + pcm.len() * 2);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + bytes).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&bytes.to_le_bytes());
    for s in pcm {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

/// Where our clip buffer stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipState {
    Off,
    /// Turned on; waiting for the roster to show it to everyone. Nothing is kept yet.
    Asking,
    /// Everyone sees it: the rings fill.
    Recording,
    /// The room's server never showed it: off, and say why.
    Refused,
    /// The roster showed it, then dropped it: off at once (today's "The room stopped showing your clip buffer").
    Stopped,
}

/// The clip buffer's state: `on` is our switch (turned on at `since_ms`), `shown` whether the roster shows our clip
/// now, `was_shown` whether it has since we turned it on.
#[must_use]
pub fn clip_state(on: bool, since_ms: u64, shown: bool, was_shown: bool, now_ms: u64) -> ClipState {
    match (on, shown) {
        (false, _) => ClipState::Off,
        (true, true) => ClipState::Recording,
        (true, false) if was_shown => ClipState::Stopped,
        (true, false) if now_ms.saturating_sub(since_ms) > CONFIRM_MS => ClipState::Refused,
        (true, false) => ClipState::Asking,
    }
}

/// Whose track a tap carries: ours (`None`) or a friend's.
pub type Who = Option<MemberId>;

/// One person's clip: their tracks summed, lined up with everyone else's.
pub type Clip = (Who, Vec<i16>);

enum Msg {
    Start(u32),
    Stop,
    Muted(bool),
    /// Interleaved stereo at [`RATE`], ending at `.3` on the taps' clock.
    Put(Who, TrackKind, Vec<f32>, u64),
    /// That track ended (the friend left, or the call restarted): its ring goes.
    Gone(Who, TrackKind),
    Grab(usize, Sender<Vec<Clip>>),
}

/// The clip buffer's taps (#1011): while recording, each person's tracks as they reach the call (ours off the call
/// bus, before echo cancelling; a friend's as received, before our gains), stamped on one clock as they're heard. The rings live on the taps' own thread, so a
/// Clip that copying minutes of audio never holds up the threads that feed them. Off, nothing is sent or kept.
#[derive(Clone)]
pub struct Taps {
    on: Arc<AtomicBool>,
    start: Instant,
    tx: Sender<Msg>,
}

impl Taps {
    /// The taps and their thread (it ends with the last clone).
    pub fn spawn() -> std::io::Result<Self> {
        let (tx, rx) = channel();
        std::thread::Builder::new()
            .name("pf-clip".into())
            .spawn(move || Recorder::default().run(&rx))?;
        Ok(Self {
            on: Arc::new(AtomicBool::new(false)),
            start: Instant::now(),
            tx,
        })
    }

    /// Starts keeping the last `minutes` of everyone (only once the roster shows our clip to everyone).
    pub fn start(&self, minutes: u32) {
        self.on.store(true, Ordering::Relaxed);
        let _ = self.tx.send(Msg::Start(minutes));
    }

    /// Stops and lets the rings' memory go.
    pub fn stop(&self) {
        self.on.store(false, Ordering::Relaxed);
        let _ = self.tx.send(Msg::Stop);
    }

    /// Our Mute or Deafen: our ring keeps time with silence, as friends hear us.
    pub fn muted(&self, muted: bool) {
        let _ = self.tx.send(Msg::Muted(muted));
    }

    /// A block of `who`'s `kind` track, interleaved stereo at [`RATE`], just arrived; it is heard `ahead` frames
    /// from now (a friend's queued in their engine slot).
    pub fn put(&self, who: &Who, kind: TrackKind, samples: &[f32], ahead: usize) {
        if self.on.load(Ordering::Relaxed) {
            let now = u64::try_from(self.start.elapsed().as_micros() * u128::from(RATE) / 1_000_000).unwrap_or(0);
            let end = now + (ahead + samples.len() / 2) as u64;
            let _ = self.tx.send(Msg::Put(who.clone(), kind, samples.to_vec(), end));
        }
    }

    /// A track ended: its ring goes (today's "a friend who leaves takes their ring").
    pub fn gone(&self, who: &Who, kind: TrackKind) {
        if self.on.load(Ordering::Relaxed) {
            let _ = self.tx.send(Msg::Gone(who.clone(), kind));
        }
    }

    /// Clip that: every person's last `frames` (fewer for a late joiner, padded at the start), lined up; a person
    /// silent the whole clip is left out. Empty while off. It waits for the taps' thread to copy minutes of audio:
    /// call it off the UI thread.
    #[must_use]
    pub fn grab(&self, frames: usize) -> Vec<Clip> {
        let (tx, rx) = channel();
        let _ = self.tx.send(Msg::Grab(frames, tx));
        rx.recv().unwrap_or_default()
    }
}

/// The taps' thread's state: `None` while off.
#[derive(Default)]
struct Recorder {
    minutes: u32,
    muted: bool,
    rings: Option<BTreeMap<(Who, TrackKind), Ring>>,
}

impl Recorder {
    fn run(mut self, rx: &Receiver<Msg>) {
        while let Ok(msg) = rx.recv() {
            self.take(msg);
        }
    }

    fn take(&mut self, msg: Msg) {
        match msg {
            Msg::Start(minutes) => {
                if self.rings.is_none() {
                    // fixed while on (as today)
                    self.minutes = minutes;
                    self.rings = Some(BTreeMap::new());
                }
            }
            Msg::Stop => self.rings = None,
            Msg::Muted(m) => self.muted = m,
            Msg::Put(who, kind, samples, end) => {
                let Some(rings) = self.rings.as_mut() else { return };
                let frames = samples.len() / 2;
                let friends = rings
                    .keys()
                    .filter_map(|(w, _)| w.as_ref())
                    .collect::<std::collections::BTreeSet<_>>()
                    .len();
                // 5 friends at most (a 6th is left out), our place always kept
                if who.is_some() && friends >= STREAMS - 1 && !rings.keys().any(|(w, _)| *w == who) {
                    return;
                }
                let ring = rings
                    .entry((who.clone(), kind))
                    .or_insert_with(|| Ring::new(self.minutes));
                let start = end.saturating_sub(frames as u64);
                if ring.filled > 0 && start > ring.end + GAP {
                    let gap = usize::try_from(start - ring.end)
                        .unwrap_or(usize::MAX)
                        .min(ring.pcm.len());
                    ring.put(&[], gap, start);
                }
                if who.is_none() && self.muted {
                    ring.put(&[], frames, end);
                } else {
                    let (l, r): (Vec<f32>, Vec<f32>) = samples.as_chunks::<2>().0.iter().map(|&[l, r]| (l, r)).unzip();
                    ring.put(&[&l, &r], frames, end);
                }
            }
            Msg::Gone(who, kind) => {
                if let Some(rings) = self.rings.as_mut() {
                    rings.remove(&(who, kind));
                }
            }
            Msg::Grab(frames, answer) => {
                let _ = answer.send(self.grab(frames));
            }
        }
    }

    fn grab(&self, frames: usize) -> Vec<Clip> {
        let Some(rings) = &self.rings else { return Vec::new() };
        let Some(end) = rings.values().map(|r| r.end).min() else {
            return Vec::new();
        };
        // a ring ahead of the earliest gives its extra too, which `align` cuts from its end
        let takes: Vec<Take> = rings
            .values()
            .map(|r| r.last(frames + usize::try_from(r.end - end).unwrap_or(0)))
            .collect();
        let mut people: BTreeMap<Who, Vec<i16>> = BTreeMap::new();
        for ((who, _), pcm) in rings.keys().zip(align(&takes, frames)) {
            let sum = people.entry(who.clone()).or_insert_with(|| vec![0; pcm.len()]);
            for (s, v) in sum.iter_mut().zip(pcm) {
                *s = s.saturating_add(v);
            }
        }
        people
            .into_iter()
            .filter(|(_, pcm)| pcm.iter().any(|&v| v != 0))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ring_keeps_the_last_samples_as_16_bit_mono() {
        let mut r = Ring::with_capacity(4);
        r.put(&[&[0.5, 2.0, -2.0]], 3, 3);
        assert_eq!(r.last(10).pcm, [16384, 32767, -32767], "clamped, only what it has");
        r.put(&[&[1.0, 0.0], &[0.0, 0.0]], 2, 5);
        assert_eq!(
            r.last(4),
            Take {
                end: 5,
                pcm: vec![32767, -32767, 16384, 0]
            }
        );
        r.put(&[], 1, 6);
        assert_eq!(r.last(2).pcm, [0, 0], "no input keeps time with silence");
        assert_eq!(Ring::new(1).pcm.len(), 2_880_000);
    }

    #[test]
    fn takes_line_up_on_the_clock() {
        let a = Take {
            end: 10,
            pcm: vec![1, 2, 3, 4],
        };
        let late = Take {
            end: 11,
            pcm: vec![7, 8, 9],
        }; // asked a frame later: one more sample
        assert_eq!(align(&[a.clone(), late], 10), [vec![1, 2, 3, 4], vec![0, 0, 7, 8]]);
        assert_eq!(align(&[a], 2), [vec![3, 4]], "at most the length asked");
        assert_eq!(align(&[], 5), Vec::<Vec<i16>>::new());
    }

    /// A recorder of 1 minute that has heard `puts`, as `(who, kind, value, frames, end)`.
    fn recorder(puts: &[(Who, TrackKind, f32, usize, u64)]) -> Recorder {
        let mut r = Recorder::default();
        r.take(Msg::Start(1));
        for (who, kind, v, frames, end) in puts {
            r.take(Msg::Put(who.clone(), *kind, vec![*v; frames * 2], *end));
        }
        r
    }

    #[test]
    fn a_clip_sums_each_persons_tracks_lined_up_and_leaves_out_the_silent() {
        use TrackKind::{Instrument, Voice};
        let (bob, cat) = (Some(MemberId(2)), Some(MemberId(3)));
        let mut r = recorder(&[
            (None, Voice, 0.25, 4, 4),
            (bob.clone(), Voice, 0.25, 4, 4),
            (bob.clone(), Instrument, 0.25, 3, 5), // a frame ahead on the clock
            (cat, Voice, 0.0, 4, 4),
        ]);
        let q = 8192; // 0.25 as 16-bit
        assert_eq!(
            r.grab(10),
            [(None, vec![q; 4]), (bob, vec![q, q, 2 * q, 2 * q])],
            "lined up on the earliest end, the instrument's start kept; cat, silent, left out"
        );
        r.take(Msg::Muted(true));
        r.take(Msg::Put(None, Voice, vec![0.5; 2], 5));
        let ours = &r.rings.as_ref().unwrap()[&(None, Voice)];
        assert_eq!(ours.last(2).pcm, [q, 0], "muted: our ring keeps time with silence");
        r.take(Msg::Stop);
        assert!(r.grab(10).is_empty() && r.rings.is_none(), "off holds nothing");
    }

    #[test]
    fn five_friends_at_most_and_our_place_is_kept() {
        let mut puts: Vec<_> = (1..8u32)
            .map(|i| (Some(MemberId(i)), TrackKind::Voice, 0.5, 1, 1))
            .chain([(Some(MemberId(1)), TrackKind::Instrument, 0.5, 1, 1)])
            .collect();
        puts.push((None, TrackKind::Voice, 0.5, 1, 1));
        let mut r = recorder(&puts);
        let rings = r.rings.as_ref().unwrap();
        assert_eq!(
            rings.len(),
            STREAMS + 1,
            "us and five friends, one with an instrument too"
        );
        assert!(rings.contains_key(&(None, TrackKind::Voice)));
        // a friend who leaves takes their ring and frees their place
        r.take(Msg::Gone(Some(MemberId(2)), TrackKind::Voice));
        r.take(Msg::Put(Some(MemberId(7)), TrackKind::Voice, vec![0.5; 2], 2));
        assert!(
            r.rings
                .as_ref()
                .unwrap()
                .contains_key(&(Some(MemberId(7)), TrackKind::Voice))
        );
    }

    #[test]
    fn a_track_that_left_stops_counting_and_a_gap_is_kept_as_silence() {
        let bob = Some(MemberId(2));
        let mut r = recorder(&[
            (None, TrackKind::Voice, 0.25, 2, 2),
            (bob.clone(), TrackKind::Voice, 0.25, 2, 2),
        ]);
        r.take(Msg::Gone(bob, TrackKind::Voice));
        // our track comes back after a gap of 0.5 s
        r.take(Msg::Put(None, TrackKind::Voice, vec![0.5; 2], 24_001));
        let clip = r.grab(24_001);
        let ours = &clip[0].1;
        assert_eq!(clip.len(), 1, "bob's ring went with him");
        assert_eq!(ours.len(), 24_001, "the clip ends now, not where bob left");
        assert_eq!((ours[0], ours[1], ours[2], ours[24_000]), (8192, 8192, 0, 16384));
    }

    #[test]
    fn off_the_taps_send_nothing() {
        let taps = Taps::spawn().unwrap();
        taps.put(&None, TrackKind::Voice, &[0.5; 960], 0);
        assert_eq!(taps.grab(480), []);
        taps.start(1);
        taps.put(&None, TrackKind::Voice, &[0.5; 960], 0);
        assert_eq!(taps.grab(480), [(None, vec![16384; 480])]);
        taps.stop();
        assert_eq!(taps.grab(480), []);
    }

    #[test]
    fn the_wav_header_is_right() {
        let w = wav16(&[1, -1], 48_000);
        assert_eq!(w.len(), 48);
        assert_eq!(&w[..4], b"RIFF");
        assert_eq!(u32::from_le_bytes([w[4], w[5], w[6], w[7]]), 40);
        assert_eq!(u32::from_le_bytes([w[24], w[25], w[26], w[27]]), 48_000);
        assert_eq!(&w[44..], [1, 0, 0xff, 0xff]);
    }

    #[test]
    fn nothing_is_kept_until_everyone_can_see_it() {
        assert_eq!(clip_state(false, 0, true, true, 0), ClipState::Off);
        assert_eq!(clip_state(true, 1_000, false, false, 3_000), ClipState::Asking);
        assert_eq!(clip_state(true, 1_000, true, false, 3_000), ClipState::Recording);
        assert_eq!(clip_state(true, 1_000, false, false, 7_000), ClipState::Refused);
        assert_eq!(
            clip_state(true, 1_000, false, true, 2_000),
            ClipState::Stopped,
            "dropped: off at once"
        );
    }
}
