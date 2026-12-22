//! The ids my waiting edits make (#1448). Every id of a song counts up from its `next`, so until the room answers, the
//! ones an op of mine makes are guesses: the ones after the room's last song, in the order my ops wait. Each song that
//! comes moves them along, everywhere at once, so a guess never names what a friend made meanwhile.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use serde_json::{Map, Value};

use super::{JamState, Open};
use crate::jam::db::{JamDb, OutRow};
use crate::jam::edit::Edit;
use crate::jam::js::{num, str_of};

/// Old id to new, all at once: 10 → 11 and 11 → 12 never chain.
pub type Renumber = BTreeMap<u64, u64>;

/// The fields of an op (or an undo entry) that name something of the song, or a list of such.
const NAMES: [&str; 9] = [
    "track", "to", "clip", "with", "marker", "comment", "group", "tracks", "order",
];
/// An outbox row's.
const ROW_NAMES: [&str; 4] = ["track", "clip", "bounce", "into"];
/// How many moves are kept for the views and the ops still on their way from them.
const MOVES: usize = 64;
/// Ids that name nothing any more count up from here, far past any song's.
pub const GONE: u64 = 1 << 52;

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // a whole id, checked
fn id_of(v: &Value) -> Option<u64> {
    v.as_u64()
        .or_else(|| v.as_f64().filter(|f| f.fract() == 0.0 && *f >= 0.0).map(|f| f as u64))
}

/// The song's next id (one no room gives, from a hostile song, stays clear of `GONE`).
pub(super) fn next_of(song: &Value) -> u64 {
    let next = num(song, "next").and_then(|f| id_of(&f.into()));
    next.unwrap_or(1).min(GONE / 2)
}

/// The ids an op made that took the song from `before` to `after`.
pub(super) fn made(before: &Value, after: &Value) -> Range<u64> {
    let first = next_of(before);
    first..next_of(after).max(first)
}

fn renumber_one(v: &mut Value, map: &Renumber) {
    if let Some(new) = id_of(v).and_then(|id| map.get(&id)) {
        *v = (*new).into();
    }
}

fn renumber_fields(o: &mut Map<String, Value>, names: &[&str], map: &Renumber) {
    for (k, v) in o.iter_mut() {
        match v {
            Value::Array(ops) if k == "ops" => ops.iter_mut().for_each(|m| renumber(m, map)),
            _ if !names.contains(&k.as_str()) => {}
            Value::Array(ids) => ids.iter_mut().for_each(|v| renumber_one(v, map)),
            v => renumber_one(v, map),
        }
    }
}

/// An op with the ids it names moved along.
pub fn renumber(msg: &mut Value, map: &Renumber) {
    if let Some(o) = msg.as_object_mut() {
        renumber_fields(o, &NAMES, map);
    }
}

/// Whether op `msg` names an id `hit` picks.
fn names(msg: &Value, hit: &impl Fn(u64) -> bool) -> bool {
    let one = |v: &Value| id_of(v).is_some_and(hit);
    msg.as_object().is_some_and(|o| {
        o.iter().any(|(k, v)| match v {
            Value::Array(ops) if k == "ops" => ops.iter().any(|m| names(m, hit)),
            _ if !NAMES.contains(&k.as_str()) => false,
            Value::Array(ids) => ids.iter().any(one),
            v => one(v),
        })
    })
}

pub(super) fn renumber_edit(e: &mut Edit, map: &Renumber) {
    renumber_one(&mut e.track, map);
    renumber_one(&mut e.clip, map);
    e.part.iter_mut().for_each(|p| renumber_one(p, map));
    for m in [&mut e.before, &mut e.after].into_iter().flatten() {
        renumber_fields(m, &NAMES, map);
    }
}

pub(super) fn renumber_steps(o: &mut Open, map: &Renumber) {
    let edits = o.undo.iter_mut().chain(&mut o.redo).flat_map(|s| &mut s.edits);
    edits.for_each(|e| renumber_edit(e, map));
}

fn row_names(payload: &Value, hit: &impl Fn(u64) -> bool) -> bool {
    let one = |v: Option<&Value>| v.and_then(id_of).is_some_and(hit);
    ROW_NAMES.iter().any(|k| one(payload["msg"].get(*k))) || one(payload.get("into"))
}

