//! The mouse on the timeline: what a press takes hold of, moving it, letting go.
use super::dragging::drop_index;
use super::groups::linked;
use super::model::{CycleMode, Drag, Hit, Part, RULER_H, cycle_after, hit, lane_op, marquee, rows};
use super::{JamView, model, side, un};
use gpui::{App, Context, CursorStyle, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Window};
use pf_core::jam::edit::Edge;
use pf_core::jam::state::JamCmd;
use serde_json::json;
use std::collections::BTreeSet;

/// Snap is off for this pointer: ⌘ or Ctrl, or Shift, held (Alt is a copy).
pub(super) fn free_of(m: gpui::Modifiers, cx: &App) -> bool {
    m.secondary(cx) || m.control || m.shift
}

impl JamView {
    /// The pointer from the lanes' top-left (the ruler's top).
    pub(super) fn local(&self, p: gpui::Point<Pixels>) -> (f64, f32) {
        let b = self.bounds.get();
        (f64::from(un(p.x - b.origin.x)), un(p.y - b.origin.y))
    }

    #[allow(clippy::too_many_lines)] // one match over what was pressed
    pub(super) fn mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let Some(s) = self.song.clone() else { return };
        let (x, y) = self.local(e.position);
        let rows = rows(&s, self.size(), self.own_heights(), &self.folders);
        let add = e.modifiers.shift || e.modifiers.secondary(cx);
        self.free = free_of(e.modifiers, cx);
        self.moved = false;
        self.status = None;
        if y >= RULER_H {
            let at = y - RULER_H + self.y0;
            let i = rows.iter().position(|r| (r.y..r.y + r.h).contains(&at));
            if let Some(t) = i.and_then(|i| s.tracks.get(i)) {
                self.track = Some(t.id.to_string());
            }
        }
        let ro = self.read_only();
        let brace = |punch: bool, was: Option<(f64, f64)>, at: f64| {
            let near = |p: f64| (self.geo.x(p) - x).abs() < 6.0;
            let mode = match was {
                Some((a, _)) if near(a) => CycleMode::Start,
                Some((_, b)) if near(b) => CycleMode::End,
                Some((a, b)) if (a..b).contains(&at) => CycleMode::Move,
                _ => CycleMode::Draw,
            };
            Some(Drag::Cycle {
                punch,
                mode,
                from: at,
                was,
                now: at,
            })
        };
        self.drag = match hit(&s, &self.geo, &rows, &self.folders, x, y, self.y0) {
            Hit::Cycle(at) => brace(false, self.cycle, at),
            Hit::Punch(at) if self.rec.punch && !ro => brace(true, self.rec.range, at),
            Hit::Ruler(at) | Hit::Punch(at) => {
                self.seek(at.max(0.0));
                Some(Drag::Scrub)
            }
            Hit::Region { t, c, part } => {
                let clip = &s.tracks[t].clips[c];
                let key = clip.key.clone();
                if add && self.sel.contains(&key) {
                    for k in linked(&s, &BTreeSet::from([key.clone()])) {
                        self.sel.remove(&k);
                    }
                } else {
                    if add {
                        self.sel.insert(key.clone());
                    } else if !self.sel.contains(&key) {
                        self.sel = BTreeSet::from([key.clone()]);
                    }
                    self.link_sel();
                }
                if self
                    .vm
                    .open
                    .as_ref()
                    .is_some_and(|o| o.news.iter().any(|n| n.clip == clip.id))
                {
                    self.send(JamCmd::Seen { clip: clip.id.clone() });
                }
                match part {
                    Part::Fold => {
                        if !self.folders.remove(&key) {
                            self.folders.insert(key);
                        }
                        None
                    }
                    // a double click opens a MIDI region's notes
                    Part::Body if clip.midi && e.click_count == 2 && !add => {
                        self.open_roll(key, window, cx);
                        window.prevent_default(); // else the press focuses the room again
                        None
                    }
                    _ if ro || add => None,
                    Part::Body => {
                        let picks = s
                            .clips()
                            .filter(|(_, _, c)| self.sel.contains(&c.key))
                            .map(|(t, c, cl)| (t, c, cl.start))
                            .collect::<Vec<_>>();
                        let grab = picks.iter().position(|p| (p.0, p.1) == (t, c)).unwrap_or(0);
                        Some(Drag::Move {
                            picks,
                            from: self.geo.at(x),
                            by: 0.0,
                            t0: t,
                            dt: 0,
                            grab,
                            copy: e.modifiers.alt,
                        })
                    }
                    Part::TrimStart | Part::TrimEnd => Some(Drag::Trim {
                        t,
                        c,
                        edge: if part == Part::TrimStart {
                            Edge::Start
                        } else {
                            Edge::End
                        },
                        to: self.geo.at(x),
                    }),
                    Part::FadeIn | Part::FadeOut => Some(Drag::Fade {
                        t,
                        c,
                        out: part == Part::FadeOut,
                        to: self.geo.at(x),
                    }),
                }
            }
            Hit::Lane { t, c, k, head } => {
                self.lane = Some((t, c, k));
                self.mark = None;
                if ro {
                    None
                } else if head {
                    self.ops(lane_op(&s, t, c, k).into_iter().collect());
                    None
                } else {
                    let at = self.geo.at(x);
                    Some(Drag::Swipe {
                        t,
                        c,
                        k,
                        x0: at,
                        x1: at,
                    })
                }
            }
            // a double click on an instrument track's empty lane: a region to draw notes in
            Hit::Empty { t } if s.tracks[t].instrument && e.click_count == 2 && !add => {
                self.new_region(&s.tracks[t].id, self.geo.at(x), window, cx);
                None
            }
            Hit::Empty { .. } | Hit::Below => {
                // an empty lane: a click clears the selection and seeks there (today's); a drag draws a marquee
                if !add {
                    self.sel.clear();
                }
                self.lane = None;
                let (at, top) = (self.geo.at(x), y - RULER_H + self.y0);
                Some(Drag::Marquee {
                    x0: at,
                    y0: top,
                    x1: at,
                    y1: top,
                })
            }
        };
        self.drag_tick = self.drag.is_some().then(|| Self::every_frame(Self::drag_scroll, cx));
        cx.notify();
    }

    #[allow(clippy::too_many_lines)] // one branch per thing being dragged
    pub(super) fn mouse_move(&mut self, e: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.lcd_move(e, cx) || self.roll_move(e, cx) {
            return;
        }
        // the button went up where no mouse-up reaches us (over the title bar): the header or the edge is let go
        if e.pressed_button != Some(MouseButton::Left)
            && (self.size_drag.is_some() || self.reorder.is_some() || self.group_lift.is_some())
        {
            let up = MouseUpEvent {
                button: MouseButton::Left,
                position: e.position,
                modifiers: e.modifiers,
                click_count: 1,
            };
            self.mouse_up(&up, window, cx);
            return;
        }
        if let Some((key, y, h0)) = self.size_drag.clone() {
            let h = model::clamp_h(h0 as f32 + self.local(e.position).1 - y);
            self.live.insert(key, h);
            cx.notify();
            return;
        }
        if self.mark_drag.is_some() {
            let (x, beat) = (self.local(e.position).0, self.song.as_ref().map(|s| s.beat()));
            let at = self.geo.at(x);
            if let (Some((_, b)), Some(beat)) = (&mut self.mark_drag, beat) {
                *b = (at / beat).round().max(0.0) as u32;
            }
            cx.notify();
            return;
        }
        if self.note_drag.is_some() {
            let x = self.local(e.position).0;
            let at = self
                .song
                .as_ref()
                .map(|s| model::snap(s, self.geo.at(x).max(0.0), !self.snap));
            if let (Some(d), Some(at)) = (&mut self.note_drag, at) {
                *d = (d.0.clone(), at, true);
            }
            cx.notify();
            return;
        }
        if self.group_lift.is_some() {
            let y = self.local(e.position).1 - RULER_H + self.y0;
            if let Some(l) = &mut self.group_lift {
                l.moved = l.moved || (y - l.y).abs() > 4.0;
                l.y = y;
            }
            cx.notify();
            return;
        }
        if let Some((f, _, g)) = self.lifted() {
            let y = self.local(e.position).1 - RULER_H + self.y0;
            // a press that barely stirs is a click (the menu), not a drag
            self.moved = self.moved
                || self.song.as_ref().is_some_and(|s| {
                    let rows = rows(s, self.size(), self.own_heights(), &self.folders);
                    rows.get(f).is_some_and(|r| (y - r.y - g).abs() > 4.0)
                });
            if let Some(r) = &mut self.reorder {
                r.1 = y;
            }
            cx.notify();
            return;
        }
        let Some(s) = self.song.clone() else { return };
        let (x, y) = self.local(e.position);
        // a region's drag changes the picture only when it lands somewhere else: with Snap, a beat at a time
        let before = (self.drag_mark(&s), self.drag_ops_now(&s), self.geo.x0, self.y0);
        if self.drag.is_none() {
            // the pointer's shape says what a press would do there
            let rows = rows(&s, self.size(), self.own_heights(), &self.folders);
            let style = match hit(&s, &self.geo, &rows, &self.folders, x, y, self.y0) {
                _ if x < 0.0 || y < 0.0 || x > self.geo.width => CursorStyle::Arrow,
                Hit::Region {
                    part: Part::TrimStart | Part::TrimEnd,
                    ..
                } => CursorStyle::ResizeLeftRight,
                Hit::Region {
                    part: Part::FadeIn | Part::FadeOut,
                    ..
                } => CursorStyle::Crosshair,
                Hit::Lane { head: false, .. } => CursorStyle::IBeam,
                Hit::Region { .. } | Hit::Lane { .. } => CursorStyle::PointingHand,
                _ => CursorStyle::Arrow,
            };
            if style != self.hover {
                self.hover = style;
                cx.notify();
            }
            return;
        }
        if e.pressed_button != Some(MouseButton::Left) {
            return;
        }
        self.moved = true;
        self.free = free_of(e.modifiers, cx);
        self.drag_at = (x, y, e.modifiers.alt);
        self.drag_to(&s, x, y, e.modifiers.alt);
        self.edge_step(&s, x, y);
        if before.0.is_none() || before != (self.drag_mark(&s), self.drag_ops_now(&s), self.geo.x0, self.y0) {
            cx.notify();
        }
    }

    pub(super) fn mouse_up(&mut self, e: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.lcd_up(window, cx) || self.roll_up(cx) {
            return;
        }
        if let Some((id, beat)) = self.mark_drag.take() {
            let moved = self
                .song
                .as_ref()
                .and_then(|s| s.marks.iter().find(|m| m.id == id))
                .is_some_and(|m| m.at != beat);
            if moved {
                self.send(JamCmd::Op(json!({ "do": "marker", "marker": id, "at": beat })));
            }
            cx.notify();
            return;
        }
        if let Some((id, at, moved)) = self.note_drag.take() {
            let was = self
                .song
                .as_ref()
                .and_then(|s| s.notes.iter().find(|n| n.id == id))
                .map(|n| n.at);
            if !moved {
                self.side = side::Side::Notes;
            } else if was.is_some_and(|w| (w - at).abs() >= 1.0) {
                self.send(JamCmd::Op(json!({ "do": "comment", "comment": id, "at": at as u32 })));
            }
            cx.notify();
            return;
        }
        if let Some((key, ..)) = self.size_drag.take() {
            let h = self.live.get(&key).copied();
            self.set_track_h(&key, h);
            cx.notify();
            return;
        }
        if self.group_lift.is_some() {
            return self.let_go_group(cx);
        }
        if self.reorder.is_some() {
            let lifted = self.lifted();
            self.reorder = None;
            self.reorder_tick = None;
            let Some((f, py, g)) = lifted else {
                return cx.notify(); // deleted under the pointer
            };
            if !self.moved {
                self.track_menu(f, e.position, window, cx);
            } else if let Some(s) = self.song.clone() {
                let rows = rows(&s, self.size(), self.own_heights(), &self.folders);
                let to = drop_index(&rows, f, py);
                if let Some(t) = s.tracks.get(f).filter(|_| !cx.reduce_motion()) {
                    self.landing = Some((t.id.to_string(), py - g, cx.background_executor().now()));
                }
                self.drop_track(&rows, f, to, py);
            }
            cx.notify();
            return;
        }
        let Some(d) = self.drag.take() else { return };
        match d {
            Drag::Cycle {
                punch,
                mode,
                from,
                was,
                now,
            } => {
                if !self.moved && mode != CycleMode::Draw {
                    // a click on a brace toggles it (Cycle, or Punch)
                    if punch {
                        self.rec.punch = !self.rec.punch;
                    } else {
                        self.cycle_on = !self.cycle_on;
                    }
                } else if let Some(s) = self.song.clone().filter(|_| self.moved) {
                    if punch {
                        self.rec.range = Some(self.punch_after(&s, mode, from, was, now));
                    } else {
                        self.cycle = Some(cycle_after(&s, mode, from, was, now));
                        self.cycle_on = true;
                    }
                }
            }
            Drag::Marquee { x0, y0, x1, y1 } => {
                if self.moved {
                    let s = self.song.clone();
                    if let Some(s) = s {
                        let rows = rows(&s, self.size(), self.own_heights(), &self.folders);
                        self.sel.extend(marquee(&s, &rows, (x0, x1), (y0, y1)));
                        self.link_sel();
                    }
                } else {
                    self.seek(x0.max(0.0));
                }
            }
            d if self.moved => self.finish(&d),
            _ => {}
        }
        cx.notify();
    }

    pub(super) fn finish(&mut self, d: &Drag) {
        let Some(s) = self.song.clone() else { return };
        match self.drag_ops(&s, d) {
            Ok(ops) => self.ops(ops),
            Err(e) => self.status = Some(e),
        }
    }
}
