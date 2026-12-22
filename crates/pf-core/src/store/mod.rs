use std::collections::{BTreeMap, BTreeSet};
use std::task::Poll;
use std::time::Duration;

use pf_proto::{Chat, ClientMsg, Dm, DriveReq, IceServer, Member, MemberId, Ms, MsgId, Profile, Resume, Voice};
use tokio::sync::{mpsc, watch};

use crate::Error;

use crate::call::{CallEvent, Ears};
use crate::chat::files::FileEvent;
use crate::command::{Command, JoinRequest};
use crate::jam::state::{Effects, JamState};
use crate::jam::vm::JamVm;
use crate::platform::{BoxFuture, Clock, Conn, Identity, MaybeSend, NoIdentity, NoReads, ReadStore, Socket};
mod rename;
mod stickers;

use crate::vm::{ChannelVm, ChatVm, Delivery, Event, OfflineVm, PeopleVm, Phase, Problem, RoomVm, put};

mod connection;
mod direct;
mod ears;
mod inbound;
mod messages;
mod people;
mod reads;
mod voice;
use connection::Link;
pub(crate) use messages::blank;
use messages::pic_ok;
use people::NO_PROFILE;
use voice::Told;

/// How long a friend missing after our reconnect stays on the roster (as `GHOST_MS` today).
const GHOST: Duration = Duration::from_secs(20);

/// How long a room may take to show us in a jam voice we joined (today's 5 s).
const JAM_VOICE: Duration = Duration::from_secs(5);
/// A quiet connection isn't dropped as idle.
const PING: Duration = Duration::from_secs(30);
/// How long the second, last ping of a silent connection waits (`connection::Ping`).
const ANSWER: Duration = Duration::from_secs(15);
/// A timer this late means the computer slept or the page was frozen. Above the minute a browser's hidden tab may
/// hold a timer back.
const LATE_MS: u64 = 90_000;
/// Where a chat file ask's `req` counts from: far above the jam room's, which counts the same socket's `jamTicket`s.
const FILE_REQ: u32 = 1_000_000_000;
/// A sent message the room hasn't echoed by now is "Not sent" (as `sendChat` today).
const SEND_DEADLINE: Duration = Duration::from_secs(10);
/// A connect that hasn't opened by now is a failed one (a half-open network can hang forever).
const CONNECT: Duration = Duration::from_secs(15);
/// Someone's "is typing" shows this long after their last note (as `gotTyping` today).
const TYPING: Duration = Duration::from_secs(5);
/// Read times go to the room at most this often (the room spends a write on each; `saveSeen` today).
const READ_GAP: Duration = Duration::from_secs(30);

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
        signals_lost: false,
        watch_again: BTreeMap::new(),
        lost_dms: BTreeMap::new(),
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
        stickers_asked: BTreeSet::new(),
        signed_in: false,
        who: None,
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
        invite_asked: false,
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

/// What we sent for a message not yet the room's copy: to resend it (with its reply) and to tell it from the room's.
struct Outgoing {
    chat: Chat,
    sent_ms: u64,
}

/// The one owner of session state (ADR-025).
#[allow(clippy::struct_excessive_bools)] // unrelated facts about the session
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
    /// The room or a friend was away: signals may be lost, so the calls hear `Back` once nobody is missing.
    signals_lost: bool,
    /// Watch or Stop pressed meanwhile, the newest per friend: said again with the calls' `Back`.
    watch_again: BTreeMap<MemberId, pf_proto::Signal>,
    /// Conversations kept for their unsent messages when the ids started over, by the stand-in id each has until its
    /// friend is found (`find_dms`): who they were, if the room said.
    lost_dms: BTreeMap<MemberId, Option<String>>,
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
    /// Room stickers whose picture we asked for.
    stickers_asked: BTreeSet<String>,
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
    /// Whose the direct messages held here are: an account (`a:<id>`), or "" for a guest who isn't signed in.
    who: Option<String>,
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
    pics: BTreeMap<MemberId, std::sync::Arc<str>>,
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
    /// An invite link was asked for and hasn't come: one that comes unasked never reaches the clipboard.
    invite_asked: bool,
    file_req: u32,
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
            Command::InviteLink => self.ask_invite(),
            Command::GiveAccess { who, later } => self.ask_about(who.clone(), &ClientMsg::Grant { who, later }),
            Command::Invite { who, room } => self.ask_about(who.clone(), &ClientMsg::Invite { who, room }),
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
            Command::Gifs { q, pos, stickers } => self.gifs(q, pos, stickers),
            Command::Sticker(req) => self.sticker(req),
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
            Command::HandedOver => {} // `rooms.rs`'s
            Command::Reidentify { key } => self.reidentify(key),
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

    fn is_joined(&self) -> bool {
        matches!(self.room.phase, Phase::Joined)
    }

    /// A text channel, or a song's chat (`jam:<id>`, kept apart so the room's lists never show it).
    fn chan(&self, name: &str) -> Option<&ChannelVm> {
        (self.chat.channels.iter().chain(&self.chat.songs)).find(|c| c.name == name)
    }

    fn chan_mut(&mut self, name: &str) -> Option<&mut ChannelVm> {
        (self.chat.channels.iter_mut().chain(&mut self.chat.songs)).find(|c| c.name == name)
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
}
