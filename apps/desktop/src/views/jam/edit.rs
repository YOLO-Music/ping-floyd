//! Edits to the song by command and by key: tracks, the selection, takes, copy and paste.
use super::dragging::into_view;
use super::keymap::Do;
use super::labels::lane_of;
use super::model::{Drag, RULER_H, Song, delete_ops, lane_op, pasted, rows};
use super::{Ask, JamView, keymap, model, un};
use gpui::Context;
use pf_core::jam::files::peak_file;
use pf_core::jam::rules::{DRIVE_MAX, FILE_MAX, TRACKS};
use pf_core::jam::state::JamCmd;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::sync::Arc;
use tokio::sync::oneshot;

impl JamView {
    /// The most bytes a new track's file may have, or why the song takes no new track now.
    pub(super) fn takes_a_track(&self) -> Result<f64, String> {
        let open = self.vm.open.as_ref().filter(|o| !o.offline);
        let Some(open) = open else {
            return Err("You're offline, so the song can't take a new track: Export… saves a file instead.".into());
        };
        #[allow(clippy::cast_precision_loss)] // 16 at most
        if self.song.as_ref().is_some_and(|s| s.tracks.len() as f64 >= TRACKS) {
            return Err(format!(
                "The song has {TRACKS} tracks, the most it takes: delete one, or Export… to a file instead."
            ));
        }
        if self.vm.drive {
            return Ok(DRIVE_MAX); // shortcut: a full Drive still refuses it later; the room says so then
        }
        let m = &open.meter;
        Ok(FILE_MAX.min(m.member_max - m.mine).min(m.room_max - m.room).max(0.0))
    }

    /// Moves track `from` to place `to` for everyone (the room's `order` change).
    pub(super) fn move_track(&mut self, from: usize, to: usize) {
        let Some(s) = self.song.clone().filter(|_| !self.read_only()) else {
            return;
        };
        if from == to || from >= s.tracks.len() || to >= s.tracks.len() {
            return;
        }
        let mut ids: Vec<Value> = s.tracks.iter().map(|t| t.id.clone()).collect();
        let id = ids.remove(from);
        ids.insert(to, id);
        // the moved track stays in view (its grip keeps the focus)
        let mut heights: Vec<f32> = rows(&s, self.size(), self.own_heights(), &self.folders)
            .iter()
            .map(|r| r.h)
            .collect();
        let h = heights.remove(from);
        let top: f32 = heights.iter().take(to).sum();
        self.y0 = into_view(self.y0, top, h, un(self.bounds.get().size.height) - RULER_H);
        self.status = Some(format!(
            "{} moved to place {} of {}.",
            s.tracks[from].name,
            to + 1,
            ids.len()
        ));
        self.send(JamCmd::Op(serde_json::json!({ "do": "order", "tracks": ids })));
    }

    /// Scrolls track `id`'s row into view: its head is drawn only there.
    pub(super) fn show_track(&mut self, id: &Value) {
        let Some(s) = self.song.clone() else { return };
        let rows = rows(&s, self.size(), self.own_heights(), &self.folders);
        if let Some((_, r)) = s.tracks.iter().zip(&rows).find(|(t, _)| t.id == *id) {
            self.y0 = into_view(self.y0, r.y, r.h, un(self.bounds.get().size.height) - RULER_H);
        }
    }

    /// A track one place up or down, found by its id now.
    pub(super) fn step_track(&mut self, id: &str, down: bool) {
        let at = (self.song.as_ref()).and_then(|s| s.tracks.iter().position(|t| t.id.to_string().as_str() == id));
        if let Some(from) = at
            && !self.step_group(from, down)
        {
            self.move_track(from, if down { from + 1 } else { from.wrapping_sub(1) });
        }
    }

    pub(super) fn solo_ids(&self) -> Vec<Value> {
        self.song.as_ref().map_or_else(Vec::new, |s| {
            s.tracks
                .iter()
                .filter(|t| self.solo.contains(&t.id.to_string()))
                .map(|t| t.id.clone())
                .collect()
        })
    }

    pub(super) fn peaks(&mut self, blob: &str) -> Option<Arc<[i8]>> {
        if blob.is_empty() {
            return None;
        }
        if let Some(p) = self.peaks.get(blob) {
            return p.clone();
        }
        // shortcut: read on the UI thread (a peak file is ~0.4% of its audio); move it to the background executor if
        // songs with many long takes stutter on open.
        let p = self
            .dir
            .as_ref()
            .and_then(|d| peak_file(d, blob))
            .and_then(|f| std::fs::read(f).ok())
            .map(|b| b.into_iter().map(u8::cast_signed).collect::<Arc<[i8]>>());
        self.peaks.insert(blob.to_owned(), p.clone());
        p
    }

    pub(super) fn read_only(&self) -> bool {
        self.vm.open.as_ref().is_none_or(|o| o.offline)
    }

    /// `op` marked with the song it was asked about: the core refuses it in any other.
    pub(super) fn asked(&self, mut op: Value) -> Value {
        op["song"] = json!(self.song_id);
        op
    }

    pub(super) fn delete(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.song.clone() else { return };
        let ops = delete_ops(&s, &self.sel);
        if !ops.is_empty() && !self.read_only() {
            self.ask = Some(Ask::Takes(ops.into_iter().map(|o| self.asked(o)).collect()));
            cx.notify();
        }
    }

