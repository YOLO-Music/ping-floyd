//! `shared/rules.ts` — chat, names, channels, admin checks, limits, voice, together, status, ring, events, reads.
use std::collections::HashMap;

use serde_json::{Map, Value, json};

use super::{Who, my_key, plain, plain_str, put_by_key, str_of, text};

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
pub const MESSAGE_MAX: usize = 256 * 1024;
pub const JOIN_WAIT_MS: u64 = 10_000;
pub const RESUMES: usize = 500;
pub const LOCKOUT_TRIES: u32 = 5;
pub const LOCKOUT_MS: u64 = 60_000;
const MAX_PINS: usize = 50;
const REACTION_KINDS: usize = 20;
const LIMIT_KEYS: usize = 5000;

/// Per-address (or per-member) limit: `n` per `ms`, then `error`.
#[derive(Debug, Clone, Copy)]
pub struct Limit {
    pub n: usize,
    pub ms: u64,
    pub error: &'static str,
}

const fn lim(n: usize, ms: u64, error: &'static str) -> Limit {
    Limit { n, ms, error }
}
pub const LIM_MESSAGE: Limit = lim(10, 2000, "Slow down: too many messages at once.");
pub const LIM_RENAME: Limit = lim(1, 5000, "Wait a few seconds before changing your name again.");
pub const LIM_CHANGE: Limit = lim(10, 2000, "Slow down: too many changes at once.");
pub const LIM_EMOJI: Limit = lim(5, 10_000, "Slow down: too many emoji changes at once.");
pub const LIM_STATE: Limit = lim(30, 10_000, "Slow down: too many changes at once.");
pub const LIM_OPEN: Limit = lim(10, 60_000, "too many");
pub const LIM_SIGNAL: Limit = lim(1000, 10_000, "too many");
pub const LIM_JOIN: Limit = lim(
    10,
    60_000,
    "Too many joins from your address. Wait a minute, then try again.",
);
pub const LIM_SOUNDS: Limit = lim(10, 60_000, "Slow down a little: too many sound searches this minute.");
pub const LIM_BOARD: Limit = lim(5, 10_000, "Slow down: too many soundboard changes at once.");
pub const LIM_SOUND: Limit = lim(1, 2000, "Wait a moment between sounds.");
pub const LIM_AVATAR: Limit = lim(1, 2000, "too many");
pub const LIM_PROFILE: Limit = lim(1, 2000, "too many");
pub const LIM_EE: Limit = lim(5, 10_000, "Slow down: too many changes at once.");
pub const LIM_LOOK: Limit = lim(5, 10_000, "Slow down: too many changes at once.");
pub const LIM_MAGIC: Limit = lim(10, 10_000, "Slow down: too many changes at once.");
pub const LIM_TYPING: Limit = lim(1, 2000, "too many");
pub const LIM_SEARCH: Limit = lim(10, 60_000, "Slow down a little: too many searches this minute.");
pub const LIM_TIME: Limit = lim(20, 10_000, "too many");
pub const LIM_TOGETHER: Limit = lim(10, 10_000, "Slow down: too many changes to playing together.");
pub const LIM_RING: Limit = lim(1, 30_000, "You just rang them: wait 30 seconds before ringing again.");
pub const LIM_RINGS: Limit = lim(5, 60_000, "Slow down: too many rings this minute.");
pub const LIM_EVENT: Limit = lim(10, 10_000, "Slow down: too many changes to scheduled jams.");
pub const LIM_BABYTALK: Limit = lim(5, 10_000, "Slow down: too many changes at once.");
pub const LIM_JAM_UPLOAD: Limit = lim(10, 60_000, "Slow down: too many uploads this minute.");

/// `limited(times, key, limit)`: counts one and returns the error, or `None`.
pub fn limited(times: &mut HashMap<String, Vec<u64>>, key: &str, l: Limit, now: u64) -> Option<&'static str> {
    let recent: Vec<u64> = times
        .get(key)
        .map(|t| t.iter().copied().filter(|&t| now.saturating_sub(t) < l.ms).collect())
        .unwrap_or_default();
    if recent.len() >= l.n {
        return Some(l.error);
    }
    let mut next = recent;
    next.push(now);
    times.insert(key.to_string(), next);
    if times.len() > LIMIT_KEYS {
        // shortcut: past LIMIT_KEYS live keys the stalest lose their count; fine while a room sees far fewer addresses.
        times.retain(|_, t| t.last().is_some_and(|&t| now.saturating_sub(t) < l.ms));
        if times.len() > LIMIT_KEYS {
            let mut ages: Vec<(u64, String)> = times
                .iter()
                .map(|(k, t)| (t.last().copied().unwrap_or(0), k.clone()))
                .collect();
            ages.sort();
            for (_, k) in ages.into_iter().take(times.len() - LIMIT_KEYS * 4 / 5) {
                times.remove(&k);
            }
        }
    }
    None
}

