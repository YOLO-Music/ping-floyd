//! `jamChange` from shared/rules.ts, ported: what the room does with each `{t:'jam', do, …}` edit, so Next can show an
//! edit before the room answers (jam-next.md §1.2). The server stays the authority; this must answer exactly as it
//! does, which `tests/jam_rules.rs` checks against fixtures the TypeScript wrote (`tools/jam-fixtures/gen.ts`).
//! Songs are today's JSON (`Value`), never a typed copy: a field this port doesn't know stays as it is.

// A line-for-line port of JavaScript: its exact float compares, its short names and its long switch stay as they are, so
// the two read side by side (and the fixtures hold them equal).
#![allow(
    clippy::float_cmp,
    clippy::many_single_char_names,
    clippy::too_many_lines,
    clippy::cast_possible_wrap
)]

use serde::Deserialize;
use serde_json::{Value, json};

use super::js::{def, del, get, has, int_in, list, n, nan, num, obj, plain, put, round, same, set, str_of, truthy};

mod batch;
mod change;
mod comments;
mod comps;
mod groups;
mod notes;
mod room_limits;
mod uploads;
pub use batch::jam_batch;
use change::Changed;
pub use change::jam_change;
use comments::{comment, comment_at};
use comps::{comp_of, cut_comp, pick_lane, piece};
use notes::{NOTE_COST, instrument_of, is_midi, notes_bad, notes_of, notes_where, rebase, ticks_of};
pub(crate) use room_limits::over_limits;
use room_limits::{freed_of, mb, segments_of};
pub use room_limits::{jam_room, jam_used, notes_in};
use uploads::{dry, upload};

pub const RATE: f64 = 48000.0;
pub const SONGS: usize = 20;
pub const TRACKS: f64 = 16.0;
pub const CLIPS: f64 = 128.0;
pub const LANES: f64 = 32.0;
pub const COMP: usize = 32;
pub const COLORS: f64 = 12.0;
pub const SEGMENTS: f64 = 512.0;
pub const GAIN_MAX: f64 = 4.0;
pub const FILE_MAX: f64 = 50.0 * 1_048_576.0;
pub const ROOM_MAX: f64 = 200.0 * 1_048_576.0;
pub const MEMBER_MAX: f64 = 100.0 * 1_048_576.0;
pub const DRIVE_MAX: f64 = 1_073_741_824.0;
pub const DRIVE_ROOM_MAX: f64 = 10.0 * 1_073_741_824.0;
pub const NOTES: usize = 4096;
pub const SONG_NOTES: f64 = 8192.0;
pub const TAIL_MAX: f64 = 10.0 * RATE;
pub const PRE_MAX: f64 = 2.0 * RATE;
pub const MARKERS: usize = 32;
pub const COMMENTS: usize = 200;
pub const COMMENT_TEXT: usize = 500;
pub const REPLIES: usize = 20;
pub const COMMENT_CHARS: usize = 100_000;
pub const SONG_TEXT: usize = 4000;
pub const EXTS: [&str; 6] = ["flac", "wav", "mp3", "ogg", "aif", "aiff"];
pub const SOUNDS: [&str; 4] = ["keys", "bass", "pad", "drums"];
/// The timeline's end: an hour.
pub const HOUR: f64 = RATE * 3600.0;
/// What someone else's lock on a track refuses there.
const CLOSED: &str = "Only the song's maker or a room admin can record or edit this song.";
const LOOP_BARS: f64 = 20000.0;
const HELD: [&str; 9] = [
    "deltrack", "clip", "copy", "split", "join", "delclip", "dellane", "upload", "midi",
];

/// Who is asking. On the server that's `byKey` (the SHA-256 of their ownerKey); in an app, which never sees byKeys,
/// `mine` is the song's `mine` list (rules.ts jamSongFor) and decides instead.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Me {
    #[serde(default)]
    pub id: Value,
    pub name: String,
    #[serde(default)]
    pub admin: bool,
    #[serde(default)]
    pub by_key: Option<String>,
    #[serde(default)]
    pub by_keys: Vec<String>,
    #[serde(default)]
    pub mine: Option<Vec<Value>>,
}

/// A member's record lock (rules.ts jamLocksOf): `tracks` `None` holds the whole song (an older app's).
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Lock {
    pub id: Value,
    pub name: String,
    pub song: Value,
    #[serde(default)]
    pub tracks: Option<Vec<Value>>,
    #[serde(default)]
    pub takes: f64,
}

/// The room's storage budget (rules.ts `JamCaps`).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Caps {
    pub room_max: f64,
    pub member_max: f64,
    pub drive: bool,
    pub riffs: Vec<Value>,
    pub kept: Vec<Value>,
    pub drive_max: f64,
}

impl Default for Caps {
    fn default() -> Self {
        Self {
            room_max: ROOM_MAX,
            member_max: MEMBER_MAX,
            drive: false,
            riffs: Vec::new(),
            kept: Vec::new(),
            drive_max: DRIVE_ROOM_MAX,
        }
    }
}

