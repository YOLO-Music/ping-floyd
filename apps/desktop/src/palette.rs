#![allow(clippy::unreadable_literal, missing_docs)] // colours as 0xRRGGBB, a field per token
//! Themes, the accent colour and every colour token (today's renderer/tokens.css and theme.ts).
//!
//! Translating a CSS rule: `var(--name)` is `pal().name` in `snake_case`, drawn with `rgb(..)`. Except:
//! `--bg-2`/`--surface` = `panel`, `--bg-3`/`--panel` = `deep`, `--hover` = `row`, `--msg-hover` = `hover`,
//! `--danger-text` = `error`, `--led-green-text` = `positive`, `--led-amber-text` = `caution`,
//! `--header` = `header()`, `--channel-name` = `channel_name()`.
//! `line`, `line_2`, `wash_0..2`, `chip`, `scroll`, `scroll_hover` are translucent `0xRRGGBBAA`: draw them with `rgba(..)`.
//! Aubergine's dark rail and sidebar: hold [`side_scope`] while building them.
//! Sizes, type, radii and shadows are in `widgets::tokens`; hover, press and enter motion in `widgets::motion`.
use std::cell::Cell;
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

macro_rules! tokens {
    ($($f:ident $css:literal,)*) => {
        /// The colours the shell draws with (`0xRRGGBB`; the translucent ones `0xRRGGBBAA`).
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub struct Palette {
            /// The resolved theme.
            pub theme: Theme,
            /// Blurple's own header and channel-name colours.
            header: Option<u32>,
            channel_name: Option<u32>,
            $(pub $f: u32,)*
        }

        impl Palette {
            /// Every token by its CSS name.
            #[cfg(test)]
            fn named(&self) -> Vec<(&'static str, u32)> {
                let mut v = vec![$(($css, self.$f),)*];
                v.extend(self.header.map(|c| ("--header", c)));
                v.extend(self.channel_name.map(|c| ("--channel-name", c)));
                v
            }
        }
    };
}

tokens! {
    bg "--bg", panel "--bg-2", deep "--bg-3", text "--text", muted "--muted",
    accent "--accent", green "--green", red "--red",
    well "--well", raised "--raised", line "--line", line_2 "--line-2",
    row "--hover", input "--input", hover "--msg-hover", link "--link", focus "--focus", error "--danger-text",
    baby_bg "--baby-bg",
    text_2 "--text-2", secondary "--secondary", raised_hover "--raised-hover", panel_2 "--panel-2",
    led_green "--led-green", led_amber "--led-amber", led_red "--led-red", led_listen "--led-listen",
    led_low "--led-low", led_off "--led-off",
    positive "--led-green-text", caution "--led-amber-text", led_listen_text "--led-listen-text",
    led_low_text "--led-low-text", led_red_text "--led-red-text", led_yellow_text "--led-yellow-text",
    accent_text "--accent-text", accent_hover "--accent-hover", red_pressed "--red-pressed", mention "--mention",
    on_accent "--on-accent", knob "--knob", knob_edge "--knob-edge", chip_hover "--chip-hover",
    video_bg "--video-bg", green_fill "--green-fill", discord "--discord",
    muted_2 "--muted-2", st_idle "--st-idle", st_offline "--st-offline", mention_text "--mention-text",
    lcd_text "--lcd-text", viewer_text "--viewer-text", danger_hover "--danger-hover", ink "--ink",
    wash_0 "--wash-0", wash_1 "--wash-1", wash_2 "--wash-2", chip "--chip",
    float "--float", scroll "--scroll", scroll_hover "--scroll-hover", hi_line "--hi-line",
}

