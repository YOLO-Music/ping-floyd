#![allow(clippy::unreadable_literal, missing_docs)] // colours as 0xRRGGBB, a field per palette slot
//! Themes and the accent colour (User settings > Appearance; today's renderer/theme.ts).
//! The shell reads the palette in force with [`current`]; [`apply`] swaps it when the choice (or the OS) changes.
use std::sync::Mutex;

/// A theme the user can pick.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Theme {
    #[default]
    Dark,
    Slate,
    Blurple,
    Midnight,
    Aubergine,
    Light,
    Contrast,
    /// Dark or Light from the OS, live.
    System,
}

impl Theme {
    /// Every theme, in the gallery's order.
    pub const ALL: [Self; 8] = [
        Self::Dark,
        Self::Slate,
        Self::Midnight,
        Self::Aubergine,
        Self::Light,
        Self::Contrast,
        Self::Blurple,
        Self::System,
    ];

    /// The key kept in the settings file (today's `localStorage.theme`).
    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Slate => "slate",
            Self::Blurple => "blurple",
            Self::Midnight => "midnight",
            Self::Aubergine => "aubergine",
            Self::Light => "light",
            Self::Contrast => "contrast",
            Self::System => "system",
        }
    }

    /// The name the gallery shows.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Dark => "Ping Floyd Dark",
            Self::Slate => "Slate",
            Self::Blurple => "Blurple",
            Self::Midnight => "Midnight",
            Self::Aubergine => "Aubergine",
            Self::Light => "Light",
            Self::Contrast => "High contrast",
            Self::System => "Follow system",
        }
    }

    /// A saved key; none, or one we don't know, is Dark.
    #[must_use]
    pub fn from_key(k: &str) -> Self {
        Self::ALL.into_iter().find(|t| t.key() == k).unwrap_or_default()
    }

    /// `System` becomes Dark or Light from the OS.
    #[must_use]
    pub fn resolve(self, os_dark: bool) -> Self {
        match (self, os_dark) {
            (Self::System, true) => Self::Dark,
            (Self::System, false) => Self::Light,
            (t, _) => t,
        }
    }

    fn light(self) -> bool {
        matches!(self, Self::Light | Self::Aubergine)
    }
}

/// The colours the shell draws with (`0xRRGGBB`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    pub bg: u32,
    pub panel: u32,
    pub row: u32,
    pub text: u32,
    /// Buttons, the selected row.
    pub accent: u32,
    /// Text on a button.
    pub on_accent: u32,
    /// Links and focus rings.
    pub link: u32,
    pub error: u32,
    /// The rail and your row: a step darker than the panel.
    pub deep: u32,
    /// Text fields and the message box: halfway from the background to a row (today's `--input`).
    pub input: u32,
    /// Quieter text (topics, hints), 4.5:1 on the background, a panel and a row.
    pub muted: u32,
    /// The keyboard focus ring: 3:1 on every surface, as a control's boundary needs.
    pub focus: u32,
    /// A message row under the pointer (today's `--hover-msg`).
    pub hover: u32,
    /// Good-news and caution text (the person card's "In Lounge" and "Idle" chips), 4.5:1 on the background.
    pub positive: u32,
    pub caution: u32,
}

