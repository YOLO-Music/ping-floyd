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

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::mpsc::{Receiver, Sender};
use std::time::Duration;

use pf_audio::Tap;
use rtrb::{Consumer, Producer};

use crate::stream::{Pool, Source};
use crate::wire::JamTrack;
use pf_audio::Tags;

mod control;
mod loader;
mod notes;
mod player;
mod takes;
pub(crate) use notes::{Lanes, NoteEvent, Notes, Reader, Seat, events};
#[cfg(test)]
pub(crate) use player::{player, song_player};
use player::{player_with, wall_ms};
use takes::write_takes;
#[cfg(test)]
use takes::{TakeOut, beside};
pub(crate) use takes::{mark_armed, rec_file, recover};

/// Messages the ring to the callback holds: far more than the main thread sends between two blocks.
const MESSAGES: usize = 256;
/// Old songs waiting to be dropped by the main thread.
const GARBAGE: usize = 16;
/// A take's ring: 2 s of frames, far more than the writer's 20 ms rounds.
const TAKE_RING: usize = 2 * 48_000;
/// How often the take writer empties the rings.
const WRITE_EVERY: Duration = Duration::from_millis(20);
/// In [`owners`]: the strip reading the stem sums a track group, so its tracks go in at their own gain and pan.
const BUS: u64 = 1 << 32;

/// Who reads each stem under this layout of `(id, input)`: the strip's id, with [`BUS`]. It goes with the graph
/// (`Graph::tagged`), so the song is mixed by the layout that plays it.
pub(crate) fn owners(strips: impl IntoIterator<Item = (u32, crate::wire::InputSpec)>) -> Tags {
    use crate::wire::InputSpec::{Bus, Jam, JamInto};
    let (mut owners, mut read) = (Tags::default(), [false; STEMS]);
    for (id, input) in strips {
        let (Jam(k) | JamInto(k, _) | Bus(k)) = input else {
            continue;
        };
        if k < STEMS && !std::mem::replace(&mut read[k], true) {
            owners[k] = u64::from(id) | if matches!(input, Bus(_)) { BUS } else { 0 };
        }
    }
    owners
}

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
    /// Never sent to friends, whatever the track Send says (`Request::JamSong`).
    private: bool,
    /// Files that can't be read, new to this song: their pieces are left out.
    unread: Vec<PathBuf>,
}

