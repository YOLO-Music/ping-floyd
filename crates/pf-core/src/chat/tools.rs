//! What you can do to a message: its tools bar and its menu (`messageTools` in today's message-actions.ts), the quick
//! reactions, and its `pf:` link.
use std::collections::BTreeMap;

use pf_proto::MsgId;

use crate::MessageVm;

/// The quick picks (shared/rules.ts `REACTIONS`).
pub const REACTIONS: [&str; 6] = ["👍", "❤️", "😂", "😮", "😢", "🔥"];

/// The bar's three reactions: your most used on this device (`reactUse`), then the quick picks.
#[must_use]
pub fn top_reactions(used: &BTreeMap<String, u32>) -> Vec<String> {
    let mut by_use: Vec<(&String, &u32)> = used.iter().collect();
    by_use.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
    let mut out: Vec<String> = Vec::with_capacity(3);
    for e in by_use.into_iter().map(|(e, _)| e.as_str()).chain(REACTIONS) {
        if out.len() == 3 {
            break;
        }
        if !out.iter().any(|x| x == e) {
            out.push(e.to_owned());
        }
    }
    out
}

/// One item of a message's menu, in today's order. `key` is its key on a selected message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    React,
    Reply,
    Forward,
    CopyText,
    CopyLink,
    MarkUnread,
    Message,
    Pin,
    Unpin,
    Save,
    Unsave,
    Edit,
    Delete,
}

impl Action {
    /// Its words.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::React => "Add reaction",
            Self::Reply => "Reply",
            Self::Forward => "Forward",
            Self::CopyText => "Copy text",
            Self::CopyLink => "Copy link",
            Self::MarkUnread => "Mark unread",
            Self::Message => "Message",
            Self::Pin => "Pin",
            Self::Unpin => "Unpin",
            Self::Save => "Save for later",
            Self::Unsave => "Remove from Saved",
            Self::Edit => "Edit",
            Self::Delete => "Delete",
        }
    }

    /// Its key on a selected message, as the menu shows it.
    #[must_use]
    pub fn key(self) -> Option<&'static str> {
        match self {
            Self::React => Some("+"),
            Self::Reply => Some("R"),
            Self::Edit => Some("E"),
            Self::Delete => Some("Del"),
            _ => None,
        }
    }
}

/// A key pressed on a selected message (`messageKeys`): r, e, +, Delete or Backspace.
#[must_use]
pub fn action_of_key(key: &str) -> Option<Action> {
    match key {
        "r" => Some(Action::Reply),
        "e" => Some(Action::Edit),
        "+" | "=" => Some(Action::React),
        "delete" | "backspace" => Some(Action::Delete),
        _ => None,
    }
}

/// Your own text message (not a poll, a forward or a file) can be edited.
#[must_use]
pub fn editable(m: &MessageVm) -> bool {
    m.mine && m.poll.is_none() && m.fwd.is_none() && m.file.is_none()
}

/// The menu of `m`: only a message the room stored (with an id) has one. `other` is whether its writer is someone else
/// still here (Message them); `saved` whether it's in your Saved list.
#[must_use]
pub fn actions(m: &MessageVm, am_admin: bool, other: bool, saved: bool) -> Vec<Action> {
    if m.id.is_none() {
        return Vec::new();
    }
    let mut out = vec![Action::React, Action::Reply];
    if m.file.is_none() {
        out.push(Action::Forward);
    }
    out.extend([Action::CopyText, Action::CopyLink, Action::MarkUnread]);
    if other {
        out.push(Action::Message);
    }
    out.push(if m.pinned { Action::Unpin } else { Action::Pin });
    out.push(if saved { Action::Unsave } else { Action::Save });
    if editable(m) {
        out.push(Action::Edit);
    }
    if m.mine || am_admin {
        out.push(Action::Delete);
    }
    out
}

/// A message's link: `pf:<channel>/<id>`.
#[must_use]
pub fn link_of(channel: &str, id: &MsgId) -> String {
    format!("pf:{channel}/{}", id.0)
}

/// The channel and id of a `pf:` link (the whole text), if it is one.
#[must_use]
pub fn parse_link(s: &str) -> Option<(String, MsgId)> {
    let (channel, id) = s.strip_prefix("pf:")?.rsplit_once('/')?;
    if channel.is_empty() || id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((channel.to_owned(), MsgId(id.parse().ok()?)))
}

/// A message's text without its file tag (`[file:id]` is for the app, never to be read out).
#[must_use]
pub fn untagged(text: &str) -> &str {
    text.find("[file:").map_or(text, |i| &text[..i]).trim()
}

/// What the reply bar and a reply's quote say about `m`: its text without a file tag, at most 100 characters.
#[must_use]
pub fn quote_text(text: &str) -> String {
    untagged(text).chars().take(100).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Delivery;
    use pf_proto::Ms;

    fn msg(mine: bool) -> MessageVm {
        MessageVm {
            key: "k".into(),
            id: Some(MsgId(4)),
            from: None,
            name: "a".into(),
            text: "hi".into(),
            ts: Ms(0),
            mine,
            edited: false,
            delivery: Delivery::Sent,
            pinned: false,
            reply: None,
            image: None,
            poll: None,
            reactions: Vec::new(),
            fwd: None,
            mentions_me: false,
            file: None,
            riff: None,
            system: false,
        }
    }

    #[test]
    fn top_three_are_yours_then_the_quick_picks() {
        assert_eq!(top_reactions(&BTreeMap::new()), ["👍", "❤️", "😂"]);
        let used = BTreeMap::from([("🎸".to_string(), 5), ("❤️".to_string(), 9)]);
        assert_eq!(top_reactions(&used), ["❤️", "🎸", "👍"]);
    }

    #[test]
    fn only_yours_edit_and_admins_delete() {
        let a = actions(&msg(false), false, true, false);
        assert!(!a.contains(&Action::Edit) && !a.contains(&Action::Delete) && a.contains(&Action::Message));
        assert!(actions(&msg(false), true, false, false).contains(&Action::Delete));
        let mine = actions(&msg(true), false, false, true);
        assert!(mine.contains(&Action::Edit) && mine.contains(&Action::Unsave));
        let mut pending = msg(true);
        pending.id = None;
        assert_eq!(actions(&pending, true, false, false), []);
    }

    #[test]
    fn links_round_trip() {
        assert_eq!(link_of("general", &MsgId(42)), "pf:general/42");
        assert_eq!(parse_link("pf:general/42"), Some(("general".into(), MsgId(42))));
        assert_eq!(parse_link("pf:general/x"), None);
        assert_eq!(parse_link("http://x/1"), None);
        assert_eq!(quote_text("look 📎 a.wav (1 MB) [file:abc]"), "look 📎 a.wav (1 MB)");
        assert_eq!(untagged("📎 a.wav (1 MB)\n[file:abc]"), "📎 a.wav (1 MB)");
        assert_eq!(action_of_key("r"), Some(Action::Reply));
    }
}
