//! A line saying what's wrong or going on, read out as a status.
use gpui::{InteractiveElement as _, ParentElement as _, Role, StatefulInteractiveElement as _, Styled as _, div, rgb};

use crate::mixer::look;

/// A status line in `color`'s readable form for the theme.
pub fn notice(id: impl Into<gpui::ElementId>, color: u32, text: String) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .role(Role::Status)
        .aria_label(text.clone())
        .text_size(gpui::rems(11. / 16.))
        .text_color(rgb(look::ink(color)))
        .child(text)
}
