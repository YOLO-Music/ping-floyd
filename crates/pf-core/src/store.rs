use std::collections::{BTreeMap, BTreeSet};
use std::task::Poll;
use std::time::Duration;

use pf_proto::{
    ChatMessage, ClientMsg, ErrorCode, FullWelcome, Join, Lite, Member, MemberId, Ms, MsgId, Profile, Reply, Resume,
    ServerMsg, StoredMessage, Voice, Welcome,
};
use tokio::sync::{mpsc, watch};

use crate::Error;
use crate::command::{Command, JoinRequest, RoomUrl};
use crate::platform::{BoxFuture, Clock, Conn, Identity, MaybeSend, NoIdentity, Socket};
use crate::vm::{
    ChannelVm, ChatVm, Delivery, Event, MessageVm, OfflineVm, PeopleVm, PersonVm, Phase, Problem, Revised, RoomVm,
};

/// How long a friend missing after our reconnect stays on the roster (as `GHOST_MS` today).
const GHOST: Duration = Duration::from_secs(20);
/// A quiet connection isn't dropped as idle.
const PING: Duration = Duration::from_secs(30);
/// A sent message the room hasn't echoed by now is "Not sent" (as `sendChat` today).
const SEND_DEADLINE: Duration = Duration::from_secs(10);
/// A connect that hasn't opened by now is a failed one (a half-open network can hang forever).
const CONNECT: Duration = Duration::from_secs(15);
/// The room takes one profile change per 2 s and drops the rest silently (as `sendProfile` today).
const PROFILE_GAP_MS: u64 = 2100;
/// The Offline group's length (as `renderMembers` today; the room sends at most as many).
const OFFLINE_MAX: usize = 100;

type Sleep = BoxFuture<()>;
type Connecting = BoxFuture<Result<(Conn, Option<String>), Error>>;

/// The UI's end: send commands, read the latest view models, drain events (ADR-026).
pub struct Core {
    pub commands: mpsc::UnboundedSender<Command>,
    pub room: watch::Receiver<RoomVm>,
    pub chat: watch::Receiver<ChatVm>,
    pub people: watch::Receiver<PeopleVm>,
    pub events: mpsc::UnboundedReceiver<Event>,
}

/// Makes the `Store` and its handle, for a guest (or an identity only given at `Join`). Spawn the returned future on
/// the runtime (`tokio::spawn`, or the browser's). It ends when `Core.commands` is dropped.
pub fn spawn<S: Socket, C: Clock>(socket: S, clock: C) -> (Core, impl Future<Output = ()> + MaybeSend) {
    spawn_with(socket, clock, NoIdentity)
}

/// As [`spawn`], asking `identity` for a fresh signed identity on every connect.
pub fn spawn_with<S: Socket, C: Clock, I: Identity>(
    socket: S,
    clock: C,
    identity: I,
) -> (Core, impl Future<Output = ()> + MaybeSend) {
    let (commands, rx) = mpsc::unbounded_channel();
    let (room_tx, room) = watch::channel(RoomVm::default());
    let (chat_tx, chat) = watch::channel(ChatVm::default());
    let (people_tx, people) = watch::channel(PeopleVm::default());
    let (events_tx, events) = mpsc::unbounded_channel();
    let store = Store {
        socket,
        clock,
        identity,
        out: Out {
            room: room_tx,
            chat: chat_tx,
            people: people_tx,
            events: events_tx,
        },
        room: RoomVm::default(),
        chat: ChatVm::default(),
        people: PeopleVm::default(),
        link: Link::Down,
        ghost_timer: None,
        deadlines: Vec::new(),
        outgoing: BTreeMap::new(),
        req: None,
        resume: None,
        reconnecting: 0,
        private: None,
        joined: false,
        raw: Vec::new(),
        ghosts: Vec::new(),
        mine: BTreeSet::new(),
        voice: None,
        mic: None,
        status: None,
        nonce: 0,
        pics: BTreeMap::new(),
        profiles: BTreeMap::new(),
        offline: BTreeMap::new(),
        accounts: false,
        my_pic: None,
        my_profile: None,
        sent_profile: NO_PROFILE.into(),
        profile_at: 0,
        profile_timer: None,
    };
    (
        Core {
            commands,
            room,
            chat,
            people,
            events,
        },
        store.run(rx),
    )
}