/// `lockoutKey`: the address, or for a global IPv6 address its /64.
pub fn lockout_key(ip: std::net::IpAddr) -> String {
    match ip {
        std::net::IpAddr::V4(v4) => v4.to_string(),
        std::net::IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => v4.to_string(),
            None if v6.segments()[0] & 0xe000 == 0x2000 => {
                let s = v6.segments();
                format!("{:x}:{:x}:{:x}:{:x}::/64", s[0], s[1], s[2], s[3])
            }
            None => v6.to_string(),
        },
    }
}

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

/// The room's baby-talk context while `/babytalk` is on.
pub struct Baby {
    pub names: Vec<String>,
    pub ee: Vec<String>,
}

/// `replyOf`.
fn reply_of(r: Option<&Value>, o: &mut Obj) {
    if let Some(r) = r.and_then(Value::as_object)
        && let Some(id) = ok_id(r.get("id"))
    {
        o.insert(
            "reply".into(),
            json!({"id": id, "name": plain(r.get("name"), 32), "text": slice_chars(str_of(r.get("text")), 100)}),
        );
    }
}

pub fn chat_entry(msg: &Value, me: &Who, baby: Option<&Baby>) -> Obj {
    let poll = text::poll_of(msg.get("poll"), msg.get("text"));
    let raw = slice_chars(str_of(msg.get("text")), TEXT_MAX);
    let body = match (&poll, baby) {
        (Some(p), _) => text::poll_text(p),
        (None, Some(b)) => text::baby_talk(&raw, &b.names, &b.ee),
        (None, None) => raw,
    };
    let mut o = Obj::new();
    o.insert("channel".into(), str_of(msg.get("channel")).into());
    o.insert("from".into(), me.id.into());
    o.insert("name".into(), me.name.clone().into());
    put_by_key(&mut o, me);
    o.insert("text".into(), body.into());
    o.insert("ts".into(), now_ms().into());
    o.extend(preview(msg));
    reply_of(msg.get("reply"), &mut o);
    if let Some(p) = poll {
        o.insert("poll".into(), p);
    }
    o
}

/// `ownMessage`.
pub fn own_message(m: &Value, me: &Who) -> bool {
    match m.get("byKey").and_then(Value::as_str) {
        Some(k) => my_key(Some(k), me),
        None => int_of(m.get("from")) == Some(i64::from(me.id)),
    }
}

/// `shown`: a stored message as clients get it, never its `byKey`.
pub fn shown(m: &Value) -> Value {
    let mut m = m.clone();
    if let Some(o) = m.as_object_mut() {
        o.remove("byKey");
    }
    m
}

/// Any one emoji as a reaction: one RGI emoji (a flag, a keycap, a ZWJ family each count as one), never text.
pub fn reaction_ok(e: &str) -> bool {
    js_len(e) <= 32 && emojis::get(e).is_some()
}

fn room_reaction(e: &str, custom: &[String]) -> bool {
    let b = e.as_bytes();
    b.len() >= 4
        && b.len() <= 34
        && b[0] == b':'
        && b[b.len() - 1] == b':'
        && b[1..b.len() - 1]
            .iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_')
        && custom.iter().any(|c| c == &e[1..e.len() - 1])
}

pub fn is_message_change(msg: &Value, channels: &[String]) -> bool {
    matches!(
        msg.get("t").and_then(Value::as_str),
        Some("react" | "edit" | "delete" | "pin" | "vote")
    ) && msg
        .get("channel")
        .and_then(Value::as_str)
        .is_some_and(|c| channels.iter().any(|x| x == c))
        && ok_id(msg.get("id")).is_some()
}

/// What `messageChange` returns.
pub enum Changed {
    Error(String),
    Entry {
        entry: Value,
        freed: Vec<String>,
        trash: Option<String>,
    },
}
fn err(s: impl Into<String>) -> Changed {
    Changed::Error(s.into())
}
fn entry(v: Value) -> Changed {
    Changed::Entry {
        entry: v,
        freed: vec![],
        trash: None,
    }
}

