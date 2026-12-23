//! The settings' pickers (today's `asPicker` selects): a button with an icon, the choice and a second line.
use gpui::{AppContext as _, Context, Entity};
use pf_core::Command;
use pf_core::Level;

use super::*;
use crate::views::sounds::Kind;
use crate::widgets::picker::{Choice, Content, Face, Picked, Section as Rows};

/// Today's `QUALITY` labels (sdp.ts).
const QUALITY: [(pf_core::AudioQuality, &str, &str, &str); 3] = [
    (
        pf_core::AudioQuality::Max,
        "max",
        "Max",
        "speech 128 kbps (already sounds like the original), music and instruments 510 kbps",
    ),
    (
        pf_core::AudioQuality::High,
        "high",
        "High",
        "speech 96 kbps, music and instruments 320 kbps",
    ),
    (
        pf_core::AudioQuality::DataSaver,
        "saver",
        "Data saver",
        "speech 64 kbps, music and instruments 128 kbps",
    ),
];

/// Today's Song chats choices.
const SONGS: [(Level, &str); 3] = [
    (Level::All, "All messages"),
    (Level::Mentions, "Only @mentions"),
    (Level::Nothing, "Nothing"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::views) enum Pick {
    Sound,
    Songs,
    Quality,
    Zoom,
}

impl Pick {
    pub(in crate::views) const ALL: [Pick; 4] = [Pick::Sound, Pick::Songs, Pick::Quality, Pick::Zoom];

    pub(super) fn picker(self, cx: &mut Context<Shell>) -> Entity<Picker> {
        let to = cx.weak_entity();
        cx.new(|cx| {
            Picker::new(
                move |picked, _, cx| {
                    if let Picked::Row(key) = picked {
                        to.update(cx, |s, cx| s.setting_picked(self, &key, cx)).ok();
                    }
                },
                cx,
            )
        })
    }
}

impl Shell {
    /// The picker of `which`, while the settings are open.
    pub(in crate::views) fn pick_of(&self, which: Pick) -> Option<Entity<Picker>> {
        crate::widgets::found::also(|| self.pick_words(which));
        self.settings_ui.as_ref().map(|u| u.picks[which as usize].clone())
    }

    /// Each picker's button and rows as things are now.
    pub(super) fn set_picks(&self, cx: &mut Context<Self>) {
        for which in Pick::ALL {
            let content = self.pick_content(which);
            if let Some(p) = self.pick_of(which) {
                p.update(cx, |p, _| p.set(content));
            }
        }
    }

    /// Every choice's name and second line, for a search.
    fn pick_words(&self, which: Pick) -> String {
        let rows = self.pick_rows(which).into_iter();
        rows.map(|(_, name, note, _)| format!("{name} {note}"))
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// (key, name, second line, in use)
    fn pick_rows(&self, which: Pick) -> Vec<(String, String, String, bool)> {
        match which {
            Pick::Sound => {
                let now = self.msg_kind();
                (Kind::ALL.into_iter().enumerate())
                    .map(|(i, k)| (i.to_string(), k.label().into(), String::new(), k == now))
                    .collect()
            }
            Pick::Songs => {
                let now = self.notify_ui.core.song_level();
                SONGS
                    .map(|(l, name)| (l.key().into(), name.into(), String::new(), l == now))
                    .into()
            }
            Pick::Quality => {
                let now = self.room.call.quality;
                QUALITY
                    .map(|(q, key, name, note)| (key.into(), name.into(), note.into(), q == now))
                    .into()
            }
            Pick::Zoom => ZOOMS
                .iter()
                .map(|z| (z.to_string(), format!("{z}%"), String::new(), *z == self.prefs.zoom))
                .collect(),
        }
    }

    fn pick_content(&self, which: Pick) -> Content {
        let rows = self.pick_rows(which);
        let (icon, title) = match which {
            Pick::Sound => ("bell-ring", "Message sound choice"),
            Pick::Songs => ("bell", "Song chats"),
            Pick::Quality => ("audio-lines", "Audio quality"),
            Pick::Zoom => ("search", "Zoom"),
        };
        let (name, note) = rows
            .iter()
            .find(|r| r.3)
            .map_or_else(Default::default, |r| (r.1.clone(), r.2.clone()));
        Content {
            face: Face {
                label: format!("{title}: {name}"),
                tip: if note.is_empty() { name.clone() } else { note.clone() },
                lines: (name, note),
                selector: format!("pick-{}", title.to_lowercase().replace(' ', "-")),
                icon: Some(icon),
                ..Face::default()
            },
            title: title.into(),
            sections: vec![Rows {
                rows: rows
                    .into_iter()
                    .map(|(key, name, note, picked)| Choice {
                        label: format!("{title}: {name}"),
                        key,
                        name,
                        note,
                        picked,
                        icon: Some(icon),
                        ..Choice::default()
                    })
                    .collect(),
                ..Rows::default()
            }],
            ..Content::default()
        }
    }

    fn setting_picked(&mut self, which: Pick, key: &str, cx: &mut Context<Self>) {
        match which {
            Pick::Sound => {
                let Some(k) = key.parse().ok().and_then(|i: usize| Kind::ALL.get(i).copied()) else {
                    return;
                };
                self.notify_ui.sound_error = None;
                // "Custom file…" with none yet asks for one
                if k == Kind::Custom && self.msg_file_name().is_none() {
                    return Shell::pick_msg_file(cx);
                }
                self.set_msg_kind(k);
            }
            Pick::Songs => {
                let Some(l) = Level::parse(key) else { return };
                self.notify_ui.core.set_song_level(l);
                self.paint_unread(false, cx);
            }
            Pick::Quality => {
                let Some(&(q, ..)) = QUALITY.iter().find(|q| q.1 == key) else {
                    return;
                };
                self.send_command(Command::SetAudioQuality(q));
                self.set_prefs(|p| p.audio_quality = q, cx);
            }
            Pick::Zoom => {
                let Ok(z) = key.parse() else { return };
                self.set_prefs(|p| p.zoom = z, cx);
            }
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::views::harness::shell;

    #[gpui::test]
    fn a_picked_song_chat_level_is_kept_and_shown(cx: &mut gpui::TestAppContext) {
        let h = shell("song-pick", false, cx);
        h.window
            .update(cx, |s, _, cx| {
                s.setting_picked(Pick::Songs, "mentions", cx);
                assert_eq!(s.notify_ui.core.song_level(), Level::Mentions);
                assert_eq!(s.pick_content(Pick::Songs).face.lines.0, "Only @mentions");
                s.setting_picked(Pick::Songs, "nonsense", cx);
                assert_eq!(s.notify_ui.core.song_level(), Level::Mentions);
            })
            .unwrap();
    }

    #[gpui::test]
    fn the_mute_blip_follows_its_switch(cx: &mut gpui::TestAppContext) {
        let h = shell("mute-blip", false, cx);
        h.window
            .update(cx, |s, _, cx| {
                assert!(!s.blip_rules(true, cx).off);
                s.notify_ui.core.set_switch(pf_core::notify::Switch::MuteSound, false);
                assert!(s.blip_rules(true, cx).off);
            })
            .unwrap();
    }
}