struct Out {
    room: watch::Sender<RoomVm>,
    chat: watch::Sender<ChatVm>,
    people: watch::Sender<PeopleVm>,
    events: mpsc::UnboundedSender<Event>,
}

enum Link {
    Down,
    Connecting(Connecting),
    Waiting(Sleep),
    Up { conn: Conn, ping: Sleep },
}

enum LinkEv {
    Connected(Result<(Conn, Option<String>), Error>),
    RetryDue,
    Frame(Option<String>),
    Ping,
}

impl Link {
    async fn next(&mut self) -> LinkEv {
        match self {
            Link::Down => std::future::pending().await,
            Link::Connecting(f) => LinkEv::Connected(f.await),
            Link::Waiting(f) => {
                f.await;
                LinkEv::RetryDue
            }
            Link::Up { conn, ping } => tokio::select! {
                f = conn.rx.recv() => LinkEv::Frame(f),
                () = ping => LinkEv::Ping,
            },
        }
    }
}

/// What we sent for a message not yet the room's copy: to resend it (with its reply) and to tell it from the room's.
struct Outgoing {
    text: String,
    reply: Option<Reply>,
    sent_ms: u64,
}

/// The one owner of session state (ADR-025).
struct Store<S, C, I> {
    socket: S,
    clock: C,
    identity: I,
    out: Out,
    room: RoomVm,
    chat: ChatVm,
    people: PeopleVm,
    link: Link,
    ghost_timer: Option<Sleep>,
    /// One per message awaiting its echo, by nonce.
    deadlines: Vec<(String, Sleep)>,
    /// Messages shown as pending or not sent, by nonce.
    outgoing: BTreeMap<String, Outgoing>,
    req: Option<JoinRequest>,
    /// Our id back for a seamless reconnect; a new secret comes with each welcome.
    resume: Option<Resume>,
    /// Failed connect or reconnect attempts in a row; 0 when none.
    reconnecting: u32,
    /// A private server refused this join: it's tried once more with a fresh identity, and a retry that fails ends with
    /// this refusal.
    private: Option<Problem>,
    /// Welcomed at least once in this session.
    joined: bool,
    /// The roster as the server last sent it.
    raw: Vec<Member>,
    ghosts: Vec<Member>,
    /// Ids of our own messages, from any visit.
    mine: BTreeSet<MsgId>,
    voice: Option<String>,
    mic: Option<(bool, bool)>,
    /// Our last status, emoji, presence and activity: the room forgets them when it restarts.
    status: Option<ClientMsg>,
    nonce: u64,
    /// Members' profile pictures and profiles, by id. A resumed welcome keeps those of friends not back yet.
    pics: BTreeMap<MemberId, String>,
    profiles: BTreeMap<MemberId, Profile>,
    /// Signed-in accounts not here, by `who` (worker only).
    offline: BTreeMap<String, OfflineVm>,
    /// The room checks identities (a room server's welcome has `offline`; a host's doesn't): members without one are
    /// guests.
    accounts: bool,
    /// Our own picture and profile: the user's, so kept across joins, and said again after every welcome.
    my_pic: Option<String>,
    my_profile: Option<Profile>,
    /// The profile the room last got from us, as JSON (`{}`: none yet on this connection).
    sent_profile: String,
    profile_at: u64,
    profile_timer: Option<Sleep>,
}

const NO_PROFILE: &str = "{}";

fn profile_json(p: Option<&Profile>) -> String {
    p.and_then(|p| serde_json::to_string(p).ok())
        .unwrap_or_else(|| NO_PROFILE.into())
}

/// Completes with the nonce of the first deadline to pass; pends forever with none.
async fn next_deadline(deadlines: &mut [(String, Sleep)]) -> String {
    std::future::poll_fn(|cx| {
        for (nonce, sleep) in deadlines.iter_mut() {
            if sleep.as_mut().poll(cx).is_ready() {
                return Poll::Ready(nonce.clone());
            }
        }
        Poll::Pending
    })
    .await
}

