//! What the fixture tests share: each port against `fixtures/*.json`, today's TypeScript run on generated and edge-case
//! inputs (`fixtures/gen-fixtures.mjs`).
// Tests may unwrap: a bad fixture should fail loudly.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use serde_json::{Value, json};

/// Numbers as `f64` (a fixture's `1` and a computed `1.0` are the same JSON number).
pub(crate) fn norm(v: &Value) -> Value {
    match v {
        Value::Number(n) => json!(n.as_f64()),
        Value::Array(a) => Value::Array(a.iter().map(norm).collect()),
        Value::Object(o) => Value::Object(o.iter().map(|(k, v)| (k.clone(), norm(v))).collect()),
        other => other.clone(),
    }
}

macro_rules! same {
    ($a:expr, $b:expr $(, $($m:tt)+)?) => {
        assert_eq!($crate::testing::ts::norm(&$a), $crate::testing::ts::norm(&$b) $(, $($m)+)?)
    };
}

pub(crate) fn load(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}

pub(crate) fn cases(v: &Value, name: &str) -> Vec<(Value, Value)> {
    v[name]
        .as_array()
        .unwrap_or_else(|| panic!("no {name}"))
        .iter()
        .map(|c| (c["in"].clone(), c["out"].clone()))
        .collect()
}

pub(crate) fn opt_str(v: &Value) -> Option<&str> {
    v.as_str()
}

pub(crate) use same;
