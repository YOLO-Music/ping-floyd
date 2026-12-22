//! A drag under way: a region or a track header lifted, what it would do, scrolling at an edge.
use super::groups::peer_drags;
use super::model::{Drag, RULER_H, Row, Song, ops_of, row_at, rows};
use super::{JamView, MONO, model, u, un};
use crate::palette::pal;
use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, Role, SharedString, StatefulInteractiveElement, Styled,
    div, rgb,
};
use serde_json::Value;
use std::fmt::Write as _;

/// A ghost's row: its track's top and height, or a new row under the last.
pub(super) fn ghost_row(rows: &[Row], ti: Option<usize>) -> (f32, f32) {
    match ti.and_then(|i| rows.get(i)) {
        Some(r) => (r.y, r.base),
        None => (
            rows.last().map_or(0., |r| r.y + r.h),
            rows.first().map_or(56., |r| r.base),
        ),
    }
}

/// Where the lifted track `r` is in `song` now; none once it's gone.
pub(super) fn lifted_at(song: &Song, r: Option<&(String, f32, f32)>) -> Option<(usize, f32, f32)> {
    let (id, y, g) = r?;
    let i = song.tracks.iter().position(|t| &t.id.to_string() == id)?;
    Some((i, *y, *g))
}

/// The scroll a frame later with a lifted header's pointer `py` down a `view`-high list of `total`: faster nearer the
/// edge, still in the middle (today's `edgeScroll`).
pub(super) fn edge_scroll(y0: f32, py: f32, view: f32, total: f32) -> f32 {
    let past = (py - 48.).min(0.) + (py - (view - 48.)).max(0.);
    (y0 + (past / 2.).clamp(-24., 24.)).clamp(0., (total - view + 40.).max(0.))
}

/// The scroll that shows a row at `top`, `h` high, moving no further than it has to.
pub(super) fn into_view(y0: f32, top: f32, h: f32, view: f32) -> f32 {
    if view <= 0. {
        return y0;
    }
    y0.max(top + h - view).min(top)
}

/// Where a lifted header lands: the number of other rows whose middle is above the pointer.
pub(super) fn drop_index(rows: &[Row], from: usize, y: f32) -> usize {
    rows.iter()
        .enumerate()
        .filter(|(k, r)| *k != from && r.y + r.h / 2. < y)
        .count()
        .min(rows.len().saturating_sub(1))
}

impl JamView {
    /// The drag under way, taken to the pointer at `(x, y)`.
    pub(super) fn drag_to(&mut self, s: &Song, x: f64, y: f32, alt: bool) {
        let at = self.geo.at(x);
        let size = self.size();
        let own = self.own_heights().clone();
        let y0 = self.y0;
        let Some(d) = &mut self.drag else { return };
        match d {
            Drag::Move {
                from, by, t0, dt, copy, ..
            } => {
                *copy = alt;
                *by = at - *from;
                let rows = rows(s, size, &own, &self.folders);
                *dt = row_at(&rows, y - RULER_H + y0).cast_signed() - (*t0).cast_signed();
            }
            Drag::Trim { to, .. } | Drag::Fade { to, .. } => *to = at,
            Drag::Swipe { x1, .. } => *x1 = at,
            Drag::Cycle { now, .. } => *now = at,
            Drag::Scrub => self.seek(at),
            Drag::Marquee { x1, y1, .. } => {
                *x1 = at;
                *y1 = y - RULER_H + y0;
            }
        }
    }

    /// One step of the scroll a drag held past an edge asks for; whether the view moved.
    pub(super) fn edge_step(&mut self, s: &Song, x: f64, y: f32) -> bool {
        let was = (self.geo.x0, self.y0);
        // a drag past the edge scrolls the view
        if x > self.geo.width - 8.0 {
            self.geo.scroll(12.0);
        } else if x < 8.0 && self.geo.x0 > 0.0 {
            self.geo.scroll(-12.0);
        }
        // on the way to another track: the top and bottom edges scroll too
        if matches!(&self.drag, Some(Drag::Move { dt, .. }) if *dt != 0) {
            let total = rows(s, self.size(), self.own_heights(), &self.folders)
                .last()
                .map_or(0.0, |r| r.y + r.h);
            let view = un(self.bounds.get().size.height) - RULER_H;
            self.y0 = edge_scroll(self.y0, y - RULER_H, view, total);
        }
        was != (self.geo.x0, self.y0)
    }

    /// One frame of a drag held still at an edge; false once it's let go.
    pub(super) fn drag_scroll(&mut self, cx: &mut Context<Self>) -> bool {
        self.share_drag(cx);
        let (true, Some(s)) = (self.drag.is_some(), self.song.clone()) else {
            return false;
        };
        let (x, y, alt) = self.drag_at;
        // a press that never moved is a click, even at an edge
        if self.moved && self.edge_step(&s, x, y) {
            self.drag_to(&s, x, y, alt);
            cx.notify();
        }
        true
    }

    /// What a drag would send now, or why not: the song's own refusals, and a track someone else records on.
    pub(super) fn drag_ops(&self, s: &Song, d: &Drag) -> Result<Vec<Value>, String> {
        let free = self.free || !self.snap;
        let mut ops = ops_of(s, d, free)?;
        for peer in peer_drags(s, d) {
            ops.extend(ops_of(s, &peer, free)?);
        }
        match self.held(s, &ops) {
            Some(why) => Err(why),
            None => Ok(ops),
        }
    }

