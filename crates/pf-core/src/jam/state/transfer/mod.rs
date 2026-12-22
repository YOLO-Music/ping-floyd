//! `JamState`'s side of this device: the kept songs, the take journal and outbox (jam-next.md §2.1), the file cache
//! and its prefetch (§2.5), and closing a song (what's new is against it next time).
//!
//! An upload is the room's ticket, asked over the socket, then the bytes, which the app sends (`JamEvent::Upload`): the
//! core has no HTTP. Each take's outbox row outlives a crash; the room's answer either lands it, retries it later, or
//! keeps it here with the room's words.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{Value, json};

use super::{Db, Effects, JamEvent, JamState, Open};
use crate::jam::db::JamDb;
use crate::jam::disk;
use crate::jam::files::{CacheFile, DEFAULT_CAP, cache_file, dry_file, evict, part_file, peak_file, take_file, wanted};
use crate::jam::js::{get, has, list, num, str_of};
use crate::jam::pass::{Pass, files_of, take_place, uploaded_dry};
use crate::jam::record;
use crate::jam::rules::{EXTS, LANES};
use crate::jam::take::{Refusal, Sidecar, classify, placement};
use crate::jam::vm::TransferVm;

mod ask;
mod drive;
mod resume;

/// A take shorter than this (samples at 48 kHz: 0.1 s) was stopped during the count-in.
const TAKE_MIN: f64 = 4_800.0;
/// Seconds a piece after a reopen waits for the room to show the track the take before it landed on.
const JOIN_WAITS: u32 = 5;

/// The outbox entry on its way: asked for a ticket (`ticket` none), its bytes going (some), or a Drive file being
/// confirmed to the room (`confirming`).
#[derive(Debug)]
pub(super) struct Up {
    out: i64,
    req: u32,
    ticket: Option<String>,
    drive: bool,
    confirming: bool,
    /// A move's cached file renamed to its Drive id before the room confirmed it: (from, to), renamed back on a refusal.
    renamed: Option<(PathBuf, PathBuf)>,
}

/// Takes being moved to the room's Google Drive (today's `jam.moving`).
#[derive(Debug, Default)]
pub(super) struct Moving {
    total: usize,
    /// Moved or skipped so far.
    done: usize,
    cancel: bool,
}

/// The room's words for a take a move skips: deleted or moved by someone else meanwhile, or on a track someone is
/// recording on (moved next time).
fn skipped(text: &str) -> bool {
    ["moved already", "is gone", "on the Drive already", "is recording"]
        .iter()
        .any(|w| text.contains(w))
}

impl JamState {
    /// The jam folder, its db and cache.
    pub(super) fn init(&mut self, dir: Option<PathBuf>) {
        if let Some(d) = &dir {
            disk::ensure(d);
        }
        let db = match JamDb::open(dir.as_ref().map(|d| d.join("jam.db")).as_deref()) {
            Ok(db) => Some(db),
            Err(e) => {
                self.status = Some(format!("This device's copy of the jam room couldn't open: {e}"));
                JamDb::open(None).ok()
            }
        };
        self.db = Db(db);
        let files = dir.as_deref().map_or_else(Vec::new, disk::cache_list);
        self.cache_bytes = files.iter().map(|f| f.2).sum();
        self.have = files.into_iter().map(|f| f.0).collect();
        self.dir = dir;
    }

    /// Takes on disk not in the outbox (a crash between the take and its row, or mid-take) go in; rows whose file is
    /// gone (landed, then the crash) go out.
    pub(super) fn recover(&mut self, now: u64) {
        let Some(dir) = self.dir.clone() else { return };
        let rows = self.db.0.as_ref().map(JamDb::outbox);
        let rows = self.db_ok(rows).unwrap_or_default();
        let queued: BTreeSet<String> = rows
            .iter()
            .filter_map(|r| str_of(&r.payload, "take").map(str::to_owned))
            .collect();
        for r in &rows {
            // a move lives in memory, as today: a restart ends it and its takes stay in the room
            if r.kind == "move" || !str_of(&r.payload, "path").is_some_and(|p| disk::exists(p.as_ref())) {
                let d = self.db.0.as_ref().map(|d| d.drop_out(r.id));
                self.db_ok(d);
            }
        }
        let unread = self.db.0.as_ref().map(JamDb::unread_out);
        if let Some(n) = self.db_ok(unread).filter(|n| *n > 0) {
            self.status = Some(format!(
                "{n} upload(s) waiting on this computer couldn't be read; they're left as they are, and the others go."
            ));
        }
        let scan = disk::scan(&dir);
        for (mut s, audio) in scan.takes {
            if !audio || queued.contains(&s.id) {
                continue;
            }
            // cut off with the app (#1245's leftovers): placed by what the engine kept, as after its own restart
            if !s.done
                && let Some(path) = take_file(&dir, &s.id, &s.ext)
                && let Some(k) = disk::kept_take(&path)
            {
                s.passes = record::passes(k.at, k.head, k.frames, k.latency, k.cycle);
                s.done = true;
                if disk::write_sidecar(&dir, &s).is_ok() {
                    disk::drop_kept(&path);
                }
            }
            self.enqueue(&s, now);
        }
        if scan.unreadable > 0 {
            self.status = Some(format!(
                "{} take file(s) on this computer couldn't be read; they're left as they are.",
                scan.unreadable
            ));
        }
    }

