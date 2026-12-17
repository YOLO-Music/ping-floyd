//! The message box's memory (`chat-send.ts`): drafts per channel, ↑ recall of your earlier messages, and the text a
//! "Slow down" refusal puts back. The desktop keeps the drafts in a file in its settings folder.

use std::collections::BTreeMap;

use pf_proto::MsgId;

/// Milliseconds since the epoch.
type Now = u64;
use serde::{Deserialize, Serialize};

use crate::vm::{Delivery, MessageVm};

/// At most this many drafts a room, the newest kept.
pub const DRAFT_MAX: usize = 50;
/// A draft older than this is dropped (7 days).
pub const DRAFT_AGE: Now = 7 * 86_400_000;
/// A draft typed this recently opens its channel at launch (an hour).
const DRAFT_RECENT: Now = 3_600_000;

/// One half-typed message and when it was last changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Draft {
    pub t: String,
    pub at: Now,
}

/// Every room's drafts: room URL → channel → draft. Not a DM's: DMs are live only.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Drafts(BTreeMap<String, BTreeMap<String, Draft>>);

impl Drafts {
    /// Read from the drafts file; a broken one is no drafts, and old or empty ones go.
    pub fn parse(json: &str, now: Now) -> Self {
        let mut d: Self = serde_json::from_str(json).unwrap_or_default();
        for room in d.0.values_mut() {
            room.retain(|_, x| !x.t.trim().is_empty() && x.at + DRAFT_AGE > now);
            while room.len() > DRAFT_MAX {
                let oldest = room.iter().min_by_key(|(_, x)| x.at).map(|(c, _)| c.clone());
                oldest.map(|c| room.remove(&c));
            }
        }
        d.0.retain(|_, r| !r.is_empty());
        d
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(&self.0).unwrap_or_default()
    }

    fn live(&self, room: &str, now: Now) -> impl Iterator<Item = (&String, &Draft)> {
        self.0
            .get(room)
            .into_iter()
            .flatten()
            .filter(move |(_, x)| x.at + DRAFT_AGE > now)
    }

    /// The channel's draft, if it has a live one.
    pub fn get(&self, room: &str, channel: &str, now: Now) -> Option<&str> {
        self.live(room, now)
            .find(|(c, _)| *c == channel)
            .map(|(_, x)| x.t.as_str())
    }

    /// Keeps `text` as the channel's draft (blank: drops it). True when the channel's pencil came or went.
    pub fn set(&mut self, room: &str, channel: &str, text: &str, now: Now) -> bool {
        let had = self.get(room, channel, now).is_some();
        let r = self.0.entry(room.to_string()).or_default();
        if text.trim().is_empty() {
            r.remove(channel);
        } else {
            r.insert(
                channel.to_string(),
                Draft {
                    t: text.into(),
                    at: now,
                },
            );
            if r.len() > DRAFT_MAX
                && let Some(c) = r.iter().min_by_key(|(_, x)| x.at).map(|(c, _)| c.clone())
            {
                r.remove(&c);
            }
        }
        if r.is_empty() {
            self.0.remove(room);
        }
        had != self.get(room, channel, now).is_some()
    }

    /// The channels with a draft (their pencils).
    pub fn marked(&self, room: &str, now: Now) -> Vec<&str> {
        self.live(room, now).map(|(c, _)| c.as_str()).collect()
    }

    /// At launch: the channel you were typing in within the hour, so the app opens there.
    pub fn recent(&self, room: &str, now: Now) -> Option<&str> {
        self.live(room, now)
            .max_by_key(|(_, x)| x.at)
            .filter(|(_, x)| now.saturating_sub(x.at) < DRAFT_RECENT)
            .map(|(c, _)| c.as_str())
    }
}

/// A "Slow down" refusal of a message we sent in the last 5 s puts its text back in an empty box.
pub fn slow_down_restores(notice: &str, sent_ago: Now) -> bool {
    notice.starts_with("Slow down: too many messages") && sent_ago <= 5000
}

/// One of your messages ↑ can bring back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recalled {
    pub key: String,
    pub id: MsgId,
    pub text: String,
}

/// While the box shows a recalled message: the list (newest first), which one, and what the box held before.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recall {
    pub list: Vec<Recalled>,
    pub i: usize,
    pub before: String,
}

impl Recall {
    /// ↑ from the box: your own plain messages in the channel, newest first. `None`: nothing of yours here.
    pub fn start(messages: &[MessageVm], before: &str) -> Option<Self> {
        let list: Vec<Recalled> = messages
            .iter()
            .rev()
            .filter(|m| m.mine && m.delivery == Delivery::Sent && m.poll.is_none() && m.fwd.is_none())
            .filter(|m| m.file.is_none() && m.image.is_none())
            .filter_map(|m| {
                Some(Recalled {
                    key: m.key.clone(),
                    id: m.id.clone()?,
                    text: m.text.clone(),
                })
            })
            .collect();
        (!list.is_empty()).then(|| Self {
            list,
            i: 0,
            before: before.into(),
        })
    }

    pub fn current(&self) -> &Recalled {
        &self.list[self.i.min(self.list.len() - 1)]
    }

    /// ↑ again: an older one (stays on the oldest).
    pub fn older(&mut self) {
        self.i = (self.i + 1).min(self.list.len() - 1);
    }

