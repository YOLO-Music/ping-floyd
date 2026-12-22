//! One segment of a row of choices: filled with the accent when picked.
use gpui::{ClickEvent, IntoElement, StatefulInteractiveElement as _, Styled as _, Window};

use super::button::pick;

/// One choice of a row. "Picked" outside the console (settings, dialogs) is this accent fill; on the mixer and jam room it
/// is `lamp_look`. Use nothing else for "picked".
pub fn segment(
    id: impl Into<gpui::ElementId>,
    label: impl Into<gpui::SharedString>,
    on: bool,
    h: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    pick(id, label, on).aria_selected(on).on_click(h)
}

/// A segment that can't be picked now: dimmed, with no click. Why is the caller's to say beside the row.
pub fn segment_off(id: impl Into<gpui::ElementId>, label: impl Into<gpui::SharedString>, on: bool) -> impl IntoElement {
    pick(id, label, on)
        .aria_selected(on)
        .aria_disabled(true)
        .opacity(0.5)
        .cursor_default()
}
