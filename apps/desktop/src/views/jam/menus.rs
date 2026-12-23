//! The jam room's popup menus: regions, takes, the ruler and tracks.
use super::keymap::Do;
use super::model::{Hit, RULER_H, gain_ops, hit, join_ops, move_ops, rows, split_ops, trim_ops};
use super::{JamView, OpenMenu, keymap, model, notes};
use crate::widgets::{Menu, MenuItem};
use gpui::{App, AppContext as _, Context, Focusable, MouseDownEvent, Pixels, Point, SharedString, Window};
use pf_core::jam::edit::Edge;
use serde_json::Value;
use std::collections::BTreeSet;

pub(super) fn paste_item(me: &gpui::WeakEntity<JamView>, cx: &App) -> MenuItem {
    let hint = keymap::hint(cx, Do::Paste);
    let me = me.clone();
    MenuItem::new("Paste", move |_, cx| {
        me.update(cx, JamView::paste).ok();
    })
    .hint(hint)
}

impl JamView {
    /// Opens a menu of `items` at `at` (a click's position), closing any other; focus goes back when it closes.
    pub(in crate::views) fn open_menu(
        &mut self,
        label: impl Into<SharedString>,
        at: Point<Pixels>,
        items: Vec<MenuItem>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let me = cx.weak_entity();
        let close = move |w: &mut Window, cx: &mut App| {
            me.update(cx, |s, cx| {
                if let Some(m) = s.menu.take()
                    && let Some(f) = m.back
                {
                    w.focus(&f, cx);
                }
                cx.notify();
            })
            .ok();
        };
        let label = label.into();
        let (at, above) = crate::widgets::menu_place(at, items.len(), window, cx);
        let menu = cx.new(|cx| Menu::new(label, items, close, cx));
        let back = window.focused(cx);
        window.focus(&menu.focus_handle(cx), cx);
        self.menu = Some(OpenMenu { at, above, menu, back });
        cx.notify();
    }

    /// Right-click: a region's menu (selecting it first), or the lanes' (Paste, Import…).
    pub(super) fn context_menu(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = self.song.clone() else { return };
        if self.read_only() {
            return;
        }
        let (x, y) = self.local(e.position);
        let rows = rows(&s, self.size(), self.own_heights(), &self.folders);
        let me = cx.weak_entity();
        let act = |f: fn(&mut Self, &mut Context<Self>)| {
            let me = me.clone();
            move |_: &mut Window, cx: &mut App| {
                me.update(cx, f).ok();
            }
        };
        let paste = paste_item(&me, cx);
        let note = |label: SharedString, mode: notes::Mode| {
            let me = me.clone();
            MenuItem::new(label, move |w, cx| {
                me.update(cx, |s, cx| s.compose_note(mode.clone(), w, cx)).ok();
            })
            .icon("pin")
        };
        let here = self.geo.at(x).max(0.0);
        let items = if y < RULER_H {
            // today's `rulerItems`
            let first = note("Add note here".into(), notes::Mode::At(here, 0.0, None));
            let mut items = vec![first.hint(keymap::hint(cx, Do::Note))];
            if let Some((a, b)) = self.cycle.filter(|_| self.cycle_on) {
                let (from, to) = (s.bar_beat(a).0, s.bar_beat(b - 1.0).0);
                let bars = if to > from {
                    format!("bars {from}–{to}")
                } else {
                    format!("bar {from}")
                };
                items.push(note(
                    format!("Add note on {bars}").into(),
                    notes::Mode::At(a, b - a, None),
                ));
            }
            items
        } else if let Hit::Region { t, c, .. } = hit(&s, &self.geo, &rows, &self.folders, x, y, self.y0) {
            let key = s.tracks[t].clips[c].key.clone();
            self.track = Some(s.tracks[t].id.to_string());
            if !self.sel.contains(&key) {
                self.sel = BTreeSet::from([key]);
            }
            self.link_sel();
            let on = (s.tracks[t].id.clone(), Some(s.tracks[t].clips[c].id.clone()));
            self.take_items(Some(notes::Mode::At(here, 0.0, Some(on))), cx)
        } else {
            let mut items = vec![paste, MenuItem::new("Import audio…", act(Self::import_picked))];
            let at = y - RULER_H + self.y0;
            if let Some((t, _)) = s.tracks.iter().zip(&rows).find(|(_, r)| (r.y..r.y + r.h).contains(&at)) {
                self.track = Some(t.id.to_string());
                let on = Some((t.id.clone(), None));
                items.insert(0, note("Add note here".into(), notes::Mode::At(here, 0.0, on)));
                if t.instrument {
                    let (me, id) = (me.clone(), t.id.clone());
                    let new = MenuItem::new("New MIDI region here", move |w, cx| {
                        me.update(cx, |s, cx| s.new_region(&id, here, w, cx)).ok();
                    });
                    items.insert(0, new);
                }
            }
            items
        };
        let label = if y < RULER_H { "Ruler" } else { "Take" };
        self.open_menu(label, e.position, items, window, cx);
    }

