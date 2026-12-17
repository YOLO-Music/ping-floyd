//! `JamState`: the jam room as the one Store holds it (ADR-025; jam-next.md §1.2). Edits are today's ops, shown at once
//! through the ported rules on `confirmed ⊕ pending`, sent one at a time (2–3 once the room echoes `req`), coalesced
//! while they wait, and rebased on every `jamSong`. The room stays the authority: a refusal drops the op with its words.
//!
//! It does no I/O: each call returns `Effects` (frames to send, events for the app), and `wake_at` says when it wants
//! `tick` again. The Store forwards them.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;

use pf_proto::{JamListItem, Member, MemberId};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::db::{DbError, JamDb};
use super::edit::{Dir, Edit, EditKind, PartRef, Whole, clip_edit, edit_step, remap_part, step_sent};
use super::engine::{EngineCmd, TrackPlan, patch, plan};
use super::files::{Prefetch, cache_file};
use super::js::{get, list, nan, same, str_of};
use super::news::{self, News};
use super::pass::{FileRef, Pass};
use super::rules::{Caps, Lock, Me, Opts, error_of, jam_batch, jam_change};
use super::storage::{self, Unused};
use super::take::Sidecar;
use super::vm::{JamVm, Layout, LockVm, SongRowVm, SongVm};

mod transfer;

/// The room's edit ration (rules.ts `LIMITS.jamEdit`): 20 per 10 s.
const RATION: usize = 20;
const RATION_MS: u64 = 10_000;
/// Ops in flight at once: 1 until the room echoes `req` (an older room's acks are only "a song from me came").
const PIPELINE: usize = 3;
/// A batch's most ops (the room's).
const BATCH_MAX: usize = 16;
const UNDO_MAX: usize = 100;
/// Fields a queued `clip` (or `track`, `edit`) op may take over from the one queued before it: plain values, where the
/// later wins.
const COALESCE: [&str; 13] = [
    "start", "in", "length", "gain", "fadeIn", "fadeOut", "pan", "mute", "stereo", "color", "name", "bpm", "beats",
];

/// What the UI asks of the jam room.
#[derive(Debug, Clone, PartialEq)]
pub enum JamCmd {
    /// Where the jam room keeps its files (`None`: nothing on disk, as on the web), and the layout the app kept.
    Init {
        dir: Option<PathBuf>,
        layout: Layout,
    },
    Open(String),
    Close,
    New {
        name: Option<String>,
        bpm: Option<f64>,
        beats: Option<u32>,
    },
    Dup(String),
    Delete(String),
    /// One edit on the open song: today's op without `t` and `song` (`{do:'clip', track, clip, start}`).
    Op(Value),
    /// Several, all or none (one batch where the room has it).
    Ops(Vec<Value>),
    Undo,
    Redo,
    /// The record lock: always with its tracks (none: only new ones), and the takes it records.
    Lock {
        tracks: Vec<Value>,
        takes: u32,
    },
    Unlock,
    Layout(Layout),
    /// "Free up space": delete the ticked takes, as one change.
    FreeUp(Vec<Unused>),
    /// A region with a news tag was played over or selected: its tag goes.
    Seen {
        clip: Value,
    },
    /// A take is armed: its sidecar is its truth from now on (jam-next.md §2.1).
    TakeArmed(Sidecar),
    /// The engine closed a take's file with these passes: it goes to the outbox.
    TakeDone {
        id: String,
        passes: Vec<Pass>,
    },
    /// The app's upload of an outbox entry ended: the blob (or the Drive file's id), or the room's or network's words.
    Uploaded {
        out: i64,
        result: Result<String, String>,
    },
    /// A download ended.
    Fetched {
        blob: String,
        ok: bool,
    },
    /// A file onto the open song (a new track named `name`, or onto `track`), `length` samples at `start`: it goes up
    /// through the outbox (offline too), and into the cache once it lands. The app has checked it's audio.
    Import {
        path: PathBuf,
        ext: String,
        name: String,
        start: f64,
        length: f64,
        track: Option<Value>,
    },
}

