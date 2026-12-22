//! SQLite for the jam room: the songs we got, the take journal and the outbox (jam-next.md §1.1).
//!
//! Native: SQLite (rusqlite, bundled). wasm32: the same API over in-memory maps, gone with the page.

use serde_json::Value;

use super::pass::Pass;

#[cfg(not(target_arch = "wasm32"))]
pub use sql::JamDb;

#[cfg(target_arch = "wasm32")]
pub use mem::JamDb;

/// A database read or write that failed.
#[derive(Debug, thiserror::Error)]
pub enum DbError {
    #[cfg(not(target_arch = "wasm32"))]
    #[error("jam database: {0}")]
    Sql(#[from] rusqlite::Error),
    #[error("jam database: a bad row: {0}")]
    Json(#[from] serde_json::Error),
}

/// A song as we keep it: the last JSON we got, the song as it was when we last closed it, when it was last opened (ms).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SongRow {
    pub json: String,
    pub seen: Option<String>,
    pub opened: Option<u64>,
}

/// A take in the journal; `track` null: a new track; `punch` null: none.
#[derive(Debug, Clone, PartialEq)]
pub struct TakeRow {
    pub id: String,
    pub room: String,
    pub song: String,
    pub track: Value,
    pub start: i64,
    pub punch: Value,
    pub passes: Vec<Pass>,
    pub state: String,
    pub err: Option<String>,
}

/// An outbox entry: what to send to `room`, how often it failed, and not before when (ms).
#[derive(Debug, Clone, PartialEq)]
pub struct OutRow {
    pub id: i64,
    pub room: String,
    pub kind: String,
    pub payload: Value,
    pub tries: u32,
    pub next_at: u64,
}

#[cfg(not(target_arch = "wasm32"))]
mod sql {
    use std::path::Path;

    use rusqlite::{Connection, OptionalExtension, Row, params};
    use serde_json::Value;

    use super::{DbError, OutRow, SongRow, TakeRow};

    const SCHEMA: &str = "
        CREATE TABLE IF NOT EXISTS jam_song (room TEXT NOT NULL, id TEXT NOT NULL, json TEXT NOT NULL,
            seen_json TEXT, opened INTEGER, PRIMARY KEY (room, id));
        CREATE TABLE IF NOT EXISTS jam_take (id TEXT PRIMARY KEY, room TEXT NOT NULL, song TEXT NOT NULL, track TEXT,
            start INTEGER NOT NULL, punch TEXT, passes TEXT NOT NULL, state TEXT NOT NULL, err TEXT);
        CREATE TABLE IF NOT EXISTS jam_outbox (id INTEGER PRIMARY KEY AUTOINCREMENT, room TEXT NOT NULL,
            kind TEXT NOT NULL, payload TEXT NOT NULL, tries INTEGER NOT NULL, next_at INTEGER NOT NULL);";

    /// The jam room's tables (SQLite).
    pub struct JamDb {
        pub(super) conn: Connection,
    }

    /// JSON text for a column, NULL for null.
    fn json_col(v: &Value) -> Option<String> {
        (!v.is_null()).then(|| v.to_string())
    }

    fn json_of(s: Option<String>) -> Result<Value, DbError> {
        Ok(s.map(|s| serde_json::from_str(&s)).transpose()?.unwrap_or(Value::Null))
    }

    impl JamDb {
        /// Opens (and makes) the database at `path`, WAL; `None`: in memory.
        pub fn open(path: Option<&Path>) -> Result<JamDb, DbError> {
            let conn = match path {
                Some(p) => {
                    let c = Connection::open(p)?;
                    c.pragma_update_and_check(None, "journal_mode", "WAL", |_| Ok(()))?;
                    c
                }
                None => Connection::open_in_memory()?,
            };
            conn.execute_batch(SCHEMA)?;
            Ok(JamDb { conn })
        }

        /// Keeps the last song JSON we got (its seen and opened stay).
        pub fn put_song(&self, room: &str, id: &str, json: &str) -> Result<(), DbError> {
            self.conn.execute(
                "INSERT INTO jam_song (room, id, json) VALUES (?1, ?2, ?3)
                 ON CONFLICT (room, id) DO UPDATE SET json = excluded.json",
                params![room, id, json],
            )?;
            Ok(())
        }

