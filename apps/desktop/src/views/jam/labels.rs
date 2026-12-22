//! What is written over the timeline: the ruler's and the regions' words and the lanes' controls.
use super::dragging::ghost_row;
use super::heads::slots;
use super::keys::{BackBar, FwdBar};
use super::model::{CYCLE_H, LANE_H, NAME_H, PUNCH_H, RATE, RULER_H, Row, Song, dellane_op, lane_mine, ticks};
use super::status::pct;
use super::{Ask, INK, JamView, model, u, un};
use crate::palette::pal;
use crate::widgets::a11y::focus_ring;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    ClickEvent, Context, CursorStyle, InteractiveElement, IntoElement, MouseButton, ParentElement, Role, SharedString,
    StatefulInteractiveElement, Styled, div, rgb,
};
use std::collections::BTreeSet;
use std::fmt::Write as _;

/// How long the tick on a region saved for everyone stays.
pub(super) const SAVED_FOR: std::time::Duration = std::time::Duration::from_millis(1500);

/// What still shows of the span `(x0, x1)` under the spans drawn over it, left to right.
pub(super) fn uncovered((x0, x1): (f64, f64), over: impl Iterator<Item = (f64, f64)>) -> Vec<(f64, f64)> {
    let mut out = vec![(x0, x1)];
    for (a, b) in over {
        out = (out.into_iter())
            .flat_map(|(x, y)| [(x, y.min(a)), (x.max(b), y)])
            .filter(|p| p.1 > p.0)
            .collect();
    }
    out
}

/// The pass of `c` holding `take`: loop passes share a file, so its place in the file tells them apart.
pub(super) fn lane_of(c: &model::Clip, take: &model::Lane) -> Option<usize> {
    (c.lanes.iter())
        .position(|l| l.blob == take.blob && (l.at - take.at).abs() < 0.5 && (l.start - take.start).abs() < 0.5)
}

