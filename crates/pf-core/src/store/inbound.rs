//! What the room says: each frame and welcome, and the channels and history they carry.

use std::collections::{BTreeMap, BTreeSet};

use pf_proto::{
    ChatMessage, ClientMsg, DriveReq, ErrorCode, FullWelcome, MemberId, Resume, ServerMsg, Signal, StoredMessage,
    Welcome,
};

use crate::call::CallEvent;
use crate::chat::files::FileEvent;
use crate::command::Command;

use super::{GHOST, Link, NO_PROFILE, Store, TYPING, blank_channel};
use crate::platform::{Clock, Identity, ReadStore, Socket};
use crate::vm::{
    ChannelVm, ChatVm, Delivery, DmVm, DriveVm, Event, MessageVm, OfflineVm, PeopleVm, Phase, PreviewVm, Problem,
    RoomVm, SearchVm, SoundsVm,
};

impl<S: Socket, C: Clock, I: Identity, R: ReadStore> Store<S, C, I, R> {
    // ---- messages from the room ----

    pub(super) fn frame(&mut self, text: &str) {
        if text == "pong" {
            return;
        }
        if self.file_ticket(text) {
            return;
        }
        // the jam room reads its own frames as today's JSON (a song keeps fields the typed protocol doesn't know)
        self.jam_alerts(text);
        let fx = self.jam.frame(text, self.clock.now_ms());
        self.jam_effects(fx);
        // a frame we can't read is dropped: a newer server may say more than we know (protocol.md)
        if let Ok(Some(msg)) = pf_proto::parse_server(text) {
            self.handle(msg);
        }
    }

