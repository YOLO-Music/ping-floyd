//! Direct message history between a person's own devices, through the account (#625): one sealed row per conversation,
//! written only over the rev it was made from, so two devices unite and never overwrite. Nothing goes up more often than
//! every 5 minutes; the inbox (`crate::inbox`) takes in what comes down.

use std::collections::{BTreeMap, BTreeSet};

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest as _, Sha256};

use super::api::{self, DmRow, Fail};
use super::{Account, AccountEvent, DmSync, RETRY_TICKS, seal};
use crate::inbox::PULL;
use crate::inbox::shared::{self, Shared};
use crate::{Clock, Http, Storage};

/// Ticks between two uploads: 5 minutes.
const EVERY: u32 = 150;
/// The most sealed text in one request (the server reads 192 KB).
const BATCH: usize = 180_000;
/// Requests in one round at most: 2 MB in batches, and as many again for conflicts and making room.
const REQUESTS: usize = 30;
/// Conversations the server keeps per account (`DM_ROWS` in `server/accounts.ts`).
const ROWS: usize = 500;

/// What the account holds of one conversation, as this device last saw or wrote it.
#[derive(Clone, Serialize, Deserialize)]
struct Known {
    rev: u64,
    /// Of its text, to see whether ours says more.
    hash: String,
    /// Its messages.
    lines: usize,
}

/// `inboxSync:<user>`, kept beside the history: lost together, all of it is fetched again.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Book {
    known: BTreeMap<String, Known>,
    /// Rows that can't be read, already said.
    said: BTreeSet<String>,
}

#[derive(Default)]
pub(super) struct Dms {
    /// Whether the server keeps them, as its settings answers say; `None`: no answer yet this run.
    pub(super) kept: Option<bool>,
    /// The inbox asked at least once this run.
    on: bool,
    /// Ticks until the next upload.
    wait: u32,
    /// Fetched since the start, a sign-in or a new key: from then on only when the inbox asks or before a send.
    fetched: bool,
    /// Makes each arrival's key its own.
    arrivals: u64,
    /// Rows this app can't read, by the rev it saw: never written over.
    unread: BTreeMap<String, u64>,
    /// Conversations there was no room for, by hash: not sent again this run until they change.
    refused: BTreeMap<String, String>,
    /// Conversations whose messages made room for newer ones, by their newest message.
    evicted: BTreeMap<String, u64>,
}

fn hash(text: &str) -> String {
    seal::B64.encode(Sha256::digest(text))
}

fn known(rev: u64, s: &Shared, text: &str) -> Known {
    Known {
        rev,
        hash: hash(text),
        lines: s.lines.len(),
    }
}

/// A conversation this device would send.
struct Want {
    id: String,
    newest: u64,
    text: String,
    /// As the account would hold it (its rev is still the old one).
    known: Known,
}

impl<H: Http, St: Storage, C: Clock> Account<H, St, C> {
    /// Whose they are, and the key; `None`: nothing to sync, or no way to.
    fn dms_of(&self) -> Option<(String, String)> {
        let st = &self.api.st;
        let user = st.get("accountUser").filter(|u| !u.is_empty())?;
        self.dms_here().then_some((user, st.get("accountKey")?))
    }

    /// The server keeps them, and there's an inbox here to keep them too (one has asked, `inbox::PULL`).
    pub(super) fn dms_here(&self) -> bool {
        self.dms.kept == Some(true) && self.dms.on
    }

    fn book(&self, user: &str) -> Book {
        let v = self.api.st.get(&format!("inboxSync:{user}"));
        v.and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default()
    }

    fn save_book(&self, user: &str, book: &Book) {
        if let Ok(v) = serde_json::to_string(book) {
            self.api.st.set(&format!("inboxSync:{user}"), &v);
        }
    }

    /// What the account holds is unknown again (signed out, or a new key): the history itself stays.
    pub(super) fn dms_forget(&mut self) {
        if let Some(user) = self.api.st.get("accountUser") {
            self.api.st.remove(&format!("inboxSync:{user}"));
        }
        self.dms = Dms {
            on: self.dms.on,
            kept: self.dms.kept,
            arrivals: self.dms.arrivals,
            ..Dms::default()
        };
    }

    /// Every tick: fetch when the inbox asks; every 5 minutes fetch and send, if there's anything to send.
    pub(super) async fn dms_tick(&mut self) {
        let asked = self.api.st.get(PULL).is_some();
        if asked {
            self.api.st.remove(PULL);
            self.dms.on = true;
        }
        self.dms.wait = self.dms.wait.saturating_sub(1);
        if self.dms.wait == 0 {
            if self.dms.on && !self.dms_server().await {
                self.dms.wait = RETRY_TICKS;
                return;
            }
            let busy = (self.vm.signed_in.as_ref()).is_some_and(|s| s.dms == DmSync::Busy);
            if self.dms.fetched
                && !asked
                && !busy
                && let Some((user, key)) = self.dms_of()
                && self.dms_wanted(&user, &key).0.is_empty()
            {
                self.dms.wait = EVERY;
                return;
            }
            match self.dms_sync().await {
                Some(Err(Fail::Offline)) => self.dms.wait = RETRY_TICKS,
                Some(_) => self.dms.wait = EVERY,
                None => {} // once there's a key and a server that keeps them
            }
        } else if asked && let Some((user, key)) = self.dms_of() {
            // offline: the next round brings them
            if let Err(Fail::Refused { .. }) = self.dms_fetch(&user, Some(&key)).await {
                self.dms_said(DmSync::Busy);
            }
        }
    }

