//! The piano roll's panel: its top edge, the toolbar, the canvas with its labels, and the keys that act on notes.

use gpui::{
    Context, CursorStyle, InteractiveElement as _, MouseButton, ParentElement as _, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, canvas, div, prelude::*, rgb,
};
use pf_core::jam::roll::{Change, PPQ};

use super::geo::{Geo, KEYS_W, ROW, RULER_H, VEL_H, name};
use super::{GRIDS, HEIGHT, Region, STRENGTHS, paint};
use crate::palette::pal;
use crate::views::jam::keys::{
    Back, BackBar, Copy, Delete, DrawNote, Duplicate, Fit, Fwd, FwdBar, GainDown, GainUp, Join, NextNote, NoteDown,
    NoteUp, OctaveDown, OctaveUp, Paste, PrevNote, Quantize, SelectAll, Split, ZoomIn, ZoomOut,
};
use crate::views::jam::{JamView, btn, u, un};
use crate::widgets::a11y::focus_ring;
use crate::widgets::button::{pick, small};

/// One of a toolbar row's choices.
fn choice(id: (&'static str, usize), text: &'static str, tip: String, on: bool) -> gpui::Stateful<gpui::Div> {
    small(pick(id, text, on))
        .aria_label(SharedString::from(tip))
        .aria_selected(on)
}

fn words(text: impl Into<SharedString>) -> gpui::Div {
    div().text_color(rgb(pal().muted)).child(text.into())
}

#[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)] // px and ticks
impl JamView {
    pub(in crate::views::jam) fn render_roll(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<gpui::Div>> {
        if self.mix.on {
            if self.roll.open.is_some() {
                self.close_roll(window, cx);
            }
            return None;
        }
        self.roll_fit();
        let r = self.roll_region()?;
        if self.roll.open.as_ref()?.fit {
            window.request_animation_frame(); // the canvas has no size yet
        }
        // never so tall that the tracks are gone
        let most = (un(window.viewport_size().height) * 0.6).max(HEIGHT.0);
        let height = self.roll.height.min(most);
        let edge = focus_ring(div().id("jam-roll-size"))
            .role(Role::Slider)
            .aria_label("Piano roll height (↑ and ↓)")
            .aria_numeric_value(f64::from(height))
            .focusable()
            .tab_stop(true)
            .h(u(5.))
            .flex_none()
            .w_full()
            .cursor(CursorStyle::ResizeUpDown)
            .bg(rgb(pal().row))
            .on_mouse_down(MouseButton::Left, cx.listener(|s, e, _, cx| s.roll_size_down(e, cx)))
            .on_action(cx.listener(|s, _: &NoteUp, _, cx| {
                s.roll.height = (s.roll.height + 20.).min(HEIGHT.1);
                cx.notify();
            }))
            .on_action(cx.listener(|s, _: &NoteDown, _, cx| {
                s.roll.height = (s.roll.height - 20.).max(HEIGHT.0);
                cx.notify();
            }));
        let panel = div()
            .id("jam-roll")
            .key_context("Jam Roll")
            .track_focus(&self.roll.focus)
            .role(Role::Group)
            .aria_label(SharedString::from(format!("Piano roll: {}", r.name)))
            .h(u(height))
            .flex_none()
            .flex()
            .flex_col()
            .bg(rgb(pal().panel))
            .text_size(u(11.))
            .child(edge)
            .child(self.roll_bar(&r, cx))
            .child(self.roll_canvas(&r, cx));
        Some(Self::roll_keyed(panel, cx))
    }

    /// The keys that act on notes: the room's own (Delete, arrows, select all…) and the roll's. Nothing here reaches
    /// the regions behind.
    fn roll_keyed(panel: gpui::Stateful<gpui::Div>, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        // ← → move the selected notes a grid step, ⇧ pulls their ends; with none selected they move the playhead
        fn sideways(s: &mut JamView, c: fn(i64) -> Change, by: i64, cx: &mut Context<JamView>) {
            if s.roll.open.as_ref().is_some_and(|o| !o.sel.is_empty()) {
                s.roll_change(c(by * s.roll.grid), false, cx);
            } else {
                cx.propagate();
            }
        }
        let later = |dt| Change::Move { dt, dk: 0 };
        panel
            .on_action(cx.listener(|s, _: &Delete, _, cx| s.roll_change(Change::Delete, false, cx)))
            .on_action(cx.listener(|s, _: &SelectAll, _, cx| s.roll_select_all(cx)))
            .on_action(cx.listener(move |s, _: &Back, _, cx| sideways(s, later, -1, cx)))
            .on_action(cx.listener(move |s, _: &Fwd, _, cx| sideways(s, later, 1, cx)))
            .on_action(cx.listener(|s, _: &BackBar, _, cx| sideways(s, Change::End, -1, cx)))
            .on_action(cx.listener(|s, _: &FwdBar, _, cx| sideways(s, Change::End, 1, cx)))
            .on_action(cx.listener(|s, _: &NoteUp, _, cx| s.roll_transpose(1, cx)))
            .on_action(cx.listener(|s, _: &NoteDown, _, cx| s.roll_transpose(-1, cx)))
            .on_action(cx.listener(|s, _: &OctaveUp, _, cx| s.roll_transpose(12, cx)))
            .on_action(cx.listener(|s, _: &OctaveDown, _, cx| s.roll_transpose(-12, cx)))
            .on_action(cx.listener(|s, _: &Duplicate, _, cx| {
                let step = s.roll.grid;
                s.roll_change(Change::Duplicate { step }, false, cx);
            }))
            .on_action(cx.listener(|s, _: &Quantize, _, cx| s.roll_quantize(cx)))
            .on_action(cx.listener(|s, _: &GainUp, _, cx| s.roll_change(Change::Louder(8), false, cx)))
            .on_action(cx.listener(|s, _: &GainDown, _, cx| s.roll_change(Change::Louder(-8), false, cx)))
            .on_action(cx.listener(|s, _: &PrevNote, _, cx| s.roll_pick(false, cx)))
            .on_action(cx.listener(|s, _: &NextNote, _, cx| s.roll_pick(true, cx)))
            .on_action(cx.listener(|s, _: &DrawNote, _, cx| s.roll_draw_here(cx)))
            .on_action(cx.listener(|s, _: &ZoomIn, _, cx| s.roll_zoom(1.5, None, cx)))
            .on_action(cx.listener(|s, _: &ZoomOut, _, cx| s.roll_zoom(1.0 / 1.5, None, cx)))
            .on_action(cx.listener(|s, _: &Fit, _, cx| {
                if let Some(o) = &mut s.roll.open {
                    o.fit = true;
                    cx.notify();
                }
            }))
            // the region's own: not from in here
            .on_action(cx.listener(|_, _: &Copy, _, _| {}))
            .on_action(cx.listener(|_, _: &Paste, _, _| {}))
            .on_action(cx.listener(|_, _: &Split, _, _| {}))
            .on_action(cx.listener(|_, _: &Join, _, _| {}))
    }

    fn roll_quantize(&mut self, cx: &mut Context<Self>) {
        let Some(r) = self.roll_region() else { return };
        let grid = (self.roll.grid, r.origin);
        let strength = self.roll.strength;
        self.roll_change(Change::Quantize { grid, strength }, true, cx);
    }

    #[allow(clippy::too_many_lines)] // one row of controls
    fn roll_bar(&self, r: &Region, cx: &mut Context<Self>) -> gpui::Div {
        let locked = self.roll_locked(&r.track);
        let sel = self.roll.open.as_ref().map(|o| &o.sel);
        let picked = match sel.map(|s| (s.len(), s.iter().next())) {
            Some((1, Some(&(_, key)))) => {
                let vel = r.notes.iter().find(|n| sel.is_some_and(|s| s.contains(&n.id())));
                format!("{} · velocity {}", name(key), vel.map_or(0, |n| n.vel))
            }
            Some((n, _)) if n > 1 => format!("{n} notes selected"),
            _ => format!("{} notes", r.visible().len()),
        };
        let toggle = |id: &'static str, text: &'static str, tip: &'static str, on: bool| {
            small(pick(id, text, on)).aria_label(tip).aria_selected(on)
        };
        let group = || div().flex().items_center().gap(u(2.));
        let edit = |b: gpui::Stateful<gpui::Div>| b.when(locked.is_some(), |d| d.opacity(0.4));
        let mut bar = div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap_x(u(12.))
            .gap_y(u(3.))
            .px_2()
            .py(u(3.))
            .child(
                group()
                    .child(
                        toggle(
                            "jam-roll-snap",
                            "Snap",
                            "Snap to the grid (Alt overrides)",
                            self.roll.snap,
                        )
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.roll.snap = !s.roll.snap;
                            cx.notify();
                        })),
                    )
                    .children(GRIDS.iter().enumerate().map(|(i, &(step, text))| {
                        let tip = format!("Grid {text}");
                        choice(("jam-roll-grid", i), text, tip, self.roll.grid == step).on_click(cx.listener(
                            move |s, _, _, cx| {
                                s.roll.grid = step;
                                cx.notify();
                            },
                        ))
                    })),
            )
            .child(
                group()
                    .child(
                        edit(btn(
                            "jam-roll-quantize",
                            "Quantize",
                            "Quantize (the selection, or every note)",
                        ))
                        .on_click(cx.listener(|s, _, _, cx| s.roll_quantize(cx))),
                    )
                    .children(STRENGTHS.iter().enumerate().map(|(i, &pc)| {
                        let text = ["50%", "75%", "100%"][i];
                        let tip = format!("Quantize strength {text}");
                        choice(("jam-roll-strength", i), text, tip, self.roll.strength == pc).on_click(cx.listener(
                            move |s, _, _, cx| {
                                s.roll.strength = pc;
                                cx.notify();
                            },
                        ))
                    })),
            )
            .child(
                group().child(words("Transpose").mr(u(2.))).children(
                    [
                        ("jam-roll-oct-down", "−12", "Transpose down an octave", -12),
                        ("jam-roll-down", "−1", "Transpose down a semitone", -1),
                        ("jam-roll-up", "+1", "Transpose up a semitone", 1),
                        ("jam-roll-oct-up", "+12", "Transpose up an octave", 12),
                    ]
                    .map(|(id, text, tip, dk)| {
                        edit(btn(id, text, tip)).on_click(cx.listener(move |s, _, _, cx| {
                            s.roll_change(Change::Move { dt: 0, dk }, true, cx);
                        }))
                    }),
                ),
            )
            .child(
                toggle("jam-roll-velocity", "Velocity", "Velocity lane", self.roll.velocity).on_click(cx.listener(
                    |s, _, _, cx| {
                        s.roll.velocity = !s.roll.velocity;
                        cx.notify();
                    },
                )),
            )
            .child(words(picked));
        if let Some(why) = locked {
            bar = bar.child(
                div()
                    .id("jam-roll-locked")
                    .role(Role::Status)
                    .aria_label(SharedString::from(why.clone()))
                    .text_color(rgb(pal().error))
                    .child(why),
            );
        }
        bar.child(div().flex_1()).child(
            btn("jam-roll-close", "×", "Close the piano roll (Esc)")
                .on_click(cx.listener(|s, _, window, cx| s.close_roll(window, cx))),
        )
    }

    fn roll_canvas(&self, r: &Region, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let (notes, sel) = self.roll_preview(r);
        let n = notes.len();
        let picked = sel.len();
        let area = div()
            .id("jam-roll-notes")
            .role(Role::Group)
            .aria_label(SharedString::from(format!(
                "Notes: {n}, {picked} selected. [ and ] pick one, arrows move it, P draws at the playhead"
            )))
            .relative()
            .flex_1()
            .min_h(u(0.))
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, cx.listener(Self::roll_down))
            .on_scroll(cx.listener(Self::roll_wheel));
        let Some(g) = self.roll_geo() else { return area };
        let Some(o) = &self.roll.open else { return area };
        let marquee = match &o.drag {
            Some(super::pointer::Drag::Marquee {
                from, to, moved: true, ..
            }) => Some(((from.0, from.3), *to)),
            _ => None,
        };
        let bar = PPQ * r.beats;
        let p = paint::Paint {
            geo: g,
            notes,
            sel,
            length: r.length,
            origin: r.origin,
            bar,
            step: self.roll.grid,
            color: r.color,
            head: ((self.now() - r.start) * r.bpm / 6000.0).round() as i64,
            marquee,
            bounds: self.roll.bounds.clone(),
        };
        area.child(
            canvas(|_, _, _| (), move |b, (), window, _| paint::paint(b, &p, window))
                .absolute()
                .size_full(),
        )
        .children(labels(g, r.origin, bar))
    }
}

