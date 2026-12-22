//! Keybinds' pure helpers (`renderer/keys.ts`): a key press as an accelerator, how to show one, global-hotkey
//! eligibility, the quick switcher's ranking, and a MIDI pedal's message as a binding.

// A port of today's TypeScript, kept close to it so the fixtures match bit for bit.
#![allow(clippy::cast_possible_wrap, clippy::doc_markdown, clippy::struct_excessive_bools)]

use crate::js;

const KEY_NAMES: &[(&str, &str)] = &[
    ("Space", "Space"),
    ("Enter", "Enter"),
    ("Tab", "Tab"),
    ("Backspace", "Backspace"),
    ("Delete", "Delete"),
    ("Insert", "Insert"),
    ("Home", "Home"),
    ("End", "End"),
    ("PageUp", "PageUp"),
    ("PageDown", "PageDown"),
    ("ArrowUp", "Up"),
    ("ArrowDown", "Down"),
    ("ArrowLeft", "Left"),
    ("ArrowRight", "Right"),
    ("Minus", "-"),
    ("Equal", "="),
    ("BracketLeft", "["),
    ("BracketRight", "]"),
    ("Backslash", "\\"),
    ("Semicolon", ";"),
    ("Quote", "'"),
    ("Comma", ","),
    ("Period", "."),
    ("Slash", "/"),
    ("Backquote", "`"),
    ("Pause", "Pause"),
    ("ScrollLock", "Scrolllock"),
    ("PrintScreen", "PrintScreen"),
];

/// The accelerator's name for `KeyboardEvent.code`.
fn key_name(code: &str) -> Option<String> {
    if let Some((_, n)) = KEY_NAMES.iter().find(|(c, _)| *c == code) {
        return Some((*n).into());
    }
    let one = |rest: &str, ok: fn(char) -> bool| {
        let mut it = rest.chars();
        matches!((it.next(), it.next()), (Some(c), None) if ok(c))
    };
    if let Some(r) = code.strip_prefix("Key").filter(|r| one(r, |c| c.is_ascii_uppercase())) {
        return Some(r.into());
    }
    if let Some(r) = code.strip_prefix("Digit").filter(|r| one(r, |c| c.is_ascii_digit())) {
        return Some(r.into());
    }
    if let Some(r) = code.strip_prefix("Numpad").filter(|r| one(r, |c| c.is_ascii_digit())) {
        return Some(format!("num{r}"));
    }
    f_key(code, 1).then(|| code.into())
}

/// `F<min>`..`F24` (no leading zeros).
fn f_key(s: &str, min: u32) -> bool {
    s.strip_prefix('F')
        .filter(|d| !d.starts_with('0') && d.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|d| d.parse::<u32>().ok())
        .is_some_and(|n| (min..=24).contains(&n))
}

/// A key press: `KeyboardEvent`'s `code` and modifier flags.
#[derive(Clone, Copy, Debug, Default)]
pub struct KeyPress<'a> {
    pub code: &'a str,
    pub meta: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

/// A keydown as an accelerator, or `None` (a modifier alone, Escape, a key with no name). `mac`: ⌘ is
/// CommandOrControl, Ctrl is Control.
pub fn combo_of(e: KeyPress, mac: bool) -> Option<String> {
    let key = key_name(e.code)?;
    let mut parts = vec![];
    if if mac { e.meta } else { e.ctrl } {
        parts.push("CommandOrControl".to_string());
    }
    if if mac { e.ctrl } else { e.meta } {
        parts.push(if mac { "Control" } else { "Super" }.into());
    }
    if e.alt {
        parts.push("Alt".into());
    }
    if e.shift {
        parts.push("Shift".into());
    }
    parts.push(key);
    Some(parts.join("+"))
}

const MODS: [&str; 5] = ["CommandOrControl", "Control", "Super", "Alt", "Shift"];

fn known_key(k: &str) -> bool {
    KEY_NAMES.iter().any(|(_, n)| *n == k)
        || (k.len() == 1 && k.as_bytes()[0].is_ascii_uppercase())
        || (k.len() == 1 && k.as_bytes()[0].is_ascii_digit())
        || k.strip_prefix("num")
            .is_some_and(|d| d.len() == 1 && d.as_bytes()[0].is_ascii_digit())
        || f_key(k, 1)
}

/// Fit to take from every other app: known names, each modifier once, and a modifier besides Shift, or F13–F24 alone.
pub fn global_ok(acc: &str) -> bool {
    let mut parts: Vec<&str> = acc.split('+').collect();
    let key = parts.pop().unwrap_or("");
    let mods_ok = parts
        .iter()
        .enumerate()
        .all(|(i, m)| MODS.contains(m) && parts.iter().position(|x| x == m) == Some(i));
    known_key(key) && mods_ok && (parts.iter().any(|m| *m != "Shift") || f_key(key, 13))
}

