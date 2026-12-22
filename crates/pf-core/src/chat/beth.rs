//! Chat effects and the baby faces (`renderer/beth.ts`): an easter egg, no user docs.

// A port of today's TypeScript, kept close to it so the fixtures match bit for bit.
#![allow(clippy::decimal_bitwise_operands, clippy::format_collect)]
// the SVG strings are copied from the TS, whose `#` colours need the hashes in some and not others
#![allow(clippy::needless_raw_string_hashes)]

use crate::{js, jsre};
use fancy_regex::Regex;
use std::sync::LazyLock;
use unicode_normalization::UnicodeNormalization;

fn re(src: &str, flags: &str) -> Regex {
    // The sources are literals below, tested; a bad one fails every test, never a user.
    jsre::compile(src, flags).unwrap_or_else(|e| unreachable!("{e}"))
}

static BETH: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"\bbeth(?:['’]?s|\s+i[sz]|\s*=)?(?:\s+(?:so+|very|totally|super|really|hella|mega|extremely))*\s*(?<=[\s=])ga+y+\b|\bga+y+\s+beth\b",
        "i",
    )
});
static CHOCO: LazyLock<Regex> = LazyLock::new(|| re(r"\bchoco(?:late)?[\s-]*milk\b|\bchoccy[\s-]*miwkies\b", "i"));
static NOT_WORD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[^\p{L}\p{N}]+").unwrap_or_else(|e| unreachable!("{e}")));

/// "beth is gay" and its spellings, in a live message.
pub fn is_beth(text: &str) -> bool {
    BETH.is_match(text).unwrap_or(false)
}

/// "chocolate milk" (any case and spacing), and baby talk's "choccy miwkies".
pub fn is_choco(text: &str) -> bool {
    CHOCO.is_match(text).unwrap_or(false)
}

/// A room phrase as stored: lower case, no apostrophes, anything but letters and digits a single space.
pub fn ee_norm(s: &str) -> String {
    let s: String = s.nfkc().collect::<String>().to_lowercase().replace(['\'', '’'], "");
    js::trim(&NOT_WORD.replace_all(&s, " ")).to_string()
}

/// Runs of one character made one ("sooo" → "so"); `.` in the TS never joins line terminators.
pub fn squeeze(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut last: Option<char> = None;
    for c in s.chars() {
        if last == Some(c) && !matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}') {
            continue;
        }
        out.push(c);
        last = Some(c);
    }
    out
}

/// The first of the room's `/ee` phrases found in `text` as whole words, in stored order.
pub fn ee_hit<'a>(text: &str, phrases: &'a [String]) -> Option<&'a str> {
    if phrases.is_empty() {
        return None;
    }
    let t = format!(" {} ", squeeze(&ee_norm(text)));
    phrases
        .iter()
        .find(|p| t.contains(&format!(" {} ", squeeze(p))))
        .map(String::as_str)
}

/// One effect a live message sets off.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Effect {
    /// The rainbow party; `text` is the room's phrase for its banner (none when the original matched), `msg` the
    /// message that set it off (for the rainbow behind it).
    Beth {
        text: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        msg: Option<pf_proto::MsgId>,
    },
    Choco,
    Magic {
        fx: String,
    },
}

impl Effect {
    /// The message behind the party, when this is one.
    #[must_use]
    pub fn party_message(&self) -> Option<&pf_proto::MsgId> {
        match self {
            Self::Beth { msg, .. } => msg.as_ref(),
            _ => None,
        }
    }
}

/// Every chat effect a live message sets off, layered, at most 3.
pub fn chat_effects(text: &str, ee: &[String], fx: &[String]) -> Vec<Effect> {
    let mut out = vec![];
    if is_beth(text) {
        out.push(Effect::Beth { text: None, msg: None });
    } else if let Some(p) = ee_hit(text, ee) {
        out.push(Effect::Beth {
            text: Some(p.into()),
            msg: None,
        });
    }
    if is_choco(text) {
        out.push(Effect::Choco);
    }
    out.extend(fx.iter().map(|f| Effect::Magic { fx: f.clone() }));
    out.truncate(3);
    out
}

