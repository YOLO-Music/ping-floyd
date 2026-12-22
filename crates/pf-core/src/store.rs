use std::collections::{BTreeMap, BTreeSet};
use std::task::Poll;
use std::time::Duration;

use pf_proto::{
    Chat, ChatMessage, ClientMsg, DirectMessage, Dm, DriveReq, ErrorCode, FileRef, FullWelcome, IceServer, Join, Lite,
    Member, MemberId, Ms, MsgId, PollSpec, Profile, Reply, Resume, Search, ServerMsg, Signal, Src, StoredMessage,
    Voice, Welcome,
};
use tokio::sync::{mpsc, watch};

use crate::Error;
use crate::alerts::mentions;
use crate::call::{CallEvent, Ears, Gains};
use crate::chat::files::FileEvent;
use crate::command::{Command, JoinRequest, RoomUrl};
use crate::jam::state::{Effects, JamState};
use crate::jam::vm::JamVm;
use crate::platform::{BoxFuture, Clock, Conn, Identity, MaybeSend, NoIdentity, NoReads, ReadStore, Socket};
mod rename;

use crate::vm::{
    ChannelVm, ChatVm, Delivery, DmVm, DriveVm, Event, FileVm, GifsVm, ImageVm, MessageVm, OfflineVm, PeopleVm,
    PersonVm, Phase, PollOptionVm, PollVm, PreviewVm, Problem, ReactionVm, Revised, RiffVm, RoomVm, SearchVm, SoundsVm,
};

/// How long a friend missing after our reconnect stays on the roster (as `GHOST_MS` today).
const GHOST: Duration = Duration::from_secs(20);

/// How long a room may take to show us in a jam voice we joined (today's 5 s).
const JAM_VOICE: Duration = Duration::from_secs(5);
/// A quiet connection isn't dropped as idle.
const PING: Duration = Duration::from_secs(30);
/// Where a chat file ask's `req` counts from: far above the jam room's, which counts the same socket's `jamTicket`s.
const FILE_REQ: u32 = 1_000_000_000;
/// A sent message the room hasn't echoed by now is "Not sent" (as `sendChat` today).
const SEND_DEADLINE: Duration = Duration::from_secs(10);
/// A connect that hasn't opened by now is a failed one (a half-open network can hang forever).
const CONNECT: Duration = Duration::from_secs(15);
/// Someone's "is typing" shows this long after their last note (as `gotTyping` today).
const TYPING: Duration = Duration::from_secs(5);
/// A picture's preview is a small data URL (shared/rules.ts `PIC_MAX`); the room drops anything else.
const PIC_MAX: usize = 100_000;
/// Read times go to the room at most this often (the room spends a write on each; `saveSeen` today).
const READ_GAP: Duration = Duration::from_secs(30);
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
    /// What the platform's calls should do (desktop: pf-rtc and the engine; nothing reads it on the web yet).
    pub calls: mpsc::UnboundedReceiver<CallEvent>,
    /// What the platform's file transfers need: the room's ICE servers and friends' file signals (in voice or not).
    pub files: mpsc::UnboundedReceiver<FileEvent>,
    pub jam: watch::Receiver<JamVm>,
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
    spawn_with_reads(socket, clock, identity, NoReads)
}

/// As [`spawn_with`], keeping per-device read times in `store` (a guest's, and a signed-in one's until the room's
/// arrive), so a launch or a new session doesn't show everything unread.
pub fn spawn_with_reads<S: Socket, C: Clock, I: Identity, R: ReadStore>(
    socket: S,
    clock: C,
    identity: I,
    store: R,
) -> (Core, impl Future<Output = ()> + MaybeSend) {
    let (commands, rx) = mpsc::unbounded_channel();
    let (room_tx, room) = watch::channel(RoomVm::default());
    let (chat_tx, chat) = watch::channel(ChatVm::default());
    let (people_tx, people) = watch::channel(PeopleVm::default());
    let (events_tx, events) = mpsc::unbounded_channel();
    let (calls_tx, calls) = mpsc::unbounded_channel();
    let (files_tx, files) = mpsc::unbounded_channel();
    let (jam_tx, jam) = watch::channel(JamVm::default());
    let store = Store {
        socket,
        clock,
        identity,
        saved_reads: store,
        out: Out {
            room: room_tx,
            chat: chat_tx,
            people: people_tx,
            events: events_tx,
            calls: calls_tx,
            files: files_tx,
            jam: jam_tx,
        },
        room: RoomVm::default(),
        chat: ChatVm::default(),
        people: PeopleVm::default(),
        link: Link::Down,
        ghost_timer: None,
        voice_back: None,
        jam_voice_timer: None,
        deadlines: Vec::new(),
        typing: Vec::new(),
        read_out: BTreeMap::new(),
        read_timer: None,
        guessed: BTreeSet::new(),
        poll_timer: None,
        poll_floor: 0,
        outgoing: BTreeMap::new(),
        dm_outgoing: BTreeMap::new(),
        dm_seq: 0,
        reads: BTreeMap::new(),
        pins_known: BTreeSet::new(),
        signed_in: false,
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
        rec_mute: (None, false),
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
        ears: BTreeMap::new(),
        ice_servers: Vec::new(),
        told: Told::default(),
        jam: JamState::default(),
        jam_timer: None,
        schedule: crate::schedule::Schedule::default(),
        schedule_timer: None,
        jam_watch: crate::jam::alerts::JamWatch::default(),
        file_asks: Vec::new(),
        file_req: FILE_REQ,
        ee: Vec::new(),
    };
    (
        Core {
            commands,
            room,
            chat,
            people,
            events,
            calls,
            files,
            jam,
        },
        store.run(rx),
    )
}

struct Out {
    room: watch::Sender<RoomVm>,
    chat: watch::Sender<ChatVm>,
    people: watch::Sender<PeopleVm>,
    events: mpsc::UnboundedSender<Event>,
    calls: mpsc::UnboundedSender<CallEvent>,
    files: mpsc::UnboundedSender<FileEvent>,
    jam: watch::Sender<JamVm>,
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
    chat: Chat,
    sent_ms: u64,
}

