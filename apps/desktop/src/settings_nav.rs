//! The settings sections and their search (today's renderer/settings-nav.ts): one grouped list, User and Room settings in the
//! same window; a search hit names a section and the control in it.
#![allow(missing_docs)] // each variant is its own label (see `label`)

/// A group in the section list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    User,
    App,
    Room,
    People,
}

impl Group {
    /// The group's heading (today's `data-group`; the room's own is headed by its name).
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::User => "User settings",
            Self::App => "App settings",
            Self::Room => "Room settings",
            Self::People => "People",
        }
    }
}

/// A section; one shows at a time. Today's names and order, with the parts only Next has among them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Profile,
    Account,
    Notifications,
    Sounds,
    Keybinds,
    Voice,
    Jam,
    Appearance,
    App,
    Room,
    Channels,
    VoiceChannels,
    Emoji,
    Stickers,
    Magic,
    Storage,
    People,
    Who,
    Password,
    Bans,
    Danger,
}

impl Section {
    pub const ALL: [Self; 21] = [
        Self::Profile,
        Self::Account,
        Self::Notifications,
        Self::Sounds,
        Self::Keybinds,
        Self::Voice,
        Self::Jam,
        Self::Appearance,
        Self::App,
        Self::Room,
        Self::Channels,
        Self::VoiceChannels,
        Self::Emoji,
        Self::Stickers,
        Self::Magic,
        Self::Storage,
        Self::People,
        Self::Who,
        Self::Password,
        Self::Bans,
        Self::Danger,
    ];

    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Profile => "Profile",
            Self::Account => "Account",
            Self::Notifications => "Notifications",
            Self::Sounds => "Sounds",
            Self::Keybinds => "Keybinds",
            Self::Voice => "Voice and audio",
            Self::Jam => "Jam room",
            Self::Appearance => "Appearance",
            Self::App => "App",
            Self::Room => "Name and picture",
            Self::Channels => "Text channels",
            Self::VoiceChannels => "Voice channels",
            Self::Emoji => "Room emoji",
            Self::Stickers => "Stickers",
            Self::Magic => "Magic words",
            Self::Storage => "Jam storage",
            Self::People => "Members",
            Self::Who => "Who can join",
            Self::Password => "Password",
            Self::Bans => "Bans",
            Self::Danger => "Danger zone",
        }
    }

    #[must_use]
    pub fn group(self) -> Group {
        match self {
            Self::Profile | Self::Account => Group::User,
            Self::Notifications
            | Self::Sounds
            | Self::Keybinds
            | Self::Voice
            | Self::Jam
            | Self::Appearance
            | Self::App => Group::App,
            Self::Room
            | Self::Channels
            | Self::VoiceChannels
            | Self::Emoji
            | Self::Stickers
            | Self::Magic
            | Self::Storage => Group::Room,
            Self::People | Self::Who | Self::Password | Self::Bans | Self::Danger => Group::People,
        }
    }

    /// Only a room's admins see it.
    #[must_use]
    pub fn admin_only(self) -> bool {
        matches!(self.group(), Group::Room | Group::People)
    }
}

/// A control a search can find: the section it is in, its name and other words for it.
pub struct Entry {
    pub section: Section,
    pub control: &'static str,
    pub words: &'static str,
}

const fn e(section: Section, control: &'static str, words: &'static str) -> Entry {
    Entry {
        section,
        control,
        words,
    }
}

