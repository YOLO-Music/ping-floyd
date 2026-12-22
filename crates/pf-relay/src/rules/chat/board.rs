//! The room's soundboard, emoji, name and picture.

use super::js_len;
use crate::rules::{plain, str_of};
use serde_json::{Value, json};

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
