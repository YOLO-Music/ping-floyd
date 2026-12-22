//! The app's buttons: the main action, the quiet one, their small size, and the icon buttons.
use gpui::{InteractiveElement as _, ParentElement as _, Role, StatefulInteractiveElement as _, Styled, div, rgb};

use super::a11y::focus_ring;
use super::icon;
use super::lamp::lamp_look;
use crate::mixer::look::{self, LED_AMBER, ink};
use crate::palette::{RED, away_from, current as pal};

/// A labelled button a screen reader can find and press.
pub fn button(id: &'static str, label: &'static str) -> gpui::Stateful<gpui::Div> {
    focus_ring(
        div()
            .id(id)
            .role(Role::Button)
            .aria_label(label)
            .focusable()
            .tab_stop(true)
            .px_3()
            .py_1()
            .text_center() // a stretched button's words sit in its middle
            .rounded(gpui::rems(6. / 16.))
            .text_color(rgb(pal().on_accent)),
    )
    .child(label)
    .cursor_pointer()
    .bg(rgb(pal().accent))
    .hover(|s| s.bg(rgb(away_from(pal().accent, pal().on_accent, 0.12))))
    .active(|s| s.bg(rgb(away_from(pal().accent, pal().on_accent, 0.22))))
}

/// A button that is not the main action.
pub fn quiet(id: impl Into<gpui::ElementId>, label: impl Into<gpui::SharedString>) -> gpui::Stateful<gpui::Div> {
    pick(id, label, false)
}

/// The quietest button: no fill until the pointer is on it, for what sits under the main action.
pub fn ghost(id: impl Into<gpui::ElementId>, label: impl Into<gpui::SharedString>) -> gpui::Stateful<gpui::Div> {
    quiet(id, label)
        .bg(gpui::transparent_black())
        .text_color(rgb(pal().muted))
}

/// One of a set: the accent when picked, under the pointer too; [`quiet`] otherwise.
pub fn pick(
    id: impl Into<gpui::ElementId>,
    label: impl Into<gpui::SharedString>,
    on: bool,
) -> gpui::Stateful<gpui::Div> {
    let (fill, ink) = if on {
        (pal().accent, pal().on_accent)
    } else {
        (pal().row, pal().text)
    };
    filled(id, label, fill, ink)
}

/// The button that deletes or ends something: red, under the pointer too.
pub fn danger(id: impl Into<gpui::ElementId>, label: impl Into<gpui::SharedString>) -> gpui::Stateful<gpui::Div> {
    filled(id, label, pal().error, pal().bg)
}

fn filled(
    id: impl Into<gpui::ElementId>,
    label: impl Into<gpui::SharedString>,
    fill: u32,
    ink: u32,
) -> gpui::Stateful<gpui::Div> {
    let label = label.into();
    focus_ring(
        div()
            .id(id)
            .role(Role::Button)
            .aria_label(label.clone())
            .focusable()
            .tab_stop(true)
            .px_3()
            .py_1()
            .text_center()
            .rounded(gpui::rems(6. / 16.))
            .text_color(rgb(ink)),
    )
    .child(label)
    .cursor_pointer()
    .bg(rgb(fill))
    .hover(move |s| s.bg(rgb(away_from(fill, ink, 0.1))))
    .active(move |s| s.bg(rgb(away_from(fill, ink, 0.2))))
}

/// The small size of `button` and `quiet`, for toolbar rows: `small(quiet(..))`.
pub fn small<E: Styled>(e: E) -> E {
    e.h(gpui::rems(22. / 16.))
        .px_2()
        .py_0()
        .flex()
        .items_center()
        .text_size(gpui::rems(11. / 16.))
}

/// A toolbar's icon button: the lamp's face with an icon, lit in `lit` while `on`. `label` is its name.
pub fn tool_btn(
    id: impl Into<gpui::ElementId>,
    name: &'static str,
    label: &str,
    on: bool,
    lit: u32,
) -> gpui::Stateful<gpui::Div> {
    let color = if on { look::lamp_text(lit) } else { pal().text };
    let b = focus_ring(div().id(id))
        .role(Role::Button)
        .aria_label(gpui::SharedString::from(label.to_owned()))
        .focusable()
        .tab_stop(true);
    lamp_look(b, on, lit)
        .flex_none()
        .w(gpui::rems(30. / 16.))
        .h(gpui::rems(26. / 16.))
        .child(icon(name, 16., rgb(color)))
}

/// [`tool_btn`] with words for an icon: an action on a toolbar, `w` rems-of-16 wide.
pub fn tool_text(id: impl Into<gpui::ElementId>, text: &'static str, label: &str, w: f32) -> gpui::Stateful<gpui::Div> {
    let b = focus_ring(div().id(id))
        .role(Role::Button)
        .aria_label(gpui::SharedString::from(label.to_owned()))
        .focusable()
        .tab_stop(true);
    lamp_look(b, false, pal().accent)
        .flex_none()
        .w(gpui::rems(w / 16.))
        .h(gpui::rems(22. / 16.))
        .text_color(rgb(pal().text))
        .child(text)
}

/// The icon buttons' face: bare until hovered, filled while `on`. Add what it shows as a child.
pub fn face_btn(
    id: impl Into<gpui::ElementId>,
    label: impl Into<gpui::SharedString>,
    on: bool,
) -> gpui::Stateful<gpui::Div> {
    let p = pal();
    let b = focus_ring(div().id(id))
        .role(Role::Button)
        .aria_label(label.into())
        .focusable()
        .tab_stop(true)
        .cursor_pointer()
        .size(gpui::rems(32. / 16.))
        .flex_none()
        .rounded(gpui::rems(6. / 16.))
        .flex()
        .items_center()
        .justify_center()
        .text_color(rgb(if on { p.text } else { p.muted }))
        .hover(move |s| s.bg(rgb(p.row)));
    if on { b.bg(rgb(p.row)) } else { b }
}

/// A small square icon button (a Lucide icon; its label is the name a screen reader reads). Pressed, Mute and Deafen are
/// amber, as their lamps are; red is for leaving and recording.
pub fn icon_btn(
    id: impl Into<gpui::ElementId>,
    name: &'static str,
    label: impl Into<gpui::SharedString>,
    pressed: Option<bool>,
) -> gpui::Stateful<gpui::Div> {
    let p = pal();
    let warn = match (pressed, name) {
        (Some(true), "phone-off") => Some(RED),
        (Some(true), "mic-off" | "headphone-off") => Some(ink(LED_AMBER)),
        _ => None,
    };
    let lit = pressed == Some(true) && warn.is_none();
    let color = warn.unwrap_or(if lit { p.text } else { p.muted });
    let mut b = face_btn(id, label, lit).child(icon(name, 20., rgb(color)));
    if let Some(on) = pressed {
        b = b.aria_toggled(on.into());
    }
    b
}
