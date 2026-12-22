//! Comps: the passes of a loop take and which plays where.

use super::{COMP, end_of};
use crate::jam::js::{def, del, get, int_in, list, n, nan, num, obj, put, same, set, truthy};
use serde_json::{Value, json};

/// The clip playing its lane `k`, or `None` (that pass has nothing in the window).
pub(super) fn pick_lane(c: &Value, k: usize) -> Option<Value> {
    let lanes = list(c, "lanes");
    let l = &lanes[k];
    let was = num(c, "lane").and_then(|i| lanes.get(i as usize).filter(|_| i >= 0.0 && i.fract() == 0.0));
    let blob = def(l, "blob").or_else(|| get(c, "blob")).cloned();
    let mut out = c.clone();
    let untrimmed = was.is_none_or(|w| {
        same(get(w, "start"), get(c, "start"))
            && same(get(w, "in"), get(c, "in"))
            && same(get(w, "length"), get(c, "length"))
    });
    if untrimmed {
        for f in ["start", "in", "length"] {
            put(&mut out, f, get(l, f).cloned());
        }
        set(&mut out, "lane", k);
        if !same(blob.as_ref(), get(c, "blob")) {
            del(&mut out, "end");
        }
    } else {
        let end = end_of(c, blob.as_ref());
        let own = truthy(get(l, "blob"));
        let lo = if own { nan(l, "in") } else { 0.0 };
        let hi = if own { nan(l, "in") + nan(l, "length") } else { end };
        let (mut start, mut length) = (nan(c, "start"), nan(c, "length"));
        let mut at = nan(l, "in") + (start - nan(l, "start"));
        if at < lo {
            (start, length, at) = (start + lo - at, length - (lo - at), lo);
        }
        length = length.min(hi - at);
        if length < 1.0 {
            return None;
        }
        set(&mut out, "start", n(start));
        set(&mut out, "in", n(at));
        set(&mut out, "length", n(length));
        set(&mut out, "end", n(end));
        set(&mut out, "lane", k);
    }
    del(&mut out, "comp");
    if !same(blob.as_ref(), get(c, "blob")) {
        put(&mut out, "blob", blob);
        put(&mut out, "ext", get(l, "ext").cloned());
        put(&mut out, "size", get(l, "size").cloned());
        if truthy(get(l, "drive")) {
            set(&mut out, "drive", true);
        } else {
            del(&mut out, "drive");
        }
        if truthy(get(l, "dry")) {
            put(&mut out, "dry", get(l, "dry").cloned());
        } else {
            del(&mut out, "dry");
        }
    }
    Some(out)
}

pub(super) fn piece(lane: Option<&Value>, from: f64) -> Value {
    obj([("lane", lane.cloned()), ("from", Some(n(from)))])
}

/// A comp cut to the window [from, from + length) of its clip, rebased to it; `None` for one with no pieces (a hostile
/// song's: TS throws there, so the room refuses).
pub(super) fn cut_comp(comp: &[Value], from: f64, length: f64) -> Option<Value> {
    let k = comp.iter().rposition(|s| nan(s, "from") <= from).unwrap_or(0);
    let mut out = vec![piece(get(comp.get(k)?, "lane"), 0.0)];
    out.extend(
        comp[k + 1..]
            .iter()
            .filter(|s| nan(s, "from") < from + length)
            .map(|s| piece(get(s, "lane"), nan(s, "from") - from)),
    );
    Some(Value::Array(out))
}

/// A comp sent by an app: `Some(Some(comp))`, `Some(None)` for null (none), `None` when it isn't one.
#[allow(clippy::option_option)] // null and not-a-comp differ
pub(super) fn comp_of(v: &Value, lanes: usize, length: f64) -> Option<Option<Value>> {
    if v.is_null() {
        return Some(None);
    }
    let a = v.as_array()?;
    if a.is_empty() || a.len() > COMP || lanes == 0 {
        return None;
    }
    let mut prev = f64::NAN;
    for (i, s) in a.iter().enumerate() {
        int_in(get(s, "lane"), 0.0, lanes as f64 - 1.0)?;
        let from = int_in(get(s, "from"), 0.0, length - 1.0)?;
        if (i > 0 && from <= prev) || (i == 0 && from != 0.0) {
            return None;
        }
        prev = from;
    }
    Some(Some(Value::Array(
        a.iter()
            .map(|s| json!({ "lane": s["lane"], "from": s["from"] }))
            .collect(),
    )))
}
