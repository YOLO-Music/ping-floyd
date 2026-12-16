// A hosted room's storage (#504): chat.db, SQLite (node:sqlite, built into Electron's Node), beside the old chat.json.
// Each change writes its own rows, never the whole history: a message is one INSERT, a ban one meta row. host.js keeps
// what it reads in memory; this mirrors each change to disk as it happens.
// Tables: chat (one row per message, n = order) and meta (each "!…" value chat.json had: '!channels', '!board', …).
const fs = require('fs');
const { DatabaseSync } = require('node:sqlite');

const CORRUPT = [11, 26]; // SQLITE_CORRUPT, SQLITE_NOTADB (the primary code: an extended one, e.g. 779 CORRUPT_INDEX, ends in it)

// dbFile: the database; busy(e): the error that refuses to host (a file held by a virus scanner must never start empty)
function openStore(dbFile, busy) {
  let db;
  const open = () => {
    db = new DatabaseSync(dbFile);
    db.exec(`PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;
      CREATE TABLE IF NOT EXISTS chat (n INTEGER PRIMARY KEY, channel TEXT NOT NULL, msg TEXT NOT NULL);
      CREATE INDEX IF NOT EXISTS chat_by_channel ON chat (channel);
      CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;`);
  };
  const rows = new WeakMap(); // a message object in host.js's memory -> its row's n
  // what's stored, in chat.json's shape ({ channel: [msgs], '!key': value }), or null when nothing was ever stored
  const read = () => {
    const meta = Object.fromEntries(
      db
        .prepare('SELECT key, value FROM meta')
        .all()
        .map((r) => [r.key, JSON.parse(r.value)])
    );
    if (!meta['!channels']) return null;
    const { '!channels': channels, ...rest } = meta;
    const data = Object.fromEntries(channels.map((c) => [c, []]));
    for (const r of db.prepare('SELECT n, channel, msg FROM chat ORDER BY n').iterate()) {
      const m = JSON.parse(r.msg);
      rows.set(m, r.n);
      (data[r.channel] ??= []).push(m); // a song's chat (jam:<id>) has no '!channels' entry
    }
    return { ...data, ...rest };
  };
  let data;
  try {
    open();
    data = read();
  } catch (e) {
    try {
      db?.close();
    } catch {}
    if (!CORRUPT.includes(e.errcode & 0xff) && !(e instanceof SyntaxError)) throw busy(e); // SyntaxError: a row that isn't JSON
    // corrupt (a disk that lost a write): kept aside under its own name, so an older .bad is never replaced
    const bad = `${dbFile}.bad-${Date.now()}`;
    console.error('chat history unreadable, kept as', bad, e);
    try {
      fs.renameSync(dbFile, bad);
      for (const x of ['-wal', '-shm']) fs.rmSync(dbFile + x, { force: true });
      open();
    } catch (err) {
      throw busy(err);
    }
    data = null;
  }

  let closed = false;
  // a failed write is logged, never thrown: the message still reaches everyone (memory has it), as a failed save did.
  // shortcut: a failed row isn't retried (SQLite retries its own locks); queue failed writes if they're ever seen
  const write = (f) => {
    if (closed) return;
    try {
      f();
    } catch (e) {
      console.error('chat save failed', e);
    }
  };
  const insert = db.prepare('INSERT INTO chat (channel, msg) VALUES (?, ?) RETURNING n');
  const add = (channel, m) => rows.set(m, insert.get(channel, JSON.stringify(m)).n);
  return {
    data, // null: a new chat.db (import chat.json, then save everything)
    // the first start: everything host.js loaded, in one transaction. Thrown when it fails: hosting refuses, so chat.json
    // stays for the next start and nothing is written on top of a half-made chat.db
    saveAll: (state) => {
      db.exec('BEGIN');
      try {
        db.exec('DELETE FROM chat; DELETE FROM meta');
        for (const [k, v] of Object.entries(state)) if (k.startsWith('!')) db.prepare('INSERT INTO meta VALUES (?, ?)').run(k, JSON.stringify(v));
        for (const [c, msgs] of Object.entries(state)) if (!c.startsWith('!')) for (const m of msgs) add(c, m);
        db.exec('COMMIT');
      } catch (e) {
        if (db.isTransaction) db.exec('ROLLBACK');
        throw e;
      }
    },
    put: (key, value) =>
      write(() => (value === undefined ? db.prepare('DELETE FROM meta WHERE key = ?').run(key) : db.prepare('INSERT OR REPLACE INTO meta VALUES (?, ?)').run(key, JSON.stringify(value)))),
    add: (channel, m) => write(() => add(channel, m)),
    // a message changed (an edit, a reaction, a dropped preview): its row now holds next
    replace: (old, next) =>
      write(() => {
        const n = rows.get(old);
        if (n === undefined) return;
        db.prepare('UPDATE chat SET msg = ? WHERE n = ?').run(JSON.stringify(next), n);
        rows.set(next, n);
      }),
    remove: (msgs) => write(() => msgs.forEach((m) => rows.has(m) && db.prepare('DELETE FROM chat WHERE n = ?').run(rows.get(m)))),
    drop: (channel) => write(() => db.prepare('DELETE FROM chat WHERE channel = ?').run(channel)),
    // every write is already on disk (WAL): closing ends them, as a quit does
    close: () => {
      if (closed) return;
      closed = true;
      try {
        db.close();
      } catch {}
    }
  };
}

module.exports = { openStore };
