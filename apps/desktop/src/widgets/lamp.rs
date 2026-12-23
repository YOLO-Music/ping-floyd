//! A lamp: the console's switch, lit in its colour when on (today's `.lamp`). Its look is also how a picked choice reads.
use gpui::prelude::FluentBuilder;
use gpui::{
    Div, InteractiveElement, ParentElement as _, Role, Stateful, StatefulInteractiveElement, Styled, div, rgb, rgba,
};

use crate::mixer::look;
use crate::palette::current as pal;
use crate::widgets::motion::{Eased, Motion as _};
use crate::widgets::tokens::{FS_SM, R_SM, u};

/// The lamp's face on `e`. "Picked" on the console (mixer, jam room) is this with the accent: a tint of the colour and
/// its ring; elsewhere it is `segment`. Use nothing else for "picked".
pub fn lamp_look(e: Stateful<Div>, on: bool, color: u32) -> Eased {
    let p = pal();
    e.flex_1()
        .h(u(look::LAMP_H))
        .rounded(R_SM)
        .flex()
        .items_center()
        .justify_center()
        .gap(u(5.))
        .text_size(FS_SM)
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .border_1()
        .border_color(rgba(p.line_2))
        .text_color(rgb(p.text_2))
        .active(|s| s.opacity(0.85))
        .focus_visible(|s| s.shadow(vec![look::ring()]))
        // a lit lamp's face stays under the pointer, as today
        .hover_ease(move |s| {
            if on {
                s
            } else {
                s.bg(rgba(p.wash_1)).text_color(rgb(p.text))
            }
        })
        .selected_ease(on, move |s| {
            s.bg(rgb(look::mix(p.panel, color, 0.2)))
                .border_color(look::tint(color, 0.6))
                .text_color(rgb(look::lamp_text(color)))
        })
}

/// A lamp with today's dot by its words (Mute, Solo, R: today's `.lamp` and `.jam-ctl .jam-tog`).
pub fn lamp(id: impl Into<gpui::ElementId>, label: String, text: &'static str, on: bool, color: u32) -> Eased {
    let dot = div()
        .flex_none()
        .size(u(6.))
        .rounded_full()
        .map(|d| if on { d.bg(rgb(color)) } else { d.bg(rgba(pal().line_2)) });
    // no words: no empty child, or a row's gap pushes what the caller adds off the middle
    switch(id, label, on, color).when(!text.is_empty(), |d| d.child(dot).child(text))
}

/// A lamp without the dot: one choice of a row (S M L XL), or a button too small for it.
pub fn choice(id: impl Into<gpui::ElementId>, label: String, text: &'static str, on: bool, color: u32) -> Eased {
    switch(id, label, on, color).child(text)
}

fn switch(id: impl Into<gpui::ElementId>, label: String, on: bool, color: u32) -> Eased {
    let named = label.clone();
    let lamp = div()
        .id(id)
        .debug_selector(move || named)
        .role(Role::Switch)
        .aria_label(label)
        .aria_toggled(if on {
            accesskit::Toggled::True
        } else {
            accesskit::Toggled::False
        })
        .focusable()
        .tab_stop(true);
    lamp_look(lamp, on, color)
}
