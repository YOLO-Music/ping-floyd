//! The few JavaScript semantics the rules port leans on, over `serde_json::Value`: a song is today's JSON, unknown fields
//! and all (a newer app's fields stay, as `{...clip}` keeps them), so the port works on the JSON itself. `None` is
//! JavaScript's `undefined` (an absent key); `Some(Value::Null)` is `null`.

// A line-for-line port of JavaScript: its exact float compares, its short names and its long switch stay as they are, so
// the two read side by side (and the fixtures hold them equal).
#![allow(
    clippy::float_cmp,
    clippy::many_single_char_names,
    clippy::too_many_lines,
    clippy::cast_possible_wrap
)]

use serde_json::{Map, Value};

pub(crate) type Obj = Map<String, Value>;

/// `v[k]`, `null` included (`!== undefined`).
pub(crate) fn get<'a>(v: &'a Value, k: &str) -> Option<&'a Value> {
    v.get(k)
}

/// `v[k] ?? …`: absent and `null` alike.
pub(crate) fn def<'a>(v: &'a Value, k: &str) -> Option<&'a Value> {
    v.get(k).filter(|x| !x.is_null())
}

pub(crate) fn has(v: &Value, k: &str) -> bool {
    v.get(k).is_some()
}

/// A number field (anything else is `None`, as `typeof … === 'number'`).
pub(crate) fn num(v: &Value, k: &str) -> Option<f64> {
    v.get(k).and_then(Value::as_f64)
}

/// A number field, NaN when it isn't one (JavaScript's arithmetic on `undefined`).
pub(crate) fn nan(v: &Value, k: &str) -> f64 {
    num(v, k).unwrap_or(f64::NAN)
}

pub(crate) fn str_of<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(Value::as_str)
}

/// An array field, empty when absent or not an array.
pub(crate) fn list<'a>(v: &'a Value, k: &str) -> &'a [Value] {
    v.get(k).and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

/// Sets `k` (`None`: deletes it, as spreading `undefined` and `JSON.stringify` do).
pub(crate) fn put(v: &mut Value, k: &str, x: Option<Value>) {
    if let Some(o) = v.as_object_mut() {
        match x {
            Some(x) => {
                o.insert(k.to_owned(), x);
            }
            None => {
                o.remove(k);
            }
        }
    }
}

pub(crate) fn set(v: &mut Value, k: &str, x: impl Into<Value>) {
    put(v, k, Some(x.into()));
}

pub(crate) fn del(v: &mut Value, k: &str) {
    put(v, k, None);
}

/// A number as `JSON.stringify` writes it: a whole number without a fraction, `-0` as `0`.
pub(crate) fn n(x: f64) -> Value {
    if x.fract() == 0.0 && x.abs() < 9.007_199_254_740_992e15 {
        #[allow(clippy::cast_possible_truncation)] // whole and within ±2^53 here
        return Value::from(x as i64);
    }
    serde_json::Number::from_f64(x).map_or(Value::Null, Value::Number)
}

/// `Number.isInteger(v) && lo <= v && v <= hi` (rules.ts jamInt).
pub(crate) fn int_in(v: Option<&Value>, lo: f64, hi: f64) -> Option<f64> {
    let x = v?.as_f64()?;
    (x.fract() == 0.0 && x >= lo && x <= hi).then_some(x)
}

/// A finite number clamped to [lo, hi] (rules.ts jamNum).
pub(crate) fn num_in(v: Option<&Value>, lo: f64, hi: f64) -> Option<f64> {
    v?.as_f64().filter(|x| x.is_finite()).map(|x| x.clamp(lo, hi))
}

/// `Number.isInteger`.
pub(crate) fn is_int(v: Option<&Value>) -> bool {
    v.and_then(Value::as_f64).is_some_and(|x| x.fract() == 0.0)
}

/// `JSON.stringify(a) === JSON.stringify(b)` up to key order: numbers by value (serde keeps `1` and `1.0` apart).
pub(crate) fn deep_eq(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        (Value::Array(x), Value::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(x, y)| deep_eq(x, y)),
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| deep_eq(v, w)))
        }
        _ => a == b,
    }
}