    /// The songs this device keeps for this room, and when each was changed as you last closed it.
    pub(super) fn load_kept(&mut self) {
        let songs = self.db.0.as_ref().map(|d| d.songs(&self.room));
        self.kept.clear();
        for (id, _) in self.db_ok(songs).unwrap_or_default() {
            let row = self.db.0.as_ref().map(|d| d.song(&self.room, &id));
            let seen = self
                .db_ok(row)
                .flatten()
                .and_then(|r| r.seen)
                .and_then(|s| serde_json::from_str::<Value>(&s).ok());
            self.kept.insert(id, seen.as_ref().and_then(|s| num(s, "changed")));
        }
    }

    pub(super) fn close(&mut self, now: u64) {
        if let Some(o) = self.open.take() {
            self.keep_seen(&o, now);
        }
        self.status = None;
    }

    /// The song as you leave it: what's new next time is against it.
    pub(super) fn keep_seen(&mut self, o: &Open, now: u64) {
        if let Some(c) = &o.confirmed
            && self.pending.iter().any(|p| p.song == o.id)
        {
            self.left.insert(o.id.clone(), c.clone());
        }
        let (Some(c), true) = (&o.confirmed, o.fresh) else {
            return;
        };
        let r = self.db.0.as_ref().map(|d| {
            d.set_seen(&self.room, &o.id, &c.to_string())?;
            if now > 0 {
                d.set_opened(&self.room, &o.id, now)
            } else {
                Ok(())
            }
        });
        if self.db_ok(r).is_some() {
            self.kept.insert(o.id.clone(), num(c, "changed"));
        }
    }

    fn cap(&self) -> u64 {
        if self.cache_cap > 0 {
            self.cache_cap
        } else {
            DEFAULT_CAP
        }
    }

    /// A file now in the cache (a download, a take or import landed): counted, and the cap kept.
    pub(super) fn cached(&mut self, blob: &str) {
        self.have.insert(blob.to_owned());
        let Some(dir) = &self.dir else { return };
        let size = EXTS
            .iter()
            .find_map(|e| cache_file(dir, blob, e).and_then(|p| disk::size(&p)))
            .unwrap_or(0);
        self.cache_bytes += size;
        if self.cache_bytes > self.cap() {
            self.evict_cache();
        }
    }

    /// The cache past its cap: the least recently opened songs' files go, never the open song's.
    pub(super) fn evict_cache(&mut self) {
        let Some(dir) = self.dir.clone() else { return };
        let mut opened = std::collections::BTreeMap::<String, u64>::new();
        for id in self.kept.keys().cloned().collect::<Vec<_>>() {
            let row = self.db.0.as_ref().map(|d| d.song(&self.room, &id));
            let Some(row) = self.db_ok(row).flatten() else { continue };
            let Ok(song) = serde_json::from_str::<Value>(&row.json) else {
                continue;
            };
            for f in wanted(&song, &BTreeSet::new())
                .into_iter()
                .chain(uploaded_dry(&song).into_iter().map(|d| d.1))
            {
                let at = opened.entry(f.blob).or_default();
                *at = (*at).max(row.opened.unwrap_or(0));
            }
        }
        let keep: BTreeSet<String> =
            self.open
                .as_ref()
                .and_then(|o| o.confirmed.as_ref())
                .map_or_else(BTreeSet::new, |s| {
                    wanted(s, &BTreeSet::new())
                        .into_iter()
                        .chain(uploaded_dry(s).into_iter().map(|d| d.1))
                        .map(|f| f.blob)
                        .collect()
                });
        let files = disk::cache_list(&dir);
        let all: Vec<CacheFile> = files
            .iter()
            .map(|(blob, _, bytes)| CacheFile {
                blob: blob.clone(),
                bytes: *bytes,
                song_opened: opened.get(blob).copied(),
            })
            .collect();
        self.cache_bytes = all.iter().map(|f| f.bytes).sum();
        for blob in evict(&all, &keep, self.cap()) {
            self.cache_bytes -= all.iter().find(|f| f.blob == blob).map_or(0, |f| f.bytes);
            if let Some(p) = files
                .iter()
                .find(|f| f.0 == blob)
                .and_then(|f| cache_file(&dir, &f.0, &f.1))
            {
                disk::remove(&p);
            }
            if let Some(p) = peak_file(&dir, &blob) {
                disk::remove(&p);
            }
            self.have.remove(&blob);
        }
    }

    /// The open song's files not cached yet, one at a time; paused while we hold a record lock.
    pub(super) fn fetch(&mut self, song: &Value, fx: &mut Effects) {
        let Some(dir) = self.dir.clone() else { return };
        let me = self.me.as_ref().and_then(|m| serde_json::to_value(m).ok());
        self.prefetch.paused = self.locks.iter().any(|l| me.as_ref() == Some(&l.id));
        self.prefetch.push(song, &self.have);
        while let Some(file) = self.prefetch.next_file() {
            let ext = file.ext.clone().unwrap_or_else(|| "wav".into());
            let (Some(part), Some(to)) = (part_file(&dir, &file.blob, &ext), cache_file(&dir, &file.blob, &ext)) else {
                self.prefetch.done(&file.blob);
                continue;
            };
            let url = self.http(&format!("jam/blob/{}?key={}", file.blob, esc(&self.key)));
            fx.events.push(JamEvent::Fetch { file, part, to, url });
        }
    }

