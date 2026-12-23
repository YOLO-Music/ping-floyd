//! Draws `ears`: the quick popover beside a clicked tile or voice row, and the voice part of a person card (the delay
//! graph, Volume and Mute for me), which #998's card embeds.
use crate::widgets::motion::Presence;
use crate::widgets::popover::popover;
use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    App, Bounds, Context, ElementId, FocusHandle, InteractiveElement, IntoElement, ParentElement, PathBuilder, Pixels,
    Point, Render, Role, SharedString, StatefulInteractiveElement, Styled, Window, anchored, canvas, deferred, div,
    point, prelude::FluentBuilder as _, px, rgb,
};

use pf_proto::MemberId;

use super::{CardVoiceVm, Ears, EarsVm, FLOOR_DB, FaderVm, GraphVm, JAM_TIP, with_db, with_mute_toggled};
use crate::mixer::look;
use crate::palette::pal;
use crate::views::call_model::CallAction;
use crate::views::call_view::{GREEN, OnAction, TILE};
use crate::widgets::a11y::{FocusRule, focus_ring};
use crate::widgets::button::{icon_btn, quiet, small};
use crate::widgets::lamp::lamp;
use crate::widgets::tooltip::tip;
use crate::widgets::{Slider, icon, slider_capped};
use pf_core::people::ink_on;

/// A volume fader's range: −∞ to 0 dB in 0.5 dB steps (no boost, as today).
const VOLUME: Slider = Slider {
    min: FLOOR_DB as f64,
    max: 0.0,
    step: 0.5,
};

/// GPUI clicks a focused element on Enter and Space itself, so a click is all a lamp needs.
fn pressed(
    el: crate::widgets::motion::Eased,
    run: impl Fn(&mut Window, &mut App) + 'static,
) -> crate::widgets::motion::Eased {
    focus_ring(el).on_click(move |_, w, cx| run(w, cx))
}

/// A friend's volume fader (their voice or their instrument, only for you).
fn fader(
    id: SharedString,
    f: &FaderVm,
    name: String,
    ears: Ears,
    on: &OnAction,
    window: &mut Window,
    cx: &mut App,
) -> gpui::Stateful<gpui::Div> {
    let (track, a) = (f.track, on.clone());
    slider_capped(
        id,
        &f.label,
        f64::from(f.db),
        VOLUME,
        move |db, w, cx| {
            a(
                CallAction::SetEars {
                    name: name.clone(),
                    ears: with_db(ears, track, db as f32),
                },
                w,
                cx,
            );
        },
        window,
        cx,
        pal().accent,
    )
}

/// One fader row: its title, its mute lamp, the fader with its dB, and under it the live level of what they send.
#[allow(clippy::too_many_arguments)] // the row's data, plus GPUI's window and app the fader needs
pub fn fader_row(
    key: &str,
    f: &FaderVm,
    name: &str,
    ears: Ears,
    level_db: Option<f32>,
    on: &OnAction,
    window: &mut Window,
    cx: &mut App,
) -> gpui::Div {
    let id = SharedString::from(format!("{key}-{:?}", f.track));
    let (track, name) = (f.track, name.to_string());
    let (b, n2) = (on.clone(), name.clone());
    let fader = fader(id.clone(), f, name, ears, on, window, cx).w_full();
    let mute = lamp(
        SharedString::from(format!("{id}-mute")),
        // the name holds the words it shows (WCAG 2.5.3)
        if key == "card" {
            format!("Mute {n2} for me")
        } else {
            f.mute_label.clone()
        },
        if key == "card" { "Mute for me" } else { "Mute" },
        f.muted,
        look::LED_AMBER,
    )
    .flex_none()
    .px_2()
    .on_click(move |_, w, cx| {
        b(
            CallAction::SetEars {
                name: n2.clone(),
                ears: with_mute_toggled(ears, track),
            },
            w,
            cx,
        );
    });
    let level = level_db.map_or(0.0, |db| ((db - FLOOR_DB) / -FLOOR_DB).clamp(0.0, 1.0));
    div()
        .flex()
        .flex_col()
        .gap_1()
        .opacity(if f.off { 0.45 } else { 1.0 })
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().w(gpui::rems(76. / 16.)).child(f.title))
                .child(mute)
                .child(div().flex_1())
                .child(div().text_xs().text_color(rgb(pal().muted)).child(f.value.clone())),
        )
        .child(fader)
        // the hairline meter: what they send, before our fader (the card has none)
        .when(level_db.is_some(), |d| {
            d.child(
                div()
                    .w(gpui::rems(200. / 16.))
                    .h(gpui::rems(2. / 16.))
                    .bg(rgb(pal().row))
                    .child(div().h_full().w(gpui::relative(level)).bg(rgb(GREEN))),
            )
        })
}

