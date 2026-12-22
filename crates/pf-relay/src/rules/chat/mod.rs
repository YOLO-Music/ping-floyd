//! `shared/rules.ts` — chat, names, channels, admin checks, limits, voice, together, status, ring, events, reads.

use serde_json::{Map, Value, json};

use super::{Who, plain, str_of};

mod admin;
mod board;
mod events;
mod history;
mod limits;
mod messages;
mod stickers;
pub use admin::{
    ChannelChange, Target, TopicChange, admin_error, channel_change, channel_name, open_notice, topic_change, topics_of,
};
pub use board::{board_change, emoji_change, emoji_of, room_name_change, room_pic_change, sound_of};
pub use events::{EventOpts, event_change, events_for, events_now};
pub use history::{fit_history, history_for, lite_of, newer_reads, reads_of};
use limits::lim;
pub use limits::{
    LIM_AVATAR, LIM_BABYTALK, LIM_BOARD, LIM_CHANGE, LIM_DRAG, LIM_EE, LIM_EMOJI, LIM_EVENT, LIM_JAM_UPLOAD, LIM_JOIN,
    LIM_LOOK, LIM_MAGIC, LIM_MESSAGE, LIM_OPEN, LIM_PROFILE, LIM_RENAME, LIM_RING, LIM_RINGS, LIM_SEARCH, LIM_SIGNAL,
    LIM_SOUND, LIM_SOUNDS, LIM_STATE, LIM_STICKER_GET, LIM_TIME, LIM_TOGETHER, LIM_TYPING, Limit, limited, lockout_key,
};
pub use messages::{
    Baby, Changed, To, chat_entry, dm_entry, forward_entry, is_message_change, message_change, own_message,
    reaction_ok, shown,
};
pub use stickers::{is_sticker_text, sticker_change, sticker_of};

pub type Obj = Map<String, Value>;

/// Milliseconds since the epoch.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(0))
}

pub const CHANNELS: [&str; 2] = ["general", "random"];
pub const VOICE_CHANNELS: [&str; 1] = ["lounge"];
const MAX_CHANNELS: usize = 20;
const MAX_VOICE: usize = 10;
pub const KEEP: usize = 1000;
pub const SEND: usize = 200;
pub const LITE_SEND: usize = 50;
pub const PIC_KEEP: usize = 20;
const PIC_MAX: usize = 100_000;
const AVATAR_MAX: usize = 40_000;
pub const TEXT_MAX: usize = 4000;
const WELCOME_MAX: usize = 8_000_000;
pub const MESSAGE_MAX: usize = 384 * 1024; // a room sticker's data: URL is up to ~350k characters (#623)
pub const JOIN_WAIT_MS: u64 = 10_000;
pub const RESUMES: usize = 500;
pub const LOCKOUT_TRIES: u32 = 5;
pub const LOCKOUT_MS: u64 = 60_000;
const MAX_PINS: usize = 50;
const REACTION_KINDS: usize = 20;

/// An integer-valued JSON number (`Number.isInteger`).
pub fn int_of(v: Option<&Value>) -> Option<i64> {
    let v = v?;
    if let Some(i) = v.as_i64() {
        return Some(i);
    }
    let f = v.as_f64()?;
    (f.is_finite() && f.fract() == 0.0 && f.abs() < 9.007_199_254_740_992e15).then_some(f as i64)
}

fn ok_id(v: Option<&Value>) -> Option<i64> {
    int_of(v).filter(|&i| i > 0)
}

/// UTF-16 length, as JS `.length`.
fn js_len(s: &str) -> usize {
    s.encode_utf16().count()
}

fn jpeg_url(s: &str) -> bool {
    s.strip_prefix("data:image/jpeg;base64,").is_some_and(|b| {
        !b.is_empty()
            && b.trim_end_matches('=')
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'+' || c == b'/')
            && b.len() - b.trim_end_matches('=').len() < b.len()
    })
}
fn gif_url(s: &str) -> bool {
    s.strip_prefix("data:image/gif;base64,R0lGOD").is_some_and(|b| {
        b.trim_end_matches('=')
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'+' || c == b'/')
    })
}

/// `preview(m)`: a picture's preview fields, or none.
fn preview(msg: &Value) -> Obj {
    let mut o = Obj::new();
    if let Some(img) = msg.get("image").and_then(Value::as_str)
        && js_len(img) <= PIC_MAX
        && (jpeg_url(img) || gif_url(img))
    {
        let side = |k: &str| {
            let n = msg.get(k).and_then(Value::as_f64).map_or(1.0, f64::round);
            let n = if n.is_finite() && n != 0.0 { n } else { 1.0 };
            json!(n.clamp(1.0, 800.0) as i64)
        };
        o.insert("image".into(), img.into());
        o.insert("w".into(), side("w"));
        o.insert("h".into(), side("h"));
    }
    o
}

