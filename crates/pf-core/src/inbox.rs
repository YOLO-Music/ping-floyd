//! One inbox for direct messages across rooms (#625): a conversation per person (the account whichever rooms you share;
//! a guest's stays with its room), kept on this device, with the messages still waiting to send; signed in, your own
//! devices share theirs through the account. Rooms only pass DMs on. The app feeds it each room's live DMs and who is here; it says what to send, to whom, through which room.
//! Block and the off switch are kept here and hold in every room.

use std::collections::{BTreeMap, BTreeSet};

use pf_proto::MemberId;
use serde::{Deserialize, Serialize};

use crate::{Delivery, ImageVm, MessageVm, Storage};

pub(crate) mod shared;

/// Asks the account for what other devices added. An inbox that never asked gets nothing: the web app has none yet.
pub(crate) const PULL: &str = "inboxPull";

/// Lines kept per conversation (the oldest go first).
pub const KEEP: usize = 500;
/// Messages that may wait per conversation.
const WAITING_MAX: usize = 100;
/// The room's cap on a message, in UTF-16 units (`TEXT_MAX`): what waits is what will come back.
const TEXT_MAX: usize = 2000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Line {
    pub id: u64,
    pub mine: bool,
    pub text: String,
    pub ts: u64,
    /// Ours, not yet passed on by any room.
    #[serde(default)]
    pub waiting: bool,
    /// It came with a picture. The picture itself is never written to disk.
    #[serde(default)]
    pub pictured: bool,
    #[serde(skip)]
    pub image: Option<ImageVm>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Conv {
    pub name: String,
    pub lines: Vec<Line>,
    pub unread: u32,
    /// Messages up to here were closed or dropped: a room that still holds them doesn't bring them back.
    #[serde(default)]
    floor: u64,
    /// Deleted up to this message, on every device of the account (`floor` is this one's).
    #[serde(default)]
    gone: u64,
    /// The time of the message `name` came with.
    #[serde(default)]
    named: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Data {
    convs: BTreeMap<String, Conv>,
    /// key -> the name they had.
    blocked: BTreeMap<String, String>,
    /// key -> when they were last blocked or let back.
    marks: BTreeMap<String, u64>,
    off: bool,
    next: u64,
}

/// Where a person is now: the session (the app's name for a connected room) and their member id there.
pub type Target = (String, MemberId);

/// One waiting message to hand to a room.
#[derive(Debug, PartialEq)]
pub struct Send {
    pub session: String,
    pub to: MemberId,
    pub text: String,
}

/// The conversation's key: the account (`a:<id>`) in every room on the room server (`ours`); anyone else only in that
/// room, and everyone in a room someone hosts, whose host could say anyone is any account. Someone with no `who` (they
/// joined without a key) is only that connection: a name is no proof, and could be made to look like another's `who`.
#[must_use]
// shortcut: a host that restarts can give the same id out again; ids kept across restarts in pf-relay if that matters
pub fn key_of(room: &str, ours: bool, who: Option<&str>, id: &MemberId, name: &str) -> String {
    match who {
        Some(w) if ours && w.starts_with("a:") => w.to_owned(),
        Some(w) => format!("{room} {w}"),
        None => format!("{room} #{} {name}", id.0),
    }
}

/// Whether a conversation's key is an account's: the only ones another device, or the account, could use. (A host may be
/// called `a:80`; what stays with a room has a space after it.)
#[must_use]
pub fn is_account(key: &str) -> bool {
    key.starts_with("a:") && !key.contains(' ')
}

fn cut(text: &str) -> &str {
    let mut units = 0;
    let end = text.char_indices().find(|(_, c)| {
        units += c.len_utf16();
        units > TEXT_MAX
    });
    end.map_or(text, |(i, _)| &text[..i])
}

pub struct Inbox<S: Storage> {
    st: S,
    /// Whose history: the signed-in user, or "" signed out. One never sees another's.
    owner: String,
    data: Data,
    /// The one waiting line per conversation on its way, and where it was sent.
    sending: BTreeMap<String, (u64, Target)>,
    /// Those the room refused (too fast, or it never answered), until [`Inbox::retry`].
    refused: BTreeSet<String>,
}

impl<S: Storage> Inbox<S> {
    pub fn new(st: S) -> Self {
        let data = load(&st, "");
        Self {
            st,
            owner: String::new(),
            data,
            sending: BTreeMap::new(),
            refused: BTreeSet::new(),
        }
    }

    /// True when it's someone else's inbox now.
    pub fn set_owner(&mut self, owner: &str) -> bool {
        if owner == self.owner {
            return false;
        }
        owner.clone_into(&mut self.owner);
        self.data = load(&self.st, owner);
        self.sending.clear();
        self.refused.clear();
        self.take_in();
        self.pull();
        true
    }

    /// Asks for what the account's other devices added, if we're signed in.
    pub fn pull(&self) {
        if !self.owner.is_empty() {
            self.st.set(PULL, "1");
        }
    }

    /// Takes in what the account brought. True if there was something.
    pub fn take_in(&mut self) -> bool {
        let (mut data, keys) = shared::with_arrived(&self.st, &self.owner);
        if keys.is_empty() {
            return false;
        }
        // pictures are only in memory
        for (k, c) in &mut data.convs {
            let had = self.data.convs.get(k).map_or_default(|c| &c.lines[..]);
            for l in &mut c.lines {
                l.image = had.iter().find(|h| h.id == l.id).and_then(|h| h.image.clone());
            }
        }
        // a conversation just opened isn't written until it holds something
        for (k, c) in std::mem::take(&mut self.data.convs) {
            data.convs.entry(k).or_insert(c);
        }
        self.data = data;
        self.save();
        for k in keys {
            self.st.remove(&k);
        }
        true
    }

    fn save(&self) {
        if let Ok(v) = serde_json::to_string(&self.data) {
            self.st.set(&format!("inbox:{}", self.owner), &v);
        }
    }

    /// The conversations with something in them, newest first.
    #[must_use]
    pub fn list(&self) -> Vec<(&String, &Conv)> {
        let mut all: Vec<_> = (self.data.convs.iter())
            .filter(|(k, c)| !c.lines.is_empty() && !self.hidden(k))
            .collect();
        all.sort_by_key(|(_, c)| std::cmp::Reverse(c.lines.iter().map(|l| l.ts).max()));
        all
    }

    #[must_use]
    pub fn conv(&self, key: &str) -> Option<&Conv> {
        self.data.convs.get(key)
    }

    #[must_use]
    pub fn unread(&self) -> u32 {
        self.list().iter().map(|(_, c)| c.unread).sum()
    }

    #[must_use]
    pub fn off(&self) -> bool {
        self.data.off
    }

    pub fn set_off(&mut self, off: bool) {
        self.data.off = off;
        self.sending.clear();
        self.save();
    }

    /// Nothing of theirs is taken or sent: they're blocked, or DMs are off.
    #[must_use]
    pub fn hidden(&self, key: &str) -> bool {
        self.data.off || self.data.blocked.contains_key(key)
    }

    #[must_use]
    pub fn blocked(&self) -> &BTreeMap<String, String> {
        &self.data.blocked
    }

    /// Now, or just after the last time if this clock is behind the device's that did it.
    fn mark(&mut self, key: &str, now: u64) {
        let t = self.data.marks.entry(key.to_owned()).or_default();
        *t = now.max(t.saturating_add(1));
    }

    pub fn block(&mut self, key: &str, name: &str, now: u64) {
        self.mark(key, now);
        self.data.blocked.insert(key.to_owned(), name.to_owned());
        self.sending.remove(key);
        self.save();
    }

    pub fn unblock(&mut self, key: &str, now: u64) {
        self.mark(key, now);
        self.data.blocked.remove(key);
        self.save();
    }

    /// The conversation with `key`, made if there is none (nothing is written until it holds something).
    pub fn open(&mut self, key: &str, name: &str) {
        let c = self.data.convs.entry(key.to_owned()).or_default();
        name.clone_into(&mut c.name);
    }

    pub fn read(&mut self, key: &str) {
        if let Some(c) = self.data.convs.get_mut(key)
            && c.unread > 0
        {
            c.unread = 0;
            self.save();
        }
    }

    /// Deletes a conversation's history and what was waiting: up to its newest message by the room's time (what waits
    /// has only this device's clock).
    pub fn close(&mut self, key: &str) {
        if let Some(c) = self.data.convs.get_mut(key) {
            c.gone = (c.lines.iter().filter(|l| !l.waiting))
                .map(|l| l.ts)
                .fold(c.gone, u64::max);
            c.floor = c.floor.max(c.gone);
            c.lines.clear();
            c.unread = 0;
            self.sending.remove(key);
            self.save();
        }
    }

    /// Tries `key`'s refused message again.
    pub fn retry(&mut self, key: &str) {
        if self.refused.remove(key) {
            self.sending.remove(key);
        }
    }

    /// A room's live DM messages with `key` (`ChatVm.dms`): what's new is kept, ours coming back stops waiting. True when
    /// the room just refused the one on its way: `retry` it in a while.
    pub fn take(&mut self, key: &str, name: &str, messages: &[MessageVm]) -> bool {
        if self.hidden(key) {
            // remembered as passed over: letting them back (or DMs on) doesn't bring these out of a room's memory
            let newest = messages.iter().map(|m| m.ts.0).max().unwrap_or(0);
            let c = self.data.convs.entry(key.to_owned()).or_default();
            if newest > c.floor {
                c.floor = newest;
                self.save();
            }
            return false;
        }
        let mut changed = false;
        for m in messages.iter().filter(|m| m.delivery == Delivery::Sent) {
            let sent = self.sending.get(key).map(|s| s.0);
            let c = self.data.convs.entry(key.to_owned()).or_default();
            if m.ts.0 <= c.floor {
                continue;
            }
            let known =
                (c.lines.iter_mut()).find(|l| !l.waiting && l.ts == m.ts.0 && l.mine == m.mine && l.text == m.text);
            if let Some(l) = known {
                if l.image.is_none() {
                    l.image.clone_from(&m.image);
                }
                continue;
            }
            changed = true;
            if m.ts.0 >= c.named {
                (c.named, c.name) = (m.ts.0, name.to_owned());
            }
            if m.mine
                && let Some(l) = (c.lines.iter_mut()).find(|l| Some(l.id) == sent && l.text == m.text)
            {
                (l.waiting, l.ts) = (false, m.ts.0);
                self.sending.remove(key);
                continue;
            }
            self.data.next += 1;
            let line = Line {
                id: self.data.next,
                mine: m.mine,
                text: m.text.clone(),
                ts: m.ts.0,
                waiting: false,
                pictured: m.image.is_some(),
                image: m.image.clone(),
            };
            // by time, above what is still waiting
            let at = c.lines.iter().position(|l| l.waiting || l.ts > line.ts);
            c.lines.insert(at.unwrap_or(c.lines.len()), line);
            c.unread += u32::from(!m.mine);
            c.trim();
        }
        if changed {
            self.save();
        }
        let Some((id, _)) = self.sending.get(key) else {
            self.refused.remove(key);
            return false;
        };
        let text = (self.data.convs.get(key)).and_then(|c| c.lines.iter().find(|l| l.id == *id).map(|l| &l.text));
        // the last try is the room's last row of ours with these words
        let last = messages.iter().rev().find(|m| m.mine && Some(&m.text) == text);
        last.is_some_and(|m| m.delivery == Delivery::Failed) && self.refused.insert(key.to_owned())
    }

    /// Writes a message: it waits until a room passes it on. False if it can't (empty, blocked, off, too many waiting).
    pub fn queue(&mut self, key: &str, text: &str, now: u64) -> bool {
        let text = cut(text.trim()).trim_end();
        if text.is_empty() || self.hidden(key) {
            return false;
        }
        let Some(c) = self.data.convs.get_mut(key) else {
            return false;
        };
        if c.lines.iter().filter(|l| l.waiting).count() >= WAITING_MAX {
            return false;
        }
        self.data.next += 1;
        c.lines.push(Line {
            id: self.data.next,
            mine: true,
            text: text.to_owned(),
            ts: now,
            waiting: true,
            pictured: false,
            image: None,
        });
        self.save();
        true
    }

    /// What to send now, given who is here: the oldest waiting message of each conversation, one on its way at a time.
    /// One that didn't arrive goes again when the person is reached anew.
    pub fn due(&mut self, here: &BTreeMap<String, Target>) -> Vec<Send> {
        self.sending.retain(|k, (_, at)| here.get(k) == Some(at));
        let mut out = Vec::new();
        for (key, c) in &self.data.convs {
            if self.hidden(key) || self.sending.contains_key(key) {
                continue;
            }
            let (Some(at), Some(l)) = (here.get(key), c.lines.iter().find(|l| l.waiting)) else {
                continue;
            };
            self.sending.insert(key.clone(), (l.id, at.clone()));
            out.push(Send {
                session: at.0.clone(),
                to: at.1.clone(),
                text: l.text.clone(),
            });
        }
        out
    }
}

fn load<S: Storage>(st: &S, owner: &str) -> Data {
    let v = st.get(&format!("inbox:{owner}"));
    v.and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::testing::MemStorage;

    fn msg(mine: bool, text: &str, ts: u64) -> MessageVm {
        let mut m = crate::store::blank(String::new(), None, "x".into(), text.into(), ts);
        m.mine = mine;
        m.delivery = Delivery::Sent;
        m
    }

    fn here(key: &str, session: &str, id: u32) -> BTreeMap<String, Target> {
        [(key.to_owned(), (session.to_owned(), MemberId(id)))].into()
    }

    #[test]
    fn an_account_is_one_conversation_and_a_guests_stays_with_its_room() {
        let id = &MemberId(3);
        assert_eq!(
            key_of("one", true, Some("a:7"), id, "ann"),
            key_of("two", true, Some("a:7"), id, "Ann B")
        );
        assert_ne!(
            key_of("one", true, Some("a:7"), id, "ann"),
            key_of("203.0.113.5", false, Some("a:7"), id, "ann"),
            "a host can't pass someone off as an account"
        );
        assert_ne!(
            key_of("one", true, Some("g:1"), id, "bo"),
            key_of("two", true, Some("g:1"), id, "bo")
        );
        assert_ne!(key_of("one", true, None, id, "bo"), key_of("two", true, None, id, "bo"));
        for ours in [true, false] {
            let bo = key_of("one", ours, Some("g:1"), id, "bo");
            assert_ne!(bo, key_of("one", ours, None, id, "g:1"), "a name is not a who");
            let old = key_of("one", ours, None, id, "bo");
            assert_ne!(
                old,
                key_of("one", ours, None, &MemberId(4), "bo"),
                "nor proof of who had it"
            );
        }
    }

    #[test]
    fn history_is_kept_once_per_message_and_per_owner() {
        let st = MemStorage::default();
        let mut i = Inbox::new(st.clone());
        let live = [msg(false, "hi", 10), msg(true, "yo", 11)];
        i.take("a:7", "ann", &live);
        i.take("a:7", "ann", &live); // another snapshot, or another room's copy
        assert_eq!((i.conv("a:7").unwrap().lines.len(), i.unread()), (2, 1));
        i.read("a:7");
        let mut again = Inbox::new(st);
        assert_eq!((again.conv("a:7").unwrap().lines.len(), again.unread()), (2, 0));
        again.set_owner("max");
        assert!(again.list().is_empty(), "another account sees none of it");
        again.set_owner("");
        again.close("a:7");
        again.take("a:7", "ann", &live);
        assert!(again.list().is_empty(), "a closed conversation stays closed");
    }

    #[test]
    fn a_message_waits_until_they_are_reached_and_goes_once() {
        let mut i = Inbox::new(MemStorage::default());
        i.open("a:7", "ann");
        assert!(i.queue("a:7", " one ", 1));
        assert!(i.queue("a:7", "two", 2));
        assert_eq!(i.due(&BTreeMap::new()), []);
        let sent = i.due(&here("a:7", "r1", 3));
        assert_eq!(
            sent,
            [Send {
                session: "r1".into(),
                to: MemberId(3),
                text: "one".into()
            }]
        );
        assert!(i.due(&here("a:7", "r1", 3)).is_empty(), "one at a time, once");
        // they dropped before it arrived: it goes again when reached
        assert_eq!(i.due(&BTreeMap::new()), []);
        assert_eq!(i.due(&here("a:7", "r2", 9))[0].text, "one");
        i.take("a:7", "ann", &[msg(true, "one", 50)]);
        assert_eq!(i.due(&here("a:7", "r2", 9))[0].text, "two");
        let lines = &i.conv("a:7").unwrap().lines;
        assert_eq!((lines.len(), lines[0].waiting, lines[1].waiting), (2, false, true));
    }

    #[test]
    fn a_refused_message_goes_again_after_a_while_and_once() {
        let mut i = Inbox::new(MemStorage::default());
        let at = here("a:7", "r1", 3);
        i.open("a:7", "ann");
        i.queue("a:7", "one", 1);
        assert_eq!(i.due(&at).len(), 1);
        let mut row = msg(true, "one", 1);
        row.delivery = Delivery::Failed;
        assert!(i.take("a:7", "ann", std::slice::from_ref(&row)));
        assert!(!i.take("a:7", "ann", std::slice::from_ref(&row)), "told once");
        assert!(i.due(&at).is_empty(), "not at once");
        i.retry("a:7");
        assert_eq!(i.due(&at)[0].text, "one");
        let mut again = msg(true, "one", 2);
        again.delivery = Delivery::Pending;
        assert!(!i.take("a:7", "ann", &[row.clone(), again]));
        i.retry("a:7"); // a stray timer
        assert!(i.due(&at).is_empty(), "on its way");
        i.take("a:7", "ann", &[row, msg(true, "one", 9)]);
        assert!(!i.conv("a:7").unwrap().lines[0].waiting);
    }

    #[test]
    fn block_and_the_off_switch_hold_in_every_room() {
        let st = MemStorage::default();
        let mut i = Inbox::new(st.clone());
        i.open("a:7", "ann");
        i.queue("a:7", "later", 1);
        i.block("a:7", "ann", 1);
        i.take("a:7", "ann", &[msg(false, "hi", 10)]);
        assert_eq!(i.due(&here("a:7", "r1", 3)), []);
        assert!(!i.queue("a:7", "more", 2));
        assert_eq!((i.unread(), i.list().len()), (0, 0));
        let mut i = Inbox::new(st);
        assert!(i.hidden("a:7"), "kept");
        i.unblock("a:7", 2);
        i.set_off(true);
        i.take("b", "bo", &[msg(false, "hi", 10)]);
        assert!(i.hidden("a:7") && i.due(&here("a:7", "r1", 3)).is_empty());
        i.set_off(false);
        i.take("b", "bo", &[msg(false, "hi", 10)]);
        assert!(i.conv("b").unwrap().lines.is_empty(), "what came while off stays out");
        assert_eq!(i.due(&here("a:7", "r1", 3))[0].text, "later");
    }
}
