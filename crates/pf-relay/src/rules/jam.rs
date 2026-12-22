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

use super::{Who, my_key, plain, put_by_key, str_of};
use fancy_regex::Regex;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

mod duptrack;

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

/// `Math.round`: halves go up.
fn js_round(x: f64) -> f64 {
    (x + 0.5).floor()
}

/// A number as JSON the way JS prints it: a whole value is an integer.
pub fn numv(x: f64) -> Value {
    if x.is_finite() && x.fract() == 0.0 && x.abs() < 9.0e15 {
        Value::from(x as i64)
    } else {
        serde_json::Number::from_f64(x).map_or(Value::Null, Value::Number)
    }
}

fn fnum(v: &Value, k: &str) -> f64 {
    v.get(k).and_then(Value::as_f64).unwrap_or(f64::NAN)
}

/// `??`: absent and null are both "nothing".
fn nn(v: Option<&Value>) -> Option<&Value> {
    v.filter(|x| !x.is_null())
}

fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|x| x != 0.0 && !x.is_nan()),
        Some(Value::String(s)) => !s.is_empty(),
        Some(_) => true,
    }
}

/// `===` on two JSON values (numbers by value, so `1 === 1.0`); `undefined === undefined`.
fn eqv(a: Option<&Value>, b: Option<&Value>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => match (x.as_f64(), y.as_f64()) {
            (Some(p), Some(q)) => p == q,
            _ => x == y,
        },
        _ => false,
    }
}

fn set(v: &mut Value, k: &str, x: Value) {
    if let Some(m) = v.as_object_mut() {
        m.insert(k.to_string(), x);
    }
}

fn del(v: &mut Value, k: &str) {
    if let Some(m) = v.as_object_mut() {
        m.remove(k);
    }
}

fn set_opt(v: &mut Value, k: &str, x: Option<Value>) {
    match x {
        Some(x) => set(v, k, x),
        None => del(v, k),
    }
}

fn set_f(v: &mut Value, k: &str, x: f64) {
    set(v, k, numv(x));
}

fn copy_key(to: &mut Value, from: &Value, k: &str) {
    if let Some(x) = from.get(k) {
        set(to, k, x.clone());
    }
}

fn arr<'a>(v: &'a Value, k: &str) -> &'a [Value] {
    v.get(k).and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

fn tracks_of(song: &Value) -> &[Value] {
    arr(song, "tracks")
}

fn clips_arr(track: &Value) -> &[Value] {
    arr(track, "clips")
}

fn lanes_of(c: &Value) -> &[Value] {
    arr(c, "lanes")
}

fn clips_of(song: &Value) -> Vec<&Value> {
    tracks_of(song).iter().flat_map(|t| clips_arr(t).iter()).collect()
}

fn is_midi(c: &Value) -> bool {
    c.get("notes").is_some_and(Value::is_array)
}

fn by_key_into(v: &mut Value, me: &Who) {
    if let Some(m) = v.as_object_mut() {
        put_by_key(m, me);
    }
}

fn byk(x: &Value) -> Option<&str> {
    x.get("byKey").and_then(Value::as_str).filter(|s| !s.is_empty())
}

fn js_max(it: impl IntoIterator<Item = f64>) -> f64 {
    it.into_iter().fold(f64::NEG_INFINITY, |a, b| {
        if a.is_nan() || b.is_nan() { f64::NAN } else { a.max(b) }
    })
}

fn js_min(it: impl IntoIterator<Item = f64>) -> f64 {
    it.into_iter().fold(f64::INFINITY, |a, b| {
        if a.is_nan() || b.is_nan() { f64::NAN } else { a.min(b) }
    })
}

fn chars(s: &str) -> usize {
    s.chars().count()
}

/// `Number.isInteger(v) && v >= lo && v <= hi`: the value as a number, or `None`.
pub fn jam_int(v: Option<&Value>, lo: f64, hi: f64) -> Option<f64> {
    let x = v?.as_f64()?;
    (x.is_finite() && x.fract() == 0.0 && x >= lo && x <= hi).then_some(x)
}

/// A finite number clamped to `lo..=hi`, else `None`.
pub fn jam_num(v: Option<&Value>, lo: f64, hi: f64) -> Option<f64> {
    let x = v?.as_f64()?;
    x.is_finite().then(|| x.max(lo).min(hi))
}

fn bpm_of(v: Option<&Value>) -> Option<f64> {
    let x = v?.as_f64()?;
    (30.0..=300.0).contains(&x).then(|| js_round(x))
}

fn is_int(v: Option<&Value>) -> Option<f64> {
    let x = v?.as_f64()?;
    (x.is_finite() && x.fract() == 0.0).then_some(x)
}

fn mb(n: f64) -> String {
    format!("{} MB", js_round(n / 1_048_576.0) as i64)
}

fn gb(n: f64) -> String {
    format!("{} GB", js_round(n / 1_073_741_824.0) as i64)
}

fn is_cc_bidi(c: char) -> bool {
    c.is_control() || ('\u{202a}'..='\u{202e}').contains(&c) || ('\u{2066}'..='\u{2069}').contains(&c)
}

fn crlf(s: &str) -> String {
    s.replace("\r\n", "\n").replace('\r', "\n")
}

fn blank_cc(s: &str) -> String {
    s.chars()
        .map(|c| if c != '\n' && is_cc_bidi(c) { ' ' } else { c })
        .collect()
}

/// JS `trim()`/`trimEnd()` whitespace.
fn js_ws(c: char) -> bool {
    c.is_whitespace() || c == '\u{feff}'
}

fn note_clean(v: &str) -> String {
    blank_cc(&crlf(v)).trim_matches(js_ws).to_string()
}

// ---------- owner keys

/// The app's ownerKey (in join): a random string of 22-64 word characters, else `None`.
pub fn owner_key_of(k: Option<&Value>) -> Option<String> {
    let s = k?.as_str()?;
    let ok = (22..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    ok.then(|| s.to_string())
}

/// An install's earlier ownerKeys: valid ones, no repeats, at most 2.
pub fn owner_keys_of(a: Option<&Value>) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for k in a.and_then(Value::as_array).map_or(&[][..], Vec::as_slice) {
        if let Some(s) = owner_key_of(Some(k)) {
            if !out.contains(&s) {
                out.push(s);
            }
        }
    }
    out.truncate(2);
    out
}

// ---------- eq (renderer/presets.ts)

/// A browser strip's EQ: bands in dB (±12, half dB), the mid's frequency and the high-pass; `None` when not an object.
pub fn eq_of(e: Option<&Value>) -> Option<Value> {
    let o = e?.as_object()?;
    let db = |k: &str| match o.get(k).and_then(Value::as_f64) {
        Some(v) if v.is_finite() => (js_round(v * 2.0) / 2.0).max(-12.0).min(12.0),
        _ => 0.0,
    };
    let freq = match o.get("freq").and_then(Value::as_f64) {
        Some(v) if v.is_finite() => js_round(v).max(40.0).min(10000.0),
        _ => 1000.0,
    };
    let hp = match o.get("hp").and_then(Value::as_f64) {
        Some(v) if v == 0.0 || v == 80.0 || v == 120.0 => v,
        _ => 0.0,
    };
    Some(
        json!({ "low": numv(db("low")), "mid": numv(db("mid")), "freq": numv(freq), "high": numv(db("high")), "hp": numv(hp) }),
    )
}

/// Any band off flat.
pub fn eq_on(e: Option<&Value>) -> bool {
    e.and_then(Value::as_object)
        .is_some_and(|o| ["low", "mid", "high", "hp"].iter().any(|k| truthy(o.get(*k))))
}

// ---------- lists and views

/// `welcome.jams` and `{ t: 'jams' }`: the list, without the tracks.
pub fn jam_list(songs: &[Value]) -> Value {
    Value::Array(
        songs
            .iter()
            .map(|s| {
                let mut o = json!({});
                for k in ["id", "name", "bpm", "beats", "by", "ts", "changed"] {
                    copy_key(&mut o, s, k);
                }
                set(&mut o, "trackCount", Value::from(tracks_of(s).len()));
                o
            })
            .collect(),
    )
}

fn strip_by_key(v: &Value) -> Value {
    match v {
        Value::Object(m) => Value::Object(
            m.iter()
                .filter(|(k, _)| k.as_str() != "byKey")
                .map(|(k, x)| (k.clone(), strip_by_key(x)))
                .collect(),
        ),
        Value::Array(a) => Value::Array(a.iter().map(strip_by_key).collect()),
        other => other.clone(),
    }
}

/// The song without any `byKey` (#317), made once per broadcast.
pub fn jam_shown(song: &Value) -> Value {
    strip_by_key(song)
}

/// A song as member `me` gets it: `shown` plus `mine` (the ids of what me made).
pub fn jam_song_for(song: &Value, me: &Who, shown: &Value) -> Value {
    let mut items: Vec<&Value> = vec![song];
    items.extend(tracks_of(song));
    let clips = clips_of(song);
    items.extend(clips.iter().copied());
    items.extend(clips.iter().flat_map(|c| lanes_of(c).iter()));
    items.extend(arr(song, "comments"));
    let mine: Vec<Value> = items
        .into_iter()
        .filter(|x| {
            if let Some(k) = byk(x) {
                my_key(Some(k), me)
            } else {
                truthy(x.get("by")) && x.get("by").and_then(Value::as_str) == Some(me.name.as_str())
            }
        })
        .map(|x| {
            nn(x.get("id"))
                .or_else(|| nn(x.get("blob")))
                .cloned()
                .unwrap_or(Value::Null)
        })
        .collect();
    let mut out = shown.clone();
    set(&mut out, "mine", Value::Array(mine));
    out
}

/// The live record locks among the members (an expired lock frees edits).
pub fn jam_locks_of(members: &[JamMember], now: u64) -> Vec<Lock> {
    members
        .iter()
        .filter_map(|m| {
            let l = m.jam_lock.as_ref()?;
            ((i128::from(now) - i128::from(l.since)) < i128::from(JAM_LOCK_MS)).then(|| Lock {
                id: m.id,
                name: m.name.clone(),
                song: l.song.clone(),
                tracks: l.tracks.clone(),
                takes: l.takes.unwrap_or(0),
            })
        })
        .collect()
}

/// The roster's `rec` (the song a member records in) and `recTracks`: `{}` when not recording.
pub fn rec_of(m: &JamMember, now: u64) -> Value {
    match &m.jam_lock {
        Some(l) if (i128::from(now) - i128::from(l.since)) < i128::from(JAM_LOCK_MS) => {
            let mut o = json!({ "rec": l.song });
            if let Some(t) = &l.tracks {
                set(&mut o, "recTracks", Value::Array(t.clone()));
            }
            o
        }
        _ => json!({}),
    }
}

// ---------- notes (MIDI)

fn ticks_of(bpm: f64, samples: f64) -> f64 {
    let sign = if samples == 0.0 { 0.0 } else { samples.signum() };
    sign * js_round(samples.abs() * bpm / 6000.0)
}

fn notes_where(n: &[f64], ok: impl Fn(f64) -> bool) -> Vec<f64> {
    n.chunks_exact(4).filter(|c| ok(c[0])).flatten().copied().collect()
}

fn rebase(n: &[f64], k: f64) -> Vec<f64> {
    n.iter()
        .enumerate()
        .map(|(i, x)| if i % 4 == 0 { x - k } else { *x })
        .collect()
}

fn notes_vec(c: &Value) -> Vec<f64> {
    arr(c, "notes").iter().map(|x| x.as_f64().unwrap_or(f64::NAN)).collect()
}

fn notes_val(n: &[f64]) -> Value {
    Value::Array(n.iter().map(|x| numv(*x)).collect())
}

fn notes_in(song: &Value) -> f64 {
    clips_of(song).iter().map(|c| arr(c, "notes").len() as f64 / 4.0).sum()
}

/// Notes an app sent: whole numbers in range, at most `JAM_NOTES`, sorted by time then key; `None` when not.
fn notes_of(v: Option<&Value>) -> Option<Vec<f64>> {
    let a = v?.as_array()?;
    if a.len() % 4 != 0 || a.len() > JAM_NOTES * 4 {
        return None;
    }
    let mut n: Vec<[f64; 4]> = vec![];
    for q in a.chunks_exact(4) {
        let t = jam_int(q.first(), -TICKS_MAX, TICKS_MAX)?;
        let dur = jam_int(q.get(1), 1.0, TICKS_MAX)?;
        let key = jam_int(q.get(2), 0.0, 127.0)?;
        let vel = jam_int(q.get(3), 1.0, 127.0)?;
        n.push([t, dur, key, vel]);
    }
    n.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[2].total_cmp(&b[2])));
    Some(n.into_iter().flatten().collect())
}

fn is_hex_cid(s: &str) -> bool {
    (1..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// A track's sound an app sent, or `None`.
fn instrument_of(s: Option<&Value>) -> Option<Value> {
    let kind = s.and_then(|s| s.get("kind")).and_then(Value::as_str);
    if let Some(k) = kind.filter(|k| JAM_SOUNDS.contains(k)) {
        return Some(json!({ "kind": k }));
    }
    let name = plain(s.and_then(|s| s.get("name")), 64);
    let cid = s
        .and_then(|s| s.get("cid"))
        .and_then(Value::as_str)
        .filter(|c| is_hex_cid(c))
        .unwrap_or("");
    if kind != Some("plugin") || name.is_empty() || cid.is_empty() {
        return None;
    }
    let mut o =
        json!({ "kind": "plugin", "name": name, "vendor": plain(s.and_then(|s| s.get("vendor")), 64), "cid": cid });
    if s.and_then(|s| s.get("rt")) == Some(&Value::Bool(true)) {
        set(&mut o, "rt", Value::Bool(true));
    }
    Some(o)
}

fn restale(c: &Value) -> Value {
    if !is_midi(c) {
        return c.clone();
    }
    let mut n = c.clone();
    let v = nn(c.get("v")).and_then(Value::as_f64).unwrap_or(0.0);
    set_f(&mut n, "v", v + 1.0);
    set(&mut n, "stale", Value::Bool(true));
    n
}

// ---------- files and caps

/// Every file a clip plays, one per blob (a retake lane's own entry over the window's).
fn files_of(c: &Value) -> Vec<Value> {
    let mut all: Vec<&Value> = vec![c];
    all.extend(lanes_of(c));
    uniq_by_blob(all.into_iter().filter(|x| truthy(x.get("blob"))).cloned().collect())
}

fn blob_key(x: &Value) -> Option<String> {
    x.get("blob").map(Value::to_string)
}

/// A JS `Map` keyed by blob: the first key's place, the last value.
fn uniq_by_blob(items: Vec<Value>) -> Vec<Value> {
    let mut out: Vec<Value> = vec![];
    let mut at: HashMap<Option<String>, usize> = HashMap::new();
    for x in items {
        let k = blob_key(&x);
        if let Some(&p) = at.get(&k) {
            if let Some(slot) = out.get_mut(p) {
                *slot = x;
            }
        } else {
            at.insert(k, out.len());
            out.push(x);
        }
    }
    out
}

fn files_in<'a>(songs: impl Iterator<Item = &'a Value>) -> Vec<Value> {
    songs
        .flat_map(|s| clips_of(s).into_iter().flat_map(files_of).collect::<Vec<_>>())
        .collect()
}

/// Every file the room's songs play.
pub fn jam_files(songs: &[Value]) -> Vec<Value> {
    files_in(songs.iter())
}

/// What deleting `gone` frees, given the songs after the change: `(freed, trash)` blob ids no clip or lane still plays.
fn freed_of<'a>(gone: &[Value], songs: impl Iterator<Item = &'a Value>) -> (Vec<Value>, Vec<Value>) {
    let used: HashSet<Option<String>> = files_in(songs).iter().map(blob_key).collect();
    let free = uniq_by_blob(gone.iter().filter(|c| !used.contains(&blob_key(c))).cloned().collect());
    let pick = |drive: bool| {
        free.iter()
            .filter(|c| truthy(c.get("drive")) == drive)
            .map(|c| c.get("blob").cloned().unwrap_or(Value::Null))
            .collect()
    };
    (pick(false), pick(true))
}

fn segments_of(song: &Value) -> f64 {
    clips_of(song)
        .iter()
        .map(|c| {
            let n = c.get("comp").and_then(Value::as_array).map_or(0, Vec::len);
            if n == 0 { 1.0 } else { n as f64 }
        })
        .sum()
}

fn end_of(c: &Value, blob: Option<&Value>) -> f64 {
    let blob = blob.or_else(|| c.get("blob"));
    let own = if eqv(blob, c.get("blob")) {
        nn(c.get("end"))
            .and_then(Value::as_f64)
            .unwrap_or_else(|| fnum(c, "in") + fnum(c, "length"))
    } else {
        0.0
    };
    js_max(
        std::iter::once(own).chain(
            lanes_of(c)
                .iter()
                .filter(|l| eqv(nn(l.get("blob")).or_else(|| c.get("blob")), blob))
                .map(|l| fnum(l, "in") + fnum(l, "length")),
        ),
    )
}

/// Bytes stored in the room (or by one name); a blob several clips play counts once; riffs in chat too.
pub fn jam_used(songs: &[Value], by: Option<&str>, riffs: &[Value], drive: bool) -> f64 {
    used_in(songs.iter(), by, riffs, drive)
}

fn used_in<'a>(songs: impl Iterator<Item = &'a Value>, by: Option<&str>, riffs: &[Value], drive: bool) -> f64 {
    let mut all = files_in(songs);
    all.extend(riffs.iter().cloned());
    uniq_by_blob(all)
        .iter()
        .filter(|f| {
            truthy(f.get("drive")) == drive && by.is_none_or(|b| f.get("by").and_then(Value::as_str) == Some(b))
        })
        .map(|f| nn(f.get("size")).and_then(Value::as_f64).unwrap_or(0.0))
        .sum()
}

fn room_check<'a>(
    songs: impl Iterator<Item = &'a Value> + Clone,
    size: f64,
    name: Option<&str>,
    caps: &JamCaps,
) -> Option<String> {
    if caps.drive {
        if used_in(songs.clone(), None, &caps.kept, true) + size > caps.drive_max {
            return Some(format!(
                "The room's Google Drive is full ({} for the room): delete some takes or kept files first.",
                gb(caps.drive_max)
            ));
        }
        if used_in(songs, name, &caps.kept, true) + size > caps.drive_max / 2.0 {
            return Some(format!(
                "You have {} in the room's Google Drive: delete some of yours first.",
                gb(caps.drive_max / 2.0)
            ));
        }
        return None;
    }
    if used_in(songs.clone(), None, &caps.riffs, false) + size > caps.room_max {
        return Some(format!(
            "The room is full ({} of recordings): delete a song or some takes first.",
            mb(caps.room_max)
        ));
    }
    if used_in(songs, name, &caps.riffs, false) + size > caps.member_max {
        return Some(format!(
            "You have {} of recordings in this room: delete some of yours first.",
            mb(caps.member_max)
        ));
    }
    None
}

/// The room's and the member's budgets for `size` more bytes: an error message, or `None`.
pub fn jam_room(songs: &[Value], size: f64, me: &Who, caps: &JamCaps) -> Option<String> {
    room_check(songs.iter(), size, Some(me.name.as_str()), caps)
}

// ---------- clip geometry

#[derive(Clone, Copy)]
struct Place {
    start: f64,
    at: f64,
    length: f64,
}

fn place_of(start: Option<&Value>, at: Option<&Value>, length: Option<&Value>) -> Option<Place> {
    let start = jam_int(start, 0.0, HOUR)?;
    let at = match nn(at) {
        None => 0.0,
        a => jam_int(a, 0.0, HOUR)?,
    };
    let length = jam_int(length, 1.0, HOUR)?;
    Some(Place { start, at, length })
}

