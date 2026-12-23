//! Notes and markers on the timeline: flags, bands, pins and a pin's popover.
use super::super::members::u_px;
use super::super::model::{Row, Song};
use super::super::side::Side;
use super::super::{JamView, MARK_H, RATE, RULER_H, focus_ring, u};
use super::bar_of;
use crate::palette::pal;
use crate::widgets::MenuItem;
use crate::widgets::popover::popover;
use gpui::{
    ClickEvent, Context, InteractiveElement, IntoElement, MouseButton, ParentElement, Role, SharedString,
    StatefulInteractiveElement, Styled, Window, anchored, deferred, div, prelude::*, rgb,
};
use pf_core::people::color_of;
use serde_json::Value;

/// A pin's face, in design pixels.
pub(super) const PIN: f32 = 16.;

/// Lane pins as drawn: each group's row, x, and which of `s.notes` it holds. Pins that would overlap are one.
pub(super) fn pin_groups(mut pins: Vec<(usize, f64, usize)>) -> Vec<(usize, f64, Vec<usize>)> {
    pins.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
    let mut out: Vec<(usize, f64, Vec<usize>)> = Vec::new();
    for (t, x, i) in pins {
        match out.last_mut() {
            Some(g) if g.0 == t && x - g.1 < f64::from(PIN) => g.2.push(i),
            _ => out.push((t, x, vec![i])),
        }
    }
    out
}

