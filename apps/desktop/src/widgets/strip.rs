//! The console's strip parts: inputs, friends and the jam Mix view are made of these, so they match and their rows line
//! up.
use gpui::{InteractiveElement as _, ParentElement as _, Role, StatefulInteractiveElement as _, Styled, div, px, rgb};

use crate::mixer::look;
use crate::mixer::meter::{Meter, Readout};
use crate::palette::{AMBER, RED, current as pal};

/// Every channel strip's width at 100%, whatever it holds, so their faders line up in even steps. The narrowest that
/// takes "Instrument track" with DRY and In 1 + 2, In 1, In 2 on one line.
pub const WIDTH: f32 = 132.0;

/// A strip's body in its colour: the panel, its border and shadow, and the glowing colour bar.
pub fn frame(id: impl Into<gpui::ElementId>, color: u32) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .w(gpui::rems(WIDTH / 16.))
        .flex_shrink_0()
        .flex()
        .flex_col()
        .gap_1()
        .p_1()
        .rounded(px(10.))
        .bg(gpui::linear_gradient(
            180.,
            gpui::linear_color_stop(rgb(pal().panel), 0.),
            gpui::linear_color_stop(rgb(look::mix(pal().panel, 0x00_0000, 0.08)), 1.),
        ))
        .border_1()
        .border_color(rgb(look::line()))
        .shadow(vec![look::shadow(
            2.,
            6.,
            if look::light() { 0.12 } else { 0.18 },
            false,
        )])
        .child(
            top_bar(rgb(color))
                .mt(px(-4.))
                .mx(px(-4.))
                .mb(px(1.))
                .shadow(vec![look::glow(color, 12., 0.55)]),
        )
}

/// The 4 px bar along a strip's top: the top of a rounded slab, so its corners follow the strip's and don't stick
/// out (a 4 px element can't round that far itself).
pub fn top_bar(fill: impl Into<gpui::Fill>) -> gpui::Div {
    div()
        .h(px(4.))
        .flex_none()
        .overflow_hidden()
        .child(div().h(px(20.)).rounded(px(9.)).bg(fill))
}

/// The name in a strip's head: one line, ending in … when it doesn't fit.
pub fn head_name<E: Styled>(e: E) -> E {
    e.flex_1()
        .min_w(px(0.)) // a flex child shrinks below its text only with this: the name ends in … instead of wrapping
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis()
        .text_size(gpui::rems(13. / 16.))
        .font_weight(gpui::FontWeight::SEMIBOLD)
}

/// The row over the fader (an input's pan).
pub fn pan_row() -> gpui::Div {
    div().h(px(look::PAN_H)).flex_none().flex().items_center().gap_2()
}

/// The peak readout over a fader; a click resets it.
pub fn peak_readout(id: impl Into<gpui::ElementId>, label: &str, meter: &Meter) -> gpui::Stateful<gpui::Div> {
    let (peak, tone) = meter.readout();
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(format!("{label} peak {peak} dB, click to reset"))
        .h(gpui::rems(look::READOUT_H / 16.)) // rows with words grow with the zoom
        .flex_none()
        .text_color(rgb(readout_color(tone)))
        .child(peak)
}

/// The row of a fader, its scale and its meter, shrinking in a short window.
pub fn fader_zone(shrink: f32, height: f32) -> gpui::Div {
    div()
        .flex()
        .flex_shrink(shrink)
        .h(px(height))
        .min_h(px(crate::widgets::fader::FADER_MIN))
        .gap(px(look::FADER_GAP))
        .justify_center()
}

/// The foot under the fader: the same rows at the same heights on every strip and the pinned ones.
pub fn foot(full: bool) -> gpui::Div {
    div()
        .h(gpui::rems(if full { look::FOOT_H } else { look::FOOT_C } / 16.))
        .flex_none()
        .pt_1()
        .flex()
        .flex_col()
        .gap_1()
}

/// The fader's value, the foot's first row.
pub fn fader_value(text: String) -> gpui::Div {
    div()
        .flex_1()
        .h(gpui::rems(look::READOUT_H / 16.))
        .flex()
        .justify_center()
        .text_size(gpui::rems(11. / 16.))
        .child(text)
}

/// The name plate at a strip's bottom, in its colour.
pub fn plate(name: String, color: u32) -> gpui::Div {
    div()
        .h(px(look::LAMP_H))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .px_2()
        .rounded(px(6.))
        .bg(rgb(look::mix(pal().panel, color, 0.22)))
        .border_1()
        .border_color(look::tint(color, 0.4))
        .text_size(gpui::rems(11. / 16.))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(rgb(pal().text))
        .overflow_hidden()
        .whitespace_nowrap()
        // a long name ends in …, not cut on both sides
        .child(div().min_w_0().truncate().child(name))
}

/// The peak readout's colour.
pub fn readout_color(r: Readout) -> u32 {
    match r {
        Readout::Plain => pal().muted,
        Readout::Amber => look::ink(AMBER),
        Readout::Red => look::ink(RED),
    }
}
