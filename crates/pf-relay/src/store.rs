//! `chat.db`: the room's history and settings in SQLite, the same tables today's host writes (#504): `chat` (one row a
//! message, `n` = order, `channel`, `msg` JSON) and `meta` (each "!key" value, plus `!channels`, the text channels in
//! order). It is read into chat.json's shape (ADR-040: `{ channel: [msgs], '!key': value }`), which the room keeps in
//! memory. A first start with no chat.db imports a chat.json beside it once (renamed `.imported`). Saves are asynchronous
//! and coalesced (only the newest state is written, in one transaction); `flush()` writes the last state at quit. Each
//! save writes only what changed since the last (a message added, edited or deleted, the history trimmed, a key), as
//! host.ts writes a row per change. A database that is corrupt is kept aside as `.bad-<ms>`; one that can't be opened or
//! read refuses to host (starting empty would let the next message overwrite the history).
use std::{
    collections::{HashMap, HashSet},
    io,
    path::{Path, PathBuf},
    sync::Arc,
};

use serde_json::Value;
use tokio::sync::watch;

/// A chat file that couldn't be read: hosting refuses to start.
#[derive(Debug)]
pub struct Busy(pub String);

impl std::fmt::Display for Busy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Couldn't read the chat history ({}). Try again.", self.0)
    }
}
impl std::error::Error for Busy {}

fn now_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis())
}

fn sibling(path: &Path, ext: &str) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(ext);
    PathBuf::from(s)
}

/// chat.json, the history before chat.db, or `None`.
fn legacy_load(path: &Path) -> Result<Option<Value>, Busy> {
    // flush()'s rename at the last quit failed: its .quit is the newest chat (a half-written one is ignored)
    let quit = sibling(path, ".quit");
    match std::fs::read(&quit) {
        Ok(bytes) if serde_json::from_slice::<Value>(&bytes).is_ok() => {
            std::fs::rename(&quit, path).map_err(|e| Busy(e.to_string()))?;
        }
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(Busy(e.to_string())),
        _ => {}
    }
    match std::fs::read(path) {
        Ok(bytes) => match serde_json::from_slice::<Value>(&bytes) {
            Ok(v) => Ok(Some(v)),
            Err(_) => {
                // corrupt (a crash mid-write): kept aside under its own name, so an older .bad is never replaced
                let bad = sibling(path, &format!(".bad-{}", now_ms()));
                tracing::error!("chat history unreadable, kept as {}", bad.display());
                std::fs::rename(path, bad).map_err(|e| Busy(e.to_string()))?;
                Ok(None)
            }
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(Busy(e.to_string())),
    }
}

/// The database beside `data_file` (chat.json -> chat.db).
pub fn db_path(data_file: &Path) -> PathBuf {
    data_file.with_extension("db")
}

const CORRUPT: [rusqlite::ErrorCode; 2] = [rusqlite::ErrorCode::DatabaseCorrupt, rusqlite::ErrorCode::NotADatabase];

fn corrupt(e: &rusqlite::Error) -> bool {
    matches!(e, rusqlite::Error::SqliteFailure(f, _) if CORRUPT.contains(&f.code))
        || matches!(e, rusqlite::Error::FromSqlConversionFailure(..))
}

fn open(db: &Path) -> rusqlite::Result<rusqlite::Connection> {
    if let Some(dir) = db.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let c = rusqlite::Connection::open(db)?;
    c.execute_batch(
        "PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;
         CREATE TABLE IF NOT EXISTS chat (n INTEGER PRIMARY KEY, channel TEXT NOT NULL, msg TEXT NOT NULL);
         CREATE INDEX IF NOT EXISTS chat_by_channel ON chat (channel);
         CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;",
    )?;
    Ok(c)
}

/// What is stored, in chat.json's shape, or `None` when nothing ever was.
fn read(c: &rusqlite::Connection) -> rusqlite::Result<Option<Value>> {
    let mut meta = serde_json::Map::new();
    let mut st = c.prepare("SELECT key, value FROM meta")?;
    for r in st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
        let (k, v) = r?;
        let v = serde_json::from_str::<Value>(&v)
            .map_err(|e| rusqlite::Error::FromSqlConversionFailure(1, rusqlite::types::Type::Text, Box::new(e)))?;
        meta.insert(k, v);
    }
    let Some(Value::Array(channels)) = meta.remove("!channels") else {
        return Ok(None);
    };
    let mut data = serde_json::Map::new();
    for c in channels.iter().filter_map(Value::as_str) {
        data.insert(c.to_string(), Value::Array(vec![]));
    }
    let mut st = c.prepare("SELECT channel, msg FROM chat ORDER BY n")?;
    for r in st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
        let (ch, m) = r?;
        let m = serde_json::from_str::<Value>(&m)
            .map_err(|e| rusqlite::Error::FromSqlConversionFailure(1, rusqlite::types::Type::Text, Box::new(e)))?;
        if let Value::Array(a) = data.entry(ch).or_insert_with(|| Value::Array(vec![])) {
            a.push(m); // a song's chat (jam:<id>) has no '!channels' entry
        }
    }
    data.extend(meta);
    Ok(Some(Value::Object(data)))
}

