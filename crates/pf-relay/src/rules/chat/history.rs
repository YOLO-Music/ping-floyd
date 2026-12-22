//! What a welcome carries: the history that fits and the read marks.

use super::{WELCOME_MAX, int_of, js_len, own_message, shown};
use crate::rules::Who;
use serde_json::Value;
use std::collections::HashMap;

fn fit_channel(msgs: &[Value], budget: usize) -> Vec<Value> {
    let mut out = Vec::new();
    let mut left = budget as i64;
    for m in msgs.iter().rev() {
        let mut m = m.clone();
        let mut size = js_len(&m.to_string()) as i64;
        if size > left
            && let Some(o) = m.as_object_mut()
            && o.contains_key("image")
        {
            o.remove("image");
            o.remove("w");
            o.remove("h");
            size = js_len(&m.to_string()) as i64;
        }
        if size > left {
            break;
        }
        left -= size;
        out.push(m);
    }
    out.reverse();
    out
}

/// `fitHistory`: a welcome's history within `WELCOME_MAX`.
pub fn fit_history(history: Vec<(String, Vec<Value>)>) -> Vec<(String, Vec<Value>)> {
    let mut sizes: Vec<(usize, usize)> = history
        .iter()
        .enumerate()
        .map(|(i, (_, m))| (i, js_len(&Value::Array(m.clone()).to_string())))
        .collect();
    sizes.sort_by_key(|s| s.1);
    let mut out: Vec<Option<Vec<Value>>> = vec![None; history.len()];
    let mut left = WELCOME_MAX as f64;
    let n = sizes.len();
    for (k, &(i, size)) in sizes.iter().enumerate() {
        let share = left / (n - k) as f64;
        if (size as f64) <= share {
            out[i] = Some(history[i].1.clone());
            left -= size as f64;
        } else {
            out[i] = Some(fit_channel(&history[i].1, share as usize));
            left -= share;
        }
    }
    history
        .into_iter()
        .zip(out)
        .map(|((c, m), o)| (c, o.unwrap_or(m)))
        .collect()
}

/// `historyFor`: shown history, and `mine` (ids of the member's own messages).
pub fn history_for(history: Vec<(String, Vec<Value>)>, me: &Who) -> (Vec<(String, Vec<Value>)>, Vec<Value>) {
    let mine: Vec<Value> = history
        .iter()
        .flat_map(|(_, m)| m.iter())
        .filter(|m| own_message(m, me))
        .filter_map(|m| m.get("id").cloned())
        .collect();
    let shown_h = history
        .into_iter()
        .map(|(c, m)| (c, m.iter().map(shown).collect()))
        .collect();
    (fit_history(shown_h), mine)
}

// ---------- reads (#744)
const READS_MAX: usize = 100;
pub fn reads_of(x: Option<&Value>, ok: &dyn Fn(&str) -> bool, now: u64) -> Vec<(String, i64)> {
    let Some(o) = x.and_then(Value::as_object) else {
        return vec![];
    };
    o.iter()
        .take(READS_MAX)
        .filter_map(|(c, ts)| {
            let ts = int_of(Some(ts))?;
            (c.chars().count() <= 100 && ts > 0 && ts as u64 <= now + 60_000 && ok(c)).then(|| (c.clone(), ts))
        })
        .collect()
}
pub fn newer_reads(a: Option<&HashMap<String, i64>>, b: Vec<(String, i64)>) -> Vec<(String, i64)> {
    b.into_iter()
        .filter(|(c, ts)| *ts > a.and_then(|a| a.get(c)).copied().unwrap_or(0))
        .collect()
}

/// `searchHit`/`searchMatch` live in `text`.
pub fn lite_of(l: Option<&Value>, channels: &[String]) -> Option<HashMap<String, f64>> {
    let l = l?.as_object()?;
    let since = l.get("since").and_then(Value::as_object);
    Some(
        channels
            .iter()
            .map(|c| {
                (
                    c.clone(),
                    since
                        .and_then(|s| s.get(c))
                        .and_then(Value::as_f64)
                        .filter(|f| f.is_finite())
                        .unwrap_or(0.0),
                )
            })
            .collect(),
    )
}
