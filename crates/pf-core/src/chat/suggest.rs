//! The message box's suggestion list (`chat-send.ts`): `@` people, `#` channels and `:` emoji, read from the text
//! before the caret. A pick replaces that text with the suggestion's `text`.

use std::sync::LazyLock;

use fancy_regex::Regex;

pub use crate::helpers::emoji::Suggestion;
use crate::helpers::emoji::{self, Emoji};
use crate::helpers::jsre;

static AT: LazyLock<Regex> =
    LazyLock::new(|| jsre::compile(r"(?:^|\s)@([^\s@]*)$", "").unwrap_or_else(|e| unreachable!("{e}")));
static HASH: LazyLock<Regex> =
    LazyLock::new(|| jsre::compile(r"(?:^|\s)#([^\s#]*)$", "").unwrap_or_else(|e| unreachable!("{e}")));

/// What was typed after the trigger at the end of `before`, and the text up to it.
fn typed<'a>(re: &Regex, before: &'a str) -> Option<(&'a str, &'a str)> {
    let g = re.captures(before).ok().flatten()?.get(1)?;
    Some((&before[..g.start()], g.as_str()))
}

fn starts(name: &str, typed: &str) -> bool {
    name.to_lowercase().starts_with(&typed.to_lowercase())
}

/// `@` and the start of a name: everyone, then the others here (not us).
pub fn people(before: &str, others: &[&str]) -> Option<Vec<Suggestion>> {
    let (head, t) = typed(&AT, before)?;
    Some(
        std::iter::once("everyone")
            .chain(others.iter().copied())
            .filter(|n| starts(n, t))
            .map(|n| Suggestion {
                text: format!("{head}{n} "),
                label: format!("@{n}"),
                pic: None,
                help: if n == "everyone" {
                    "Notify everyone here".into()
                } else {
                    String::new()
                },
            })
            .collect(),
    )
}

/// `#` and the start of a channel: a pick writes its link, `pf:<name>`, which every app draws as `# name`.
pub fn channels(before: &str, names: &[&str]) -> Option<Vec<Suggestion>> {
    let (head, t) = typed(&HASH, before)?;
    let head = &head[..head.len() - 1]; // the # goes: the link draws its own
    Some(
        names
            .iter()
            .filter(|n| starts(n, t))
            .map(|n| Suggestion {
                text: format!("{head}pf:{n} "),
                label: format!("# {n}"),
                pic: None,
                help: String::new(),
            })
            .collect(),
    )
}

/// Everything to suggest for the text before the caret (empty: none). People, then channels, then emoji.
pub fn suggestions(before: &str, others: &[&str], chans: &[&str], room: &[Emoji]) -> Vec<Suggestion> {
    people(before, others)
        .or_else(|| channels(before, chans))
        .or_else(|| emoji::suggestions(before, room, emoji::all()))
        .unwrap_or_default()
}

/// The picker's search: the one named that, else the first whose name starts with it ("fire": 🔥, not ❤️‍🔥), else
/// the first found (its Enter).
pub fn emoji_pick<'a>(search: &str, room: &'a [Emoji]) -> Option<&'a Emoji> {
    let q = emoji::query_of(search);
    let found = emoji::find(&q, room, emoji::all());
    found
        .iter()
        .find(|x| x.code == q)
        .or_else(|| found.iter().find(|x| x.code.starts_with(&q)))
        .or(found.first())
        .copied()
}

/// A picked GIF as the message it sends: its link with its size (`ww`, `hh`: friends reserve the room before it loads)
/// and the search it came from (`gq`, its caption), as `URLSearchParams` writes them.
pub fn gif_link(url: &str, w: Option<u32>, h: Option<u32>, q: &str) -> String {
    let mut params = Vec::new();
    if let (Some(w), Some(h)) = (w, h) {
        params.push(format!("ww={w}&hh={h}"));
    }
    if !q.is_empty() {
        let enc: String = q
            .bytes()
            .map(|b| match b {
                b' ' => "+".to_string(),
                b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'*' | b'-' | b'.' | b'_' => (b as char).to_string(),
                _ => format!("%{b:02X}"),
            })
            .collect();
        params.push(format!("gq={enc}"));
    }
    if params.is_empty() {
        return url.to_string();
    }
    let (base, hash) = url
        .split_once('#')
        .map_or((url, String::new()), |(b, h)| (b, format!("#{h}")));
    let sep = if base.contains('?') { '&' } else { '?' };
    format!("{base}{sep}{}{hash}", params.join("&"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gif_link_carries_its_size_and_search() {
        assert_eq!(
            gif_link("https://static.klipy.com/ii/a.gif", Some(220), Some(124), "big cat!"),
            "https://static.klipy.com/ii/a.gif?ww=220&hh=124&gq=big+cat%21"
        );
        assert_eq!(
            gif_link("https://x.y/a.gif?k=1", None, None, "dog"),
            "https://x.y/a.gif?k=1&gq=dog"
        );
        assert_eq!(gif_link("https://x.y/a.gif", None, Some(3), ""), "https://x.y/a.gif");
    }

    #[test]
    fn at_suggests_everyone_and_people_by_their_start() {
        let s = people("hi @an", &["Ann", "Andy", "Bob"]).unwrap_or_default();
        let labels: Vec<&str> = s.iter().map(|s| s.label.as_str()).collect();
        assert_eq!(labels, ["@Ann", "@Andy"]);
        assert_eq!(s[0].text, "hi @Ann ");
        assert_eq!(people("@", &["Bob"]).map(|s| s.len()), Some(2));
        assert_eq!(
            people("@e", &[]).map(|s| s[0].help.clone()).as_deref(),
            Some("Notify everyone here")
        );
        assert!(people("mail a@b", &["b"]).is_none(), "an address isn't a mention");
    }

    #[test]
    fn hash_suggests_channels_as_their_link() {
        let s = channels("see #ra", &["general", "random"]).unwrap_or_default();
        assert_eq!(s.len(), 1);
        assert_eq!(
            (s[0].text.as_str(), s[0].label.as_str()),
            ("see pf:random ", "# random")
        );
        assert!(channels("## big", &["general"]).is_none(), "a heading isn't a channel");
        assert!(channels("C#", &["general"]).is_none());
    }

    #[test]
    fn colon_suggests_emoji_and_the_search_picks_by_name() {
        let s = suggestions("so :jo", &[], &[], &[]);
        assert!(s.iter().any(|s| s.label == "😂"), "{s:?}");
        assert_eq!(suggestions("plain", &["a"], &["b"], &[]), []);
        assert_eq!(emoji_pick("fire", &[]).map(|e| e.e.as_str()), Some("🔥"));
    }
}
