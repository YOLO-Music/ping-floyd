//! Notifications (parity.md "Notifications"; unread.ts, dms.ts, rooms-live.ts today): each channel's and room's level
//! and mute, Do Not Disturb, the User settings switches, the unread the sidebar, rail, badge and title show, and what
//! each new message does (`alert_of`). Headless and synchronous: the UI feeds it every `ChatVm` (the room on screen's
//! and each live saved room's), says where it looks with [`NotifyCommand::View`], and draws [`Notifier::vm`]. The
//! settings live in `Storage` under today's localStorage names (prefs.rs), so an account can sync them.
mod prefs;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use pf_proto::MemberId;

pub use prefs::{
    DND_FOR, InboxRow, MSG_FILE_MAX, MSG_SEC_MAX, MUTES, SoundKind, Switch, inbox_of, inbox_query, jam_alert_of,
    msg_sound_error, sound_kind, title_of,
};

use crate::{AlertIn, Badge, ChatVm, Command, Level, MessageVm, Storage, alert_of, badge_of};

/// A burst in one channel (or DM) is one notification (`toastAt`).
const TOAST_GAP_MS: u64 = 3000;
/// One message ping a second at most.
const PING_GAP_MS: u64 = 1000;

/// Where the user looks: the window's focus and what's on screen.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct View {
    /// The window isn't focused (or is hidden in the tray).
    pub away: bool,
    /// The room on screen (its URL).
    pub room: Option<String>,
    /// The text channel on screen there, if the chat is.
    pub channel: Option<String>,
    /// The open direct message, if one is.
    pub dm: Option<MemberId>,
}

/// What the UI asks of notifications.
#[derive(Debug, Clone, PartialEq)]
pub enum NotifyCommand {
    /// A channel's bell.
    SetLevel {
        url: String,
        channel: String,
        level: Level,
    },
    /// A room's default, for its channels without their own.
    SetRoomLevel {
        url: String,
        level: Level,
    },
    /// Mute a channel (or with `None` the room) for `ms` (0: until turned back on).
    Mute {
        url: String,
        channel: Option<String>,
        ms: u64,
    },
    Unmute {
        url: String,
        channel: Option<String>,
    },
    /// Do Not Disturb, until a time or until turned off.
    SetDnd {
        on: bool,
        until: Option<u64>,
    },
    SetSwitch(Switch, bool),
    SetSoundKind(SoundKind),
    /// User settings > Song chats.
    SetSongLevel(Level),
    View(View),
    /// Deafened: no message ping.
    SetDeafened(bool),
    /// The mentions inbox was opened: what's up to `ts` is no longer new.
    InboxSeen {
        url: String,
        ts: u64,
    },
    /// Stop following a room (a live one closed, or a room forgotten).
    Forget {
        url: String,
    },
}

/// What a notification's click opens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Channel(String),
    Dm(MemberId),
}

/// A desktop notification to show. `silent` when our own sound plays with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Toast {
    pub title: String,
    pub body: String,
    pub tag: String,
    /// The room it's in (its URL): a click switches there when it isn't the one on screen.
    pub room: String,
    pub target: Target,
    pub silent: bool,
}

/// What new messages do now: notifications, one message ping, one taskbar flash or Dock bounce.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Alerts {
    pub toasts: Vec<Toast>,
    pub sound: bool,
    pub attention: bool,
}

/// One channel's notification state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelNotifyVm {
    pub level: Level,
    /// The level is its own, not the room's default.
    pub own_level: bool,
    /// Muted (the room or the channel) until this time; 0: until turned back on.
    pub muted: Option<u64>,
    pub unread: u32,
    pub mentions: u32,
}

impl ChannelNotifyVm {
    /// Bold with its pill: a muted channel never looks unread (#744).
    #[must_use]
    pub fn looks_unread(&self) -> bool {
        self.unread > 0 && self.muted.is_none()
    }

    /// The @mention count beside it (a muted one shows none).
    #[must_use]
    pub fn badge(&self) -> u32 {
        if self.muted.is_some() { 0 } else { self.mentions }
    }
}

