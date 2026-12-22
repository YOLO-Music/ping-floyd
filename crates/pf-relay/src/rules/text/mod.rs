//! Chat-text rules of `shared/rules.ts` (with `renderer/beth.ts` and `renderer/magic.ts`): `/ee`, magic words, baby
//! talk, message search and polls. Inputs are untrusted JSON `Value`s: a field of the wrong type is junk, never a panic.
//!
//! JS regexes run through `fancy-regex` (lookaround, `\p{L}`); indexes are byte offsets and only ever slice the same
//! string. A regex that fails to build or hits its backtrack limit counts as "no match". `\b`/`\w` are ASCII as in JS (lookarounds: fancy-regex has no `(?-u:\b)`).
#![allow(clippy::ref_option, clippy::many_single_char_names)]

use std::sync::LazyLock;

use fancy_regex::{Regex, RegexBuilder};
use serde_json::{Map, Value, json};

use super::{plain, str_of};

mod babytalk;
mod magic;
mod search;
use babytalk::{BABY_KEEP_SRC, BABY_SAYS};
pub use babytalk::{baby_notice, baby_seed, baby_seed_of, baby_talk};
pub use magic::{
    MAGIC, MAGIC_DEFS, MAGIC_SOUNDS, MAGIC_STYLES, Magic, MagicBuiltin, MagicWord, magic_apply, magic_change, magic_fx,
    magic_markers, magic_of, magic_parse, magic_word_of,
};
pub use search::{SearchSpec, search_hit, search_match, search_query, search_spec};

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

re!(NOT_LN, r"[^\p{L}\p{N}]+");

/// beth.ts `eeNorm`: lower case, no apostrophes, anything but letters and digits a single space, trimmed.
pub fn ee_norm(s: &str) -> String {
    let lower: String = unicode_normalization::UnicodeNormalization::nfkc(s)
        .collect::<String>()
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

re!(LINK, r"(?i)https?://");
re!(IMAGE_EXT, r"(?i)\.(?:png|jpe?g|gif|webp|avif)");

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

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::assert_is_empty, clippy::bool_assert_comparison)]
mod tests {
    use super::*;

    fn bt(t: &str) -> String {
        baby_talk(t, &[], &[])
    }

    #[test]
    fn ee_norm_is_nfkc() {
        assert_eq!(
            ee_norm("ＦＯＯ\u{fb01}x \u{2460}"),
            "foo fix 1".replace("foo fix", "fooﬁx").replace("ﬁ", "fi")
        );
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
        // Values, not JSON text: serde_json's preserve_order (on workspace-wide via GPUI) changes key order.
        let ids = |t: &str, m: &Magic| magic_markers(t, m);
        let v = |s: &str| serde_json::from_str::<Value>(s).unwrap();
        let zap = r#"{"emoji":["⚡"],"sound":"pop","style":"flash"}"#;
        assert_eq!(
            ids("rain and pizza! zap", &custom),
            vec![v(zap), v(r#"{"id":"rain"}"#), v(r#"{"id":"pizza"}"#)]
        );
        assert_eq!(
            ids("Happy Birthday icecream", &custom),
            vec![v(r#"{"id":"birthday"}"#), v(r#"{"id":"icecream"}"#)]
        );
        assert_eq!(ids("ZAAAP lit fire", &custom), vec![v(zap), v(r#"{"id":"fire"}"#)]);
        assert_eq!(
            ids("🔥🔥 gg ggs", &custom),
            vec![v(r#"{"id":"fire"}"#), v(r#"{"id":"gg"}"#)]
        );
        assert_eq!(
            ids("ice-cream cats", &custom),
            vec![v(r#"{"id":"icecream"}"#), v(r#"{"id":"cat"}"#)]
        );
        assert_eq!(
            ids("rainbow, snowing, storms, boo", &custom),
            vec![v(r#"{"id":"storm"}"#), v(r#"{"id":"snow"}"#), v(r#"{"id":"rainbow"}"#)]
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