fn place_msg(m: &Value) -> Option<Place> {
    place_of(m.get("start"), m.get("in"), m.get("length"))
}

fn put_place(c: &mut Value, p: Place) {
    set_f(c, "start", p.start);
    set_f(c, "in", p.at);
    set_f(c, "length", p.length);
}

fn place_val(p: Place) -> Value {
    json!({ "start": numv(p.start), "in": numv(p.at), "length": numv(p.length) })
}

/// Fades shortened to fit the clip: the fade-in keeps its length first.
fn fit_fades(mut c: Value) -> Value {
    let length = fnum(&c, "length");
    if let Some(fi) = c.get("fadeIn").and_then(Value::as_f64) {
        if fi > length {
            set_f(&mut c, "fadeIn", length);
        }
    }
    let fin = nn(c.get("fadeIn")).and_then(Value::as_f64).unwrap_or(0.0);
    if let Some(fo) = c.get("fadeOut").and_then(Value::as_f64) {
        if fo > length - fin {
            set_f(&mut c, "fadeOut", length - fin);
        }
    }
    c
}

type Comp = Vec<(f64, f64)>;

fn comp_of_val(c: &Value) -> Comp {
    arr(c, "comp")
        .iter()
        .map(|s| (fnum(s, "lane"), fnum(s, "from")))
        .collect()
}

fn comp_val(c: &[(f64, f64)]) -> Value {
    Value::Array(
        c.iter()
            .map(|(l, f)| json!({ "lane": numv(*l), "from": numv(*f) }))
            .collect(),
    )
}

/// A comp cut to the window `[from, from + length)` of its clip, rebased to it.
fn cut_comp(comp: &[(f64, f64)], from: f64, length: f64) -> Comp {
    let Some(k) = comp
        .iter()
        .rposition(|s| s.1 <= from)
        .or(Some(0))
        .filter(|k| *k < comp.len())
    else {
        return vec![];
    };
    let mut out = vec![(comp[k].0, 0.0)];
    out.extend(
        comp.iter()
            .skip(k + 1)
            .filter(|s| s.1 < from + length)
            .map(|s| (s.0, s.1 - from)),
    );
    out
}

/// A comp sent by an app: `Some(None)` is null (none), `Some(Some(..))` a valid comp, `None` not a comp.
fn comp_of(v: &Value, lanes: Option<&Value>, length: f64) -> Option<Option<Value>> {
    if v.is_null() {
        return Some(None);
    }
    let a = v.as_array()?;
    let nl = lanes.and_then(Value::as_array).map_or(0, Vec::len);
    if a.is_empty() || a.len() > JAM_COMP || nl == 0 {
        return None;
    }
    let mut prev: Option<f64> = None;
    let mut out: Comp = vec![];
    for s in a {
        jam_int(s.get("lane"), 0.0, nl as f64 - 1.0)?;
        let from = jam_int(s.get("from"), 0.0, length - 1.0)?;
        match prev {
            Some(p) if from <= p => return None,
            None if from != 0.0 => return None,
            _ => {}
        }
        prev = Some(from);
        out.push((fnum(s, "lane"), from));
    }
    Some(Some(comp_val(&out)))
}

/// The clip playing its lane `k`, or `None` (that pass has nothing in the window).
fn pick_lane(c: &Value, k: usize) -> Option<Value> {
    let l = lanes_of(c).get(k)?;
    let was = is_int(c.get("lane")).and_then(|i| if i >= 0.0 { lanes_of(c).get(i as usize) } else { None });
    let blob = nn(l.get("blob")).or_else(|| c.get("blob"));
    let same_blob = eqv(blob, c.get("blob"));
    let mut n;
    if was.is_none_or(|w| {
        fnum(w, "start") == fnum(c, "start") && fnum(w, "in") == fnum(c, "in") && fnum(w, "length") == fnum(c, "length")
    }) {
        n = c.clone();
        set(&mut n, "start", l.get("start").cloned().unwrap_or(Value::Null));
        set(&mut n, "in", l.get("in").cloned().unwrap_or(Value::Null));
        set(&mut n, "length", l.get("length").cloned().unwrap_or(Value::Null));
        set_f(&mut n, "lane", k as f64);
        if !same_blob {
            del(&mut n, "end");
        }
    } else {
        let end = end_of(c, blob);
        let (lo, hi) = if truthy(l.get("blob")) {
            (fnum(l, "in"), fnum(l, "in") + fnum(l, "length"))
        } else {
            (0.0, end)
        };
        let (mut start, mut length) = (fnum(c, "start"), fnum(c, "length"));
        let mut at = fnum(l, "in") + (start - fnum(l, "start"));
        if at < lo {
            (start, length, at) = (start + lo - at, length - (lo - at), lo);
        }
        length = length.min(hi - at);
        if length < 1.0 || length.is_nan() {
            return None;
        }
        n = c.clone();
        set_f(&mut n, "start", start);
        set_f(&mut n, "in", at);
        set_f(&mut n, "length", length);
        set_f(&mut n, "end", end);
        set_f(&mut n, "lane", k as f64);
    }
    del(&mut n, "comp");
    if !same_blob {
        set_opt(&mut n, "blob", blob.cloned());
        set_opt(&mut n, "ext", l.get("ext").cloned());
        set_opt(&mut n, "size", l.get("size").cloned());
        if truthy(l.get("drive")) {
            set(&mut n, "drive", Value::Bool(true));
        } else {
            del(&mut n, "drive");
        }
        if truthy(l.get("dry")) {
            set_opt(&mut n, "dry", l.get("dry").cloned());
        } else {
            del(&mut n, "dry");
        }
    }
    Some(n)
}

/// A take recorded over clip `c` (Logic's take folder): its passes become new lanes of `c`, each with the take's file.
/// `None`: no pass over `c`, or past `JAM_LANES` (a clip of its own).
fn into_folder(c: &Value, passes: &[Place], file: &Value, pieces: f64) -> Option<Value> {
    let end = fnum(c, "start") + fnum(c, "length");
    let add: Vec<Value> = passes
        .iter()
        .map(|p| {
            let mut o = place_val(*p);
            if let Some(f) = file.as_object() {
                for (k, v) in f {
                    set(&mut o, k, v.clone());
                }
            }
            o
        })
        .collect();
    let own = |l: &Value| {
        let mut o = json!({});
        for k in ["start", "in", "length"] {
            copy_key(&mut o, l, k);
        }
        for k in ["blob", "ext", "size", "by"] {
            copy_key(&mut o, c, k);
        }
        if truthy(c.get("byKey")) {
            copy_key(&mut o, c, "byKey");
        }
        if truthy(c.get("drive")) {
            set(&mut o, "drive", Value::Bool(true));
        }
        if truthy(c.get("dry")) {
            copy_key(&mut o, c, "dry");
        }
        o
    };
    let old: Vec<Value> = if c.get("lanes").is_some_and(|l| truthy(Some(l))) {
        lanes_of(c)
            .iter()
            .map(|l| if truthy(l.get("blob")) { l.clone() } else { own(l) })
            .collect()
    } else {
        vec![own(c)]
    };
    let cstart = fnum(c, "start");
    if !add
        .iter()
        .any(|p| fnum(p, "start") < end && fnum(p, "start") + fnum(p, "length") > cstart)
        || old.len() + add.len() > JAM_LANES
    {
        return None;
    }
    let longest = js_max(add.iter().map(|p| fnum(p, "length")));
    let k = old.len() + add.iter().rposition(|p| fnum(p, "length") == longest).unwrap_or(0);
    let mut n = c.clone();
    let mut lanes = old.clone();
    lanes.extend(add);
    let l = lanes.get(k).cloned().unwrap_or(Value::Null);
    set(&mut n, "lanes", Value::Array(lanes));
    if truthy(c.get("lanes")) {
        set_opt(&mut n, "lane", c.get("lane").cloned());
    } else {
        set(&mut n, "lane", json!(0));
    }
    let a = cstart.min(fnum(&l, "start"));
    let b = end.max(fnum(&l, "start") + fnum(&l, "length"));
    let lane_n = nn(n.get("lane")).and_then(Value::as_f64).unwrap_or(f64::NAN);
    let base: Comp = if truthy(n.get("comp")) {
        comp_of_val(&n)
    } else {
        vec![(lane_n, 0.0)]
    }
    .into_iter()
    .map(|(lane, from)| {
        (
            lane,
            if from == 0.0 || from.is_nan() {
                from
            } else {
                from + cstart - a
            },
        )
    })
    .collect();
    let from = fnum(&l, "start") - a;
    let to = from + fnum(&l, "length");
    let at = |x: f64| {
        base.iter()
            .rfind(|s| s.1 <= x)
            .or(base.first())
            .map_or(f64::NAN, |s| s.0)
    };
    let mut all: Comp = base.iter().filter(|s| s.1 < from).copied().collect();
    all.push((k as f64, from));
    if to < b - a {
        all.push((at(to), to));
    }
    all.extend(base.iter().filter(|s| s.1 > to).copied());
    let mut comp: Comp = vec![];
    for s in all {
        if comp.last().is_none_or(|p| p.0 != s.0) {
            comp.push(s);
        }
    }
    if comp.len() as f64 > (JAM_COMP as f64).min(pieces) {
        return Some(n);
    }
    let mut w = if a < cstart || comp.len() == 1 {
        let mut tmp = n.clone();
        put_place(
            &mut tmp,
            Place {
                start: fnum(&l, "start"),
                at: fnum(&l, "in"),
                length: fnum(&l, "length"),
            },
        );
        set_f(&mut tmp, "lane", k as f64);
        let mut w = pick_lane(&tmp, k).unwrap_or_else(|| json!({}));
        set_f(&mut w, "length", b - a);
        w
    } else {
        let mut w = n;
        set_f(&mut w, "length", b - a);
        w
    };
    if comp.len() > 1 {
        set(&mut w, "comp", comp_val(&comp));
    } else {
        del(&mut w, "comp");
    }
    Some(fit_fades(w))
}

// ---------- notes (song comments)

fn comment_chars(all: &[Value]) -> usize {
    all.iter()
        .map(|n| {
            NOTE_COST
                + chars(str_of(n.get("text")))
                + arr(n, "replies")
                    .iter()
                    .map(|x| NOTE_COST + chars(str_of(x.get("text"))))
                    .sum::<usize>()
        })
        .sum()
}

/// Where a note starts on the timeline.
pub fn comment_at(song: &Value, n: &Value) -> f64 {
    let c = n
        .get("clip")
        .and_then(|id| clips_of(song).into_iter().find(|x| eqv(x.get("id"), Some(id))));
    match c {
        Some(c) => fnum(c, "start") + fnum(n, "at"),
        None => fnum(n, "at"),
    }
}

/// After an edit: a note on a region follows it to its track (a move, or its old track deleted); one on a region whose window shifted stays where it sounds; one on a region that went stays where
/// it was, on its track; one on a track that went covers the whole song.
fn settle(old: &Value, tracks: &[Value], comments: Option<Value>) -> Option<Value> {
    let list = match comments {
        Some(Value::Array(l)) if !l.is_empty() => l,
        other => return other,
    };
    let now: Vec<&Value> = tracks.iter().flat_map(|t| clips_arr(t).iter()).collect();
    let was = clips_of(old);
    fn find<'a>(v: &[&'a Value], id: Option<&Value>) -> Option<&'a Value> {
        id.and_then(|i| v.iter().copied().find(|c| eqv(c.get("id"), Some(i))))
    }
    let out = list
        .iter()
        .map(|note| {
            let mut n = note.clone();
            let on = |t: &&Value| clips_arr(t).iter().any(|c| eqv(c.get("id"), note.get("clip")));
            if note.get("track").is_some() && note.get("clip").is_some() {
                if let Some(id) = tracks.iter().find(on).and_then(|t| t.get("id")) {
                    set(&mut n, "track", id.clone());
                }
            }
            let n = &n;
            let a = find(&was, n.get("clip"));
            let b = find(&now, n.get("clip"));
            if let (Some(a), Some(b)) = (a, b) {
                if !eqv(a.get("in"), b.get("in"))
                    || !eqv(a.get("lane"), b.get("lane"))
                    || !eqv(a.get("blob"), b.get("blob"))
                {
                    let mut x = n.clone();
                    set_f(&mut x, "at", fnum(a, "start") + fnum(n, "at") - fnum(b, "start"));
                    return x;
                }
            }
            let track_ok = n
                .get("track")
                .is_none_or(|_| tracks.iter().any(|t| eqv(t.get("id"), n.get("track"))));
            if (n.get("clip").is_none() || b.is_some()) && track_ok {
                return n.clone();
            }
            let mut x = n.clone();
            del(&mut x, "clip");
            del(&mut x, "track");
            set_f(&mut x, "at", comment_at(old, n));
            if let (Some(t), true) = (n.get("track"), n.get("track").is_some() && track_ok) {
                set(&mut x, "track", t.clone());
            }
            x
        })
        .collect();
    Some(Value::Array(out))
}

fn with_notes(old: &Value, mut s: Value) -> Value {
    if truthy(old.get("comments")) {
        let c = settle(old, tracks_of(&s), old.get("comments").cloned());
        set_opt(&mut s, "comments", c);
    }
    s
}

// ---------- tracks

fn new_track(id: Value, name: Option<&Value>, me: &Who, sound: Option<Value>) -> Value {
    let n = plain(name, 40);
    let mut t = json!({
        "id": id,
        "name": if n.is_empty() { format!("{}'s track", me.name) } else { n },
        "by": me.name,
        "gain": 1, "pan": 0, "stereo": true, "mute": false,
        "clips": []
    });
    by_key_into(&mut t, me);
    if let Some(s) = sound {
        set(&mut t, "sound", s);
    }
    t
}

fn replace_at(items: &[Value], i: Option<usize>, x: Value) -> Vec<Value> {
    items
        .iter()
        .enumerate()
        .map(|(j, y)| if Some(j) == i { x.clone() } else { y.clone() })
        .collect()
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

impl<'a> Cx<'a> {
    fn track(&self) -> Option<&'a Value> {
        self.ti.and_then(|i| tracks_of(self.song).get(i))
    }

    fn clip(&self) -> Option<&'a Value> {
        self.track().and_then(|t| self.ci.and_then(|i| clips_arr(t).get(i)))
    }

    fn counting(n: usize) -> &'static str {
        if n > 0 {
            ", counting the takes being recorded"
        } else {
            ""
        }
    }

    fn tracks_full(&self, more: usize) -> Option<Value> {
        (tracks_of(self.song).len() + self.res_tracks + more > JAM_TRACKS).then(|| {
            err(format!(
                "A song holds {JAM_TRACKS} tracks{}. Delete one first.",
                Self::counting(self.res_tracks)
            ))
        })
    }

    fn clips_full(&self, more: usize) -> Option<Value> {
        (clips_of(self.song).len() + self.res_clips + more > JAM_CLIPS).then(|| {
            err(format!(
                "A song holds {JAM_CLIPS} takes{}. Delete some first.",
                Self::counting(self.res_clips)
            ))
        })
    }

    fn notes_full(&self, more: f64) -> Option<Value> {
        (notes_in(self.song) + more > JAM_SONG_NOTES)
            .then(|| err(format!("A song holds {JAM_SONG_NOTES} notes. Delete some first.")))
    }

    fn pieces_full(&self, more: usize) -> Option<Value> {
        (segments_of(self.song) + (self.res_clips + more) as f64 > JAM_SEGMENTS as f64).then(|| {
            err(format!(
                "A song plays {JAM_SEGMENTS} pieces at most{}: join or delete some first.",
                Self::counting(self.res_clips)
            ))
        })
    }

    /// A region may go on this track: the same kind (audio or instrument), and nobody recording there.
    fn place_on(&self, dest: &Value, c: &Value) -> Option<Value> {
        let midi = is_midi(c);
        if truthy(dest.get("sound")) != midi {
            return Some(err(if midi {
                "A MIDI region goes on an instrument track."
            } else {
                "Audio goes on an audio track: this one plays an instrument."
            }));
        }
        self.busy
            .iter()
            .find(|l| {
                l.tracks
                    .as_ref()
                    .is_some_and(|ts| ts.iter().any(|x| eqv(Some(x), dest.get("id"))))
            })
            .map(|h| {
                err(format!(
                    "{} is recording on “{}”: wait for the take.",
                    h.name,
                    str_of(dest.get("name"))
                ))
            })
    }

    /// Made by me (its byKey; an item from before byKey: its name), or I'm an admin; a take folder: every take over it too.
    fn mine(&self, x: &Value) -> bool {
        self.me.admin
            || ((if let Some(k) = byk(x) {
                my_key(Some(k), self.me)
            } else {
                x.get("by").and_then(Value::as_str) == Some(self.me.name.as_str())
            }) && lanes_of(x).iter().all(|l| !truthy(l.get("by")) || self.mine(l)))
    }

    fn changed(&self, tracks: Vec<Value>, extra: Extra) -> Value {
        let src = match extra.iter().find(|(k, _)| *k == "comments") {
            Some((_, v)) => v.clone(),
            None => self.song.get("comments").cloned(),
        };
        let comments = settle(self.song, &tracks, src);
        let mut s = self.song.clone();
        for (k, v) in extra {
            set_opt(&mut s, k, v);
        }
        set(&mut s, "tracks", Value::Array(tracks));
        if let Some(c) = comments {
            set(&mut s, "comments", c);
        }
        set(&mut s, "changed", Value::from(self.now));
        json!({ "song": s })
    }

    fn with_track(&self, t: Value, extra: Extra) -> Value {
        self.changed(replace_at(tracks_of(self.song), self.ti, t), extra)
    }

    fn with_clips(&self, clips: Vec<Value>, extra: Extra) -> Value {
        let mut t = self.track().cloned().unwrap_or(Value::Null);
        set(&mut t, "clips", Value::Array(clips));
        let r = self.with_track(t, extra);
        let rc = self.res_clips as f64;
        let after = r.get("song").map_or(0.0, segments_of) + rc;
        if after > (JAM_SEGMENTS as f64).max(segments_of(self.song) + rc) {
            return err(format!(
                "A song plays {JAM_SEGMENTS} pieces at most{}: join or delete some first.",
                Self::counting(self.res_clips)
            ));
        }
        r
    }

    /// Song notes on the region `to` instead (a split's right part, a join's whole), at the same place.
    fn reanchor(&self, ok: impl Fn(&Value) -> bool, to: &Value) -> Option<(&'static str, Option<Value>)> {
        let all = self.song.get("comments").filter(|c| truthy(Some(c)))?;
        let list = all
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|n| {
                        if !ok(n) {
                            return n.clone();
                        }
                        let mut x = n.clone();
                        set_opt(&mut x, "clip", to.get("id").cloned());
                        set_f(&mut x, "at", comment_at(self.song, n) - fnum(to, "start"));
                        x
                    })
                    .collect()
            })
            .unwrap_or_default();
        Some(("comments", Some(Value::Array(list))))
    }

    /// A delete: what it frees, against the songs as they are after it.
    fn freeing(&self, mut r: Value, gone: &[Value]) -> Value {
        let files: Vec<Value> = gone.iter().flat_map(files_of).collect();
        let (freed, trash) = if truthy(r.get("removed")) {
            freed_of(&files, self.songs.iter().filter(|x| !std::ptr::eq(*x, self.song)))
        } else {
            let rs = r.get("song").cloned();
            freed_of(
                &files,
                self.songs.iter().map(|x| {
                    if std::ptr::eq(x, self.song) {
                        rs.as_ref().unwrap_or(x)
                    } else {
                        x
                    }
                }),
            )
        };
        set(&mut r, "freed", Value::Array(freed));
        set(&mut r, "trash", Value::Array(trash));
        r
    }
}

