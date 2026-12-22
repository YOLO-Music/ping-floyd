//! The mouse in the piano roll. A drag shows as it goes and is sent once, when it ends.

use std::collections::{BTreeMap, BTreeSet};

use gpui::{Context, MouseButton, MouseDownEvent, MouseMoveEvent, ScrollEvent, Window, px};
use pf_core::jam::pass::tick_samples;
use pf_core::jam::roll::{self, Change, Id, Note};

use super::geo::{Geo, Hit, KEYS_W, Part, ROW};
use super::{HEIGHT, Region};
use crate::views::jam::{JamView, un};

/// A press that moves less than this is a click.
const STIR: f32 = 3.;

pub(in crate::views::jam) enum Drag {
    /// The selection by `anchor` (the note pressed): moved, or an edge of it pulled.
    Notes {
        part: Part,
        anchor: Note,
        press: (f32, f32),
        dt: i64,
        dk: i32,
    },
    /// A rectangle over empty space; a press that never moves draws a note instead.
    Marquee {
        from: (i64, u8, f32, f32),
        to: (i64, f32),
        keep: BTreeSet<Id>,
        moved: bool,
    },
    /// Stalks passed, with their new velocities.
    Velocity { set: BTreeMap<Id, u8>, x: f32 },
    /// The panel's top edge: where the pointer was, and the height then.
    Size { y: f32, h: f32 },
}

impl Drag {
    /// What a drag of notes does to the selection.
    pub(super) fn change(&self) -> Option<Change> {
        match *self {
            Self::Notes { part, dt, dk, .. } if (dt, dk) != (0, 0) => Some(match part {
                Part::Body => Change::Move { dt, dk },
                Part::Start => Change::Start(dt),
                Part::End => Change::End(dt),
            }),
            _ => None,
        }
    }
}

#[allow(clippy::cast_possible_truncation)] // ticks and px
impl JamView {
    /// The view's geometry, in the canvas' design px.
    pub(super) fn roll_geo(&self) -> Option<Geo> {
        let o = self.roll.open.as_ref()?;
        let b = self.roll.bounds.get();
        Some(Geo {
            w: un(b.size.width),
            h: un(b.size.height),
            x0: o.x0,
            ppt: o.ppt,
            y0: o.y0,
            vel: self.roll.velocity,
        })
    }

    fn roll_local(&self, p: gpui::Point<gpui::Pixels>) -> (f32, f32) {
        let b = self.roll.bounds.get();
        (un(p.x - b.origin.x), un(p.y - b.origin.y))
    }

    /// The notes as they show: with the drag under way applied.
    pub(super) fn roll_preview(&self, r: &Region) -> (Vec<Note>, BTreeSet<Id>) {
        let Some(o) = &self.roll.open else {
            return (r.visible(), BTreeSet::new());
        };
        let (notes, sel) = match &o.drag {
            Some(d @ Drag::Notes { .. }) => match d.change() {
                Some(c) => {
                    let e = roll::apply(&r.notes, &o.sel, r.length, c);
                    (e.notes, e.sel)
                }
                None => (r.notes.clone(), o.sel.clone()),
            },
            Some(Drag::Velocity { set, .. }) => (roll::velocities(&r.notes, set), o.sel.clone()),
            _ => (r.notes.clone(), o.sel.clone()),
        };
        (notes.into_iter().filter(|n| n.at >= 0).collect(), sel)
    }

