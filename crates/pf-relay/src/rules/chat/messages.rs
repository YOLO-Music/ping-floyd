//! A chat message: made, changed, forwarded and shown.

use super::{MAX_PINS, Obj, REACTION_KINDS, TEXT_MAX, int_of, js_len, now_ms, ok_id, preview, slice_chars, truthy};
use crate::rules::{Who, my_key, plain, put_by_key, str_of, text};
use serde_json::{Value, json};

/// The room's baby-talk context while `/babytalk` is on.
pub struct Baby {
    pub names: Vec<String>,
    pub ee: Vec<String>,
}

/// `replyOf`.
fn reply_of(r: Option<&Value>, o: &mut Obj) {
    if let Some(r) = r.and_then(Value::as_object)
        && let Some(id) = ok_id(r.get("id")).and_then(|i| u32::try_from(i).ok())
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
        (None, Some(b)) if !super::is_sticker_text(&raw) => text::baby_talk(&raw, &b.names, &b.ee),
        (None, _) => raw,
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
            let body = baby
                .filter(|_| !super::is_sticker_text(&cut))
                .map_or(cut.clone(), |b| text::baby_talk(&cut, &b.names, &b.ee));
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