/// A chat row as stored: its message's id (JSON text), `n`, and the message.
type Row = (Option<String>, i64, String);

/// chat.db as last written: each channel's rows in order, and the meta rows.
#[derive(Default)]
struct Disk {
    chat: HashMap<String, Vec<Row>>,
    meta: HashMap<String, String>,
}

fn disk_of(c: &rusqlite::Connection) -> rusqlite::Result<Disk> {
    let mut d = Disk::default();
    let mut st = c.prepare("SELECT key, value FROM meta")?;
    for r in st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))? {
        let (k, v) = r?;
        d.meta.insert(k, v);
    }
    let mut st = c.prepare("SELECT n, channel, msg FROM chat ORDER BY n")?;
    for r in st.query_map([], |r| {
        Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))
    })? {
        let (n, ch, m) = r?;
        let id = serde_json::from_str::<Value>(&m)
            .ok()
            .and_then(|v| v.get("id").map(Value::to_string));
        d.chat.entry(ch).or_default().push((id, n, m));
    }
    Ok(d)
}

/// One channel's rows brought to `msgs`: kept messages stay put, edited ones are updated, gone ones deleted, new ones
/// appended. Anything else (an id missing or twice, a message moved or put before a kept one) rewrites the channel.
fn write_channel(tx: &rusqlite::Transaction, ch: &str, old: &[Row], msgs: &[Value]) -> rusqlite::Result<Vec<Row>> {
    let by_id: HashMap<&str, &Row> = old.iter().filter_map(|r| Some((r.0.as_deref()?, r))).collect();
    let new: Vec<(Option<String>, String)> = msgs
        .iter()
        .map(|m| (m.get("id").map(Value::to_string), m.to_string()))
        .collect();
    let kept: Vec<Option<&Row>> = new
        .iter()
        .map(|(id, _)| id.as_deref().and_then(|i| by_id.get(i).copied()))
        .collect();
    let first_new = kept.iter().position(Option::is_none).unwrap_or(kept.len());
    let diff = by_id.len() == old.len()
        && kept[first_new..].iter().all(Option::is_none)
        && kept[..first_new]
            .windows(2)
            .all(|w| matches!(w, [Some(a), Some(b)] if a.1 < b.1));
    if diff {
        let used: HashSet<i64> = kept.iter().flatten().map(|r| r.1).collect();
        for r in old.iter().filter(|r| !used.contains(&r.1)) {
            tx.execute("DELETE FROM chat WHERE n = ?", [r.1])?;
        }
    } else {
        tx.execute("DELETE FROM chat WHERE channel = ?", [ch])?;
    }
    let mut ins = tx.prepare_cached("INSERT INTO chat (channel, msg) VALUES (?, ?)")?;
    let mut out = Vec::with_capacity(new.len());
    for ((id, text), k) in new.into_iter().zip(kept) {
        let n = match k {
            Some(r) if diff => {
                if r.2 != text {
                    tx.execute("UPDATE chat SET msg = ? WHERE n = ?", (&text, r.1))?;
                }
                r.1
            }
            // a new row's n is past every row there is, so it reads back last
            _ => {
                ins.execute((ch, &text))?;
                tx.last_insert_rowid()
            }
        };
        out.push((id, n, text));
    }
    Ok(out)
}

