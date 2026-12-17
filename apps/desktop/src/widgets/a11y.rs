//! Shared accessibility helpers (#999): a toggle that keeps one name, an announcer other areas call, the OS's reduced
//! motion setting, and the focus rule for dialogs and popovers (focus the first control, give it back on close).
use gpui::{
    App, FocusHandle, InteractiveElement, ParentElement, Role, SharedString, StatefulInteractiveElement, Styled,
    Toggled, Window, div, px, rgb,
};

use crate::theme::{FOCUS, SURFACE};

/// A toggle button (Mute, Deafen…): one fixed name, whatever its state, with the state as `Toggled`. Only the icon
/// and tooltip may change; never put "Unmute" in the name.
pub fn toggle(
    id: impl Into<gpui::ElementId>,
    name: impl Into<SharedString>,
    pressed: bool,
) -> gpui::Stateful<gpui::Div> {
    let name: SharedString = name.into();
    focus_ring(
        div()
            .id(id)
            .role(Role::Button)
            .aria_label(name.clone())
            .aria_toggled(if pressed { Toggled::True } else { Toggled::False })
            .focusable()
            .tab_stop(true)
            .px_2()
            .bg(rgb(SURFACE)),
    )
    .child(name)
}

/// Draws the focus ring (keyboard focus only) on a focusable element. Every focusable control uses it.
pub fn focus_ring<E: StatefulInteractiveElement + Styled>(e: E) -> E {
    e.focus_visible(|s| s.border_2().border_color(rgb(FOCUS)))
}

/// What screen readers say once, as a status region. Keep one in the window's root and call [`Announcer::say`] from
/// anywhere (a channel switch, a notice, "moved to place 2 of 4"); draw it with [`Announcer::element`].
#[derive(Debug, Default)]
pub struct Announcer {
    text: String,
    flip: bool,
}

impl Announcer {
    /// Says `what`. The same words twice are said twice: a zero-width mark changes the text each time.
    pub fn say(&mut self, what: &str) {
        self.flip = !self.flip;
        self.text = if self.flip {
            what.into()
        } else {
            format!("{what}\u{200b}")
        };
    }

    /// The last thing said (without the mark).
    #[must_use]
    pub fn last(&self) -> &str {
        self.text.trim_end_matches('\u{200b}')
    }

    /// The region itself: invisible, a status the screen reader reads when its text changes.
    pub fn element(&self) -> gpui::Stateful<gpui::Div> {
        div()
            .id("announcer")
            .role(Role::Status)
            .aria_label(self.text.clone())
            .absolute()
            .size(px(0.))
            .overflow_hidden()
            .child(self.text.clone())
    }
}

/// Where focus goes when a dialog or popover opens and returns to when it closes (web.md "Dialogs": focus lands on the
/// first control, and goes back to what opened it).
pub struct FocusRule {
    restore: Option<FocusHandle>,
    /// The dialog's first control (its ×).
    pub first: FocusHandle,
    pending: bool,
}

impl FocusRule {
    /// A rule with its own first-control handle.
    pub fn new(cx: &mut App) -> Self {
        Self {
            restore: None,
            first: cx.focus_handle().tab_stop(true),
            pending: false,
        }
    }

    /// A dialog is opening: remember what has focus (unless one is already open), and move focus on the next draw.
    pub fn opening(&mut self, window: &Window, cx: &App) {
        if self.restore.is_none() {
            self.restore = window.focused(cx);
        }
        self.pending = true;
    }

    /// A dialog closed: give focus back on the next draw.
    pub fn closing(&mut self) {
        self.pending = true;
    }

    /// Call from `render`. `target` is what should take focus now (a field, or `None` for the first control when
    /// `open`); with nothing open focus goes back to what opened the dialog.
    pub fn settle(&mut self, window: &mut Window, cx: &mut App, open: bool, target: Option<&FocusHandle>) {
        if !std::mem::take(&mut self.pending) {
            return;
        }
        if open {
            window.focus(target.unwrap_or(&self.first), cx);
        } else if let Some(h) = self.restore.take() {
            window.focus(&h, cx);
        }
    }
}

/// Is the OS asking for less motion? Windows: "Show animations" off. Mac: Reduce motion on. Elsewhere: no.
#[must_use]
pub fn reduced_motion() -> bool {
    if std::env::var_os("PF_REDUCED_MOTION").is_some_and(|v| v == "1") {
        return true; // for tests
    }
    system_reduced_motion()
}

#[cfg(windows)]
#[allow(unsafe_code)] // one Win32 call, below
fn system_reduced_motion() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW};
    let mut on: i32 = 1;
    // SAFETY: SPI_GETCLIENTAREAANIMATION writes one BOOL through the pointer we pass, which outlives the call.
    let ok = unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut on).cast(), 0) };
    ok != 0 && on == 0
}

#[cfg(target_os = "macos")]
fn system_reduced_motion() -> bool {
    // shortcut: asks `defaults` (one short process at start-up); read NSWorkspace's flag and watch its notification later.
    std::process::Command::new("defaults")
        .args(["read", "com.apple.universalaccess", "reduceMotion"])
        .output()
        .is_ok_and(|o| defaults_says_on(&String::from_utf8_lossy(&o.stdout)))
}

#[cfg(not(any(windows, target_os = "macos")))]
fn system_reduced_motion() -> bool {
    false
}

/// What `defaults read … reduceMotion` printed: `1` is on.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn defaults_says_on(out: &str) -> bool {
    out.trim() == "1"
}

/// Tells GPUI (whose animations skip themselves when it is set) what the OS wants. Call once at start-up.
pub fn apply_reduced_motion(cx: &mut App) {
    cx.set_reduce_motion(reduced_motion());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_words_twice_are_two_announcements() {
        let mut a = Announcer::default();
        a.say("Saved");
        let first = a.text.clone();
        a.say("Saved");
        assert_ne!(first, a.text);
        assert_eq!(a.last(), "Saved");
    }

    #[test]
    fn defaults_output_is_read() {
        assert!(defaults_says_on("1\n"));
        assert!(!defaults_says_on("0\n"));
        assert!(!defaults_says_on(""));
    }
}