impl JamView {
    /// Flags for the notes (in the ruler) and the markers (just under it), over the tracks' canvas.
    pub(in crate::views::jam) fn render_flags(&self, s: &Song, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let g = self.geo;
        let mut out = Vec::new();
        for (i, m) in s.marks.iter().enumerate() {
            // a marker being dragged follows the pointer, a beat at a time
            let shown = self.mark_drag.as_ref().filter(|d| d.0 == m.id).map_or(m.at, |d| d.1);
            let x = g.x(f64::from(shown) * s.beat()) as f32;
            if x < -80.0 || f64::from(x) > g.width {
                continue;
            }
            let at = f64::from(m.at) * s.beat();
            let (mid, beat) = (m.id.clone(), m.at);
            out.push(
                div()
                    .id(format!("jam-flag-m{i}"))
                    .debug_selector(move || format!("jam-flag-m{i}"))
                    .role(Role::Button)
                    .focusable()
                    .tab_stop(true)
                    // Enter and Space (the mouse's press is below)
                    .on_click(cx.listener(move |s, e: &gpui::ClickEvent, _, cx| {
                        if e.is_keyboard() {
                            s.seek(at);
                            cx.notify();
                        }
                    }))
                    .focus_visible(|d| d.shadow(vec![crate::mixer::look::ring()]))
                    .aria_label(SharedString::from(format!("Marker {}, bar {}", m.name, bar_of(s, at))))
                    .absolute()
                    .left(u(x))
                    .top(u(RULER_H - MARK_H + 5.)) // its row's middle, clear of the time above
                    .h(u(14.))
                    .px_1()
                    .text_size(u(10.))
                    .line_height(u(14.))
                    .whitespace_nowrap() // cut at the edge, not stacked letter by letter
                    .rounded_r_sm()
                    .bg(rgb(pal().accent))
                    .text_color(rgb(pal().on_accent))
                    .child(m.name.clone())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |s, _, _, cx| {
                            s.seek(at);
                            s.mark_drag = (!s.read_only()).then(|| (mid.clone(), beat));
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    )
                    .into_any_element(),
            );
        }
        // a note with a lane is a pin there, not a flag
        for (i, n) in (s.notes.iter().enumerate()).filter(|(_, n)| s.pin_of(n).is_none() && self.note_drawn(s, n)) {
            let shown = self.note_drag.as_ref().filter(|d| d.0 == n.id).map_or(n.at, |d| d.1);
            let x = g.x(shown) as f32;
            if x < -10.0 || f64::from(x) > g.width {
                continue;
            }
            let (nid, n_at, n_mine) = (n.id.clone(), n.at, n.mine);
            out.push(
                div()
                    .id(format!("jam-flag-n{i}"))
                    .debug_selector(move || format!("jam-flag-n{i}"))
                    .role(Role::Button)
                    .focusable()
                    .tab_stop(true)
                    // Enter and Space (the mouse's press is below)
                    .on_click(cx.listener(|s, e: &gpui::ClickEvent, _, cx| {
                        if e.is_keyboard() {
                            s.side = Side::Notes;
                            cx.notify();
                        }
                    }))
                    .focus_visible(|d| d.shadow(vec![crate::mixer::look::ring()]))
                    .aria_label(SharedString::from(format!(
                        "Note by {} at bar {}",
                        n.by,
                        bar_of(s, n.at)
                    )))
                    .absolute()
                    .left(u(x))
                    .top(u(RULER_H - 8.))
                    .w(u(7.))
                    .h(u(8.))
                    .rounded_t_sm()
                    .bg(rgb(if n.done.is_some() { pal().muted } else { pal().link }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |s, _, _, cx| {
                            // the writer's own flag drags (the room refuses anyone else's); a plain press opens the panel
                            if n_mine && !s.read_only() {
                                s.note_drag = Some((nid.clone(), n_at, false));
                            } else {
                                s.side = Side::Notes;
                            }
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    )
                    .into_any_element(),
            );
        }
        out
    }

    /// The shaded ranges of the drawn notes with a length, for the canvas: samples `(from, to)` and the row of the
    /// note's lane (none: every track).
    pub(in crate::views::jam) fn note_bands(&self, s: &Song) -> Vec<(f64, f64, Option<usize>)> {
        s.notes
            .iter()
            .filter(|n| n.len > 0.0 && n.done.is_none() && self.note_drawn(s, n))
            .map(|n| {
                let (row, at) = s.pin_of(n).map_or((None, n.at), |(t, at)| (Some(t), at));
                (at, at + n.len, row)
            })
            .filter(|(a, b, _)| b > a && b - a <= RATE * 3600.0)
            .collect()
    }

    /// The pins in the tracks' lanes: the writer's face at the note's time, at the foot of the track's own row (under
    /// its take folder's name, above its lanes). `tops`: each row's place now (a lifted track takes its pins along).
    pub(in crate::views::jam) fn render_pins(
        &self,
        s: &Song,
        rows: &[Row],
        tops: &[f32],
        cx: &mut Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        let g = self.geo;
        let pins = s
            .notes
            .iter()
            .enumerate()
            .filter(|(_, n)| self.note_drawn(s, n))
            .filter_map(|(i, n)| {
                let (t, at) = s.pin_of(n)?;
                let at = self.note_drag.as_ref().filter(|d| d.0 == n.id).map_or(at, |d| d.1);
                let x = g.x(at);
                (-f64::from(PIN)..=g.width).contains(&x).then_some((t, x, i))
            })
            .collect();
        pin_groups(pins)
            .into_iter()
            .filter_map(|(t, x, of)| {
                let (row, top) = (rows.get(t).filter(|r| r.h > 0.0)?, *tops.get(t)?);
                let y = RULER_H + top - self.y0 + row.base - PIN - 6.;
                // scrolled under the ruler: gone, like the lane
                (y >= RULER_H - 2.).then(|| Self::pin(s, t, x as f32, y, &of, cx))
            })
            .collect()
    }

    /// One pin, or a stack of them (`of`: indices into the song's notes).
    fn pin(s: &Song, t: usize, x: f32, y: f32, of: &[usize], cx: &mut Context<Self>) -> gpui::AnyElement {
        let n = &s.notes[of[0]];
        let track = &s.tracks[t].name;
        let color = n.color.map_or_else(
            || color_of(&n.by),
            |c| super::super::COLORS[c % super::super::COLORS.len()],
        );
        let color = if of.iter().all(|i| s.notes[*i].done.is_some()) {
            pal().muted
        } else {
            color
        };
        let bar = bar_of(s, n.at);
        let label = if of.len() > 1 {
            format!("{} notes on {track} at bar {bar}", of.len())
        } else {
            let replies = match n.replies.len() {
                0 => String::new(),
                1 => ", 1 reply".to_owned(),
                k => format!(", {k} replies"),
            };
            let done = if n.done.is_some() { ", resolved" } else { "" };
            format!("Note by {} on {track} at bar {bar}: {}{replies}{done}", n.by, n.text)
        };
        let (id, at, mine) = (n.id.clone(), n.at, n.mine);
        let one = of.len() == 1;
        let ids: Vec<(Value, String)> = of
            .iter()
            .map(|i| {
                let n = &s.notes[*i];
                (
                    n.id.clone(),
                    format!("{}: {}", n.by, n.text.chars().take(40).collect::<String>()),
                )
            })
            .collect();
        let first = of[0];
        focus_ring(div().id(format!("jam-pin-n{first}")).rounded_full())
            .debug_selector(move || format!("jam-pin-n{first}"))
            .role(Role::Button)
            .aria_label(SharedString::from(label))
            .focusable()
            .tab_stop(true)
            .absolute()
            .left(u(x - PIN / 2. - 2.))
            .top(u(y))
            .flex()
            .items_center()
            .rounded_full()
            .border_2()
            .border_color(rgb(color))
            .bg(rgb(pal().panel))
            .cursor_pointer()
            .child(crate::views::people::avatar(&n.by, None, None, u_px(PIN)))
            .when(!one, |d| {
                d.child(div().px(u(3.)).text_size(u(10.)).child(of.len().to_string()))
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |s, _, _, cx| {
                    // the writer's own single pin drags in time, like their flag
                    if one && mine && !s.read_only() {
                        s.note_drag = Some((id.clone(), at, false));
                    }
                    cx.stop_propagation();
                }),
            )
            .on_click(cx.listener(move |s, e: &ClickEvent, w, cx| {
                // a drag that moved is sent by the mouse-up after this
                if s.note_drag.as_ref().is_some_and(|d| d.2) {
                    return;
                }
                s.note_drag = None;
                s.pin_pressed(&ids, e.position(), w, cx);
            }))
            .into_any_element()
    }

    /// A pin was chosen: its popover, or for a stack the list to choose from.
    fn pin_pressed(
        &mut self,
        ids: &[(Value, String)],
        at: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let [(id, _)] = ids {
            return self.open_pin(id.clone(), at, window, cx);
        }
        let me = cx.weak_entity();
        let items = (ids.iter().cloned())
            .map(|(id, text)| {
                let me = me.clone();
                MenuItem::new(text, move |w, cx| {
                    me.update(cx, |s, cx| s.open_pin(id.clone(), at, w, cx)).ok();
                })
            })
            .collect();
        self.open_menu("Notes here", at, items, window, cx);
    }

    fn open_pin(&mut self, id: Value, at: gpui::Point<gpui::Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        self.nt.song.clone_from(&self.song_id); // Reply and Edit are about this song's note
        self.nt.left.clear();
        self.nt.open = Some((id, at));
        self.nt.focus.1 = window.focused(cx);
        window.focus(&self.nt.focus.0, cx);
        cx.notify();
    }

    /// Closes a pin's popover, giving the keyboard back. Whether one was open.
    pub(in crate::views::jam) fn close_pin(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let was = self.nt.open.take();
        let open = was.is_some();
        if let Some(was) = was {
            self.nt.left.dismiss(was, cx);
            let back = self.nt.focus.1.take().unwrap_or_else(|| self.focus.clone());
            window.focus(&back, cx);
        }
        open
    }

    pub(in crate::views::jam) fn render_pin_popover(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let ((id, at), closing) = match &self.nt.open {
            Some(o) => (o, false),
            None => (self.nt.left.get(cx)?.0, true),
        };
        let s = self.song.clone()?;
        let (i, n) = s.notes.iter().enumerate().find(|(_, n)| n.id == *id)?;
        let me = cx.weak_entity();
        let panel = popover("jam-pin-popover", format!("Note by {}", n.by), closing, move |w, cx| {
            me.update(cx, |s, cx| {
                s.close_pin(w, cx);
                cx.notify();
            })
            .ok();
        })
        .debug_selector(|| "jam-pin-popover".into())
        .track_focus(&self.nt.focus.0)
        // the room's own keys stay out (they bind with `!Menu`): Enter and Space press the focused button
        .key_context("Menu")
        .w(u(300.))
        .p_1()
        .border_1()
        .border_color(rgb(pal().row))
        .child(Self::note_row("jam-pin", n, i, &s, cx));
        Some(deferred(anchored().position(*at).snap_to_window().child(panel)).with_priority(1))
    }
}