    /// Started offline: who this is, and whether the server keeps them, asked until it answers.
    async fn dms_server(&mut self) -> bool {
        if self.api.st.get("accountUser").is_none() {
            let Ok(me) = self.call::<api::Refresh>("refresh", json!({})).await else {
                return false;
            };
            self.this_is(me);
        }
        self.dms.kept.is_some() || self.settings(json!({})).await.is_ok()
    }

    fn dms_said(&mut self, now: DmSync) {
        if let Some(s) = &mut self.vm.signed_in {
            s.dms = now;
        }
    }

    /// Fetches, then sends what this device has more of. `None`: not to be synced.
    async fn dms_sync(&mut self) -> Option<Result<bool, Fail>> {
        let (user, key) = self.dms_of()?;
        let done = match self.dms_fetch(&user, Some(&key)).await {
            Ok(()) => self.dms_send(&user, &key).await,
            Err(e) => Err(e),
        };
        match &done {
            Ok(true) => self.dms_said(DmSync::Synced),
            Ok(false) => self.dms_said(DmSync::Full),
            Err(Fail::Refused { .. }) => self.dms_said(DmSync::Busy),
            Err(_) => {}
        }
        Some(done)
    }

    /// Before a new password: all the account holds onto this device. False if some of it isn't.
    pub(super) async fn dms_fetch_all(&mut self, key: Option<&str>) -> bool {
        let Some(user) = self.api.st.get("accountUser") else {
            return false;
        };
        self.dms_fetch(&user, key).await.is_ok() && self.dms.unread.is_empty()
    }

    /// Every row this device hasn't as it is. They come in parts, each kept as it lands: one that fails on a slow link
    /// goes on from there.
    async fn dms_fetch(&mut self, user: &str, key: Option<&str>) -> Result<(), Fail> {
        for _ in 0..REQUESTS {
            let mut revs = self.dms.unread.clone();
            revs.extend(self.book(user).known.into_iter().map(|(id, k)| (id, k.rev)));
            let a: api::Dms = self.call("dms", json!({ "known": revs })).await?;
            let more = a.more && !a.rows.is_empty();
            self.dms_arrived(user, key, a.rows);
            if !more {
                self.dms.fetched = true;
                return Ok(());
            }
        }
        Err(Fail::Offline)
    }

    /// Rows from the account: into the inbox, or left alone if they can't be read.
    fn dms_arrived(&mut self, user: &str, key: Option<&str>, rows: BTreeMap<String, Option<DmRow>>) {
        if rows.is_empty() {
            return;
        }
        let st = self.api.st.clone();
        let mut book = self.book(user);
        let mut here = shared::on_device(&st, user);
        let (mut news, mut new_unread) = (Vec::new(), false);
        for (id, row) in rows {
            let Some(row) = row else {
                book.known.remove(&id); // gone there: ours goes up as new
                self.dms.unread.remove(&id);
                continue;
            };
            let read = key.and_then(|key| {
                let text = seal::open(key, &format!("dm:{id}"), &row.v)?;
                let s = Shared::read(&text).filter(|s| seal::dm_id(key, &s.key) == id)?;
                Some((known(row.rev, &s, &text), s))
            });
            if let Some((k, s)) = read {
                self.dms.unread.remove(&id);
                book.known.insert(id, k);
                if here.unite(&s) {
                    news.push(s);
                }
            } else {
                book.known.remove(&id);
                new_unread |= book.said.insert(id.clone());
                self.dms.unread.insert(id, row.rev);
            }
        }
        if !news.is_empty() {
            self.dms.arrivals += 1;
            let n = format!("{}-{}", self.clock.now_ms(), self.dms.arrivals);
            shared::leave(&st, user, &n, &news);
            self.event(AccountEvent::DmsArrived);
        }
        self.save_book(user, &book);
        if new_unread {
            self.event(AccountEvent::DmsUnreadable);
        }
    }

