//! Notifications (parity.md "Notifications"; unread.ts and alerts.ts today): each channel's and room's level and mute,
//! the User settings switches, the badge and title count, and what each new message does (`alert_of`). Headless and
//! synchronous: the UI feeds it every `ChatVm`, sets where it looks in [`Notifier::view`], and draws [`Notifier::vm`].
//! The settings live in `Storage` under today's localStorage names, so an account can sync them.
mod rename;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use pf_proto::{JAM_VOICE_GAP_MS, MemberId, SearchHit};

use crate::jam::alerts::{JamAlert, JamAlertKind};
use crate::{AlertIn, Badge, ChatVm, Command, Level, MessageVm, Storage, alert_of, badge_of, mentions, mute_on};

/// A burst in one channel (or DM) is one notification (`toastAt`).
const TOAST_GAP_MS: u64 = 3000;
/// One message ping a second at most.
const PING_GAP_MS: u64 = 1000;

impl Level {
    pub const ALL: [Level; 3] = [Level::All, Level::Mentions, Level::Nothing];

    /// The stored value (`LEVELS` today).
    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Level::All => "all",
            Level::Mentions => "mentions",
            Level::Nothing => "none",
        }
    }

    #[must_use]
    pub fn parse(s: &str) -> Option<Level> {
        Self::ALL.into_iter().find(|l| l.key() == s)
    }

    /// Its segment's words.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Level::All => "All",
            Level::Mentions => "Only @mentions",
            Level::Nothing => "Nothing",
        }
    }
}

/// A User settings > Notifications switch. Saved as `off` when off; New takes is off by default and saved as `on`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Switch {
    Toast,
    Badge,
    Flash,
    MessageSound,
    JoinSound,
    /// The blips for our own Mute, Deafen and leaving voice.
    MuteSound,
    BoardSound,
    JamVoice,
    JamSongs,
    JamTakes,
}

impl Switch {
    pub const ALL: [Switch; 10] = [
        Switch::Toast,
        Switch::Badge,
        Switch::Flash,
        Switch::MessageSound,
        Switch::JoinSound,
        Switch::MuteSound,
        Switch::BoardSound,
        Switch::JamVoice,
        Switch::JamSongs,
        Switch::JamTakes,
    ];

    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Switch::Toast => "notifyToast",
            Switch::Badge => "notifyBadge",
            Switch::Flash => "notifyFlash",
            Switch::MessageSound => "msgSound",
            Switch::JoinSound => "soundJoin",
            Switch::MuteSound => "soundMute",
            Switch::BoardSound => "soundBoard",
            Switch::JamVoice => "jamVoice",
            Switch::JamSongs => "jamSongs",
            Switch::JamTakes => "jamTakes",
        }
    }

    /// Its row's words in User settings.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Switch::Toast => "Desktop notifications",
            Switch::Badge => "Unread badge",
            Switch::Flash => "Flash the taskbar",
            Switch::MessageSound => "Message",
            Switch::JoinSound => "Someone joins or leaves voice",
            Switch::MuteSound => "Mute, deafen and leave",
            Switch::BoardSound => "Soundboard sounds from friends",
            Switch::JamVoice => "Someone starts jamming",
            Switch::JamSongs => "New songs",
            Switch::JamTakes => "New takes",
        }
    }
}

/// Is `s` on (`notifyToast` … stored as `off` when off; `jamTakes` as `on` when on).
pub fn switch_on(st: &impl Storage, s: Switch) -> bool {
    let v = st.get(s.key());
    if s == Switch::JamTakes {
        v.as_deref() == Some("on")
    } else {
        v.as_deref() != Some("off")
    }
}

/// Mute channel ▸ / Mute room ▸ (0: until turned back on).
pub const MUTES: [(&str, u64); 5] = [
    ("15 minutes", 15 * 60_000),
    ("1 hour", 3_600_000),
    ("8 hours", 8 * 3_600_000),
    ("24 hours", 24 * 3_600_000),
    ("Until I turn it back on", 0),
];

/// The window title with the unread count first, as `paintUnread` keeps it.
#[must_use]
pub fn title_of(unread: u32, base: &str) -> String {
    if unread > 0 {
        format!("({unread}) {base}")
    } else {
        base.to_owned()
    }
}

