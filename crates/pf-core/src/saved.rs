//! Saved for later (message-actions.ts `laterList` today): a personal list of up to 50 messages in `saved`, refs plus a
//! short snippet (no message text kept), each with an optional reminder that notifies once. The account syncs the key, so
//! the stored form is today's. Headless: the UI shows [`Saved::list`] and calls the rest.
use pf_proto::MsgId;
use serde::{Deserialize, Serialize};

use crate::Storage;

pub const MAX: usize = 50;
const KEY: &str = "saved";
const DAY_MS: u64 = 24 * 3_600_000;

/// One saved message, as stored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedItem {
    pub room: String,
    pub channel: String,
    pub id: MsgId,
    #[serde(default)]
    pub ts: u64,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub snippet: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remind_at: Option<u64>,
    /// The reminder was sent (stored as `1`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done: Option<u8>,
}

impl SavedItem {
    fn is(&self, room: &str, channel: &str, id: u32) -> bool {
        self.room == room && self.channel == channel && self.id.0 == id
    }
}

/// When a reminder fires, from now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Remind {
    None,
    InAnHour,
    InThreeHours,
    /// 9 in the morning of the next day, which the UI works out in its own time zone (`at`).
    Tomorrow,
}

impl Remind {
    /// The reminder's time: `tomorrow_9` is the next morning's 9:00 from the platform's clock.
    #[must_use]
    pub fn at(self, now: u64, tomorrow_9: u64) -> Option<u64> {
        match self {
            Remind::None => None,
            Remind::InAnHour => Some(now + 3_600_000),
            Remind::InThreeHours => Some(now + 3 * 3_600_000),
            Remind::Tomorrow => Some(tomorrow_9.clamp(now, now + 2 * DAY_MS)),
        }
    }
}

/// The saved list over the platform's settings.
pub struct Saved<S>(pub S);

impl<S: Storage> Saved<S> {
    /// The list as stored: junk dropped, fields clamped as a synced value must be.
    pub fn list(&self) -> Vec<SavedItem> {
        let raw: Vec<serde_json::Value> = self
            .0
            .get(KEY)
            .and_then(|v| serde_json::from_str(&v).ok())
            .unwrap_or_default();
        raw.into_iter()
            .filter_map(|v| serde_json::from_value::<SavedItem>(v).ok())
            .take(MAX)
            .map(|mut s| {
                s.room = s.room.chars().take(200).collect();
                s.channel = s.channel.chars().take(40).collect();
                s.name = s.name.chars().take(32).collect();
                s.snippet = s.snippet.chars().take(80).collect();
                s
            })
            .collect()
    }

    fn put(&self, l: &[SavedItem]) {
        if let Ok(v) = serde_json::to_string(l) {
            self.0.set(KEY, &v);
        }
    }

    pub fn is_saved(&self, room: &str, channel: &str, id: u32) -> bool {
        self.list().iter().any(|s| s.is(room, channel, id))
    }

    /// Saves `item`, or removes it when it's saved already. Err: the list is full (the words to show).
    pub fn toggle(&self, item: SavedItem) -> Result<bool, String> {
        let mut l = self.list();
        if let Some(i) = l.iter().position(|s| s.is(&item.room, &item.channel, item.id.0)) {
            l.remove(i);
            self.put(&l);
            return Ok(false);
        }
        if l.len() >= MAX {
            return Err(format!("Saved holds {MAX} messages. Remove one first."));
        }
        let mut item = item;
        item.snippet = item.snippet.chars().take(80).collect();
        l.insert(
            0,
            SavedItem {
                remind_at: None,
                done: None,
                ..item
            },
        );
        self.put(&l);
        Ok(true)
    }

    pub fn remove(&self, room: &str, channel: &str, id: u32) {
        let mut l = self.list();
        l.retain(|s| !s.is(room, channel, id));
        self.put(&l);
    }

    /// Sets (or with `None` clears) a row's reminder; a row is found by what it refers to, never by position.
    pub fn remind(&self, room: &str, channel: &str, id: u32, at: Option<u64>) {
        let mut l = self.list();
        for s in l.iter_mut().filter(|s| s.is(room, channel, id)) {
            (s.remind_at, s.done) = (at, None);
        }
        self.put(&l);
    }

    /// The reminders that are due now, each marked sent (once).
    pub fn due(&self, now: u64) -> Vec<SavedItem> {
        let mut l = self.list();
        let mut out = Vec::new();
        for s in &mut l {
            if s.done.is_none() && s.remind_at.is_some_and(|t| t <= now) {
                s.done = Some(1);
                out.push(s.clone());
            }
        }
        if !out.is_empty() {
            self.put(&l);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::MemStorage;

    fn item(id: u32) -> SavedItem {
        SavedItem {
            room: "ws://x/room/a".into(),
            channel: "general".into(),
            id: MsgId(id),
            ts: 5,
            name: "bo".into(),
            snippet: "hi".into(),
            remind_at: None,
            done: None,
        }
    }

    #[test]
    fn save_remind_and_remove() {
        let s = Saved(MemStorage::default());
        assert_eq!(s.toggle(item(1)), Ok(true));
        assert!(s.is_saved("ws://x/room/a", "general", 1));
        s.remind("ws://x/room/a", "general", 1, Some(100));
        assert_eq!(s.due(99), vec![]);
        assert_eq!(s.due(100).len(), 1);
        assert_eq!(s.due(200), vec![], "once");
        assert_eq!(s.toggle(item(1)), Ok(false));
        assert_eq!(s.list(), vec![]);
    }

    #[test]
    fn the_list_is_capped_and_junk_is_dropped() {
        let s = Saved(MemStorage::default());
        for i in 0..MAX as u32 {
            s.toggle(item(i)).unwrap();
        }
        assert!(s.toggle(item(99)).is_err());
        s.0.set(KEY, r#"[{"room":"r","channel":"c","id":3,"done":1},{"nope":1},5]"#);
        assert_eq!(s.list().len(), 1);
        assert_eq!(Remind::Tomorrow.at(10, 5), Some(10));
        let long = format!(r#"[{{"room":"r","channel":"{}","id":1}}]"#, "é".repeat(41));
        s.0.set(KEY, &long);
        assert_eq!(s.list()[0].channel.chars().count(), 40);
    }
}
