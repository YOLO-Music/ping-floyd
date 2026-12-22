//! One room on screen and, when you look elsewhere during a call, the call's room beside it (#484): each has a whole
//! `Store` of its own, so its ids, chat, roster and reconnects never meet the other's. The app keeps one set of
//! handles: what it reads is the room on screen, with the call's own state (`RoomVm.call`), signals and voice roster
//! always from the room the call is in. A command goes to the room on screen unless it is the call's.

use pf_proto::MemberId;
use tokio::sync::{mpsc, watch};

use crate::call::{CallEvent, Gains};
use crate::chat::files::FileEvent;
use crate::command::{Command, JoinRequest, RoomUrl};
use crate::jam::state::{JamCmd, JamEvent};
use crate::jam::vm::JamVm;
use crate::platform::MaybeSend;
use crate::vm::{ChatVm, Event, PeopleVm, Phase, RoomVm, put};
use crate::{CallVm, Core};

/// The app's end, as [`Core`]'s, for the room on screen and the call.
pub struct Rooms {
    pub commands: mpsc::UnboundedSender<Command>,
    /// The room on screen; its `call` is the call's, whichever room that is in.
    pub room: watch::Receiver<RoomVm>,
    pub chat: watch::Receiver<ChatVm>,
    pub people: watch::Receiver<PeopleVm>,
    pub jam: watch::Receiver<JamVm>,
    /// Each with the room it came from: ids are small numbers that repeat between rooms.
    pub events: mpsc::UnboundedReceiver<(Option<RoomUrl>, Event)>,
    pub calls: mpsc::UnboundedReceiver<CallEvent>,
    pub files: mpsc::UnboundedReceiver<FileEvent>,
    /// The roster of the room the call is in (the room on screen's while there is no call elsewhere).
    pub voice_people: watch::Receiver<PeopleVm>,
    /// The call's room while another is on screen.
    pub apart: watch::Receiver<Option<Apart>>,
}

/// The call's room while another is on screen.
#[derive(Clone)]
pub struct Apart {
    pub url: RoomUrl,
    /// To that room; it goes nowhere once the room is no longer apart.
    pub commands: mpsc::UnboundedSender<Command>,
    pub room: watch::Receiver<RoomVm>,
    pub chat: watch::Receiver<ChatVm>,
    pub people: watch::Receiver<PeopleVm>,
    pub jam: watch::Receiver<JamVm>,
}

/// Makes the handle and its task. `make` starts another `Store` (and spawns it).
pub fn spawn_rooms(make: impl Fn() -> Core + Send + Sync + 'static) -> (Rooms, impl Future<Output = ()> + MaybeSend) {
    let (commands, from_app) = mpsc::unbounded_channel();
    let (room_tx, room) = watch::channel(RoomVm::default());
    let (chat_tx, chat) = watch::channel(ChatVm::default());
    let (people_tx, people) = watch::channel(PeopleVm::default());
    let (jam_tx, jam) = watch::channel(JamVm::default());
    let (events_tx, events) = mpsc::unbounded_channel();
    let (calls_tx, calls) = mpsc::unbounded_channel();
    let (files_tx, files) = mpsc::unbounded_channel();
    let (voice_tx, voice_people) = watch::channel(PeopleVm::default());
    let (apart_tx, apart) = watch::channel(None);
    let hub = Hub {
        view: Side::new(make(), None),
        make,
        parked: None,
        kept: Vec::new(),
        view_mic: (false, false),
        me: None,
        handing: 0,
        room: room_tx,
        chat: chat_tx,
        people: people_tx,
        jam: jam_tx,
        events: events_tx,
        calls: calls_tx,
        files: files_tx,
        voice_people: voice_tx,
        apart: apart_tx,
    };
    let rooms = Rooms {
        commands,
        room,
        chat,
        people,
        jam,
        events,
        calls,
        files,
        voice_people,
        apart,
    };
    (rooms, hub.run(from_app))
}

/// One room's `Store`, and what it last told the calls and files, for when they become this room's.
struct Side {
    core: Core,
    url: Option<RoomUrl>,
    peers: Option<CallEvent>,
    gains: std::collections::BTreeMap<MemberId, Gains>,
    muted: bool,
    ice: Option<FileEvent>,
}

