//! The settings sections and their search (today's renderer/settings-nav.ts): one grouped list, User and Room settings in the
//! same window; a search hit names a section and the control in it.
#![allow(missing_docs)] // each variant is its own label (see `label`)

use crate::widgets::found::Row;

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

    /// One card with no row of its own to land on: a hit lands on the card.
    #[must_use]
    pub fn whole_card(self) -> bool {
        !matches!(
            self,
            Self::Profile
                | Self::Voice
                | Self::Appearance
                | Self::App
                | Self::Room
                | Self::Channels
                | Self::Who
                | Self::Danger
        )
    }

    /// Only a room's admins see it.
    #[must_use]
    pub fn admin_only(self) -> bool {
        matches!(self.group(), Group::Room | Group::People)
    }
}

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

/// A search hit: a row, or a whole section (today's `searchSettings`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub section: Section,
    /// The row's name, or the section's.
    pub label: String,
    pub row: bool,
    /// What the page scrolls to; `None`: the section's top.
    pub spot: Option<&'static str>,
}

/// Each word of `q` in a section's name, in a row's name and help, or, for a section with no row that has them all, in
/// anything it says.
#[must_use]
pub fn search(q: &str, sections: &[(Section, Vec<Row>)]) -> Vec<Hit> {
    let words: Vec<String> = q.split_whitespace().map(str::to_lowercase).collect();
    if words.is_empty() {
        return vec![];
    }
    let has = |text: &str| {
        let text = text.to_lowercase();
        words.iter().all(|w| text.contains(w.as_str()))
    };
    let mut hits = Vec::new();
    for (section, rows) in sections {
        let (section, title) = (*section, section.label());
        let whole = section.whole_card().then_some(title);
        let found: Vec<&Row> = rows
            .iter()
            .filter(|r| has(&format!("{} {}", r.label, r.help)))
            .collect();
        let all = || {
            rows.iter()
                .fold(title.to_owned(), |t, r| format!("{t} {} {}", r.label, r.help))
        };
        if has(title) || (found.is_empty() && has(&all())) {
            hits.push(Hit {
                section,
                label: title.to_owned(),
                row: false,
                spot: whole,
            });
        }
        hits.extend(found.into_iter().map(|r| Hit {
            section,
            label: r.label.clone(),
            row: true,
            spot: r.spot.or(whole),
        }));
    }
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(label: &str, help: &str) -> Row {
        Row {
            label: label.into(),
            help: help.into(),
            spot: None,
        }
    }

    #[test]
    fn a_member_sees_no_room_sections() {
        assert!(sections(false).iter().all(|(g, _)| *g != Group::Room));
        assert!(sections(true).iter().any(|(g, _)| *g == Group::Room));
    }

    #[test]
    fn search_finds_rows_by_name_and_help_and_sections_by_name() {
        let all = [
            (Section::Sounds, vec![row("Join and leave", "A blip")]),
            (Section::Voice, vec![row("Audio quality", "What you send friends")]),
        ];
        let labels = |q| search(q, &all).into_iter().map(|h| h.label).collect::<Vec<_>>();
        assert_eq!(labels("sounds"), ["Sounds"]);
        assert_eq!(labels("send friends"), ["Audio quality"]);
        // words from two places of one section: the section
        assert_eq!(labels("sounds blip"), ["Sounds"]);
        assert_eq!(labels("   "), [""; 0]);
        assert_eq!(labels("zzz"), [""; 0]);
    }
}
