//! My edits: applied at once through the rules, queued for the room, coalesced, and undone.

use std::ops::Range;

use serde_json::{Map, Value, json};

use crate::jam::edit::{Dir, Edit, EditKind, Whole, clip_edit, edit_step, group_edits, make_edit, step_sent};

use crate::jam::js::{deep_eq, get, has, list, nan, same, str_of};

use crate::jam::rules::{Caps, Me, Opts, clips_of, error_of, jam_batch, jam_change};

use super::ids::{Renumber, made as made_by, renumber_edit, renumber_steps};
use super::{BATCH_MAX, COALESCE, JamState, Open, Pending, Step, UNDO_MAX};

pub(super) fn frame_of(msg: &Value, song: &str, req: u32) -> Value {
    let mut f = Map::new();
    f.insert("t".into(), json!("jam"));
    if let Some(o) = msg.as_object() {
        f.extend(o.clone());
    }
    f.insert("song".into(), json!(song));
    f.insert("req".into(), json!(req));
    Value::Object(f)
}

fn op_of(msg: &Value) -> &str {
    str_of(msg, "do").unwrap_or("")
}

/// A group's volume move (#672): its tracks' gains, each op naming the group.
fn gain_move(msg: &Value) -> Option<Vec<(&Value, &Value)>> {
    let ops = match op_of(msg) {
        "batch" => list(msg, "ops"),
        _ => std::slice::from_ref(msg),
    };
    ops.iter()
        .map(|o| {
            let gain = op_of(o) == "track" && has(o, "gain");
            get(o, "group").filter(|_| gain).zip(get(o, "track"))
        })
        .collect()
}

/// The later queued op replaces the earlier: the same target and the same plain fields (a `clip` with `start` alone is
/// a move, with `in`/`length` a window edit: merged, one would mean the other).
fn coalesces(a: &Value, b: &Value) -> bool {
    // a group's fader still moving: the later volumes replace the earlier
    if op_of(a) == "batch" && op_of(b) == "batch" {
        return gain_move(a).is_some_and(|x| gain_move(b) == Some(x));
    }
    let (Some(a), Some(b)) = (a.as_object(), b.as_object()) else {
        return false;
    };
    let target = ["do", "track", "clip", "marker"];
    let fields = |o: &Map<String, Value>| -> Vec<String> {
        o.keys().filter(|k| !target.contains(&k.as_str())).cloned().collect()
    };
    let (fa, fb) = (fields(a), fields(b));
    matches!(a.get("do").and_then(Value::as_str), Some("clip" | "track" | "edit"))
        && target.iter().all(|k| a.get(*k) == b.get(*k))
        && fa.iter().chain(&fb).all(|k| COALESCE.contains(&k.as_str()))
        && fa.len() == fb.len()
        && fa.iter().all(|k| fb.contains(k))
}

/// The same song but for what the room's clock and the member decide (times, `mine`): an older room's ack of my op is
/// the op's own change, not just any song from me (my take landing is one too).
pub(super) fn same_change(a: &Value, b: &Value) -> bool {
    fn strip(v: &Value) -> Value {
        match v {
            Value::Object(o) => Value::Object(
                o.iter()
                    .filter(|(k, _)| !matches!(k.as_str(), "ts" | "changed" | "since" | "mine"))
                    .map(|(k, v)| (k.clone(), strip(v)))
                    .collect(),
            ),
            Value::Array(a) => Value::Array(a.iter().map(strip).collect()),
            v => v.clone(),
        }
    }
    deep_eq(&strip(a), &strip(b))
}

/// What a song's `mine` lists (rules.ts jamSongFor): the song, its tracks, clips and notes by id, take folders' takes by
/// file.
fn own_ids(song: &Value) -> impl Iterator<Item = &Value> {
    let lanes = clips_of(song)
        .flat_map(|c| list(c, "lanes"))
        .filter_map(|l| get(l, "blob"));
    let ids = std::iter::once(song)
        .chain(list(song, "tracks"))
        .chain(clips_of(song))
        .chain(list(song, "comments"))
        .filter_map(|x| get(x, "id"));
    ids.chain(lanes)
}

/// The room refused op `req` (or it was dropped): the steps that made it never happened (an undo's goes back to undo).
pub(super) fn forget(o: &mut Open, req: u32) {
    o.undo.retain(|s| !s.reqs.contains(&req));
    let (back, keep): (Vec<Step>, Vec<Step>) = std::mem::take(&mut o.redo)
        .into_iter()
        .partition(|s| s.reqs.contains(&req));
    o.redo = keep;
    o.undo.extend(back);
}

