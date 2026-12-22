//! The jam room's song in the engine (#1023): the loader opens each piece's file off the audio thread (a long one
//! streamed from disk, a short one decoded whole: [`crate::stream`], kept across songs), and the [`Player`] mixes
//! the song onto the monitor pair in the callback, with the transport (play, stop, seek, the cycle) and the
//! playhead. Nothing on the audio thread allocates or frees: a song arrives as an `Arc` through a ring and the one
//! it replaces goes back through another.
//!
//! Takes (#1028): the armed strips are tapped after their inserts (pf-audio's `Tap`) while the song plays and the
//! take records, from a block's edge; a writer thread streams each into its FLAC and says where its frames sat on
//! the playhead (`<file>.done`), so the app places it. The playhead the app reads is what's heard: the output's
//! latency taken off.

use std::collections::HashMap;
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Acquire, Ordering::Relaxed, Ordering::Release};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

use pf_audio::Tap;
use rtrb::{Consumer, Producer, RingBuffer};

use crate::stream::{CHUNK, Pool, Source};
use crate::wire::{JamArmTake, JamTakeDone, JamTrack, Request};

/// Messages the ring to the callback holds: far more than the main thread sends between two blocks.
const MESSAGES: usize = 256;
/// Old songs waiting to be dropped by the main thread.
const GARBAGE: usize = 16;
/// A take's ring: 2 s of stereo, far more than the writer's 20 ms rounds.
const TAKE_RING: usize = 2 * 2 * 48_000;
/// How often the take writer empties the rings.
const WRITE_EVERY: Duration = Duration::from_millis(20);
/// Jam stems: a Mix mode track each, read by an `InputSpec::Jam` strip (today's 16 strips in all).
pub(crate) const STEMS: usize = pf_audio::MAX_STRIPS;
/// The input channel of stem 0's left side: past the aux slots.
pub(crate) const STEM_BASE: usize = crate::edge::AUX_BASE + 2 * crate::edge::AUX;
/// The longest block whose stems are played; a longer one plays the song on the pair, as before Mix.
pub(crate) const STEM_FRAMES: usize = 4_096;
/// The most a stem is read ahead (pf-audio's compensation cap, 200 ms).
const MAX_AHEAD: u64 = 9_600;
/// The click: its length and level's decay, in samples.
const CLICK_LEN: f64 = 1_440.0;

/// The song as the callback plays it; positions in samples at 48 kHz.
#[derive(Default)]
pub(crate) struct Song {
    tracks: Vec<Track>,
    /// Some track plays into a stem.
    stems: bool,
    /// Never sent to friends, whatever the track Send says ([`Request::JamSong`]).
    private: bool,
}

struct Track {
    gain: f32,
    /// `pf_files::mixdown`'s balance: [left, right].
    bal: [f32; 2],
    mono: bool,
    pieces: Vec<Piece>,
    /// Into this stem instead of the pair.
    stem: Option<usize>,
}

struct Piece {
    audio: Source,
    start: u64,
    at: u64,
    /// Cut at the file's end.
    len: u64,
    gain: f64,
    fade_in: u64,
    fade_out: u64,
}

/// To the callback.
pub(crate) enum Msg {
    Song(Arc<Song>),
    /// From, and the count-in's samples before it.
    Play(f64, f64),
    Stop,
    Seek(f64),
    Loop(Option<(f64, f64)>),
    Click(Option<Click>),
    /// Play from, heard at (ms since the epoch on this clock).
    PlayAt(f64, f64),
    /// The click for everyone.
    Group(Option<Group>),
    /// How late the output is heard, in samples: taken off the playhead the app reads.
    Late(u64),
    /// The armed strips' taps, swapped into the engine; the old ones go back.
    Taps(Vec<Tap>),
    /// Record (while it plays), the request's number for [`Recording::acked`], and the playhead at which the take
    /// ends by itself (a punch-out, its latency past it).
    Record(bool, u64, Option<u64>),
    /// How far ahead each stem is read: its strip's latency, so its rack's output lands in time.
    Ahead([u64; STEMS]),
}

/// The metronome.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Click {
    on: bool,
    /// Samples a beat.
    beat: f64,
    beats: u32,
    level: f32,
}

/// The click for everyone: beats on a grid from `at` (ms since the epoch, this computer's clock), on while set.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Group {
    at: f64,
    /// Milliseconds a beat.
    beat_ms: f64,
    beats: u32,
    level: f32,
}

/// A take as the callback records it, read by its writer once it's over.
#[derive(Default)]
pub(crate) struct Recording {
    /// Tapping now: set and cleared on a block's edge.
    on: AtomicBool,
    /// The last [`Msg::Record`] the callback took.
    acked: AtomicU64,
    /// The playhead at the take's first frame after the count-in, the count-in's frames first in it, and every
    /// frame tapped.
    at: AtomicU64,
    head: AtomicU64,
    frames: AtomicU64,
    /// Takes begun: a take's writer whose count never moved reports none of the last take's numbers (#1206).
    begun: AtomicU64,
    /// The [`Msg::Record`] whose take the callback ended by itself at its punch-out: the main thread closes it.
    ended: AtomicU64,
}

/// A position from the wire: a negative or NaN one is 0.
fn sample(x: f64) -> u64 {
    x.round() as u64 // saturates: NaN and below 0 are 0
}

/// The key of a file held whole: one for all its pieces.
const WHOLE: i64 = i64::MIN;

/// Opens songs' files, keeping each while a song plays it: a file held whole by its path, a streamed one by its path
/// and where it sits on the playhead (its pieces' `start - at`), as each such place reads its own frames.
#[derive(Default)]
pub(crate) struct Loader {
    files: HashMap<(PathBuf, i64), Source>,
    /// None: every file is decoded whole.
    pool: Option<Pool>,
}

impl Song {
    /// Each streamed piece holds the frames playhead `at` reads (its first, if `at` is before it), so a jump there
    /// plays at once; a file several pieces share holds the earliest. `jump`: a seek or play just sent, whose frames
    /// the pieces under it decode first.
    fn cue(&self, at: u64, jump: Option<u64>) {
        let streams = || {
            self.tracks
                .iter()
                .flat_map(|t| &t.pieces)
                .filter_map(|p| match &p.audio {
                    Source::Stream(s) => Some((p, s)),
                    Source::Whole(_) => None,
                })
        };
        for (_, s) in streams() {
            s.cue_at.store(crate::stream::NONE, Relaxed);
        }
        for (p, s) in streams().filter(|(p, _)| at < p.start + p.len) {
            s.cue_at.fetch_min(p.at + at.saturating_sub(p.start), Relaxed);
        }
        if let Some(j) = jump {
            for (p, s) in streams().filter(|(p, _)| (p.start..p.start + p.len).contains(&j)) {
                s.need.store(p.at + (j - p.start), Relaxed); // a hint: the callback's next read moves it on
            }
        }
    }
}

impl Loader {
    /// The song for `tracks`: muted tracks and pieces whose file won't decode are left out (logged; tried again
    /// with the next song).
    pub(crate) fn song(&mut self, tracks: &[JamTrack]) -> Song {
        let (mut files, mut failed) = (HashMap::new(), std::collections::HashSet::new());
        let mut song = Song::default();
        for t in tracks.iter().filter(|t| !t.mute) {
            let mut pieces = Vec::new();
            for p in &t.pieces {
                let at = sample(p.at);
                let offset = sample(p.start).cast_signed().wrapping_sub(at.cast_signed());
                let kept = [WHOLE, offset].into_iter().find_map(|o| {
                    let k = (p.path.clone(), o);
                    let s = files.get(&k).cloned().or_else(|| self.files.remove(&k))?;
                    Some((k, s))
                });
                let got = match kept {
                    Some(x) => Some(x),
                    None if failed.contains(&p.path) => None,
                    None => self.open(&p.path, at).map(|s| {
                        let o = if matches!(s, Source::Whole(_)) { WHOLE } else { offset };
                        ((p.path.clone(), o), s)
                    }),
                };
                let Some((key, audio)) = got else {
                    failed.insert(p.path.clone());
                    continue;
                };
                files.insert(key, audio.clone());
                let frames = audio.frames();
                pieces.push(Piece {
                    start: sample(p.start),
                    at,
                    len: sample(p.len).min(frames.saturating_sub(at)),
                    gain: p.gain,
                    fade_in: sample(p.fade_in),
                    fade_out: sample(p.fade_out),
                    audio,
                });
            }
            let stem = t.stem.filter(|&k| k < STEMS);
            song.stems |= stem.is_some();
            song.tracks.push(Track {
                gain: t.gain as f32,
                bal: [(1.0 - t.pan).min(1.0) as f32, (1.0 + t.pan).min(1.0) as f32],
                mono: t.mono,
                pieces,
                stem,
            });
        }
        self.files = files; // files no song plays now go
        song
    }
}

impl Loader {
    fn new(pool: Option<Pool>) -> Self {
        Self {
            files: HashMap::new(),
            pool,
        }
    }

    /// `path` streamed (from `home` on) when long and there's a reader thread, else decoded whole.
    fn open(&self, path: &Path, home: u64) -> Option<Source> {
        let got = match &self.pool {
            Some(pool) => pool.open(path, home, u64::MAX),
            None => pf_files::Reader::open(path)
                .map_err(|e| e.to_string())
                .and_then(|mut r| crate::stream::whole(&mut r, u64::MAX)),
        };
        got.map_err(|e| eprintln!("jam: {} plays silence: {e}", path.display())) // stderr is engine.log
            .ok()
    }
}

/// The main thread's ends of a callback's [`Player`].
pub(crate) struct Ends {
    pub(crate) tx: Producer<Msg>,
    pub(crate) garbage: Consumer<Arc<Song>>,
    /// Taps the engine let go of.
    pub(crate) taps: Consumer<Vec<Tap>>,
}

/// How late the device is, in samples at 48 kHz.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Latency {
    /// A played note to its frame in a take: input plus output (the driver's, the converters').
    pub(crate) take: f64,
    /// The output alone: the playhead the app reads is this much behind what's rendered.
    pub(crate) output: u64,
    /// What `take` misses (converters, cables the driver doesn't report): the round trip Measure found on this
    /// device less `take`, kept per device.
    pub(crate) measured: f64,
}

/// The most a measured round trip may move a take: a second either way (today's offset field's range).
pub(crate) const MEASURED_MAX: f64 = 48_000.0;

/// The take under way: its writer thread and how to end it.
struct Writer {
    finish: Sender<Finish>,
    /// The armed strips, for each take's latency: each with its aux path's delay (see [`Control::latency_of`]).
    strips: Vec<(usize, Option<f64>)>,
    /// How late the output was heard when what it keeps began (see [`Control::kept`]): the take's place, wherever the
    /// output moves meanwhile.
    out: Option<f64>,
    /// The most the output moved from there since.
    moved: f64,
    /// The takes begun when it was armed, if none was under way.
    since: Option<u64>,
    /// The record request's point and punch-out ([`Request::JamRecord`]).
    from: Option<f64>,
    until: Option<f64>,
}