/// The one owner of session state (ADR-025).
struct Store<S, C, I, R> {
    socket: S,
    clock: C,
    identity: I,
    saved_reads: R,
    out: Out,
    room: RoomVm,
    chat: ChatVm,
    people: PeopleVm,
    link: Link,
    ghost_timer: Option<Sleep>,
    /// The voice channel we were in before a song's jam voice.
    voice_back: Option<String>,
    /// When a jam voice we joined must show us in the roster.
    jam_voice_timer: Option<Sleep>,
    /// One per message awaiting its echo, by nonce.
    deadlines: Vec<(String, Sleep)>,
    /// Messages shown as pending or not sent, by nonce.
    outgoing: BTreeMap<String, Outgoing>,
    /// The same for direct messages, by nonce.
    dm_outgoing: BTreeMap<String, (String, Dm)>,
    /// Gives each direct-message row a key of its own (the room gives them no ids).
    dm_seq: u64,
    /// Who is typing where, each until its sleep ends.
    typing: Vec<((MemberId, String), Sleep)>,
    /// What we know each channel was read up to (ours and our other devices'), whether or not its row exists yet.
    reads: BTreeMap<String, Ms>,
    /// Channels whose pins we asked for, so a pin or unpin there updates the list.
    pins_known: BTreeSet<String>,
    /// Read times waiting to go to the room, and the timer that ends the throttle (running: one just went).
    read_out: BTreeMap<String, Ms>,
    read_timer: Option<Sleep>,
    /// Channels whose read time is our guess (all of its history, on a device that has none), which the room's own
    /// replaces even if older.
    guessed: BTreeSet<String>,
    /// When the next open poll closes, and its sleep; `poll_floor` is the latest close we have slept to.
    poll_timer: Option<(u64, Sleep)>,
    poll_floor: u64,
    /// The last connect carried a signed identity: only then does the room keep our read times.
    signed_in: bool,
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
    /// A take of ours under way: its song, and whether it muted us (today's `jam.muteFor`, `jam.recMuted`).
    rec_mute: (Option<String>, bool),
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
    /// Our own mix of each friend, by lowercase name (names are unique in a room); the user's, so kept across joins.
    // shortcut: kept for this run only; save it with pf-core's settings (SQLite).
    ears: BTreeMap<String, Ears>,
    /// The room's TURN/STUN servers, from the last full welcome.
    ice_servers: Vec<IceServer>,
    /// What the calls were last told, so they're told only changes.
    told: Told,
    /// The jam room (jam-next.md): one field of the one Store, and when it wants a tick.
    jam: JamState,
    jam_timer: Option<(u64, Sleep)>,
    /// Scheduled jams, and when the next reminder is due.
    schedule: crate::schedule::Schedule,
    schedule_timer: Option<(u64, Sleep)>,
    /// What the jam room did that is worth an alert.
    jam_watch: crate::jam::alerts::JamWatch,
    /// The room's own phrases for the room effects (`ee`, from the welcome and admins' `/ee`).
    ee: Vec<String>,
    /// Chat files asked to be stored: the `req` of each ask and its upload's id, and the next `req` (far above the jam
    /// room's own counter, which shares the socket's `jamTicket`s).
    file_asks: Vec<(u32, String)>,
    file_req: u32,
}

const NO_PROFILE: &str = "{}";

fn profile_json(p: Option<&Profile>) -> String {
    p.and_then(|p| serde_json::to_string(p).ok())
        .unwrap_or_else(|| NO_PROFILE.into())
}

fn blank_channel(name: &str) -> ChannelVm {
    ChannelVm {
        was: None,
        name: name.to_owned(),
        topic: String::new(),
        messages: Vec::new(),
        read: Ms(0),
        unread: 0,
        mentions: 0,
        typing: Vec::new(),
        pins: Vec::new(),
    }
}

/// A picture the room would keep: a small JPEG or GIF data URL.
fn pic_ok(s: &str) -> bool {
    s.len() <= PIC_MAX && (s.starts_with("data:image/jpeg;base64,") || s.starts_with("data:image/gif;base64,"))
}