fn with_extra(mut e: Extra, more: Option<(&'static str, Option<Value>)>) -> Extra {
    e.extend(more);
    e
}

/// `{ t: 'jam', do, song?, ... }` by member `me` on the room's songs: `{song}` (new or changed), `{removed}`, either with
/// `freed`/`trash`, `{upload}`, `{lock}`, `{unlock}` or `{error}`.
pub fn jam_change(songs: &[Value], msg: &Value, me: &Who, o: &JamOpts) -> Value {
    let now = o.now;
    let caps = &o.caps;
    let d = str_of(msg.get("do"));
    if d == "unlock" {
        return json!({ "unlock": true });
    }
    if d == "new" {
        if songs.len() >= JAM_SONGS {
            return err(format!("A room holds {JAM_SONGS} songs. Delete one first."));
        }
        let name = plain(msg.get("name"), 40);
        let mut s = json!({
            "id": uuid::Uuid::new_v4().to_string(),
            "name": if name.is_empty() { "New song".to_string() } else { name },
            "bpm": numv(bpm_of(msg.get("bpm")).unwrap_or(120.0)),
            "beats": numv(jam_int(msg.get("beats"), 1.0, 12.0).unwrap_or(4.0)),
            "by": me.name,
        });
        by_key_into(&mut s, me);
        set(&mut s, "ts", Value::from(now));
        set(&mut s, "changed", Value::from(now));
        set(&mut s, "next", json!(1));
        set(&mut s, "tracks", json!([]));
        return json!({ "song": s });
    }
    let Some(song) = songs.iter().find(|s| eqv(s.get("id"), msg.get("song"))) else {
        return err("That song is gone.");
    };
    let ti = tracks_of(song).iter().position(|t| eqv(t.get("id"), msg.get("track")));
    let ci = ti
        .and_then(|i| tracks_of(song).get(i))
        .and_then(|t| clips_arr(t).iter().position(|c| eqv(c.get("id"), msg.get("clip"))));
    let busy: Vec<&Lock> = o
        .locks
        .iter()
        .filter(|l| l.id != me.id && eqv(Some(&l.song), song.get("id")))
        .collect(); // others recording in this song
    if let Some(whole) = busy.iter().find(|l| l.tracks.is_none()) {
        return err(format!("{} is recording: wait for the take.", whole.name));
    }
    let track = ti.and_then(|i| tracks_of(song).get(i));
    if let Some(t) = track {
        if HELD.contains(&d) {
            if let Some(h) = busy.iter().find(|l| {
                l.tracks
                    .as_ref()
                    .is_some_and(|ts| ts.iter().any(|x| eqv(Some(x), t.get("id"))))
            }) {
                return err(format!(
                    "{} is recording on “{}”: wait for the take.",
                    h.name,
                    str_of(t.get("name"))
                ));
            }
        }
    }
    let res_tracks = busy
        .iter()
        .map(|l| (l.takes as usize).saturating_sub(l.tracks.as_ref().map_or(0, Vec::len)))
        .sum();
    let res_clips = busy.iter().map(|l| l.takes as usize).sum();
    let cx = Cx {
        songs,
        song,
        ti,
        ci,
        me,
        now,
        busy,
        res_tracks,
        res_clips,
    };
    let clip = cx.clip();
    let sid = song.get("id").cloned().unwrap_or(Value::Null);
    let song_next = fnum(song, "next");
    let hr = |m: &str| err(m.to_string());
    let busy_first = || cx.busy.first().map_or(String::new(), |l| l.name.clone());

    match d {
        "lock" => {
            let msg_tracks = msg.get("tracks");
            if let Some(mt) = msg_tracks.and_then(Value::as_array) {
                if tracks_of(song)
                    .iter()
                    .any(|t| truthy(t.get("sound")) && mt.iter().any(|x| eqv(Some(x), t.get("id"))))
                {
                    return hr("An instrument track takes MIDI, not a recording: arm an audio track.");
                }
            }
            if msg_tracks.is_none() {
                return if cx.busy.is_empty() {
                    json!({ "lock": { "song": sid, "since": now } })
                } else {
                    err(format!("{} is recording: wait for the take.", busy_first()))
                };
            }
            let takes = jam_int(Some(nn(msg.get("takes")).unwrap_or(&json!(1))), 1.0, JAM_TRACKS as f64);
            let ids: Option<Vec<Value>> = msg_tracks
                .and_then(Value::as_array)
                .filter(|a| a.len() <= JAM_TRACKS)
                .map(|a| {
                    let mut u: Vec<Value> = vec![];
                    for x in a {
                        if !u.iter().any(|y| eqv(Some(y), Some(x))) {
                            u.push(x.clone());
                        }
                    }
                    u
                });
            let (Some(ids), Some(takes)) = (ids, takes) else {
                return hr("Bad tracks to record.");
            };
            if !ids
                .iter()
                .all(|id| tracks_of(song).iter().any(|t| eqv(t.get("id"), Some(id))))
            {
                return hr("That track is gone.");
            }
            if let Some(t) = cx.busy.iter().find(|l| {
                l.tracks
                    .as_ref()
                    .is_some_and(|ts| ts.iter().any(|x| ids.iter().any(|y| eqv(Some(x), Some(y)))))
            }) {
                return err(format!("{} is recording on that track: wait for the take.", t.name));
            }
            let takes_n = takes as usize;
            cx.tracks_full(takes_n.saturating_sub(ids.len()))
                .or_else(|| cx.clips_full(takes_n))
                .or_else(|| cx.pieces_full(takes_n))
                .unwrap_or_else(
                    || json!({ "lock": { "song": sid, "tracks": ids, "takes": numv(takes), "since": now } }),
                )
        }
        "edit" => {
            let name: Option<Value> = if msg.get("name").is_none() {
                song.get("name").cloned()
            } else {
                Some(Value::String(plain(msg.get("name"), 40)))
            };
            let bpm = if msg.get("bpm").is_none() {
                song.get("bpm").and_then(Value::as_f64)
            } else {
                bpm_of(msg.get("bpm"))
            };
            let beats = if msg.get("beats").is_none() {
                song.get("beats").and_then(Value::as_f64)
            } else {
                jam_int(msg.get("beats"), 1.0, 12.0)
            };
            if !truthy(name.as_ref()) {
                return hr("A song needs a name.");
            }
            let Some(bpm) = bpm.filter(|b| *b != 0.0 && !b.is_nan()) else {
                return hr("The tempo goes from 30 to 300 BPM.");
            };
            let Some(beats) = beats.filter(|b| *b != 0.0 && !b.is_nan()) else {
                return hr("A bar has 1 to 12 beats.");
            };
            let text: Result<Option<Value>, ()> = match msg.get("text") {
                None => Ok(song.get("text").cloned()),
                Some(Value::String(t)) if chars(t) <= SONG_TEXT => {
                    let s = blank_cc(&crlf(t)).trim_end_matches(js_ws).to_string();
                    Ok((!s.is_empty()).then_some(Value::String(s)))
                }
                Some(_) => Err(()),
            };
            let Ok(text) = text else {
                return err(format!("Song notes are text up to {SONG_TEXT} characters."));
            };
            if let Some(b) = cx.busy.first() {
                if bpm != fnum(song, "bpm") || beats != fnum(song, "beats") {
                    return err(format!(
                        "{} is recording: the tempo and meter wait for the take.",
                        b.name
                    ));
                }
            }
            let sbpm = fnum(song, "bpm");
            let at = |s: f64| HOUR.min(js_round(s * sbpm / bpm));
            let tracks: Vec<Value> = if bpm == sbpm {
                tracks_of(song).to_vec()
            } else {
                tracks_of(song)
                    .iter()
                    .map(|t| {
                        if !clips_arr(t).iter().any(is_midi) {
                            return t.clone();
                        }
                        let mut t2 = t.clone();
                        let clips = clips_arr(t)
                            .iter()
                            .map(|c| {
                                if !is_midi(c) {
                                    return c.clone();
                                }
                                let start = at(fnum(c, "start"));
                                let mut r = restale(c);
                                set_f(&mut r, "start", start);
                                set_f(
                                    &mut r,
                                    "length",
                                    (at(fnum(c, "start") + fnum(c, "length")) - start).max(1.0),
                                );
                                fit_fades(r)
                            })
                            .collect();
                        set(&mut t2, "clips", Value::Array(clips));
                        t2
                    })
                    .collect()
            };
            cx.changed(
                tracks,
                vec![
                    ("name", name),
                    ("bpm", Some(numv(bpm))),
                    ("beats", Some(numv(beats))),
                    ("text", text),
                ],
            )
        }
        "dupsong" => {
            if songs.len() >= JAM_SONGS {
                return err(format!("A room holds {JAM_SONGS} songs. Delete one first."));
            }
            let mut copy = song.clone();
            del(&mut copy, "byKey");
            set(&mut copy, "id", Value::String(uuid::Uuid::new_v4().to_string()));
            set(
                &mut copy,
                "name",
                Value::String(format!("{} copy", plain(song.get("name"), 35))),
            );
            set(&mut copy, "by", Value::String(me.name.clone()));
            by_key_into(&mut copy, me);
            set(&mut copy, "ts", Value::from(now));
            set(&mut copy, "changed", Value::from(now));
            json!({ "song": copy })
        }
        "duptrack" => duptrack::change(&cx),
        "addtrack" => {
            let sound = msg.get("sound").and_then(|s| instrument_of(Some(s)));
            if msg.get("sound").is_some() && sound.is_none() {
                return hr("Unknown sound.");
            }
            if let Some(e) = cx.tracks_full(1) {
                return e;
            }
            let mut tracks = tracks_of(song).to_vec();
            tracks.push(new_track(
                song.get("next").cloned().unwrap_or(Value::Null),
                msg.get("name"),
                me,
                sound,
            ));
            cx.changed(tracks, vec![("next", Some(numv(song_next + 1.0)))])
        }
        "track" => {
            let Some(track) = track else {
                return hr("That track is gone.");
            };
            let mut t = track.clone();
            let n = plain(msg.get("name"), 40);
            if !n.is_empty() {
                set(&mut t, "name", Value::String(n));
            }
            if let Some(g) = jam_num(msg.get("gain"), 0.0, 2.0) {
                set_f(&mut t, "gain", g);
            }
            if let Some(p) = jam_num(msg.get("pan"), -1.0, 1.0) {
                set_f(&mut t, "pan", p);
            }
            for k in ["stereo", "mute"] {
                if let Some(Value::Bool(b)) = msg.get(k) {
                    set(&mut t, k, Value::Bool(*b));
                }
            }
            if let Some(e) = msg.get("eq") {
                let Some(eq) = eq_of(Some(e)) else {
                    return hr("A track's EQ is its bands in dB, the mid's frequency and the high-pass.");
                };
                if eq_on(Some(&eq)) {
                    set(&mut t, "eq", eq);
                } else {
                    del(&mut t, "eq");
                }
            }
            if let Some(c) = jam_int(msg.get("color"), 0.0, JAM_COLORS as f64 - 1.0) {
                set_f(&mut t, "color", c);
            }
            if let Some(s) = msg.get("sound") {
                let sound = instrument_of(Some(s));
                if !truthy(track.get("sound")) {
                    return hr("That track plays audio, not an instrument.");
                }
                let Some(sound) = sound else {
                    return hr("Unknown sound.");
                };
                if Some(&sound) != track.get("sound") {
                    set(&mut t, "sound", sound);
                    set(
                        &mut t,
                        "clips",
                        Value::Array(clips_arr(track).iter().map(restale).collect()),
                    );
                }
            }
            cx.with_track(t, vec![])
        }
        "deltrack" => {
            let Some(track) = track else {
                return hr("That track is gone.");
            };
            if !clips_arr(track).iter().all(|c| cx.mine(c)) {
                return hr("Only an admin can delete a track with someone else's takes.");
            }
            let tracks = tracks_of(song)
                .iter()
                .enumerate()
                .filter(|(i, _)| Some(*i) != ti)
                .map(|(_, t)| t.clone())
                .collect();
            cx.freeing(cx.changed(tracks, vec![]), clips_arr(track))
        }
        "midi" => {
            let sound = match track {
                Some(t) => t.get("sound").filter(|s| truthy(Some(s))).cloned(),
                None => instrument_of(msg.get("sound")),
            };
            if msg.get("track").is_some() && track.is_none() {
                return hr("That track is gone.");
            }
            let Some(sound) = sound else {
                return hr(if track.is_some() {
                    "MIDI goes on an instrument track."
                } else {
                    "Unknown sound."
                });
            };
            let place = place_of(msg.get("start"), None, msg.get("length"));
            let empty = json!([]);
            let notes = notes_of(Some(nn(msg.get("notes")).unwrap_or(&empty)));
            let Some(place) = place else {
                return hr("That region has no place on the timeline.");
            };
            let Some(notes) = notes else { return hr(NOTES_BAD) };
            let full = (if track.is_none() { cx.tracks_full(1) } else { None })
                .or_else(|| cx.clips_full(1))
                .or_else(|| cx.pieces_full(1))
                .or_else(|| cx.notes_full(notes.len() as f64 / 4.0));
            if let Some(f) = full {
                return f;
            }
            let t = track.cloned().unwrap_or_else(|| {
                new_track(
                    song.get("next").cloned().unwrap_or(Value::Null),
                    msg.get("name"),
                    me,
                    Some(sound),
                )
            });
            let next = song_next + if track.is_some() { 1.0 } else { 2.0 };
            let mut clip = json!({ "id": numv(next - 1.0), "by": me.name });
            by_key_into(&mut clip, me);
            set(&mut clip, "ts", Value::from(now));
            put_place(
                &mut clip,
                Place {
                    start: place.start,
                    at: place.at,
                    length: place.length,
                },
            );
            set(&mut clip, "notes", notes_val(&notes));
            set(&mut clip, "v", json!(1));
            set(&mut clip, "stale", Value::Bool(true));
            let mut r = t;
            let mut clips = clips_arr(&r).to_vec();
            clips.push(clip);
            set(&mut r, "clips", Value::Array(clips));
            let tracks = if track.is_some() {
                replace_at(tracks_of(song), ti, r)
            } else {
                [tracks_of(song), &[r]].concat()
            };
            cx.changed(tracks, vec![("next", Some(numv(next)))])
        }
        "order" => {
            let ids = msg.get("tracks").and_then(Value::as_array);
            let st = tracks_of(song);
            let ok = ids.is_some_and(|ids| {
                ids.len() == st.len()
                    && ids
                        .iter()
                        .enumerate()
                        .all(|(i, x)| !ids.iter().take(i).any(|y| eqv(Some(x), Some(y))))
                    && st.iter().all(|t| ids.iter().any(|x| eqv(Some(x), t.get("id"))))
            });
            let Some(ids) = ids.filter(|_| ok) else {
                return hr("The tracks changed meanwhile: try again.");
            };
            cx.changed(
                ids.iter()
                    .filter_map(|id| st.iter().find(|t| eqv(t.get("id"), Some(id))).cloned())
                    .collect(),
                vec![],
            )
        }
        "clip" => {
            let (Some(track), Some(clip)) = (track, clip) else {
                return hr("That take is gone.");
            };
            let mut c = clip.clone(); // unknown fields (newer apps') stay
            if let Some(lv) = msg.get("lane") {
                let nl = lanes_of(&c).len() as f64;
                let Some(lane) = jam_int(Some(lv), 0.0, nl - 1.0) else {
                    return hr("No such pass.");
                };
                let Some(p) = pick_lane(&c, lane as usize) else {
                    return hr("That pass has nothing there.");
                };
                c = p;
            }
            let end = end_of(&c, None);
            let cget = |k: &str| c.get(k).cloned();
            let (m_start, m_in, m_len) = (
                nn(msg.get("start")).cloned().or_else(|| cget("start")),
                msg.get("in"),
                msg.get("length"),
            );
            if is_midi(&c) && (m_in.is_some() || m_len.is_some()) {
                // a MIDI region renders anew: any length; its old bounce stays in place, its notes stay where they sound unless sent
                let in_v = match m_in {
                    Some(v) if v.is_number() => numv(v.as_f64().unwrap_or(0.0).max(0.0)),
                    Some(Value::Null) | None => cget("in").unwrap_or(Value::Null),
                    Some(v) => v.clone(),
                };
                let len_v = nn(m_len).cloned().or_else(|| cget("length"));
                let Some(p) = place_of(m_start.as_ref(), Some(&in_v), len_v.as_ref()) else {
                    return hr("That region has no place on the timeline.");
                };
                let notes = rebase(&notes_vec(&c), ticks_of(fnum(song, "bpm"), p.start - fnum(&c, "start")));
                put_place(&mut c, p);
                set(&mut c, "notes", notes_val(&notes));
            } else if m_in.is_some() || m_len.is_some() {
                let in_v = nn(m_in).cloned().or_else(|| cget("in"));
                let len_v = nn(m_len).cloned().or_else(|| cget("length"));
                let Some(p) = place_of(m_start.as_ref(), in_v.as_ref(), len_v.as_ref()) else {
                    return hr("That take has no place on the timeline.");
                };
                // a retake folder may also span its takes on the timeline (intoFolder grows it past its window's file)
                let ls = lanes_of(&c);
                let span = ls.first().is_some_and(|l| truthy(l.get("blob")))
                    && p.start >= js_min(ls.iter().map(|l| fnum(l, "start")))
                    && p.start + p.length <= js_max(ls.iter().map(|l| fnum(l, "start") + fnum(l, "length")));
                if p.at + p.length > end && !span {
                    return hr("A take can't play past the end of its recording.");
                }
                let comp =
                    truthy(c.get("comp")).then(|| cut_comp(&comp_of_val(&c), p.start - fnum(&c, "start"), p.length));
                put_place(&mut c, p);
                set_f(&mut c, "end", end);
                if let Some(cp) = comp {
                    set(&mut c, "comp", comp_val(&cp));
                }
            } else if let Some(sv) = msg.get("start") {
                let delta = jam_int(Some(sv), 0.0, HOUR).map_or(f64::NAN, |s| s - fnum(&c, "start"));
                if delta.is_nan() || lanes_of(&c).iter().any(|l| fnum(l, "start") + delta < 0.0) {
                    return hr("A take can't start before the song.");
                }
                let ns = fnum(&c, "start") + delta;
                if c.get("lanes").is_some_and(|l| truthy(Some(l))) {
                    let ls: Vec<Value> = lanes_of(&c)
                        .iter()
                        .map(|l| {
                            let mut l2 = l.clone();
                            set_f(&mut l2, "start", fnum(l, "start") + delta);
                            l2
                        })
                        .collect();
                    set(&mut c, "lanes", Value::Array(ls));
                }
                set_f(&mut c, "start", ns);
            }
            if let Some(cv) = msg.get("comp") {
                let Some(comp) = comp_of(cv, c.get("lanes"), fnum(&c, "length")) else {
                    return err(format!(
                        "A comp needs passes to pick from: up to {JAM_COMP} pieces, the first at the take's start."
                    ));
                };
                match comp {
                    Some(v) => set(&mut c, "comp", v),
                    None => del(&mut c, "comp"),
                }
            }
            if let Some(g) = jam_num(msg.get("gain"), 0.0, JAM_GAIN_MAX) {
                set_f(&mut c, "gain", g);
            }
            for k in ["fadeIn", "fadeOut"] {
                let Some(v) = msg.get(k) else { continue };
                match jam_int(Some(v), 0.0, HOUR) {
                    Some(x) => set_f(&mut c, k, x),
                    None => return hr("A fade is a whole number of samples."),
                }
            }
            let fin = nn(c.get("fadeIn")).and_then(Value::as_f64).unwrap_or(0.0);
            let fout = nn(c.get("fadeOut")).and_then(Value::as_f64).unwrap_or(0.0);
            if (msg.get("fadeIn").is_some() || msg.get("fadeOut").is_some()) && fin + fout > fnum(&c, "length") {
                return hr("The fades are longer than the take.");
            }
            if let Some(nv) = msg.get("notes") {
                if !is_midi(&c) {
                    return hr("Notes go on an instrument track.");
                }
                let Some(notes) = notes_of(Some(nv)) else {
                    return hr(NOTES_BAD);
                };
                set(&mut c, "notes", notes_val(&notes));
                if let Some(f) = cx.notes_full((notes.len() as f64 - arr(clip, "notes").len() as f64) / 4.0) {
                    return f;
                }
            }
            // what the bounce must follow (a move, gain or fades don't change it)
            if is_midi(&c)
                && (msg.get("notes").is_some()
                    || !eqv(c.get("in"), clip.get("in"))
                    || !eqv(c.get("length"), clip.get("length")))
            {
                c = restale(&c);
            }
            if msg.get("to").is_some() {
                // to another track (Logic moves regions up and down): the same kind, none being recorded on
                let Some(dest) = tracks_of(song).iter().find(|t| eqv(t.get("id"), msg.get("to"))) else {
                    return hr("That track is gone.");
                };
                if !eqv(dest.get("id"), track.get("id")) {
                    if let Some(bad) = cx.place_on(dest, &c) {
                        return bad;
                    }
                    let moved = tracks_of(song)
                        .iter()
                        .map(|x| {
                            let mut x = x.clone();
                            if eqv(x.get("id"), track.get("id")) {
                                let rest: Vec<Value> = clips_arr(&x)
                                    .iter()
                                    .filter(|k| !eqv(k.get("id"), clip.get("id")))
                                    .cloned()
                                    .collect();
                                set(&mut x, "clips", Value::Array(rest));
                            } else if eqv(x.get("id"), dest.get("id")) {
                                let mut all = clips_arr(&x).to_vec();
                                all.push(fit_fades(restale(&c)));
                                set(&mut x, "clips", Value::Array(all));
                            }
                            x
                        })
                        .collect();
                    return cx.changed(moved, vec![]);
                }
            }
            let clips = clips_arr(track)
                .iter()
                .enumerate()
                .map(|(i, x)| if Some(i) == ci { fit_fades(c.clone()) } else { x.clone() })
                .collect();
            cx.with_clips(clips, vec![])
        }
        "copy" => {
            // anyone: a new region on the same file (a paste: no upload, so no room used), at msg.start, on msg.to or
            // the same track; its comments stay behind. Deleting it frees the file only once no region plays it.
            let (Some(track), Some(clip)) = (track, clip) else {
                return hr("That take is gone.");
            };
            let dest = if msg.get("to").is_some() {
                tracks_of(song).iter().find(|t| eqv(t.get("id"), msg.get("to")))
            } else {
                Some(track)
            };
            let Some(dest) = dest else {
                return hr("That track is gone.");
            };
            let Some(start) = jam_int(msg.get("start"), 0.0, HOUR) else {
                return hr("A take can't start before the song.");
            };
            if !eqv(dest.get("id"), track.get("id")) {
                if let Some(bad) = cx.place_on(dest, clip) {
                    return bad;
                }
            }
            if let Some(e) = cx.clips_full(1) {
                return e;
            }
            if let Some(e) = cx.pieces_full(1) {
                return e;
            }
            let dd = start - fnum(clip, "start");
            if lanes_of(clip).iter().any(|l| fnum(l, "start") + dd < 0.0) {
                return hr("A take can't start before the song.");
            }
            let mut copy = clip.clone();
            set(&mut copy, "id", numv(song_next));
            set_f(&mut copy, "start", start);
            if truthy(clip.get("lanes")) {
                let lanes: Vec<Value> = lanes_of(clip)
                    .iter()
                    .map(|l| {
                        let mut l = l.clone();
                        let at = fnum(&l, "start") + dd;
                        set_f(&mut l, "start", at);
                        l
                    })
                    .collect();
                set(&mut copy, "lanes", Value::Array(lanes));
            }
            let all = tracks_of(song)
                .iter()
                .map(|x| {
                    let mut x = x.clone();
                    if eqv(x.get("id"), dest.get("id")) {
                        let mut clips = clips_arr(&x).to_vec();
                        clips.push(copy.clone());
                        set(&mut x, "clips", Value::Array(clips));
                    }
                    x
                })
                .collect();
            cx.changed(all, vec![("next", Some(numv(song_next + 1.0)))])
        }
        "split" => {
            let (Some(track), Some(clip)) = (track, clip) else {
                return hr("That take is gone.");
            };
            let cs = fnum(clip, "start");
            let dd = jam_int(msg.get("at"), cs + 1.0, cs + fnum(clip, "length") - 1.0).map_or(f64::NAN, |x| x - cs);
            if dd.is_nan() {
                return hr("Split inside the take.");
            }
            if let Some(e) = cx.clips_full(1) {
                return e;
            }
            let end = end_of(clip, None);
            let mut a = clip.clone();
            set_f(&mut a, "length", dd);
            set_f(&mut a, "end", end);
            del(&mut a, "fadeOut"); // the first half keeps the fade-in, the second the fade-out
            let mut b = clip.clone();
            set(&mut b, "id", numv(song_next));
            set_f(&mut b, "start", cs + dd);
            set_f(&mut b, "in", fnum(clip, "in") + dd);
            set_f(&mut b, "length", fnum(clip, "length") - dd);
            set_f(&mut b, "end", end);
            del(&mut b, "fadeIn");
            if truthy(clip.get("comp")) {
                let cc = comp_of_val(clip);
                set(&mut a, "comp", comp_val(&cut_comp(&cc, 0.0, dd)));
                let bl = fnum(&b, "length");
                set(&mut b, "comp", comp_val(&cut_comp(&cc, dd, bl)));
            }
            if is_midi(clip) {
                // notes split at the seam; the halves share the bounce, so the right one's window holds the decay
                let k = ticks_of(fnum(song, "bpm"), dd);
                let nv = notes_vec(clip);
                set(&mut a, "notes", notes_val(&notes_where(&nv, |t| t < k)));
                set(&mut b, "notes", notes_val(&rebase(&notes_where(&nv, |t| t >= k), k)));
                set_f(
                    &mut a,
                    "v",
                    nn(clip.get("v")).and_then(Value::as_f64).unwrap_or(0.0) + 1.0,
                );
                del(&mut a, "tail");
            }
            let bstart = fnum(&b, "start");
            let cid = clip.get("id");
            let re = cx.reanchor(|n| eqv(n.get("clip"), cid) && comment_at(song, n) >= bstart, &b);
            let clips = clips_arr(track)
                .iter()
                .enumerate()
                .flat_map(|(i, x)| {
                    if Some(i) == ci {
                        vec![fit_fades(a.clone()), fit_fades(b.clone())]
                    } else {
                        vec![x.clone()]
                    }
                })
                .collect();
            cx.with_clips(clips, with_extra(vec![("next", Some(numv(song_next + 1.0)))], re))
        }
        "join" => {
            let clips = track.map_or(&[][..], clips_arr);
            let io = clips.iter().position(|x| eqv(x.get("id"), msg.get("with")));
            let (Some(ci), Some(io)) = (ci, io) else {
                return hr("That take is gone.");
            };
            if ci == io {
                return hr("That take is gone.");
            }
            let (Some(clip), Some(other)) = (clips.get(ci), clips.get(io)) else {
                return hr("That take is gone.");
            };
            let (ia, ib) = if fnum(clip, "start") < fnum(other, "start") {
                (ci, io)
            } else {
                (io, ci)
            };
            let (Some(a), Some(b)) = (clips.get(ia), clips.get(ib)) else {
                return hr("That take is gone.");
            };
            let midi = is_midi(a) && is_midi(b); // MIDI regions side by side join whatever their bounces: it renders anew
            if fnum(a, "start") + fnum(a, "length") != fnum(b, "start")
                || (!midi && (!eqv(a.get("blob"), b.get("blob")) || fnum(a, "in") + fnum(a, "length") != fnum(b, "in")))
            {
                return hr("Only takes split from one recording, side by side, can be joined.");
            }
            // one take folder: a retake recorded into one half only would lose its file
            if a.get("lanes").unwrap_or(&Value::Null) != b.get("lanes").unwrap_or(&Value::Null) {
                return hr("These parts have different takes in their folders: they can't be joined.");
            }
            if nn(a.get("gain")).and_then(Value::as_f64).unwrap_or(1.0)
                != nn(b.get("gain")).and_then(Value::as_f64).unwrap_or(1.0)
            {
                return hr("Give both parts the same gain first.");
            }
            let mut j = a.clone();
            set_f(&mut j, "length", fnum(a, "length") + fnum(b, "length"));
            if !midi {
                set_f(&mut j, "end", end_of(a, None).max(end_of(b, None)));
            }
            del(&mut j, "fadeOut");
            del(&mut j, "comp");
            if let Some(f) = b.get("fadeOut") {
                set(&mut j, "fadeOut", f.clone());
            }
            if truthy(a.get("comp")) || truthy(b.get("comp")) {
                // one comp: each part's own, or the pass it plays
                let lane_of = |x: &Value| nn(x.get("lane")).and_then(Value::as_f64).unwrap_or(f64::NAN);
                let ac = if truthy(a.get("comp")) {
                    comp_of_val(a)
                } else {
                    vec![(lane_of(a), 0.0)]
                };
                let bc = if truthy(b.get("comp")) {
                    comp_of_val(b)
                } else {
                    vec![(lane_of(b), 0.0)]
                };
                let mut all = ac;
                all.extend(bc.into_iter().map(|(l, f)| (l, f + fnum(a, "length"))));
                let merged: Comp = all
                    .iter()
                    .enumerate()
                    .filter(|(i, s)| *i == 0 || all.get(i - 1).is_none_or(|p| p.0 != s.0))
                    .map(|(_, s)| *s)
                    .collect();
                if merged.len() > JAM_COMP {
                    return err(format!("A comp has {JAM_COMP} pieces at most."));
                }
                set(&mut j, "comp", comp_val(&merged));
            }
            let bid = b.get("id");
            if midi {
                // each part's notes within its own window (hidden ones in the seam would overlap the other part), a's bounce
                let k = ticks_of(fnum(song, "bpm"), fnum(a, "length"));
                let mut all = notes_where(&notes_vec(a), |t| t < k);
                all.extend(rebase(&notes_where(&notes_vec(b), |t| t >= 0.0), -k));
                let Some(jn) = notes_of(Some(&notes_val(&all))) else {
                    return hr(NOTES_BAD);
                };
                set(&mut j, "notes", notes_val(&jn));
                let same = eqv(a.get("blob"), b.get("blob")) && fnum(a, "in") + fnum(a, "length") == fnum(b, "in"); // a split's halves: b's decay is j's
                match b.get("tail").filter(|t| same && truthy(Some(t))) {
                    Some(t) => set(&mut j, "tail", t.clone()),
                    None => del(&mut j, "tail"),
                }
                let va = nn(a.get("v")).and_then(Value::as_f64).unwrap_or(0.0);
                let vb = nn(b.get("v")).and_then(Value::as_f64).unwrap_or(0.0);
                set_f(&mut j, "v", va.max(vb) + 1.0);
                if truthy(a.get("stale")) || truthy(b.get("stale")) || !same {
                    set(&mut j, "stale", Value::Bool(true));
                }
                let jj = fit_fades(j);
                let re = cx.reanchor(|n| eqv(n.get("clip"), bid), &jj);
                let nc = clips
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| *i != ib)
                    .map(|(i, x)| if i == ia { jj.clone() } else { x.clone() })
                    .collect();
                return cx.freeing(cx.with_clips(nc, with_extra(vec![], re)), std::slice::from_ref(b)); // b's own bounce
            }
            let jj = fit_fades(j);
            let re = cx.reanchor(|n| eqv(n.get("clip"), bid), &jj);
            let nc = clips
                .iter()
                .enumerate()
                .filter(|(i, _)| *i != ib)
                .map(|(i, x)| if i == ia { jj.clone() } else { x.clone() })
                .collect();
            cx.with_clips(nc, with_extra(vec![], re))
        }
        "delclip" => {
            let (Some(track), Some(clip)) = (track, clip) else {
                return hr("That take is gone.");
            };
            if !cx.mine(clip) {
                return hr("Only whoever recorded it (or an admin) can delete a take.");
            }
            let mut t = track.clone();
            set(
                &mut t,
                "clips",
                Value::Array(
                    clips_arr(track)
                        .iter()
                        .enumerate()
                        .filter(|(i, _)| Some(*i) != ci)
                        .map(|(_, x)| x.clone())
                        .collect(),
                ),
            );
            cx.freeing(cx.with_track(t, vec![]), std::slice::from_ref(clip))
        }
        "dellane" => {
            // a take out of a take folder: by who recorded it (or an admin); its file goes once nothing plays it
            let Some(clip) = clip else {
                return hr("That take is gone.");
            };
            let lanes = lanes_of(clip);
            let k = jam_int(msg.get("lane"), 0.0, lanes.len() as f64 - 1.0);
            let l = k.and_then(|k| lanes.get(k as usize));
            let (Some(k), Some(l)) = (k.map(|k| k as usize), l) else {
                return hr("No such pass.");
            };
            if lanes.len() < 2 {
                return hr("No such pass.");
            }
            if !cx.mine(if truthy(l.get("by")) { l } else { clip }) {
                return hr("Only whoever recorded it (or an admin) can delete a take.");
            }
            // it plays: the newest other take plays instead
            let cur = is_int(clip.get("lane"));
            let mut c = if cur == Some(k as f64) {
                (0..lanes.len())
                    .rev()
                    .filter(|i| *i != k)
                    .find_map(|i| pick_lane(clip, i))
            } else {
                Some(clip.clone())
            };
            let Some(mut cl) = c.take() else {
                return hr("Pick another take first.");
            };
            let shift = |i: f64| if i > k as f64 { i - 1.0 } else { i };
            let new_lanes: Vec<Value> = lanes_of(&cl)
                .iter()
                .enumerate()
                .filter(|(i, _)| *i != k)
                .map(|(_, x)| x.clone())
                .collect();
            let lane = shift(fnum(&cl, "lane"));
            set(&mut cl, "lanes", Value::Array(new_lanes.clone()));
            set_f(&mut cl, "lane", lane);
            if truthy(cl.get("comp")) {
                let cc = comp_of_val(&cl);
                if cc.iter().any(|s| s.0 == k as f64) {
                    del(&mut cl, "comp");
                } else {
                    set(
                        &mut cl,
                        "comp",
                        comp_val(&cc.iter().map(|s| (shift(s.0), s.1)).collect::<Vec<_>>()),
                    );
                }
            }
            // one take plays (no comp, or one take left): a folder grown to span a retake back to that take's range
            if let Some(play) =
                is_int(cl.get("lane")).and_then(|i| if i >= 0.0 { new_lanes.get(i as usize) } else { None })
            {
                let s = fnum(&cl, "start").max(fnum(play, "start"));
                let e = (fnum(&cl, "start") + fnum(&cl, "length")).min(fnum(play, "start") + fnum(play, "length"));
                if (!truthy(cl.get("comp")) || new_lanes.len() == 1) && truthy(play.get("blob")) && e > s {
                    let ni = fnum(&cl, "in") + s - fnum(&cl, "start");
                    set_f(&mut cl, "start", s);
                    set_f(&mut cl, "in", ni);
                    set_f(&mut cl, "length", e - s);
                }
            }
            if new_lanes.len() == 1 {
                // one take left: a plain clip again (its file's end kept for trims), that take's maker's
                let only = new_lanes.first().cloned().unwrap_or(Value::Null);
                let end = end_of(&cl, None);
                del(&mut cl, "lanes");
                del(&mut cl, "lane");
                del(&mut cl, "comp");
                if end > fnum(&cl, "in") + fnum(&cl, "length") {
                    set_f(&mut cl, "end", end);
                }
                if truthy(only.get("by")) {
                    copy_key(&mut cl, &only, "by");
                    del(&mut cl, "byKey");
                    if truthy(only.get("byKey")) {
                        copy_key(&mut cl, &only, "byKey");
                    }
                }
            }
            let Some(track) = track else {
                return hr("That take is gone.");
            };
            let mut t = track.clone();
            let fitted = fit_fades(cl);
            set(
                &mut t,
                "clips",
                Value::Array(
                    clips_arr(track)
                        .iter()
                        .enumerate()
                        .map(|(i, x)| if Some(i) == ci { fitted.clone() } else { x.clone() })
                        .collect(),
                ),
            );
            let gone: Vec<Value> = if truthy(l.get("blob")) { vec![l.clone()] } else { vec![] };
            cx.freeing(cx.with_track(t, vec![]), &gone)
        }
        "marker" => {
            // anyone: add one (no marker id: at, name), move or rename one (at and/or name), or delete one (del)
            let marks = arr(song, "markers");
            let mi = msg
                .get("marker")
                .and_then(|id| marks.iter().position(|x| eqv(x.get("id"), Some(id))));
            if (msg.get("marker").is_some() && mi.is_none())
                || (msg.get("del") == Some(&Value::Bool(true)) && mi.is_none())
            {
                return hr("That marker is gone.");
            }
            let m = mi.and_then(|i| marks.get(i));
            let rest: Vec<Value> = marks
                .iter()
                .enumerate()
                .filter(|(i, _)| Some(*i) != mi)
                .map(|(_, x)| x.clone())
                .collect();
            if msg.get("del") == Some(&Value::Bool(true)) {
                return cx.changed(tracks_of(song).to_vec(), vec![("markers", Some(Value::Array(rest)))]);
            }
            if m.is_none() && marks.len() >= JAM_MARKERS {
                return err(format!("A song holds {JAM_MARKERS} markers. Delete one first."));
            }
            let at = match m {
                Some(m) if msg.get("at").is_none() => Some(fnum(m, "at")),
                _ => jam_int(msg.get("at"), 0.0, (fnum(song, "bpm") * 60.0).floor()), // an hour of the song
            };
            let Some(at) = at else {
                return hr("A marker sits on a whole beat of the song.");
            };
            let nm = plain(msg.get("name"), 24);
            let name = if !nm.is_empty() {
                Value::String(nm)
            } else if let Some(m) = m {
                m.get("name").cloned().unwrap_or(Value::Null)
            } else {
                Value::String("Marker".into())
            };
            let id = m.map_or_else(|| numv(song_next), |m| m.get("id").cloned().unwrap_or(Value::Null));
            let mut markers = rest;
            markers.push(json!({ "id": id, "at": numv(at), "name": name }));
            markers.sort_by(|x, y| {
                let da = fnum(x, "at") - fnum(y, "at");
                let d = if da != 0.0 && !da.is_nan() {
                    da
                } else {
                    fnum(x, "id") - fnum(y, "id")
                };
                d.partial_cmp(&0.0).unwrap_or(std::cmp::Ordering::Equal)
            });
            let mut extra: Extra = vec![("markers", Some(Value::Array(markers)))];
            if m.is_none() {
                extra.push(("next", Some(numv(song_next + 1.0))));
            }
            cx.changed(tracks_of(song).to_vec(), extra)
        }
        "comment" => comment_change(&cx, msg, song_next),
        "delsong" => {
            if let Some(b) = cx.busy.first() {
                return err(format!("{} is recording: wait for the take.", b.name));
            }
            if !cx.mine(song) {
                return hr("Only whoever made the song (or an admin) can delete it.");
            }
            let all: Vec<Value> = clips_of(song).into_iter().cloned().collect();
            cx.freeing(json!({ "removed": sid }), &all)
        }
        "upload" => upload_change(&cx, songs, msg, me, caps),
        _ => hr("Unknown jam change."),
    }
}

