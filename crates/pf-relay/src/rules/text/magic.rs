//! Magic words: their list, changes and what a message sets off.

#![allow(clippy::ref_option, clippy::many_single_char_names)]
use crate::rules::chat::reaction_ok;
use fancy_regex::{Regex, escape};
use serde_json::{Map, Value, json};
use std::collections::HashSet;
use std::sync::LazyLock;

use super::{MAGIC_MAX, TEXT_MAX, build, cap_utf16, ee_norm, js_len, squeeze, test};

// ---------- magic words (renderer/magic.ts, rules.ts)

/// A built-in magic word: its id and the whole-word pattern its words make.
pub struct MagicBuiltin {
    /// The marker id the clients animate.
    pub id: &'static str,
    /// Compiled pattern (`None` only if it failed to build: then it never matches).
    pub re: Option<Regex>,
}

pub const MAGIC_DEFS: &[(&str, &[&str])] = &[
    ("rain", &["rain", "rainy", "raining", "rainfall"]),
    ("storm", &["storm", "stormy", "thunder", "thunderstorm", "lightning"]),
    ("snow", &["snow", "snowy", "snowing", "snowflake", "snowfall"]),
    ("pizza", &["pizza"]),
    ("sun", &["sun", "sunny", "sunshine"]),
    ("rainbow", &["rainbow"]),
    ("fire", &["fire", "lit", "🔥"]),
    ("love", &["love", "luv", "❤️", "❤", "♥️", "😍", "🥰"]),
    ("party", &["party", "celebrate", "celebration", "🎉"]),
    ("birthday", &["happy birthday", "hbd", "birthday", "🎂"]),
    ("money", &["money", "cash", "moneys", "💸", "💰", "💵"]),
    ("ghost", &["boo", "ghost", "spooky", "👻"]),
    ("space", &["stars", "space", "starry", "galaxy", "🌌"]),
    ("bubbles", &["bubble", "bubbles", "bubbly", "🫧"]),
    ("earthquake", &["earthquake", "quake"]),
    ("disco", &["disco", "🪩"]),
    ("rocket", &["rocket", "launch", "🚀"]),
    ("boom", &["boom", "kaboom", "explode", "explosion", "💥"]),
    ("taco", &["taco", "🌮"]),
    ("donut", &["donut", "doughnut", "🍩"]),
    ("cookie", &["cookie", "cookies", "🍪"]),
    ("icecream", &["ice cream", "icecream", "🍦"]),
    ("coffee", &["coffee", "☕"]),
    ("cheers", &["cheers", "beer", "🍻"]),
    ("cat", &["meow", "cat", "kitty", "🐈"]),
    ("dog", &["woof", "dog", "doggo", "puppy", "🐕"]),
    ("bees", &["bee", "bees", "🐝"]),
    ("gg", &["gg", "ggs"]),
];

/// magic.ts `MAGIC`: the built-ins in order, each with its pattern (never inside another word, a space also `-` or none).
pub static MAGIC: LazyLock<Vec<MagicBuiltin>> = LazyLock::new(|| {
    MAGIC_DEFS
        .iter()
        .map(|(id, words)| {
            let alts: Vec<String> = words
                .iter()
                .map(|w| {
                    format!(
                        "{}(?:e?s)?",
                        w.split(' ').map(escape).collect::<Vec<_>>().join(r"[\s-]*")
                    )
                })
                .collect();
            MagicBuiltin {
                id,
                re: build(&format!(
                    r"(?i)(?<![\p{{L}}\p{{N}}])(?:{})(?![\p{{L}}\p{{N}}])",
                    alts.join("|")
                )),
            }
        })
        .collect()
});
/// magic.ts `MAGIC_STYLES`: key, label, line for a custom word's look.
pub const MAGIC_STYLES: [(&str, &str, &str); 8] = [
    ("rain", "Rain", "Falls from the top"),
    ("float", "Float", "Rises from the bottom"),
    ("burst", "Burst", "Explodes from the middle"),
    ("sweep", "Sweep", "Crosses the screen"),
    ("shake", "Shake", "The screen shakes"),
    ("flash", "Flash", "A flash, then everywhere"),
    ("stamp", "Stamp", "Big, in the middle"),
    ("walk", "Walk", "Along the bottom"),
];
/// magic.ts `MAGIC_SOUNDS`: key, label, line.
pub const MAGIC_SOUNDS: [(&str, &str, &str); 5] = [
    ("", "None", "Silent"),
    ("whoosh", "Whoosh", "A rush of air"),
    ("pop", "Pop", "A few pops"),
    ("chime", "Chime", "Bright bells"),
    ("drumroll", "Drum roll", "A roll and a hit"),
];

