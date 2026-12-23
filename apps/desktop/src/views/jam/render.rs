//! The room put together, and what its keys do.
use super::bar::tracks_label;
use super::keys::{
    AddMarker, AddNote, Back, BackBar, BackFine, BarBack, BarFwd, Copy, Delete, EditNotes, Enter, Escape, Fit,
    FitTracks, Fwd, FwdBar, FwdFine, GainDown, GainUp, GroupTracks, Join, NewRegion, NextChange, OpenKeys, Paste,
    PlayStop, Record, Redo, SelectAll, Shorter, Split, Taller, ToStart, ToggleClick, ToggleCycle, ToggleInspector,
    ToggleMix, Undo, ZoomIn, ZoomOut,
};
use super::model::{
    CYCLE_H, Drag, MARK_H, PUNCH_H, RATE, RULER_H, cycle_after, gain_ops, join_ops, preview, rows, split_ops,
};
use super::paint::{Paint, paint};
use super::pointer::free_of;
use super::status::phase;
use super::{HEAD_W, JamView, SCALE, inspector, notes, u, un};
use crate::mixer::look::tint;
use crate::palette::pal;
use crate::views::{FocusNext, FocusPrev};
use crate::widgets::a11y::focus_ring;
use crate::widgets::motion::{T_2, T_3};
use gpui::{
    Context, ExternalPaths, InteractiveElement, IntoElement, MouseButton, ParentElement, Render, Role, SharedString,
    StatefulInteractiveElement, Styled, Window, anchored, canvas, deferred, div, point, prelude::*, rgb,
};
use pf_core::jam::state::JamCmd;
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;

impl JamView {
    /// How far along each new region and waveform is (empty once they've settled, or with reduced motion).
    fn arriving(
        &mut self,
        song: &super::model::Song,
        peaks: &HashMap<String, std::sync::Arc<[i8]>>,
        cx: &Context<Self>,
    ) -> (HashMap<String, f32>, HashMap<String, f32>, HashMap<String, f32>) {
        if cx.reduce_motion() {
            return Default::default();
        }
        let id = self.song_id.clone().unwrap_or_default();
        let now = cx.background_executor().now();
        let drawn = song
            .clips()
            .filter(|(_, _, c)| c.segs.iter().any(|s| peaks.contains_key(&s.blob)));
        (
            self.arrivals
                .0
                .step(&id, song.clips().map(|(_, _, c)| c.key.as_str()), true, now, T_3),
            self.arrivals
                .1
                .step(&id, drawn.map(|(_, _, c)| c.key.as_str()), false, now, T_2),
            self.arrivals
                .2
                .step(&id, self.folders.iter().map(String::as_str), true, now, T_2),
        )
    }
}

