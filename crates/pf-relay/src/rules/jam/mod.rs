//! Port of the jam-room, riff and chat-file rules of `shared/rules.ts` (lines ~636-1672).
//!
//! Songs, tracks, clips and chat messages stay `serde_json::Value`, field for field as the TypeScript stores them, so
//! the stored format (jam songs, chat.json) is unchanged. JS numbers are `f64`: every position is an `f64` here and
//! is written back as an integer `Value` when it has no fraction (`numv`), so `1` stays `1`. Nothing here panics on
//! any shape of input: a wrong-typed field is "undefined", exactly as in JS.
#![allow(
    missing_docs,
    clippy::too_many_lines,
    clippy::float_cmp,
    clippy::similar_names,
    clippy::many_single_char_names,
    clippy::needless_pass_by_value,
    clippy::items_after_statements,
    clippy::type_complexity,
    clippy::too_many_arguments,
    clippy::unnecessary_wraps,
    clippy::collapsible_if,
    clippy::collapsible_else_if,
    clippy::manual_clamp,
    clippy::cast_possible_wrap,
    clippy::option_option,
    clippy::chunks_exact_to_as_chunks,
    clippy::doc_markdown,
    clippy::map_unwrap_or,
    clippy::single_match_else
)]

use super::{Who, plain};

use serde_json::{Value, json};

use std::time::{SystemTime, UNIX_EPOCH};

mod duptrack;
mod groups;

mod audio;
mod change;
mod comments;
mod context;
mod json;
mod notes;
mod regions;
mod riffs;
mod room_limits;
mod shown;
mod uploads;
pub use audio::audio_ok;
pub use change::jam_change;
pub use comments::comment_at;
use comments::comment_change;
use context::{new_track, replace_at, with_extra, with_notes};
use json::{
    arr, blank_cc, bpm_of, by_key_into, byk, chars, clips_arr, clips_of, copy_key, crlf, del, eqv, fnum, is_int,
    is_midi, js_max, js_min, js_round, js_ws, lanes_of, nn, note_clean, set, set_f, set_opt, tracks_of, truthy,
};
pub use json::{eq_of, eq_on, jam_int, jam_num, numv, owner_key_of, owner_keys_of};
use notes::{instrument_of, notes_in, notes_of, notes_val, notes_vec, notes_where, rebase, ticks_of};
use regions::{
    Comp, comp_of, comp_of_val, comp_val, cut_comp, fit_fades, into_folder, pick_lane, place_msg, place_of, place_val,
    put_place,
};
pub use riffs::{file_add, file_change, riff_add, riff_change, riff_of, riff_text, riffs_in};
use room_limits::{dry_key, dry_stored, end_of, files_of, freed_of, mb, restale, room_check, segments_of};
pub use room_limits::{jam_files, jam_room, jam_used};
pub use shown::{jam_list, jam_locks_of, jam_shown, jam_song_for, rec_of};
use uploads::{dry_change, upload_change};
pub use uploads::{jam_add, jam_move};

