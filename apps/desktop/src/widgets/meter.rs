//! A bar of how much of something is used, with its words over it.
use gpui::{
    InteractiveElement as _, ParentElement as _, Role, StatefulInteractiveElement as _, Styled as _, div, relative, rgb,
};

use crate::palette::current as pal;

/// `full` from 0 to 1; past 80% the bar takes the caution colour, and the words always say the numbers.
pub fn usage(id: impl Into<gpui::ElementId>, text: String, full: f64) -> gpui::Stateful<gpui::Div> {
    #[allow(clippy::cast_possible_truncation)] // a share of a bar's width
    let share = full.clamp(0.0, 1.0) as f32;
    let p = pal();
    div()
        .id(id)
        .role(Role::Meter)
        .aria_label(text.clone())
        .aria_numeric_value(full * 100.0)
        .aria_min_numeric_value(0.0)
        .aria_max_numeric_value(100.0)
        .flex()
        .flex_col()
        .gap_1()
        .child(text)
        .child(
            div().h(gpui::rems(8. / 16.)).rounded_full().bg(rgb(p.row)).child(
                div().h_full().w(relative(share)).rounded_full().bg(rgb(if full >= 0.8 {
                    p.caution
                } else {
                    p.accent
                })),
            ),
        )
}