fn comment_change(cx: &Cx, msg: &Value, song_next: f64) -> Value {
    let song = cx.song;
    let me = cx.me;
    let now = cx.now;
    let all = arr(song, "comments");
    let ni = msg
        .get("comment")
        .and_then(|id| all.iter().position(|x| eqv(x.get("id"), Some(id))));
    if msg.get("comment").is_some() && ni.is_none() {
        return err("That note is gone.");
    }
    let n = ni.and_then(|i| all.get(i));
    let text = |v: Option<&Value>| {
        v.and_then(Value::as_str)
            .filter(|s| chars(s) <= JAM_COMMENT_TEXT)
            .map(note_clean)
            .filter(|s| !s.is_empty())
    };
    let bad = || err(format!("A note is text up to {JAM_COMMENT_TEXT} characters."));
    let put = |x: Value, more: i64| {
        if more > 0 && comment_chars(all) as i64 + more > JAM_COMMENT_CHARS as i64 {
            return err("This song's notes are full: delete some first.");
        }
        let list: Vec<Value> = match ni {
            Some(i) => replace_at(all, Some(i), x),
            None => [all, std::slice::from_ref(&x)].concat(),
        };
        let mut extra: Extra = vec![("comments", Some(Value::Array(list)))];
        if n.is_none() {
            extra.push(("next", Some(numv(song_next + 1.0))));
        }
        cx.changed(tracks_of(song).to_vec(), extra)
    };
    let (track, clip) = (cx.track(), cx.clip());
    let cost = |t: &str| (NOTE_COST + chars(t)) as i64;
    let Some(n) = n else {
        if all.len() >= JAM_COMMENTS {
            return err(format!(
                "A song holds {JAM_COMMENTS} notes. Delete or resolve some first."
            ));
        }
        let t = text(msg.get("text"));
        let at = jam_int(msg.get("at"), 0.0, HOUR);
        let len = jam_int(Some(nn(msg.get("len")).unwrap_or(&json!(0))), 0.0, HOUR);
        let color = msg.get("color").map(|c| jam_int(Some(c), 0.0, JAM_COLORS as f64 - 1.0));
        let Some(t) = t else { return bad() };
        if color == Some(None) {
            return err("Unknown color.");
        }
        let (Some(at), Some(len)) = (at, len) else {
            return err("That note has no place on the timeline.");
        };
        if msg.get("track").is_some() && track.is_none() {
            return err("That track is gone.");
        }
        if msg.get("clip").is_some() && clip.is_none() {
            return err("That take is gone.");
        }
        let o = clip.map_or(0.0, |c| fnum(c, "start")); // on a region: from its start, so a move takes it along
        let mut x = json!({ "id": numv(song_next), "by": me.name });
        by_key_into(&mut x, me);
        set(&mut x, "ts", Value::from(now));
        set_f(&mut x, "at", at - o);
        if len != 0.0 {
            set_f(&mut x, "len", len);
        }
        if let Some(t) = track {
            set_opt(&mut x, "track", t.get("id").cloned());
        }
        if let Some(c) = clip {
            set_opt(&mut x, "clip", c.get("id").cloned());
        }
        set(&mut x, "text", Value::String(t.clone()));
        if let Some(Some(c)) = color {
            set_f(&mut x, "color", c);
        }
        return if clip.is_some() && at - o < 0.0 {
            err("That note has no place on the timeline.")
        } else {
            put(x, cost(&t))
        };
    };
    if let Some(rv) = msg.get("reply") {
        let Some(t) = text(Some(rv)) else { return bad() };
        if arr(n, "replies").len() >= JAM_REPLIES {
            return err(format!("A note holds {JAM_REPLIES} replies."));
        }
        let mut reply = json!({ "by": me.name });
        by_key_into(&mut reply, me);
        set(&mut reply, "ts", Value::from(now));
        set(&mut reply, "text", Value::String(t.clone()));
        let mut x = n.clone();
        let mut rs = arr(n, "replies").to_vec();
        rs.push(reply);
        set(&mut x, "replies", Value::Array(rs));
        return put(x, cost(&t));
    }
    if let Some(Value::Bool(done)) = msg.get("done") {
        let mut x = n.clone();
        del(&mut x, "done");
        if *done {
            set(&mut x, "done", json!({ "by": me.name, "ts": now }));
        }
        return put(x, 0);
    }
    if !cx.mine(n) {
        return err("Only whoever wrote it (or an admin) can change a note.");
    }
    if msg.get("del") == Some(&Value::Bool(true)) {
        let rest = all
            .iter()
            .enumerate()
            .filter(|(i, _)| Some(*i) != ni)
            .map(|(_, x)| x.clone())
            .collect();
        return cx.changed(tracks_of(song).to_vec(), vec![("comments", Some(Value::Array(rest)))]);
    }
    if msg.get("text").is_none() && msg.get("color").is_none() {
        return err("Unknown note change.");
    }
    let t: Option<String> = if msg.get("text").is_none() {
        n.get("text").and_then(Value::as_str).map(str::to_string)
    } else {
        text(msg.get("text"))
    };
    let color: Option<f64> = match msg.get("color") {
        None => n.get("color").and_then(Value::as_f64),
        Some(Value::Null) => None,
        Some(c) => jam_int(Some(c), 0.0, JAM_COLORS as f64 - 1.0),
    };
    let Some(t) = t.filter(|s| !s.is_empty()) else {
        return bad();
    };
    if matches!(msg.get("color"), Some(c) if !c.is_null()) && color.is_none() {
        return err("Unknown color.");
    }
    let mut x = n.clone();
    del(&mut x, "color");
    set(&mut x, "text", Value::String(t.clone()));
    if let Some(c) = color {
        set_f(&mut x, "color", c);
    }
    set(&mut x, "edited", Value::Bool(true));
    put(x, chars(&t) as i64 - chars(str_of(n.get("text"))) as i64)
}