        pub fn song(&self, room: &str, id: &str) -> Result<Option<SongRow>, DbError> {
            Ok(self
                .conn
                .query_row(
                    "SELECT json, seen_json, opened FROM jam_song WHERE room = ?1 AND id = ?2",
                    params![room, id],
                    |r| {
                        Ok(SongRow {
                            json: r.get(0)?,
                            seen: r.get(1)?,
                            opened: r.get(2)?,
                        })
                    },
                )
                .optional()?)
        }

        /// The song as it was when we closed it (what's new next time). A song we don't have: nothing.
        pub fn set_seen(&self, room: &str, id: &str, json: &str) -> Result<(), DbError> {
            self.conn.execute(
                "UPDATE jam_song SET seen_json = ?3 WHERE room = ?1 AND id = ?2",
                params![room, id, json],
            )?;
            Ok(())
        }

        /// When the song was last opened (ms): the cache's LRU.
        pub fn set_opened(&self, room: &str, id: &str, ms: u64) -> Result<(), DbError> {
            self.conn.execute(
                "UPDATE jam_song SET opened = ?3 WHERE room = ?1 AND id = ?2",
                params![room, id, ms],
            )?;
            Ok(())
        }

        /// The room's songs as (id, json), by id.
        pub fn songs(&self, room: &str) -> Result<Vec<(String, String)>, DbError> {
            let mut st = self
                .conn
                .prepare("SELECT id, json FROM jam_song WHERE room = ?1 ORDER BY id")?;
            let rows = st.query_map(params![room], |r| Ok((r.get(0)?, r.get(1)?)))?;
            Ok(rows.collect::<Result<_, _>>()?)
        }

        pub fn drop_song(&self, room: &str, id: &str) -> Result<(), DbError> {
            self.conn
                .execute("DELETE FROM jam_song WHERE room = ?1 AND id = ?2", params![room, id])?;
            Ok(())
        }

        /// Inserts or replaces a take.
        pub fn put_take(&self, t: &TakeRow) -> Result<(), DbError> {
            self.conn.execute(
                "INSERT OR REPLACE INTO jam_take (id, room, song, track, start, punch, passes, state, err)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    t.id,
                    t.room,
                    t.song,
                    json_col(&t.track),
                    t.start,
                    json_col(&t.punch),
                    serde_json::to_string(&t.passes)?,
                    t.state,
                    t.err
                ],
            )?;
            Ok(())
        }