/// jamChange's options: the time, the locks, the caps, and the id a new song gets (`crypto.randomUUID()` there).
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Opts {
    pub now: f64,
    #[serde(default)]
    pub locks: Vec<Lock>,
    #[serde(flatten)]
    pub caps: Caps,
    #[serde(skip)]
    pub uuid: String,
}

fn err(text: impl Into<String>) -> Value {
    json!({ "error": text.into() })
}

/// The error text of a jamChange answer, if it is one.
pub fn error_of(r: &Value) -> Option<&str> {
    str_of(r, "error")
}

fn tracks_of(song: &Value) -> &[Value] {
    list(song, "tracks")
}

pub(crate) fn clips_of(song: &Value) -> impl Iterator<Item = &Value> {
    tracks_of(song).iter().flat_map(|t| list(t, "clips"))
}

fn by_key_of(me: &Me) -> Option<Value> {
    me.by_key.as_ref().filter(|k| !k.is_empty()).map(|k| json!(k))
}

fn my_key(x: &Value, me: &Me) -> bool {
    let k = str_of(x, "byKey");
    k == me.by_key.as_deref() || k.is_some_and(|k| me.by_keys.iter().any(|b| b == k))
}

/// Made by me: in an app, the song's `mine` list (by id, a take folder's take by its file); else its byKey, or for an
/// item from before byKeys its name.
fn owns(x: &Value, me: &Me) -> bool {
    if let Some(ids) = &me.mine {
        let id = def(x, "id").or_else(|| get(x, "blob"));
        return ids.iter().any(|m| same(Some(m), id));
    }
    if truthy(get(x, "byKey")) {
        my_key(x, me)
    } else {
        same(get(x, "by"), Some(&json!(me.name)))
    }
}

/// Mine to delete: made by me (a take folder: every take in it too), or I'm an admin.
fn mine(x: &Value, me: &Me) -> bool {
    me.admin || (owns(x, me) && list(x, "lanes").iter().all(|l| !truthy(get(l, "by")) || mine(l, me)))
}

fn restale(c: Value) -> Value {
    if !is_midi(Some(&c)) {
        return c;
    }
    let mut c = c;
    let v = or_default(num(&c, "v"), 0.0) + 1.0;
    set(&mut c, "v", n(v));
    set(&mut c, "stale", true);
    c
}

fn or_default(x: Option<f64>, d: f64) -> f64 {
    x.unwrap_or(d)
}

/// Every file a clip plays, one per blob (a later entry for a blob replaces an earlier one, in the earlier's place).
pub(crate) fn files_of(c: &Value) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    let all = std::iter::once(c)
        .chain(list(c, "lanes"))
        .flat_map(|x| [Some(x.clone()), dry_of(x)]);
    for x in all.flatten() {
        if !truthy(get(&x, "blob")) {
            continue;
        }
        match out.iter_mut().find(|o| same(get(o, "blob"), get(&x, "blob"))) {
            Some(o) => *o = x,
            None => out.push(x),
        }
    }
    out
}

/// An uploaded dry take, as a file of its own (`by`: who uploaded it, whoever's clip names it).
fn dry_of(x: &Value) -> Option<Value> {
    let d = get(x, "dry").filter(|d| truthy(get(d, "blob")))?;
    Some(obj([
        ("blob", get(d, "blob").cloned()),
        ("ext", get(d, "ext").cloned()),
        ("size", get(d, "size").cloned()),
        ("by", get(d, "by").cloned()),
        ("drive", truthy(get(d, "drive")).then_some(Value::Bool(true))),
    ]))
}

pub(crate) fn jam_files(songs: &[Value]) -> Vec<Value> {
    songs.iter().flat_map(clips_of).flat_map(files_of).collect()
}

/// How far into its file a clip may play (rules.ts endOf); `blob`: another file of a take folder.
fn end_of(c: &Value, blob: Option<&Value>) -> f64 {
    let own = same(blob, get(c, "blob"));
    let mut e = if own {
        num(c, "end").unwrap_or(nan(c, "in") + nan(c, "length"))
    } else {
        0.0
    };
    for l in list(c, "lanes") {
        let lb = def(l, "blob").or_else(|| get(c, "blob"));
        if same(lb, blob) {
            e = e.max(nan(l, "in") + nan(l, "length"));
        }
    }
    e
}

/// Fades shortened to fit the clip: the fade-in keeps its length first.
fn fit_fades(mut c: Value) -> Value {
    let len = nan(&c, "length");
    if num(&c, "fadeIn").is_some_and(|f| f > len) {
        set(&mut c, "fadeIn", n(len));
    }
    let room = len - num(&c, "fadeIn").unwrap_or(0.0);
    if num(&c, "fadeOut").is_some_and(|f| f > room) {
        set(&mut c, "fadeOut", n(room));
    }
    c
}