/// One row of the mentions inbox: a hit that mentions us, lit when newer than the last time the inbox was opened.
#[derive(Debug, Clone, PartialEq)]
pub struct InboxRow {
    pub hit: SearchHit,
    pub new: bool,
}

/// The mentions inbox is a search for `@name` (chat.ts `openSearch(true)`): others' messages that really mention
/// `name` (the search's `@Al` also finds `@Alex`), each lit when newer than `since`.
#[must_use]
pub fn inbox_of(hits: &[SearchHit], name: &str, since: u64) -> Vec<InboxRow> {
    hits.iter()
        .filter(|h| h.name != name && mentions(&h.text, &[name]))
        .map(|h| InboxRow {
            hit: h.clone(),
            new: h.ts.0 > since,
        })
        .collect()
}

/// The search the inbox sends.
#[must_use]
pub fn inbox_query(name: &str) -> String {
    format!("@{name}").chars().take(100).collect()
}

/// Where the user looks: the window's focus and what's on screen in the room.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Deserialize)]
#[serde(default)]
pub struct View {
    /// The window isn't focused (or is hidden).
    pub away: bool,
    /// The text channel on screen, if the chat is.
    pub channel: Option<String>,
    /// The open direct message, if one is.
    pub dm: Option<MemberId>,
}

/// What a notification's click opens.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "kind", content = "to", rename_all = "camelCase")]
pub enum Target {
    Channel(String),
    Dm(MemberId),
    /// The scheduled jams' dialog (a reminder).
    Schedule,
    /// A jam notification: the song opens.
    Song(String),
    /// Another saved room's message: switch to that room.
    Room(String),
    /// Another saved room's channel message: switch to that room, then open the channel.
    RoomChannel(String, String),
}

/// A desktop notification to show. `silent` when our own sound plays with it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Toast {
    pub title: String,
    pub body: String,
    pub target: Target,
    pub silent: bool,
}

/// What new messages do now: notifications, one message ping, one taskbar flash or Dock bounce.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize)]
pub struct Alerts {
    pub toasts: Vec<Toast>,
    pub sound: bool,
    pub attention: bool,
}

/// One channel's bell and unread look.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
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

    /// The @mention count beside it (a muted one has the dot only).
    #[must_use]
    pub fn badge(&self) -> u32 {
        if self.muted.is_some() { 0 } else { self.mentions }
    }
}

/// What the UI draws for notifications in the room on screen.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NotifyVm {
    /// The room's default and its mute.
    pub level: Level,
    pub muted: Option<u64>,
    pub channels: BTreeMap<String, ChannelNotifyVm>,
    /// The taskbar / Dock badge.
    pub badge: Badge,
    /// The window title's count: unread channel messages here.
    pub title_count: u32,
}

/// The notifications model over the platform's settings, for the room on screen.
pub struct Notifier<S> {
    st: S,
    pub view: View,
    /// Do Not Disturb (our status) and Deafen: set by the UI before each feed.
    pub dnd: bool,
    pub deafened: bool,
    url: String,
    /// The room's first chat (the welcome's history) was taken in: only what comes after it alerts.
    primed: bool,
    newest: BTreeMap<String, u64>,
    dm_newest: BTreeMap<MemberId, u64>,
    /// (channel, unread, mentions) as the chat last said.
    unread: Vec<(String, u32, u32)>,
    dm_unread: u32,
    ping_at: u64,
    /// When each jam voice alert last showed, by song (one per song per 10 minutes).
    jam_voice_at: BTreeMap<String, u64>,
    toast_at: BTreeMap<String, u64>,
}

impl<S: Storage> Notifier<S> {
    pub fn new(st: S) -> Self {
        Self {
            st,
            view: View::default(),
            dnd: false,
            deafened: false,
            url: String::new(),
            primed: false,
            newest: BTreeMap::new(),
            dm_newest: BTreeMap::new(),
            unread: Vec::new(),
            dm_unread: 0,
            ping_at: 0,
            jam_voice_at: BTreeMap::new(),
            toast_at: BTreeMap::new(),
        }
    }

    pub fn store(&self) -> &S {
        &self.st
    }