/// Takes out of an upload what `dead` picks: it goes on a new track, over nothing.
fn unplace(payload: &mut Value, dead: &impl Fn(u64) -> bool) {
    let is_dead = |v: Option<&Value>| v.and_then(id_of).is_some_and(dead);
    if is_dead(payload.get("into")) {
        payload["into"] = Value::Null;
    }
    if is_dead(payload["msg"].get("track"))
        && let Some(m) = payload["msg"].as_object_mut()
    {
        m.remove("track");
        payload["into"] = Value::Null; // that region was on it
    }
}

/// Kept for the view, the newest `MOVES`.
fn moved(o: &mut Open, seq: u64, map: Renumber) {
    if o.moves.len() == MOVES {
        o.moves.remove(0);
    }
    o.moves.push((seq, map));
}

impl JamState {
    /// `id` is one of `song`'s that a waiting op of mine makes: a guess until the room answers.
    fn guessed(&self, song: &str, id: u64) -> bool {
        self.pending.iter().any(|p| p.song == song && p.makes.contains(&id))
    }

    pub(super) fn is_guess(&self, song: &str, id: &Value) -> bool {
        id_of(id).is_some_and(|id| self.guessed(song, id))
    }

    /// The waiting op at `i` names what an earlier one makes, so it waits for that one's answer.
    pub(super) fn waits_for_id(&self, i: usize) -> bool {
        let p = &self.pending[i];
        let earlier = || self.pending.iter().take(i).filter(|e| e.song == p.song);
        names(&p.msg, &|id| earlier().any(|e| e.makes.contains(&id)))
    }

    /// An outbox row that names what a waiting op makes.
    pub(super) fn row_waits(&self, r: &OutRow) -> bool {
        let song = str_of(&r.payload, "song").unwrap_or("");
        r.room == self.room && row_names(&r.payload, &|id| self.guessed(song, id))
    }

    /// An upload about to be queued that names a guess says so (`guess`): should the app quit or leave the room before
    /// the answer, that number is a friend's by then.
    pub(super) fn mark_guess(&self, song: &str, payload: &mut Value) {
        if row_names(payload, &|id| self.guessed(song, id)) {
            payload["guess"] = true.into();
        }
    }

    /// Joined: uploads that waited for an answer which never came (the app quit, or left the room) go on a new track.
    pub(super) fn forget_guesses(&mut self) {
        let rows = self.db.0.as_ref().map(JamDb::outbox);
        for mut r in self.db_ok(rows).unwrap_or_default() {
            if r.room != self.room || r.payload["guess"] != true || self.row_waits(&r) {
                continue;
            }
            unplace(&mut r.payload, &|_| true);
            self.keep_row(r);
        }
    }

    /// `r` as it is now, its mark off once it names no guess.
    fn keep_row(&mut self, mut r: OutRow) {
        if !self.row_waits(&r)
            && let Some(p) = r.payload.as_object_mut()
        {
            p.remove("guess");
        }
        let d = self.db.0.as_ref().map(|d| d.set_out(r.id, &r.payload, r.next_at));
        self.db_ok(d);
    }

    /// The room's `song` came (`acked`: the ids my op it answers had guessed): that op's are the last it gave out, and
    /// the ops still waiting get the ones after.
    pub(super) fn settle(&mut self, song: &Value, acked: Option<Range<u64>>) {
        let id = str_of(song, "id").unwrap_or("").to_owned();
        let mut next = next_of(song);
        let mut map = Renumber::new();
        let made = acked.as_ref().is_some_and(|r| !r.is_empty());
        if let Some(old) = acked {
            let first = next.saturating_sub(old.end - old.start);
            map.extend(old.zip(first..));
        }
        for p in self.pending.iter_mut().filter(|p| p.song == id) {
            let new = next..next + (p.makes.end - p.makes.start);
            map.extend(p.makes.clone().zip(new.clone()));
            next = new.end;
            p.makes = new;
        }
        map.retain(|a, b| a != b);
        if made || !map.is_empty() {
            self.renumber_rows(&id, &map);
        }
        if map.is_empty() {
            return;
        }
        for p in self.pending.iter_mut().filter(|p| p.song == id) {
            renumber(&mut p.msg, &map);
        }
        self.move_seq += 1;
        let seq = self.move_seq;
        if let Some(o) = self.open.as_mut().filter(|o| o.id == id) {
            renumber_steps(o, &map);
            o.dry.iter_mut().for_each(|v| renumber_one(v, &map));
            o.unbounced = o.unbounced.iter().map(|i| *map.get(i).unwrap_or(i)).collect();
            moved(o, seq, map);
        }
    }