    // ---- takes ----

    pub(super) fn armed(&mut self, mut s: Sidecar) {
        let Some(dir) = &self.dir else { return };
        if s.room.is_empty() {
            s.room.clone_from(&self.room);
        }
        // the view waits for the room before it records on a new track; one that came anyway gets its own
        if self.is_guess(&s.song, &s.track) {
            s.track = Value::Null;
        }
        if let Err(e) = disk::write_sidecar(dir, &s) {
            self.status = Some(format!("This take can't be kept safe on disk: {e}"));
        }
    }

    pub(super) fn take_done(&mut self, id: &str, passes: Vec<Pass>, now: u64) {
        let Some(dir) = self.dir.clone() else { return };
        let Some(mut s) = disk::read_sidecar(&dir, id) else {
            self.status = Some("A take ended that this computer has no record of.".into());
            return;
        };
        s.passes = passes;
        s.done = true;
        if let Err(e) = disk::write_sidecar(&dir, &s) {
            self.status = Some(format!("This take can't be kept safe on disk: {e}"));
        }
        self.enqueue(&s, now);
    }

    /// The take's outbox row: today's upload message (its place from its own passes; a crashed one's from where it
    /// started, its length from the file), or gone if it never began.
    fn enqueue(&mut self, s: &Sidecar, _now: u64) {
        let Some(dir) = self.dir.clone() else { return };
        let Some(path) = take_file(&dir, &s.id, &s.ext) else {
            return;
        };
        let mut place = placement(s);
        if s.passes.is_empty() {
            let frames = disk::take_frames(&path);
            // more than a bare header, and no telling how much: never deleted (#1363's review)
            if frames.is_none() && disk::size(&path).is_some_and(|n| n > 64) {
                self.status = Some(format!(
                    "A take on this computer couldn't be read, so it's left as it is: {}",
                    path.display()
                ));
                return;
            }
            // one the engine closed with nothing to place was stopped in its count-in, whatever its file holds
            let frames = frames.filter(|_| !s.done || s.ext != "flac");
            #[allow(clippy::cast_precision_loss)] // samples: far under 2^53
            let length = frames.unwrap_or(0) as f64;
            #[allow(clippy::cast_precision_loss)]
            let start = s.start as f64;
            place = take_place(&[Pass { start, at: 0.0, length }], s.punch);
        }
        if place.place.is_none_or(|p| p.length < TAKE_MIN) {
            disk::remove(&path);
            disk::drop_sidecar(&dir, &s.id);
            self.status = Some("Stopped before the take began.".into());
            return;
        }
        let mut msg = serde_json::to_value(&place).unwrap_or_else(|_| json!({}));
        if let (Some(m), Some(p)) = (msg.as_object_mut(), place.place) {
            m.remove("place");
            m.insert("start".into(), json!(p.start));
            m.insert("in".into(), json!(p.at));
            m.insert("length".into(), json!(p.length));
            m.insert("ext".into(), json!(s.ext));
            m.insert("size".into(), json!(disk::size(&path).unwrap_or(0)));
            // recorded offline: its own new track (the one it was armed on may be gone or taken)
            if !s.offline && !s.track.is_null() {
                m.insert("track".into(), s.track.clone());
            }
            if let Some(d) = &s.dry {
                m.insert("dry".into(), json!({ "key": d }));
            }
        }
        let mut payload =
            json!({ "take": s.id, "song": s.song, "ext": s.ext, "path": path.to_string_lossy(), "msg": msg });
        // a piece after a reopen goes on the new track the take before it made (`join_track`)
        if let Some(j) = s.join.as_ref().filter(|_| s.track.is_null() && !s.offline) {
            payload["join"] = json!(j);
            if let Some(b) = self.joined.get(j) {
                payload["joinBlob"] = json!(b);
            }
        }
        if let Some(recording) = &s.ask {
            return self.hold(&s.room, payload, recording);
        }
        let r = self.db.0.as_ref().map(|d| d.push_out(&s.room, "take", &payload, 0));
        self.db_ok(r);
    }

    pub(super) fn import(
        &mut self,
        song: &str,
        path: &std::path::Path,
        (ext, name): (&str, &str),
        start: f64,
        length: f64,
        track: Option<Value>,
    ) {
        if self.open.as_ref().is_none_or(|o| o.id != song) {
            self.status = Some(format!("{name} wasn't added: its song was closed first."));
            return;
        }
        let size = disk::size(path).unwrap_or(0);
        let mut msg = json!({ "name": name, "ext": ext, "size": size, "start": start, "in": 0, "length": length });
        if let Some(t) = track {
            msg["track"] = t;
        }
        let mut payload =
            json!({ "import": true, "song": song, "ext": ext, "path": path.to_string_lossy(), "msg": msg });
        self.mark_guess(song, &mut payload);
        let r = self.db.0.as_ref().map(|d| d.push_out(&self.room, "file", &payload, 0));
        self.db_ok(r);
    }