/// A clip's place {start, in, length}, or `None`.
fn place_of(start: Option<&Value>, at: Option<&Value>, length: Option<&Value>) -> Option<(f64, f64, f64)> {
    let zero = json!(0);
    Some((
        int_in(start, 0.0, HOUR)?,
        int_in(at.filter(|v| !v.is_null()).or(Some(&zero)), 0.0, HOUR)?,
        int_in(length, 1.0, HOUR)?,
    ))
}

/// After an edit: a note on a region follows it to its track (a move, or its old track deleted); one on a region whose window shifted over its file stays where it sounds; one on a region that
/// went stays where it was, on its track; one on a track that went covers the whole song.
fn settle(old: &Value, tracks: &[Value], comments: Option<&Value>) -> Option<Value> {
    let all = comments?.as_array();
    let Some(all) = all.filter(|a| !a.is_empty()) else {
        return comments.cloned();
    };
    let find = |ts: &mut dyn Iterator<Item = &Value>, id: Option<&Value>| -> Option<Value> {
        let mut hit = None;
        for c in ts {
            if same(get(c, "id"), id) {
                hit = Some(c.clone());
            }
        }
        hit
    };
    Some(Value::Array(
        all.iter()
            .map(|note| {
                let mut c = note.clone();
                let id = get(note, "clip");
                let on = || {
                    tracks
                        .iter()
                        .find(|t| list(t, "clips").iter().any(|x| same(get(x, "id"), id)))
                };
                if id.is_some()
                    && has(note, "track")
                    && let Some(t) = on()
                {
                    put(&mut c, "track", get(t, "id").cloned());
                }
                let c = &c;
                let (a, b) = if id.is_some() {
                    (
                        find(&mut clips_of(old), id),
                        find(&mut tracks.iter().flat_map(|t| list(t, "clips")), id),
                    )
                } else {
                    (None, None)
                };
                if let (Some(a), Some(b)) = (&a, &b)
                    && (!same(get(a, "in"), get(b, "in"))
                        || !same(get(a, "lane"), get(b, "lane"))
                        || !same(get(a, "blob"), get(b, "blob")))
                {
                    let mut x = c.clone();
                    set(&mut x, "at", n(nan(a, "start") + nan(c, "at") - nan(b, "start")));
                    return x;
                }
                let track_ok = |t: Option<&Value>| tracks.iter().any(|x| same(get(x, "id"), t));
                if (id.is_none() || b.is_some()) && (!has(c, "track") || track_ok(get(c, "track"))) {
                    return c.clone();
                }
                let mut x = c.clone();
                del(&mut x, "clip");
                del(&mut x, "track");
                set(&mut x, "at", n(comment_at(old, c)));
                if has(c, "track") && track_ok(get(c, "track")) {
                    put(&mut x, "track", get(c, "track").cloned());
                }
                x
            })
            .collect(),
    ))
}

fn new_track(id: f64, name: Option<&Value>, me: &Me, sound: Option<Value>) -> Value {
    let name = plain(name, 40);
    let mut t = obj([
        ("id", Some(n(id))),
        (
            "name",
            Some(json!(if name.is_empty() {
                format!("{}'s track", me.name)
            } else {
                name
            })),
        ),
        ("by", Some(json!(me.name))),
        ("byKey", by_key_of(me)),
        ("gain", Some(json!(1))),
        ("pan", Some(json!(0))),
        ("stereo", Some(json!(true))),
        ("mute", Some(json!(false))),
    ]);
    put(&mut t, "sound", sound);
    set(&mut t, "clips", json!([]));
    t
}

fn bpm_of(v: Option<&Value>) -> Option<f64> {
    v?.as_f64().filter(|x| (30.0..=300.0).contains(x)).map(round)
}

/// rules.ts eqOf (renderer/presets.ts): a browser strip's EQ, or `None` when not an object.
fn eq_of(e: &Value) -> Option<Value> {
    if !e.is_object() {
        return None;
    }
    let db = |k: &str| {
        num(e, k)
            .filter(|x| x.is_finite())
            .map_or(0.0, |x| (round(x * 2.0) / 2.0).clamp(-12.0, 12.0))
    };
    let freq = num(e, "freq")
        .filter(|x| x.is_finite())
        .map_or(1000.0, |x| round(x).clamp(40.0, 10000.0));
    let hp = num(e, "hp").filter(|h| [0.0, 80.0, 120.0].contains(h)).unwrap_or(0.0);
    Some(json!({ "low": n(db("low")), "mid": n(db("mid")), "freq": n(freq), "high": n(db("high")), "hp": n(hp) }))
}

fn eq_on(e: &Value) -> bool {
    ["low", "mid", "high", "hp"].iter().any(|k| truthy(get(e, k)))
}

/// The ids a lock holds (`None`: the whole song).
fn lock_has(l: &Lock, id: Option<&Value>) -> bool {
    l.tracks.as_ref().is_some_and(|t| t.iter().any(|x| same(Some(x), id)))
}