fn upload_change(cx: &Cx, songs: &[Value], msg: &Value, me: &Who, caps: &JamCaps) -> Value {
    let song = cx.song;
    let track = cx.track();
    let clip = cx.clip();
    // a take (into msg.track, or a new track) or an imported file (a new track named msg.name)
    let size = is_int(msg.get("size"));
    let size_bad = size.is_none_or(|s| s < 1.0 || s > if caps.drive { JAM_DRIVE_MAX } else { JAM_FILE_MAX });
    let size_error = || {
        err(if caps.drive {
            "A file can be up to 1 GB.".to_string()
        } else {
            format!("A file can be up to {}.", mb(JAM_FILE_MAX))
        })
    };
    let sid = song.get("id").cloned().unwrap_or(Value::Null);
    let name = plain(msg.get("name"), 40);
    let drive_flag = |o: &mut Value| {
        if caps.drive {
            set(o, "drive", Value::Bool(true));
        }
    };
    let ext = str_of(msg.get("ext"));
    if let Some(bv) = msg.get("bounce") {
        // a MIDI region's audio as pf-host rendered it: replaces its bounce (jamAdd)
        let r = track.and_then(|t| clips_arr(t).iter().find(|x| eqv(x.get("id"), Some(bv))));
        let Some(r) = r.filter(|r| is_midi(r)) else {
            return err("That region is gone.");
        };
        if !["flac", "wav"].contains(&ext) {
            return err("A bounce is FLAC or WAV.");
        }
        if size_bad {
            return size_error();
        }
        let pre = jam_int(msg.get("pre"), 0.0, JAM_PRE_MAX);
        let tail = jam_int(Some(nn(msg.get("tail")).unwrap_or(&json!(0))), 0.0, JAM_TAIL_MAX);
        let end = jam_int(msg.get("end"), 1.0, HOUR + JAM_PRE_MAX + JAM_TAIL_MAX);
        let v = jam_int(msg.get("v"), 0.0, 2_147_483_648.0);
        let (Some(pre), Some(tail), Some(end), Some(v)) = (pre, tail, end, v) else {
            return err("That bounce has no place on the timeline.");
        };
        // shortcut: the old bounce still counts against the caps, and the bytes count under the region maker's name
        if let Some(full) = jam_room(songs, size.unwrap_or(0.0), me, caps) {
            return err(full);
        }
        let mut u = json!({
            "song": sid, "track": track.and_then(|t| t.get("id")).cloned().unwrap_or(Value::Null), "bounce": r.get("id").cloned().unwrap_or(Value::Null),
            "name": name, "ext": ext, "size": numv(size.unwrap_or(0.0)), "pre": numv(pre), "tail": numv(tail), "end": numv(end), "v": numv(v)
        });
        drive_flag(&mut u);
        return json!({ "upload": u });
    }
    if let Some(cv) = msg.get("clip") {
        // or a move: a take in room storage to the linked Drive, same bytes (jamMove); anyone may
        let _ = cv;
        if !caps.drive {
            return err("Link a Google Drive first (Room settings) to move takes there.");
        }
        let want = nn(msg.get("blob")).or_else(|| clip.and_then(|c| c.get("blob")));
        let f = clip.and_then(|c| files_of(c).into_iter().find(|x| eqv(x.get("blob"), want)));
        let Some(f) = f else { return err("That take is gone.") };
        if truthy(f.get("drive")) {
            return err("That take is on the Drive already.");
        }
        let Some(fsize) = is_int(f.get("size")).filter(|s| *s >= 1.0) else {
            return err("That take's size is unknown.");
        };
        if let Some(full) = room_check(songs.iter(), fsize, f.get("by").and_then(Value::as_str), caps) {
            return err(full);
        }
        let mut u = json!({ "song": sid, "name": name, "size": numv(fsize), "drive": true, "move": true });
        set_opt(&mut u, "track", track.and_then(|t| t.get("id")).cloned());
        set_opt(&mut u, "clip", clip.and_then(|c| c.get("id")).cloned());
        set_opt(&mut u, "blob", f.get("blob").cloned());
        set_opt(
            &mut u,
            "ext",
            nn(f.get("ext")).or_else(|| clip.and_then(|c| c.get("ext"))).cloned(),
        );
        return json!({ "upload": u });
    }
    if msg.get("track").is_some() && track.is_none() {
        return err("That track is gone.");
    }
    if track.is_some_and(|t| truthy(t.get("sound"))) {
        return err("Audio goes on an audio track: this one plays an instrument.");
    }
    if track.is_none() {
        if let Some(e) = cx.tracks_full(1) {
            return e;
        }
    }
    // into: a take recorded over that clip of the track goes into it as new lanes (intoFolder), not a clip of its own
    let into = msg
        .get("into")
        .and_then(|iv| track.and_then(|t| clips_arr(t).iter().find(|x| eqv(x.get("id"), Some(iv)))));
    if msg.get("into").is_some() && into.is_none() {
        return err("That take is gone.");
    }
    if let Some(i) = into {
        let have = i.get("lanes").and_then(Value::as_array).map_or(1, Vec::len);
        let adding = msg.get("lanes").and_then(Value::as_array).map_or(1, Vec::len);
        if have + adding > JAM_LANES {
            return err(format!("A take folder holds {JAM_LANES} takes. Delete some first."));
        }
    }
    if into.is_none() {
        if let Some(e) = cx.clips_full(1) {
            return e;
        }
    }
    if let Some(e) = cx.pieces_full(1) {
        return e;
    }
    if !JAM_EXTS.contains(&ext) {
        return err("WAV, AIFF, FLAC, Ogg or MP3 only.");
    }
    if size_bad {
        return size_error();
    }
    let place = place_msg(msg);
    let lanes: Option<Vec<Option<Place>>> = msg.get("lanes").map(|l| match l.as_array() {
        Some(a) if a.len() <= JAM_LANES => a.iter().map(place_msg).collect(),
        _ => vec![None],
    });
    let Some(place) = place.filter(|_| lanes.as_ref().is_none_or(|l| l.iter().all(Option::is_some))) else {
        return err("That take has no place on the timeline.");
    };
    // dry: the take's dry copy stays on this computer (the clip's dry), the key main gave the take
    let dry: Option<Option<String>> = msg.get("dry").map(|d| {
        d.get("key")
            .and_then(Value::as_str)
            .filter(|k| {
                (1..=64).contains(&k.len()) && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            })
            .map(str::to_string)
    });
    // a key on someone else's file: refused (their app would forget its dry copy with this clip)
    let theirs = dry.as_ref().and_then(Option::as_ref).is_some_and(|k| {
        jam_files(songs).iter().any(|f| {
            f.get("dry").and_then(|d| d.get("key")).and_then(Value::as_str) == Some(k.as_str())
                && !(if let Some(bk) = byk(f) {
                    my_key(Some(bk), me)
                } else {
                    f.get("by").and_then(Value::as_str) == Some(me.name.as_str())
                })
        })
    });
    if matches!(dry, Some(None)) || theirs {
        return err("That take's dry copy has a bad name.");
    }
    if let Some(full) = jam_room(songs, size.unwrap_or(0.0), me, caps) {
        return err(full);
    }
    let mut u = json!({ "song": sid, "name": name, "ext": ext, "size": numv(size.unwrap_or(0.0)) });
    set_opt(&mut u, "track", track.and_then(|t| t.get("id")).cloned());
    for (k, x) in [("start", place.start), ("in", place.at), ("length", place.length)] {
        set_f(&mut u, k, x);
    }
    if let Some(ls) = lanes.filter(|l| !l.is_empty()) {
        let nl = ls.len() as f64;
        let lane = jam_int(msg.get("lane"), 0.0, nl - 1.0).unwrap_or(nl - 1.0); // the pass that plays: the last full one
        set(
            &mut u,
            "lanes",
            Value::Array(ls.into_iter().flatten().map(place_val).collect()),
        );
        set_f(&mut u, "lane", lane);
    }
    if let Some(i) = into {
        set_opt(&mut u, "into", i.get("id").cloned());
    }
    if let Some(Some(k)) = dry {
        set(&mut u, "dry", json!({ "key": k }));
    }
    drive_flag(&mut u);
    json!({ "upload": u })
}

// ---------- jamAdd, jamMove

/// The bytes of an upload (from `jam_change`) arrived and were stored as `blob`: `{ song }` with the new clip, or `{ error }`.
pub fn jam_add(songs: &[Value], up: &Value, blob: &Value, me: &Who, now: u64, caps: &JamCaps) -> Value {
    let Some(song) = songs.iter().find(|s| eqv(s.get("id"), up.get("song"))) else {
        return err("That song is gone.");
    };
    let mut c2 = caps.clone();
    c2.drive = truthy(up.get("drive"));
    if let Some(full) = jam_room(
        songs,
        nn(up.get("size")).and_then(Value::as_f64).unwrap_or(f64::NAN),
        me,
        &c2,
    ) {
        return err(full);
    }
    let ti = tracks_of(song).iter().position(|t| eqv(t.get("id"), up.get("track")));
    let track = ti.and_then(|i| tracks_of(song).get(i));
    let mut next = fnum(song, "next");
    let swapped = |s: Value| -> Vec<Value> {
        songs
            .iter()
            .map(|x| if std::ptr::eq(x, song) { s.clone() } else { x.clone() })
            .collect()
    };
    if let Some(bv) = up.get("bounce") {
        // a MIDI region's new bounce: up to date only if its notes didn't change meanwhile (v)
        let ri = track.and_then(|t| clips_arr(t).iter().position(|c| eqv(c.get("id"), Some(bv))));
        let r = ri
            .and_then(|i| track.and_then(|t| clips_arr(t).get(i)))
            .filter(|r| is_midi(r));
        let (Some(r), Some(ri)) = (r, ri) else {
            return err("That region is gone.");
        };
        let mut n = r.clone();
        del(&mut n, "drive");
        del(&mut n, "stale");
        set(&mut n, "blob", blob.clone());
        set_opt(&mut n, "ext", up.get("ext").cloned());
        set_opt(&mut n, "size", up.get("size").cloned());
        set_opt(&mut n, "in", up.get("pre").cloned());
        set_opt(&mut n, "tail", up.get("tail").cloned());
        set_opt(&mut n, "end", up.get("end").cloned());
        if truthy(up.get("drive")) {
            set(&mut n, "drive", Value::Bool(true));
        }
        if !eqv(r.get("v"), up.get("v")) {
            set(&mut n, "stale", Value::Bool(true));
        }
        let Some(t) = track else {
            return err("That region is gone.");
        };
        let mut t2 = t.clone();
        set(&mut t2, "clips", Value::Array(replace_at(clips_arr(t), Some(ri), n)));
        let mut s = song.clone();
        set(&mut s, "changed", Value::from(now));
        set(&mut s, "tracks", Value::Array(replace_at(tracks_of(song), ti, t2)));
        let s = with_notes(song, s);
        let after = swapped(s.clone());
        let (freed, trash) = freed_of(&files_of(r), after.iter());
        return json!({ "song": s, "freed": freed, "trash": trash }); // the old bounce, unless a split part still plays it
    }
    let (start, at, length, ext, size) = (
        up.get("start"),
        up.get("in"),
        up.get("length"),
        up.get("ext"),
        up.get("size"),
    );
    let up_lanes: Option<Vec<Place>> = up
        .get("lanes")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(place_msg).collect());
    let folder_i = up
        .get("into")
        .and_then(|iv| track.and_then(|t| clips_arr(t).iter().position(|c| eqv(c.get("id"), Some(iv)))));
    let folder = folder_i.and_then(|i| track.and_then(|t| clips_arr(t).get(i)));
    let retake = folder.and_then(|f| {
        let pieces = JAM_SEGMENTS as f64 - segments_of(song)
            + f.get("comp")
                .and_then(Value::as_array)
                .map_or(1.0, |c| if c.is_empty() { 1.0 } else { c.len() as f64 }); // what the folder may play
        let passes = up_lanes.clone().unwrap_or_else(|| {
            vec![Place {
                start: nn(start).and_then(Value::as_f64).unwrap_or(f64::NAN),
                at: nn(at).and_then(Value::as_f64).unwrap_or(f64::NAN),
                length: nn(length).and_then(Value::as_f64).unwrap_or(f64::NAN),
            }]
        });
        let mut file = json!({ "blob": blob });
        set_opt(&mut file, "ext", ext.cloned());
        set_opt(&mut file, "size", size.cloned());
        set(&mut file, "by", Value::String(me.name.clone()));
        by_key_into(&mut file, me);
        if truthy(up.get("drive")) {
            set(&mut file, "drive", Value::Bool(true));
        }
        if truthy(up.get("dry")) {
            copy_key(&mut file, up, "dry");
        }
        into_folder(f, &passes, &file, pieces)
    });
    // a clip of its own instead (the folder went, is full, or the take missed it): the take cap, as its ticket was never counted against it
    if retake.is_none() && up.get("into").is_some() && clips_of(song).len() >= JAM_CLIPS {
        return err(format!("A song holds {JAM_CLIPS} takes. Delete some first."));
    }
    if let (Some(rt), Some(t)) = (retake, track) {
        let mut t2 = t.clone();
        set(&mut t2, "clips", Value::Array(replace_at(clips_arr(t), folder_i, rt)));
        let mut s = song.clone();
        set(&mut s, "changed", Value::from(now));
        set(&mut s, "tracks", Value::Array(replace_at(tracks_of(song), ti, t2)));
        return json!({ "take": true, "song": with_notes(song, s) });
    }
    if track.is_none() && tracks_of(song).len() >= JAM_TRACKS {
        return err(format!("A song holds {JAM_TRACKS} tracks. Delete one first."));
    }
    let tr = match track {
        Some(t) => t.clone(),
        None => {
            let t = new_track(numv(next), up.get("name"), me, None);
            next += 1.0;
            t
        }
    };
    let mut clip = json!({ "id": numv(next), "blob": blob, "by": me.name });
    next += 1.0;
    by_key_into(&mut clip, me);
    set_opt(&mut clip, "ext", ext.cloned());
    set_opt(&mut clip, "size", size.cloned());
    set(&mut clip, "ts", Value::from(now));
    set_opt(&mut clip, "start", start.cloned());
    set_opt(&mut clip, "in", at.cloned());
    set_opt(&mut clip, "length", length.cloned());
    if let Some(ls) = up.get("lanes").filter(|l| truthy(Some(l))) {
        set(&mut clip, "lanes", ls.clone());
        set_opt(&mut clip, "lane", up.get("lane").cloned());
        if let Some(l) = is_int(up.get("lane"))
            .filter(|i| *i >= 0.0)
            .and_then(|i| ls.as_array().and_then(|a| a.get(i as usize)))
        {
            if let Some(m) = l.as_object() {
                for (k, v) in m {
                    set(&mut clip, k, v.clone());
                }
            }
        }
    }
    if truthy(up.get("drive")) {
        set(&mut clip, "drive", Value::Bool(true));
    }
    if truthy(up.get("dry")) {
        copy_key(&mut clip, up, "dry");
    }
    let mut t = tr;
    let mut clips = clips_arr(&t).to_vec();
    clips.push(clip);
    set(&mut t, "clips", Value::Array(clips));
    let tracks = if ti.is_some() {
        replace_at(tracks_of(song), ti, t)
    } else {
        [tracks_of(song), &[t]].concat()
    };
    let mut s = song.clone();
    set_f(&mut s, "next", next);
    set(&mut s, "changed", Value::from(now));
    set(&mut s, "tracks", Value::Array(tracks));
    json!({ "take": true, "song": s }) // room.rs jam_done says so in the song's chat
}