/// The end of a take, to its writer.
struct Finish {
    /// Done once the callback took this [`Msg::Record`] and stopped tapping; `None`: at once (no callback).
    seq: Option<u64>,
    /// Each take's latency.
    latency: Vec<f64>,
    /// See [`JamTakeDone::moved`].
    moved: f64,
    cycle: Option<(f64, f64)>,
}

/// The jam song on the engine's main thread: the loader thread's ends, the running callback's player, and what a
/// reopened device's player gets again (the song, the cycle, the playhead and whether it plays).
pub(crate) struct Control {
    load: Sender<(Vec<JamTrack>, bool)>,
    loaded: Receiver<Arc<Song>>,
    ends: Option<Ends>,
    song: Option<Arc<Song>>,
    playing: bool,
    /// Playing for everyone: from, and when that was heard ([`Request::JamPlayAt`]).
    shared_play: Option<(f64, f64)>,
    cycle: Option<(f64, f64)>,
    click: Option<Click>,
    group: Option<Group>,
    rec: Arc<Recording>,
    /// Record requests sent, numbered.
    seq: u64,
    /// The last record request: on, and its stop (see [`Msg::Record`]); sent again to a reopened device's player
    /// for a take armed while it was closed.
    recording: (bool, Option<u64>),
    /// Taps armed while no device is open, for the next one.
    held: Option<Vec<Tap>>,
    writer: Option<Writer>,
    latency: Latency,
    /// How late the monitor plays on another device (Hear friends on…), which then sets the output's part of
    /// [`Self::latency`]; `None`: on the device's own outputs.
    elsewhere: Option<f64>,
    /// Each strip's inserts' latency (pf-audio's `Event::Latency`).
    chains: Vec<usize>,
    adjust: f64,
    /// The strip reading each stem, and how far ahead each is read as last sent.
    stem_strips: [Option<usize>; STEMS],
    ahead: [u64; STEMS],
    /// The last seek or play's playhead.
    at: u64,
    /// Where the song goes on once a device opens: where the last one left it, or a seek or play sent since.
    pos: u64,
}

impl Control {
    /// Starts the loader thread: files are decoded there, never on the main thread (the watchdog) or the audio one.
    pub(crate) fn start() -> std::io::Result<Self> {
        let (load, songs) = mpsc::channel::<(Vec<JamTrack>, bool)>();
        let (done, loaded) = mpsc::channel();
        let pool = Pool::start()?;
        std::thread::Builder::new()
            .name("pf-engine-jam".into())
            .spawn(move || {
                let mut files = Loader::new(Some(pool));
                while let Ok(mut next) = songs.recv() {
                    while let Ok(newer) = songs.try_recv() {
                        next = newer; // only the newest is worth decoding
                    }
                    let mut song = files.song(&next.0);
                    song.private = next.1;
                    if done.send(Arc::new(song)).is_err() {
                        return;
                    }
                }
            })?;
        Ok(Self {
            load,
            loaded,
            ends: None,
            song: None,
            playing: false,
            shared_play: None,
            cycle: None,
            click: None,
            group: None,
            rec: Arc::default(),
            seq: 0,
            recording: (false, None),
            held: None,
            writer: None,
            latency: Latency::default(),
            elsewhere: None,
            chains: Vec::new(),
            adjust: 0.0,
            stem_strips: [None; STEMS],
            ahead: [0; STEMS],
            at: 0,
            pos: 0,
        })
    }

    /// A player for a new device's callback, sharing the take's record.
    pub(crate) fn player(&self) -> (Ends, Player) {
        player_with(Arc::clone(&self.rec))
    }

    /// A strip's inserts now delay it by `frames`.
    pub(crate) fn chain(&mut self, strip: usize, frames: usize) {
        if self.chains.len() <= strip {
            self.chains.resize(strip + 1, 0);
        }
        self.chains[strip] = frames;
        self.send_ahead(false);
    }

    /// The strips were rebuilt: strip `i` is the old strip `from[i]` (carried, its latency known) or new (none yet).
    pub(crate) fn remap(&mut self, from: &[Option<usize>]) {
        let old = std::mem::take(&mut self.chains);
        self.chains = from
            .iter()
            .map(|j| j.and_then(|j| old.get(j).copied()).unwrap_or(0))
            .collect();
        self.send_ahead(false);
    }

    /// The strips now: which reads each stem.
    pub(crate) fn stems(&mut self, inputs: impl IntoIterator<Item = crate::wire::InputSpec>) {
        self.stem_strips = [None; STEMS];
        for (i, input) in inputs.into_iter().enumerate() {
            if let crate::wire::InputSpec::Jam(k) = input
                && let Some(s) = self.stem_strips.get_mut(k)
            {
                s.get_or_insert(i);
            }
        }
        self.send_ahead(false);
    }

    /// Tells the player each stem's read-ahead when it changed (or `always`).
    fn send_ahead(&mut self, always: bool) {
        let chains = &self.chains;
        let ahead = self
            .stem_strips
            .map(|s| s.and_then(|s| chains.get(s)).map_or(0, |&f| (f as u64).min(MAX_AHEAD)));
        if always || ahead != self.ahead {
            self.ahead = ahead;
            self.send(Msg::Ahead(ahead));
        }
    }

    /// Arms `takes` (`mono[i]`: strip `i` reads one input, so its take is one channel; `aux[i]`: strip `i` reads an
    /// aux source, which reaches it this many frames after the sound), ending any take before.
    pub(crate) fn arm(
        &mut self,
        takes: Vec<JamArmTake>,
        adjust: f64,
        mono: impl Fn(usize) -> bool,
        aux: impl Fn(usize) -> Option<f64>,
    ) {
        self.finish();
        self.adjust = if adjust.is_finite() { adjust } else { 0.0 };
        let mut taps = Vec::with_capacity(takes.len());
        let mut files = Vec::with_capacity(takes.len());
        for t in takes {
            let (ring, from) = RingBuffer::new(TAKE_RING);
            taps.push(Tap {
                strip: t.strip,
                dry: t.dry,
                ring,
                dropped: 0,
            });
            // a dry copy starts the rack's latency late, so it lines up with the take (today's `lag`)
            let lag = if t.dry {
                self.chains.get(t.strip).copied().unwrap_or(0)
            } else {
                0
            };
            files.push((from, t.path, mono(t.strip), lag));
        }
        let strips: Vec<(usize, Option<f64>)> = taps.iter().map(|t| (t.strip, aux(t.strip))).collect();
        if self.ends.is_some() {
            self.send(Msg::Taps(taps));
        } else {
            self.held = Some(taps); // a device reopening (#1227): they go to its player
        }
        if files.is_empty() {
            return;
        }
        let (finish, done) = mpsc::channel();
        let rec = Arc::clone(&self.rec);
        // tapping already (armed mid-take): these taps join the take under way
        let since = (!rec.on.load(Acquire)).then(|| rec.begun.load(Acquire));
        // its place as it stands now, kept in `<file>.rec` for an engine that dies mid-take
        let guess = Finish {
            seq: None,
            latency: strips
                .iter()
                .map(|&(s, a)| self.latency_of(s, a, self.output()))
                .collect(),
            moved: 0.0,
            cycle: self.cycle,
        };
        let spawned = std::thread::Builder::new()
            .name("pf-engine-take".into())
            .spawn(move || write_takes(files, &rec, since, &done, &guess));
        match spawned {
            Ok(_) => {
                self.writer = Some(Writer {
                    finish,
                    strips,
                    out: None,
                    moved: 0.0,
                    since,
                    from: None,
                    until: None,
                });
            }
            Err(e) => eprintln!("jam: no take writer: {e}"),
        }
    }

    /// How late a played note is in strip `s`'s take: the device's, what Measure found it misses, the strip's
    /// inserts' and the adjust. A strip on an aux source (an app, a virtual cable: today's browser strips) hears the
    /// song through the device's output but comes in through `aux` frames of its own path, not the device's input.
    /// `out`: how late that output is heard.
    fn latency_of(&self, s: usize, aux: Option<f64>, out: f64) -> f64 {
        let chain = self.chains.get(s).copied().unwrap_or(0) as f64;
        let path = aux.map_or(self.latency.take - self.latency.output as f64 + out, |a| out + a);
        path + self.latency.measured + chain + self.adjust
    }

    /// How late what the callback renders is heard: the monitor device's when it plays elsewhere, else the device's.
    fn output(&self) -> f64 {
        self.elsewhere.unwrap_or(self.latency.output as f64)
    }

    /// The monitor now plays on another device `late` frames after the callback, or on the device's own (`None`):
    /// what a take keeps from now on is placed by it, and the playhead and the group click follow it.
    pub(crate) fn monitor_late(&mut self, late: Option<f64>) {
        if late == self.elsewhere {
            return;
        }
        self.elsewhere = late;
        let out = self.output();
        self.send(Msg::Late(out.round() as u64));
        let kept = self.kept();
        let Some(w) = &mut self.writer else { return };
        let Some(was) = w.out else { return };
        if kept {
            w.moved = w.moved.max((out - was).abs());
        } else {
            w.out = Some(out);
            self.recording.1 = self.stop(); // the punch-out waits for the latency
            self.send(Msg::Record(true, self.seq, self.recording.1));
        }
    }

    /// Whether the take under way plays what it keeps: past its count-in, and the pre-roll to the record point.
    fn kept(&self) -> bool {
        let (Some(w), rec) = (&self.writer, &self.rec) else {
            return false;
        };
        let begun = w.since.is_none_or(|b| rec.begun.load(Acquire) != b);
        let past = rec.frames.load(Relaxed).checked_sub(rec.head.load(Relaxed));
        begun && past.is_some_and(|p| w.from.is_none_or(|f| rec.at.load(Relaxed) + p >= sample(f)))
    }

    /// Where the callback ends the take under way by itself: once its slowest strip's frames reach the punch-out.
    fn stop(&self) -> Option<u64> {
        let w = self.writer.as_ref()?;
        let out = w.out.unwrap_or_else(|| self.output());
        let slowest = (w.strips.iter().map(|&(s, a)| self.latency_of(s, a, out))).fold(0.0, f64::max);
        Some(sample((w.until? + slowest).ceil()))
    }

    /// Ends the take under way, if any: its writer closes the files once the callback stops tapping.
    fn finish(&mut self) {
        self.held = None;
        let Some(w) = self.writer.take() else { return };
        let seq = self.ends.is_some().then_some(self.seq);
        let out = w.out.unwrap_or_else(|| self.output());
        let latency = w.strips.iter().map(|&(s, a)| self.latency_of(s, a, out)).collect();
        let _ = w.finish.send(Finish {
            seq,
            latency,
            moved: w.moved,
            cycle: self.cycle,
        });
    }