    /// An op from a view that last saw move `seen`: its ids as they are now.
    pub(super) fn caught_up(&self, op: &mut Value) {
        let seen = op.as_object_mut().and_then(|o| o.remove("seen"));
        let (Some(seen), Some(o)) = (seen.as_ref().and_then(Value::as_u64), &self.open) else {
            return;
        };
        for (_, map) in o.moves.iter().filter(|m| m.0 > seen) {
            renumber(op, map);
        }
    }

    fn rows_of(&mut self, song: &str) -> Vec<OutRow> {
        let rows = self.db.0.as_ref().map(JamDb::outbox);
        let mut rows = self.db_ok(rows).unwrap_or_default();
        rows.retain(|r| r.room == self.room && str_of(&r.payload, "song") == Some(song));
        rows
    }

    /// The uploads' ids moved along, and their marks off where the room has answered.
    fn renumber_rows(&mut self, song: &str, map: &Renumber) {
        for mut r in self.rows_of(song) {
            if r.payload["guess"] != true && !row_names(&r.payload, &|id| map.contains_key(&id)) {
                continue;
            }
            if let Some(p) = r.payload.as_object_mut() {
                renumber_fields(p, &["into"], map);
                if let Some(m) = p.get_mut("msg").and_then(Value::as_object_mut) {
                    renumber_fields(m, &ROW_NAMES, map);
                }
            }
            self.keep_row(r);
        }
    }

    /// The op that made `ids` of `song` never will (refused, dropped, taken back, or lost with the connection): what
    /// waits on them goes too.
    pub(super) fn drop_made(&mut self, song: &str, ids: Range<u64>) {
        let mut open = self.open.take();
        self.unmake(open.as_mut(), song, ids);
        self.open = open;
    }

    /// [`Self::drop_made`] with the open song out of `self`.
    pub(super) fn unmake(&mut self, open: Option<&mut Open>, song: &str, ids: Range<u64>) {
        if ids.is_empty() {
            return;
        }
        let mut dead: BTreeSet<u64> = ids.collect();
        let mut reqs = Vec::new();
        self.pending.retain(|p| {
            let gone = p.song == song && !p.sent && names(&p.msg, &|id| dead.contains(&id));
            if gone {
                dead.extend(p.makes.clone());
                reqs.push(p.req);
            }
            !gone
        });
        if let Some(o) = open.filter(|o| o.id == song) {
            // the edits that waited on it never happened; an undo entry that can make it again keeps an id of its own
            for steps in [&mut o.undo, &mut o.redo] {
                steps.retain(|s| !s.reqs.iter().any(|r| reqs.contains(r)));
            }
            let map: Renumber = dead.iter().copied().zip(GONE + self.gone..).collect();
            self.gone += map.len() as u64;
            renumber_steps(o, &map);
            o.dry.retain(|v| id_of(v).is_none_or(|id| !dead.contains(&id)));
            o.unbounced.retain(|id| !dead.contains(id));
            self.move_seq += 1;
            moved(o, self.move_seq, map);
        }
        // a take or a file for it is never lost: it goes on a new track; what was rendered of a region has no place
        for mut r in self.rows_of(song) {
            if !row_names(&r.payload, &|id| dead.contains(&id)) {
                continue;
            }
            let msg = &r.payload["msg"];
            let rendered = ["bounce", "into", "clip"].iter().any(|k| msg.get(*k).is_some());
            if rendered {
                let d = self.db.0.as_ref().map(|d| d.drop_out(r.id));
                self.db_ok(d);
            } else {
                unplace(&mut r.payload, &|id| dead.contains(&id));
                self.keep_row(r);
            }
        }
    }
}