    /// Upload a take's dry copy (#476): an outbox row asking the room's `dry`, sent like any upload. The dry file stays.
    pub(super) fn upload_dry(&mut self, key: &str) {
        let (Some(dir), Some(song)) = (self.dir.clone(), self.open.as_ref().map(|o| o.id.clone())) else {
            return;
        };
        let file = dry_file(&dir, key, "flac").and_then(|p| Some((disk::size(&p)?, p)));
        let Some((size, path)) = file else {
            self.status = Some("That dry take isn't on this computer.".into());
            return;
        };
        let room = self.room.clone();
        if !self.queue_dry(&room, &song, key, (size, &path)) {
            self.status = Some("That dry take is already on its way.".into());
        }
    }

    /// The dry copy of a take that just landed, if this computer has it.
    fn push_dry(&mut self, room: &str, song: &str, key: &str) {
        let file = self.dir.as_ref().and_then(|d| dry_file(d, key, "flac"));
        if let Some((size, path)) = file.and_then(|p| Some((disk::size(&p)?, p))) {
            self.queue_dry(room, song, key, (size, &path));
        }
    }

    /// False: one for this key is queued already.
    fn queue_dry(&mut self, room: &str, song: &str, key: &str, (size, path): (u64, &std::path::Path)) -> bool {
        let rows = self.db.0.as_ref().map(JamDb::outbox);
        let rows = self.db_ok(rows).unwrap_or_default();
        if rows.iter().any(|r| r.kind == "dry" && r.payload["msg"]["key"] == key) {
            return false;
        }
        let msg = json!({ "do": "dry", "key": key, "ext": "flac", "size": size, "name": "Dry take" });
        let payload = json!({ "song": song, "ext": "flac", "path": path.to_string_lossy(), "msg": msg });
        let r = self.db.0.as_ref().map(|d| d.push_out(room, "dry", &payload, 0));
        self.db_ok(r);
        true
    }

    /// A MIDI region's bounce into the outbox: the room's `upload` with `bounce`, cached like an import once it lands.
    pub(super) fn bounce(&mut self, path: &std::path::Path, job: &super::super::pass::BounceJob, tail: f64, end: f64) {
        let Some(song) = self.open.as_ref().map(|o| o.id.clone()) else {
            return;
        };
        let size = disk::size(path).unwrap_or(0);
        let msg = json!({
            "bounce": job.clip, "track": job.track, "name": job.name, "ext": "wav", "size": size,
            "pre": 0, "tail": tail.round(), "end": end.round(), "v": job.v,
        });
        let payload = json!({ "import": true, "song": song, "ext": "wav", "path": path.to_string_lossy(), "msg": msg });
        let r = self.db.0.as_ref().map(|d| d.push_out(&self.room, "file", &payload, 0));
        if self.db_ok(r).is_some() {
            self.drop_older_bounces(&song, path);
        }
    }

    /// The region's older bounces go (the room's copy is in the cache): only from this room's and song's own folder, and
    /// never one that still waits to upload.
    fn drop_older_bounces(&mut self, song: &str, newest: &std::path::Path) {
        let Some(folder) = self
            .dir
            .as_ref()
            .map(|d| crate::jam::files::bounce_dir(d, &self.room, song))
        else {
            return;
        };
        let stem = |p: &std::path::Path| Some(p.file_name()?.to_str()?.split_once('.')?.0.to_owned());
        let rows = self.db.0.as_ref().map(JamDb::outbox);
        // the queue unread: nothing is known to be done with
        let (Some(rows), Some(of), true) = (
            self.db_ok(rows),
            stem(newest),
            newest.parent() == Some(folder.as_path()),
        ) else {
            return;
        };
        let waiting: Vec<&str> = rows.iter().filter_map(|r| str_of(&r.payload, "path")).collect();
        for p in disk::list(&folder) {
            if p != newest
                && stem(&p).as_ref() == Some(&of)
                && !waiting.iter().any(|w| p.as_path() == std::path::Path::new(w))
            {
                disk::remove(&p);
            }
        }
    }

    /// A rebounce into the outbox: the room's `upload` with `into`, a new take in that region's folder.
    pub(super) fn rebounce(
        &mut self,
        song: &str,
        path: &std::path::Path,
        (track, into): (&Value, &Value),
        (start, length): (f64, f64),
        dry: Option<String>,
    ) {
        let size = disk::size(path).unwrap_or(0);
        // rendered for a song no longer open (it took a while), or nothing came: no upload
        if self.open.as_ref().is_none_or(|o| o.id != song) || size == 0 {
            disk::remove(path);
            return;
        }
        let mut msg = json!({
            "track": track, "into": into, "ext": "wav", "size": size, "start": start.round(), "in": 0,
            "length": length.round(),
        });
        if let Some(k) = dry {
            msg["dry"] = json!({ "key": k });
        }
        let payload = json!({ "import": true, "song": song, "ext": "wav", "path": path.to_string_lossy(), "msg": msg });
        let r = self.db.0.as_ref().map(|d| d.push_out(&self.room, "file", &payload, 0));
        self.db_ok(r);
    }