const HATS: [&str; 5] = ["#a7d8ff", "#ffb3c7", "#c3f0ca", "#ffe08a", "#d7c4ff"];
const SKIN: [&str; 8] = [
    "#ffdbac", "#f9d7c0", "#f1c27d", "#e0ac69", "#c68642", "#a0522d", "#8d5524", "#5c3a21",
];
const HAIR_COLOR: [&str; 6] = ["#e8c07d", "#3b2314", "#1a1a1a", "#b5562b", "#d9a441", "#6b4226"];
const EYES: [&str; 4] = [
    r##"<circle cx="25" cy="35" r="2.5"/><circle cx="39" cy="35" r="2.5"/>"##,
    r##"<path d="M22 36q3-4 6 0M36 36q3-4 6 0" fill="none" stroke="#222" stroke-width="2" stroke-linecap="round"/>"##,
    r##"<path d="M22 35q3 3 6 0M36 35q3 3 6 0" fill="none" stroke="#222" stroke-width="2" stroke-linecap="round"/>"##,
    r##"<circle cx="25" cy="35" r="3.5"/><circle cx="39" cy="35" r="3.5"/><circle cx="26" cy="34" r="1.2" fill="#fff"/><circle cx="40" cy="34" r="1.2" fill="#fff"/>"##,
];
const MOUTH: [&str; 5] = [
    r##"<ellipse cx="32" cy="47" rx="7" ry="3.5" fill="#7ec8e3"/><circle cx="32" cy="47" r="3" fill="none" stroke="#f6a8c0" stroke-width="2"/>"##,
    r##"<path d="M27 45q5 4 10 0" fill="none" stroke="#8a3b2b" stroke-width="2" stroke-linecap="round"/><ellipse cx="36" cy="51" rx="1.6" ry="2.6" fill="#9ad7ff"/>"##,
    r##"<ellipse cx="32" cy="47" rx="5" ry="4" fill="#7a1f1f"/>"##,
    r##"<path d="M25 44q7 8 14 0z" fill="#c0392b"/>"##,
    r##"<path d="M26 45h12" stroke="#8a3b2b" stroke-width="2" stroke-linecap="round"/><path d="M29 45q3 8 6 0z" fill="#ff6f91"/>"##,
];
const EXTRA: [&str; 6] = [
    "",
    r##"<path d="M20 57h24l-2 7H22z" fill="#fff" stroke="#f6a8c0" stroke-width="1.5"/>"##,
    r##"<ellipse cx="23" cy="41" rx="1.6" ry="2.6" fill="#9ad7ff"/>"##,
    r##"<circle cx="21" cy="42" r="4.5" fill="#ff5c7a" opacity=".55"/><circle cx="43" cy="42" r="4.5" fill="#ff5c7a" opacity=".55"/>"##,
    r##"<path d="M25 42q3.5-3 7 0q3.5-3 7 0q-3.5 2.5-7 0q-3.5 2.5-7 0z" fill="#fff"/>"##,
    r##"<g transform="rotate(-30 52 54)"><rect x="48" y="47" width="8" height="14" rx="3" fill="#fff" stroke="#9ad7ff" stroke-width="1.5"/><path d="M50 47l1-4h2l1 4z" fill="#f6a8c0"/></g>"##,
];

