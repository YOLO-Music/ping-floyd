//! A strip across the top of a screen: something to know, and the buttons that answer it (added as children).
use gpui::{InteractiveElement as _, ParentElement as _, Role, StatefulInteractiveElement as _, Styled as _, div, rgb};

use super::motion::{Eased, Enter, Motion as _, T_2};
use crate::palette::current as pal;

/// `text` with a caution edge; add the buttons as children.
pub fn banner(id: impl Into<gpui::ElementId>, text: &'static str) -> Eased {
    let p = pal();
    div()
        .id(id)
        .role(Role::Status)
        .aria_label(text)
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .px_3()
        .py_2()
        .bg(rgb(p.panel))
        .border_l_4()
        .border_color(rgb(p.caution))
        .child(super::icon("info", 16., rgb(p.caution)))
        .child(div().flex_1().min_w(gpui::rems(12.)).child(text))
        .enter(Enter::DROP, T_2)
}
