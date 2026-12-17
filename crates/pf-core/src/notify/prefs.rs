//! The notification settings in `Storage`, by today's localStorage names and values (data.md): `notify`,
//! `notify:<url>`, `notifyRoom:<url>`, `mute:<url>[:<channel>]`, the switches, `msgSoundKind`, `dnd`, `presenceUntil`,
//! `songLevel` and `mentionsSeen:<url>`. Pure ports of unread.ts, msg-sound.ts and alerts.ts's `jamAlertOf`.
use std::collections::BTreeMap;

use pf_proto::SearchHit;

use crate::{Level, Storage, mentions, mute_on};

impl Level {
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
        [Level::All, Level::Mentions, Level::Nothing]
            .into_iter()
            .find(|l| l.key() == s)
    }

    /// Its name in a menu (`BELLS` today).
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Level::All => "All messages",
            Level::Mentions => "Only @mentions",
            Level::Nothing => "Nothing",
        }
    }

    /// Its short name: a segment, a value on the right of a menu row.
    #[must_use]
    pub fn short(self) -> &'static str {
        match self {
            Level::All => "All",
            Level::Mentions => "@mentions",
            Level::Nothing => "Nothing",
        }
    }
}

/// A User settings > Notifications switch. Saved as `off` when off; New takes is off by default and saved as `on`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Switch {
    Toast,
    Badge,
    Flash,
    MessageSound,
    JoinSound,
    BoardSound,
    JamVoice,
    JamSongs,
    JamTakes,
}

impl Switch {
    pub const ALL: [Switch; 9] = [
        Switch::Toast,
        Switch::Badge,
        Switch::Flash,
        Switch::MessageSound,
        Switch::JoinSound,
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
            Switch::BoardSound => "Soundboard sounds from friends",
            Switch::JamVoice => "Someone starts jamming",
            Switch::JamSongs => "New songs",
            Switch::JamTakes => "New takes",
        }
    }

    fn off_by_default(self) -> bool {
        self == Switch::JamTakes
    }
}

pub(crate) fn switch_on(st: &impl Storage, s: Switch) -> bool {
    let v = st.get(s.key());
    if s.off_by_default() {
        v.as_deref() == Some("on")
    } else {
        v.as_deref() != Some("off")
    }
}

pub(crate) fn set_switch(st: &impl Storage, s: Switch, on: bool) {
    match (s.off_by_default(), on) {
        (true, true) => st.set(s.key(), "on"),
        (false, false) => st.set(s.key(), "off"),
        _ => st.remove(s.key()),
    }
}

/// The message sound (msg-sound.ts).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SoundKind {
    #[default]
    UhOh,
    Classic,
    Custom,
}

impl SoundKind {
    pub const ALL: [SoundKind; 3] = [SoundKind::UhOh, SoundKind::Classic, SoundKind::Custom];

    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            SoundKind::UhOh => "uhoh",
            SoundKind::Classic => "classic",
            SoundKind::Custom => "custom",
        }
    }

    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            SoundKind::UhOh => "Uh-oh",
            SoundKind::Classic => "Classic",
            SoundKind::Custom => "Custom file…",
        }
    }
}

/// `msgSoundKind`: what to play; a synced `custom` on a device without the file (or anything unknown) is Uh-oh.
#[must_use]
pub fn sound_kind(stored: Option<&str>, has_file: bool) -> SoundKind {
    match stored {
        Some("classic") => SoundKind::Classic,
        Some("custom") if has_file => SoundKind::Custom,
        _ => SoundKind::UhOh,
    }
}

/// A custom sound's most bytes and seconds.
pub const MSG_FILE_MAX: usize = 200 * 1024;
pub const MSG_SEC_MAX: f64 = 3.0;

/// `msgSoundError`: why a picked file is refused, or `None` when it is fine.
#[must_use]
pub fn msg_sound_error(size: usize, seconds: f64) -> Option<String> {
    if size > MSG_FILE_MAX {
        return Some(format!(
            "That file is {} KB: pick one under {} KB.",
            size.div_ceil(1024),
            MSG_FILE_MAX / 1024
        ));
    }
    if seconds.is_nan() || seconds <= 0.0 || seconds > MSG_SEC_MAX {
        let s = if seconds.is_finite() {
            format!("{seconds:.1}")
        } else {
            "?".into()
        };
        return Some(format!("That sound is {s} s: pick one of 3 seconds or less."));
    }
    None
}

/// Mute channel ▸ / Mute room ▸ (0: until turned back on).
pub const MUTES: [(&str, u64); 5] = [
    ("15 minutes", 15 * 60_000),
    ("1 hour", 3_600_000),
    ("8 hours", 8 * 3_600_000),
    ("24 hours", 24 * 3_600_000),
    ("Until I turn it back on", 0),
];

