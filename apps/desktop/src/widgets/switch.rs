//! An on/off setting, and the "?" that holds its longer help.
use gpui::{
    ClickEvent, InteractiveElement as _, IntoElement, ParentElement as _, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Toggled, Window, div, px, rgb,
};

use super::a11y::focus_ring;
use super::tooltip::tip;
use crate::mixer::look;
use crate::palette::{Palette, current as pal};

/// The track's and the knob's colours. A light theme's text is dark, so there the knob is the background over a grey track.
fn knob_colors(p: &Palette, light: bool, on: bool) -> (u32, u32) {
    match (on, light) {
        (true, _) => (p.accent, p.on_accent),
        (false, true) => (p.muted, p.bg),
        (false, false) => (p.row, p.text),
    }
}

/// A switch with its label, and `help` under it unless empty.
pub fn switch(
    id: impl Into<gpui::ElementId>,
    label: &str,
    help: &str,
    on: bool,
    h: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    let p = pal();
    let (track, knob) = knob_colors(&p, look::light(), on);
    div()
        .flex()
        .flex_col()
        .child(
            focus_ring(div().id(id))
                .role(Role::Switch)
                .aria_label(SharedString::from(label.to_string()))
                .aria_toggled(if on { Toggled::True } else { Toggled::False })
                .focusable()
                .tab_stop(true)
                .flex()
                .gap_2()
                .items_center()
                .on_click(h)
                .child(
                    div()
                        .w(gpui::rems(36. / 16.))
                        .h(gpui::rems(18. / 16.))
                        .rounded_full()
                        .bg(rgb(track))
                        .child(
                            div()
                                .size(gpui::rems(14. / 16.))
                                .mt(gpui::rems(2. / 16.))
                                .rounded_full()
                                .bg(rgb(knob))
                                .ml(px(if on { 20. } else { 2. })),
                        ),
                )
                .child(label.to_string()),
        )
        .children((!help.is_empty()).then(|| {
            div()
                .text_size(gpui::rems(12. / 16.))
                .text_color(rgb(p.muted))
                .child(help.to_string())
        }))
}

/// A setting's name with a "?" holding its longer help (on hover, and as its description).
pub fn titled(id: &'static str, name: &'static str, help: &'static str) -> gpui::Div {
    div().flex().gap_2().items_center().child(name).child(info(id, help))
}

/// The "?" itself: `help` on hover and as its description.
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
        .bg(rgb(p.row))
        .flex()
        .items_center()
        .justify_center()
        .text_size(gpui::rems(11. / 16.))
        .child("?")
        .tooltip(tip(help))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::palette::{Theme, contrast};

    #[test]
    fn the_knob_is_light_in_a_light_theme_and_shows_in_every_theme() {
        for t in Theme::ALL.into_iter().filter(|t| *t != Theme::System) {
            let light = matches!(t, Theme::Light | Theme::Aubergine);
            let p = Palette::of(t);
            for on in [false, true] {
                let (track, knob) = knob_colors(&p, light, on);
                assert!(contrast(track, knob) >= 3.0, "{t:?} on={on}");
                assert!(!light || contrast(knob, p.bg) < 1.5, "{t:?} on={on}: a dark knob");
            }
        }
    }
}