/// A room's custom magic word as kept.
#[derive(Debug, Clone, PartialEq)]
pub struct MagicWord {
    /// `ee_norm`ed, 2–40 characters.
    pub word: String,
    /// One of `MAGIC_STYLES`' keys.
    pub style: String,
    /// One to three emoji.
    pub emoji: Vec<String>,
    /// One of `MAGIC_SOUNDS`' keys ("" for none).
    pub sound: String,
    /// Whether it is switched on.
    pub on: bool,
}
impl MagicWord {
    /// The word as the stored/sent JSON `{ word, style, emoji, sound, on }`.
    pub fn to_json(&self) -> Value {
        json!({ "word": self.word, "style": self.style, "emoji": self.emoji, "sound": self.sound, "on": self.on })
    }
}
/// The room's magic settings: switched-off built-in ids and the custom words.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Magic {
    /// Built-in ids switched off.
    pub off: Vec<String>,
    /// Custom words, at most `MAGIC_MAX`.
    pub custom: Vec<MagicWord>,
}
impl Magic {
    /// `{ off, custom }` as JSON.
    pub fn to_json(&self) -> Value {
        json!({ "off": self.off, "custom": self.custom.iter().map(MagicWord::to_json).collect::<Vec<_>>() })
    }
}

fn magic_ids() -> impl Iterator<Item = &'static str> {
    MAGIC_DEFS.iter().map(|(id, _)| *id)
}
fn unique(it: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen = HashSet::new();
    it.into_iter().filter(|s| seen.insert(s.clone())).collect()
}

/// rules.ts `magicWordOf`: a custom word `{ word, style, emoji, sound?, on? }` as kept, or `None`. `on_override` forces
/// `on` (what `magicChange`'s save does with `{ ...msg, on: true }`).
pub fn magic_word_of(c: &Value, on_override: Option<bool>) -> Option<MagicWord> {
    let o = c.as_object()?;
    let word = match o.get("word").and_then(Value::as_str) {
        Some(w) if js_len(w) <= 200 => ee_norm(w),
        _ => String::new(),
    };
    let emoji: Vec<String> = match o.get("emoji").and_then(Value::as_array) {
        Some(a) if a.len() <= 3 && a.iter().all(|e| e.as_str().is_some_and(reaction_ok)) => {
            unique(a.iter().filter_map(|e| e.as_str().map(str::to_string)))
        }
        _ => Vec::new(),
    };
    let style = o
        .get("style")
        .and_then(Value::as_str)
        .filter(|s| MAGIC_STYLES.iter().any(|(k, ..)| k == s));
    let style = style?;
    if js_len(&squeeze(&word)) < 2 || js_len(&word) > 40 || emoji.is_empty() {
        return None;
    }
    let sound = o
        .get("sound")
        .and_then(Value::as_str)
        .filter(|s| MAGIC_SOUNDS.iter().any(|(k, ..)| k == s))
        .unwrap_or("");
    Some(MagicWord {
        word,
        style: style.to_string(),
        emoji,
        sound: sound.to_string(),
        on: on_override.unwrap_or_else(|| o.get("on") != Some(&Value::Bool(false))),
    })
}

/// rules.ts `magicOf`: a stored value (or `null`) as `magic_change` keeps it, junk dropped.
pub fn magic_parse(v: &Value) -> Magic {
    let off = match v.get("off").and_then(Value::as_array) {
        Some(a) => unique(
            a.iter()
                .filter_map(Value::as_str)
                .filter(|id| magic_ids().any(|m| m == *id))
                .map(str::to_string),
        ),
        None => Vec::new(),
    };
    let mut custom: Vec<MagicWord> = Vec::new();
    for c in v.get("custom").and_then(Value::as_array).into_iter().flatten() {
        if let Some(w) = magic_word_of(c, None)
            && custom.len() < MAGIC_MAX
            && !custom.iter().any(|x| x.word == w.word)
        {
            custom.push(w);
        }
    }
    Magic { off, custom }
}

