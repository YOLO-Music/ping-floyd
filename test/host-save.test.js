// host.js's chat saves (save/flush) when the disk misbehaves, and the jam upload ticket's expiry and size checks
const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const os = require('os');
const path = require('path');
const WebSocket = require('ws');
const { startHost } = require('../desktop/host');
const { JAM } = require('../shared/rules');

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
const texts = (file) => JSON.parse(fs.readFileSync(file, 'utf8')).general.map((m) => m.text);

test('chat.json held 5 times (EBUSY): the save gives up, flush() at quit still writes the message', async (t) => {
  const dir = tmp(),
    df = path.join(dir, 'chat.json');
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const h = await host(df),
    a = await client();
  const rename = fs.renameSync;
  let busy = 0;
  fs.renameSync = (from, to) => {
    if (from === `${df}.tmp`) {
      busy++;
      throw Object.assign(new Error('busy'), { code: 'EBUSY' });
    }
    return rename(from, to);
  };
  t.after(() => {
    fs.renameSync = rename;
  });
  await a.chat('held');
  for (let i = 0; busy < 5 && i < 100; i++) await wait(50); // its backoff: 50 + 100 + 200 + 400 ms
  await wait(100);
  assert.equal(busy, 5, 'tried 5 times, then gave up');
  assert.equal(fs.existsSync(df), false, 'nothing landed');
  fs.renameSync = rename;
  h.flush();
  assert.deepEqual(texts(df), ['held']);
  assert.equal(fs.existsSync(`${df}.quit`), false);
});

test('flush() while a save is still writing: chat.json is the newest state, the older .tmp never replaces it', async (t) => {
  const dir = tmp(),
    df = path.join(dir, 'chat.json');
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const h = await host(df),
    a = await client();
  const writeFile = fs.promises.writeFile;
  let release, started;
  const gate = new Promise((r) => {
      release = r;
    }),
    writing = new Promise((r) => {
      started = r;
    });
  fs.promises.writeFile = async (f, ...rest) => {
    if (f === `${df}.tmp`) {
      started();
      await gate;
    }
    return writeFile(f, ...rest);
  };
  t.after(() => {
    fs.promises.writeFile = writeFile;
    release();
  });
  await a.chat('one'); // its save is now writing a snapshot with only "one"
  await writing;
  await a.chat('two'); // coalesced: waits for the first write
  h.flush();
  assert.deepEqual(texts(df), ['one', 'two']);
  release();
  hosts.delete(h);
  await h.close(); // waits for the pending save
  assert.deepEqual(texts(df), ['one', 'two'], 'the older snapshot never put back');
  assert.deepEqual(fs.readdirSync(dir), ['chat.json'], 'no .tmp or .quit left');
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