/// `avatarOf`: `Some(None)` removes, `Some(Some(pic))` sets, `None` is junk.
pub fn avatar_of(pic: Option<&Value>) -> Option<Option<String>> {
    match pic {
        Some(Value::Null) => Some(None),
        Some(Value::String(s)) if js_len(s) <= AVATAR_MAX && jpeg_url(s) => Some(Some(s.clone())),
        _ => None,
    }
}

const NAME_COLORS: [&str; 12] = [
    "red", "orange", "gold", "lime", "green", "teal", "sky", "blue", "violet", "purple", "pink", "silver",
];
const NAME_FONTS: [&str; 5] = ["serif", "mono", "rounded", "hand", "narrow"];

pub fn profile_of(p: Option<&Value>) -> Option<Value> {
    let p = p?.as_object()?;
    let mut o = Obj::new();
    if let Some(c) = p
        .get("color")
        .and_then(Value::as_str)
        .filter(|c| NAME_COLORS.contains(c))
    {
        o.insert("color".into(), c.into());
    }
    if let Some(c) = p.get("font").and_then(Value::as_str).filter(|c| NAME_FONTS.contains(c)) {
        o.insert("font".into(), c.into());
    }
    let about = plain(p.get("about"), 190);
    if !about.is_empty() {
        o.insert("about".into(), about.into());
    }
    Some(Value::Object(o))
}

/// `nonceOf`: `{nonce}` or nothing.
pub fn nonce_of(msg: &Value) -> Option<String> {
    msg.get("nonce")
        .and_then(Value::as_str)
        .filter(|n| {
            (1..=64).contains(&n.len()) && n.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
        })
        .map(str::to_string)
}

pub fn is_chat(msg: &Value, channels: &[String]) -> bool {
    msg.get("channel")
        .and_then(Value::as_str)
        .is_some_and(|c| channels.iter().any(|x| x == c))
        && msg
            .get("text")
            .and_then(Value::as_str)
            .is_some_and(|t| !t.trim().is_empty())
}

fn slice_chars(s: &str, n: usize) -> String {
    // JS slices by UTF-16 units; characters is the safe equivalent (never splits a pair)
    s.chars().take(n).collect()
}

/// JS truthiness of a JSON value.
pub fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0 && !f.is_nan()),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

pub fn name_from(v: Option<&Value>) -> String {
    plain(v, 32)
}

pub struct Named {
    pub id: u32,
    pub name: String,
}
pub fn rename_error(me: &Who, name: &str, members: &[Named]) -> Option<String> {
    if name.is_empty() {
        return Some("A name needs at least one character.".into());
    }
    if name == me.name {
        return Some("That's already your name.".into());
    }
    if members
        .iter()
        .any(|m| m.id != me.id && m.name.to_lowercase() == name.to_lowercase())
    {
        return Some(format!("Someone here is already called {name}."));
    }
    None
}

