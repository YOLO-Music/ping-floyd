//! One segment of a row of choices: filled with the accent when picked.
use gpui::{
    ClickEvent, InteractiveElement as _, IntoElement, ParentElement as _, Role, StatefulInteractiveElement as _,
    Styled as _, Window, div, rgb,
};

use super::a11y::focus_ring;
use super::motion::{Eased, Motion as _};
use super::tokens as t;
use crate::palette::current as pal;

/// One choice of a row (`.ui-seg-opt`). "Picked" outside the console (settings, dialogs) is this accent fill; on the
/// mixer and jam room it is `lamp_look`. Use nothing else for "picked".
pub fn segment(
    id: impl Into<gpui::ElementId>,
    label: impl Into<gpui::SharedString>,
    on: bool,
    h: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    let label = label.into();
    super::found::also(|| label.to_string());
    face(id, label, on).on_click(h)
}

/// A segment that can't be picked now: dimmed, with no click. Why is the caller's to say beside the row.
pub fn segment_off(id: impl Into<gpui::ElementId>, label: impl Into<gpui::SharedString>, on: bool) -> impl IntoElement {
    let label = label.into();
    super::found::also(|| label.to_string());
    face(id, label, on)
        .aria_disabled(true)
        .opacity(t::DISABLED)
        .cursor_default()
}

/// The well a row of segments sits in (`.ui-seg`): add them as children.
pub fn seg_track() -> gpui::Div {
    let p = pal();
    div()
        .flex()
        .flex_wrap()
        .self_start() // `inline-flex`: as wide as its choices
        .gap(t::u(2.))
        // today's 2 px: its line is an inset shadow, ours a border that takes one of them
        .p(t::u(1.))
        .rounded(t::R_SM)
        .bg(rgb(p.well))
        .border_1()
        .border_color(gpui::rgba(p.line))
}

pub(crate) fn face(id: impl Into<gpui::ElementId>, label: impl Into<gpui::SharedString>, on: bool) -> Eased {
    let p = pal();
    let label = label.into();
    focus_ring(
        div()
            .id(id)
            .role(Role::Button)
            .aria_label(label.clone())
            .aria_selected(on)
            .focusable()
            .tab_stop(true)
            .px(t::u(10.))
            .py(t::S_1)
            .text_center()
            .rounded(t::R_XS)
            .text_size(t::FS_SM)
            .line_height(t::u(18.))
            .font_weight(gpui::FontWeight::SEMIBOLD),
    )
    .child(label)
    .cursor_pointer()
    .bg(rgb(p.well))
    .text_color(rgb(p.text_2))
    .selected_ease(on, move |s| {
        s.bg(rgb(p.accent)).text_color(rgb(p.on_accent)).shadow(t::elev_1())
    })
    .hover_ease(move |s| if on { s } else { s.text_color(rgb(p.text)) })
}
