//! Regions on the timeline: places, fades, comps and passes.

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

use serde_json::{Value, json};

use super::{
    HOUR, JAM_COMP, JAM_LANES, Place, arr, copy_key, del, end_of, eqv, fnum, is_int, jam_int, js_max, lanes_of, nn,
    numv, set, set_f, set_opt, truthy,
};

pub(super) fn place_of(start: Option<&Value>, at: Option<&Value>, length: Option<&Value>) -> Option<Place> {
    let start = jam_int(start, 0.0, HOUR)?;
    let at = match nn(at) {
        None => 0.0,
        a => jam_int(a, 0.0, HOUR)?,
    };
    let length = jam_int(length, 1.0, HOUR)?;
    Some(Place { start, at, length })
}

pub(super) fn place_msg(m: &Value) -> Option<Place> {
    place_of(m.get("start"), m.get("in"), m.get("length"))
}

pub(super) fn put_place(c: &mut Value, p: Place) {
    set_f(c, "start", p.start);
    set_f(c, "in", p.at);
    set_f(c, "length", p.length);
}

pub(super) fn place_val(p: Place) -> Value {
    json!({ "start": numv(p.start), "in": numv(p.at), "length": numv(p.length) })
}

/// Fades shortened to fit the clip: the fade-in keeps its length first.
pub(super) fn fit_fades(mut c: Value) -> Value {
    let length = fnum(&c, "length");
    if let Some(fi) = c.get("fadeIn").and_then(Value::as_f64) {
        if fi > length {
            set_f(&mut c, "fadeIn", length);
        }
    }
    let fin = nn(c.get("fadeIn")).and_then(Value::as_f64).unwrap_or(0.0);
    if let Some(fo) = c.get("fadeOut").and_then(Value::as_f64) {
        if fo > length - fin {
            set_f(&mut c, "fadeOut", length - fin);
        }
    }
    c
}

pub(super) type Comp = Vec<(f64, f64)>;

pub(super) fn comp_of_val(c: &Value) -> Comp {
    arr(c, "comp")
        .iter()
        .map(|s| (fnum(s, "lane"), fnum(s, "from")))
        .collect()
}

pub(super) fn comp_val(c: &[(f64, f64)]) -> Value {
    Value::Array(
        c.iter()
            .map(|(l, f)| json!({ "lane": numv(*l), "from": numv(*f) }))
            .collect(),
    )
}

/// A comp cut to the window `[from, from + length)` of its clip, rebased to it.
pub(super) fn cut_comp(comp: &[(f64, f64)], from: f64, length: f64) -> Comp {
    let Some(k) = comp
        .iter()
        .rposition(|s| s.1 <= from)
        .or(Some(0))
        .filter(|k| *k < comp.len())
    else {
        return vec![];
    };
    let mut out = vec![(comp[k].0, 0.0)];
    out.extend(
        comp.iter()
            .skip(k + 1)
            .filter(|s| s.1 < from + length)
            .map(|s| (s.0, s.1 - from)),
    );
    out
}

/// A comp sent by an app: `Some(None)` is null (none), `Some(Some(..))` a valid comp, `None` not a comp.
pub(super) fn comp_of(v: &Value, lanes: Option<&Value>, length: f64) -> Option<Option<Value>> {
    if v.is_null() {
        return Some(None);
    }
    let a = v.as_array()?;
    let nl = lanes.and_then(Value::as_array).map_or(0, Vec::len);
    if a.is_empty() || a.len() > JAM_COMP || nl == 0 {
        return None;
    }
    let mut prev: Option<f64> = None;
    let mut out: Comp = vec![];
    for s in a {
        jam_int(s.get("lane"), 0.0, nl as f64 - 1.0)?;
        let from = jam_int(s.get("from"), 0.0, length - 1.0)?;
        match prev {
            Some(p) if from <= p => return None,
            None if from != 0.0 => return None,
            _ => {}
        }
        prev = Some(from);
        out.push((fnum(s, "lane"), from));
    }
    Some(Some(comp_val(&out)))
}

/// The clip playing its lane `k`, or `None` (that pass has nothing in the window).
pub(super) fn pick_lane(c: &Value, k: usize) -> Option<Value> {
    let l = lanes_of(c).get(k)?;
    let was = is_int(c.get("lane")).and_then(|i| if i >= 0.0 { lanes_of(c).get(i as usize) } else { None });
    let blob = nn(l.get("blob")).or_else(|| c.get("blob"));
    let same_blob = eqv(blob, c.get("blob"));
    let mut n;
    if was.is_none_or(|w| {
        fnum(w, "start") == fnum(c, "start") && fnum(w, "in") == fnum(c, "in") && fnum(w, "length") == fnum(c, "length")
    }) {
        n = c.clone();
        set(&mut n, "start", l.get("start").cloned().unwrap_or(Value::Null));
        set(&mut n, "in", l.get("in").cloned().unwrap_or(Value::Null));
        set(&mut n, "length", l.get("length").cloned().unwrap_or(Value::Null));
        set_f(&mut n, "lane", k as f64);
        if !same_blob {
            del(&mut n, "end");
        }
    } else {
        let end = end_of(c, blob);
        let (lo, hi) = if truthy(l.get("blob")) {
            (fnum(l, "in"), fnum(l, "in") + fnum(l, "length"))
        } else {
            (0.0, end)
        };
        let (mut start, mut length) = (fnum(c, "start"), fnum(c, "length"));
        let mut at = fnum(l, "in") + (start - fnum(l, "start"));
        if at < lo {
            (start, length, at) = (start + lo - at, length - (lo - at), lo);
        }
        length = length.min(hi - at);
        if length < 1.0 || length.is_nan() {
            return None;
        }
        n = c.clone();
        set_f(&mut n, "start", start);
        set_f(&mut n, "in", at);
        set_f(&mut n, "length", length);
        set_f(&mut n, "end", end);
        set_f(&mut n, "lane", k as f64);
    }
    del(&mut n, "comp");
    if !same_blob {
        set_opt(&mut n, "blob", blob.cloned());
        set_opt(&mut n, "ext", l.get("ext").cloned());
        set_opt(&mut n, "size", l.get("size").cloned());
        if truthy(l.get("drive")) {
            set(&mut n, "drive", Value::Bool(true));
        } else {
            del(&mut n, "drive");
        }
        if truthy(l.get("dry")) {
            set_opt(&mut n, "dry", l.get("dry").cloned());
        } else {
            del(&mut n, "dry");
        }
    }
    Some(n)
}

