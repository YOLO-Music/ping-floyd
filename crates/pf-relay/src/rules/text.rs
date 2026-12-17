//! Chat-text rules of `shared/rules.ts` (with `renderer/beth.ts` and `renderer/magic.ts`): `/ee`, magic words, baby
//! talk, message search and polls. Inputs are untrusted JSON `Value`s: a field of the wrong type is junk, never a panic.
//!
//! JS regexes run through `fancy-regex` (lookaround, `\p{L}`); indexes are byte offsets and only ever slice the same
//! string. A regex that fails to build or hits its backtrack limit counts as "no match". `\b`/`\w` are ASCII as in JS (lookarounds: fancy-regex has no `(?-u:\b)`).
//! shortcut: `eeNorm`'s NFKC is only ASCII-exact plus full-width forms (no `unicode-normalization` dependency here);
//! upgrade by swapping [`nfkc`] when that crate is added.
#![allow(clippy::ref_option, clippy::many_single_char_names)]
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use fancy_regex::{Regex, RegexBuilder, escape};
use serde_json::{Map, Value, json};

use super::chat::reaction_ok;
use super::{plain, str_of};

/// Characters in a chat message (rules.ts `TEXT_MAX`), counted in UTF-16 units like JS `length`.
pub const TEXT_MAX: usize = 4000;
/// Phrases in a room's `/ee` list.
pub const EE_MAX: usize = 20;
/// Custom magic words in a room.
pub const MAGIC_MAX: usize = 50;
/// Results a message search returns.
pub const SEARCH_MAX: usize = 50;
/// Searches per address per minute.
pub const SEARCH_PER_MINUTE: u32 = 10;
/// What a message search may filter on with `has:`.
pub const SEARCH_HAS: [&str; 4] = ["link", "file", "image", "riff"];
/// Poll limits (rules.ts `POLL`): options, option length, question length, voters, longest poll in hours.
pub const POLL_OPTIONS: usize = 10;
/// Longest poll option, in characters.
pub const POLL_OPTION_MAX: usize = 80;
/// Longest poll question, in characters.
pub const POLL_QUESTION_MAX: usize = 200;
/// Voters a poll keeps.
pub const POLL_VOTERS: usize = 100;
/// Longest poll, in hours.
pub const POLL_MAX_HOURS: f64 = 168.0;

// ---------- regex plumbing

fn build(p: &str) -> Option<Regex> {
    RegexBuilder::new(p).backtrack_limit(500_000).build().ok()
}
macro_rules! re {
    ($name:ident, $pat:expr) => {
        static $name: LazyLock<Option<Regex>> = LazyLock::new(|| build($pat));
    };
}
fn test(re: &Option<Regex>, s: &str) -> bool {
    re.as_ref().is_some_and(|r| r.is_match(s).unwrap_or(false))
}
fn spans(re: &Option<Regex>, s: &str) -> Vec<(usize, usize)> {
    let Some(r) = re.as_ref() else { return Vec::new() };
    r.find_iter(s)
        .map_while(Result::ok)
        .map(|m| (m.start(), m.end()))
        .collect()
}
fn slice(s: &str, a: usize, b: usize) -> &str {
    s.get(a..b).unwrap_or("")
}
/// JS `string.length`: UTF-16 units.
fn js_len(s: &str) -> usize {
    s.encode_utf16().count()
}
/// JS `String.prototype.trim` (not Rust's: U+0085 is not JS whitespace, U+FEFF is).
fn js_trim(s: &str) -> &str {
    s.trim_matches(|c: char| (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}')
}
/// `s.slice(0, n)` in UTF-16 units; a pair cut in half is dropped.
fn cap_utf16(s: &str, n: usize) -> &str {
    let mut units = 0;
    for (i, c) in s.char_indices() {
        units += c.len_utf16();
        if units > n {
            return slice(s, 0, i);
        }
    }
    s
}
fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0 && !f.is_nan()),
        Some(Value::String(s)) => !s.is_empty(),
        Some(_) => true,
    }
}

// ---------- /ee and beth.ts

/// beth.ts `BETH` (flag `i`), `\b` as an ASCII word boundary.
pub const BETH: &str = r"(?<![0-9A-Za-z_])beth(?:['’]?s|\s+i[sz]|\s*=)?(?:\s+(?:so+|very|totally|super|really|hella|mega|extremely))*\s*(?<=[\s=])ga+y+(?![0-9A-Za-z_])|(?<![0-9A-Za-z_])ga+y+\s+beth(?![0-9A-Za-z_])";
/// beth.ts `CHOCO` (flag `i`): "chocolate milk" and baby talk's "choccy miwkies".
pub const CHOCO: &str =
    r"(?<![0-9A-Za-z_])choco(?:late)?[\s-]*milk(?![0-9A-Za-z_])|(?<![0-9A-Za-z_])choccy[\s-]*miwkies(?![0-9A-Za-z_])";

/// NFKC for [`ee_norm`]: full-width ASCII and the ideographic space only (see the module note).
fn nfkc(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '\u{ff01}'..='\u{ff5e}' => char::from_u32(u32::from(c) - 0xfee0).unwrap_or(c),
            '\u{3000}' | '\u{a0}' => ' ',
            _ => c,
        })
        .collect()
}
re!(NOT_LN, r"[^\p{L}\p{N}]+");

/// beth.ts `eeNorm`: lower case, no apostrophes, anything but letters and digits a single space, trimmed.
pub fn ee_norm(s: &str) -> String {
    let lower: String = nfkc(s)
        .to_lowercase()
        .chars()
        .filter(|c| *c != '\'' && *c != '’')
        .collect();
    let spaced = match NOT_LN.as_ref() {
        Some(r) => r.replace_all(&lower, " ").into_owned(),
        None => lower,
    };
    spaced.trim().to_string()
}

/// beth.ts `squeeze`: a run of one character becomes one (`/(.)\1+/gu`; `.` skips line terminators).
pub fn squeeze(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev: Option<char> = None;
    for c in s.chars() {
        if prev == Some(c) && !matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}') {
            continue;
        }
        out.push(c);
        prev = Some(c);
    }
    out
}

/// rules.ts `eeChange` for `{ t: 'admin', do: 'ee', op, phrase }` on the room's list: the new list and what the admin
/// is told, or the error text.
pub fn ee_change(list: &[String], msg: &Value) -> Result<(Vec<String>, String), String> {
    let op = msg.get("op").and_then(Value::as_str);
    if op != Some("add") && op != Some("remove") {
        return Err("Unknown command.".into());
    }
    let p = match msg.get("phrase").and_then(Value::as_str) {
        Some(s) if js_len(s) <= 200 => ee_norm(s),
        _ => String::new(),
    };
    if js_len(&squeeze(&p)) < 2 || js_len(&p) > 60 {
        return Err("A phrase is 2–60 letters, numbers and spaces.".into());
    }
    let has = list.contains(&p);
    if op == Some("remove") {
        return if has {
            Ok((
                list.iter().filter(|x| **x != p).cloned().collect(),
                format!("Removed \"{p}\"."),
            ))
        } else {
            Err(format!("\"{p}\" isn't on the list."))
        };
    }
    if has {
        return Err(format!("\"{p}\" is already on the list."));
    }
    if list.len() >= EE_MAX {
        return Err(format!("A room can have {EE_MAX} phrases. Remove one first."));
    }
    let mut next = list.to_vec();
    next.push(p.clone());
    Ok((next, format!("Added \"{p}\".")))
}

