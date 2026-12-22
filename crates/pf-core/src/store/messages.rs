//! Channel messages: sending, retrying, showing a stored one, polls, and the typing line.

use pf_proto::{Chat, ChatMessage, ClientMsg, FileRef, MemberId, Ms, MsgId, PollSpec, Reply, Search, StoredMessage};
use std::collections::BTreeMap;
use std::time::Duration;

use crate::alerts::mentions;

use super::{Outgoing, SEND_DEADLINE, Sleep, Store, blank_channel};
use crate::platform::{Clock, Identity, ReadStore, Socket};
use crate::vm::{
    Delivery, Event, FileVm, GifsVm, ImageVm, MessageVm, PollOptionVm, PollVm, PreviewVm, ReactionVm, RiffVm, SearchVm,
};

/// A picture's preview is a small data URL (shared/rules.ts `PIC_MAX`); the room drops anything else.
const PIC_MAX: usize = 100_000;

/// A picture the room would keep: a small JPEG or GIF data URL.
pub(super) fn pic_ok(s: &str) -> bool {
    s.len() <= PIC_MAX && (s.starts_with("data:image/jpeg;base64,") || s.starts_with("data:image/gif;base64,"))
}

/// A row with nothing but its text: the caller sets what else it has.
pub(crate) fn blank(key: String, from: Option<MemberId>, name: String, text: String, ts: u64) -> MessageVm {
    MessageVm {
        key,
        id: None,
        from,
        name,
        text,
        ts: Ms(ts),
        mine: true,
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

/// The messages that weren't deleted.
fn stored<'a>(msgs: impl IntoIterator<Item = &'a ChatMessage>) -> Vec<StoredMessage> {
    (msgs.into_iter())
        .filter_map(|m| match m {
            ChatMessage::Stored(m) => Some((**m).clone()),
            ChatMessage::Deleted(_) => None,
        })
        .collect()
}

/// A file card's data from the message: its `📎 name (size)` line (the name must match what the sender serves) and
/// the `[file:id]` tag (`FILE_LINE`, `FILE_TAG` in renderer/files.ts).
fn file_of(text: &str, stored: Option<&FileRef>) -> Option<FileVm> {
    let (head, tag) = text.rsplit_once("[file:")?;
    let id = tag.strip_suffix(']')?;
    if !(8..=64).contains(&id.len()) || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        return None;
    }
    let line = head.strip_suffix('\n')?.strip_prefix("📎 ")?.strip_suffix(')')?;
    let (name, size) = line.rsplit_once(" (")?;
    // what shows is what the download is checked against (files.ts `unBidi`)
    let name = pf_proto::un_bidi(name);
    if name.is_empty() {
        return None;
    }
    Some(FileVm {
        id: id.to_owned(),
        name,
        size: size.to_owned(),
        stored: stored.cloned(),
        drive: None,
        url: None,
        keep_url: None,
    })
}

impl<S: Socket, C: Clock, I: Identity, R: ReadStore> Store<S, C, I, R> {
    /// Sends a message, shown at once as pending. Not connected (a reconnect, say): it is kept as "Not sent" with
    /// Retry, never dropped, because the UI has already cleared its box.
    pub(super) fn send_chat(&mut self, channel: &str, text: String, reply: Option<Reply>) {
        let chat = Chat {
            channel: channel.to_owned(),
            text,
            image: None,
            w: None,
            h: None,
            reply,
            poll: None,
            nonce: None,
        };
        self.send_msg(chat);
    }

    pub(super) fn send_image(&mut self, channel: &str, text: String, image: String, w: Option<u32>, h: Option<u32>) {
        if !pic_ok(&image) {
            self.event(Event::Notice("That picture can't be sent.".into()));
            return;
        }
        let chat = Chat {
            channel: channel.to_owned(),
            text,
            image: Some(image),
            w,
            h,
            reply: None,
            poll: None,
            nonce: None,
        };
        self.send_msg(chat);
    }

    /// A poll, with the same text a server without polls keeps (`pollText` in renderer/chat.ts).
    pub(super) fn send_poll(&mut self, channel: &str, question: &str, options: Vec<String>, hours: Option<f64>) {
        let question = question.trim().to_owned();
        let options: Vec<String> = options.into_iter().map(|o| o.trim().to_owned()).collect();
        if question.is_empty() || !(2..=10).contains(&options.len()) || options.iter().any(String::is_empty) {
            self.event(Event::Notice("A poll needs a question and 2 to 10 options.".into()));
            return;
        }
        let list: Vec<String> = options
            .iter()
            .enumerate()
            .map(|(i, o)| format!("{}. {o}", i + 1))
            .collect();
        let chat = Chat {
            channel: channel.to_owned(),
            text: format!("📊 {question}\n{}", list.join("\n")),
            image: None,
            w: None,
            h: None,
            reply: None,
            poll: Some(PollSpec {
                question,
                options,
                hours,
            }),
            nonce: None,
        };
        self.send_msg(chat);
    }