/// What the app does for the jam room.
#[derive(Debug, Clone, PartialEq)]
pub enum JamEvent {
    Engine(EngineCmd),
    /// Keep this for the user (`JamCmd::Init` gives it back).
    Layout(Layout),
    /// A song we made was opened.
    Opened(String),
    /// POST `size` bytes of `path` to the room's `jam/<ticket>` (with `drive`: PUT them to that Drive session), then
    /// say `JamCmd::Uploaded`.
    Upload {
        out: i64,
        ticket: String,
        drive: Option<String>,
        path: PathBuf,
        size: u64,
    },
    /// GET the room's `jam/blob/<blob>` into `part`, rename it to `to`, then say `JamCmd::Fetched`.
    Fetch {
        file: FileRef,
        part: PathBuf,
        to: PathBuf,
    },
}

/// What a call asks the Store to do.
#[derive(Debug, Default, PartialEq)]
pub struct Effects {
    pub send: Vec<Value>,
    pub events: Vec<JamEvent>,
}

#[derive(Debug, Clone)]
struct Pending {
    /// The frame without `t` and `req`.
    msg: Value,
    req: u32,
    sent: bool,
}

/// One undo step: its edits, and the ops it queued (an unsent one is cancelled locally on undo).
#[derive(Debug, Clone)]
struct Step {
    edits: Vec<Edit>,
    reqs: Vec<u32>,
}

#[derive(Debug, Default)]
struct Open {
    id: String,
    /// The room's song as it last came (with its `mine`).
    confirmed: Option<Value>,
    /// `confirmed` with the pending ops applied.
    shown: Option<Arc<Value>>,
    pending: VecDeque<Pending>,
    undo: Vec<Step>,
    redo: Vec<Step>,
    /// Splits sent by undo/redo whose new part's id the room gives.
    parts: Vec<PartRef>,
    /// The song as you last closed it (what's new is against it).
    seen: Option<Value>,
    news: News,
    /// What the engine has.
    plan: Option<Vec<TrackPlan>>,
    /// `confirmed` came from the room since we (re)joined; else it's this device's copy and edits wait.
    fresh: bool,
}

/// The jam db (a connection has no Debug).
#[derive(Default)]
struct Db(Option<JamDb>);

impl std::fmt::Debug for Db {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.0.is_some() { "Db(open)" } else { "Db(none)" })
    }
}

#[derive(Debug, Default)]
pub struct JamState {
    me: Option<MemberId>,
    name: String,
    admin: bool,
    online: bool,
    list: Vec<JamListItem>,
    open: Option<Open>,
    locks: Vec<Lock>,
    req: u32,
    /// The room echoes `req`: exact acks, a few ops in flight, and batches.
    req_ok: bool,
    sent_at: VecDeque<u64>,
    status: Option<String>,
    layout: Layout,
    vm: JamVm,
    /// The room's address: the db's key.
    room: String,
    db: Db,
    /// The jam folder (native): the cache, the takes.
    dir: Option<PathBuf>,
    /// Songs kept on this device, and when each was changed as you last closed it.
    kept: BTreeMap<String, Option<f64>>,
    /// Blobs in the cache.
    have: BTreeSet<String>,
    prefetch: Prefetch,
    up: Option<transfer::Up>,
    /// Outbox entries the room won't take as they are, with its words.
    stuck: BTreeMap<i64, String>,
    retry_at: Option<u64>,
}

#[derive(Deserialize)]
struct Head<'a> {
    #[serde(borrow)]
    t: &'a str,
}