/// rules.ts `eeOf`: a stored list's phrases as `ee_change` keeps them, junk dropped.
pub fn ee_of(list: Option<&Value>) -> Vec<String> {
    let Some(a) = list.and_then(Value::as_array) else {
        return Vec::new();
    };
    a.iter()
        .filter_map(Value::as_str)
        .filter(|p| (2..=60).contains(&js_len(p)) && ee_norm(p) == *p)
        .take(EE_MAX)
        .map(str::to_string)
        .collect()
}

// ---------- magic words (renderer/magic.ts, rules.ts)

/// A built-in magic word: its id and the whole-word pattern its words make.
pub struct MagicBuiltin {
    /// The marker id the clients animate.
    pub id: &'static str,
    /// Compiled pattern (`None` only if it failed to build: then it never matches).
    pub re: Option<Regex>,
}

const MAGIC_DEFS: &[(&str, &[&str])] = &[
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

// ---------- search

/// A validated message search: `q` (may be empty when a filter is there) and the optional filters.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SearchSpec {
    /// The text to look for.
    pub q: String,
    /// A sender's name.
    pub from: Option<String>,
    /// A channel.
    pub in_channel: Option<String>,
    /// One of `SEARCH_HAS`.
    pub has: Option<String>,
    /// Exclusive upper bound, ms.
    pub before: Option<i64>,
    /// Exclusive lower bound, ms.
    pub after: Option<i64>,
}
impl SearchSpec {
    /// `{ q, from?, in?, has?, before?, after? }` as JSON.
    pub fn to_json(&self) -> Value {
        let mut m = Map::new();
        m.insert("q".into(), json!(self.q));
        if let Some(v) = &self.from {
            m.insert("from".into(), json!(v));
        }
        if let Some(v) = &self.in_channel {
            m.insert("in".into(), json!(v));
        }
        if let Some(v) = &self.has {
            m.insert("has".into(), json!(v));
        }
        if let Some(v) = self.before {
            m.insert("before".into(), json!(v));
        }
        if let Some(v) = self.after {
            m.insert("after".into(), json!(v));
        }
        Value::Object(m)
    }
}

/// rules.ts `searchQuery`: the query (cleaned, ≤ 100 characters), or `None` when under 2.
pub fn search_query(q: Option<&Value>) -> Option<String> {
    let s = plain(q, 100);
    (js_len(&s) >= 2).then_some(s)
}

/// rules.ts `searchSpec`: a whole `{ t: 'search', q, from?, in?, has?, before?, after? }` message validated, or `None`.
pub fn search_spec(msg: &Value) -> Option<Value> {
    spec_of_msg(msg).map(|s| s.to_json())
}
fn spec_of_msg(msg: &Value) -> Option<SearchSpec> {
    let q = search_query(msg.get("q")).unwrap_or_default();
    let name = |k: &str, n: usize| {
        msg.get(k)
            .and_then(Value::as_str)
            .filter(|v| !js_trim(v).is_empty() && js_len(v) <= n)
            .map(|v| js_trim(v).to_string())
    };
    let ts = |k: &str| {
        msg.get(k)
            .and_then(Value::as_f64)
            .filter(|v| (0.0..8.64e15).contains(v))
            .map(|v| v.floor() as i64)
    };
    let spec = SearchSpec {
        q,
        from: name("from", 40),
        in_channel: name("in", 50),
        has: msg
            .get("has")
            .and_then(Value::as_str)
            .filter(|h| SEARCH_HAS.contains(h))
            .map(str::to_string),
        before: ts("before"),
        after: ts("after"),
    };
    let any = spec.from.is_some()
        || spec.in_channel.is_some()
        || spec.has.is_some()
        || spec.before.is_some()
        || spec.after.is_some();
    (!spec.q.is_empty() || any).then_some(spec)
}

re!(LINK, r"(?i)https?://");
re!(IMAGE_EXT, r"(?i)\.(?:png|jpe?g|gif|webp|avif)");

/// rules.ts `searchMatch`: whether stored message `e` passes a spec made by [`search_spec`].
pub fn search_match(spec: &Value, e: &Value) -> bool {
    let n = |k: &str| spec.get(k).and_then(Value::as_str).map(str::to_string);
    let t = |k: &str| spec.get(k).and_then(Value::as_i64);
    let s = SearchSpec {
        q: n("q").unwrap_or_default(),
        from: n("from"),
        in_channel: n("in"),
        has: n("has"),
        before: t("before"),
        after: t("after"),
    };
    spec_match(&s, e)
}
fn spec_match(s: &SearchSpec, e: &Value) -> bool {
    if truthy(e.get("deleted")) {
        return false;
    }
    let Some(text) = e.get("text").and_then(Value::as_str) else {
        return false;
    };
    let ts = e.get("ts").and_then(Value::as_f64);
    let same = |want: &Option<String>, have: Option<&Value>| {
        want.as_ref().is_none_or(|w| {
            have.and_then(Value::as_str)
                .is_some_and(|h| h.to_lowercase() == w.to_lowercase())
        })
    };
    (s.q.is_empty() || text.to_lowercase().contains(&s.q.to_lowercase()))
        && same(&s.from, e.get("name"))
        && same(&s.in_channel, e.get("channel"))
        && s.before
            .filter(|b| *b != 0)
            .is_none_or(|b| ts.is_some_and(|t| t < b as f64))
        && s.after
            .filter(|a| *a != 0)
            .is_none_or(|a| ts.is_some_and(|t| t > a as f64))
        && match s.has.as_deref() {
            None => true,
            Some("link") => test(&LINK, text),
            Some("file") => text.contains("[file:"),
            Some("image") => truthy(e.get("image")) || test(&IMAGE_EXT, text),
            Some("riff") => truthy(e.get("riff")),
            Some(_) => false,
        }
}

/// rules.ts `searchHit`: `{ channel, name, text, ts }` of a stored message (no picture: results stay small).
pub fn search_hit(e: &Value) -> Value {
    let mut m = Map::new();
    for k in ["channel", "name", "text", "ts"] {
        if let Some(v) = e.get(k) {
            m.insert(k.into(), v.clone());
        }
    }
    Value::Object(m)
}

// ---------- polls

