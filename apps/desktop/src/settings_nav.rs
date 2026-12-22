//! The settings sections and their search (today's renderer/settings-nav.ts): one grouped list, User and Room settings in the
//! same window; a search hit names a section and the control in it.
#![allow(missing_docs)] // each variant is its own label (see `label`)

/// A group in the section list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    User,
    App,
    Room,
}

impl Group {
    /// The group's heading.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::User => "User settings",
            Self::App => "App settings",
            Self::Room => "Room settings",
        }
    }
}

/// A section; one shows at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Account,
    Appearance,
    Notifications,
    App,
    Room,
    Channels,
    Emoji,
    Magic,
    Storage,
    People,
    Access,
    Danger,
}

impl Section {
    pub const ALL: [Self; 12] = [
        Self::Account,
        Self::Appearance,
        Self::Notifications,
        Self::App,
        Self::Room,
        Self::Channels,
        Self::Emoji,
        Self::Magic,
        Self::Storage,
        Self::People,
        Self::Access,
        Self::Danger,
    ];

    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Account => "Account",
            Self::Appearance => "Appearance",
            Self::Notifications => "Notifications",
            Self::App => "App",
            Self::Room => "Name and picture",
            Self::Channels => "Channels",
            Self::Emoji => "Emoji and stickers",
            Self::Magic => "Magic words",
            Self::Storage => "Jam storage",
            Self::People => "Admins and bans",
            Self::Access => "Access",
            Self::Danger => "Danger zone",
        }
    }

    #[must_use]
    pub fn group(self) -> Group {
        match self {
            Self::Account | Self::Appearance | Self::Notifications => Group::User,
            Self::App => Group::App,
            _ => Group::Room,
        }
    }

    /// Only a room's admins see it.
    #[must_use]
    pub fn admin_only(self) -> bool {
        self.group() == Group::Room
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
pub const ENTRIES: [Entry; 28] = [
    e(
        Section::Account,
        "Sign in with Discord",
        "account sign out signed in guest",
    ),
    e(Section::Account, "Sign out", "account log out"),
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
    e(
        Section::Notifications,
        "Notification settings",
        "bell sound mute alerts",
    ),
    e(Section::App, "Close button quits the app", "tray x hide minimise"),
    e(Section::App, "Start with the computer", "startup login boot tray"),
    e(Section::App, "Show in menu bar", "mac tray"),
    e(Section::App, "Show Dock icon", "mac"),
    e(Section::App, "In-game overlay", "game corner hotkey mute deafen voice"),
    e(Section::App, "Version", "update release what's new"),
    e(Section::Room, "Room name", "rename display title address"),
    e(Section::Room, "Room picture", "icon image logo avatar rail"),
    e(Section::Channels, "Text channels", "add delete topic"),
    e(Section::Channels, "Voice channels", "add delete"),
    e(Section::People, "Admins", "make admin remove"),
    e(Section::People, "Kick", "remove someone"),
    e(Section::People, "Ban and unban", "banned address"),
    e(Section::Access, "Room password", "change remove confirm invite only"),
    e(
        Section::Access,
        "Anyone can join without a password",
        "open room public",
    ),
    e(
        Section::Access,
        "People with access",
        "remembered revoke grants remove everyone's",
    ),
    e(Section::Access, "Who can invite", "members admins"),
    e(Section::Danger, "Delete room", "remove forever"),
    e(Section::Channels, "Babytalk", "baby talk"),
    e(Section::Emoji, "Add room emoji", "picture png gif custom name"),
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
];

/// The sections to list, in groups; the room's only for an admin, and Mac's switches only there.
#[must_use]
pub fn sections(admin: bool) -> Vec<(Group, Vec<Section>)> {
    [Group::User, Group::App, Group::Room]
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
