//! An on/off setting, and the info button that holds its longer help.
use gpui::{
    App, ClickEvent, Entity, InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce, Role, SharedString,
    StatefulInteractiveElement as _, StyleRefinement, Styled as _, Toggled, Window, anchored, deferred, div,
    prelude::FluentBuilder as _, px, rgb, rgba,
};

use super::a11y::focus_ring;
use super::motion::{T_1, T_2, mix, tween};
use super::tokens as t;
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
    /// A card's own switch in a `.us-row` (Who can join): its words aren't bold.
    Plain,
}

/// The track's colour, off and on; the knob is `--knob` on both.
fn track_colors(p: &Palette, look: Look) -> (u32, u32) {
    let on = match look {
        Look::Card | Look::Plain => p.accent,
        Look::Set => p.green,
        Look::Stop => p.red,
    };
    (p.secondary, on)
}

/// today's track, 34 x 20 (in User settings 40 x 24); `v` is the knob's way from 0 (off) to 1 (on), `tint` the colour's.
fn track(v: f32, tint: f32, look: Look) -> gpui::Div {
    let p = pal();
    let (off, on) = track_colors(&p, look);
    let card = matches!(look, Look::Card | Look::Plain);
    let (w, h, knob, travel) = if card {
        (34., 20., 16., 14.)
    } else {
        (40., 24., 18., 16.)
    };
    div()
        .flex_none()
        .w(t::u(w))
        .h(t::u(h))
        .rounded_full()
        .bg(mix(rgb(off).into(), rgb(on).into(), tint))
        // `input.ui-switch` rings its off track; User settings' own switches don't
        .border_1()
        .border_color(mix(rgb(if card { p.muted } else { off }).into(), rgb(on).into(), tint))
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
    super::found::note(label, help);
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
        .child({
            // today's track turns its colour over --t-1, the knob slides over --t-2
            let to = if on { 1. } else { 0. };
            tween("track", to, T_1, move |c| {
                tween("knob", to, T_2, move |v| track(v, c, look).into_any_element()).into_any_element()
            })
        })
}

/// A setting's name with an info button holding its longer help (on hover, and as its description).
pub fn titled(id: &'static str, name: &'static str, help: &'static str) -> gpui::Div {
    div().flex().gap_2().items_center().child(name).child(info(id, help))
}

/// Today's `.ui-info`: an ⓘ whose click opens its longer help in a popover beside the label (`uiInfo`).
pub fn info(id: &'static str, help: &'static str) -> impl IntoElement {
    Info { id, help }
}

#[derive(IntoElement)]
struct Info {
    id: &'static str,
    help: &'static str,
}

impl RenderOnce for Info {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = pal();
        let Self { id, help } = self;
        let state = window.use_keyed_state(id, cx, |_, _| false);
        let open = *state.read(cx);
        let set = move |to: bool, state: &Entity<bool>, cx: &mut App| {
            state.update(cx, |o, cx| {
                *o = to;
                cx.notify();
            });
        };
        let (press, key, away) = (state.clone(), state.clone(), state);
        let lit = move |s: StyleRefinement| s.bg(rgba(p.wash_2)).text_color(rgb(p.text));
        let button = focus_ring(div().id(id))
            .role(Role::Button)
            .aria_label("About this")
            .aria_description(help)
            .aria_expanded(open)
            .focusable()
            .tab_stop(true)
            .cursor_pointer()
            .flex_none()
            .size(t::u(20.))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .text_color(rgb(p.muted))
            .when(open, |d| d.bg(rgba(p.wash_2)).text_color(rgb(p.text)))
            .hover(lit)
            .child(super::icons::icon("info", 14., rgb(p.muted)))
            .on_click(move |_, _, cx| set(!open, &press, cx))
            .on_key_down(move |e, _, cx| {
                if open && e.keystroke.key == "escape" {
                    set(false, &key, cx);
                    cx.stop_propagation();
                }
            });
        let pop = open.then(|| {
            let card = div()
                .id("info-pop")
                .role(Role::Note)
                .aria_label(help)
                .occlude()
                .max_w(t::u(280.))
                .px(t::S_3)
                .py(t::u(10.))
                .rounded(t::R_MD)
                .bg(rgb(p.float))
                .shadow(t::elev_2())
                .text_size(t::FS_SM)
                .line_height(gpui::relative(t::LH))
                .font_weight(gpui::FontWeight::NORMAL)
                .text_color(rgb(p.text_2))
                .child(help);
            div().h_0().child(
                deferred(
                    anchored()
                        // today's 4 px under the button
                        .offset(gpui::point(px(0.), t::u(4.).to_pixels(window.rem_size())))
                        .snap_to_window_with_margin(px(8.))
                        .child(card),
                )
                .with_priority(2),
            )
        });
        // a press anywhere but the button closes it
        div()
            .flex_none()
            .flex()
            .flex_col()
            .child(button)
            .children(pop)
            .when(open, |d| d.on_mouse_down_out(move |_, _, cx| set(false, &away, cx)))
    }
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
