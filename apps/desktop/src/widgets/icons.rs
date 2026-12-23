//! Lucide icons (ISC, `assets/icons/LICENSE`), as today's sprite in renderer/index.html: copied from `lucide-static`,
//! built into the binary and tinted with the theme's colours. To add one, copy its `.svg` into `assets/icons/` and name it
//! in `icons!` below.
use std::borrow::Cow;

use gpui::{AssetSource, Rgba, SharedString, Styled as _, Svg, rems, svg};

macro_rules! icons {
    ($($name:literal),* $(,)?) => {
        const ICONS: &[(&str, &[u8])] = &[
            $(($name, include_bytes!(concat!("../../assets/icons/", $name, ".svg")))),*
        ];
    };
}

icons!(
    "user",
    "mail",
    "check-check",
    "scissors",
    "palette",
    "user-x",
    "arrow-up",
    "pin-off",
    "bookmark-x",
    "brackets",
    "moon",
    "badge-idle",
    "st-online",
    "st-idle",
    "st-dnd",
    "st-invisible",
    "arrow-down",
    "image-off",
    "arrow-left",
    "arrow-right-to-line",
    "audio-lines",
    "circle",
    "locate-fixed",
    "magnet",
    "maximize-2",
    "metronome",
    "panel-left",
    "tracks",
    "redo-2",
    "refresh-cw",
    "repeat",
    "skip-back",
    "timer",
    "undo-2",
    "upload",
    "zoom-in",
    "zoom-out",
    "keyboard",
    "at-sign",
    "ban",
    "eye-off",
    "list",
    "list-ordered",
    "bold",
    "italic",
    "underline",
    "strikethrough",
    "code",
    "quote",
    "bell",
    "bell-off",
    "bookmark",
    "calendar-days",
    "check",
    "chevron-down",
    "chevron-left",
    "chevron-up",
    "chevron-right",
    "copy",
    "loader-circle",
    "log-in",
    "discord",
    "external-link",
    "crown",
    "download",
    "ellipsis",
    "file",
    "file-card",
    "file-audio",
    "file-audio-card",
    "grip-vertical",
    "flask-conical",
    "forward",
    "guitar",
    "hash",
    "headphone-off",
    "headphones",
    "link",
    "log-out",
    "mic",
    "mic-off",
    "minus",
    "paperclip",
    "pause",
    "pencil",
    "phone-off",
    "pin",
    "info",
    "message-square",
    "flag",
    "play",
    "plus",
    "reply",
    "screen-share",
    "screen-share-off",
    "search",
    "settings",
    "signal",
    "sliders-vertical",
    "timer",
    "smile",
    "smile-plus",
    "square",
    "trash-2",
    "video",
    "video-card",
    "video-off",
    "users",
    "user-plus",
    "phone",
    "message-circle",
    "menu",
    "music",
    "calendar",
    "caret-down",
    "volume-2",
    "bell-ring",
    "chevrons-up-down",
    "volume-x",
    "camera",
    "badge-idle",
    "st-online",
    "st-idle",
    "st-dnd",
    "st-invisible",
    "swatch-none",
    "x",
);

/// The app's assets: the icons at `icons/<name>.svg`.
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        let name = path.strip_prefix("icons/").and_then(|p| p.strip_suffix(".svg"));
        Ok(ICONS
            .iter()
            .find(|(n, _)| Some(*n) == name)
            .map(|(_, b)| Cow::Borrowed(*b)))
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(ICONS
            .iter()
            .map(|(n, _)| SharedString::from(format!("icons/{n}.svg")))
            .filter(|p| p.starts_with(path))
            .collect())
    }
}

/// An icon `px` square (at 100% zoom) in `color` (`0xRRGGBB`).
#[must_use]
pub fn icon(name: &'static str, px: f32, color: impl Into<Rgba>) -> Svg {
    debug_assert!(ICONS.iter().any(|(n, _)| *n == name), "no icon {name}");
    svg()
        .path(SharedString::from(format!("icons/{name}.svg")))
        .size(rems(px / 16.))
        .flex_none()
        .text_color(color.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_loads_and_is_an_svg() {
        for (n, _) in ICONS {
            let b = Assets.load(&format!("icons/{n}.svg")).ok().flatten();
            assert!(b.is_some_and(|b| b.windows(4).any(|w| w == b"<svg")), "{n}");
        }
        assert!(Assets.load("icons/nope.svg").ok().flatten().is_none());
        assert_eq!(Assets.list("icons/").map(|l| l.len()).ok(), Some(ICONS.len()));
    }

    /// An unlisted name is a blank icon (a panic in a debug build), and only opening that screen shows it.
    #[test]
    fn every_icon_named_in_the_source_is_listed() {
        let mut dirs = vec![std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src")];
        let mut seen = 0;
        while let Some(dir) = dirs.pop() {
            for path in std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()) {
                if path.is_dir() {
                    dirs.push(path);
                    continue;
                }
                let source = std::fs::read_to_string(&path).unwrap();
                let code = source.split("#[cfg(test)]").next().unwrap_or_default();
                for call in code.split("icon(\"").skip(1) {
                    let name = call.split('"').next().unwrap_or_default();
                    seen += 1;
                    assert!(ICONS.iter().any(|(n, _)| *n == name), "{name} in {}", path.display());
                }
            }
        }
        assert!(seen > 20, "the scan found the calls");
    }
}