/// A poll as a chat message carries it (`votes` starts empty).
#[derive(Debug, Clone, PartialEq)]
pub struct Poll {
    /// The question.
    pub question: String,
    /// 2–10 options.
    pub options: Vec<String>,
    /// When voting closes (ms), if it does.
    pub ends: Option<i64>,
}
impl Poll {
    /// `{ question, options, votes: {}, ends? }` as JSON.
    pub fn to_json(&self) -> Value {
        let mut m = Map::new();
        m.insert("question".into(), json!(self.question));
        m.insert("options".into(), json!(self.options));
        m.insert("votes".into(), json!({}));
        if let Some(e) = self.ends {
            m.insert("ends".into(), json!(e));
        }
        Value::Object(m)
    }
}

/// rules.ts `jamNum` (local copy): a finite JSON number clamped to `lo..=hi`, else `None`.
fn jam_num(v: Option<&Value>, lo: f64, hi: f64) -> Option<f64> {
    v.and_then(Value::as_f64).map(|v| v.max(lo).min(hi))
}

/// rules.ts `pollOf`: what the app sends `{ question, options, hours? }` as a [`Poll`], or `None` when it isn't a poll.
/// `text` is the message's own text (the question when none is given); `now_ms` is `Date.now()`.
pub fn poll_of(p: Option<&Value>, text: Option<&Value>) -> Option<Value> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(0));
    poll_build(p?, text, now).map(|p| p.to_json())
}
fn poll_build(p: &Value, text: Option<&Value>, now_ms: i64) -> Option<Poll> {
    let opts = p.get("options")?.as_array()?;
    let question = plain(p.get("question").filter(|q| !q.is_null()).or(text), POLL_QUESTION_MAX);
    let options: Vec<String> = opts
        .iter()
        .take(POLL_OPTIONS)
        .map(|o| plain(Some(o), POLL_OPTION_MAX))
        .collect();
    if question.is_empty() || options.len() < 2 || options.iter().any(String::is_empty) {
        return None;
    }
    let hours = jam_num(p.get("hours"), 0.0, POLL_MAX_HOURS).unwrap_or(0.0);
    #[allow(clippy::cast_possible_truncation)]
    let ends = (hours > 0.0).then(|| now_ms + (hours * 3_600_000.0).round() as i64);
    Some(Poll {
        question,
        options,
        ends,
    })
}

/// rules.ts `pollText`: what older apps show for a poll.
pub fn poll_text(p: &Value) -> String {
    let lines: Vec<String> = p
        .get("options")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(i, o)| format!("{}. {}", i + 1, o.as_str().unwrap_or("")))
        .collect();
    format!("📊 {}\n{}", str_of(p.get("question")), lines.join("\n"))
}

// ---------- baby talk (#683, #718)

/// rules.ts `babySeed`: a new seed each time baby talk is turned on.
pub fn baby_seed() -> u64 {
    1 + rand::random_range(0..0x7fff_fffe_u64)
}
/// rules.ts `babySeedOf`: the stored setting (`true`: before #718) as a seed; 0 is off.
pub fn baby_seed_of(v: Option<&Value>) -> u64 {
    match v {
        Some(Value::Bool(true)) => 1,
        Some(Value::Number(n)) => n
            .as_u64()
            .or_else(|| {
                n.as_f64()
                    .filter(|f| f.fract() == 0.0 && *f > 0.0 && *f < 9e15)
                    .map(|f| f as u64)
            })
            .unwrap_or(0),
        _ => 0,
    }
}
/// rules.ts `babyNotice`: the notice when an admin turns baby talk on or off.
pub fn baby_notice(name: &str, on: bool) -> String {
    format!("🍼 {name} turned {} baby talk.", if on { "on" } else { "off" })
}

re!(BABY_KEEP, &format!("(?i){}", BABY_KEEP_SRC.as_str()));
re!(CHOCO_TYPED, r"(?i)^choco(?:late)?[\s-]*milk$");
re!(LETTER, r"\p{L}");
re!(LETTERS, r"\p{L}+");
re!(LOWER, r"\p{Ll}");
re!(UPPER_START, r"^\p{Lu}");
re!(FILE_TAG_END, r"\[file:[0-9A-Za-z_-]+\]\s*$");
re!(
    WORD,
    r"(?i)thank you(?!\p{L})|(?<![0-9A-Za-z_])I(?: am|['’]m)(?!\p{L})|\p{L}+"
);
re!(WORD_PHRASE, r"(?i)^(?:thank you|i(?: am|['’]m))$");
re!(STUTTER, r"(?i)^[bcdgkmnpst]\p{L}{3}");
re!(MY_NEXT, r"(?i)^\s+(?!(?:little|widdle)(?!\p{L}))\p{L}");
re!(SENTENCE_MID, r"(\p{L})([.!?]+(?=\s|$))");
re!(SENTENCE_LAST, r"(\p{L})([.!?]+(?=\s|$)|$)");
re!(TAIL_END, r"([.!?]*)(\s*)$");
re!(
    BABY_AGAIN,
    &format!(
        r"(?i){}|\s(?:uwu|owo|>w<|🍼|👶|🧸)(?=[.!?]*(?:\s|$))",
        BABY_SAYS
            .iter()
            .map(|s| s.replace('*', r"\*"))
            .collect::<Vec<_>>()
            .join("|")
    )
);

/// Words a baby says instead (one of them, by the seed); each counts toward the third of a message's words.
const BABY_SWAPS: &[(&str, &[&str])] = &[
    ("hello", &["hewwo"]),
    ("hi", &["hewwo"]),
    ("hey", &["hewwo"]),
    ("you", &["you-wou"]),
    ("little", &["widdle"]),
    ("cute", &["cutie-wootie"]),
    ("love", &["wuv"]),
    ("yes", &["yesh"]),
    ("yeah", &["yesh"]),
    ("no", &["no-no"]),
    ("mom", &["mama"]),
    ("mother", &["mama"]),
    ("mum", &["mama"]),
    ("dad", &["dada"]),
    ("father", &["dada"]),
    ("food", &["num-nums"]),
    ("eat", &["nom"]),
    ("sleep", &["sleepy-weepy"]),
    ("tired", &["sweepy"]),
    ("hungry", &["hungwy"]),
    ("scared", &["scawed"]),
    ("stomach", &["tummy"]),
    ("belly", &["tummy"]),
    ("dog", &["doggo", "puppers"]),
    ("cat", &["kitty"]),
    ("bottle", &["ba-ba"]),
    ("blanket", &["bankie"]),
    ("diaper", &["nappy"]),
    ("friend", &["fwiend"]),
    ("friends", &["fwiends"]),
    ("guitar", &["geetaw"]),
    ("drums", &["bang-bangs"]),
    ("song", &["songy-wongy"]),
    ("mixer", &["mixy-wixy"]),
    ("record", &["wecowd"]),
    ("milk", &["miwkies"]),
    ("snack", &["snackie"]),
    ("snacks", &["snackies"]),
    ("water", &["wa-wa"]),
    ("bed", &["beddy-bye"]),
    ("toy", &["toysie"]),
    ("bath", &["baffy"]),
    ("play", &["pway-pway"]),
    ("thanks", &["fankies"]),
    ("please", &["pwease-pwease"]),
    ("sorry", &["sowwy-wowwy"]),
    ("bad", &["naughty"]),
    ("good", &["goodie-goodie"]),
    ("big", &["biggie"]),
    ("fun", &["funsies"]),
    ("nothing", &["nuffin"]),
];
/// How a baby says these: free, like r/l → w.
const BABY_SOUNDS: &[(&str, &str)] = &[
    ("the", "da"),
    ("this", "dis"),
    ("that", "dat"),
    ("these", "dese"),
    ("those", "dose"),
    ("with", "wif"),
    ("think", "fink"),
    ("thing", "fing"),
    ("things", "fings"),
    ("mouth", "mouf"),
];
const BABY_SAYS: [&str; 8] = [
    "*giggles*",
    "*hic*",
    "*sucks thumb*",
    "*dwools*",
    "goo goo ga ga",
    "*bwows waspbewwy*",
    "waaah",
    "*cwaps hands*",
];
const BABY_TAILS: [&str; 7] = [" uwu", " owo", " >w<", " 🍼", " 👶", " 🧸", ""];