impl Render for JamView {
    #[allow(clippy::too_many_lines)] // one element tree, built top to bottom
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // the cycle moves from many places (its brace, C, a drag): the engine hears each change once, from here
        SCALE.store(
            (f32::from(window.rem_size()) / 16.).to_bits(),
            std::sync::atomic::Ordering::Relaxed,
        );
        self.player.cycle(self.loop_span());
        self.sync_click();
        // the focus on a control that the last click didn't put there: Space and Enter press it, not play
        let tabbed = window
            .focused(cx)
            .is_some_and(|f| f != self.focus && Some(&f) != self.clicked.as_ref());
        let root = div()
            .id("jam")
            .key_context(if tabbed { "Jam Tabbed" } else { "Jam" })
            .capture_any_mouse_down(cx.listener(|_, _, window, cx| {
                // once the click has put the focus where it goes
                cx.defer_in(window, |s, window, cx| {
                    s.clicked = window.focused(cx);
                    cx.notify();
                });
            }))
            .capture_action(cx.listener(|s, _: &FocusNext, _, cx| {
                s.clicked = None;
                cx.notify();
            }))
            .capture_action(cx.listener(|s, _: &FocusPrev, _, cx| {
                s.clicked = None;
                cx.notify();
            }))
            // the focus has a node a screen reader can land on (#1154): the room, then its parts by their own roles
            .role(Role::Group)
            .aria_label("Jam room")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(pal().deep))
            .text_color(rgb(pal().text))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_modifiers_changed(cx.listener(|s, e: &gpui::ModifiersChangedEvent, _, cx| {
                if !matches!(s.drag, Some(Drag::Move { .. } | Drag::Trim { .. })) {
                    return;
                }
                s.free = free_of(e.modifiers, cx);
                if let Some(Drag::Move { copy, .. }) = &mut s.drag {
                    *copy = e.modifiers.alt;
                }
                cx.notify();
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::mouse_up));
        let root = Self::keyed(root, cx);

        let Some(song) = self.song.clone().filter(|_| self.vm.open.is_some()) else {
            if self.vm.open.is_some() {
                return root
                    .child(div().p_3().child("Opening the song…"))
                    .children(self.render_status());
            }
            let list = self.render_list(cx);
            let keys = self.render_keys(window, cx);
            return root.relative().child(list).children(keys);
        };

        // the lanes' width as last painted
        let w = f64::from(un(self.bounds.get().size.width));
        if w > 0.0 {
            self.geo.width = w;
        }
        self.engine_check();
        let pos = self.now();
        self.end_for_everyone();
        if self.transport.playing() {
            if self.follow && self.drag.is_none() {
                self.geo.follow(self.head_was, pos);
            }
            self.head_was = Some(pos);
            window.request_animation_frame();
        }
        let shown = match &self.drag {
            Some(d) => (self.drag_ops(&song, d).ok())
                .and_then(|_| preview(&song, d, self.free || !self.snap))
                .map_or_else(|| song.clone(), Rc::new),
            None => song,
        };
        let cycle = match &self.drag {
            Some(Drag::Cycle {
                punch: false,
                mode,
                from,
                was,
                now,
            }) if self.moved => Some(cycle_after(&shown, *mode, *from, *was, *now)),
            _ => self.cycle,
        };
        let punch = match &self.drag {
            Some(Drag::Cycle {
                punch: true,
                mode,
                from,
                was,
                now,
            }) if self.moved => Some(self.punch_after(&shown, *mode, *from, *was, *now)),
            _ => self.rec.range,
        }
        .filter(|_| self.rec.punch);
        let marquee = match &self.drag {
            Some(Drag::Marquee { x0, y0, x1, y1 }) if self.moved => Some((*x0, *x1, *y0, *y1)),
            _ => None,
        };
        let rows = rows(&shown, self.size(), self.own_heights(), &self.folders);
        // the peaks of every file a region in view plays
        let mut blobs = BTreeSet::new();
        for (_, _, c) in shown.clips() {
            if self.geo.x(c.end()) >= 0.0 && self.geo.x(c.start) <= self.geo.width {
                blobs.extend(c.segs.iter().map(|s| s.blob.clone()));
                blobs.extend(c.lanes.iter().map(|l| l.blob.clone()));
            }
        }
        let peaks = blobs
            .into_iter()
            .filter_map(|b| Some((b.clone(), self.peaks(&b)?)))
            .collect();
        self.xfer = self.transfers_now(&shown);
        // a held take's ghost stands still: nothing to animate
        let moving = self.xfer.ghosts.iter().any(|g| !g.held);
        if !self.xfer.loading.is_empty() || moving || !self.saved.is_empty() {
            window.request_animation_frame();
        }
        let swipe = match (&self.drag, self.mark) {
            (Some(Drag::Swipe { t, c, k, x0, x1 }), _) => Some((*t, *c, *k, *x0, *x1)),
            (_, Some(m)) => Some((m.t, m.c, m.k, m.from, m.to)),
            _ => None,
        };
        self.glide = (self.landing.as_ref())
            .and_then(|l| crate::mixer::born::still_to_go(l.2, cx))
            .unwrap_or(0.);
        if self.glide > 0. {
            window.request_animation_frame();
        } else {
            self.landing = None;
        }
        let p_tops = self.tops(&rows);
        let others = self.others(&shown);
        let other_names = self.other_names(&others, &p_tops, &rows.iter().map(|r| r.h).collect::<Vec<_>>());
        let (rise, drawn, opening) = self.arriving(&shown, &peaks, cx);
        if !rise.is_empty() || !drawn.is_empty() || !opening.is_empty() {
            window.request_animation_frame();
        }
        let p = Paint {
            rise,
            drawn,
            opening,
            others,
            bands: self.note_bands(&shown),
            song: shown.clone(),
            geo: self.geo,
            tops: p_tops.clone(),
            lifted: self.lifted().map(|l| l.0),
            rows: rows.clone(),
            y0: self.y0,
            sel: self.sel.clone(),
            folders: self.folders.clone(),
            cycle,
            cycle_on: self.cycle_on,
            punch,
            marquee,
            head: pos,
            swipe,
            peaks,
            bounds: self.bounds.clone(),
            loading: self.xfer.loading.clone(),
            ghosts: self.xfer.ghosts.clone(),
            phase: phase(),
        };
        let mut lanes = div()
            .id("jam-lanes")
            .role(Role::List)
            .aria_label("Tracks")
            .relative()
            .flex_1()
            .min_w(u(0.))
            .h_full()
            .overflow_hidden()
            .cursor(self.hover)
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::context_menu))
            .on_scroll(cx.listener(Self::wheel))
            .on_pinch(cx.listener(Self::pinch))
            .on_drop(cx.listener(|s, p: &ExternalPaths, w, cx| s.dropped(p, w, cx)))
            // files on their way in move the ghost
            .on_drag_move::<ExternalPaths>(cx.listener(|s, e: &gpui::DragMoveEvent<ExternalPaths>, _, cx| {
                s.pointer = Some((e.event.position.x, e.event.position.y));
                cx.notify();
            }))
            .child(
                canvas(
                    |_, _, _| (),
                    move |b, (), window, cx| {
                        // the bar is laid out by the width painted last: a new one needs one more frame
                        if p.bounds.get().size.width != b.size.width {
                            window.defer(cx, |w, _| w.refresh());
                        }
                        paint(b, &p, window);
                    },
                )
                .absolute()
                .size_full(),
            )
            .children(other_names)
            .children(self.render_labels(&shown, &rows, cx))
            .children(self.render_pins(&shown, &rows, &p_tops, cx))
            .children(self.drag_overlay(&rows))
            .child({
                let (bar, beat, _) = shown.bar_beat(pos);
                focus_ring(div().id("jam-ruler"))
                    .key_context("Slider")
                    .role(Role::Slider)
                    .aria_label(SharedString::from(format!(
                        "Playhead: bar {bar}, beat {beat}. Left and Right move a beat, with Shift a bar, Home the start"
                    )))
                    .focusable()
                    .tab_stop(true)
                    .absolute()
                    .left_0()
                    .top(u(CYCLE_H + PUNCH_H))
                    .w_full()
                    .h(u(RULER_H - CYCLE_H - PUNCH_H - MARK_H))
            })
            .children(self.file_ghost(&rows, cx));
        if shown.tracks.is_empty() {
            lanes = lanes.child(
                div()
                    .absolute()
                    .top(u(RULER_H + 16.))
                    .left(u(16.))
                    .text_color(rgb(pal().muted))
                    .child("An empty song. Drop audio or .mid files here, press Record, or use Import."),
            );
        }
        let heads = div()
            .w(u(HEAD_W))
            .h_full()
            .when(self.mix.on, |d| d.bg(tint(pal().accent, 0.06)))
            .flex()
            .flex_col()
            .border_r_1()
            .border_color(rgb(pal().row))
            .child(
                div()
                    .h(u(RULER_H))
                    .flex()
                    .items_center()
                    .flex_col()
                    .items_start()
                    .justify_center()
                    .gap(u(2.))
                    .px_2()
                    .text_size(u(11.))
                    .text_color(rgb(pal().muted))
                    .child(tracks_label(shown.tracks.len()))
                    .child(self.render_corner(cx)),
            )
            .child(self.render_heads(&shown, &rows, window, cx));
        let wide_window = f32::from(window.viewport_size().width) >= inspector::OPEN_FROM;
        self.inspector = self.vm.layout.inspector_open.unwrap_or(wide_window);
        self.lcd_follow_selection(window, cx);
        let (bar, strip) = self.render_bar(&shown, pos, cx);
        // a friend deleted the note whose popover was open
        let gone = |id: &Value| (self.song.as_deref()).is_none_or(|s| !s.notes.iter().any(|n| n.id == *id));
        if self.nt.open.as_ref().is_some_and(|(id, _)| gone(id)) {
            self.close_pin(window, cx);
        }
        let pin = self.render_pin_popover(cx);
        // Export's popover over the tracks' top-left, the open menu where it was opened
        let export = self.export.clone().map(|p| {
            deferred(
                anchored()
                    .position(self.bounds.get().origin + point(u(8.), u(RULER_H)))
                    .snap_to_window()
                    .child(p),
            )
            .with_priority(1)
        });
        let menu = self.menu.as_ref().map(|m| {
            let menu = m.menu.clone();
            let placed = match &m.by {
                Some(by) => by.hang(menu).into_any_element(),
                None => anchored()
                    .position(m.at)
                    .snap_to_window()
                    .child(menu)
                    .into_any_element(),
            };
            deferred(placed).with_priority(2)
        });
        self.follow_selection();
        self.keyboard_follow();
        let inspector = self.inspector.then(|| self.render_inspector(&shown, window, cx));
        let region_bar = (!self.inspector).then(|| self.render_region_bar(&shown, cx)).flatten();
        let main = div()
            .flex_1()
            .min_w(u(0.))
            .min_h(u(0.))
            .flex()
            .flex_col()
            .child(strip)
            .children(self.space.clone())
            .children(self.render_waiting(cx))
            .child(
                div()
                    .flex_1()
                    // the ruler stays, with two track rows over the Console and one under the piano roll
                    .min_h(u({
                        let row =
                            super::model::row_h(self.size()).min(super::model::row_h(pf_core::jam::vm::TrackSize::M));
                        match (self.mix.on, self.roll.open.is_some()) {
                            // under 478 design px (200 % in a small window) two rows would push the Console off the bottom
                            (true, _) => {
                                let tall = f32::from(window.viewport_size().height) / crate::mixer::zoom(window);
                                super::model::RULER_H + if tall < 478. { row } else { 2. * row }
                            }
                            (false, true) => super::model::RULER_H + row,
                            (false, false) => 0.,
                        }
                    }))
                    .flex()
                    .child(heads)
                    .child(lanes)
                    .children(self.render_side(cx)),
            )
            // lines that come and go: here only the tracks' end gives way, so neither they nor the roll's notes move
            // from under a click
            .children(self.render_transfers(cx))
            .children(self.render_status())
            .children(self.render_console(window, cx))
            .children(self.render_roll(window, cx))
            // under the tracks, so a selection never moves them (a click lands where it was aimed)
            .children(region_bar);
        let keys = self.render_keys(window, cx);
        root.relative()
            .child(bar)
            .child(div().flex_1().min_h(u(0.)).flex().children(inspector).child(main))
            .children(export)
            .children(menu)
            .children(self.plugin_pick.clone())
            .children(pin)
            .children(keys)
    }
}