/// A take recorded over clip `c` (Logic's take folder): its passes become new lanes of `c`, each with the take's file.
/// `None`: no pass over `c`, or past `JAM_LANES` (a clip of its own).
pub(super) fn into_folder(c: &Value, passes: &[Place], file: &Value, pieces: f64) -> Option<Value> {
    let end = fnum(c, "start") + fnum(c, "length");
    let add: Vec<Value> = passes
        .iter()
        .map(|p| {
            let mut o = place_val(*p);
            if let Some(f) = file.as_object() {
                for (k, v) in f {
                    set(&mut o, k, v.clone());
                }
            }
            o
        })
        .collect();
    let own = |l: &Value| {
        let mut o = json!({});
        for k in ["start", "in", "length"] {
            copy_key(&mut o, l, k);
        }
        for k in ["blob", "ext", "size", "by"] {
            copy_key(&mut o, c, k);
        }
        if truthy(c.get("byKey")) {
            copy_key(&mut o, c, "byKey");
        }
        if truthy(c.get("drive")) {
            set(&mut o, "drive", Value::Bool(true));
        }
        if truthy(c.get("dry")) {
            copy_key(&mut o, c, "dry");
        }
        o
    };
    let old: Vec<Value> = if c.get("lanes").is_some_and(|l| truthy(Some(l))) {
        lanes_of(c)
            .iter()
            .map(|l| if truthy(l.get("blob")) { l.clone() } else { own(l) })
            .collect()
    } else {
        vec![own(c)]
    };
    let cstart = fnum(c, "start");
    if !add
        .iter()
        .any(|p| fnum(p, "start") < end && fnum(p, "start") + fnum(p, "length") > cstart)
        || old.len() + add.len() > JAM_LANES
    {
        return None;
    }
    let longest = js_max(add.iter().map(|p| fnum(p, "length")));
    let k = old.len() + add.iter().rposition(|p| fnum(p, "length") == longest).unwrap_or(0);
    let mut n = c.clone();
    let mut lanes = old.clone();
    lanes.extend(add);
    let l = lanes.get(k).cloned().unwrap_or(Value::Null);
    set(&mut n, "lanes", Value::Array(lanes));
    if truthy(c.get("lanes")) {
        set_opt(&mut n, "lane", c.get("lane").cloned());
    } else {
        set(&mut n, "lane", json!(0));
    }
    let a = cstart.min(fnum(&l, "start"));
    let b = end.max(fnum(&l, "start") + fnum(&l, "length"));
    let lane_n = nn(n.get("lane")).and_then(Value::as_f64).unwrap_or(f64::NAN);
    let base: Comp = if truthy(n.get("comp")) {
        comp_of_val(&n)
    } else {
        vec![(lane_n, 0.0)]
    }
    .into_iter()
    .map(|(lane, from)| {
        (
            lane,
            if from == 0.0 || from.is_nan() {
                from
            } else {
                from + cstart - a
            },
        )
    })
    .collect();
    let from = fnum(&l, "start") - a;
    let to = from + fnum(&l, "length");
    let at = |x: f64| {
        base.iter()
            .rfind(|s| s.1 <= x)
            .or(base.first())
            .map_or(f64::NAN, |s| s.0)
    };
    let mut all: Comp = base.iter().filter(|s| s.1 < from).copied().collect();
    all.push((k as f64, from));
    if to < b - a {
        all.push((at(to), to));
    }
    all.extend(base.iter().filter(|s| s.1 > to).copied());
    let mut comp: Comp = vec![];
    for s in all {
        if comp.last().is_none_or(|p| p.0 != s.0) {
            comp.push(s);
        }
    }
    if comp.len() as f64 > (JAM_COMP as f64).min(pieces) {
        return Some(n);
    }
    let mut w = if a < cstart || comp.len() == 1 {
        let mut tmp = n.clone();
        put_place(
            &mut tmp,
            Place {
                start: fnum(&l, "start"),
                at: fnum(&l, "in"),
                length: fnum(&l, "length"),
            },
        );
        set_f(&mut tmp, "lane", k as f64);
        let mut w = pick_lane(&tmp, k).unwrap_or_else(|| json!({}));
        set_f(&mut w, "length", b - a);
        w
    } else {
        let mut w = n;
        set_f(&mut w, "length", b - a);
        w
    };
    if comp.len() > 1 {
        set(&mut w, "comp", comp_val(&comp));
    } else {
        del(&mut w, "comp");
    }
    Some(fit_fades(w))
}