/// Do Not Disturb for a while (`DND_FOR`; "Until tomorrow" is the UI's: it knows the local midnight).
pub const DND_FOR: [(&str, Option<u64>); 4] = [
    ("Until I turn it off", None),
    ("For 30 minutes", Some(30 * 60_000)),
    ("For 1 hour", Some(3_600_000)),
    ("For 2 hours", Some(2 * 3_600_000)),
];

/// A jam event's notification (`jamAlertOf`, #630): its switch on, not ours, while away, not Do Not Disturb, and for
/// the jam voice at most once per song per 10 minutes (`last`: when this song's last one showed).
#[must_use]
#[allow(clippy::fn_params_excessive_bools)] // separate facts, as `jamAlertOf` takes them
pub fn jam_alert_of(on: bool, mine: bool, away: bool, dnd: bool, last: u64, now: u64) -> bool {
    on && !mine && away && !dnd && now.saturating_sub(last) >= 10 * 60_000
}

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
/// `name` (`@Al` also matches `@Alex` in the search), each lit when newer than `since`.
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

pub(crate) fn mute_key(url: &str, channel: Option<&str>) -> String {
    channel.map_or_else(|| format!("mute:{url}"), |c| format!("mute:{url}:{c}"))
}

/// A mute's end while it counts (0: until turned back on).
pub(crate) fn mute_of(st: &impl Storage, key: &str, now: u64) -> Option<u64> {
    let v = st.get(key)?.trim().parse::<f64>().ok().filter(|v| v.is_finite())? as u64;
    mute_on(Some(v), now).then_some(v)
}

/// The room's mute first, else the channel's (`paintNotify`).
pub(crate) fn muted(st: &impl Storage, url: &str, channel: &str, now: u64) -> Option<u64> {
    mute_of(st, &mute_key(url, None), now).or_else(|| mute_of(st, &mute_key(url, Some(channel)), now))
}

pub(crate) fn set_mute(st: &impl Storage, key: &str, until: Option<u64>, now: u64) {
    for k in st.keys() {
        if k.starts_with("mute:") && mute_of(st, &k, now).is_none() {
            st.remove(&k); // the ended ones
        }
    }
    match until {
        Some(t) => st.set(key, &t.to_string()),
        None => st.remove(key),
    }
}

/// A room's channels with a level of their own (`notify:<url>`, JSON channel -> level).
pub(crate) fn levels(st: &impl Storage, url: &str) -> BTreeMap<String, Level> {
    st.get(&format!("notify:{url}"))
        .and_then(|v| serde_json::from_str::<BTreeMap<String, serde_json::Value>>(&v).ok())
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(c, l)| Some((c, Level::parse(l.as_str()?)?)))
        .collect()
}

pub(crate) fn set_level(st: &impl Storage, url: &str, channel: &str, level: Level) {
    let mut all = levels(st, url);
    all.insert(channel.to_owned(), level);
    let map: BTreeMap<&str, &str> = all.iter().map(|(c, l)| (c.as_str(), l.key())).collect();
    if let Ok(v) = serde_json::to_string(&map) {
        st.set(&format!("notify:{url}"), &v);
    }
}

/// A room's default (`notifyRoom:<url>`), else the old single bell (`notify`), else Only @mentions.
pub(crate) fn room_level(st: &impl Storage, url: &str) -> Level {
    st.get(&format!("notifyRoom:{url}"))
        .and_then(|v| Level::parse(&v))
        .unwrap_or(if st.get("notify").as_deref() == Some("all") {
            Level::All
        } else {
            Level::Mentions
        })
}

/// Song chats with no level of their own follow User settings' Song chats: All unless set.
pub(crate) fn song_level(st: &impl Storage) -> Level {
    st.get("songLevel").and_then(|v| Level::parse(&v)).unwrap_or(Level::All)
}

/// Do Not Disturb, while its time (`presenceUntil`) hasn't passed.
pub(crate) fn dnd(st: &impl Storage, now: u64) -> (bool, Option<u64>) {
    let until = st.get("presenceUntil").and_then(|v| v.parse::<u64>().ok());
    let on = st.get("dnd").as_deref() == Some("1") && until.is_none_or(|t| t > now);
    (on, until.filter(|_| on))
}

pub(crate) fn set_dnd(st: &impl Storage, on: bool, until: Option<u64>) {
    st.remove("presenceUntil");
    if on {
        st.set("dnd", "1");
        if let Some(t) = until {
            st.set("presenceUntil", &t.to_string());
        }
    } else {
        st.remove("dnd");
    }
}