    /// ↓: a newer one; `false` past the newest (the box gets `before` back).
    pub fn newer(&mut self) -> bool {
        let Some(i) = self.i.checked_sub(1) else { return false };
        self.i = i;
        true
    }

    /// What a screen reader is told.
    pub fn said(&self) -> String {
        format!(
            "Recalled message {} of {}, press Right to edit",
            self.i + 1,
            self.list.len()
        )
    }
}

/// ↑ recalls only from an empty box or with the caret at its start (a draft isn't lost to one stray ↑), on the first
/// line; while recalling, from anywhere on the first line.
pub fn up_recalls(value: &str, start: usize, end: usize, recalling: bool) -> bool {
    start == end && !value[..start].contains('\n') && (recalling || value.is_empty() || start == 0)
}

/// ↓ moves through recalled messages only from the last line.
pub fn down_moves(value: &str, end: usize) -> bool {
    !value[end..].contains('\n')
}

/// → edits the recalled message only with the caret at the end (typed in, it's just a caret key).
pub fn right_edits(value: &str, start: usize, end: usize) -> bool {
    start == end && end == value.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use pf_proto::Ms;

    const DAY: Now = 86_400_000;

    #[test]
    fn drafts_are_per_channel_marked_and_dropped_after_7_days() {
        let mut d = Drafts::default();
        assert!(d.set("r", "general", "half", 10 * DAY), "the pencil comes");
        assert!(!d.set("r", "general", "half typed", 10 * DAY), "still there");
        assert_eq!(d.get("r", "general", 10 * DAY), Some("half typed"));
        assert_eq!(d.get("r", "random", 10 * DAY), None);
        assert_eq!(d.get("other", "general", 10 * DAY), None, "per room");
        assert_eq!(d.marked("r", 10 * DAY), ["general"]);
        assert_eq!(d.get("r", "general", 17 * DAY), None, "7 days old");
        let back = Drafts::parse(&d.to_json(), 11 * DAY);
        assert_eq!(back, d);
        assert_eq!(Drafts::parse(&d.to_json(), 18 * DAY), Drafts::default());
        assert!(d.set("r", "general", "  ", 10 * DAY), "sending clears it");
        assert_eq!(d, Drafts::default());
        assert_eq!(Drafts::parse("not json", 0), Drafts::default());
    }

    #[test]
    fn at_most_50_a_room_and_the_recent_one_opens() {
        let mut d = Drafts::default();
        for i in 0..60 {
            d.set("r", &format!("c{i}"), "x", DAY + i);
        }
        assert_eq!(d.marked("r", DAY + 60).len(), DRAFT_MAX);
        assert_eq!(d.get("r", "c0", DAY + 60), None, "the oldest went");
        assert_eq!(d.recent("r", DAY + 60), Some("c59"));
        assert_eq!(d.recent("r", 2 * DAY), None, "not within the hour");
    }

    #[test]
    fn slow_down_puts_back_only_a_message_just_sent() {
        assert!(slow_down_restores("Slow down: too many messages at once.", 300));
        assert!(!slow_down_restores("Slow down: too many messages at once.", 6000));
        assert!(!slow_down_restores("Slow down: too many changes at once.", 300));
    }

    fn msg(key: &str, id: Option<u32>, mine: bool, text: &str) -> MessageVm {
        MessageVm {
            key: key.into(),
            id: id.map(MsgId),
            from: None,
            name: "me".into(),
            text: text.into(),
            ts: Ms(0),
            mine,
            edited: false,
            delivery: if id.is_some() {
                Delivery::Sent
            } else {
                Delivery::Pending
            },
            pinned: false,
            reply: None,
            image: None,
            poll: None,
            reactions: Vec::new(),
            fwd: None,
            mentions_me: false,
            file: None,
        }
    }

    #[test]
    fn recall_walks_your_own_messages_newest_first() {
        let ms = [
            msg("a", Some(1), true, "first"),
            msg("b", Some(2), false, "theirs"),
            msg("c", Some(3), true, "second"),
            msg("d", None, true, "pending"),
        ];
        let mut r = Recall::start(&ms, "draft").unwrap_or_else(|| unreachable!());
        assert_eq!(r.current().text, "second");
        r.older();
        assert_eq!(
            (r.current().text.as_str(), r.said().as_str()),
            ("first", "Recalled message 2 of 2, press Right to edit")
        );
        r.older();
        assert_eq!(r.current().text, "first", "stays on the oldest");
        assert!(r.newer());
        assert!(!r.newer(), "past the newest: the draft comes back");
        assert_eq!(r.before, "draft");
        assert!(Recall::start(&ms[1..2], "").is_none());
    }

    #[test]
    fn the_arrow_keys_recall_only_from_where_they_should() {
        assert!(up_recalls("", 0, 0, false));
        assert!(up_recalls("draft", 0, 0, false));
        assert!(!up_recalls("draft", 3, 3, false), "a stray ↑ in a draft");
        assert!(up_recalls("recalled", 3, 3, true));
        assert!(!up_recalls("a\nb", 3, 3, true), "not from the second line");
        assert!(down_moves("a\nb", 2) && !down_moves("a\nb", 0));
        assert!(right_edits("abc", 3, 3) && !right_edits("abc", 1, 1));
    }
}