/// `state` written over `disk` in one transaction, only what differs; `disk` is what's stored after.
fn write_diff(c: &mut rusqlite::Connection, disk: &mut Disk, state: &Value) -> rusqlite::Result<()> {
    let Some(o) = state.as_object() else { return Ok(()) };
    let channels: Vec<&String> = o
        .keys()
        .filter(|k| !k.starts_with('!') && !k.starts_with("jam:"))
        .collect();
    let mut meta = HashMap::from([(
        "!channels".to_string(),
        serde_json::to_string(&channels).unwrap_or_default(),
    )]);
    meta.extend(
        o.iter()
            .filter(|(k, _)| k.starts_with('!'))
            .map(|(k, v)| (k.clone(), v.to_string())),
    );
    let tx = c.transaction()?;
    for (k, v) in meta.iter().filter(|(k, v)| disk.meta.get(*k) != Some(*v)) {
        tx.execute("INSERT OR REPLACE INTO meta VALUES (?, ?)", [k, v])?;
    }
    for k in disk.meta.keys().filter(|k| !meta.contains_key(*k)) {
        tx.execute("DELETE FROM meta WHERE key = ?", [k])?;
    }
    let mut chat = HashMap::new();
    for (ch, v) in o.iter().filter(|(k, _)| !k.starts_with('!')) {
        if let Some(msgs) = v.as_array() {
            let old = disk.chat.get(ch).map_or(&[][..], Vec::as_slice);
            chat.insert(ch.clone(), write_channel(&tx, ch, old, msgs)?);
        }
    }
    for ch in disk.chat.keys().filter(|k| !chat.contains_key(*k)) {
        tx.execute("DELETE FROM chat WHERE channel = ?", [ch])?;
    }
    tx.commit()?;
    *disk = Disk { chat, meta };
    Ok(())
}

/// A file that doesn't start as an SQLite database does.
fn other_file(db: &Path) -> bool {
    let mut head = [0; 16];
    std::fs::File::open(db)
        .and_then(|mut f| io::Read::read_exact(&mut f, &mut head))
        .is_ok_and(|()| head != *b"SQLite format 3\0")
}

/// Reads the saved state, or `None` when there is none. A first start imports chat.json.
pub fn load(data_file: &Path) -> Result<Option<Value>, Busy> {
    let db = db_path(data_file);
    let attempt = || -> rusqlite::Result<Option<Value>> { read(&open(&db)?) };
    // looked at before SQLite is: it throws away the log beside a file whose first page is damaged
    let found = if other_file(&db) { None } else { Some(attempt()) };
    match found {
        Some(Ok(Some(v))) => return Ok(Some(v)),
        Some(Ok(None)) => {}
        Some(Err(e)) if !corrupt(&e) => return Err(Busy(e.to_string())),
        _ => {
            // corrupt (a disk that lost a write): kept aside under its own name, so an older .bad is never replaced
            let bad = sibling(&db, &format!(".bad-{}", now_ms()));
            tracing::error!("chat history unreadable, kept as {}", bad.display());
            std::fs::rename(&db, &bad).map_err(|e| Busy(e.to_string()))?;
            // the newest messages may still be in its log: kept with it, under the names SQLite looks for
            for x in ["-wal", "-shm"] {
                let _ = std::fs::rename(sibling(&db, x), sibling(&bad, x));
            }
        }
    }
    // no chat.db yet: chat.json from before is imported once, all saved in one go (it stays, renamed, for good)
    let legacy = legacy_load(data_file)?;
    if let Some(state) = &legacy {
        let mut c = open(&db).map_err(|e| Busy(e.to_string()))?;
        let mut disk = disk_of(&c).map_err(|e| Busy(e.to_string()))?;
        write_diff(&mut c, &mut disk, state).map_err(|e| Busy(e.to_string()))?;
        drop(c);
        let _ = std::fs::rename(data_file, sibling(data_file, ".imported"));
    }
    Ok(legacy)
}

