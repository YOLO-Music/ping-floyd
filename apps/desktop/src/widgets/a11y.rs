//! Shared accessibility helpers (#999): a toggle that keeps one name, an announcer other areas call, the OS's reduced
//! motion setting, and the focus rule for dialogs and popovers (focus the first control, give it back on close).
use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    App, Bounds, FocusHandle, Global, InteractiveElement, ParentElement, Pixels, Role, SharedString,
    StatefulInteractiveElement, Styled, Toggled, Window, canvas, div, px, rgb,
};

use crate::palette::pal;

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
            .bg(rgb(pal().row)),
    )
    .child(name)
}

/// A button that opens and closes something: `open` is read aloud, and `toggle` runs on a click, Enter, or a screen
/// reader's Expand and Collapse. Never set `aria_expanded` alone: UI Automation then offers those two instead of Invoke,
/// and GPUI answers neither by itself.
pub fn disclosure<E: StatefulInteractiveElement>(
    e: E,
    open: bool,
    toggle: impl Fn(&mut Window, &mut App) + 'static,
) -> E {
    let toggle = std::rc::Rc::new(toggle);
    let read = toggle.clone();
    let action = if open {
        accesskit::Action::Collapse
    } else {
        accesskit::Action::Expand
    };
    e.aria_expanded(open)
        .on_a11y_action(action, move |_, w, cx| read(w, cx))
        .on_click(move |_, w, cx| toggle(w, cx))
}

/// Shift+F10 or the Menu key: the keyboard's right-click.
#[must_use]
pub fn is_menu_key(e: &gpui::KeyDownEvent) -> bool {
    let k = &e.keystroke;
    k.key == "menu" || (k.key == "f10" && k.modifiers.shift)
}

#[allow(missing_docs)] // the action's struct, from the macro
mod reveal {
    gpui::actions!(a11y, [Reveal]);
}
pub(super) use reveal::Reveal;

/// Where the control being revealed was drawn, on its way up to the scrolls around it.
pub(super) struct Revealing(pub Bounds<Pixels>);

impl Global for Revealing {}

/// Tab (`back`: Shift+Tab): moves the keyboard's focus and scrolls what got it into view.
pub fn tab(back: bool, window: &mut Window, cx: &mut App) {
    if back {
        window.focus_prev(cx);
    } else {
        window.focus_next(cx);
    }
    window.dispatch_action(Box::new(Reveal), cx);
}

/// Set as a text background while a control has keyboard focus (nothing shows: it's clear), so that
/// [`focus_ring`]'s canvas, a child, can tell.
const FOCUSED: gpui::Hsla = gpui::Hsla {
    h: 0.5,
    s: 0.5,
    l: 0.5,
    a: 0.,
};

/// For a control that restyles itself under keyboard focus: `.focus_visible` again replaces [`focus_ring`]'s, so
/// begin its style with this.
pub fn focused(s: gpui::StyleRefinement) -> gpui::StyleRefinement {
    s.text_bg(FOCUSED)
}

/// The ring inside the control, for the few today's page keeps inside (`outline-offset: -2px`): replaces
/// [`focus_ring`]'s through `.focus_visible`.
pub fn inside(s: gpui::StyleRefinement) -> gpui::StyleRefinement {
    s.border_2().border_color(rgb(pal().focus))
}

/// Draws the focus ring (keyboard focus only) on a focusable element, as today's `:focus-visible`: 2 px, 2 px off it,
/// taking no room. Inside instead where that would be cut off. Every focusable control uses it. It also tells [`tab`]
/// where the control is. Round controls set their `rounded_full()` before the call: the ring takes the radius it has
/// then.
pub fn focus_ring<E: StatefulInteractiveElement + Styled + ParentElement>(mut e: E) -> E {
    let radius = e.style().corner_radii.top_left;
    let at = Rc::new(Cell::new(Bounds::default()));
    let seen = at.clone();
    let ring = canvas(
        move |b, _, _| seen.set(b),
        move |b, (), window, _| {
            if window.text_style().background_color != Some(FOCUSED) {
                return;
            }
            let rem = window.rem_size() / 16.;
            let r = radius.map_or(rem * 6., |r| r.to_pixels(window.rem_size()));
            let out = b.dilate(rem * 4.);
            let clip = window.content_mask().bounds;
            let fits = clip.contains(&out.origin) && clip.contains(&out.bottom_right());
            let (b, r) = if fits { (out, r + rem * 4.) } else { (b, r) };
            window.paint_quad(gpui::quad(
                b,
                r.min(b.size.width / 2.).min(b.size.height / 2.),
                gpui::transparent_black(),
                rem * 2.,
                rgb(pal().focus),
                gpui::BorderStyle::Solid,
            ));
        },
    );
    e.child(ring.absolute().inset_0().size_full())
        .on_action(move |_: &Reveal, _, cx| {
            cx.set_global(Revealing(at.get()));
            cx.propagate();
        })
        .focus_visible(focused)
}