    /// Records (from the record point `from` on, up to the punch-out `until`) or ends the take.
    fn record(&mut self, on: bool, until: Option<f64>, from: Option<f64>) {
        self.seq += 1;
        let out = self.output();
        let mut stop = None;
        if on && let Some(w) = &mut self.writer {
            (w.from, w.until) = (from, until);
            if self.ends.is_some() {
                w.out.get_or_insert(out);
            }
            stop = self.stop();
        }
        self.recording = (on, stop);
        self.send(Msg::Record(on, self.seq, stop));
        if !on {
            self.finish();
        }
    }

    /// Measure found a round trip of `frames` on the open device: takes are placed by it from now on. What it
    /// adds to the driver's report, to be kept for this device.
    pub(crate) fn measured(&mut self, frames: f64) -> f64 {
        self.latency.measured = (frames - self.latency.take).clamp(-MEASURED_MAX, MEASURED_MAX);
        self.latency.measured
    }

    /// A `Jam…` request; others are ignored.
    pub(crate) fn request(&mut self, request: Request) {
        match request {
            Request::JamSong { tracks, private } => {
                let _ = self.load.send((tracks, private)); // the loader lives as long as the process
            }
            Request::JamPlay { from, lead } => {
                self.playing = true;
                self.shared_play = None;
                self.send(Msg::Play(from, lead));
            }
            Request::JamStop => {
                self.playing = false;
                self.send(Msg::Stop);
                self.record(false, None, None);
            }
            Request::JamRecord { on, until, from } => self.record(on, until, from),
            Request::JamClick { on, bpm, beats, level } => {
                self.click = (bpm.is_finite() && bpm > 0.0).then(|| Click {
                    on,
                    beat: 48_000.0 * 60.0 / bpm.clamp(20.0, 300.0),
                    beats: beats.clamp(1, 12),
                    level: level.clamp(0.0, 1.0) as f32,
                });
                self.send(Msg::Click(self.click));
            }
            Request::JamPlayAt { from, at } => {
                self.playing = true;
                self.shared_play = Some((from, at));
                self.send(Msg::PlayAt(from, at));
            }
            Request::JamGroupClick {
                on,
                at,
                bpm,
                beats,
                level,
            } => {
                self.group = (on && at.is_finite() && bpm.is_finite() && bpm > 0.0).then(|| Group {
                    at,
                    beat_ms: 60_000.0 / bpm.clamp(20.0, 300.0),
                    beats: beats.clamp(1, 12),
                    level: level.clamp(0.0, 1.0) as f32,
                });
                self.send(Msg::Group(self.group));
            }
            Request::JamSeek { to } => {
                self.shared_play = None;
                self.send(Msg::Seek(to));
            }
            Request::JamLoop { span } => {
                self.cycle = span;
                self.send(Msg::Loop(span));
            }
            _ => {}
        }
    }

    /// A new device's player, given the song, the cycle and the playhead where the last one left them, and how late
    /// the device is.
    pub(crate) fn opened(&mut self, ends: Ends, latency: Latency) {
        self.ends = Some(ends);
        self.latency = latency;
        if let Some(s) = self.song.clone() {
            self.send(Msg::Song(s));
        }
        self.send(Msg::Loop(self.cycle));
        self.send(Msg::Click(self.click));
        self.send(Msg::Group(self.group));
        self.send(Msg::Late(self.output().round() as u64));
        self.send_ahead(true);
        let pos = self.pos as f64;
        self.send(match self.shared_play {
            Some((from, at)) if self.playing => self.where_everyone_is(from, at),
            _ if self.playing => Msg::Play(pos, 0.0),
            _ => Msg::Seek(pos),
        });
        // a take armed while it was closed (the app carrying a take on across a reopen, #1227) starts here
        if let Some(taps) = self.held.take() {
            self.send(Msg::Taps(taps));
        }
        let out = self.output();
        if let (Some(w), true) = (&mut self.writer, self.recording.0) {
            w.out = Some(out);
            self.recording.1 = self.stop(); // by this device's latency, not the closed one's
            self.send(Msg::Record(true, self.seq, self.recording.1));
        }
    }

    /// A play for everyone (`from`, heard at `at`) on a device that opens after it began: from where the others are now,
    /// the cycle's wraps counted.
    fn where_everyone_is(&self, from: f64, at: f64) -> Msg {
        let now = wall_ms();
        let on = from + (now - at).max(0.0) * 48.0;
        let on = match self.cycle {
            Some((a, b)) if b > a && from < b && on >= b => a + (on - a) % (b - a),
            _ => on,
        };
        Msg::PlayAt(on, at.max(now))
    }

    /// The device closed: its player went with it, and a take ends there. `pos`: the playhead it left, if one ran.
    pub(crate) fn closed(&mut self, pos: Option<u64>) {
        self.ends = None;
        self.pos = pos.unwrap_or(self.pos);
        self.rec.on.store(false, Release);
        self.finish();
    }

    /// Hands decoded songs to the player and drops the ones it gave back; closes a take the callback punched out.
    pub(crate) fn tick(&mut self) {
        if self.writer.is_some() && self.seq > 0 && self.rec.ended.load(Acquire) == self.seq {
            self.finish();
        }
        while let Ok(song) = self.loaded.try_recv() {
            self.song = Some(Arc::clone(&song));
            self.send(Msg::Song(song));
        }
        if let Some(e) = &mut self.ends {
            while e.garbage.pop().is_ok() {}
            while e.taps.pop().is_ok() {}
        }
    }

    fn send(&mut self, m: Msg) {
        // the song's streams hold where the next jump lands: the cycle's start, else the last seek or play
        let mut jump = None;
        if let Msg::Seek(to) | Msg::Play(to, _) | Msg::PlayAt(to, _) = m {
            self.at = sample(to);
            jump = Some(self.at);
            if self.ends.is_none() {
                self.pos = self.at;
            }
        }
        if matches!(
            m,
            Msg::Song(_) | Msg::Seek(_) | Msg::Play(..) | Msg::PlayAt(..) | Msg::Loop(_)
        ) && let Some(song) = &self.song
        {
            song.cue(self.cycle.map_or(self.at, |(a, _)| sample(a)), jump);
        }
        if let Some(e) = &mut self.ends {
            let _ = e.tx.push(m); // full only if the callback stopped running: a reopen sends the state again
        }
    }
}

/// One take's FLAC as it's written.
struct TakeOut {
    from: Consumer<f32>,
    path: PathBuf,
    mono: bool,
    flac: Option<pf_files::FlacStream>,
    file: Option<std::fs::File>,
    error: Option<String>,
    written: u64,
    /// The silence written first.
    lag: usize,
    l: Vec<f32>,
    r: Vec<f32>,
}

impl TakeOut {
    /// Creates the file; `lag` frames of silence first (a dry copy's), not counted as tapped.
    fn open(from: Consumer<f32>, path: PathBuf, mono: bool, lag: usize) -> Self {
        let mut t = Self {
            from,
            path,
            mono,
            flac: None,
            file: None,
            error: None,
            written: 0,
            lag,
            l: Vec::new(),
            r: Vec::new(),
        };
        let made = pf_files::FlacStream::new(if mono { 1 } else { 2 }, 48_000)
            .map_err(|e| e.to_string())
            .and_then(|mut flac| {
                let mut f = std::fs::File::create_new(&t.path).map_err(|e| e.to_string())?;
                f.write_all(&flac.head()).map_err(|e| e.to_string())?;
                let pad = vec![0.0; lag];
                let bytes = if mono {
                    flac.push(&[&pad])
                } else {
                    flac.push(&[&pad, &pad])
                };
                f.write_all(&bytes).map_err(|e| e.to_string())?;
                Ok((flac, f))
            });
        match made {
            Ok((flac, f)) => (t.flac, t.file) = (Some(flac), Some(f)),
            Err(e) => t.error = Some(e),
        }
        t.keep_place(None);
        t
    }

    /// `<file>.rec` while it's open: its place once it taps (`None` before), for [`recover`].
    fn keep_place(&self, place: Option<&JamTakeDone>) {
        if let Err(e) = write_json(&rec_file(&self.path), &place) {
            eprintln!("jam: {}: {e}", self.path.display()); // stderr is engine.log
        }
    }

    /// Everything in the ring onto the file (dropped, after a write failed).
    fn drain(&mut self) {
        let Ok(chunk) = self.from.read_chunk(self.from.slots() & !1) else {
            return;
        };
        let (a, b) = chunk.as_slices();
        self.l.clear();
        self.r.clear();
        for pair in a.as_chunks::<2>().0.iter().chain(b.as_chunks::<2>().0) {
            self.l.push(pair[0]);
            self.r.push(pair[1]);
        }
        chunk.commit_all();
        self.written += self.l.len() as u64;
        let (Some(flac), Some(file)) = (&mut self.flac, &mut self.file) else {
            return;
        };
        let bytes = if self.mono {
            flac.push(&[&self.l])
        } else {
            flac.push(&[&self.l, &self.r])
        };
        // the length so far into STREAMINFO with each new frame: a crash leaves a file that knows its length
        let wrote = file.write_all(&bytes).and_then(|()| {
            if bytes.is_empty() {
                return Ok(());
            }
            file.seek(SeekFrom::Start(pf_files::FLAC_LENGTH_AT))?;
            file.write_all(&flac.length())?;
            file.seek(SeekFrom::End(0)).map(drop)
        });
        if let Err(e) = wrote {
            self.error = Some(e.to_string());
            self.file = None;
        }
    }

    /// The last frame and the length, then `<file>.done`.
    fn close(mut self, mut done: JamTakeDone) {
        if let (Some(flac), Some(file)) = (&mut self.flac, &mut self.file) {
            let (last, length) = flac.finish();
            let closed = file
                .write_all(&last)
                .and_then(|()| file.seek(SeekFrom::Start(pf_files::FLAC_LENGTH_AT)))
                .and_then(|_| file.write_all(&length))
                .and_then(|()| file.sync_all());
            if let Err(e) = closed {
                self.error = Some(e.to_string());
            }
        }
        done.frames = self.written + self.lag as u64;
        done.error = self.error.take();
        tell_done(&self.path, &done);
    }
}

/// `path` with `.<ext>` added.
fn beside(path: &Path, ext: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".");
    name.push(ext);
    PathBuf::from(name)
}

/// `<file>.rec`: a take still open, and its place once it taps.
pub(crate) fn rec_file(path: &Path) -> PathBuf {
    beside(path, "rec")
}

/// JSON through a `.tmp`: the reader gets it whole or not at all.
fn write_json(to: &Path, v: &impl serde::Serialize) -> std::io::Result<()> {
    let tmp = beside(to, "tmp");
    std::fs::write(&tmp, serde_json::to_vec(v).map_err(std::io::Error::other)?)?;
    std::fs::rename(&tmp, to)
}

/// `<file>.done`: the app lands the take by it.
fn write_done(path: &Path, done: &JamTakeDone) -> std::io::Result<()> {
    write_json(&beside(path, "done"), done)
}

