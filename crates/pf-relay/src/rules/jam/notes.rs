//! MIDI regions' notes and instruments.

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
use crate::rules::plain;

use serde_json::{Value, json};

use super::{JAM_NOTES, JAM_SOUNDS, TICKS_MAX, arr, clips_of, jam_int, js_round, numv, set};

// ---------- notes (MIDI)

pub(super) fn ticks_of(bpm: f64, samples: f64) -> f64 {
    let sign = if samples == 0.0 { 0.0 } else { samples.signum() };
    sign * js_round(samples.abs() * bpm / 6000.0)
}

pub(super) fn notes_where(n: &[f64], ok: impl Fn(f64) -> bool) -> Vec<f64> {
    n.chunks_exact(4).filter(|c| ok(c[0])).flatten().copied().collect()
}

pub(super) fn rebase(n: &[f64], k: f64) -> Vec<f64> {
    n.iter()
        .enumerate()
        .map(|(i, x)| if i % 4 == 0 { x - k } else { *x })
        .collect()
}

pub(super) fn notes_vec(c: &Value) -> Vec<f64> {
    arr(c, "notes").iter().map(|x| x.as_f64().unwrap_or(f64::NAN)).collect()
}

pub(super) fn notes_val(n: &[f64]) -> Value {
    Value::Array(n.iter().map(|x| numv(*x)).collect())
}

pub(super) fn notes_in(song: &Value) -> f64 {
    clips_of(song).iter().map(|c| arr(c, "notes").len() as f64 / 4.0).sum()
}

/// Notes an app sent: whole numbers in range, at most `JAM_NOTES`, sorted by time then key; `None` when not.
pub(super) fn notes_of(v: Option<&Value>) -> Option<Vec<f64>> {
    let a = v?.as_array()?;
    if a.len() % 4 != 0 || a.len() > JAM_NOTES * 4 {
        return None;
    }
    let mut n: Vec<[f64; 4]> = vec![];
    for q in a.chunks_exact(4) {
        let t = jam_int(q.first(), -TICKS_MAX, TICKS_MAX)?;
        let dur = jam_int(q.get(1), 1.0, TICKS_MAX)?;
        let key = jam_int(q.get(2), 0.0, 127.0)?;
        let vel = jam_int(q.get(3), 1.0, 127.0)?;
        n.push([t, dur, key, vel]);
    }
    n.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[2].total_cmp(&b[2])));
    Some(n.into_iter().flatten().collect())
}

fn is_hex_cid(s: &str) -> bool {
    (1..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// A track's sound an app sent, or `None`.
pub(super) fn instrument_of(s: Option<&Value>) -> Option<Value> {
    let kind = s.and_then(|s| s.get("kind")).and_then(Value::as_str);
    if let Some(k) = kind.filter(|k| JAM_SOUNDS.contains(k)) {
        return Some(json!({ "kind": k }));
    }
    let name = plain(s.and_then(|s| s.get("name")), 64);
    let cid = s
        .and_then(|s| s.get("cid"))
        .and_then(Value::as_str)
        .filter(|c| is_hex_cid(c))
        .unwrap_or("");
    if kind != Some("plugin") || name.is_empty() || cid.is_empty() {
        return None;
    }
    let mut o =
        json!({ "kind": "plugin", "name": name, "vendor": plain(s.and_then(|s| s.get("vendor")), 64), "cid": cid });
    if s.and_then(|s| s.get("rt")) == Some(&Value::Bool(true)) {
        set(&mut o, "rt", Value::Bool(true));
    }
    Some(o)
}