impl<S: Socket, C: Clock, I: Identity> Store<S, C, I> {
    async fn run(mut self, mut cmds: mpsc::UnboundedReceiver<Command>) {
        loop {
            tokio::select! {
                cmd = cmds.recv() => match cmd {
                    Some(c) => self.command(c),
                    None => break,
                },
                ev = self.link.next() => self.link_event(ev),
                () = async { match &mut self.ghost_timer { Some(t) => t.await, None => std::future::pending().await } } => {
                    self.ghost_timer = None;
                    self.ghosts.clear();
                    self.paint_people();
                }
                () = async { match &mut self.profile_timer { Some(t) => t.await, None => std::future::pending().await } } => {
                    self.profile_due();
                }
                nonce = next_deadline(&mut self.deadlines) => {
                    self.deadlines.retain(|(n, _)| *n != nonce);
                    self.mark(&nonce, Delivery::Failed);
                }
            }
            self.publish();
        }
    }

    fn publish(&self) {
        fn put<T: PartialEq + Clone + Revised>(tx: &watch::Sender<T>, cur: &T) {
            tx.send_if_modified(|old| {
                let mut next = cur.clone();
                *next.revision_mut() = *old.revision_mut();
                if next == *old {
                    return false;
                }
                *next.revision_mut() += 1;
                *old = next;
                true
            });
        }
        put(&self.out.room, &self.room);
        put(&self.out.chat, &self.chat);
        put(&self.out.people, &self.people);
    }

    fn event(&self, e: Event) {
        // the UI may have dropped its end; nothing to tell then
        let _ = self.out.events.send(e);
    }

    // ---- commands ----

    fn command(&mut self, c: Command) {
        match c {
            Command::Join(req) => self.join(*req),
            Command::Leave => {
                self.send(&ClientMsg::Leave);
                self.reset();
            }
            Command::SendChat { channel, text, reply } => self.send_chat(&channel, text, reply),
            Command::Retry { channel, key } => self.retry(&channel, &key),
            Command::Typing { channel } => self.send(&ClientMsg::Typing { channel }),
            Command::SetVoice(channel) => {
                self.voice.clone_from(&channel);
                self.send_voice();
            }
            Command::SetMic { muted, deafened } => {
                self.mic = Some((muted, deafened));
                self.send(&ClientMsg::Mic { muted, deafened });
            }
            Command::SetStatus {
                status,
                emoji,
                presence,
                activity,
            } => {
                let msg = ClientMsg::Status {
                    status,
                    emoji,
                    presence,
                    activity,
                };
                self.send(&msg);
                self.status = Some(msg);
            }
            Command::Rename(name) => self.send(&ClientMsg::Rename { name }),
            Command::SetAvatar(pic) => {
                self.my_pic.clone_from(&pic);
                if self.is_joined() {
                    self.send(&ClientMsg::Avatar { pic });
                }
            }
            Command::SetProfile(p) => {
                // ours shows at once, as today; friends get it from the room
                if let (true, Some(me)) = (self.is_joined(), self.room.me.clone()) {
                    self.profiles.insert(me, p.clone());
                    self.paint_people();
                }
                self.my_profile = Some(p);
                self.send_profile();
            }
        }
    }

    /// Sends our profile if the room doesn't have it yet, no sooner than `PROFILE_GAP_MS` after the last.
    fn send_profile(&mut self) {
        self.profile_timer = None;
        if !self.is_joined() || profile_json(self.my_profile.as_ref()) == self.sent_profile {
            return;
        }
        let wait = (self.profile_at + PROFILE_GAP_MS).saturating_sub(self.clock.now_ms());
        self.profile_timer = Some(Box::pin(self.clock.sleep(Duration::from_millis(wait))));
    }

    fn profile_due(&mut self) {
        self.profile_timer = None;
        let Some(profile) = self.my_profile.clone() else { return };
        self.sent_profile = profile_json(Some(&profile));
        self.profile_at = self.clock.now_ms();
        self.send(&ClientMsg::Profile { profile });
    }

    fn send_voice(&mut self) {
        let msg = ClientMsg::Voice {
            joined: self.voice.is_some(),
            channel: self.voice.clone(),
            click: None,
        };
        self.send(&msg);
    }

    fn is_joined(&self) -> bool {
        matches!(self.room.phase, Phase::Joined)
    }