        /// Every take, by id.
        pub fn takes(&self) -> Result<Vec<TakeRow>, DbError> {
            type Raw = (
                String,
                String,
                String,
                Option<String>,
                i64,
                Option<String>,
                String,
                String,
                Option<String>,
            );
            let raw = |r: &Row| -> rusqlite::Result<Raw> {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                    r.get(8)?,
                ))
            };
            let mut st = self
                .conn
                .prepare("SELECT id, room, song, track, start, punch, passes, state, err FROM jam_take ORDER BY id")?;
            let rows = st.query_map([], raw)?.collect::<Result<Vec<_>, _>>()?;
            rows.into_iter()
                .map(|(id, room, song, track, start, punch, passes, state, err)| {
                    Ok(TakeRow {
                        id,
                        room,
                        song,
                        track: json_of(track)?,
                        start,
                        punch: json_of(punch)?,
                        passes: serde_json::from_str(&passes)?,
                        state,
                        err,
                    })
                })
                .collect()
        }

        pub fn set_take_state(&self, id: &str, state: &str, err: Option<&str>) -> Result<(), DbError> {
            self.conn.execute(
                "UPDATE jam_take SET state = ?2, err = ?3 WHERE id = ?1",
                params![id, state, err],
            )?;
            Ok(())
        }

        pub fn drop_take(&self, id: &str) -> Result<(), DbError> {
            self.conn.execute("DELETE FROM jam_take WHERE id = ?1", params![id])?;
            Ok(())
        }

        /// Queues something for `room`; its id (never reused).
        pub fn push_out(&self, room: &str, kind: &str, payload: &Value, next_at: u64) -> Result<i64, DbError> {
            self.conn.execute(
                "INSERT INTO jam_outbox (room, kind, payload, tries, next_at) VALUES (?1, ?2, ?3, 0, ?4)",
                params![room, kind, payload.to_string(), next_at],
            )?;
            Ok(self.conn.last_insert_rowid())
        }

        /// The outbox in the order it was queued. A row that can't be read is left where it is and out of the list
        /// (`unread_out` counts them), so it never holds up the others.
        pub fn outbox(&self) -> Result<Vec<OutRow>, DbError> {
            Ok(self.out_rows()?.into_iter().flatten().collect())
        }

        /// How many of the outbox's rows can't be read.
        pub fn unread_out(&self) -> Result<usize, DbError> {
            Ok(self.out_rows()?.iter().filter(|r| r.is_none()).count())
        }

        fn out_rows(&self) -> Result<Vec<Option<OutRow>>, DbError> {
            let mut st = self
                .conn
                .prepare("SELECT id, room, kind, payload, tries, next_at FROM jam_outbox ORDER BY id")?;
            let row = |r: &rusqlite::Row| {
                Some(OutRow {
                    id: r.get(0).ok()?,
                    room: r.get(1).ok()?,
                    kind: r.get(2).ok()?,
                    payload: serde_json::from_str(&r.get::<_, String>(3).ok()?).ok()?,
                    tries: r.get(4).ok()?,
                    next_at: r.get(5).ok()?,
                })
            };
            Ok(st.query_map([], |r| Ok(row(r)))?.collect::<Result<_, _>>()?)
        }

        pub fn retry_out(&self, id: i64, tries: u32, next_at: u64) -> Result<(), DbError> {
            self.conn.execute(
                "UPDATE jam_outbox SET tries = ?2, next_at = ?3 WHERE id = ?1",
                params![id, tries, next_at],
            )?;
            Ok(())
        }

        /// New words for a queued row, and when it's due; its place in the queue stays.
        pub fn set_out(&self, id: i64, payload: &Value, next_at: u64) -> Result<(), DbError> {
            self.conn.execute(
                "UPDATE jam_outbox SET payload = ?2, next_at = ?3 WHERE id = ?1",
                params![id, payload.to_string(), next_at],
            )?;
            Ok(())
        }

        pub fn drop_out(&self, id: i64) -> Result<(), DbError> {
            self.conn.execute("DELETE FROM jam_outbox WHERE id = ?1", params![id])?;
            Ok(())
        }
    }
}

// Built natively in tests too, so the same round trip checks both.
#[cfg(any(target_arch = "wasm32", test))]
#[allow(clippy::unnecessary_wraps)] // SQLite's API, so callers are the same on both
mod mem {
    use std::cell::RefCell;
    use std::collections::BTreeMap;
    use std::path::Path;

    use serde_json::Value;

    use super::{DbError, OutRow, SongRow, TakeRow};

    #[derive(Default)]
    struct Tables {
        songs: BTreeMap<(String, String), SongRow>,
        takes: BTreeMap<String, TakeRow>,
        outbox: BTreeMap<i64, OutRow>,
        last_out: i64,
    }

    /// The jam room's tables in memory (the web app: nothing outlives the page).
    #[derive(Default)]
    pub struct JamDb {
        t: RefCell<Tables>,
    }

    fn key(room: &str, id: &str) -> (String, String) {
        (room.to_owned(), id.to_owned())
    }

    impl JamDb {
        /// An empty database; the path is ignored.
        pub fn open(_path: Option<&Path>) -> Result<JamDb, DbError> {
            Ok(JamDb::default())
        }

        pub fn put_song(&self, room: &str, id: &str, json: &str) -> Result<(), DbError> {
            let mut t = self.t.borrow_mut();
            let row = t.songs.entry(key(room, id)).or_insert_with(|| SongRow {
                json: String::new(),
                seen: None,
                opened: None,
            });
            json.clone_into(&mut row.json);
            Ok(())
        }

        pub fn song(&self, room: &str, id: &str) -> Result<Option<SongRow>, DbError> {
            Ok(self.t.borrow().songs.get(&key(room, id)).cloned())
        }

        pub fn set_seen(&self, room: &str, id: &str, json: &str) -> Result<(), DbError> {
            if let Some(r) = self.t.borrow_mut().songs.get_mut(&key(room, id)) {
                r.seen = Some(json.to_owned());
            }
            Ok(())
        }

        pub fn set_opened(&self, room: &str, id: &str, ms: u64) -> Result<(), DbError> {
            if let Some(r) = self.t.borrow_mut().songs.get_mut(&key(room, id)) {
                r.opened = Some(ms);
            }
            Ok(())
        }

