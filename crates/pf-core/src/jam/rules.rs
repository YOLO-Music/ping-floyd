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

use super::js::{
    chars, deep_eq, def, del, get, has, int_in, is_int, lines_clean, list, n, nan, num, num_in, obj, or0, plain, put,
    round, same, set, str_of, trim_end, truthy,
};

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
const TICKS_MAX: f64 = HOUR * 300.0 / 6000.0;
const NOTE_COST: usize = 100;
/// What someone else's lock on a track refuses there.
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

fn is_midi(c: Option<&Value>) -> bool {
    c.is_some_and(|c| c.get("notes").is_some_and(Value::is_array))
}

/// Samples to ticks (48 kHz, PPQ 480), symmetric.
fn ticks_of(bpm: f64, samples: f64) -> f64 {
    let s = if samples > 0.0 {
        1.0
    } else if samples < 0.0 {
        -1.0
    } else {
        0.0
    };
    s * round(samples.abs() * bpm / 6000.0) + 0.0
}

fn notes_where(notes: &[Value], ok: impl Fn(f64) -> bool) -> Vec<Value> {
    notes
        .chunks(4)
        .filter(|q| ok(q[0].as_f64().unwrap_or(f64::NAN)))
        .flatten()
        .cloned()
        .collect()
}

fn rebase(notes: &[Value], k: f64) -> Vec<Value> {
    notes
        .iter()
        .enumerate()
        .map(|(i, x)| {
            if i % 4 == 0 {
                n(x.as_f64().unwrap_or(f64::NAN) - k)
            } else {
                x.clone()
            }
        })
        .collect()
}

/// Past what a room ever lets a song hold (a relayed song can be anything): the words, or `None` when it fits.
pub(crate) fn over_limits(song: &Value) -> Option<String> {
    let clips = clips_of(song).count() as f64;
    let big = |c: &Value| list(c, "lanes").len() as f64 > LANES || list(c, "comp").len() > COMP;
    (list(song, "tracks").len() as f64 > TRACKS
        || clips > CLIPS
        || segments_of(song) > SEGMENTS
        || notes_in(song) > SONG_NOTES
        || list(song, "markers").len() > MARKERS
        || list(song, "comments").len() > COMMENTS
        || clips_of(song).any(big))
    .then(|| "This song is bigger than a room lets a song be, so it isn't shown.".to_owned())
}

/// The notes in every MIDI region of `song`.
pub fn notes_in(song: &Value) -> f64 {
    clips_of(song).map(|c| list(c, "notes").len() as f64 / 4.0).sum()
}

/// Notes an app sent: whole numbers in range, ≤ NOTES, sorted by tick then key; `None` when not.
fn notes_of(v: Option<&Value>) -> Option<Vec<Value>> {
    let a = v?.as_array()?;
    if a.len() % 4 != 0 || a.len() > NOTES * 4 {
        return None;
    }
    let mut q: Vec<[f64; 4]> = Vec::with_capacity(a.len() / 4);
    for c in a.chunks(4) {
        let t = int_in(Some(&c[0]), -TICKS_MAX, TICKS_MAX)?;
        let dur = int_in(Some(&c[1]), 1.0, TICKS_MAX)?;
        let key = int_in(Some(&c[2]), 0.0, 127.0)?;
        let vel = int_in(Some(&c[3]), 1.0, 127.0)?;
        q.push([t, dur, key, vel]);
    }
    q.sort_by(|a, b| (a[0] - b[0]).total_cmp(&0.0).then((a[2] - b[2]).total_cmp(&0.0)));
    Some(q.into_iter().flatten().map(n).collect())
}

fn notes_bad() -> Value {
    err(format!(
        "A region holds up to {NOTES} notes: whole ticks, keys 0–127, velocities 1–127."
    ))
}

/// A track's sound an app sent, or `None`.
fn instrument_of(s: Option<&Value>) -> Option<Value> {
    let s = s?;
    let kind = str_of(s, "kind");
    if let Some(k) = kind.filter(|k| SOUNDS.contains(k)) {
        return Some(json!({ "kind": k }));
    }
    let name = plain(get(s, "name"), 64);
    let cid = str_of(s, "cid").filter(|c| (1..=64).contains(&c.len()) && c.bytes().all(|b| b.is_ascii_hexdigit()));
    if kind != Some("plugin") || name.is_empty() {
        return None;
    }
    let cid = cid?;
    let mut o = json!({ "kind": "plugin", "name": name, "vendor": plain(get(s, "vendor"), 64), "cid": cid });
    if get(s, "rt") == Some(&Value::Bool(true)) {
        set(&mut o, "rt", true);
    }
    Some(o)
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
    for x in std::iter::once(c).chain(list(c, "lanes")) {
        if !truthy(get(x, "blob")) {
            continue;
        }
        match out.iter_mut().find(|o| same(get(o, "blob"), get(x, "blob"))) {
            Some(o) => *o = x.clone(),
            None => out.push(x.clone()),
        }
    }
    out
}

pub(crate) fn jam_files(songs: &[Value]) -> Vec<Value> {
    songs.iter().flat_map(clips_of).flat_map(files_of).collect()
}

/// What deleting these files frees, given the songs after the change.
fn freed_of(gone: &[Value], songs: &[Value]) -> (Vec<Value>, Vec<Value>) {
    let used: Vec<Value> = jam_files(songs)
        .iter()
        .filter_map(|f| get(f, "blob").cloned())
        .collect();
    let mut free: Vec<&Value> = Vec::new();
    for c in gone
        .iter()
        .filter(|c| !used.iter().any(|u| same(Some(u), get(c, "blob"))))
    {
        match free.iter_mut().find(|o| same(get(o, "blob"), get(c, "blob"))) {
            Some(o) => *o = c,
            None => free.push(c),
        }
    }
    let blob = |c: &&Value| get(c, "blob").cloned().unwrap_or(Value::Null);
    (
        free.iter().filter(|c| !truthy(get(c, "drive"))).map(blob).collect(),
        free.iter().filter(|c| truthy(get(c, "drive"))).map(blob).collect(),
    )
}

