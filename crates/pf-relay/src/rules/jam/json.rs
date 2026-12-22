//! Reading and writing the song's JSON as the TypeScript does.

#![allow(
    missing_docs,
    clippy::too_many_lines,
    clippy::float_cmp,
    clippy::similar_names,
    clippy::many_single_char_names,
    clippy::needless_pass_by_value,
    clippy::items_after_statements,
    clippy::type_complexity,
    clippy::too_many_arguments,
    clippy::unnecessary_wraps,
    clippy::collapsible_if,
    clippy::collapsible_else_if,
    clippy::manual_clamp,
    clippy::cast_possible_wrap,
    clippy::option_option,
    clippy::chunks_exact_to_as_chunks,
    clippy::doc_markdown,
    clippy::map_unwrap_or,
    clippy::single_match_else
)]
use crate::rules::{Who, put_by_key};

use serde_json::{Value, json};

/// `Math.round`: halves go up.
pub(super) fn js_round(x: f64) -> f64 {
    (x + 0.5).floor()
}

/// A number as JSON the way JS prints it: a whole value is an integer.
pub fn numv(x: f64) -> Value {
    if x.is_finite() && x.fract() == 0.0 && x.abs() < 9.0e15 {
        Value::from(x as i64)
    } else {
        serde_json::Number::from_f64(x).map_or(Value::Null, Value::Number)
    }
}

pub(super) fn fnum(v: &Value, k: &str) -> f64 {
    v.get(k).and_then(Value::as_f64).unwrap_or(f64::NAN)
}

/// `??`: absent and null are both "nothing".
pub(super) fn nn(v: Option<&Value>) -> Option<&Value> {
    v.filter(|x| !x.is_null())
}

pub(super) fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|x| x != 0.0 && !x.is_nan()),
        Some(Value::String(s)) => !s.is_empty(),
        Some(_) => true,
    }
}

/// `===` on two JSON values (numbers by value, so `1 === 1.0`); `undefined === undefined`.
pub(super) fn eqv(a: Option<&Value>, b: Option<&Value>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => match (x.as_f64(), y.as_f64()) {
            (Some(p), Some(q)) => p == q,
            _ => x == y,
        },
        _ => false,
    }
}

pub(super) fn set(v: &mut Value, k: &str, x: Value) {
    if let Some(m) = v.as_object_mut() {
        m.insert(k.to_string(), x);
    }
}

pub(super) fn del(v: &mut Value, k: &str) {
    if let Some(m) = v.as_object_mut() {
        m.remove(k);
    }
}

pub(super) fn set_opt(v: &mut Value, k: &str, x: Option<Value>) {
    match x {
        Some(x) => set(v, k, x),
        None => del(v, k),
    }
}

pub(super) fn set_f(v: &mut Value, k: &str, x: f64) {
    set(v, k, numv(x));
}

pub(super) fn copy_key(to: &mut Value, from: &Value, k: &str) {
    if let Some(x) = from.get(k) {
        set(to, k, x.clone());
    }
}

pub(super) fn arr<'a>(v: &'a Value, k: &str) -> &'a [Value] {
    v.get(k).and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

pub(super) fn tracks_of(song: &Value) -> &[Value] {
    arr(song, "tracks")
}

pub(super) fn clips_arr(track: &Value) -> &[Value] {
    arr(track, "clips")
}

pub(super) fn lanes_of(c: &Value) -> &[Value] {
    arr(c, "lanes")
}

pub(super) fn clips_of(song: &Value) -> Vec<&Value> {
    tracks_of(song).iter().flat_map(|t| clips_arr(t).iter()).collect()
}

pub(super) fn is_midi(c: &Value) -> bool {
    c.get("notes").is_some_and(Value::is_array)
}

pub(super) fn by_key_into(v: &mut Value, me: &Who) {
    if let Some(m) = v.as_object_mut() {
        put_by_key(m, me);
    }
}

pub(super) fn byk(x: &Value) -> Option<&str> {
    x.get("byKey").and_then(Value::as_str).filter(|s| !s.is_empty())
}

pub(super) fn js_max(it: impl IntoIterator<Item = f64>) -> f64 {
    it.into_iter().fold(f64::NEG_INFINITY, |a, b| {
        if a.is_nan() || b.is_nan() { f64::NAN } else { a.max(b) }
    })
}