fn swap_of(lw: &str) -> Option<&'static [&'static str]> {
    BABY_SWAPS.iter().find(|(k, _)| *k == lw).map(|(_, v)| *v)
}
fn sound_of(lw: &str) -> Option<&'static str> {
    BABY_SOUNDS.iter().find(|(k, _)| *k == lw).map(|(_, v)| *v)
}
/// Baby talk's own words stay as they are when converted again.
static BABY_DONE: LazyLock<HashSet<String>> = LazyLock::new(|| {
    let mut vals: Vec<&str> = BABY_SWAPS.iter().flat_map(|(_, v)| v.iter().copied()).collect();
    vals.extend(BABY_SOUNDS.iter().map(|(_, v)| *v));
    vals.extend(BABY_SAYS);
    vals.push("fank yew me is choccy miwkies");
    vals.iter()
        .flat_map(|v| {
            spans(&LETTERS, v)
                .into_iter()
                .map(|(a, b)| slice(v, a, b).to_string())
                .collect::<Vec<_>>()
        })
        .filter(|x| swap_of(x).is_none() && sound_of(x).is_none())
        .collect()
});

fn baby_mix(h: u32, k: u32) -> u32 {
    let mut h = (h ^ k.wrapping_add(1).wrapping_mul(0x9e37_79b1)).wrapping_mul(0x85eb_ca6b);
    h = (h ^ (h >> 13)).wrapping_mul(0xc2b2_ae35);
    h ^ (h >> 16)
}
fn baby_hash(s: &str) -> u32 {
    s.chars()
        .fold(2_166_136_261_u32, |h, c| (h ^ u32::from(c)).wrapping_mul(16_777_619))
}

/// Matches the case of `w` onto baby word `out`.
fn fit(w: &str, out: &str, caps: bool) -> String {
    if caps || (js_len(w) > 1 && w == w.to_uppercase()) {
        out.to_uppercase()
    } else if test(&UPPER_START, w) {
        let mut cs = out.chars();
        cs.next()
            .map_or_else(String::new, |f| f.to_uppercase().chain(cs).collect())
    } else {
        out.to_string()
    }
}
/// A word's free sounds: th → d, r/l → w.
fn sound(w: &str, caps: bool) -> String {
    let lw = w.to_lowercase();
    if BABY_DONE.contains(&lw) {
        return w.to_string();
    }
    if let Some(s) = sound_of(&lw) {
        return fit(w, s, caps);
    }
    let mut cs: Vec<char> = w.chars().collect();
    if cs.len() >= 2 && matches!(cs[0], 't' | 'T') && matches!(cs[1], 'h' | 'H') {
        cs[0] = if cs[0] == 'T' { 'D' } else { 'd' };
        cs.remove(1);
    }
    cs.into_iter()
        .map(|c| {
            if matches!(c, 'r' | 'l') {
                'w'
            } else if matches!(c, 'R' | 'L') {
                'W'
            } else {
                c
            }
        })
        .collect()
}
fn sound_words(s: &str, caps: bool) -> String {
    let mut out = String::new();
    let mut at = 0;
    for (a, b) in spans(&LETTERS, s) {
        out.push_str(slice(s, at, a));
        out.push_str(&sound(slice(s, a, b), caps));
        at = b;
    }
    out.push_str(slice(s, at, s.len()));
    out
}

/// The per-message state the word pass and the output pass share.
struct Baby {
    h: u32,
    caps: bool,
    plain_only: bool,
    says: HashMap<u32, &'static str>,
    outs: HashMap<u32, String>,
    chosen: HashSet<u32>,
    wi: u32,
    end: u32,
}
impl Baby {
    fn deco(&self, k: u32) -> (String, String) {
        let say = self.says.get(&k).copied().unwrap_or("");
        let tail = if self.plain_only {
            ""
        } else {
            BABY_TAILS[(baby_mix(self.h, 200u32.wrapping_add(k)) as usize) % BABY_TAILS.len()]
        };
        let tail = if self.caps {
            tail.to_uppercase()
        } else {
            tail.to_string()
        };
        let say = if say.is_empty() {
            String::new()
        } else if self.caps {
            format!(" {}", say.to_uppercase())
        } else {
            format!(" {say}")
        };
        (tail, say)
    }
    fn talk(&mut self, s: &str, last: bool) -> String {
        let mut words = String::new();
        let mut at = 0;
        for (a, b) in spans(&WORD, s) {
            words.push_str(slice(s, at, a));
            let w = slice(s, a, b);
            let k = self.wi;
            self.wi += 1;
            match self.outs.get(&k).filter(|_| self.chosen.contains(&k)) {
                Some(o) => words.push_str(o),
                None => words.push_str(&sound_words(w, self.caps)),
            }
            at = b;
        }
        words.push_str(slice(s, at, s.len()));
        let re = if last { &SENTENCE_LAST } else { &SENTENCE_MID };
        let Some(r) = re.as_ref() else { return words };
        let mut out = String::new();
        let mut at = 0;
        for c in r.captures_iter(&words) {
            let Ok(c) = c else { break };
            let (Some(m0), Some(l)) = (c.get(0), c.get(1)) else {
                continue;
            };
            let p = c.get(2).map_or("", |m| m.as_str());
            let (tail, say) = self.deco(self.end);
            self.end += 1;
            out.push_str(slice(&words, at, m0.start()));
            out.push_str(l.as_str());
            out.push_str(&tail);
            out.push_str(p);
            out.push_str(&say);
            at = m0.end();
        }
        out.push_str(slice(&words, at, words.len()));
        out
    }
}

