//! Searching the chat.

#![allow(clippy::ref_option, clippy::many_single_char_names)]

use serde_json::{Map, Value, json};

use super::{IMAGE_EXT, LINK, SEARCH_HAS, js_len, js_trim, test, truthy};
use crate::rules::plain;

// ---------- search

/// A validated message search: `q` (may be empty when a filter is there) and the optional filters.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SearchSpec {
    /// The text to look for.
    pub q: String,
    /// A sender's name.
    pub from: Option<String>,
    /// A channel.
    pub in_channel: Option<String>,
    /// One of `SEARCH_HAS`.
    pub has: Option<String>,
    /// Exclusive upper bound, ms.
    pub before: Option<i64>,
    /// Exclusive lower bound, ms.
    pub after: Option<i64>,
}
impl SearchSpec {
    /// `{ q, from?, in?, has?, before?, after? }` as JSON.
    pub fn to_json(&self) -> Value {
        let mut m = Map::new();
        m.insert("q".into(), json!(self.q));
        if let Some(v) = &self.from {
            m.insert("from".into(), json!(v));
        }
        if let Some(v) = &self.in_channel {
            m.insert("in".into(), json!(v));
        }
        if let Some(v) = &self.has {
            m.insert("has".into(), json!(v));
        }
        if let Some(v) = self.before {
            m.insert("before".into(), json!(v));
        }
        if let Some(v) = self.after {
            m.insert("after".into(), json!(v));
        }
        Value::Object(m)
    }
}

/// rules.ts `searchQuery`: the query (cleaned, ≤ 100 characters), or `None` when under 2.
pub fn search_query(q: Option<&Value>) -> Option<String> {
    let s = plain(q, 100);
    (js_len(&s) >= 2).then_some(s)
}

/// rules.ts `searchSpec`: a whole `{ t: 'search', q, from?, in?, has?, before?, after? }` message validated, or `None`.
pub fn search_spec(msg: &Value) -> Option<Value> {
    spec_of_msg(msg).map(|s| s.to_json())
}
fn spec_of_msg(msg: &Value) -> Option<SearchSpec> {
    let q = search_query(msg.get("q")).unwrap_or_default();
    let name = |k: &str, n: usize| {
        msg.get(k)
            .and_then(Value::as_str)
            .filter(|v| !js_trim(v).is_empty() && js_len(v) <= n)
            .map(|v| js_trim(v).to_string())
    };
    let ts = |k: &str| {
        msg.get(k)
            .and_then(Value::as_f64)
            .filter(|v| (0.0..8.64e15).contains(v))
            .map(|v| v.floor() as i64)
    };
    let spec = SearchSpec {
        q,
        from: name("from", 40),
        in_channel: name("in", 50),
        has: msg
            .get("has")
            .and_then(Value::as_str)
            .filter(|h| SEARCH_HAS.contains(h))
            .map(str::to_string),
        before: ts("before"),
        after: ts("after"),
    };
    let any = spec.from.is_some()
        || spec.in_channel.is_some()
        || spec.has.is_some()
        || spec.before.is_some()
        || spec.after.is_some();
    (!spec.q.is_empty() || any).then_some(spec)
}

/// rules.ts `searchMatch`: whether stored message `e` passes a spec made by [`search_spec`].
pub fn search_match(spec: &Value, e: &Value) -> bool {
    let n = |k: &str| spec.get(k).and_then(Value::as_str).map(str::to_string);
    let t = |k: &str| spec.get(k).and_then(Value::as_i64);
    let s = SearchSpec {
        q: n("q").unwrap_or_default(),
        from: n("from"),
        in_channel: n("in"),
        has: n("has"),
        before: t("before"),
        after: t("after"),
    };
    spec_match(&s, e)
}
fn spec_match(s: &SearchSpec, e: &Value) -> bool {
    if truthy(e.get("deleted")) || truthy(e.get("system")) {
        return false;
    }
    let Some(text) = e.get("text").and_then(Value::as_str) else {
        return false;
    };
    let ts = e.get("ts").and_then(Value::as_f64);
    let same = |want: &Option<String>, have: Option<&Value>| {
        want.as_ref().is_none_or(|w| {
            have.and_then(Value::as_str)
                .is_some_and(|h| h.to_lowercase() == w.to_lowercase())
        })
    };
    (s.q.is_empty() || text.to_lowercase().contains(&s.q.to_lowercase()))
        && same(&s.from, e.get("name"))
        && same(&s.in_channel, e.get("channel"))
        && s.before
            .filter(|b| *b != 0)
            .is_none_or(|b| ts.is_some_and(|t| t < b as f64))
        && s.after
            .filter(|a| *a != 0)
            .is_none_or(|a| ts.is_some_and(|t| t > a as f64))
        && match s.has.as_deref() {
            None => true,
            Some("link") => test(&LINK, text),
            Some("file") => text.contains("[file:"),
            Some("image") => truthy(e.get("image")) || test(&IMAGE_EXT, text),
            Some("riff") => truthy(e.get("riff")),
            Some(_) => false,
        }
}

/// rules.ts `searchHit`: `{ channel, name, text, ts }` of a stored message (no picture: results stay small).
pub fn search_hit(e: &Value) -> Value {
    let mut m = Map::new();
    for k in ["channel", "name", "text", "ts"] {
        if let Some(v) = e.get(k) {
            m.insert(k.into(), v.clone());
        }
    }
    Value::Object(m)
}