/// A delay graph, `w` × `h`: hover for one sample, otherwise its low/avg/high.
fn graph(key: &str, g: &GraphVm, h: f32, window: &mut Window, cx: &mut App) -> gpui::Div {
    let id = ElementId::Name(SharedString::from(format!("{key}-graph")));
    let hover = window
        .use_keyed_state(id.clone(), cx, |_, _| Rc::new(Cell::new(None::<f32>)))
        .read(cx)
        .clone();
    let bounds = Rc::new(Cell::new(Bounds::<Pixels>::default()));
    let text = hover.get().and_then(|x| g.at(x)).unwrap_or_else(|| g.summary.clone());
    let points = g.points.clone();
    let (b, hv, hv_out) = (bounds.clone(), hover.clone(), hover.clone());
    let plot = canvas(
        move |bb, _, _| b.set(bb),
        move |bb, (), window, _| {
            let at = |(x, y): (f32, f32)| -> Point<Pixels> {
                point(
                    bb.left() + px(x * f32::from(bb.size.width)),
                    bb.bottom() - px(y * f32::from(bb.size.height)),
                )
            };
            let mut path = PathBuilder::stroke(px(1.5));
            for (i, p) in points.iter().enumerate() {
                if i == 0 {
                    path.move_to(at(*p));
                } else {
                    path.line_to(at(*p));
                }
            }
            if let Ok(p) = path.build() {
                window.paint_path(p, rgb(pal().accent));
            }
        },
    )
    .size_full();
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .id(id)
                .role(Role::Image)
                .aria_label(g.summary.clone())
                .w_full()
                .h(px(h))
                .bg(rgb(TILE))
                .rounded_sm()
                .on_mouse_move(move |e, window, _| {
                    let bb = bounds.get();
                    if bb.size.width > px(0.) {
                        hv.set(Some(f32::from(e.position.x - bb.left()) / f32::from(bb.size.width)));
                        window.refresh();
                    }
                })
                .on_hover(move |inside, window, _| {
                    if !inside {
                        hv_out.set(None);
                        window.refresh();
                    }
                })
                .child(plot),
        )
        .child(div().text_xs().text_color(rgb(pal().muted)).child(text))
}

/// The quick popover at `at` (beside what was clicked), kept on screen; Escape or a click outside closes it.
fn ears_popover(
    vm: &EarsVm,
    at: Point<Pixels>,
    first: &FocusHandle,
    on: &OnAction,
    closing: bool,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement + use<> {
    let (close, profile, shut) = (on.clone(), on.clone(), on.clone());
    let id = vm.id.clone();
    let mut body = popover(
        "ears-pop",
        format!("{}: volume, mute", vm.name),
        closing,
        move |w, cx| {
            close(CallAction::CloseEars, w, cx);
        },
    )
    // today's `.ears-pop`: 320 px with the person's colour along its top
    .w(gpui::rems(320. / 16.))
    .child(div().h(gpui::rems(3. / 16.)).bg(rgb(vm.color)))
    .child(
        div()
            .p_2()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .flex_none()
                    .size(gpui::rems(32. / 16.))
                    .text_size(gpui::rems(14. / 16.))
                    .font_weight(gpui::FontWeight::BOLD)
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(rgb(vm.color))
                    .text_color(rgb(ink_on(vm.color)))
                    .child(vm.initial.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(vm.name.clone()),
            )
            .child(pressed(icon_btn("ears-close", "x", "Close", None), move |w, cx| {
                shut(CallAction::CloseEars, w, cx);
            })),
    );
    let mut rows = div().px_2().pb_2().flex().flex_col().gap_2();
    for f in &vm.faders {
        rows = rows.child(fader_row(
            "ears",
            f,
            &vm.name,
            vm.ears,
            vm.levels[f.track as usize],
            on,
            window,
            cx,
        ));
    }
    if let Some(g) = &vm.graph {
        rows = rows.child(graph("ears", g, 40.0, window, cx));
    }
    let foot = div()
        .flex()
        .items_center()
        .gap_2()
        .px_2()
        .pb_2()
        .child(
            div()
                .flex_1()
                .text_size(gpui::rems(12. / 16.))
                .text_color(rgb(pal().muted))
                .child("Only changes what you hear."),
        )
        .child(
            pressed(
                small(quiet("ears-profile", "View profile")).aria_label(format!("{}'s profile", vm.name)),
                move |w, cx| profile(CallAction::OpenProfile(id.clone()), w, cx),
            )
            .track_focus(first),
        );
    body = body.child(rows).child(foot);
    deferred(anchored().position(at).snap_to_window_with_margin(px(8.)).child(body)).with_priority(1)
}

/// The quick popover as its own view, so its faders get the window; the shell sets `vm`, `at` and `on` each frame.
/// Opening it moves focus in (its Profile), and closing gives focus back (a11y.rs `FocusRule`).
#[derive(Default)]
pub struct EarsPop {
    pub vm: Option<EarsVm>,
    /// Where it was opened: beside the click.
    pub at: Point<Pixels>,
    pub on: Option<OnAction>,
    focus: Option<FocusRule>,
    /// What is drawn: `vm`, and for a moment after it closed what it was.
    shown: Presence<EarsVm>,
}

impl EarsPop {
    fn rule(&mut self, cx: &mut App) -> &mut FocusRule {
        self.focus.get_or_insert_with(|| FocusRule::new(cx))
    }

    /// It is opening: remember what had focus, and move focus in on the next draw.
    pub fn opening(&mut self, window: &Window, cx: &mut App) {
        self.rule(cx).opening(window, cx);
    }

    /// It closed: give focus back on the next draw.
    pub fn closing(&mut self, cx: &mut App) {
        self.rule(cx).closing();
    }
}

impl Render for EarsPop {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let open = self.vm.is_some();
        let rule = self.focus.get_or_insert_with(|| FocusRule::new(cx));
        rule.settle(window, cx, open, None);
        let first = rule.first.clone();
        self.shown.set(self.vm.clone(), cx);
        match (self.shown.get(cx), &self.on) {
            (Some((vm, closing)), Some(on)) => {
                ears_popover(vm, self.at, &first, on, closing, window, cx).into_any_element()
            }
            _ => div().into_any_element(),
        }
    }
}