/// One track moved to another place: which, from where, to where.
fn order_edit(shown: &Value, msg: &Value) -> Option<Edit> {
    let old: Vec<&Value> = list(shown, "tracks").iter().filter_map(|t| get(t, "id")).collect();
    let new: Vec<&Value> = list(msg, "tracks").iter().collect();
    let i = old.iter().zip(&new).position(|(a, b)| !same(Some(a), Some(b)))?;
    let without = |v: &[&Value], id: &Value| -> Vec<Value> {
        v.iter()
            .filter(|x| !same(Some(x), Some(id)))
            .map(|x| (*x).clone())
            .collect()
    };
    let id = if without(&old, old[i]) == without(&new, old[i]) {
        old[i]
    } else {
        new[i]
    };
    let at = |v: &[&Value]| {
        let i = v.iter().position(|x| same(Some(x), Some(id)))?;
        Some(Map::from_iter([("at".to_owned(), json!(i))]))
    };
    Some(Edit {
        kind: EditKind::Order,
        track: id.clone(),
        clip: Value::Null,
        before: Some(at(&old)?),
        after: Some(at(&new)?),
        at: None,
        whole: None,
        part: None,
    })
}

/// One fader drag is one undo step: volumes of the same tracks under a second after the last join it.
fn merged(top: &mut Step, edits: &[Edit], reqs: &[u32]) -> bool {
    let same_drag = top.edits.len() == edits.len()
        && top.edits.iter().zip(edits).all(|(a, b)| {
            a.kind == EditKind::Gain
                && b.kind == EditKind::Gain
                && a.track == b.track
                && b.at.unwrap_or(0.0) - a.at.unwrap_or(0.0) < 1000.0
        });
    if same_drag {
        for (a, b) in top.edits.iter_mut().zip(edits) {
            a.after.clone_from(&b.after);
            a.at = b.at;
        }
        top.reqs.extend(reqs.iter().copied());
        top.reqs.dedup();
    }
    same_drag
}

/// Only a group's volume move is undone; one track's own fader isn't.
fn gain_edit(shown: &Value, msg: &Value) -> Option<Edit> {
    gain_move(msg)?;
    let track = get(msg, "track")?;
    let t = list(shown, "tracks").iter().find(|t| same(get(t, "id"), Some(track)))?;
    let gain = |v: Value| Some(Map::from_iter([("gain".to_owned(), v)]));
    Some(Edit {
        kind: EditKind::Gain,
        track: track.clone(),
        clip: Value::Null,
        before: gain(get(t, "gain").cloned().unwrap_or(json!(1))),
        after: gain(get(msg, "gain").cloned()?),
        at: None,
        whole: None,
        part: None,
    })
}

/// A step that puts a whole note list back says which version it saw (`ifv`), so the room refuses it when another's
/// change is still on its way here (#676).
fn on_these_notes(shown: &Value, mut m: Value) -> Value {
    let v = (m.get("notes").is_some())
        .then(|| clips_of(shown).find(|c| same(get(c, "id"), m.get("clip"))))
        .flatten()
        .and_then(|c| get(c, "v").cloned());
    if let (Some(v), Some(o)) = (v, m.as_object_mut()) {
        o.insert("ifv".to_owned(), v);
    }
    m
}

