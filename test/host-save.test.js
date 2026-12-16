// host.ts's chat storage (chat.db, and importing chat.json) when the disk misbehaves, and the jam upload ticket's expiry and size checks
const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const os = require('os');
const path = require('path');
const WebSocket = require('ws');
const { startHost } = require('../desktop/host.ts');
const { openStore } = require('../desktop/host-store.ts');
const { DatabaseSync } = require('node:sqlite');
const { JAM } = require('../shared/rules.ts');

const PORT = 17778 + (Number(process.env.PF_PORT_OFFSET) || 0); // host.test.js has 17777 + the offset: both run at once
const tmp = () => fs.mkdtempSync(path.join(os.tmpdir(), 'pf-save-'));
const wait = (ms) => new Promise((r) => setTimeout(r, ms));
const hosts = new Set();
const host = async (dataFile) => {
  const h = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile });
  hosts.add(h);
  await h.ready;
  return h;
};
test.afterEach(() =>
  Promise.all(
    [...hosts].map((h) => {
      hosts.delete(h);
      return h.close();
    })
  )
);

// joined as alice; next(t) resolves with the next message of type t
async function client() {
  const ws = new WebSocket(`ws://127.0.0.1:${PORT}`),
    inbox = [],
    waiters = [];
  ws.on('message', (raw) => {
    const m = JSON.parse(raw),
      i = waiters.findIndex((w) => w.t === m.t);
    if (i >= 0) waiters.splice(i, 1)[0].res(m);
    else inbox.push(m);
  });
  const next = (t) => {
    const i = inbox.findIndex((m) => m.t === t);
    return i >= 0 ? Promise.resolve(inbox.splice(i, 1)[0]) : new Promise((res) => waiters.push({ t, res }));
  };
  await new Promise((r) => ws.once('open', r));
  const send = (m) => ws.send(JSON.stringify(m));
  send({ t: 'join', name: 'alice', password: 'pw' });
  await next('welcome');
  return {
    send,
    next,
    chat: async (text) => {
      send({ t: 'chat', channel: 'general', text });
      while ((await next('chat')).msg.text !== text);
    }
  };
}
// what the host stored (chat.db), in chat.json's shape
const stored = (df) => {
  const s = openStore(df.replace(/\.json$/, '.db'), (e) => e);
  s.close();
  return s.data;
};
const texts = (file) => stored(file).general.map((m) => m.text);

test('chat.db (#504): each message is on disk as it is sent, no save at quit needed; after flush() nothing more is written', async (t) => {
  const dir = tmp(),
    df = path.join(dir, 'chat.json');
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const h = await host(df),
    a = await client();
  await a.chat('one');
  assert.deepEqual(texts(df), ['one'], 'read by another connection while the host runs: a crash now keeps it');
  h.flush(); // the app quitting
  await a.chat('two'); // still reaches everyone, never written
  assert.deepEqual(texts(df), ['one']);
  assert.equal(fs.existsSync(df), false, 'no chat.json any more');
});

test('chat.json from before chat.db is imported once (channels, messages, the board), then kept as chat.json.imported', async (t) => {
  const dir = tmp(),
    df = path.join(dir, 'chat.json');
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const sound = { name: 'boing', url: 'https://www.myinstants.com/media/sounds/boing.mp3' };
  fs.writeFileSync(df, JSON.stringify({ general: [{ id: 4, from: 2, name: 'bob', text: 'old', ts: 1 }], mine: [], random: [], '!board': [sound] }));
  let h = await host(df);
  hosts.delete(h);
  await h.close();
  await wait(50); // the rename is async
  assert.deepEqual(
    fs.readdirSync(dir).filter((f) => f.startsWith('chat.json')),
    ['chat.json.imported']
  );
  fs.writeFileSync(df, JSON.stringify({ general: [{ id: 9, text: 'never read' }] })); // chat.db says it was imported
  h = await host(df);
  const a = await client();
  a.send({ t: 'chat', channel: 'general', text: 'new' });
  assert.equal((await a.next('chat')).msg.id, 5, 'ids go on after the imported ones');
  assert.deepEqual(texts(df), ['old', 'new']);
  assert.deepEqual(
    Object.keys(stored(df)).filter((k) => !k.startsWith('!')),
    ['general', 'mine', 'random'],
    'channels in their order, the empty one too'
  );
  assert.deepEqual(stored(df)['!board'], [sound]);
});

test('an import that fails refuses to host and leaves chat.json where it was: the next start imports it', async (t) => {
  const dir = tmp(),
    df = path.join(dir, 'chat.json');
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  fs.writeFileSync(df, JSON.stringify({ general: [{ id: 1, from: 1, name: 'bob', text: 'months of chat' }] }));
  const { exec } = DatabaseSync.prototype;
  DatabaseSync.prototype.exec = function (sql) {
    if (sql === 'BEGIN') throw Object.assign(new Error('disk full'), { errcode: 13 });
    return exec.call(this, sql);
  };
  t.after(() => {
    DatabaseSync.prototype.exec = exec;
  });
  assert.throws(() => startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile: df }), /Couldn't read the chat history \(disk full\)/);
  DatabaseSync.prototype.exec = exec;
  await wait(50); // a rename would be async
  assert.ok(fs.existsSync(df), 'chat.json kept');
  await host(df);
  await client();
  assert.deepEqual(texts(df), ['months of chat']);
});