        pub fn songs(&self, room: &str) -> Result<Vec<(String, String)>, DbError> {
            Ok(self
                .t
                .borrow()
                .songs
                .iter()
                .filter(|((r, _), _)| r == room)
                .map(|((_, id), s)| (id.clone(), s.json.clone()))
                .collect())
        }

        pub fn drop_song(&self, room: &str, id: &str) -> Result<(), DbError> {
            self.t.borrow_mut().songs.remove(&key(room, id));
            Ok(())
        }

        pub fn put_take(&self, t: &TakeRow) -> Result<(), DbError> {
            self.t.borrow_mut().takes.insert(t.id.clone(), t.clone());
            Ok(())
        }

        pub fn takes(&self) -> Result<Vec<TakeRow>, DbError> {
            Ok(self.t.borrow().takes.values().cloned().collect())
        }

        pub fn set_take_state(&self, id: &str, state: &str, err: Option<&str>) -> Result<(), DbError> {
            if let Some(r) = self.t.borrow_mut().takes.get_mut(id) {
                state.clone_into(&mut r.state);
                r.err = err.map(str::to_owned);
            }
            Ok(())
        }

        pub fn drop_take(&self, id: &str) -> Result<(), DbError> {
            self.t.borrow_mut().takes.remove(id);
            Ok(())
        }

        pub fn push_out(&self, room: &str, kind: &str, payload: &Value, next_at: u64) -> Result<i64, DbError> {
            let mut t = self.t.borrow_mut();
            t.last_out += 1;
            let id = t.last_out;
            t.outbox.insert(
                id,
                OutRow {
                    id,
                    room: room.to_owned(),
                    kind: kind.to_owned(),
                    payload: payload.clone(),
                    tries: 0,
                    next_at,
                },
            );
            Ok(id)
        }

        pub fn outbox(&self) -> Result<Vec<OutRow>, DbError> {
            Ok(self.t.borrow().outbox.values().cloned().collect())
        }

        #[allow(clippy::unused_self)] // as the SQLite one
        pub fn unread_out(&self) -> Result<usize, DbError> {
            Ok(0)
        }

        pub fn retry_out(&self, id: i64, tries: u32, next_at: u64) -> Result<(), DbError> {
            if let Some(r) = self.t.borrow_mut().outbox.get_mut(&id) {
                r.tries = tries;
                r.next_at = next_at;
            }
            Ok(())
        }

        pub fn set_out(&self, id: i64, payload: &Value, next_at: u64) -> Result<(), DbError> {
            if let Some(r) = self.t.borrow_mut().outbox.get_mut(&id) {
                r.payload = payload.clone();
                r.next_at = next_at;
            }
            Ok(())
        }