    /// A channel's bell.
    pub fn set_level(&self, url: &str, channel: &str, level: Level) {
        let mut all = self.levels(url);
        all.insert(channel.to_owned(), level);
        let map: BTreeMap<&str, &str> = all.iter().map(|(c, l)| (c.as_str(), l.key())).collect();
        if let Ok(v) = serde_json::to_string(&map) {
            self.st.set(&format!("notify:{url}"), &v);
        }
    }

    /// The room's default, for its channels without their own.
    pub fn set_room_level(&self, url: &str, level: Level) {
        self.st.set(&format!("notifyRoom:{url}"), level.key());
    }

    /// The default for every song's chat and notes.
    pub fn set_song_level(&self, level: Level) {
        self.st.set("songLevel", level.key());
    }

    /// Mutes a channel (or with `None` the room) for `ms` (0: until turned back on); `None` unmutes. Ended mutes are
    /// swept as today.
    pub fn mute(&self, url: &str, channel: Option<&str>, ms: Option<u64>, now: u64) {
        for k in self.st.keys() {
            if k.starts_with("mute:") && self.mute_of(&k, now).is_none() {
                self.st.remove(&k);
            }
        }
        let key = channel.map_or_else(|| format!("mute:{url}"), |c| format!("mute:{url}:{c}"));
        match ms {
            Some(0) => self.st.set(&key, "0"),
            Some(ms) => self.st.set(&key, &(now + ms).to_string()),
            None => self.st.remove(&key),
        }
    }

    pub fn set_switch(&self, s: Switch, on: bool) {
        match (s == Switch::JamTakes, on) {
            (true, true) => self.st.set(s.key(), "on"),
            (false, false) => self.st.set(s.key(), "off"),
            _ => self.st.remove(s.key()),
        }
    }

    pub fn switch(&self, s: Switch) -> bool {
        switch_on(&self.st, s)
    }

    /// When the mentions inbox was last opened in this room: newer hits are lit.
    pub fn inbox_since(&self, url: &str) -> u64 {
        self.st
            .get(&format!("mentionsSeen:{url}"))
            .and_then(|v| v.parse().ok())
            .unwrap_or(0)
    }

    /// The mentions inbox was opened: what's up to `ts` is no longer new.
    pub fn inbox_seen(&self, url: &str, ts: u64) {
        if ts > self.inbox_since(url) {
            self.st.set(&format!("mentionsSeen:{url}"), &ts.to_string());
        }
    }

    fn levels(&self, url: &str) -> BTreeMap<String, Level> {
        self.st
            .get(&format!("notify:{url}"))
            .and_then(|v| serde_json::from_str::<BTreeMap<String, serde_json::Value>>(&v).ok())
            .unwrap_or_default()
            .into_iter()
            .filter_map(|(c, l)| Some((c, Level::parse(l.as_str()?)?)))
            .collect()
    }

    /// A room's default (`notifyRoom:<url>`), else the old single bell (`notify`), else Only @mentions.
    pub fn room_level(&self, url: &str) -> Level {
        self.st
            .get(&format!("notifyRoom:{url}"))
            .and_then(|v| Level::parse(&v))
            .unwrap_or(if self.st.get("notify").as_deref() == Some("all") {
                Level::All
            } else {
                Level::Mentions
            })
    }

    /// The level a channel follows: its own, else the room's default; a song's chat (`jam:<id>`) follows User settings'
    /// Song chats instead (`songLevel`, All unless set).
    pub fn level_of(&self, url: &str, channel: &str) -> Level {
        self.levels(url).get(channel).copied().unwrap_or_else(|| {
            if channel.starts_with("jam:") {
                self.song_level()
            } else {
                self.room_level(url)
            }
        })
    }

    /// The default for a song's chat and notes (`songLevel`).
    pub fn song_level(&self) -> Level {
        self.st
            .get("songLevel")
            .and_then(|v| Level::parse(&v))
            .unwrap_or(Level::All)
    }

    /// A mute's end while it counts (0: until turned back on).
    fn mute_of(&self, key: &str, now: u64) -> Option<u64> {
        let v = self.st.get(key)?.trim().parse::<f64>().ok().filter(|v| v.is_finite())?;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // a stored time in ms
        let v = v as u64;
        mute_on(Some(v), now).then_some(v)
    }