/// The voice part of a friend's person card, laid out as today's: the delay, its 2-minute graph and the jam tip over the
/// actions; Ring and their voice's volume (both while they are in voice) among them.
pub struct CardVoice {
    pub above: gpui::Div,
    pub ring: Option<gpui::AnyElement>,
    pub volume: Option<gpui::AnyElement>,
}

pub fn card_voice(
    vm: &CardVoiceVm,
    id: &MemberId,
    name: &str,
    on: &OnAction,
    window: &mut Window,
    cx: &mut App,
) -> CardVoice {
    let mut above = div().flex().flex_col().gap_2();
    if let Some(d) = &vm.delay {
        above = above.child(div().text_color(rgb(pal().muted)).child(d.clone()));
    }
    if let Some(g) = &vm.graph {
        above = above.child(graph("card", g, 56.0, window, cx));
    }
    if vm.jam_tip {
        above = above.child(div().text_xs().text_color(rgb(pal().muted)).child(JAM_TIP));
    }
    let ring = vm.ring.then(|| {
        let says = if vm.ringing {
            format!("Ringing {name}")
        } else {
            format!("Ring {name} into voice")
        };
        let button = icon_btn("card-ring", "phone", says.clone(), None)
            .bg(rgb(pal().secondary))
            .tooltip(tip(says));
        // not pressed again while it rings
        if vm.ringing {
            button.aria_disabled(true).opacity(0.5).into_any_element()
        } else {
            let (id, r) = (id.clone(), on.clone());
            pressed(button, move |w, cx| r(CallAction::Ring(id.clone()), w, cx)).into_any_element()
        }
    });
    let volume = vm.volume.as_ref().map(|f| {
        let glyph = if f.muted { "volume-x" } else { "volume-2" };
        div()
            .flex_1()
            .min_w(px(0.))
            .flex()
            .items_center()
            .gap_1()
            .opacity(if f.off { 0.45 } else { 1.0 })
            .child(icon(glyph, 16., rgb(pal().text_2)))
            .child(
                div().flex_1().min_w(px(0.)).child(
                    fader(
                        SharedString::from(format!("card-{:?}", f.track)),
                        f,
                        name.to_string(),
                        vm.ears,
                        on,
                        window,
                        cx,
                    )
                    .w_full()
                    .min_w(px(0.)),
                ),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(gpui::rems(12. / 16.))
                    .text_color(rgb(pal().text_2))
                    .child(f.value.clone()),
            )
            .into_any_element()
    });
    CardVoice { above, ring, volume }
}