impl JamView {
    #[allow(clippy::too_many_lines)] // the ruler, the regions' names, the lanes' labels and the transfers'
    /// Text over the canvas: bar numbers, region and lane names, tags. Each region is an accessible item.
    pub(super) fn render_labels(&self, s: &Song, rows: &[Row], cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let g = self.geo;
        let mut out: Vec<gpui::AnyElement> = ticks(s, &g)
            .into_iter()
            .filter_map(|(p, label, _)| {
                // the bar number, and under it the time there (Logic's secondary ruler)
                let secs = (p / RATE).round() as u64;
                Some(
                    div()
                        .absolute()
                        .left(u(g.x(p) as f32 + 3.))
                        .top(u(CYCLE_H + PUNCH_H))
                        .flex()
                        .flex_col()
                        .text_size(u(11.))
                        .line_height(u(11.))
                        .text_color(rgb(pal().text))
                        .whitespace_nowrap() // the last one is cut at the edge, not stacked digit by digit
                        .child(label?.to_string())
                        .child(
                            div()
                                .text_size(u(9.))
                                .line_height(u(10.))
                                .text_color(rgb(pal().muted))
                                .child(format!("{}:{:02}", secs / 60, secs % 60)),
                        )
                        .into_any_element(),
                )
            })
            .collect();
        out.extend(self.render_flags(s, cx));
        let news = self.vm.open.as_ref().map_or(&[][..], |o| o.news.as_slice());
        let view_h = un(self.bounds.get().size.height);
        for gh in &self.xfer.ghosts {
            let (ti, s0) = (gh.ti, gh.start);
            let top = RULER_H + ghost_row(rows, ti).0 - self.y0;
            // the ghost's own box, as painted
            let (x0, x1) = (g.x(s0), g.x(s0 + gh.len).max(g.x(s0) + 24.));
            if top > view_h || top < RULER_H - 3. || x1 < 0.0 || x0 > g.width {
                continue;
            }
            let w = (x1.min(g.width) - x0.max(0.0) - 8.).max(0.0) as f32;
            // a short take's box has room for the word that matters
            let narrow = w < 140.;
            out.push(
                div()
                    .absolute()
                    .left(u(x0.max(0.0) as f32 + 6.))
                    .w(u(w))
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .text_ellipsis()
                    .top(u(top + 2.))
                    .text_size(u(11.))
                    .text_color(rgb(pal().text))
                    .child(if gh.held && narrow {
                        "Only you".to_owned()
                    } else if gh.held {
                        "Not uploaded · only you".to_owned()
                    } else if gh.wait && narrow {
                        "Waiting".to_owned()
                    } else if gh.wait {
                        "Your take · Waiting".to_owned()
                    } else {
                        format!("Your take{}", pct(gh.p).replace(' ', " · "))
                    })
                    .into_any_element(),
            );
        }
        let slots = slots(rows, self.lifted());
        for (ti, ((t, r), y)) in s.tracks.iter().zip(rows).zip(slots).enumerate() {
            let top = RULER_H + y - self.y0;
            if r.h <= 0. || top + r.h < RULER_H || top > view_h {
                continue;
            }
            for (ci, c) in t.clips.iter().enumerate() {
                let (x0, x1) = (g.x(c.start), g.x(c.end()));
                if x1 < 0.0 || x0 > g.width {
                    continue;
                }
                let sel = self.sel.contains(&c.key);
                let (bar, beat, _) = s.bar_beat(c.start);
                let open = self.folders.contains(&c.key);
                // later regions are drawn over this one: its title and buttons keep to what still shows
                let above = t.clips[ci + 1..].iter().map(|c| (g.x(c.start), g.x(c.end())));
                let seen = uncovered((x0.max(0.0), x1.min(g.width)), above);
                let (from, to) = (seen.iter().copied())
                    .find(|p| p.1 - p.0 >= 24.0)
                    .unwrap_or((x0.max(0.0), x0.max(0.0)));
                let end_shows = seen.last().is_some_and(|p| p.1 >= x1.min(g.width) && p.1 - p.0 >= 60.0);
                let mut name = if c.lanes.len() > 1 && to - from >= 90.0 {
                    format!("{} {} takes · {}", if open { "▾" } else { "▸" }, c.lanes.len(), c.by)
                } else {
                    format!("{} · {}", t.name, c.by)
                };
                if c.gain != 1.0 {
                    let _ = write!(name, "  {:+.1} dB", c.db());
                }
                if let Some(n) = news.iter().find(|n| n.clip == c.id) {
                    let _ = match (&n.by, n.new) {
                        (Some(by), true) => write!(name, "  new · {by}"),
                        (None, true) => write!(name, "  new"),
                        _ => write!(name, "  ●"),
                    };
                }
                let left = x0.max(0.0) as f32;
                // scrolled under the ruler: the title and its buttons go, like a note's pin
                let head = top >= RULER_H - 3.;
                let wide = head && end_shows && !self.read_only();
                if wide {
                    let key = c.key.clone();
                    out.push(
                        focus_ring(div().id(SharedString::from(format!("jam-take-menu-{}", c.key))))
                            .role(Role::Button)
                            .aria_label(SharedString::from(format!("Menu of the take by {}", c.by)))
                            .focusable()
                            .tab_stop(true)
                            .absolute()
                            .left(u(x1.min(g.width) as f32 - 18.))
                            .top(u(top + 1.))
                            .w(u(16.))
                            .h(u(NAME_H - 2.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_sm()
                            .cursor(CursorStyle::PointingHand)
                            .text_color(rgb(INK))
                            .on_mouse_down(MouseButton::Left, cx.listener(|_, _, _, cx| cx.stop_propagation()))
                            .on_click(cx.listener(move |s, e: &ClickEvent, w, cx| {
                                if !s.sel.contains(&key) {
                                    s.sel = BTreeSet::from([key.clone()]);
                                    s.link_sel();
                                }
                                let items = s.take_items(None, cx);
                                s.open_menu("Take", e.position(), items, w, cx);
                            }))
                            .child("⋯")
                            .into_any_element(),
                    );
                }
                if head && end_shows && self.saved.iter().any(|(key, _)| *key == c.key) {
                    out.push(
                        div()
                            .absolute()
                            .left(u((x1.min(g.width) as f32 - if wide { 34. } else { 18. }).max(left)))
                            .top(u(top + 1.))
                            .text_size(u(11.))
                            .text_color(rgb(INK))
                            .id(SharedString::from(format!("jam-saved-{}", c.key)))
                            .role(Role::Status)
                            .aria_label("Your take is saved for everyone")
                            .child("✓")
                            .into_any_element(),
                    );
                }
                out.push(
                    div()
                        .absolute()
                        .left(u(from as f32 + 3.))
                        .top(u(top + 1.))
                        // short of the ⋯ at the end
                        .w(u(((to - from) as f32 - if wide { 22. } else { 6. }).max(0.)))
                        .h(u(NAME_H - 2.))
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_ellipsis()
                        .text_size(u(11.))
                        .text_color(rgb(INK))
                        .when(!head, gpui::Styled::invisible)
                        .id(SharedString::from(format!("jam-take-{}", c.key)))
                        .role(Role::ListItem)
                        .aria_label(SharedString::from(format!(
                            "Take by {} at bar {bar} beat {beat}{}",
                            c.by,
                            if sel { ", selected" } else { "" }
                        )))
                        .aria_selected(sel)
                        .child(name)
                        .into_any_element(),
                );
                if open && c.lanes.len() > 1 {
                    for (row, k) in (0..c.lanes.len()).rev().enumerate() {
                        // the lane's header: a Tab stop, so Enter, Space and Shift + ← → work without the mouse
                        let at = (ti, ci, k);
                        let under = top + r.base + (row as f32) * LANE_H < RULER_H - 3.;
                        out.push(
                            focus_ring(div().id(SharedString::from(format!("jam-lane-head-{}-{k}", c.key))))
                                .role(Role::Button)
                                .aria_label(SharedString::from(format!("Play Take {}", k + 1)))
                                .focusable()
                                .tab_stop(true)
                                .absolute()
                                .left(u(left + 3.))
                                .top(u(top + r.base + row as f32 * LANE_H + 1.))
                                .text_size(u(11.))
                                .when(under, gpui::Styled::invisible)
                                // Enter and Space (a mouse swipes the lane itself)
                                .on_click(cx.listener(move |s, e: &ClickEvent, _, cx| {
                                    if e.is_keyboard() {
                                        s.lane_enter(at, cx);
                                    }
                                }))
                                .on_action(cx.listener(move |s, _: &BackBar, _, cx| {
                                    s.lane = Some(at);
                                    cx.propagate();
                                }))
                                .on_action(cx.listener(move |s, _: &FwdBar, _, cx| {
                                    s.lane = Some(at);
                                    cx.propagate();
                                }))
                                .child(c.lane_label(k))
                                .into_any_element(),
                        );
                        if !self.read_only() && self.src.as_ref().is_some_and(|src| lane_mine(src, c, k, self.vm.admin))
                        {
                            let (op, ly) = (dellane_op(t, c, k), top + r.base + row as f32 * LANE_H);
                            let take = c.lanes[k].clone();
                            out.push(
                                div()
                                    .id(SharedString::from(format!("jam-lane-del-{}-{k}", c.key)))
                                    .role(Role::Button)
                                    .aria_label(SharedString::from(format!("Delete Take {} for everyone", k + 1)))
                                    .absolute()
                                    .left(u((x1.min(g.width) as f32 - 20.).max(left)))
                                    .top(u(ly + 1.))
                                    .size(u(16.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded_sm()
                                    .cursor(CursorStyle::PointingHand)
                                    .text_color(rgb(pal().muted))
                                    .when(under, gpui::Styled::invisible)
                                    .hover(|d| d.text_color(rgb(pal().error)))
                                    .on_mouse_down(MouseButton::Left, cx.listener(|_, _, _, cx| cx.stop_propagation()))
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        s.ask(Ask::Lane(s.asked(op.clone()), take.clone()), cx);
                                    }))
                                    .child("×")
                                    .into_any_element(),
                            );
                        }
                    }
                }
            }
        }
        out
    }
}
