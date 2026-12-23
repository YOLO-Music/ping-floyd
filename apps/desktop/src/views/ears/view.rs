//! Draws `ears`: the quick popover beside a clicked tile or voice row, and the voice part of a person card (the delay
//! graph, Volume and Mute for me), which #998's card embeds.
use crate::widgets::motion::{Enter, Motion as _, Presence, T_3};
use crate::widgets::popover::popover;
use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    App, Bounds, Context, ElementId, FocusHandle, InteractiveElement, IntoElement, ParentElement, PathBuilder, Pixels,
    Point, Render, Role, SharedString, StatefulInteractiveElement, Styled, Window, anchored, canvas, deferred, div,
    point, px, rgb,
};

use pf_proto::MemberId;

use super::{CardVoiceVm, Ears, EarsVm, FLOOR_DB, FaderVm, GraphVm, JAM_TIP, with_db, with_mute_toggled};
use crate::mixer::look;
use crate::palette::pal;
use crate::views::call_model::CallAction;
use crate::views::call_view::{GREEN, OnAction};
use crate::views::people::{avatar, styled_name};
use crate::widgets::a11y::{FocusRule, focus_ring};
use crate::widgets::button::{icon_btn, link};
use crate::widgets::lamp::lamp;
use crate::widgets::tokens::R_LG;
use crate::widgets::tokens::{FS_BASE, FS_MD, FS_SM, FS_XL, u};
use crate::widgets::tooltip::tip;
use crate::widgets::{Slider, icon, slider};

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
    slider(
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
    // today's `.fader-box`: a 120 px row fader and its 48 px value, whatever the card's width
    let fader = fader(id.clone(), f, name, ears, on, window, cx).w(u(120.));
    let mute = lamp(
        SharedString::from(format!("{id}-mute")),
        f.mute_label.clone(),
        "",
        f.muted,
        look::LED_AMBER,
    )
    // today's `.ears-pop .lamp.ear-mute`: a 32 px icon
    .flex_none()
    .w(u(32.))
    .h(u(32.))
    .child(icon(
        if f.muted { "volume-x" } else { "volume-2" },
        16.,
        rgb(pal().text),
    ))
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
                .gap(u(6.))
                .child(
                    div()
                        .flex_1()
                        .text_size(FS_MD)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(f.title),
                )
                .child(mute),
        )
        .child(
            div().flex().items_center().child(fader).child(
                div()
                    .flex_none()
                    .w(u(48.))
                    .text_right()
                    .text_size(FS_SM)
                    .text_color(rgb(pal().text_2))
                    .child(f.value.clone()),
            ),
        )
        // today's `.ears-pop .ear-meter`: what they send, before our fader; the well shows even while silent
        .child(
            div()
                .w(u(120.))
                .h(u(2.))
                .rounded(px(1.))
                .overflow_hidden()
                .bg(rgb(pal().well))
                .child(div().h_full().w(gpui::relative(level)).bg(rgb(GREEN))),
        )
}

/// The graph's line through `points` (0…1 across and up) in `bb`, `pad` px off its top and bottom.
fn line_in(bb: Bounds<Pixels>, pad: f32, (x, y): (f32, f32)) -> Point<Pixels> {
    let (w, h) = (f32::from(bb.size.width), f32::from(bb.size.height));
    point(bb.left() + px(x * w), bb.bottom() - px(pad + y * (h - 2. * pad)))
}

fn stroke(points: &[(f32, f32)], width: f32, at: impl Fn((f32, f32)) -> Point<Pixels>, window: &mut Window) {
    let mut path = PathBuilder::stroke(px(width));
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
}

/// Today's `.ears-ping`: the last minute as a bare line, the delay now beside it.
fn spark(g: &GraphVm) -> gpui::Div {
    let points = g.points.clone();
    let plot = canvas(
        |_, _, _| (),
        move |bb, (), window, _| {
            let z = f32::from(window.rem_size()) / 16.;
            // the popover's own scale: the highest point reaches the top
            stroke(&points, 1.5 * z, |(x, y)| line_in(bb, z, (x, y * 1.2)), window);
        },
    )
    .size_full();
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(
            div()
                .id("ears-graph")
                .role(Role::Image)
                .aria_label(g.summary.clone())
                .flex_1()
                .h(u(20.))
                .child(plot),
        )
        .child(
            div()
                .flex_none()
                .text_size(FS_SM)
                .text_color(rgb(pal().text_2))
                .child(format!("{} ms", g.last_ms())),
        )
}

