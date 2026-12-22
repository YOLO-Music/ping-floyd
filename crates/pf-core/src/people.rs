//! People and status (#998): what the member list, the person card and your own status show, as pure rules ported from
//! today's me.ts, people.ts and profiles.ts. The UI draws these; the Store only carries the roster.
use pf_proto::{Presence, Profile, Voice};
use serde::{Deserialize, Serialize};

use crate::{Command, OfflineVm, PeopleVm, PersonVm, is_ours};

/// Idle on its own after this long without input (me.ts `IDLE_MS`).
pub const IDLE_MS: u64 = 10 * 60_000;
/// A custom status's characters (rules.ts `STATUS_MAX`).
pub const STATUS_MAX: usize = 128;
/// About me's characters.
pub const ABOUT_MAX: usize = 190;
/// The only activities a room takes (rules.ts `DAW_NAMES`, native-pick.ts `DAWS` in the same order).
pub const DAW_NAMES: [&str; 12] = [
    "Reaper",
    "Ableton Live",
    "FL Studio",
    "Cubase",
    "Nuendo",
    "Studio One",
    "Bitwig Studio",
    "Logic Pro",
    "GarageBand",
    "Pro Tools",
    "Reason",
    "Ardour",
];
/// Name colours: the keys the rooms take (rules.ts `NAME_COLORS`) and the dark theme's ink (profiles.ts).
pub const NAME_COLORS: [(&str, u32); 12] = [
    ("red", 0x00ff_7b7b),
    ("orange", 0x00ff_9f43),
    ("gold", 0x00f5_c542),
    ("lime", 0x00a3_e635),
    ("green", 0x004a_de80),
    ("teal", 0x002d_d4bf),
    ("sky", 0x0038_bdf8),
    ("blue", 0x007f_a7ff),
    ("violet", 0x00b6_9bff),
    ("purple", 0x00d6_8cff),
    ("pink", 0x00ff_7eb6),
    ("silver", 0x00c7_ccd4),
];
/// Name fonts the rooms take (rules.ts `NAME_FONTS`).
pub const NAME_FONTS: [&str; 5] = ["serif", "mono", "rounded", "hand", "narrow"];
/// Chat fonts (profiles.ts `CHAT_FONTS`): only for you.
pub const CHAT_FONTS: [&str; 3] = ["serif", "mono", "readable"];
/// Letter avatars' colours (profiles.ts `COLORS`).
const COLORS: [u32; 8] = [
    0x0058_65f2,
    0x003b_a55c,
    0x00e6_7e22,
    0x00ed_4245,
    0x00eb_459e,
    0x009b_59b6,
    0x001a_bc9c,
    0x00f0_b232,
];

/// A name's letter-avatar colour (profiles.ts `colorOf`: the same hash, so everyone sees the same colour).
#[must_use]
pub fn color_of(name: &str) -> u32 {
    let h = name
        .chars()
        .fold(7u32, |h, c| h.wrapping_mul(31).wrapping_add(c as u32));
    COLORS[h as usize % COLORS.len()]
}

fn lum(rgb: u32) -> f64 {
    [(rgb >> 16) & 0xff, (rgb >> 8) & 0xff, rgb & 0xff]
        .iter()
        .map(|&v| f64::from(v) / 255.)
        .map(|v| {
            if v <= 0.039_28 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        })
        .zip([0.2126, 0.7152, 0.0722])
        .map(|(v, w)| v * w)
        .sum()
}

/// Text on a colour: white or near-black, whichever contrasts more (profiles.ts `inkOn`).
#[must_use]
pub fn ink_on(rgb: u32) -> u32 {
    let l = lum(rgb);
    if 1.05 / (l + 0.05) >= (l + 0.05) / 0.0563 {
        0x00ff_ffff
    } else {
        0x0011_1214
    }
}

/// A profile's name colour, if it has a known one.
#[must_use]
pub fn name_color(p: Option<&Profile>) -> Option<u32> {
    let key = p?.color.as_deref()?;
    NAME_COLORS.iter().find(|(k, _)| *k == key).map(|(_, c)| *c)
}