    /// The next outbox row due for this room gets its ticket asked, one at a time.
    pub(super) fn pump_out(&mut self, now: u64, fx: &mut Effects) {
        if !self.online || self.up.is_some() || self.room.is_empty() {
            return;
        }
        if now < self.out_hold {
            self.retry_at = Some(self.out_hold);
            return;
        }
        let rows = self.db.0.as_ref().map(JamDb::outbox);
        let (gone, rows): (Vec<_>, Vec<_>) = self.db_ok(rows).unwrap_or_default().into_iter().partition(|r| {
            // a move whose cached file went (renamed before a drop lost the room's answer, or evicted): nothing to send
            r.kind == "move" && !str_of(&r.payload, "path").is_some_and(|p| disk::exists(p.as_ref()))
        });
        if !gone.is_empty() {
            for r in &gone {
                let d = self.db.0.as_ref().map(|d| d.drop_out(r.id));
                self.db_ok(d);
            }
            self.moving.iter_mut().for_each(|m| m.done += gone.len());
            self.moved();
        }
        let mine = rows
            .iter()
            .filter(|r| r.room == self.room && !self.stuck.contains_key(&r.id) && ask::held(r).is_none());
        self.retry_at = mine.clone().filter(|r| r.next_at > now).map(|r| r.next_at).min();
        let ready: Vec<_> = mine.filter(|r| r.next_at <= now && !self.row_waits(r)).collect();
        let Some((r, track)) = ready
            .into_iter()
            .find_map(|r| self.join_track(r, &rows, now).map(|t| (r, t)))
        else {
            return;
        };
        if let Some((ticket, drive)) = resume::of(r) {
            self.req = self.req.wrapping_add(1).max(1);
            self.up = Some(Up {
                out: r.id,
                req: self.req,
                ticket: None,
                drive: false,
                confirming: false,
                renamed: None,
            });
            return self.send_bytes(&ticket, drive, fx);
        }
        // a take that waited for its answer settled this when it was recorded
        let into = match r.payload.get("into") {
            Some(v) => (!v.is_null()).then(|| v.clone()),
            None => self.over_take(r, track.as_ref()),
        };
        // over a region, or onto a track, whose id is still a guess: once the room has answered
        let song = str_of(&r.payload, "song").unwrap_or("");
        if into.iter().chain(&track).any(|id| self.is_guess(song, id)) {
            return;
        }
        self.req = self.req.wrapping_add(1).max(1);
        let mut f = json!({ "t": "jam", "do": "upload", "song": r.payload["song"], "req": self.req });
        if let (Some(f), Some(m)) = (f.as_object_mut(), r.payload["msg"].as_object()) {
            f.extend(m.iter().map(|(k, v)| (k.clone(), v.clone())));
            if let Some(t) = track {
                f.insert("track".into(), t);
            }
            if let Some(into) = into {
                f.insert("into".into(), into);
            }
        }
        fx.send.push(f);
        self.up = Some(Up {
            out: r.id,
            req: self.req,
            ticket: None,
            drive: false,
            confirming: false,
            renamed: None,
        });
    }

    /// The room's answer to our ticket ask (or to a Drive file's confirmation): the ticket, the blob, or its words.
    pub(super) fn ticket(&mut self, v: &Value, req: Option<u32>, now: u64, fx: &mut Effects) {
        let Some(up) = self.up.as_mut().filter(|u| Some(u.req) == req) else {
            return;
        };
        if let Some(e) = str_of(v, "error") {
            let e = e.to_owned();
            self.failed(&e, now);
        } else if up.confirming {
            let blob = str_of(v, "blob").unwrap_or("").to_owned();
            let out = up.out;
            self.landed(out, &blob);
        } else if let Some(t) = str_of(v, "ticket") {
            let (t, drive) = (t.to_owned(), str_of(v, "drive").map(str::to_owned));
            let out = up.out;
            self.keep_ticket(out, &t, drive.as_deref());
            self.send_bytes(&t, drive, fx);
            if self.up.is_none() {
                return;
            }
        }
        self.pump_out(now, fx);
        self.paint();
    }

    /// The bytes of the entry under way go with `ticket` (to its Drive session, if any).
    fn send_bytes(&mut self, ticket: &str, drive: Option<String>, fx: &mut Effects) {
        let Some(up) = self.up.as_mut() else { return };
        up.ticket = Some(ticket.to_owned());
        up.drive = drive.is_some();
        let out = up.out;
        let row = self.db.0.as_ref().map(JamDb::outbox);
        let row = self.db_ok(row).unwrap_or_default().into_iter().find(|r| r.id == out);
        let Some(path) = row.as_ref().and_then(|r| str_of(&r.payload, "path")).map(PathBuf::from) else {
            self.up = None;
            return;
        };
        let size = row
            .as_ref()
            .and_then(|r| get(&r.payload["msg"], "size"))
            .and_then(Value::as_u64)
            .or_else(|| disk::size(&path)) // a move's: the cached file's
            .unwrap_or(0);
        let url = self.http(&format!("jam/{}", esc(ticket)));
        fx.events.push(JamEvent::Upload {
            out,
            ticket: ticket.to_owned(),
            drive,
            path,
            size,
            url,
        });
    }