/// The call's room while another is on screen.
struct Parked {
    side: Side,
    from_app: mpsc::UnboundedReceiver<Command>,
}

impl Parked {
    /// What its `Store` says; what the app tells it (`Apart::commands`) goes on meanwhile.
    async fn next(&mut self) -> Said {
        loop {
            tokio::select! {
                Some(c) = self.from_app.recv() => self.side.send(c),
                s = self.side.next() => return s,
            }
        }
    }
}

/// What a room's `Store` said.
enum Said {
    Room,
    Chat,
    People,
    Jam,
    Event(Event),
    Call(CallEvent),
    File(FileEvent),
}

impl Side {
    fn new(core: Core, url: Option<RoomUrl>) -> Self {
        Self {
            core,
            url,
            peers: None,
            gains: std::collections::BTreeMap::new(),
            muted: false,
            ice: None,
        }
    }

    fn send(&self, c: Command) {
        let _ = self.core.commands.send(c); // it runs until we drop it
    }

    async fn next(&mut self) -> Said {
        let c = &mut self.core;
        tokio::select! {
            Some(e) = c.events.recv() => Said::Event(e),
            Some(e) = c.calls.recv() => Said::Call(e),
            Some(e) = c.files.recv() => Said::File(e),
            Ok(()) = c.room.changed() => Said::Room,
            Ok(()) = c.chat.changed() => Said::Chat,
            Ok(()) = c.people.changed() => Said::People,
            Ok(()) = c.jam.changed() => Said::Jam,
            else => std::future::pending().await,
        }
    }

    fn call(&self) -> CallVm {
        self.core.room.borrow().call.clone()
    }

    fn mic(&self) -> (bool, bool) {
        let r = self.core.room.borrow();
        (r.call.muted, r.call.deafened)
    }

    /// In a call that goes on (a reconnect keeps it, a kick doesn't).
    fn in_call(&self) -> bool {
        let r = self.core.room.borrow();
        r.call.voice.is_some() && matches!(r.phase, Phase::Joined | Phase::Reconnecting { .. })
    }

    fn note(&mut self, e: &CallEvent) {
        match e {
            CallEvent::Peers { .. } => self.peers = Some(e.clone()),
            CallEvent::Gains(g) => self.gains.clone_from(g),
            CallEvent::Muted(m) => self.muted = *m,
            _ => {}
        }
    }
}

struct Hub<F> {
    make: F,
    view: Side,
    parked: Option<Parked>,
    /// This device's settings and profile, for each `Store` made later.
    kept: Vec<Command>,
    /// Our mute and deafen as the room on screen last had them.
    view_mic: (bool, bool),
    /// Our id as the calls last heard it.
    me: Option<MemberId>,
    /// Hand-overs the calls haven't answered: until then their signals are the old room's.
    handing: u32,
    room: watch::Sender<RoomVm>,
    chat: watch::Sender<ChatVm>,
    people: watch::Sender<PeopleVm>,
    jam: watch::Sender<JamVm>,
    events: mpsc::UnboundedSender<(Option<RoomUrl>, Event)>,
    calls: mpsc::UnboundedSender<CallEvent>,
    files: mpsc::UnboundedSender<FileEvent>,
    voice_people: watch::Sender<PeopleVm>,
    apart: watch::Sender<Option<Apart>>,
}

impl<F: Fn() -> Core> Hub<F> {
    async fn run(mut self, mut from_app: mpsc::UnboundedReceiver<Command>) {
        loop {
            tokio::select! {
                c = from_app.recv() => match c {
                    Some(c) => self.command(c).await,
                    None => break,
                },
                s = self.view.next() => self.viewed(s),
                s = async { match &mut self.parked { Some(p) => p.next().await, None => std::future::pending().await } } => {
                    self.apart_said(s).await;
                }
            }
        }
    }

    /// The room the call is in, or would be.
    fn call_side(&self) -> &Side {
        self.parked.as_ref().map_or(&self.view, |p| &p.side)
    }