/// Audio in `jam_dir` that nothing in the room names (the app ended in the middle of an upload or a delete) goes, once a
/// day old. Kept when in doubt: only files named as ours are, none if a history was ever put aside here (it may name them).
pub fn sweep_audio(jam_dir: &Path, state: &str) {
    const DAY: std::time::Duration = std::time::Duration::from_hours(24);
    let aside = |d: &Path| {
        std::fs::read_dir(d).map_or(true, |l| {
            l.flatten().any(|e| e.file_name().to_string_lossy().contains(".bad-"))
        })
    };
    if jam_dir.parent().is_none_or(aside) {
        return;
    }
    let is_id = |b: &[u8]| {
        b.iter().enumerate().all(|(i, c)| {
            if [8, 13, 18, 23].contains(&i) {
                *c == b'-'
            } else {
                c.is_ascii_hexdigit()
            }
        })
    };
    // every id anywhere in it, whatever it is for
    let named: HashSet<&[u8]> = state.as_bytes().windows(36).filter(|w| is_id(w)).collect();
    let Ok(files) = std::fs::read_dir(jam_dir) else { return };
    for f in files.flatten() {
        let name = f.file_name();
        let id = name.as_encoded_bytes();
        let old = f
            .metadata()
            .and_then(|m| m.modified())
            .is_ok_and(|t| t.elapsed().is_ok_and(|a| a > DAY));
        if old && id.len() == 36 && is_id(id) && !named.contains(id) {
            let _ = std::fs::remove_file(f.path());
        }
    }
}

/// The open database and what it holds, kept between saves; a failed save drops it, so the next one reads it afresh.
type Conn = Option<(rusqlite::Connection, Disk)>;

fn write_now(db: &Path, conn: &mut Conn, text: &str) -> Result<(), String> {
    let state: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let (mut c, mut disk) = match conn.take() {
        Some(x) => x,
        None => {
            let c = open(db).map_err(|e| e.to_string())?;
            let d = disk_of(&c).map_err(|e| e.to_string())?;
            (c, d)
        }
    };
    write_diff(&mut c, &mut disk, &state).map_err(|e| e.to_string())?;
    *conn = Some((c, disk));
    Ok(())
}

/// The writer: `save` replaces any state still waiting, so a busy room never queues writes.
pub struct Saver {
    path: PathBuf,
    tx: watch::Sender<Option<Arc<String>>>,
    task: tokio::task::JoinHandle<Conn>,
    failed: watch::Receiver<bool>,
}

impl Saver {
    pub fn start(data_file: PathBuf) -> Self {
        let path = db_path(&data_file);
        let (tx, mut rx) = watch::channel(None::<Arc<String>>);
        let (fail, failed) = watch::channel(false);
        let p = path.clone();
        let task = tokio::spawn(async move {
            let mut conn: Conn = None;
            while rx.changed().await.is_ok() {
                let Some(text) = rx.borrow_and_update().clone() else {
                    continue;
                };
                let p = p.clone();
                // one write at a time; whatever arrived meanwhile is the next one
                let done = tokio::task::spawn_blocking(move || {
                    let r = write_now(&p, &mut conn, &text);
                    (conn, r)
                })
                .await;
                let ok;
                (conn, ok) = done.map_or((None, false), |(c, r)| (c, r.is_ok()));
                if !ok {
                    tracing::error!("chat save failed");
                }
                fail.send_if_modified(|f| std::mem::replace(f, !ok) == ok);
            }
            conn
        });
        Self { path, tx, task, failed }
    }

    /// Whether the last save failed.
    pub fn failed(&self) -> watch::Receiver<bool> {
        self.failed.clone()
    }

    pub fn save(&self, text: String) {
        self.tx.send_replace(Some(Arc::new(text)));
    }