pub(super) fn js_min(it: impl IntoIterator<Item = f64>) -> f64 {
    it.into_iter().fold(f64::INFINITY, |a, b| {
        if a.is_nan() || b.is_nan() { f64::NAN } else { a.min(b) }
    })
}

pub(super) fn chars(s: &str) -> usize {
    s.chars().count()
}

/// `Number.isInteger(v) && v >= lo && v <= hi`: the value as a number, or `None`.
pub fn jam_int(v: Option<&Value>, lo: f64, hi: f64) -> Option<f64> {
    let x = v?.as_f64()?;
    (x.is_finite() && x.fract() == 0.0 && x >= lo && x <= hi).then_some(x)
}

/// A finite number clamped to `lo..=hi`, else `None`.
pub fn jam_num(v: Option<&Value>, lo: f64, hi: f64) -> Option<f64> {
    let x = v?.as_f64()?;
    x.is_finite().then(|| x.max(lo).min(hi))
}

pub(super) fn bpm_of(v: Option<&Value>) -> Option<f64> {
    let x = v?.as_f64()?;
    (30.0..=300.0).contains(&x).then(|| js_round(x))
}

pub(super) fn is_int(v: Option<&Value>) -> Option<f64> {
    let x = v?.as_f64()?;
    (x.is_finite() && x.fract() == 0.0).then_some(x)
}

fn is_cc_bidi(c: char) -> bool {
    c.is_control() || ('\u{202a}'..='\u{202e}').contains(&c) || ('\u{2066}'..='\u{2069}').contains(&c)
}

pub(super) fn crlf(s: &str) -> String {
    s.replace("\r\n", "\n").replace('\r', "\n")
}

pub(super) fn blank_cc(s: &str) -> String {
    s.chars()
        .map(|c| if c != '\n' && is_cc_bidi(c) { ' ' } else { c })
        .collect()
}

/// JS `trim()`/`trimEnd()` whitespace.
pub(super) fn js_ws(c: char) -> bool {
    c.is_whitespace() || c == '\u{feff}'
}

pub(super) fn note_clean(v: &str) -> String {
    blank_cc(&crlf(v)).trim_matches(js_ws).to_string()
}

// ---------- owner keys

/// The app's ownerKey (in join): a random string of 22-64 word characters, else `None`.
pub fn owner_key_of(k: Option<&Value>) -> Option<String> {
    let s = k?.as_str()?;
    let ok = (22..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    ok.then(|| s.to_string())
}

/// An install's earlier ownerKeys: valid ones, no repeats, at most 2.
pub fn owner_keys_of(a: Option<&Value>) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for k in a.and_then(Value::as_array).map_or(&[][..], Vec::as_slice) {
        if let Some(s) = owner_key_of(Some(k)) {
            if !out.contains(&s) {
                out.push(s);
            }
        }
    }
    out.truncate(2);
    out
}

// ---------- eq (renderer/presets.ts)

/// A browser strip's EQ: bands in dB (±12, half dB), the mid's frequency and the high-pass; `None` when not an object.
pub fn eq_of(e: Option<&Value>) -> Option<Value> {
    let o = e?.as_object()?;
    let db = |k: &str| match o.get(k).and_then(Value::as_f64) {
        Some(v) if v.is_finite() => (js_round(v * 2.0) / 2.0).max(-12.0).min(12.0),
        _ => 0.0,
    };
    let freq = match o.get("freq").and_then(Value::as_f64) {
        Some(v) if v.is_finite() => js_round(v).max(40.0).min(10000.0),
        _ => 1000.0,
    };
    let hp = match o.get("hp").and_then(Value::as_f64) {
        Some(v) if v == 0.0 || v == 80.0 || v == 120.0 => v,
        _ => 0.0,
    };
    Some(
        json!({ "low": numv(db("low")), "mid": numv(db("mid")), "freq": numv(freq), "high": numv(db("high")), "hp": numv(hp) }),
    )
}

/// Any band off flat.
pub fn eq_on(e: Option<&Value>) -> bool {
    e.and_then(Value::as_object)
        .is_some_and(|o| ["low", "mid", "high", "hp"].iter().any(|k| truthy(o.get(*k))))
}