    async fn command(&mut self, c: Command) {
        self.keep(&c);
        match c {
            Command::Join(req) => self.join(*req).await,
            Command::SetVoice(Some(_)) if self.parked.is_some() => self.end_call(Some(c)).await,
            Command::HandedOver => self.handing = self.handing.saturating_sub(1),
            Command::Signal { .. } | Command::CallState { .. } if self.handing > 0 => {}
            Command::Signal { .. } | Command::CallState { .. } | Command::SetVoice(None) | Command::LeaveJamVoice => {
                self.call_side().send(c);
            }
            // yours in every room, the answers of file transfers, which name the one that asked, and the record lock let
            // go: a take still being saved as you leave its room gives it up from the next one
            Command::SetMic { .. }
            | Command::SetStatus { .. }
            | Command::SetAvatar(_)
            | Command::SetProfile(_)
            | Command::Rename(_)
            | Command::SetEars { .. }
            | Command::SetInstrumentsOff(_)
            | Command::SetAudioQuality(_)
            | Command::SetMaxEverything(_)
            | Command::SetVoiceBuffer(_)
            | Command::FlushReads
            | Command::Jam(
                JamCmd::Uploaded { .. } | JamCmd::Fetched { .. } | JamCmd::FetchFailed { .. } | JamCmd::Unlock,
            ) => {
                if let Some(p) = &self.parked {
                    p.side.send(c.clone());
                }
                self.view.send(c);
            }
            c => self.view.send(c),
        }
    }

    fn keep(&mut self, c: &Command) {
        let c = match c {
            Command::SetAudioQuality(_)
            | Command::SetMaxEverything(_)
            | Command::SetVoiceBuffer(_)
            | Command::SetInstrumentsOff(_)
            | Command::SetAvatar(_)
            | Command::SetProfile(_) => c.clone(),
            Command::Jam(JamCmd::Init { dir, layout }) => Command::Jam(JamCmd::Attach {
                dir: dir.clone(),
                layout: layout.clone(),
            }),
            _ => return,
        };
        let kind = std::mem::discriminant(&c);
        self.kept.retain(|k| std::mem::discriminant(k) != kind);
        self.kept.push(c);
    }

    /// A room to look at: the call's own room again, or another, beside the call's when there is one.
    async fn join(&mut self, req: JoinRequest) {
        let url = Some(req.url.clone());
        if let Some(p) = self.parked.take_if(|p| p.side.url == url && p.side.in_call()) {
            let left = std::mem::replace(&mut self.view, p.side);
            self.close(left).await;
            if let Some(ice) = self.view.ice.clone() {
                let _ = self.files.send(ice);
            }
            self.show();
            self.apart.send_replace(None);
            return;
        }
        if self.view.url.is_none() || self.view.url == url {
            self.view.url = url;
            return self.view.send(Command::Join(Box::new(req)));
        }
        let new = Side::new((self.make)(), url);
        for c in &self.kept {
            new.send(c.clone());
        }
        new.send(Command::Join(Box::new(req)));
        let old = std::mem::replace(&mut self.view, new);
        if self.parked.is_none() && old.in_call() {
            let (commands, from_app) = mpsc::unbounded_channel();
            self.apart.send_replace(old.url.clone().map(|url| Apart {
                url,
                commands,
                room: old.core.room.clone(),
                chat: old.core.chat.clone(),
                people: old.core.people.clone(),
                jam: old.core.jam.clone(),
            }));
            self.parked = Some(Parked { side: old, from_app });
        } else {
            self.close(old).await;
            if self.parked.is_none() {
                self.hand_over();
            }
        }
        // Mute and Deafen are the call's, and a take here must know them
        self.view_mic = (false, false);
        if let Some((muted, deafened)) = self.parked.as_ref().map(|p| p.side.mic())
            && (muted || deafened)
        {
            self.view.send(Command::SetMic { muted, deafened });
        }
        // its first word is the join, never the "no room" a new one starts with
        let _ = self.view.core.room.wait_for(|r| r.room.is_some()).await;
        self.show();
    }

    /// The call is over or, with `join`, goes to a voice channel of the room on screen.
    async fn end_call(&mut self, join: Option<Command>) {
        let Some(p) = self.parked.take() else { return };
        self.close(p.side).await;
        self.hand_over();
        if let Some(c) = join {
            self.view.send(c);
            // the app never sees a moment out of voice between the two
            let _ = self.view.core.room.wait_for(|r| r.call.voice.is_some()).await;
        }
        self.show();
        self.apart.send_replace(None);
    }