/// `:root` in tokens.css.
const DARK: Palette = Palette {
    theme: Theme::Dark,
    header: None,
    channel_name: None,
    bg: 0x313338,
    panel: 0x2b2d31,
    deep: 0x1e1f22,
    text: 0xdbdee1,
    muted: 0x949ba4,
    accent: 0x5865f2,
    green: 0x23a559,
    red: 0xda373c,
    well: 0x111214,
    raised: 0x35373c,
    line: 0xffffff0f,
    line_2: 0xffffff1f,
    row: 0x404249,
    input: 0x383a40,
    hover: 0x2e3035,
    link: 0x00a8fc,
    focus: 0x00a8fc,
    error: 0xfa777c,
    baby_bg: 0x5a4150,
    text_2: 0xb5bac1,
    secondary: 0x4e5058,
    raised_hover: 0x3f4147,
    panel_2: 0x232428,
    led_green: 0x3ecf6e,
    led_amber: 0xf2b33d,
    led_red: 0xef4d4d,
    led_listen: 0x00a8fc,
    led_low: 0xa970ff,
    led_off: 0x4e5058,
    positive: 0x6be39a,
    caution: 0xffc966,
    led_listen_text: 0x5cc8ff,
    led_low_text: 0xc9a8ff,
    led_red_text: 0xff8a8c,
    led_yellow_text: 0xffd866,
    accent_text: 0xa5adff,
    accent_hover: 0x4752c4,
    red_pressed: 0xc42b2f,
    mention: 0xf0b232,
    on_accent: 0xffffff,
    knob: 0xffffff,
    knob_edge: 0x000000,
    chip_hover: 0x000000,
    video_bg: 0x000000,
    green_fill: 0x177a42,
    discord: 0x5865f2,
    muted_2: 0xa3a9b2,
    st_idle: 0xf0b232,
    st_offline: 0x80848e,
    mention_text: 0xc9cdfb,
    lcd_text: 0xdff3ff,
    viewer_text: 0xc4c9ce,
    danger_hover: 0xffa3a6,
    ink: 0x111214,
    wash_0: 0xffffff06,
    wash_1: 0xffffff0d,
    wash_2: 0xffffff17,
    chip: 0x000000b3,
    float: 0x2b2d31,
    scroll: 0xffffff29,
    scroll_hover: 0xffffff47,
    hi_line: 0xffffff,
};

/// `[data-scheme="light"]`, and the light accent's rule under it.
const LIGHT: Palette = Palette {
    theme: Theme::Light,
    bg: 0xffffff,
    panel: 0xf2f3f5,
    deep: 0xe3e5e8,
    text: 0x313338,
    muted: 0x5c5e66,
    well: 0xd7d9dd,
    raised: 0xffffff,
    line: 0x00000014,
    line_2: 0x00000029,
    row: 0xe0e1e5,
    input: 0xebedef,
    hover: 0xf5f6f7,
    focus: 0x006ce7,
    error: 0xc4272c,
    baby_bg: 0xfde8f0,
    text_2: 0x4e5058,
    secondary: 0x6d6f78,
    raised_hover: 0xebedef,
    panel_2: 0xebedef,
    led_off: 0xb5bac1,
    positive: 0x0d6b34,
    caution: 0x7a4a00,
    led_listen_text: 0x005c8f,
    led_low_text: 0x6431c4,
    led_red_text: 0x9c1a1e,
    led_yellow_text: 0x6b5200,
    wash_0: 0x00000006,
    wash_1: 0x0000000a,
    wash_2: 0x0000000f,
    scroll: 0x00000033,
    scroll_hover: 0x00000059,
    hi_line: 0x1e1f22,
    float: 0xffffff,
    accent: 0x5865f2,
    accent_hover: 0x4752c4,
    link: 0x0058c4,
    accent_text: 0x3640b8,
    ..DARK
};

const BLURPLE: Palette = Palette {
    theme: Theme::Blurple,
    well: 0x1e1f22,
    float: 0x111214,
    line: 0x1f2023ff,
    line_2: 0x3f4147ff,
    raised_hover: 0x404249,
    red: 0xda393c,
    red_pressed: 0xa12828,
    green: 0x23a55a,
    header: Some(0xf2f3f5),
    channel_name: Some(0x93969f),
    ..DARK
};

const SLATE: Palette = Palette {
    theme: Theme::Slate,
    well: 0x232428,
    raised: 0x383a40,
    line: 0xffffff08,
    line_2: 0xffffff12,
    ..DARK
};

const MIDNIGHT: Palette = Palette {
    theme: Theme::Midnight,
    bg: 0x000000,
    panel: 0x0b0b0d,
    deep: 0x000000,
    well: 0x000000,
    panel_2: 0x070708,
    float: 0x111214,
    raised: 0x16171a,
    raised_hover: 0x1f2024,
    row: 0x1d1e22,
    input: 0x17181b,
    hover: 0x0b0b0d,
    secondary: 0x2e3035,
    line: 0xffffff14,
    line_2: 0xffffff24,
    ..DARK
};