/// A known name font key, else `None` (the default font).
#[must_use]
pub fn name_font(p: Option<&Profile>) -> Option<&'static str> {
    let key = p?.font.as_deref()?;
    NAME_FONTS.iter().find(|k| **k == key).copied()
}

/// The person card's band: their name colour, else their avatar's.
#[must_use]
pub fn band_of(name: &str, p: Option<&Profile>) -> u32 {
    name_color(p).unwrap_or_else(|| color_of(name))
}

/// An avatar's letter: the name's first character, upper case, or `?`.
#[must_use]
pub fn letter_of(name: &str) -> String {
    name.trim()
        .chars()
        .next()
        .map_or_else(|| "?".into(), |c| c.to_uppercase().collect())
}

/// What others see of someone's presence: Invisible is Offline (me.ts `presenceOf`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shown {
    Online,
    Idle,
    Dnd,
    Offline,
}

impl Shown {
    /// In words (me.ts `PRESENCE`).
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Shown::Online => "Online",
            Shown::Idle => "Idle",
            Shown::Dnd => "Do Not Disturb",
            Shown::Offline => "Offline",
        }
    }
}

/// A roster presence as shown.
#[must_use]
pub fn presence_of(p: Option<&Presence>) -> Shown {
    match p {
        None => Shown::Online,
        Some(Presence::Idle) => Shown::Idle,
        Some(Presence::Dnd) => Shown::Dnd,
        Some(Presence::Invisible) => Shown::Offline,
    }
}

/// The status line: "🎸 practising · In Reaper" (me.ts `statusLine`).
#[must_use]
pub fn status_line(emoji: Option<&str>, status: Option<&str>, activity: Option<&str>) -> String {
    let custom = [emoji, status]
        .into_iter()
        .flatten()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let daw = activity.filter(|a| !a.is_empty()).map(|a| format!("In {a}"));
    [Some(custom).filter(|c| !c.is_empty()), daw]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ")
}

/// Someone's status line, empty while they show as offline (an invisible one says nothing).
#[must_use]
pub fn shown_line(p: &PersonVm) -> String {
    if presence_of(p.presence.as_ref()) == Shown::Offline {
        return String::new();
    }
    status_line(p.emoji.as_deref(), p.status.as_deref(), p.activity.as_deref())
}

/// A voice channel's title: "movie-night" is "Movie night" (voice.ts `voiceTitle`; a song's jam voice says ♪ Jam).
#[must_use]
pub fn voice_title(channel: &str) -> String {
    if channel.starts_with("jam:") {
        return "♪ Jam".into();
    }
    let mut c = channel.chars();
    c.next().map_or_else(String::new, |f| {
        f.to_uppercase()
            .chain(c.map(|c| if c == '-' || c == '_' { ' ' } else { c }))
            .collect()
    })
}

/// "Also in" (#550): the rooms of `others` (keyed however the app likes) where the person of `here`'s card is too, and
/// whether in voice there. Accounts only, and only as our own room server (`server`) says so: a hosted room can claim
/// anyone is anyone, and guests are never matched. A lite connection (their app watching in the background) is not being
/// there, and a room where they're invisible never shows.
pub fn also_in<'a, K>(
    person: &PersonVm,
    here: &PeopleVm,
    others: impl IntoIterator<Item = (K, &'a PeopleVm)>,
    server: &str,
) -> Vec<(K, bool)> {
    let ours = |v: &PeopleVm| v.room.as_ref().is_some_and(|r| is_ours(&r.0, server));
    let invisible = |p: &PersonVm| p.presence == Some(Presence::Invisible);
    let Some(who) = person.who.as_deref().filter(|w| w.starts_with("a:")) else {
        return Vec::new();
    };
    // a lite one here reads as invisible (we can't tell); where they are, their own status decides
    if person.is_me || !person.lite && invisible(person) || !ours(here) {
        return Vec::new();
    }
    (others.into_iter())
        .filter(|(_, v)| v.room != here.room && ours(v))
        .filter_map(|(key, v)| {
            let p = (v.members.iter()).find(|p| p.who.as_deref() == Some(who))?;
            (!p.lite && !p.ghost && !invisible(p)).then(|| (key, p.voice != Voice::Out))
        })
        .collect()
}