/// What screen readers say once, as a status region. Keep one in the window's root and call [`Announcer::say`] from
/// anywhere (a channel switch, a notice, "moved to place 2 of 4"); draw it with [`Announcer::element`].
#[derive(Debug, Default)]
pub struct Announcer {
    text: String,
    flip: bool,
    unsaid: Option<String>,
}

impl Announcer {
    /// Says `what`. The same words twice are said twice: a zero-width mark changes the text each time.
    pub fn say(&mut self, what: &str) {
        // appended: two before one draw must both be spoken
        self.unsaid = Some(match self.unsaid.take() {
            Some(earlier) => format!("{earlier} {what}"),
            None => what.into(),
        });
        self.flip = !self.flip;
        self.text = if self.flip {
            what.into()
        } else {
            format!("{what}\u{200b}")
        };
    }

    /// What was said since the last call, for the OS to speak (Windows: a UIA notification).
    pub fn take_unsaid(&mut self) -> Option<String> {
        self.unsaid.take()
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

    /// For a popover that is its own rule: call when it opens, is replaced or closes. A replacement from inside the old
    /// one (its `first` still holds the focus) keeps the old opener; anything else is the new opener.
    pub fn follow(&mut self, open: bool, target: Option<&FocusHandle>, window: &mut Window, cx: &mut App) {
        if open {
            if !self.first.contains_focused(window, cx) {
                *self = Self::new(cx);
            }
            self.opening(window, cx);
        } else {
            self.closing();
        }
        self.settle(window, cx, open, target);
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

/// Type-ahead for menus and lists: letters typed within a second add up to a prefix; one letter repeated cycles
/// through the rows that start with it.
#[derive(Default)]
struct Typed {
    at: Option<std::time::Instant>,
    text: String,
}

thread_local!(static TYPED: std::cell::RefCell<Typed> = std::cell::RefCell::new(Typed::default()));

/// The row a typed `key` (a character, `None` for a named key) moves to: the next label from `from` that starts with
/// what was typed in the last second.
pub fn typeahead<'a>(key: Option<&str>, labels: impl Iterator<Item = &'a str>, from: Option<usize>) -> Option<usize> {
    let ch = key.filter(|k| k.chars().count() == 1 && !k.trim().is_empty())?;
    let labels: Vec<&str> = labels.collect();
    TYPED.with(|t| {
        let mut t = t.borrow_mut();
        let now = std::time::Instant::now();
        if t.at
            .is_none_or(|a| now.duration_since(a) > std::time::Duration::from_secs(1))
        {
            t.text.clear();
        }
        t.at = Some(now);
        t.text.push_str(ch);
        pick_typed(&t.text, &labels, from)
    })
}

fn pick_typed(typed: &str, labels: &[&str], from: Option<usize>) -> Option<usize> {
    let lower = typed.to_lowercase();
    let first = lower.chars().next()?;
    let same = lower.chars().all(|c| c == first);
    // one letter again and again steps on; a longer word searches from where we are
    let (needle, skip) = if same {
        (first.to_string(), usize::from(lower.chars().count() > 1))
    } else {
        (lower, 0)
    };
    let n = labels.len();
    let start = from.map_or(0, |f| f + skip);
    (0..n)
        .map(|i| (start + i) % n)
        .find(|&i| labels[i].to_lowercase().starts_with(&needle))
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
    fn typing_finds_a_row_and_repeating_a_letter_steps_on() {
        let rows = ["Reply", "Remind me", "Delete", "Pin"];
        assert_eq!(pick_typed("d", &rows, None), Some(2));
        assert_eq!(pick_typed("r", &rows, Some(0)), Some(0));
        assert_eq!(pick_typed("rr", &rows, Some(0)), Some(1));
        assert_eq!(pick_typed("rem", &rows, Some(0)), Some(1));
        assert_eq!(pick_typed("x", &rows, None), None);
    }

    #[test]
    fn the_same_words_twice_are_two_announcements() {
        let mut a = Announcer::default();
        a.say("Saved");
        let first = a.text.clone();
        a.say("Saved");
        assert_ne!(first, a.text);
        assert_eq!(a.last(), "Saved");
        assert_eq!(a.take_unsaid().as_deref(), Some("Saved Saved"), "neither lost");
    }

    #[test]
    fn defaults_output_is_read() {
        assert!(defaults_says_on("1\n"));
        assert!(!defaults_says_on("0\n"));
        assert!(!defaults_says_on(""));
    }
}
