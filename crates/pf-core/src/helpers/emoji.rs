//! The emoji picker's list, shortcodes and search (`renderer/emoji.ts` for the list, `chat-send.ts` for the rest).
//! The list is Unicode's emoji and CLDR names (Unicode License v3), kept as `fixtures/emoji_list.json`, which the
//! fixture script copies from the TS: a change there changes the data here.

use super::{js, jsre};
use fancy_regex::Regex;
use std::sync::LazyLock;
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

/// One emoji (or a room's own: `e` is `:name:` and `pic` its picture).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Emoji {
    pub e: String,
    pub name: String,
    pub group: String,
    /// The name as typed after a colon ("face with tears of joy" → `face_with_tears_of_joy`).
    pub code: String,
    pub pic: Option<String>,
}

/// Lower case, every run of other characters one `_`, none at the ends.
fn underscored(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            out.push(c);
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    let out = out.strip_prefix('_').unwrap_or(&out);
    out.strip_suffix('_').unwrap_or(out).to_string()
}

/// The shortcode of a CLDR name.
pub fn code_of(name: &str) -> String {
    underscored(
        &name
            .nfd()
            .filter(|c| !is_combining_mark(*c))
            .collect::<String>()
            .to_lowercase(),
    )
}

/// The picker's list from `[group, "emoji name|emoji name|…"]` pairs.
pub fn parse_list(groups: &[(String, String)]) -> Vec<Emoji> {
    groups
        .iter()
        .flat_map(|(group, list)| {
            list.split('|').map(move |s| {
                let (e, name) = s.split_once(' ').unwrap_or((s, ""));
                Emoji {
                    e: e.into(),
                    name: name.into(),
                    group: group.clone(),
                    code: code_of(name),
                    pic: None,
                }
            })
        })
        .collect()
}

/// Every emoji of the picker.
pub fn all() -> &'static [Emoji] {
    static ALL: LazyLock<Vec<Emoji>> = LazyLock::new(|| {
        let raw: serde_json::Value = serde_json::from_str(include_str!("fixtures/emoji_list.json")).unwrap_or_default();
        let groups: Vec<(String, String)> = raw
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|g| Some((g.get(0)?.as_str()?.to_string(), g.get(1)?.as_str()?.to_string())))
                    .collect()
            })
            .unwrap_or_default();
        parse_list(&groups)
    });
    &ALL
}

/// A room's own emoji (#288), as list entries: typed and sent as `:name:`.
pub fn room_emoji(room: &[(String, String)]) -> Vec<Emoji> {
    room.iter()
        .map(|(name, pic)| Emoji {
            e: format!(":{name}:"),
            name: name.clone(),
            group: "This room".into(),
            code: name.clone(),
            pic: Some(pic.clone()),
        })
        .collect()
}

/// Names starting with `q` first, then names with a word starting with it (":joy" finds face_with_tears_of_joy); the
/// room's first.
pub fn find<'a>(q: &str, room: &'a [Emoji], list: &'a [Emoji]) -> Vec<&'a Emoji> {
    let all = || room.iter().chain(list);
    let mut out: Vec<&Emoji> = all().filter(|x| x.code.starts_with(q)).collect();
    out.extend(all().filter(|x| !x.code.starts_with(q) && x.code.contains(&format!("_{q}"))));
    out
}

/// The picker's search box as a query for [`find`].
pub fn query_of(search: &str) -> String {
    underscored(&js::trim(search).to_lowercase())
}

/// One line of the `:` suggestion list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suggestion {
    pub text: String,
    pub label: String,
    pub pic: Option<String>,
    pub help: String,
}

static COLON: LazyLock<Regex> =
    LazyLock::new(|| jsre::compile(r"(?:^|\s):([\w+-]{2,})$", "").unwrap_or_else(|e| unreachable!("{e}")));

/// In the suggestion list: a colon and 2+ letters of a name at the end of `text`, like Discord. `None`: not typing one.
pub fn suggestions(text: &str, room: &[Emoji], list: &[Emoji]) -> Option<Vec<Suggestion>> {
    let typed = COLON.captures(text).ok().flatten()?.get(1)?.as_str().to_string();
    let q = underscored_keep(&typed.to_lowercase());
    let head = &text[..text.len() - typed.len() - 1];
    Some(
        find(&q, room, list)
            .into_iter()
            .take(8)
            .map(|x| Suggestion {
                text: format!("{head}{} ", x.e),
                label: if x.pic.is_some() { String::new() } else { x.e.clone() },
                pic: x.pic.clone(),
                help: format!(":{}:", x.code),
            })
            .collect(),
    )
}

/// `typed.toLowerCase().replace(/[^a-z0-9]+/g, '_')`: like [`underscored`] but the ends keep their `_`.
fn underscored_keep(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            out.push(c);
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    out
}
