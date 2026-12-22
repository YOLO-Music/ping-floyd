//! Read marks and unread counts, per channel.

use std::collections::BTreeMap;

use pf_proto::{ClientMsg, Ms, MsgId};

use crate::platform::{Clock, Identity, ReadStore, Socket};

use super::{READ_GAP, Store};

impl<S: Socket, C: Clock, I: Identity, R: ReadStore> Store<S, C, I, R> {
    /// Hands the read times to the platform's storage (a guest's, and a signed-in device's until the room's arrive).
    pub(super) fn save_reads(&self) {
        if let Some(r) = &self.req {
            self.saved_reads.save(&r.url, &self.reads);
        }
    }

    pub(super) fn mark_read(&mut self, channel: &str) {
        let Some(ch) = self.chan(channel) else {
            return;
        };
        let newest = ch.messages.iter().filter(|m| m.id.is_some()).map(|m| m.ts.0).max();
        let Some(t) = newest else { return };
        // our guess isn't a time the room knows, so reading it is news; else never back, as the room keeps only newer
        let guessed = self.guessed.remove(channel);
        if !guessed && self.reads.get(channel).is_some_and(|r| r.0 >= t) {
            return;
        }
        self.reads.insert(channel.to_owned(), Ms(t));
        self.save_reads();
        self.recount(channel);
        if self.signed_in {
            self.read_out.insert(channel.to_owned(), Ms(t));
            // the first goes at once; more wait for the timer
            if self.read_timer.is_none() {
                self.send_reads();
                self.read_timer = Some(Box::pin(self.clock.sleep(READ_GAP)));
            }
        }
    }

    /// Sends the read times waiting (kept for the next connect when we aren't in the room).
    pub(super) fn send_reads(&mut self) {
        if self.is_joined() && !self.read_out.is_empty() {
            let reads = std::mem::take(&mut self.read_out);
            self.send(&ClientMsg::Read { reads });
        }
    }

    /// Mark unread from message `id` on: this device only (the room keeps only newer read times), like Discord.
    pub(super) fn mark_unread(&mut self, channel: &str, id: &MsgId) {
        let Some(t) = self
            .chat
            .channels
            .iter()
            .find(|c| c.name == channel)
            .and_then(|c| c.messages.iter().find(|m| m.id.as_ref() == Some(id)))
            .map(|m| m.ts.0)
        else {
            return;
        };
        self.guessed.remove(channel);
        self.read_out.remove(channel);
        self.reads.insert(channel.to_owned(), Ms(t.saturating_sub(1)));
        self.save_reads();
        self.recount(channel);
    }

    /// A new device has no read times: take all the history as read (never as unread), until the room's arrive.
    pub(super) fn guess_reads(&mut self) {
        let names: Vec<String> = self.chat.channels.iter().map(|c| c.name.clone()).collect();
        for n in names {
            if self.reads.contains_key(&n) {
                continue;
            }
            let newest = self
                .chat
                .channels
                .iter()
                .find(|c| c.name == n)
                .and_then(|c| c.messages.iter().filter(|m| m.id.is_some()).map(|m| m.ts.0).max());
            if let Some(t) = newest {
                self.reads.insert(n.clone(), Ms(t));
                self.save_reads();
                self.guessed.insert(n.clone());
                self.recount(&n);
            }
        }
    }

    /// After a welcome: asks for the song chats' messages since we read them, so they count as channels' do. Our own
    /// marks only, never a guess; a song never read here counts from the last thing read here.
    pub(super) fn ask_song_news(&mut self) {
        let mine = || self.reads.iter().filter(|(c, _)| !self.guessed.contains(*c));
        let reads: BTreeMap<String, Ms> = (mine().filter(|(c, _)| c.starts_with("jam:")))
            .map(|(c, t)| (c.clone(), Ms(t.0)))
            .collect();
        let since = mine().map(|(_, t)| t.0).max().map(Ms);
        // a new device that isn't signed in has read nothing: every chat starts quiet, as its channels do
        if since.is_some() || self.signed_in {
            self.send(&ClientMsg::SongNews { reads, since });
        }
    }

    /// Messages from others newer than the channel's read time; also its `read`.
    pub(super) fn recount(&mut self, channel: &str) {
        let read = self.reads.get(channel).map_or(0, |r| r.0);
        if let Some(ch) = self.chan_mut(channel) {
            ch.read = Ms(read);
            let new = || ch.messages.iter().filter(|m| !m.mine && !m.system && m.ts.0 > read);
            ch.unread = u32::try_from(new().count()).unwrap_or(u32::MAX);
            ch.mentions = u32::try_from(new().filter(|m| m.mentions_me).count()).unwrap_or(u32::MAX);
        }
    }
}