/// The undo entry for an op the user made, from the song as shown (clip edits, splits and joins: today's undo); `id`: of
/// the region it makes, if any.
fn edit_of(shown: &Value, msg: &Value, id: u64) -> Option<Edit> {
    if op_of(msg) == "order" {
        return order_edit(shown, msg);
    }
    let track = get(msg, "track")?;
    if op_of(msg) == "track" {
        return gain_edit(shown, msg);
    }
    if op_of(msg) == "midi" {
        // a .mid import's regions, each on a new track, aren't undone
        return Some(make_edit(track, id.into(), msg));
    }
    let clips = list(shown, "tracks")
        .iter()
        .find(|t| same(get(t, "id"), Some(track)))
        .map(|t| list(t, "clips"))?;
    let c = clips.iter().find(|c| same(get(c, "id"), get(msg, "clip")))?;
    let whole = |a: &Value, len: f64| Whole {
        start: nan(a, "start"),
        length: len,
    };
    match op_of(msg) {
        "clip" if has(msg, "to") && !same(get(msg, "to"), Some(track)) => {
            // across tracks: the start goes along (the only other field the app sends with it)
            let start = |v: &Value| {
                Some(Map::from_iter([(
                    "start".to_owned(),
                    get(v, "start").cloned().unwrap_or(json!(0)),
                )]))
            };
            Some(Edit {
                kind: EditKind::Move,
                track: track.clone(),
                clip: c["id"].clone(),
                before: start(c),
                after: start(msg),
                at: None,
                whole: None,
                part: get(msg, "to").cloned(),
            })
        }
        "copy" => {
            let dest = get(msg, "to").unwrap_or(track);
            Some(Edit {
                kind: EditKind::Copy,
                track: dest.clone(),
                clip: id.into(),
                before: Some(Map::from_iter([
                    ("track".to_owned(), track.clone()),
                    ("clip".to_owned(), c["id"].clone()),
                    ("blob".to_owned(), get(c, "blob").cloned().unwrap_or(Value::Null)),
                ])),
                after: None,
                at: get(msg, "start").and_then(Value::as_f64),
                whole: None,
                part: None,
            })
        }
        "clip" => {
            let mut change = msg.as_object()?.clone();
            for k in ["do", "song", "track", "clip", "req", "ifv"] {
                change.remove(k);
            }
            Some(clip_edit(track, c, &change, None))
        }
        "split" => Some(Edit {
            kind: EditKind::Split,
            track: track.clone(),
            clip: c["id"].clone(),
            before: None,
            after: None,
            at: get(msg, "at").and_then(Value::as_f64),
            whole: Some(whole(c, nan(c, "length"))),
            part: None,
        }),
        "join" => {
            let other = clips.iter().find(|x| same(get(x, "id"), get(msg, "with")))?;
            let (a, b) = if nan(c, "start") < nan(other, "start") {
                (c, other)
            } else {
                (other, c)
            };
            Some(Edit {
                kind: EditKind::Join,
                track: track.clone(),
                clip: a["id"].clone(),
                before: None,
                after: None,
                at: Some(nan(b, "start")),
                whole: Some(whole(a, nan(a, "length") + nan(b, "length"))),
                part: Some(b["id"].clone()),
            })
        }
        _ => None,
    }
}

/// The song after some ops, and the ids each made.
type Folded = (Value, Vec<Range<u64>>);

impl JamState {
    /// Online with the room's own copy of the song.
    fn can_edit(&self) -> bool {
        self.online && self.open.as_ref().is_some_and(|o| o.fresh)
    }

    /// Me as the room sees me: what I made is the song's `mine`, and what my pending ops made (`made`).
    fn me_for(&self, song: &Value, made: &[Value]) -> Me {
        Me {
            id: self
                .me
                .as_ref()
                .and_then(|m| serde_json::to_value(m).ok())
                .unwrap_or(Value::Null),
            name: self.name.clone(),
            admin: self.admin,
            by_key: None,
            by_keys: Vec::new(),
            mine: Some(list(song, "mine").iter().chain(made).cloned().collect()),
        }
    }

    fn opts(&self, now: u64) -> Opts {
        #[allow(clippy::cast_precision_loss)] // ms since 1970 fit an f64 exactly
        Opts {
            now: now as f64,
            locks: self.locks.clone(),
            caps: Caps::default(),
            uuid: String::new(),
        }
    }

    /// `msg` on `song` as the room will make it: the new song, or the room's words.
    pub(super) fn apply(&self, song: &Value, msg: &Value, now: u64, made: &[Value]) -> Result<Value, String> {
        let msg = {
            let mut m = msg.clone();
            if let Some(o) = m.as_object_mut() {
                o.insert("song".into(), song["id"].clone());
            }
            m
        };
        let me = self.me_for(song, made);
        let r = if op_of(&msg) == "batch" {
            jam_batch(std::slice::from_ref(song), &msg, &me, &self.opts(now))
        } else {
            jam_change(std::slice::from_ref(song), &msg, &me, &self.opts(now))
        };
        if let Some(e) = error_of(&r) {
            return Err(e.to_owned());
        }
        r.get("song")
            .cloned()
            .ok_or_else(|| "That change can't be shown.".to_owned())
    }

