//! `chat.db`: the room's history and settings in SQLite, the same tables today's host writes (#504): `chat` (one row a
//! message, `n` = order, `channel`, `msg` JSON) and `meta` (each "!key" value, plus `!channels`, the text channels in
//! order). It is read into chat.json's shape (ADR-040: `{ channel: [msgs], '!key': value }`), which the room keeps in
//! memory. A first start with no chat.db imports a chat.json beside it once (renamed `.imported`). Saves are asynchronous
//! and coalesced (only the newest state is written, in one transaction); `flush()` writes the last state at quit. A
//! database that is corrupt is kept aside as `.bad-<ms>`; one that can't be opened or read refuses to host (starting
//! empty would let the next message overwrite the history).
//! shortcut: a save rewrites every row (one transaction), where host.ts writes a row per change; fine at 1000 messages a
//! channel, change to a diff if saves are ever seen to take long.
use std::{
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

/// Everything in one transaction: the whole state replaces what was stored.
fn write_all(c: &mut rusqlite::Connection, state: &Value) -> rusqlite::Result<()> {
    let Some(o) = state.as_object() else { return Ok(()) };
    let tx = c.transaction()?;
    tx.execute_batch("DELETE FROM chat; DELETE FROM meta")?;
    let channels: Vec<&String> = o
        .keys()
        .filter(|k| !k.starts_with('!') && !k.starts_with("jam:"))
        .collect();
    tx.execute(
        "INSERT INTO meta VALUES ('!channels', ?)",
        [serde_json::to_string(&channels).unwrap_or_default()],
    )?;
    for (k, v) in o {
        if k.starts_with('!') {
            tx.execute("INSERT OR REPLACE INTO meta VALUES (?, ?)", [k, &v.to_string()])?;
        } else if let Some(msgs) = v.as_array() {
            let mut ins = tx.prepare_cached("INSERT INTO chat (channel, msg) VALUES (?, ?)")?;
            for m in msgs {
                ins.execute([k, &m.to_string()])?;
            }
        }
    }
    tx.commit()
}

/// Reads the saved state, or `None` when there is none. A first start imports chat.json.
pub fn load(data_file: &Path) -> Result<Option<Value>, Busy> {
    let db = db_path(data_file);
    let attempt = || -> rusqlite::Result<Option<Value>> { read(&open(&db)?) };
    match attempt() {
        Ok(Some(v)) => return Ok(Some(v)),
        Ok(None) => {}
        Err(e) if corrupt(&e) => {
            // corrupt (a disk that lost a write): kept aside under its own name, so an older .bad is never replaced
            let bad = sibling(&db, &format!(".bad-{}", now_ms()));
            tracing::error!("chat history unreadable, kept as {}", bad.display());
            std::fs::rename(&db, bad).map_err(|e| Busy(e.to_string()))?;
            for x in ["-wal", "-shm"] {
                let _ = std::fs::remove_file(sibling(&db, x));
            }
        }
        Err(e) => return Err(Busy(e.to_string())),
    }
    // no chat.db yet: chat.json from before is imported once, all saved in one go (it stays, renamed, for good)
    let legacy = legacy_load(data_file)?;
    if let Some(state) = &legacy {
        let mut c = open(&db).map_err(|e| Busy(e.to_string()))?;
        write_all(&mut c, state).map_err(|e| Busy(e.to_string()))?;
        drop(c);
        let _ = std::fs::rename(data_file, sibling(data_file, ".imported"));
    }
    Ok(legacy)
}

fn write_now(db: &Path, text: &str) -> Result<(), String> {
    let state: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let mut c = open(db).map_err(|e| e.to_string())?;
    write_all(&mut c, &state).map_err(|e| e.to_string())
}

/// The writer: `save` replaces any state still waiting, so a busy room never queues writes.
pub struct Saver {
    path: PathBuf,
    tx: watch::Sender<Option<Arc<String>>>,
    task: tokio::task::JoinHandle<()>,
}

impl Saver {
    pub fn start(data_file: PathBuf) -> Self {
        let path = db_path(&data_file);
        let (tx, mut rx) = watch::channel(None::<Arc<String>>);
        let p = path.clone();
        let task = tokio::spawn(async move {
            while rx.changed().await.is_ok() {
                let Some(text) = rx.borrow_and_update().clone() else {
                    continue;
                };
                let p = p.clone();
                // one write at a time; whatever arrived meanwhile is the next one
                let done = tokio::task::spawn_blocking(move || write_now(&p, &text)).await;
                if !matches!(done, Ok(Ok(()))) {
                    tracing::error!("chat save failed");
                }
            }
        });
        Self { path, tx, task }
    }

    pub fn save(&self, text: String) {
        self.tx.send_replace(Some(Arc::new(text)));
    }

    /// Quitting: the last state is on disk when this returns, and nothing is written after it.
    pub async fn flush(self, last: Option<String>) {
        let Self { path, tx, task, .. } = self;
        drop(tx);
        let _ = task.await; // finishes a write in progress; the sender is gone, so the loop ends
        if let Some(text) = last
            && !matches!(
                tokio::task::spawn_blocking(move || write_now(&path, &text)).await,
                Ok(Ok(()))
            )
        {
            tracing::error!("chat save at quit failed");
        }
    }
}