    pub(super) fn uploaded(&mut self, out: i64, result: Result<String, String>, now: u64, fx: &mut Effects) {
        let Some(drive) = self
            .up
            .as_ref()
            .filter(|u| u.out == out && u.ticket.is_some())
            .map(|u| u.drive)
        else {
            return self.landed_meanwhile(out, result);
        };
        match result {
            // the Drive's file id: the room checks it and answers the blob
            Ok(file) if drive => {
                let renamed = self.rename_moved(out, &file);
                let Some(up) = self.up.as_mut() else { return };
                up.renamed = renamed;
                self.req = self.req.wrapping_add(1).max(1);
                up.req = self.req;
                up.confirming = true;
                let ticket = up.ticket.clone();
                fx.send
                    .push(json!({ "t": "jam", "do": "uploaded", "ticket": ticket, "file": file, "req": self.req }));
            }
            Ok(blob) => self.landed(out, &blob),
            Err(e) => self.failed(&e, now),
        }
    }

    fn row(&self, out: i64) -> Option<crate::jam::db::OutRow> {
        let rows = self.db.0.as_ref().map(JamDb::outbox)?.ok()?;
        rows.into_iter().find(|r| r.id == out)
    }

    /// A move's cached file takes its Drive id before the room confirms it, as today: the room's jamSong (playing that
    /// id) comes before its answer. A file that won't rename (the engine holds it, on Windows) is forgotten here and
    /// downloaded again. The rename, to undo on a refusal.
    fn rename_moved(&mut self, out: i64, file: &str) -> Option<(PathBuf, PathBuf)> {
        let dir = self.dir.clone()?;
        let r = self.row(out).filter(|r| r.kind == "move")?;
        let ext = str_of(&r.payload, "ext").unwrap_or("wav");
        let old = str_of(&r.payload["msg"], "blob").unwrap_or("").to_owned();
        let (from, to) = (cache_file(&dir, &old, ext)?, cache_file(&dir, file, ext)?);
        self.have.remove(&old);
        if !disk::rename(&from, &to) {
            return None;
        }
        self.have.insert(file.to_owned());
        Some((from, to))
    }

    /// Entry `out` is in the room: the file moves into the cache under its blob, the sidecar and the row go.
    fn landed(&mut self, out: i64, blob: &str) {
        self.up.take_if(|u| u.out == out);
        self.trying.remove(&out);
        self.stuck.remove(&out);
        self.sent.push((out.to_string(), blob.to_owned()));
        if self.sent.len() > 16 {
            self.sent.remove(0);
        }
        let row = self.db.0.as_ref().map(JamDb::outbox);
        let row = self.db_ok(row).unwrap_or_default().into_iter().find(|r| r.id == out);
        if row.as_ref().is_some_and(|r| r.kind == "move") {
            // the room plays the Drive copy now; the cached file was renamed to it already
            let d = self.db.0.as_ref().map(|d| d.drop_out(out));
            self.db_ok(d);
            self.moving.iter_mut().for_each(|m| m.done += 1);
            self.moved();
            return;
        }
        if row.as_ref().is_some_and(|r| r.kind == "dry") {
            // the dry file stays where it is: only the row goes
            let d = self.db.0.as_ref().map(|d| d.drop_out(out));
            self.db_ok(d);
            self.status = Some("Your dry take is uploaded.".into());
            return;
        }
        if let Some(r) = row.as_ref().filter(|r| r.payload["import"] == true) {
            // the user's own file stays theirs: the row goes first (a crash then never sends it twice), a copy is cached
            let d = self.db.0.as_ref().map(|d| d.drop_out(out));
            self.db_ok(d);
            let ext = str_of(&r.payload, "ext").unwrap_or("wav");
            if let (Some(dir), Some(from)) = (self.dir.clone(), str_of(&r.payload, "path"))
                && let Some(to) = cache_file(&dir, blob, ext)
                && disk::copy(from.as_ref(), &to)
            {
                self.cached(blob);
                self.touch();
            }
            return;
        }
        if let (Some(dir), Some(r)) = (self.dir.clone(), row) {
            // first, so a crash after it still has it queued
            self.dry_follows(&r);
            let ext = str_of(&r.payload, "ext").unwrap_or("wav");
            // moved first: a crash after it finds the row's file gone and drops the row, never uploading twice
            if let (Some(from), Some(to)) = (str_of(&r.payload, "path"), cache_file(&dir, blob, ext))
                && disk::rename(from.as_ref(), &to)
            {
                self.cached(blob);
                self.touch();
            }
            if let Some(take) = str_of(&r.payload, "take") {
                disk::drop_sidecar(&dir, take);
                self.joined.insert(take.to_owned(), blob.to_owned());
            }
        }
        let d = self.db.0.as_ref().map(|d| d.drop_out(out));
        self.db_ok(d);
        self.keep_joins();
    }

