use std::collections::BTreeSet;
use std::time::Duration;

use pf_proto::{
    ChatMessage, ClientMsg, ErrorCode, FullWelcome, Join, Lite, Member, MemberId, Ms, MsgId, Resume, ServerMsg,
    StoredMessage, Welcome,
};
use tokio::sync::{mpsc, watch};

use crate::Error;
use crate::command::{Command, JoinRequest};
use crate::platform::{BoxFuture, Clock, Conn, MaybeSend, Socket};
use crate::vm::{
    ChannelVm, ChatVm, Delivery, Event, MessageVm, OfflineVm, PeopleVm, PersonVm, Phase, Problem, Revised, RoomVm,
};

/// How long a friend missing after our reconnect stays on the roster (as `GHOST_MS` today).
const GHOST: Duration = Duration::from_secs(20);
/// How long the UI may take to fetch a fresh identity for a private server (as today's `identityFor(.., 5000, true)`).
const IDENTITY_WAIT: Duration = Duration::from_secs(5);
/// A quiet connection isn't dropped as idle.
const PING: Duration = Duration::from_secs(30);

type Sleep = BoxFuture<()>;

/// The UI's end: send commands, read the latest view models, drain events (ADR-026).
pub struct Core {
    pub commands: mpsc::UnboundedSender<Command>,
    pub room: watch::Receiver<RoomVm>,
    pub chat: watch::Receiver<ChatVm>,
    pub people: watch::Receiver<PeopleVm>,
    pub events: mpsc::UnboundedReceiver<Event>,
}

/// Makes the `Store` and its handle. Spawn the returned future on the runtime (`tokio::spawn`, or the browser's).
/// It ends when `Core.commands` is dropped.
pub fn spawn<S: Socket, C: Clock>(socket: S, clock: C) -> (Core, impl Future<Output = ()> + MaybeSend) {
    let (commands, rx) = mpsc::unbounded_channel();
    let (room_tx, room) = watch::channel(RoomVm::default());
    let (chat_tx, chat) = watch::channel(ChatVm::default());
    let (people_tx, people) = watch::channel(PeopleVm::default());
    let (events_tx, events) = mpsc::unbounded_channel();
    let store = Store {
        socket,
        clock,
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
        req: None,
        resume: None,
        reconnecting: 0,
        private_retried: false,
        joined: false,
        raw: Vec::new(),
        ghosts: Vec::new(),
        mine: BTreeSet::new(),
        voice: None,
        mic: None,
        nonce: 0,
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
    Connecting(BoxFuture<Result<Conn, Error>>),
    Waiting(Sleep),
    Up {
        conn: Conn,
        ping: Sleep,
    },
    /// Refused by a private server, waiting for `Command::Identity` until `late`.
    Identity {
        refused: Problem,
        late: Sleep,
    },
}

enum LinkEv {
    Connected(Result<Conn, Error>),
    RetryDue,
    Frame(Option<String>),
    Ping,
    IdentityLate,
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
            Link::Identity { late, .. } => {
                late.await;
                LinkEv::IdentityLate
            }
        }
    }
}

/// The one owner of session state (ADR-025).
struct Store<S, C> {
    socket: S,
    clock: C,
    out: Out,
    room: RoomVm,
    chat: ChatVm,
    people: PeopleVm,
    link: Link,
    ghost_timer: Option<Sleep>,
    req: Option<JoinRequest>,
    /// Our id back for a seamless reconnect; a new secret comes with each welcome.
    resume: Option<Resume>,
    /// Failed reconnect attempts in a row; 0 when not reconnecting.
    reconnecting: u32,
    /// This join already asked for a fresh identity once.
    private_retried: bool,
    /// Welcomed at least once in this session.
    joined: bool,
    /// The roster as the server last sent it.
    raw: Vec<Member>,
    ghosts: Vec<Member>,
    /// Ids of our own messages, from any visit.
    mine: BTreeSet<MsgId>,
    voice: Option<String>,
    mic: Option<(bool, bool)>,
    nonce: u64,
}