    pub(super) fn roll_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.roll.focus, cx);
        cx.stop_propagation();
        let (Some(r), Some(g)) = (self.roll_region(), self.roll_geo()) else {
            return;
        };
        let (x, y) = self.roll_local(e.position);
        let add = e.modifiers.shift || e.modifiers.secondary(cx);
        let locked = self.roll_locked(&r.track).is_some();
        let notes = r.visible();
        self.status = None;
        let drag = match g.hit(&notes, x, y) {
            Hit::Key(k) => {
                self.audition(k, 100, cx);
                None
            }
            Hit::Ruler(t) => {
                self.seek((r.start + tick_samples(r.bpm, t as f64)).max(0.0));
                None
            }
            Hit::Note(id, part) => {
                let Some(o) = &mut self.roll.open else { return };
                if add {
                    if !o.sel.remove(&id) {
                        o.sel.insert(id);
                    }
                    None
                } else {
                    if !o.sel.contains(&id) {
                        o.sel = BTreeSet::from([id]);
                    }
                    (notes.iter().find(|n| n.id() == id).filter(|_| !locked)).map(|&anchor| Drag::Notes {
                        part,
                        anchor,
                        press: (x, y),
                        dt: 0,
                        dk: 0,
                    })
                }
            }
            Hit::Empty { at, key } => {
                let Some(o) = &mut self.roll.open else { return };
                let keep = if add { o.sel.clone() } else { BTreeSet::new() };
                o.sel.clone_from(&keep);
                Some(Drag::Marquee {
                    from: (at, key, x, y),
                    to: (at, y),
                    keep,
                    moved: false,
                })
            }
            Hit::Velocity(..) if locked => None,
            Hit::Velocity(..) => Some(Drag::Velocity {
                set: BTreeMap::new(),
                x,
            }),
        };
        let stalks = matches!(drag, Some(Drag::Velocity { .. }));
        if let Some(o) = &mut self.roll.open {
            o.drag = drag;
        }
        if stalks {
            self.roll_drag(x, y, false);
        }
        cx.notify();
    }

    /// The top edge pressed: the panel is resized.
    pub(super) fn roll_size_down(&mut self, e: &MouseDownEvent, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let h = self.roll.height;
        if let Some(o) = &mut self.roll.open {
            o.drag = Some(Drag::Size { y: un(e.position.y), h });
            cx.notify();
        }
    }

    fn roll_drag(&mut self, x: f32, y: f32, free: bool) {
        let (Some(r), Some(g)) = (self.roll_region(), self.roll_geo()) else {
            return;
        };
        let grid = self.grid(&r);
        let free = free || !self.roll.snap;
        let step = self.roll.grid;
        let Some(o) = &mut self.roll.open else { return };
        match &mut o.drag {
            Some(Drag::Notes {
                part,
                anchor,
                press,
                dt,
                dk,
            }) => {
                if (x - press.0).abs() < STIR && (y - press.1).abs() < STIR && (*dt, *dk) == (0, 0) {
                    return;
                }
                let raw = ((f64::from(x - press.0)) / g.ppt).round() as i64;
                let snap = |t: i64| if free { t } else { grid.near(t) };
                *dt = match part {
                    // sideways only once the pointer has gone that way: a move up or down keeps its place
                    _ if (x - press.0).abs() < STIR => 0,
                    Part::Body | Part::Start => snap(anchor.at + raw) - anchor.at,
                    Part::End => snap(anchor.end() + raw).max(anchor.at + step.min(anchor.len)) - anchor.end(),
                };
                *dk = if *part == Part::Body {
                    i32::from(g.key(y)) - i32::from(g.key(press.1))
                } else {
                    0
                };
            }
            Some(Drag::Marquee { from, to, keep, moved }) => {
                *moved |= (x - from.2).abs() >= STIR || (y - from.3).abs() >= STIR;
                *to = (g.tick(x.max(KEYS_W)), y);
                if *moved {
                    let mut sel = keep.clone();
                    sel.extend(g.inside(&r.visible(), (from.0, from.3), *to));
                    o.sel = sel;
                }
            }
            Some(Drag::Velocity { set, x: last }) => {
                let (a, b) = (last.min(x) - 6., last.max(x) + 6.);
                let under: Vec<Note> = (r.visible().into_iter())
                    .filter(|n| (a..=b).contains(&g.x(n.at)))
                    .collect();
                // a chord's stalks share a place: the selected ones among them, if any are
                let picked = under.iter().any(|n| o.sel.contains(&n.id()));
                let v = g.velocity(y);
                for n in under.iter().filter(|n| !picked || o.sel.contains(&n.id())) {
                    set.insert(n.id(), v);
                }
                *last = x;
            }
            Some(Drag::Size { .. }) | None => {}
        }
    }

    /// The pointer moved while the roll holds a drag (also outside the panel): true when it was ours.
    pub(in crate::views::jam) fn roll_move(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) -> bool {
        let Some(d) = self.roll.open.as_ref().and_then(|o| o.drag.as_ref()) else {
            return false;
        };
        // let go where no mouse-up reaches us
        if e.pressed_button != Some(MouseButton::Left) {
            self.roll_up(cx);
            return true;
        }
        if let Drag::Size { y, h } = *d {
            self.roll.height = (h + y - un(e.position.y)).clamp(HEIGHT.0, HEIGHT.1);
        } else {
            let (x, y) = self.roll_local(e.position);
            self.roll_drag(x, y, e.modifiers.alt);
        }
        cx.notify();
        true
    }

    pub(in crate::views::jam) fn roll_up(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(d) = self.roll.open.as_mut().and_then(|o| o.drag.take()) else {
            return false;
        };
        cx.notify();
        let Some(r) = self.roll_region() else { return true };
        match d {
            Drag::Notes { .. } => {
                if let Some(c) = d.change() {
                    self.roll_change(c, false, cx);
                }
            }
            Drag::Marquee { from, moved: false, .. } => {
                let at = self.grid(&r).floor(from.0);
                let at = if self.roll.snap { at } else { from.0 };
                self.roll_draw(&r, at, from.1, cx);
            }
            Drag::Velocity { set, .. } => {
                let notes = roll::velocities(&r.notes, &set);
                self.roll_put(&r, &notes, r.length, cx);
            }
            Drag::Marquee { .. } | Drag::Size { .. } => {}
        }
        true
    }

    /// Scrolls by `dx`, `dy` design px.
    pub(super) fn roll_scroll(&mut self, dx: f32, dy: f32, cx: &mut Context<Self>) {
        let (Some(r), Some(g)) = (self.roll_region(), self.roll_geo()) else {
            return;
        };
        let room = (r.length as f64 - f64::from(g.w - KEYS_W) / g.ppt * 0.75).max(0.0);
        if let Some(o) = &mut self.roll.open {
            o.x0 = (o.x0 + f64::from(dx) / o.ppt).clamp(0.0, room);
            o.y0 = g.clamp_y(o.y0 + dy);
            cx.notify();
        }
    }

    /// Zooms time by `k`, keeping the tick at canvas `x` where it is.
    pub(super) fn roll_zoom(&mut self, k: f64, x: Option<f32>, cx: &mut Context<Self>) {
        let Some(g) = self.roll_geo() else { return };
        let x = x.unwrap_or(g.w / 2.).max(KEYS_W);
        let at = g.x0 + f64::from(x - KEYS_W) / g.ppt;
        if let Some(o) = &mut self.roll.open {
            o.ppt = (o.ppt * k).clamp(0.01, 2.0);
            o.x0 = (at - f64::from(x - KEYS_W) / o.ppt).max(0.0);
            cx.notify();
        }
    }

    pub(super) fn roll_wheel(&mut self, e: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let d = e.delta.pixel_delta(px(20.));
        let (dx, dy) = (f32::from(d.x), f32::from(d.y));
        if e.modifiers.secondary(cx) || e.modifiers.control {
            let (x, _) = self.roll_local(e.position);
            self.roll_zoom((f64::from(dy) * 0.004).exp(), Some(x), cx);
        } else if e.modifiers.shift && dx == 0.0 {
            self.roll_scroll(-dy, 0., cx);
        } else {
            self.roll_scroll(-dx, -dy, cx);
        }
    }

    /// Scrolls note `n` into view.
    pub(super) fn roll_show(&mut self, n: Note) {
        let Some(g) = self.roll_geo() else { return };
        let Some(o) = &mut self.roll.open else { return };
        let (x, y) = (g.x(n.at), g.y(n.key));
        if x < KEYS_W || x > g.w - 20. {
            o.x0 = (n.at as f64 - f64::from(g.w - KEYS_W) / g.ppt / 3.).max(0.0);
        }
        let top = super::geo::RULER_H;
        if y < top || y + ROW > top + g.grid_h() {
            o.y0 = g.clamp_y(f32::from(127 - n.key) * ROW - g.grid_h() / 2.);
        }
    }

    /// Fits the region's width and brings its notes into view, once the canvas has a size.
    pub(super) fn roll_fit(&mut self) {
        let (Some(r), Some(mut g)) = (self.roll_region(), self.roll_geo()) else {
            return;
        };
        let Some(o) = &mut self.roll.open else { return };
        if !o.fit || g.w <= KEYS_W {
            return;
        }
        o.fit = false;
        o.x0 = 0.;
        o.ppt = (f64::from(g.w - KEYS_W - 8.) / r.length.max(1) as f64).clamp(0.05, 0.5);
        let notes = r.visible();
        let low = notes.iter().map(|n| n.key).min().unwrap_or(60);
        let high = notes.iter().map(|n| n.key).max().unwrap_or(72);
        // centred; too wide a span shows from its top, where the tune usually is
        let spare = (g.grid_h() - f32::from(high - low + 1) * ROW).max(2. * ROW);
        g.y0 = f32::from(127 - high) * ROW - spare / 2.;
        o.y0 = g.clamp_y(g.y0);
    }
}