    /// Pieces waiting on a take that landed keep its blob in their rows: a relaunch still finds its track.
    fn keep_joins(&mut self) {
        let Some(Ok(rows)) = self.db.0.as_ref().map(JamDb::outbox) else {
            return;
        };
        for mut r in rows {
            let blob = str_of(&r.payload, "join").and_then(|j| self.joined.get(j)).cloned();
            if let Some(b) = blob.filter(|_| str_of(&r.payload, "joinBlob").is_none()) {
                r.payload["joinBlob"] = json!(b);
                let d = self.db.0.as_ref().map(|d| {
                    d.drop_out(r.id)
                        .and_then(|()| d.push_out(&r.room, &r.kind, &r.payload, r.next_at).map(drop))
                });
                self.db_ok(d);
            }
        }
    }

    /// Where a piece after a reopen goes (`join`: the take before it, onto a new track): that take's track once the
    /// room shows it. `None`: wait (that take is still on its way, or the room hasn't shown it yet); `Some(None)`: a
    /// new track of its own (that take never landed, or its track is gone).
    /// Recording over a take (Logic's take folder; today's `overTake`): the clip on its track the take overlaps most, in
    /// the open song as it is now, whose folder its passes join. None: a clip of its own (also when the folder is full).
    fn over_take(&self, r: &crate::jam::db::OutRow, joined: Option<&Value>) -> Option<Value> {
        let msg = &r.payload["msg"];
        str_of(&r.payload, "take")?;
        let track = joined.or_else(|| get(msg, "track"))?;
        let id = str_of(&r.payload, "song")?;
        // its song closed (← mid-take, another song opened, a relaunch): this computer's copy of it
        let open = (self.open.as_ref())
            .filter(|o| o.id == id)
            .and_then(|o| o.shown.clone());
        let song = match open {
            Some(s) => s,
            None => Arc::new(serde_json::from_str(&self.db.0.as_ref()?.song(&r.room, id).ok()??.json).ok()?),
        };
        let span = |v: &Value| Some((v.get("start")?.as_f64()?, v.get("length")?.as_f64()?));
        let lanes = list(msg, "lanes");
        let passes: Vec<(f64, f64)> = if lanes.is_empty() {
            span(msg).into_iter().collect()
        } else {
            lanes.iter().filter_map(span).collect()
        };
        let over = |c: &Value| {
            let Some((start, length)) = span(c) else { return 0.0 };
            (passes.iter())
                .map(|p| ((p.0 + p.1).min(start + length) - p.0.max(start)).max(0.0))
                .sum::<f64>()
        };
        let t = list(&song, "tracks").iter().find(|t| t.get("id") == Some(track))?;
        let (best, _) = (list(t, "clips").iter())
            .filter(|c| c.get("notes").is_none_or(Value::is_null))
            .map(|c| (c, over(c)))
            .filter(|c| c.1 > 0.0)
            .max_by(|a, b| a.1.total_cmp(&b.1))?;
        #[allow(clippy::cast_precision_loss)] // at most a folder's takes
        let takes = (list(best, "lanes").len().max(1) + passes.len()) as f64;
        (takes <= LANES).then(|| best.get("id").cloned()).flatten()
    }

    #[allow(clippy::option_option)] // three answers: wait, a new track, or that one
    fn join_track(
        &mut self,
        r: &crate::jam::db::OutRow,
        rows: &[crate::jam::db::OutRow],
        now: u64,
    ) -> Option<Option<Value>> {
        let Some(join) = str_of(&r.payload, "join").filter(|_| get(&r.payload["msg"], "track").is_none()) else {
            return Some(None);
        };
        if rows
            .iter()
            .any(|o| str_of(&o.payload, "take") == Some(join) && !self.stuck.contains_key(&o.id))
        {
            return None;
        }
        let blob = str_of(&r.payload, "joinBlob").or_else(|| self.joined.get(join).map(String::as_str))?;
        let song = (self.open.as_ref())
            .filter(|o| Some(o.id.as_str()) == str_of(&r.payload, "song"))
            .and_then(|o| o.shown.clone());
        let track = song.and_then(|s| {
            list(&s, "tracks")
                .iter()
                .find(|t| {
                    list(t, "clips")
                        .iter()
                        .any(|c| files_of(c).iter().any(|f| f.blob == blob))
                })
                .and_then(|t| get(t, "id").cloned())
        });
        if track.is_none() && r.tries < JOIN_WAITS {
            // the room's song with it comes a moment after the upload's answer
            let at = now + 1_000;
            let d = self.db.0.as_ref().map(|d| d.retry_out(r.id, r.tries + 1, at));
            self.db_ok(d);
            self.retry_at = Some(self.retry_at.map_or(at, |t| t.min(at)));
            return None;
        }
        Some(track)
    }