/// A row with nothing but its text: the caller sets what else it has.
fn blank(key: String, from: Option<MemberId>, name: String, text: String, ts: u64) -> MessageVm {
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

/// What the calls were last told (`sync_calls`).
#[derive(Default)]
struct Told {
    peers: Option<(MemberId, Vec<MemberId>)>,
    gains: BTreeMap<MemberId, Gains>,
    muted: bool,
}

/// Completes with the key of the first sleep to end; pends forever with none.
async fn next_deadline<K: Clone>(deadlines: &mut [(K, Sleep)]) -> K {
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

impl<S: Socket, C: Clock, I: Identity, R: ReadStore> Store<S, C, I, R> {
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
                    self.paint_dms();
                }
                () = async { match &mut self.jam_voice_timer { Some(t) => t.await, None => std::future::pending().await } } => {
                    self.jam_voice_timer = None;
                    self.jam_voice_due();
                }
                () = async { match &mut self.read_timer { Some(t) => t.await, None => std::future::pending().await } } => {
                    // the throttle is over: send what waited, and wait again only if something did
                    self.read_timer = None;
                    if !self.read_out.is_empty() {
                        self.send_reads();
                        self.read_timer = Some(Box::pin(self.clock.sleep(READ_GAP)));
                    }
                }
                () = async { match &mut self.poll_timer { Some((_, t)) => t.await, None => std::future::pending().await } } => {
                    if let Some((at, _)) = self.poll_timer.take() {
                        self.poll_floor = self.poll_floor.max(at);
                    }
                    self.paint_polls();
                }
                key = next_deadline(&mut self.typing) => {
                    self.typing.retain(|(k, _)| *k != key);
                    self.paint_typing();
                }
                () = async { match &mut self.profile_timer { Some(t) => t.await, None => std::future::pending().await } } => {
                    self.profile_due();
                }
                () = async { match &mut self.jam_timer { Some((_, t)) => t.await, None => std::future::pending().await } } => {
                    self.jam_timer = None;
                    let fx = self.jam.tick(self.clock.now_ms());
                    self.jam_effects(fx);
                }
                () = async { match &mut self.schedule_timer { Some((_, t)) => t.await, None => std::future::pending().await } } => {
                    self.schedule_timer = None;
                    self.paint_schedule();
                }
                nonce = next_deadline(&mut self.deadlines) => {
                    self.deadlines.retain(|(n, _)| *n != nonce);
                    self.mark(&nonce, Delivery::Failed);
                }
            }
            self.rec_mute();
            self.sync_calls();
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
        put(&self.out.jam, self.jam.vm());
    }

    /// Sends the jam room's frames, hands its events to the app, and wakes it when it asked.
    fn jam_effects(&mut self, fx: Effects) {
        for f in &fx.send {
            if let (Link::Up { conn, .. }, Ok(text)) = (&self.link, serde_json::to_string(f)) {
                let _ = conn.tx.send(text);
            }
        }
        for e in fx.events {
            self.event(Event::Jam(e));
        }
        let at = self.jam.wake_at();
        if at != self.jam_timer.as_ref().map(|(t, _)| *t) {
            let wait = at.map(|t| Duration::from_millis(t.saturating_sub(self.clock.now_ms())));
            self.jam_timer = at.zip(wait).map(|(t, w)| (t, Box::pin(self.clock.sleep(w)) as Sleep));
        }
    }

    /// Sends a chat file's or a riff's ask with its own `req`; with no connection it's refused at once (a file then
    /// goes peer to peer rather than waiting for an answer that can't come).
    fn ask_ticket(&mut self, id: String, mut ask: serde_json::Value) {
        self.file_req += 1;
        if let Some(o) = ask.as_object_mut() {
            o.insert("req".into(), self.file_req.into());
        }
        if let Link::Up { conn, .. } = &self.link {
            self.file_asks.push((self.file_req, id));
            let _ = conn.tx.send(ask.to_string());
        } else {
            self.event(Event::FileRefused {
                id,
                text: "You're not connected to the room.".into(),
            });
        }
    }

    /// The room's answer to a chat file's ask (`jamTicket` with our `req`): true when it was one.
    fn file_ticket(&mut self, text: &str) -> bool {
        if self.file_asks.is_empty() || !text.contains("jamTicket") {
            return false;
        }
        let Ok(v) = serde_json::from_str::<serde_json::Value>(text) else {
            return false;
        };
        let req = v.get("req").and_then(serde_json::Value::as_u64);
        let Some(i) = self.file_asks.iter().position(|(r, _)| Some(u64::from(*r)) == req) else {
            return false;
        };
        let (_, id) = self.file_asks.remove(i);
        if let Some(t) = v.get("ticket").and_then(serde_json::Value::as_str) {
            let url = self.jam.ticket_url(t);
            self.event(Event::FileTicket { id, url });
        } else {
            let text = v
                .get("error")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("The room didn't take it.")
                .to_owned();
            self.event(Event::FileRefused { id, text });
        }
        true
    }

    fn event(&self, e: Event) {
        // the UI may have dropped its end; nothing to tell then
        let _ = self.out.events.send(e);
    }

    fn call_command(&mut self, c: Command) {
        match c {
            Command::Signal { to, data } => self.send(&ClientMsg::Signal { to, data }),
            Command::Ring { to } => self.send(&ClientMsg::Ring { to }),
            Command::SetEars { name, ears } => {
                self.ears.insert(name.to_lowercase(), ears);
                self.paint_people();
            }
            Command::SetInstrumentsOff(off) => self.room.call.instruments_off = off,
            Command::CallState {
                up,
                speaking,
                cameras,
                instruments,
                shares,
            } => {
                let c = &mut self.room.call;
                (c.up, c.speaking, c.cameras, c.instruments, c.shares) = (up, speaking, cameras, instruments, shares);
            }
            Command::SetAudioQuality(q) if q != self.room.call.quality => {
                self.room.call.quality = q;
                self.call(CallEvent::Quality(q));
            }
            Command::SetMaxEverything(on) if on != self.room.call.max_all => {
                self.room.call.max_all = on;
                self.call(CallEvent::MaxAll(on));
            }
            Command::SetVoiceBuffer(b) if b != self.room.call.buffer => {
                self.room.call.buffer = b;
                self.call(CallEvent::Buffer(b));
            }
            _ => {}
        }
    }

    fn call(&self, e: CallEvent) {
        let _ = self.out.calls.send(e);
    }

    /// A take mutes you in voice (today's `recMute`): friends shouldn't hear it, but a song's jam voice hears it live.
    /// The end unmutes only if the take muted you; already muted stays muted.
    fn rec_mute(&mut self) {
        let take = self.jam.my_take();
        if take == self.rec_mute.0 {
            return;
        }
        let (muted, deafened) = self.mic.unwrap_or_default();
        let jam_voice = (take.as_ref()).is_some_and(|song| self.voice.as_deref() == Some(&format!("jam:{song}")));
        match &take {
            Some(_) if !muted && !jam_voice => {
                self.mic = Some((true, deafened));
                self.send(&ClientMsg::Mic { muted: true, deafened });
                self.rec_mute.1 = true;
            }
            None if std::mem::take(&mut self.rec_mute.1) => {
                self.mic = Some((false, deafened));
                self.send(&ClientMsg::Mic { muted: false, deafened });
            }
            _ => {}
        }
        // heard live in its song's jam voice: not handled, so moving to another channel mid-take still mutes
        self.rec_mute.0 = take.filter(|_| !jam_voice);
        self.jam.set_rec_muted(self.rec_mute.1);
    }

    /// Tells the calls what changed: who to call (our voice channel, as the roster has it; ghosts stay until they're
    /// back or gone), Mute and Deafen, and each friend's gains.
    fn sync_calls(&mut self) {
        let (muted, deafened) = self.mic.unwrap_or_default();
        self.room.call.voice.clone_from(&self.voice);
        (self.room.call.muted, self.room.call.deafened) = (muted, deafened);
        let mine = self.people.members.iter().find(|p| p.is_me).map(|p| &p.voice);
        let members: Vec<MemberId> = match (mine, &self.voice) {
            (Some(v @ Voice::In(_)), Some(_)) => {
                let mut ids: Vec<MemberId> = (self.people.members.iter())
                    .filter(|p| !p.is_me && p.voice == *v)
                    .map(|p| p.id.clone())
                    .collect();
                ids.sort();
                ids.dedup();
                ids
            }
            _ => Vec::new(),
        };
        let me = self
            .room
            .me
            .clone()
            .or_else(|| self.told.peers.as_ref().map(|(me, _)| me.clone()));
        if let Some(me) = me {
            let now = Some((me.clone(), members.clone()));
            // nothing to say to calls that never started
            if now != self.told.peers && (self.told.peers.is_some() || !members.is_empty()) {
                self.told.peers = now;
                self.call(CallEvent::Peers {
                    me,
                    members,
                    ice_servers: self.ice_servers.clone(),
                });
            }
        }
        let silent = muted || deafened;
        if silent != self.told.muted {
            self.told.muted = silent;
            self.call(CallEvent::Muted(silent));
        }
        let gains: BTreeMap<MemberId, Gains> = (self.people.members.iter())
            .filter(|p| !p.is_me)
            .map(|p| (p.id.clone(), p.ears.gains(deafened, self.room.call.instruments_off)))
            .collect();
        if gains != self.told.gains {
            self.told.gains.clone_from(&gains);
            self.call(CallEvent::Gains(gains));
        }
    }

    // ---- commands ----

    #[allow(clippy::too_many_lines)] // one arm per command
    fn command(&mut self, c: Command) {
        match c {
            Command::Join(req) => self.join(*req),
            Command::Leave => {
                self.hang_up();
                self.send(&ClientMsg::Leave); // the room forgets our account (#610)
                self.reset();
            }
            Command::SendChat { channel, text, reply } => self.send_chat(&channel, text, reply),
            Command::SendImage {
                channel,
                text,
                image,
                w,
                h,
            } => self.send_image(&channel, text, image, w, h),
            Command::SendPoll {
                channel,
                question,
                options,
                hours,
            } => self.send_poll(&channel, &question, options, hours),
            Command::Retry { channel, key } => self.retry(&channel, &key),
            Command::SendDm { to, text, image, w, h } => self.send_dm(to, text, image, w, h),
            Command::RetryDm { to, key } => self.retry_dm(&to, &key),
            Command::ReadDm { with } => {
                let i = self.dm_at(&with);
                self.chat.dms[i].unread = 0;
            }
            Command::Edit { channel, id, text } => {
                if !text.trim().is_empty() {
                    self.change(&ClientMsg::Edit { channel, id, text });
                }
            }
            Command::Delete { channel, id } => self.change(&ClientMsg::Delete { channel, id }),
            Command::React { channel, id, emoji } => self.change(&ClientMsg::React { channel, id, emoji }),
            Command::Pin { channel, id, pinned } => self.change(&ClientMsg::Pin { channel, id, pinned }),
            Command::Pins { channel } => self.change(&ClientMsg::Pins { channel }),
            Command::Vote { channel, id, option } => self.change(&ClientMsg::Vote { channel, id, option }),
            Command::MarkRead { channel } => self.mark_read(&channel),
            Command::CloseDm { with } => self.close_dm(&with),
            Command::Drive(req) => {
                self.room.drive.linking = req == DriveReq::Link;
                self.send(&ClientMsg::Drive(req));
            }
            Command::MarkUnread { channel, id } => self.mark_unread(&channel, &id),
            Command::FlushReads => self.send_reads(),
            Command::Forward { channel, src } => self.change(&ClientMsg::Forward { channel, src }),
            Command::ForwardDm { to, src } => self.forward_dm(to, src),
            Command::Search(q) => self.search(q),
            Command::Gifs { q, pos } => self.gifs(q, pos),
            Command::Preview { url } => self.preview(&url),
            Command::Typing { channel } => self.send(&ClientMsg::Typing { channel }),
            Command::SetVoice(channel) => self.set_voice(channel),
            Command::LeaveJamVoice => self.leave_jam_voice(),
            Command::SetMic { muted, deafened } => {
                let (was_muted, was_deafened) = self.mic.replace((muted, deafened)).unwrap_or_default();
                // your own Mute or Unmute now: a take's end doesn't undo it. Deafen alone leaves the take's mute to
                // end with the take; the mixer's carried Mute changes neither, and counts.
                if muted != was_muted || deafened == was_deafened {
                    self.rec_mute.1 = false;
                    self.jam.set_rec_muted(false);
                }
                self.send(&ClientMsg::Mic { muted, deafened });
                // the click for everyone is silent while deafened
                let fx = self
                    .jam
                    .command(crate::jam::state::JamCmd::Deafened(deafened), self.clock.now_ms());
                self.jam_effects(fx);
            }
            c @ (Command::Signal { .. }
            | Command::Ring { .. }
            | Command::SetEars { .. }
            | Command::SetInstrumentsOff(_)
            | Command::SetAudioQuality(_)
            | Command::SetMaxEverything(_)
            | Command::SetVoiceBuffer(_)
            | Command::CallState { .. }) => self.call_command(c),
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
            Command::Admin(req) => self.change(&ClientMsg::Admin(req)),
            Command::Emoji(e) => self.change(&ClientMsg::Emoji(e)), // admins only: the room says so
            Command::SetAvatar(pic) => {
                self.my_pic.clone_from(&pic);
                if self.is_joined() {
                    self.send(&ClientMsg::Avatar { pic });
                }
            }
            Command::StoreFile {
                id,
                channel,
                size,
                text,
                image,
                w,
                h,
            } => {
                let mut f =
                    serde_json::json!({"t": "jam", "do": "file", "channel": channel, "size": size, "text": text});
                if let (Some(image), Some(o)) = (image, f.as_object_mut()) {
                    o.insert("image".into(), image.into());
                    o.insert("w".into(), w.into());
                    o.insert("h".into(), h.into());
                }
                self.ask_ticket(id, f);
            }
            Command::StoreRiff {
                id,
                channel,
                size,
                length,
                peaks,
            } => {
                let f = serde_json::json!({
                    "t": "jam", "do": "riff", "channel": channel, "size": size, "length": length, "peaks": peaks,
                });
                self.ask_ticket(id, f);
            }
            Command::StoreTake { id, mut take } => {
                if let Some(o) = take.as_object_mut() {
                    o.insert("t".into(), "jam".into());
                    o.insert("do".into(), "upload".into());
                    self.ask_ticket(id, take);
                }
            }
            Command::Schedule(c) => self.schedule_command(c),
            Command::Jam(c) => {
                let fx = self.jam.command(c, self.clock.now_ms());
                self.jam_effects(fx);
            }
            c @ (Command::PlaySound { .. } | Command::Sounds { .. } | Command::Board(_)) => self.soundboard(c),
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

    /// Into a voice channel, or out of voice.
    fn set_voice(&mut self, channel: Option<String>) {
        let jam = |v: &Option<String>| v.as_deref().is_some_and(|v| v.starts_with("jam:"));
        // asked twice (a double click): the wait for the room's answer goes on
        if self.voice == channel {
            return;
        }
        self.jam_voice_timer = None;
        if jam(&channel) {
            if !jam(&self.voice) {
                self.voice_back.clone_from(&self.voice);
            }
            // an older room server ignores a jam voice: its roster never has us there
            self.jam_voice_timer = Some(Box::pin(self.clock.sleep(JAM_VOICE)));
        } else {
            self.voice_back = None;
        }
        self.voice.clone_from(&channel);
        self.send_voice(None);
        let fx = self.jam.voice_asked(channel, self.clock.now_ms());
        self.jam_effects(fx);
    }

    fn leave_jam_voice(&mut self) {
        // a second Leave would drop you out of the channel you went back to
        if !self.voice.as_deref().is_some_and(|v| v.starts_with("jam:")) {
            return;
        }
        let back = self.voice_back.take();
        self.set_voice(back.filter(|b| self.room.voice_channels.contains(b)));
    }

    /// `JAM_VOICE` after joining a song's jam voice: a room that hasn't put us there never will.
    fn jam_voice_due(&mut self) {
        let there = (self.raw.iter())
            .find(|m| Some(&m.id) == self.room.me.as_ref())
            .is_some_and(|m| matches!(&m.voice, Voice::In(c) if Some(c) == self.voice.as_ref()));
        if !there && self.is_joined() {
            self.leave_jam_voice();
            self.event(Event::Notice("This room's server doesn't have jam voice yet.".into()));
        }
    }

    /// The room's songs: ours deleted while we're in its jam voice puts us out of voice (the room has us out too, #1194).
    fn jam_voice_kept(&mut self, jams: &[pf_proto::JamListItem]) {
        let song = self.voice.as_deref().and_then(|v| v.strip_prefix("jam:"));
        if song.is_some_and(|s| !jams.iter().any(|j| j.id.0 == s)) {
            self.set_voice(None);
            self.event(Event::Notice("The song was deleted, so you left its jam voice.".into()));
        }
    }

    fn send_voice(&mut self, click: Option<pf_proto::ClickState>) {
        let msg = ClientMsg::Voice {
            joined: self.voice.is_some(),
            channel: self.voice.clone(),
            click,
        };
        self.send(&msg);
    }

    fn is_joined(&self) -> bool {
        matches!(self.room.phase, Phase::Joined)
    }

    /// Sends a message, shown at once as pending. Not connected (a reconnect, say): it is kept as "Not sent" with
    /// Retry, never dropped, because the UI has already cleared its box.
    fn send_chat(&mut self, channel: &str, text: String, reply: Option<Reply>) {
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

    fn send_image(&mut self, channel: &str, text: String, image: String, w: Option<u32>, h: Option<u32>) {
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
    fn send_poll(&mut self, channel: &str, question: &str, options: Vec<String>, hours: Option<f64>) {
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
                src: src.clone(),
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

    /// A change to a message, a pin list or a vote: refused with a notice while we aren't in the room.
    fn change(&mut self, msg: &ClientMsg) {
        if self.is_joined() {
            self.send(msg);
        } else {
            self.event(Event::Notice("Not connected to the room.".into()));
        }
    }

    /// Hands the read times to the platform's storage (a guest's, and a signed-in device's until the room's arrive).
    fn save_reads(&self) {
        if let Some(r) = &self.req {
            self.saved_reads.save(&r.url, &self.reads);
        }
    }

    /// A text channel, or a song's chat (`jam:<id>`, kept apart so the room's lists never show it).
    fn chan(&self, name: &str) -> Option<&ChannelVm> {
        (self.chat.channels.iter().chain(&self.chat.songs)).find(|c| c.name == name)
    }

    fn chan_mut(&mut self, name: &str) -> Option<&mut ChannelVm> {
        (self.chat.channels.iter_mut().chain(&mut self.chat.songs)).find(|c| c.name == name)
    }

    /// A song's chat when it is opened: its history (`msgs`), or `rationed` (the room kept it back: keep what we have).
    fn song_chat(&mut self, c: &pf_proto::JamChat) {
        if !self.chat.songs.iter().any(|s| s.name == c.channel) {
            self.chat.songs.push(blank_channel(&c.channel));
        }
        if c.rationed == Some(true) {
            return;
        }
        if let Some(s) = self.chat.songs.iter_mut().find(|s| s.name == c.channel) {
            s.messages.retain(|m| m.id.is_none());
        }
        for m in c.msgs.iter().chain(&c.system).flatten() {
            if let ChatMessage::Stored(m) = m {
                self.put(m, None, false);
            }
        }
        self.recount(&c.channel);
    }

    fn mark_read(&mut self, channel: &str) {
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
    fn send_reads(&mut self) {
        if self.is_joined() && !self.read_out.is_empty() {
            let reads = std::mem::take(&mut self.read_out);
            self.send(&ClientMsg::Read { reads });
        }
    }

    /// Mark unread from message `id` on: this device only (the room keeps only newer read times), like Discord.
    fn mark_unread(&mut self, channel: &str, id: &MsgId) {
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
    fn guess_reads(&mut self) {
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

    /// The conversation's ×: it and what it was still waiting to resend are gone.
    fn close_dm(&mut self, with: &MemberId) {
        let Some(i) = self.chat.dms.iter().position(|d| &d.with == with) else {
            return;
        };
        let d = self.chat.dms.remove(i);
        let gone: Vec<String> = self
            .dm_outgoing
            .iter()
            .filter(|(_, (k, _))| d.messages.iter().any(|m| m.key == *k))
            .map(|(n, _)| n.clone())
            .collect();
        for n in gone {
            self.dm_outgoing.remove(&n);
            self.deadlines.retain(|(d, _)| *d != n);
        }
    }

    fn forward_dm(&mut self, to: MemberId, src: Src) {
        let dm = Dm {
            to,
            text: None,
            image: None,
            w: None,
            h: None,
            src: Some(src),
            nonce: None,
        };
        self.change(&ClientMsg::Dm(dm));
    }

    fn search(&mut self, q: Search) {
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

    fn gifs(&mut self, q: String, pos: Option<String>) {
        if !self.is_joined() {
            self.event(Event::Notice("Not connected to the room.".into()));
            return;
        }
        // the room answers with the query as it reads it (rules.ts plain, 50, lowercased): the answer must match ours
        let q = crate::jam::js::plain(Some(&serde_json::Value::String(q)), 50).to_lowercase();
        // More GIFs keeps what is shown
        let results = match (&pos, self.chat.gifs.take()) {
            (Some(_), Some(g)) if g.q == q => g.results,
            _ => Vec::new(),
        };
        self.chat.gifs = Some(GifsVm {
            q: q.clone(),
            loading: true,
            results,
            next: None,
            error: None,
        });
        self.send(&ClientMsg::Gifs { q, pos });
    }

    /// Asks once per link per session; a link the room has no card for stays a plain link.
    fn preview(&mut self, url: &str) {
        if !self.is_joined() || self.chat.previews.contains_key(url) {
            return;
        }
        self.chat.previews.insert(url.to_owned(), PreviewVm::Loading);
        self.send(&ClientMsg::Preview { url: url.to_owned() });
    }

    /// Messages from others newer than the channel's read time; also its `read`.
    fn recount(&mut self, channel: &str) {
        let read = self.reads.get(channel).map_or(0, |r| r.0);
        if let Some(ch) = self.chan_mut(channel) {
            ch.read = Ms(read);
            let new = || ch.messages.iter().filter(|m| !m.mine && !m.system && m.ts.0 > read);
            ch.unread = u32::try_from(new().count()).unwrap_or(u32::MAX);
            ch.mentions = u32::try_from(new().filter(|m| m.mentions_me).count()).unwrap_or(u32::MAX);
        }
    }

    // ---- direct messages ----

    /// The conversation with `with`, made if it isn't open yet.
    fn dm_at(&mut self, with: &MemberId) -> usize {
        if let Some(i) = self.chat.dms.iter().position(|d| &d.with == with) {
            return i;
        }
        let name = self
            .raw
            .iter()
            .find(|m| &m.id == with)
            .map_or_default(|m| m.name.clone());
        self.chat.dms.push(DmVm {
            with: with.clone(),
            name,
            messages: Vec::new(),
            unread: 0,
            gone: false,
        });
        self.chat.dms.len() - 1
    }

    fn send_dm(&mut self, to: MemberId, text: String, image: Option<String>, w: Option<u32>, h: Option<u32>) {
        if (text.trim().is_empty() && image.is_none()) || image.as_deref().is_some_and(|i| !pic_ok(i)) {
            return;
        }
        let i = self.dm_at(&to);
        if self.chat.dms[i].gone {
            self.event(Event::Notice("They left the room.".into()));
            return;
        }
        let online = self.is_joined();
        if !online {
            self.event(Event::Notice("Not connected to the room.".into()));
        }
        self.nonce += 1;
        let nonce = format!("n{}", self.nonce);
        self.dm_seq += 1;
        let (name, me, ts) = (self.my_name(), self.room.me.clone(), self.clock.now_ms());
        let key = format!("d{}", self.dm_seq);
        let mut row = blank(key.clone(), me, name, text.clone(), ts);
        row.delivery = if online { Delivery::Pending } else { Delivery::Failed };
        row.image = image.clone().map(|src| ImageVm { src, w, h });
        self.chat.dms[i].messages.push(row);
        let dm = Dm {
            to,
            text: Some(text),
            image,
            w,
            h,
            src: None,
            nonce: Some(nonce.clone()),
        };
        if online {
            self.deadlines
                .push((nonce.clone(), Box::pin(self.clock.sleep(SEND_DEADLINE))));
            self.send(&ClientMsg::Dm(dm.clone()));
        }
        self.dm_outgoing.insert(nonce, (key, dm));
    }

    fn retry_dm(&mut self, to: &MemberId, key: &str) {
        if !self.is_joined() {
            self.event(Event::Notice("Not connected to the room.".into()));
            return;
        }
        let Some(d) = self.chat.dms.iter_mut().find(|d| &d.with == to) else {
            return;
        };
        // checked before anything is taken out: the row and its text stay Not sent
        if d.gone {
            self.event(Event::Notice("They left the room.".into()));
            return;
        }
        let Some(i) = d
            .messages
            .iter()
            .position(|m| m.key == key && m.delivery == Delivery::Failed)
        else {
            return;
        };
        let old = d.messages.remove(i);
        let nonce = self
            .dm_outgoing
            .iter()
            .find(|(_, (k, _))| *k == old.key)
            .map(|(n, _)| n.clone());
        let dm = nonce.and_then(|n| self.dm_outgoing.remove(&n)).map(|(_, d)| d);
        let (text, image, w, h) = dm.map_or((old.text, None, None, None), |d| {
            (d.text.unwrap_or_default(), d.image, d.w, d.h)
        });
        self.send_dm(to.clone(), text, image, w, h);
    }

    /// A direct message from the room: ours (echoed, or sent from another device) or theirs.
    fn dm(&mut self, msg: &DirectMessage, nonce: Option<&str>) {
        let mine = Some(&msg.from) == self.room.me.as_ref();
        let with = if mine { msg.to.clone() } else { msg.from.clone() };
        let i = self.dm_at(&with);
        let pending = nonce.and_then(|n| self.dm_outgoing.remove(n)).map(|(k, _)| k);
        if let Some(n) = nonce {
            self.deadlines.retain(|(d, _)| d != n);
        }
        let d = &mut self.chat.dms[i];
        let mut row = blank(
            String::new(),
            Some(msg.from.clone()),
            msg.name.clone(),
            msg.text.clone(),
            msg.ts.0,
        );
        row.mine = mine;
        row.image = msg.image.clone().map(|src| ImageVm {
            src,
            w: msg.w,
            h: msg.h,
        });
        let slot = pending.and_then(|k| d.messages.iter().position(|m| m.key == k));
        if let Some(s) = slot {
            row.key.clone_from(&d.messages[s].key);
            d.messages[s] = row;
        } else {
            self.dm_seq += 1;
            row.key = format!("d{}", self.dm_seq);
            d.messages.push(row);
            if !mine {
                d.unread += 1;
            }
        }
    }

    fn retry(&mut self, channel: &str, key: &str) {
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

    /// A `jamSong` frame that is news to someone away (before the jam room takes it in: the list is as it was).
    fn jam_alerts(&self, text: &str) {
        if !text.contains("\"jamSong\"") {
            return;
        }
        let Ok(v) = serde_json::from_str::<serde_json::Value>(text) else {
            return;
        };
        if v.get("t").and_then(|t| t.as_str()) != Some("jamSong") {
            return;
        }
        for a in self.jam_watch.song(&v, (&self.room.me, &self.my_name()), &self.raw) {
            self.event(Event::JamAlert(a));
        }
    }

    fn schedule_command(&mut self, c: crate::schedule::ScheduleCmd) {
        if let Some(req) = self.schedule.request(c, &self.my_name()) {
            self.change(&ClientMsg::Event(req));
        }
        self.paint_schedule();
    }

    /// The list for the UI, the reminders due now, and the timer for the next one.
    fn paint_schedule(&mut self) {
        let (me, now) = (self.my_name(), self.clock.now_ms());
        for r in self.schedule.due(&me, now) {
            self.event(Event::Reminder(r));
        }
        self.room.schedule = self.schedule.vm(&me);
        let at = self.schedule.wake_at(&me, now);
        if at != self.schedule_timer.as_ref().map(|(t, _)| *t) {
            let wait = at.map(|t| Duration::from_millis(t.saturating_sub(now)));
            self.schedule_timer = at.zip(wait).map(|(t, w)| (t, Box::pin(self.clock.sleep(w)) as Sleep));
        }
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

    /// Leaves voice before we go: the room then says `gone`, so friends hang up at once instead of holding a ghost
    /// of us.
    fn hang_up(&mut self) {
        if self.voice.take().is_some() {
            self.send_voice(None);
        }
    }

    fn join(&mut self, req: JoinRequest) {
        self.hang_up(); // a switch of rooms (nothing is sent while not connected)
        self.reset();
        self.room.phase = Phase::Connecting;
        self.room.lite = req.lite.is_some();
        self.reads = self.saved_reads.load(&req.url);
        self.req = Some(req);
        self.connect();
    }

    /// Back to nothing: a leave, or a join to another room.
    fn reset(&mut self) {
        self.link = Link::Down;
        self.file_asks.clear();
        self.ghost_timer = None;
        self.voice_back = None;
        self.jam_voice_timer = None;
        self.deadlines.clear();
        self.typing.clear();
        self.outgoing.clear();
        self.dm_outgoing.clear();
        self.read_out.clear();
        self.read_timer = None;
        self.guessed.clear();
        self.poll_timer = None;
        self.poll_floor = 0;
        self.reads.clear();
        self.pins_known.clear();
        self.signed_in = false;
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
        self.rec_mute = (None, false);
        self.status = None;
        self.pics.clear();
        self.profiles.clear();
        self.offline.clear();
        self.accounts = false;
        self.sent_profile = NO_PROFILE.into();
        self.profile_timer = None;
        self.schedule.clear();
        self.schedule_timer = None;
        self.jam_watch.clear();
        self.room = RoomVm {
            call: self.room.call.settings(), // per device, not per room
            ..RoomVm::default()
        };
        self.chat = ChatVm::default();
        self.people = PeopleVm::default();
        self.jam.reset();
        self.jam_timer = None;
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
                self.signed_in = identity.is_some();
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
        self.jam.offline();
        // no answer can come for these now: the riff offers Retry, a file goes peer to peer
        for (_, id) in std::mem::take(&mut self.file_asks) {
            self.event(Event::FileRefused {
                id,
                text: "The connection to the room was lost.".into(),
            });
        }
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
            ServerMsg::Access { grants, invites } => {
                self.room.grants = grants;
                self.room.invites = Some(invites);
            }
            ServerMsg::Channels { channels, topics } => self.set_channels(&channels, &topics),
            ServerMsg::VoiceChannels { voice_channels } => self.room.voice_channels = voice_channels,
            ServerMsg::Chat {
                msg: ChatMessage::Stored(m),
                nonce,
                fx,
            } => {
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
                let effects = crate::chat::beth::chat_effects(&m.text, &self.ee, &fx);
                if !effects.is_empty() {
                    self.event(Event::Effects(effects));
                }
            }
            ServerMsg::System {
                msg: ChatMessage::Stored(m),
            } => self.put(&m, None, false),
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
                if let Some(g) = self.chat.gifs.as_mut().filter(|g| g.q == a.q) {
                    g.loading = false;
                    g.results.extend(a.results.unwrap_or_default());
                    g.next = a.next;
                    g.error = a.error;
                }
            }
            ServerMsg::Preview(a) => {
                let v = a.preview.flatten().map_or(PreviewVm::Unavailable, PreviewVm::Card);
                self.chat.previews.insert(a.url, v);
            }
            ServerMsg::JamChat(c) => self.song_chat(&c),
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

    fn soundboard(&mut self, c: Command) {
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
        let muted = (self.people.members.iter()).any(|p| p.id == from && p.ears.muted);
        if self.voice.is_some() && !self.room.call.deafened && !muted {
            self.event(Event::Sound { from, name, url });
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
            self.dm_outgoing.clear();
            // read times are per channel, not per member: they survive a new id
            self.read_out.clear();
            self.pins_known.clear();
            self.typing.clear();
            self.deadlines.clear();
            self.room = RoomVm {
                lite,
                key,
                call: self.room.call.settings(),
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
                self.set_look(l.room_name, l.room_pic);
                self.room.voice_channels = l.voice_channels;
                self.take_key(l.key);
                self.mine.extend(l.mine);
                self.set_channels(&l.channels, &BTreeMap::new());
                self.history(l.history, false);
            }
            Welcome::Full(f) => self.full_welcome(*f, id),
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

    /// The room's name and picture as it says them, held to the limits (a friend's host is not ours).
    fn set_look(&mut self, name: Option<String>, pic: Option<String>) {
        self.room.name = name
            .map(|n| n.chars().filter(|c| !c.is_control()).take(40).collect::<String>())
            .filter(|n| !n.is_empty());
        self.room.pic =
            pic.filter(|p| p.len() <= 65536 && (p.starts_with("data:image/png;") || p.starts_with("data:image/gif;")));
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
        self.mine.extend(f.mine.unwrap_or_default());
        self.set_channels(&f.channels, &f.topics);
        self.history(f.history, true);
        self.chat.emoji = f.emoji;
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
                let mut ch = old
                    .iter()
                    .position(|c| &c.name == n)
                    .map_or_else(|| blank_channel(n), |i| old.swap_remove(i));
                ch.topic = topics.get(n).cloned().unwrap_or_default();
                ch
            })
            .collect();
        self.typing.retain(|((_, c), _)| names.contains(c));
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
            let mut taken = BTreeSet::new();
            for mut row in local {
                let hit = self.outgoing.get(&row.key).and_then(|o| {
                    stored.iter().position(|m| {
                        let ours = Some(&m.from) == self.room.me.as_ref() || self.mine.contains(&m.id);
                        !taken.contains(&m.id.0) && ours && m.text == o.chat.text && m.ts.0 >= o.sent_ms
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
    fn put(&mut self, m: &StoredMessage, nonce: Option<&str>, only_existing: bool) {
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
    fn paint_polls(&mut self) {
        let now = self.clock.now_ms().max(self.poll_floor);
        let mut next: Option<u64> = None;
        for ch in &mut self.chat.channels {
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
    fn stored_vm(&self, m: &StoredMessage) -> MessageVm {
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
        vm.image = m.image.clone().map(|src| ImageVm { src, w: m.w, h: m.h });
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
    fn paint_typing(&mut self) {
        self.typing.retain(|((id, _), _)| self.raw.iter().any(|m| m.id == *id));
        for ch in &mut self.chat.channels {
            ch.typing = self
                .typing
                .iter()
                .filter(|((_, c), _)| *c == ch.name)
                .filter_map(|((id, _), _)| self.raw.iter().find(|m| m.id == *id))
                .map(|m| m.name.clone())
                .collect();
        }
    }

    /// A conversation's name follows the roster; one with someone who left is over.
    fn paint_dms(&mut self) {
        for d in &mut self.chat.dms {
            match self.raw.iter().find(|m| m.id == d.with) {
                Some(m) => {
                    d.name.clone_from(&m.name);
                    d.gone = false;
                }
                None => d.gone = !self.ghosts.iter().any(|g| g.id == d.with),
            }
        }
    }

    /// Marks our message `nonce` as `d`, if it is still waiting for its echo.
    fn mark(&mut self, nonce: &str, d: Delivery) {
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
        // a friend in our call who drops without `gone` is reconnecting: a ghost too, so the call holds
        if let Some(mine) = &self.voice {
            let dropped: Vec<Member> = (self.raw.iter())
                .filter(|m| Some(&m.id) != self.room.me.as_ref() && Some(&m.id) != gone)
                .filter(|m| matches!(&m.voice, Voice::In(c) if c == mine))
                .filter(|m| !members.iter().chain(&self.ghosts).any(|o| o.id == m.id))
                .cloned()
                .collect();
            if !dropped.is_empty() {
                // shortcut: one timer for all ghosts, so an earlier one can stay up to 40 s. A deadline each, and
                // ending one when its call drops (today's app), if that's ever noticed.
                self.ghost_timer = Some(Box::pin(self.clock.sleep(GHOST)));
                self.ghosts.extend(dropped);
            }
        }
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
        // a rename keeps the mix we set for them (people.ts `rosterChanged`)
        for old in &self.raw {
            if let Some(m) = members.iter().find(|m| m.id == old.id && m.name != old.name) {
                let to = m.name.to_lowercase();
                if !self.ears.contains_key(&to)
                    && let Some(e) = self.ears.remove(&old.name.to_lowercase())
                {
                    self.ears.insert(to, e);
                }
            }
        }
        let before = std::mem::replace(&mut self.raw, members);
        for a in self.jam_watch.roster(&before, &self.raw, &self.room.me) {
            self.event(Event::JamAlert(a));
        }
        let fx = self.jam.roster(&self.raw, self.clock.now_ms());
        self.jam_effects(fx);
        self.paint_people();
        self.paint_typing();
        self.paint_dms();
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
            ears: self.ears.get(&m.name.to_lowercase()).copied().unwrap_or_default(),
            devices: Vec::new(),
        };
        let rows = self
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
        let known: Vec<&Member> = self.raw.iter().chain(&self.ghosts).collect();
        self.people.members = crate::account::one_per_person(rows, &known);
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
