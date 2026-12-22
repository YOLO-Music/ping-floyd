//! Riffs and files shared in chat.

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
use crate::rules::Who;
use fancy_regex::Regex;
use serde_json::{Value, json};

use std::sync::OnceLock;

use super::{
    CHAT_FILE_MAX, JamCaps, PIC_MAX, RIFF_FILE_MAX, RIFF_PEAKS, RIFF_SECONDS, TEXT_MAX, by_key_into, copy_key, del,
    err, fnum, is_int, jam_num, jam_room, js_round, mb, notes_val, numv, set, set_opt, truthy,
};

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
