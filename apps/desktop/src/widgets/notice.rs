//! A line saying what's wrong or going on, read out as a status.
use gpui::{InteractiveElement as _, ParentElement as _, Role, StatefulInteractiveElement as _, Styled as _, div, rgb};

use pf_core::notice::Tone;

use super::motion::{Eased, Enter, Motion as _, T_2};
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

/// A room's notice line: an error in red, a wait in the caution colour, anything else in plain text.
pub fn line(id: impl Into<gpui::ElementId>, text: String) -> Eased {
    let p = crate::palette::current();
    let (icon, color) = match pf_core::notice::tone(&text) {
        Tone::Info => (Some("info"), p.text),
        Tone::Wait => (Some("timer"), p.caution),
        Tone::Error => (None, p.error),
    };
    div()
        .id(id)
        .role(Role::Status)
        .aria_label(text.clone())
        .flex()
        .items_center()
        .gap_2()
        .text_color(rgb(color))
        .children(icon.map(|i| super::icon(i, 16., rgb(color))))
        .child(div().flex_1().min_w_0().child(text))
        .enter(Enter::DROP, T_2)
}
