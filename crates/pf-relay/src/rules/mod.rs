//! Port of `shared/rules.ts`: the limits and validation both room servers share. Values are `serde_json::Value`
//! where the TypeScript reads untrusted JSON field by field, so a field of the wrong type is junk, never a panic.
use serde_json::Value;

pub mod chat;
pub mod jam;
pub mod text;

/// What the rules read of a member (`me`/`them` in rules.ts): never a socket.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Who {
    pub id: u32,
    pub name: String,
    /// SHA-256 hex of the install's ownerKey (the server-side `byKey`).
    pub by_key: Option<String>,
    pub by_keys: Vec<String>,
    pub admin: bool,
}

/// `byKeyOf(me)`: the entry's `byKey` field, if the member has one.
pub fn put_by_key(entry: &mut serde_json::Map<String, Value>, me: &Who) {
    if let Some(k) = &me.by_key {
        entry.insert("byKey".into(), Value::String(k.clone()));
    }
}

/// `myKey(x, me)`: the stored `byKey` is this member's (now or an older install key).
pub fn my_key(by_key: Option<&str>, me: &Who) -> bool {
    match (by_key, &me.by_key) {
        (Some(a), Some(b)) if a == b => true,
        (Some(a), _) => me.by_keys.iter().any(|k| k == a),
        _ => false,
    }
}

/// `str(s)`: a string field, else `""`.
pub fn str_of(v: Option<&Value>) -> &str {
    v.and_then(Value::as_str).unwrap_or("")
}

fn cleaned(c: char) -> bool {
    c.is_control() || ('\u{202a}'..='\u{202e}').contains(&c) || ('\u{2066}'..='\u{2069}').contains(&c)
}

/// `plain(s, max)`: control and bidi-override characters become spaces, trimmed, capped by characters.
pub fn plain(v: Option<&Value>, max: usize) -> String {
    plain_str(v.and_then(Value::as_str).unwrap_or(""), max)
}

/// `plain` for a string already in hand.
pub fn plain_str(s: &str, max: usize) -> String {
    let spaced: String = s.chars().map(|c| if cleaned(c) { ' ' } else { c }).collect();
    let collapsed = collapse_cleaned(s, &spaced);
    collapsed
        .trim()
        .chars()
        .take(max)
        .collect::<String>()
        .trim()
        .to_string()
}

// JS replaces each run `[\p{Cc}…]+` with ONE space: runs of cleaned characters collapse.
fn collapse_cleaned(orig: &str, _spaced: &str) -> String {
    let mut out = String::with_capacity(orig.len());
    let mut in_run = false;
    for c in orig.chars() {
        if cleaned(c) {
            if !in_run {
                out.push(' ');
            }
            in_run = true;
        } else {
            in_run = false;
            out.push(c);
        }
    }
    out
}