    fn send_msg(&mut self, chat: Chat) {
        let (channel, text, reply) = (chat.channel.clone(), chat.text.clone(), chat.reply.clone());
        let channel = channel.as_str();
        if text.trim().is_empty() && chat.image.is_none() {
            return;
        }
        let online = self.is_joined();
        if !online {
            self.event(Event::Notice("Not connected to the room.".into()));
        }
        self.nonce += 1;
        let nonce = format!("n{}", self.nonce);
        let sent_ms = self.clock.now_ms();
        let (name, me) = (self.my_name(), self.room.me.clone());
        let Some(ch) = self.chan_mut(channel) else {
            return;
        };
        ch.messages.push(MessageVm {
            key: nonce.clone(),
            id: None,
            from: me,
            name,
            text,
            ts: Ms(sent_ms),
            mine: true,
            edited: false,
            delivery: if online { Delivery::Pending } else { Delivery::Failed },
            pinned: false,
            reply,
            image: chat.image.as_ref().map(|src| ImageVm {
                src: src.as_str().into(),
                w: chat.w,
                h: chat.h,
            }),
            poll: chat.poll.as_ref().map(|p| PollVm {
                question: p.question.clone(),
                options: p
                    .options
                    .iter()
                    .map(|o| PollOptionVm {
                        text: o.clone(),
                        who: Vec::new(),
                    })
                    .collect(),
                ends: None,
                my_vote: None,
                closed: false,
            }),
            reactions: Vec::new(),
            fwd: None,
            mentions_me: false,
            file: None,
            riff: None,
            system: false,
        });
        self.outgoing.insert(
            nonce.clone(),
            Outgoing {
                chat: chat.clone(),
                sent_ms,
            },
        );
        if !online {
            return;
        }
        self.deadlines
            .push((nonce.clone(), Box::pin(self.clock.sleep(SEND_DEADLINE))));
        self.send(&ClientMsg::Chat(Chat {
            nonce: Some(nonce),
            ..chat
        }));
    }

    /// A song's chat when it is opened: its history (`msgs`), or `rationed` (the room kept it back: keep what we have).
    pub(super) fn song_chat(&mut self, c: &pf_proto::JamChat) {
        if !self.chat.songs.iter().any(|s| s.name == c.channel) {
            self.chat.songs.push(blank_channel(&c.channel));
        }
        if c.rationed == Some(true) {
            return;
        }
        if let Some(s) = self.chat.songs.iter_mut().find(|s| s.name == c.channel) {
            s.messages.retain(|m| m.id.is_none());
        }
        if let Some(mine) = &c.mine {
            self.take_mine(c.msgs.iter().flatten(), mine);
        }
        let msgs = stored(c.msgs.iter().chain(&c.system).flatten());
        self.song_stored(&c.channel, &msgs);
        self.recount(&c.channel);
    }

    /// The song chats' newer messages, asked at the join: counted now, replaced by the chat itself when a song opens.
    pub(super) fn song_news(&mut self, history: BTreeMap<String, Vec<ChatMessage>>, mine: &[MsgId]) {
        self.take_mine(history.values().flatten(), mine);
        for (channel, msgs) in history {
            self.song_stored(&channel, &stored(&msgs));
            self.recount(&channel);
        }
    }

    pub(super) fn search(&mut self, q: Search) {
        if !self.is_joined() {
            self.event(Event::Notice("Not connected to the room.".into()));
            return;
        }
        self.chat.search = Some(SearchVm {
            q: q.q.clone(),
            loading: true,
            hits: Vec::new(),
            error: None,
        });
        self.send(&ClientMsg::Search(q));
    }

    pub(super) fn gifs(&mut self, q: String, pos: Option<String>, stickers: bool) {
        if !self.is_joined() {
            self.event(Event::Notice("Not connected to the room.".into()));
            return;
        }
        // the room answers with the query as it reads it (rules.ts plain, 50, lowercased): the answer must match ours
        let q = crate::jam::js::plain(Some(&serde_json::Value::String(q)), 50).to_lowercase();
        // More GIFs keeps what is shown
        let results = match (&pos, self.chat.gifs.take()) {
            (Some(_), Some(g)) if g.q == q && g.stickers == stickers => g.results,
            _ => Vec::new(),
        };
        self.chat.gifs = Some(GifsVm {
            q: q.clone(),
            stickers,
            loading: true,
            results,
            next: None,
            error: None,
        });
        self.send(&ClientMsg::Gifs { q, pos, stickers });
    }