/// Extra fields spread over a song: `None` removes the key (JS `undefined`).
type Extra = Vec<(&'static str, Option<Value>)>;

// ---------- constants (JAM, RIFF, CHAT_FILE, LIMITS)
pub const JAM_FILE_MAX: f64 = 50.0 * 1_048_576.0;
pub const JAM_ROOM_MAX: f64 = 200.0 * 1_048_576.0;
pub const JAM_MEMBER_MAX: f64 = 100.0 * 1_048_576.0;
pub const JAM_RATE: f64 = 48000.0;
pub const JAM_SONGS: usize = 20;
pub const JAM_TRACKS: usize = 16;
pub const JAM_CLIPS: usize = 128;
pub const JAM_LANES: usize = 32;
pub const JAM_CHUNK: usize = 1_048_576;
pub const JAM_LOCK_MS: u64 = 30 * 60000;
pub const JAM_EXTS: [&str; 6] = ["flac", "wav", "mp3", "ogg", "aif", "aiff"];
pub const JAM_GAIN_MAX: f64 = 4.0;
pub const JAM_COMP: usize = 32;
pub const JAM_COLORS: usize = 12;
pub const JAM_SEGMENTS: usize = 512;
pub const JAM_DRIVE_MAX: f64 = 1_073_741_824.0;
pub const JAM_DRIVE_ROOM_MAX: f64 = 10.0 * 1_073_741_824.0;
pub const JAM_TICKETS: usize = 4;
pub const JAM_TICKET_MS: u64 = 5 * 60000;
pub const JAM_DRIVE_TICKET_MS: u64 = 24 * 3_600_000;
pub const JAM_ADDR_HELD: f64 = 100.0 * 1_048_576.0;
pub const JAM_ADDR_DAY: f64 = 1_073_741_824.0;
pub const JAM_NOTES: usize = 4096;
pub const JAM_SONG_NOTES: f64 = 8192.0;
pub const JAM_PPQ: f64 = 480.0;
pub const JAM_SOUNDS: [&str; 4] = ["keys", "bass", "pad", "drums"];
pub const JAM_TAIL_MAX: f64 = 10.0 * 48000.0;
pub const JAM_PRE_MAX: f64 = 2.0 * 48000.0;
pub const JAM_MARKERS: usize = 32;
pub const JAM_COMMENTS: usize = 200;
pub const JAM_COMMENT_TEXT: usize = 500;
pub const JAM_REPLIES: usize = 20;
pub const JAM_COMMENT_CHARS: usize = 100_000;
/// `LIMITS.jamEdit`: room server, each is a write.
pub const LIMIT_JAM_EDIT_N: u32 = 20;
pub const LIMIT_JAM_EDIT_MS: u64 = 10_000;
pub const LIMIT_JAM_EDIT_ERROR: &str = "Slow down: too many jam changes at once.";
/// `LIMITS.jamUpload`: both servers, per address.
pub const LIMIT_JAM_UPLOAD_N: u32 = 10;
pub const LIMIT_JAM_UPLOAD_MS: u64 = 60_000;
pub const LIMIT_JAM_UPLOAD_ERROR: &str = "Slow down: too many uploads this minute.";
pub const RIFF_SECONDS: f64 = 60.0;
pub const RIFF_FILE_MAX: f64 = 2.0 * 1_048_576.0;
pub const RIFF_PEAKS: usize = 100;
pub const FILE_KEEP_MAX: f64 = 100e6;
pub const CHAT_FILE_MAX: f64 = 25.0 * 1_048_576.0;
pub const CHAT_FILE_KEEP_MS: f64 = 30.0 * 864e5;
const HOUR: f64 = JAM_RATE * 3600.0;
const SONG_TEXT: usize = 4000;
const TEXT_MAX: usize = 4000;
const PIC_MAX: usize = 100_000;
const NOTE_COST: usize = 100;
const TICKS_MAX: f64 = HOUR * 300.0 / 6000.0;
const NOTES_BAD: &str = "A region holds up to 4096 notes: whole ticks, keys 0–127, velocities 1–127.";
const CLOSED: &str = "Only the song's maker or a room admin can record or edit this song.";
const LOOP_BARS: f64 = 20000.0;
/// Changes someone else's lock on a track refuses there.
const HELD: [&str; 9] = [
    "deltrack", "clip", "copy", "split", "join", "delclip", "dellane", "upload", "midi",
];

// ---------- caps, locks, options

/// jamRoom's caps: the room's and a member's budgets (tests make them small), the Drive's, and the chat's riffs / kept files.
#[derive(Debug, Clone)]
pub struct JamCaps {
    pub room_max: f64,
    pub member_max: f64,
    pub drive: bool,
    pub riffs: Vec<Value>,
    pub kept: Vec<Value>,
    pub drive_max: f64,
}

impl Default for JamCaps {
    fn default() -> Self {
        Self {
            room_max: JAM_ROOM_MAX,
            member_max: JAM_MEMBER_MAX,
            drive: false,
            riffs: vec![],
            kept: vec![],
            drive_max: JAM_DRIVE_ROOM_MAX,
        }
    }
}

/// A live record lock, as `jamLocksOf` gives it.
#[derive(Debug, Clone)]
pub struct Lock {
    pub id: u32,
    pub name: String,
    pub song: Value,
    /// `None`: an older app's lock on the whole song.
    pub tracks: Option<Vec<Value>>,
    pub takes: u32,
}

/// What `jamChange` takes besides the message: the time, the others' locks and the caps.
#[derive(Debug, Clone)]
pub struct JamOpts {
    pub now: u64,
    pub locks: Vec<Lock>,
    pub caps: JamCaps,
}

impl Default for JamOpts {
    fn default() -> Self {
        Self {
            now: now_ms(),
            locks: vec![],
            caps: JamCaps::default(),
        }
    }
}

impl JamOpts {
    pub fn at(now: u64) -> Self {
        Self { now, ..Self::default() }
    }
}

/// A member's `jamLock` ({song, tracks?, takes?, since}).
#[derive(Debug, Clone)]
pub struct JamLock {
    pub song: Value,
    pub tracks: Option<Vec<Value>>,
    pub takes: Option<u32>,
    pub since: u64,
}

/// What `jamLocksOf`/`recOf` read of a member.
#[derive(Debug, Clone)]
pub struct JamMember {
    pub id: u32,
    pub name: String,
    pub jam_lock: Option<JamLock>,
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

// ---------- JS-value helpers

fn err(m: impl Into<String>) -> Value {
    json!({ "error": m.into() })
}

// ---------- clip geometry

#[derive(Clone, Copy)]
struct Place {
    start: f64,
    at: f64,
    length: f64,
}

// ---------- jamChange

struct Cx<'a> {
    songs: &'a [Value],
    song: &'a Value,
    ti: Option<usize>,
    ci: Option<usize>,
    me: &'a Who,
    now: u64,
    busy: Vec<&'a Lock>,
    res_tracks: usize,
    res_clips: usize,
}

#[cfg(test)]
mod tests;
