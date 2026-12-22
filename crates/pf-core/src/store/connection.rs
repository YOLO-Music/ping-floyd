//! The socket to the room: joining and leaving, connecting and reconnecting, and what goes out on it.

use pf_proto::{ClientMsg, Join, Lite, Ms};
use std::time::Duration;

use crate::Error;

use crate::command::{JoinRequest, RoomUrl};

use super::{ANSWER, CONNECT, Connecting, LATE_MS, NO_PROFILE, PING, Sleep, Store};
use crate::platform::{Clock, Conn, Identity, ReadStore, Socket};
use crate::vm::{ChatVm, Event, PeopleVm, Phase, Problem, RoomVm};

pub(super) enum Link {
    Down,
    Connecting(Connecting),
    Waiting(Sleep),
    Up { conn: Conn, ping: Ping },
}

/// Asks a connection that never said anything gets, one each `ANSWER`: about 3 minutes.
const FIRST_ASKS: u32 = 10;

/// Is the room still there? A socket can die without closing (Wi-Fi to mobile data, a sleep, a router's reboot).
/// Anything received counts as an answer. A `PING` with none is asked again, and `ANSWER` later the connection is
/// given up for a new one: 45 s of silence with two asks out, so a phone network's stall isn't a reconnect.
pub(super) struct Ping {
    timer: Sleep,
    /// When the timer should end.
    due_ms: u64,
    heard: bool,
    /// Pings asked again since anything was received: after one, silence ends the connection.
    asks: u32,
    /// Something was received on this connection. Until then the welcome may still be on its way over a slow line (it
    /// counts only once whole), so it gets `FIRST_ASKS`.
    met: bool,
}

pub(super) enum LinkEv {
    Connected(Result<(Conn, Option<String>), Error>),
    RetryDue,
    Frame(Option<String>),
    Ping,
}

impl Link {
    pub(super) async fn next(&mut self) -> LinkEv {
        match self {
            Link::Down => std::future::pending().await,
            Link::Connecting(f) => LinkEv::Connected(f.await),
            Link::Waiting(f) => {
                f.await;
                LinkEv::RetryDue
            }
            Link::Up { conn, ping } => tokio::select! {
                biased; // an answer that is already here counts before the timer
                f = conn.rx.recv() => LinkEv::Frame(f),
                () = &mut ping.timer => LinkEv::Ping,
            },
        }
    }
}

impl<S: Socket, C: Clock, I: Identity, R: ReadStore> Store<S, C, I, R> {
    /// A change to a message, a pin list or a vote: refused with a notice while we aren't in the room.
    pub(super) fn change(&mut self, msg: &ClientMsg) {
        if self.is_joined() {
            self.send(msg);
        } else {
            self.event(Event::Notice("Not connected to the room.".into()));
        }
    }

    pub(super) fn my_name(&self) -> String {
        self.raw
            .iter()
            .find(|m| Some(&m.id) == self.room.me.as_ref())
            .map_or_else(
                || self.req.as_ref().map_or_default(|r| r.name.clone()),
                |m| m.name.clone(),
            )
    }

    /// `Command::InviteLink`.
    pub(super) fn ask_invite(&mut self) {
        if self.is_joined() {
            self.invite_asked = true;
            self.send(&ClientMsg::Link);
        } else {
            self.event(Event::InviteRefused("Not connected to the room.".into()));
        }
    }

    /// `Command::GiveAccess` and `Command::Invite`: never queued, so nobody is let in later than asked.
    pub(super) fn ask_about(&mut self, who: String, msg: &ClientMsg) {
        if self.is_joined() {
            self.send(msg);
        } else {
            let error = Some("Not connected to the room.".into());
            self.event(Event::InviteAnswer { who, error });
        }
    }

    /// The room's answer, only when we asked: it goes to the clipboard.
    pub(super) fn invite_answer(&mut self, code: Option<&str>, error: Option<String>) {
        if !std::mem::take(&mut self.invite_asked) {
            return;
        }
        let url = self.req.as_ref().map_or("", |r| r.url.0.as_str());
        let link = code.and_then(|c| crate::invite::code_link(url, c));
        self.event(link.map_or_else(
            || Event::InviteRefused(error.unwrap_or_else(|| "The room sent no invite link.".into())),
            Event::InviteLink,
        ));
    }

    /// Leaves voice before we go: the room then says `gone`, so friends hang up at once instead of holding a ghost
    /// of us.
    pub(super) fn hang_up(&mut self) {
        if self.voice.take().is_some() {
            self.send_voice(None);
        }
    }

    pub(super) fn join(&mut self, req: JoinRequest) {
        self.hang_up(); // a switch of rooms (nothing is sent while not connected)
        self.reset();
        self.room.phase = Phase::Connecting;
        self.room.lite = req.lite.is_some();
        self.reads = self.saved_reads.load(&req.url);
        self.ears_load();
        self.room.room = Some(req.url.clone());
        self.chat.room = Some(req.url.clone());
        self.people.room = Some(req.url.clone());
        self.req = Some(req);
        self.connect();
    }

