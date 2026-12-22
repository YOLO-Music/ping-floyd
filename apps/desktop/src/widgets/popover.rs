//! A small panel beside what was clicked: Escape or a click outside closes it.
use std::rc::Rc;

use gpui::{
    App, InteractiveElement as _, Role, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, rgb,
};

use crate::palette::current as pal;

/// The popover's frame, 240 px wide: add its rows as children.
pub fn popover(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    close: impl Fn(&mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let close = Rc::new(close);
    let esc = close.clone();
    div()
        .id(id)
        .role(Role::Dialog)
        .aria_label(label.into())
        .occlude()
        .w(gpui::rems(240. / 16.))
        .rounded_lg()
        .overflow_hidden()
        .bg(rgb(pal().panel))
        .text_color(rgb(pal().text))
        .text_sm()
        // stopped here, so a click on what opened it closes it rather than opening it again
        .on_mouse_down_out(move |_, w, cx| {
            close(w, cx);
            cx.stop_propagation();
        })
        .on_key_down(move |e, w, cx| {
            if e.keystroke.key == "escape" {
                esc(w, cx);
                cx.stop_propagation();
            }
        })
}