struct Track {
    gain: f32,
    /// `pf_files::mixdown`'s balance: [left, right].
    bal: [f32; 2],
    mono: bool,
    pieces: Vec<Piece>,
    /// Into this stem instead of the pair.
    stem: Option<usize>,
    /// The strip it follows (`JamTrack::rack`).
    rack: u32,
    /// What its instrument plays, in that stem's strip.
    notes: Arc<[NoteEvent]>,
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
    /// The armed strips' taps, swapped into the engine, and the take they start; the old ones go back.
    Taps(Taps),
    /// Record (while it plays), the request's number for [`Recording::acked`], and the playhead at which the take
    /// ends by itself (a punch-out, its latency past it).
    Record(bool, u64, Option<u64>),
    /// How far ahead each stem is read: its racks' latency, so their output lands in time.
    Ahead([u64; STEMS]),
    /// A key played live on a stem's instrument, and its velocity (0: let go).
    Key(usize, u8, u8),
    /// Every live key let go of.
    KeysUp,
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

/// One take as the callback records it, read by its writer once it's over. Each arm makes its own, so no other take's
/// numbers ever reach it (#1206, #1448).
#[derive(Default)]
pub(crate) struct Place {
    /// Tapping now: set and cleared on a block's edge.
    on: AtomicBool,
    /// It tapped at all.
    begun: AtomicBool,
    /// The playhead at the take's first frame after the count-in, the count-in's frames first in it, and every
    /// frame tapped.
    at: AtomicU64,
    head: AtomicU64,
    frames: AtomicU64,
}

/// An arm's taps and the take they record.
#[derive(Default)]
pub(crate) struct Taps {
    pub(crate) taps: Vec<Tap>,
    take: Arc<Place>,
}

/// How far the callbacks came with the [`Msg::Record`]s, by their numbers.
#[derive(Default)]
pub(crate) struct Recording {
    /// The last one the callback took.
    acked: AtomicU64,
    /// The one whose take the callback ended by itself at its punch-out: the main thread closes it.
    ended: AtomicU64,
    /// The last one sent when a device closed: its callback takes no more of them.
    closed: AtomicU64,
}

/// A position from the wire: a negative or NaN one is 0.
fn sample(x: f64) -> u64 {
    x.round() as u64 // saturates: NaN and below 0 are 0
}

/// The key of a file held whole: one for all its pieces.
const WHOLE: i64 = i64::MIN;

/// A file's path, where it sits (or [`WHOLE`]), and who reads it: (the rack's strip, else 0 and its stem).
type FileKey = (PathBuf, i64, Option<(u32, usize)>);

/// Opens songs' files, keeping each while a song plays it: a file held whole by its path, a streamed one by its path,
/// where it sits on the playhead (its pieces' `start - at`) and the rack or stem that reads it, as each reads its own
/// frames.
#[derive(Default)]
pub(crate) struct Loader {
    files: HashMap<FileKey, Source>,
    /// The last song's files that couldn't be read: each is told once.
    failed: HashSet<PathBuf>,
    /// Each stem's notes: the same ones stay the same `Arc`, so the callback knows an instrument plays on.
    notes: HashMap<usize, Arc<[NoteEvent]>>,
    /// None: every file is decoded whole.
    pool: Option<Pool>,
}

/// The main thread's ends of a callback's [`Player`].
pub(crate) struct Ends {
    pub(crate) tx: Producer<Msg>,
    pub(crate) garbage: Consumer<Arc<Song>>,
    /// Taps the engine let go of.
    pub(crate) taps: Consumer<Taps>,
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
    take: Arc<Place>,
    /// The record request's point and punch-out (`Request::JamRecord`).
    from: Option<f64>,
    until: Option<f64>,
}

/// The end of a take, to its writer.
struct Finish {
    /// Done once the callback took this [`Msg::Record`] and stopped tapping; `None`: at once (no callback).
    seq: Option<u64>,
    /// Each take's latency.
    latency: Vec<f64>,
    /// See `JamTakeDone::moved`.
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
    /// Playing for everyone: from, and when that was heard (`Request::JamPlayAt`).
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
    held: Option<Taps>,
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
    /// The bus each stem's strip goes into, and the stems a bus strip reads.
    into: [Option<usize>; STEMS],
    buses: u32,
    /// Where the player leaves the instruments their notes.
    lanes: Arc<Lanes>,
    /// The last seek or play's playhead.
    at: u64,
    /// Where the song goes on once a device opens: where the last one left it, or a seek or play sent since.
    pos: u64,
}

/// The song and transport on the audio thread.
pub(crate) struct Player {
    rx: Consumer<Msg>,
    garbage: Producer<Arc<Song>>,
    /// Taps the engine let go of, back to the main thread.
    taps_back: Producer<Taps>,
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
    /// New taps for the engine (with the take before theirs, on its way back).
    taps: Option<Taps>,
    record: bool,
    /// The punch-out: once the take's frames reach this playhead, it ends by itself.
    stop: Option<u64>,
    tapping: bool,
    rec: Arc<Recording>,
    /// The take armed last.
    take: Arc<Place>,
    ahead: [u64; STEMS],
    /// Who reads each stem in the running layout ([`owners`]), set each block before the song renders.
    owners: Tags,
    notes: Notes,
    /// The clicks of the last render, left then right, when kept apart from the song ([`Player::clicks_apart`]).
    clicks: Box<[f32]>,
}

#[cfg(test)]
mod tests;
