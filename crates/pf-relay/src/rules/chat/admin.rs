//! Channels, topics and who may do what to them.

use super::{MAX_CHANNELS, MAX_VOICE, Obj, slice_chars};
use crate::rules::{Who, plain, str_of};
use serde_json::Value;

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
