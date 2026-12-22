//! Move to Google Drive: which takes can go, and the move's progress and failures.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::jam::db::JamDb;
use crate::jam::disk;
use crate::jam::files::{cache_file, dry_file};
use crate::jam::js::{get, list, same, str_of};
use crate::jam::pass::{FileRef, dry_files, files_of};
use crate::jam::state::JamState;
use serde_json::{Value, json};

use super::{Moving, skipped};
use crate::jam::take::{UPLOADS_SPENT, next_try};
use crate::jam::vm::MovingVm;

/// Failures of an entry before its words show.
const QUIET_TRIES: u32 = 2;

/// The file this computer has for `f`: the cached one, else (a dry take's `key`) the copy recorded here.
fn here(dir: &Path, f: &FileRef, key: Option<&str>) -> Option<PathBuf> {
    let cached = cache_file(dir, &f.blob, f.ext.as_deref().unwrap_or("wav"));
    let own = key.and_then(|k| dry_file(dir, k, "flac"));
    cached.into_iter().chain(own).find(|p| disk::exists(p))
}

impl JamState {
    // ---- Move to Google Drive ----

    /// The open song's files in the room's own storage a move takes, one per blob (a take folder's retakes are files of
    /// their own, as are uploaded dry takes, with their key): (track, clip, file, key), none on a track someone else holds a record lock on.
    pub(in crate::jam::state) fn movable(&self) -> Vec<(Value, Value, FileRef, Option<String>)> {
        let Some(song) = self.open.as_ref().and_then(|o| o.shown.clone()) else {
            return Vec::new();
        };
        let me = self.me.as_ref().and_then(|m| serde_json::to_value(m).ok());
        let locked = |t: &Value| {
            self.locks.iter().any(|l| {
                l.song == song["id"]
                    && !same(Some(&l.id), me.as_ref())
                    && l.tracks
                        .as_ref()
                        .is_none_or(|ts| ts.iter().any(|x| same(Some(x), get(t, "id"))))
            })
        };
        let mut seen = BTreeSet::new();
        let mut out = Vec::new();
        for t in list(&song, "tracks").iter().filter(|t| !locked(t)) {
            for c in list(t, "clips") {
                let takes = files_of(c).into_iter().map(|f| (f, None));
                for (f, key) in takes.chain(dry_files(c).into_iter().map(|(k, f)| (f, Some(k)))) {
                    if !f.drive && seen.insert(f.blob.clone()) {
                        out.push((t["id"].clone(), c["id"].clone(), f, key));
                    }
                }
            }
        }
        out
    }

    /// What "Move N takes to Google Drive" shows: nothing without a Drive linked, else the files this computer has.
    pub(in crate::jam::state) fn movable_here(&self) -> usize {
        let Some(dir) = self.dir.as_ref().filter(|_| self.drive_linked) else {
            return 0;
        };
        (self.movable().into_iter())
            .filter(|(_, _, f, key)| here(dir, f, key.as_deref()).is_some())
            .count()
    }

    /// Move N takes: an outbox row per movable file this computer has (the open song fetches them all first).
    // shortcut: a file not cached yet is left for the next Move (today downloads it first); fetch it here if people hit it.
    pub(in crate::jam::state) fn move_to_drive(&mut self) {
        let (Some(dir), Some(song)) = (self.dir.clone(), self.open.as_ref().map(|o| o.id.clone())) else {
            return;
        };
        if self.moving.is_some() {
            return;
        }
        let shown = self.open.as_ref().and_then(|o| o.shown.clone());
        let name_of = |track: &Value| {
            shown.as_deref().map_or("", |s| {
                list(s, "tracks")
                    .iter()
                    .find(|t| same(get(t, "id"), Some(track)))
                    .and_then(|t| str_of(t, "name"))
                    .unwrap_or("")
            })
        };
        let mut n = 0;
        for (track, clip, f, key) in self.movable() {
            let ext = f.ext.clone().unwrap_or_else(|| "wav".into());
            let (Some(from), Some(path)) = (here(&dir, &f, key.as_deref()), cache_file(&dir, &f.blob, &ext)) else {
                continue;
            };
            // the move renames what it sends: a dry take goes as a cached copy, its own file stays
            if from != path && !disk::copy(&from, &path) {
                continue;
            }
            let msg = json!({ "track": track, "clip": clip, "blob": f.blob, "name": name_of(&track) });
            let payload = json!({ "song": song, "ext": ext, "path": path.to_string_lossy(), "msg": msg });
            let r = self.db.0.as_ref().map(|d| d.push_out(&self.room, "move", &payload, 0));
            n += usize::from(self.db_ok(r).is_some());
        }
        if n > 0 {
            self.moving = Some(Moving {
                total: n,
                done: 0,
                cancel: false,
            });
            self.status = None;
        }
    }