    /// Asks once per link per session; a link the room has no card for stays a plain link.
    pub(super) fn preview(&mut self, url: &str) {
        if !self.is_joined() || self.chat.previews.contains_key(url) {
            return;
        }
        self.chat.previews.insert(url.to_owned(), PreviewVm::Loading);
        self.send(&ClientMsg::Preview { url: url.to_owned() });
    }

    pub(super) fn retry(&mut self, channel: &str, key: &str) {
        if !self.is_joined() {
            // the row stays "Not sent" until we're back
            self.event(Event::Notice("Not connected to the room.".into()));
            return;
        }
        let Some(ch) = self.chan_mut(channel) else {
            return;
        };
        let Some(i) = ch
            .messages
            .iter()
            .position(|m| m.key == key && m.delivery == Delivery::Failed)
        else {
            return;
        };
        let old = ch.messages.remove(i);
        match self.outgoing.remove(&old.key) {
            Some(o) => self.send_msg(Chat { nonce: None, ..o.chat }),
            None => self.send_chat(channel, old.text, None),
        }
    }

    /// The room gives the newest numbers out again once their rows are gone (#1608), so for a batch of its messages what we knew of their
    /// numbers is dropped for what it says now: `mine`, ours among them (under whichever member id we sent them).
    pub(super) fn take_mine<'a>(&mut self, msgs: impl IntoIterator<Item = &'a ChatMessage>, mine: &[MsgId]) {
        for m in msgs {
            if let ChatMessage::Stored(m) = m {
                self.mine.remove(&m.id);
            }
        }
        self.mine.extend(mine.iter().cloned());
    }

    /// Adds or replaces a stored message. `nonce`: our own pending copy, which the room's replaces (even after it
    /// failed), keeping its row key so the UI sees one row change, not a removal and an insert.
    pub(super) fn put(&mut self, m: &StoredMessage, nonce: Option<&str>, only_existing: bool) {
        let mine = self.mine.contains(&m.id) || Some(&m.from) == self.room.me.as_ref() || self.same_account(&m.from);
        if mine {
            self.mine.insert(m.id.clone());
        }
        let mut vm = self.stored_vm(m);
        let pins_known = self.pins_known.contains(&m.channel);
        if let Some(n) = nonce {
            self.outgoing.remove(n);
            self.deadlines.retain(|(d, _)| d != n);
        }
        if m.channel.starts_with("jam:") && self.chan(&m.channel).is_none() {
            self.chat.songs.push(blank_channel(&m.channel)); // a song's chat we haven't opened: it still counts unread
        }
        let Some(ch) = self.chan_mut(&m.channel) else {
            return;
        };
        // a pin list kept in step (only once asked for)
        if let Some(i) = ch.pins.iter().position(|p| p.id.as_ref() == Some(&m.id)) {
            if vm.pinned {
                ch.pins[i] = vm.clone();
            } else {
                ch.pins.remove(i);
            }
        } else if vm.pinned && pins_known {
            // the room lists pins oldest first
            let at = ch
                .pins
                .partition_point(|p| p.id.as_ref().is_some_and(|i| (p.ts.0, i.0) <= (vm.ts.0, m.id.0)));
            ch.pins.insert(at, vm.clone());
        }
        let slot = ch
            .messages
            .iter()
            .position(|x| x.id.as_ref() == Some(&m.id) || nonce.is_some_and(|n| x.id.is_none() && x.key == n));
        if slot.is_none() && only_existing {
            return;
        }
        if let Some(i) = slot {
            vm.key.clone_from(&ch.messages[i].key);
            ch.messages[i] = vm;
        } else {
            let at = ch
                .messages
                .partition_point(|x| x.id.as_ref().is_some_and(|i| (x.ts.0, i.0) <= (vm.ts.0, m.id.0)));
            ch.messages.insert(at, vm);
        }
        self.recount(&m.channel);
        self.paint_polls();
    }

    /// Marks each poll closed once its `ends` has passed, and sleeps until the next one does.
    pub(super) fn paint_polls(&mut self) {
        let now = self.clock.now_ms().max(self.poll_floor);
        let mut next: Option<u64> = None;
        for ch in self.chat.channels.iter_mut().chain(&mut self.chat.songs) {
            for p in ch
                .messages
                .iter_mut()
                .chain(ch.pins.iter_mut())
                .filter_map(|m| m.poll.as_mut())
            {
                if let Some(e) = &p.ends {
                    p.closed = e.0 <= now;
                    if !p.closed {
                        next = Some(next.map_or(e.0, |n| n.min(e.0)));
                    }
                }
            }
        }
        if self.poll_timer.as_ref().map(|(at, _)| *at) != next {
            self.poll_timer = next.map(|at| (at, Box::pin(self.clock.sleep(Duration::from_millis(at - now))) as Sleep));
        }
    }

    /// `id` is another device of our own signed-in account (the same `a:` who), so its messages are ours.
    fn same_account(&self, id: &MemberId) -> bool {
        let who = |i: &MemberId| self.raw.iter().find(|m| &m.id == i).and_then(|m| m.who.as_deref());
        match (self.room.me.as_ref().and_then(who), who(id)) {
            (Some(a), Some(b)) => a.starts_with("a:") && a == b,
            _ => false,
        }
    }

    /// A stored message as the UI draws it.
    pub(super) fn stored_vm(&self, m: &StoredMessage) -> MessageVm {
        let me = self.my_name();
        let mine = self.mine.contains(&m.id) || Some(&m.from) == self.room.me.as_ref() || self.same_account(&m.from);
        let mut vm = blank(
            format!("m{}", m.id.0),
            Some(m.from.clone()),
            m.name.clone(),
            m.text.clone(),
            m.ts.0,
        );
        vm.id = Some(m.id.clone());
        vm.mine = mine;
        vm.edited = m.edited == Some(true);
        vm.pinned = m.pinned == Some(true);
        vm.reply.clone_from(&m.reply);
        vm.image = (m.image.as_deref()).map(|src| ImageVm {
            src: src.into(),
            w: m.w,
            h: m.h,
        });
        vm.poll = m.poll.as_ref().map(|p| PollVm {
            question: p.question.clone(),
            options: p
                .options
                .iter()
                .enumerate()
                .map(|(i, text)| PollOptionVm {
                    text: text.clone(),
                    who: p
                        .votes
                        .iter()
                        .filter(|(_, v)| **v as usize == i)
                        .map(|(n, _)| n.clone())
                        .collect(),
                })
                .collect(),
            ends: p.ends.clone(),
            my_vote: p.votes.get(&me).copied(),
            closed: false,
        });
        vm.fwd.clone_from(&m.fwd);
        vm.system = m.system.is_some();
        vm.mine = mine && !vm.system; // nobody's line: nothing of yours to recall or edit
        vm.mentions_me = !mine && !vm.system && m.fwd.is_none() && mentions(&m.text, &[&me, "everyone"]);
        vm.file = file_of(&m.text, m.file.as_ref()).map(|mut f| {
            f.drive.clone_from(&m.drive);
            f.url = m
                .file
                .as_ref()
                .map(|r| r.blob.as_str())
                .or(m.drive.as_deref())
                .map(|b| self.jam.blob_url(b));
            f.keep_url = Some(self.jam.keep_url(&m.id.0.to_string()));
            f
        });
        vm.riff = m.riff.as_ref().map(|r| RiffVm {
            blob: r.blob.clone(),
            ext: r.ext.clone(),
            length: r.length,
            peaks: r.peaks.clone(),
            url: self.jam.blob_url(&r.blob),
        });
        vm.reactions = m
            .reactions
            .iter()
            .flatten()
            .map(|(emoji, who)| ReactionVm {
                emoji: emoji.clone(),
                mine: who.contains(&me),
                who: who.clone(),
            })
            .collect();
        vm
    }

    /// Who is typing in each channel, by name; people who left the roster drop out.
    pub(super) fn paint_typing(&mut self) {
        self.typing.retain(|((id, _), _)| self.raw.iter().any(|m| m.id == *id));
        for ch in self.chat.channels.iter_mut().chain(&mut self.chat.songs) {
            ch.typing = self
                .typing
                .iter()
                .filter(|((_, c), _)| *c == ch.name)
                .filter_map(|((id, _), _)| self.raw.iter().find(|m| m.id == *id))
                .map(|m| m.name.clone())
                .collect();
        }
    }

    /// Marks our message `nonce` as `d`, if it is still waiting for its echo.
    pub(super) fn mark(&mut self, nonce: &str, d: Delivery) {
        if let Some((key, _)) = self.dm_outgoing.get(nonce) {
            for m in self
                .chat
                .dms
                .iter_mut()
                .flat_map(|c| c.messages.iter_mut())
                .filter(|m| m.key == *key && m.delivery == Delivery::Pending)
            {
                m.delivery = d;
            }
        }
        for ch in self.chat.channels.iter_mut().chain(&mut self.chat.songs) {
            for m in ch
                .messages
                .iter_mut()
                .filter(|m| m.id.is_none() && m.key == nonce && m.delivery == Delivery::Pending)
            {
                m.delivery = d;
            }
        }
    }
}
