//! JavaScript's own string and number rules, where Rust's differ (the fixtures are cut from the TS, so we match it).

// A port of today's TypeScript, kept close to it so the fixtures match bit for bit.
#![allow(clippy::cast_possible_wrap, clippy::many_single_char_names)]

/// JS `String.prototype.trim` / `\s` whitespace.
pub(crate) fn is_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}'
    )
}

pub(crate) fn trim(s: &str) -> &str {
    s.trim_matches(is_space)
}

/// `Math.round`: halves go up, also below zero.
pub(crate) fn round(x: f64) -> f64 {
    let f = x.floor();
    if x - f >= 0.5 { f + 1.0 } else { f }
}

/// `s.slice(0, n)` counted in UTF-16 units. shortcut: a cut through a surrogate pair drops the whole character (a lone
/// surrogate isn't a Rust `char`), only for text with an emoji right at the limit.
pub(crate) fn slice_units(s: &str, n: usize) -> String {
    let mut used = 0;
    let mut out = String::new();
    for c in s.chars() {
        used += c.len_utf16();
        if used > n {
            break;
        }
        out.push(c);
    }
    out
}

pub(crate) fn len16(s: &str) -> usize {
    s.encode_utf16().count()
}

/// A JS number as `String(x)` / `JSON.stringify` writes it.
pub(crate) fn num(x: f64) -> String {
    if !x.is_finite() {
        return if x.is_nan() {
            "NaN".into()
        } else if x > 0.0 {
            "Infinity".into()
        } else {
            "-Infinity".into()
        };
    }
    if x == 0.0 {
        return "0".into();
    }
    let a = x.abs();
    if (1e-6..1e21).contains(&a) {
        return format!("{x}");
    }
    // exponent form: 1e+21, 1.5e-7
    let s = format!("{x:e}"); // 1e21, 1.5e-7
    match s.split_once('e') {
        Some((m, e)) if e.starts_with('-') => format!("{m}e{e}"),
        Some((m, e)) => format!("{m}e+{e}"),
        None => s,
    }
}

/// `x | 0` (`ToInt32`).
pub(crate) fn to_i32(x: f64) -> i32 {
    if !x.is_finite() {
        return 0;
    }
    (x.trunc().rem_euclid(4_294_967_296.0) as u32) as i32
}