/// macOS's own combos (and every Mac app's) that a global shortcut can't have. In [`combo_of`]'s order.
// shortcut: a fixed list, not the owner's com.apple.symbolichotkeys; read that plist if friends hit it (as in the TS).
pub const MAC_TAKEN: &[&str] = &[
    "CommandOrControl+Space",
    "CommandOrControl+Alt+Space",
    "CommandOrControl+Control+Space",
    "Control+Space",
    "Control+Alt+Space",
    "CommandOrControl+Tab",
    "CommandOrControl+Shift+Tab",
    "CommandOrControl+`",
    "CommandOrControl+Shift+3",
    "CommandOrControl+Shift+4",
    "CommandOrControl+Shift+5",
    "CommandOrControl+Control+Shift+3",
    "CommandOrControl+Control+Shift+4",
    "CommandOrControl+Q",
    "CommandOrControl+Shift+Q",
    "CommandOrControl+H",
    "CommandOrControl+Alt+H",
    "CommandOrControl+M",
    "CommandOrControl+Control+Q",
    "CommandOrControl+Control+F",
    "CommandOrControl+Alt+D",
    "CommandOrControl+Shift+/",
    "CommandOrControl+F5",
    "Control+Up",
    "Control+Down",
    "Control+Left",
    "Control+Right",
];

/// As people read it: "Ctrl+Shift+M", on a Mac "⌘⇧M".
pub fn combo_text(acc: Option<&str>, mac: bool) -> String {
    let Some(acc) = acc.filter(|a| !a.is_empty()) else {
        return "None".into();
    };
    let parts: Vec<&str> = acc.split('+').collect();
    let (last, mods) = parts.split_last().map_or(("", &[][..]), |(l, m)| (*l, m));
    let key = match last {
        "Up" => "↑",
        "Down" => "↓",
        "Left" => "←",
        "Right" => "→",
        k => k,
    };
    let name = |m: &str| -> String {
        let n = if mac {
            match m {
                "CommandOrControl" => "⌘",
                "Control" => "⌃",
                "Alt" => "⌥",
                "Shift" => "⇧",
                _ => m,
            }
        } else {
            match m {
                "CommandOrControl" => "Ctrl",
                "Super" => "Win",
                "Alt" => "Alt",
                "Shift" => "Shift",
                _ => m,
            }
        };
        n.into()
    };
    let mut out: Vec<String> = mods.iter().map(|m| name(m)).collect();
    out.push(key.into());
    out.join(if mac { "" } else { "+" })
}

fn index_of(hay: &[u16], needle: &[u16], from: usize) -> Option<usize> {
    if from > hay.len() {
        return None;
    }
    hay[from..]
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|i| i + from)
}

/// Quick switcher: how well `query` matches `text` (-1: not at all). Every query letter in order; a prefix beats a word
/// start beats a run beats scattered letters; shorter names win ties. Positions are UTF-16, as in JS.
pub fn fuzzy(query: &str, text: &str) -> i64 {
    let q: String = query.to_lowercase().chars().filter(|c| !js::is_space(*c)).collect();
    let t = text.to_lowercase();
    if q.is_empty() {
        return 0;
    }
    let tl = js::len16(&t) as i64;
    if t.starts_with(&q) {
        return 1000 - tl;
    }
    let t16: Vec<u16> = t.encode_utf16().collect();
    let (mut score, mut at) = (0i64, -1i64);
    for ch in q.chars() {
        let mut buf = [0u16; 2];
        let needle = &*ch.encode_utf16(&mut buf);
        let Some(i) = index_of(&t16, needle, (at + 1) as usize) else {
            return -1;
        };
        let prev = if i == 0 {
            ' '
        } else {
            char::from_u32(u32::from(t16[i - 1])).unwrap_or('\u{fffd}')
        };
        score += if i as i64 == at + 1 {
            10
        } else if js::is_space(prev) || matches!(prev, '-' | '_' | '#' | '@' | '.') {
            8
        } else {
            1
        };
        at = i as i64;
    }
    score * 10 - tl
}

/// `items` best first; an empty query keeps the order.
pub fn rank<'a, T>(query: &str, items: &'a [T], label: impl Fn(&T) -> &str) -> Vec<&'a T> {
    let mut scored: Vec<(usize, i64)> = items
        .iter()
        .enumerate()
        .map(|(i, it)| (i, fuzzy(query, label(it))))
        .filter(|(_, s)| *s >= 0)
        .collect();
    scored.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    scored.into_iter().map(|(i, _)| &items[i]).collect()
}

/// A pedal's MIDI message: `id` is "n<channel>:<note>" or "c<channel>:<controller>"; a note on is down and a note off
/// (or note on at velocity 0) up; a CC is down at 64 or more.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MidiEvent {
    pub id: String,
    pub down: bool,
}