fn segments_of(song: &Value) -> f64 {
    clips_of(song)
        .map(|c| {
            let k = list(c, "comp").len();
            if k == 0 { 1.0 } else { k as f64 }
        })
        .sum()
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

/// The clip playing its lane `k`, or `None` (that pass has nothing in the window).
fn pick_lane(c: &Value, k: usize) -> Option<Value> {
    let lanes = list(c, "lanes");
    let l = &lanes[k];
    let was = num(c, "lane").and_then(|i| lanes.get(i as usize).filter(|_| i >= 0.0 && i.fract() == 0.0));
    let blob = def(l, "blob").or_else(|| get(c, "blob")).cloned();
    let mut out = c.clone();
    let untrimmed = was.is_none_or(|w| {
        same(get(w, "start"), get(c, "start"))
            && same(get(w, "in"), get(c, "in"))
            && same(get(w, "length"), get(c, "length"))
    });
    if untrimmed {
        for f in ["start", "in", "length"] {
            put(&mut out, f, get(l, f).cloned());
        }
        set(&mut out, "lane", k);
        if !same(blob.as_ref(), get(c, "blob")) {
            del(&mut out, "end");
        }
    } else {
        let end = end_of(c, blob.as_ref());
        let own = truthy(get(l, "blob"));
        let lo = if own { nan(l, "in") } else { 0.0 };
        let hi = if own { nan(l, "in") + nan(l, "length") } else { end };
        let (mut start, mut length) = (nan(c, "start"), nan(c, "length"));
        let mut at = nan(l, "in") + (start - nan(l, "start"));
        if at < lo {
            (start, length, at) = (start + lo - at, length - (lo - at), lo);
        }
        length = length.min(hi - at);
        if length < 1.0 {
            return None;
        }
        set(&mut out, "start", n(start));
        set(&mut out, "in", n(at));
        set(&mut out, "length", n(length));
        set(&mut out, "end", n(end));
        set(&mut out, "lane", k);
    }
    del(&mut out, "comp");
    if !same(blob.as_ref(), get(c, "blob")) {
        put(&mut out, "blob", blob);
        put(&mut out, "ext", get(l, "ext").cloned());
        put(&mut out, "size", get(l, "size").cloned());
        if truthy(get(l, "drive")) {
            set(&mut out, "drive", true);
        } else {
            del(&mut out, "drive");
        }
        if truthy(get(l, "dry")) {
            put(&mut out, "dry", get(l, "dry").cloned());
        } else {
            del(&mut out, "dry");
        }
    }
    Some(out)
}

fn piece(lane: Option<&Value>, from: f64) -> Value {
    obj([("lane", lane.cloned()), ("from", Some(n(from)))])
}

/// A comp cut to the window [from, from + length) of its clip, rebased to it; `None` for one with no pieces (a hostile
/// song's: TS throws there, so the room refuses).
fn cut_comp(comp: &[Value], from: f64, length: f64) -> Option<Value> {
    let k = comp.iter().rposition(|s| nan(s, "from") <= from).unwrap_or(0);
    let mut out = vec![piece(get(comp.get(k)?, "lane"), 0.0)];
    out.extend(
        comp[k + 1..]
            .iter()
            .filter(|s| nan(s, "from") < from + length)
            .map(|s| piece(get(s, "lane"), nan(s, "from") - from)),
    );
    Some(Value::Array(out))
}

/// A comp sent by an app: `Some(Some(comp))`, `Some(None)` for null (none), `None` when it isn't one.
#[allow(clippy::option_option)] // null and not-a-comp differ
fn comp_of(v: &Value, lanes: usize, length: f64) -> Option<Option<Value>> {
    if v.is_null() {
        return Some(None);
    }
    let a = v.as_array()?;
    if a.is_empty() || a.len() > COMP || lanes == 0 {
        return None;
    }
    let mut prev = f64::NAN;
    for (i, s) in a.iter().enumerate() {
        int_in(get(s, "lane"), 0.0, lanes as f64 - 1.0)?;
        let from = int_in(get(s, "from"), 0.0, length - 1.0)?;
        if (i > 0 && from <= prev) || (i == 0 && from != 0.0) {
            return None;
        }
        prev = from;
    }
    Some(Some(Value::Array(
        a.iter()
            .map(|s| json!({ "lane": s["lane"], "from": s["from"] }))
            .collect(),
    )))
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

/// Bytes stored in the room (or by one name): what the caps count.
pub fn jam_used(songs: &[Value], by: Option<&str>, riffs: &[Value], drive: bool) -> f64 {
    let mut files: Vec<Value> = Vec::new();
    for f in jam_files(songs).into_iter().chain(riffs.iter().cloned()) {
        match files.iter_mut().find(|o| same(get(o, "blob"), get(&f, "blob"))) {
            Some(o) => *o = f,
            None => files.push(f),
        }
    }
    files
        .iter()
        .filter(|f| truthy(get(f, "drive")) == drive && by.is_none_or(|b| str_of(f, "by") == Some(b)))
        .map(|f| or0(f, "size"))
        .sum()
}

fn mb(x: f64) -> String {
    format!("{} MB", round(x / 1_048_576.0))
}

fn gb(x: f64) -> String {
    format!("{} GB", round(x / 1_073_741_824.0))
}

/// The room's and the member's budgets for `size` more bytes: the refusal, or `None`.
pub fn jam_room(songs: &[Value], size: f64, name: Option<&str>, caps: &Caps, drive: bool) -> Option<String> {
    if drive {
        if jam_used(songs, None, &caps.kept, true) + size > caps.drive_max {
            return Some(format!(
                "The room's Google Drive is full ({} for the room): delete some takes or kept files first.",
                gb(caps.drive_max)
            ));
        }
        if jam_used(songs, name, &caps.kept, true) + size > caps.drive_max / 2.0 {
            return Some(format!(
                "You have {} in the room's Google Drive: delete some of yours first.",
                gb(caps.drive_max / 2.0)
            ));
        }
        return None;
    }
    if jam_used(songs, None, &caps.riffs, false) + size > caps.room_max {
        return Some(format!(
            "The room is full ({} of recordings): delete a song or some takes first.",
            mb(caps.room_max)
        ));
    }
    if jam_used(songs, name, &caps.riffs, false) + size > caps.member_max {
        return Some(format!(
            "You have {} of recordings in this room: delete some of yours first.",
            mb(caps.member_max)
        ));
    }
    None
}

/// Where a note starts on the timeline.
fn comment_at(song: &Value, c: &Value) -> f64 {
    let on = has(c, "clip")
        .then(|| clips_of(song).find(|x| same(get(x, "id"), get(c, "clip"))))
        .flatten();
    on.map_or(nan(c, "at"), |x| nan(x, "start") + nan(c, "at"))
}

fn comment_chars(all: &[Value]) -> usize {
    all.iter()
        .map(|x| {
            NOTE_COST
                + str_of(x, "text").map_or(0, chars)
                + list(x, "replies")
                    .iter()
                    .map(|r| NOTE_COST + str_of(r, "text").map_or(0, chars))
                    .sum::<usize>()
        })
        .sum()
}

/// After an edit: a note on a region whose window shifted over its file stays where it sounds; one on a region that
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
            .map(|c| {
                let id = get(c, "clip");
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

/// One change to the room's songs by `me`, as the room makes it (rules.ts jamChange): `{song}` (new or changed),
/// `{removed}` (either with `freed` and `trash`), `{upload}`, `{lock}`, `{unlock: true}`, or `{error}`.
#[allow(clippy::too_many_lines)] // one function, as rules.ts has it: reading them side by side is the point
pub fn jam_change(songs: &[Value], msg: &Value, me: &Me, o: &Opts) -> Value {
    let now = n(o.now);
    let op = str_of(msg, "do").unwrap_or("");
    if op == "unlock" {
        return json!({ "unlock": true });
    }
    if op == "batch" {
        return jam_batch(songs, msg, me, o);
    }
    if op == "new" {
        if songs.len() >= SONGS {
            return err(format!("A room holds {SONGS} songs. Delete one first."));
        }
        let name = plain(get(msg, "name"), 40);
        return json!({ "song": obj([
            ("id", Some(json!(o.uuid))),
            ("name", Some(json!(if name.is_empty() { "New song".to_owned() } else { name }))),
            ("bpm", Some(n(bpm_of(get(msg, "bpm")).unwrap_or(120.0)))),
            ("beats", Some(n(int_in(get(msg, "beats"), 1.0, 12.0).unwrap_or(4.0)))),
            ("by", Some(json!(me.name))),
            ("byKey", by_key_of(me)),
            ("ts", Some(now.clone())),
            ("changed", Some(now.clone())),
            ("next", Some(json!(1))),
            ("tracks", Some(json!([]))),
        ]) });
    }
    let Some(si) = songs.iter().position(|s| same(get(s, "id"), get(msg, "song"))) else {
        return err("That song is gone.");
    };
    let song = &songs[si];
    let next = nan(song, "next");
    let tracks = tracks_of(song);
    let ti = tracks.iter().position(|t| same(get(t, "id"), get(msg, "track")));
    let track = ti.map(|i| &tracks[i]);
    let ci = track.and_then(|t| {
        list(t, "clips")
            .iter()
            .position(|c| same(get(c, "id"), get(msg, "clip")))
    });
    let clip = track.zip(ci).map(|(t, i)| &list(t, "clips")[i]);
    let busy: Vec<&Lock> = o
        .locks
        .iter()
        .filter(|l| !same(Some(&l.id), Some(&me.id)) && same(Some(&l.song), get(song, "id")))
        .collect();
    if let Some(w) = busy.iter().find(|l| l.tracks.is_none()) {
        return err(format!("{} is recording: wait for the take.", w.name));
    }
    if let Some(t) = track
        && let Some(h) = busy.iter().find(|l| lock_has(l, get(t, "id")))
        && HELD.contains(&op)
    {
        return err(format!(
            "{} is recording on “{}”: wait for the take.",
            h.name,
            str_of(t, "name").unwrap_or("")
        ));
    }
    let res_tracks: f64 = busy
        .iter()
        .map(|l| (l.takes - l.tracks.as_ref().map_or(0, Vec::len) as f64).max(0.0))
        .sum();
    let res_clips: f64 = busy.iter().map(|l| l.takes).sum();
    let counting = |k: f64| {
        if k == 0.0 {
            ""
        } else {
            ", counting the takes being recorded"
        }
    };
    let tracks_full = |more: f64| {
        (tracks.len() as f64 + res_tracks + more > TRACKS).then(|| {
            err(format!(
                "A song holds {TRACKS} tracks{}. Delete one first.",
                counting(res_tracks)
            ))
        })
    };
    let n_clips = clips_of(song).count() as f64;
    let clips_full = |more: f64| {
        (n_clips + res_clips + more > CLIPS).then(|| {
            err(format!(
                "A song holds {CLIPS} takes{}. Delete some first.",
                counting(res_clips)
            ))
        })
    };
    let notes_full = |more: f64| {
        (notes_in(song) + more > SONG_NOTES)
            .then(|| err(format!("A song holds {SONG_NOTES} notes. Delete some first.")))
    };
    let pieces_msg = || {
        err(format!(
            "A song plays {SEGMENTS} pieces at most{}: join or delete some first.",
            counting(res_clips)
        ))
    };
    let pieces_full = |more: f64| (segments_of(song) + res_clips + more > SEGMENTS).then(pieces_msg);
    // a region may go on this track: the same kind (audio or instrument), and nobody recording there
    let place_on = |dest: &Value, c: &Value| -> Option<Value> {
        let midi = is_midi(Some(c));
        if truthy(get(dest, "sound")) != midi {
            return Some(err(if midi {
                "A MIDI region goes on an instrument track."
            } else {
                "Audio goes on an audio track: this one plays an instrument."
            }));
        }
        busy.iter().find(|l| lock_has(l, get(dest, "id"))).map(|h| {
            err(format!(
                "{} is recording on “{}”: wait for the take.",
                h.name,
                str_of(dest, "name").unwrap_or("")
            ))
        })
    };
    // the song with these tracks and extra fields (None: removed), its notes settled
    let changed = |tracks: Vec<Value>, extra: Vec<(&str, Option<Value>)>| -> Value {
        let mut s = song.clone();
        let mut comments = get(song, "comments").cloned();
        for (k, v) in extra {
            if k == "comments" {
                comments.clone_from(&v);
            }
            put(&mut s, k, v);
        }
        let settled = settle(song, &tracks, comments.as_ref());
        set(&mut s, "tracks", Value::Array(tracks));
        if let Some(c) = settled {
            set(&mut s, "comments", c);
        }
        set(&mut s, "changed", now.clone());
        json!({ "song": s })
    };
    let with_track = |t: Value, extra: Vec<(&str, Option<Value>)>| -> Value {
        let mut all = tracks.to_vec();
        if let Some(i) = ti {
            all[i] = t;
        }
        changed(all, extra)
    };
    let with_clips = |clips: Vec<Value>, extra: Vec<(&str, Option<Value>)>| -> Value {
        let mut t = track.cloned().unwrap_or(Value::Null);
        set(&mut t, "clips", Value::Array(clips));
        let r = with_track(t, extra);
        if segments_of(&r["song"]) + res_clips > SEGMENTS.max(segments_of(song) + res_clips) {
            pieces_msg()
        } else {
            r
        }
    };
    // song notes on the region `to` instead, at the same place
    let reanchor = |ok: &dyn Fn(&Value) -> bool, to: &Value| -> Vec<(&str, Option<Value>)> {
        let Some(all) = get(song, "comments").filter(|c| truthy(Some(c))) else {
            return Vec::new();
        };
        let all = all.as_array().map_or(Vec::new(), |a| {
            a.iter()
                .map(|c| {
                    if !ok(c) {
                        return c.clone();
                    }
                    let mut x = c.clone();
                    put(&mut x, "clip", get(to, "id").cloned());
                    set(&mut x, "at", n(comment_at(song, c) - nan(to, "start")));
                    x
                })
                .collect()
        });
        vec![("comments", Some(Value::Array(all)))]
    };
    let freeing = |mut r: Value, gone: &[Value]| -> Value {
        let after: Vec<Value> = if has(&r, "removed") {
            songs
                .iter()
                .enumerate()
                .filter(|(i, _)| *i != si)
                .map(|(_, s)| s.clone())
                .collect()
        } else {
            songs
                .iter()
                .enumerate()
                .map(|(i, s)| if i == si { r["song"].clone() } else { s.clone() })
                .collect()
        };
        let files: Vec<Value> = gone.iter().flat_map(files_of).collect();
        let (freed, trash) = freed_of(&files, &after);
        set(&mut r, "freed", Value::Array(freed));
        set(&mut r, "trash", Value::Array(trash));
        r
    };
    let clip_list = |t: &Value| list(t, "clips").to_vec();

    match op {
        "lock" => {
            let ids_v = get(msg, "tracks");
            if let Some(Value::Array(want)) = ids_v
                && tracks
                    .iter()
                    .any(|t| truthy(get(t, "sound")) && want.iter().any(|w| same(Some(w), get(t, "id"))))
            {
                return err("An instrument track takes MIDI, not a recording: arm an audio track.");
            }
            if ids_v.is_none() {
                return match busy.first() {
                    Some(b) => err(format!("{} is recording: wait for the take.", b.name)),
                    None => json!({ "lock": { "song": song["id"], "since": now } }),
                };
            }
            let one = json!(1);
            let takes = int_in(def(msg, "takes").or(Some(&one)), 1.0, TRACKS);
            let ids: Option<Vec<Value>> = ids_v
                .and_then(Value::as_array)
                .filter(|a| a.len() as f64 <= TRACKS)
                .map(|a| {
                    let mut u: Vec<Value> = Vec::new();
                    for x in a {
                        if x.is_object() || x.is_array() || !u.iter().any(|y| same(Some(y), Some(x))) {
                            u.push(x.clone());
                        }
                    }
                    u
                });
            let (Some(ids), Some(takes)) = (ids, takes) else {
                return err("Bad tracks to record.");
            };
            if !ids.iter().all(|id| tracks.iter().any(|t| same(get(t, "id"), Some(id)))) {
                return err("That track is gone.");
            }
            if let Some(t) = busy.iter().find(|l| ids.iter().any(|id| lock_has(l, Some(id)))) {
                return err(format!("{} is recording on that track: wait for the take.", t.name));
            }
            tracks_full((takes - ids.len() as f64).max(0.0))
                .or_else(|| clips_full(takes))
                .or_else(|| pieces_full(takes))
                .unwrap_or_else(
                    || json!({ "lock": { "song": song["id"], "tracks": ids, "takes": n(takes), "since": now } }),
                )
        }
        "edit" => {
            let name = if has(msg, "name") {
                plain(get(msg, "name"), 40)
            } else {
                str_of(song, "name").unwrap_or("").to_owned()
            };
            let bpm = if has(msg, "bpm") {
                bpm_of(get(msg, "bpm"))
            } else {
                num(song, "bpm")
            };
            let beats = if has(msg, "beats") {
                int_in(get(msg, "beats"), 1.0, 12.0)
            } else {
                num(song, "beats")
            };
            if name.is_empty() {
                return err("A song needs a name.");
            }
            let Some(bpm) = bpm.filter(|b| *b != 0.0) else {
                return err("The tempo goes from 30 to 300 BPM.");
            };
            let Some(beats) = beats.filter(|b| *b != 0.0) else {
                return err("A bar has 1 to 12 beats.");
            };
            let text: Result<Option<Value>, ()> = match get(msg, "text") {
                None => Ok(get(song, "text").cloned()),
                Some(Value::String(t)) if chars(t) <= SONG_TEXT => {
                    let t = lines_clean(t);
                    let t = trim_end(&t);
                    Ok((!t.is_empty()).then(|| json!(t)))
                }
                Some(_) => Err(()),
            };
            let Ok(text) = text else {
                return err(format!("Song notes are text up to {SONG_TEXT} characters."));
            };
            let old_bpm = nan(song, "bpm");
            if let Some(b) = busy.first()
                && (bpm != old_bpm || beats != nan(song, "beats"))
            {
                return err(format!(
                    "{} is recording: the tempo and meter wait for the take.",
                    b.name
                ));
            }
            let at = |s: f64| HOUR.min(round(s * old_bpm / bpm));
            let tracks: Vec<Value> = if bpm == old_bpm {
                tracks.to_vec()
            } else {
                tracks
                    .iter()
                    .map(|t| {
                        if !list(t, "clips").iter().any(|c| is_midi(Some(c))) {
                            return t.clone();
                        }
                        let mut t = t.clone();
                        let clips: Vec<Value> = list(&t, "clips")
                            .iter()
                            .map(|c| {
                                if !is_midi(Some(c)) {
                                    return c.clone();
                                }
                                let start = at(nan(c, "start"));
                                let mut c = c.clone();
                                let len = (at(nan(&c, "start") + nan(&c, "length")) - start).max(1.0);
                                set(&mut c, "start", n(start));
                                set(&mut c, "length", n(len));
                                fit_fades(restale(c))
                            })
                            .collect();
                        set(&mut t, "clips", Value::Array(clips));
                        t
                    })
                    .collect()
            };
            changed(
                tracks,
                vec![
                    ("name", Some(json!(name))),
                    ("bpm", Some(n(bpm))),
                    ("beats", Some(n(beats))),
                    ("text", text),
                ],
            )
        }
        "dupsong" => {
            if songs.len() >= SONGS {
                return err(format!("A room holds {SONGS} songs. Delete one first."));
            }
            let mut copy = song.clone();
            del(&mut copy, "byKey");
            set(&mut copy, "id", json!(o.uuid));
            set(&mut copy, "name", format!("{} copy", plain(get(song, "name"), 35)));
            set(&mut copy, "by", me.name.clone());
            put(&mut copy, "byKey", by_key_of(me));
            set(&mut copy, "ts", now.clone());
            set(&mut copy, "changed", now.clone());
            json!({ "song": copy })
        }
        "addtrack" => {
            let sound = get(msg, "sound").map(|s| instrument_of(Some(s)));
            if let Some(None) = sound {
                return err("Unknown sound.");
            }
            if let Some(e) = tracks_full(1.0) {
                return e;
            }
            let mut all = tracks.to_vec();
            all.push(new_track(next, get(msg, "name"), me, sound.flatten()));
            changed(all, vec![("next", Some(n(next + 1.0)))])
        }
        "track" => {
            let Some(track) = track else {
                return err("That track is gone.");
            };
            let mut t = track.clone();
            let name = plain(get(msg, "name"), 40);
            if !name.is_empty() {
                set(&mut t, "name", name);
            }
            if let Some(g) = num_in(get(msg, "gain"), 0.0, 2.0) {
                set(&mut t, "gain", n(g));
            }
            if let Some(p) = num_in(get(msg, "pan"), -1.0, 1.0) {
                set(&mut t, "pan", n(p));
            }
            for k in ["stereo", "mute"] {
                if let Some(Value::Bool(b)) = get(msg, k) {
                    set(&mut t, k, *b);
                }
            }
            if let Some(e) = get(msg, "eq") {
                let Some(eq) = eq_of(e) else {
                    return err("A track's EQ is its bands in dB, the mid's frequency and the high-pass.");
                };
                if eq_on(&eq) {
                    set(&mut t, "eq", eq);
                } else {
                    del(&mut t, "eq");
                }
            }
            if let Some(c) = int_in(get(msg, "color"), 0.0, COLORS - 1.0) {
                set(&mut t, "color", n(c));
            }
            if let Some(s) = get(msg, "sound") {
                let sound = instrument_of(Some(s));
                if !truthy(get(track, "sound")) {
                    return err("That track plays audio, not an instrument.");
                }
                let Some(sound) = sound else {
                    return err("Unknown sound.");
                };
                if !get(track, "sound").is_some_and(|s| deep_eq(s, &sound)) {
                    set(&mut t, "sound", sound);
                    set(
                        &mut t,
                        "clips",
                        Value::Array(clip_list(track).into_iter().map(restale).collect()),
                    );
                }
            }
            with_track(t, Vec::new())
        }
        "deltrack" => {
            let Some(track) = track else {
                return err("That track is gone.");
            };
            if !list(track, "clips").iter().all(|c| mine(c, me)) {
                return err("Only an admin can delete a track with someone else's takes.");
            }
            let rest = tracks
                .iter()
                .enumerate()
                .filter(|(i, _)| Some(*i) != ti)
                .map(|(_, t)| t.clone())
                .collect();
            freeing(changed(rest, Vec::new()), list(track, "clips"))
        }
        "midi" => {
            let sound = match track {
                Some(t) => def(t, "sound").cloned(),
                None => instrument_of(get(msg, "sound")),
            };
            if has(msg, "track") && track.is_none() {
                return err("That track is gone.");
            }
            let Some(sound) = sound.filter(|s| truthy(Some(s))) else {
                return err(if track.is_some() {
                    "MIDI goes on an instrument track."
                } else {
                    "Unknown sound."
                });
            };
            let Some((start, _, length)) = place_of(get(msg, "start"), None, get(msg, "length")) else {
                return err("That region has no place on the timeline.");
            };
            let empty = json!([]);
            let Some(notes) = notes_of(def(msg, "notes").or(Some(&empty))) else {
                return notes_bad();
            };
            let full = (if track.is_none() { tracks_full(1.0) } else { None })
                .or_else(|| clips_full(1.0))
                .or_else(|| pieces_full(1.0))
                .or_else(|| notes_full(notes.len() as f64 / 4.0));
            if let Some(f) = full {
                return f;
            }
            let mut t = track
                .cloned()
                .unwrap_or_else(|| new_track(next, get(msg, "name"), me, Some(sound)));
            let next2 = next + if track.is_some() { 1.0 } else { 2.0 };
            let region = obj([
                ("id", Some(n(next2 - 1.0))),
                ("by", Some(json!(me.name))),
                ("byKey", by_key_of(me)),
                ("ts", Some(now.clone())),
                ("start", Some(n(start))),
                ("in", Some(json!(0))),
                ("length", Some(n(length))),
                ("notes", Some(Value::Array(notes))),
                ("v", Some(json!(1))),
                ("stale", Some(json!(true))),
            ]);
            let mut clips = clip_list(&t);
            clips.push(region);
            set(&mut t, "clips", Value::Array(clips));
            let mut all = tracks.to_vec();
            match ti {
                Some(i) => all[i] = t,
                None => all.push(t),
            }
            changed(all, vec![("next", Some(n(next2)))])
        }
        "order" => {
            let ok = get(msg, "tracks").and_then(Value::as_array).is_some_and(|ids| {
                let prims: Vec<&Value> = ids.iter().filter(|x| !x.is_object() && !x.is_array()).collect();
                let dup = prims
                    .iter()
                    .enumerate()
                    .any(|(i, a)| prims[..i].iter().any(|b| same(Some(a), Some(b))));
                ids.len() == tracks.len()
                    && !dup
                    && tracks.iter().all(|t| ids.iter().any(|x| same(Some(x), get(t, "id"))))
            });
            if !ok {
                return err("The tracks changed meanwhile: try again.");
            }
            let ids = list(msg, "tracks");
            changed(
                ids.iter()
                    .filter_map(|id| tracks.iter().find(|t| same(get(t, "id"), Some(id))).cloned())
                    .collect(),
                Vec::new(),
            )
        }
        "clip" => {
            let (Some(track), Some(clip)) = (track, clip) else {
                return err("That take is gone.");
            };
            let mut c = clip.clone();
            if has(msg, "lane") {
                let lanes = list(&c, "lanes").len() as f64;
                let Some(lane) = int_in(get(msg, "lane"), 0.0, lanes - 1.0) else {
                    return err("No such pass.");
                };
                let Some(p) = pick_lane(&c, lane as usize) else {
                    return err("That pass has nothing there.");
                };
                c = p;
            }
            let end = end_of(&c, get(&c, "blob"));
            let window = has(msg, "in") || has(msg, "length");
            if is_midi(Some(&c)) && window {
                let at = match get(msg, "in") {
                    Some(Value::Number(x)) => Some(n(x.as_f64().unwrap_or(0.0).max(0.0))),
                    v => v.filter(|v| !v.is_null()).cloned().or_else(|| get(&c, "in").cloned()),
                };
                let start = def(msg, "start").or_else(|| get(&c, "start")).cloned();
                let length = def(msg, "length").or_else(|| get(&c, "length")).cloned();
                let Some((s, i, l)) = place_of(start.as_ref(), at.as_ref(), length.as_ref()) else {
                    return err("That region has no place on the timeline.");
                };
                let k = ticks_of(nan(song, "bpm"), s - nan(&c, "start"));
                let notes = rebase(list(&c, "notes"), k);
                set(&mut c, "start", n(s));
                set(&mut c, "in", n(i));
                set(&mut c, "length", n(l));
                set(&mut c, "notes", Value::Array(notes));
            } else if window {
                let pick = |k: &str| def(msg, k).or_else(|| get(&c, k)).cloned();
                let (start, at, length) = (pick("start"), pick("in"), pick("length"));
                let Some((s, i, l)) = place_of(start.as_ref(), at.as_ref(), length.as_ref()) else {
                    return err("That take has no place on the timeline.");
                };
                let lanes = list(&c, "lanes");
                let span = lanes.first().is_some_and(|l| truthy(get(l, "blob")))
                    && s >= lanes.iter().map(|l| nan(l, "start")).fold(f64::INFINITY, f64::min)
                    && s + l
                        <= lanes
                            .iter()
                            .map(|x| nan(x, "start") + nan(x, "length"))
                            .fold(f64::NEG_INFINITY, f64::max);
                if i + l > end && !span {
                    return err("A take can't play past the end of its recording.");
                }
                let comp = match truthy(get(&c, "comp")).then(|| cut_comp(list(&c, "comp"), s - nan(&c, "start"), l)) {
                    Some(None) => return err("That take is gone."),
                    comp => comp.flatten(),
                };
                set(&mut c, "start", n(s));
                set(&mut c, "in", n(i));
                set(&mut c, "length", n(l));
                set(&mut c, "end", n(end));
                if let Some(comp) = comp {
                    set(&mut c, "comp", comp);
                }
            } else if has(msg, "start") {
                let delta = int_in(get(msg, "start"), 0.0, HOUR).map_or(f64::NAN, |s| s - nan(&c, "start"));
                if delta.is_nan() || list(&c, "lanes").iter().any(|l| nan(l, "start") + delta < 0.0) {
                    return err("A take can't start before the song.");
                }
                let s = nan(&c, "start") + delta;
                set(&mut c, "start", n(s));
                if has(&c, "lanes") && truthy(get(&c, "lanes")) {
                    let lanes: Vec<Value> = list(&c, "lanes")
                        .iter()
                        .map(|l| {
                            let mut l = l.clone();
                            let s = nan(&l, "start") + delta;
                            set(&mut l, "start", n(s));
                            l
                        })
                        .collect();
                    set(&mut c, "lanes", Value::Array(lanes));
                }
            }
            if let Some(v) = get(msg, "comp") {
                let Some(comp) = comp_of(v, list(&c, "lanes").len(), nan(&c, "length")) else {
                    return err(format!(
                        "A comp needs passes to pick from: up to {COMP} pieces, the first at the take's start."
                    ));
                };
                put(&mut c, "comp", comp);
            }
            if let Some(g) = num_in(get(msg, "gain"), 0.0, GAIN_MAX) {
                set(&mut c, "gain", n(g));
            }
            for k in ["fadeIn", "fadeOut"] {
                if !has(msg, k) {
                    continue;
                }
                let Some(f) = int_in(get(msg, k), 0.0, HOUR) else {
                    return err("A fade is a whole number of samples.");
                };
                set(&mut c, k, n(f));
            }
            if (has(msg, "fadeIn") || has(msg, "fadeOut")) && or0(&c, "fadeIn") + or0(&c, "fadeOut") > nan(&c, "length")
            {
                return err("The fades are longer than the take.");
            }
            if has(msg, "notes") {
                if !is_midi(Some(&c)) {
                    return err("Notes go on an instrument track.");
                }
                let Some(notes) = notes_of(get(msg, "notes")) else {
                    return notes_bad();
                };
                let more = (notes.len() as f64 - list(clip, "notes").len() as f64) / 4.0;
                set(&mut c, "notes", Value::Array(notes));
                if let Some(f) = notes_full(more) {
                    return f;
                }
            }
            if is_midi(Some(&c))
                && (has(msg, "notes")
                    || !same(get(&c, "in"), get(clip, "in"))
                    || !same(get(&c, "length"), get(clip, "length")))
            {
                c = restale(c);
            }
            if has(msg, "to") {
                // to another track (Logic moves regions up and down): the same kind, none being recorded on
                let Some(dest) = tracks.iter().find(|t| same(get(t, "id"), get(msg, "to"))) else {
                    return err("That track is gone.");
                };
                if !same(get(dest, "id"), get(track, "id")) {
                    if let Some(bad) = place_on(dest, &c) {
                        return bad;
                    }
                    let moved = tracks
                        .iter()
                        .map(|x| {
                            let mut x = x.clone();
                            if same(get(&x, "id"), get(track, "id")) {
                                let rest: Vec<Value> = clip_list(&x)
                                    .into_iter()
                                    .filter(|k| !same(get(k, "id"), get(clip, "id")))
                                    .collect();
                                set(&mut x, "clips", Value::Array(rest));
                            } else if same(get(&x, "id"), get(dest, "id")) {
                                let mut all = clip_list(&x);
                                all.push(fit_fades(restale(c.clone())));
                                set(&mut x, "clips", Value::Array(all));
                            }
                            x
                        })
                        .collect();
                    return changed(moved, Vec::new());
                }
            }
            let mut clips = clip_list(track);
            if let Some(i) = ci {
                clips[i] = fit_fades(c);
            }
            with_clips(clips, Vec::new())
        }
        "copy" => {
            // anyone: a new region on the same file (a paste: no upload, so no room used), at msg.start, on msg.to or
            // the same track; its comments stay behind. Deleting it frees the file only once no region plays it.
            let (Some(track), Some(clip)) = (track, clip) else {
                return err("That take is gone.");
            };
            let dest = if has(msg, "to") {
                tracks.iter().find(|t| same(get(t, "id"), get(msg, "to")))
            } else {
                Some(track)
            };
            let Some(dest) = dest else {
                return err("That track is gone.");
            };
            let Some(start) = int_in(get(msg, "start"), 0.0, HOUR) else {
                return err("A take can't start before the song.");
            };
            if !same(get(dest, "id"), get(track, "id"))
                && let Some(bad) = place_on(dest, clip)
            {
                return bad;
            }
            if let Some(f) = clips_full(1.0) {
                return f;
            }
            if let Some(f) = pieces_full(1.0) {
                return f;
            }
            let d = start - nan(clip, "start");
            if list(clip, "lanes").iter().any(|l| nan(l, "start") + d < 0.0) {
                return err("A take can't start before the song.");
            }
            let mut copy = clip.clone();
            set(&mut copy, "id", n(next));
            set(&mut copy, "start", n(start));
            if truthy(get(clip, "lanes")) {
                let lanes = list(clip, "lanes")
                    .iter()
                    .map(|l| {
                        let mut l = l.clone();
                        let at = nan(&l, "start") + d;
                        set(&mut l, "start", n(at));
                        l
                    })
                    .collect();
                set(&mut copy, "lanes", Value::Array(lanes));
            }
            let all = tracks
                .iter()
                .map(|x| {
                    let mut x = x.clone();
                    if same(get(&x, "id"), get(dest, "id")) {
                        let mut clips = clip_list(&x);
                        clips.push(copy.clone());
                        set(&mut x, "clips", Value::Array(clips));
                    }
                    x
                })
                .collect();
            changed(all, vec![("next", Some(n(next + 1.0)))])
        }
        "split" => {
            let (Some(track), Some(clip)) = (track, clip) else {
                return err("That take is gone.");
            };
            let (start, len) = (nan(clip, "start"), nan(clip, "length"));
            let d = int_in(get(msg, "at"), start + 1.0, start + len - 1.0).map_or(f64::NAN, |a| a - start);
            if d.is_nan() {
                return err("Split inside the take.");
            }
            if let Some(f) = clips_full(1.0) {
                return f;
            }
            let end = end_of(clip, get(clip, "blob"));
            let mut a = clip.clone();
            set(&mut a, "length", n(d));
            set(&mut a, "end", n(end));
            del(&mut a, "fadeOut");
            let mut b = clip.clone();
            set(&mut b, "id", n(next));
            set(&mut b, "start", n(start + d));
            set(&mut b, "in", n(nan(clip, "in") + d));
            set(&mut b, "length", n(len - d));
            set(&mut b, "end", n(end));
            del(&mut b, "fadeIn");
            if truthy(get(clip, "comp")) {
                let comp = list(clip, "comp");
                let (Some(ca), Some(cb)) = (cut_comp(comp, 0.0, d), cut_comp(comp, d, len - d)) else {
                    return err("That take is gone.");
                };
                set(&mut a, "comp", ca);
                set(&mut b, "comp", cb);
            }
            if is_midi(Some(clip)) {
                let k = ticks_of(nan(song, "bpm"), d);
                let notes = list(clip, "notes");
                set(&mut a, "notes", Value::Array(notes_where(notes, |t| t < k)));
                set(
                    &mut b,
                    "notes",
                    Value::Array(rebase(&notes_where(notes, |t| t >= k), k)),
                );
                set(&mut a, "v", n(or0(clip, "v") + 1.0));
                del(&mut a, "tail");
            }
            let b_start = start + d;
            let mut extra = vec![("next", Some(n(next + 1.0)))];
            let id = get(clip, "id").cloned();
            extra.extend(reanchor(
                &|c: &Value| same(get(c, "clip"), id.as_ref()) && comment_at(song, c) >= b_start,
                &b,
            ));
            let clips = clip_list(track)
                .into_iter()
                .enumerate()
                .flat_map(|(i, x)| {
                    if Some(i) == ci {
                        vec![fit_fades(a.clone()), fit_fades(b.clone())]
                    } else {
                        vec![x]
                    }
                })
                .collect();
            with_clips(clips, extra)
        }
        "join" => {
            let other = track.and_then(|t| {
                list(t, "clips")
                    .iter()
                    .position(|x| same(get(x, "id"), get(msg, "with")))
            });
            let (Some(track), Some(clip), Some(oi)) = (track, clip, other) else {
                return err("That take is gone.");
            };
            if Some(oi) == ci {
                return err("That take is gone.");
            }
            let other = &list(track, "clips")[oi];
            let ((a, ai), (b, bi)) = if nan(clip, "start") < nan(other, "start") {
                ((clip, ci.unwrap_or(0)), (other, oi))
            } else {
                ((other, oi), (clip, ci.unwrap_or(0)))
            };
            let midi = is_midi(Some(a)) && is_midi(Some(b));
            let (al, bl) = (nan(a, "length"), nan(b, "length"));
            if nan(a, "start") + al != nan(b, "start")
                || (!midi && (!same(get(a, "blob"), get(b, "blob")) || nan(a, "in") + al != nan(b, "in")))
            {
                return err("Only takes split from one recording, side by side, can be joined.");
            }
            if !deep_eq(
                def(a, "lanes").unwrap_or(&Value::Null),
                def(b, "lanes").unwrap_or(&Value::Null),
            ) {
                return err("These parts have different takes in their folders: they can't be joined.");
            }
            if num(a, "gain").unwrap_or(1.0) != num(b, "gain").unwrap_or(1.0) {
                return err("Give both parts the same gain first.");
            }
            let mut j = a.clone();
            set(&mut j, "length", n(al + bl));
            if !midi {
                set(
                    &mut j,
                    "end",
                    n(end_of(a, get(a, "blob")).max(end_of(b, get(b, "blob")))),
                );
            }
            del(&mut j, "fadeOut");
            del(&mut j, "comp");
            if has(b, "fadeOut") {
                put(&mut j, "fadeOut", get(b, "fadeOut").cloned());
            }
            if truthy(get(a, "comp")) || truthy(get(b, "comp")) {
                let own = |c: &Value| -> Vec<Value> {
                    match def(c, "comp") {
                        Some(Value::Array(x)) => x.clone(),
                        _ => vec![piece(get(c, "lane"), 0.0)],
                    }
                };
                let mut all = own(a);
                all.extend(own(b).iter().map(|s| piece(get(s, "lane"), nan(s, "from") + al)));
                let comp: Vec<Value> = all
                    .iter()
                    .enumerate()
                    .filter(|(i, s)| *i == 0 || !same(get(s, "lane"), get(&all[i - 1], "lane")))
                    .map(|(_, s)| s.clone())
                    .collect();
                if comp.len() > COMP {
                    return err(format!("A comp has {COMP} pieces at most."));
                }
                set(&mut j, "comp", Value::Array(comp));
            }
            let id = get(b, "id").cloned();
            let extra = reanchor(&|c: &Value| same(get(c, "clip"), id.as_ref()), &j);
            let joined = |j: Value| -> Vec<Value> {
                clip_list(track)
                    .into_iter()
                    .enumerate()
                    .filter(|(i, _)| *i != bi)
                    .map(|(i, x)| if i == ai { fit_fades(j.clone()) } else { x })
                    .collect()
            };
            if midi {
                let k = ticks_of(nan(song, "bpm"), al);
                let mut all = notes_where(list(a, "notes"), |t| t < k);
                all.extend(rebase(&notes_where(list(b, "notes"), |t| t >= 0.0), -k));
                let Some(notes) = notes_of(Some(&Value::Array(all))) else {
                    return notes_bad();
                };
                set(&mut j, "notes", Value::Array(notes));
                let same_file = same(get(a, "blob"), get(b, "blob")) && nan(a, "in") + al == nan(b, "in");
                if same_file && truthy(get(b, "tail")) {
                    put(&mut j, "tail", get(b, "tail").cloned());
                } else {
                    del(&mut j, "tail");
                }
                set(&mut j, "v", n(or0(a, "v").max(or0(b, "v")) + 1.0));
                if truthy(get(a, "stale")) || truthy(get(b, "stale")) || !same_file {
                    set(&mut j, "stale", true);
                }
                let extra = reanchor(&|c: &Value| same(get(c, "clip"), id.as_ref()), &j);
                return freeing(with_clips(joined(j), extra), std::slice::from_ref(b));
            }
            with_clips(joined(j), extra)
        }
        "delclip" => {
            let (Some(track), Some(clip)) = (track, clip) else {
                return err("That take is gone.");
            };
            if !mine(clip, me) {
                return err("Only whoever recorded it (or an admin) can delete a take.");
            }
            let mut t = track.clone();
            let clips = clip_list(track)
                .into_iter()
                .enumerate()
                .filter(|(i, _)| Some(*i) != ci)
                .map(|(_, c)| c)
                .collect();
            set(&mut t, "clips", Value::Array(clips));
            freeing(with_track(t, Vec::new()), std::slice::from_ref(clip))
        }
        "dellane" => {
            let lanes = clip.map_or(&[][..], |c| list(c, "lanes"));
            let k = int_in(get(msg, "lane"), 0.0, lanes.len() as f64 - 1.0);
            let (Some(track), Some(clip)) = (track, clip) else {
                return err("That take is gone.");
            };
            let Some(k) = k.map(|k| k as usize).filter(|_| lanes.len() >= 2) else {
                return err("No such pass.");
            };
            let l = &lanes[k];
            if !mine(if truthy(get(l, "by")) { l } else { clip }, me) {
                return err("Only whoever recorded it (or an admin) can delete a take.");
            }
            let playing = num(clip, "lane") == Some(k as f64);
            let c = if playing {
                (0..lanes.len())
                    .rev()
                    .filter(|i| *i != k)
                    .find_map(|i| pick_lane(clip, i))
            } else {
                Some(clip.clone())
            };
            let Some(mut c) = c else {
                return err("Pick another take first.");
            };
            let shift = |i: f64| if i > k as f64 { i - 1.0 } else { i };
            let rest: Vec<Value> = list(&c, "lanes")
                .iter()
                .enumerate()
                .filter(|(i, _)| *i != k)
                .map(|(_, l)| l.clone())
                .collect();
            set(&mut c, "lanes", Value::Array(rest.clone()));
            let lane = num(&c, "lane").map(|i| n(shift(i)));
            put(&mut c, "lane", lane);
            if list(&c, "comp").iter().any(|s| num(s, "lane") == Some(k as f64)) {
                del(&mut c, "comp");
            } else if truthy(get(&c, "comp")) {
                let comp = list(&c, "comp")
                    .iter()
                    .map(|s| piece(num(s, "lane").map(|i| n(shift(i))).as_ref(), nan(s, "from")))
                    .collect();
                set(&mut c, "comp", Value::Array(comp));
            }
            if let Some(play) = num(&c, "lane").and_then(|i| rest.get(i as usize)) {
                let (cs, cl) = (nan(&c, "start"), nan(&c, "length"));
                let s = cs.max(nan(play, "start"));
                let e = (cs + cl).min(nan(play, "start") + nan(play, "length"));
                if (!truthy(get(&c, "comp")) || rest.len() == 1) && truthy(get(play, "blob")) && e > s {
                    let i = nan(&c, "in") + s - cs;
                    set(&mut c, "start", n(s));
                    set(&mut c, "in", n(i));
                    set(&mut c, "length", n(e - s));
                }
            }
            if rest.len() == 1 {
                let only = &rest[0];
                let end = end_of(&c, get(&c, "blob"));
                del(&mut c, "lanes");
                del(&mut c, "lane");
                del(&mut c, "comp");
                if end > nan(&c, "in") + nan(&c, "length") {
                    set(&mut c, "end", n(end));
                }
                if truthy(get(only, "by")) {
                    put(&mut c, "by", get(only, "by").cloned());
                    del(&mut c, "byKey");
                    if truthy(get(only, "byKey")) {
                        put(&mut c, "byKey", get(only, "byKey").cloned());
                    }
                }
            }
            let mut t = track.clone();
            let clips = clip_list(track)
                .into_iter()
                .enumerate()
                .map(|(i, x)| if Some(i) == ci { fit_fades(c.clone()) } else { x })
                .collect();
            set(&mut t, "clips", Value::Array(clips));
            let gone = if truthy(get(l, "blob")) {
                vec![l.clone()]
            } else {
                Vec::new()
            };
            freeing(with_track(t, Vec::new()), &gone)
        }
        "marker" => {
            let marks = list(song, "markers");
            let m = if has(msg, "marker") {
                match marks.iter().position(|x| same(get(x, "id"), get(msg, "marker"))) {
                    Some(i) => Some(&marks[i]),
                    None => return err("That marker is gone."),
                }
            } else {
                None
            };
            let del_ = get(msg, "del") == Some(&Value::Bool(true));
            if del_ && m.is_none() {
                return err("That marker is gone.");
            }
            if del_ {
                let rest = marks
                    .iter()
                    .filter(|x| !std::ptr::eq(*x, m.unwrap_or(&Value::Null)))
                    .cloned()
                    .collect();
                return changed(tracks.to_vec(), vec![("markers", Some(Value::Array(rest)))]);
            }
            if m.is_none() && marks.len() >= MARKERS {
                return err(format!("A song holds {MARKERS} markers. Delete one first."));
            }
            let at = match m {
                Some(m) if !has(msg, "at") => num(m, "at"),
                _ => int_in(get(msg, "at"), 0.0, (nan(song, "bpm") * 60.0).floor()),
            };
            let Some(at) = at else {
                return err("A marker sits on a whole beat of the song.");
            };
            let name = plain(get(msg, "name"), 24);
            let mark = json!({
                "id": m.map_or_else(|| n(next), |m| m["id"].clone()),
                "at": n(at),
                "name": if name.is_empty() { m.map_or(json!("Marker"), |m| m["name"].clone()) } else { json!(name) },
            });
            let mut markers: Vec<Value> = marks
                .iter()
                .filter(|x| m.is_none_or(|m| !std::ptr::eq(*x, m)))
                .cloned()
                .collect();
            markers.push(mark);
            markers.sort_by(|a, b| {
                nan(a, "at")
                    .total_cmp(&nan(b, "at"))
                    .then(nan(a, "id").total_cmp(&nan(b, "id")))
            });
            let mut extra = vec![("markers", Some(Value::Array(markers)))];
            if m.is_none() {
                extra.push(("next", Some(n(next + 1.0))));
            }
            changed(tracks.to_vec(), extra)
        }
        "comment" => comment(song, tracks, msg, me, &now, next, track, clip, &changed),
        "delsong" => {
            if let Some(b) = busy.first() {
                return err(format!("{} is recording: wait for the take.", b.name));
            }
            if !mine(song, me) {
                return err("Only whoever made the song (or an admin) can delete it.");
            }
            let clips: Vec<Value> = clips_of(song).cloned().collect();
            freeing(json!({ "removed": song["id"] }), &clips)
        }
        "upload" => upload(
            songs,
            song,
            msg,
            me,
            o,
            track,
            clip,
            &tracks_full,
            &clips_full,
            &pieces_full,
        ),
        _ => err("Unknown jam change."),
    }
}

/// The song with these tracks and extra fields (jamChange's `changed`).
type Changed<'a> = dyn Fn(Vec<Value>, Vec<(&str, Option<Value>)>) -> Value + 'a;

#[allow(clippy::too_many_arguments)] // the closures jamChange shares with it
fn comment(
    song: &Value,
    tracks: &[Value],
    msg: &Value,
    me: &Me,
    now: &Value,
    next: f64,
    track: Option<&Value>,
    clip: Option<&Value>,
    changed: &Changed,
) -> Value {
    let all = list(song, "comments");
    let ni = if has(msg, "comment") {
        match all.iter().position(|x| same(get(x, "id"), get(msg, "comment"))) {
            Some(i) => Some(i),
            None => return err("That note is gone."),
        }
    } else {
        None
    };
    let text = |v: Option<&Value>| -> Option<String> {
        let s = v?.as_str().filter(|s| chars(s) <= COMMENT_TEXT)?;
        let t = super::js::trim(&lines_clean(s)).to_owned();
        (!t.is_empty()).then_some(t)
    };
    let bad = || err(format!("A note is text up to {COMMENT_TEXT} characters."));
    let put_ = |x: Value, more: i64| -> Value {
        if more > 0 && comment_chars(all) as i64 + more > COMMENT_CHARS as i64 {
            return err("This song's notes are full: delete some first.");
        }
        let comments = match ni {
            Some(i) => all
                .iter()
                .enumerate()
                .map(|(j, y)| if j == i { x.clone() } else { y.clone() })
                .collect(),
            None => all.iter().cloned().chain(std::iter::once(x)).collect(),
        };
        let mut extra = vec![("comments", Some(Value::Array(comments)))];
        if ni.is_none() {
            extra.push(("next", Some(n(next + 1.0))));
        }
        changed(tracks.to_vec(), extra)
    };
    let cost = |t: &str| (NOTE_COST + chars(t)) as i64;
    let Some(i) = ni else {
        if all.len() >= COMMENTS {
            return err(format!("A song holds {COMMENTS} notes. Delete or resolve some first."));
        }
        let t = text(get(msg, "text"));
        let at = int_in(get(msg, "at"), 0.0, HOUR);
        let zero = json!(0);
        let len = int_in(def(msg, "len").or(Some(&zero)), 0.0, HOUR);
        let color = if has(msg, "color") {
            int_in(get(msg, "color"), 0.0, COLORS - 1.0)
        } else {
            None
        };
        let Some(t) = t else { return bad() };
        if has(msg, "color") && color.is_none() {
            return err("Unknown color.");
        }
        let (Some(at), Some(len)) = (at, len) else {
            return err("That note has no place on the timeline.");
        };
        if has(msg, "track") && track.is_none() {
            return err("That track is gone.");
        }
        if has(msg, "clip") && clip.is_none() {
            return err("That take is gone.");
        }
        let off = clip.map_or(0.0, |c| nan(c, "start"));
        let x = obj([
            ("id", Some(n(next))),
            ("by", Some(json!(me.name))),
            ("byKey", by_key_of(me)),
            ("ts", Some(now.clone())),
            ("at", Some(n(at - off))),
            ("len", (len != 0.0).then(|| n(len))),
            ("track", track.and_then(|t| get(t, "id").cloned())),
            ("clip", clip.and_then(|c| get(c, "id").cloned())),
            ("text", Some(json!(t))),
            ("color", color.map(n)),
        ]);
        if clip.is_some() && at - off < 0.0 {
            return err("That note has no place on the timeline.");
        }
        let c = cost(&t);
        return put_(x, c);
    };
    let nn = &all[i];
    if has(msg, "reply") {
        let Some(t) = text(get(msg, "reply")) else { return bad() };
        if list(nn, "replies").len() >= REPLIES {
            return err(format!("A note holds {REPLIES} replies."));
        }
        let mut x = nn.clone();
        let mut replies = list(nn, "replies").to_vec();
        replies.push(obj([
            ("by", Some(json!(me.name))),
            ("byKey", by_key_of(me)),
            ("ts", Some(now.clone())),
            ("text", Some(json!(t))),
        ]));
        set(&mut x, "replies", Value::Array(replies));
        let c = cost(&t);
        return put_(x, c);
    }
    if let Some(Value::Bool(done)) = get(msg, "done") {
        let mut x = nn.clone();
        del(&mut x, "done");
        if *done {
            set(&mut x, "done", json!({ "by": me.name, "ts": now }));
        }
        return put_(x, 0);
    }
    if !mine(nn, me) {
        return err("Only whoever wrote it (or an admin) can change a note.");
    }
    if get(msg, "del") == Some(&Value::Bool(true)) {
        let rest = all
            .iter()
            .enumerate()
            .filter(|(j, _)| *j != i)
            .map(|(_, x)| x.clone())
            .collect();
        return changed(tracks.to_vec(), vec![("comments", Some(Value::Array(rest)))]);
    }
    if !has(msg, "text") && !has(msg, "color") && !has(msg, "at") {
        return err("Unknown note change.");
    }
    // a move (at: where it now starts on the timeline; on a region it counts from its start)
    let off = get(nn, "clip")
        .and_then(|id| clips_of(song).find(|c| same(get(c, "id"), Some(id))))
        .map_or(0.0, |c| nan(c, "start"));
    let to = if has(msg, "at") {
        match int_in(get(msg, "at"), 0.0, HOUR) {
            Some(a) if a - off >= 0.0 => n(a - off),
            _ => return err("That note has no place on the timeline."),
        }
    } else {
        get(nn, "at").cloned().unwrap_or(Value::Null)
    };
    if !has(msg, "text") && !has(msg, "color") {
        let mut x = nn.clone();
        set(&mut x, "at", to);
        return put_(x, 0);
    }
    let t = if has(msg, "text") {
        text(get(msg, "text"))
    } else {
        str_of(nn, "text").map(str::to_owned)
    };
    let color = match get(msg, "color") {
        None => get(nn, "color").cloned(),
        Some(Value::Null) => None,
        v => int_in(v, 0.0, COLORS - 1.0).map(n),
    };
    let Some(t) = t.filter(|t| !t.is_empty()) else {
        return bad();
    };
    if get(msg, "color").is_some_and(|c| !c.is_null()) && color.is_none() {
        return err("Unknown color.");
    }
    let mut x = nn.clone();
    del(&mut x, "color");
    set(&mut x, "at", to);
    set(&mut x, "text", t.clone());
    put(&mut x, "color", color);
    set(&mut x, "edited", true);
    let more = chars(&t) as i64 - str_of(nn, "text").map_or(0, chars) as i64;
    put_(x, more)
}

#[allow(clippy::too_many_arguments)] // the closures jamChange shares with it
fn upload(
    songs: &[Value],
    song: &Value,
    msg: &Value,
    me: &Me,
    o: &Opts,
    track: Option<&Value>,
    clip: Option<&Value>,
    tracks_full: &dyn Fn(f64) -> Option<Value>,
    clips_full: &dyn Fn(f64) -> Option<Value>,
    pieces_full: &dyn Fn(f64) -> Option<Value>,
) -> Value {
    let caps = &o.caps;
    let drive = caps.drive;
    let size = get(msg, "size");
    let size_bad = !is_int(size)
        || size
            .and_then(Value::as_f64)
            .is_none_or(|s| s < 1.0 || s > if drive { DRIVE_MAX } else { FILE_MAX });
    let size_error = || {
        err(if drive {
            "A file can be up to 1 GB.".to_owned()
        } else {
            format!("A file can be up to {}.", mb(FILE_MAX))
        })
    };
    let size_n = size.and_then(Value::as_f64).unwrap_or(f64::NAN);
    let drive_flag = drive.then_some(Value::Bool(true));
    if has(msg, "bounce") {
        let r = track.and_then(|t| list(t, "clips").iter().find(|x| same(get(x, "id"), get(msg, "bounce"))));
        let Some(r) = r.filter(|r| is_midi(Some(r))) else {
            return err("That region is gone.");
        };
        let ext = str_of(msg, "ext");
        if !matches!(ext, Some("flac" | "wav")) {
            return err("A bounce is FLAC or WAV.");
        }
        if size_bad {
            return size_error();
        }
        let zero = json!(0);
        let pre = int_in(get(msg, "pre"), 0.0, PRE_MAX);
        let tail = int_in(def(msg, "tail").or(Some(&zero)), 0.0, TAIL_MAX);
        let end = int_in(get(msg, "end"), 1.0, HOUR + PRE_MAX + TAIL_MAX);
        let v = int_in(get(msg, "v"), 0.0, 2_147_483_648.0);
        let (Some(pre), Some(tail), Some(end), Some(v)) = (pre, tail, end, v) else {
            return err("That bounce has no place on the timeline.");
        };
        if let Some(full) = jam_room(songs, size_n, Some(&me.name), caps, drive) {
            return err(full);
        }
        return json!({ "upload": obj([
            ("song", get(song, "id").cloned()),
            ("track", track.and_then(|t| get(t, "id").cloned())),
            ("bounce", get(r, "id").cloned()),
            ("name", Some(json!(plain(get(msg, "name"), 40)))),
            ("ext", get(msg, "ext").cloned()),
            ("size", size.cloned()),
            ("pre", Some(n(pre))),
            ("tail", Some(n(tail))),
            ("end", Some(n(end))),
            ("v", Some(n(v))),
            ("drive", drive_flag),
        ]) });
    }
    if has(msg, "clip") {
        if !drive {
            return err("Link a Google Drive first (Room settings) to move takes there.");
        }
        let want = def(msg, "blob").or_else(|| clip.and_then(|c| get(c, "blob"))).cloned();
        let f = clip.and_then(|c| files_of(c).into_iter().find(|x| same(get(x, "blob"), want.as_ref())));
        let (Some(f), Some(clip)) = (f, clip) else {
            return err("That take is gone.");
        };
        if truthy(get(&f, "drive")) {
            return err("That take is on the Drive already.");
        }
        if !is_int(get(&f, "size")) || nan(&f, "size") < 1.0 {
            return err("That take's size is unknown.");
        }
        if let Some(full) = jam_room(songs, nan(&f, "size"), str_of(&f, "by"), caps, drive) {
            return err(full);
        }
        return json!({ "upload": obj([
            ("song", get(song, "id").cloned()),
            ("track", track.and_then(|t| get(t, "id").cloned())),
            ("clip", get(clip, "id").cloned()),
            ("blob", get(&f, "blob").cloned()),
            ("name", Some(json!(plain(get(msg, "name"), 40)))),
            ("ext", def(&f, "ext").or_else(|| get(clip, "ext")).cloned()),
            ("size", get(&f, "size").cloned()),
            ("drive", Some(json!(true))),
            ("move", Some(json!(true))),
        ]) });
    }
    if has(msg, "track") && track.is_none() {
        return err("That track is gone.");
    }
    if track.is_some_and(|t| truthy(get(t, "sound"))) {
        return err("Audio goes on an audio track: this one plays an instrument.");
    }
    if track.is_none()
        && let Some(f) = tracks_full(1.0)
    {
        return f;
    }
    let into = if has(msg, "into") {
        match track.and_then(|t| list(t, "clips").iter().find(|x| same(get(x, "id"), get(msg, "into")))) {
            Some(c) => Some(c),
            None => return err("That take is gone."),
        }
    } else {
        None
    };
    let msg_lanes = get(msg, "lanes").and_then(Value::as_array);
    if let Some(into) = into {
        let have = get(into, "lanes").and_then(Value::as_array).map_or(1, Vec::len) as f64;
        if have + msg_lanes.map_or(1, Vec::len) as f64 > LANES {
            return err(format!("A take folder holds {LANES} takes. Delete some first."));
        }
    }
    if into.is_none()
        && let Some(f) = clips_full(1.0)
    {
        return f;
    }
    if let Some(f) = pieces_full(1.0) {
        return f;
    }
    let ext = str_of(msg, "ext");
    if !ext.is_some_and(|e| EXTS.contains(&e)) {
        return err("WAV, AIFF, FLAC, Ogg or MP3 only.");
    }
    if size_bad {
        return size_error();
    }
    let place = place_of(get(msg, "start"), def(msg, "in"), get(msg, "length"));
    let lanes: Option<Vec<Option<(f64, f64, f64)>>> = if has(msg, "lanes") {
        Some(match msg_lanes.filter(|a| a.len() as f64 <= LANES) {
            Some(a) => a
                .iter()
                .map(|l| {
                    if l.is_object() {
                        place_of(get(l, "start"), def(l, "in"), get(l, "length"))
                    } else {
                        None
                    }
                })
                .collect(),
            None => vec![None],
        })
    } else {
        None
    };
    let Some((start, at, length)) = place.filter(|_| lanes.as_ref().is_none_or(|l| l.iter().all(Option::is_some)))
    else {
        return err("That take has no place on the timeline.");
    };
    let lanes: Option<Vec<(f64, f64, f64)>> = lanes.map(|l| l.into_iter().flatten().collect());
    let dry = if has(msg, "dry") {
        let key = get(msg, "dry").and_then(|d| str_of(d, "key")).filter(|k| {
            (1..=64).contains(&k.chars().count())
                && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        });
        match key {
            Some(k) => Some(json!({ "key": k })),
            None => return err("That take's dry copy has a bad name."),
        }
    } else {
        None
    };
    if let Some(d) = &dry
        && jam_files(songs)
            .iter()
            .any(|f| get(f, "dry").and_then(|x| get(x, "key")) == get(d, "key") && !owns(f, me))
    {
        return err("That take's dry copy has a bad name.");
    }
    if let Some(full) = jam_room(songs, size_n, Some(&me.name), caps, drive) {
        return err(full);
    }
    let mut up = obj([
        ("song", get(song, "id").cloned()),
        ("track", track.and_then(|t| get(t, "id").cloned())),
        ("name", Some(json!(plain(get(msg, "name"), 40)))),
        ("ext", get(msg, "ext").cloned()),
        ("size", size.cloned()),
        ("start", Some(n(start))),
        ("in", Some(n(at))),
        ("length", Some(n(length))),
    ]);
    if let Some(l) = lanes.filter(|l| !l.is_empty()) {
        let lane = int_in(get(msg, "lane"), 0.0, l.len() as f64 - 1.0).unwrap_or(l.len() as f64 - 1.0);
        let passes = l
            .iter()
            .map(|(s, i, len)| json!({ "start": n(*s), "in": n(*i), "length": n(*len) }))
            .collect();
        set(&mut up, "lanes", Value::Array(passes));
        set(&mut up, "lane", n(lane));
    }
    if let Some(into) = into {
        put(&mut up, "into", get(into, "id").cloned());
    }
    put(&mut up, "dry", dry);
    put(&mut up, "drive", drive_flag);
    json!({ "upload": up })
}

/// What a batch can't hold (rules.ts `BATCH_NOT`).
const BATCH_NOT: [&str; 11] = [
    "batch", "upload", "lock", "unlock", "new", "dupsong", "delsong", "open", "riff", "file", "uploaded",
];

/// Several edits of one song, all or none (the room's `do:'batch'`, #963; rules.ts jamBatch): each op sees the one
/// before; the first refusal refuses them all; the files the ops free, once, if nothing in the end plays them.
pub fn jam_batch(songs: &[Value], msg: &Value, me: &Me, o: &Opts) -> Value {
    let Some(ops) = get(msg, "ops")
        .and_then(Value::as_array)
        .filter(|a| (1..=16).contains(&a.len()))
    else {
        return err("A batch holds 1 to 16 changes.");
    };
    let no = || err("That change can't go in a batch.");
    let mut cur: Vec<Value> = songs.to_vec();
    let (mut gone, mut drive): (Vec<Value>, Vec<Value>) = (Vec::new(), Vec::new());
    for op in ops {
        let Some(d) = op.is_object().then(|| str_of(op, "do")).flatten() else {
            return no();
        };
        if BATCH_NOT.contains(&d) || (has(op, "song") && !same(get(op, "song"), get(msg, "song"))) {
            return no();
        }
        let mut op = op.clone();
        put(&mut op, "song", get(msg, "song").cloned());
        let r = jam_change(&cur, &op, me, o);
        if error_of(&r).is_some() {
            return r;
        }
        let Some(song) = get(&r, "song") else { return no() };
        for x in &mut cur {
            if same(get(x, "id"), get(song, "id")) {
                x.clone_from(song);
            }
        }
        gone.extend(list(&r, "freed").iter().chain(list(&r, "trash")).cloned());
        drive.extend(list(&r, "trash").iter().cloned());
    }
    let used: Vec<Value> = jam_files(&cur).iter().filter_map(|f| get(f, "blob").cloned()).collect();
    let mut free: Vec<Value> = Vec::new();
    for b in gone {
        if !used.iter().any(|u| same(Some(u), Some(&b))) && !free.iter().any(|x| same(Some(x), Some(&b))) {
            free.push(b);
        }
    }
    let on_drive = |b: &Value| drive.iter().any(|x| same(Some(x), Some(b)));
    let (trash, freed): (Vec<Value>, Vec<Value>) = free.into_iter().partition(|b| on_drive(b));
    let song = cur.iter().find(|s| same(get(s, "id"), get(msg, "song"))).cloned();
    obj([
        ("song", song),
        ("freed", (!freed.is_empty()).then_some(Value::Array(freed))),
        ("trash", (!trash.is_empty()).then_some(Value::Array(trash))),
    ])
}