/// A word that might change, and how: `(priority, text)` (0 swaps and "me is", 1 sometimes "me" / once "my widdle",
/// 2 stutters). `i_seen`/`mine` carry the message's state between words.
fn candidate(w: &str, i: usize, s: &str, k: u32, b: &Baby, i_seen: &mut u32, mine: &mut bool) -> Option<(u8, String)> {
    let lw = w.to_lowercase();
    let caps = b.caps;
    if test(&WORD_PHRASE, w) {
        return Some((
            0,
            if lw.starts_with("thank") {
                fit(w, "fank yew", caps)
            } else if caps {
                "ME IS".into()
            } else {
                "me is".into()
            },
        ));
    }
    let bytes = s.as_bytes();
    if BABY_DONE.contains(&lw) || (i > 0 && bytes.get(i - 1) == Some(&b'-')) || bytes.get(i + w.len()) == Some(&b'-') {
        return None; // not inside "no-no"
    }
    if let Some(swap) = swap_of(&lw) {
        let pick = swap[(baby_mix(b.h, 10u32.wrapping_add(k)) as usize) % swap.len()];
        return Some((0, fit(w, pick, caps)));
    }
    if lw == "i" {
        let hit = *i_seen % 2 == b.h % 2;
        *i_seen += 1;
        return hit.then(|| (1, if caps { "ME".into() } else { "me".into() }));
    }
    if lw == "my" && !*mine && test(&MY_NEXT, s.get(i + 2..).unwrap_or("")) {
        *mine = true;
        return Some((1, fit(w, "my widdle", caps)));
    }
    if test(&STUTTER, w) && sound_of(&lw).is_none() && baby_mix(b.h, 100u32.wrapping_add(k)).is_multiple_of(5) {
        let out = sound(w, caps);
        let f = out.chars().next()?;
        return Some((2, format!("{f}-{f}-{out}")));
    }
    None
}

/// rules.ts `babyTalk`: `text` as baby talk, seeded by the text alone. `names`: the room's members, so "@Mary Lou" stays
/// whole; `ee`: the room's `/ee` phrases (strings only: drop non-strings first), kept as typed like the other effects'
/// phrases. Code, links, mentions, channels, `:emoji:`, a file's line and tag and chat-effect phrases are left as typed;
/// a result past [`TEXT_MAX`] falls back to only the free sounds. Converting a converted message changes nothing.
pub fn baby_talk(text: &str, names: &[String], ee: &[String]) -> String {
    baby_talk_inner(text, names, ee, false)
}

#[allow(clippy::too_many_lines)]
fn baby_talk_inner(text: &str, names: &[String], ee: &[String], light: bool) -> String {
    let mut sorted: Vec<&String> = names.iter().collect();
    sorted.sort_by_key(|n| std::cmp::Reverse(js_len(n)));
    let mut extra: Vec<String> = sorted
        .iter()
        .map(|n| format!("@{}(?![0-9A-Za-z_])", escape(n)))
        .collect();
    for p in ee.iter().filter(|p| js_len(&squeeze(p)) > 1) {
        let parts: String = squeeze(p)
            .chars()
            .map(|c| {
                if c == ' ' {
                    r"[^\p{L}\p{N}]+".to_string()
                } else {
                    format!("{}+['’]?", escape(&c.to_string()))
                }
            })
            .collect();
        extra.push(format!(r"(?<![\p{{L}}\p{{N}}]){parts}(?![\p{{L}}\p{{N}}])"));
    }
    let dynamic;
    let keep: &Option<Regex> = if extra.is_empty() {
        &BABY_KEEP
    } else {
        let body = BABY_KEEP_SRC.as_str();
        dynamic = build(&format!("(?i){}|{body}", extra.join("|")));
        if dynamic.is_some() { &dynamic } else { &BABY_KEEP }
    };
    let mut gaps: Vec<&str> = Vec::new();
    let mut kept: Vec<&str> = Vec::new();
    let mut at = 0;
    for (a, b) in spans(keep, text) {
        gaps.push(slice(text, at, a));
        kept.push(slice(text, a, b));
        at = b;
    }
    gaps.push(slice(text, at, text.len()));
    let last_gap = gaps.last().copied().unwrap_or("");
    let joined = gaps.join(" ");
    let nwords = spans(&LETTERS, &joined).len();
    let letters: String = spans(&LETTERS, &joined)
        .iter()
        .map(|(a, b)| slice(&joined, *a, *b))
        .collect();
    let caps = js_len(&letters) >= 3 && !test(&LOWER, &letters);
    let plain_only = light || test(&BABY_AGAIN, text);
    let h = baby_hash(text);
    let tail_end =
        !plain_only && !kept.is_empty() && nwords > 0 && !test(&LETTER, last_gap) && !test(&FILE_TAG_END, text);
    let count = |re: &Option<Regex>, s: &str| spans(re, s).len() as u32;
    let ends = gaps
        .iter()
        .enumerate()
        .map(|(i, g)| {
            count(
                if i == gaps.len() - 1 {
                    &SENTENCE_LAST
                } else {
                    &SENTENCE_MID
                },
                g,
            )
        })
        .sum::<u32>()
        + u32::from(tail_end);
    let mut says: HashMap<u32, &'static str> = HashMap::new();
    if !plain_only && ends > 0 {
        let a = baby_mix(h, 1) % ends;
        let say = (baby_mix(h, 2) as usize) % BABY_SAYS.len();
        says.insert(a, BABY_SAYS[say]);
        if ends > 1 && baby_mix(h, 3) % 2 == 1 {
            let at2 = (a + 1 + baby_mix(h, 4) % (ends - 1)) % ends;
            says.insert(
                at2,
                BABY_SAYS[(say + 1 + (baby_mix(h, 5) as usize) % (BABY_SAYS.len() - 1)) % BABY_SAYS.len()],
            );
        }
    }
    let mut b = Baby {
        h,
        caps,
        plain_only,
        says,
        outs: HashMap::new(),
        chosen: HashSet::new(),
        wi: 0,
        end: 0,
    };
    // the words that could change, and how; then at most a third of the message's words do: swaps first, spread by the seed
    let mut pris: Vec<(u8, u32, u32)> = Vec::new();
    let (mut i_seen, mut mine, mut k) = (0u32, false, 0u32);
    if !plain_only {
        for g in &gaps {
            for (a, e) in spans(&WORD, g) {
                if let Some((p, o)) = candidate(slice(g, a, e), a, g, k, &b, &mut i_seen, &mut mine) {
                    b.outs.insert(k, o);
                    pris.push((p, baby_mix(h, 300u32.wrapping_add(k)), k));
                }
                k += 1;
            }
        }
    }
    let budget = (nwords / 3).max(1);
    let mut stutters: Vec<(u8, u32, u32)> = pris.iter().filter(|p| p.0 == 2).copied().collect();
    stutters.sort_by_key(|p| p.1);
    let over: HashSet<u32> = stutters.iter().skip(2).map(|p| p.2).collect(); // two at most
    let mut rest: Vec<(u8, u32, u32)> = pris.iter().filter(|p| !over.contains(&p.2)).copied().collect();
    rest.sort_by_key(|p| (p.0, p.1));
    b.chosen = rest.iter().take(budget).map(|p| p.2).collect();
    let mut out = String::new();
    for (i, kp) in kept.iter().enumerate() {
        out.push_str(&b.talk(gaps.get(i).copied().unwrap_or(""), false));
        if !light && test(&CHOCO_TYPED, kp) {
            out.push_str(&fit(kp, "choccy miwkies", caps));
        } else {
            out.push_str(kp);
        }
    }
    out.push_str(&b.talk(last_gap, true));
    if tail_end {
        let (tail, say) = b.deco(b.end);
        if let Some(c) = TAIL_END.as_ref().and_then(|r| r.captures(&out).ok().flatten())
            && let Some(m0) = c.get(0)
        {
            let p = c.get(1).map_or("", |m| m.as_str());
            let sp = c.get(2).map_or("", |m| m.as_str());
            out = format!("{}{tail}{p}{say}{sp}", slice(&out, 0, m0.start()));
        }
    }
    if caps && !plain_only && ends > 0 && !out.ends_with("WAAAH") {
        out.push_str(" WAAAH");
    }
    if !light && js_len(&out) > TEXT_MAX {
        baby_talk_inner(text, names, ee, true)
    } else {
        out
    }
}