pub fn message_change(
    m: Option<&Value>,
    msg: &Value,
    me: &Who,
    pins: &dyn Fn() -> usize,
    custom: &[String],
    baby: Option<&Baby>,
) -> Changed {
    let Some(m) = m.filter(|m| m.get("deleted").is_none() && m.get("channel") == msg.get("channel")) else {
        return err("That message is gone.");
    };
    let Some(mo) = m.as_object().filter(|o| !o.contains_key("system")) else {
        return err("That message is gone."); // a system line is nobody's (#637)
    };
    let t = str_of(msg.get("t"));
    let now = now_ms();
    match t {
        "react" => {
            let emoji = str_of(msg.get("emoji"));
            if !msg.get("emoji").is_some_and(Value::is_string) || !(reaction_ok(emoji) || room_reaction(emoji, custom))
            {
                return err("Unknown reaction.");
            }
            let mut reactions = mo
                .get("reactions")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            if !reactions.contains_key(emoji) && reactions.len() >= REACTION_KINDS {
                return err(format!("A message can have {REACTION_KINDS} different reactions."));
            }
            let mut names: Vec<Value> = reactions
                .get(emoji)
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            if let Some(i) = names.iter().position(|n| n.as_str() == Some(&me.name)) {
                names.remove(i);
            } else {
                names.push(me.name.clone().into());
                if names.len() > 50 {
                    names.drain(..names.len() - 50);
                }
            }
            if names.is_empty() {
                reactions.remove(emoji);
            } else {
                reactions.insert(emoji.to_string(), Value::Array(names));
            }
            let mut e = mo.clone();
            e.insert("reactions".into(), Value::Object(reactions));
            entry(Value::Object(e))
        }
        "vote" => {
            let Some(p) = mo.get("poll").and_then(Value::as_object) else {
                return err("That isn't a poll.");
            };
            if p.get("ends")
                .and_then(Value::as_f64)
                .is_some_and(|e| e > 0.0 && now as f64 > e)
            {
                return err("That poll is closed.");
            }
            let count = p.get("options").and_then(Value::as_array).map_or(0, Vec::len);
            let option = msg.get("option");
            let pick = match option {
                Some(Value::Null) => None,
                v => match int_of(v) {
                    Some(i) if i >= 0 && (i as usize) < count => Some(i),
                    _ => return err("Unknown option."),
                },
            };
            let mut votes = p.get("votes").and_then(Value::as_object).cloned().unwrap_or_default();
            let was = votes.remove(&me.name).and_then(|v| int_of(Some(&v)));
            if let Some(i) = pick
                && Some(i) != was
            {
                if votes.len() >= 100 {
                    return err("That poll is full.");
                }
                votes.insert(me.name.clone(), i.into());
            }
            let mut np = p.clone();
            np.insert("votes".into(), Value::Object(votes));
            let mut e = mo.clone();
            e.insert("poll".into(), Value::Object(np));
            entry(Value::Object(e))
        }
        "edit" => {
            if mo.get("poll").is_some_and(truthy) {
                return err("A poll can't be edited.");
            }
            if mo.get("file").is_some_and(truthy) {
                return err("A file can't be edited. Delete it instead.");
            }
            if mo.get("fwd").is_some_and(truthy) {
                return err("A forwarded message can't be edited. Delete it instead.");
            }
            if !own_message(m, me) {
                return err("You can only edit your own messages.");
            }
            let Some(txt) = msg.get("text").and_then(Value::as_str).filter(|t| !t.trim().is_empty()) else {
                return err("An edit needs some text. Delete the message instead.");
            };
            let cut = slice_chars(txt, TEXT_MAX);
            let body = baby.map_or(cut.clone(), |b| text::baby_talk(&cut, &b.names, &b.ee));
            let mut e = mo.clone();
            e.insert("text".into(), body.into());
            e.insert("edited".into(), true.into());
            entry(Value::Object(e))
        }
        "delete" => {
            if !own_message(m, me) && !me.admin {
                return err("You can only delete your own messages.");
            }
            let blob = |k: &str| {
                mo.get(k)
                    .and_then(|r| r.get("blob"))
                    .and_then(Value::as_str)
                    .map(str::to_string)
            };
            let freed = blob("riff").or_else(|| blob("file")).into_iter().collect();
            let trash = mo.get("drive").and_then(Value::as_str).map(str::to_string);
            Changed::Entry {
                entry: json!({"id": mo.get("id"), "channel": mo.get("channel"), "deleted": true}),
                freed,
                trash,
            }
        }
        _ => {
            // pin
            let on = msg.get("pinned").is_some_and(truthy);
            let mut e = mo.clone();
            if !on {
                e.insert("pinned".into(), false.into());
                return entry(Value::Object(e));
            }
            if !mo.get("pinned").is_some_and(truthy) && pins() >= MAX_PINS {
                return err(format!(
                    "A channel can have {MAX_PINS} pinned messages. Unpin one first."
                ));
            }
            e.insert("pinned".into(), true.into());
            entry(Value::Object(e))
        }
    }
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

pub fn channel_name(s: Option<&Value>) -> Option<String> {
    let n = str_of(s).trim().to_lowercase();
    let n = n.strip_prefix('#').unwrap_or(&n);
    let n: String = n.split_whitespace().collect::<Vec<_>>().join("-");
    // `\s+` -> '-' keeps leading/trailing runs of whitespace out already (trimmed), so this matches
    let mut cs = n.chars();
    let first = cs.next()?;
    let ok = (first.is_ascii_lowercase() || first.is_ascii_digit())
        && n.len() <= 24
        && cs.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-');
    ok.then_some(n)
}

/// A member as the admin checks see them.
pub struct Target {
    pub id: u32,
    pub admin: bool,
}

pub fn admin_error(me: &Who, msg: &Value, target: Option<&Target>) -> Option<String> {
    if !me.admin {
        return Some("Only room admins can do that.".into());
    }
    let d = str_of(msg.get("do"));
    if matches!(d, "kick" | "ban" | "admin" | "unadmin" | "disconnect") {
        let Some(t) = target else {
            return Some("They aren't in the room.".into());
        };
        if t.id == me.id && d != "unadmin" {
            return Some("You can't do that to yourself.".into());
        }
        if matches!(d, "kick" | "ban") && t.admin {
            return Some("Admins can't be removed. Take away their admin first.".into());
        }
    }
    None
}

pub fn open_notice(name: &str, open: bool) -> String {
    if open {
        format!("{name} let anyone join without the password.")
    } else {
        format!("{name} turned the room password back on: new joins need it.")
    }
}

pub struct ChannelChange {
    pub name: String,
    pub channels: Vec<String>,
}
pub fn channel_change(channels: &[String], msg: &Value) -> Result<ChannelChange, String> {
    let d = str_of(msg.get("do"));
    let voice = d.ends_with("voice");
    let (tag, max, kind) = if voice {
        ("🔊 ", MAX_VOICE, "voice channel")
    } else {
        ("#", MAX_CHANNELS, "channel")
    };
    let Some(name) = channel_name(msg.get("name")) else {
        return Err("A channel name is letters, numbers, - or _, up to 24.".into());
    };
    if d.starts_with("new") {
        if channels.contains(&name) {
            return Err(format!("{tag}{name} already exists."));
        }
        if channels.len() >= max {
            return Err(format!("A room can have {max} {kind}s."));
        }
        let mut c = channels.to_vec();
        c.push(name.clone());
        return Ok(ChannelChange { name, channels: c });
    }
    if !channels.contains(&name) {
        return Err(format!("There's no {tag}{name}."));
    }
    if channels.len() == 1 {
        return Err(format!("A room needs at least one {kind}."));
    }
    Ok(ChannelChange {
        channels: channels.iter().filter(|c| **c != name).cloned().collect(),
        name,
    })
}

pub struct TopicChange {
    pub name: String,
    pub text: String,
    pub topics: Obj,
}
pub fn topic_change(channels: &[String], topics: &Obj, msg: &Value) -> Result<TopicChange, String> {
    let name = channel_name(msg.get("name"));
    let Some(name) = name.filter(|n| channels.contains(n)) else {
        let shown = channel_name(msg.get("name")).unwrap_or_else(|| slice_chars(str_of(msg.get("name")), 24));
        return Err(format!("There's no #{shown}."));
    };
    let mut rest = topics.clone();
    rest.remove(&name);
    let text = plain(msg.get("text"), 200);
    if !text.is_empty() {
        rest.insert(name.clone(), text.clone().into());
    }
    Ok(TopicChange {
        name,
        text,
        topics: rest,
    })
}

pub fn topics_of(channels: &[String], topics: Option<&Value>) -> Obj {
    topics
        .and_then(Value::as_object)
        .map(|t| {
            t.iter()
                .filter(|(c, _)| channels.contains(c))
                .map(|(c, v)| (c.clone(), v.clone()))
                .collect()
        })
        .unwrap_or_default()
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

/// A DM: `Some(entry)`, or `None` for nothing to send.
pub fn dm_entry(msg: &Value, me: &Who, to: u32) -> Option<Obj> {
    let text = msg
        .get("text")
        .and_then(Value::as_str)
        .filter(|t| !t.trim().is_empty())?;
    if to == me.id {
        return None;
    }
    let mut o = Obj::new();
    o.insert("from".into(), me.id.into());
    o.insert("to".into(), to.into());
    o.insert("name".into(), me.name.clone().into());
    o.insert("text".into(), slice_chars(text.trim(), TEXT_MAX).into());
    o.insert("ts".into(), now_ms().into());
    o.extend(preview(msg));
    Some(o)
}

fn has_file_tag(t: &str) -> bool {
    let mut rest = t;
    while let Some(i) = rest.find("[file:") {
        let after = &rest[i + 6..];
        if let Some(j) = after.find(']')
            && j > 0
            && after[..j]
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
        {
            return true;
        }
        rest = after;
    }
    false
}

/// Where a forward goes.
pub enum To<'a> {
    Channel(&'a str),
    Member(u32),
}
pub fn forward_entry(m: Option<&Value>, me: &Who, to: To<'_>) -> Result<Obj, String> {
    let Some(m) = m
        .filter(|m| m.get("deleted").is_none() && m.get("system").is_none())
        .and_then(Value::as_object)
    else {
        return Err("That message is gone.".into());
    };
    let text = m.get("text").and_then(Value::as_str).unwrap_or("");
    if has_file_tag(text) {
        return Err("Files can't be forwarded.".into());
    }
    let fwd = m
        .get("fwd")
        .filter(|f| truthy(f))
        .cloned()
        .unwrap_or_else(|| json!({"name": m.get("name"), "channel": m.get("channel"), "ts": m.get("ts")}));
    match to {
        To::Member(to) => {
            let mut e = dm_entry(&json!({"text": text}), me, to).ok_or("You can't forward to yourself.")?;
            e.insert("fwd".into(), fwd);
            Ok(e)
        }
        To::Channel(c) => {
            let mut o = Obj::new();
            o.insert("channel".into(), c.into());
            o.insert("from".into(), me.id.into());
            o.insert("name".into(), me.name.clone().into());
            o.insert("text".into(), text.into());
            o.insert("ts".into(), now_ms().into());
            o.insert("fwd".into(), fwd);
            put_by_key(&mut o, me);
            if let Some(r) = m.get("riff").filter(|r| truthy(r)) {
                o.insert("riff".into(), r.clone());
            }
            Ok(o)
        }
    }
}

fn fit_channel(msgs: &[Value], budget: usize) -> Vec<Value> {
    let mut out = Vec::new();
    let mut left = budget as i64;
    for m in msgs.iter().rev() {
        let mut m = m.clone();
        let mut size = js_len(&m.to_string()) as i64;
        if size > left
            && let Some(o) = m.as_object_mut()
            && o.contains_key("image")
        {
            o.remove("image");
            o.remove("w");
            o.remove("h");
            size = js_len(&m.to_string()) as i64;
        }
        if size > left {
            break;
        }
        left -= size;
        out.push(m);
    }
    out.reverse();
    out
}

/// `fitHistory`: a welcome's history within `WELCOME_MAX`.
pub fn fit_history(history: Vec<(String, Vec<Value>)>) -> Vec<(String, Vec<Value>)> {
    let mut sizes: Vec<(usize, usize)> = history
        .iter()
        .enumerate()
        .map(|(i, (_, m))| (i, js_len(&Value::Array(m.clone()).to_string())))
        .collect();
    sizes.sort_by_key(|s| s.1);
    let mut out: Vec<Option<Vec<Value>>> = vec![None; history.len()];
    let mut left = WELCOME_MAX as f64;
    let n = sizes.len();
    for (k, &(i, size)) in sizes.iter().enumerate() {
        let share = left / (n - k) as f64;
        if (size as f64) <= share {
            out[i] = Some(history[i].1.clone());
            left -= size as f64;
        } else {
            out[i] = Some(fit_channel(&history[i].1, share as usize));
            left -= share;
        }
    }
    history
        .into_iter()
        .zip(out)
        .map(|((c, m), o)| (c, o.unwrap_or(m)))
        .collect()
}

/// `historyFor`: shown history, and `mine` (ids of the member's own messages).
pub fn history_for(history: Vec<(String, Vec<Value>)>, me: &Who) -> (Vec<(String, Vec<Value>)>, Vec<Value>) {
    let mine: Vec<Value> = history
        .iter()
        .flat_map(|(_, m)| m.iter())
        .filter(|m| own_message(m, me))
        .filter_map(|m| m.get("id").cloned())
        .collect();
    let shown_h = history
        .into_iter()
        .map(|(c, m)| (c, m.iter().map(shown).collect()))
        .collect();
    (fit_history(shown_h), mine)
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

/// Scheduled jams.
const EVENTS_MAX: usize = 20;
const EVENTS_GOING: usize = 50;
const EVENTS_PAST_MS: f64 = 864e5;
const EVENTS_AHEAD_MS: f64 = 366.0 * 864e5;

pub fn events_now(events: Option<&Value>, now: u64) -> Vec<Value> {
    events
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter(|e| {
                    e.get("when")
                        .and_then(Value::as_f64)
                        .is_some_and(|w| w > now as f64 - EVENTS_PAST_MS)
                })
                .cloned()
                .collect()
        })
        .unwrap_or_default()
}

fn own_event(e: &Value, me: &Who) -> bool {
    match e.get("byKey").and_then(Value::as_str) {
        Some(k) => my_key(Some(k), me),
        None => e.get("by").and_then(Value::as_str) == Some(&me.name),
    }
}

pub struct EventOpts<'a> {
    pub admin: bool,
    pub voices: &'a [String],
}
pub fn event_change(
    events: Option<&Value>,
    msg: &Value,
    me: &Who,
    o: &EventOpts<'_>,
    now: u64,
) -> Result<Vec<Value>, String> {
    let events = events_now(events, now);
    let d = str_of(msg.get("do"));
    if d == "add" {
        let raw = msg.get("title").and_then(Value::as_str).unwrap_or("");
        let title = plain_str(&raw.split_whitespace().collect::<Vec<_>>().join(" "), 80);
        let when = msg
            .get("when")
            .and_then(Value::as_f64)
            .map(f64::round)
            .unwrap_or(f64::NAN);
        if title.is_empty() {
            return Err("Give the jam a title.".into());
        }
        let nowf = now as f64;
        if !(when >= nowf - 60_000.0 && when <= nowf + EVENTS_AHEAD_MS) {
            return Err("Pick a time in the coming year.".into());
        }
        if events.len() >= EVENTS_MAX {
            return Err(format!("A room holds {EVENTS_MAX} scheduled jams: delete one first."));
        }
        let mut e = Obj::new();
        e.insert("id".into(), uuid::Uuid::new_v4().to_string()[..8].into());
        e.insert("title".into(), title.into());
        e.insert("when".into(), (when as i64).into());
        if let Some(v) = msg
            .get("voice")
            .and_then(Value::as_str)
            .filter(|v| o.voices.iter().any(|x| x == v))
        {
            e.insert("voice".into(), v.into());
        }
        e.insert("by".into(), me.name.clone().into());
        put_by_key(&mut e, me);
        e.insert("going".into(), json!([me.name]));
        let mut all = events;
        all.push(Value::Object(e));
        all.sort_by(|a, b| {
            a.get("when")
                .and_then(Value::as_f64)
                .partial_cmp(&b.get("when").and_then(Value::as_f64))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        return Ok(all);
    }
    let Some(i) = events
        .iter()
        .position(|x| x.get("id") == msg.get("id") && msg.get("id").is_some())
    else {
        return Err("That scheduled jam is gone.".into());
    };
    if d == "rsvp"
        && let Some(going) = msg.get("going").and_then(Value::as_bool)
    {
        let mut e = events[i].clone();
        let mut names: Vec<Value> = e.get("going").and_then(Value::as_array).cloned().unwrap_or_default();
        names.retain(|n| n.as_str() != Some(&me.name));
        if going && names.len() >= EVENTS_GOING {
            return Err(format!("{EVENTS_GOING} people are going already."));
        }
        if going {
            names.push(me.name.clone().into());
        }
        if let Some(eo) = e.as_object_mut() {
            eo.insert("going".into(), Value::Array(names));
        }
        let mut all = events;
        all[i] = e;
        return Ok(all);
    }
    if d == "edit" {
        if !(o.admin || own_event(&events[i], me)) {
            return Err("Only whoever made it, or an admin, can change it.".into());
        }
        let raw = msg.get("title").and_then(Value::as_str).unwrap_or("");
        let title = plain_str(&raw.split_whitespace().collect::<Vec<_>>().join(" "), 80);
        let when = msg
            .get("when")
            .and_then(Value::as_f64)
            .map(f64::round)
            .unwrap_or(f64::NAN);
        if title.is_empty() {
            return Err("Give the jam a title.".into());
        }
        let nowf = now as f64;
        let same = events[i].get("when").and_then(Value::as_f64) == Some(when);
        if !(same || when >= nowf - 60_000.0 && when <= nowf + EVENTS_AHEAD_MS) {
            return Err("Pick a time in the coming year.".into());
        }
        let mut e = events[i].clone();
        if let Some(eo) = e.as_object_mut() {
            eo.insert("title".into(), title.into());
            eo.insert("when".into(), (when as i64).into());
            match msg
                .get("voice")
                .and_then(Value::as_str)
                .filter(|v| o.voices.iter().any(|x| x == v))
            {
                Some(v) => eo.insert("voice".into(), v.into()),
                None => eo.remove("voice"),
            };
        }
        let mut all = events;
        all[i] = e;
        all.sort_by(|a, b| {
            a.get("when")
                .and_then(Value::as_f64)
                .partial_cmp(&b.get("when").and_then(Value::as_f64))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        return Ok(all);
    }
    if d == "delete" {
        if o.admin || own_event(&events[i], me) {
            let mut all = events;
            all.remove(i);
            return Ok(all);
        }
        return Err("Only whoever made it, or an admin, can delete it.".into());
    }
    Err("Unknown change to a scheduled jam.".into())
}

/// `eventsFor`: `(events without byKey, mine ids)`.
pub fn events_for(events: Option<&Value>, me: &Who) -> (Vec<Value>, Vec<Value>) {
    let now = events_now(events, now_ms());
    let mine = now
        .iter()
        .filter(|e| own_event(e, me))
        .filter_map(|e| e.get("id").cloned())
        .collect();
    (now.iter().map(shown).collect(), mine)
}

// ---------- soundboard and room emoji
const BOARD_MAX: usize = 48;
const EMOJI_MAX: usize = 50;
const EMOJI_PIC_MAX: usize = 8192;
const ROOM_PIC_MAX: usize = 65536;

fn sound_url_ok(u: &str) -> bool {
    u.strip_prefix("https://www.myinstants.com/media/sounds/")
        .and_then(|r| r.strip_suffix(".mp3"))
        .is_some_and(|f| {
            (1..=200).contains(&f.len())
                && f.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'%' | b'-'))
        })
}

pub fn sound_of(s: &Value) -> Option<Value> {
    let name = plain(s.get("name"), 40);
    let url = s.get("url").and_then(Value::as_str).filter(|u| sound_url_ok(u))?;
    (!name.is_empty()).then(|| json!({"name": name, "url": url}))
}

pub fn board_change(board: &[Value], msg: &Value) -> Result<Vec<Value>, String> {
    let Some(sound) = sound_of(msg) else {
        return Err("That isn't a MyInstants sound.".into());
    };
    let has = board.iter().any(|s| s.get("url") == sound.get("url"));
    match str_of(msg.get("do")) {
        "remove" if has => Ok(board
            .iter()
            .filter(|s| s.get("url") != sound.get("url"))
            .cloned()
            .collect()),
        "remove" => Err("That sound isn't on the board.".into()),
        "add" if has => Err("It's already on the board.".into()),
        "add" if board.len() >= BOARD_MAX => Err(format!("The board holds {BOARD_MAX} sounds. Remove one first.")),
        "add" => Ok(board.iter().cloned().chain([sound]).collect()),
        _ => Err("Unknown soundboard change.".into()),
    }
}

pub fn emoji_of(e: &Value) -> Option<Value> {
    let name = e.get("name").and_then(Value::as_str).filter(|n| {
        (2..=32).contains(&n.len())
            && n.bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
    })?;
    let pic = e
        .get("pic")
        .and_then(Value::as_str)
        .filter(|p| pic_ok(p, EMOJI_PIC_MAX))?;
    Some(json!({"name": name, "pic": pic}))
}

/// A room's display name (#621): cleaned like other text, up to 40 characters; empty clears it.
pub fn room_name_change(msg: &Value) -> Result<String, String> {
    if !msg.get("name").is_some_and(Value::is_string) {
        return Err("A room name is up to 40 characters.".into());
    }
    Ok(plain(msg.get("name"), 40))
}

/// A room's picture (#622): a PNG or GIF data URL up to 64 KB; null removes it (empty).
pub fn room_pic_change(msg: &Value) -> Result<String, String> {
    match msg.get("pic") {
        Some(Value::Null) => Ok(String::new()),
        Some(Value::String(p)) if pic_ok(p, ROOM_PIC_MAX) => Ok(p.clone()),
        _ => Err("A room picture is a PNG or GIF up to 64 KB.".into()),
    }
}

/// A PNG's or GIF's own first bytes, as a data URL of at most `max` characters.
fn pic_ok(pic: &str, max: usize) -> bool {
    let Some(body) = pic
        .strip_prefix("data:image/png;base64,iVBORw0KGgo")
        .or_else(|| pic.strip_prefix("data:image/gif;base64,R0lGOD"))
    else {
        return false;
    };
    let t = body.trim_end_matches('=');
    js_len(pic) <= max
        && body.len() - t.len() <= 2
        && t.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'+' || c == b'/')
}

pub fn emoji_change(list: &[Value], msg: &Value, admin: bool) -> Result<Vec<Value>, String> {
    if !admin {
        return Err("Only room admins can change the room emoji.".into());
    }
    let name = plain(msg.get("name"), 32);
    let has = list
        .iter()
        .any(|e| e.get("name").and_then(Value::as_str) == Some(&name));
    match str_of(msg.get("do")) {
        "remove" if has => Ok(list
            .iter()
            .filter(|e| e.get("name").and_then(Value::as_str) != Some(&name))
            .cloned()
            .collect()),
        "remove" => Err(format!("There's no :{name}:.")),
        "add" => {
            let Some(e) = emoji_of(msg) else {
                return Err("A room emoji is a PNG or GIF up to 8 KB, named with 2–32 letters, numbers or _.".into());
            };
            if has {
                return Err(format!(":{name}: already exists."));
            }
            if list.len() >= EMOJI_MAX {
                return Err(format!("A room can have {EMOJI_MAX} emoji. Remove one first."));
            }
            Ok(list.iter().cloned().chain([e]).collect())
        }
        _ => Err("Unknown emoji change.".into()),
    }
}

// ---------- reads (#744)
const READS_MAX: usize = 100;
pub fn reads_of(x: Option<&Value>, ok: &dyn Fn(&str) -> bool, now: u64) -> Vec<(String, i64)> {
    let Some(o) = x.and_then(Value::as_object) else {
        return vec![];
    };
    o.iter()
        .take(READS_MAX)
        .filter_map(|(c, ts)| {
            let ts = int_of(Some(ts))?;
            (c.chars().count() <= 100 && ts > 0 && ts as u64 <= now + 60_000 && ok(c)).then(|| (c.clone(), ts))
        })
        .collect()
}
pub fn newer_reads(a: Option<&HashMap<String, i64>>, b: Vec<(String, i64)>) -> Vec<(String, i64)> {
    b.into_iter()
        .filter(|(c, ts)| *ts > a.and_then(|a| a.get(c)).copied().unwrap_or(0))
        .collect()
}

/// `searchHit`/`searchMatch` live in `text`.
pub fn lite_of(l: Option<&Value>, channels: &[String]) -> Option<HashMap<String, f64>> {
    let l = l?.as_object()?;
    let since = l.get("since").and_then(Value::as_object);
    Some(
        channels
            .iter()
            .map(|c| {
                (
                    c.clone(),
                    since
                        .and_then(|s| s.get(c))
                        .and_then(Value::as_f64)
                        .filter(|f| f.is_finite())
                        .unwrap_or(0.0),
                )
            })
            .collect(),
    )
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
