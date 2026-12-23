//! What User settings keep on this device: `settings.json` in Next's settings folder (ADR-040). Not secrets: saved room
//! passwords live in `rooms.json` (see `rooms.rs`).
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::palette::{Theme, parse_hex};

/// The zoom steps the picker offers, in percent.
pub const ZOOMS: [u32; 8] = [75, 90, 100, 110, 125, 150, 175, 200];

/// User settings, with today's defaults for anything missing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
#[allow(clippy::struct_excessive_bools)] // one switch per setting
pub struct Prefs {
    /// The theme's key (an unknown one is Dark).
    pub theme: String,
    /// `#rrggbb`, or none for the theme's own.
    pub accent: Option<String>,
    /// Percent; one of [`ZOOMS`].
    pub zoom: u32,
    /// The window's X quits instead of hiding to the tray.
    pub close_quits: bool,
    /// Launch hidden in the tray when the computer starts (installed app).
    pub start_with_computer: bool,
    /// Mac: the icon in the menu bar.
    pub show_menu_bar: bool,
    /// Mac: the Dock icon.
    pub show_dock_icon: bool,
    /// Windows: the one-time "still running in the tray" balloon was shown.
    pub tray_hint_shown: bool,
    /// The in-game overlay (off until you turn it on): who is in your call, over your game.
    pub overlay: bool,
    /// Its corner of the main display (`ingame::Corner`'s key).
    pub overlay_corner: String,
    /// "Not now" on the one-time sign-in hint: never shown again.
    pub signin_hint_off: bool,
    /// A private server's join card: "Join a room another way" was left open.
    pub join_another_way: bool,
    /// A song opens in its own window, so chat and voice stay beside it (#867); off: inside the main window.
    pub jam_own_window: bool,
    /// Audio quality, per device (uplinks differ): Max by default.
    pub audio_quality: pf_core::AudioQuality,
    /// Max everything: speech at the music rate too (off by default).
    pub max_all: bool,
    /// The soundboard's volume, only for you: a gain, 0 to 1 (today's `soundVolume`).
    pub sound_volume: f32,
    /// The voice buffer: Lowest latency by default.
    pub voice_buffer: pf_core::VoiceBuffer,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            theme: Theme::Dark.key().into(),
            accent: None,
            zoom: 100,
            close_quits: false,
            start_with_computer: false,
            show_menu_bar: true,
            show_dock_icon: true,
            tray_hint_shown: false,
            overlay: false,
            overlay_corner: crate::ingame::Corner::default().key().into(),
            signin_hint_off: false,
            join_another_way: false,
            jam_own_window: true,
            audio_quality: pf_core::AudioQuality::Max,
            max_all: false,
            sound_volume: 0.5,
            voice_buffer: pf_core::VoiceBuffer::Lowest,
        }
    }
}

impl Prefs {
    /// The theme, Dark when the saved key is unknown.
    #[must_use]
    pub fn theme(&self) -> Theme {
        Theme::from_key(&self.theme)
    }

    /// The accent, when a valid one is saved.
    #[must_use]
    pub fn accent_rgb(&self) -> Option<u32> {
        self.accent.as_deref().and_then(parse_hex)
    }

    /// The saved zoom, or 100 when it isn't a step we offer (a hand-edited file).
    #[must_use]
    pub fn zoom_pct(&self) -> u32 {
        if ZOOMS.contains(&self.zoom) { self.zoom } else { 100 }
    }

    /// The next (or previous) zoom step; stays at the ends.
    #[must_use]
    pub fn zoom_step(&self, up: bool) -> u32 {
        let i = ZOOMS.iter().position(|z| *z == self.zoom_pct()).unwrap_or(2);
        ZOOMS[if up {
            (i + 1).min(ZOOMS.len() - 1)
        } else {
            i.saturating_sub(1)
        }]
    }
}

/// The file's place.
#[must_use]
pub fn path(dir: &Path) -> PathBuf {
    dir.join("settings.json")
}

/// Reads the settings; a missing or damaged file gives the defaults (a damaged one is set aside like `rooms.json`).
#[must_use]
pub fn load(dir: &Path) -> Prefs {
    crate::rooms::read_json(&path(dir))
}

/// Writes the settings through a temp file and a rename.
pub fn save(dir: &Path, p: &Prefs) -> io::Result<()> {
    crate::rooms::write_atomic(&path(dir), serde_json::to_string_pretty(p)?.as_bytes())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn settings_survive_a_restart_and_odd_values_fall_back() {
        let dir = std::env::temp_dir().join(format!("pf-prefs-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        assert_eq!(load(&dir), Prefs::default());
        let p = Prefs {
            theme: "midnight".into(),
            accent: Some("#14b8a6".into()),
            zoom: 150,
            close_quits: true,
            audio_quality: pf_core::AudioQuality::DataSaver,
            max_all: true,
            voice_buffer: pf_core::VoiceBuffer::Smoothest,
            ..Prefs::default()
        };
        save(&dir, &p).unwrap();
        assert_eq!(load(&dir), p);
        assert_eq!((p.theme(), p.accent_rgb()), (Theme::Midnight, Some(0x0014_b8a6)));
        fs::write(path(&dir), r#"{"theme":"x","zoom":33,"accent":"red"}"#).unwrap();
        let odd = load(&dir);
        assert_eq!(
            (odd.theme(), odd.accent_rgb(), odd.zoom_pct()),
            (Theme::Dark, None, 100)
        );
        assert_eq!((odd.zoom_step(true), odd.zoom_step(false)), (110, 90));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn zoom_steps_stop_at_the_ends() {
        let mut p = Prefs {
            zoom: 200,
            ..Prefs::default()
        };
        assert_eq!(p.zoom_step(true), 200);
        p.zoom = 75; // a plain field set on purpose
        assert_eq!(p.zoom_step(false), 75);
    }
}