/// `BABY_KEEP`'s pattern text (for the dynamic pattern with a room's names and phrases in front).
static BABY_KEEP_SRC: LazyLock<String> = LazyLock::new(|| {
    format!(
        r"```[\s\S]*?```|`[^`\n]*`|https?://\S+|[@#]\S+|:[a-z0-9_]{{2,32}}:|📎[^\n]*|\[file:[0-9A-Za-z_-]+\]|(?<![0-9A-Za-z_])(?:jam|pf):\S+|{BETH}|{CHOCO}"
    )
});

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::assert_is_empty, clippy::bool_assert_comparison)]
mod tests {
    use super::*;

    fn bt(t: &str) -> String {
        baby_talk(t, &[], &[])
    }

    #[test]
    fn regexes_build() {
        assert!(BABY_KEEP.is_some() && WORD.is_some() && BABY_AGAIN.is_some());
        assert!(
            SENTENCE_LAST.is_some()
                && SENTENCE_MID.is_some()
                && TAIL_END.is_some()
                && MY_NEXT.is_some()
                && STUTTER.is_some()
        );
        assert!(MAGIC.iter().all(|m| m.re.is_some()));
        let beth = build(&format!("(?i){BETH}"));
        let choco = build(&format!("(?i){CHOCO}"));
        for t in [
            "beths so gay lol",
            "beth is gay",
            "beth = gay",
            "gay beth",
            "BETH'S SO SO GAYYY",
        ] {
            assert!(test(&beth, t), "{t}");
        }
        for t in ["beth", "gay", "bethany is gay", "xbeth is gay"] {
            assert!(!test(&beth, t), "{t}");
        }
        for t in ["chocolate milk", "Choco-Milk", "chocomilk", "choccy miwkies"] {
            assert!(test(&choco, t), "{t}");
        }
        assert!(!test(&choco, "chocolatemilkshake"));
    }

    #[test]
    fn ee_rules() {
        assert_eq!(ee_norm("  Rock'n   ROLL!! "), "rockn roll");
        assert_eq!(ee_norm("Ｒock'n   ROLL!! é"), "rockn roll é");
        assert_eq!(squeeze("aaa bbb\n\n"), "a b\n\n");
        assert_eq!(squeeze("rrockn rolll"), "rockn rol");
        let msg = |op: &str, phrase: Value| json!({ "op": op, "phrase": phrase });
        for phrase in [
            json!("a"),
            json!("aa"),
            json!("OOO!"),
            json!("!!"),
            json!(" x "),
            json!("x".repeat(61)),
            json!("x".repeat(201)),
            json!(5),
            Value::Null,
            json!({ "toString": 1 }),
            json!(["ab"]),
        ] {
            assert_eq!(
                ee_change(&[], &msg("add", phrase)).unwrap_err(),
                "A phrase is 2–60 letters, numbers and spaces."
            );
        }
        for op in [json!(null), json!("list"), json!("ADD"), json!({})] {
            assert_eq!(
                ee_change(&[], &json!({ "op": op, "phrase": "hello" })).unwrap_err(),
                "Unknown command."
            );
        }
        assert_eq!(
            ee_change(&[], &msg("add", json!("Hi  There"))),
            Ok((vec!["hi there".into()], "Added \"hi there\".".into()))
        );
        let list = vec!["hi there".to_string()];
        assert!(
            ee_change(&list, &msg("add", json!("HI THERE")))
                .unwrap_err()
                .contains("already")
        );
        assert_eq!(
            ee_change(&list, &msg("remove", json!("hi, there"))).map(|r| r.0),
            Ok(vec![])
        );
        assert!(
            ee_change(&[], &msg("remove", json!("hi there")))
                .unwrap_err()
                .contains("isn't on the list")
        );
        let full: Vec<String> = (0..EE_MAX).map(|i| format!("p{i}")).collect();
        assert!(
            ee_change(&full, &msg("add", json!("one more")))
                .unwrap_err()
                .contains("20 phrases")
        );
        assert_eq!(
            ee_of(Some(&json!(["ok", "NOT NORMAL", "x", 7, null, "fine one"]))),
            vec!["ok", "fine one"]
        );
        assert!(ee_of(Some(&json!({ "length": 3 }))).is_empty());
    }

