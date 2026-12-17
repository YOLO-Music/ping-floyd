//! `JamState`'s side of this device: the kept songs, the take journal and outbox (jam-next.md §2.1), the file cache
//! and its prefetch (§2.5), and closing a song (what's new is against it next time).
//!
//! An upload is the room's ticket, asked over the socket, then the bytes, which the app sends (`JamEvent::Upload`): the
//! core has no HTTP. Each take's outbox row outlives a crash; the room's answer either lands it, retries it later, or
//! keeps it here with the room's words.

use std::collections::BTreeSet;
use std::path::PathBuf;

use serde_json::{Value, json};

use super::{Db, Effects, JamEvent, JamState, Open};
use crate::jam::db::JamDb;
use crate::jam::disk;
use crate::jam::files::{CacheFile, DEFAULT_CAP, cache_file, evict, part_file, take_file, wanted};
use crate::jam::js::{get, num, str_of};
use crate::jam::pass::{Pass, take_place};
use crate::jam::rules::EXTS;
use crate::jam::take::{Refusal, Sidecar, classify, next_try, placement};
use crate::jam::vm::TransferVm;

/// A take shorter than this (samples at 48 kHz: 0.1 s) was stopped during the count-in.
const TAKE_MIN: f64 = 4_800.0;

/// The outbox entry on its way: asked for a ticket (`ticket` none), its bytes going (some), or a Drive file being
/// confirmed to the room (`confirming`).
#[derive(Debug)]
pub(super) struct Up {
    out: i64,
    req: u32,
    ticket: Option<String>,
    drive: bool,
    confirming: bool,
}

impl JamState {
    /// The jam folder, its db and cache, and every take a crash left behind, queued again.
    pub(super) fn init(&mut self, dir: Option<PathBuf>, now: u64) {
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
        self.recover(now);
    }