impl JamView {
    /// Every key's action, on the jam room's root.
    #[allow(clippy::too_many_lines)] // one line a key
    fn keyed(root: gpui::Stateful<gpui::Div>, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        root.on_action(cx.listener(|s, _: &PlayStop, _, cx| s.play_stop(cx)))
            .on_action(cx.listener(|s, _: &Record, _, cx| s.record(cx)))
            .on_action(cx.listener(|s, _: &Enter, _, cx| s.enter(cx)))
            .on_action(cx.listener(|s, _: &ToStart, _, cx| {
                s.seek(0.0);
                cx.notify();
            }))
            .on_action(cx.listener(|s, _: &AddMarker, _, cx| s.add_marker(cx)))
            .on_action(cx.listener(|s, _: &ToggleMix, _, cx| {
                let on = s.mix.on;
                s.set_mix(!on, cx);
            }))
            .on_action(cx.listener(|s, _: &ToggleCycle, _, cx| {
                s.toggle_cycle();
                cx.notify();
            }))
            .on_action(cx.listener(|s, _: &BarBack, _, cx| s.bar_step(false, cx)))
            .on_action(cx.listener(|s, _: &BarFwd, _, cx| s.bar_step(true, cx)))
            .on_action(cx.listener(|s, _: &Back, _, cx| s.by_beats(-1.0, cx)))
            .on_action(cx.listener(|s, _: &Fwd, _, cx| s.by_beats(1.0, cx)))
            .on_action(cx.listener(|s, _: &BackBar, _, cx| {
                if !s.mark_by(-1.0, cx) {
                    let beats = s.song.as_ref().map_or(4.0, |s| s.beats);
                    s.by_beats(-beats, cx);
                }
            }))
            .on_action(cx.listener(|s, _: &FwdBar, _, cx| {
                if !s.mark_by(1.0, cx) {
                    let beats = s.song.as_ref().map_or(4.0, |s| s.beats);
                    s.by_beats(beats, cx);
                }
            }))
            .on_action(cx.listener(|s, _: &BackFine, _, cx| {
                let beat = s.song.as_ref().map_or(RATE / 2.0, |s| s.beat());
                s.by_beats(-RATE / 100.0 / beat, cx);
            }))
            .on_action(cx.listener(|s, _: &FwdFine, _, cx| {
                let beat = s.song.as_ref().map_or(RATE / 2.0, |s| s.beat());
                s.by_beats(RATE / 100.0 / beat, cx);
            }))
            .on_action(cx.listener(|s, _: &ZoomIn, _, cx| s.zoom(1.5, cx)))
            .on_action(cx.listener(|s, _: &ZoomOut, _, cx| s.zoom(1.0 / 1.5, cx)))
            .on_action(cx.listener(|s, _: &Fit, _, cx| s.fit(cx)))
            .on_action(cx.listener(|s, _: &Split, _, cx| s.with_song(split_ops, cx)))
            .on_action(cx.listener(|s, _: &Join, _, cx| s.with_song(|s, sel, _| join_ops(s, sel), cx)))
            .on_action(cx.listener(|s, _: &Delete, _, cx| s.delete(cx)))
            .on_action(cx.listener(|s, _: &EditNotes, w, cx| s.toggle_roll(w, cx)))
            .on_action(cx.listener(|s, _: &NewRegion, w, cx| s.new_region_here(w, cx)))
            .on_action(cx.listener(|s, _: &Undo, _, _| s.send(JamCmd::Undo)))
            .on_action(cx.listener(|s, _: &Redo, _, _| s.send(JamCmd::Redo)))
            .on_action(cx.listener(|s, _: &ToggleInspector, _, cx| s.toggle_inspector(cx)))
            .on_action(cx.listener(|s, _: &GroupTracks, _, cx| s.group_picked(cx)))
            .on_action(cx.listener(|s, _: &ToggleClick, _, cx| s.toggle_metronome(cx)))
            .on_action(cx.listener(|s, _: &OpenKeys, w, cx| s.toggle_keys(w, cx)))
            .on_action(cx.listener(|s, _: &Escape, window, cx| {
                if s.keys_escape(window, cx) {
                    return;
                }
                if s.lcd_cancel(window, cx) || s.close_settings(window, cx) {
                    return;
                }
                if s.close_pin(window, cx) {
                    return cx.notify();
                }
                if s.export.is_none() && s.roll_escape(window, cx) {
                    return;
                }
                // the rename box's own Escape never runs: this one comes first, and hands the keys back
                if s.naming.take().is_some() {
                    window.focus(&s.focus, cx);
                    return cx.notify();
                }
                if s.compose_cancel(cx) {
                    return;
                }
                // one thing a press: a drag, a mark, a question, Export, then the selection
                if s.reorder.take().is_none()
                    && s.size_drag.take().is_none()
                    && s.drag.take().is_none()
                    && s.mark_drag.take().is_none()
                    && s.note_drag.take().is_none()
                    && s.mark.take().is_none()
                    && !s.close_export(cx)
                    && !s.put_off()
                {
                    s.sel.clear();
                    s.lane = None;
                }
                s.status = None;
                cx.notify();
            }))
            .on_action(cx.listener(|s, _: &SelectAll, _, cx| {
                if let Some(song) = &s.song {
                    s.sel = song.clips().map(|(_, _, c)| c.key.clone()).collect();
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|s, _: &GainUp, _, cx| s.with_song(|s, sel, _| gain_ops(s, sel, Some(1.0)), cx)))
            .on_action(cx.listener(|s, _: &GainDown, _, cx| {
                s.with_song(|s, sel, _| gain_ops(s, sel, Some(-1.0)), cx);
            }))
            .on_action(cx.listener(|s, _: &NextChange, _, cx| s.next_change(cx)))
            .on_action(cx.listener(|s, _: &AddNote, w, cx| s.compose_note(notes::Mode::New, w, cx)))
            .on_action(cx.listener(|s, _: &Taller, _, _| s.set_size(true)))
            .on_action(cx.listener(|s, _: &Shorter, _, _| s.set_size(false)))
            .on_action(cx.listener(|s, _: &FitTracks, _, cx| s.fit_tracks(cx)))
            .on_action(cx.listener(|s, _: &Copy, _, cx| s.copy(cx)))
            .on_action(cx.listener(|s, _: &Paste, _, cx| s.paste(cx)))
    }
}