    #[allow(clippy::too_many_lines)] // the one switch over the room's messages
    fn handle(&mut self, msg: ServerMsg) {
        match msg {
            ServerMsg::Welcome(w) => self.welcome(w),
            // a file transfer's signal: anyone in the room, in voice or not (not the calls')
            ServerMsg::Signal {
                from,
                data: Signal::File { file },
            } => drop(self.out.files.send(FileEvent::Signal { from, file })),
            ServerMsg::Signal { from, data } => self.call(CallEvent::Signal { from, data }),
            ServerMsg::Ring { from, channel } => self.event(Event::Ring { from, channel }),
            ServerMsg::Members { members, gone } => self.members(members, gone.as_ref()),
            ServerMsg::Error { msg, code } => self.refused(Problem { message: msg, code }),
            ServerMsg::Notice { text, nonce } => {
                if let Some(n) = nonce {
                    self.deadlines.retain(|(d, _)| *d != n);
                    self.mark(&n, Delivery::Failed);
                }
                self.event(Event::Notice(text));
            }
            ServerMsg::Key { key } => {
                self.room.key = Some(key.clone());
                self.event(Event::Key(key));
            }
            ServerMsg::Offline { who, name, pic, seen } => {
                let pic = pic.map(Into::into);
                self.offline.insert(who.clone(), OfflineVm { who, name, pic, seen });
                self.paint_people();
            }
            ServerMsg::Avatar { id, pic } => {
                match pic {
                    Some(p) => self.pics.insert(id, p.into()),
                    None => self.pics.remove(&id),
                };
                self.paint_people();
            }
            ServerMsg::Profile { id, profile } => {
                self.profiles.insert(id, profile);
                self.paint_people();
            }
            // our account joined voice on another device, or an admin disconnected us: out of voice here, still in the room
            ServerMsg::Moved { by } => {
                self.voice = None;
                self.send_voice(None);
                // an admin's disconnect (#667) is told by the room's notice, not as a move to another device
                if by.is_none() {
                    self.event(Event::Moved);
                }
            }
            ServerMsg::Open { open } => self.room.open = open,
            ServerMsg::RoomLook { name, pic } => self.set_look(name, pic),
            ServerMsg::ChannelRenamed { from, to, voice } => self.channel_renamed(&from, &to, voice),
            ServerMsg::Babytalk { on, seed } => {
                if on != self.room.babytalk {
                    self.event(Event::Babytalk(on));
                }
                self.room.babytalk = on;
                self.room.baby_seed = seed.filter(|_| on);
            }
            ServerMsg::Ee { ee } => self.ee = ee,
            ServerMsg::Grant { who, error } | ServerMsg::Invited { who, error } => {
                self.event(Event::InviteAnswer { who, error });
            }
            // a room's name only: an address would point the app at someone's own server
            ServerMsg::Invite { from, room } if crate::invite::is_name(&room) => {
                self.event(Event::Invited {
                    from,
                    room: room.to_lowercase(),
                });
            }
            ServerMsg::Link { code, error } => self.invite_answer(code.as_deref(), error),
            ServerMsg::Access { grants, invites } => {
                self.room.grants = grants;
                self.room.invites = Some(invites);
            }
            ServerMsg::Channels { channels, topics } => self.set_channels(&channels, &topics),
            ServerMsg::VoiceChannels { voice_channels } => {
                self.room.voice_channels = voice_channels;
                self.asked_voice_kept();
            }
            ServerMsg::Chat {
                msg: ChatMessage::Stored(m),
                nonce,
                fx,
            } => {
                self.mine.remove(&m.id); // a new message: whoever had its number before (#1608)
                // someone who sent a message is no longer typing (an update to it says nothing of that)
                self.typing.retain(|((i, c), _)| !(*i == m.from && *c == m.channel));
                self.paint_typing();
                self.put(&m, nonce.as_deref(), false);
                // a live message's room effects; the room's magic markers go on as their JSON
                let fx: Vec<String> = fx
                    .iter()
                    .flatten()
                    .filter_map(|f| serde_json::to_string(f).ok())
                    .collect();
                let mut effects = crate::chat::beth::chat_effects(&m.text, &self.ee, &fx);
                for e in &mut effects {
                    if let crate::chat::beth::Effect::Beth { msg, .. } = e {
                        *msg = Some(m.id.clone());
                    }
                }
                if !effects.is_empty() {
                    self.event(Event::Effects(effects));
                }
            }
            ServerMsg::System {
                msg: ChatMessage::Stored(m),
            } => {
                self.mine.remove(&m.id);
                self.put(&m, None, false);
            }
            ServerMsg::Update { msg } => match msg {
                // a change to a message we don't hold (older than our history) is ignored, as `messageUpdate` does
                ChatMessage::Stored(m) => self.put(&m, None, true),
                ChatMessage::Deleted(t) => {
                    if let Some(c) = self.chan_mut(&t.channel) {
                        c.messages.retain(|m| m.id.as_ref() != Some(&t.id));
                        c.pins.retain(|m| m.id.as_ref() != Some(&t.id));
                    }
                    self.recount(&t.channel);
                }
            },
            ServerMsg::Dm { msg, nonce } => self.dm(&msg, nonce.as_deref()),
            ServerMsg::Pins { channel, msgs } => {
                let pins: Vec<MessageVm> = msgs
                    .iter()
                    .filter_map(|m| match m {
                        ChatMessage::Stored(m) => Some(self.stored_vm(m)),
                        ChatMessage::Deleted(_) => None,
                    })
                    .collect();
                if let Some(c) = self.chan_mut(&channel) {
                    c.pins = pins;
                    self.pins_known.insert(channel);
                }
            }
            ServerMsg::Typing { id, channel } => {
                if Some(&id) != self.room.me.as_ref() {
                    let key = (id, channel);
                    self.typing.retain(|(k, _)| *k != key);
                    self.typing.push((key, Box::pin(self.clock.sleep(TYPING))));
                    self.paint_typing();
                }
            }
            ServerMsg::Read { reads } => {
                for (channel, t) in reads {
                    // only forward, as the room does; but it replaces our guess
                    let guess = self.guessed.remove(&channel);
                    if guess || self.reads.get(&channel).is_none_or(|r| r.0 < t.0) {
                        self.reads.insert(channel.clone(), t);
                        self.save_reads();
                        self.recount(&channel);
                    }
                }
            }
            ServerMsg::Search(a) => {
                if self.chat.search.as_ref().is_some_and(|s| s.q == a.q) {
                    self.chat.search = Some(SearchVm {
                        q: a.q,
                        loading: false,
                        hits: a.results.unwrap_or_default(),
                        error: a.error,
                    });
                }
            }
            ServerMsg::Gifs(a) => {
                // an older server ignores `stickers` and answers GIFs: never show those as stickers
                let is = a.stickers == Some(true);
                if let Some(g) = self.chat.gifs.as_mut().filter(|g| g.q == a.q && (g.stickers || !is)) {
                    g.loading = false;
                    if g.stickers && !is {
                        g.error = Some("This server can't search stickers yet.".into());
                    } else {
                        g.results.extend(a.results.unwrap_or_default());
                        g.next = a.next;
                        g.error = a.error;
                    }
                }
            }
            ServerMsg::Preview(a) => {
                let v = a.preview.flatten().map_or(PreviewVm::Unavailable, PreviewVm::Card);
                self.chat.previews.insert(a.url, v);
            }
            ServerMsg::JamChat(c) => self.song_chat(&c),
            ServerMsg::SongNews { history, mine } => self.song_news(history, &mine),
            ServerMsg::Jams { jams } => {
                // a deleted song takes its chat with it
                self.chat.songs.retain(|c| {
                    jams.iter()
                        .any(|j| c.name.strip_prefix("jam:") == Some(j.id.0.as_str()))
                });
                self.jam_watch.list(&jams);
                self.jam_voice_kept(&jams);
                self.jam.list(jams);
            }
            ServerMsg::Emoji { emoji } => self.chat.emoji = emoji,
            ServerMsg::Stickers { stickers } => self.change_stickers(stickers),
            ServerMsg::Sticker { name, pic } => self.sticker_pic(&name, &pic),
            ServerMsg::Events { events, mine } => {
                self.schedule.set(events, mine);
                self.paint_schedule();
            }
            ServerMsg::Board { sounds } => self.room.board = sounds,
            ServerMsg::Drive(a) => self.drive_answer(a),
            ServerMsg::Magic { magic } => self.room.magic = Some(magic),
            ServerMsg::Sounds(a) => {
                if let Some(v) = self.room.sounds.as_mut().filter(|v| v.q == a.q) {
                    v.loading = false;
                    v.results = a.results.unwrap_or_default();
                    v.error = a.error;
                }
            }
            ServerMsg::Sound { from, name, url } => self.sound(from, name, url),
            // shortcut: calls and the rest are later issues' messages; dropped here (jamSong: the jam room's, above)
            _ => {}
        }
    }