    /// Sends a message, shown at once as pending. Not connected (a reconnect, say): it is kept as "Not sent" with
    /// Retry, never dropped, because the UI has already cleared its box.
    fn send_chat(&mut self, channel: &str, text: String, reply: Option<Reply>) {
        if text.trim().is_empty() {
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
        let Some(ch) = self.chat.channels.iter_mut().find(|c| c.name == channel) else {
            return;
        };
        ch.messages.push(MessageVm {
            key: nonce.clone(),
            id: None,
            from: me,
            name,
            text: text.clone(),
            ts: Ms(sent_ms),
            mine: true,
            edited: false,
            delivery: if online { Delivery::Pending } else { Delivery::Failed },
        });
        self.outgoing.insert(
            nonce.clone(),
            Outgoing {
                text: text.clone(),
                reply: reply.clone(),
                sent_ms,
            },
        );
        if !online {
            return;
        }
        self.deadlines
            .push((nonce.clone(), Box::pin(self.clock.sleep(SEND_DEADLINE))));
        self.send(&ClientMsg::Chat(pf_proto::Chat {
            channel: channel.to_owned(),
            text,
            image: None,
            w: None,
            h: None,
            reply,
            poll: None,
            nonce: Some(nonce),
        }));
    }

    fn retry(&mut self, channel: &str, key: &str) {
        if !self.is_joined() {
            // the row stays "Not sent" until we're back
            self.event(Event::Notice("Not connected to the room.".into()));
            return;
        }
        let Some(ch) = self.chat.channels.iter_mut().find(|c| c.name == channel) else {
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
        let (text, reply) = self
            .outgoing
            .remove(&old.key)
            .map_or((old.text, None), |o| (o.text, o.reply));
        self.send_chat(channel, text, reply);
    }

    fn my_name(&self) -> String {
        self.raw
            .iter()
            .find(|m| Some(&m.id) == self.room.me.as_ref())
            .map_or_else(
                || self.req.as_ref().map_or_default(|r| r.name.clone()),
                |m| m.name.clone(),
            )
    }

    fn join(&mut self, req: JoinRequest) {
        self.reset();
        self.room.phase = Phase::Connecting;
        self.room.lite = req.lite.is_some();
        self.req = Some(req);
        self.connect();
    }

    /// Back to nothing: a leave, or a join to another room.
    fn reset(&mut self) {
        self.link = Link::Down;
        self.ghost_timer = None;
        self.deadlines.clear();
        self.outgoing.clear();
        self.req = None;
        self.resume = None;
        self.reconnecting = 0;
        self.private = None;
        self.joined = false;
        self.raw.clear();
        self.ghosts.clear();
        self.mine.clear();
        self.voice = None;
        self.mic = None;
        self.status = None;
        self.pics.clear();
        self.profiles.clear();
        self.offline.clear();
        self.accounts = false;
        self.sent_profile = NO_PROFILE.into();
        self.profile_timer = None;
        self.room = RoomVm::default();
        self.chat = ChatVm::default();
        self.people = PeopleVm::default();
    }

    // ---- the socket ----

    /// Opens the socket with a fresh identity, giving up after `CONNECT`.
    fn connect(&mut self) {
        let Some(req) = &self.req else { return };
        let url: RoomUrl = req.url.clone();
        // a token given at Join is good for the first connect only (they last an hour)
        let first = (!self.joined && self.reconnecting == 0)
            .then(|| req.identity.clone())
            .flatten();
        let (socket, identity, timeout) = (self.socket.clone(), self.identity.clone(), self.clock.sleep(CONNECT));
        let work = async move {
            let id = identity.fresh(url.clone()).await.or(first);
            let conn = socket.connect(url.0).await?;
            Ok((conn, id))
        };
        self.link = Link::Connecting(Box::pin(async move {
            tokio::select! {
                r = work => r,
                () = timeout => Err(Error::Connect("timed out".into())),
            }
        }));
    }

    fn send(&mut self, msg: &ClientMsg) {
        if let (Link::Up { conn, .. }, Ok(text)) = (&self.link, serde_json::to_string(msg)) {
            // a closed socket shows up as the receiver ending; the reconnect handles it
            let _ = conn.tx.send(text);
        }
    }

    fn link_event(&mut self, ev: LinkEv) {
        match ev {
            LinkEv::Connected(Ok((conn, identity))) => {
                let ping = Box::pin(self.clock.sleep(PING));
                self.link = Link::Up { conn, ping };
                let join = self.join_msg(identity);
                self.send(&join);
            }
            LinkEv::Connected(Err(_)) | LinkEv::Frame(None) => self.closed(),
            LinkEv::RetryDue => self.connect(),
            LinkEv::Frame(Some(text)) => self.frame(&text),
            LinkEv::Ping => {
                if let Link::Up { conn, ping } = &mut self.link {
                    let _ = conn.tx.send("ping".into());
                    *ping = Box::pin(self.clock.sleep(PING));
                }
            }
        }
    }

    fn join_msg(&self, identity: Option<String>) -> ClientMsg {
        let req = self.req.clone().unwrap_or_default();
        // the newest we hold per channel moves `since` forward, so a lite reconnect asks only for what's new
        let lite = req.lite.map(|mut since| {
            for ch in &self.chat.channels {
                let held = ch.messages.iter().filter(|m| m.id.is_some()).map(|m| m.ts.0).max();
                if let Some(t) = held {
                    let e = since.entry(ch.name.clone()).or_insert(0);
                    *e = (*e).max(t);
                }
            }
            Lite {
                since: since.into_iter().map(|(k, v)| (k, Ms(v))).collect(),
            }
        });
        ClientMsg::Join(Join {
            v: 2, // the protocol we speak (#544)
            name: Some(req.name),
            password: Some(req.password),
            key: self.room.key.clone().or(req.key),
            owner_key: req.owner_key,
            owner_keys_old: (!req.owner_keys_old.is_empty()).then_some(req.owner_keys_old),
            identity,
            // a lite session never resumes (the server ignores one)
            resume: if lite.is_some() { None } else { self.resume.clone() },
            lite,
        })
    }

    /// The socket closed or never opened.
    fn closed(&mut self) {
        self.link = Link::Down;
        let Some(req) = &self.req else { return };
        if !self.joined
            && let Some(p) = self.private.clone()
        {
            return self.refused(p);
        }
        // a first connect that fails is final, unless it's a launch join (`retry`) or a lite one, as today
        if !self.joined && !req.retry && req.lite.is_none() {
            self.room.phase = Phase::Failed(Problem {
                message: "Could not reach the room server. Check your internet connection.".into(),
                code: None,
            });
            return;
        }
        // 1, 2, 4 … 60 s
        self.reconnecting += 1;
        let wait = Duration::from_secs(2u64.pow((self.reconnecting - 1).min(6)).min(60));
        self.room.phase = Phase::Reconnecting {
            attempt: self.reconnecting,
        };
        self.link = Link::Waiting(Box::pin(self.clock.sleep(wait)));
    }

    // ---- messages from the room ----

    fn frame(&mut self, text: &str) {
        if text == "pong" {
            return;
        }
        // a frame we can't read is dropped: a newer server may say more than we know (protocol.md)
        if let Ok(Some(msg)) = pf_proto::parse_server(text) {
            self.handle(msg);
        }
    }

    fn handle(&mut self, msg: ServerMsg) {
        match msg {
            ServerMsg::Welcome(w) => self.welcome(w),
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
                self.offline.insert(who.clone(), OfflineVm { who, name, pic, seen });
                self.paint_people();
            }
            ServerMsg::Avatar { id, pic } => {
                match pic {
                    Some(p) => self.pics.insert(id, p),
                    None => self.pics.remove(&id),
                };
                self.paint_people();
            }
            ServerMsg::Profile { id, profile } => {
                self.profiles.insert(id, profile);
                self.paint_people();
            }
            ServerMsg::Moved => self.event(Event::Moved),
            ServerMsg::Open { open } => self.room.open = open,
            ServerMsg::Channels { channels, topics } => self.set_channels(&channels, &topics),
            ServerMsg::VoiceChannels { voice_channels } => self.room.voice_channels = voice_channels,
            ServerMsg::Chat {
                msg: ChatMessage::Stored(m),
                nonce,
                ..
            } => self.put(&m, nonce.as_deref()),
            ServerMsg::Update { msg } => match msg {
                ChatMessage::Stored(m) => self.put(&m, None),
                ChatMessage::Deleted(t) => {
                    if let Some(c) = self.chat.channels.iter_mut().find(|c| c.name == t.channel) {
                        c.messages.retain(|m| m.id.as_ref() != Some(&t.id));
                    }
                }
            },
            // shortcut: DMs, jams, calls, search and the rest are later issues' messages; dropped here
            _ => {}
        }
    }

    fn refused(&mut self, p: Problem) {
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
            // a new id (an older server, a secret the room forgot): nothing carries over
            let (key, lite) = (self.room.key.clone(), self.room.lite);
            self.raw.clear();
            self.mine.clear();
            self.pics.clear();
            self.profiles.clear();
            self.chat = ChatVm::default();
            self.people = PeopleVm::default();
            self.outgoing.clear();
            self.deadlines.clear();
            self.room = RoomVm {
                lite,
                key,
                ..RoomVm::default()
            };
            self.event(Event::SessionReset);
        }
        if same {
            self.ghosts.clone_from(&self.raw);
            self.ghost_timer = Some(Box::pin(self.clock.sleep(GHOST)));
        }
        self.reconnecting = 0;
        self.joined = true;
        self.room.phase = Phase::Joined;
        self.room.me = Some(id.clone());
        match w {
            Welcome::Lite(l) => {
                self.resume = None;
                self.room.lite = true;
                self.room.open = l.open == Some(true);
                self.room.voice_channels = l.voice_channels;
                self.take_key(l.key);
                self.mine.extend(l.mine);
                self.set_channels(&l.channels, &BTreeMap::new());
                self.history(l.history, false);
            }
            Welcome::Full(f) => self.full_welcome(*f, id),
        }
        // the room forgot (or never had) our voice, mute and status: say them again
        if back && !lite {
            self.send_voice();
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

    fn full_welcome(&mut self, f: FullWelcome, id: MemberId) {
        self.resume = f.resume.map(|secret| Resume { id, secret });
        self.room.lite = false;
        self.room.open = f.open == Some(true);
        self.room.voice_channels = f.voice_channels.unwrap_or_default();
        self.take_key(f.key);
        self.mine.extend(f.mine.unwrap_or_default());
        self.set_channels(&f.channels, &f.topics);
        self.history(f.history, true);
        // ids are the welcome's keys; one that isn't a number is no member of ours
        let by_id = |k: String| k.parse().ok().map(MemberId);
        self.pics
            .extend(f.pics.into_iter().filter_map(|(k, v)| Some((by_id(k)?, v))));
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
                    pic: o.pic,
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
                let messages = old
                    .iter_mut()
                    .find(|c| &c.name == n)
                    .map(|c| std::mem::take(&mut c.messages));
                ChannelVm {
                    name: n.clone(),
                    topic: topics.get(n).cloned().unwrap_or_default(),
                    messages: messages.unwrap_or_default(),
                }
            })
            .collect();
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
                self.put(m, None);
            }
            let mut taken = BTreeSet::new();
            for mut row in local {
                let hit = self.outgoing.get(&row.key).and_then(|o| {
                    stored.iter().position(|m| {
                        let ours = Some(&m.from) == self.room.me.as_ref() || self.mine.contains(&m.id);
                        !taken.contains(&m.id.0) && ours && m.text == o.text && m.ts.0 >= o.sent_ms
                    })
                });
                self.deadlines.retain(|(n, _)| *n != row.key);
                if let Some(i) = hit {
                    taken.insert(stored[i].id.0);
                    self.outgoing.remove(&row.key);
                    continue;
                }
                row.delivery = Delivery::Failed;
                if let Some(ch) = self.chat.channels.iter_mut().find(|c| c.name == name) {
                    ch.messages.push(row);
                }
            }
        }
    }

    /// Adds or replaces a stored message. `nonce`: our own pending copy, which the room's replaces (even after it
    /// failed), keeping its row key so the UI sees one row change, not a removal and an insert.
    fn put(&mut self, m: &StoredMessage, nonce: Option<&str>) {
        let mine = self.mine.contains(&m.id) || Some(&m.from) == self.room.me.as_ref();
        if mine {
            self.mine.insert(m.id.clone());
        }
        let mut vm = MessageVm {
            key: format!("m{}", m.id.0),
            id: Some(m.id.clone()),
            from: Some(m.from.clone()),
            name: m.name.clone(),
            text: m.text.clone(),
            ts: m.ts.clone(),
            mine,
            edited: m.edited == Some(true),
            delivery: Delivery::Sent,
        };
        if let Some(n) = nonce {
            self.outgoing.remove(n);
            self.deadlines.retain(|(d, _)| d != n);
        }
        let Some(ch) = self.chat.channels.iter_mut().find(|c| c.name == m.channel) else {
            return;
        };
        let slot = ch
            .messages
            .iter()
            .position(|x| x.id.as_ref() == Some(&m.id) || nonce.is_some_and(|n| x.id.is_none() && x.key == n));
        if let Some(i) = slot {
            vm.key.clone_from(&ch.messages[i].key);
            ch.messages[i] = vm;
        } else {
            let at = ch
                .messages
                .partition_point(|x| x.id.as_ref().is_some_and(|i| (x.ts.0, i.0) <= (vm.ts.0, m.id.0)));
            ch.messages.insert(at, vm);
        }
    }

    /// Marks our message `nonce` as `d`, if it is still waiting for its echo.
    fn mark(&mut self, nonce: &str, d: Delivery) {
        for ch in &mut self.chat.channels {
            for m in ch
                .messages
                .iter_mut()
                .filter(|m| m.id.is_none() && m.key == nonce && m.delivery == Delivery::Pending)
            {
                m.delivery = d;
            }
        }
    }

    fn members(&mut self, members: Vec<Member>, gone: Option<&MemberId>) {
        // ghosts: friends who dropped out with us stay as they were until they're back (in voice again, if they were),
        // gone for good (kicked, left voice: `gone`), or their name is back under another id (names are unique in a
        // room, and compared in lowercase)
        self.ghosts.retain(|g| {
            let name = g.name.to_lowercase();
            let back = members
                .iter()
                .find(|m| m.id == g.id)
                .is_some_and(|m| m.voice != Voice::Out || g.voice == Voice::Out);
            Some(&g.id) != gone && !back && !members.iter().any(|m| m.id != g.id && m.name.to_lowercase() == name)
        });
        if self.ghosts.is_empty() {
            self.ghost_timer = None;
        }
        // a rename sticks: the next join says the roster's name for us, not the one we started with
        if let (Some(me), Some(req)) = (&self.room.me, &mut self.req)
            && let Some(m) = members.iter().find(|m| &m.id == me)
        {
            req.name.clone_from(&m.name);
        }
        // here now: Online, and not Offline again unless the room says so
        for w in members.iter().filter_map(|m| m.who.as_ref()) {
            self.offline.remove(w);
        }
        self.raw = members;
        self.paint_people();
    }

    fn paint_people(&mut self) {
        let me = self.room.me.clone();
        let person = |m: &Member, ghost: bool, voice: Voice| PersonVm {
            id: m.id.clone(),
            name: m.name.clone(),
            is_me: Some(&m.id) == me.as_ref(),
            admin: m.admin,
            voice,
            muted: m.muted == Some(true),
            deafened: m.deafened == Some(true),
            status: m.status.clone(),
            emoji: m.emoji.clone(),
            presence: m.presence.clone(),
            activity: m.activity.clone(),
            ghost,
            pic: self.pics.get(&m.id).cloned(),
            profile: self.profiles.get(&m.id).cloned(),
            guest: self.accounts && !m.who.as_deref().is_some_and(|w| w.starts_with("a:")),
        };
        self.people.members = self
            .raw
            .iter()
            // back in the room but not yet in voice again: still shown in the call, as before the drop
            .map(|m| {
                let voice = self
                    .ghosts
                    .iter()
                    .find(|g| g.id == m.id)
                    .map_or_else(|| m.voice.clone(), |g| g.voice.clone());
                person(m, false, voice)
            })
            .chain(
                self.ghosts
                    .iter()
                    .filter(|g| !self.raw.iter().any(|m| m.id == g.id))
                    .map(|g| person(g, true, g.voice.clone())),
            )
            .collect();
        // a reconnecting friend still shown (a ghost) is never Offline too
        let here: BTreeSet<&String> = self
            .raw
            .iter()
            .chain(&self.ghosts)
            .filter_map(|m| m.who.as_ref())
            .collect();
        let mut offline: Vec<OfflineVm> = self
            .offline
            .values()
            .filter(|o| !here.contains(&o.who))
            .cloned()
            .collect();
        offline.sort_by_key(|o| std::cmp::Reverse(o.seen.0));
        offline.truncate(OFFLINE_MAX);
        self.people.offline = offline;
    }
}