    /// Back to nothing: a leave, or a join to another room.
    pub(super) fn reset(&mut self) {
        self.link = Link::Down;
        self.file_asks.clear();
        self.invite_asked = false;
        self.ghost_timer = None;
        self.signals_lost = false;
        self.watch_again.clear();
        self.lost_dms.clear();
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
        self.who = None;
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

    /// The next person's never get the last one's direct messages, unsent messages or id: friends' apps would take what
    /// one wrote for the other's.
    fn someone_else(&mut self) {
        self.resume = None;
        self.who = None;
        self.chat.dms.clear();
        self.lost_dms.clear();
        self.dm_outgoing.clear();
        self.outgoing.clear();
        for c in self.chat.channels.iter_mut().chain(&mut self.chat.songs) {
            c.messages.retain(|m| m.id.is_some());
        }
    }

    /// Who this connection is for. A signed-in one the account server didn't answer for says nothing.
    fn note_who(&mut self, identity: Option<&str>) {
        let now = match identity {
            Some(i) => crate::account::who_of(i),
            None => (!self.identity.signed_in()).then(String::new),
        };
        if now.is_some() {
            if self.who.is_some() && self.who != now {
                self.someone_else();
            }
            self.who = now;
        }
    }

    pub(super) fn reidentify(&mut self, key: Option<String>) {
        let Some(req) = &mut self.req else { return };
        (req.key, req.identity) = (key, None);
        self.room.key = None;
        // as a leave: friends hang up on the old id at once, and the room forgets that account. Back in voice when it lets us in
        let voice = self.voice.clone();
        self.hang_up();
        self.voice = voice;
        self.send(&ClientMsg::Leave);
        self.someone_else();
        if self.joined {
            self.closed();
        } else {
            self.connect();
        }
    }

    // ---- the socket ----

    /// Opens the socket with a fresh identity, giving up after `CONNECT`.
    pub(super) fn connect(&mut self) {
        let Some(req) = &self.req else { return };
        let url: RoomUrl = req.url.clone();
        // a token given at Join is good for the first connect only (they last an hour)
        let first = (!self.joined && self.reconnecting == 0)
            .then(|| req.identity.clone())
            .flatten();
        let (socket, identity, timeout) = (self.socket.clone(), self.identity.clone(), self.clock.sleep(CONNECT));
        let invited = req.inv.is_some();
        let work = async move {
            let id = identity.fresh(url.clone()).await.or(first);
            // the link would give its access to a guest, and be used up: this account couldn't come back in with it
            if invited && id.is_none() && identity.signed_in() {
                return Err(Error::Connect("the account didn't answer".into()));
            }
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

    pub(super) fn send(&mut self, msg: &ClientMsg) {
        if let (Link::Up { conn, .. }, Ok(text)) = (&self.link, serde_json::to_string(msg)) {
            // a closed socket shows up as the receiver ending; the reconnect handles it
            let _ = conn.tx.send(text);
        }
    }

    pub(super) fn link_event(&mut self, ev: LinkEv) {
        match ev {
            LinkEv::Connected(Ok((conn, identity))) => {
                let ping = self.next_ping(0, false);
                self.signed_in = identity.is_some();
                self.note_who(identity.as_deref());
                self.link = Link::Up { conn, ping };
                let join = self.join_msg(identity);
                self.send(&join);
            }
            LinkEv::Connected(Err(_)) | LinkEv::Frame(None) => self.closed(),
            LinkEv::RetryDue => self.connect(),
            LinkEv::Frame(Some(text)) => {
                if let Link::Up { ping, .. } = &mut self.link {
                    (ping.heard, ping.met) = (true, true);
                }
                self.frame(&text);
            }
            LinkEv::Ping => self.ping_due(),
        }
    }

    fn next_ping(&self, asks: u32, met: bool) -> Ping {
        let wait = if asks > 0 { ANSWER } else { PING };
        Ping {
            timer: Box::pin(self.clock.sleep(wait)),
            due_ms: self.clock.now_ms() + wait.as_millis() as u64,
            heard: false,
            asks,
            met,
        }
    }

    fn ping_due(&mut self) {
        let Link::Up { conn, ping } = &self.link else { return };
        // slept or frozen: silence says nothing yet (an answer may still be on its way in), so ask now and soon know
        let late = self.clock.now_ms() > ping.due_ms + LATE_MS;
        let enough = if ping.met { 1 } else { FIRST_ASKS };
        if !ping.heard && !late && ping.asks >= enough {
            return self.closed();
        }
        let asks = match (ping.heard, late) {
            (true, false) => 0,
            (true, true) => 1,
            (false, _) => ping.asks + 1,
        };
        let _ = conn.tx.send("ping".into());
        let next = self.next_ping(asks, ping.met);
        if let Link::Up { ping, .. } = &mut self.link {
            *ping = next;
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
        let mut keys = self.identity.owner_keys(&req.url).into_iter();
        let owner_key = keys.next();
        let old: Vec<String> = keys.collect();
        ClientMsg::Join(Join {
            v: 2, // the protocol we speak (#544)
            name: Some(req.name),
            password: Some(req.password),
            key: self.room.key.clone().or(req.key),
            owner_key,
            owner_keys_old: (!old.is_empty()).then_some(old),
            identity,
            inv: req.inv,
            // a lite session never resumes (the server ignores one)
            resume: if lite.is_some() { None } else { self.resume.clone() },
            lite,
        })
    }

    /// The socket closed or never opened.
    pub(super) fn closed(&mut self) {
        self.link = Link::Down;
        self.jam.offline();
        // no answer can come for these now: the riff offers Retry, a file goes peer to peer
        for (_, id) in std::mem::take(&mut self.file_asks) {
            self.event(Event::FileRefused {
                id,
                text: "The connection to the room was lost.".into(),
            });
        }
        if std::mem::take(&mut self.invite_asked) {
            self.event(Event::InviteRefused("The connection to the room was lost.".into()));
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
}