    /// Enter or Space on a focused lane header: a swipe marked on it becomes the comp, else the whole take plays.
    pub(super) fn lane_enter(&mut self, at: (usize, usize, usize), cx: &mut Context<Self>) {
        if self.mark.is_some_and(|m| (m.t, m.c, m.k) != at) {
            self.mark = None;
        }
        self.lane = Some(at);
        if !self.read_only() {
            self.enter(cx);
        }
    }

    /// Enter: a marked swipe becomes the comp; on a lane, that whole take plays; else the playhead goes to the start
    /// (Logic's Return).
    pub(super) fn enter(&mut self, cx: &mut Context<Self>) {
        let song = self.song.clone();
        match (self.mark.take(), self.lane, song) {
            (Some(m), _, Some(_)) => {
                let d = Drag::Swipe {
                    t: m.t,
                    c: m.c,
                    k: m.k,
                    x0: m.from,
                    x1: m.to,
                };
                self.finish(&d);
            }
            (None, Some((t, c, k)), Some(s)) => self.ops(lane_op(&s, t, c, k).into_iter().collect()),
            _ => self.seek(0.0),
        }
        cx.notify();
    }

    /// N or the "N new" button: the next change since you were here, selected under the playhead.
    pub(super) fn next_change(&mut self, cx: &mut Context<Self>) {
        let Some(o) = &self.vm.open else { return };
        let Some(ch) = o.news.get(self.news_at % o.news.len().max(1)).cloned() else {
            return;
        };
        self.news_at += 1;
        self.seek(ch.at);
        self.sel = BTreeSet::from([ch.clip.to_string()]);
        self.link_sel();
        self.track = Some(ch.track.to_string());
        self.geo.follow(None, ch.at);
        self.send(JamCmd::Seen { clip: ch.clip });
        cx.notify();
    }

    pub(super) fn with_song(
        &mut self,
        f: impl FnOnce(&Song, &BTreeSet<String>, f64) -> Vec<Value>,
        cx: &mut Context<Self>,
    ) {
        if let Some(s) = self.song.clone().filter(|_| !self.read_only()) {
            let ops = f(&s, &self.sel, self.now());
            self.ops(ops);
            cx.notify();
        }
    }

    /// Runs `make` on a thread of its own (it reads and writes audio), then sends what it made, or says why not.
    pub(super) fn off_thread(make: impl FnOnce() -> Result<JamCmd, String> + Send + 'static, cx: &mut Context<Self>) {
        let then = |s: &mut Self, got| match got {
            Ok(c) => s.send(c),
            Err(e) => s.status = Some(e),
        };
        Self::off_thread_then(make, then, cx);
    }

    /// [`Self::off_thread`], with what it made (or why not) to `then`.
    pub(super) fn off_thread_then(
        make: impl FnOnce() -> Result<JamCmd, String> + Send + 'static,
        then: impl FnOnce(&mut Self, Result<JamCmd, String>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let (tx, rx) = oneshot::channel();
        std::thread::spawn(move || {
            let _ = tx.send(make()); // the view went: nobody waits
        });
        cx.spawn(async move |this, cx| {
            let got = rx.await.unwrap_or_else(|_| Err("it stopped unexpectedly".into()));
            let _ = this.update(cx, |s, cx| {
                then(s, got);
                cx.notify();
            });
        })
        .detach();
    }

    /// Ctrl/⌘ + C: the selected regions, kept for Paste.
    pub(super) fn copy(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.song.clone() else { return };
        self.copied = model::picked(&s, &self.sel)
            .into_iter()
            .map(|(t, c)| (t.id.clone(), c.raw.clone()))
            .collect();
        if !self.copied.is_empty() {
            let n = self.copied.len();
            let how = Some(keymap::hint(cx, Do::Paste))
                .filter(|k| !k.is_empty())
                .unwrap_or_else(|| "Paste".into());
            self.status = Some(if n == 1 {
                format!("Copied the take: {how} pastes it at the playhead.")
            } else {
                format!("Copied {n} takes: {how} pastes them at the playhead.")
            });
            cx.notify();
        }
    }

    /// Ctrl/⌘ + V: the copied regions at the playhead, each on its own track: a `copy` in the room, on the same file (no
    /// upload, so nothing counts against the room), and in undo like any edit.
    pub(super) fn paste(&mut self, cx: &mut Context<Self>) {
        if self.read_only() || self.copied.is_empty() {
            return;
        }
        let at = self.now();
        let ops = pasted(&self.copied, at)
            .into_iter()
            .map(|(track, clip, start)| json!({ "do": "copy", "track": track, "clip": clip["id"], "start": start }))
            .collect();
        self.ops(ops);
        cx.notify();
    }

    /// Where the take a delete was asked about is now (its number and region); none once it's gone.
    pub(super) fn lane_now(&self, op: &Value, take: &model::Lane) -> Option<(usize, &model::Clip)> {
        let mut clips = self.song.as_deref()?.clips();
        let c = clips.find(|(_, _, c)| c.id == op["clip"])?.2;
        Some((lane_of(c, take)?, c))
    }
}