    pub(super) fn soundboard(&mut self, c: Command) {
        match c {
            Command::PlaySound { url } => self.send(&ClientMsg::Sound { url }),
            Command::Sounds { q } => {
                // the servers answer with the query as they read it (rules.ts plain, 50, lowercased); under 2 characters is
                // the top list
                let q = crate::jam::js::plain(Some(&serde_json::Value::String(q)), 50).to_lowercase();
                let q = if q.chars().count() >= 2 { q } else { String::new() };
                self.room.sounds = Some(SoundsVm {
                    q: q.clone(),
                    loading: true,
                    results: Vec::new(),
                    error: None,
                });
                self.send(&ClientMsg::Sounds { q });
            }
            Command::Board(b) => self.send(&ClientMsg::Board(b)),
            _ => {}
        }
    }

    /// A board sound: played only in voice, not deafened, and not from someone muted for us (Mute for me covers their
    /// sounds too, as soundboard.ts `gotSound`).
    fn sound(&self, from: MemberId, name: String, url: String) {
        let muted = (self.raw.iter()).any(|m| m.id == from && self.ears_for(&m.name).muted);
        if self.voice.is_some() && !self.room.call.deafened && !muted {
            self.event(Event::Sound { from, name, url });
        }
    }

    pub(super) fn refused(&mut self, p: Problem) {
        // a private server: the identity may have been missing (the account's fetch was slow) or old, so once more with
        // a fresh one before failing (as today's connect.ts)
        if !self.joined && self.private.is_none() && p.code == Some(ErrorCode::PrivateServer) {
            self.private = Some(p);
            self.connect();
            return;
        }
        let removed = self.joined;
        self.link = Link::Down;
        self.reconnecting = 0;
        self.room.phase = if removed { Phase::Removed(p) } else { Phase::Failed(p) };
        // nothing rejoins: a deleted room would be made again (#772)
        self.req = None;
        self.joined = false;
    }

