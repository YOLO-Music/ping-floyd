//! Draws `ears`: the quick popover beside a clicked tile or voice row, and the voice part of a person card (the delay
//! graph, Volume and Mute for me), which #998's card embeds.
use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    App, Bounds, Context, ElementId, InteractiveElement, IntoElement, ParentElement, PathBuilder, Pixels, Point,
    Render, Role, SharedString, StatefulInteractiveElement, Styled, Window, anchored, canvas, deferred, div, point, px,
    rgb,
};

use super::{CardVoiceVm, Ears, EarsVm, FLOOR_DB, FaderVm, GraphVm, JAM_TIP, Track, with_db, with_mute_toggled};
use crate::theme::{ACCENT, ERROR, MUTED, PANEL, SURFACE, TEXT};
use crate::views::call_model::CallAction;
use crate::views::call_view::{OnAction, ink_on};
use crate::widgets::a11y::focus_ring;
use crate::widgets::{Slider, slider};

const GREEN: u32 = 0x00a6_e3a1;
/// A volume fader's range: −∞ to 0 dB in 0.5 dB steps (no boost, as today).
const VOLUME: Slider = Slider {
    min: FLOOR_DB as f64,
    max: 0.0,
    step: 0.5,
};

/// A toggle drawn as a lamp: lit red while on, its name saying what a press does.
fn lamp(id: impl Into<ElementId>, text: &'static str, label: String, on: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .aria_toggled(on.into())
        .focusable()
        .tab_stop(true)
        .cursor_pointer()
        .px_2()
        .rounded_md()
        .text_xs()
        .bg(rgb(if on { ERROR } else { SURFACE }))
        .text_color(rgb(if on { PANEL } else { TEXT }))
        .child(text)
}

/// GPUI clicks a focused element on Enter and Space itself, so a click is all a lamp needs.
fn pressed(el: gpui::Stateful<gpui::Div>, run: impl Fn(&mut Window, &mut App) + 'static) -> gpui::Stateful<gpui::Div> {
    focus_ring(el).on_click(move |_, w, cx| run(w, cx))
}

/// One fader row: its title, its mute lamp, the fader with its dB, and under it the live level of what they send.
#[allow(clippy::too_many_arguments)] // the row's data, plus GPUI's window and app the fader needs
fn fader_row(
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
    let (a, b, n2) = (on.clone(), on.clone(), name.clone());
    let fader = slider(
        id.clone(),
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
    );
    let mute = pressed(
        lamp(
            SharedString::from(format!("{id}-mute")),
            "Mute",
            f.mute_label.clone(),
            f.muted,
        ),
        move |w, cx| {
            b(
                CallAction::SetEars {
                    name: n2.clone(),
                    ears: with_mute_toggled(ears, track),
                },
                w,
                cx,
            );
        },
    );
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
                .child(div().w(px(76.)).child(f.title))
                .child(mute)
                .child(div().flex_1())
                .child(div().text_xs().text_color(rgb(MUTED)).child(f.value.clone())),
        )
        .child(fader)
        // the hairline meter: what they send, before our fader
        .child(
            div()
                .w(px(200.))
                .h(px(2.))
                .bg(rgb(SURFACE))
                .child(div().h_full().w(gpui::relative(level)).bg(rgb(GREEN))),
        )
}

/// A delay graph, `w` × `h`: hover for one sample, otherwise its low/avg/high.
fn graph(key: &str, g: &GraphVm, w: f32, h: f32, window: &mut Window, cx: &mut App) -> gpui::Div {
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
                window.paint_path(p, rgb(ACCENT));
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
                .w(px(w))
                .h(px(h))
                .bg(rgb(0x0018_1825))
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
        .child(div().text_xs().text_color(rgb(MUTED)).child(text))
}