    /// Takes on disk not in the outbox (a crash between the take and its row, or mid-take) go in; rows whose file is
    /// gone (landed, then the crash) go out.
    fn recover(&mut self, now: u64) {
        let Some(dir) = self.dir.clone() else { return };
        let rows = self.db.0.as_ref().map(JamDb::outbox);
        let rows = self.db_ok(rows).unwrap_or_default();
        let queued: BTreeSet<String> = rows
            .iter()
            .filter_map(|r| str_of(&r.payload, "take").map(str::to_owned))
            .collect();
        for r in &rows {
            if !str_of(&r.payload, "path").is_some_and(|p| disk::exists(p.as_ref())) {
                let d = self.db.0.as_ref().map(|d| d.drop_out(r.id));
                self.db_ok(d);
            }
        }
        let scan = disk::scan(&dir);
        for (s, audio) in scan.takes {
            if audio && !queued.contains(&s.id) {
                self.enqueue(&s, now);
            }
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
            for f in wanted(&song, &BTreeSet::new()) {
                let at = opened.entry(f.blob).or_default();
                *at = (*at).max(row.opened.unwrap_or(0));
            }
        }
        let keep: BTreeSet<String> = self
            .open
            .as_ref()
            .and_then(|o| o.confirmed.as_ref())
            .map_or_else(BTreeSet::new, |s| {
                wanted(s, &BTreeSet::new()).into_iter().map(|f| f.blob).collect()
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
            fx.events.push(JamEvent::Fetch { file, part, to });
        }
    }

    // ---- takes ----

    pub(super) fn armed(&mut self, mut s: Sidecar) {
        let Some(dir) = &self.dir else { return };
        if s.room.is_empty() {
            s.room.clone_from(&self.room);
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
            #[allow(clippy::cast_precision_loss)] // samples: far under 2^53
            let length = disk::wav_frames(&path).unwrap_or(0) as f64;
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
        let payload = json!({ "take": s.id, "song": s.song, "ext": s.ext, "path": path.to_string_lossy(), "msg": msg });
        let r = self.db.0.as_ref().map(|d| d.push_out(&s.room, "take", &payload, 0));
        self.db_ok(r);
    }

    pub(super) fn import(
        &mut self,
        path: &std::path::Path,
        ext: &str,
        name: &str,
        start: f64,
        length: f64,
        track: Option<Value>,
    ) {
        let Some(song) = self.open.as_ref().map(|o| o.id.clone()) else {
            return;
        };
        let size = disk::size(path).unwrap_or(0);
        let mut msg = json!({ "name": name, "ext": ext, "size": size, "start": start, "in": 0, "length": length });
        if let Some(t) = track {
            msg["track"] = t;
        }
        let payload = json!({ "import": true, "song": song, "ext": ext, "path": path.to_string_lossy(), "msg": msg });
        let r = self.db.0.as_ref().map(|d| d.push_out(&self.room, "file", &payload, 0));
        self.db_ok(r);
    }

    /// The next outbox row due for this room gets its ticket asked, one at a time.
    pub(super) fn pump_out(&mut self, now: u64, fx: &mut Effects) {
        if !self.online || self.up.is_some() || self.room.is_empty() {
            return;
        }
        let rows = self.db.0.as_ref().map(JamDb::outbox);
        let rows = self.db_ok(rows).unwrap_or_default();
        let mine = rows
            .iter()
            .filter(|r| r.room == self.room && !self.stuck.contains_key(&r.id));
        self.retry_at = mine.clone().filter(|r| r.next_at > now).map(|r| r.next_at).min();
        let Some(r) = mine.into_iter().find(|r| r.next_at <= now) else {
            return;
        };
        self.req = self.req.wrapping_add(1).max(1);
        let mut f = json!({ "t": "jam", "do": "upload", "song": r.payload["song"], "req": self.req });
        if let (Some(f), Some(m)) = (f.as_object_mut(), r.payload["msg"].as_object()) {
            f.extend(m.iter().map(|(k, v)| (k.clone(), v.clone())));
        }
        fx.send.push(f);
        self.up = Some(Up {
            out: r.id,
            req: self.req,
            ticket: None,
            drive: false,
            confirming: false,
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
            self.landed(&blob);
        } else if let Some(t) = str_of(v, "ticket") {
            up.ticket = Some(t.to_owned());
            let drive = str_of(v, "drive").map(str::to_owned);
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
                .unwrap_or(0);
            fx.events.push(JamEvent::Upload {
                out,
                ticket: t.to_owned(),
                drive,
                path,
                size,
            });
        }
        self.pump_out(now, fx);
        self.paint();
    }

    pub(super) fn uploaded(&mut self, out: i64, result: Result<String, String>, now: u64, fx: &mut Effects) {
        let Some(up) = self.up.as_mut().filter(|u| u.out == out && u.ticket.is_some()) else {
            return;
        };
        match result {
            // the Drive's file id: the room checks it and answers the blob
            Ok(file) if up.drive => {
                self.req = self.req.wrapping_add(1).max(1);
                up.req = self.req;
                up.confirming = true;
                let ticket = up.ticket.clone();
                fx.send
                    .push(json!({ "t": "jam", "do": "uploaded", "ticket": ticket, "file": file, "req": self.req }));
            }
            Ok(blob) => self.landed(&blob),
            Err(e) => self.failed(&e, now),
        }
    }

    /// In the room: the file moves into the cache under its blob, the sidecar and the row go.
    fn landed(&mut self, blob: &str) {
        let Some(up) = self.up.take() else { return };
        let row = self.db.0.as_ref().map(JamDb::outbox);
        let row = self.db_ok(row).unwrap_or_default().into_iter().find(|r| r.id == up.out);
        if let Some(r) = row.as_ref().filter(|r| r.payload["import"] == true) {
            // the user's own file stays theirs: the row goes first (a crash then never sends it twice), a copy is cached
            let d = self.db.0.as_ref().map(|d| d.drop_out(up.out));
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
            }
        }
        let d = self.db.0.as_ref().map(|d| d.drop_out(up.out));
        self.db_ok(d);
    }

    /// A refusal or a failed send: later (the network, the room's rations), on a new track (its track is gone), or
    /// kept here with the room's words.
    fn failed(&mut self, text: &str, now: u64) {
        let Some(up) = self.up.take() else { return };
        let row = self.db.0.as_ref().map(JamDb::outbox);
        let Some(mut r) = self.db_ok(row).unwrap_or_default().into_iter().find(|r| r.id == up.out) else {
            return;
        };
        let d = match classify(text) {
            Refusal::Retry => self
                .db
                .0
                .as_ref()
                .map(|d| d.retry_out(r.id, r.tries + 1, next_try(r.tries, now))),
            Refusal::TrackGone => {
                if let Some(m) = r.payload["msg"].as_object_mut() {
                    m.remove("track");
                }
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
        let Some(Ok(rows)) = self.db.0.as_ref().map(JamDb::outbox) else {
            return Vec::new();
        };
        rows.iter()
            .filter(|r| r.room == self.room)
            .map(|r| TransferVm {
                id: r.id.to_string(),
                name: str_of(&r.payload, "take").unwrap_or("").to_owned(),
                up: true,
                error: self.stuck.get(&r.id).cloned(),
            })
            .collect()
    }
}