/// A move's bytes are on the Drive as `file`: `{ song }` with every clip and lane that plays the stored blob swapped to the
/// file (`drive: true`) and `freed`/`trash`, or `{ error }`. The song's `changed` time stays.
pub fn jam_move(songs: &[Value], up: &Value, file: &Value, locks: &[Lock]) -> Value {
    let up_id = up.get("id").and_then(Value::as_u64);
    let held = locks.iter().find(|l| {
        Some(u64::from(l.id)) != up_id
            && eqv(Some(&l.song), up.get("song"))
            && l.tracks
                .as_ref()
                .is_none_or(|ts| ts.iter().any(|x| eqv(Some(x), up.get("track"))))
    });
    if let Some(h) = held {
        return err(format!("{} is recording: wait for the take.", h.name));
    }
    let song = songs.iter().find(|s| eqv(s.get("id"), up.get("song")));
    let track = song.and_then(|s| tracks_of(s).iter().find(|t| eqv(t.get("id"), up.get("track"))));
    let clip = track.and_then(|t| clips_arr(t).iter().find(|c| eqv(c.get("id"), up.get("clip"))));
    let f = clip.and_then(|c| files_of(c).into_iter().find(|x| eqv(x.get("blob"), up.get("blob"))));
    let (Some(song), Some(f)) = (song, f.filter(|f| !truthy(f.get("drive")))) else {
        return err("That take is gone, or was moved already.");
    };
    let swap = |x: &Value| -> Value {
        if eqv(x.get("blob"), up.get("blob")) {
            let mut y = x.clone();
            set(&mut y, "blob", file.clone());
            set(&mut y, "drive", Value::Bool(true));
            y
        } else {
            x.clone()
        }
    };
    let tracks: Vec<Value> = tracks_of(song)
        .iter()
        .map(|t| {
            let mut t2 = t.clone();
            let clips = clips_arr(t)
                .iter()
                .map(|c| {
                    let mut c2 = swap(c);
                    if truthy(c.get("lanes")) {
                        set(&mut c2, "lanes", Value::Array(lanes_of(c).iter().map(&swap).collect()));
                    }
                    c2
                })
                .collect();
            set(&mut t2, "clips", Value::Array(clips));
            t2
        })
        .collect();
    let mut n = song.clone();
    set(&mut n, "tracks", Value::Array(tracks));
    let (freed, trash) = freed_of(&[f], songs.iter().map(|x| if std::ptr::eq(x, song) { &n } else { x }));
    json!({ "song": n, "freed": freed, "trash": trash })
}

// ---------- upload content checks

fn has_at(b: &[u8], at: usize, t: &str) -> bool {
    t.bytes()
        .enumerate()
        .all(|(i, c)| b.get(at.saturating_add(i)) == Some(&c))
}

/// An upload's first bytes match its extension (pf-host picks its decoder by extension). Lenient where real files vary.
/// `partial`: `b` is only the upload's start; `wide`: a file already in a room (the MP3 frame may come within its first MB).
pub fn audio_ok(ext: &str, b: &[u8], partial: bool, wide: bool) -> bool {
    if b.len() < 12 {
        return false;
    }
    match ext {
        "flac" => has_at(b, 0, "fLaC") || has_at(b, 0, "ID3"),
        "wav" => ["RIFF", "RF64", "BW64"].iter().any(|t| has_at(b, 0, t)) && has_at(b, 8, "WAVE"),
        "aif" | "aiff" => has_at(b, 0, "FORM") && (has_at(b, 8, "AIFF") || has_at(b, 8, "AIFC")),
        "ogg" => has_at(b, 0, "OggS"),
        "mp3" => mp3_ok(b, partial, wide),
        _ => false,
    }
}

/// A plausible MPEG audio frame header in the first 4 KB after any ID3v2 tag (skipped by its size).
fn mp3_ok(b: &[u8], partial: bool, wide: bool) -> bool {
    let g = |i: usize| usize::from(b.get(i).copied().unwrap_or(0));
    let mut at = 0usize;
    if has_at(b, 0, "ID3") {
        if g(3) < 2 || g(3) > 4 || [6, 7, 8, 9].iter().any(|&i| g(i) > 0x7f) {
            return false; // a tag's header: version 2.2-2.4, syncsafe size
        }
        at = 10 + if g(5) & 0x10 != 0 { 10 } else { 0 } + ((g(6) << 21) | (g(7) << 14) | (g(8) << 7) | g(9));
        if partial && at + 4 > b.len() {
            return true;
        }
    }
    let end = (at + if wide { JAM_CHUNK } else { 4096 }).min(b.len().saturating_sub(4));
    while at <= end {
        let (x, y) = (g(at + 1), g(at + 2));
        if g(at) == 0xff
            && (x & 0xe0) == 0xe0
            && (x & 0x18) != 0x08
            && (x & 0x06) != 0
            && (y >> 4) != 15
            && (y & 0x0c) != 0x0c
        {
            return true;
        }
        at += 1;
    }
    false
}

// ---------- riffs

/// What the app sends: `{ length, peaks }`, kept to 0.1 s and 0.01, peaks clamped to 0-1; `None` when the length isn't over 0
/// or the peaks aren't a list (a length over 60 s is cut to 60).
pub fn riff_of(r: &Value) -> Option<(f64, Vec<f64>)> {
    let length = jam_num(r.get("length"), 0.0, RIFF_SECONDS).filter(|l| *l > 0.0)?;
    let peaks = r.get("peaks")?.as_array()?;
    Some((
        js_round(length * 10.0) / 10.0,
        peaks
            .iter()
            .take(RIFF_PEAKS)
            .map(|p| js_round(jam_num(Some(p), 0.0, 1.0).unwrap_or(0.0) * 100.0) / 100.0)
            .collect(),
    ))
}

fn riff_val(r: (f64, Vec<f64>)) -> (Value, Value) {
    (numv(r.0), notes_val(&r.1))
}

/// The chat text of a riff: `🎸 Riff (m:ss)`.
pub fn riff_text(length: f64) -> String {
    let t = js_round(length);
    format!("🎸 Riff ({}:{:0>2})", (t / 60.0).floor() as i64, (t % 60.0) as i64)
}

/// The riffs among chat messages, as `jam_used` counts them (by the sender's name); a forward shares its blob: counted once,
/// under the oldest message.
pub fn riffs_in(msgs: &[Value]) -> Vec<Value> {
    let mut by: Vec<(Option<String>, Value)> = vec![];
    for m in msgs {
        let Some(r) = m.get("riff").filter(|r| truthy(Some(r))) else {
            continue;
        };
        let key = r.get("blob").map(Value::to_string);
        let ts = fnum(m, "ts");
        let pos = by.iter().position(|(k, _)| *k == key);
        if pos.is_some_and(|p| by.get(p).is_some_and(|(_, e)| fnum(e, "ts") <= ts)) {
            continue;
        }
        let mut e = json!({});
        copy_key(&mut e, r, "blob");
        copy_key(&mut e, r, "size");
        set_opt(&mut e, "by", m.get("name").cloned());
        set(&mut e, "ts", numv(ts));
        match pos {
            Some(p) => {
                if let Some(s) = by.get_mut(p) {
                    s.1 = e;
                }
            }
            None => by.push((key, e)),
        }
    }
    by.into_iter()
        .map(|(_, mut e)| {
            del(&mut e, "ts");
            e
        })
        .collect()
}

fn in_channels(channels: &[String], msg: &Value, k: &str) -> bool {
    msg.get(k)
        .and_then(Value::as_str)
        .is_some_and(|c| channels.iter().any(|x| x == c))
}

/// `{ t: 'jam', do: 'riff', channel, size, length, peaks }` by member me: `{ upload }` or `{ error }`. Always the room's own
/// storage (never its Drive), never held up by the record lock.
pub fn riff_change(songs: &[Value], msg: &Value, me: &Who, channels: &[String], caps: &JamCaps) -> Value {
    if !in_channels(channels, msg, "channel") {
        return err("That channel is gone.");
    }
    let Some(riff) = riff_of(msg) else {
        return err(format!("A riff is up to {RIFF_SECONDS} seconds."));
    };
    let Some(size) = is_int(msg.get("size")).filter(|s| *s >= 1.0 && *s <= RIFF_FILE_MAX) else {
        return err(format!("A riff can be up to {}.", mb(RIFF_FILE_MAX)));
    };
    let mut c2 = caps.clone();
    c2.drive = false;
    if let Some(full) = jam_room(songs, size, me, &c2) {
        return err(full);
    }
    let (length, peaks) = riff_val(riff);
    json!({ "upload": { "riff": true, "channel": msg.get("channel"), "ext": "mp3", "size": numv(size), "length": length, "peaks": peaks } })
}

/// A riff's bytes arrived and were stored as `blob`: `{ entry }` (its chat message; the server gives it an id) or `{ error }`.
pub fn riff_add(
    songs: &[Value],
    up: &Value,
    blob: &Value,
    me: &Who,
    channels: &[String],
    now: u64,
    caps: &JamCaps,
) -> Value {
    if !in_channels(channels, up, "channel") {
        return err("That channel is gone.");
    }
    let mut c2 = caps.clone();
    c2.drive = false;
    if let Some(full) = jam_room(songs, fnum(up, "size"), me, &c2) {
        return err(full);
    }
    let mut riff = json!({ "blob": blob });
    for k in ["ext", "size", "length", "peaks"] {
        copy_key(&mut riff, up, k);
    }
    let mut e = json!({ "channel": up.get("channel"), "from": me.id, "name": me.name });
    by_key_into(&mut e, me);
    set(&mut e, "text", Value::String(riff_text(fnum(up, "length"))));
    set(&mut e, "ts", Value::from(now));
    set(&mut e, "riff", riff);
    json!({ "entry": e })
}

// ---------- chat files

fn file_text_ok(s: &str) -> bool {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    let re =
        RE.get_or_init(|| Regex::new(r"^📎 [^\n\r\u{2028}\u{2029}]+ \([^)]*\)\n\[file:[A-Za-z0-9_-]{8,64}\]$").ok());
    re.as_ref().is_some_and(|r| r.is_match(s).unwrap_or(false))
}

/// `side(n)`: a picture's width or height from the message, 1..=800.
fn side(v: Option<&Value>) -> f64 {
    let n = match v {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(f64::NAN),
        Some(Value::String(s)) => s
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|_| s.bytes().all(|b| b.is_ascii_digit() || b"+-.eE ".contains(&b)))
            .unwrap_or(f64::NAN),
        Some(Value::Bool(true)) => 1.0,
        Some(Value::Null | Value::Bool(false)) => 0.0,
        _ => f64::NAN,
    };
    let r = js_round(n);
    let r = if r == 0.0 || r.is_nan() { 1.0 } else { r };
    r.max(1.0).min(800.0)
}

fn b64_tail(s: &str, ok: impl Fn(&str) -> bool) -> bool {
    ok(s.trim_end_matches('='))
        && s.trim_end_matches('=')
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/')
}

/// A chat picture's preview (`image`, `w`, `h`) when it is a small JPEG or GIF data URL, else nothing.
fn preview(m: &Value) -> Vec<(&'static str, Value)> {
    let Some(img) = m.get("image").and_then(Value::as_str).filter(|s| s.len() <= PIC_MAX) else {
        return vec![];
    };
    let jpeg = img
        .strip_prefix("data:image/jpeg;base64,")
        .is_some_and(|t| b64_tail(t, |b| !b.is_empty()));
    let gif = img
        .strip_prefix("data:image/gif;base64,R0lGOD")
        .is_some_and(|t| b64_tail(t, |_| true));
    if !(jpeg || gif) {
        return vec![];
    }
    vec![
        ("image", Value::String(img.to_string())),
        ("w", numv(side(m.get("w")))),
        ("h", numv(side(m.get("h")))),
    ]
}

/// `{ t: 'jam', do: 'file', req, channel, size, text, image?, w?, h? }` by member me: `{ upload }` or `{ error }`.
pub fn file_change(songs: &[Value], msg: &Value, me: &Who, channels: &[String], caps: &JamCaps) -> Value {
    if !in_channels(channels, msg, "channel") {
        return err("That channel is gone.");
    }
    let Some(size) = is_int(msg.get("size")).filter(|s| *s >= 1.0 && *s <= CHAT_FILE_MAX) else {
        return err(format!("Files up to {} are kept in the room.", mb(CHAT_FILE_MAX)));
    };
    let text = msg
        .get("text")
        .and_then(Value::as_str)
        .filter(|t| t.encode_utf16().count() <= TEXT_MAX && file_text_ok(t));
    let Some(text) = text else {
        return err("That isn't a file.");
    };
    let mut c2 = caps.clone();
    c2.drive = false;
    c2.member_max = f64::INFINITY;
    if let Some(full) = jam_room(songs, size, me, &c2) {
        return err(full);
    }
    let mut u = json!({ "file": true, "channel": msg.get("channel"), "size": numv(size), "text": text });
    for (k, v) in preview(msg) {
        set(&mut u, k, v);
    }
    json!({ "upload": u })
}