/// A name for someone with access (#546): who is here or was seen here, else the account's name. A guest who isn't here
/// has none, so the start of their id tells them apart.
#[must_use]
pub fn access_name(people: &PeopleVm, who: &str) -> String {
    let guest = who.strip_prefix("g:");
    if let Some(m) = people.members.iter().find(|m| m.who.as_deref() == Some(who)) {
        return format!("{}{}", m.name, if guest.is_some() { " (guest)" } else { "" });
    }
    if let Some(o) = people.offline.iter().find(|o| o.who == who) {
        return o.name.clone();
    }
    match guest {
        Some(g) => format!("Guest {}", g.chars().take(4).collect::<String>()),
        None => who.strip_prefix("a:").unwrap_or(who).to_owned(),
    }
}

/// The member list's groups (people.ts `renderMembers`): Online (signed in), Guests, and Offline (invisible people here,
/// then accounts seen before).
#[derive(Debug, Default)]
pub struct Groups<'a> {
    pub online: Vec<&'a PersonVm>,
    pub guests: Vec<&'a PersonVm>,
    pub offline_here: Vec<&'a PersonVm>,
    pub offline: &'a [OfflineVm],
}

impl Groups<'_> {
    /// Offline's count, both kinds.
    #[must_use]
    pub fn offline_len(&self) -> usize {
        self.offline_here.len() + self.offline.len()
    }
}

/// Splits the roster into the member list's groups.
#[must_use]
pub fn groups(v: &PeopleVm) -> Groups<'_> {
    let mut g = Groups {
        offline: &v.offline,
        ..Groups::default()
    };
    for p in &v.members {
        match (presence_of(p.presence.as_ref()), p.guest) {
            (Shown::Offline, _) => g.offline_here.push(p),
            (_, true) => g.guests.push(p),
            (_, false) => g.online.push(p),
        }
    }
    g
}

/// A member row's hover: "Idle · In Lounge · On Mac app, Windows browser".
#[must_use]
pub fn member_title(p: &PersonVm) -> String {
    let shown = presence_of(p.presence.as_ref());
    let on = shown != Shown::Offline;
    let voice = match (&p.voice, on) {
        (pf_proto::Voice::In(c), true) => Some(format!("In {}", voice_title(c))),
        _ => None,
    };
    let devices = (on && !p.devices.is_empty()).then(|| format!("On {}", p.devices.join(", ")));
    [Some(shown.label().to_string()), voice, devices]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ")
}

/// An Offline row's hover, from whole local days since they were seen (`Intl.RelativeTimeFormat` with `numeric: auto`).
#[must_use]
pub fn last_seen(days_ago: i64) -> String {
    match days_ago {
        i64::MIN..=0 => "Last seen today".into(),
        1 => "Last seen yesterday".into(),
        n => format!("Last seen {n} days ago"),
    }
}

/// A chip's colour on the person card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Plain,
    Green,
    Amber,
    Red,
    Low,
}

/// One chip on the person card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chip {
    pub text: String,
    pub tone: Tone,
}

/// The person card's chips: what's true of them now (people.ts `showPerson`). The call delay is the card's voice part.
#[must_use]
pub fn chips(p: &PersonVm) -> Vec<Chip> {
    let shown = presence_of(p.presence.as_ref());
    let chip = |text: String, tone| Chip { text, tone };
    let mut out = Vec::new();
    match shown {
        Shown::Online => {}
        Shown::Idle => out.push(chip("Idle".into(), Tone::Amber)),
        Shown::Dnd => out.push(chip("Do Not Disturb".into(), Tone::Red)),
        Shown::Offline => out.push(chip("Offline".into(), Tone::Plain)),
    }
    if let (pf_proto::Voice::In(c), true) = (&p.voice, shown != Shown::Offline) {
        out.push(chip(format!("In {}", voice_title(c)), Tone::Green));
    }
    if p.admin {
        out.push(chip("Admin".into(), Tone::Low));
    }
    if p.guest {
        out.push(chip("Guest".into(), Tone::Plain));
    }
    if p.ears.muted {
        out.push(chip("Muted for you".into(), Tone::Red));
    }
    out
}