fn frame_of(msg: &Value, song: &str, req: u32) -> Value {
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

/// The later queued op replaces the earlier: the same target, plain fields only, and every field the earlier set.
fn coalesces(a: &Value, b: &Value) -> bool {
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
        && fa.iter().all(|k| fb.contains(k))
}

impl JamState {
    pub fn vm(&self) -> &JamVm {
        &self.vm
    }

    /// When `tick` is next wanted (ms on the Store's clock): the ration's window opening again.
    pub fn wake_at(&self) -> Option<u64> {
        let waiting = self.open.as_ref().is_some_and(|o| o.pending.iter().any(|p| !p.sent));
        let ration =
            (waiting && self.sent_at.len() >= RATION).then(|| self.sent_at.front().map_or(0, |t| t + RATION_MS));
        let retry = self.retry_at.filter(|_| self.online && self.up.is_none());
        ration.into_iter().chain(retry).min()
    }

    pub fn tick(&mut self, now: u64) -> Effects {
        let mut fx = Effects::default();
        self.pump(now, &mut fx);
        self.pump_out(now, &mut fx);
        self.paint();
        fx
    }

    // ---- the room ----

    /// A welcome (a first join or a reconnect): who we are, the list, and the open song again.
    pub fn welcome(&mut self, me: MemberId, name: &str, room: &str, jams: Vec<JamListItem>, now: u64) -> Effects {
        let mut fx = Effects::default();
        if self.room != room {
            room.clone_into(&mut self.room);
            self.load_kept();
            self.evict_cache();
        }
        // an upload asked for before the drop: its answer is lost, so it's asked again
        self.up = None;
        self.me = Some(me);
        name.clone_into(&mut self.name);
        self.list = jams;
        self.online = true;
        if let Some(o) = &mut self.open {
            // an op sent before the drop may or may not have landed: the song that comes says which; never sent twice
            let lost = o.pending.iter().filter(|p| p.sent).count();
            o.pending.retain(|p| !p.sent);
            if lost > 0 {
                self.status = Some("Reconnected: check your last edit.".into());
            }
            o.fresh = false;
            fx.send.push(json!({ "t": "jam", "do": "open", "song": o.id }));
        }
        self.refresh(now, &mut fx);
        fx
    }

    /// The socket closed: the open song stays, read-only.
    pub fn offline(&mut self) {
        self.online = false;
        self.paint();
    }

    /// Left the room: nothing carries over.
    pub fn reset(&mut self) {
        let (db, dir, have) = (
            std::mem::take(&mut self.db),
            self.dir.take(),
            std::mem::take(&mut self.have),
        );
        *self = Self {
            layout: self.layout.clone(),
            db,
            dir,
            have,
            ..Self::default()
        };
        self.paint();
    }

    pub fn list(&mut self, jams: Vec<JamListItem>) {
        self.list = jams;
        self.paint();
    }

    /// The roster: whose record locks hold what, and whether we're an admin.
    pub fn roster(&mut self, members: &[Member], now: u64) -> Effects {
        self.locks = members
            .iter()
            .filter_map(|m| {
                Some(Lock {
                    id: serde_json::to_value(&m.id).ok()?,
                    name: m.name.clone(),
                    song: serde_json::to_value(m.rec.as_ref()?).ok()?,
                    tracks: m
                        .rec_tracks
                        .as_ref()
                        .and_then(|t| serde_json::to_value(t).ok()?.as_array().cloned()),
                    takes: 0.0,
                })
            })
            .collect();
        self.admin = members.iter().any(|m| Some(&m.id) == self.me.as_ref() && m.admin);
        let mut fx = Effects::default();
        self.refresh(now, &mut fx);
        fx
    }

    /// A frame from the room; jam ones are ours (`jamSong`, a `notice` answering our `req`). Others: nothing.
    pub fn frame(&mut self, text: &str, now: u64) -> Effects {
        let mut fx = Effects::default();
        let Ok(head) = serde_json::from_str::<Head>(text) else {
            return fx;
        };
        if !matches!(head.t, "jamSong" | "notice" | "jamTicket") {
            return fx;
        }
        let Ok(v) = serde_json::from_str::<Value>(text) else {
            return fx;
        };
        let req = get(&v, "req")
            .and_then(Value::as_u64)
            .and_then(|r| u32::try_from(r).ok());
        if head.t == "jamTicket" {
            self.ticket(&v, req, now, &mut fx);
        } else if head.t == "notice" {
            self.refused(req, str_of(&v, "text").unwrap_or(""), now, &mut fx);
        } else {
            self.song(&v, req, now, &mut fx);
        }
        fx
    }

    fn mine_from(&self, from: Option<&Value>) -> bool {
        let me = self.me.as_ref().and_then(|m| serde_json::to_value(m).ok());
        from.is_some() && same(from, me.as_ref())
    }

    fn song(&mut self, v: &Value, req: Option<u32>, now: u64, fx: &mut Effects) {
        let Some(song) = get(v, "song") else { return };
        let id = str_of(song, "id").unwrap_or("").to_owned();
        let from_me = self.mine_from(get(v, "from"));
        if req.is_some() {
            self.req_ok = true;
        }
        if get(v, "created") == Some(&Value::Bool(true)) && from_me {
            // ours: the app that made it opens it, as today
            self.open_song(&id, fx);
            fx.events.push(JamEvent::Opened(id.clone()));
        }
        let Some(o) = self.open.as_mut().filter(|o| o.id == id) else {
            return;
        };
        if get(song, "deleted") == Some(&Value::Bool(true)) {
            let r = self.db.0.as_ref().map(|d| d.drop_song(&self.room, &id));
            self.db_ok(r);
            self.kept.remove(&id);
            self.open = None;
            self.status = Some("This song was deleted.".into());
            self.paint();
            return;
        }
        // the ack: exact by req; from an older room, a song from us while one is in flight
        let acked = match req {
            Some(r) => o.pending.iter().position(|p| p.req == r),
            None if from_me && !self.req_ok => o.pending.iter().position(|p| p.sent),
            None => None,
        };
        if let Some(i) = acked {
            o.pending.remove(i);
        }
        let first = !o.fresh;
        o.fresh = true;
        o.confirmed = Some(song.clone());
        if first {
            o.news = news::diff(o.seen.as_ref(), song);
            if let Some(line) = o.news.removed_line() {
                self.status = Some(line);
            }
        }
        let mut stacks: Vec<&mut Vec<Edit>> = o
            .undo
            .iter_mut()
            .chain(o.redo.iter_mut())
            .map(|s| &mut s.edits)
            .collect();
        o.parts.retain(|r| !remap_part(song, r, &mut stacks));
        let r = self
            .db
            .0
            .as_ref()
            .map(|d| d.put_song(&self.room, &id, &song.to_string()));
        if self.db_ok(r).is_some() {
            self.kept.entry(id).or_insert(None);
        }
        self.refresh(now, fx);
    }

    fn refused(&mut self, req: Option<u32>, text: &str, now: u64, fx: &mut Effects) {
        let req_ok = self.req_ok;
        let Some(o) = &mut self.open else { return };
        // shortcut: an older room's refusal carries no req; a notice while an op is in flight is taken as its refusal
        // (today's assumption), until that room echoes req
        let i = match req {
            Some(r) => o.pending.iter().position(|p| p.req == r),
            None if !req_ok => o.pending.iter().position(|p| p.sent),
            None => None,
        };
        if let Some(i) = i {
            o.pending.remove(i);
            self.status = Some(text.to_owned());
            self.refresh(now, fx);
        }
    }

    // ---- commands ----

    pub fn command(&mut self, c: JamCmd, now: u64) -> Effects {
        let mut fx = Effects::default();
        match c {
            JamCmd::Init { dir, layout } => {
                self.layout = layout;
                self.init(dir, now);
            }
            JamCmd::Open(id) => self.open_song(&id, &mut fx),
            JamCmd::Close => self.close(now),
            JamCmd::New { name, bpm, beats } => {
                let m = json!({ "t": "jam", "do": "new", "name": name, "bpm": bpm, "beats": beats });
                self.direct(m, &mut fx);
            }
            JamCmd::Dup(song) => self.direct(json!({ "t": "jam", "do": "dupsong", "song": song }), &mut fx),
            JamCmd::Delete(song) => self.direct(json!({ "t": "jam", "do": "delsong", "song": song }), &mut fx),
            JamCmd::Op(op) => self.edit(&[op], now),
            JamCmd::Ops(ops) => self.edit(&ops, now),
            JamCmd::FreeUp(picked) => self.edit(&storage::delete_ops(&picked), now),
            JamCmd::Undo => self.step(Dir::Undo, now),
            JamCmd::Redo => self.step(Dir::Redo, now),
            JamCmd::Lock { tracks, takes } => {
                if let Some(o) = &self.open {
                    let m = json!({ "t": "jam", "do": "lock", "song": o.id, "tracks": tracks, "takes": takes.max(1) });
                    self.direct(m, &mut fx);
                }
            }
            JamCmd::Unlock => self.direct(json!({ "t": "jam", "do": "unlock" }), &mut fx),
            JamCmd::Layout(l) => {
                self.layout = l.clone();
                fx.events.push(JamEvent::Layout(l));
            }
            JamCmd::Seen { clip } => {
                if let Some(o) = &mut self.open {
                    o.news.changes.retain(|c| !same(Some(&c.clip), Some(&clip)));
                }
            }
            JamCmd::TakeArmed(s) => self.armed(s),
            JamCmd::TakeDone { id, passes } => self.take_done(&id, passes, now),
            JamCmd::Uploaded { out, result } => self.uploaded(out, result, now, &mut fx),
            JamCmd::Import {
                path,
                ext,
                name,
                start,
                length,
                track,
            } => {
                self.import(&path, &ext, &name, start, length, track);
            }
            JamCmd::Fetched { blob, ok } => {
                if ok {
                    self.have.insert(blob.clone());
                }
                self.prefetch.done(&blob);
            }
        }
        self.refresh(now, &mut fx);
        fx
    }

    /// Not an edit of the open song (the list's, the lock): sent as is, the room's answer is the truth.
    fn direct(&mut self, mut m: Value, fx: &mut Effects) {
        if !self.online {
            self.status = Some("Offline: that waits for the room.".into());
            return;
        }
        // the name/bpm/beats of a new song are optional: absent, not null
        if let Some(o) = m.as_object_mut() {
            o.retain(|_, v| !v.is_null());
        }
        fx.send.push(m);
    }

    fn open_song(&mut self, id: &str, fx: &mut Effects) {
        if self.open.as_ref().is_some_and(|o| o.id == id) {
            return;
        }
        if let Some(o) = self.open.take() {
            self.keep_seen(&o, 0);
        }
        // this device's copy shows at once (offline: the only one, read-only); the room's replaces it
        let row = self.db.0.as_ref().map(|d| d.song(&self.room, id));
        let row = self.db_ok(row).flatten();
        let parse = |s: &str| serde_json::from_str::<Value>(s).ok();
        let confirmed = row.as_ref().and_then(|r| parse(&r.json));
        let seen = row.as_ref().and_then(|r| r.seen.as_deref()).and_then(parse);
        let news = confirmed
            .as_ref()
            .map_or_else(News::default, |c| news::diff(seen.as_ref(), c));
        self.open = Some(Open {
            id: id.to_owned(),
            confirmed,
            seen,
            news,
            ..Open::default()
        });
        self.status =
            (!self.online && row.is_none()).then(|| "Offline, and this song isn't on this device.".to_owned());
        if self.online {
            fx.send.push(json!({ "t": "jam", "do": "open", "song": id }));
        }
    }

    /// Online with the room's own copy of the song.
    fn can_edit(&self) -> bool {
        self.online && self.open.as_ref().is_some_and(|o| o.fresh)
    }

    /// A db call's result; a failure says so in the status line (the song still works from memory).
    fn db_ok<T>(&mut self, r: Option<Result<T, DbError>>) -> Option<T> {
        match r? {
            Ok(v) => Some(v),
            Err(e) => {
                self.status = Some(format!("This device's copy of the jam room failed: {e}"));
                None
            }
        }
    }

    fn me_for(&self, confirmed: &Value) -> Me {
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
            mine: Some(list(confirmed, "mine").to_vec()),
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
    fn apply(&self, song: &Value, msg: &Value, now: u64) -> Result<Value, String> {
        let msg = {
            let mut m = msg.clone();
            if let Some(o) = m.as_object_mut() {
                o.insert("song".into(), song["id"].clone());
            }
            m
        };
        let me = self.me_for(song);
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

    /// The user's edits: undo entries made, checked on what's shown, queued (one batch when the room has batches).
    fn edit(&mut self, ops: &[Value], now: u64) {
        if ops.is_empty() {
            return;
        }
        if !self.can_edit() {
            self.status = Some("Offline: edits wait for the room.".into());
            return;
        }
        let Some(shown) = self.open.as_ref().and_then(|o| o.shown.clone()) else {
            return;
        };
        // refused here as the room would: nothing queued, its words shown
        let whole = self.group(ops.to_vec());
        if let Err(e) = whole.iter().try_fold((*shown).clone(), |s, m| self.apply(&s, m, now)) {
            self.status = Some(e);
            return;
        }
        let edits: Vec<Edit> = ops.iter().filter_map(|m| edit_of(&shown, m)).collect();
        let reqs = self.queue(whole);
        if let Some(o) = &mut self.open {
            if !edits.is_empty() {
                o.undo.push(Step { edits, reqs });
                if o.undo.len() > UNDO_MAX {
                    o.undo.remove(0);
                }
            }
            o.redo.clear();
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

    /// Queues bodies behind the pending ones (an unsent op on the same target takes the new one's place), and gives
    /// their reqs.
    fn queue(&mut self, bodies: Vec<Value>) -> Vec<u32> {
        let mut reqs = Vec::new();
        for msg in bodies {
            self.req = self.req.wrapping_add(1).max(1);
            let req = self.req;
            let Some(o) = &mut self.open else { break };
            match o.pending.back_mut() {
                Some(last) if !last.sent && coalesces(&last.msg, &msg) => {
                    last.msg = msg;
                    reqs.push(last.req);
                }
                _ => {
                    o.pending.push_back(Pending { msg, req, sent: false });
                    reqs.push(req);
                }
            }
        }
        reqs
    }

    fn step(&mut self, dir: Dir, now: u64) {
        if !self.can_edit() {
            self.status = Some("Offline: edits wait for the room.".into());
            return;
        }
        let Some(o) = &mut self.open else { return };
        let Some(mut s) = (if dir == Dir::Undo { o.undo.pop() } else { o.redo.pop() }) else {
            return;
        };
        // not sent yet: just take it back
        if dir == Dir::Undo && s.reqs.iter().all(|r| o.pending.iter().any(|p| p.req == *r && !p.sent)) {
            o.pending.retain(|p| !s.reqs.contains(&p.req));
            o.redo.push(s);
            return;
        }
        let Some(shown) = o.shown.clone() else { return };
        let msgs: Option<Vec<Value>> = s.edits.iter().map(|e| edit_step(&shown, e, dir)).collect();
        let Some(msgs) = msgs else {
            self.status = Some("Someone changed that take since: nothing to undo there.".into());
            return;
        };
        for (e, m) in s.edits.iter_mut().zip(&msgs) {
            if let Some(r) = step_sent(e, m) {
                o.parts.push(r);
            }
        }
        let bodies: Vec<Value> = msgs
            .into_iter()
            .map(|mut m| {
                if let Some(x) = m.as_object_mut() {
                    x.remove("song");
                }
                m
            })
            .collect();
        let whole = self.group(bodies);
        if let Err(e) = whole.iter().try_fold((*shown).clone(), |sg, m| self.apply(&sg, m, now)) {
            self.status = Some(e);
            return;
        }
        s.reqs = self.queue(whole);
        if let Some(o) = &mut self.open {
            if dir == Dir::Undo {
                o.redo.push(s);
            } else {
                o.undo.push(s);
            }
        }
    }

    // ---- the pump: send, show, plan ----

    fn pump(&mut self, now: u64, fx: &mut Effects) {
        while self.sent_at.front().is_some_and(|t| now >= t + RATION_MS) {
            self.sent_at.pop_front();
        }
        if !self.online {
            return;
        }
        let room = if self.req_ok { PIPELINE } else { 1 };
        let Some(o) = &mut self.open else { return };
        loop {
            let flying = o.pending.iter().filter(|p| p.sent).count();
            let Some(p) = o.pending.iter_mut().find(|p| !p.sent) else {
                break;
            };
            if flying >= room || self.sent_at.len() >= RATION {
                break;
            }
            p.sent = true;
            self.sent_at.push_back(now);
            fx.send.push(frame_of(&p.msg, &o.id, p.req));
        }
    }

    /// Send what may go, show `confirmed ⊕ pending` (an unsent op that no longer applies is dropped, with why), plan
    /// the engine, paint.
    fn refresh(&mut self, now: u64, fx: &mut Effects) {
        self.pump(now, fx);
        self.pump_out(now, fx);
        if let Some(o) = self.open.take() {
            let o = self.reshow(o, now, fx);
            self.open = Some(o);
        }
        self.paint();
    }

    fn reshow(&mut self, mut o: Open, now: u64, fx: &mut Effects) -> Open {
        let Some(mut song) = o.confirmed.clone() else { return o };
        let mut dropped = None;
        o.pending.retain(|p| match self.apply(&song, &p.msg, now) {
            Ok(s) => {
                song = s;
                true
            }
            // a sent one is the room's to answer; an unsent one won't apply now: someone's edit got there first
            Err(e) => {
                if !p.sent {
                    dropped = Some(e);
                }
                p.sent
            }
        });
        if let Some(e) = dropped {
            self.status = Some(format!("Your edit was dropped: {e}"));
        }
        // a file not cached yet isn't loaded: the plan patches it in once the download lands
        let next = plan(&song, &[], |p| {
            let ext = p.ext.as_deref().unwrap_or("wav");
            match &self.dir {
                Some(d) => self
                    .have
                    .contains(&p.blob)
                    .then(|| cache_file(d, &p.blob, ext))
                    .flatten()
                    .map(|p| p.to_string_lossy().into_owned()),
                None => Some(format!("cache/{}.{ext}", p.blob)),
            }
        });
        self.fetch(&song, fx);
        let cmd = match &o.plan {
            None => Some(EngineCmd::SongLoad {
                key: o.id.clone(),
                tracks: next.clone(),
            }),
            Some(was) if *was == next => None,
            Some(was) => Some(patch(was, &next).unwrap_or_else(|| EngineCmd::SongLoad {
                key: o.id.clone(),
                tracks: next.clone(),
            })),
        };
        if let Some(c) = cmd {
            fx.events.push(JamEvent::Engine(c));
        }
        o.plan = Some(next);
        if o.shown.as_deref() != Some(&song) {
            o.shown = Some(Arc::new(song));
        }
        o
    }

    #[allow(clippy::cast_precision_loss)] // ms since 1970 fit an f64 exactly
    fn paint(&mut self) {
        let songs = self
            .list
            .iter()
            .map(|j| SongRowVm {
                id: j.id.0.clone(),
                name: j.name.clone(),
                by: j.by.clone(),
                changed: j.changed.0 as f64,
                tracks: j.track_count,
                news: self
                    .kept
                    .get(&j.id.0)
                    .copied()
                    .flatten()
                    .is_some_and(|seen| seen < j.changed.0 as f64),
                kept: self.kept.contains_key(&j.id.0),
            })
            .collect();
        let me = self.me.as_ref().and_then(|m| serde_json::to_value(m).ok());
        let open = self.open.as_ref().map(|o| {
            let locks = self
                .locks
                .iter()
                .filter(|l| l.song.as_str() == Some(o.id.as_str()))
                .map(|l| LockVm {
                    name: l.name.clone(),
                    tracks: l.tracks.clone(),
                    mine: same(Some(&l.id), me.as_ref()),
                })
                .collect();
            let mine = o.confirmed.as_ref().map_or(&[][..], |c| list(c, "mine"));
            let (meter, unused) = o.shown.as_deref().map_or_else(Default::default, |s| {
                (
                    storage::meter(std::slice::from_ref(s), &self.name, &[], &Caps::default()),
                    storage::unused(s, mine),
                )
            });
            SongVm {
                id: o.id.clone(),
                song: o.shown.clone(),
                offline: !self.online,
                pending: o.pending.len(),
                can_undo: !o.undo.is_empty(),
                can_redo: !o.redo.is_empty(),
                locks,
                news: o.news.changes.clone(),
                meter,
                unused,
            }
        });
        let revision = self.vm.revision;
        self.vm = JamVm {
            revision,
            songs,
            open,
            layout: self.layout.clone(),
            transfers: self.transfers(),
            status: self.status.clone(),
        };
    }
}

/// The undo entry for an op the user made, from the song as shown (clip edits, splits and joins: today's undo).
fn edit_of(shown: &Value, msg: &Value) -> Option<Edit> {
    let track = get(msg, "track")?;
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
        "clip" => {
            let mut change = msg.as_object()?.clone();
            for k in ["do", "song", "track", "clip", "req"] {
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
