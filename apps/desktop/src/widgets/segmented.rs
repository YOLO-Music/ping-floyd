//! One segment of a row of choices: filled with the accent when picked.
use gpui::{ClickEvent, IntoElement, StatefulInteractiveElement as _, Styled as _, Window, rgb};

use super::button::quiet;
use crate::palette::current as pal;

/// One choice of a row. "Picked" outside the console (settings, dialogs) is this accent fill; on the mixer and jam room it
/// is `lamp_look`. Use nothing else for "picked".
pub fn segment(
    id: impl Into<gpui::ElementId>,
    label: impl Into<gpui::SharedString>,
    on: bool,
    h: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    let p = pal();
    quiet(id, label)
        .aria_selected(on)
        .bg(rgb(if on { p.accent } else { p.row }))
        .text_color(rgb(if on { p.on_accent } else { p.text }))
        .on_click(h)
}