    /// The take menu, on what is selected; `here`: the note a right-click's point would add.
    pub(super) fn take_items(&self, here: Option<notes::Mode>, cx: &mut Context<Self>) -> Vec<MenuItem> {
        let me = cx.weak_entity();
        let act = |f: fn(&mut Self, &mut Context<Self>)| {
            let me = me.clone();
            move |_: &mut Window, cx: &mut App| {
                me.update(cx, f).ok();
            }
        };
        let note = me.clone();
        // today's `clipItems`: its rows that would change something here
        let song = self.song.as_deref();
        let at = self.now().round();
        let picked = song.map_or_else(Vec::new, |s| model::picked(s, &self.sel));
        let changes = |ops: &dyn Fn(&model::Song) -> Vec<Value>| song.is_some_and(|s| !ops(s).is_empty());
        let mut items =
            vec![MenuItem::new("Move to the playhead", act(|s, cx| s.with_song(move_ops, cx))).icon("magnet")];
        if changes(&|s| split_ops(s, &self.sel, at)) {
            let split = MenuItem::new("Split at the playhead", act(|s, cx| s.with_song(split_ops, cx)));
            items.push(split.hint(keymap::hint(cx, Do::Split)).icon("scissors"));
        }
        if changes(&|s| join_ops(s, &self.sel)) {
            let join = act(|s, cx| s.with_song(|s, sel, _| join_ops(s, sel), cx));
            items.push(MenuItem::new("Join with the next part", join).icon("link"));
        }
        if changes(&|s| trim_ops(s, &self.sel, Edge::Start, at)) {
            let trim = act(|s, cx| s.with_song(|s, sel, at| trim_ops(s, sel, Edge::Start, at), cx));
            items.push(MenuItem::new("Trim start to the playhead", trim).icon("brackets"));
        }
        if changes(&|s| trim_ops(s, &self.sel, Edge::End, at)) {
            let trim = act(|s, cx| s.with_song(|s, sel, at| trim_ops(s, sel, Edge::End, at), cx));
            items.push(MenuItem::new("Trim end to the playhead", trim).icon("brackets"));
        }
        // one region's own: its bounce, and its dry copy through the rack
        if let [(t, c)] = picked[..] {
            let (me2, me3) = (me.clone(), me.clone());
            let (tid, cid) = (t.id.clone(), c.id.clone());
            if self.offers_bounce(c) {
                let id = cid.clone();
                let bounce = move |_: &mut Window, cx: &mut App| {
                    me2.update(cx, |s, cx| s.bounce_region(&id, cx)).ok();
                };
                items.push(MenuItem::new("Bounce now", bounce).icon("file-audio"));
            }
            if self.offers_rebounce(c) {
                let rebounce = move |_: &mut Window, cx: &mut App| {
                    me3.update(cx, |s, cx| s.rebounce(&tid, &cid, cx)).ok();
                };
                items.push(MenuItem::new("Rebounce through the rack", rebounce).icon("repeat"));
            }
        }
        items.extend([
            MenuItem::new("Copy", act(Self::copy))
                .hint(keymap::hint(cx, Do::Copy))
                .icon("copy"),
            paste_item(&me, cx).icon("file"),
            match here {
                Some(mode) => MenuItem::new("Add note here", move |w, cx| {
                    note.update(cx, |s, cx| s.compose_note(mode.clone(), w, cx)).ok();
                })
                .icon("pin"),
                None => MenuItem::new("Add note", move |w, cx| {
                    note.update(cx, |s, cx| s.compose_note(notes::Mode::New, w, cx)).ok();
                })
                .hint(keymap::hint(cx, Do::Note))
                .icon("pin"),
            },
            MenuItem::new(
                "Gain back to 0 dB",
                act(|s, cx| s.with_song(|s, sel, _| gain_ops(s, sel, None), cx)),
            )
            .icon("volume-2"),
            MenuItem::separator(),
            MenuItem::new("Delete…", act(Self::delete))
                .hint(keymap::hint(cx, Do::Delete))
                .icon("trash-2")
                .danger(),
        ]);
        let mut to = self.track_subs(cx);
        to.extend(self.upload_dry_item(cx));
        items.splice(items.len() - 2..items.len() - 2, to);
        items
    }

    /// "Move to track" and "Copy to track", with the tracks that take the selected regions.
    pub(super) fn track_subs(&self, cx: &mut Context<Self>) -> Vec<MenuItem> {
        let me = cx.weak_entity();
        let Some(s) = self.song.as_deref() else {
            return Vec::new();
        };
        [("Move to track", false), ("Copy to track", true)]
            .into_iter()
            .filter_map(|(label, copy)| {
                let subs: Vec<MenuItem> = model::onto(s, &self.sel, copy)
                    .into_iter()
                    .map(|(t, ops)| {
                        let me = me.clone();
                        MenuItem::new(t.name.clone(), move |_, cx| {
                            me.update(cx, |s, _| s.ops(ops.clone())).ok();
                        })
                    })
                    .collect();
                (!subs.is_empty()).then(|| MenuItem::sub(label, subs))
            })
            .collect()
    }

    /// The track's menu (its ⋯, its grip's click, or a right-click on its header).
    pub(super) fn track_menu(&mut self, i: usize, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = self.song.clone().filter(|_| !self.read_only()) else {
            return;
        };
        let (n, Some(t)) = (s.tracks.len(), s.tracks.get(i)) else {
            return;
        };
        let me = cx.weak_entity();
        let mv = |label: &'static str, key: &'static str, down: bool| {
            let (me, id) = (me.clone(), t.id.to_string());
            MenuItem::new(label, move |_, cx| {
                me.update(cx, |s, _| s.step_track(&id, down)).ok();
            })
            .hint(key)
        };
        let mut items = self.track_items(t, at, cx);
        // Next's one menu has today's grip's moves too
        let moves = [
            (i > 0).then(|| mv("Move up", "↑", false)),
            (i + 1 < n).then(|| mv("Move down", "↓", true)),
        ];
        items.extend(moves.into_iter().flatten());
        items.extend(self.group_items(i, cx));
        self.open_menu("Track", at, items, window, cx);
    }
}
