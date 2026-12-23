//! The room your call is in while you look at another (#484), like Discord: pf-core's `rooms.rs` keeps the two rooms'
//! connections apart, and here is the shell's half. What is about voice reads `voice_people`; what is about the room on
//! screen draws from `view_feed`, since the calls' feed names people by ids that repeat between rooms. In the rail and
//! for alerts the call's room is one of the background rooms (`lite.rs`), on the connection it already has.
use std::rc::Rc;

use gpui::{Context, InteractiveElement, ParentElement, Role, StatefulInteractiveElement, Styled, div, px, rgb};
use pf_core::jam::state::JamEvent;
use pf_core::jam::together::TogetherEvent;
use pf_core::{Apart, Command, Event, PeopleVm, Phase, RoomUrl, RoomVm};
use tokio::sync::watch;

use super::call_model::{CallFeed, Status, call_screen, my_channel, my_company};
use super::phase::{forgets_room, in_voice, problem_text};
use super::{Pane, Shell, pal};
use crate::rooms::room_id;
use crate::widgets::{icon, tokens as t};

pub(super) struct VoiceRoom {
    /// The core's word on it; read through `Shell::apart_sync`.
    now: watch::Receiver<Option<Apart>>,
    held: Option<Held>,
    /// The address of the room we were in a call in as we asked for another.
    from: Option<String>,
    /// The feed for a room that isn't the call's: nobody talks, no links.
    quiet: CallFeed,
}

struct Held {
    apart: Apart,
    address: String,
    people: Rc<PeopleVm>,
}

impl VoiceRoom {
    pub fn new(now: watch::Receiver<Option<Apart>>) -> Self {
        Self {
            now,
            held: None,
            from: None,
            quiet: CallFeed::default(),
        }
    }
}

/// The rail's mark on the room your call is in: the corner above the mentions' one.
pub(super) fn call_mark() -> gpui::Div {
    let p = pal();
    div()
        .absolute()
        .right(gpui::rems(-4. / 16.))
        .top(gpui::rems(-4. / 16.))
        .size(gpui::rems(20. / 16.))
        .rounded_full()
        .border_2()
        .border_color(rgb(p.deep))
        .bg(rgb(p.positive))
        .flex()
        .items_center()
        .justify_center()
        .child(icon("volume-2", 12., rgb(p.bg)))
}

/// A room's label in the rail, saying so when your call is there.
pub(super) fn with_call(call: bool, label: String) -> String {
    if call {
        format!("{label}, your call is here")
    } else {
        label
    }
}

impl Shell {
    /// Whether your call is in this saved room, on screen or not.
    pub(super) fn call_in(&self, address: &str) -> bool {
        let at = self.apart_key().or_else(|| {
            let here = self.current.as_deref().filter(|_| in_voice(&self.people));
            here.map(room_id)
        });
        at.is_some_and(|k| k == room_id(address))
    }

