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

/// Which of today's switches it is: a card's own (`input.ui-switch`), or one of User settings' bigger ones
/// (`.us-dnd`), green while on (`.us-sw`) or red (Do Not Disturb and its like).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Look {
    /// Accent while on, 34 x 20.
    Card,
    /// Green while on.
    Set,
    /// Red while on.
    Stop,
}

/// The track's colour, off and on; the knob is `--knob` on both.
fn track_colors(p: &Palette, look: Look) -> (u32, u32) {
    let on = match look {
        Look::Card => p.accent,
        Look::Set => p.green,
        Look::Stop => p.red,
    };
    (p.secondary, on)
}

/// today's track, 34 x 20 (in User settings 40 x 24); `v` is 0 off, 1 on, and between while the knob slides.
fn track(v: f32, look: Look) -> gpui::Div {
    let p = pal();
    let (off, on) = track_colors(&p, look);
    let (w, h, knob, travel) = if look == Look::Card {
        (34., 20., 16., 14.)
    } else {
        (40., 24., 18., 16.)
    };
    div()
        .flex_none()
        .w(t::u(w))
        .h(t::u(h))
        .rounded_full()
        .bg(mix(rgb(off).into(), rgb(on).into(), v))
        // `input.ui-switch` rings its off track; User settings' own switches don't
        .border_1()
        .border_color(mix(
            rgb(if look == Look::Card { p.muted } else { off }).into(),
            rgb(on).into(),
            v,
        ))
        .relative()
        .child(
            div()
                .absolute()
                .top(t::u((h - knob) / 2. - 1.))
                .left(t::u((h - knob) / 2. - 1. + travel * v))
                .size(t::u(knob))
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
    switch_as(Look::Card, id, label, help, on, h)
}

/// [`switch`] in one of User settings' looks, whose rows' names are not bold (`.us-row`).
pub fn switch_as(
    look: Look,
    id: impl Into<gpui::ElementId>,
    label: &str,
    help: &str,
    on: bool,
    h: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    let p = pal();
    // `.us-row` words are bigger than the rest (see `views::settings::plain`)
    let us = look != Look::Card;
    let (size, lh) = if us { (t::FS_BASE, 1.4) } else { (t::FS_MD, t::LH_TIGHT) };
    let quiet = if us { p.text_2 } else { p.muted };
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
                        .text_size(size)
                        .font_weight(if us {
                            gpui::FontWeight::NORMAL
                        } else {
                            gpui::FontWeight::SEMIBOLD
                        })
                        .line_height(gpui::relative(lh))
                        .child(label.to_string()),
                )
                .children((!help.is_empty()).then(|| {
                    div()
                        .mt(t::u(2.))
                        .text_size(t::FS_SM)
                        .line_height(gpui::relative(lh))
                        .text_color(rgb(quiet))
                        .child(help.to_string())
                })),
        )
        .child(tween("knob", if on { 1. } else { 0. }, T_2, move |v| {
            track(v, look).into_any_element()
        }))
}

/// A setting's name with an info button holding its longer help (on hover, and as its description).
pub fn titled(id: &'static str, name: &'static str, help: &'static str) -> gpui::Div {
    div().flex().gap_2().items_center().child(name).child(info(id, help))
}

/// The info button itself: `help` on hover and as its description.
pub fn info(id: &'static str, help: &'static str) -> impl IntoElement {
    let p = pal();
    focus_ring(div().id(id).rounded_full())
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
            for look in [Look::Card, Look::Set, Look::Stop] {
                let (off, on) = track_colors(&p, look);
                for track in [off, on] {
                    assert!(contrast(track, p.knob) >= 3.0, "{theme:?} {look:?}");
                }
            }
        }
    }
}
