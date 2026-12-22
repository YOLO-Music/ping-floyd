//! Room stickers (#623): `shared/stickers.ts` in Rust.
use base64::Engine as _;
use serde_json::Value;

use super::plain;

pub const STICKER_MAX: usize = 30;
const STICKER_BYTES: usize = 256 * 1024;
const SIDE: u32 = 320;

/// A PNG's, GIF's or WebP's own width and height, from its header bytes.
fn size_of(kind: &str, b: &[u8]) -> Option<(u32, u32)> {
    let at = |i: usize, n: usize| {
        b.get(i..i + n)
            .map(|s| s.iter().rev().fold(0u32, |v, &c| v << 8 | u32::from(c)))
    };
    let be = |i: usize| {
        b.get(i..i + 4)
            .map(|s| s.iter().fold(0u32, |v, &c| v << 8 | u32::from(c)))
    };
    if b.len() < 30 {
        return None;
    }
    match kind {
        "png" if b.starts_with(b"\x89PNG\r\n\x1a\n") && b.get(12..16) == Some(b"IHDR") => Some((be(16)?, be(20)?)),
        "gif" if b.starts_with(b"GIF89a") || b.starts_with(b"GIF87a") => Some((at(6, 2)?, at(8, 2)?)),
        "webp" if b.starts_with(b"RIFF") && b.get(8..12) == Some(b"WEBP") => match b.get(12..16)? {
            b"VP8X" => Some((at(24, 3)? + 1, at(27, 3)? + 1)),
            b"VP8L" if b.get(20) == Some(&b'/') => {
                let v = at(21, 4)?;
                Some(((v & 0x3fff) + 1, (v >> 14 & 0x3fff) + 1))
            }
            b"VP8 " => Some((at(26, 2)? & 0x3fff, at(28, 2)? & 0x3fff)),
            _ => None,
        },
        _ => None,
    }
}

/// A sticker's picture as a room takes it: a PNG, GIF or WebP data URL, at most 320 px a side and 256 KB.
pub fn sticker_pic(pic: &str) -> Option<&str> {
    let (kind, data) = pic.strip_prefix("data:image/")?.split_once(";base64,")?;
    if data.len() > STICKER_BYTES.div_ceil(3) * 4 {
        return None;
    }
    let bytes = base64::engine::general_purpose::STANDARD.decode(data).ok()?;
    let (w, h) = size_of(kind, &bytes)?;
    (bytes.len() <= STICKER_BYTES && (1..=SIDE).contains(&w) && (1..=SIDE).contains(&h)).then_some(pic)
}

/// A stored sticker `{ name, pic }`, checked again.
pub fn sticker_of(v: &Value) -> Option<(String, String)> {
    let name = v.get("name")?.as_str().filter(|n| name_ok(n))?;
    let pic = sticker_pic(v.get("pic")?.as_str()?)?;
    Some((name.into(), pic.into()))
}

fn name_ok(n: &str) -> bool {
    (2..=32).contains(&n.len())
        && n.bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
}

/// A whole message that is a sticker: `[sticker: name]` (baby talk leaves it alone).
pub fn is_sticker_text(text: &str) -> bool {
    text.strip_prefix("[sticker: ")
        .and_then(|t| t.strip_suffix(']'))
        .is_some_and(name_ok)
}

/// `{t:'sticker', do:'add'|'remove', name, pic?}` by an admin: the new list, or what to tell them.
pub fn sticker_change(list: &[(String, String)], msg: &Value, admin: bool) -> Result<Vec<(String, String)>, String> {
    if !admin {
        return Err("Only room admins can change the room stickers.".into());
    }
    let name = plain(msg.get("name"), 32);
    let has = list.iter().any(|(n, _)| *n == name);
    match msg.get("do").and_then(Value::as_str) {
        Some("remove") if has => Ok(list.iter().filter(|(n, _)| *n != name).cloned().collect()),
        Some("remove") => Err(format!("There's no sticker {name}.")),
        Some("add") => {
            let pic = msg.get("pic").and_then(Value::as_str).and_then(sticker_pic);
            let Some(pic) = pic.filter(|_| name_ok(&name)) else {
                return Err(
                    "A sticker is a PNG, WebP or GIF up to 320 px and 256 KB, named with 2–32 letters, numbers or _."
                        .into(),
                );
            };
            if has {
                return Err(format!("The sticker {name} already exists."));
            }
            if list.len() >= STICKER_MAX {
                return Err(format!("A room can have {STICKER_MAX} stickers. Remove one first."));
            }
            Ok(list.iter().cloned().chain([(name, pic.to_string())]).collect())
        }
        _ => Err("Unknown sticker change.".into()),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn pic(kind: &str, bytes: &[u8]) -> String {
        format!(
            "data:image/{kind};base64,{}",
            base64::engine::general_purpose::STANDARD.encode(bytes)
        )
    }

    #[test]
    fn each_kind_is_measured_and_a_room_takes_30() {
        let mut gif = b"GIF89a\x40\x01\x40\x01".to_vec(); // 320 x 320
        gif.resize(40, 0);
        assert!(sticker_pic(&pic("gif", &gif)).is_some());
        assert!(sticker_pic(&pic("png", &gif)).is_none(), "not what it says");
        gif[6] = 0x41; // 321
        assert!(sticker_pic(&pic("gif", &gif)).is_none());
        let mut webp = b"RIFF\0\0\0\0WEBPVP8X\x0a\0\0\0\0\0\0\0\x3f\x01\0\x3f\x01\0".to_vec();
        assert!(sticker_pic(&pic("webp", &webp)).is_some());
        webp[24] = 0x40; // 321
        assert!(sticker_pic(&pic("webp", &webp)).is_none());
        webp.splice(12.., b"VP8L\0\0\0\0/\x3f\xc1\x4f\0".iter().copied()); // lossless, 320 x 320
        webp.resize(40, 0);
        assert!(sticker_pic(&pic("webp", &webp)).is_some());
        gif[6] = 0x40;
        let full: Vec<_> = (0..30).map(|i| (format!("s{i}"), String::new())).collect();
        let add = json!({"do": "add", "name": "one", "pic": pic("gif", &gif)});
        assert!(sticker_change(&full, &add, true).is_err_and(|e| e.contains("30 stickers")));
        assert!(is_sticker_text("[sticker: a_1]") && !is_sticker_text("[sticker: a_1] hi"));
    }
}