/// One room's notification state: its default, its mute, its rail pill and red count, its channels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoomNotifyVm {
    pub label: String,
    pub level: Level,
    pub muted: Option<u64>,
    /// The rail's pill: new messages in a channel not set to Nothing or muted.
    pub unread: bool,
    /// The rail's red count: unread @mentions there.
    pub mentions: u32,
    /// Unread DMs there.
    pub dms: u32,
    pub channels: BTreeMap<String, ChannelNotifyVm>,
}

/// What the UI draws for notifications.
#[derive(Debug, Clone, PartialEq)]
pub struct NotifyVm {
    pub dnd: bool,
    pub dnd_until: Option<u64>,
    pub switches: Vec<(Switch, bool)>,
    /// As stored; play it through [`sound_kind`] with whether the file is there.
    pub sound_kind: SoundKind,
    pub song_level: Level,
    /// The taskbar overlay / Dock badge (the room on screen, as today).
    pub badge: Badge,
    /// The window title's count: the room on screen's unread messages.
    pub title_count: u32,
    pub rooms: BTreeMap<String, RoomNotifyVm>,
}

impl NotifyVm {
    #[must_use]
    pub fn switch(&self, s: Switch) -> bool {
        self.switches.iter().any(|(k, on)| *k == s && *on)
    }
}

#[derive(Default)]
struct Track {
    label: String,
    /// Its first chat (the welcome's history) was taken in: only what comes after it alerts.
    primed: bool,
    newest: BTreeMap<String, u64>,
    dm_newest: BTreeMap<MemberId, u64>,
    /// (channel, unread, mentions) as the chat last said.
    unread: Vec<(String, u32, u32)>,
    dm_unread: u32,
}

/// The notifications model over the platform's settings.
pub struct Notifier<S> {
    st: S,
    rooms: BTreeMap<String, Track>,
    view: View,
    deafened: bool,
    ping_at: u64,
    toast_at: BTreeMap<String, u64>,
}

impl<S: Storage> Notifier<S> {
    pub fn new(st: S) -> Self {
        Self {
            st,
            rooms: BTreeMap::new(),
            view: View::default(),
            deafened: false,
            ping_at: 0,
            toast_at: BTreeMap::new(),
        }
    }

    pub fn apply(&mut self, c: NotifyCommand, now: u64) {
        let st = &self.st;
        match c {
            NotifyCommand::SetLevel { url, channel, level } => prefs::set_level(st, &url, &channel, level),
            NotifyCommand::SetRoomLevel { url, level } => st.set(&format!("notifyRoom:{url}"), level.key()),
            NotifyCommand::Mute { url, channel, ms } => {
                let until = if ms == 0 { 0 } else { now + ms };
                prefs::set_mute(st, &prefs::mute_key(&url, channel.as_deref()), Some(until), now);
            }
            NotifyCommand::Unmute { url, channel } => {
                prefs::set_mute(st, &prefs::mute_key(&url, channel.as_deref()), None, now);
            }
            NotifyCommand::SetDnd { on, until } => prefs::set_dnd(st, on, until),
            NotifyCommand::SetSwitch(s, on) => prefs::set_switch(st, s, on),
            NotifyCommand::SetSoundKind(k) => st.set("msgSoundKind", k.key()),
            NotifyCommand::SetSongLevel(l) => st.set("songLevel", l.key()),
            NotifyCommand::View(v) => self.view = v,
            NotifyCommand::SetDeafened(d) => self.deafened = d,
            NotifyCommand::InboxSeen { url, ts } => {
                if ts > self.inbox_since(&url) {
                    st.set(&format!("mentionsSeen:{url}"), &ts.to_string());
                }
            }
            NotifyCommand::Forget { url } => {
                self.rooms.remove(&url);
            }
        }
    }

    /// The level a channel follows: its own, else the room's default.
    pub fn level_of(&self, url: &str, channel: &str) -> Level {
        prefs::levels(&self.st, url)
            .get(channel)
            .copied()
            .unwrap_or_else(|| prefs::room_level(&self.st, url))
    }