    fn welcome(&mut self, w: Welcome) {
        let (id, resumed, lite) = match &w {
            Welcome::Lite(l) => (l.id.clone(), false, true),
            Welcome::Full(f) => (f.id.clone(), f.resumed == Some(true), false),
        };
        let back = self.joined;
        let same = resumed && self.room.me.as_ref() == Some(&id);
        // a lite session carries on across a reconnect (it never resumes, and its history is only the newest)
        if self.joined && !same && !lite {
            // a new id (an older server, a secret the room forgot): nothing carries over but what we haven't sent
            let unsent = self.unsent(&id);
            let (key, lite) = (self.room.key.clone(), self.room.lite);
            self.raw.clear();
            self.watch_again.clear();
            self.mine.clear();
            self.pics.clear();
            self.profiles.clear();
            self.chat = unsent;
            self.ghosts.clear();
            self.ghost_timer = None;
            self.people = PeopleVm {
                room: self.people.room.take(),
                ..PeopleVm::default()
            };
            // read times are per channel, not per member: they survive a new id
            self.read_out.clear();
            self.pins_known.clear();
            self.typing.clear();
            self.deadlines.clear();
            self.room = RoomVm {
                room: self.room.room.take(),
                lite,
                key,
                call: self.room.call.settings(),
                ..RoomVm::default()
            };
            self.event(Event::SessionReset);
        }
        if same {
            // one already held stays held, in the voice they had
            self.ghosts
                .retain(|g| !self.raw.iter().any(|m| m.id == g.id && m.voice != pf_proto::Voice::Out));
            let more = self.raw.iter().filter(|m| !self.ghosts.iter().any(|g| g.id == m.id));
            let more: Vec<_> = more.cloned().collect();
            self.ghosts.extend(more);
            self.signals_lost = true;
            self.ghost_timer = Some(Box::pin(self.clock.sleep(GHOST)));
        }
        self.reconnecting = 0;
        self.joined = true;
        if let Some(r) = &mut self.req {
            r.inv = None; // used, or not needed: access is ours now, and a used code would count as a wrong password
        }
        self.room.phase = Phase::Joined;
        self.room.me = Some(id.clone());
        match w {
            Welcome::Lite(l) => {
                self.resume = None;
                self.room.lite = true;
                self.room.open = l.open == Some(true);
                self.room.links = l.links == Some(true);
                self.room.may_invite = l.may_invite == Some(true);
                self.set_look(l.room_name, l.room_pic);
                self.room.voice_channels = l.voice_channels;
                self.take_key(l.key);
                self.take_mine(l.history.values().flatten(), &l.mine);
                self.set_channels(&l.channels, &BTreeMap::new());
                self.history(l.history, false);
                self.ask_song_news(); // for the rail's count (the room's songs aren't known to a lite join)
            }
            Welcome::Full(f) => {
                let songs = !f.jams.is_empty();
                self.full_welcome(*f, id);
                // before this welcome's guesses: a guess is not a time we last read anything
                if songs {
                    self.ask_song_news();
                }
            }
        }
        self.guess_reads();
        // what was pinned or deleted while we were away: ask for each list we hold again
        for channel in self.pins_known.clone() {
            self.send(&ClientMsg::Pins { channel });
        }
        self.paint_polls();
        self.send_reads();
        // the room forgot (or never had) our voice, mute and status: say them again
        if back && !lite {
            let click = (self.voice.is_some())
                .then(|| self.jam.click_back(self.clock.now_ms()))
                .flatten();
            self.send_voice(click);
            if let (Some((muted, deafened)), true) = (self.mic, self.voice.is_some()) {
                self.send(&ClientMsg::Mic { muted, deafened });
            }
        }
        if lite {
            return;
        }
        // the room forgets our picture, status and profile with us: say them after every welcome, as today
        if let Some(pic) = self.my_pic.clone() {
            self.send(&ClientMsg::Avatar { pic: Some(pic) });
        }
        if let Some(s) = self.status.clone() {
            self.send(&s);
        }
        self.sent_profile = NO_PROFILE.into();
        self.send_profile();
    }

    /// The room's Drive: its status (every member), or the sign-in page an admin asked for (`Command::Drive`).
    fn drive_answer(&mut self, a: pf_proto::DriveAnswer) {
        if let Some(url) = a.url {
            // a room we don't run can't send the app anywhere but Google's own sign-in
            let google = url.starts_with("https://accounts.google.com/");
            if std::mem::take(&mut self.room.drive.linking) && google {
                self.event(Event::DriveSignIn(url));
            }
            return;
        }
        let linked = a.linked == Some(true);
        let space = crate::RoomSpace::of(&a);
        let error = a.error;
        self.room.drive_linked = linked;
        self.jam.set_drive_linked(linked);
        self.room.drive = DriveVm {
            linked,
            email: a.email,
            error: error.clone(),
            linking: self.room.drive.linking && !linked && error.is_none(),
            space,
        };
    }