const CONTRAST: Palette = Palette {
    theme: Theme::Contrast,
    bg: 0x000000,
    panel: 0x0a0a0a,
    deep: 0x000000,
    well: 0x000000,
    panel_2: 0x0a0a0a,
    float: 0x0a0a0a,
    text: 0xffffff,
    muted: 0xd0d0d0,
    text_2: 0xe8e8e8,
    raised: 0x141414,
    raised_hover: 0x262626,
    row: 0x2a2a2a,
    input: 0x1a1a1a,
    hover: 0x141414,
    secondary: 0x3a3a3a,
    line: 0xa0a0a0ff,
    line_2: 0xc8c8c8ff,
    accent: 0x3b44c2,
    accent_hover: 0x2f369b,
    link: 0x9db4ff,
    accent_text: 0xb8c4ff,
    focus: 0xffd60a,
    error: 0xffa3a5,
    wash_1: 0xffffff1f,
    wash_2: 0xffffff33,
    ..DARK
};

const AUBERGINE: Palette = Palette {
    theme: Theme::Aubergine,
    accent: 0x1164a3,
    accent_hover: 0x0d5085,
    link: 0x1164a3,
    accent_text: 0x1164a3,
    focus: 0x1164a3,
    ..LIGHT
};

/// Aubergine's `.rail, .sidebar`: a dark set over the light one.
const AUBERGINE_SIDE: Palette = Palette {
    bg: 0x4d1d4e,
    panel: 0x3f0e40,
    deep: 0x350d36,
    panel_2: 0x350d36,
    well: 0x2c0a2d,
    text: 0xffffff,
    muted: 0xcfc3cf,
    text_2: 0xe8dfe8,
    raised: 0x4d1d4e,
    raised_hover: 0x5a2a5b,
    row: 0x521f53,
    input: 0x522653,
    hover: 0x4d1d4e,
    secondary: 0x6a3c6b,
    focus: 0xffffff,
    link: 0xa9d6ff,
    line: 0xffffff1a,
    line_2: 0xffffff2e,
    led_off: 0x6a3c6b,
    positive: 0x6be39a,
    caution: 0xffc966,
    led_listen_text: 0x5cc8ff,
    led_low_text: 0xc9a8ff,
    led_red_text: 0xff8a8c,
    led_yellow_text: 0xffd866,
    wash_0: 0xffffff06,
    wash_1: 0xffffff0d,
    wash_2: 0xffffff17,
    scroll: 0xffffff29,
    scroll_hover: 0xffffff47,
    hi_line: 0xffffff,
    ..AUBERGINE
};

impl Palette {
    /// The palette for a resolved theme (never `System`: resolve it first).
    #[must_use]
    pub fn of(t: Theme) -> Self {
        match t {
            Theme::Dark | Theme::System => DARK,
            Theme::Slate => SLATE,
            Theme::Blurple => BLURPLE,
            Theme::Midnight => MIDNIGHT,
            Theme::Aubergine => AUBERGINE,
            Theme::Light => LIGHT,
            Theme::Contrast => CONTRAST,
        }
    }

    /// The rail's and sidebar's palette: this one, except under Aubergine.
    #[must_use]
    pub fn side(&self) -> Self {
        if self.theme != Theme::Aubergine {
            return *self;
        }
        // a picked accent stays; the sidebar keeps its own link and focus
        Self {
            accent: self.accent,
            accent_hover: self.accent_hover,
            accent_text: self.accent_text,
            ..AUBERGINE_SIDE
        }
    }

    /// Titles: `--header`, else the text colour.
    #[must_use]
    pub fn header(&self) -> u32 {
        self.header.unwrap_or(self.text)
    }

    /// Channel names: `--channel-name`, else muted.
    #[must_use]
    pub fn channel_name(&self) -> u32 {
        self.channel_name.unwrap_or(self.muted)
    }

    /// The voice bar's green and its Connecting amber: the darker text inks on a light theme (`[data-scheme="light"]`).
    #[must_use]
    pub fn voice_ok(&self) -> u32 {
        if self.light() { self.positive } else { self.green }
    }

    #[must_use]
    pub fn voice_wait(&self) -> u32 {
        if self.light() { self.caution } else { self.led_amber }
    }

    /// Light or Aubergine (today's `data-scheme="light"`).
    #[must_use]
    pub fn light(&self) -> bool {
        self.theme.light()
    }