    /// Quitting: the last state is on disk when this returns, and nothing is written after it.
    pub async fn flush(self, last: Option<String>) {
        let Self { path, tx, task, .. } = self;
        drop(tx);
        let mut conn = task.await.unwrap_or(None); // finishes a write in progress; the sender is gone, so the loop ends
        if let Some(text) = last
            && !matches!(
                tokio::task::spawn_blocking(move || write_now(&path, &mut conn, &text)).await,
                Ok(Ok(()))
            )
        {
            tracing::error!("chat save at quit failed");
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use serde_json::json;

    use super::*;

    fn n_of(c: &rusqlite::Connection, id: i64) -> i64 {
        c.query_row("SELECT n FROM chat WHERE json_extract(msg, '$.id') = ?", [id], |r| {
            r.get(0)
        })
        .unwrap()
    }

    #[test]
    fn only_old_audio_that_nothing_names_goes() {
        let dir = std::env::temp_dir().join(format!("pf-relay-sweep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let jam = dir.join("jam");
        std::fs::create_dir_all(&jam).unwrap();
        let id = || uuid::Uuid::new_v4().to_string();
        let (orphan, fresh, song, riff) = (id(), id(), id(), id());
        let old = std::time::SystemTime::now() - std::time::Duration::from_hours(25);
        for f in [&orphan, &fresh, &song, &riff, "notes.txt"] {
            let file = std::fs::File::create(jam.join(f)).unwrap();
            if *f != *fresh {
                file.set_modified(old).unwrap();
            }
        }
        let state =
            json!({ "!jam": [{ "takes": [{ "blob": song }] }], "general": [{ "riff": { "blob": riff } }] }).to_string();
        let left = || {
            let mut v: Vec<String> = std::fs::read_dir(&jam)
                .unwrap()
                .map(|f| f.unwrap().file_name().into_string().unwrap())
                .collect();
            v.sort();
            v
        };
        let sorted = |v: &[&str]| {
            let mut v: Vec<String> = v.iter().map(|s| (*s).to_string()).collect();
            v.sort();
            v
        };
        // a history put aside may name it: nothing goes
        std::fs::write(dir.join("chat.db.bad-1"), "").unwrap();
        sweep_audio(&jam, &state);
        assert_eq!(left().len(), 5);
        std::fs::remove_file(dir.join("chat.db.bad-1")).unwrap();
        sweep_audio(&jam, &state);
        assert_eq!(left(), sorted(&[&fresh, &song, &riff, "notes.txt"]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A damaged chat.db keeps its log beside it: the newest messages may be in it alone.
    #[test]
    fn a_corrupt_database_is_put_aside_with_its_log() {
        let dir = std::env::temp_dir().join(format!("pf-relay-aside-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("chat.db"),
            "not a database, but long enough to be looked at as one".repeat(100),
        )
        .unwrap();
        std::fs::write(dir.join("chat.db-wal"), "the log").unwrap();
        assert!(load(&dir.join("chat.json")).unwrap().is_none());
        let kept = std::fs::read_dir(&dir).unwrap().flatten().find(|f| {
            let n = f.file_name().into_string().unwrap();
            n.contains(".bad-") && n.ends_with("-wal")
        });
        assert_eq!(std::fs::read_to_string(kept.expect("kept").path()).unwrap(), "the log");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A save writes only what changed: kept messages keep their row; trims, edits, deletes, appends, keys and a gone
    /// channel all read back as the state. A reordered channel is rewritten and reads back too.
    #[test]
    fn a_save_writes_only_the_changes() {
        let dir = std::env::temp_dir().join(format!("pf-relay-store-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let db = dir.join("chat.db");
        let m = |id: i64, text: &str| json!({ "id": id, "text": text });
        let mut conn: Conn = None;
        let save = |conn: &mut Conn, s: &Value| write_now(&db, conn, &s.to_string()).unwrap();
        let back = || read(&open(&db).unwrap()).unwrap().unwrap();

        let one = json!({ "general": [m(1, "a"), m(2, "b"), m(3, "c"), m(4, "d")], "random": [m(5, "e")],
            "jam:s1": [m(6, "f")], "!voice": ["lounge"], "!board": [] });
        save(&mut conn, &one);
        assert_eq!(back(), one);
        let c = open(&db).unwrap();
        let (n2, n4) = (n_of(&c, 2), n_of(&c, 4));

        // 1 trimmed, 2 edited, 3 deleted, 4 kept, 7 and 8 added; random gone, a key changed and one gone
        let two = json!({ "general": [m(2, "b, edited"), m(4, "d"), m(7, "g"), m(8, "h")], "jam:s1": [m(6, "f")],
            "!voice": ["lounge", "jam"] });
        save(&mut conn, &two);
        assert_eq!(back(), two);
        assert_eq!((n_of(&c, 2), n_of(&c, 4)), (n2, n4), "kept rows stay put");
        assert!(n_of(&c, 7) > n4 && n_of(&c, 8) > n_of(&c, 7));

        // a fresh writer (a restart) reads what's there and goes on from it
        let mut fresh: Conn = None;
        let three = json!({ "general": [m(8, "h"), m(4, "d")], "jam:s1": [m(6, "f"), m(9, "i")], "!voice": [] });
        save(&mut fresh, &three);
        assert_eq!(back(), three, "a reorder rewrites the channel");
        drop(c);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