test('a corrupt chat.db is kept aside as chat.db.bad-<time>; hosting starts empty', async (t) => {
  const dir = tmp(),
    df = path.join(dir, 'chat.json'),
    db = path.join(dir, 'chat.db');
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  fs.writeFileSync(db, 'not a database at all, but long enough to have a header');
  await host(df);
  hosts.forEach((h) => h.flush());
  // a row that isn't JSON (a disk that lost part of a write): set aside too, never a host that can't start
  const raw = new DatabaseSync(db);
  raw.exec(`INSERT INTO chat (channel, msg) VALUES ('general', '{"half')`);
  raw.close();
  await Promise.all([...hosts].map((h) => (hosts.delete(h), h.close())));
  await host(df);
  const bad = fs.readdirSync(dir).filter((f) => f.startsWith('chat.db.bad-'));
  assert.equal(bad.length, 2);
  assert.ok(bad.some((f) => fs.readFileSync(path.join(dir, f), 'utf8') === 'not a database at all, but long enough to have a header'));
  const a = await client();
  await a.chat('fresh');
  assert.deepEqual(texts(df), ['fresh']);
});

// #522: a virus scanner holds chat.json at start. Hosting refuses (nothing listens, nothing saves), so the history survives.
test('chat.json held at start (EBUSY read, or a corrupt one that cannot be set aside): hosting refuses, the file survives', async (t) => {
  const dir = tmp(),
    df = path.join(dir, 'chat.json'),
    old = JSON.stringify({ general: [{ id: 1, from: 1, name: 'bob', text: 'months of chat' }] });
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const { readFileSync, renameSync } = fs;
  const fail = (code) => {
    throw Object.assign(new Error(code), { code });
  };
  t.after(() => Object.assign(fs, { readFileSync, renameSync }));

  fs.writeFileSync(df, old);
  fs.readFileSync = (f, ...rest) => (f === df ? fail('EBUSY') : readFileSync(f, ...rest));
  assert.throws(() => startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile: df }), /Couldn't read the chat history \(EBUSY\)/);
  fs.readFileSync = readFileSync;
  assert.equal(fs.readFileSync(df, 'utf8'), old);

  // a stale .quit that can't be moved over chat.json: refused too (not a session saved to the older file)
  fs.writeFileSync(`${df}.quit`, old);
  fs.renameSync = (from, to) => (from === `${df}.quit` ? fail('EPERM') : renameSync(from, to));
  assert.throws(() => startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile: df }), /\(EPERM\)/);
  fs.renameSync = renameSync;
  fs.rmSync(`${df}.quit`);

  // corrupt, and the scanner blocks setting it aside: refused, the file stays as it was
  fs.writeFileSync(df, '{"general":[{"text":"half-writ');
  fs.renameSync = (from, to) => (from === df ? fail('EBUSY') : renameSync(from, to));
  assert.throws(() => startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile: df }), /\(EBUSY\)/);
  fs.renameSync = renameSync;
  assert.deepEqual(
    fs.readdirSync(dir).filter((f) => f.startsWith('chat.json')),
    ['chat.json']
  );
  assert.equal(fs.readFileSync(df, 'utf8'), '{"general":[{"text":"half-writ');

  // released: hosting again loads the history and a new message is added to it
  fs.writeFileSync(df, old);
  const h = await host(df),
    a = await client();
  await a.chat('new');
  h.flush();
  assert.deepEqual(texts(df), ['months of chat', 'new']);
});

test('a second corrupt chat.json never replaces an older .bad copy', async (t) => {
  const dir = tmp(),
    df = path.join(dir, 'chat.json');
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  for (const junk of ['{"one', '{"two']) {
    fs.writeFileSync(df, junk);
    for (const f of fs.readdirSync(dir)) if (f.startsWith('chat.db')) fs.rmSync(path.join(dir, f)); // each a first start with chat.db
    const h = await host(df);
    hosts.delete(h);
    await h.close();
    await wait(2); // a new Date.now() for the next copy's name
  }
  const bad = fs.readdirSync(dir).filter((f) => f.startsWith('chat.json.bad-'));
  assert.deepEqual(bad.map((f) => fs.readFileSync(path.join(dir, f), 'utf8')).sort(), ['{"one', '{"two']);
});

test('jam upload tickets: an expired one is refused (403); a Content-Length past its size is refused (413) and writes nothing', async (t) => {
  const dir = tmp(),
    df = path.join(dir, 'chat.json'),
    jamDir = path.join(dir, 'jam');
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  await host(df);
  const a = await client(),
    base = `http://127.0.0.1:${PORT}`,
    bytes = Buffer.alloc(2000, 7);
  let req = 0;
  const ticket = async () => {
    a.send({ t: 'jam', do: 'riff', req: ++req, channel: 'general', size: bytes.length, length: 2.5, peaks: [0.5] });
    const m = await a.next('jamTicket');
    assert.ok(m.ticket, m.error);
    return m.ticket;
  };
  const expired = await ticket(),
    now = Date.now;
  Date.now = () => now() + JAM.TICKET_MS + 1000;
  let r;
  try {
    r = await fetch(`${base}/jam/${expired}`, { method: 'POST', body: bytes });
  } finally {
    Date.now = now;
  }
  assert.equal(r.status, 403);
  assert.match(await r.text(), /expired/);

  const big = await ticket();
  r = await fetch(`${base}/jam/${big}`, { method: 'POST', body: Buffer.concat([bytes, Buffer.alloc(1)]) });
  assert.equal(r.status, 413);
  await wait(100);
  assert.deepEqual(fs.existsSync(jamDir) ? fs.readdirSync(jamDir) : [], [], 'nothing written in jam/');
  // both tickets spent: the right bytes on either are refused too
  for (const tk of [expired, big]) assert.equal((await fetch(`${base}/jam/${tk}`, { method: 'POST', body: bytes })).status, 403);
});