impl<S: Socket, C: Clock> Store<S, C> {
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
            Command::Retry { channel, key } => {
                let failed = self.chat.channels.iter_mut().find(|c| c.name == channel).and_then(|c| {
                    let i = c
                        .messages
                        .iter()
                        .position(|m| m.key == key && m.delivery == Delivery::Failed)?;
                    Some(c.messages.remove(i))
                });
                if let Some(m) = failed {
                    self.send_chat(&channel, m.text, None);
                }
            }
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
                self.send(&ClientMsg::Status {
                    status,
                    emoji,
                    presence,
                    activity,
                });
            }
            Command::Rename(name) => self.send(&ClientMsg::Rename { name }),
            Command::Identity { url, identity } => {
                if self.req.as_ref().is_some_and(|r| r.url == url) {
                    self.identity(identity);
                }
            }
        }
    }

    fn send_voice(&mut self) {
        let msg = ClientMsg::Voice {
            joined: self.voice.is_some(),
            channel: self.voice.clone(),
            click: None,
        };
        self.send(&msg);
    }

    fn send_chat(&mut self, channel: &str, text: String, reply: Option<pf_proto::Reply>) {
        if text.trim().is_empty() || !matches!(self.room.phase, Phase::Joined) {
            if !text.trim().is_empty() {
                self.event(Event::Notice("Not connected to the room.".into()));
            }
            return;
        }
        self.nonce += 1;
        let nonce = format!("n{}", self.nonce);
        let ts = Ms(self.clock.now_ms());
        let name = self.my_name();
        let me = self.room.me.clone();
        if let Some(ch) = self.chat.channels.iter_mut().find(|c| c.name == channel) {
            ch.messages.push(MessageVm {
                key: nonce.clone(),
                id: None,
                from: me,
                name,
                text: text.clone(),
                ts,
                mine: true,
                edited: false,
                delivery: Delivery::Pending,
            });
        }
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
        self.connect(&req);
        self.req = Some(req);
    }

    /// Back to nothing: a leave, or a join to another room.
    fn reset(&mut self) {
        self.link = Link::Down;
        self.ghost_timer = None;
        self.req = None;
        self.resume = None;
        self.reconnecting = 0;
        self.private_retried = false;
        self.joined = false;
        self.raw.clear();
        self.ghosts.clear();
        self.mine.clear();
        self.voice = None;
        self.mic = None;
        self.room = RoomVm::default();
        self.chat = ChatVm::default();
        self.people = PeopleVm::default();
    }

    fn connect(&mut self, req: &JoinRequest) {
        let f = self.socket.connect(req.url.0.clone());
        self.link = Link::Connecting(Box::pin(f));
    }

    // ---- the socket ----

    fn send(&mut self, msg: &ClientMsg) {
        if let (Link::Up { conn, .. }, Ok(text)) = (&self.link, serde_json::to_string(msg)) {
            // a closed socket shows up as the receiver ending; the reconnect handles it
            let _ = conn.tx.send(text);
        }
    }

    fn link_event(&mut self, ev: LinkEv) {
        match ev {
            LinkEv::Connected(Ok(conn)) => {
                let ping = Box::pin(self.clock.sleep(PING));
                self.link = Link::Up { conn, ping };
                let join = self.join_msg();
                self.send(&join);
            }
            LinkEv::Connected(Err(_)) | LinkEv::Frame(None) => self.closed(),
            LinkEv::RetryDue => {
                if let Some(req) = self.req.take() {
                    self.connect(&req);
                    self.req = Some(req);
                }
            }
            LinkEv::Frame(Some(text)) => self.frame(&text),
            LinkEv::IdentityLate => self.identity(None),
            LinkEv::Ping => {
                if let Link::Up { conn, ping } = &mut self.link {
                    let _ = conn.tx.send("ping".into());
                    *ping = Box::pin(self.clock.sleep(PING));
                }
            }
        }
    }

    fn join_msg(&self) -> ClientMsg {
        let req = self.req.clone().unwrap_or_default();
        let lite = req.lite.map(|since| Lite {
            since: since.into_iter().map(|(k, v)| (k, Ms(v))).collect(),
        });
        ClientMsg::Join(Join {
            v: 2, // the protocol we speak (#544)
            name: Some(req.name),
            password: Some(req.password),
            key: self.room.key.clone().or(req.key),
            owner_key: req.owner_key,
            owner_keys_old: (!req.owner_keys_old.is_empty()).then_some(req.owner_keys_old),
            identity: req.identity,
            // a lite session never resumes (the server ignores one)
            resume: if lite.is_some() { None } else { self.resume.clone() },
            lite,
        })
    }

    /// The socket closed or never opened.
    fn closed(&mut self) {
        self.link = Link::Down;
        if self.req.is_none() {
            return;
        }
        if !self.joined {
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
                    self.mark(&n, Delivery::Failed);
                }
                self.event(Event::Notice(text));
            }
            ServerMsg::Key { key } => {
                self.room.key = Some(key.clone());
                self.event(Event::Key(key));
            }
            ServerMsg::Offline { who, name, seen, .. } => {
                self.people.offline.retain(|o| o.who != who);
                self.people.offline.push(OfflineVm { who, name, seen });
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
        // a private server: signed in, the identity may have been missing (the UI's wait ran out) or old, so once more
        // with a fresh one before failing (as today)
        if !self.joined
            && !self.private_retried
            && p.code == Some(ErrorCode::PrivateServer)
            && let Some(url) = self.req.as_ref().filter(|r| r.signed_in).map(|r| r.url.clone())
        {
            self.private_retried = true;
            self.link = Link::Identity {
                refused: p,
                late: Box::pin(self.clock.sleep(IDENTITY_WAIT)),
            };
            self.event(Event::IdentityNeeded(url));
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

    /// The answer to `Event::IdentityNeeded` (`None` too when it came late): join again with it, or fail as refused.
    fn identity(&mut self, identity: Option<String>) {
        let Link::Identity { refused, .. } = &self.link else {
            return; // not asked, or a Join or Leave since
        };
        let refused = refused.clone();
        match (identity, self.req.take()) {
            (Some(id), Some(mut req)) => {
                req.identity = Some(id);
                self.connect(&req);
                self.req = Some(req);
            }
            (_, req) => {
                self.req = req;
                self.refused(refused);
            }
        }
    }

    fn welcome(&mut self, w: Welcome) {
        let (id, resumed) = match &w {
            Welcome::Lite(l) => (l.id.clone(), false),
            Welcome::Full(f) => (f.id.clone(), f.resumed == Some(true)),
        };
        let back = self.reconnecting > 0;
        let same = resumed && self.room.me.as_ref() == Some(&id);
        if self.joined && !same {
            // a new id (an older server, a secret the room forgot): nothing carries over
            let (key, lite) = (self.room.key.clone(), self.room.lite);
            self.raw.clear();
            self.mine.clear();
            self.chat = ChatVm::default();
            self.people = PeopleVm::default();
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
                self.set_channels(&l.channels, &std::collections::BTreeMap::new());
                self.history(l.history);
            }
            Welcome::Full(f) => self.full_welcome(*f, id),
        }
        if same && back {
            // the room forgot our voice state: say it again (out of voice, so a Leave pressed while away lands)
            self.send_voice();
            if let (Some((muted, deafened)), true) = (self.mic, self.voice.is_some()) {
                self.send(&ClientMsg::Mic { muted, deafened });
            }
        }
    }

    fn full_welcome(&mut self, f: FullWelcome, id: MemberId) {
        self.resume = f.resume.map(|secret| Resume { id, secret });
        self.room.lite = false;
        self.room.open = f.open == Some(true);
        self.room.voice_channels = f.voice_channels.unwrap_or_default();
        self.take_key(f.key);
        self.mine.extend(f.mine.unwrap_or_default());
        self.set_channels(&f.channels, &f.topics);
        self.history(f.history);
        self.people.offline = f
            .offline
            .unwrap_or_default()
            .into_iter()
            .map(|o| OfflineVm {
                who: o.who,
                name: o.name,
                seen: o.seen,
            })
            .collect();
    }

    fn take_key(&mut self, key: Option<String>) {
        if let Some(k) = key {
            self.room.key = Some(k.clone());
            self.event(Event::Key(k));
        }
    }

    fn set_channels(&mut self, names: &[String], topics: &std::collections::BTreeMap<String, String>) {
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

    /// The welcome again after a reconnect is merged in (idempotent), not stacked.
    fn history(&mut self, history: std::collections::BTreeMap<String, Vec<ChatMessage>>) {
        for (_, msgs) in history {
            for m in msgs {
                if let ChatMessage::Stored(m) = m {
                    self.put(&m, None);
                }
            }
        }
    }

    /// Adds or replaces a stored message. `nonce`: our own pending copy, which the room's replaces (even after it
    /// failed).
    fn put(&mut self, m: &StoredMessage, nonce: Option<&str>) {
        let mine = self.mine.contains(&m.id) || Some(&m.from) == self.room.me.as_ref() && nonce.is_some();
        if mine {
            self.mine.insert(m.id.clone());
        }
        let vm = MessageVm {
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
        let Some(ch) = self.chat.channels.iter_mut().find(|c| c.name == m.channel) else {
            return;
        };
        let slot = ch
            .messages
            .iter()
            .position(|x| x.id.as_ref() == Some(&m.id) || nonce.is_some_and(|n| x.id.is_none() && x.key == n));
        if let Some(i) = slot {
            ch.messages[i] = vm;
        } else {
            let at = ch
                .messages
                .partition_point(|x| x.id.as_ref().is_some_and(|i| (x.ts.0, i.0) <= (vm.ts.0, m.id.0)));
            ch.messages.insert(at, vm);
        }
    }

    fn mark(&mut self, nonce: &str, d: Delivery) {
        for ch in &mut self.chat.channels {
            for m in ch.messages.iter_mut().filter(|m| m.id.is_none() && m.key == nonce) {
                m.delivery = d;
            }
        }
    }

    fn members(&mut self, members: Vec<Member>, gone: Option<&MemberId>) {
        // ghosts: friends who dropped out with us stay until back, gone for good (kicked, left voice: `gone`), or
        // their name is back under another id (names are unique in a room)
        self.ghosts
            .retain(|g| Some(&g.id) != gone && !members.iter().any(|m| m.id == g.id || m.name == g.name));
        if self.ghosts.is_empty() {
            self.ghost_timer = None;
        }
        self.raw = members;
        self.paint_people();
    }

    fn paint_people(&mut self) {
        let me = self.room.me.clone();
        let person = |m: &Member, ghost: bool| PersonVm {
            id: m.id.clone(),
            name: m.name.clone(),
            is_me: Some(&m.id) == me.as_ref(),
            admin: m.admin,
            voice: m.voice.clone(),
            muted: m.muted == Some(true),
            deafened: m.deafened == Some(true),
            status: m.status.clone(),
            emoji: m.emoji.clone(),
            presence: m.presence.clone(),
            activity: m.activity.clone(),
            ghost,
        };
        self.people.members = self
            .raw
            .iter()
            .map(|m| person(m, false))
            .chain(
                self.ghosts
                    .iter()
                    .filter(|g| !self.raw.iter().any(|m| m.id == g.id))
                    .map(|g| person(g, true)),
            )
            .collect();
    }
}