    /// A refusal or a failed send: later (the network, the room's rations), on a new track (its track is gone), or
    /// kept here with the room's words.
    fn failed(&mut self, text: &str, now: u64) {
        let Some(up) = self.up.take() else { return };
        if text.starts_with("That upload ticket") || text.starts_with("The Google Drive upload expired") {
            self.drop_ticket(up.out); // used up, expired or unknown: the next try asks a new one
        }
        let row = self.db.0.as_ref().map(JamDb::outbox);
        let Some(mut r) = self.db_ok(row).unwrap_or_default().into_iter().find(|r| r.id == up.out) else {
            return;
        };
        if r.kind == "move" {
            if let Some((from, to)) = up.renamed {
                if disk::rename(&to, &from) {
                    self.have
                        .insert(str_of(&r.payload["msg"], "blob").unwrap_or("").to_owned());
                }
                self.have
                    .retain(|b| to.file_stem().is_none_or(|s| s.to_string_lossy() != *b));
            }
            return self.move_failed(&r, text, now);
        }
        if r.kind == "dry" {
            // later for the network, a ration or someone's take; any other refusal is final (the menu asks again)
            if !crate::jam::state::is_refusal(text) || text.starts_with("Slow down") || text.contains(" is recording") {
                return self.later(&r, text, now);
            }
            let d = self.db.0.as_ref().map(|d| d.drop_out(r.id));
            self.db_ok(d);
            self.status = Some(format!("The dry take wasn't uploaded: {text}"));
            return;
        }
        if self.changed_while_waiting(&r, text, now) {
            return;
        }
        let msg = &r.payload["msg"];
        let gone = text.starts_with("That ") && text.ends_with(" is gone.") && text != "That song is gone.";
        if gone && (has(msg, "bounce") || has(msg, "into")) {
            // rendered of a region that's gone: it has no place any more
            if has(msg, "into") {
                self.status = Some(format!("Rebounce dropped: {text}"));
            }
            if let Some(p) = str_of(&r.payload, "path") {
                disk::remove(p.as_ref());
            }
            let d = self.db.0.as_ref().map(|d| d.drop_out(r.id));
            self.db_ok(d);
            return;
        }
        // a friend filled the folder first: once the song shows it, the take is a region of its own (`over_take`)
        if text.starts_with("A take folder holds")
            && str_of(&r.payload, "take").is_some()
            && r.payload.get("into").is_none()
        {
            return self.later(&r, text, now);
        }
        let d = match classify(text) {
            Refusal::Retry => return self.later(&r, text, now),
            Refusal::TrackGone => {
                if let Some(m) = r.payload["msg"].as_object_mut() {
                    m.remove("track");
                }
                resume::forget(&mut r.payload);
                self.db.0.as_ref().map(|d| {
                    d.drop_out(r.id)
                        .and_then(|()| d.push_out(&r.room, &r.kind, &r.payload, now).map(drop))
                })
            }
            Refusal::SongGone | Refusal::Full | Refusal::Never => {
                self.status = Some(format!(
                    "Your take wasn't saved: {text} It's kept on this computer for now."
                ));
                self.stuck.insert(r.id, text.to_owned());
                None
            }
        };
        self.db_ok(d);
    }

    pub(super) fn transfers(&self) -> Vec<TransferVm> {
        let rows = self
            .db
            .0
            .as_ref()
            .and_then(|d| JamDb::outbox(d).ok())
            .unwrap_or_default();
        let failed = self.fetch_failed.iter().map(|(blob, why)| TransferVm {
            id: format!("fetch:{blob}"),
            song: String::new(),
            name: "A file of this song".into(),
            up: false,
            error: Some(why.clone()),
            track: None,
            span: None,
            path: None,
        });
        rows.iter()
            .filter(|r| r.room == self.room && ask::held(r).is_none())
            .map(|r| TransferVm {
                id: r.id.to_string(),
                song: str_of(&r.payload, "song").unwrap_or("").to_owned(),
                name: str_of(&r.payload, "take")
                    .or_else(|| str_of(&r.payload["msg"], "name"))
                    .unwrap_or("")
                    .to_owned(),
                up: true,
                error: self.stuck.get(&r.id).or_else(|| self.trying.get(&r.id)).cloned(),
                track: r.payload["msg"].get("track").cloned(),
                span: r.payload["msg"]["start"]
                    .as_f64()
                    .zip(r.payload["msg"]["length"].as_f64()),
                path: str_of(&r.payload, "path").map(PathBuf::from),
            })
            .chain(failed)
            .collect()
    }

    // ---- takes the room won't take ----

    /// Discard (or saved to a file, then dropped): the take's row, file and sidecar go.
    pub(super) fn discard(&mut self, out: i64) {
        if self.up.as_ref().is_some_and(|u| u.out == out) {
            return; // under way: the room's answer decides
        }
        let Some(r) = self.row(out).filter(|r| r.room == self.room && r.kind != "move") else {
            return;
        };
        // the file, its sidecar, then the row: a crash between never brings a discarded take back
        if r.payload["import"] != true {
            // the user's own imported file stays theirs; ours by its checked name, never a path from the database
            if let (Some(dir), Some(take), Some(ext)) =
                (self.dir.clone(), str_of(&r.payload, "take"), str_of(&r.payload, "ext"))
            {
                if let Some(p) = take_file(&dir, take, ext) {
                    disk::remove(&p);
                }
                disk::drop_sidecar(&dir, take);
            }
        }
        self.discard_dry(&r);
        let d = self.db.0.as_ref().map(|d| d.drop_out(out));
        if self.db_ok(d).is_none() {
            return;
        }
        self.stuck.remove(&out);
        self.trying.remove(&out);
    }
}

/// `s` percent-encoded for a URL's path or query (the room's tickets and keys are its own: never trusted as safe).
pub(super) fn esc(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => char::from(b).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}