    fn full_welcome(&mut self, f: FullWelcome, id: MemberId) {
        self.ice_servers = f.ice_servers.clone().unwrap_or_default();
        let _ = self.out.files.send(FileEvent::Ice(self.ice_servers.clone()));
        let name = self.req.as_ref().map_or_else(String::new, |r| r.name.clone());
        let room = self.req.as_ref().map_or_else(String::new, |r| r.url.0.clone());
        self.jam.set_key(f.jam_key.clone());
        self.room.file_max = f.file_max;
        self.room.links = f.links == Some(true);
        self.room.may_invite = f.may_invite == Some(true);
        if f.file_max.is_some() {
            // only a room server has a Drive; it says whether one is linked
            self.send(&ClientMsg::Drive(DriveReq::Status));
        }
        let fx = self
            .jam
            .welcome(id.clone(), &name, &room, f.jams.clone(), self.clock.now_ms());
        self.jam_effects(fx);
        self.jam_voice_kept(&f.jams);
        self.resume = f.resume.map(|secret| Resume { id, secret });
        self.room.lite = false;
        self.room.open = f.open == Some(true);
        self.set_look(f.room_name, f.room_pic);
        self.room.voice_channels = f.voice_channels.unwrap_or_default();
        self.take_key(f.key);
        self.room.babytalk = f.babytalk == Some(true);
        self.room.baby_seed = f.baby_seed.filter(|_| self.room.babytalk);
        self.ee = f.ee.unwrap_or_default();
        self.room.board = f.board;
        if let Some(mine) = &f.mine {
            self.take_mine(f.history.values().flatten(), mine);
        }
        self.set_channels(&f.channels, &f.topics);
        self.history(f.history, true);
        self.chat.emoji = f.emoji;
        self.set_stickers(f.stickers);
        // ids are the welcome's keys; one that isn't a number is no member of ours
        let by_id = |k: String| k.parse().ok().map(MemberId);
        self.pics
            .extend(f.pics.into_iter().filter_map(|(k, v)| Some((by_id(k)?, v.into()))));
        self.profiles
            .extend(f.profiles.into_iter().filter_map(|(k, v)| Some((by_id(k)?, v))));
        self.accounts = f.offline.is_some();
        self.offline = f
            .offline
            .unwrap_or_default()
            .into_iter()
            .map(|o| {
                let vm = OfflineVm {
                    who: o.who,
                    name: o.name,
                    pic: o.pic.map(Into::into),
                    seen: o.seen,
                };
                (vm.who.clone(), vm)
            })
            .collect();
        self.paint_people();
    }

    fn take_key(&mut self, key: Option<String>) {
        if let Some(k) = key {
            self.room.key = Some(k.clone());
            self.event(Event::Key(k));
        }
    }

    fn set_channels(&mut self, names: &[String], topics: &BTreeMap<String, String>) {
        let mut old = std::mem::take(&mut self.chat.channels);
        self.chat.channels = names
            .iter()
            .map(|n| {
                let mut ch = old
                    .iter()
                    .position(|c| &c.name == n)
                    .map_or_else(|| blank_channel(n), |i| old.swap_remove(i));
                ch.topic = topics.get(n).cloned().unwrap_or_default();
                ch
            })
            .collect();
        // a song's chat isn't in the room's list
        self.typing
            .retain(|((_, c), _)| names.contains(c) || c.starts_with("jam:"));
        for n in names {
            self.recount(n);
        }
        self.paint_typing();
    }

    /// A welcome's history. A full one is the whole truth (what was deleted while we were away is gone), so `replace`
    /// rebuilds each channel from it; a lite one is only the newest, so it is merged. Our own messages not yet the
    /// room's are checked against it: one it has is dropped (it was stored, the echo was lost), the rest are "Not
    /// sent", since nothing can echo them now.
    fn history(&mut self, mut history: BTreeMap<String, Vec<ChatMessage>>, replace: bool) {
        let names: Vec<String> = self.chat.channels.iter().map(|c| c.name.clone()).collect();
        for name in names {
            let stored: Vec<StoredMessage> = history
                .remove(&name)
                .unwrap_or_default()
                .into_iter()
                .filter_map(|m| match m {
                    ChatMessage::Stored(m) => Some(*m),
                    ChatMessage::Deleted(_) => None,
                })
                .collect();
            let Some(ch) = self.chat.channels.iter_mut().find(|c| c.name == name) else {
                continue;
            };
            let (local, kept): (Vec<MessageVm>, Vec<MessageVm>) = std::mem::take(&mut ch.messages)
                .into_iter()
                .partition(|m| m.id.is_none());
            if !replace {
                ch.messages = kept;
            }
            for m in &stored {
                self.put(m, None, false);
            }
            let left = self.not_stored(local, &stored);
            for mut row in left {
                self.deadlines.retain(|(n, _)| *n != row.key);
                row.delivery = Delivery::Failed;
                if let Some(ch) = self.chat.channels.iter_mut().find(|c| c.name == name) {
                    ch.messages.push(row);
                }
            }
        }
        // a song's chat comes on its own later (`song_stored`), but its echoes are as lost
        let waiting: Vec<String> = (self.chat.songs.iter())
            .flat_map(|s| &s.messages)
            .filter(|m| m.id.is_none())
            .map(|m| m.key.clone())
            .collect();
        for key in waiting {
            self.deadlines.retain(|(n, _)| *n != key);
            self.mark(&key, Delivery::Failed);
        }
    }