fn hair(i: usize, c: &str) -> String {
    match i {
        0 => String::new(),
        1 => format!(
            r##"<path d="M32 17c-2-6 3-9 6-7-4 0-5 3-3 7" fill="none" stroke="{c}" stroke-width="2.5" stroke-linecap="round"/>"##
        ),
        2 => [22, 27, 32, 37, 42]
            .iter()
            .enumerate()
            .map(|(i, x)| format!(r##"<circle cx="{x}" cy="{}" r="4" fill="{c}"/>"##, 18 + (i % 2) * 2))
            .collect(),
        3 => format!(
            r##"<path d="M15 30a18 15 0 0 1 34 0c-6-8-28-8-34 0z" fill="{c}"/><circle cx="12" cy="24" r="5" fill="{c}"/><circle cx="52" cy="24" r="5" fill="{c}"/>"##
        ),
        _ => format!(r##"<path d="M27 20l1-10 2 5 2-9 2 9 2-5 1 10z" fill="{c}"/>"##),
    }
}

fn hat(kind: usize, i: usize) -> String {
    let c = HATS[i];
    match kind {
        0 => String::new(),
        1 => format!(r##"<path d="M10 40a22 22 0 0 1 44 0c-4-14-36-14-44 0z" fill="{c}"/>"##),
        2 => format!(
            r##"<path d="M13 29a19 18 0 0 1 38 0z" fill="{c}"/><rect x="12" y="26" width="40" height="6" rx="3" fill="#fff" opacity=".75"/><circle cx="32" cy="10" r="4" fill="#fff"/>"##
        ),
        3 => format!(
            r##"<path d="M32 19l-9-6v12zM32 19l9-6v12z" fill="{}"/><circle cx="32" cy="19" r="3" fill="{c}"/>"##,
            HATS[(i + 1) % HATS.len()]
        ),
        4 => format!(
            r##"<path d="M14 29a18 16 0 0 1 36 0z" fill="{c}"/><path d="M32 13V8" stroke="#555" stroke-width="2"/><path d="M21 7h22" stroke="#e74c3c" stroke-width="3" stroke-linecap="round"/>"##
        ),
        _ => r##"<path d="M20 23 21 10l6 6 5-9 5 9 6-6 1 13z" fill="#f5c518" stroke="#c99a06"/>"##.into(),
    }
}

/// The baby for this name under this seed (the room's, new each time baby talk is turned on): an SVG, no background.
/// Every app draws the same one. (The TS caches these; this is cheap enough to redo.)
pub fn baby_face(seed: f64, name: &str) -> String {
    let mut h: u32 = 2_166_136_261u32 ^ (js::to_i32(seed) as u32);
    for c in name.chars() {
        h = (h ^ u32::from(c)).wrapping_mul(16_777_619);
    }
    let mut pick = |len: usize| -> usize {
        h = (h ^ (h >> 15)).wrapping_mul(0x2c1b_3c6d);
        h = (h ^ (h >> 12)).wrapping_mul(0x297a_2d39);
        ((h ^ (h >> 15)) as usize) % len
    };
    let skin = SKIN[pick(SKIN.len())];
    let hc = HAIR_COLOR[pick(HAIR_COLOR.len())];
    let hair_kind = pick(5);
    let hat_kind = pick(6);
    let eyes = EYES[pick(EYES.len())];
    let mouth = MOUTH[pick(MOUTH.len())];
    let extra = EXTRA[pick(EXTRA.len())];
    let hair = hair(hair_kind, hc);
    let hat = hat(hat_kind, (h as usize) % 5);
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><circle cx="13" cy="37" r="4" fill="{skin}"/><circle cx="51" cy="37" r="4" fill="{skin}"/><circle cx="32" cy="36" r="19" fill="{skin}"/>{hair}{hat}<g fill="#222">{eyes}</g><circle cx="21" cy="42" r="3.5" fill="#ff8fa3" opacity=".5"/><circle cx="43" cy="42" r="3.5" fill="#ff8fa3" opacity=".5"/>{mouth}{extra}</svg>"##
    )
}

#[cfg(test)]
// Tests may unwrap: a bad fixture should fail loudly.
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use crate::chat::beth;
    use crate::testing::ts::same;
    use crate::testing::ts::{cases, load};
    use serde_json::{Value, json};

    #[test]
    fn beth_matches_the_ts() {
        let f = load(include_str!("../../fixtures/beth.json"));
        for (i, o) in cases(&f, "beth") {
            same!(json!(beth::is_beth(i.as_str().unwrap())), o, "{i}");
        }
        for (i, o) in cases(&f, "choco") {
            same!(json!(beth::is_choco(i.as_str().unwrap())), o, "{i}");
        }
        for (i, o) in cases(&f, "eeNorm") {
            same!(json!(beth::ee_norm(i.as_str().unwrap())), o, "{i}");
        }
        for (i, o) in cases(&f, "squeeze") {
            same!(json!(beth::squeeze(i.as_str().unwrap())), o, "{i}");
        }
        let strings = |v: &Value| -> Vec<String> {
            v.as_array()
                .unwrap()
                .iter()
                .filter_map(|s| s.as_str().map(String::from))
                .collect()
        };
        for (i, o) in cases(&f, "eeHit") {
            same!(json!(beth::ee_hit(i[0].as_str().unwrap(), &strings(&i[1]))), o, "{i}");
        }
        for (i, o) in cases(&f, "chatEffects") {
            let got: Vec<Value> = beth::chat_effects(i[0].as_str().unwrap(), &strings(&i[1]), &strings(&i[2]))
                .into_iter()
                .map(|e| match e {
                    beth::Effect::Beth { text: Some(t), .. } => json!({"kind": "beth", "text": t}),
                    beth::Effect::Beth { text: None, .. } => json!({"kind": "beth"}),
                    beth::Effect::Choco => json!({"kind": "choco"}),
                    beth::Effect::Magic { fx } => json!({"kind": "magic", "fx": fx}),
                })
                .collect();
            same!(Value::Array(got), o, "{i}");
        }
        for (i, o) in cases(&f, "babyFace") {
            same!(
                json!(beth::baby_face(i[0].as_f64().unwrap(), i[1].as_str().unwrap())),
                o,
                "{i}"
            );
        }
    }
}