impl Palette {
    /// The palette for a resolved theme (never `System`: resolve it first).
    #[must_use]
    pub fn of(t: Theme) -> Self {
        let (bg, panel, row, text, accent, on_accent, error) = match t {
            Theme::Dark | Theme::System => (
                0x31_3338, 0x2b_2d31, 0x40_4249, 0xdb_dee1, 0x58_65f2, 0xff_ffff, 0xfa_777c,
            ),
            Theme::Slate => (0x1f2933, 0x2b3a47, 0x3e4c59, 0xe4e7eb, 0x7cc4fa, 0x1f2933, 0xf68e8e),
            Theme::Midnight => (0x0b0d17, 0x151a2c, 0x232a45, 0xd5dbf5, 0x7b9cff, 0x0b0d17, 0xff8fa3),
            Theme::Aubergine => (0xf6f0f8, 0xe8dbee, 0xd7c3e0, 0x2d1b33, 0x7b3f8f, 0xffffff, 0xb3261e),
            Theme::Light => (0xffffff, 0xf0f1f4, 0xdfe2e8, 0x1f2328, 0x0b5cb5, 0xffffff, 0xb3261e),
            Theme::Contrast => (0x000000, 0x0a0a0a, 0x262626, 0xffffff, 0xffff66, 0x000000, 0xff8a8a),
            Theme::Blurple => (0x2b2d5b, 0x3a3d7a, 0x4a4e94, 0xeef0ff, 0x8f9bff, 0x1a1c3d, 0xffb3c1),
        };
        let deep = mix(panel, 0x00_0000, if t.light() { 0.07 } else { 0.3 });
        Self {
            bg,
            panel,
            row,
            text,
            accent,
            on_accent,
            link: accent,
            error,
            deep,
            input: mix(bg, row, 0.5),
            muted: [bg, panel, row, deep]
                .into_iter()
                .fold(mix(text, bg, 0.35), |c, on| reach_contrast(c, on, 4.5, text)),
            focus: [bg, panel, row]
                .into_iter()
                .fold(accent, |c, on| reach_contrast(c, on, 3.0, text)),
            hover: mix(bg, 0x00_0000, 0.06),
            positive: [bg, panel, deep]
                .into_iter()
                .fold(GREEN, |c, on| reach_contrast(c, on, 4.5, text)),
            caution: [bg, panel, deep]
                .into_iter()
                .fold(AMBER, |c, on| reach_contrast(c, on, 4.5, text)),
        }
    }

    /// This palette with an accent (`#rrggbb`) over it: buttons carry white text and links sit on the background, each
    /// moved toward black or white until the text passes 4.5:1 (7:1 in High contrast), as renderer/theme.ts does.
    #[must_use]
    pub fn with_accent(mut self, theme: Theme, accent: u32) -> Self {
        let min = if theme == Theme::Contrast { 7.0 } else { 4.5 };
        self.accent = reach_contrast(accent, 0xff_ffff, min, 0x00_0000);
        self.on_accent = 0xff_ffff;
        self.link = reach_contrast(accent, self.bg, min, if theme.light() { 0x00_0000 } else { 0xff_ffff });
        self.focus = [self.bg, self.panel, self.row]
            .into_iter()
            .fold(self.link, |c, on| reach_contrast(c, on, 3.0, self.text));
        self
    }
}

/// `a` moved `k` (0..1) of the way to `b`.
#[allow(clippy::many_single_char_names)]
fn mix(a: u32, b: u32, k: f64) -> u32 {
    let (x, y) = (channels(a), channels(b));
    (0..3).fold(0u32, |acc, n| {
        (acc << 8) | ((x[n] + (y[n] - x[n]) * k).round() as u32).min(255)
    })
}

/// `bg` pushed `k` of the way away from `text` (to black under text lighter than mid-grey, white under dark): a button's hover and
/// pressed tints, which keep its text readable.
#[must_use]
pub fn away_from(bg: u32, text: u32, k: f64) -> u32 {
    mix(bg, if luminance(text) > 0.18 { 0x00_0000 } else { 0xff_ffff }, k)
}

fn channels(c: u32) -> [f64; 3] {
    [16, 8, 0].map(|s| f64::from((c >> s) & 0xff))
}

