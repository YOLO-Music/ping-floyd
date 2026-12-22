//! The message box and message text for the web page: pf-core's format and compose, with offsets in the page's UTF-16
//! units (pf-core's are UTF-8 bytes). Everything goes as JSON; the page draws it as text, never markup.

use pf_core::chat::beth;
use pf_core::chat::compose::{self, Edit, Mark};
use pf_core::chat::emoji;
use pf_core::chat::{format, suggest};
use serde_json::{Value, json};
use wasm_bindgen::prelude::*;

const MARKS: [(Mark, &str); 14] = [
    (Mark::Bold, "bold"),
    (Mark::Italic, "italic"),
    (Mark::Underline, "underline"),
    (Mark::Strike, "strike"),
    (Mark::Code, "code"),
    (Mark::Spoiler, "spoiler"),
    (Mark::Link, "link"),
    (Mark::Block, "block"),
    (Mark::Quote, "quote"),
    (Mark::Ul, "ul"),
    (Mark::Ol, "ol"),
    (Mark::H1, "h1"),
    (Mark::H2, "h2"),
    (Mark::H3, "h3"),
];

fn byte_of(s: &str, units: usize) -> usize {
    let mut n = 0;
    for (b, c) in s.char_indices() {
        if n >= units {
            return b;
        }
        n += c.len_utf16();
    }
    s.len()
}

fn units_of(s: &str, byte: usize) -> usize {
    s.get(..byte).map_or(0, |h| h.encode_utf16().count())
}

fn edit_json(e: &Edit) -> String {
    json!({"value": e.value, "start": units_of(&e.value, e.start), "end": units_of(&e.value, e.end)}).to_string()
}

fn strings(json: &str) -> Vec<String> {
    serde_json::from_str(json).unwrap_or_default()
}

fn pairs(json: &str) -> Vec<(String, String)> {
    serde_json::from_str(json).unwrap_or_default()
}

/// A message as blocks of spans (pf-core's `format`): `[{t, c}]`. `members` is a JSON array of names.
#[wasm_bindgen(js_name = formatMessage)]
#[must_use]
pub fn format_message(text: &str, me: &str, members: &str) -> String {
    let names = strings(members);
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    serde_json::to_string(&format::format(text, format::Names { me, members: &refs })).unwrap_or_default()
}

/// The box after an Aa button (`mark`: bold, italic, underline, strike, code, spoiler, block, quote, ul, ol, h1..h3):
/// `{value, start, end}`, offsets in UTF-16 units.
#[wasm_bindgen(js_name = composeApply)]
#[must_use]
pub fn compose_apply(value: &str, start: usize, end: usize, mark: &str) -> String {
    let e = Edit::new(value, byte_of(value, start), byte_of(value, end));
    let Some((m, _)) = MARKS.iter().find(|(_, n)| *n == mark) else {
        return edit_json(&e);
    };
    edit_json(&compose::apply(&e, *m))
}

/// The marks at the caret or selection (the bar's pressed buttons): a JSON array of names.
#[wasm_bindgen(js_name = composeActive)]
#[must_use]
pub fn compose_active(value: &str, start: usize, end: usize) -> String {
    let on = compose::active(&Edit::new(value, byte_of(value, start), byte_of(value, end)));
    let names: Vec<&str> = MARKS
        .iter()
        .filter(|(m, _)| on & m.bit() != 0)
        .map(|(_, n)| *n)
        .collect();
    json!(names).to_string()
}

/// Enter in a list item: the edit, or "" when it is not in a list.
#[wasm_bindgen(js_name = composeEnter)]
#[must_use]
pub fn compose_enter(value: &str, caret: usize) -> String {
    let c = byte_of(value, caret);
    compose::enter(&Edit::new(value, c, c)).map_or_else(String::new, |e| edit_json(&e))
}

/// Enter sends unless the caret is inside an unclosed code block.
#[wasm_bindgen(js_name = composeEnterSends)]
#[must_use]
pub fn compose_enter_sends(value: &str, caret: usize) -> bool {
    compose::enter_sends(value, byte_of(value, caret))
}

fn suggestion_json(s: &suggest::Suggestion) -> Value {
    json!({"text": s.text, "label": s.label, "pic": s.pic, "help": s.help})
}

/// The `@` `#` `:` suggestions for the text before the caret: `[{text, label, pic, help}]` (a pick replaces that text).
/// `others` and `channels` are JSON arrays of names; `room` is `[[name, picture]]`.
#[wasm_bindgen]
#[must_use]
pub fn suggestions(before: &str, others: &str, channels: &str, room: &str) -> String {
    let (o, c) = (strings(others), strings(channels));
    let (o, c): (Vec<&str>, Vec<&str>) = (
        o.iter().map(String::as_str).collect(),
        c.iter().map(String::as_str).collect(),
    );
    let room = emoji::room_emoji(&pairs(room));
    let list: Vec<Value> = suggest::suggestions(before, &o, &c, &room)
        .iter()
        .map(suggestion_json)
        .collect();
    json!(list).to_string()
}

/// The emoji picker's list: `[[group, [[emoji, name, code]]]]`, in the picker's order.
#[wasm_bindgen(js_name = emojiGroups)]
#[must_use]
pub fn emoji_groups() -> String {
    let mut out: Vec<(String, Vec<Value>)> = Vec::new();
    for e in emoji::all() {
        if out.last().is_none_or(|(g, _)| *g != e.group) {
            out.push((e.group.clone(), Vec::new()));
        }
        if let Some((_, v)) = out.last_mut() {
            v.push(json!([e.e, e.name, e.code]));
        }
    }
    json!(out).to_string()
}

/// The picker's search (`room` as in [`suggestions`], listed first): `[{e, name, pic}]`, at most 120.
#[wasm_bindgen(js_name = emojiFind)]
#[must_use]
pub fn emoji_find(search: &str, room: &str) -> String {
    let room = emoji::room_emoji(&pairs(room));
    let q = emoji::query_of(search);
    let out: Vec<Value> = emoji::find(&q, &room, emoji::all())
        .into_iter()
        .take(120)
        .map(|x| json!({"e": x.e, "name": x.name, "pic": x.pic}))
        .collect();
    json!(out).to_string()
}

/// The picture `name` has while baby talk is on (the room's seed): an SVG, the same in every app.
#[wasm_bindgen(js_name = babyFace)]
#[must_use]
pub fn baby_face(seed: f64, name: &str) -> String {
    beth::baby_face(seed, name)
}

/// Whether this message is one that set off the party: the room's `phrase`, or the original when none.
#[wasm_bindgen(js_name = bethSays)]
#[must_use]
pub fn beth_says(text: &str, phrase: Option<String>) -> bool {
    match phrase {
        Some(p) => beth::ee_hit(text, &[p]).is_some(),
        None => beth::is_beth(text),
    }
}