    /// The room's mute (`channel` None), or the room's and then the channel's (`paintNotify`).
    pub fn muted(&self, url: &str, channel: Option<&str>, now: u64) -> Option<u64> {
        let room = self.mute_of(&format!("mute:{url}"), now);
        room.or_else(|| self.mute_of(&format!("mute:{url}:{}", channel?), now))
    }

    /// Takes in the room's latest chat: its unread counts, and what its new messages (from others, after the first chat
    /// it got) do. A new `url` (another room) starts over.
    pub fn feed(&mut self, url: &str, chat: &ChatVm, now: u64) -> Alerts {
        if url != self.url || chat.channels.is_empty() {
            // another room, left, or a new join on its way: its welcome primes again
            url.clone_into(&mut self.url);
            self.primed = false;
            self.newest.clear();
            self.dm_newest.clear();
        }
        // song chats count too (today's `counted`): the badge, the title, and each song's unread look by its own level
        self.unread = (chat.channels.iter().chain(&chat.songs))
            .map(|c| (c.name.clone(), c.unread, c.mentions))
            .collect();
        self.dm_unread = chat.dms.iter().map(|d| d.unread).sum();
        let prime = !self.primed;
        self.primed |= !chat.channels.is_empty();
        let mut fresh: Vec<(Target, &MessageVm)> = Vec::new();
        for c in &chat.channels {
            let last = self.newest.entry(c.name.clone()).or_default();
            fresh.extend(news(&c.messages, last).map(|m| (Target::Channel(c.name.clone()), m)));
        }
        for d in &chat.dms {
            let last = self.dm_newest.entry(d.with.clone()).or_default();
            fresh.extend(news(&d.messages, last).map(|m| (Target::Dm(d.with.clone()), m)));
        }
        // a song's chat, as it comes: the history it was opened with is only counted
        for c in &chat.songs {
            let Some(id) = c.name.strip_prefix("jam:") else {
                continue;
            };
            let first = !self.newest.contains_key(&c.name);
            let last = self.newest.entry(c.name.clone()).or_default();
            let mut seen: Vec<&MessageVm> = news(&c.messages, last).collect();
            if first {
                seen.clear();
            }
            fresh.extend(seen.into_iter().map(|m| (Target::Song(id.to_owned()), m)));
        }
        let mut out = Alerts::default();
        if prime {
            return out; // the welcome's history: counted, never announced
        }
        for (target, m) in fresh {
            self.raise(&target, m, now, &mut out);
        }
        out
    }

    fn raise(&mut self, target: &Target, m: &MessageVm, now: u64, out: &mut Alerts) {
        let song = match target {
            Target::Song(id) => format!("jam:{id}"),
            _ => String::new(),
        };
        let (dm, channel, here) = match target {
            Target::Channel(c) => (false, c.as_str(), self.view.channel.as_deref() == Some(c)),
            Target::Dm(with) => (true, "", self.view.dm.as_ref() == Some(with)),
            Target::Song(_) => (
                false,
                song.as_str(),
                self.view.channel.as_deref() == Some(song.as_str()),
            ),
            Target::Schedule | Target::Room(_) | Target::RoomChannel(..) => return, // not chat messages
        };
        let a = alert_of(AlertIn {
            level: if dm {
                Level::All
            } else {
                self.level_of(&self.url, channel)
            },
            mention: m.mentions_me,
            dm,
            away: self.view.away,
            here: here && !self.view.away,
            dnd: self.dnd,
            deafened: self.deafened,
            sound: self.switch(Switch::MessageSound),
            toast: self.switch(Switch::Toast),
            flash: self.switch(Switch::Flash),
            muted: !dm && self.muted(&self.url, Some(channel), now).is_some(),
        });
        if a.sound && now.saturating_sub(self.ping_at) >= PING_GAP_MS {
            self.ping_at = now;
            out.sound = true;
        }
        out.attention |= a.attention;
        let (title, tag) = match target {
            Target::Dm(with) => (format!("{} (direct message)", m.name), format!("dm-{}", with.0)),
            Target::Channel(c) => (format!("{} in #{c}", m.name), format!("chat-{c}")),
            Target::Song(_) => (format!("{} in the song chat", m.name), format!("chat-{channel}")),
            Target::Schedule | Target::Room(_) | Target::RoomChannel(..) => return,
        };
        if !a.notify || now.saturating_sub(self.toast_at.get(&tag).copied().unwrap_or(0)) < TOAST_GAP_MS {
            return;
        }
        self.toast_at.insert(tag, now);
        out.toasts.push(Toast {
            title,
            body: body_of(&m.text),
            target: target.clone(),
            silent: a.sound,
        });
    }