    /// Why none of `ops` can go: one is on a track someone else is recording on.
    pub(super) fn held(&self, s: &Song, ops: &[Value]) -> Option<String> {
        let locks = self.vm.open.as_ref().map_or(&[][..], |o| o.locks.as_slice());
        ops.iter()
            .flat_map(|o| [o.get("track"), o.get("to")])
            .flatten()
            .find_map(|id| {
                let held = |t: &Vec<Value>| t.contains(id);
                let l = locks.iter().find(|l| !l.mine && l.tracks.as_ref().is_none_or(held))?;
                let name = s.tracks.iter().find(|t| t.id == *id).map_or("", |t| t.name.as_str());
                Some(format!("{} is recording on “{name}”: wait for the take.", l.name))
            })
    }

    pub(super) fn drag_ops_now(&self, s: &Song) -> Option<Result<Vec<Value>, String>> {
        self.drag.as_ref().map(|d| self.drag_ops(s, d))
    }

    /// The dragged region's tag (bar.beat and time, or why it can't go there), its track row, its sample, and whether
    /// the grid line there lights up.
    pub(super) fn drag_mark(&self, s: &Song) -> Option<(String, usize, f64, bool)> {
        let d = self.drag.as_ref().filter(|_| self.moved)?;
        let free = self.free || !self.snap;
        let (row, at) = model::drag_at(s, d, free)?;
        if let Err(e) = self.drag_ops(s, d) {
            return Some((e, row, at, false));
        }
        let (bar, beat, _) = s.bar_beat(at);
        let mut text = format!("{bar}.{beat} · {}", model::clock(at));
        if let Drag::Move { dt, copy, .. } = d {
            if let Some(t) = s.tracks.get(row).filter(|_| *dt != 0) {
                let _ = write!(text, " → {}", t.name);
            }
            if *copy {
                text.push_str(" · copy");
            }
        }
        Some((text, row, at, !free))
    }

    /// The tag over a dragged region and the grid line it snaps to. Both simply appear: nothing to reduce.
    pub(super) fn drag_overlay(&self, rows: &[Row]) -> Vec<gpui::AnyElement> {
        let Some((text, row, at, lit)) = self.song.as_deref().and_then(|s| self.drag_mark(s)) else {
            return Vec::new();
        };
        let x = self.geo.x(at);
        let top = RULER_H + rows.get(row).map_or(0.0, |r| r.y) - self.y0;
        // kept inside the lanes: about 6 px a letter
        let left = x.min(self.geo.width - 6.5 * text.chars().count() as f64).max(0.0);
        let line = (lit && (0.0..=self.geo.width).contains(&x)).then(|| {
            div()
                .debug_selector(|| "jam-snap-line".into())
                .absolute()
                .left(u(x as f32))
                .top(u(RULER_H))
                .bottom_0()
                .w(u(1.))
                .bg(rgb(pal().accent))
                .into_any_element()
        });
        let tag = div()
            .id("jam-drag-tag")
            .debug_selector(|| "jam-drag-tag".into())
            .role(Role::Label)
            .aria_label(SharedString::from(text.clone()))
            .absolute()
            .left(u(left as f32))
            .top(u((top - 15.).max(0.)))
            .px(u(5.))
            .rounded_sm()
            .border_1()
            .border_color(rgb(pal().accent))
            .bg(rgb(pal().deep))
            .font_family(MONO)
            .text_size(u(10.))
            .line_height(u(14.))
            .whitespace_nowrap()
            .child(text)
            .into_any_element();
        line.into_iter().chain([tag]).collect()
    }

    /// Lifts track `i` by its grip, `y` in the tracks and `grab` down its header.
    /// The lifted header's place now: a friend's edit may have moved it since it was picked up.
    pub(super) fn lifted(&self) -> Option<(usize, f32, f32)> {
        lifted_at(self.song.as_deref()?, self.reorder.as_ref())
    }

    pub(super) fn lift(&mut self, id: String, y: f32, grab: f32, cx: &mut Context<Self>) {
        self.reorder = Some((id, y, grab));
        self.moved = false;
        self.reorder_tick = Some(Self::every_frame(Self::reorder_scroll, cx));
        cx.notify();
    }

    /// Runs `step` every frame until it says stop (or the task is dropped).
    pub(super) fn every_frame(
        step: fn(&mut Self, &mut Context<Self>) -> bool,
        cx: &mut Context<Self>,
    ) -> gpui::Task<()> {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(16))
                    .await;
                if !this.update(cx, step).unwrap_or(false) {
                    break;
                }
            }
        })
    }

    /// One frame of a lifted header held near the top or bottom edge; false once it's let go.
    fn reorder_scroll(&mut self, cx: &mut Context<Self>) -> bool {
        let (Some((_, y, g)), Some(s)) = (self.lifted(), self.song.clone()) else {
            return false;
        };
        if self.moved {
            let total = rows(&s, self.size(), self.own_heights(), &self.folders)
                .last()
                .map_or(0.0, |r| r.y + r.h);
            let (py, view) = (y - self.y0, un(self.bounds.get().size.height) - RULER_H);
            let y0 = edge_scroll(self.y0, py, view, total);
            if (y0 - self.y0).abs() > f32::EPSILON {
                self.y0 = y0;
                if let Some(r) = &mut self.reorder {
                    *r = (std::mem::take(&mut r.0), py + y0, g);
                }
                cx.notify();
            }
        }
        true
    }
}