    fn move_rows(&self) -> Vec<crate::jam::db::OutRow> {
        let rows = self.db.0.as_ref().map(JamDb::outbox).and_then(Result::ok);
        rows.unwrap_or_default()
            .into_iter()
            .filter(|r| r.room == self.room && r.kind == "move")
            .collect()
    }

    /// Cancel: the moves not under way go; the one under way finishes.
    pub(in crate::jam::state) fn cancel_move(&mut self) {
        let Some(m) = self.moving.as_mut() else { return };
        m.cancel = true;
        let busy = self.up.as_ref().map(|u| u.out);
        for r in self.move_rows().into_iter().filter(|r| Some(r.id) != busy) {
            let d = self.db.0.as_ref().map(|d| d.drop_out(r.id));
            self.db_ok(d);
        }
        self.moved();
    }

    /// A move landed or went: once none is left, it's over.
    pub(super) fn moved(&mut self) {
        if self.moving.is_some() && self.move_rows().is_empty() {
            let m = self.moving.take();
            if m.is_some_and(|m| m.cancel) {
                self.status = Some("Stopped: the other takes stay in the room.".into());
            }
        }
    }

    /// The entry goes again later. The room's uploads for this minute are spent: every entry waits for the next one (each
    /// would be refused too), and that is no failure of this one's.
    pub(super) fn later(&mut self, r: &crate::jam::db::OutRow, text: &str, now: u64) {
        if text == UPLOADS_SPENT {
            self.out_hold = now.saturating_add(60_000);
            return;
        }
        // never in silence for long: its words show, and it still goes again
        if r.tries >= QUIET_TRIES && r.kind != "move" && !text.starts_with("Slow down") {
            self.trying.insert(r.id, text.to_owned());
        }
        let d = (self.db.0.as_ref()).map(|d| d.retry_out(r.id, r.tries + 1, next_try(r.tries, now)));
        self.db_ok(d);
    }

    /// A move the room refused: later (its rations, or the network), skipped (gone, moved or being recorded on meanwhile), or the
    /// whole move stops with its words.
    pub(super) fn move_failed(&mut self, r: &crate::jam::db::OutRow, text: &str, now: u64) {
        // the network's words or the room's rations: later; any other refusal of the room's stops the move
        // capped: an unknown refusal of the room's (a confirmation re-PUTs the whole file) never loops
        if !skipped(text) && r.tries < 5 && (text.starts_with("Slow down") || !crate::jam::state::is_refusal(text)) {
            return self.later(r, text, now);
        }
        let stop: Vec<i64> = if skipped(text) {
            self.moving.iter_mut().for_each(|m| m.done += 1);
            vec![r.id]
        } else {
            self.status = Some(format!("Moving takes to Google Drive stopped: {text}"));
            self.move_rows().iter().map(|r| r.id).collect()
        };
        for id in stop {
            let d = self.db.0.as_ref().map(|d| d.drop_out(id));
            self.db_ok(d);
        }
        if !skipped(text) {
            self.moving = None;
        }
        self.moved();
    }

    pub(in crate::jam::state) fn moving_vm(&self) -> Option<MovingVm> {
        let m = self.moving.as_ref()?;
        Some(MovingVm {
            at: (m.done + 1).min(m.total),
            total: m.total,
            cancel: m.cancel,
        })
    }
}