    /// `apply` of one of my ops, adding what it made to `made`.
    pub(super) fn apply_mine(
        &self,
        song: &Value,
        msg: &Value,
        now: u64,
        made: &mut Vec<Value>,
    ) -> Result<Value, String> {
        let after = self.apply(song, msg, now, made)?;
        let had: std::collections::HashSet<String> = own_ids(song).map(Value::to_string).collect();
        made.extend(own_ids(&after).filter(|v| !had.contains(&v.to_string())).cloned());
        Ok(after)
    }

    /// Bodies applied in turn, as the room will: the song after them, and the ids each makes.
    fn fold(&self, song: &Value, msgs: &[Value], now: u64, made: &mut Vec<Value>) -> Result<Folded, String> {
        let mut s = song.clone();
        let mut ids = Vec::new();
        for m in msgs {
            let after = self.apply_mine(&s, m, now, made)?;
            ids.push(made_by(&s, &after));
            s = after;
        }
        Ok((s, ids))
    }

    /// The ids each of `ops` makes, sent as `whole` (which makes `ids`).
    fn ids_each(&self, song: &Value, ops: &[Value], whole: &[Value], ids: &[Range<u64>], now: u64) -> Vec<Range<u64>> {
        if whole.len() == ops.len() {
            return ids.to_vec();
        }
        let none = || vec![0..0; ops.len()];
        if ids.iter().all(Range::is_empty) {
            return none(); // a big song isn't applied again for nothing
        }
        self.fold(song, ops, now, &mut Vec::new())
            .map_or_else(|_| none(), |f| f.1)
    }

    /// The user's edits: undo entries made, checked on what's shown, queued (one batch when the room has batches).
    pub(super) fn edit(&mut self, ops: &[Value], now: u64) {
        if ops.is_empty() {
            return;
        }
        if !self.can_edit() {
            self.status = Some("Offline: edits wait for the room.".into());
            return;
        }
        let Some((id, shown, mut made)) = self
            .open
            .as_ref()
            .and_then(|o| Some((o.id.clone(), o.shown.clone()?, o.made.clone())))
        else {
            return;
        };
        // an op from a question asked in another song is refused: track and region ids count from 1 in every song
        if ops
            .iter()
            .any(|o| o.get("song").is_some_and(|s| s.as_str() != Some(&id)))
        {
            self.status = Some("That was asked about another song: nothing changed.".into());
            return;
        }
        let ops: Vec<Value> = ops
            .iter()
            .cloned()
            .map(|mut o| {
                self.caught_up(&mut o);
                if let Some(m) = o.as_object_mut() {
                    m.remove("song");
                }
                o
            })
            .collect();
        let ops = ops.as_slice();
        // refused here as the room would: nothing queued, its words shown
        let whole = self.group(ops.to_vec());
        let (after, ids) = match self.fold(&shown, &whole, now, &mut made) {
            Ok(a) => a,
            Err(e) => {
                self.status = Some(e);
                return;
            }
        };
        let mut edits: Vec<Edit> = if ops.iter().any(|o| op_of(o) == "group") {
            group_edits(&shown, &after)
        } else {
            (ops.iter().zip(self.ids_each(&shown, ops, &whole, &ids, now)))
                .filter_map(|(m, ids)| edit_of(&shown, m, ids.start))
                .collect()
        };
        #[allow(clippy::cast_precision_loss)] // ms since 1970 fit an f64 exactly
        for e in edits.iter_mut().filter(|e| e.kind == EditKind::Gain) {
            e.at = Some(now as f64);
        }
        let reqs = self.queue(whole.into_iter().zip(ids), &id);
        if let Some(o) = &mut self.open {
            if !edits.is_empty() && !o.undo.last_mut().is_some_and(|top| merged(top, &edits, &reqs)) {
                o.undo.push(Step { edits, reqs });
                if o.undo.len() > UNDO_MAX {
                    o.undo.remove(0);
                }
            }
            o.redo.clear();
            o.dirty = true;
        }
        self.status = None;
    }

    /// Ops as frames' bodies: one batch (≤ 16 a batch) where the room has them, else one by one.
    fn group(&self, ops: Vec<Value>) -> Vec<Value> {
        if ops.len() < 2 || !self.req_ok {
            return ops;
        }
        ops.chunks(BATCH_MAX)
            .map(|c| json!({ "do": "batch", "ops": c }))
            .collect()
    }

