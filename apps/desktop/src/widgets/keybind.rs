//! Changing a key, the same way everywhere (#1445): the button that shows a key and waits for the next one, the press
//! as an accelerator (`crate::keys`), and the question asked when something else has that key.
use std::cell::Cell;

use gpui::{
    App, ElementId, InteractiveElement, IntoElement, Keystroke, ParentElement as _, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, rgb,
};

use super::button::{button, quiet, small};
use crate::keys::{Mods, chord_of};
use crate::palette::pal;

const PUNCT: &str = "!@#$%^&*()-_=+[{]}\\|;:'\",<.>/?`~";

/// The key press as an accelerator: [`chord_of`]'s, and punctuation typed with Shift (`?`), which arrives as its own
/// character. `+` is spelt `Plus`: it is the separator.
#[must_use]
pub fn combo(k: &Keystroke, mac: bool) -> Option<String> {
    let m = Mods {
        ctrl: k.modifiers.control,
        meta: k.modifiers.platform,
        alt: k.modifiers.alt,
        shift: k.modifiers.shift,
    };
    let mut c = k.key.chars();
    match (c.next(), c.next()) {
        (Some(ch), None) if PUNCT.contains(ch) => {
            // a stand-in key gives the modifiers their usual spelling
            let chord = chord_of("a", m, mac)?;
            let key = if ch == '+' { "Plus" } else { &k.key };
            Some(format!("{}{key}", &chord[..chord.len() - 1]))
        }
        _ => chord_of(&k.key, m, mac),
    }
}

/// What a waiting key button got.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pressed {
    /// Escape or Tab.
    Cancel,
    /// An accelerator.
    Key(String),
    /// A key with no name here (a letter of another alphabet, a media key).
    Unusable,
}

thread_local!(static RECORDING: Cell<usize> = const { Cell::new(0) });

/// A key is being waited for: nothing else should act on a press.
#[must_use]
pub fn recording() -> bool {
    RECORDING.get() > 0
}

/// While this lives, the next presses in its window go to the waiting button and run no shortcut.
pub struct Capture(#[allow(dead_code)] Subscription);

impl Drop for Capture {
    fn drop(&mut self) {
        RECORDING.set(RECORDING.get().saturating_sub(1));
    }
}

/// Takes `window`'s key presses until the [`Capture`] is dropped. `got` runs after the press has been swallowed.
pub fn capture(window: &Window, cx: &mut App, got: impl Fn(Pressed, &mut Window, &mut App) + 'static) -> Capture {
    let here = window.window_handle();
    let got = std::rc::Rc::new(got);
    RECORDING.set(RECORDING.get() + 1);
    Capture(cx.intercept_keystrokes(move |e, window, cx| {
        let k = &e.keystroke;
        // a modifier let go alone is not a key yet
        if window.window_handle() != here || k.is_modifier_key() {
            return;
        }
        cx.stop_propagation();
        let pressed = match k.key.as_str() {
            "escape" | "tab" => Pressed::Cancel,
            _ => combo(k, cfg!(target_os = "macos")).map_or(Pressed::Unusable, Pressed::Key),
        };
        let got = got.clone();
        // the handler may drop this very subscription
        window.defer(cx, move |window, cx| got(pressed, window, cx));
    }))
}

/// The button showing `what`'s key as `text`; `waiting` while it listens for a new one.
pub fn key_button(id: impl Into<ElementId>, what: &str, text: &str, waiting: bool) -> crate::widgets::motion::Eased {
    let (shown, name) = if waiting {
        (
            "Press keys… (Esc cancels)".to_owned(),
            format!("{what}: press the new keys, Escape cancels"),
        )
    } else {
        (text.to_owned(), format!("{what}: {text}. Change"))
    };
    small(quiet(id, shown)).aria_label(SharedString::from(name))
}

/// "That key does something else: take it over?" with its two buttons.
pub fn ask(
    text: String,
    yes: impl Fn(&mut Window, &mut App) + 'static,
    no: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id("key-ask")
        .role(Role::AlertDialog)
        .aria_label(SharedString::from(text.clone()))
        .flex()
        .flex_none()
        .flex_wrap()
        .items_center()
        .gap_2()
        .p_2()
        .rounded(gpui::rems(8. / 16.))
        .border_1()
        .border_color(rgb(pal().accent))
        .bg(rgb(pal().panel))
        .child(div().flex_1().min_w(gpui::rems(12.)).child(text))
        .child(
            small(button("key-ask-yes", "Use it"))
                .debug_selector(|| "key-ask-yes".into())
                .on_click(move |_, w, cx| yes(w, cx)),
        )
        .child(small(quiet("key-ask-no", "Cancel")).on_click(move |_, w, cx| no(w, cx)))
}