/// Clear after (rules.ts `CLEAR_AFTER`): a status or custom status goes back after this long.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClearAfter {
    Never,
    Min30,
    Hour1,
    Hours2,
    Hours4,
    Today,
}

impl ClearAfter {
    /// The pickers' choices, in order.
    pub const ALL: [ClearAfter; 6] = [
        ClearAfter::Never,
        ClearAfter::Min30,
        ClearAfter::Hour1,
        ClearAfter::Hours2,
        ClearAfter::Hours4,
        ClearAfter::Today,
    ];

    /// The picker's words.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            ClearAfter::Never => "Never",
            ClearAfter::Min30 => "30 minutes",
            ClearAfter::Hour1 => "1 hour",
            ClearAfter::Hours2 => "2 hours",
            ClearAfter::Hours4 => "4 hours",
            ClearAfter::Today => "Today",
        }
    }

    /// When it clears (ms), or `None` for never; `midnight` is the next local midnight (ms), which only the UI knows.
    #[must_use]
    pub fn at(self, now: u64, midnight: u64) -> Option<u64> {
        let min = 60_000;
        match self {
            ClearAfter::Never => None,
            ClearAfter::Min30 => Some(now + 30 * min),
            ClearAfter::Hour1 => Some(now + 60 * min),
            ClearAfter::Hours2 => Some(now + 120 * min),
            ClearAfter::Hours4 => Some(now + 240 * min),
            ClearAfter::Today => Some(midnight),
        }
    }
}

/// Do Not Disturb for a while, from the status menu's submenu (me.ts `DND_FOR`).
pub const DND_FOR: [(ClearAfter, &str); 5] = [
    (ClearAfter::Never, "Until I turn it off"),
    (ClearAfter::Min30, "For 30 minutes"),
    (ClearAfter::Hour1, "For 1 hour"),
    (ClearAfter::Hours2, "For 2 hours"),
    (ClearAfter::Today, "Until tomorrow"),
];

/// The status this device chose (me.ts's `presence`, `presenceUntil`, `statusText`, `statusEmoji`, `statusUntil`), kept
/// in the settings folder. `presence` is what you picked (`None`: Online); auto idle is on top of it, never in it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MyStatus {
    pub presence: Option<Presence>,
    pub presence_until: Option<u64>,
    pub text: String,
    pub emoji: String,
    pub status_until: Option<u64>,
    /// Show the DAW you're in (opt-in, desktop).
    pub show_daw: bool,
}

impl MyStatus {
    /// Drops a presence or custom status past its Clear after; true when anything went.
    pub fn expire(&mut self, now: u64) -> bool {
        let mut changed = false;
        if self.presence_until.is_some_and(|t| t <= now) {
            self.presence = None;
            self.presence_until = None;
            changed = true;
        }
        if self.status_until.is_some_and(|t| t <= now) {
            self.text.clear();
            self.emoji.clear();
            self.status_until = None;
            changed = true;
        }
        changed
    }

    /// Picks a presence (Online is `None`) until `until`; Online keeps no time.
    pub fn set_presence(&mut self, p: Option<Presence>, until: Option<u64>) {
        self.presence_until = until.filter(|_| p.is_some());
        self.presence = p;
    }

    /// Sets the custom status: the text trimmed to `STATUS_MAX`; nothing to show keeps no time.
    pub fn set_custom(&mut self, text: &str, emoji: &str, until: Option<u64>) {
        self.text = text.trim().chars().take(STATUS_MAX).collect();
        self.emoji = emoji.trim().to_string();
        self.status_until = until.filter(|_| !self.text.is_empty() || !self.emoji.is_empty());
    }

    /// Do Not Disturb is on: no sounds or pop-ups (alerts' `dnd`).
    #[must_use]
    pub fn dnd(&self) -> bool {
        self.presence == Some(Presence::Dnd)
    }

    /// What we tell the room (me.ts `myStatus`): auto idle shows only while Online, the DAW only when opted in.
    #[must_use]
    pub fn command(&self, idle: bool, daw: Option<&str>) -> Command {
        let some = |s: &str| (!s.is_empty()).then(|| s.to_string());
        Command::SetStatus {
            status: some(&self.text),
            emoji: some(&self.emoji),
            presence: self.presence.clone().or(idle.then_some(Presence::Idle)),
            activity: daw.filter(|_| self.show_daw).map(String::from),
        }
    }
}