    /// Queues bodies (with the ids each makes) for `song` behind the pending ones (an unsent op on the same target and fields takes the new one's
    /// place), and gives their reqs.
    fn queue(&mut self, bodies: impl IntoIterator<Item = (Value, Range<u64>)>, song: &str) -> Vec<u32> {
        let mut reqs = Vec::new();
        for (msg, makes) in bodies {
            match self.pending.back_mut() {
                Some(last) if !last.sent && last.song == song && coalesces(&last.msg, &msg) => {
                    last.msg = msg;
                    reqs.push(last.req);
                }
                _ => {
                    self.req = self.req.wrapping_add(1).max(1);
                    self.pending.push_back(Pending {
                        song: song.to_owned(),
                        msg,
                        req: self.req,
                        sent: false,
                        makes,
                    });
                    reqs.push(self.req);
                }
            }
        }
        reqs
    }

    pub(super) fn step(&mut self, dir: Dir, now: u64) {
        if !self.can_edit() {
            self.status = Some("Offline: edits wait for the room.".into());
            return;
        }
        let Some(o) = &mut self.open else { return };
        let Some(mut s) = (if dir == Dir::Undo { o.undo.pop() } else { o.redo.pop() }) else {
            return;
        };
        // not sent yet, and no other step's (a coalesced op holds several): just take it back
        let shared = o
            .undo
            .iter()
            .chain(&o.redo)
            .any(|t| t.reqs.iter().any(|r| s.reqs.contains(r)));
        let unsent = |r: &u32| self.pending.iter().any(|p| p.req == *r && !p.sent);
        if dir == Dir::Undo && !shared && !s.reqs.is_empty() && s.reqs.iter().all(unsent) {
            let (back, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut self.pending)
                .into_iter()
                .partition(|p| s.reqs.contains(&p.req));
            self.pending = keep.into();
            o.redo.push(s);
            o.dirty = true;
            for p in back {
                self.drop_made(&p.song, p.makes);
            }
            return;
        }
        let (Some(shown), id, mut made) = (o.shown.clone(), o.id.clone(), o.made.clone()) else {
            return;
        };
        let msgs: Option<Vec<Value>> = (s.edits.iter())
            .map(|e| edit_step(&shown, e, dir).map(|m| on_these_notes(&shown, m)))
            .collect();
        let Some(msgs) = msgs else {
            self.status = Some("Someone changed that take since: nothing to undo there.".into());
            return;
        };
        // each with the edit it is of
        let mut bodies: Vec<(usize, Value)> = msgs.iter().cloned().enumerate().collect();
        for (_, m) in &mut bodies {
            if let Some(x) = m.as_object_mut() {
                x.remove("song");
            }
        }
        // groups that go, then those that come back, then the tracks' order
        bodies.sort_by_key(|(_, m)| match op_of(m) {
            "group" if m.get("tracks").and_then(Value::as_array).is_some_and(Vec::is_empty) => 0,
            "order" => 2,
            _ => 1,
        });
        let (of, bodies): (Vec<usize>, Vec<Value>) = bodies.into_iter().unzip();
        let whole = self.group(bodies.clone());
        let ids = match self.fold(&shown, &whole, now, &mut made) {
            Ok((_, ids)) => ids,
            Err(e) => {
                // refused here (a friend's record lock, say): the step stays, to try once that's over
                self.status = Some(e);
                if let Some(o) = &mut self.open {
                    if dir == Dir::Undo {
                        o.undo.push(s);
                    } else {
                        o.redo.push(s);
                    }
                }
                return;
            }
        };
        // what a step makes again has a new id: every entry naming the old one names it
        let mut again = Renumber::new();
        for (i, made) in of.into_iter().zip(self.ids_each(&shown, &bodies, &whole, &ids, now)) {
            let old = step_sent(&mut s.edits[i], &msgs[i]).and_then(|r| r.part.as_u64());
            again.extend(old.filter(|_| !made.is_empty()).map(|old| (old, made.start)));
        }
        s.edits.iter_mut().for_each(|e| renumber_edit(e, &again));
        s.reqs = self.queue(whole.into_iter().zip(ids), &id);
        if let Some(o) = &mut self.open {
            renumber_steps(o, &again);
            o.dirty = true;
            if dir == Dir::Undo {
                o.redo.push(s);
            } else {
                o.undo.push(s);
            }
        }
    }
}