    #[test]
    fn magic_words() {
        let save = |m: &Magic, v: Value| magic_apply(m, &v);
        let zap = json!({ "op": "save", "word": "Zap!", "style": "flash", "emoji": ["⚡", "⚡"], "sound": "pop" });
        let m = save(&Magic::default(), zap.clone()).unwrap();
        assert_eq!(
            m.custom,
            vec![MagicWord {
                word: "zap".into(),
                style: "flash".into(),
                emoji: vec!["⚡".into()],
                sound: "pop".into(),
                on: true
            }]
        );
        assert!(save(&m, zap.clone()).unwrap_err().contains("already a magic word"));
        assert!(
            save(
                &m,
                json!({ "op": "save", "word": "x", "style": "flash", "emoji": ["⚡"] })
            )
            .unwrap_err()
            .contains("2–40")
        );
        assert!(
            save(
                &m,
                json!({ "op": "save", "word": "zip", "style": "nope", "emoji": ["⚡"] })
            )
            .is_err()
        );
        assert!(
            save(
                &m,
                json!({ "op": "save", "word": "zip", "style": "rain", "emoji": ["a"] })
            )
            .is_err()
        );
        assert_eq!(
            save(
                &m,
                json!({ "op": "save", "was": "gone", "word": "zip", "style": "rain", "emoji": ["💧"] })
            )
            .unwrap_err(),
            "That magic word is gone."
        );
        let m2 = save(
            &m,
            json!({ "op": "save", "was": "ZAP", "word": "zip", "style": "rain", "emoji": ["💧"] }),
        )
        .unwrap();
        assert_eq!(m2.custom.len(), 1);
        assert_eq!(m2.custom[0].word, "zip");
        let off = magic_apply(&m2, &json!({ "op": "toggle", "id": "rain", "on": false })).unwrap();
        assert_eq!(off.off, vec!["rain"]);
        assert!(
            magic_apply(&off, &json!({ "op": "toggle", "id": "rain", "on": true }))
                .unwrap()
                .off
                .is_empty()
        );
        let t = magic_apply(&m2, &json!({ "op": "toggle", "word": "zip", "on": false })).unwrap();
        assert!(!t.custom[0].on);
        assert_eq!(
            magic_apply(&t, &json!({ "op": "all", "on": true })).unwrap().custom[0].on,
            true
        );
        assert_eq!(
            magic_apply(&t, &json!({ "op": "all", "on": false })).unwrap().off.len(),
            MAGIC_DEFS.len()
        );
        assert!(
            magic_apply(&t, &json!({ "op": "remove", "word": "zip" }))
                .unwrap()
                .custom
                .is_empty()
        );
        assert_eq!(
            magic_apply(&t, &json!({ "op": "remove", "word": "nope" })).unwrap_err(),
            "That magic word is gone."
        );
        assert_eq!(
            magic_apply(&t, &json!({ "op": "bogus" })).unwrap_err(),
            "Unknown magic word change."
        );
        assert_eq!(magic_parse(&Value::Null), Magic::default());
        let junk = magic_parse(
            &json!({ "off": ["rain", "rain", "nope", 5], "custom": [{ "word": "zap", "style": "flash", "emoji": ["⚡"], "on": false }, { "word": "zap", "style": "rain", "emoji": ["💧"] }, 7] }),
        );
        assert_eq!(junk.off, vec!["rain"]);
        assert_eq!(junk.custom.len(), 1);
        assert!(!junk.custom[0].on);
        let full = json!({ "custom": (0..60).map(|i| json!({ "word": format!("word{i}x"), "style": "rain", "emoji": ["💧"] })).collect::<Vec<_>>() });
        assert_eq!(magic_parse(&full).custom.len(), MAGIC_MAX);
    }