    /// A jam alert (#1169, `jamAlertOf`): a notification while the window is away, when its User settings switch is on
    /// (a note for you always counts), Do Not Disturb is off, and the room is neither muted nor set to Nothing. Someone
    /// starting to jam shows at most once per song per 10 minutes.
    pub fn jam(&mut self, a: &JamAlert, now: u64) -> Option<Toast> {
        let channel = format!("jam:{}", a.song);
        let level = self.level_of(&self.url, &channel);
        let on = match a.kind {
            JamAlertKind::Voice => self.switch(Switch::JamVoice),
            JamAlertKind::Song => self.switch(Switch::JamSongs),
            JamAlertKind::Take => self.switch(Switch::JamTakes),
            // the song's bell: a note for you comes unless it is Nothing or muted, any other only at All
            JamAlertKind::Note => {
                level != Level::Nothing
                    && (a.ping || level == Level::All)
                    && self.muted(&self.url, Some(&channel), now).is_none()
            }
        };
        let quiet = self.muted(&self.url, None, now).is_some() || self.room_level(&self.url) == Level::Nothing;
        if !on || !self.view.away || self.dnd || quiet || !self.switch(Switch::Toast) {
            return None;
        }
        if a.kind == JamAlertKind::Voice {
            let last = self.jam_voice_at.get(&a.song).copied().unwrap_or(0);
            if last != 0 && now.saturating_sub(last) < JAM_VOICE_GAP_MS {
                return None;
            }
            self.jam_voice_at.insert(a.song.clone(), now);
        }
        Some(Toast {
            title: a.title.clone(),
            body: String::new(),
            target: Target::Song(a.song.clone()),
            silent: false,
        })
    }

    /// Everything the UI draws, as of `now` (mutes end by time, checked when used).
    pub fn vm(&self, now: u64) -> NotifyVm {
        let url = self.url.as_str();
        let own = self.levels(url);
        let level = self.room_level(url);
        let channels: BTreeMap<String, ChannelNotifyVm> = self
            .unread
            .iter()
            .map(|(c, n, m)| {
                let vm = ChannelNotifyVm {
                    level: own.get(c).copied().unwrap_or(level),
                    own_level: own.contains_key(c),
                    muted: self.muted(url, Some(c), now),
                    unread: *n,
                    mentions: *m,
                };
                (c.clone(), vm)
            })
            .collect();
        let badge = badge_of(
            channels.iter().map(|(c, v)| (c.as_str(), v.unread, v.mentions)),
            |c| channels.get(c).map_or(level, |v| v.level),
            self.dm_unread,
            |c| channels.get(c).is_some_and(|v| v.muted.is_some()),
            self.switch(Switch::Badge),
        );
        NotifyVm {
            level,
            muted: self.muted(url, None, now),
            badge,
            title_count: self.unread.iter().map(|(_, n, _)| n).sum(),
            channels,
        }
    }
}

/// Messages from others newer than `last` (which moves to the newest seen).
fn news<'a>(messages: &'a [MessageVm], last: &mut u64) -> impl Iterator<Item = &'a MessageVm> {
    let since = *last;
    *last = messages.iter().map(|m| m.ts.0).max().unwrap_or(since).max(since);
    messages.iter().filter(move |m| m.ts.0 > since && !m.mine && !m.system)
}

/// A notification's text: the message without its file tag, at most 200 characters.
pub fn body_of(text: &str) -> String {
    let t = match text.rsplit_once("[file:") {
        Some((head, tag)) if tag.ends_with(']') => head.trim_end(),
        _ => text,
    };
    t.chars().take(200).collect()
}

/// Mark as read for a whole room (Shift+Esc, the rail's menu): every channel, song chat and DM with unread.
#[must_use]
pub fn read_all(chat: &ChatVm) -> Vec<Command> {
    let channels = (chat.channels.iter().chain(&chat.songs))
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