    /// Of our own rows without an id, those the room doesn't have: one among `stored` was taken, its echo lost.
    fn not_stored(&mut self, local: Vec<MessageVm>, stored: &[StoredMessage]) -> Vec<MessageVm> {
        let mut taken = BTreeSet::new();
        let mut left = Vec::new();
        for row in local {
            let hit = self.outgoing.get(&row.key).and_then(|o| {
                stored.iter().position(|m| {
                    let ours = Some(&m.from) == self.room.me.as_ref() || self.mine.contains(&m.id);
                    !taken.contains(&m.id.0) && ours && m.text == o.chat.text && m.ts.0 >= o.sent_ms
                })
            });
            if let Some(i) = hit {
                taken.insert(stored[i].id.0);
                self.deadlines.retain(|(n, _)| *n != row.key);
                self.outgoing.remove(&row.key);
            } else {
                left.push(row);
            }
        }
        left
    }

    /// A song chat's messages as the room has them; ours that turn out to be among them aren't unsent any more.
    pub(super) fn song_stored(&mut self, channel: &str, msgs: &[StoredMessage]) {
        for m in msgs {
            self.put(m, None, false);
        }
        let Some(s) = self.chat.songs.iter_mut().find(|s| s.name == channel) else {
            return;
        };
        let (local, kept) = std::mem::take(&mut s.messages)
            .into_iter()
            .partition(|m| m.id.is_none());
        s.messages = kept;
        let left = self.not_stored(local, msgs);
        if let Some(s) = self.chat.songs.iter_mut().find(|s| s.name == channel) {
            s.messages.extend(left);
        }
    }

    /// The chat with only what the room never took, all "Not sent", for a session whose ids start over: ours from now
    /// on under `me`. A channel's and a song's go back to where they were; a conversation gets a stand-in id until its
    /// friend is found (`find_dms`), since its old one may be someone else now.
    fn unsent(&mut self, me: &MemberId) -> ChatVm {
        let old = std::mem::take(&mut self.chat);
        let keep = |messages: Vec<MessageVm>| -> Vec<MessageVm> {
            (messages.into_iter())
                .filter(|m| m.id.is_none() && m.mine && m.delivery != Delivery::Sent)
                .map(|m| MessageVm {
                    from: Some(me.clone()),
                    delivery: Delivery::Failed,
                    ..m
                })
                .collect()
        };
        let rows = |list: Vec<ChannelVm>| -> Vec<ChannelVm> {
            (list.into_iter())
                .map(|c| ChannelVm {
                    messages: keep(c.messages),
                    ..blank_channel(&c.name)
                })
                .filter(|c| !c.messages.is_empty())
                .collect()
        };
        let mut chat = ChatVm {
            room: old.room,
            channels: rows(old.channels),
            songs: rows(old.songs),
            ..ChatVm::default()
        };
        let mut lost = BTreeMap::new();
        for d in old.dms {
            let messages = keep(d.messages);
            if messages.is_empty() {
                continue;
            }
            // kept as it was if the room starts over twice before they're back
            let known = self.lost_dms.get(&d.with).cloned();
            let who = known.unwrap_or_else(|| {
                let m = self.raw.iter().chain(&self.ghosts).find(|m| m.id == d.with);
                m.and_then(|m| m.who.clone())
            });
            let with = MemberId(u32::MAX - lost.len() as u32); // a room counts its ids up from 1
            lost.insert(with.clone(), who);
            chat.dms.push(DmVm {
                with,
                messages,
                unread: 0,
                gone: true,
                ..d
            });
        }
        self.lost_dms = lost;
        let kept = |key: &String| {
            let mut all = (chat.channels.iter().chain(&chat.songs).flat_map(|c| &c.messages))
                .chain(chat.dms.iter().flat_map(|d| &d.messages));
            all.any(|m| m.key == *key)
        };
        self.outgoing.retain(|key, _| kept(key));
        self.dm_outgoing.retain(|_, (key, _)| kept(key));
        chat
    }
}
