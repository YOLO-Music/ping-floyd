//! Babytalk: how a message reads while it's on.

#![allow(clippy::ref_option, clippy::many_single_char_names)]
use fancy_regex::{Regex, escape};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use super::{
    BABY_AGAIN, BABY_KEEP, BETH, CHOCO, CHOCO_TYPED, FILE_TAG_END, LETTER, LETTERS, LOWER, MY_NEXT, SENTENCE_LAST,
    SENTENCE_MID, STUTTER, TAIL_END, TEXT_MAX, UPPER_START, WORD, WORD_PHRASE, build, js_len, slice, spans, squeeze,
    test,
};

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
pub(super) const BABY_SAYS: [&str; 8] = [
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
    pub(super) fn talk(&mut self, s: &str, last: bool) -> String {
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
pub(super) static BABY_KEEP_SRC: LazyLock<String> = LazyLock::new(|| {
    format!(
        r"```[\s\S]*?```|`[^`\n]*`|https?://\S+|[@#]\S+|:[a-z0-9_]{{2,32}}:|📎[^\n]*|\[file:[0-9A-Za-z_-]+\]|(?<![0-9A-Za-z_])(?:jam|pf):\S+|{BETH}|{CHOCO}"
    )
});