/// `<file>.done`, then its `.rec` goes. A full disk keeps the `.rec`: the app lands the take by it at its next launch.
fn tell_done(path: &Path, done: &JamTakeDone) {
    match write_done(path, done) {
        Ok(()) => drop(std::fs::remove_file(rec_file(path))),
        Err(e) => eprintln!("jam: {}: {e}", path.display()), // stderr is engine.log
    }
}

/// On the app's side, before the engine is told: `<file>.rec` says the take isn't over, so one the engine never opens
/// is told by [`recover`] too.
pub(crate) fn mark_armed(path: &Path) {
    if let Err(e) = write_json(&rec_file(path), &None::<JamTakeDone>) {
        eprintln!("jam: {}: {e}", path.display());
    }
}

/// On the app's side, after its engine died: a take it left open (its `<file>.rec`) gets its `.done`, placed where
/// it began tapping with the length its FLAC's header has (every whole frame written), empty if it never tapped, or
/// an error if no engine opened it.
pub(crate) fn recover(path: &Path) {
    let Ok(kept) = std::fs::read(rec_file(path)) else {
        return;
    };
    let place = serde_json::from_slice::<Option<JamTakeDone>>(&kept).ok().flatten();
    let done = place.map_or(
        JamTakeDone {
            at: 0,
            head: 0,
            frames: 0,
            latency: 0.0,
            cycle: None,
            dropped: 0,
            moved: 0.0,
            error: (!path.exists()).then(|| "the audio engine wasn't running".into()),
        },
        |d| JamTakeDone {
            frames: pf_files::flac_length(path).unwrap_or(0),
            ..d
        },
    );
    tell_done(path, &done);
}

/// The take writer: empties the rings into the files every [`WRITE_EVERY`], and once told the take is over (and
/// the callback has stopped tapping), closes them.
/// `since`: the takes begun when it was armed, if none was under way; `guess`: its place as armed, kept in
/// `<file>.rec` once it taps.
fn write_takes(
    files: Vec<(Consumer<f32>, PathBuf, bool, usize)>,
    rec: &Recording,
    since: Option<u64>,
    finish: &Receiver<Finish>,
    guess: &Finish,
) {
    let mut outs: Vec<TakeOut> = files
        .into_iter()
        .map(|(from, path, mono, lag)| TakeOut::open(from, path, mono, lag))
        .collect();
    let mut asked: Option<Finish> = None;
    let over = |f: &Finish| {
        f.seq
            .is_none_or(|s| rec.acked.load(Acquire) >= s && !rec.on.load(Acquire))
    };
    let tapped = || since.is_none_or(|b| rec.begun.load(Acquire) != b);
    let mut placed = false;
    loop {
        outs.iter_mut().for_each(TakeOut::drain);
        if !placed && tapped() {
            placed = true;
            for (i, out) in outs.iter().enumerate() {
                out.keep_place(Some(&JamTakeDone {
                    at: rec.at.load(Relaxed),
                    head: rec.head.load(Relaxed),
                    frames: 0,
                    latency: guess.latency.get(i).copied().unwrap_or(0.0),
                    cycle: guess.cycle,
                    dropped: 0,
                    moved: 0.0,
                    error: None,
                }));
            }
        }
        if asked.as_ref().is_some_and(over) {
            break;
        }
        match finish.recv_timeout(WRITE_EVERY) {
            Ok(f) => asked = Some(f),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                asked.get_or_insert(Finish {
                    seq: None,
                    latency: Vec::new(),
                    moved: 0.0,
                    cycle: None,
                });
            }
        }
    }
    outs.iter_mut().for_each(TakeOut::drain); // what came in after the last round
    let f = asked.unwrap_or(Finish {
        seq: None,
        latency: Vec::new(),
        moved: 0.0,
        cycle: None,
    });
    let (at, head, frames) = if tapped() {
        (rec.at.load(Relaxed), rec.head.load(Relaxed), rec.frames.load(Relaxed))
    } else {
        (0, 0, 0) // stopped before it played: an empty take
    };
    for (i, out) in outs.into_iter().enumerate() {
        let done = JamTakeDone {
            at,
            head,
            frames: 0,
            latency: f.latency.get(i).copied().unwrap_or(0.0),
            cycle: f.cycle,
            dropped: frames.saturating_sub(out.written),
            moved: f.moved,
            error: None,
        };
        out.close(done);
    }
}

/// The song and transport on the audio thread.
pub(crate) struct Player {
    rx: Consumer<Msg>,
    garbage: Producer<Arc<Song>>,
    /// Taps the engine let go of, back to the main thread.
    taps_back: Producer<Vec<Tap>>,
    song: Option<Arc<Song>>,
    pos: u64,
    playing: bool,
    cycle: Option<(u64, u64)>,
    /// The count-in left: the click alone, the playhead held.
    lead: u64,
    click: Option<Click>,
    group: Option<Group>,
    /// A play for everyone waiting for its moment: from, and when it is heard.
    pending: Option<(f64, f64)>,
    /// Frames rendered, and where this device's clock sat against the wall's at its first (see `heard_at`).
    rendered: u64,
    anchor: Option<f64>,
    /// How late the output is heard.
    late: u64,
    /// Where it last started playing, and the frames played since (both for the heard playhead across a wrap).
    started: u64,
    run: u64,
    /// New taps for the engine.
    taps: Option<Vec<Tap>>,
    record: bool,
    /// The punch-out: once the take's frames reach this playhead, it ends by itself.
    stop: Option<u64>,
    tapping: bool,
    rec: Arc<Recording>,
    ahead: [u64; STEMS],
    /// The clicks of the last render, left then right, when kept apart from the song ([`Player::clicks_apart`]).
    clicks: Box<[f32]>,
}

