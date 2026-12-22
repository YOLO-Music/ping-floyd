//! The console's small controls (ADR-027): chips, a row of radio chips, and a panel's list row.

use gpui::prelude::FluentBuilder;
use gpui::{InteractiveElement as _, ParentElement as _, Role, StatefulInteractiveElement, Styled, div, px, rgb};

use super::a11y::focus_ring;
use super::lamp::lamp_look;
use super::{icon, row_face};
use crate::palette::current as pal;

/// A small labelled button.
pub(crate) fn chip(id: impl Into<gpui::ElementId>, label: String, text: String) -> gpui::Stateful<gpui::Div> {
    picked_chip(id, label, text, false)
}

/// A `chip` that can be the picked one.
pub(crate) fn picked_chip(
    id: impl Into<gpui::ElementId>,
    label: String,
    text: String,
    on: bool,
) -> gpui::Stateful<gpui::Div> {
    face(chip_of(id, label), on).child(text)
}

/// A chip with the Lucide `x` (remove, delete).
pub(crate) fn x_chip(id: impl Into<gpui::ElementId>, label: String) -> gpui::Stateful<gpui::Div> {
    face(chip_of(id, label), false)
        .px_1()
        .child(icon("x", 12., rgb(pal().muted)))
}

fn chip_of(id: impl Into<gpui::ElementId>, label: String) -> gpui::Stateful<gpui::Div> {
    let named = label.clone();
    div()
        .id(id)
        .debug_selector(move || named) // tests find it by its name
        .role(Role::Button)
        .aria_label(label)
        .focusable()
        .tab_stop(true)
}

/// A `chip` with an icon before its words (none: an icon-only chip).
pub(crate) fn icon_chip(
    id: impl Into<gpui::ElementId>,
    label: String,
    name: &'static str,
    text: &'static str,
) -> gpui::Stateful<gpui::Div> {
    let chip = face(chip_of(id, label), false)
        .gap_1()
        .justify_center()
        .child(icon(name, 12., rgb(pal().text)));
    if text.is_empty() { chip.px_1() } else { chip.child(text) }
}

/// A small control of the console (a toolbar button or one choice of a row): the lamp's face, 22 px; `on` is picked.
pub(crate) fn face<E>(e: E, on: bool) -> E
where
    E: FluentBuilder + gpui::StatefulInteractiveElement + gpui::Styled,
{
    lamp_look(e, on, pal().accent)
        .flex_none()
        .h(gpui::rems(22. / 16.))
        .px_2()
        .when(!on, |e| e.text_color(rgb(pal().text)))
}

/// A row of a list inside a panel: a menu row, as a button.
pub(crate) fn menu_row(id: impl Into<gpui::ElementId>, label: String, text: String) -> gpui::Stateful<gpui::Div> {
    menu_face(id, label).child(div().flex_1().min_w(px(0.)).truncate().child(text))
}

/// A `menu_row` with nothing in it yet.
pub(crate) fn menu_face(id: impl Into<gpui::ElementId>, label: String) -> gpui::Stateful<gpui::Div> {
    let named = label.clone();
    let row = div()
        .id(id)
        .debug_selector(move || named) // tests find it by its name
        .role(Role::Button)
        .aria_label(label)
        .focusable()
        .tab_stop(true);
    focus_ring(row_face(row))
}

/// One of a row that shares its width: a radio button, lit when picked.
pub(crate) fn radio_chip(
    id: impl Into<gpui::ElementId>,
    label: String,
    text: &'static str,
    on: bool,
) -> gpui::Stateful<gpui::Div> {
    let choice = div()
        .id(id)
        .role(Role::RadioButton)
        .aria_label(label)
        .aria_selected(on)
        .focusable()
        .tab_stop(on);
    face(choice, on).flex_1().px_0().child(text)
}