    /// When the mentions inbox was last opened in this room: newer hits are lit.
    pub fn inbox_since(&self, url: &str) -> u64 {
        self.st
            .get(&format!("mentionsSeen:{url}"))
            .and_then(|v| v.parse().ok())
            .unwrap_or(0)
    }

    /// Takes in a room's latest chat: its unread counts, and what its new messages (from others, after the first chat
    /// it got) do. `label` names the room in another room's notifications ("Ann in jam · #general").
    pub fn feed(&mut self, url: &str, label: &str, chat: &ChatVm, now: u64) -> Alerts {
        let t = self.rooms.entry(url.to_owned()).or_default();
        label.clone_into(&mut t.label);
        t.unread = chat
            .channels
            .iter()
            .map(|c| (c.name.clone(), c.unread, c.mentions))
            .collect();
        t.dm_unread = chat.dms.iter().map(|d| d.unread).sum();
        if chat.channels.is_empty() {
            // left, or a new join on its way: its welcome primes again
            t.primed = false;
            t.newest.clear();
            t.dm_newest.clear();
        }
        let prime = !t.primed;
        t.primed |= !chat.channels.is_empty();
        let mut fresh: Vec<(Target, &MessageVm)> = Vec::new();
        for c in &chat.channels {
            let last = t.newest.entry(c.name.clone()).or_default();
            fresh.extend(news(&c.messages, last).map(|m| (Target::Channel(c.name.clone()), m)));
        }
        for d in &chat.dms {
            let last = t.dm_newest.entry(d.with.clone()).or_default();
            fresh.extend(news(&d.messages, last).map(|m| (Target::Dm(d.with.clone()), m)));
        }
        let mut out = Alerts::default();
        if prime {
            return out; // the welcome's history: counted, never announced (as a peek)
        }
        for (target, m) in fresh {
            self.raise(url, &target, m, now, &mut out);
        }
        out
    }

    fn raise(&mut self, url: &str, target: &Target, m: &MessageVm, now: u64, out: &mut Alerts) {
        let current = self.view.room.as_deref() == Some(url);
        let label = self.rooms.get(url).map_or_else(String::new, |t| t.label.clone());
        let (dm, channel, here) = match target {
            Target::Channel(c) => (false, c.as_str(), current && self.view.channel.as_deref() == Some(c)),
            Target::Dm(with) => (true, "", current && self.view.dm.as_ref() == Some(with)),
        };
        let (dnd, _) = prefs::dnd(&self.st, now);
        let a = alert_of(AlertIn {
            level: if dm { Level::All } else { self.level_of(url, channel) },
            mention: m.mentions_me,
            dm,
            away: self.view.away,
            here: here && !self.view.away,
            dnd,
            deafened: self.deafened,
            sound: prefs::switch_on(&self.st, Switch::MessageSound),
            toast: prefs::switch_on(&self.st, Switch::Toast),
            flash: prefs::switch_on(&self.st, Switch::Flash),
            muted: !dm && prefs::muted(&self.st, url, channel, now).is_some(),
        });
        if a.sound && now.saturating_sub(self.ping_at) >= PING_GAP_MS {
            self.ping_at = now;
            out.sound = true;
        }
        out.attention |= a.attention;
        let who = match target {
            Target::Dm(with) => with.0,
            Target::Channel(_) => 0,
        };
        let (title, tag) = match (dm, current) {
            (true, true) => (format!("{} (direct message)", m.name), format!("dm-{who}")),
            (false, true) => (format!("{} in #{channel}", m.name), format!("chat-{channel}")),
            (true, false) => (
                format!("{} in {label} (direct message)", m.name),
                format!("live-{url}-dm"),
            ),
            (false, false) => (
                format!("{} in {label} · #{channel}", m.name),
                format!("live-{url}-{channel}"),
            ),
        };
        if !a.notify || now.saturating_sub(self.toast_at.get(&tag).copied().unwrap_or(0)) < TOAST_GAP_MS {
            return;
        }
        self.toast_at.insert(tag.clone(), now);
        out.toasts.push(Toast {
            title,
            body: body_of(&m.text),
            tag,
            room: url.to_owned(),
            target: target.clone(),
            silent: a.sound,
        });
    }