/// Auto idle (me.ts `statusTick`): idle once there's been no input for `IDLE_MS`, here or (desktop) anywhere on the
/// computer; any input brings you back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Idle {
    last_input: u64,
    pub idle: bool,
}

impl Idle {
    #[must_use]
    pub fn new(now: u64) -> Self {
        Self {
            last_input: now,
            idle: false,
        }
    }

    /// A key or pointer in the window; true when that ends idle.
    pub fn input(&mut self, now: u64) -> bool {
        self.last_input = now;
        std::mem::replace(&mut self.idle, false)
    }

    /// The minute tick, with the computer's own idle time if known; true when idle changed.
    pub fn tick(&mut self, now: u64, os_idle_ms: Option<u64>) -> bool {
        let away = now.saturating_sub(self.last_input).min(os_idle_ms.unwrap_or(u64::MAX));
        let was = self.idle;
        self.idle = away >= IDLE_MS;
        was != self.idle
    }
}

/// The first known DAW among running process names (native-pick.ts `dawsIn`): only names from `DAW_NAMES`, never a
/// process's own name. A name may be a path ("/Applications/REAPER.app/Contents/MacOS/REAPER") or end in ".exe".
#[must_use]
pub fn daw_of(procs: &[impl AsRef<str>]) -> Option<&'static str> {
    DAW_NAMES
        .iter()
        .find(|daw| procs.iter().any(|p| is_daw(daw, p.as_ref())))
        .copied()
}