fn luminance(c: u32) -> f64 {
    let [r, g, b] = channels(c).map(|v| {
        let v = v / 255.0;
        if v <= 0.039_28 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    });
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// WCAG contrast of two colours.
#[must_use]
pub fn contrast(a: u32, b: u32) -> f64 {
    let (x, y) = (luminance(a), luminance(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

/// `c` mixed toward `to` in 5% steps until it has `min` contrast on `on`; black or white when none does.
#[must_use]
pub fn reach_contrast(c: u32, on: u32, min: f64, to: u32) -> u32 {
    let (from, dest) = (channels(c), channels(to));
    for i in 0..=20 {
        let k = f64::from(i) / 20.0;
        let m = (0..3).fold(0u32, |acc, n| {
            let v = (from[n] + (dest[n] - from[n]) * k).round() as u32;
            (acc << 8) | v.min(255)
        });
        if contrast(m, on) >= min {
            return m;
        }
    }
    if to == 0 { 0x00_0000 } else { 0xff_ffff }
}

/// Parses `#rrggbb` (any case).
#[must_use]
pub fn parse_hex(s: &str) -> Option<u32> {
    let h = s.strip_prefix('#')?;
    (h.len() == 6 && h.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| u32::from_str_radix(h, 16).ok())
        .flatten()
}

/// Status colours, the same in every theme (today's `--red`, `--green`): badges, Voice connected, Leave.
pub const RED: u32 = 0xda373c;
pub const GREEN: u32 = 0x23a559;
/// The amber lamp (today's `--led-amber`): the Jams flask, Connecting….
pub const AMBER: u32 = 0xf2b33d;
/// A picture's status dots (graphics: 3:1 on the dark themes; the dot sits in a ring of the background).
pub const ONLINE: u32 = 0x23_a55a;
pub const IDLE: u32 = 0xf0_b232;
pub const DND: u32 = 0xf2_3f43;
pub const OFFLINE: u32 = 0x80_848e;

/// The accent swatches (renderer/theme.ts `ACCENTS`).
pub const ACCENTS: [(&str, u32); 8] = [
    ("Blue", 0x1d8cf8),
    ("Teal", 0x14b8a6),
    ("Green", 0x22c55e),
    ("Amber", 0xf59e0b),
    ("Orange", 0xf97316),
    ("Rose", 0xf43f5e),
    ("Pink", 0xec4899),
    ("Purple", 0xa855f7),
];

/// Short for [`current`] at a call site.
pub use self::current as pal;

static CURRENT: Mutex<Option<Palette>> = Mutex::new(None);

/// The palette in force (Dark until [`apply`] says otherwise).
#[must_use]
pub fn current() -> Palette {
    CURRENT
        .lock()
        .ok()
        .and_then(|g| *g)
        .unwrap_or_else(|| Palette::of(Theme::Dark))
}

/// Puts a theme (and accent) in force; the shell repaints after it.
pub fn apply(theme: Theme, accent: Option<u32>, os_dark: bool) {
    let t = theme.resolve(os_dark);
    let p = accent.map_or_else(|| Palette::of(t), |a| Palette::of(t).with_accent(t, a));
    if let Ok(mut g) = CURRENT.lock() {
        *g = Some(p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_or_missing_is_dark_and_system_follows_the_os() {
        assert_eq!(Theme::from_key("nope"), Theme::Dark);
        assert_eq!(Theme::from_key("midnight"), Theme::Midnight);
        assert_eq!(Theme::System.resolve(false), Theme::Light);
        assert_eq!(Theme::System.resolve(true), Theme::Dark);
        assert!(Theme::ALL.iter().all(|t| Theme::from_key(t.key()) == *t));
    }

    #[test]
    fn an_accent_is_moved_until_its_text_is_readable() {
        for t in Theme::ALL.into_iter().filter(|t| *t != Theme::System) {
            let min = if t == Theme::Contrast { 7.0 } else { 4.5 };
            for (_, a) in ACCENTS {
                let p = Palette::of(t).with_accent(t, a);
                assert!(contrast(p.accent, p.on_accent) >= min, "{t:?} {a:x} button");
                assert!(contrast(p.link, p.bg) >= min, "{t:?} {a:x} link");
            }
        }
        assert_eq!(parse_hex("#1D8CF8"), Some(0x1d8cf8));
        assert_eq!(parse_hex("1d8cf8"), None);
        assert_eq!(parse_hex("#12345"), None);
    }

    #[test]
    fn theme_text_is_readable_on_its_own_background() {
        for t in Theme::ALL.into_iter().filter(|t| *t != Theme::System) {
            let p = Palette::of(t);
            assert!(contrast(p.text, p.bg) >= 7.0, "{t:?} text");
            assert!(contrast(p.on_accent, p.accent) >= 4.5, "{t:?} button");
            assert!(contrast(p.error, p.bg) >= 4.5, "{t:?} error");
            for on in [p.bg, p.panel, p.row, p.input, p.deep] {
                assert!(contrast(p.muted, on) >= 4.5, "{t:?} muted on {on:06x}");
                if on != p.input && on != p.deep {
                    assert!(contrast(p.focus, on) >= 3.0, "{t:?} focus on {on:06x}");
                }
                assert!(contrast(p.text, on) >= 4.5, "{t:?} text on {on:06x}");
            }
            assert!(
                contrast(p.positive, p.bg) >= 4.5 && contrast(p.caution, p.bg) >= 4.5,
                "{t:?} chips"
            );
        }
    }
}
