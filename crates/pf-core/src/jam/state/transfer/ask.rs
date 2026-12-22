//! "Upload takes: ask each time" (#1515): a finished take's outbox row, held until it's answered. Its payload names the
//! recording it came from (`ask`, one question for all of it), and its `next_at` is one that never comes, so an older
//! build, which knows no `ask`, never sends it either (nor deletes it: its file is there).

use std::collections::BTreeMap;

use serde_json::{Value, json};

use super::{JamState, get, str_of};
use crate::jam::db::{JamDb, OutRow};
use crate::jam::disk;
use crate::jam::files::dry_file;
use crate::jam::vm::{WaitingTake, WaitingVm};

/// A held row's `next_at` (ms): the year 2286.
pub(super) const HELD: u64 = 10_000_000_000_000;

/// The recording a held row waits to be answered for.
pub(super) fn held(r: &OutRow) -> Option<&str> {
    str_of(&r.payload, "ask")
}

impl JamState {
    /// A finished take that waits: its row, held. The take folder it was recorded over is settled now (`into`; null:
    /// none), so what others record there while it waits never takes it in.
    pub(super) fn hold(&mut self, room: &str, mut payload: Value, recording: &str) {
        if get(&payload["msg"], "track").is_some() {
            let row = OutRow {
                id: 0,
                room: room.to_owned(),
                kind: "take".into(),
                payload: payload.clone(),
                tries: 0,
                next_at: 0,
            };
            payload["into"] = self.over_take(&row, None).unwrap_or(Value::Null);
        }
        if room == self.room {
            let song = str_of(&payload, "song").unwrap_or("").to_owned();
            self.mark_guess(&song, &mut payload);
        }
        payload["ask"] = json!(recording);
        let r = self.db.0.as_ref().map(|d| d.push_out(room, "take", &payload, HELD));
        self.db_ok(r);
    }

    /// Upload or Discard what one recording made, in this room.
    pub(in crate::jam::state) fn answer(&mut self, recording: &str, upload: bool) {
        let rows = self.db.0.as_ref().map(JamDb::outbox);
        for mut r in self.db_ok(rows).unwrap_or_default() {
            if r.room != self.room || held(&r) != Some(recording) {
                continue;
            }
            if !upload {
                self.discard(r.id);
            } else if let Some(p) = r.payload.as_object_mut() {
                p.remove("ask");
                p.insert("waited".into(), json!(true));
                let d = self.db.0.as_ref().map(|d| d.set_out(r.id, &r.payload, 0));
                self.db_ok(d);
            }
        }
    }

    /// An answered take landed: its dry copy goes after it (the room takes one only for a take it has).
    pub(super) fn dry_follows(&mut self, r: &OutRow) {
        if r.payload["waited"] != true {
            return;
        }
        let (Some(key), Some(song)) = (str_of(&r.payload["msg"]["dry"], "key"), str_of(&r.payload, "song")) else {
            return;
        };
        self.push_dry(&r.room, song, key);
    }

    /// A discarded take that was asked about takes its dry copy with it.
    pub(super) fn discard_dry(&self, r: &OutRow) {
        if held(r).is_none() && r.payload["waited"] != true {
            return;
        }
        let key = str_of(&r.payload["msg"]["dry"], "key");
        if let Some(p) = self.dir.as_ref().zip(key).and_then(|(d, k)| dry_file(d, k, "flac")) {
            disk::remove(&p);
        }
    }

    /// The room refused an answered take for something that changed while it waited: it goes again without it. `true`:
    /// its row was re-queued.
    pub(super) fn changed_while_waiting(&mut self, r: &OutRow, text: &str, now: u64) -> bool {
        let track = text == "That track is gone.";
        let folder =
            !r.payload["into"].is_null() && (text == "That take is gone." || text.starts_with("A take folder holds"));
        if r.payload["waited"] != true || !(track || folder) {
            return false;
        }
        let mut payload = r.payload.clone();
        payload["into"] = Value::Null;
        super::resume::forget(&mut payload); // that ticket was for the old place
        if track {
            if let Some(m) = payload["msg"].as_object_mut() {
                m.remove("track");
            }
            self.status = Some("The track your take was recorded on is gone: it's going onto a new one.".into());
        }
        let d = self.db.0.as_ref().map(|d| d.set_out(r.id, &payload, now));
        self.db_ok(d);
        true
    }

    /// What waits to be answered in this room, a recording each, oldest first.
    pub(in crate::jam::state) fn waiting(&self) -> Vec<WaitingVm> {
        let rows = self
            .db
            .0
            .as_ref()
            .and_then(|d| JamDb::outbox(d).ok())
            .unwrap_or_default();
        let mut order = BTreeMap::<&str, usize>::new();
        let mut out: Vec<WaitingVm> = Vec::new();
        for r in rows.iter().filter(|r| r.room == self.room) {
            let Some(recording) = held(r) else { continue };
            let i = *order.entry(recording).or_insert_with(|| {
                out.push(WaitingVm {
                    id: recording.to_owned(),
                    song: str_of(&r.payload, "song").unwrap_or("").to_owned(),
                    takes: Vec::new(),
                });
                out.len() - 1
            });
            let msg = &r.payload["msg"];
            out[i].takes.push(WaitingTake {
                track: msg.get("track").cloned(),
                start: msg["start"].as_f64().unwrap_or(0.0),
                length: msg["length"].as_f64().unwrap_or(0.0),
                at: msg["in"].as_f64().unwrap_or(0.0),
                path: str_of(&r.payload, "path").unwrap_or("").to_owned(),
                over: !r.payload["into"].is_null(),
            });
        }
        out
    }
}