    #[test]
    fn magic_effects() {
        let custom = magic_parse(
            &json!({ "custom": [{ "word": "zap", "style": "flash", "emoji": ["⚡"], "sound": "pop", "on": true }] }),
        );
        let ids = |t: &str, m: &Magic| magic_markers(t, m).iter().map(Value::to_string).collect::<Vec<_>>();
        let zap = r#"{"emoji":["⚡"],"sound":"pop","style":"flash"}"#;
        assert_eq!(
            ids("rain and pizza! zap", &custom),
            vec![zap.to_string(), r#"{"id":"rain"}"#.into(), r#"{"id":"pizza"}"#.into()]
        );
        assert_eq!(
            ids("Happy Birthday icecream", &custom),
            vec![r#"{"id":"birthday"}"#, r#"{"id":"icecream"}"#]
        );
        assert_eq!(ids("ZAAAP lit fire", &custom), vec![zap, r#"{"id":"fire"}"#]);
        assert_eq!(ids("🔥🔥 gg ggs", &custom), vec![r#"{"id":"fire"}"#, r#"{"id":"gg"}"#]);
        assert_eq!(
            ids("ice-cream cats", &custom),
            vec![r#"{"id":"icecream"}"#, r#"{"id":"cat"}"#]
        );
        assert_eq!(
            ids("rainbow, snowing, storms, boo", &custom),
            vec![r#"{"id":"storm"}"#, r#"{"id":"snow"}"#, r#"{"id":"rainbow"}"#]
        );
        assert!(
            ids(
                "raining pizza",
                &Magic {
                    off: vec!["rain".into(), "pizza".into()],
                    custom: vec![]
                }
            )
            .is_empty()
        );
        assert!(ids("training grains", &custom).is_empty());
        assert!(ids("", &custom).is_empty());
        assert!(magic_markers(&"rain ".repeat(5000), &custom).len() <= 3);
    }

    #[test]
    fn search() {
        assert_eq!(search_spec(&json!({ "t": "search", "q": "x" })), None);
        assert_eq!(search_spec(&json!({ "t": "search", "q": "", "from": "  " })), None);
        assert_eq!(
            search_spec(&json!({ "q": " hi ", "from": "a", "in": 3, "has": "cat", "before": "x", "after": -1 })),
            Some(json!({ "q": "hi", "from": "a" }))
        );
        assert_eq!(
            search_spec(&json!({ "has": "riff", "before": 5.7 })),
            Some(json!({ "q": "", "has": "riff", "before": 5 }))
        );
        assert_eq!(search_spec(&json!({ "from": "x".repeat(41) })), None);
        assert_eq!(search_spec(&Value::Null), None);
        let e = json!({ "name": "Alex", "channel": "gear", "text": "see https://y.be/x", "ts": 100 });
        let s =
            search_spec(&json!({ "from": "alex", "in": "gear", "has": "link", "after": 99, "before": 101 })).unwrap();
        assert!(search_match(&s, &e));
        assert!(!search_match(&search_spec(&json!({ "has": "file" })).unwrap(), &e));
        assert!(!search_match(&search_spec(&json!({ "before": 100 })).unwrap(), &e));
        assert!(!search_match(
            &search_spec(&json!({ "q": "SEE" })).unwrap(),
            &json!({ "text": "see", "channel": 1, "deleted": true })
        ));
        assert!(search_match(&search_spec(&json!({ "q": "SEE" })).unwrap(), &e));
        assert!(search_match(
            &search_spec(&json!({ "has": "image" })).unwrap(),
            &json!({ "text": "a.PNG", "channel": "c" })
        ));
        assert!(!search_match(
            &search_spec(&json!({ "q": "xx" })).unwrap(),
            &json!({ "text": 5 })
        ));
        assert_eq!(
            search_hit(&json!({ "channel": "c", "text": "t", "image": "data", "ts": 1 })),
            json!({ "channel": "c", "text": "t", "ts": 1 })
        );
    }

    #[test]
    fn polls() {
        let now = 1_000_000;
        assert_eq!(
            poll_build(&json!({ "options": ["a", "b"] }), Some(&json!("")), now),
            None
        );
        assert_eq!(
            poll_build(&json!({ "question": "q", "options": ["a", " "] }), None, now),
            None
        );
        assert_eq!(
            poll_build(&json!({ "question": "q", "options": "ab" }), None, now),
            None
        );
        assert_eq!(poll_build(&json!("junk"), None, now), None);
        let p = poll_build(
            &json!({ "question": "q", "options": ["a", "b"], "hours": 99999 }),
            None,
            now,
        )
        .unwrap();
        assert_eq!(p.ends, Some(now + 168 * 3_600_000));
        let p = poll_build(
            &json!({ "options": ["red", "blue"], "hours": 0.5 }),
            Some(&json!("really?")),
            now,
        )
        .unwrap();
        assert_eq!((p.question.as_str(), p.ends), ("really?", Some(now + 1_800_000)));
        assert_eq!(poll_text(&p.to_json()), "📊 really?\n1. red\n2. blue");
        assert_eq!(p.to_json()["votes"], json!({}));
    }

    #[test]
    fn baby_gold() {
        // expected strings are what shared/rules.ts babyTalk gives
        let gold = [
            (
                "Hello there friend. Can you bring the snack. Do not forget my bottle. The cat is sleeping now. Time for a nap. Good night all.",
                "Hewwo dewe fwiend owo. Can you-wou bwing da snackie. Do not fowget my widdle ba-ba. Da kitty is sweeping now owo. Time fow a nap owo. *dwools* Goodie-goodie night aww owo.",
            ),
            (
                "My dog is scared of the blanket. Thank you! I think the drums are too loud.",
                "My puppers is scawed of da bankie 🧸. *bwows waspbewwy* Fank yew owo! I fink da bang-bangs awe too woud 🍼.",
            ),
            ("really, Sooo  COOL!! right", "weawwy, Sooo  COOW!! *cwaps hands* wight"),
            (
                "I WANT CHOCOLATE MILK NOW",
                "I WANT CHOCCY MIWKIES NOW 👶 *BWOWS WASPBEWWY* WAAAH",
            ),
            (
                "i really want chocolate milk",
                "me weawwy want choccy miwkies *cwaps hands*",
            ),
            (
                "more Choco-Milk please",
                "mowe Choccy miwkies pwease-pwease 👶 *cwaps hands*",
            ),
            ("beths so gay lol", "beths so gay wow uwu *hic*"),
            (
                "look `real code` and ```js\nreal()\n``` at https://example.com/really for @Larry in #general :real_one: ||",
                "wook `real code` and ```js\nreal()\n``` at https://example.com/really fow @Larry in #general :real_one: || 👶 goo goo ga ga",
            ),
            (
                "my real song\n📎 real.wav (2 MB)\n[file:abcdef12-3456]",
                "my weaw songy-wongy\n📎 real.wav (2 MB)\n[file:abcdef12-3456]",
            ),
            (
                "maybe the baby needs some cookies now 3",
                "maybe da baby needs some cookies now 3",
            ),
            (
                "héllo wörld, I love this! I am here. Привет мир 😀 שלום עולם",
                "héwwo wöwwd, me wuv dis 🧸! *sucks thumb* me is hewe >w<. Привет мир 😀 שלום עולם 🍼 waaah",
            ),
            (
                "check https://example.com/x",
                "check https://example.com/x uwu *bwows waspbewwy*",
            ),
            (
                "Hello you, the little cute food! Time to sleep. really",
                "Hewwo you-wou, da widdle cute food uwu! Time to sleepy-weepy owo. weawwy uwu waaah",
            ),
            (
                "I like my guitar. I think I need I a mixer and I record",
                "I wike my geetaw >w<. *dwools* I fink I need me a mixy-wixy and I wecowd 🧸 *sucks thumb*",
            ),
            (
                "the quick brown fox jumps over the lazy dog. 12345 ...",
                "da quick bwown fox jumps ovew da wazy puppers 👶. *giggles* 12345 ...",
            ),
            ("", ""),
            ("😀 🍼 123", "😀 🍼 123"),
            ("Thanks for the three rolls", "Fankies fow da dwee wowws owo waaah"),
        ];
        for (i, o) in gold {
            assert_eq!(bt(i), o, "{i}");
            if [
                "Hello there friend.",
                "My dog is scared",
                "I WANT CHOCOLATE",
                "look `real code`",
                "Hello you, the little",
            ]
            .iter()
            .any(|p| i.starts_with(p))
            {
                assert_eq!(bt(&bt(i)), bt(i), "idempotent: {i}");
            }
        }
        assert_eq!(
            baby_talk(
                "really, Sooo  COOL!! right",
                &["Mary Lou".into()],
                &["so cool".into(), String::new()]
            ),
            "weawwy, Sooo  COOL!! wight *cwaps hands*"
        );
        assert_eq!(
            baby_talk("hey @Mary Lou, really", &["Mary Lou".into(), "al".into()], &[]),
            "hewwo @Mary Lou, weawwy 🧸 *giggles*"
        );
        assert_eq!(bt("||really||"), "||weawwy||");
    }

    #[test]
    fn baby_shape() {
        assert!(bt("dog").starts_with("doggo") || bt("dog").starts_with("puppers"));
        assert!(bt("I am").starts_with("me is") && bt("I'm").starts_with("me is"));
        assert!(bt("my hat is here").starts_with("my widdle hat is hewe"));
        // never over the length cap, whatever the message
        for t in [
            "you ".repeat(1000),
            "Hello my little friend! ".repeat(166),
            format!("{} hi you", "x".repeat(3990)),
            "chocomilk ".repeat(400),
        ] {
            let capped = cap_utf16(&t, TEXT_MAX);
            assert!(js_len(&bt(capped)) <= TEXT_MAX);
        }
        // odd input: no panic, converting again changes nothing
        for t in [
            "שלום עולם",
            "😀😀😀",
            "a\u{0}b\r\n",
            "\u{202e}rtl",
            "```",
            "``` unterminated",
            "@",
            "[file:",
            "THE END!!!",
            "I",
            "... !!",
            " ",
            "ǅ",
            "ß ẞ İ",
            "x".repeat(5000).as_str(),
            "a. ".repeat(2000).as_str(),
        ] {
            let once = bt(t);
            assert_eq!(bt(&once), once, "{t:?}");
        }
    }

    #[test]
    fn js_helpers() {
        assert_eq!(baby_seed_of(Some(&json!(true))), 1);
        assert_eq!(baby_seed_of(Some(&json!(77))), 77);
        assert_eq!(baby_seed_of(Some(&json!(0))), 0);
        assert_eq!(baby_seed_of(Some(&json!("x"))), 0);
        assert!((1..0x7fff_ffff).contains(&baby_seed()));
        assert_eq!(baby_notice("al", true), "🍼 al turned on baby talk.");
        assert_eq!(cap_utf16("a😀b", 2), "a");
        assert_eq!(cap_utf16("a😀b", 3), "a😀");
    }
}
