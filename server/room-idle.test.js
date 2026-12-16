// The room's idle deletion and the strangers' socket limit, on a room server of their own: their waits (~20 s) run beside room.test.js.
const test = require('node:test');
const assert = require('node:assert');
const { unstable_dev } = require('wrangler');
const { client } = require('./test-client');
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

test("a room nobody joins for its idle time is deleted (chat and password), even with a stranger's socket that never joined; such sockets go after JOIN_WAIT_MS; old fails rows are swept, lockouts kept; an account not seen for it leaves the Offline list (#610)", async () => {
  const idle = await unstable_dev('worker.ts', {
    config: 'wrangler.toml',
    ip: '127.0.0.1',
    persist: false,
    logLevel: 'error',
    vars: { ROOM_IDLE_MS: '1000', JOIN_WAIT_MS: '500', SWEEP_ODDS: '1', FAILS_KEEP_MS: '1' }, // every wrong password sweeps
    experimental: { disableExperimentalWarning: true }
  });
  const { port } = idle;
  const opened = (c) => new Promise((r) => c.ws.once('open', r));
  try {
    const a = client('old', { port });
    await a.join('alice', 'pw');
    await a.next('welcome');
    a.send({ t: 'chat', channel: 'general', text: 'remember me' });
    await a.next('chat');
    const lurker = client('old', { ip: '198.51.100.7', port }); // never joins
    await opened(lurker);
    a.ws.close();
    await sleep(3000);
    await lurker.closed; // closed with the room, not keeping it
    const b = client('old', { port });
    await b.join('bob', 'another'); // a new room again: the first join picks the password
    const wb = await b.next('welcome');
    assert.deepEqual(wb.history.general, []);
    assert.ok(wb.key);
    b.ws.close();

    // a socket that hasn't joined within JOIN_WAIT_MS is closed when its address opens another
    const s1 = client('wait', { ip: '198.51.100.8', port });
    await opened(s1);
    await sleep(700);
    const s2 = client('wait', { ip: '198.51.100.8', port });
    await s1.closed;
    s2.ws.close();

    const owner = client('sweep', { port });
    await owner.join('owner', 'right');
    await owner.next('welcome');
    const tryJoin = async (ip, password) => {
      const c = client('sweep', { ip, port });
      await c.join('m', password);
      const m = await Promise.race([c.next('error'), c.next('welcome')]);
      c.ws.close();
      return m.msg ?? 'welcome';
    };
    for (let i = 0; i < 4; i++) assert.equal(await tryJoin('203.0.113.1', 'wrong'), 'Wrong password');
    for (let i = 0; i < 5; i++) assert.equal(await tryJoin('203.0.113.3', 'wrong'), 'Wrong password'); // locked out now
    await sleep(10);
    assert.equal(await tryJoin('203.0.113.2', 'wrong'), 'Wrong password'); // its sweep forgets .1's 4 tries, untouched for > 1 ms
    assert.equal(await tryJoin('203.0.113.1', 'wrong'), 'Wrong password'); // a 1st try again, not a 5th
    assert.equal(await tryJoin('203.0.113.1', 'right'), 'welcome');
    assert.match(await tryJoin('203.0.113.3', 'right'), /Too many wrong passwords/); // a lockout isn't swept
    owner.ws.close();

    // an account not seen for the idle time (90 days; 1 s here) drops off the Offline list (#610): its time last seen is older than that
    const http = (p, body) => fetch(`http://127.0.0.1:${port}${p}`, { method: 'POST', headers: { 'CF-Connecting-IP': '10.0.61.20' }, body: JSON.stringify(body) }).then((r) => r.json());
    const { token } = await http('/account/signup', { user: 'gone610', password: 'correct horse' });
    const { identity } = await http('/account/identity', { token, aud: 'ws://ping.shittydev.com' }); // the room's origin under wrangler dev
    const watch = client('seen', { port });
    await watch.join('watch', 'pw');
    await watch.next('welcome');
    const ann = client('seen', { port });
    await ann.send({ t: 'join', name: 'ann', password: 'pw', identity });
    await ann.next('welcome');
    ann.ws.close();
    assert.equal((await watch.next('offline')).name, 'ann'); // remembered
    await sleep(1100); // its time last seen (not the day's start: #765) is older than the idle time now
    const late = client('seen', { port });
    await late.join('late', 'pw');
    assert.deepEqual((await late.next('welcome')).offline, []); // and forgotten at the next join
    watch.ws.close();
    late.ws.close();
  } finally {
    await idle.stop();
  }
});

test('a room name nobody made, and a deleted room, leave no tables behind (#573)', async () => {
  const fs = require('fs'),
    os = require('os'),
    path = require('path');
  const { DatabaseSync } = require('node:sqlite');
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'pf-rooms-'));
  const idle = await unstable_dev('worker.ts', {
    config: 'wrangler.toml',
    ip: '127.0.0.1',
    persistTo: dir,
    logLevel: 'error',
    vars: { ROOM_IDLE_MS: '1000' },
    experimental: { disableExperimentalWarning: true }
  });
  const { port } = idle;
  try {
    assert.equal((await fetch(`http://127.0.0.1:${port}/room/ghost-peek/peek?key=x`)).status, 403);
    const lurker = client('ghost-socket', { ip: '198.51.100.9', port });
    await new Promise((r) => lurker.ws.once('open', r));
    lurker.ws.close();
    const blank = client('ghost-blank', { port });
    await blank.join('nobody', ''); // a new room needs a password: refused
    assert.match((await blank.next('error')).msg, /Set a room password/);
    await blank.closed;
    const a = client('gone', { port });
    await a.join('alice', 'pw');
    await a.next('welcome');
    a.send({ t: 'chat', channel: 'general', text: 'bye' });
    await a.next('chat');
    a.send({ t: 'admin', do: 'babytalk', on: true });
    await a.next('babytalk');
    a.send({ t: 'admin', do: 'magic', op: 'save', word: 'old word', style: 'rain', emoji: ['🐒'] });
    await a.next('magic');
    a.ws.close();
    await sleep(3000); // its idle alarm deletes it
    // made again under the same name (the object may still be in memory): none of the old room's baby talk or magic words
    const again = client('gone', { port });
    await again.join('alice', 'pw');
    assert.equal((await again.next('welcome')).babytalk, undefined);
    again.send({ t: 'admin', do: 'magic', op: 'get' });
    assert.deepEqual((await again.next('magic')).magic, { off: [], custom: [] });
    again.ws.close();
    await sleep(3000); // and deleted again
  } finally {
    await idle.stop();
  }
  const rooms = path.join(dir, 'v3/do/ping-floyd-Room');
  const left = [];
  for (const f of fs.readdirSync(rooms).filter((f) => f.endsWith('.sqlite'))) {
    const db = new DatabaseSync(path.join(rooms, f));
    const name = db.prepare("SELECT name FROM sqlite_master WHERE name LIKE '\\_\\_miniflare%' ESCAPE '\\'").get() && db.prepare('SELECT * FROM __miniflare_do_name').get();
    const tables = db
      .prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE '\\_\\_miniflare%' ESCAPE '\\' AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' AND name != '_cf_ALARM'") // _cf_ALARM: the runtime's, kept after an alarm ran
      .all()
      .map((t) => t.name);
    db.close();
    if (tables.length && !JSON.stringify(name ?? '').includes('quota!')) left.push({ name, tables }); // quota!: the account's ledger
  }
  fs.rmSync(dir, { recursive: true, force: true });
  assert.deepEqual(left, []);
});