    /// This palette with an accent (`#rrggbb`) over it, as theme.ts `accentTokens`: buttons carry white text and links
    /// sit on the background, each moved toward black or white until the text passes 4.5:1 (7:1 in High contrast).
    #[must_use]
    pub fn with_accent(mut self, accent: u32) -> Self {
        let min = if self.theme == Theme::Contrast { 7.0 } else { 4.5 };
        self.accent = reach_contrast(accent, 0xff_ffff, min, 0x00_0000);
        // color-mix(in srgb, btn 82%, #000)
        self.accent_hover = mix(self.accent, 0x00_0000, 0.18);
        let to = if self.light() { 0x00_0000 } else { 0xff_ffff };
        self.link = reach_contrast(accent, self.bg, min, to);
        self.accent_text = self.link;
        self.focus = self.link;
        self
    }
}

/// `a` moved `k` (0..1) of the way to `b`.
#[allow(clippy::many_single_char_names)]
pub(crate) fn mix(a: u32, b: u32, k: f64) -> u32 {
    let (x, y) = (channels(a), channels(b));
    (0..3).fold(0u32, |acc, n| {
        (acc << 8) | ((x[n] + (y[n] - x[n]) * k).round() as u32).min(255)
    })
}

#[cfg(test)]
thread_local! {
    /// Lets a test take the Windows highlight's path (its text colour) anywhere.
    pub(crate) static WINDOWS_INK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The page's highlight of selected text, and the colour it writes that text in. Measured on today's page in Chrome:
/// Windows paints one blue at 80 % with white text in both themes; macOS tints and leaves the text its colour.
pub fn selection() -> (gpui::Rgba, Option<gpui::Hsla>) {
    #[cfg(test)]
    let forced = WINDOWS_INK.get();
    #[cfg(not(test))]
    let forced = false;
    if cfg!(windows) || forced {
        (gpui::rgba(0x0041_c5cc), Some(gpui::white()))
    } else {
        (
            gpui::rgb(if current().light() { 0x00b3_d7fe } else { 0x003c_597a }),
            None,
        )
    }
}

/// CSS `filter: brightness(k)`: every channel times `k`.
#[must_use]
pub fn brightness(c: u32, k: f64) -> u32 {
    channels(c)
        .into_iter()
        .fold(0, |acc, v| (acc << 8) | ((v * k).round() as u32).min(255))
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

/// Status colours for what draws the same in every theme (today's `--red`, `--green`, `--led-amber`).
pub const RED: u32 = 0xda373c;
pub const GREEN: u32 = 0x23a559;
pub const AMBER: u32 = 0xf2b33d;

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

thread_local! {
    static SIDE: Cell<bool> = const { Cell::new(false) };
}

/// While it lives, [`current`] is the rail's and sidebar's palette. See [`side_scope`].
pub struct SideScope(bool);

impl Drop for SideScope {
    fn drop(&mut self) {
        SIDE.set(self.0);
    }
}

/// `let _side = palette::side_scope();` while building the rail or the sidebar (and set their text colour again).
#[must_use]
pub fn side_scope() -> SideScope {
    SideScope(SIDE.replace(true))
}

/// The palette in force (Dark until [`apply`] says otherwise).
#[must_use]
pub fn current() -> Palette {
    let p = CURRENT.lock().ok().and_then(|g| *g).unwrap_or(DARK);
    if SIDE.get() { p.side() } else { p }
}

/// Puts a theme (and accent) in force; the shell repaints after it.
pub fn apply(theme: Theme, accent: Option<u32>, os_dark: bool) {
    let p = Palette::of(theme.resolve(os_dark));
    let p = accent.map_or(p, |a| p.with_accent(a));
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
                let p = Palette::of(t).with_accent(a);
                assert!(contrast(p.accent, p.on_accent) >= min, "{t:?} {a:x} button");
                assert!(contrast(p.link, p.bg) >= min, "{t:?} {a:x} link");
            }
        }
        assert_eq!(parse_hex("#1D8CF8"), Some(0x1d8cf8));
        assert_eq!(parse_hex("1d8cf8"), None);
        assert_eq!(parse_hex("#12345"), None);
    }

    /// today's theme.test.js: text, muted, link and button text 4.5:1 (High contrast 7:1 for text).
    #[test]
    fn theme_text_is_readable_on_its_own_background() {
        for t in Theme::ALL.into_iter().filter(|t| *t != Theme::System) {
            let p = Palette::of(t);
            for p in [p, p.side()] {
                assert!(contrast(p.text, p.bg) >= 7.0, "{t:?} text");
                assert!(contrast(p.muted, p.bg) >= 4.5, "{t:?} muted");
                assert!(contrast(p.link, p.bg) >= 4.5, "{t:?} link");
                assert!(contrast(p.on_accent, p.accent) >= 4.5, "{t:?} button");
            }
            assert!(contrast(p.error, p.bg) >= 4.0, "{t:?} error");
        }
    }

    /// The `--name: value` pairs of the tokens.css rule whose selector list starts with `selector`.
    fn rule<'a>(css: &'a str, selector: &str) -> Vec<(&'a str, &'a str)> {
        let block = css
            .split('}')
            .filter_map(|b| b.split_once('{'))
            // a selector ending in a comma matches the start of a selector list
            .find(|(sel, _)| {
                sel.lines()
                    .last()
                    .map(str::trim)
                    .is_some_and(|l| l == selector || (selector.ends_with(',') && l.starts_with(selector)))
            })
            .unwrap_or_else(|| panic!("no rule {selector}"));
        block
            .1
            .split(';')
            .filter_map(|d| d.split_once(':'))
            .map(|(k, v)| (k.trim(), v.trim()))
            .filter(|(k, _)| k.starts_with("--"))
            .collect()
    }

    fn colour(v: &str) -> Option<u32> {
        if let Some(h) = v.strip_prefix('#') {
            let h = if h.len() == 3 {
                h.chars().flat_map(|c| [c, c]).collect()
            } else {
                h.to_string()
            };
            return u32::from_str_radix(&h, 16).ok();
        }
        let n: Vec<f64> = v
            .strip_prefix("rgba(")?
            .strip_suffix(')')?
            .split(',')
            .filter_map(|x| x.trim().parse().ok())
            .collect();
        let a = (n.get(3)? * 255.0).round() as u32;
        Some(((n[0] as u32) << 24) | ((n[1] as u32) << 16) | ((n[2] as u32) << 8) | a)
    }

    /// [`colour`], with an alpha byte on the tokens that are translucent in some theme.
    fn token(name: &str, v: &str) -> Option<u32> {
        let c = colour(v)?;
        let translucent = ["--line", "--wash", "--chip", "--scroll"];
        let exact = name == "--chip-hover";
        let solid_hex = v.starts_with('#') && !exact && translucent.iter().any(|t| name.starts_with(t));
        Some(if solid_hex { (c << 8) | 0xff } else { c })
    }

    #[test]
    fn every_colour_is_the_one_in_tokens_css() {
        let raw = include_str!("../../../renderer/tokens.css").replace("\r\n", "\n");
        // comments out
        let css: String = raw
            .split("/*")
            .enumerate()
            .map(|(i, part)| {
                if i == 0 {
                    part
                } else {
                    part.split_once("*/").map_or("", |(_, rest)| rest)
                }
            })
            .collect();
        let light = [r#"[data-scheme="light"],"#, r#"[data-scheme="light"]"#];
        let cascade = |t: Theme| -> std::collections::HashMap<&str, u32> {
            let mut rules = vec![rule(&css, r#":root, [data-scheme="dark"]"#)];
            if t.light() {
                rules.extend(light.map(|s| rule(&css, s)));
            }
            match t {
                Theme::Slate | Theme::Blurple | Theme::Midnight | Theme::Contrast | Theme::Aubergine => {
                    rules.push(rule(&css, &format!("[data-theme=\"{}\"]", t.key())));
                }
                _ => {}
            }
            rules
                .into_iter()
                .flatten()
                .filter_map(|(k, v)| Some((k, token(k, v)?)))
                .collect()
        };
        let check = |p: Palette, want: &std::collections::HashMap<&str, u32>, what: &str| {
            let have: std::collections::HashMap<&str, u32> = p.named().into_iter().collect();
            for (k, v) in want {
                assert_eq!(
                    have.get(k),
                    Some(v),
                    "{what} {k}: want {v:06x}, have {:06x?}",
                    have.get(k)
                );
            }
            assert_eq!(have.len(), want.len(), "{what}: a token tokens.css doesn't have");
        };
        for t in Theme::ALL.into_iter().filter(|t| *t != Theme::System) {
            check(Palette::of(t), &cascade(t), t.key());
        }
        let mut side = cascade(Theme::Aubergine);
        side.extend(
            rule(&css, r#":root[data-theme="aubergine"] :is(.rail, .sidebar),"#)
                .into_iter()
                .filter_map(|(k, v)| Some((k, token(k, v)?))),
        );
        check(Palette::of(Theme::Aubergine).side(), &side, "aubergine sidebar");
    }
}
