//! One segment of a row of choices: filled with the accent when picked.
use gpui::{ClickEvent, IntoElement, StatefulInteractiveElement as _, Window};

use super::button::pick;

/// One choice of a row: `on` marks the picked one.
pub fn segment(
    id: impl Into<gpui::ElementId>,
    label: impl Into<gpui::SharedString>,
    on: bool,
    h: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    pick(id, label, on).aria_selected(on).on_click(h)
}