    /// What this device has that the account doesn't, newest conversation first; and whether some won't fit.
    fn dms_wanted(&self, user: &str, key: &str) -> (Vec<Want>, bool) {
        let book = self.book(user);
        let mut left_out = false;
        let mut wants = Vec::new();
        for (mut shared, cut) in shared::on_device(&self.api.st, user).shared() {
            let id = seal::dm_id(key, &shared.key);
            let newest = shared.lines.last().map_or(0, |l| l.t);
            left_out |= cut;
            if newest > 0 && self.dms.evicted.get(&id) == Some(&newest) {
                shared = shared.bare();
                left_out = true;
            }
            let text = shared.text();
            let known = known(book.known.get(&id).map_or(0, |k| k.rev), &shared, &text);
            let refused = self.dms.refused.get(&id) == Some(&known.hash);
            left_out |= refused;
            if refused || self.dms.unread.contains_key(&id) || book.known.get(&id).is_some_and(|k| k.hash == known.hash)
            {
                continue;
            }
            wants.push(Want {
                id,
                newest,
                text,
                known,
            });
        }
        // the ones with no messages first: they make room, or are a delete or a block
        wants.sort_by_key(|w| (w.known.lines > 0, std::cmp::Reverse(w.newest)));
        (wants, left_out)
    }

    /// Sends it. True if the account has all of it, false if some doesn't fit.
    async fn dms_send(&mut self, user: &str, key: &str) -> Result<bool, Fail> {
        for _ in 0..REQUESTS {
            let (wants, left_out) = self.dms_wanted(user, key);
            if wants.is_empty() {
                return Ok(!left_out);
            }
            let (mut set, mut size) = (serde_json::Map::new(), 0);
            for w in &wants {
                let Some(v) = seal::seal(key, &format!("dm:{}", w.id), &w.text) else {
                    continue;
                };
                size += v.len() + 100; // its id and rev beside it
                if size > BATCH && !set.is_empty() {
                    break;
                }
                set.insert(w.id.clone(), json!({ "v": v, "base": w.known.rev }));
            }
            let a: api::Dms = self.call("dms", json!({ "set": set })).await?;
            if a.rows.is_empty() && a.revs.is_empty() && a.full.is_empty() {
                break; // an answer to nothing we sent
            }
            let mut book = self.book(user);
            for w in &wants {
                if let Some(rev) = a.revs.get(&w.id) {
                    let known = Known {
                        rev: *rev,
                        ..w.known.clone()
                    };
                    book.known.insert(w.id.clone(), known);
                }
            }
            self.save_book(user, &book);
            self.dms_arrived(user, Some(key), a.rows);
            // one at a time: the room one makes may be enough for the next
            if let Some(w) = wants.iter().find(|w| a.full.contains(&w.id)) {
                self.dms_make_room(user, key, w);
            }
        }
        Err(Fail::Offline) // still not through: the next round goes on
    }

    /// The account is full: the oldest conversation's messages leave it (never this device) for a newer one's.
    fn dms_make_room(&mut self, user: &str, key: &str, w: &Want) {
        let book = self.book(user);
        let oldest = (shared::on_device(&self.api.st, user).shared().into_iter())
            .filter_map(|(s, _)| Some((s.lines.last()?.t, seal::dm_id(key, &s.key))))
            .filter(|(_, id)| *id != w.id && book.known.get(id).is_some_and(|k| k.lines > 0))
            .filter(|(_, id)| !self.dms.unread.contains_key(id))
            .min();
        // a new conversation past the server's count isn't short of room
        let many = w.known.rev == 0 && book.known.len() >= ROWS;
        match oldest {
            // one with no messages is a delete or a block: it always goes before old messages
            Some((newest, id)) if !many && (newest < w.newest || w.newest == 0) => {
                self.dms.evicted.insert(id, newest);
            }
            _ => {
                self.dms.refused.insert(w.id.clone(), w.known.hash.clone());
            }
        }
    }

    /// Before a sign-out: syncs, then says which conversations the account holds exactly as this device has them, seen
    /// just now, and the hash of each.
    pub(super) async fn dms_held(&mut self, user: &str) -> BTreeMap<String, String> {
        let mut held = BTreeMap::new();
        if let Some((_, key)) = self.dms_of()
            && self.dms_fetch(user, Some(&key)).await.is_ok()
        {
            let _ = self.dms_send(user, &key).await; // what didn't go is counted
            let book = self.book(user);
            for (s, _) in shared::on_device(&self.api.st, user).shared() {
                let there = book.known.get(&seal::dm_id(&key, &s.key));
                if there.is_some_and(|k| k.hash == hash(&s.text())) {
                    held.insert(s.key.clone(), hash(&s.text()));
                }
            }
        }
        held
    }

    /// Counts the messages the account isn't known to hold; `None`: `user` has none at all on this device. A conversation
    /// that isn't as it was when `held` was made (a message came since) counts whole.
    pub(super) fn dms_only_here(&self, user: &str, held: &BTreeMap<String, String>) -> Option<usize> {
        if user.is_empty() {
            return None; // the signed-out inbox is nobody's to remove
        }
        let here = shared::on_device(&self.api.st, user);
        let same = (here.shared().into_iter())
            .filter(|(s, _)| held.get(&s.key).is_some_and(|h| *h == hash(&s.text())))
            .map(|(s, _)| (s.key, s.lines.len()))
            .collect();
        here.only_here(&same)
    }
}