    /// Everything the UI draws, as of `now` (mutes and Do Not Disturb end by time, checked when used).
    pub fn vm(&self, now: u64) -> NotifyVm {
        let st = &self.st;
        let (dnd, dnd_until) = prefs::dnd(st, now);
        let rooms = self
            .rooms
            .iter()
            .map(|(url, t)| (url.clone(), self.room_vm(url, t, now)))
            .collect::<BTreeMap<_, _>>();
        let here = self.view.room.as_ref().and_then(|u| Some((u, self.rooms.get(u)?)));
        let badge = here.map_or(Badge { count: 0, dot: false }, |(u, t)| {
            badge_of(
                t.unread.iter().map(|(c, n, m)| (c.as_str(), *n, *m)),
                |c| self.level_of(u, c),
                t.dm_unread,
                |c| prefs::muted(st, u, c, now).is_some(),
                prefs::switch_on(st, Switch::Badge),
            )
        });
        NotifyVm {
            dnd,
            dnd_until,
            switches: Switch::ALL.iter().map(|s| (*s, prefs::switch_on(st, *s))).collect(),
            sound_kind: sound_kind(st.get("msgSoundKind").as_deref(), true),
            song_level: prefs::song_level(st),
            badge,
            title_count: here.map_or(0, |(_, t)| t.unread.iter().map(|(_, n, _)| n).sum()),
            rooms,
        }
    }

    fn room_vm(&self, url: &str, t: &Track, now: u64) -> RoomNotifyVm {
        let st = &self.st;
        let own = prefs::levels(st, url);
        let level = prefs::room_level(st, url);
        let channels: BTreeMap<String, ChannelNotifyVm> = t
            .unread
            .iter()
            .map(|(c, n, m)| {
                let vm = ChannelNotifyVm {
                    level: own.get(c).copied().unwrap_or(level),
                    own_level: own.contains_key(c),
                    muted: prefs::muted(st, url, c, now),
                    unread: *n,
                    mentions: *m,
                };
                (c.clone(), vm)
            })
            .collect();
        let counted = || {
            channels
                .values()
                .filter(|c| c.level != Level::Nothing && c.muted.is_none())
        };
        RoomNotifyVm {
            label: t.label.clone(),
            level,
            muted: prefs::mute_of(st, &prefs::mute_key(url, None), now),
            unread: counted().any(|c| c.unread > 0),
            mentions: counted().map(|c| c.mentions).sum(),
            dms: t.dm_unread,
            channels,
        }
    }
}

/// Messages from others newer than `last` (which moves to the newest seen).
fn news<'a>(messages: &'a [MessageVm], last: &mut u64) -> impl Iterator<Item = &'a MessageVm> {
    let since = *last;
    *last = messages.iter().map(|m| m.ts.0).max().unwrap_or(since).max(since);
    messages.iter().filter(move |m| m.ts.0 > since && !m.mine)
}

/// A notification's text: the message without its file tag, at most 200 characters.
fn body_of(text: &str) -> String {
    let t = match text.rsplit_once("[file:") {
        Some((head, tag)) if tag.ends_with(']') => head.trim_end(),
        _ => text,
    };
    t.chars().take(200).collect()
}

/// Mark as read for a whole room (Shift+Esc, the room's menu): every channel and DM with unread.
#[must_use]
pub fn read_all(chat: &ChatVm) -> Vec<Command> {
    let channels = chat
        .channels
        .iter()
        .filter(|c| c.unread > 0)
        .map(|c| Command::MarkRead {
            channel: c.name.clone(),
        });
    let dms = chat
        .dms
        .iter()
        .filter(|d| d.unread > 0)
        .map(|d| Command::ReadDm { with: d.with.clone() });
    channels.chain(dms).collect()
}
