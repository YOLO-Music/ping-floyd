//! An on/off setting, and the info button that holds its longer help.
use gpui::{
    ClickEvent, InteractiveElement as _, IntoElement, ParentElement as _, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Toggled, Window, div, rgb,
};

use super::a11y::focus_ring;
use super::motion::{T_2, mix, tween};
use super::tokens as t;
use super::tooltip::tip;
use crate::palette::{Palette, current as pal};

/// The track's colour, off and on (`input.ui-switch`); the knob is `--knob` on both.
fn track_colors(p: &Palette) -> (u32, u32) {
    (p.secondary, p.accent)
}

/// today's 34 x 20 track; `v` is 0 off, 1 on, and between while the knob slides.
fn track(v: f32) -> gpui::Div {
    let p = pal();
    let (off, on) = track_colors(&p);
    div()
        .flex_none()
        .w(t::u(34.))
        .h(t::u(20.))
        .rounded_full()
        .bg(mix(rgb(off).into(), rgb(on).into(), v))
        // off: a ring, so the track shows on any surface
        .border_1()
        .border_color(mix(rgb(p.muted).into(), rgb(on).into(), v))
        .relative()
        .child(
            div()
                .absolute()
                .top(t::u(1.))
                .left(t::u(1. + 14. * v))
                .size(t::u(16.))
                .rounded_full()
                .bg(rgb(p.knob))
                .shadow(t::elev_1()),
        )
}

/// A setting's row (today's `uiRow`): its label and `help` (unless empty) on the left, the switch on the right. The
/// whole row toggles it.
pub fn switch(
    id: impl Into<gpui::ElementId>,
    label: &str,
    help: &str,
    on: bool,
    h: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    let p = pal();
    focus_ring(div().id(id))
        .role(Role::Switch)
        .aria_label(SharedString::from(label.to_string()))
        .aria_toggled(if on { Toggled::True } else { Toggled::False })
        .focusable()
        .tab_stop(true)
        .flex()
        .gap(t::S_3)
        .items_center()
        .py(t::S_2)
        .rounded(t::R_XS)
        .cursor_pointer()
        .on_click(h)
        .child(
            div()
                .flex_1()
                .min_w(gpui::px(0.))
                .child(
                    div()
                        .text_size(t::FS_MD)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .line_height(gpui::relative(t::LH_TIGHT))
                        .child(label.to_string()),
                )
                .children((!help.is_empty()).then(|| {
                    div()
                        .mt(t::u(2.))
                        .text_size(t::FS_SM)
                        .line_height(gpui::relative(t::LH_TIGHT))
                        .text_color(rgb(p.muted))
                        .child(help.to_string())
                })),
        )
        .child(tween("knob", if on { 1. } else { 0. }, T_2, |v| {
            track(v).into_any_element()
        }))
}

/// A setting's name with an info button holding its longer help (on hover, and as its description).
pub fn titled(id: &'static str, name: &'static str, help: &'static str) -> gpui::Div {
    div().flex().gap_2().items_center().child(name).child(info(id, help))
}

/// The info button itself: `help` on hover and as its description.
pub fn info(id: &'static str, help: &'static str) -> impl IntoElement {
    let p = pal();
    focus_ring(div().id(id))
        .role(Role::Note)
        .aria_label("About this")
        .aria_description(help)
        .focusable()
        .tab_stop(true)
        .flex_none()
        .size(gpui::rems(1.))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .child(super::icons::icon("info", 14., rgb(p.muted)))
        .tooltip(tip(help))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::palette::{Theme, contrast};

    #[test]
    fn the_knob_shows_on_the_track_in_every_theme() {
        for theme in Theme::ALL.into_iter().filter(|t| *t != Theme::System) {
            let p = Palette::of(theme);
            let (off, on) = track_colors(&p);
            for track in [off, on] {
                assert!(contrast(track, p.knob) >= 3.0, "{theme:?}");
            }
        }
    }
}