    /// Leaves a room's voice and lets go of it; its last words still go out (the click for everyone stops).
    async fn close(&self, side: Side) {
        let Core {
            commands, mut events, ..
        } = side.core;
        let _ = commands.send(Command::SetVoice(None));
        drop(commands); // it ends once it has read that
        while let Some(e) = events.recv().await {
            let _ = self.events.send((side.url.clone(), e));
        }
    }

    /// The calls are another room's from here on: the old ones close first, since its ids mean other people there.
    fn hand_over(&mut self) {
        if let Some(me) = self.me.take() {
            let _ = self.calls.send(CallEvent::Peers {
                me,
                members: Vec::new(),
                ice_servers: Vec::new(),
            });
        }
        if self.calls.send(CallEvent::HandOver).is_ok() {
            self.handing += 1;
        }
        while let Ok(e) = self.view.core.calls.try_recv() {
            self.view.note(&e);
        }
        let _ = self.calls.send(CallEvent::Muted(self.view.muted));
        let _ = self.calls.send(CallEvent::Gains(self.view.gains.clone()));
        if let Some(e) = self.view.peers.clone() {
            self.tell_calls(e);
        }
    }

    fn tell_calls(&mut self, e: CallEvent) {
        if let CallEvent::Peers { me, .. } = &e {
            self.me = Some(me.clone());
        }
        let _ = self.calls.send(e); // no engine: nobody listens
    }

    /// Everything of the room on screen.
    fn show(&mut self) {
        for s in [Said::Room, Said::Chat, Said::People, Said::Jam] {
            self.viewed(s);
        }
    }

    fn viewed(&mut self, s: Said) {
        let c = &self.view.core;
        // left while the call goes on elsewhere: the app goes back there, never to "no room"
        let gone = self.parked.is_some() && c.room.borrow().room.is_none();
        match s {
            Said::Event(e) => {
                if let Event::Jam(JamEvent::Layout(l)) = &e {
                    for k in &mut self.kept {
                        if let Command::Jam(JamCmd::Attach { layout, .. }) = k {
                            layout.clone_from(l);
                        }
                    }
                }
                let _ = self.events.send((self.view.url.clone(), e));
            }
            Said::Call(e) => {
                self.view.note(&e);
                if self.parked.is_none() {
                    self.tell_calls(e);
                }
            }
            Said::File(e) => {
                if matches!(e, FileEvent::Ice(_)) {
                    self.view.ice = Some(e.clone());
                }
                let _ = self.files.send(e);
            }
            Said::Room => {
                self.take_mic();
                if !gone {
                    self.show_room();
                }
            }
            _ if gone => {}
            Said::Chat => put(&self.chat, &c.chat.borrow()),
            Said::People => {
                put(&self.people, &c.people.borrow());
                if self.parked.is_none() {
                    put(&self.voice_people, &c.people.borrow());
                }
            }
            Said::Jam => put(&self.jam, &c.jam.borrow()),
        }
    }

    fn show_room(&self) {
        let mut room = self.view.core.room.borrow().clone();
        if let Some(p) = &self.parked {
            room.call = p.side.call();
        }
        put(&self.room, &room);
    }

    /// A take in the room on screen mutes us there (`Store::rec_mute`), which is for the call's friends.
    fn take_mic(&mut self) {
        let mic = self.view.mic();
        if mic == std::mem::replace(&mut self.view_mic, mic) {
            return;
        }
        if let Some(p) = self.parked.as_ref().filter(|p| p.side.mic() != mic) {
            p.side.send(Command::SetMic {
                muted: mic.0,
                deafened: mic.1,
            });
        }
    }

    /// The call's room, while another is on screen: its chat and songs the app reads by itself (`Apart`).
    async fn apart_said(&mut self, s: Said) {
        let Some(p) = &mut self.parked else { return };
        match s {
            Said::Event(e) => drop(self.events.send((p.side.url.clone(), e))),
            Said::Call(e) => {
                p.side.note(&e);
                self.tell_calls(e);
            }
            // files go friend to friend in the room on screen only
            Said::File(e @ FileEvent::Ice(_)) => p.side.ice = Some(e),
            Said::Room if !p.side.in_call() => self.end_call(None).await,
            Said::Room => self.show_room(),
            Said::People => put(&self.voice_people, &p.side.core.people.borrow()),
            Said::File(_) | Said::Chat | Said::Jam => {}
        }
    }
}