        pub fn drop_out(&self, id: i64) -> Result<(), DbError> {
            self.t.borrow_mut().outbox.remove(&id);
            Ok(())
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use serde_json::json;

    use super::{OutRow, SongRow, TakeRow, mem, sql};
    use crate::jam::pass::Pass;

    fn take(id: &str) -> TakeRow {
        TakeRow {
            id: id.into(),
            room: "r".into(),
            song: "s1".into(),
            track: json!(3),
            start: 96_000,
            punch: json!({"start": 1, "end": 2}),
            passes: vec![Pass {
                start: 96_000.0,
                at: 0.0,
                length: 48_000.5,
            }],
            state: "recording".into(),
            err: None,
        }
    }

    // One body for both backends: they must agree.
    macro_rules! round_trip {
        ($db:expr) => {{
            let db = $db;
            db.put_song("r", "s1", "{\"v\":1}").unwrap();
            db.put_song("r", "s0", "{}").unwrap();
            db.put_song("other", "s1", "{}").unwrap();
            db.set_seen("r", "s1", "{\"v\":0}").unwrap();
            db.set_opened("r", "s1", 1_700_000_000_000).unwrap();
            db.put_song("r", "s1", "{\"v\":2}").unwrap();
            assert_eq!(
                db.song("r", "s1").unwrap(),
                Some(SongRow {
                    json: "{\"v\":2}".into(),
                    seen: Some("{\"v\":0}".into()),
                    opened: Some(1_700_000_000_000)
                })
            );
            assert_eq!(db.song("r", "nope").unwrap(), None);
            db.set_seen("r", "nope", "{}").unwrap();
            assert_eq!(db.song("r", "nope").unwrap(), None);
            assert_eq!(
                db.songs("r").unwrap(),
                vec![("s0".into(), "{}".into()), ("s1".into(), "{\"v\":2}".into())]
            );
            db.drop_song("r", "s0").unwrap();
            assert_eq!(db.songs("r").unwrap().len(), 1);
            assert_eq!(db.songs("other").unwrap().len(), 1);

            let mut b = take("b");
            b.track = json!(null);
            b.punch = json!(null);
            b.passes = vec![];
            db.put_take(&b).unwrap();
            db.put_take(&take("a")).unwrap();
            assert_eq!(db.takes().unwrap(), vec![take("a"), b.clone()]);
            db.set_take_state("a", "failed", Some("That song is gone.")).unwrap();
            let mut a = take("a");
            a.state = "failed".into();
            a.err = Some("That song is gone.".into());
            assert_eq!(db.takes().unwrap()[0], a);
            db.put_take(&take("a")).unwrap();
            assert_eq!(db.takes().unwrap()[0], take("a"));
            db.drop_take("a").unwrap();
            assert_eq!(db.takes().unwrap(), vec![b]);

            let one = db.push_out("r", "take", &json!({"id": "a"}), 5).unwrap();
            let two = db.push_out("r", "take", &json!({"id": "b"}), 0).unwrap();
            assert!(two > one);
            db.retry_out(one, 2, 1).unwrap();
            db.set_out(one, &json!({"id": "a"}), 40_000).unwrap();
            assert_eq!(
                db.outbox().unwrap(),
                vec![
                    OutRow {
                        id: one,
                        room: "r".into(),
                        kind: "take".into(),
                        payload: json!({"id": "a"}),
                        tries: 2,
                        next_at: 40_000
                    },
                    OutRow {
                        id: two,
                        room: "r".into(),
                        kind: "take".into(),
                        payload: json!({"id": "b"}),
                        tries: 0,
                        next_at: 0
                    },
                ]
            );
            db.drop_out(two).unwrap();
            let three = db.push_out("r", "x", &json!(1), 0).unwrap();
            assert!(three > two, "ids are never reused");
            assert_eq!(db.outbox().unwrap().len(), 2);
        }};
    }

    #[test]
    fn sqlite_round_trip() {
        round_trip!(sql::JamDb::open(None).unwrap());
    }

    #[test]
    fn memory_round_trip() {
        round_trip!(mem::JamDb::open(None).unwrap());
    }

    #[test]
    fn a_row_that_cant_be_read_is_counted_and_never_holds_up_the_others() {
        let db = sql::JamDb::open(None).unwrap();
        db.push_out("r", "file", &json!({}), 0).unwrap();
        let bad = db.push_out("r", "file", &json!({}), 0).unwrap();
        db.push_out("r", "file", &json!({}), 0).unwrap();
        db.conn
            .execute("UPDATE jam_outbox SET payload = '{half' WHERE id = ?1", [bad])
            .unwrap();
        assert_eq!(db.outbox().unwrap().iter().map(|r| r.id).collect::<Vec<_>>(), [1, 3]);
        assert_eq!(db.unread_out().unwrap(), 1);
        assert_eq!(mem::JamDb::open(None).unwrap().unread_out().unwrap(), 0);
    }

    #[test]
    fn a_file_survives_reopening() {
        let dir = std::env::temp_dir().join(format!(
            "pf-jamdb-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("jam.db");
        {
            let db = sql::JamDb::open(Some(&path)).unwrap();
            db.put_song("r", "s", "{}").unwrap();
            db.put_take(&take("t")).unwrap();
            db.push_out("r", "take", &json!({"id": "t"}), 7).unwrap();
        }
        let db = sql::JamDb::open(Some(&path)).unwrap();
        assert_eq!(db.song("r", "s").unwrap().map(|s| s.json), Some("{}".into()));
        assert_eq!(db.takes().unwrap(), vec![take("t")]);
        assert_eq!(db.outbox().unwrap()[0].next_at, 7);
        drop(db);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn native_db_is_send() {
        fn send<T: Send>() {}
        send::<sql::JamDb>();
    }
}