/// A member as `joinName` sees them.
pub struct Seat<'a> {
    pub id: u32,
    pub name: &'a str,
    pub ip: &'a str,
    pub by_key: Option<&'a str>,
    pub by_keys: &'a [String],
}
pub enum NameClash {
    Ghost(u32),
    Error(String),
}
pub fn join_name(name: &str, members: &[Seat<'_>], keys: &[String], ip: &str) -> Option<NameClash> {
    let m = members.iter().find(|x| x.name.to_lowercase() == name.to_lowercase())?;
    let mine = (!ip.is_empty() && m.ip == ip)
        || m.by_key
            .into_iter()
            .chain(m.by_keys.iter().map(String::as_str))
            .any(|k| keys.iter().any(|x| x == k));
    Some(if mine {
        NameClash::Ghost(m.id)
    } else {
        NameClash::Error(format!("Someone here is already called {name}."))
    })
}

pub fn is_jam_voice(v: &str) -> bool {
    v.starts_with("jam:")
}

/// `chatChannels`: the room's channels, plus a live song's chat.
pub fn chat_channels(channels: &[String], c: &str, song_ids: &[String]) -> Vec<String> {
    let mut v = channels.to_vec();
    if is_jam_voice(c) && song_ids.iter().any(|s| s == &c[4..]) {
        v.push(c.to_string());
    }
    v
}

/// `voiceOf`: `Some(Some(ch))`, `Some(None)` out of voice, `None` ignored.
pub fn voice_of(msg: &Value, voice_channels: &[String], song_ids: &[String]) -> Option<Option<String>> {
    if !msg.get("joined").is_some_and(truthy) {
        return Some(None);
    }
    match msg.get("channel") {
        None => voice_channels.first().cloned().map(Some),
        Some(Value::String(c))
            if voice_channels.contains(c) || (is_jam_voice(c) && song_ids.iter().any(|s| s == &c[4..])) =>
        {
            Some(Some(c.clone()))
        }
        _ => None,
    }
}

fn within(v: Option<&Value>, lo: f64, hi: f64) -> Option<f64> {
    v.and_then(Value::as_f64).filter(|f| *f >= lo && *f <= hi)
}

/// `togetherOf`: what to relay for a `click` or `play`, or `None`.
pub fn together_of(msg: &Value, now: u64) -> Option<Obj> {
    let now_f = now as f64;
    let at = within(msg.get("at"), now_f - 10_000.0, now_f + 10_000.0);
    let t = str_of(msg.get("t"));
    let mut o = Obj::new();
    if t == "click" {
        o.insert("t".into(), "click".into());
        if msg.get("bpm").is_none() {
            return Some(o);
        }
        let bpm = within(msg.get("bpm"), 20.0, 300.0)?;
        int_of(msg.get("beats")).filter(|b| (1..=12).contains(b))?;
        let at = at?;
        o.insert("bpm".into(), msg.get("bpm")?.clone());
        o.insert("beats".into(), msg.get("beats")?.clone());
        o.insert("at".into(), msg.get("at")?.clone());
        let _ = (bpm, at);
        return Some(o);
    }
    if t == "play" {
        o.insert("t".into(), "play".into());
        if msg.get("song").is_none() {
            return Some(o);
        }
        let lp = msg.get("loop");
        let loop_ok = match lp {
            None => true,
            Some(l) => {
                matches!((within(l.get("from"), 1.0, 9999.0), within(l.get("to"), 1.0, 9999.0)), (Some(a), Some(b)) if b > a)
            }
        };
        let song = msg.get("song").and_then(Value::as_str).filter(|s| {
            (1..=64).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
        })?;
        within(msg.get("from"), 0.0, 2f64.powi(40))?;
        at?;
        if !loop_ok {
            return None;
        }
        o.insert("song".into(), song.into());
        o.insert("from".into(), msg.get("from")?.clone());
        o.insert("at".into(), msg.get("at")?.clone());
        if let Some(l) = lp {
            o.insert("loop".into(), json!({"from": l.get("from"), "to": l.get("to")}));
        }
        return Some(o);
    }
    None
}

pub fn clip_notice(name: &str) -> String {
    format!("{name} turned on the clip buffer: the last few minutes of this call can be saved.")
}

/// `clickBack`: a rejoin's running click, as the channel's only when alone there.
pub fn click_back(c: Option<&Value>, now: u64, id: u32) -> Option<Obj> {
    let c = c?.as_object()?;
    let mut probe = Value::Object(c.clone());
    if let Some(p) = probe.as_object_mut() {
        p.insert("t".into(), "click".into());
        p.insert("at".into(), now.into());
    }
    let mut out = together_of(&probe, now)?;
    out.get("bpm")?;
    let at = within(c.get("at"), 0.0, now as f64 + 10_000.0)
        .and_then(|_| c.get("at").cloned())
        .unwrap_or_else(|| now.into());
    out.insert("at".into(), at);
    out.insert("id".into(), int_of(c.get("id")).map_or_else(|| id.into(), Value::from));
    Some(out)
}

/// `resumeOf`: `{id, secret}`, well-formed, or `None`.
pub fn resume_of(r: Option<&Value>) -> Option<(u32, String)> {
    let r = r?.as_object()?;
    let id = int_of(r.get("id"))
        .filter(|i| *i > 0)
        .and_then(|i| u32::try_from(i).ok())?;
    let s = r.get("secret")?.as_str().filter(|s| (16..=64).contains(&js_len(s)))?;
    Some((id, s.to_string()))
}

/// `micOf`: the flags to keep as `(muted, deafened)`, or `None` for junk.
pub fn mic_of(msg: &Value) -> Option<(bool, bool)> {
    Some((msg.get("muted")?.as_bool()?, msg.get("deafened")?.as_bool()?))
}

const PRESENCES: [&str; 3] = ["idle", "dnd", "invisible"];
const DAW_NAMES: [&str; 12] = [
    "Reaper",
    "Ableton Live",
    "FL Studio",
    "Cubase",
    "Nuendo",
    "Studio One",
    "Bitwig Studio",
    "Logic Pro",
    "GarageBand",
    "Pro Tools",
    "Reason",
    "Ardour",
];

/// `statusOf`: only the valid parts.
pub fn status_of(s: &Value) -> Obj {
    let mut o = Obj::new();
    if s.get("presence").and_then(Value::as_str) == Some("invisible") {
        o.insert("presence".into(), "invisible".into());
        return o;
    }
    let status = plain(s.get("status"), 128);
    if !status.is_empty() {
        o.insert("status".into(), status.into());
    }
    if let Some(e) = s.get("emoji").and_then(Value::as_str).filter(|e| reaction_ok(e)) {
        o.insert("emoji".into(), e.into());
    }
    if let Some(p) = s
        .get("presence")
        .and_then(Value::as_str)
        .filter(|p| PRESENCES.contains(p))
    {
        o.insert("presence".into(), p.into());
    }
    if let Some(a) = s
        .get("activity")
        .and_then(Value::as_str)
        .filter(|a| DAW_NAMES.contains(a))
    {
        o.insert("activity".into(), a.into());
    }
    o
}

/// What `ringOf` decides.
pub enum Ring {
    Ignore,
    Error(&'static str),
    Send { channel: String },
}
pub fn ring_of(msg: &Value, me_id: u32, me_voice: Option<&str>, to: Option<(u32, Option<&str>)>) -> Ring {
    let Some(t) = int_of(msg.get("to")) else {
        return Ring::Ignore;
    };
    if t == i64::from(me_id) {
        return Ring::Ignore;
    }
    let Some(v) = me_voice else {
        return Ring::Error("Join a voice channel first, then ring them.");
    };
    let Some((_, to_voice)) = to else {
        return Ring::Error("They aren't in the room anymore.");
    };
    if to_voice == Some(v) {
        Ring::Ignore
    } else {
        Ring::Send { channel: v.to_string() }
    }
}

pub const LIM_ROOM_SEARCH: Limit = lim(
    60,
    3_600_000,
    "This room has searched a lot this hour. Try again later.",
);
pub const LIM_JAM_EDIT: Limit = lim(20, 10_000, "Slow down: too many jam changes at once.");

#[cfg(test)]
mod emoji_tests {
    use super::reaction_ok;

    #[test]
    fn reactions_are_one_rgi_emoji() {
        for ok in ["👍", "❤️", "👨‍👩‍👧", "🇸🇪", "1️⃣", "👍🏽"] {
            assert!(reaction_ok(ok), "{ok}");
        }
        for no in ["", "a", "hi", "👍👍", "<", "👍 ", "x👍"] {
            assert!(!reaction_ok(no), "{no}");
        }
    }
}

#[cfg(test)]
mod event_edit_tests {
    use super::{EventOpts, event_change};
    use crate::rules::Who;
    use serde_json::{Value, json};

    const NOW: u64 = 1_800_000_000_000;

    fn who(id: u32, name: &str, admin: bool) -> Who {
        Who {
            id,
            name: name.into(),
            admin,
            ..Who::default()
        }
    }

    #[test]
    fn the_maker_or_an_admin_edits_and_going_stays() {
        let o = EventOpts {
            admin: false,
            voices: &["Lounge".to_owned()],
        };
        let (ann, bob) = (who(1, "ann", false), who(2, "bob", false));
        let add = json!({"do": "add", "title": "Riff night", "when": NOW + 3_600_000, "voice": "Lounge"});
        let all = event_change(None, &add, &ann, &o, NOW).unwrap();
        let id = all[0]["id"].clone();
        let all = event_change(
            Some(&Value::Array(all)),
            &json!({"do": "rsvp", "id": id, "going": true}),
            &bob,
            &o,
            NOW,
        )
        .unwrap();
        let edit = json!({"do": "edit", "id": id, "title": " Late  riff ", "when": NOW + 7_200_000});
        let stored = Value::Array(all);
        assert!(event_change(Some(&stored), &edit, &bob, &o, NOW).is_err(), "not bob's");
        let all = event_change(Some(&stored), &edit, &ann, &o, NOW).unwrap();
        assert_eq!(all[0]["title"], "Late riff");
        assert_eq!(all[0]["when"], NOW + 7_200_000);
        assert!(all[0].get("voice").is_none(), "left out: no channel");
        assert_eq!(all[0]["going"], json!(["ann", "bob"]));
        let o = EventOpts { admin: true, ..o };
        let bad = json!({"do": "edit", "id": id, "title": "x", "when": 5});
        assert!(event_change(Some(&Value::Array(all)), &bad, &who(3, "root", true), &o, NOW).is_err());
    }
}
