//! Saved rooms kept connected in the background (#543, `rooms-live.ts`): every saved room but the one on screen gets a lite
//! `Store` session (no voice, no history past what the room sends a lite join). Its unread feeds the rail's pill and
//! @mention count, and its messages, DMs and rings make a toast, the message sound and a flash at that room's own
//! levels and mutes; a toast's click switches to the room.
use std::collections::{BTreeMap, BTreeSet};

use gpui::Context;
use pf_core::notify::{Switch, Target, body_of};
use pf_core::{AlertIn, ChatVm, Command, Core, Event, JoinRequest, Level, Phase, alert_of};
use pf_proto::MemberId;
use tokio::sync::{mpsc, watch};

use super::people::now_ms;
use super::{Shell, join_request};
use crate::rooms::room_id;

/// Rooms kept live besides the one on screen (connect.ts keeps 10 rooms).
const LIVE_MAX: usize = 9;
/// One message sound a second at most.
const PING_GAP_MS: u64 = 1000;
/// One toast per channel or conversation per 3 s.
const TOAST_GAP_MS: u64 = 3000;

/// One saved room's lite session.
struct Session {
    epoch: u64,
    address: String,
    commands: mpsc::UnboundedSender<Command>,
    people: watch::Receiver<pf_core::PeopleVm>,
    room: watch::Receiver<pf_core::RoomVm>,
    /// What the Store hands to the platform's calls and files: nothing reads them here, and they must stay open.
    _hold: Box<dyn std::any::Any>,
    /// (channel, unread, mentions) as the room's chat last said.
    channels: Vec<(String, u32, u32)>,
    primed: bool,
    newest: BTreeMap<String, u64>,
    dm_newest: BTreeMap<MemberId, u64>,
}

/// The background rooms.
pub(super) struct LiteUi {
    make: Box<dyn Fn() -> Core>,
    sessions: BTreeMap<String, Session>,
    /// A room that refused a lite join (a changed password, a ban, a name taken): left alone until a restart.
    pub(super) refused: BTreeSet<String>,
    epoch: u64,
    ping_at: u64,
    toast_at: BTreeMap<String, u64>,
}

impl LiteUi {
    pub fn new(make: Box<dyn Fn() -> Core>) -> Self {
        Self {
            make,
            sessions: BTreeMap::new(),
            refused: BTreeSet::new(),
            epoch: 0,
            ping_at: 0,
            toast_at: BTreeMap::new(),
        }
    }
}

/// Which rooms should be live: every saved one but `here`, newest first, never one that refused, at most [`LIVE_MAX`];
/// none until we're in a room.
fn wanted(saved: &[String], here: Option<&str>, refused: &BTreeSet<String>) -> Vec<String> {
    let Some(here) = here else { return Vec::new() };
    saved
        .iter()
        .map(|a| room_id(a))
        .filter(|a| a != here && !refused.contains(a))
        .take(LIVE_MAX)
        .collect()
}

impl Shell {
    /// Opens the lite sessions that are missing and closes those that are not wanted (after each room change).
    pub(super) fn lite_sync(&mut self, cx: &mut Context<Self>) {
        self.apart_sync(cx);
        // the call's room has its own connection
        let apart = self.apart_key();
        let here = self.current.as_deref().map(room_id).filter(|_| self.entered);
        let saved: Vec<String> = self.saved.rooms.iter().map(|r| r.address.clone()).collect();
        let mut want = if self.saved.name.is_empty() {
            Vec::new()
        } else {
            wanted(&saved, here.as_deref(), &self.lite.refused)
        };
        want.retain(|k| Some(k) != apart.as_ref());
        let gone: Vec<String> = self
            .lite
            .sessions
            .keys()
            .filter(|k| !want.contains(k) && Some(*k) != apart.as_ref())
            .cloned()
            .collect();
        for k in gone {
            if let Some(s) = self.lite.sessions.remove(&k) {
                let _ = s.commands.send(Command::Leave);
            }
        }
        for key in want {
            if !self.lite.sessions.contains_key(&key) {
                self.lite_open(&key, cx);
            }
        }
    }

    /// Joins the background rooms again, as whoever is signed in now.
    pub(super) fn lite_restart(&mut self, cx: &mut Context<Self>) {
        let apart = self.apart_key();
        for (k, s) in std::mem::take(&mut self.lite.sessions) {
            if Some(&k) == apart.as_ref() {
                self.lite.sessions.insert(k, s);
            } else {
                let _ = s.commands.send(Command::Leave);
            }
        }
        self.lite_sync(cx);
    }