pub fn midi_event(data: &[i32]) -> Option<MidiEvent> {
    let [status, a, b] = [0, 1, 2].map(|i| data.get(i).copied().unwrap_or(0));
    let (ty, ch) = (status & 0xf0, status & 0x0f);
    match ty {
        0x90 | 0x80 => Some(MidiEvent {
            id: format!("n{ch}:{a}"),
            down: ty == 0x90 && b > 0,
        }),
        0xb0 => Some(MidiEvent {
            id: format!("c{ch}:{a}"),
            down: b >= 64,
        }),
        _ => None,
    }
}

/// `binds` is `{action: id}` in key order: the action this message is bound to, and whether it's down.
pub fn midi_action(data: &[i32], binds: &[(String, String)]) -> Option<(String, bool)> {
    let ev = midi_event(data)?;
    binds
        .iter()
        .find(|(_, id)| *id == ev.id)
        .map(|(action, _)| (action.clone(), ev.down))
}

pub fn midi_text(id: Option<&str>) -> String {
    let Some(id) = id.filter(|i| !i.is_empty()) else {
        return "None".into();
    };
    let mut chars = id.chars();
    let kind = chars.next();
    let rest = chars.as_str();
    let mut it = rest.split(':');
    let ch = it.next().unwrap_or("");
    let n = it.next().unwrap_or("undefined");
    let t = js::trim(ch);
    let chan = if t.is_empty() {
        0.0
    } else {
        t.parse::<f64>().unwrap_or(f64::NAN)
    };
    let tail = if ch == "0" {
        String::new()
    } else {
        format!(" (channel {})", js::num(chan + 1.0))
    };
    format!("{} {n}{tail}", if kind == Some('n') { "Note" } else { "CC" })
}

#[cfg(test)]
// Tests may unwrap: a bad fixture should fail loudly.
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use crate::keys;
    use crate::testing::ts::same;
    use crate::testing::ts::{cases, load, opt_str};
    use serde_json::{Value, json};

    #[test]
    fn keys_match_the_ts() {
        let f = load(include_str!("../fixtures/keys.json"));
        for (i, o) in cases(&f, "comboOf") {
            let e = &i[0];
            let press = keys::KeyPress {
                code: e["code"].as_str().unwrap(),
                meta: e["metaKey"].as_bool().unwrap(),
                ctrl: e["ctrlKey"].as_bool().unwrap(),
                alt: e["altKey"].as_bool().unwrap(),
                shift: e["shiftKey"].as_bool().unwrap(),
            };
            same!(
                keys::combo_of(press, i[1].as_bool().unwrap()).map_or(Value::Null, Value::String),
                o,
                "{i}"
            );
        }
        for (i, o) in cases(&f, "globalOk") {
            same!(json!(keys::global_ok(i.as_str().unwrap())), o, "{i}");
        }
        for (i, o) in cases(&f, "comboText") {
            same!(
                json!(keys::combo_text(opt_str(&i[0]), i[1].as_bool().unwrap())),
                o,
                "{i}"
            );
        }
        same!(json!(keys::MAC_TAKEN), f["macTaken"]);
        for (i, o) in cases(&f, "fuzzy") {
            same!(
                json!(keys::fuzzy(i[0].as_str().unwrap(), i[1].as_str().unwrap())),
                o,
                "{i}"
            );
        }
        for (i, o) in cases(&f, "rank") {
            let items: Vec<(usize, &str)> = i[1]
                .as_array()
                .unwrap()
                .iter()
                .enumerate()
                .map(|(n, s)| (n, s.as_str().unwrap()))
                .collect();
            let got: Vec<usize> = keys::rank(i[0].as_str().unwrap(), &items, |x| x.1)
                .into_iter()
                .map(|x| x.0)
                .collect();
            same!(json!(got), o, "{i}");
        }
        let binds: Vec<(String, String)> = f["midiBinds"]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| (b[0].as_str().unwrap().into(), b[1].as_str().unwrap().into()))
            .collect();
        for c in f["midi"].as_array().unwrap() {
            let data: Vec<i32> = c["in"]
                .as_array()
                .unwrap()
                .iter()
                .map(|n| n.as_i64().unwrap() as i32)
                .collect();
            let ev = keys::midi_event(&data).map_or(Value::Null, |e| json!({"id": e.id, "down": e.down}));
            same!(ev, c["event"], "{data:?}");
            let act = keys::midi_action(&data, &binds).map_or(Value::Null, |(a, d)| json!({"action": a, "down": d}));
            same!(act, c["action"], "{data:?}");
            assert_eq!(keys::midi_action(&data, &[]), None);
        }
        for (i, o) in cases(&f, "midiText") {
            same!(json!(keys::midi_text(opt_str(&i))), o, "{i}");
        }
    }
}