/// JavaScript truthiness.
pub(crate) fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(x)) => x.as_f64().is_some_and(|x| x != 0.0 && !x.is_nan()),
        Some(Value::String(s)) => !s.is_empty(),
        Some(_) => true,
    }
}

/// `a === b` for the primitives ids are (objects never are the same object here).
pub(crate) fn same(a: Option<&Value>, b: Option<&Value>) -> bool {
    match (a, b) {
        (None, None) | (Some(Value::Null), Some(Value::Null)) => true,
        (Some(Value::Number(x)), Some(Value::Number(y))) => x.as_f64() == y.as_f64(),
        (Some(Value::String(x)), Some(Value::String(y))) => x == y,
        (Some(Value::Bool(x)), Some(Value::Bool(y))) => x == y,
        _ => false,
    }
}

/// `Math.round`: halves go up, also below zero.
pub(crate) fn round(x: f64) -> f64 {
    let f = x.floor();
    if x - f >= 0.5 { f + 1.0 } else { f }
}

fn js_space(c: char) -> bool {
    // String.prototype.trim's WhiteSpace and LineTerminator: Rust's `char::is_whitespace` differs at U+0085 and U+FEFF
    matches!(c, '\u{9}'..='\u{d}' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}')
}

pub(crate) fn trim(s: &str) -> &str {
    s.trim_matches(js_space)
}

pub(crate) fn trim_end(s: &str) -> &str {
    s.trim_end_matches(js_space)
}

/// `\p{Cc}` and the bidi overrides and isolates rules.ts strips.
fn unsafe_char(c: char) -> bool {
    c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// rules.ts `plain`: one line of plain text, at most `max` characters (code points), or `''`.
pub(crate) fn plain(v: Option<&Value>, max: usize) -> String {
    let Some(Value::String(s)) = v else {
        return String::new();
    };
    let mut out = String::with_capacity(s.len());
    let mut run = false;
    for c in s.chars() {
        if unsafe_char(c) {
            if !run {
                out.push(' ');
            }
            run = true;
        } else {
            out.push(c);
            run = false;
        }
    }
    let cut: String = trim(&out).chars().take(max).collect();
    trim(&cut).to_owned()
}

/// Line breaks kept as `\n`, every other unsafe character a space (rules.ts noteClean and a song's text), not trimmed.
pub(crate) fn lines_clean(s: &str) -> String {
    s.replace("\r\n", "\n")
        .replace('\r', "\n")
        .chars()
        .map(|c| if c != '\n' && unsafe_char(c) { ' ' } else { c })
        .collect()
}

/// `[...s].length`.
pub(crate) fn chars(s: &str) -> usize {
    s.chars().count()
}

/// `x || 0`-style: a number field or 0.
pub(crate) fn or0(v: &Value, k: &str) -> f64 {
    num(v, k).unwrap_or(0.0)
}

pub(crate) fn obj(pairs: impl IntoIterator<Item = (&'static str, Option<Value>)>) -> Value {
    let mut o = Obj::new();
    for (k, v) in pairs {
        if let Some(v) = v {
            o.insert(k.to_owned(), v);
        }
    }
    Value::Object(o)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn plain_matches_rules_ts() {
        assert_eq!(plain(Some(&json!("  a\u{0}\u{7}b  ")), 40), "a b");
        assert_eq!(plain(Some(&json!("\u{feff}x\u{feff}")), 40), "x");
        assert_eq!(plain(Some(&json!("🎸🎸🎸")), 2), "🎸🎸");
        assert_eq!(plain(Some(&json!(3)), 40), "");
    }

    #[test]
    fn numbers_as_json_writes_them() {
        assert_eq!(n(-0.0), json!(0));
        assert_eq!(n(2.0), json!(2));
        assert_eq!(n(2.5), json!(2.5));
        assert_eq!(round(-2.5), -2.0);
        assert_eq!(round(0.499_999_999_999_999_94), 0.0);
    }
}