/// The quick popover at `at` (beside what was clicked), kept on screen; Escape or a click outside closes it.
fn ears_popover(
    vm: &EarsVm,
    ears: Ears,
    levels: [Option<f32>; 2],
    at: Point<Pixels>,
    on: &OnAction,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement + use<> {
    let (close, esc, profile) = (on.clone(), on.clone(), on.clone());
    let id = vm.id.clone();
    let mut body = div()
        .id("ears-pop")
        .role(Role::Dialog)
        .aria_label(format!("{}: volume, mute", vm.name))
        .occlude()
        .w(px(240.))
        .rounded_lg()
        .overflow_hidden()
        .bg(rgb(PANEL))
        .text_color(rgb(TEXT))
        .text_sm()
        .on_mouse_down_out(move |_, w, cx| close(CallAction::CloseEars, w, cx))
        .on_key_down(move |e, w, cx| {
            if e.keystroke.key == "escape" {
                esc(CallAction::CloseEars, w, cx);
                cx.stop_propagation();
            }
        })
        .child(div().h(px(6.)).bg(rgb(vm.color)))
        .child(
            div()
                .p_2()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .size(px(28.))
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
                .child(pressed(
                    lamp("ears-profile", "Profile", format!("{}'s profile", vm.name), false),
                    move |w, cx| profile(CallAction::OpenProfile(id.clone()), w, cx),
                )),
        );
    let mut rows = div().px_2().pb_2().flex().flex_col().gap_2();
    for f in &vm.faders {
        rows = rows.child(fader_row(
            "ears",
            f,
            &vm.name,
            ears,
            levels[f.track as usize],
            on,
            window,
            cx,
        ));
    }
    if let Some(g) = &vm.graph {
        rows = rows.child(graph("ears", g, 224.0, 40.0, window, cx));
    }
    body = body.child(rows);
    deferred(anchored().position(at).snap_to_window_with_margin(px(8.)).child(body)).with_priority(1)
}

/// The quick popover as its own view, so its faders get the window; the shell sets its fields each frame.
#[derive(Default)]
pub struct EarsPop {
    pub vm: Option<EarsVm>,
    pub ears: Ears,
    /// The live level of their voice and instrument, in dB.
    pub levels: [Option<f32>; 2],
    /// Where it was opened: beside the click.
    pub at: Point<Pixels>,
    pub on: Option<OnAction>,
}

impl Render for EarsPop {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match (&self.vm, &self.on) {
            (Some(vm), Some(on)) => {
                ears_popover(vm, self.ears, self.levels, self.at, on, window, cx).into_any_element()
            }
            _ => div().into_any_element(),
        }
    }
}

/// The voice part of a friend's person card: delay, its 2-minute graph and the jam tip, Volume and Mute for me.
pub fn card_voice(
    vm: &CardVoiceVm,
    name: &str,
    ears: Ears,
    on: &OnAction,
    window: &mut Window,
    cx: &mut App,
) -> gpui::Div {
    let mut out = div().flex().flex_col().gap_2();
    if let Some(d) = &vm.delay {
        out = out.child(div().text_color(rgb(MUTED)).child(d.clone()));
    }
    if let Some(g) = &vm.graph {
        out = out.child(graph("card", g, 280.0, 56.0, window, cx));
    }
    if vm.jam_tip {
        out = out.child(div().text_xs().text_color(rgb(MUTED)).child(JAM_TIP));
    }
    let mut row = div().flex().flex_col().gap_2();
    if let Some(f) = &vm.volume {
        row = row.child(fader_row("card", f, name, ears, None, on, window, cx));
    }
    let (n, a) = (name.to_string(), on.clone());
    row = row.child(pressed(
        lamp(
            "card-mute-for-me",
            "Mute for me",
            format!("Mute {name} for me"),
            vm.muted_for_me,
        ),
        move |w, cx| {
            a(
                CallAction::SetEars {
                    name: n.clone(),
                    ears: with_mute_toggled(ears, Track::Voice),
                },
                w,
                cx,
            );
        },
    ));
    out.child(row)
}