    /// Each background room's roster, for the inbox.
    pub(super) fn lite_people(&self) -> Vec<(String, pf_core::PeopleVm)> {
        (self.lite.sessions.iter())
            .map(|(k, s)| (k.clone(), s.people.borrow().clone()))
            .collect()
    }

    /// Each background room as it is now.
    pub(super) fn lite_rooms(&self) -> Vec<(String, pf_core::RoomVm, pf_core::PeopleVm)> {
        (self.lite.sessions.iter())
            .map(|(k, s)| (k.clone(), s.room.borrow().clone(), s.people.borrow().clone()))
            .collect()
    }

    /// Whether a background room makes invite links.
    pub(super) fn lite_links(&self, session: &str) -> bool {
        let s = self.lite.sessions.get(session).map(|s| s.room.borrow());
        s.is_some_and(|r| r.phase == Phase::Joined && r.links)
    }

    pub(super) fn lite_send(&self, session: &str, c: Command) {
        if let Some(s) = self.lite.sessions.get(session) {
            // gone with the app closing
            let _ = s.commands.send(c);
        }
    }

    fn lite_open(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(r) = self.saved.find(key).cloned() else { return };
        let mut req: JoinRequest = join_request(
            &self.server,
            &self.saved,
            &self.saved.name,
            &r.address,
            &r.password,
            true,
        );
        req.lite = Some(BTreeMap::new());
        let Core {
            commands,
            room,
            chat,
            people,
            events,
            calls,
            files,
            jam,
        } = (self.lite.make)();
        tracing::info!("lite: keeping {key} live");
        let _ = commands.send(Command::Join(Box::new(req)));
        let epoch = self.lite_add(
            key,
            r.address,
            commands,
            (people, room.clone()),
            chat,
            Box::new((calls, files, jam)),
            cx,
        );
        let (k2, k3) = (key.to_string(), key.to_string());
        let (mut room, address) = (room, key.to_string());
        cx.spawn(async move |this, cx| {
            while room.changed().await.is_ok() {
                let (phase, name, pic) = {
                    let v = room.borrow_and_update();
                    (v.phase.clone(), v.name.clone(), v.pic.clone())
                };
                if phase == Phase::Joined {
                    this.update(cx, |s, cx| {
                        s.keep_look(&address, name.as_deref(), pic.as_deref());
                        cx.notify();
                    })
                    .ok();
                }
                tracing::info!("lite {k2}: {phase:?}");
                if matches!(phase, Phase::Failed(_) | Phase::Removed(_)) {
                    this.update(cx, |s, cx| s.lite_refused(&k2, epoch, cx)).ok();
                    break;
                }
            }
        })
        .detach();
        let mut events = events;
        cx.spawn(async move |this, cx| {
            while let Some(e) = events.recv().await {
                let alive = match e {
                    Event::Ring { from, .. } => this.update(cx, |s, cx| s.lite_ring(&k3, epoch, &from, cx)),
                    Event::InviteLink(link) => this.update(cx, |s, cx| s.invite_made(&k3, Ok(link), cx)),
                    Event::InviteRefused(why) => this.update(cx, |s, cx| s.invite_made(&k3, Err(why), cx)),
                    Event::InviteAnswer { who, error } => {
                        this.update(cx, |s, cx| s.invite_answered(&k3, &who, error.as_deref(), cx))
                    }
                    Event::Invited { from, room } => this.update(cx, |s, cx| s.invited(&k3, &from, &room, cx)),
                    _ => Ok(()),
                };
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// A background room's session: its unread, alerts and conversations from here on. Its epoch.
    #[allow(clippy::too_many_arguments)] // one session's parts
    fn lite_add(
        &mut self,
        key: &str,
        address: String,
        commands: mpsc::UnboundedSender<Command>,
        (people, room): (watch::Receiver<pf_core::PeopleVm>, watch::Receiver<pf_core::RoomVm>),
        mut chat: watch::Receiver<ChatVm>,
        hold: Box<dyn std::any::Any>,
        cx: &mut Context<Self>,
    ) -> u64 {
        self.lite.epoch += 1;
        let epoch = self.lite.epoch;
        self.lite.sessions.insert(
            key.to_string(),
            Session {
                epoch,
                address,
                commands,
                people: people.clone(),
                room,
                _hold: hold,
                channels: Vec::new(),
                primed: false,
                newest: BTreeMap::new(),
                dm_newest: BTreeMap::new(),
            },
        );
        // someone turning up in a background room gets what was waiting for them
        let mut roster = people;
        cx.spawn(async move |this, cx| {
            while roster.changed().await.is_ok() {
                roster.borrow_and_update();
                if this.update(cx, super::Shell::inbox_flush).is_err() {
                    break;
                }
            }
        })
        .detach();
        let key = key.to_string();
        cx.spawn(async move |this, cx| {
            while chat.changed().await.is_ok() {
                let v = chat.borrow_and_update().clone();
                let alive = this.update(cx, |s, cx| s.lite_chat(&key, epoch, &v, cx));
                if !alive.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
        epoch
    }

    /// The call's room goes to the background on the connection it has (#484): what we have seen of it is no news.
    pub(super) fn lite_adopt(&mut self, key: &str, address: &str, a: &pf_core::Apart, cx: &mut Context<Self>) {
        let mut chat = a.chat.clone();
        let seen = chat.borrow_and_update().clone();
        let (commands, vms) = (a.commands.clone(), (a.people.clone(), a.room.clone()));
        let epoch = self.lite_add(key, address.to_string(), commands, vms, chat, Box::new(()), cx);
        self.lite_chat(key, epoch, &seen, cx);
    }

    /// The call's room is no background room any more; its connection isn't ours to close.
    pub(super) fn lite_let_go(&mut self, key: &str) {
        self.lite.sessions.remove(key);
    }

    pub(super) fn apart_ring(&mut self, key: &str, from: &MemberId, cx: &mut Context<Self>) {
        if let Some(epoch) = self.lite.sessions.get(key).map(|s| s.epoch) {
            self.lite_ring(key, epoch, from, cx);
        }
    }

    /// A refused room goes back to being a plain saved room.
    fn lite_refused(&mut self, key: &str, epoch: u64, cx: &mut Context<Self>) {
        if self.lite.sessions.get(key).is_some_and(|s| s.epoch == epoch) {
            self.lite.sessions.remove(key);
            self.lite.refused.insert(key.to_string());
            cx.notify();
        }
    }

    /// One of the room's chats changed: its unread for the rail, and alerts for what is new in it.
    fn lite_chat(&mut self, key: &str, epoch: u64, chat: &ChatVm, cx: &mut Context<Self>) -> bool {
        let Some(s) = self.lite.sessions.get(key).filter(|s| s.epoch == epoch) else {
            return false;
        };
        let (people, mut dms) = (s.people.borrow().clone(), chat.dms.clone());
        self.inbox_take(key, &people, &mut dms, cx);
        self.dms_changed();
        let Some(s) = self.lite.sessions.get_mut(key).filter(|s| s.epoch == epoch) else {
            return false;
        };
        // song chats too, for the rail's count; only channels are alerted below
        s.channels = (chat.channels.iter().chain(&chat.songs))
            .map(|c| (c.name.clone(), c.unread, c.mentions))
            .collect();
        tracing::info!(
            "lite {key}: chat with {} channels, {} unread",
            chat.channels.len(),
            chat.channels.iter().map(|c| c.unread).sum::<u32>()
        );
        let prime = !s.primed;
        s.primed |= !chat.channels.is_empty();
        let mut fresh = Vec::new(); // (dm, channel or DM's key, the message)
        for c in &chat.channels {
            // a renamed channel's alerted-up-to goes with it, or its whole history would be news
            if let Some(was) = &c.was
                && !s.newest.contains_key(&c.name)
                && let Some(t) = was.lines().rev().find_map(|n| s.newest.remove(n))
            {
                s.newest.insert(c.name.clone(), t);
            }
            let last = s.newest.entry(c.name.clone()).or_default();
            let since = *last;
            *last = c.messages.iter().map(|m| m.ts.0).max().unwrap_or(since).max(since);
            fresh.extend(
                c.messages
                    .iter()
                    .filter(|m| m.ts.0 > since && !m.mine)
                    .map(|m| (false, c.name.clone(), m)),
            );
        }
        for d in &dms {
            let last = s.dm_newest.entry(d.with.clone()).or_default();
            let since = *last;
            *last = d.messages.iter().map(|m| m.ts.0).max().unwrap_or(since).max(since);
            fresh.extend(
                d.messages
                    .iter()
                    .filter(|m| m.ts.0 > since && !m.mine)
                    .map(|m| (true, d.with.0.to_string(), m)),
            );
        }
        if !prime {
            let address = s.address.clone();
            for (dm, c, m) in fresh {
                let (title, tag) = if dm {
                    (
                        format!("{} in {address} (direct message)", m.name),
                        format!("{key}:dm-{c}"),
                    )
                } else {
                    (format!("{} in {address} · #{c}", m.name), format!("{key}:{c}"))
                };
                self.lite_alert(
                    key,
                    &address,
                    if dm { "" } else { &c },
                    dm,
                    m.mentions_me,
                    &title,
                    &body_of(&m.text),
                    &tag,
                    cx,
                );
            }
        }
        self.inbox_flush(cx);
        true
    }

    fn lite_ring(&mut self, key: &str, epoch: u64, from: &MemberId, cx: &mut Context<Self>) {
        let Some(s) = self.lite.sessions.get(key).filter(|s| s.epoch == epoch) else {
            return;
        };
        let address = s.address.clone();
        let name = s
            .people
            .borrow()
            .members
            .iter()
            .find(|m| &m.id == from)
            .map_or_else(|| "A friend".to_string(), |m| m.name.clone());
        let tag = format!("{key}:ring");
        self.lite_alert(
            key,
            &address,
            "",
            true,
            true,
            &format!("{name} is ringing you"),
            &format!("Join them in {address}"),
            &tag,
            cx,
        );
    }

    /// What one message in a background room does, at that room's levels and mutes (`alertOf`).
    #[allow(clippy::too_many_arguments)] // one alert's parts
    fn lite_alert(
        &mut self,
        key: &str,
        address: &str,
        channel: &str,
        dm: bool,
        mention: bool,
        title: &str,
        body: &str,
        tag: &str,
        cx: &mut Context<Self>,
    ) {
        self.notify_view(cx);
        let now = now_ms();
        let url = crate::rooms::room_url(&self.server, key).0;
        let n = &self.notify_ui.core;
        let a = alert_of(AlertIn {
            level: if dm { Level::All } else { n.level_of(&url, channel) },
            mention,
            dm,
            away: n.view.away,
            here: false,
            dnd: n.dnd,
            deafened: n.deafened,
            sound: n.switch(Switch::MessageSound),
            toast: n.switch(Switch::Toast),
            flash: n.switch(Switch::Flash),
            muted: !dm && n.muted(&url, Some(channel), now).is_some(),
        });
        if a.sound && now.saturating_sub(self.lite.ping_at) >= PING_GAP_MS {
            self.lite.ping_at = now;
            self.message_sound();
        }
        let fresh = now.saturating_sub(self.lite.toast_at.get(tag).copied().unwrap_or(0)) >= TOAST_GAP_MS;
        if a.notify && fresh {
            self.lite.toast_at.insert(tag.to_string(), now);
            let to = if dm || channel.is_empty() {
                Target::Room(address.to_string())
            } else {
                Target::RoomChannel(address.to_string(), channel.to_string())
            };
            self.notify_ui.remind(title, body, to);
        }
        if a.attention {
            self.paint_unread(true, cx);
        }
    }

    /// The rail's mark on a saved room that isn't on screen: (a pill, the @mentions and DMs to count).
    /// Channels set to Nothing or muted never show; a muted room shows nothing.
    pub(super) fn lite_pill(&self, address: &str) -> (bool, u32) {
        let key = room_id(address);
        let Some(s) = self.lite.sessions.get(&key) else {
            return (false, 0);
        };
        let url = crate::rooms::room_url(&self.server, &key).0;
        let (n, now) = (&self.notify_ui.core, now_ms());
        let (mut pill, mut count) = (false, 0); // DMs count on the inbox's button
        for (c, unread, mentions) in &s.channels {
            if n.level_of(&url, c) == Level::Nothing || n.muted(&url, Some(c), now).is_some() {
                continue;
            }
            pill |= *unread > 0;
            count += mentions;
        }
        (pill || count > 0, count)
    }

    /// Mark as read for a background room: every channel with unread.
    pub(super) fn lite_mark_read(&mut self, address: &str, cx: &mut Context<Self>) {
        if let Some(s) = self.lite.sessions.get_mut(&room_id(address)) {
            for (c, unread, _) in &mut s.channels {
                if *unread > 0 {
                    let _ = s.commands.send(Command::MarkRead { channel: c.clone() });
                }
            }
        }
        cx.notify();
    }

    /// Whether this saved room has a lite session (the rail's menu offers Mark as read).
    pub(super) fn lite_live(&self, address: &str) -> bool {
        self.lite.sessions.contains_key(&room_id(address))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_saved_room_but_this_one_is_live_up_to_nine() {
        let saved: Vec<String> = (0..12).map(|i| format!("room{i}")).collect();
        let none = BTreeSet::new();
        assert_eq!(wanted(&saved, None, &none).len(), 0);
        let w = wanted(&saved, Some("room1"), &none);
        assert_eq!(w.len(), LIVE_MAX);
        assert!(!w.contains(&"room1".to_string()));
        let refused: BTreeSet<String> = ["room0".to_string()].into();
        assert!(!wanted(&saved, Some("room1"), &refused).contains(&"room0".to_string()));
    }
}