/// rules.ts `magicChange` for `{ t: 'admin', do: 'magic', op, … }` (the caller has checked the admin): the new settings
/// or the error text. ops: toggle `{id | word, on}`, all `{on}`, save `{was?, word, style, emoji, sound}`, remove `{word}`.
pub fn magic_apply(cur: &Magic, msg: &Value) -> Result<Magic, String> {
    let on = msg.get("on") == Some(&Value::Bool(true));
    let named = |w: Option<&Value>| -> Option<usize> {
        let w = w?.as_str().filter(|w| js_len(w) <= 200)?;
        let n = ee_norm(w);
        cur.custom.iter().position(|c| c.word == n)
    };
    let op = msg.get("op").and_then(Value::as_str);
    let id = msg
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| magic_ids().any(|m| m == *id));
    if op == Some("all") {
        let off = if on {
            Vec::new()
        } else {
            magic_ids().map(str::to_string).collect()
        };
        return Ok(Magic {
            off,
            custom: cur.custom.iter().map(|c| MagicWord { on, ..c.clone() }).collect(),
        });
    }
    if let (Some("toggle"), Some(id)) = (op, id) {
        let off = if on {
            cur.off.iter().filter(|x| *x != id).cloned().collect()
        } else {
            unique(cur.off.iter().cloned().chain([id.to_string()]))
        };
        return Ok(Magic {
            off,
            custom: cur.custom.clone(),
        });
    }
    if op == Some("toggle") || op == Some("remove") {
        let Some(at) = named(msg.get("word")) else {
            return Err("That magic word is gone.".into());
        };
        let custom = if op == Some("remove") {
            cur.custom
                .iter()
                .enumerate()
                .filter(|(i, _)| *i != at)
                .map(|(_, c)| c.clone())
                .collect()
        } else {
            cur.custom
                .iter()
                .enumerate()
                .map(|(i, c)| {
                    if i == at {
                        MagicWord { on, ..c.clone() }
                    } else {
                        c.clone()
                    }
                })
                .collect()
        };
        return Ok(Magic {
            off: cur.off.clone(),
            custom,
        });
    }
    if op != Some("save") {
        return Err("Unknown magic word change.".into());
    }
    let Some(w) = magic_word_of(msg, Some(true)) else {
        return Err("A magic word is 2–40 letters, numbers and spaces, with a style and one to three emoji.".into());
    };
    let was = msg.get("was");
    let old = if was.is_none() { None } else { named(was) };
    if was.is_some() && old.is_none() {
        return Err("That magic word is gone.".into());
    }
    if cur
        .custom
        .iter()
        .enumerate()
        .any(|(i, c)| c.word == w.word && Some(i) != old)
    {
        return Err(format!("\"{}\" is already a magic word.", w.word));
    }
    if old.is_none() && cur.custom.len() >= MAGIC_MAX {
        return Err(format!("A room can have {MAGIC_MAX} magic words. Delete one first."));
    }
    let custom = match old {
        Some(at) => cur
            .custom
            .iter()
            .enumerate()
            .map(|(i, c)| {
                if i == at {
                    MagicWord { on: c.on, ..w.clone() }
                } else {
                    c.clone()
                }
            })
            .collect(),
        None => cur.custom.iter().cloned().chain([w]).collect(),
    };
    Ok(Magic {
        off: cur.off.clone(),
        custom,
    })
}

/// rules.ts `magicFx`: the markers a new chat message (as typed) sets off, at most 3, the room's own words first:
/// `{ style, emoji, sound? }` for a custom word, `{ id }` for a built-in. Never the words.
pub fn magic_markers(text: &str, magic: &Magic) -> Vec<Value> {
    let text = cap_utf16(text, TEXT_MAX);
    let mut out: Vec<Value> = Vec::new();
    if magic.custom.iter().any(|c| c.on) {
        let t = format!(" {} ", squeeze(&ee_norm(text)));
        for c in magic
            .custom
            .iter()
            .filter(|c| c.on && t.contains(&format!(" {} ", squeeze(&c.word))))
        {
            let mut m = Map::new();
            m.insert("style".into(), json!(c.style));
            m.insert("emoji".into(), json!(c.emoji));
            if !c.sound.is_empty() {
                m.insert("sound".into(), json!(c.sound));
            }
            out.push(Value::Object(m));
        }
    }
    for m in MAGIC.iter() {
        if out.len() < 3 && !magic.off.iter().any(|o| o == m.id) && test(&m.re, text) {
            out.push(json!({ "id": m.id }));
        }
    }
    out.truncate(3);
    out
}

/// rules.ts `magicOf`: a stored value (or none) as the room keeps it, `{ off, custom }`, junk dropped.
pub fn magic_of(v: Option<&Value>) -> Value {
    magic_parse(v.unwrap_or(&Value::Null)).to_json()
}
/// rules.ts `magicChange`: the room's `{ off, custom }` after an admin's change, or the error text (reply `{ magic }`).
pub fn magic_change(cur: &Value, msg: &Value) -> Result<Value, String> {
    magic_apply(&magic_parse(cur), msg).map(|m| m.to_json())
}
/// rules.ts `magicFx`: the markers (≤ 3) a new chat message's text sets off; none unless `text` is a string.
pub fn magic_fx(text: Option<&Value>, magic: &Value) -> Vec<Value> {
    text.and_then(Value::as_str)
        .map_or_else(Vec::new, |t| magic_markers(t, &magic_parse(magic)))
}
