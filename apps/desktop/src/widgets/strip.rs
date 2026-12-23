//! The console's strip parts: inputs, friends and the jam Mix view are made of these, so they match and their rows line
//! up.
use gpui::{
    InteractiveElement as _, ParentElement as _, Role, StatefulInteractiveElement as _, Styled, div, px, rgb, rgba,
};

use crate::mixer::look;
use crate::mixer::meter::{Meter, Readout};
use crate::palette::{AMBER, RED, current as pal};
use crate::widgets::motion::{Eased, Motion as _};
use crate::widgets::tokens::{R_MD, elev_1, u};

/// Every channel strip's width at 100%, whatever it holds, so their faders line up in even steps. The narrowest that
/// takes "Instrument track" with DRY and In 1 + 2, In 1, In 2 on one line.
pub const WIDTH: f32 = 132.0;

/// A strip's body (today's `.strip`): the card, its colour a bar on top; a brighter ring under the pointer.
pub fn frame(id: impl Into<gpui::ElementId>, color: u32) -> Eased {
    let ring = gpui::BoxShadow {
        color: rgba(pal().line_2).into(),
        offset: gpui::point(px(0.), px(0.)),
        blur_radius: px(0.),
        spread_radius: px(1.),
        inset: false,
    };
    let lit: Vec<_> = std::iter::once(ring).chain(elev_1()).collect();
    div()
        .id(id)
        .w(u(WIDTH))
        .flex_shrink_0()
        .flex()
        .flex_col()
        .gap_1()
        .p_1()
        .rounded(R_MD)
        .bg(rgb(pal().panel))
        .shadow(elev_1())
        .child(top_bar(rgb(color)).mt(u(-4.)).mx(u(-4.)).mb(px(1.)))
        .hover_ease(|s| s.shadow(lit))
}

/// The 3 px bar along a strip's top: the top of a rounded slab, so its corners follow the strip's and don't stick
/// out (a 3 px element can't round that far itself).
pub fn top_bar(fill: impl Into<gpui::Fill>) -> gpui::Div {
    div()
        .h(u(3.))
        .flex_none()
        .overflow_hidden()
        .child(div().h(u(20.)).rounded(R_MD).bg(fill))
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
    div().h(u(look::PAN_H)).flex_none().flex().items_center().gap_2()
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
        .h(u(height))
        .min_h(u(crate::widgets::fader::FADER_MIN))
        .gap(u(look::FADER_GAP))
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
        .h(u(look::LAMP_H))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .px_2()
        .rounded(u(6.))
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