/// Bar numbers in the ruler, C's on the keys, and the velocity lane's name.
#[allow(clippy::cast_precision_loss)]
fn labels(g: Geo, origin: i64, bar: i64) -> Vec<gpui::Div> {
    let text = |x: f32, y: f32, t: String| div().absolute().left(u(x)).top(u(y)).text_size(u(10.)).child(t);
    let mut out = Vec::new();
    let mut t = (g.tick(KEYS_W) + origin).div_euclid(bar) * bar - origin;
    // every bar, or fewer where they are close
    let every = ((28. / (bar as f64 * g.ppt)).ceil() as i64).max(1);
    while g.x(t) < g.w {
        let number = (t + origin) / bar;
        if g.x(t) >= KEYS_W && number % every == 0 {
            out.push(text(g.x(t) + 3., 2., (number + 1).to_string()).text_color(rgb(pal().muted)));
        }
        t += bar;
    }
    for key in (0..128).step_by(12) {
        let y = g.y(key);
        if y >= RULER_H - 2. && y + ROW <= RULER_H + g.grid_h() {
            out.push(text(KEYS_W - 20., y, name(key)).text_color(rgb(0x001e_1f22)));
        }
    }
    if g.vel {
        out.push(text(6., g.h - VEL_H + 3., "Vel".into()).text_color(rgb(pal().muted)));
    }
    out
}
