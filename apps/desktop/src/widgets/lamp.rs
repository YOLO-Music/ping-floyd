//! A lamp: the console's switch, lit in its colour when on. Its look is also how a picked choice reads.
use gpui::prelude::FluentBuilder;
use gpui::{InteractiveElement, ParentElement as _, Role, StatefulInteractiveElement, Styled, div, px, rgb};

use crate::mixer::look;
use crate::palette::current as pal;

/// The lamp's face on `e`. "Picked" on the console (mixer, jam room) is this with the accent: tinted fill, ring and
/// glow; elsewhere it is `segment`. Use nothing else for "picked".
pub fn lamp_look<E: FluentBuilder + StatefulInteractiveElement + Styled>(e: E, on: bool, color: u32) -> E {
    e.flex_1()
        .h(px(look::LAMP_H))
        .rounded(px(6.))
        .flex()
        .items_center()
        .justify_center()
        .text_size(gpui::rems(11. / 16.))
        .font_weight(gpui::FontWeight::BOLD)
        .border_1()
        .map(|d| {
            if on {
                // lit: the colour over the strip, a ring and a glow
                d.bg(gpui::linear_gradient(
                    180.,
                    gpui::linear_color_stop(look::tint(color, 0.34), 0.),
                    gpui::linear_color_stop(look::tint(color, 0.20), 1.),
                ))
                .border_color(look::tint(color, 0.6))
                .shadow(vec![look::glow(color, 12., 0.4)])
                .text_color(rgb(look::lamp_text(color)))
            } else {
                let (top, bottom) = if look::light() {
                    (0xfb_fbfc, 0xe9_eaed)
                } else {
                    (0x3a_3c42, 0x2f_3136)
                };
                d.bg(gpui::linear_gradient(
                    180.,
                    gpui::linear_color_stop(rgb(top), 0.),
                    gpui::linear_color_stop(rgb(bottom), 1.),
                ))
                .border_color(rgb(look::line()))
                .text_color(rgb(pal().muted))
            }
        })
        // hover and press (instant: GPUI has no timed transitions), and the focus ring on a layer outside the lamp
        .hover(move |s| s.border_color(look::tint(color, 0.8)))
        .active(|s| s.opacity(0.85))
        .focus_visible(|s| s.shadow(vec![look::ring()]))
}

/// A lamp: a switch a screen reader reads as on or off, lit in `color` when on.
pub fn lamp(
    id: impl Into<gpui::ElementId>,
    label: String,
    text: &'static str,
    on: bool,
    color: u32,
) -> gpui::Stateful<gpui::Div> {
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
    // no words: no empty child, or a row's gap pushes what the caller adds off the middle
    lamp_look(lamp, on, color).children((!text.is_empty()).then_some(text))
}