/// Every control, in section order.
pub const ENTRIES: [Entry; 39] = [
    e(
        Section::Profile,
        "Edit profile",
        "picture avatar name color font about me chat font",
    ),
    e(Section::Profile, "Name", "rename what friends see"),
    e(
        Section::Profile,
        "Status",
        "online idle do not disturb invisible custom",
    ),
    e(Section::Profile, "Show the DAW you're in", "reaper activity recording"),
    e(
        Section::Account,
        "Sign in with Discord",
        "account sign out signed in guest",
    ),
    e(Section::Account, "Sign out", "account log out"),
    e(
        Section::Notifications,
        "Notification settings",
        "bell mute alerts do not disturb desktop badge taskbar jam songs takes direct messages",
    ),
    e(
        Section::Sounds,
        "Sounds",
        "message ping join leave soundboard custom file",
    ),
    e(
        Section::Keybinds,
        "Keyboard shortcuts",
        "hotkeys push-to-talk midi pedal",
    ),
    e(
        Section::Voice,
        "Audio quality",
        "mixer output voice buffer max everything instruments send",
    ),
    e(
        Section::Voice,
        "In-game overlay",
        "game corner hotkey mute deafen voice",
    ),
    e(Section::Jam, "Default track height", "songs size"),
    e(
        Section::Appearance,
        "Theme",
        "dark light slate midnight aubergine blurple high contrast follow system colour",
    ),
    e(
        Section::Appearance,
        "Accent colour",
        "color swatch picker buttons links focus",
    ),
    e(Section::Appearance, "Zoom", "size scale bigger smaller text ctrl"),
    e(Section::App, "Close button quits the app", "tray x hide minimise"),
    e(Section::App, "Start with the computer", "startup login boot tray"),
    e(Section::App, "Show in menu bar", "mac tray"),
    e(Section::App, "Show Dock icon", "mac"),
    e(Section::App, "Version", "update release what's new"),
    e(Section::Room, "Room name", "rename display title address"),
    e(Section::Room, "Room picture", "icon image logo avatar rail"),
    e(Section::Channels, "Text channels", "add delete topic"),
    e(Section::Channels, "Babytalk", "baby talk"),
    e(Section::VoiceChannels, "Voice channels", "add delete"),
    e(Section::Emoji, "Add room emoji", "picture png gif custom name"),
    e(Section::Stickers, "Add a sticker", "picture webp gif custom"),
    e(
        Section::Magic,
        "Magic words",
        "animation sound word phrase custom built in",
    ),
    e(
        Section::Storage,
        "Google Drive",
        "link unlink jam audio takes kept files storage account",
    ),
    e(Section::People, "Admins", "make admin remove"),
    e(Section::People, "Kick", "remove someone"),
    e(Section::People, "Ban", "banned address"),
    e(Section::Who, "Anyone can join without a password", "open room public"),
    e(
        Section::Who,
        "People with access",
        "remembered revoke grants remove everyone's",
    ),
    e(Section::Who, "Who can invite", "members admins"),
    e(Section::Password, "Room password", "change remove confirm invite only"),
    e(Section::Bans, "Unban everyone", "banned join again"),
    e(Section::Danger, "Leave this room", "invite"),
    e(Section::Danger, "Delete room", "remove forever"),
];

/// The sections to list, in groups; the room's only for an admin, and Mac's switches only there.
#[must_use]
pub fn sections(admin: bool) -> Vec<(Group, Vec<Section>)> {
    [Group::User, Group::App, Group::Room, Group::People]
        .into_iter()
        .map(|g| {
            let s = Section::ALL
                .into_iter()
                .filter(|s| s.group() == g && (admin || !s.admin_only()))
                .collect();
            (g, s)
        })
        .filter(|(_, s): &(Group, Vec<Section>)| !s.is_empty())
        .collect()
}

/// The controls matching every word of `q`, for an admin or not.
#[must_use]
pub fn search(q: &str, admin: bool) -> Vec<&'static Entry> {
    let words: Vec<String> = q.split_whitespace().map(str::to_lowercase).collect();
    if words.is_empty() {
        return vec![];
    }
    ENTRIES
        .iter()
        .filter(|e| admin || !e.section.admin_only())
        .filter(|e| cfg!(target_os = "macos") || !(e.section == Section::App && e.control.starts_with("Show")))
        .filter(|e| {
            let hay = format!("{} {}", e.control, e.words).to_lowercase();
            words.iter().all(|w| hay.contains(w.as_str()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_member_sees_no_room_sections_or_hits() {
        assert!(sections(false).iter().all(|(g, _)| *g != Group::Room));
        assert!(sections(true).iter().any(|(g, _)| *g == Group::Room));
        assert!(search("password", false).is_empty());
        assert_eq!(search("password", true).len(), 2);
    }

    #[test]
    fn search_matches_every_word_and_says_nothing_found_with_none() {
        let hits = search("dark mode", true);
        assert!(hits.is_empty());
        let t = search("colour theme", false);
        assert_eq!(t.iter().map(|h| h.control).collect::<Vec<_>>(), ["Theme"]);
        assert!(search("   ", true).is_empty());
        assert!(search("zzz", true).is_empty());
    }
}