/// Today's `.person-graph`: the line over its axis, a cursor and dot on the sample under the pointer, its words below.
fn graph(key: &str, g: &GraphVm, window: &mut Window, cx: &mut App) -> gpui::Div {
    let id = ElementId::Name(SharedString::from(format!("{key}-graph")));
    let hover = window
        .use_keyed_state(id.clone(), cx, |_, _| Rc::new(Cell::new(None::<f32>)))
        .read(cx)
        .clone();
    let bounds = Rc::new(Cell::new(Bounds::<Pixels>::default()));
    let text = hover.get().and_then(|x| g.at(x)).unwrap_or_else(|| g.summary.clone());
    let pick = hover.get().and_then(|x| g.nearest(x));
    let points = g.points.clone();
    let (measured, moved, left) = (bounds.clone(), hover.clone(), hover.clone());
    let plot = canvas(
        move |bb, _, _| measured.set(bb),
        move |bb, (), window, _| {
            let z = f32::from(window.rem_size()) / 16.;
            let at = |p| line_in(bb, 2. * z, p);
            let axis = |from: Point<Pixels>, to: Point<Pixels>, window: &mut Window| {
                let mut path = PathBuilder::stroke(px(z));
                path.move_to(from);
                path.line_to(to);
                if let Ok(p) = path.build() {
                    window.paint_path(p, rgb(pal().secondary));
                }
            };
            axis(at((0., 0.)), at((1., 0.)), window);
            let picked = pick.and_then(|i| points.get(i).copied());
            if let Some((x, _)) = picked {
                axis(line_in(bb, 0., (x, 0.)), line_in(bb, 0., (x, 1.)), window);
            }
            stroke(&points, 2. * z, at, window);
            if let Some(p) = picked {
                let (c, r) = (at(p), px(4. * z));
                let dot = Bounds::from_corners(c - point(r, r), c + point(r, r));
                window.paint_quad(gpui::quad(
                    dot,
                    r,
                    rgb(pal().accent),
                    px(2. * z),
                    rgb(pal().bg),
                    gpui::BorderStyle::Solid,
                ));
            }
        },
    )
    .size_full();
    div()
        .flex()
        .flex_col()
        .gap_1()
        .mt_1()
        .mb_3()
        .child(
            div()
                .id(id)
                .role(Role::Image)
                .aria_label(g.summary.clone())
                .w_full()
                .h(u(72.))
                .cursor(gpui::CursorStyle::Crosshair)
                .on_mouse_move(move |e, window, _| {
                    let bb = bounds.get();
                    if bb.size.width > px(0.) {
                        moved.set(Some(f32::from(e.position.x - bb.left()) / f32::from(bb.size.width)));
                        window.refresh();
                    }
                })
                .on_hover(move |inside, window, _| {
                    if !inside {
                        left.set(None);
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
    // it comes as today's `dialog.card`, not as a menu
    .enter(Enter::RISE, T_3)
    // today's `.ears-pop`: a 320 px card with their colour along its top
    .w(gpui::rems(320. / 16.))
    .rounded(R_LG)
    .bg(rgb(pal().bg))
    .relative()
    .child(
        div()
            .absolute()
            .inset_0()
            .rounded(R_LG)
            .border_t_3()
            .border_color(rgb(vm.color)),
    )
    .child(
        div()
            .px_6()
            .pt_5()
            .pb_3()
            .flex()
            .items_center()
            .gap_2()
            .child(avatar(&vm.name, vm.pic.as_deref(), None, 32.))
            .child(
                styled_name(&vm.name, vm.profile.as_ref())
                    .flex_1()
                    .truncate()
                    .text_size(FS_XL)
                    .font_weight(gpui::FontWeight::SEMIBOLD),
            )
            .child(pressed(icon_btn("ears-close", "x", "Close", None), move |w, cx| {
                shut(CallAction::CloseEars, w, cx);
            })),
    );
    let mut rows = div().px_6().flex().flex_col().gap(u(14.));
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
        rows = rows.child(spark(g));
    }
    let foot = div()
        .flex()
        .items_center()
        .gap_2()
        .px_6()
        .pt_4()
        .pb_6()
        .child(
            div()
                .flex_1()
                .text_size(gpui::rems(12. / 16.))
                .text_color(rgb(pal().muted))
                .child("Only changes what you hear."),
        )
        .child(
            link("ears-profile", "View profile")
                // today's `button.link` keeps the dialog's own type
                .text_size(FS_BASE)
                .font_weight(gpui::FontWeight::NORMAL)
                .aria_label(format!("{}'s profile", vm.name))
                .on_click(move |_, w, cx| profile(CallAction::OpenProfile(id.clone()), w, cx))
                .track_focus(first),
        );
    body = body.child(rows).child(foot);
    // today's `placeEars`: centred below what was clicked, else above it
    let from = super::ANCHOR.get();
    let place = if from.size.width > px(0.) {
        let gap = px(8.);
        // shortcut: its usual height, not measured; a popover with a graph may be snapped up over its tile
        let fits = from.bottom() + gap + window.rem_size() * (180. / 16.) <= window.viewport_size().height - gap;
        let (anchor, y) = if fits {
            (gpui::Anchor::TopCenter, from.bottom() + gap)
        } else {
            (gpui::Anchor::BottomCenter, from.top() - gap)
        };
        anchored().anchor(anchor).position(point(from.center().x, y))
    } else {
        anchored().position(at)
    };
    deferred(place.snap_to_window_with_margin(px(8.)).child(body)).with_priority(1)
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
    pub above: Option<gpui::Div>,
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
    if let Some(g) = &vm.graph {
        above = above.child(graph("card", g, window, cx));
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
    // nothing to show takes no gap
    let above = (vm.graph.is_some() || vm.jam_tip).then_some(above);
    CardVoice { above, ring, volume }
}