    pub(super) fn start_voice_room(cx: &mut Context<Self>, mut now: watch::Receiver<Option<Apart>>) {
        cx.spawn(async move |this, cx| {
            while now.changed().await.is_ok() {
                now.borrow_and_update();
                if this.update(cx, Self::apart_sync).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// The call is in a room that isn't on screen.
    pub(super) fn call_apart(&self) -> bool {
        self.voice_room.held.is_some()
    }

    /// That room as the rail and the background sessions name it.
    pub(super) fn apart_key(&self) -> Option<String> {
        self.voice_room.held.as_ref().map(|h| room_id(&h.address))
    }

    /// The call's room is joined again as whoever is signed in now.
    pub(super) fn apart_reidentify(&self) {
        if let Some(h) = &self.voice_room.held {
            let key = self.saved.key_for(&h.apart.url.0);
            let _ = h.apart.commands.send(pf_core::Command::Reidentify { key }); // gone with the call
        }
    }

    /// The roster of the room our call is in.
    pub(super) fn voice_people(&self) -> &Rc<PeopleVm> {
        self.voice_room.held.as_ref().map_or(&self.people, |h| &h.people)
    }

    /// The calls' feed for the room on screen.
    pub(super) fn view_feed(&self) -> &CallFeed {
        if self.call_apart() {
            &self.voice_room.quiet
        } else {
            &self.voice_ui.feed
        }
    }

    /// A view model of a room we already left the screen of.
    pub(super) fn other_room(&self, room: Option<&RoomUrl>) -> bool {
        (room.zip(self.current_url.as_ref())).is_some_and(|(r, here)| r.0 != *here)
    }

    /// Takes in where the call is now. The view models and this come on their own watches, so whatever reads them asks
    /// first instead of trusting the order.
    pub(super) fn apart_sync(&mut self, cx: &mut Context<Self>) {
        let now = self.voice_room.now.borrow().clone();
        let now = now.filter(|a| self.other_room(Some(&a.url)));
        match (&self.voice_room.held, &now) {
            (None, None) => return,
            (Some(h), Some(a)) if h.apart.commands.same_channel(&a.commands) => return,
            _ => {}
        }
        if let Some(h) = self.voice_room.held.take() {
            self.apart_over(&h, cx);
        }
        if let Some(a) = now {
            self.apart_begins(a, cx);
        }
        cx.notify();
    }

    fn apart_begins(&mut self, apart: Apart, cx: &mut Context<Self>) {
        let address = (self.voice_room.from.take()).unwrap_or_else(|| self.address_of(&apart.url));
        let people = Rc::new(apart.people.borrow().clone());
        if self.people.room == people.room {
            let was = self.people.clone();
            self.voice_rosters(&was, &people);
        }
        let mut roster = apart.people.clone();
        let mut room = apart.room.clone();
        let (at, at2) = (apart.commands.clone(), apart.commands.clone());
        self.lite_adopt(&room_id(&address), &address, &apart, cx);
        self.voice_room.held = Some(Held { apart, address, people });
        cx.spawn(async move |this, cx| {
            while roster.changed().await.is_ok() {
                let v = roster.borrow_and_update().clone();
                let ours = this.update(cx, |s, cx| {
                    let ours = (s.voice_room.held.as_mut()).filter(|h| h.apart.commands.same_channel(&at));
                    let Some(h) = ours else { return false };
                    let v = Rc::new(v);
                    let was = std::mem::replace(&mut h.people, v.clone());
                    s.voice_rosters(&was, &v);
                    cx.notify();
                    true
                });
                if !matches!(ours, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
        // its name, picture and "Reconnecting…"
        cx.spawn(async move |this, cx| {
            while room.changed().await.is_ok() {
                let (name, pic) = {
                    let v = room.borrow_and_update();
                    (v.name.clone(), v.pic.clone())
                };
                let ours = this.update(cx, |s, cx| {
                    let ours = (s.voice_room.held.as_ref()).filter(|h| h.apart.commands.same_channel(&at2));
                    let Some(address) = ours.map(|h| h.address.clone()) else {
                        return false;
                    };
                    s.keep_look(&address, name.as_deref(), pic.as_deref());
                    cx.notify();
                    true
                });
                if !matches!(ours, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    /// The room is on screen again, or the call left it: over, moved to the room on screen, or the room threw us out.
    fn apart_over(&mut self, h: &Held, cx: &mut Context<Self>) {
        let key = room_id(&h.address);
        self.lite_let_go(&key);
        if !self.other_room(Some(&h.apart.url)) {
            return;
        }
        // through "nobody": the two rooms' ids and channel names say nothing about each other
        let nobody = PeopleVm::default();
        self.voice_rosters(&h.people, &nobody);
        let people = self.people.clone();
        self.voice_rosters(&nobody, &people);
        let feed = &mut self.voice_ui.feed;
        feed.speaking.clear();
        feed.links.clear();
        feed.levels.clear();
        feed.instruments.clear();
        let phase = h.apart.room.borrow().phase.clone();
        if let Phase::Removed(p) | Phase::Failed(p) = &phase {
            self.notice = Some(format!("{}: {}", self.saved.title(&h.address), p.message));
            self.lite.refused.insert(key);
            self.forget_deleted(&phase, &h.address);
        }
        self.lite_sync(cx);
    }

    /// A room the server deleted is forgotten here too (#772).
    fn forget_deleted(&mut self, phase: &Phase, address: &str) {
        if forgets_room(phase) {
            if let Err(e) = self.saved.forget(address) {
                self.not_saved("your rooms", &e);
            }
            self.acct.forgot(address); // else the account's list brings it back
        }
    }

    /// What our voice roster's change does, whichever room it is of: the knock or the door, the mixer's channel, and
    /// sharing ends when we are out of voice.
    pub(super) fn voice_rosters(&mut self, was: &PeopleVm, now: &PeopleVm) {
        self.voice_roster(was, now);
        if my_channel(was).is_some() && my_channel(was) != my_channel(now) {
            let _ = self.mixer.commands.send(pf_core::MixerCommand::LeftChannel);
        }
        let company = my_company(now);
        if company != my_company(was) {
            let _ = self.mixer.commands.send(pf_core::MixerCommand::InChannel(company));
        }
        if in_voice(was) && !in_voice(now) {
            self.left_voice();
        }
    }

    /// One room's event, never handled as another's.
    pub(super) fn room_event(&mut self, room: Option<&RoomUrl>, e: Event, cx: &mut Context<Self>) {
        self.apart_sync(cx);
        // to the clipboard, named by the room that answered: it may be off screen by now
        let e = match e {
            Event::InviteLink(link) => return self.invite_made(&self.event_address(room), Ok(link), cx),
            Event::InviteRefused(why) => return self.invite_made(&self.event_address(room), Err(why), cx),
            Event::InviteAnswer { who, error } => {
                let session = room_id(&self.event_address(room));
                return self.invite_answered(&session, &who, error.as_deref(), cx);
            }
            Event::Invited { from, room: to } => {
                return self.invited(&room_id(&self.event_address(room)), &from, &to, cx);
            }
            e => e,
        };
        // a transfer's answer names its transfer, and the click is the call's: whichever room says it
        let anywhere = matches!(
            &e,
            Event::Moved
                | Event::FileTicket { .. }
                | Event::FileRefused { .. }
                | Event::Jam(
                    JamEvent::Fetch { .. } | JamEvent::Upload { .. } | JamEvent::Together(TogetherEvent::Click(_))
                )
        );
        if anywhere || !self.other_room(room) {
            return self.event(e, cx);
        }
        let held = self.voice_room.held.as_ref().filter(|h| Some(&h.apart.url) == room);
        let Some((address, me)) = held.map(|h| (h.address.clone(), h.apart.room.borrow().me.clone())) else {
            return;
        };
        match e {
            Event::Notice(t) => {
                let t = format!("{}: {t}", self.saved.title(&address));
                self.announcer.say(&t);
                self.notice = Some(t);
            }
            Event::Key(k) => {
                if let Some(url) = room
                    && let Err(e) = self.saved.set_key(&url.0, &k)
                {
                    self.not_saved("a room's admin key", &e);
                }
            }
            Event::Ring { from, .. } => self.apart_ring(&room_id(&address), &from, cx),
            Event::Sound { from, url, .. } => self.friend_sound(me.as_ref(), &from, url, cx),
            // the rest is for a room you look at, as with every background room
            _ => {}
        }
        cx.notify();
    }

    fn event_address(&self, room: Option<&RoomUrl>) -> String {
        let here = || self.current.clone().unwrap_or_default();
        room.filter(|r| self.other_room(Some(r)))
            .map_or_else(here, |r| self.address_of(r))
    }

    /// The address a room was saved under, else its name in the URL.
    fn address_of(&self, url: &RoomUrl) -> String {
        let saved = (self.saved.rooms.iter()).find(|r| crate::rooms::room_url(&self.server, &r.address) == *url);
        saved.map_or_else(|| url.0.clone(), |r| r.address.clone())
    }

    /// Before another room is asked for: the song here closes (its edits still go), and what named people or messages of
    /// this room goes. True when it is the call's own room, back on screen.
    pub(super) fn leaving_view(&mut self, to: &RoomUrl, cx: &mut Context<Self>) -> bool {
        if !self.other_room(Some(to)) {
            return false;
        }
        self.apart_sync(cx);
        self.voice_ui.forget_people();
        if self.jam.read(cx).open_id().is_some() {
            self.jam.update(cx, |j, _| j.close_song());
        }
        if self.call_apart() {
            return self.voice_room.held.as_ref().is_some_and(|h| h.apart.url == *to);
        }
        if self.me_in_voice().is_some() {
            self.voice_room.from = self.current.clone();
        }
        false
    }

    /// The call's room back on screen, at once and whole: its connection never went, so nothing of the room we leave
    /// stays to be clicked with ids that mean something else there.
    pub(super) fn show_apart(&mut self, address: &str, cx: &mut Context<Self>) {
        let Some(a) = self.voice_room.held.as_ref().map(|h| h.apart.clone()) else {
            return;
        };
        self.switching = None;
        self.current = Some(address.to_string());
        (self.confirm, self.menu, self.modal, self.renaming) = (None, None, None, None);
        (self.reply, self.editing) = (None, None);
        self.close_card(cx);
        let mut room = a.room.borrow().clone();
        room.call = self.room.call.clone(); // the call's settings and mute as shown
        let (people, chat) = (a.people.borrow().clone(), a.chat.borrow().clone());
        self.people = self.voice_people().clone();
        self.apart_sync(cx); // current_url is the call's room now: no longer apart
        self.set_room(room, cx);
        self.set_people(people, cx);
        self.set_chat(&chat, cx);
    }

    /// The voice panel's click: the call's room, showing the call.
    fn open_voice_room(&mut self, cx: &mut Context<Self>) {
        let then = |s: &mut Self, cx: &mut Context<Self>| {
            s.back_to_voice(cx);
            s.voice_ui.show_chat = false;
            s.pane = Pane::Chat;
            s.phone.show_call();
        };
        self.unless_busy(None, "Switch", then, cx);
    }

    pub(super) fn back_to_voice(&mut self, cx: &mut Context<Self>) {
        let Some(h) = &self.voice_room.held else { return };
        let address = h.address.clone();
        let mine = h.people.members.iter().find(|p| p.is_me).map(|p| p.name.clone());
        let name = mine.unwrap_or_else(|| self.saved.name.clone());
        let password = self.saved.find(&address).map_or_default(|r| r.password.clone());
        self.join(&name, &address, &password, false, cx);
    }

    /// The room on screen refused us or threw us out during a call elsewhere: back to the call, saying why.
    pub(super) fn lost_view(&mut self, v: &RoomVm, cx: &mut Context<Self>) {
        let (Phase::Failed(p) | Phase::Removed(p)) = &v.phase else {
            return;
        };
        let was = (self.joining.take().map(|j| j.address)).or_else(|| self.current.clone());
        let address = was.unwrap_or_default();
        let why = format!("{}: {}", self.saved.title(&address), problem_text(&address, p));
        if matches!(v.phase, Phase::Removed(_)) {
            self.lite.refused.insert(room_id(&address));
        }
        self.forget_deleted(&v.phase, &address);
        self.riff_drop_recording();
        self.back_to_voice(cx);
        self.announcer.say(&why);
        self.notice = Some(why);
    }

    /// The voice panel's first line and where the call is; in another room it is a button back there.
    pub(super) fn render_voice_where(&self, channel: &str, cx: &mut Context<Self>) -> gpui::AnyElement {
        use gpui::IntoElement as _;
        let p = pal();
        let held = self.voice_room.held.as_ref();
        let title = held.map(|h| self.saved.title(&h.address));
        let up = held.is_none_or(|h| h.apart.room.borrow().phase == Phase::Joined);
        // today's: "Connecting…" until every call in the channel is up
        let calls = call_screen(self.voice_people(), &self.voice_ui.feed).map(|s| s.status);
        let (state, color) = match (up, calls) {
            (false, _) => ("Reconnecting…", p.voice_wait()),
            (true, Some(s @ Status::Connecting)) => (s.text(), p.voice_wait()),
            _ => (Status::Connected.text(), p.voice_ok()),
        };
        let room = (self.current.as_deref()).map_or_else(String::new, |r| self.saved.title(r));
        let at = format!("{} / {}", self.voice_name(channel), title.clone().unwrap_or(room));
        let lines = div()
            .flex()
            .items_center()
            .gap_1()
            .child(
                div()
                    .flex_none()
                    .ml(t::u(2.))
                    .mr(t::u(4.))
                    .child(icon("signal", 18., rgb(p.voice_ok()))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .id("voice-state")
                            .role(Role::Status)
                            .text_color(rgb(color))
                            .text_size(t::FS_MD)
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .truncate()
                            .aria_label(state)
                            .child(state),
                    )
                    .child(div().text_size(t::FS_SM).text_color(rgb(p.text_2)).truncate().child(at)),
            );
        let Some(title) = title else {
            return lines.into_any_element();
        };
        crate::widgets::button::face_btn("voice-room", format!("Back to {title}, where your call is"), false)
            .debug_selector(|| "voice-room".into())
            .tooltip(crate::widgets::tooltip::tip(format!("Back to {title}")))
            // its face, as wide as the panel and as high as its two lines
            .w_full()
            .h_auto()
            .child(lines.flex_1().min_w(px(0.)))
            .on_click(cx.listener(|s, _, _, cx| s.open_voice_room(cx)))
            .into_any_element()
    }

    /// The songs of the call's room, which names a song's jam voice.
    pub(super) fn voice_songs(&self) -> watch::Receiver<pf_core::jam::vm::JamVm> {
        (self.voice_room.held.as_ref()).map_or_else(|| self.jam_vm.clone(), |h| h.apart.jam.clone())
    }

    fn friend_sound(
        &mut self,
        me: Option<&pf_proto::MemberId>,
        from: &pf_proto::MemberId,
        url: String,
        cx: &mut Context<Self>,
    ) {
        let on = self.notify_ui.core.switch(pf_core::notify::Switch::BoardSound);
        if super::player::board_sound_plays(me, from, on) {
            self.board_play(url, cx);
        }
    }

    /// Leave room: during a call elsewhere that is back to the call.
    pub(super) fn leave_view(&mut self, cx: &mut Context<Self>) {
        self.chat_note = None;
        self.send_command(Command::Leave);
        self.back_to_voice(cx);
        cx.notify();
    }
}

#[cfg(test)]
#[path = "voice_room_tests.rs"]
mod tests;
