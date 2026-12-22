//! MIDI regions' notes and instruments.

use super::{HOUR, NOTES, SOUNDS, err};
use crate::jam::js::{get, int_in, n, plain, round, set, str_of};
use serde_json::{Value, json};

const TICKS_MAX: f64 = HOUR * 300.0 / 6000.0;
pub(super) const NOTE_COST: usize = 100;

pub(super) fn is_midi(c: Option<&Value>) -> bool {
    c.is_some_and(|c| c.get("notes").is_some_and(Value::is_array))
}

/// Samples to ticks (48 kHz, PPQ 480), symmetric.
pub(super) fn ticks_of(bpm: f64, samples: f64) -> f64 {
    let s = if samples > 0.0 {
        1.0
    } else if samples < 0.0 {
        -1.0
    } else {
        0.0
    };
    s * round(samples.abs() * bpm / 6000.0) + 0.0
}

pub(super) fn notes_where(notes: &[Value], ok: impl Fn(f64) -> bool) -> Vec<Value> {
    notes
        .chunks(4)
        .filter(|q| ok(q[0].as_f64().unwrap_or(f64::NAN)))
        .flatten()
        .cloned()
        .collect()
}

pub(super) fn rebase(notes: &[Value], k: f64) -> Vec<Value> {
    notes
        .iter()
        .enumerate()
        .map(|(i, x)| {
            if i % 4 == 0 {
                n(x.as_f64().unwrap_or(f64::NAN) - k)
            } else {
                x.clone()
            }
        })
        .collect()
}

/// Notes an app sent: whole numbers in range, ≤ NOTES, sorted by tick then key; `None` when not.
pub(super) fn notes_of(v: Option<&Value>) -> Option<Vec<Value>> {
    let a = v?.as_array()?;
    if a.len() % 4 != 0 || a.len() > NOTES * 4 {
        return None;
    }
    let mut q: Vec<[f64; 4]> = Vec::with_capacity(a.len() / 4);
    for c in a.chunks(4) {
        let t = int_in(Some(&c[0]), -TICKS_MAX, TICKS_MAX)?;
        let dur = int_in(Some(&c[1]), 1.0, TICKS_MAX)?;
        let key = int_in(Some(&c[2]), 0.0, 127.0)?;
        let vel = int_in(Some(&c[3]), 1.0, 127.0)?;
        q.push([t, dur, key, vel]);
    }
    q.sort_by(|a, b| (a[0] - b[0]).total_cmp(&0.0).then((a[2] - b[2]).total_cmp(&0.0)));
    Some(q.into_iter().flatten().map(n).collect())
}

pub(super) fn notes_bad() -> Value {
    err(format!(
        "A region holds up to {NOTES} notes: whole ticks, keys 0–127, velocities 1–127."
    ))
}

/// A track's sound an app sent, or `None`.
pub(super) fn instrument_of(s: Option<&Value>) -> Option<Value> {
    let s = s?;
    let kind = str_of(s, "kind");
    if let Some(k) = kind.filter(|k| SOUNDS.contains(k)) {
        return Some(json!({ "kind": k }));
    }
    let name = plain(get(s, "name"), 64);
    let cid = str_of(s, "cid").filter(|c| (1..=64).contains(&c.len()) && c.bytes().all(|b| b.is_ascii_hexdigit()));
    if kind != Some("plugin") || name.is_empty() {
        return None;
    }
    let cid = cid?;
    let mut o = json!({ "kind": "plugin", "name": name, "vendor": plain(get(s, "vendor"), 64), "cid": cid });
    if get(s, "rt") == Some(&Value::Bool(true)) {
        set(&mut o, "rt", true);
    }
    Some(o)
}
