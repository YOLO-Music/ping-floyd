//! A small panel beside what was clicked: Escape or a click outside closes it.
use std::rc::Rc;

use gpui::{
    App, InteractiveElement as _, Role, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, rgb,
};

use super::motion::{Eased, Enter, Motion as _, T_2};
use super::tokens as t;
use crate::palette::current as pal;

/// The popover's look, 240 px wide, with no way to close it: [`popover`] unless you close it by your own rules.
pub fn popover_frame(id: impl Into<gpui::ElementId>, label: impl Into<SharedString>) -> Eased {
    div()
        .id(id)
        .role(Role::Dialog)
        .aria_label(label.into())
        .occlude()
        .w(gpui::rems(240. / 16.))
        .rounded(t::R_MD)
        .overflow_hidden()
        .bg(rgb(pal().float))
        .shadow(t::elev_2())
        .text_color(rgb(pal().text))
        .text_size(t::FS_MD)
        .enter(Enter::POPOVER, T_2)
}

/// The popover's frame, 240 px wide: add its rows as children. `closing`: it has closed and is fading out (keep
/// drawing it from a [`Presence`](super::motion::Presence)); it then takes neither clicks nor keys.
pub fn popover(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    closing: bool,
    close: impl Fn(&mut Window, &mut App) + 'static,
) -> Eased {
    let close = Rc::new(close);
    let esc = close.clone();
    let frame = popover_frame(id, label).leaving(closing);
    if closing {
        return frame;
    }
    frame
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