/// A player and its main-thread ends (tests; the host's comes from [`Control::player`]).
#[cfg(test)]
pub(crate) fn player() -> (Ends, Player) {
    player_with(Arc::default())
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

fn player_with(rec: Arc<Recording>) -> (Ends, Player) {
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
        ahead: [0; STEMS],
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
    pub(crate) fn begin(&mut self) -> (Option<Vec<Tap>>, bool) {
        self.take_messages();
        // the punch-out: frames tapped after the count-in, counted from where the take began (a cycle's wrap
        // can't hide it), have reached the stop; the main thread closes the files
        if self.tapping
            && let Some(stop) = self.stop
        {
            let rec = &self.rec;
            let past = rec.frames.load(Relaxed).saturating_sub(rec.head.load(Relaxed));
            if rec.at.load(Relaxed) + past >= stop {
                self.record = false;
                self.stop = None;
                rec.ended.store(rec.acked.load(Relaxed), Release);
            }
        }
        let want = self.record && self.playing;
        if want != self.tapping {
            if want {
                self.rec.at.store(self.pos, Relaxed);
                self.rec.head.store(self.lead, Relaxed);
                self.rec.frames.store(0, Relaxed);
                self.rec.begun.fetch_add(1, Release);
            }
            self.tapping = want;
            self.rec.on.store(want, Release);
        }
        (self.taps.take(), self.tapping)
    }

    /// The engine's old taps, to be dropped on the main thread.
    pub(crate) fn give_back(&mut self, taps: Vec<Tap>) {
        if let Err(rtrb::PushError::Full(taps)) = self.taps_back.push(taps) {
            std::mem::forget(taps); // only past 16 arms between two main-thread rounds; never free it here
        }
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
    fn heard_at(&mut self, wall: f64) -> f64 {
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
        }
        if self.tapping {
            self.rec.frames.fetch_add(frames as u64, Relaxed);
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
            if let Some(song) = &self.song {
                mix(song, self.pos, n as usize, done, &mut l, &mut r, stems.is_some());
                if let Some(s) = stems.as_deref_mut() {
                    self.mix_stems(song, n as usize, done, frames, s);
                }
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
    /// `ahead` further on, wrapping at the cycle's end as the playhead will.
    fn mix_stems(&self, song: &Song, count: usize, offset: usize, frames: usize, stems: &mut [f32]) {
        let wrap = self.cycle.filter(|&(a, b)| b > a && self.pos < b);
        for track in &song.tracks {
            let Some(stem) = track.stem else { continue };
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
                mix_track(track, at, m, offset + done, &mut left, &mut right, true);
                done += m;
            }
        }
    }

    /// The playhead as heard: `late` behind, back across the cycle's wrap once it has wrapped, never before where
    /// it started.
    fn heard(&self) -> u64 {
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

    fn take_messages(&mut self) {
        while let Ok(m) = self.rx.peek() {
            // a song swaps in only when the old one has a way back to the main thread: never freed here
            if matches!(m, Msg::Song(_)) && self.song.is_some() && self.garbage.slots() == 0 {
                return;
            }
            let Ok(m) = self.rx.pop() else { return };
            match m {
                Msg::Song(s) => {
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
                Msg::Taps(t) => {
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
            }
        }
    }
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
fn wall_ms() -> f64 {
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
    stem: bool,
) {
    // into a stem at unity: its gain and pan are its strip's fader and pan, after the rack
    let (gain, bal) = if stem {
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

#[cfg(test)]
#[allow(clippy::float_cmp)] // exact values are the point
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use assert_no_alloc::assert_no_alloc;

    use super::{Click, Control, Msg, Piece, Song, TakeOut, Track, beside, player, rec_file, recover};
    use crate::wire::{JamArmTake, JamTakeDone, Request};

    fn piece(audio: Vec<Vec<f32>>, start: u64, at: u64, len: u64) -> Piece {
        Piece {
            audio: crate::stream::Source::Whole(Arc::new(audio)),
            start,
            at,
            len,
            gain: 1.0,
            fade_in: 0,
            fade_out: 0,
        }
    }

    fn track(pieces: Vec<Piece>) -> Track {
        Track {
            gain: 1.0,
            bal: [1.0, 1.0],
            mono: false,
            pieces,
            stem: None,
        }
    }

    /// One block of `n` frames; the pair and the playhead.
    fn block(p: &mut super::Player, n: usize) -> (Vec<f32>, Vec<f32>, u64, bool) {
        let (mut l, mut r) = (vec![0.0; n], vec![0.0; n]);
        let (pos, on) = assert_no_alloc(|| p.process(Some(&mut l), Some(&mut r), n));
        (l, r, pos, on)
    }

    #[test]
    fn a_piece_plays_its_window_with_gain_fades_and_balance() {
        let (mut ends, mut p) = player();
        let ramp: Vec<f32> = (0..100).map(|i| i as f32 / 100.0).collect();
        let mut clip = piece(vec![ramp.clone()], 10, 20, 40);
        clip.gain = 0.5;
        clip.fade_in = 4;
        let mut t = track(vec![clip]);
        t.bal = [1.0, 0.5]; // pan 0.5
        t.gain = 2.0;
        assert!(
            ends.tx
                .push(Msg::Song(Arc::new(Song {
                    private: false,
                    tracks: vec![t],
                    stems: false
                })))
                .is_ok()
        );
        assert!(ends.tx.push(Msg::Play(0.0, 0.0)).is_ok());
        let (left, right, pos, on) = block(&mut p, 64);
        assert_eq!((pos, on), (64, true));
        assert!(left[..10].iter().all(|&x| x == 0.0), "silence before it starts");
        assert_eq!(left[10], 0.0, "the fade starts at 0");
        assert_eq!(left[12], ramp[22] * 0.5 * 0.5 * 2.0, "halfway up the fade");
        assert_eq!(left[30], ramp[40] * 0.5 * 2.0);
        assert_eq!(right[30], left[30] * 0.5);
        assert!(left[50..].iter().all(|&x| x == 0.0), "its 40 samples end at 50");
    }

    #[test]
    fn a_stem_track_plays_into_its_stem_read_ahead_and_wraps_at_the_cycle() {
        let (mut ends, mut p) = player();
        let ramp: Vec<f32> = (0..100).map(|i| i as f32 / 100.0).collect();
        let mut ramped = track(vec![piece(vec![ramp.clone()], 0, 0, 100)]);
        ramped.stem = Some(1);
        let plain = track(vec![piece(vec![vec![0.25; 100]], 0, 0, 100)]);
        let song = Song {
            private: false,
            tracks: vec![ramped, plain],
            stems: true,
        };
        let mut ahead = [0; super::STEMS];
        ahead[1] = 8;
        assert!(ends.tx.push(Msg::Song(Arc::new(song))).is_ok());
        assert!(ends.tx.push(Msg::Ahead(ahead)).is_ok());
        assert!(ends.tx.push(Msg::Loop(Some((0.0, 40.0)))).is_ok());
        assert!(ends.tx.push(Msg::Play(0.0, 0.0)).is_ok());
        let frames = 48;
        let (mut l, mut r) = (vec![0.0; frames], vec![0.0; frames]);
        let mut stems = vec![9.0; 2 * super::STEMS * frames];
        assert_no_alloc(|| {
            p.take_messages();
            p.render_at(0.0, Some(&mut l), Some(&mut r), Some(&mut stems), frames);
        });
        assert!(l.iter().all(|&x| x == 0.25), "only the plain track on the pair");
        assert!(stems[..2 * frames].iter().all(|&x| x == 0.0), "stem 0 plays nothing");
        let (sl, sr) = stems[2 * frames..4 * frames].split_at(frames);
        assert_eq!(sl[0], ramp[8], "read 8 ahead");
        assert_eq!(sl[31], ramp[39], "up to the cycle's end");
        assert_eq!(sl[32], ramp[0], "then from its start, as the playhead will be");
        assert_eq!(sr[39], ramp[7]);
        assert_eq!(sr[40], ramp[8], "the playhead wrapped: 8 ahead of 0");
    }

    #[test]
    fn a_stem_is_read_ahead_by_its_strips_latency_which_follows_it_through_a_rebuild() {
        use crate::wire::InputSpec;
        let mut c = super::Control::start().unwrap();
        c.stems([InputSpec::Mono(0), InputSpec::Jam(0)]);
        c.chain(1, 64);
        assert_eq!(c.ahead[0], 64);
        c.remap(&[Some(1), None]); // the jam strip moved up; a new strip came in after it
        c.stems([InputSpec::Jam(0), InputSpec::Mono(0)]);
        assert_eq!(c.ahead[0], 64, "carried with its strip");
        c.remap(&[None, Some(0)]);
        assert_eq!(c.ahead[0], 0, "a new strip has none until it reports");
    }

    #[test]
    fn without_stems_a_stem_track_plays_on_the_pair() {
        let (mut ends, mut p) = player();
        let mut t = track(vec![piece(vec![vec![0.5; 8]], 0, 0, 8)]);
        t.stem = Some(0);
        let song = Song {
            private: false,
            tracks: vec![t],
            stems: true,
        };
        assert!(ends.tx.push(Msg::Song(Arc::new(song))).is_ok());
        assert!(ends.tx.push(Msg::Play(0.0, 0.0)).is_ok());
        let (l, ..) = block(&mut p, 4);
        assert_eq!(l[0], 0.5, "a block too long for stems still plays it");
    }

    #[test]
    fn a_mono_track_downmixes_and_the_sum_is_clamped() {
        let (mut ends, mut p) = player();
        let mut t = track(vec![piece(vec![vec![0.2; 8], vec![0.6; 8]], 0, 0, 8)]);
        t.mono = true;
        let loud = track(vec![piece(vec![vec![0.9; 8]], 0, 0, 8)]);
        assert!(
            ends.tx
                .push(Msg::Song(Arc::new(Song {
                    private: false,
                    tracks: vec![t],
                    stems: false
                })))
                .is_ok()
        );
        assert!(ends.tx.push(Msg::Play(0.0, 0.0)).is_ok());
        let (l, r, ..) = block(&mut p, 4);
        assert_eq!((l[0], r[0]), (0.4, 0.4));
        // a song swapped mid-play keeps the playhead; the old one comes back to be dropped
        let mut t = track(vec![piece(vec![vec![0.9; 8]], 0, 0, 8)]);
        t.mono = true;
        assert!(
            ends.tx
                .push(Msg::Song(Arc::new(Song {
                    private: false,
                    tracks: vec![t, loud],
                    stems: false
                })))
                .is_ok()
        );
        let (l, _, pos, _) = block(&mut p, 4);
        assert_eq!((l[0], pos), (1.0, 8));
        assert!(ends.garbage.pop().is_ok());
    }

    #[test]
    fn stop_seek_and_the_cycle_move_the_playhead() {
        let (mut ends, mut p) = player();
        assert_eq!(block(&mut p, 32).2, 0, "stopped, it stays");
        assert!(ends.tx.push(Msg::Loop(Some((100.0, 150.0)))).is_ok());
        assert!(ends.tx.push(Msg::Play(90.0, 0.0)).is_ok());
        assert_eq!(block(&mut p, 32).2, 122);
        assert_eq!(block(&mut p, 32).2, 100 + (154 - 150), "wrapped at the cycle's end");
        assert!(ends.tx.push(Msg::Seek(200.0)).is_ok());
        assert_eq!(block(&mut p, 32).2, 232, "after the cycle, it plays on");
        assert!(ends.tx.push(Msg::Stop).is_ok());
        assert_eq!(block(&mut p, 32), (vec![0.0; 32], vec![0.0; 32], 232, false));
        assert!(ends.tx.push(Msg::Seek(-5.0)).is_ok());
        assert_eq!(block(&mut p, 32).2, 0);
    }

    #[test]
    fn a_full_garbage_ring_holds_the_new_song_back() {
        let (mut ends, mut p) = player();
        for _ in 0..=super::GARBAGE + 1 {
            assert!(ends.tx.push(Msg::Song(Arc::new(Song::default()))).is_ok());
        }
        block(&mut p, 1);
        assert_eq!(ends.garbage.slots(), super::GARBAGE);
        assert_eq!(ends.tx.slots(), super::MESSAGES - 1, "one waits");
        while ends.garbage.pop().is_ok() {}
        block(&mut p, 1);
        assert_eq!(ends.tx.slots(), super::MESSAGES);
    }

    #[test]
    fn a_count_in_clicks_with_the_playhead_held_then_plays() {
        let (mut ends, mut p) = player();
        let click = Click {
            on: false,
            beat: 100.0,
            beats: 4,
            level: 0.5,
        };
        assert!(ends.tx.push(Msg::Click(Some(click))).is_ok());
        assert!(ends.tx.push(Msg::Play(1_000.0, 400.0)).is_ok());
        let (l, _, pos, on) = block(&mut p, 300);
        assert_eq!((pos, on), (1_000, true), "held through the count-in");
        assert!(l[..100].iter().any(|x| x.abs() > 0.1), "a beat at the count-in's start");
        assert!(l[100..110].iter().any(|x| x.abs() > 0.1), "and the next");
        let (l, _, pos, _) = block(&mut p, 300);
        assert_eq!(pos, 1_200, "100 more of count-in, then 200 played");
        assert!(
            l[150..].iter().all(|&x| x == 0.0),
            "the metronome off: no click once it plays"
        );
    }

    /// Into the call: kept apart, the count-in and the click for everyone never reach the pair (friends get the
    /// pair with the track bus); the clicks are there for the monitor, and the playhead runs as before.
    #[test]
    fn clicks_kept_apart_stay_off_the_pair() {
        let (mut ends, p) = player();
        let mut p = p.clicks_apart();
        let click = Click {
            on: true,
            beat: 100.0,
            beats: 4,
            level: 0.5,
        };
        let g = super::Group {
            at: 0.0,
            beat_ms: 10.0,
            beats: 4,
            level: 0.5,
        };
        assert!(ends.tx.push(Msg::Click(Some(click))).is_ok());
        assert!(ends.tx.push(Msg::Group(Some(g))).is_ok());
        assert!(ends.tx.push(Msg::Play(1_000.0, 400.0)).is_ok());
        p.take_messages();
        let (mut l, mut r) = (vec![0.0; 300], vec![0.0; 300]);
        let (pos, on) = assert_no_alloc(|| p.render_at(0.0, Some(&mut l), Some(&mut r), None, 300));
        assert_eq!((pos, on), (1_000, true), "held through the count-in");
        assert!(l.iter().chain(&r).all(|&x| x == 0.0), "no click in the pair");
        let (cl, cr) = p.clicks(300).unwrap();
        assert!(cl[..100].iter().any(|x| x.abs() > 0.1) && cl == cr, "the clicks, apart");
        assert!(p.clicks(super::STEM_FRAMES + 1).is_none());
    }

    /// A block of `n` frames heard from room-local time `t0` ms.
    fn block_at(p: &mut super::Player, t0: f64, n: usize) -> (Vec<f32>, u64, bool) {
        p.take_messages();
        let (mut l, mut r) = (vec![0.0; n], vec![0.0; n]);
        let (pos, on) = p.render_at(t0, Some(&mut l), Some(&mut r), None, n);
        (l, pos, on)
    }

    #[test]
    fn a_group_click_beats_on_its_grid_in_local_time_and_none_before_the_first() {
        let (mut ends, mut p) = player();
        // beats 10 ms (480 frames) apart from t = 1_000 ms
        let g = super::Group {
            at: 1_000.0,
            beat_ms: 10.0,
            beats: 4,
            level: 0.5,
        };
        assert!(ends.tx.push(Msg::Group(Some(g))).is_ok());
        p.take_messages();
        // a block heard from 995 ms: its frame 240 is 1_000 ms, the first beat; before it, silence
        let (l, _, on) = block_at(&mut p, 995.0, 1_000);
        assert!(!on, "the song isn't playing");
        assert!(l[..240].iter().all(|&x| x == 0.0), "nothing before beat 0");
        assert!(l[241..260].iter().any(|x| x.abs() > 0.1), "beat 0 sounds at frame 240");
        // the next beat is 480 frames on
        assert!(l[721..740].iter().any(|x| x.abs() > 0.1), "beat 1 at frame 720");
        // a second app 3 ms later by its clock hears the same beat 144 frames earlier in its block
        let (l2, _, _) = block_at(&mut p, 998.0, 1_000);
        assert!(l2[..96].iter().all(|&x| x == 0.0));
        assert!(l2[97..120].iter().any(|x| x.abs() > 0.1), "beat 0 at frame 96");
    }

    #[test]
    fn a_play_at_waits_for_its_moment_then_starts_mid_block_or_late_further_on() {
        let (mut ends, mut p) = player();
        let ones: Vec<f32> = vec![1.0; 100_000];
        let t = track(vec![piece(vec![ones], 0, 0, 100_000)]);
        assert!(
            ends.tx
                .push(Msg::Song(Arc::new(Song {
                    private: false,
                    tracks: vec![t],
                    stems: false
                })))
                .is_ok()
        );
        assert!(ends.tx.push(Msg::PlayAt(2_000.0, 1_010.0)).is_ok());
        let (l, _, on) = block_at(&mut p, 1_000.0, 240); // 5 ms: not yet
        assert!(!on && l.iter().all(|&x| x == 0.0), "waits");
        let (l, pos, on) = block_at(&mut p, 1_005.0, 480); // its 240th frame is 1_010 ms
        assert!(on);
        assert!(l[..240].iter().all(|&x| x == 0.0) && l[240] == 1.0, "starts mid-block");
        assert_eq!(pos, 2_240, "from 2_000, 240 frames in");
        // another PlayAt already 2 ms late: it starts at frame 0, 96 frames further on
        assert!(ends.tx.push(Msg::PlayAt(2_000.0, 1_008.0)).is_ok());
        let (l, pos, on) = block_at(&mut p, 1_010.0, 100);
        assert!(on && l[0] == 1.0);
        assert_eq!(pos, 2_000 + 96 + 100);
    }

    #[test]
    fn the_anchor_drops_at_once_and_rises_slowly() {
        let (_, mut p) = player();
        let a = p.heard_at(1_000.0);
        p.rendered += 480;
        let late = p.heard_at(1_000.0 + 10.0 + 8.0); // a callback 8 ms late
        assert!(
            (late - (a + 10.0)).abs() < 0.05,
            "a late callback barely moves it: {late} vs {a}"
        );
        p.rendered += 480;
        let early = p.heard_at(1_000.0 + 20.0 - 1.0);
        assert!(
            (early - (a + 20.0 - 1.0)).abs() < 1e-9,
            "an earlier reading wins at once"
        );
    }

    #[test]
    fn the_playhead_read_is_what_is_heard() {
        let (mut ends, mut p) = player();
        assert!(ends.tx.push(Msg::Late(50)).is_ok());
        assert!(ends.tx.push(Msg::Loop(Some((0.0, 1_000.0)))).is_ok());
        assert!(ends.tx.push(Msg::Play(500.0, 0.0)).is_ok());
        assert_eq!(block(&mut p, 20).2, 500, "never before where it started");
        assert_eq!(block(&mut p, 100).2, 570);
        for _ in 0..4 {
            block(&mut p, 100);
        }
        assert_eq!(
            block(&mut p, 20).2,
            990,
            "wrapped to 40, heard 50 behind: before the wrap"
        );
        assert_eq!(block(&mut p, 20).2, 10);
    }

    /// Why the app sends Play before Record when a punch restarts a playing song: a block can land between the two, and a
    /// Record taken then starts the take at the old playhead.
    #[test]
    fn a_record_ahead_of_its_restart_is_placed_at_the_old_playhead() {
        use std::sync::atomic::Ordering::Relaxed;
        let run = |first: Msg, then: Msg| {
            let (mut ends, mut p) = player();
            assert!(ends.tx.push(Msg::Play(0.0, 0.0)).is_ok());
            p.begin();
            p.render(None, None, None, 128);
            assert!(ends.tx.push(first).is_ok());
            p.begin(); // the two reach different blocks
            p.render(None, None, None, 128);
            assert!(ends.tx.push(then).is_ok());
            p.begin();
            p.rec.at.load(Relaxed)
        };
        let record = || Msg::Record(true, 1, None);
        let play = || Msg::Play(48_000.0, 0.0);
        assert_eq!(run(record(), play()), 128, "the old playhead");
        assert_eq!(run(play(), record()), 48_128, "where the song restarted, one block on");
    }

    #[test]
    fn a_take_starts_and_ends_on_block_edges_with_its_count_in() {
        use std::sync::atomic::Ordering::Relaxed;
        let (mut ends, mut p) = player();
        let taps = Vec::new();
        assert!(ends.tx.push(Msg::Taps(taps)).is_ok());
        assert!(ends.tx.push(Msg::Record(true, 1, None)).is_ok());
        let (got, on) = p.begin();
        assert!(got.is_some() && !on, "armed, but stopped: no tapping");
        assert!(ends.tx.push(Msg::Play(4_800.0, 256.0)).is_ok());
        let (_, on) = p.begin();
        assert!(on);
        p.render(None, None, None, 128);
        p.begin();
        p.render(None, None, None, 128);
        p.begin();
        p.render(None, None, None, 128);
        assert!(ends.tx.push(Msg::Record(false, 2, None)).is_ok());
        let (_, on) = p.begin();
        assert!(!on);
        let rec = &p.rec;
        assert_eq!(
            (
                rec.at.load(Relaxed),
                rec.head.load(Relaxed),
                rec.frames.load(Relaxed),
                rec.acked.load(Relaxed)
            ),
            (4_800, 256, 384, 2)
        );
        assert!(!rec.on.load(Relaxed));
        assert_eq!(p.render(None, None, None, 128).0, 5_056, "the song plays on");
    }

    /// #1103: a take cut off (a crash) before it closes still has its length in STREAMINFO: every whole frame.
    #[test]
    fn a_take_cut_off_mid_way_knows_its_length() {
        let dir = std::env::temp_dir().join(format!("pf-jam-cut-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.flac");
        let _ = std::fs::remove_file(&path);
        let (mut ring, from) = rtrb::RingBuffer::new(2 * 5_000);
        for k in 0..2 * 5_000 {
            ring.push((k as f32 / 10_000.0).sin() * 0.5).unwrap();
        }
        let mut out = TakeOut::open(from, path.clone(), true, 0);
        out.drain(); // 5 000 frames: one whole frame of 4 096 written, the rest held
        let bytes = std::fs::read(&path).unwrap();
        drop(out); // never closed
        let _ = std::fs::remove_dir_all(&dir);
        let at = pf_files::FLAC_LENGTH_AT as usize;
        let info = u64::from_be_bytes(bytes[at..at + 8].try_into().unwrap());
        assert_eq!(info & ((1 << 36) - 1), 4_096, "the length in its header");
        let audio = pf_files::decode(bytes, Some("flac")).unwrap();
        assert_eq!(audio.samples.len(), 4_096);
    }

    /// #1206: a take stopped before it played once reported the last take's place and every frame of it dropped.
    #[test]
    fn a_take_stopped_before_it_played_reports_none_of_the_last_one() {
        use std::sync::atomic::Ordering::Relaxed;
        let dir = std::env::temp_dir().join(format!("pf-jam-untapped-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.flac");
        let _ = std::fs::remove_file(&path);
        let mut c = Control::start().unwrap();
        // the last take, through a player sharing the record
        let (mut e, mut p) = c.player();
        assert!(e.tx.push(Msg::Record(true, 1, None)).is_ok());
        assert!(e.tx.push(Msg::Play(4_800.0, 2_400.0)).is_ok());
        p.begin();
        p.render(None, None, None, 128);
        assert!(e.tx.push(Msg::Record(false, 2, None)).is_ok());
        p.begin();
        assert_eq!(c.rec.frames.load(Relaxed), 128);
        c.arm(
            vec![JamArmTake {
                strip: 0,
                path: path.clone(),
                dry: false,
            }],
            0.0,
            |_| true,
            |_| None,
        );
        c.request(Request::JamStop); // no device: the writer closes at once
        let d = done_of(&path);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!((d.at, d.head, d.frames, d.dropped), (0, 0, 0, 0), "{d:?}");
    }

    /// `<file>.done`, waited for.
    fn done_of(path: &std::path::Path) -> JamTakeDone {
        let done = path.with_extension("flac.done");
        let end = std::time::Instant::now() + Duration::from_secs(5);
        while !done.exists() && std::time::Instant::now() < end {
            std::thread::sleep(Duration::from_millis(10));
        }
        serde_json::from_slice(&std::fs::read(&done).unwrap()).unwrap()
    }

    /// #1120: a punch-out ends the take by itself on the first block edge where its frames (past the count-in,
    /// counted from where it began, so a cycle's wrap can't hide the stop) reach it, and says so.
    #[test]
    fn a_punch_out_ends_the_take_on_the_block_edge_its_frames_reach() {
        use std::sync::atomic::Ordering::Relaxed;
        let (mut ends, mut p) = player();
        assert!(ends.tx.push(Msg::Loop(Some((4_800.0, 5_000.0)))).is_ok());
        assert!(ends.tx.push(Msg::Record(true, 3, Some(5_300))).is_ok());
        assert!(ends.tx.push(Msg::Play(4_800.0, 256.0)).is_ok());
        let mut blocks = 0;
        while assert_no_alloc(|| {
            let (_, on) = p.begin();
            p.render(None, None, None, 128);
            on
        }) {
            blocks += 1;
            assert!(blocks < 100, "it never ended");
        }
        // 256 of count-in, then 500 past 4 800 is 756 frames: the sixth block's edge, 768
        let rec = &p.rec;
        assert_eq!((blocks, rec.frames.load(Relaxed), rec.ended.load(Relaxed)), (6, 768, 3));
        assert!(!rec.on.load(Relaxed) && p.playing, "the song plays on");
    }

    /// #1120: the stop is the punch-out plus the slowest armed strip's latency (the device's, what Measure found,
    /// its inserts'), and the main thread closes a take the callback ended; Measure keeps what the driver missed.
    #[test]
    fn the_punch_out_waits_for_the_slowest_strip_and_the_take_closes_itself() {
        let dir = std::env::temp_dir().join(format!("pf-jam-punch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut c = Control::start().unwrap();
        let (e, mut p) = c.player();
        let latency = super::Latency {
            take: 100.0,
            output: 0,
            measured: 0.0,
        };
        c.opened(e, latency);
        assert_eq!(c.measured(128.0), 28.0, "the round trip less the driver's report");
        c.chain(1, 64);
        let take = |strip, name: &str| JamArmTake {
            strip,
            path: dir.join(name),
            dry: false,
        };
        c.arm(vec![take(0, "a.flac"), take(1, "b.flac")], 2.0, |_| true, |_| None);
        c.request(Request::JamRecord {
            on: true,
            until: Some(1_000.0),
            from: None,
        });
        c.request(Request::JamPlay { from: 0.0, lead: 0.0 });
        p.begin();
        assert_eq!(
            p.stop,
            Some(1_000 + 100 + 28 + 64 + 2),
            "strip 1's inserts are the slowest"
        );
        while p.begin().1 {
            p.render(None, None, None, 128);
        }
        c.tick();
        let (first, second) = (done_of(&dir.join("a.flac")), done_of(&dir.join("b.flac")));
        let _ = std::fs::remove_dir_all(&dir);
        // ten blocks tapped (no engine fed the rings: all of them dropped here)
        assert_eq!(
            (first.dropped, first.latency, second.latency),
            (1_280, 130.0, 194.0),
            "{first:?} {second:?}"
        );
    }

    /// Any input records (#1125): a strip on an aux source (an app, a virtual cable) is placed by the device's output
    /// and its own path in, not the device's input; a device strip beside it by the device's round trip.
    #[test]
    fn an_aux_strips_take_is_placed_by_its_own_path_in() {
        let dir = std::env::temp_dir().join(format!("pf-jam-aux-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut c = Control::start().unwrap();
        let (e, mut p) = c.player();
        let latency = super::Latency {
            take: 100.0,
            output: 40,
            measured: 0.0,
        };
        c.opened(e, latency);
        let take = |strip, name: &str| JamArmTake {
            strip,
            path: dir.join(name),
            dry: false,
        };
        c.arm(
            vec![take(0, "mic.flac"), take(1, "app.flac")],
            2.0,
            |_| true,
            |s| (s == 1).then_some(300.0),
        );
        c.request(Request::JamRecord {
            on: true,
            until: Some(1_000.0),
            from: None,
        });
        c.request(Request::JamPlay { from: 0.0, lead: 0.0 });
        p.begin();
        assert_eq!(p.stop, Some(1_000 + 40 + 300 + 2), "the aux strip is the slowest");
        while p.begin().1 {
            p.render(None, None, None, 128);
        }
        c.tick();
        let (mic, app) = (done_of(&dir.join("mic.flac")), done_of(&dir.join("app.flac")));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!((mic.latency, app.latency), (102.0, 342.0), "{mic:?} {app:?}");
    }

    /// #1323: with the monitor on another device (Hear friends on…), takes are placed by that device's output, not
    /// the device's; the playhead's lateness follows it, and back on the device's own outputs it is the device's.
    #[test]
    fn takes_follow_the_monitor_device_when_it_plays_elsewhere() {
        let dir = std::env::temp_dir().join(format!("pf-jam-elsewhere-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut c = Control::start().unwrap();
        let (e, mut p) = c.player();
        c.monitor_late(Some(70.0)); // set before the device's player starts, as the host does
        let latency = super::Latency {
            take: 100.0,
            output: 40,
            measured: 0.0,
        };
        c.opened(e, latency);
        p.begin();
        assert_eq!(p.late, 70, "the playhead is the monitor device's late");
        let take = |strip, name: &str| JamArmTake {
            strip,
            path: dir.join(name),
            dry: false,
        };
        c.arm(
            vec![take(0, "mic.flac"), take(1, "app.flac")],
            2.0,
            |_| true,
            |s| (s == 1).then_some(300.0),
        );
        c.request(Request::JamRecord {
            on: true,
            until: Some(1_000.0),
            from: None,
        });
        c.request(Request::JamPlay { from: 0.0, lead: 0.0 });
        while p.begin().1 {
            p.render(None, None, None, 128);
        }
        c.tick();
        let (mic, app) = (done_of(&dir.join("mic.flac")), done_of(&dir.join("app.flac")));
        let _ = std::fs::remove_dir_all(&dir);
        // the device's input (100 − 40) and the monitor's 70; the app's own 300 and the monitor's 70
        assert_eq!((mic.latency, app.latency), (132.0, 372.0), "{mic:?} {app:?}");
        c.monitor_late(None);
        p.begin();
        assert_eq!(p.late, 40, "back on the device's own outputs");
    }

    /// #1393's review: the headphones friends play on drop out mid-take: the whole take keeps the delay it started
    /// with, and the next one gets the new output's. A take's start counts, not when it was armed.
    #[test]
    fn a_take_keeps_the_output_delay_it_started_with() {
        let dir = std::env::temp_dir().join(format!("pf-jam-outmoved-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut c = Control::start().unwrap();
        let (e, mut p) = c.player();
        c.monitor_late(Some(1.0));
        let latency = super::Latency {
            take: 100.0,
            output: 40,
            measured: 0.0,
        };
        c.opened(e, latency);
        let mut late = Vec::new();
        for (name, during) in [("one.flac", 960.0), ("two.flac", 500.0)] {
            c.arm(
                vec![JamArmTake {
                    strip: 0,
                    path: dir.join(name),
                    dry: false,
                }],
                0.0,
                |_| true,
                |_| None,
            );
            if name == "one.flac" {
                c.monitor_late(Some(9_600.0)); // Bluetooth, 200 ms
            }
            c.request(Request::JamRecord {
                on: true,
                until: None,
                from: None,
            });
            c.request(Request::JamPlay { from: 0.0, lead: 0.0 });
            p.begin();
            p.render(None, None, None, 128);
            c.monitor_late(Some(during));
            c.request(Request::JamStop);
            p.begin();
            let done = done_of(&dir.join(name));
            late.push((done.latency, done.moved));
        }
        let _ = std::fs::remove_dir_all(&dir);
        // the device's input (100 − 40) and the output each started on, and how far it moved from there
        assert_eq!(late, [(9_660.0, 8_640.0), (1_020.0, 460.0)]);
    }

    /// #1396: headphones that drop out during the count-in, or the pre-roll before the record point, left the whole
    /// take placed by them.
    #[test]
    fn a_take_is_placed_by_the_output_it_begins_on_not_its_count_ins() {
        let dir = std::env::temp_dir().join(format!("pf-jam-countin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut c = Control::start().unwrap();
        let (e, mut p) = c.player();
        let latency = super::Latency {
            take: 100.0,
            output: 40,
            measured: 0.0,
        };
        c.opened(e, latency);
        for (name, lead, from) in [("click.flac", 256.0, None), ("roll.flac", 0.0, Some(256.0))] {
            c.monitor_late(Some(9_600.0)); // Bluetooth, 200 ms
            c.arm(
                vec![JamArmTake {
                    strip: 0,
                    path: dir.join(name),
                    dry: false,
                }],
                0.0,
                |_| true,
                |_| None,
            );
            c.request(Request::JamRecord {
                on: true,
                until: Some(1_000.0),
                from,
            });
            c.request(Request::JamPlay { from: 0.0, lead });
            assert!(p.begin().1);
            p.render(None, None, None, 128);
            c.monitor_late(None); // before what is kept begins
            let mut blocks = 1;
            while p.begin().1 {
                p.render(None, None, None, 128);
                blocks += 1;
                assert!(blocks < 100, "the punch-out waits for the headphones that are gone");
            }
            // up to 1 000, and the 100 a note played there takes to come in
            assert_eq!(blocks, (lead as u64 + 1_100).div_ceil(128), "{name}");
            c.tick();
            let done = done_of(&dir.join(name));
            assert_eq!((done.latency, done.moved), (100.0, 0.0), "{name}");
            c.request(Request::JamStop);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #1396: a play for everyone sent while the device is closed joins the others where they are once it opens, not
    /// where they began; a play of one's own goes on where it was.
    #[test]
    fn a_play_for_everyone_is_in_time_when_its_device_opens_late() {
        let mut c = Control::start().unwrap();
        let ms = |at: f64| super::wall_ms() - at;
        c.request(Request::JamPlayAt {
            from: 48_000.0,
            at: ms(1_000.0),
        });
        let (e, mut p) = c.player();
        c.opened(e, super::Latency::default());
        p.begin();
        let (pos, playing) = p.render(None, None, None, 128);
        assert!(playing && (96_000..144_000).contains(&pos), "{pos}");
        // past the cycle's end: wrapped as everyone's is
        c.closed(Some(pos));
        c.request(Request::JamLoop {
            span: Some((48_000.0, 72_000.0)),
        });
        c.request(Request::JamPlayAt {
            from: 48_000.0,
            at: ms(10_000.0),
        });
        let (e, mut p) = c.player();
        c.opened(e, super::Latency::default());
        p.begin();
        let (pos, _) = p.render(None, None, None, 128);
        assert!((48_000..=72_000).contains(&pos), "{pos}");
        c.request(Request::JamLoop { span: None });
        c.closed(Some(pos));
        c.request(Request::JamPlay {
            from: 9_600.0,
            lead: 0.0,
        });
        let (e, mut p) = c.player();
        c.opened(e, super::Latency::default());
        p.begin();
        assert_eq!(p.render(None, None, None, 128), (9_728, true));
    }

    /// Whether `path` goes: a take's `.rec` does just after its `.done` is there.
    fn goes(path: &std::path::Path) -> bool {
        let end = std::time::Instant::now() + Duration::from_secs(5);
        while path.exists() && std::time::Instant::now() < end {
            std::thread::sleep(Duration::from_millis(10));
        }
        !path.exists()
    }

    /// #1227: a take armed and recording while the device is closed (the app carrying a take on across a reopen)
    /// starts at the reopened device's first block, where the playhead went on.
    #[test]
    fn a_take_armed_while_the_device_is_closed_starts_once_it_reopens() {
        use std::sync::atomic::Ordering::Relaxed;
        let dir = std::env::temp_dir().join(format!("pf-jam-reopen-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.flac");
        let mut c = Control::start().unwrap();
        let (e, _gone) = c.player();
        c.opened(e, super::Latency::default());
        c.request(Request::JamPlay { from: 0.0, lead: 0.0 });
        c.closed(Some(9_600));
        c.arm(
            vec![JamArmTake {
                strip: 0,
                path: path.clone(),
                dry: false,
            }],
            0.0,
            |_| true,
            |_| None,
        );
        c.request(Request::JamRecord {
            on: true,
            until: None,
            from: None,
        });
        let (e, mut p) = c.player();
        c.opened(e, super::Latency::default());
        let (taps, on) = assert_no_alloc(|| p.begin());
        assert!(taps.is_some_and(|t| t.len() == 1) && on, "armed and tapping");
        assert_eq!(p.rec.at.load(Relaxed), 9_600);
        p.render(None, None, None, 128);
        // #1245: its place kept beside it once it taps, for an engine that dies
        let rec = rec_file(&path);
        let end = std::time::Instant::now() + Duration::from_secs(5);
        let kept = loop {
            let k = std::fs::read(&rec)
                .ok()
                .and_then(|b| serde_json::from_slice::<Option<JamTakeDone>>(&b).ok())
                .flatten();
            if k.is_some() || std::time::Instant::now() > end {
                break k;
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        c.request(Request::JamStop);
        p.begin();
        let d = done_of(&path);
        let gone = goes(&rec);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(kept.map(|k| k.at), Some(9_600));
        assert_eq!((d.at, d.dropped), (9_600, 128), "{d:?}");
        assert!(gone, "a closed take's .rec goes");
    }

    /// #1245: an engine that died mid-take left its `.rec`; the app's side gives it a `.done` placed where it began,
    /// as long as its FLAC's header says (every whole frame), and an empty one to a take that never tapped.
    #[test]
    fn a_dead_engines_take_is_closed_by_what_it_kept() {
        let dir = std::env::temp_dir().join(format!("pf-jam-dead-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (mut ring, from) = rtrb::RingBuffer::new(2 * 5_000);
        for _ in 0..2 * 5_000 {
            ring.push(0.25).unwrap();
        }
        let (cut, idle, never) = (dir.join("cut.flac"), dir.join("idle.flac"), dir.join("never.flac"));
        let mut out = TakeOut::open(from, cut.clone(), true, 0);
        out.drain();
        let place = JamTakeDone {
            at: 4_800,
            head: 256,
            frames: 0,
            latency: 130.0,
            cycle: Some((0.0, 96_000.0)),
            dropped: 0,
            moved: 0.0,
            error: None,
        };
        out.keep_place(Some(&place));
        drop(out); // never closed: the engine died
        drop(TakeOut::open(rtrb::RingBuffer::new(2).1, idle.clone(), true, 0)); // armed, never tapped
        std::fs::write(&never, b"").unwrap();
        for p in [&cut, &idle, &never] {
            recover(p);
        }
        let (a, b) = (done_of(&cut), done_of(&idle));
        let gone = !rec_file(&cut).exists() && !rec_file(&idle).exists();
        let untouched = !beside(&never, "done").exists();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            a,
            JamTakeDone { frames: 4_096, ..place },
            "one whole frame of the 5 000"
        );
        assert_eq!((b.at, b.frames), (0, 0), "empty: the app drops it");
        assert!(gone && untouched, "only open takes are closed, once");
    }

    /// #1245: a punched take cut by a device close ends there; armed again with the same punch while it's closed
    /// (the app carrying it on), it goes on from the reopened device's first block and ends by itself at the
    /// punch-out plus its latency, on that block's edge.
    #[test]
    fn a_punched_take_cut_by_a_close_goes_on_to_its_punch_out() {
        let dir = std::env::temp_dir().join(format!("pf-jam-punch-close-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let latency = super::Latency {
            take: 100.0,
            output: 0,
            measured: 0.0,
        };
        let arm = |c: &mut Control, name: &str| {
            c.arm(
                vec![JamArmTake {
                    strip: 0,
                    path: dir.join(name),
                    dry: false,
                }],
                0.0,
                |_| true,
                |_| None,
            );
            c.request(Request::JamRecord {
                on: true,
                until: Some(1_000.0),
                from: None,
            });
        };
        let mut c = Control::start().unwrap();
        let (e, mut p) = c.player();
        c.opened(e, latency);
        arm(&mut c, "a.flac");
        c.request(Request::JamPlay { from: 0.0, lead: 0.0 });
        for _ in 0..3 {
            // the taps the engine would keep: dropped here, off the audio thread
            let taps = assert_no_alloc(|| {
                let (taps, _) = p.begin();
                p.render(None, None, None, 128);
                taps
            });
            drop(taps);
        }
        c.closed(Some(640));
        let first = done_of(&dir.join("a.flac"));
        arm(&mut c, "b.flac");
        let (e, mut p) = c.player();
        c.opened(e, latency);
        let mut blocks = 0;
        loop {
            let (taps, on) = assert_no_alloc(|| {
                let (taps, on) = p.begin();
                if on {
                    p.render(None, None, None, 128);
                }
                (taps, on)
            });
            drop(taps);
            if !on {
                break;
            }
            blocks += 1;
            assert!(blocks < 100, "it never ended");
        }
        c.tick();
        let second = done_of(&dir.join("b.flac"));
        let _ = std::fs::remove_dir_all(&dir);
        // no engine fed the rings: every frame tapped shows as dropped
        assert_eq!((first.at, first.dropped), (0, 384), "{first:?}");
        // from 640 to the stop at 1 100 is 460 frames: the fourth block's edge
        assert_eq!((second.at, second.dropped, blocks), (640, 512, 4), "{second:?}");
    }

    /// #1363's review: a `.done` that can't be written (a full disk; here a folder in its place) keeps the `.rec`, by
    /// which the app lands the take later, whether the engine closes it or the client after a crash.
    #[test]
    fn a_take_whose_done_cant_be_written_keeps_its_rec() {
        let dir = std::env::temp_dir().join(format!("pf-jam-full-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let place = JamTakeDone {
            at: 4_800,
            head: 0,
            frames: 0,
            latency: 0.0,
            cycle: None,
            dropped: 0,
            moved: 0.0,
            error: None,
        };
        let mut left = Vec::new();
        for crashed in [false, true] {
            let path = dir.join(format!("{crashed}.flac"));
            std::fs::create_dir_all(beside(&path, "done").join("x")).unwrap();
            let out = TakeOut::open(rtrb::RingBuffer::new(2).1, path.clone(), true, 0);
            out.keep_place(Some(&place));
            if crashed {
                drop(out);
                recover(&path);
            } else {
                out.close(place.clone());
            }
            left.push(rec_file(&path).exists());
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(left, [true, true]);
    }

    /// #1121: a dry copy's file starts with its lag of silence, then what was tapped; its `.done` counts both.
    #[test]
    fn a_dry_copy_starts_its_lag_late() {
        let dir = std::env::temp_dir().join(format!("pf-jam-dry-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("d.flac");
        let (mut ring, from) = rtrb::RingBuffer::new(2 * 1_000);
        for _ in 0..2 * 1_000 {
            ring.push(0.5).unwrap();
        }
        let mut out = TakeOut::open(from, path.clone(), true, 100);
        out.drain();
        out.close(JamTakeDone {
            at: 0,
            head: 0,
            frames: 0,
            latency: 0.0,
            cycle: None,
            dropped: 0,
            moved: 0.0,
            error: None,
        });
        let d = done_of(&path);
        let audio = pf_files::decode(std::fs::read(&path).unwrap(), Some("flac")).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!((d.frames, audio.samples.len()), (1_100, 1_100));
        assert!(audio.samples[..100].iter().all(|&x| x == 0.0));
        assert!(audio.samples[100..].iter().all(|&x| x == 0.5));
    }

    #[test]
    fn a_long_file_streams_and_holds_where_a_jump_lands() {
        let path = std::env::temp_dir().join(format!("pf-jam-stream-{}.wav", std::process::id()));
        let long = vec![vec![0.25f32; 11 * 48_000]];
        let bytes = pf_files::wav_bytes(&long, pf_files::Depth::Int24, 48_000, &mut || 0.0).unwrap();
        std::fs::write(&path, bytes).unwrap();
        let p = |start: f64, at: f64| crate::wire::JamPiece {
            path: path.clone(),
            start,
            at,
            len: 1e9,
            gain: 1.0,
            fade_in: 0.0,
            fade_out: 0.0,
        };
        let t = crate::wire::JamTrack {
            gain: 1.0,
            pan: 0.0,
            mono: false,
            mute: false,
            stem: None,
            // two pieces at one place on the playhead share a stream; a third elsewhere has its own
            pieces: vec![p(48_000.0, 0.0), p(148_000.0, 100_000.0), p(0.0, 0.0)],
        };
        let mut loader = super::Loader::new(Some(crate::stream::Pool::start().unwrap()));
        let song = loader.song(std::slice::from_ref(&t));
        let stream = |i: usize| match &song.tracks[0].pieces[i].audio {
            crate::stream::Source::Stream(s) => Arc::clone(s),
            crate::stream::Source::Whole(_) => panic!("a long file streams"),
        };
        assert!(Arc::ptr_eq(&stream(0), &stream(1)) && !Arc::ptr_eq(&stream(0), &stream(2)));
        assert_eq!(song.tracks[0].pieces[0].len, 11 * 48_000, "cut at the file's end");
        let cue = |i: usize| stream(i).cue_at.load(std::sync::atomic::Ordering::Relaxed);
        song.cue(96_000, None);
        assert_eq!(
            (cue(0), cue(2)),
            (48_000, 96_000),
            "the frames the playhead reads there"
        );
        song.cue(0, None);
        assert_eq!(cue(0), 0, "before a piece: its first frame");
        song.cue(10_000_000, None);
        assert_eq!(cue(0), crate::stream::NONE, "past it: nothing");
        let again = loader.song(std::slice::from_ref(&t));
        let crate::stream::Source::Stream(s) = &again.tracks[0].pieces[0].audio else {
            panic!()
        };
        assert!(Arc::ptr_eq(s, &stream(0)), "kept across songs");
        // the transport cues them: the cycle's start, and a seek's frames decoded first
        let mut c = Control::start().unwrap();
        c.song = Some(Arc::new(again));
        c.request(Request::JamLoop {
            span: Some((60_000.0, 200_000.0)),
        });
        assert_eq!(cue(0), 12_000, "the cycle's start");
        c.request(Request::JamSeek { to: 150_000.0 });
        assert_eq!(cue(0), 12_000, "still the cycle's start");
        assert_eq!(
            stream(0).need.load(std::sync::atomic::Ordering::Relaxed),
            102_000,
            "the seek's frames first"
        );
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn the_loader_keeps_decoded_files_and_skips_bad_ones() {
        let dir = std::env::temp_dir().join(format!("pf-jam-loader-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let wav = dir.join("a.wav");
        let bytes = pf_files::wav_bytes(&[vec![0.5; 480]], pf_files::Depth::Int24, 48_000, &mut || 0.0);
        std::fs::write(&wav, bytes.unwrap()).unwrap();
        let piece = |path: std::path::PathBuf| crate::wire::JamPiece {
            path,
            start: 0.0,
            at: 0.0,
            len: 1e9,
            gain: 1.0,
            fade_in: 0.0,
            fade_out: 0.0,
        };
        let t = crate::wire::JamTrack {
            gain: 1.0,
            pan: 0.0,
            mono: false,
            mute: false,
            stem: None,
            pieces: vec![piece(wav.clone()), piece(dir.join("gone.wav"))],
        };
        let mut loader = super::Loader::default();
        let song = loader.song(std::slice::from_ref(&t));
        assert_eq!(song.tracks[0].pieces.len(), 1, "the missing file is left out");
        assert_eq!(song.tracks[0].pieces[0].len, 480, "cut at the file's end");
        let whole = |s: &Song| match &s.tracks[0].pieces[0].audio {
            crate::stream::Source::Whole(a) => Arc::clone(a),
            crate::stream::Source::Stream(_) => panic!("a short file is held whole"),
        };
        let a = whole(&song);
        std::fs::remove_file(&wav).unwrap();
        let again = loader.song(std::slice::from_ref(&t));
        assert!(Arc::ptr_eq(&a, &whole(&again)), "decoded once");
        let muted = crate::wire::JamTrack { mute: true, ..t };
        assert!(loader.song(&[muted]).tracks.is_empty());
        assert!(loader.files.is_empty(), "nothing plays it now");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