fn is_daw(daw: &str, proc: &str) -> bool {
    let full = proc.trim().to_lowercase();
    let full = full.strip_suffix(".exe").unwrap_or(&full);
    let base = full.rsplit(['/', '\\']).next().unwrap_or(full);
    let digits = |s: &str| s.chars().all(|c| c.is_ascii_digit());
    match daw {
        "Reaper" => matches!(base, "reaper" | "reaper64"),
        "Ableton Live" => full.contains("ableton live"),
        "FL Studio" => full.contains("fl studio") || matches!(base, "fl" | "fl64" | "osxfl"),
        "Cubase" => full.contains("cubase"),
        "Nuendo" => full.contains("nuendo"),
        "Studio One" => full.contains("studio one"),
        "Bitwig Studio" => full.contains("bitwig"),
        "Logic Pro" => full.contains("logic pro"),
        "GarageBand" => full.contains("garageband"),
        "Pro Tools" => full.contains("pro tools") || full.contains("protools"),
        "Reason" => base == "reason" || base.strip_prefix("reason ").is_some_and(|n| !n.is_empty() && digits(n)),
        "Ardour" => base
            .strip_prefix("ardour")
            .is_some_and(|r| r.chars().all(|c| c.is_ascii_digit() || c == '-' || c == '.')),
        _ => false,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use pf_proto::{MemberId, Ms, Voice};

    fn person(name: &str) -> PersonVm {
        PersonVm {
            id: MemberId(1),
            name: name.into(),
            is_me: false,
            admin: false,
            voice: Voice::Out,
            muted: false,
            deafened: false,
            status: None,
            emoji: None,
            presence: None,
            activity: None,
            ghost: false,
            pic: None,
            profile: None,
            guest: false,
            ears: crate::Ears::default(),
            devices: Vec::new(),
            who: None,
            lite: false,
        }
    }

    #[test]
    fn access_is_listed_by_name() {
        let mut p = PeopleVm::default();
        let of = |name: &str, who: &str| PersonVm {
            who: Some(who.into()),
            ..person(name)
        };
        p.members = vec![of("Ann", "a:ann1"), of("Bea", "g:12ab34cd12ab34cd")];
        p.offline = vec![OfflineVm {
            who: "a:cal7".into(),
            name: "Cal".into(),
            pic: None,
            seen: Ms(1),
        }];
        let names =
            ["a:ann1", "g:12ab34cd12ab34cd", "a:cal7", "a:dee", "g:99ff00aa99ff00aa"].map(|w| access_name(&p, w));
        assert_eq!(names, ["Ann", "Bea (guest)", "Cal", "dee", "Guest 99ff"]);
    }

    #[test]
    fn colours_match_todays_hash_and_ink() {
        // profiles.ts: [...'ann'].reduce((h, c) => (h * 31 + c) >>> 0, 7) % 8
        let h = "ann".chars().fold(7u32, |h, c| h * 31 + c as u32);
        assert_eq!(color_of("ann"), COLORS[h as usize % 8]);
        assert_eq!(
            (color_of(""), color_of("a"), color_of("bob")),
            (0x00f0_b232, 0x00e6_7e22, 0x001a_bc9c)
        );
        // long enough to wrap the u32, and a character outside the BMP (one code point, as `[...name]`)
        assert_eq!(color_of("Robert Plant the long-named 🎸"), 0x00ed_4245);
        assert_eq!(ink_on(0x00f0_b232), 0x0011_1214, "gold takes dark text");
        assert_eq!(ink_on(0x0058_65f2), 0x00ff_ffff, "blurple takes white");
        // a letter avatar's text reads at 4.5:1 or more on every colour it can sit on (#999)
        for c in COLORS.into_iter().chain(NAME_COLORS.iter().map(|n| n.1)) {
            let (a, b) = (lum(c) + 0.05, lum(ink_on(c)) + 0.05);
            assert!(a.max(b) / a.min(b) >= 4.5, "{c:06x}");
        }
        let teal = Profile {
            color: Some("teal".into()),
            font: Some("comic".into()),
            about: None,
        };
        assert_eq!(name_color(Some(&teal)), Some(0x002d_d4bf));
        assert_eq!(name_font(Some(&teal)), None, "an unknown font is the default");
        assert_eq!(band_of("ann", None), color_of("ann"));
        assert_eq!((letter_of(" émile"), letter_of("")), ("É".into(), "?".into()));
    }

    #[test]
    fn status_lines_and_invisible_says_nothing() {
        assert_eq!(
            status_line(Some("🎸"), Some("practising"), Some("Reaper")),
            "🎸 practising · In Reaper"
        );
        assert_eq!(status_line(None, None, Some("Reaper")), "In Reaper");
        assert_eq!(status_line(None, None, None), "");
        let mut p = person("bob");
        p.status = Some("away".into());
        assert_eq!(shown_line(&p), "away");
        p.presence = Some(Presence::Invisible);
        assert_eq!(shown_line(&p), "");
        assert_eq!(voice_title("movie-night"), "Movie night");
    }

    #[test]
    fn groups_put_invisible_under_offline_and_guests_apart() {
        let mut a = person("a");
        let mut g = person("g");
        g.guest = true;
        let mut i = person("i");
        i.presence = Some(Presence::Invisible);
        a.presence = Some(Presence::Dnd);
        let v = PeopleVm {
            members: vec![a, g, i],
            offline: vec![OfflineVm {
                who: "a:x".into(),
                name: "x".into(),
                pic: None,
                seen: Ms(1),
            }],
            ..PeopleVm::default()
        };
        let gr = groups(&v);
        let names = |v: &[&PersonVm]| v.iter().map(|p| p.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&gr.online), ["a"]);
        assert_eq!(names(&gr.guests), ["g"]);
        assert_eq!(names(&gr.offline_here), ["i"]);
        assert_eq!(gr.offline_len(), 2);
        assert_eq!(last_seen(0), "Last seen today");
        assert_eq!(last_seen(1), "Last seen yesterday");
        assert_eq!(last_seen(5), "Last seen 5 days ago");
    }

    #[test]
    fn the_cards_chips_and_the_rows_hover() {
        let mut p = person("bob");
        p.voice = Voice::In("lounge".into());
        p.admin = true;
        p.guest = true;
        p.presence = Some(Presence::Idle);
        p.devices = vec!["Mac app".into(), "Windows browser".into()];
        p.ears.muted = true;
        let texts: Vec<_> = chips(&p).into_iter().map(|c| c.text).collect();
        assert_eq!(texts, ["Idle", "In Lounge", "Admin", "Guest", "Muted for you"]);
        assert_eq!(member_title(&p), "Idle · In Lounge · On Mac app, Windows browser");
        p.presence = Some(Presence::Invisible);
        assert_eq!(chips(&p)[0].text, "Offline");
        assert!(
            !chips(&p).iter().any(|c| c.text.starts_with("In ")),
            "invisible: no voice channel"
        );
        assert_eq!(member_title(&p), "Offline");
    }

    #[test]
    fn statuses_clear_after_their_time() {
        let mut s = MyStatus::default();
        s.set_presence(Some(Presence::Dnd), ClearAfter::Min30.at(1000, 0));
        s.set_custom("  practising  ", "🎸", ClearAfter::Hour1.at(1000, 0));
        assert!(s.dnd());
        assert_eq!(s.text, "practising");
        assert!(!s.expire(1000 + 29 * 60_000));
        assert!(s.expire(1000 + 30 * 60_000), "DND for 30 min ends");
        assert_eq!((s.presence.clone(), s.text.as_str()), (None, "practising"));
        assert!(s.expire(1000 + 60 * 60_000), "the custom status goes after an hour");
        assert_eq!((s.text.as_str(), s.emoji.as_str()), ("", ""));
        assert_eq!(ClearAfter::Today.at(5, 99), Some(99));
        s.set_presence(None, Some(5));
        assert_eq!(s.presence_until, None, "Online keeps no time");
        s.set_custom(&"x".repeat(200), "", None);
        assert_eq!(s.text.chars().count(), STATUS_MAX);
    }

    #[test]
    fn what_goes_to_the_room() {
        let mut s = MyStatus::default();
        s.set_custom("hi", "", None);
        let cmd = |s: &MyStatus, idle, daw| match s.command(idle, daw) {
            Command::SetStatus {
                status,
                emoji,
                presence,
                activity,
            } => (status, emoji, presence, activity),
            _ => unreachable!(),
        };
        assert_eq!(
            cmd(&s, false, Some("Reaper")),
            (Some("hi".into()), None, None, None),
            "the DAW is opt-in"
        );
        s.show_daw = true;
        assert_eq!(cmd(&s, true, Some("Reaper")).2, Some(Presence::Idle));
        assert_eq!(cmd(&s, true, Some("Reaper")).3.as_deref(), Some("Reaper"));
        s.set_presence(Some(Presence::Dnd), None);
        assert_eq!(
            cmd(&s, true, None).2,
            Some(Presence::Dnd),
            "a chosen status wins over idle"
        );
    }

    #[test]
    fn idle_after_ten_minutes_back_on_input() {
        let mut i = Idle::new(0);
        assert!(!i.tick(IDLE_MS - 1, None));
        assert!(i.tick(IDLE_MS, None) && i.idle);
        assert!(i.input(IDLE_MS + 5) && !i.idle);
        assert!(!i.input(IDLE_MS + 6), "already back");
        // the computer was used elsewhere: not idle even with no input in our window
        assert!(!i.tick(3 * IDLE_MS, Some(1000)));
        assert!(i.tick(3 * IDLE_MS, Some(IDLE_MS)));
    }

    #[test]
    fn only_known_daws_are_named() {
        assert_eq!(daw_of(&["explorer.exe", "reaper.exe"]), Some("Reaper"));
        assert_eq!(
            daw_of(&["/Applications/REAPER.app/Contents/MacOS/REAPER"]),
            Some("Reaper")
        );
        assert_eq!(daw_of(&["Ableton Live 12 Suite.exe"]), Some("Ableton Live"));
        assert_eq!(
            daw_of(&["/Applications/Ableton Live 12 Suite.app/Contents/MacOS/Live"]),
            Some("Ableton Live"),
            "the Mac's path, whose process is only Live"
        );
        assert_eq!(daw_of(&["FL64.exe"]), Some("FL Studio"));
        assert_eq!(daw_of(&["Reason 13"]), Some("Reason"));
        assert_eq!(daw_of(&["ardour-8.4"]), Some("Ardour"));
        assert_eq!(daw_of(&["reasonable", "reaperx", "secret-app"]), None);
        assert_eq!(
            daw_of(&["Logic Pro X", "reaper"]),
            Some("Reaper"),
            "the list's order, not the processes'"
        );
    }
}