/// A chat file's bytes arrived and were stored as `blob`: `{ entry }` (its message) or `{ error }`.
pub fn file_add(
    songs: &[Value],
    up: &Value,
    blob: &Value,
    me: &Who,
    channels: &[String],
    now: u64,
    caps: &JamCaps,
) -> Value {
    if !in_channels(channels, up, "channel") {
        return err("That channel is gone.");
    }
    let mut c2 = caps.clone();
    c2.drive = false;
    c2.member_max = f64::INFINITY;
    if let Some(full) = jam_room(songs, fnum(up, "size"), me, &c2) {
        return err(full);
    }
    let mut e = json!({ "channel": up.get("channel"), "from": me.id, "name": me.name });
    by_key_into(&mut e, me);
    set_opt(&mut e, "text", up.get("text").cloned());
    set(&mut e, "ts", Value::from(now));
    for (k, v) in preview(up) {
        set(&mut e, k, v);
    }
    set(&mut e, "file", json!({ "blob": blob, "size": up.get("size") }));
    json!({ "entry": e })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn who(id: u32, name: &str) -> Who {
        Who {
            id,
            name: name.into(),
            ..Who::default()
        }
    }

    fn admin() -> Who {
        Who {
            id: 3,
            name: "ann".into(),
            admin: true,
            ..Who::default()
        }
    }

    /// The tests' `apply`: take the changed song (or drop a removed one) into the list.
    fn apply(songs: &mut Vec<Value>, c: &Value) {
        assert!(c.get("error").is_none(), "{c}");
        if let Some(id) = c.get("removed") {
            songs.retain(|s| s.get("id") != Some(id));
        } else {
            let s = c["song"].clone();
            songs.retain(|x| x.get("id") != s.get("id"));
            songs.push(s);
        }
    }

    fn opts(now: u64) -> JamOpts {
        JamOpts::at(now)
    }

    fn change(songs: &[Value], msg: Value, me: &Who) -> Value {
        jam_change(songs, &msg, me, &opts(1000))
    }

    fn error_of(v: &Value) -> String {
        v["error"].as_str().unwrap_or("").to_string()
    }

    #[test]
    fn the_timeline_doc_who_may_delete_and_limits() {
        let (alice, bob) = (who(1, "alice"), who(2, "bob"));
        let mut songs: Vec<Value> = vec![];
        let c = change(
            &songs,
            json!({"do":"new","name":" Riff\u{0} ","bpm":97.4,"beats":3}),
            &alice,
        );
        apply(&mut songs, &c);
        let s = songs[0].clone();
        assert_eq!(
            (
                s["name"].as_str(),
                s["bpm"].clone(),
                s["beats"].clone(),
                s["by"].as_str()
            ),
            (Some("Riff"), json!(97), json!(3), Some("alice"))
        );
        assert_eq!(s["tracks"], json!([]));
        let sid = s["id"].clone();
        assert!(error_of(&change(&songs, json!({"do":"edit","song":sid,"beats":13}), &bob)).contains("1 to 12"));
        assert!(error_of(&change(&songs, json!({"do":"edit","song":sid,"bpm":400}), &bob)).contains("30 to 300"));
        let c = change(&songs, json!({"do":"edit","song":sid,"bpm":120,"beats":4}), &bob);
        apply(&mut songs, &c);
        let c = change(&songs, json!({"do":"addtrack","song":sid}), &bob);
        apply(&mut songs, &c);
        let t = songs[0]["tracks"][0].clone();
        assert_eq!(
            (
                t["name"].clone(),
                t["by"].clone(),
                t["gain"].clone(),
                t["pan"].clone(),
                t["stereo"].clone(),
                t["mute"].clone(),
                t["clips"].clone()
            ),
            (
                json!("bob's track"),
                json!("bob"),
                json!(1),
                json!(0),
                json!(true),
                json!(false),
                json!([])
            )
        );
        let tid = t["id"].clone();
        let c = change(
            &songs,
            json!({"do":"track","song":sid,"track":tid,"gain":9,"pan":-0.25,"stereo":false,"mute":"yes","name":"Bass"}),
            &alice,
        );
        apply(&mut songs, &c);
        let t = songs[0]["tracks"][0].clone();
        assert_eq!(
            (
                t["name"].clone(),
                t["gain"].clone(),
                t["pan"].clone(),
                t["stereo"].clone(),
                t["mute"].clone()
            ),
            (json!("Bass"), json!(2), json!(-0.25), json!(false), json!(false))
        );
        let c = change(
            &songs,
            json!({"do":"track","song":sid,"track":tid,"eq":{"low":20,"mid":-3.3,"freq":3000,"hp":80,"x":1}}),
            &bob,
        );
        apply(&mut songs, &c);
        assert_eq!(
            songs[0]["tracks"][0]["eq"],
            json!({"low":12,"mid":-3.5,"freq":3000,"high":0,"hp":80})
        );
        assert!(
            error_of(&change(
                &songs,
                json!({"do":"track","song":sid,"track":tid,"eq":"loud"}),
                &bob
            ))
            .contains("EQ")
        );
        let c = change(
            &songs,
            json!({"do":"track","song":sid,"track":tid,"eq":{"freq":300}}),
            &bob,
        );
        apply(&mut songs, &c);
        assert!(songs[0]["tracks"][0].get("eq").is_none(), "flat: none");

        // uploads
        let take = json!({"do":"upload","song":sid,"track":tid,"ext":"flac","size":1000,"start":48000,"in":128,"length":96000});
        let with = |k: &str, v: Value| {
            let mut x = take.clone();
            x[k] = v;
            x
        };
        assert!(error_of(&change(&songs, with("ext", json!("exe")), &alice)).contains("FLAC"));
        assert!(error_of(&change(&songs, with("size", json!(JAM_FILE_MAX + 1.0)), &alice)).contains("50 MB"));
        assert!(error_of(&change(&songs, with("start", json!(-1)), &alice)).contains("no place"));
        assert!(
            error_of(&change(
                &songs,
                with("lanes", json!([{"start":0,"in":0,"length":0}])),
                &alice
            ))
            .contains("no place")
        );
        assert!(error_of(&change(&songs, with("track", json!(99)), &alice)).contains("gone"));
        let mut small = opts(1000);
        small.caps.room_max = 500.0;
        assert!(error_of(&jam_change(&songs, &take, &alice, &small)).contains("room is full"));
        // a loop take: three passes in one file, the last one plays
        let lanes: Vec<Value> = (0..3)
            .map(|k| json!({"start":96000,"in":128 + k * 96000,"length":96000}))
            .collect();
        let up = change(&songs, with("lanes", json!(lanes)), &alice)["upload"].clone();
        assert_eq!(
            (
                up["track"].clone(),
                up["ext"].clone(),
                up["start"].clone(),
                up["in"].clone(),
                up["lanes"].as_array().map(Vec::len)
            ),
            (tid.clone(), json!("flac"), json!(48000), json!(128), Some(3))
        );
        let c = jam_add(&songs, &up, &json!("blob-1"), &alice, 1000, &JamCaps::default());
        apply(&mut songs, &c);
        let mut c1 = songs[0]["tracks"][0]["clips"][0].clone();
        assert_eq!(
            (
                c1["blob"].clone(),
                c1["by"].clone(),
                c1["lane"].clone(),
                c1["start"].clone(),
                c1["in"].clone(),
                c1["length"].clone()
            ),
            (
                json!("blob-1"),
                json!("alice"),
                json!(2),
                json!(96000),
                json!(128 + 2 * 96000),
                json!(96000)
            )
        );
        let cid = c1["id"].clone();
        let c = change(
            &songs,
            json!({"do":"clip","song":sid,"track":tid,"clip":cid,"lane":0}),
            &bob,
        );
        apply(&mut songs, &c);
        c1 = songs[0]["tracks"][0]["clips"][0].clone();
        assert_eq!((c1["lane"].clone(), c1["in"].clone()), (json!(0), json!(128)));
        assert!(
            error_of(&change(
                &songs,
                json!({"do":"clip","song":sid,"track":tid,"clip":cid,"lane":3}),
                &bob
            ))
            .contains("pass")
        );
        let c = change(
            &songs,
            json!({"do":"clip","song":sid,"track":tid,"clip":cid,"start":100_000}),
            &bob,
        );
        apply(&mut songs, &c);
        c1 = songs[0]["tracks"][0]["clips"][0].clone();
        assert_eq!(c1["start"], json!(100_000));
        assert_eq!(
            c1["lanes"]
                .as_array()
                .map(|l| l.iter().map(|x| x["start"].clone()).collect::<Vec<_>>()),
            Some(vec![json!(100_000); 3])
        );
        assert!(
            error_of(&change(
                &songs,
                json!({"do":"clip","song":sid,"track":tid,"clip":cid,"start":-5}),
                &bob
            ))
            .contains("before the song")
        );
        // an imported file: a new track named after it
        let imp = change(
            &songs,
            json!({"do":"upload","song":sid,"name":"Drums","ext":"mp3","size":10,"start":0,"in":0,"length":4800}),
            &bob,
        )["upload"]
            .clone();
        let c = jam_add(&songs, &imp, &json!("blob-2"), &bob, 1000, &JamCaps::default());
        apply(&mut songs, &c);
        let names: Vec<(String, Vec<String>)> = tracks_of(&songs[0])
            .iter()
            .map(|x| {
                (
                    str_of(x.get("name")).to_string(),
                    clips_arr(x).iter().map(|y| str_of(y.get("blob")).to_string()).collect(),
                )
            })
            .collect();
        assert_eq!(
            names,
            vec![
                ("Bass".to_string(), vec!["blob-1".to_string()]),
                ("Drums".to_string(), vec!["blob-2".to_string()])
            ]
        );
        let ids: HashSet<String> = tracks_of(&songs[0])
            .iter()
            .flat_map(|x| std::iter::once(x["id"].to_string()).chain(clips_arr(x).iter().map(|y| y["id"].to_string())))
            .collect();
        assert_eq!(ids.len(), 4, "ids are never reused");
        assert_eq!(jam_list(&songs)[0]["trackCount"], json!(2));
        // the track order: exactly a permutation of the song's track ids
        let (ta, tb) = (songs[0]["tracks"][0]["id"].clone(), songs[0]["tracks"][1]["id"].clone());
        for bad in [
            json!([ta]),
            json!([ta, ta]),
            json!([ta, tb, 99]),
            json!([tb, ta.to_string()]),
            json!("x"),
            Value::Null,
            json!([{}, {}]),
        ] {
            assert!(
                error_of(&change(&songs, json!({"do":"order","song":sid,"tracks":bad}), &bob))
                    .contains("changed meanwhile"),
                "{bad}"
            );
        }
        let c = change(&songs, json!({"do":"order","song":sid,"tracks":[tb, ta]}), &bob);
        apply(&mut songs, &c);
        assert_eq!(songs[0]["tracks"][0]["name"], json!("Drums"));
        // who may delete: the maker or an admin
        let c = change(&songs, json!({"do":"delclip","song":sid,"track":ta,"clip":cid}), &bob);
        assert!(error_of(&c).contains("Only whoever recorded it"));
        let c = change(
            &songs,
            json!({"do":"delclip","song":sid,"track":ta,"clip":cid}),
            &admin(),
        );
        assert_eq!(c["freed"], json!(["blob-1"]));
        assert!(
            error_of(&change(&songs, json!({"do":"delsong","song":sid}), &bob)).contains("Only whoever made the song")
        );
        let c = change(&songs, json!({"do":"delsong","song":sid}), &alice);
        assert_eq!(c["removed"], sid);
        assert_eq!(c["freed"].as_array().map(Vec::len), Some(2));
    }

    #[test]
    fn locks_hold_other_recorders_out() {
        let (alice, bob) = (who(1, "alice"), who(2, "bob"));
        let mut songs: Vec<Value> = vec![];
        let c = change(&songs, json!({"do":"new","name":"S"}), &alice);
        apply(&mut songs, &c);
        let sid = songs[0]["id"].clone();
        for _ in 0..2 {
            let c = change(&songs, json!({"do":"addtrack","song":sid}), &alice);
            apply(&mut songs, &c);
        }
        let (ta, tb) = (songs[0]["tracks"][0]["id"].clone(), songs[0]["tracks"][1]["id"].clone());
        let l = change(&songs, json!({"do":"lock","song":sid,"tracks":[ta],"takes":2}), &alice);
        let lock = l["lock"].clone();
        assert_eq!(
            (lock["tracks"].clone(), lock["takes"].clone(), lock["since"].clone()),
            (json!([ta]), json!(2), json!(1000))
        );
        assert!(error_of(&change(&songs, json!({"do":"lock","song":sid,"tracks":[999]}), &alice)).contains("gone"));
        assert!(error_of(&change(&songs, json!({"do":"lock","song":sid,"tracks":"x"}), &alice)).contains("Bad tracks"));
        assert!(
            error_of(&change(
                &songs,
                json!({"do":"lock","song":sid,"tracks":[ta],"takes":0}),
                &alice
            ))
            .contains("Bad tracks")
        );
        let held = JamOpts {
            locks: vec![Lock {
                id: 1,
                name: "alice".into(),
                song: sid.clone(),
                tracks: Some(vec![ta.clone()]),
                takes: 2,
            }],
            ..opts(1000)
        };
        let held_c = |m: Value, me: &Who| jam_change(&songs, &m, me, &held);
        assert!(
            error_of(&held_c(json!({"do":"lock","song":sid,"tracks":[ta]}), &bob)).contains("recording on that track")
        );
        assert!(
            held_c(json!({"do":"lock","song":sid,"tracks":[tb]}), &bob)
                .get("lock")
                .is_some()
        );
        assert!(error_of(&held_c(json!({"do":"deltrack","song":sid,"track":ta}), &bob)).contains("recording on “"));
        assert!(
            held_c(json!({"do":"track","song":sid,"track":ta,"gain":1.5}), &bob)
                .get("song")
                .is_some(),
            "mix stays open"
        );
        assert!(
            held_c(json!({"do":"deltrack","song":sid,"track":tb}), &bob)
                .get("song")
                .is_some(),
            "other tracks stay open"
        );
        assert!(
            error_of(&held_c(json!({"do":"edit","song":sid,"bpm":100}), &bob)).contains("the tempo and meter wait")
        );
        assert!(
            held_c(json!({"do":"edit","song":sid,"name":"Renamed"}), &bob)
                .get("song")
                .is_some()
        );
        assert!(
            error_of(&held_c(json!({"do":"delsong","song":sid}), &alice)).is_empty()
                || held_c(json!({"do":"delsong","song":sid}), &alice)
                    .get("removed")
                    .is_some(),
            "the holder's own lock never blocks"
        );
        assert!(error_of(&held_c(json!({"do":"delsong","song":sid}), &bob)).contains("is recording"));
        // an older app's lock (no tracks): the whole song
        let whole = JamOpts {
            locks: vec![Lock {
                id: 1,
                name: "alice".into(),
                song: sid.clone(),
                tracks: None,
                takes: 0,
            }],
            ..opts(1000)
        };
        assert!(
            error_of(&jam_change(
                &songs,
                &json!({"do":"track","song":sid,"track":ta,"gain":1}),
                &bob,
                &whole
            ))
            .contains("is recording")
        );
        // others' takes are kept free: 16 tracks cap counts the 2 takes being recorded
        let mut full = songs[0].clone();
        for _ in 0..13 {
            let c = change(&[full.clone()], json!({"do":"addtrack","song":sid}), &alice);
            full = c["song"].clone();
        }
        assert_eq!(tracks_of(&full).len(), 15);
        let one = JamOpts {
            locks: vec![Lock {
                id: 1,
                name: "alice".into(),
                song: sid.clone(),
                tracks: Some(vec![json!(1)]),
                takes: 3,
            }],
            ..opts(1000)
        };
        assert!(
            error_of(&jam_change(
                &[full.clone()],
                &json!({"do":"addtrack","song":sid}),
                &bob,
                &one
            ))
            .contains("counting the takes being recorded")
        );
    }

    #[test]
    fn locks_and_rec_of_expire() {
        let m = JamMember {
            id: 1,
            name: "a".into(),
            jam_lock: Some(JamLock {
                song: json!("s"),
                tracks: Some(vec![json!(1)]),
                takes: None,
                since: 1000,
            }),
        };
        assert_eq!(jam_locks_of(std::slice::from_ref(&m), 1000 + JAM_LOCK_MS - 1).len(), 1);
        assert!(jam_locks_of(std::slice::from_ref(&m), 1000 + JAM_LOCK_MS).is_empty());
        assert_eq!(rec_of(&m, 2000), json!({"rec":"s","recTracks":[1]}));
        assert_eq!(rec_of(&m, 1000 + JAM_LOCK_MS), json!({}));
        assert_eq!(jam_locks_of(&[m], 0).first().map(|l| l.takes), Some(0));
    }

    #[test]
    fn split_join_and_the_song_caps() {
        let alice = who(1, "alice");
        let mut songs: Vec<Value> = vec![];
        let c = change(&songs, json!({"do":"new","name":"S"}), &alice);
        apply(&mut songs, &c);
        let sid = songs[0]["id"].clone();
        let imp = change(
            &songs,
            json!({"do":"upload","song":sid,"name":"T","ext":"wav","size":10,"start":0,"in":0,"length":96000}),
            &alice,
        )["upload"]
            .clone();
        let c = jam_add(&songs, &imp, &json!("b1"), &alice, 1000, &JamCaps::default());
        apply(&mut songs, &c);
        let t = songs[0]["tracks"][0].clone();
        let (tid, cid) = (t["id"].clone(), t["clips"][0]["id"].clone());
        assert!(
            error_of(&change(
                &songs,
                json!({"do":"split","song":sid,"track":tid,"clip":cid,"at":0}),
                &alice
            ))
            .contains("Split inside")
        );
        let c = change(
            &songs,
            json!({"do":"split","song":sid,"track":tid,"clip":cid,"at":48000}),
            &alice,
        );
        apply(&mut songs, &c);
        let clips = songs[0]["tracks"][0]["clips"].as_array().cloned().unwrap_or_default();
        assert_eq!(
            (
                clips.len(),
                clips[0]["length"].clone(),
                clips[1]["start"].clone(),
                clips[1]["in"].clone(),
                clips[0]["end"].clone()
            ),
            (2, json!(48000), json!(48000), json!(48000), json!(96000))
        );
        assert_ne!(clips[0]["id"], clips[1]["id"]);
        let c = change(
            &songs,
            json!({"do":"join","song":sid,"track":tid,"clip":clips[1]["id"],"with":clips[0]["id"]}),
            &alice,
        );
        apply(&mut songs, &c);
        let j = songs[0]["tracks"][0]["clips"][0].clone();
        assert_eq!(
            (
                songs[0]["tracks"][0]["clips"].as_array().map(Vec::len),
                j["length"].clone()
            ),
            (Some(1), json!(96000))
        );
        // a trim past the end of the recording is refused; fades longer than the take too
        assert!(
            error_of(&change(
                &songs,
                json!({"do":"clip","song":sid,"track":tid,"clip":cid,"length":96001}),
                &alice
            ))
            .contains("past the end")
        );
        assert!(
            error_of(&change(
                &songs,
                json!({"do":"clip","song":sid,"track":tid,"clip":cid,"fadeIn":60000,"fadeOut":60000}),
                &alice
            ))
            .contains("fades")
        );
        let c = change(
            &songs,
            json!({"do":"clip","song":sid,"track":tid,"clip":cid,"gain":9,"fadeIn":10.0}),
            &alice,
        );
        assert_eq!(c["song"]["tracks"][0]["clips"][0]["gain"], json!(4));
        assert_eq!(c["song"]["tracks"][0]["clips"][0]["fadeIn"], json!(10));
        // marker and comment
        let c = change(
            &songs,
            json!({"do":"marker","song":sid,"at":8,"name":" Chorus "}),
            &alice,
        );
        apply(&mut songs, &c);
        assert_eq!(songs[0]["markers"], json!([{"id":4,"at":8,"name":"Chorus"}]));
        let c = change(
            &songs,
            json!({"do":"comment","song":sid,"at":1000,"text":"nice\r\nbit","track":tid}),
            &alice,
        );
        apply(&mut songs, &c);
        assert_eq!(songs[0]["comments"][0]["text"], json!("nice\nbit"));
        let nid = songs[0]["comments"][0]["id"].clone();
        let c = change(
            &songs,
            json!({"do":"comment","song":sid,"comment":nid,"del":true}),
            &who(2, "bob"),
        );
        assert!(error_of(&c).contains("Only whoever wrote it"));
        let c = change(
            &songs,
            json!({"do":"comment","song":sid,"comment":nid,"reply":"yes"}),
            &who(2, "bob"),
        );
        apply(&mut songs, &c);
        assert_eq!(songs[0]["comments"][0]["replies"][0]["text"], json!("yes"));
        // the song's dup shares blobs: deleting one leaves the file
        let c = change(&songs, json!({"do":"dupsong","song":sid}), &alice);
        apply(&mut songs, &c);
        assert_eq!(songs.len(), 2);
        let c = change(&songs, json!({"do":"delsong","song":sid}), &alice);
        assert_eq!(c["freed"], json!([]));
    }

    #[test]
    fn midi_regions_and_notes() {
        let alice = who(1, "alice");
        let mut songs: Vec<Value> = vec![];
        let c = change(&songs, json!({"do":"new"}), &alice);
        apply(&mut songs, &c);
        let sid = songs[0]["id"].clone();
        assert!(
            error_of(&change(
                &songs,
                json!({"do":"midi","song":sid,"start":0,"length":96000,"sound":{"kind":"gong"}}),
                &alice
            ))
            .contains("Unknown sound")
        );
        assert!(
            error_of(&change(
                &songs,
                json!({"do":"midi","song":sid,"start":0,"length":96000,"sound":{"kind":"keys"},"notes":[0,1,2]}),
                &alice
            ))
            .contains("up to 4096 notes")
        );
        let c = change(
            &songs,
            json!({"do":"midi","song":sid,"start":0,"length":96000,"sound":{"kind":"keys"},"name":"K","notes":[480,240,64,100, 0,240,60,90]}),
            &alice,
        );
        apply(&mut songs, &c);
        let r = songs[0]["tracks"][0]["clips"][0].clone();
        assert_eq!(
            (r["notes"].clone(), r["v"].clone(), r["stale"].clone()),
            (json!([0, 240, 60, 90, 480, 240, 64, 100]), json!(1), json!(true)),
            "sorted"
        );
        let (tid, rid) = (songs[0]["tracks"][0]["id"].clone(), r["id"].clone());
        // audio can't go on an instrument track
        assert!(
            error_of(&change(
                &songs,
                json!({"do":"upload","song":sid,"track":tid,"ext":"wav","size":1,"start":0,"in":0,"length":10}),
                &alice
            ))
            .contains("plays an instrument")
        );
        // a tempo change rescales the region and stales its bounce
        let c = change(&songs, json!({"do":"edit","song":sid,"bpm":60}), &alice);
        apply(&mut songs, &c);
        assert_eq!(songs[0]["tracks"][0]["clips"][0]["length"], json!(192_000));
        // a split cuts the notes at the seam
        let c = change(
            &songs,
            json!({"do":"split","song":sid,"track":tid,"clip":rid,"at":48000}),
            &alice,
        );
        let cl = c["song"]["tracks"][0]["clips"].clone();
        assert_eq!(cl[0]["notes"], json!([0, 240, 60, 90]));
        assert_eq!(cl[1]["notes"], json!([0, 240, 64, 100]), "rebased from tick 240");
        // a bounce lands and is stale only when its v moved on
        let up = change(&songs, json!({"do":"upload","song":sid,"track":tid,"bounce":rid,"ext":"flac","size":100,"pre":0,"tail":0,"end":50,"v":1}), &alice)["upload"].clone();
        assert_eq!(up["bounce"], rid);
    }

    #[test]
    fn a_region_moves_to_another_track_and_a_copy_shares_its_file() {
        let alice = who(1, "alice");
        let song = |extra: Value| {
            json!({
                "id": "s1", "name": "T", "bpm": 120, "beats": 4, "by": "alice", "next": 10, "tracks": [
                    { "id": 1, "name": "Gtr", "by": "alice", "clips": [
                        { "id": 2, "blob": "b1", "ext": "wav", "size": 100, "by": "alice", "start": 0, "in": 0, "length": 96000 }] },
                    { "id": 4, "name": "Bass", "by": "alice", "clips": [] },
                    { "id": 5, "name": "Keys", "by": "alice", "sound": {"kind": "synth"}, "clips": [] }
                ], "x": extra
            })
        };
        let songs = vec![song(Value::Null)];
        // a move: the region (same id) leaves its track for the other, at its new start
        let c = change(
            &songs,
            json!({"do":"clip","song":"s1","track":1,"clip":2,"start":48000,"to":4}),
            &alice,
        );
        let t = &c["song"]["tracks"];
        assert_eq!(
            (
                t[0]["clips"].as_array().unwrap().len(),
                t[1]["clips"][0]["id"].clone(),
                t[1]["clips"][0]["start"].clone()
            ),
            (0, json!(2), json!(48000))
        );
        // the kind stays: audio doesn't go on an instrument, a track that isn't there is said
        assert!(
            error_of(&change(
                &songs,
                json!({"do":"clip","song":"s1","track":1,"clip":2,"to":5}),
                &alice
            ))
            .contains("plays an instrument")
        );
        assert_eq!(
            error_of(&change(
                &songs,
                json!({"do":"clip","song":"s1","track":1,"clip":2,"to":9}),
                &alice
            )),
            "That track is gone."
        );
        // a copy: a new id, the same blob, the next id taken, the original where it was
        let c = change(
            &songs,
            json!({"do":"copy","song":"s1","track":1,"clip":2,"start":200_000,"to":4}),
            &alice,
        );
        assert_eq!(
            (
                c["song"]["next"].clone(),
                c["song"]["tracks"][0]["clips"].as_array().unwrap().len()
            ),
            (json!(11), 1)
        );
        let n = &c["song"]["tracks"][1]["clips"][0];
        assert_eq!(
            (n["id"].clone(), n["blob"].clone(), n["start"].clone()),
            (json!(10), json!("b1"), json!(200_000))
        );
        // not before the song, and not onto an instrument
        assert!(
            error_of(&change(
                &songs,
                json!({"do":"copy","song":"s1","track":1,"clip":2,"start":-5}),
                &alice
            ))
            .contains("before the song")
        );
        assert!(
            error_of(&change(
                &songs,
                json!({"do":"copy","song":"s1","track":1,"clip":2,"start":0,"to":5}),
                &alice
            ))
            .contains("plays an instrument")
        );
        // deleting the copy keeps the file the original plays; deleting both frees it
        let mut songs = songs;
        apply(&mut songs, &c);
        let d = change(&songs, json!({"do":"delclip","song":"s1","track":4,"clip":10}), &alice);
        assert_eq!(
            d["freed"].as_array().map_or(0, Vec::len),
            0,
            "the original still plays b1"
        );
    }

    #[test]
    fn numbers_keep_their_integer_form() {
        assert_eq!(numv(1.0).to_string(), "1");
        assert_eq!(numv(0.25).to_string(), "0.25");
        assert_eq!(numv(-0.0).to_string(), "0");
        assert_eq!(numv(f64::NAN), Value::Null);
        assert_eq!(jam_int(Some(&json!(2.0)), 0.0, 5.0), Some(2.0));
        assert_eq!(jam_int(Some(&json!(2.5)), 0.0, 5.0), None);
        assert_eq!(jam_int(Some(&json!("2")), 0.0, 5.0), None);
        assert_eq!(jam_int(Some(&json!(6)), 0.0, 5.0), None);
        assert_eq!(jam_int(None, 0.0, 5.0), None);
        assert_eq!(jam_num(Some(&json!(9)), 0.0, 2.0), Some(2.0));
        assert_eq!(jam_num(Some(&json!(null)), 0.0, 2.0), None);
        assert_eq!(ticks_of(120.0, -24000.0), -480.0);
    }

    #[test]
    fn eq_owner_keys_and_riff_helpers() {
        assert_eq!(
            eq_of(Some(&json!({"low":-20,"hp":7,"freq":5}))),
            Some(json!({"low":-12,"mid":0,"freq":40,"high":0,"hp":0}))
        );
        assert_eq!(eq_of(Some(&json!("x"))), None);
        assert!(!eq_on(eq_of(Some(&json!({}))).as_ref()));
        assert_eq!(
            owner_key_of(Some(&json!("abcdefghijklmnopqrstuv"))),
            Some("abcdefghijklmnopqrstuv".to_string())
        );
        assert_eq!(owner_key_of(Some(&json!("short"))), None);
        assert_eq!(owner_key_of(Some(&json!("has space has space has space"))), None);
        let k = "abcdefghijklmnopqrstuv";
        assert_eq!(
            owner_keys_of(Some(&json!([
                k,
                k,
                "bad",
                "ABCDEFGHIJKLMNOPQRSTUV",
                "abcdefghijklmnopqrstuvw"
            ]))),
            vec![k.to_string(), "ABCDEFGHIJKLMNOPQRSTUV".to_string()]
        );
        assert_eq!(owner_keys_of(Some(&json!("x"))), Vec::<String>::new());
        assert_eq!(riff_text(75.4), "🎸 Riff (1:15)");
        assert_eq!(riff_text(5.0), "🎸 Riff (0:05)");
        assert_eq!(riff_of(&json!({"length":0,"peaks":[]})), None);
        assert_eq!(riff_of(&json!({"length":3,"peaks":"x"})), None);
        assert_eq!(
            riff_of(&json!({"length":99.04,"peaks":[2, -1, "x", 0.456]})),
            Some((60.0, vec![1.0, 0.0, 0.0, 0.46]))
        );
    }

    #[test]
    fn riffs_files_and_the_room_caps() {
        let alice = who(1, "alice");
        let chans = vec!["general".to_string()];
        let caps = JamCaps::default();
        let m = json!({"channel":"general","size":1000,"length":3.16,"peaks":[0.5]});
        let up = riff_change(&[], &m, &alice, &chans, &caps)["upload"].clone();
        assert_eq!(
            (up["ext"].clone(), up["length"].clone(), up["peaks"].clone()),
            (json!("mp3"), json!(3.2), json!([0.5]))
        );
        assert!(
            error_of(&riff_change(
                &[],
                &json!({"channel":"nope","size":1}),
                &alice,
                &chans,
                &caps
            ))
            .contains("channel is gone")
        );
        assert!(
            error_of(&riff_change(
                &[],
                &json!({"channel":"general","size":1,"length":0,"peaks":[]}),
                &alice,
                &chans,
                &caps
            ))
            .contains("up to 60 seconds")
        );
        assert!(
            error_of(&riff_change(
                &[],
                &json!({"channel":"general","size":3_000_000,"length":3,"peaks":[]}),
                &alice,
                &chans,
                &caps
            ))
            .contains("2 MB")
        );
        let e = riff_add(&[], &up, &json!("rb"), &alice, &chans, 77, &caps)["entry"].clone();
        assert_eq!(
            (
                e["text"].clone(),
                e["riff"]["blob"].clone(),
                e["from"].clone(),
                e["ts"].clone()
            ),
            (json!("🎸 Riff (0:03)"), json!("rb"), json!(1), json!(77))
        );
        // a riff counts in the room's cap, by the sender's name; a forward counts once
        let msgs = [
            json!({"name":"alice","ts":5,"riff":{"blob":"r1","size":400}}),
            json!({"name":"bob","ts":9,"riff":{"blob":"r1","size":400}}),
        ];
        let rs = riffs_in(&msgs);
        assert_eq!(rs, vec![json!({"blob":"r1","size":400,"by":"alice"})]);
        let tight = JamCaps {
            room_max: 1000.0,
            riffs: rs,
            ..JamCaps::default()
        };
        assert!(jam_room(&[], 700.0, &alice, &tight).is_some_and(|m| m.contains("room is full")));
        assert!(jam_room(&[], 500.0, &alice, &tight).is_none());
        // chat files: the message's text must be files.js's, member cap doesn't apply
        let ok = json!({"channel":"general","size":100,"text":"📎 a.png (1 KB)\n[file:abcd1234]","image":"data:image/jpeg;base64,/9j/AA==","w":0,"h":9999});
        let u = file_change(&[], &ok, &alice, &chans, &caps)["upload"].clone();
        assert_eq!(
            (u["w"].clone(), u["h"].clone(), u["file"].clone()),
            (json!(1), json!(800), json!(true))
        );
        for bad in [
            "📎 a.png (1 KB)\n[file:abc]",
            "a.png\n[file:abcd1234]",
            "📎 a (1)\r\n[file:abcd1234]",
        ] {
            let mut m = ok.clone();
            m["text"] = json!(bad);
            assert!(
                error_of(&file_change(&[], &m, &alice, &chans, &caps)).contains("isn't a file"),
                "{bad}"
            );
        }
        let mut m = ok.clone();
        m["image"] = json!("data:image/png;base64,AAAA");
        assert!(
            file_change(&[], &m, &alice, &chans, &caps)["upload"]
                .get("image")
                .is_none()
        );
        m["size"] = json!(CHAT_FILE_MAX + 1.0);
        assert!(error_of(&file_change(&[], &m, &alice, &chans, &caps)).contains("25 MB"));
        let big = JamCaps {
            member_max: 10.0,
            ..JamCaps::default()
        };
        assert!(
            file_change(&[], &ok, &alice, &chans, &big).get("upload").is_some(),
            "a chat file never counts in MEMBER_MAX"
        );
        let e = file_add(&[], &u, &json!("fb"), &alice, &chans, 5, &big)["entry"].clone();
        assert_eq!(
            (e["file"].clone(), e["name"].clone(), e["image"].is_string()),
            (json!({"blob":"fb","size":100}), json!("alice"), true)
        );
        // a song's file counts by name and drive; riffs by name too
        let song = json!({"id":"s","tracks":[{"id":1,"clips":[{"id":2,"blob":"x","size":300,"by":"alice"},{"id":3,"blob":"y","size":50,"by":"bob","drive":true}]}]});
        assert_eq!(
            (
                jam_used(std::slice::from_ref(&song), None, &[], false),
                jam_used(std::slice::from_ref(&song), Some("bob"), &[], false),
                jam_used(std::slice::from_ref(&song), Some("bob"), &[], true)
            ),
            (300.0, 0.0, 50.0)
        );
        let dr = JamCaps {
            drive: true,
            drive_max: 60.0,
            ..JamCaps::default()
        };
        assert!(
            jam_room(std::slice::from_ref(&song), 20.0, &alice, &dr)
                .is_some_and(|m| m.contains("Google Drive is full"))
        );
    }

    #[test]
    fn audio_ok_sniffs_the_first_bytes() {
        let mut wav = b"RIFF\0\0\0\0WAVEfmt ".to_vec();
        assert!(audio_ok("wav", &wav, false, false));
        assert!(!audio_ok("flac", &wav, false, false));
        wav.truncate(11);
        assert!(!audio_ok("wav", &wav, false, false), "too short");
        assert!(audio_ok("flac", b"fLaC\0\0\0\0\0\0\0\0", false, false));
        assert!(audio_ok("flac", b"ID3\x03\0\0\0\0\0\0\0\0", false, false));
        assert!(audio_ok("aiff", b"FORM\0\0\0\0AIFC", false, false));
        assert!(audio_ok("ogg", b"OggS\0\0\0\0\0\0\0\0", false, false));
        assert!(!audio_ok("exe", b"MZ\0\0\0\0\0\0\0\0\0\0", false, false));
        // mp3: a frame header (FF FB 90) within the first 4 KB; junk past it only when `wide`
        let mut mp3 = vec![0u8; 20];
        mp3[5..8].copy_from_slice(&[0xff, 0xfb, 0x90]);
        assert!(audio_ok("mp3", &mp3, false, false));
        assert!(!audio_ok("mp3", &[0u8; 5000], false, false));
        let mut late = vec![0u8; 6000];
        late[5000..5003].copy_from_slice(&[0xff, 0xfb, 0x90]);
        assert!(!audio_ok("mp3", &late, false, false));
        assert!(audio_ok("mp3", &late, false, true));
        // an ID3 tag skipped by its size; a bad tag header refused; a tag running past a partial start passes
        let mut tagged = b"ID3\x03\0\0\0\0\0\x04".to_vec();
        tagged.extend_from_slice(&[0, 0, 0, 0, 0xff, 0xfb, 0x90, 0, 0, 0]);
        assert!(audio_ok("mp3", &tagged, false, false));
        let mut bad = tagged.clone();
        bad[3] = 9;
        assert!(!audio_ok("mp3", &bad, false, false));
        let mut huge = b"ID3\x04\0\0\x7f\x7f\x7f\x7f".to_vec();
        huge.extend_from_slice(&[0; 8]);
        assert!(!audio_ok("mp3", &huge, false, false));
        assert!(audio_ok("mp3", &huge, true, false));
        for len in 0..40 {
            for b in [0u8, 0xff, b'I'] {
                for e in ["mp3", "wav", "flac", "x"] {
                    audio_ok(e, &vec![b; len], len % 2 == 0, len % 3 == 0);
                }
            }
        }
    }

    #[test]
    fn junk_input_is_an_error_never_a_panic() {
        let alice = who(1, "alice");
        let mut songs: Vec<Value> = vec![];
        let c = change(&songs, json!({"do":"new"}), &alice);
        apply(&mut songs, &c);
        let sid = songs[0]["id"].clone();
        let c = change(&songs, json!({"do":"addtrack","song":sid}), &alice);
        apply(&mut songs, &c);
        let tid = songs[0]["tracks"][0]["id"].clone();
        let junk = [
            Value::Null,
            json!(true),
            json!(-1),
            json!(1e300),
            json!("x"),
            json!([]),
            json!({}),
            json!([[], {}, null]),
            json!(0.5),
            json!(f64::MAX),
        ];
        let dos = [
            "new", "lock", "edit", "dupsong", "addtrack", "track", "deltrack", "midi", "order", "clip", "copy",
            "split", "join", "delclip", "dellane", "marker", "comment", "delsong", "upload", "nope", "unlock",
        ];
        let keys = [
            "song", "track", "clip", "name", "tracks", "takes", "bpm", "beats", "text", "gain", "pan", "eq", "color",
            "sound", "lane", "in", "start", "length", "at", "to", "with", "comp", "fadeIn", "fadeOut", "notes",
            "marker", "comment", "reply", "done", "del", "size", "ext", "lanes", "into", "dry", "bounce", "blob",
            "pre", "tail", "end", "v", "clipx", "len",
        ];
        for d in dos {
            for k in keys {
                for j in &junk {
                    let mut m = json!({"do":d,"song":sid,"track":tid});
                    m[k] = j.clone();
                    let _ = jam_change(&songs, &m, &alice, &opts(1000));
                    let _ = jam_change(&songs, &m, &admin(), &opts(1000));
                    let _ = jam_change(&[json!(j), json!({"id":sid})], &m, &alice, &opts(1000));
                    let _ = jam_add(&songs, &m, &json!("b"), &alice, 1, &JamCaps::default());
                    let _ = jam_move(&songs, &m, &json!("f"), &[]);
                    let _ = riff_change(&songs, &m, &alice, &[], &JamCaps::default());
                    let _ = file_change(&songs, &m, &alice, &["x".to_string()], &JamCaps::default());
                }
            }
        }
        for j in &junk {
            let _ = (
                jam_list(std::slice::from_ref(j)),
                jam_shown(j),
                riffs_in(std::slice::from_ref(j)),
                jam_files(std::slice::from_ref(j)),
                eq_of(Some(j)),
                riff_of(j),
                owner_key_of(Some(j)),
                owner_keys_of(Some(j)),
                jam_song_for(j, &alice, j),
                comment_at(j, j),
            );
        }
    }

    #[test]
    fn a_retake_into_a_folder_and_the_move_to_drive() {
        let alice = who(1, "alice");
        let mut songs: Vec<Value> = vec![];
        let c = change(&songs, json!({"do":"new"}), &alice);
        apply(&mut songs, &c);
        let sid = songs[0]["id"].clone();
        let imp = change(
            &songs,
            json!({"do":"upload","song":sid,"name":"T","ext":"flac","size":10,"start":0,"in":0,"length":96000}),
            &alice,
        )["upload"]
            .clone();
        let c = jam_add(&songs, &imp, &json!("b1"), &alice, 1, &JamCaps::default());
        apply(&mut songs, &c);
        let (tid, cid) = (
            songs[0]["tracks"][0]["id"].clone(),
            songs[0]["tracks"][0]["clips"][0]["id"].clone(),
        );
        // record over it: two passes into the folder
        let m = json!({"do":"upload","song":sid,"track":tid,"into":cid,"ext":"flac","size":20,"start":0,"in":0,"length":96000,"lanes":[{"start":0,"in":0,"length":48000},{"start":0,"in":48000,"length":96000}]});
        let up = change(&songs, m, &alice)["upload"].clone();
        assert_eq!(up["into"], cid);
        let c = jam_add(&songs, &up, &json!("b2"), &alice, 2, &JamCaps::default());
        apply(&mut songs, &c);
        let f = songs[0]["tracks"][0]["clips"][0].clone();
        assert_eq!(
            songs[0]["tracks"][0]["clips"].as_array().map(Vec::len),
            Some(1),
            "no new clip"
        );
        assert_eq!(
            (
                f["lanes"].as_array().map(Vec::len),
                f["lane"].clone(),
                f["blob"].clone()
            ),
            (Some(3), json!(2), json!("b2"))
        );
        assert_eq!(f["lanes"][0]["blob"], json!("b1"), "the clip's own lane got its file");
        // a lane's delete frees its file once nothing plays it
        let c = change(
            &songs,
            json!({"do":"dellane","song":sid,"track":tid,"clip":cid,"lane":0}),
            &alice,
        );
        assert_eq!(c["freed"], json!(["b1"]));
        assert_eq!(
            c["song"]["tracks"][0]["clips"][0]["lanes"].as_array().map(Vec::len),
            Some(2)
        );
        // a move to the Drive swaps every use and frees the room-stored blob
        let dr = JamOpts {
            caps: JamCaps {
                drive: true,
                ..JamCaps::default()
            },
            ..opts(1000)
        };
        let mv = jam_change(
            &songs,
            &json!({"do":"upload","song":sid,"track":tid,"clip":cid,"blob":"b2"}),
            &alice,
            &dr,
        )["upload"]
            .clone();
        assert_eq!(
            (mv["move"].clone(), mv["blob"].clone(), mv["drive"].clone()),
            (json!(true), json!("b2"), json!(true))
        );
        let moved = jam_move(&songs, &mv, &json!("driveid"), &[]);
        assert_eq!(moved["freed"], json!(["b2"]));
        assert_eq!(moved["song"]["tracks"][0]["clips"][0]["blob"], json!("driveid"));
        assert_eq!(moved["song"]["tracks"][0]["clips"][0]["drive"], json!(true));
        let busy = [Lock {
            id: 9,
            name: "zed".into(),
            song: sid.clone(),
            tracks: Some(vec![tid.clone()]),
            takes: 1,
        }];
        assert!(error_of(&jam_move(&songs, &mv, &json!("driveid"), &busy)).contains("zed is recording"));
        assert!(
            error_of(&change(
                &songs,
                json!({"do":"upload","song":sid,"track":tid,"clip":cid}),
                &alice
            ))
            .contains("Link a Google Drive")
        );
    }

    #[test]
    fn jam_song_for_hides_keys_and_lists_mine() {
        let mut me = who(1, "alice");
        me.by_key = Some("k1".into());
        let song = json!({"id":"s","by":"zed","byKey":"k9","tracks":[{"id":1,"by":"alice","byKey":"k1","clips":[{"id":2,"blob":"b","by":"x","byKey":"k1"},{"id":3,"blob":"c","by":"alice","lanes":[{"blob":"l1","by":"alice"},{"blob":"l2","by":"bob","byKey":"k5"}]}]}]});
        let shown = jam_shown(&song);
        assert!(!shown.to_string().contains("byKey"));
        let out = jam_song_for(&song, &me, &shown);
        assert_eq!(out["mine"], json!([1, 2, 3, "l1"]));
    }
}
