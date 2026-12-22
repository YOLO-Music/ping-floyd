// One protocol suite run against both room servers: host.ts (inside the app, Node `ws`) and worker.js (local workerd).
// Every case runs on both; DIFFERENT lists what differs on purpose, so any other drift fails here.
// room.test.js and host.test.js keep only what this suite does not check (their duplicates are gone).
const { describe, test, before, after, afterEach } = require('node:test');
const assert = require('node:assert');
const fs = require('fs');
const os = require('os');
const net = require('net');
const path = require('path');
const { client } = require('./test-client');
const { unstable_dev } = require('wrangler');
const { startHost } = require('../desktop/host.ts');
const { spawn } = require('node:child_process');

// What differs on purpose, per backend. A case reads its expectation here, never `backend === 'host' ? …` inline.
const DIFFERENT = {
  // admins: on host.ts every loopback socket (the host's own app) is admin, so in tests everyone starts admin; on the
  // room server admin is a key and only the room's maker gets one (in welcome; a promotion sends {t:'key'})
  everyoneAdmin: { host: true, worker: false },
  adminKeys: { host: false, worker: true },
  claim: { host: 'The host is the admin here.', worker: 'This room already has an admin.' },
  // the hosted room's password is set in the host's app, never by a message
  password: {
    host: "Change a hosted room's password in the host's app.",
    worker: 'Password changed. People here stay; new joins without access need the new one. To keep someone out, remove their access or ban them.'
  },
  // GIF search needs the room server's KLIPY key; host.ts answers with why (pasted links still show). Worker adds `pos`.
  gifs: { host: /works in rooms on the room server/, worker: /isn't set up on this server yet/ },
  // Google Drive is the room server's only (host.ts keeps jam audio on disk): host.ts doesn't answer {t:'drive'}
  drive: { host: false, worker: true },
  // room stickers and the sticker search tab (#623): today's host has neither
  stickers: { host: false, relay: true, worker: true },
  // link previews and GIFs from any site's links (#696, #709) are fetched by the room server only; host.ts says so (the link still shows)
  preview: { host: 'Link previews work in rooms on the room server.', worker: 'No preview for that link.' },
  // chat files (#642): the room server stores them (welcome.fileMax, the most it takes); a self-hosted room sends none,
  // so its apps share every file peer to peer, as before
  fileMax: { host: undefined, worker: 25 * 2 ** 20 },
  // access by who (#544) is the room server's: a hosted room keeps its password (it listens on every network, #549)
  grant: { host: 'A hosted room uses its password: share it to invite someone.', worker: 'given' },
  access: { host: 'notice', worker: 'access' },
  // invite links (#545) give such access, so they are the room server's too: a hosted room's welcome has no links and it
  // doesn't answer {t:'link'} (its apps keep sharing its address and password); it has no use for a join's inv
  links: { host: undefined, worker: true },
  // /ee edits (LIMITS.ee): rationed for every admin on the room server; host.ts exempts its own loopback admin, as all limits
  eeLimited: { host: false, worker: true },
  // the Offline list (#610) is of signed-in accounts; host.ts checks no signed identities yet (#549), so it has no
  // accounts to list: its welcome has no offline, and the app then shows everyone under Online (no Guests or Offline)
  offline: { host: false, worker: true },
  // renaming a text channel moves its stored messages: today's hosted room can't (its chat store has no move), the others do
  textRename: { host: false, relay: true, worker: true },
  // the daily write budget (worker.ts ADDR_WRITES): the room server's and pf-relay's (rows 346-347); host.ts has none.
  // A key with a relay value is read for pf-relay, else the host's.
  writeCap: { host: false, relay: true, worker: true },
  // a seamless reconnect under another name is checked like a join's (#1448); today's host.ts lets any name back in.
  // pf-relay checks it too, but not between clients of one address, as all are here: crates/pf-relay/tests/bounds.rs does
  resumeName: { host: false, worker: true }
  // A private server (accounts.ts isPrivate: the ALLOWED_DISCORD secret) refuses joins and peeks without an allowed
  // account's identity (privateServer); host.ts never does, on purpose: Host is how everyone else runs rooms. Both run
  // here without the secret, so they agree; accounts.test.js checks the private server.
  // TURN logins (iceServers) are the room server's; its fake TURN service here gives none, so both welcomes lack them.
  // Rate limits: host.ts exempts its own loopback admin (on host.ts every test socket is loopback), so a case that leans
  // on a limit sends as a non-admin (adminAndMember's bob). The room server's per-room search cap is its own.
};

// ---------- servers: start() gives a fresh room { port, room, backend, close }; setup/teardown once per backend
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'pf-parity-'));
// shortcut: a free port by binding 0 and letting go (a race with another process is possible); startHost takes no port 0
const freePort = () =>
  new Promise((res, rej) => {
    const s = net
      .createServer()
      .once('error', rej)
      .listen(0, '127.0.0.1', () => {
        const { port } = s.address();
        s.close(() => res(port));
      });
  });
let worker, turn;
const SERVERS = {
  host: {
    async start() {
      const port = await freePort();
      const h = startHost({ host: '127.0.0.1', port, password: 'pw', dataFile: path.join(fs.mkdtempSync(path.join(tmp, 'h-')), 'chat.json') });
      await h.ready;
      return { port, room: 'parity', backend: 'host', close: () => h.close() };
    }
  },
  // pf-relay (crates/pf-relay), the Rust port of host.ts: the same cases, its binary on a free port (127.0.0.1). Runs when
  // PF_RELAY_BIN names the built binary (cargo build -p pf-relay), or target/debug/pf-relay exists; else skipped.
  relay: {
    bin: process.env.PF_RELAY_BIN || path.join(__dirname, '..', 'target', 'debug', `pf-relay${process.platform === 'win32' ? '.exe' : ''}`),
    async start() {
      const port = await freePort();
      const data = path.join(fs.mkdtempSync(path.join(tmp, 'r-')), 'chat.json');
      const child = spawn(this.bin, ['--port', String(port), '--host', '127.0.0.1', '--password', 'pw', '--data', data], { stdio: ['pipe', 'pipe', 'inherit'] });
      await new Promise((res, rej) => {
        child.once('error', rej);
        child.once('exit', (c) => rej(new Error(`pf-relay exited (${c})`)));
        child.stdout.on('data', (d) => /listening/.test(String(d)) && res());
      });
      // the host's label for DIFFERENT: the relay answers as host.ts does
      return { port, room: 'parity', backend: 'relay', close: () => new Promise((res) => (child.once('exit', res), child.stdin.end())) };
    }
  },
  worker: {
    async setup() {
      // a TURN service that answers late with no logins: a join waits on it as on the real one (a moment other joins run in)
      turn = require('node:http').createServer((req, res) => setTimeout(() => res.end('{}'), 50));
      await new Promise((r) => turn.listen(0, '127.0.0.1', r));
      // ROOMS_MADE: every case makes a room from the same address
      worker = await unstable_dev('worker.ts', {
        config: 'wrangler.toml',
        ip: '127.0.0.1',
        persist: false,
        logLevel: 'error',
        vars: { ROOMS_MADE: '1000', TURN_KEY_ID: 'kid', TURN_KEY_API_TOKEN: 'tok', TURN_API: `http://127.0.0.1:${turn.address().port}/keys` },
        experimental: { disableExperimentalWarning: true }
      });
    },
    teardown: () => (turn?.close(), worker?.stop()),
    n: 0,
    // a new room per case; its first join (always 'pw' here) sets the password, as a host's start does
    async start() {
      return { port: worker.port, room: `parity-${++this.n}`, backend: 'worker', close() {} };
    }
  }
};

// ---------- a client (test-client.js), every one from the same address unless given its own ip
const open = new Set();
function connect(server, ip = '10.0.0.1') {
  const c = client(server.room, { ip, port: server.port });
  c.ws.on('error', () => {}); // a server may cut us off on purpose
  open.add(c.ws);
  const join = (name, password = 'pw', more) => c.send({ t: 'join', name, password, ...more });
  return Object.assign(c, { join, close: () => c.ws.close() });
}
// joined, welcome in hand: { ...client, id, welcome }
async function member(server, name, more, ip) {
  const c = connect(server, ip);
  await c.join(name, 'pw', more);
  const welcome = await c.next('welcome');
  return Object.assign(c, { id: welcome.id, welcome });
}
// the next message of type t that passes ok (others of that type are skipped)
async function until(c, t, ok) {
  let m;
  do m = await c.next(t);
  while (!ok(m));
  return m;
}
const roster = async (c, ok) => (await until(c, 'members', (m) => ok(m.members))).members;
// member id as c's next roster shows it once ok(that member) holds
const memberIn = async (c, id, ok) => (await roster(c, (m) => ok(m.find((x) => x.id === id)))).find((x) => x.id === id);
const noticeLike = async (c, re) => (await until(c, 'notice', (m) => re.test(m.text))).text;
const nothing = async (c, t, ms = 300) => assert.equal(await c.next(t, ms), undefined, `no ${t} expected`);
const PIC = 'data:image/jpeg;base64,/9j/AA==';
const GIF = 'data:image/gif;base64,R0lGODlhAQABAIAAAP///wAAACH5BAEAAAAALAAAAAABAAEAAAICRAEAOw=='; // a 1 px GIF
// a non-admin second member on both: host.ts makes every loopback socket admin, so the admin takes it away there
async function adminAndMember(server) {
  const a = await member(server, 'alice');
  const b = await member(server, 'bob');
  a.send({ t: 'admin', do: 'unadmin', id: b.id });
  await Promise.all([a, b].map((x) => noticeLike(x, /bob is no longer an admin/)));
  await roster(a, (m) => m[1]?.admin === false);
  a.inbox.length = b.inbox.length = 0; // each case starts from here
  return [a, b];
}

// ---------- the cases: (server, D) where D is DIFFERENT's value for this backend
const cases = {
  'join: the first join with a password; a wrong or blank password is refused and closed; the welcome': async (s, D) => {
    const a = await member(s, 'alice');
    const keys = [
      't',
      'v',
      'id',
      'resume',
      'channels',
      'voiceChannels',
      'history',
      'pics',
      'profiles',
      'board',
      'jams',
      'jamKey',
      'mine',
      'topics',
      'emoji',
      ...(D.adminKeys ? ['key'] : []),
      ...(D.fileMax ? ['fileMax'] : []),
      ...(D.links ? ['links', 'mayInvite'] : []),
      ...(D.offline ? ['offline'] : []),
      ...(D.stickers ? ['stickers'] : [])
    ];
    assert.deepEqual(Object.keys(a.welcome).sort(), keys.sort());
    assert.equal(a.welcome.fileMax, D.fileMax); // self-hosted rooms stay peer to peer for chat files
    assert.deepEqual(
      [a.welcome.channels, a.welcome.voiceChannels, a.welcome.history, a.welcome.pics, a.welcome.profiles, a.welcome.board, a.welcome.jams],
      [['general', 'random'], ['lounge'], { general: [], random: [] }, {}, {}, [], []]
    );
    assert.equal(a.welcome.v, 2); // the protocol (#551): apps use who and later features only from v 2
    assert.ok(Number.isInteger(a.id) && /^[\w-]{36}$/.test(a.welcome.resume) && /^[\w-]{36}$/.test(a.welcome.jamKey));
    for (const pw of ['nope', '']) {
      const bad = connect(s);
      await bad.join('mallory', pw);
      assert.deepEqual(await bad.next('error'), { t: 'error', msg: 'Wrong password' });
      await bad.closed;
    }
    const b = await member(s, '');
    assert.ok(b.id !== a.id && b.welcome.key === undefined); // only a new room's maker gets a key
    assert.deepEqual(
      (await roster(b, (m) => m.length === 2)).map((m) => m.name),
      ['alice', 'anon']
    ); // no name: anon
  },
  "lite join (#542): no resume and no history, only the messages after since and each channel's newest ts; a resume is ignored; the roster marks it lite; it gets chat live": async (s, D) => {
    const a = await member(s, 'alice');
    const said = [];
    for (const text of ['one', 'two', 'three']) {
      a.send({ t: 'chat', channel: 'general', text });
      said.push((await until(a, 'chat', (m) => m.msg.text === text)).msg);
    }
    const b = await member(s, 'bob', { lite: { since: { general: said[0].ts, random: 'junk' } }, resume: { id: a.id, secret: a.welcome.resume } });
    assert.deepEqual(Object.keys(b.welcome).sort(), ['channels', 'history', 'id', 'latest', ...(D.links ? ['links'] : []), 'lite', 'mine', 't', 'v', 'voiceChannels']);
    assert.deepEqual(
      b.welcome.history.general.map((m) => m.text),
      said.filter((m) => m.ts > said[0].ts).map((m) => m.text)
    );
    assert.deepEqual([b.welcome.history.random, b.welcome.latest, b.welcome.lite], [[], { general: said[2].ts }, true]);
    assert.notEqual(b.id, a.id); // never a resume, even a valid one
    const shown = await roster(a, (m) => m.some((x) => x.id === b.id));
    assert.deepEqual(
      shown.map((x) => [x.name, x.lite]),
      [
        ['alice', undefined],
        ['bob', true]
      ]
    );
    a.send({ t: 'chat', channel: 'general', text: 'four' });
    await until(b, 'chat', (m) => m.msg.text === 'four');
    // the same name from the same address (another device of alice's): it never replaces her full socket
    const a2 = await member(s, 'alice', { lite: {} });
    assert.deepEqual(
      (await roster(a, (m) => m.some((x) => x.id === a2.id))).map((x) => [x.name, x.lite]),
      [
        ['alice', undefined],
        ['bob', true],
        ['alice', true]
      ]
    );
  },
  'who (#551): the same install gets the same who in a room (rejoins too), another one in another room; no ownerKey, none': async (s) => {
    const key = 'k'.repeat(30);
    const a = await member(s, 'alice', { ownerKey: key });
    const b = await member(s, 'bob', { ownerKey: 'b'.repeat(30) });
    const c = await member(s, 'carol'); // an older app: no ownerKey
    const [ra, rb, rc] = await roster(c, (m) => m.length === 3);
    assert.match(ra.who, /^g:[0-9a-f]{16}$/);
    assert.ok(rb.who && rb.who !== ra.who);
    assert.equal(rc.who, undefined);
    a.close();
    await a.closed;
    const again = await member(s, 'alice', { ownerKey: key });
    assert.equal((await memberIn(c, again.id, (m) => m)).who, ra.who);
    const other = await SERVERS[s.backend].start(); // another room (a host: another address)
    try {
      const elsewhere = await member(other, 'alice', { ownerKey: key });
      const [me] = await roster(elsewhere, (m) => m.length === 1);
      assert.match(me.who, /^g:[0-9a-f]{16}$/);
      assert.notEqual(me.who, ra.who);
    } finally {
      await other.close();
    }
  },
  "read state (#744): a who's newest read time per channel goes to its other sockets and comes back after a join; older times, unknown channels, junk and no who are ignored": async (s) => {
    const key = 'r'.repeat(30);
    const a = await member(s, 'alice', { ownerKey: key });
    const a2 = await member(s, 'alice2', { ownerKey: key }); // the same install (an account's devices share its synced ownerKey)
    const b = await member(s, 'bob', { ownerKey: 'b'.repeat(30) });
    const c = await member(s, 'carol'); // an older app: no ownerKey, no who
    const t = Date.now() - 5000;
    a.send({ t: 'read', reads: { general: t, nope: t, random: 'x' } });
    assert.deepEqual((await a2.next('read')).reads, { general: t });
    await Promise.all([nothing(a, 'read'), nothing(b, 'read')]); // not the sender, not someone else
    a2.send({ t: 'read', reads: { general: t - 1000, random: t } }); // general older: only random is new
    assert.deepEqual((await a.next('read')).reads, { random: t });
    c.send({ t: 'read', reads: { general: t } });
    await nothing(c, 'read');
    const again = await member(s, 'alice3', { ownerKey: key });
    assert.deepEqual((await again.next('read')).reads, { general: t, random: t }); // its own message after the welcome
    const other = await member(s, 'dave', { ownerKey: 'd'.repeat(30) });
    await nothing(other, 'read'); // nothing read yet: none
  },
  'the daily write budget: past 1000 writes a UTC day an address gets the notice (a read nothing); the admin app on a host is exempt': async (s, D) => {
    const [a, b] = await adminAndMember(s);
    for (let i = 0; i < 1000; i++) b.send({ t: 'read', reads: {} });
    b.send({ t: 'chat', channel: 'general', text: 'one too many', nonce: 'n1' });
    if (D.writeCap) assert.deepEqual(await b.next('notice', 10000), { t: 'notice', text: 'Slow down: your connection has saved a lot in this room today. Messages and changes work again at 00:00 UTC.', nonce: 'n1' });
    else await until(b, 'chat', (m) => m.msg.text === 'one too many');
    a.send({ t: 'chat', channel: 'general', text: 'the admin', nonce: 'n2' });
    // a host's own app (every loopback socket's admin there) is exempt; on the room server alice shares bob's address
    if (D.everyoneAdmin) await until(a, 'chat', (m) => m.msg.text === 'the admin');
    else assert.equal((await a.next('notice', 10000)).nonce, 'n2');
  },
  'join: 5 wrong passwords lock that address out for a minute, even with the right one': async (s) => {
    await member(s, 'alice'); // the room server's first join sets the password
    for (let i = 0; i < 5; i++) {
      const bad = connect(s);
      await bad.join('mallory', 'nope');
      assert.equal((await bad.next('error')).msg, 'Wrong password');
    }
    const late = connect(s);
    await late.join('mallory', 'pw');
    assert.deepEqual(await late.next('error'), { t: 'error', msg: 'Too many wrong passwords. Wait a minute, then try again.' });
    await late.closed;
  },
  'open room (#483): only an admin turns it on or off; then any password or none gets in, past a lockout; off again, the stored password is back and people here stay': async (s) => {
    const [a, b] = await adminAndMember(s);
    const ip = '10.0.0.3';
    for (let i = 0; i < 5; i++) {
      const bad = connect(s, ip);
      await bad.join('mallory', '');
      assert.equal((await bad.next('error')).msg, 'Wrong password'); // closed: no password is a wrong one
    }
    const locked = connect(s, ip);
    await locked.join('mallory', 'pw');
    assert.equal((await locked.next('error')).msg, 'Too many wrong passwords. Wait a minute, then try again.');
    b.send({ t: 'admin', do: 'open', open: true });
    assert.equal((await b.next('notice')).text, 'Only room admins can do that.');
    a.send({ t: 'admin', do: 'open', open: true });
    for (const x of [a, b]) {
      assert.deepEqual(await x.next('open'), { t: 'open', open: true });
      assert.equal(await noticeLike(x, /join without/), 'alice let anyone join without the password.');
    }
    b.send({ t: 'admin', do: 'open', open: false });
    assert.equal((await b.next('notice')).text, 'Only room admins can do that.');
    for (const pw of ['', 'nope', 'pw', undefined]) {
      // none, a wrong one, an older app's right one, no field at all; the locked-out address too
      const c = connect(s, ip);
      await c.send({ t: 'join', name: 'carol', password: pw });
      assert.equal((await c.next('welcome')).open, true, String(pw));
      c.close();
      await c.closed;
    }
    a.send({ t: 'admin', do: 'open', open: false });
    assert.deepEqual(await b.next('open'), { t: 'open', open: false });
    assert.equal(await noticeLike(b, /back on/), 'alice turned the room password back on: new joins need it.');
    const shut = connect(s, '10.0.0.5'); // not ip: its joins are near the room server's 10 a minute
    await shut.join('dave', '');
    assert.equal((await shut.next('error')).msg, 'Wrong password');
    const erin = await member(s, 'erin', undefined, '10.0.0.4');
    assert.equal(erin.welcome.open, undefined); // the password kept all along still opens it
    b.send({ t: 'chat', channel: 'general', text: 'still here' });
    await until(a, 'chat', (m) => m.msg.text === 'still here');
  },
  '/babytalk (#683): admins only; on, every new chat message and edit comes out as baby talk for everyone (older ones and DMs as typed), kept for later joins; off again': async (s) => {
    const [a, b] = await adminAndMember(s);
    b.send({ t: 'chat', channel: 'general', text: 'really before' });
    const [before] = (await Promise.all([a.next('chat'), b.next('chat')])).map((m) => m.msg);
    b.send({ t: 'admin', do: 'babytalk', on: true });
    assert.equal(await noticeLike(b, /admins/), 'Only room admins can do that.');
    a.send({ t: 'admin', do: 'babytalk', on: true });
    const seeds = [];
    for (const x of [a, b]) {
      const on = await x.next('babytalk');
      assert.ok(on.on === true && Number.isInteger(on.seed) && on.seed > 0, JSON.stringify(on)); // the seed for everyone's babies (#718)
      seeds.push(on.seed);
      assert.equal(await noticeLike(x, /baby talk/), '🍼 alice turned on baby talk.');
    }
    assert.equal(seeds[0], seeds[1]); // everyone gets the same babies
    b.send({ t: 'chat', channel: 'general', text: 'hello, I really want chocolate milk' });
    for (const x of [a, b]) assert.equal((await x.next('chat')).msg.text, 'hewwo, I weawwy want choccy miwkies uwu goo goo ga ga'); // a form the effect knows (#718)
    a.send({ t: 'admin', do: 'ee', op: 'add', phrase: 'so cool' }); // a room's own effect phrase stays as typed too
    await noticeLike(a, /Added/);
    b.send({ t: 'chat', channel: 'general', text: 'Sooo  COOL, really @alice' });
    assert.equal((await a.next('chat')).msg.text, 'Sooo  COOL, weawwy @alice >w< goo goo ga ga');
    await b.next('chat');
    b.send({ t: 'edit', channel: 'general', id: before.id, text: 'really after' });
    assert.equal((await a.next('update')).msg.text, 'weawwy aftew goo goo ga ga');
    a.send({ t: 'dm', to: b.id, text: 'really' });
    assert.equal((await b.next('dm')).msg.text, 'really');
    const c = await member(s, 'carol', undefined, '10.0.0.3');
    assert.equal(c.welcome.babytalk, true);
    assert.equal(c.welcome.babySeed, seeds[0]); // a later join draws the same babies
    assert.equal(c.welcome.history.general.find((m) => m.text.startsWith('hewwo')).name, 'bob');
    a.send({ t: 'admin', do: 'babytalk', on: false });
    assert.deepEqual(await b.next('babytalk'), { t: 'babytalk', on: false });
    assert.equal(await noticeLike(b, /baby talk/), '🍼 alice turned off baby talk.');
    b.send({ t: 'chat', channel: 'general', text: 'really' });
    assert.equal((await a.next('chat')).msg.text, 'really');
    assert.equal((await member(s, 'dave', undefined, '10.0.0.4')).welcome.babytalk, undefined);
    // on again: a new seed, so the babies reshuffle; both get it
    assert.deepEqual(await a.next('babytalk'), { t: 'babytalk', on: false });
    a.send({ t: 'admin', do: 'babytalk', on: true });
    const again = await Promise.all([a.next('babytalk'), b.next('babytalk')]);
    assert.ok(again[0].seed > 0 && again[0].seed !== seeds[0] && again[1].seed === again[0].seed, JSON.stringify(again));
  },
  // neither server refuses a taken name at join (rename does): the same name twice is two members
  'join: a name already here from the same address takes its place (its own lingering socket: rules.js joinName; another address is refused, room.test.js)': async (s) => {
    const a = await member(s, 'alice');
    const a2 = await member(s, 'ALICE');
    assert.notEqual(a.id, a2.id);
    await a.closed;
    assert.deepEqual(
      (await roster(a2, (m) => m.length === 1)).map((m) => m.name),
      ['ALICE']
    );
  },
  'roster: join order, its fields, everyone told on join and leave; ping answered pong': async (s, D) => {
    const a = await member(s, 'alice');
    const b = await member(s, 'bob');
    const r = await roster(a, (m) => m.length === 2);
    assert.deepEqual(r, [
      { id: a.id, name: 'alice', voice: false, admin: true },
      { id: b.id, name: 'bob', voice: false, admin: D.everyoneAdmin }
    ]);
    b.send('ping');
    await b.next('pong');
    b.close();
    assert.deepEqual(
      (await roster(a, (m) => m.length === 1)).map((m) => m.id),
      [a.id]
    );
  },
  'chat: known channels only, its shape, picture previews (JPEG and GIF data: URLs only); history for later joiners': async (s) => {
    const a = await member(s, 'alice');
    const b = await member(s, 'bob');
    a.send({ t: 'chat', channel: 'nope', text: 'dropped' });
    a.send({ t: 'chat', channel: 'general', text: '   ' });
    a.send({ t: 'chat', channel: 'general', text: 'hello' });
    const { msg } = await b.next('chat');
    assert.deepEqual(Object.keys(msg).sort(), ['channel', 'from', 'id', 'name', 'text', 'ts']);
    assert.deepEqual([msg.channel, msg.from, msg.name, msg.text, msg.id], ['general', a.id, 'alice', 'hello', 1]);
    a.send({ t: 'chat', channel: 'random', text: 'pic', image: PIC, w: 9999, h: 20 });
    a.send({ t: 'chat', channel: 'random', text: 'bad', image: 'javascript:alert(1)' });
    const pic = (await b.next('chat')).msg;
    assert.deepEqual([pic.image, pic.w, pic.h, pic.id], [PIC, 800, 20, 2]);
    assert.equal((await b.next('chat')).msg.image, undefined);
    a.send({ t: 'chat', channel: 'random', text: 'gif', image: GIF, w: 1, h: 1 });
    a.send({ t: 'chat', channel: 'random', text: 'fake gif', image: 'data:image/gif;base64,PHN2Zz4=' }); // not a GIF's bytes
    a.send({ t: 'chat', channel: 'random', text: 'big gif', image: GIF + 'A'.repeat(100000) });
    assert.equal((await b.next('chat')).msg.image, GIF);
    assert.equal((await b.next('chat')).msg.image, undefined);
    assert.equal((await b.next('chat')).msg.image, undefined);
    const c = await member(s, 'carol');
    assert.deepEqual(
      c.welcome.history.general.map((m) => m.text),
      ['hello']
    );
    assert.deepEqual(
      c.welcome.history.random.map((m) => [m.text, !!m.image]),
      [
        ['pic', true],
        ['bad', false],
        ['gif', true],
        ['fake gif', false],
        ['big gif', false]
      ]
    );
  },
  'a nonce: echoed to its sender only, with the message, the DM or the notice that refused it; never stored': async (s) => {
    const [a, b] = await adminAndMember(s); // bob: host.ts doesn't ration its own admin
    a.send({ t: 'chat', channel: 'general', text: 'hi', nonce: 'n-1' });
    const [mine, theirs] = await Promise.all([a.next('chat'), b.next('chat')]);
    assert.deepEqual([mine.nonce, theirs.nonce, 'nonce' in mine.msg], ['n-1', undefined, false]);
    a.send({ t: 'chat', channel: 'general', text: 'bad', nonce: '<x>' }); // not [\w-]: dropped, the message still goes
    assert.equal((await a.next('chat')).nonce, undefined);
    a.send({ t: 'dm', to: b.id, text: 'psst', nonce: 'n-2' });
    const [dmA, dmB] = await Promise.all([a.next('dm'), b.next('dm')]);
    assert.deepEqual([dmA.nonce, dmB.nonce], ['n-2', undefined]);
    a.send({ t: 'dm', to: 999, text: 'hello?', nonce: 'n-3' });
    assert.deepEqual(await a.next('notice'), { t: 'notice', text: "They aren't in the room anymore.", nonce: 'n-3' });
    for (let i = 0; i < 11; i++) b.send({ t: 'chat', channel: 'random', text: `m${i}`, nonce: `r-${i}` });
    const refused = await until(b, 'notice', (m) => /Slow down/.test(m.text));
    assert.match(refused.nonce, /^r-\d+$/);
    assert.doesNotMatch(JSON.stringify((await member(s, 'carol')).welcome), /n-1/);
  },
  'a reply to an id no message has: the message comes without it, and the room still opens': async (s) => {
    const a = await member(s, 'alice');
    a.send({ t: 'chat', channel: 'general', text: 'far', reply: { id: 2 ** 32, name: 'bob', text: 'x' } });
    const { msg } = await a.next('chat');
    assert.deepEqual([msg.text, msg.reply], ['far', undefined]);
    const b = await member(s, 'bob');
    assert.equal(b.welcome.history.general[0].text, 'far');
  },
  'message tools: replies, reactions, edits (own only), deletes (an admin may), pins and the pins list': async (s) => {
    const [a, b] = await adminAndMember(s);
    const update = async () => (await Promise.all([a.next('update'), b.next('update')]))[0].msg; // both see each change
    a.send({ t: 'chat', channel: 'general', text: 'one' });
    const one = (await b.next('chat')).msg;
    await a.next('chat');
    b.send({ t: 'chat', channel: 'general', text: 'reply', reply: { id: one.id, name: 'alice', text: 'x'.repeat(500) } });
    const reply = (await a.next('chat')).msg;
    assert.deepEqual([reply.reply.id, reply.reply.name, reply.reply.text.length], [one.id, 'alice', 100]);
    b.send({ t: 'react', channel: 'general', id: one.id, emoji: '👍' });
    assert.deepEqual((await update()).reactions, { '👍': ['bob'] });
    b.send({ t: 'react', channel: 'general', id: one.id, emoji: '👍' }); // again: taken back
    assert.deepEqual((await update()).reactions, {});
    b.send({ t: 'react', channel: 'general', id: one.id, emoji: 'nope' }); // not an emoji
    assert.equal((await b.next('notice')).text, 'Unknown reaction.');
    b.send({ t: 'edit', channel: 'general', id: one.id, text: 'hijack' });
    assert.match((await b.next('notice')).text, /only edit your own/);
    a.send({ t: 'edit', channel: 'general', id: one.id, text: 'one!' });
    const edited = await update();
    assert.deepEqual([edited.id, edited.text, edited.edited], [one.id, 'one!', true]);
    a.send({ t: 'edit', channel: 'general', id: 999, text: 'nope' });
    assert.equal((await a.next('notice')).text, 'That message is gone.');
    b.send({ t: 'pin', channel: 'general', id: one.id, pinned: true });
    assert.equal((await update()).pinned, true);
    b.send({ t: 'pins', channel: 'general' });
    const pins = await b.next('pins');
    assert.deepEqual([pins.channel, pins.msgs.map((m) => m.text)], ['general', ['one!']]);
    b.send({ t: 'delete', channel: 'general', id: one.id }); // not hers: refused
    assert.match((await b.next('notice')).text, /only delete your own/);
    a.send({ t: 'delete', channel: 'general', id: reply.id }); // bob's: alice is an admin
    assert.deepEqual(await update(), { id: reply.id, channel: 'general', deleted: true });
    const c = await member(s, 'carol');
    assert.deepEqual(
      c.welcome.history.general.map((m) => m.text),
      ['one!']
    ); // the tombstone isn't sent
  },
  'search: every channel, newest first, case aside; too short gets no answer': async (s) => {
    const a = await member(s, 'alice');
    for (const [channel, text] of [
      ['general', 'Hello World'],
      ['random', 'hello again'],
      ['general', 'bye']
    ]) {
      a.send({ t: 'chat', channel, text });
      await a.next('chat');
      await new Promise((r) => setTimeout(r, 5)); // distinct times, for the order
    }
    a.send({ t: 'search', q: ' HELLO ' });
    const found = await a.next('search');
    assert.deepEqual(
      [found.q, found.results.map((r) => [r.channel, r.name, r.text])],
      [
        'HELLO',
        [
          ['random', 'alice', 'hello again'],
          ['general', 'alice', 'Hello World']
        ]
      ]
    );
    a.send({ t: 'search', q: 'x' });
    await nothing(a, 'search');
  },
  'rename: trimmed and cut, unique (case aside), not your own; the roster and a notice tell everyone': async (s) => {
    const a = await member(s, 'alice');
    const b = await member(s, 'bob');
    a.send({ t: 'rename', name: '   ' });
    assert.equal(await noticeLike(a, /character/), 'A name needs at least one character.');
    a.send({ t: 'rename', name: 'alice' });
    assert.equal(await noticeLike(a, /already your name/), "That's already your name.");
    a.send({ t: 'rename', name: 'BOB' });
    assert.equal(await noticeLike(a, /already called/), 'Someone here is already called BOB.');
    a.send({ t: 'rename', name: ` Alicia ${'x'.repeat(40)}` });
    const name = `Alicia ${'x'.repeat(25)}`; // cut to 32
    assert.deepEqual(
      (await roster(b, (m) => m[0].name !== 'alice')).map((m) => m.name),
      [name, 'bob']
    );
    assert.equal(await noticeLike(b, /is now/), `alice is now ${name}.`);
  },
  'avatar: a JPEG data: URL or null, to everyone and later joiners; junk ignored; gone when its owner leaves': async (s) => {
    const a = await member(s, 'alice');
    const b = await member(s, 'bob', undefined, '10.0.0.2'); // his own address: the room server rations avatars per address
    a.send({ t: 'avatar', pic: 'javascript:alert(1)' });
    a.send({ t: 'avatar', pic: PIC });
    assert.deepEqual(await b.next('avatar'), { t: 'avatar', id: a.id, pic: PIC });
    assert.deepEqual(await a.next('avatar'), { t: 'avatar', id: a.id, pic: PIC }); // the sender too
    const c = await member(s, 'carol');
    assert.deepEqual(c.welcome.pics, { [a.id]: PIC });
    await new Promise((r) => setTimeout(r, 2100)); // the room server takes one change per 2 s per address (each a write)
    a.send({ t: 'avatar', pic: null });
    assert.deepEqual(await b.next('avatar'), { t: 'avatar', id: a.id, pic: null });
    b.send({ t: 'avatar', pic: PIC });
    assert.deepEqual(await until(c, 'avatar', (m) => m.id === b.id), { t: 'avatar', id: b.id, pic: PIC });
    b.close();
    await roster(c, (m) => !m.some((x) => x.id === b.id));
    assert.deepEqual((await member(s, 'dave')).welcome.pics, {});
  },
  'profile: known colors and fonts, plain about; to everyone and later joiners; junk ignored; gone with its owner': async (s) => {
    const a = await member(s, 'alice');
    a.send({ t: 'profile', profile: 'teal' });
    a.send({ t: 'profile', profile: { color: 'teal', font: 'nope', about: ' bass ', x: 1 } });
    assert.deepEqual(await a.next('profile'), { t: 'profile', id: a.id, profile: { color: 'teal', about: 'bass' } });
    const b = await member(s, 'bob');
    assert.deepEqual(b.welcome.profiles, { [a.id]: { color: 'teal', about: 'bass' } });
    a.close();
    await roster(b, (m) => !m.some((x) => x.id === a.id));
    assert.deepEqual((await member(s, 'carol')).welcome.profiles, {});
  },
  'direct messages: to the two of them only (the sender gets the accepted copy), never stored; not to yourself or someone gone': async (s) => {
    const [a, b, c] = [await member(s, 'alice'), await member(s, 'bob'), await member(s, 'carol')];
    a.send({ t: 'dm', to: b.id, text: '  psst  ' });
    const got = await b.next('dm');
    assert.deepEqual(await a.next('dm'), got);
    assert.deepEqual([Object.keys(got.msg).sort(), got.msg.from, got.msg.to, got.msg.name, got.msg.text], [['from', 'name', 'text', 'to', 'ts'], a.id, b.id, 'alice', 'psst']);
    a.send({ t: 'dm', to: b.id, text: '📎 wave.gif (1 KB)', image: GIF, w: 1, h: 1 }); // a GIF in a DM: the same preview rules as chat
    assert.deepEqual(((m) => [m.image, m.w, m.h])((await b.next('dm')).msg), [GIF, 1, 1]);
    await a.next('dm');
    a.send({ t: 'dm', to: a.id, text: 'to myself' }); // ignored
    a.send({ t: 'dm', to: 999, text: 'hello?' });
    assert.equal((await a.next('notice')).text, "They aren't in the room anymore.");
    await nothing(c, 'dm');
    assert.ok(!a.inbox.some((m) => m.t === 'dm'));
    assert.doesNotMatch(JSON.stringify((await member(s, 'dave')).welcome), /psst/);
  },
  'jamDrag (#697): relayed to those with the song open, checked, 10 a second, never back': async (s) => {
    const a = await member(s, 'a'),
      b = await member(s, 'b'),
      c = await member(s, 'c');
    a.send({ t: 'jam', do: 'new', name: 'Boats', bpm: 120, beats: 4 });
    const song = (await a.next('jamSong')).song.id;
    for (const m of [a, b]) m.send({ t: 'jam', do: 'open', song });
    await b.next('jamSong');
    await a.next('jamSong');
    const at = [{ track: 1, start: 0, length: 48000 }];
    a.send({ t: 'jamDrag', song, at: [{ ...at[0], extra: 'x' }] });
    assert.deepEqual(await b.next('jamDrag'), { t: 'jamDrag', id: a.id, song, at });
    for (const bad of [
      { song: 'nope', at },
      { song, at: 7 },
      { song, at: [{ ...at[0], start: -1 }] },
      { song, at: [{ ...at[0], length: 0 }] },
      { song, at: [{ ...at[0], track: 1.5 }] },
      { song, at: Array(17).fill(at[0]) }
    ])
      a.send({ t: 'jamDrag', ...bad });
    c.send({ t: 'jamDrag', song, at }); // hasn't opened it
    a.send({ t: 'jamDrag', song }); // the end
    assert.deepEqual(await b.next('jamDrag'), { t: 'jamDrag', id: a.id, song, at: [] });
    for (let i = 0; i < 20; i++) a.send({ t: 'jamDrag', song, at });
    await nothing(c, 'jamDrag');
    assert.ok(b.inbox.filter((m) => m.t === 'jamDrag').length <= 10);
    assert.ok(!a.inbox.some((m) => m.t === 'jamDrag'));
  },
  'typing: to the others only, known channels, once per 2 s per member': async (s) => {
    const a = await member(s, 'alice');
    const b = await member(s, 'bob');
    a.send({ t: 'typing', channel: 'general' });
    assert.deepEqual(await b.next('typing'), { t: 'typing', id: a.id, channel: 'general' });
    a.send({ t: 'typing', channel: 'general' }); // too soon
    await nothing(b, 'typing');
    await new Promise((r) => setTimeout(r, 2000));
    a.send({ t: 'typing', channel: 'nope' });
    await nothing(b, 'typing');
    assert.ok(!a.inbox.some((m) => m.t === 'typing')); // not back to the typer
  },
  'voice: join (older apps: the first channel), unknown ignored, leave; admins add and delete voice channels (members move out); others refused': async (s) => {
    const [a, b] = await adminAndMember(s);
    const voice = (v) => roster(a, (m) => m.find((x) => x.id === b.id)?.voice === v); // waits for b's voice to be v
    b.send({ t: 'voice', joined: true }); // an older app
    assert.deepEqual(await b.next('click'), { t: 'click' }); // no click running there
    await voice('lounge');
    b.send({ t: 'voice', joined: true, channel: 'nope' }); // ignored: no roster, so the next one is the leave's
    b.send({ t: 'voice', joined: false });
    await voice(false);
    a.send({ t: 'admin', do: 'newvoice', name: 'Movie Night' });
    assert.deepEqual((await b.next('voiceChannels')).voiceChannels, ['lounge', 'movie-night']);
    assert.equal(await noticeLike(b, /added/), 'alice added 🔊 movie-night.');
    b.send({ t: 'voice', joined: true, channel: 'movie-night' });
    await voice('movie-night');
    b.send({ t: 'mic', muted: true, deafened: false });
    await roster(a, (m) => m.find((x) => x.id === b.id)?.muted);
    a.send({ t: 'admin', do: 'newvoice', name: 'movie-night' });
    assert.equal(await noticeLike(a, /exists/), '🔊 movie-night already exists.');
    b.send({ t: 'admin', do: 'newvoice', name: 'mine' });
    assert.equal(await noticeLike(b, /admins/), 'Only room admins can do that.');
    a.send({ t: 'admin', do: 'deletevoice', name: 'movie-night' }); // bob is in it: out of voice
    assert.deepEqual((await b.next('voiceChannels')).voiceChannels, ['lounge']);
    await voice(false);
    b.send({ t: 'voice', joined: true, channel: 'lounge' }); // nothing of the deleted channel's call comes along (Mute)
    assert.equal((await roster(a, (m) => m.find((x) => x.id === b.id)?.voice === 'lounge')).find((x) => x.id === b.id).muted, undefined);
    a.send({ t: 'admin', do: 'deletevoice', name: 'lounge' });
    assert.equal(await noticeLike(a, /at least one/), 'A room needs at least one voice channel.');
  },
  'delete the room (#772): admins only; everyone is out (code deleted), and the next join finds a new room with nothing kept': async (s) => {
    const [a, b] = await adminAndMember(s);
    a.send({ t: 'chat', channel: 'general', text: 'remember me' });
    await b.next('chat');
    b.send({ t: 'admin', do: 'deleteroom' });
    assert.equal(await noticeLike(b, /admins/), 'Only room admins can do that.');
    a.send({ t: 'admin', do: 'deleteroom' });
    for (const c of [a, b]) assert.deepEqual(await c.next('error'), { t: 'error', msg: 'alice deleted the room.', code: 'deleted' });
    const c = await member(s, 'carol');
    assert.deepEqual([c.welcome.history.general, c.welcome.channels], [[], ['general', 'random']]);
  },
  'text channels: admins add (named like a channel) and delete; others refused': async (s) => {
    const [a, b] = await adminAndMember(s);
    a.send({ t: 'admin', do: 'newchannel', name: '#Movie Night' });
    assert.deepEqual((await b.next('channels')).channels, ['general', 'random', 'movie-night']);
    assert.equal(await noticeLike(b, /added/), 'alice added #movie-night.');
    b.send({ t: 'chat', channel: 'movie-night', text: 'popcorn' });
    assert.equal((await a.next('chat')).msg.channel, 'movie-night');
    b.send({ t: 'admin', do: 'deletechannel', name: 'movie-night' });
    assert.equal(await noticeLike(b, /admins/), 'Only room admins can do that.');
    a.send({ t: 'admin', do: 'deletechannel', name: 'random' });
    assert.deepEqual((await b.next('channels')).channels, ['general', 'movie-night']);
    assert.deepEqual((await member(s, 'carol')).welcome.channels, ['general', 'movie-night']);
  },
  'renaming a text channel: admins only; its messages, pins, topic and read place move to the new name; a bad or taken name refused': async (s, D) => {
    const [a, b] = await adminAndMember(s);
    const rename = (c, name, to) => c.send({ t: 'admin', do: 'renamechannel', name, to });
    a.send({ t: 'admin', do: 'topic', name: 'random', text: 'anything' });
    await b.next('channels');
    b.send({ t: 'chat', channel: 'random', text: 'hi' });
    const { msg } = await a.next('chat');
    a.send({ t: 'pin', channel: 'random', id: msg.id, pinned: true });
    await b.next('update');
    rename(b, 'random', 'off-topic');
    assert.equal(await noticeLike(b, /admins/), 'Only room admins can do that.');
    if (!D.textRename) {
      rename(a, 'random', 'off-topic');
      return void assert.equal(await noticeLike(a, /rename/), "This room can't rename text channels.");
    }
    for (const [to, error] of [['general', '#general already exists.'], ['no spaces!', 'A channel name is letters, numbers, - or _, up to 24.']]) {
      rename(a, 'random', to);
      assert.equal(await noticeLike(a, /channel|exists/), error);
    }
    rename(a, 'nope', 'x');
    assert.equal(await noticeLike(a, /nope/), "There's no #nope.");
    rename(a, 'random', '#Off Topic');
    assert.deepEqual(await b.next('channelRenamed'), { t: 'channelRenamed', from: 'random', to: 'off-topic' });
    assert.deepEqual(await b.next('channels'), { t: 'channels', channels: ['general', 'off-topic'], topics: { 'off-topic': 'anything' } });
    assert.equal(await noticeLike(b, /renamed/), 'alice renamed #random to #off-topic.');
    const { welcome } = await member(s, 'carol');
    assert.deepEqual(welcome.history['off-topic'].map((m) => [m.text, m.channel, m.id, m.pinned]), [['hi', 'off-topic', msg.id, true]]);
    assert.ok(!('random' in welcome.history));
    b.send({ t: 'pins', channel: 'off-topic' });
    assert.deepEqual((await b.next('pins')).msgs.map((m) => m.id), [msg.id]);
    b.send({ t: 'react', channel: 'off-topic', id: msg.id, emoji: '👍' });
    assert.equal((await until(a, 'update', (m) => m.msg.reactions)).msg.channel, 'off-topic');
    b.send({ t: 'chat', channel: 'random', text: 'old name' }); // an app that hasn't heard yet: not stored
    b.send({ t: 'pins', channel: 'off-topic' }); // answered after it: the room has had it before #random is back
    await b.next('pins');
    a.send({ t: 'admin', do: 'newchannel', name: 'random' });
    await until(a, 'channels', (m) => m.channels.includes('random'));
    assert.deepEqual((await member(s, 'dave')).welcome.history.random, []);
  },
  'renaming a voice channel: admins only; the people in it stay in it, and its scheduled jams follow': async (s) => {
    const [a, b] = await adminAndMember(s);
    b.send({ t: 'voice', joined: true, channel: 'lounge' });
    await memberIn(a, b.id, (m) => m.voice === 'lounge');
    a.send({ t: 'event', do: 'add', title: 'Jam', when: Date.now() + 3600000, voice: 'lounge' });
    await until(b, 'events', (m) => m.events.length);
    b.send({ t: 'admin', do: 'renamevoice', name: 'lounge', to: 'studio' });
    assert.equal(await noticeLike(b, /admins/), 'Only room admins can do that.');
    a.send({ t: 'admin', do: 'renamevoice', name: 'lounge', to: 'studio' });
    assert.deepEqual(await b.next('channelRenamed'), { t: 'channelRenamed', from: 'lounge', to: 'studio', voice: true });
    assert.deepEqual(await b.next('voiceChannels'), { t: 'voiceChannels', voiceChannels: ['studio'] });
    await memberIn(a, b.id, (m) => m.voice === 'studio');
    await until(b, 'events', (m) => m.events[0]?.voice === 'studio');
    assert.equal(await noticeLike(b, /renamed/), 'alice renamed 🔊 lounge to 🔊 studio.');
  },
  'disconnecting someone from voice: admins only, not yourself; they are told to hang up and stay in the room': async (s) => {
    const [a, b] = await adminAndMember(s);
    const off = (c, id) => c.send({ t: 'admin', do: 'disconnect', id });
    off(a, b.id);
    assert.equal(await noticeLike(a, /voice/), "They aren't in voice.");
    b.send({ t: 'voice', joined: true, channel: 'lounge' });
    await memberIn(a, b.id, (m) => m.voice === 'lounge');
    off(b, a.id);
    assert.equal(await noticeLike(b, /admins/), 'Only room admins can do that.');
    off(a, a.id);
    assert.equal(await noticeLike(a, /yourself/), "You can't do that to yourself.");
    off(a, b.id);
    assert.deepEqual(await b.next('moved'), { t: 'moved', by: 'alice' });
    await memberIn(a, b.id, (m) => m.voice === false);
    assert.equal(await noticeLike(b, /disconnected/), 'alice disconnected bob from voice.');
  },
  "a region's notes sent with a stale version are refused, so two editors never silently lose notes (#676)": async (s) => {
    const [a, b] = await adminAndMember(s);
    a.send({ t: 'jam', do: 'new', name: 'Riff' });
    const { song } = await a.next('jamSong');
    a.send({ t: 'jam', do: 'midi', song: song.id, name: 'Keys', sound: { kind: 'keys' }, start: 0, length: 48000, notes: [0, 480, 60, 100] });
    const made = (await until(b, 'jamSong', (m) => m.song.tracks.length)).song;
    const t = made.tracks[0],
      c = t.clips[0];
    const edit = { t: 'jam', do: 'clip', song: song.id, track: t.id, clip: c.id };
    a.send({ ...edit, notes: [0, 480, 62, 100], ifv: c.v });
    const after = (await until(b, 'jamSong', (m) => m.song.tracks[0].clips[0].v > c.v)).song;
    b.send({ ...edit, notes: [0, 480, 64, 100], ifv: c.v });
    assert.match(await noticeLike(b, /notes/), /Someone else changed these notes/);
    assert.deepEqual(after.tracks[0].clips[0].notes, [0, 480, 62, 100]);
  },
  "duplicating a track: its regions on the same files, the copy the maker's, beside the original": async (s) => {
    const [a, b] = await adminAndMember(s);
    a.send({ t: 'jam', do: 'new', name: 'Riff' });
    const { song } = await a.next('jamSong');
    await b.next('jamSong');
    a.send({ t: 'jam', do: 'midi', song: song.id, name: 'Keys', sound: { kind: 'keys' }, start: 0, length: 48000, notes: [] });
    const made = (await until(b, 'jamSong', (m) => m.song.tracks.length)).song;
    const track = made.tracks.at(-1);
    b.send({ t: 'jam', do: 'duptrack', song: song.id, track: track.id });
    const { tracks } = (await until(a, 'jamSong', (m) => m.song.tracks.length > made.tracks.length)).song;
    const copy = tracks[tracks.findIndex((t) => t.id === track.id) + 1];
    assert.deepEqual([copy.name, copy.by, copy.sound, copy.clips.length], ['Keys copy', 'bob', track.sound, 1]);
    assert.equal(new Set(tracks.flatMap((t) => [t.id, ...t.clips.map((c) => c.id)])).size, tracks.length + tracks.flatMap((t) => t.clips).length);
    b.send({ t: 'jam', do: 'duptrack', song: song.id, track: 999 });
    assert.equal(await noticeLike(b, /track/), 'That track is gone.');
  },
  // the "only from your voice channel" rule for call-setting signals is the app's (renderer: handleSignal), not the servers'
  'who is the same hash as the worker makes (#551): g: + the first 16 hex of sha256("who:<room>:<ownerKey>"), the room being the room name (worker) or the Host header (host, relay)': async (s) => {
    const key = 'w'.repeat(30);
    const a = await member(s, 'alice', { ownerKey: key });
    const [me] = await roster(a, (m) => m.length === 1);
    const room = s.backend === 'worker' ? s.room : `127.0.0.1:${s.port}`;
    assert.equal(me.who, 'g:' + require('node:crypto').createHash('sha256').update(`who:${room}:${key}`).digest('hex').slice(0, 16));
  },
  'signal: relayed only to its target, tagged with the sender; an unknown target is dropped': async (s) => {
    const [a, b, c] = [await member(s, 'alice'), await member(s, 'bob'), await member(s, 'carol')];
    a.send({ t: 'signal', to: b.id, data: { description: 'offer' } });
    assert.deepEqual(await b.next('signal'), { t: 'signal', from: a.id, data: { description: 'offer' } });
    a.send({ t: 'signal', to: 999, data: {} });
    await nothing(c, 'signal');
    assert.ok(!a.inbox.some((m) => m.t === 'signal'));
  },
  "playing together: the room clock, click and play to the sender's voice channel only (the sender too), a latecomer gets the click": async (s) => {
    const [a, b, c] = [await member(s, 'alice'), await member(s, 'bob'), await member(s, 'cy')];
    const t0 = Date.now();
    a.send({ t: 'time', c: 12.5 });
    const t = await a.next('time');
    assert.ok(t.c === 12.5 && t.s >= t0 - 5 && t.s <= Date.now() + 5 && Object.keys(t).length === 3, JSON.stringify({ ...t, t0 })); // ±5 ms: workerd's clock, like room.test.js
    a.send({ t: 'voice', joined: true, channel: 'lounge' });
    b.send({ t: 'voice', joined: true, channel: 'lounge' });
    await a.next('click');
    await b.next('click');
    const at = Date.now() + 400;
    a.send({ t: 'click', bpm: 120, beats: 4, at });
    const want = { t: 'click', bpm: 120, beats: 4, at, id: a.id };
    assert.deepEqual(await a.next('click'), want);
    assert.deepEqual(await b.next('click'), want);
    a.send({ t: 'click', bpm: 1000, beats: 4, at }); // refused
    a.send({ t: 'play', song: 's-1', from: 48000, at, loop: { from: 1, to: 3 } });
    assert.deepEqual(await b.next('play'), { t: 'play', song: 's-1', from: 48000, at, loop: { from: 1, to: 3 }, id: a.id });
    assert.ok(!b.inbox.some((m) => m.t === 'click'));
    c.send({ t: 'click', bpm: 90, beats: 3, at }); // not in voice: nothing
    await nothing(a, 'click');
    c.send({ t: 'voice', joined: true, channel: 'lounge' }); // a latecomer gets the running click
    assert.deepEqual(await c.next('click'), want);
    assert.ok(!c.inbox.some((m) => m.t === 'play')); // a plain channel's play isn't kept
    b.send({ t: 'click' }); // anyone stops it
    assert.deepEqual(await c.next('click'), { t: 'click', id: b.id });
  },
  'clip flag: in the roster only while in voice, the channel told; junk ignored; leaving voice ends it': async (s) => {
    const a = await member(s, 'alice');
    const b = await member(s, 'bob');
    const alice = (ok) => memberIn(b, a.id, ok);
    b.send({ t: 'voice', joined: true, channel: 'lounge' });
    a.send({ t: 'clip', on: true }); // not in voice: ignored
    a.send({ t: 'voice', joined: true, channel: 'lounge' });
    assert.equal((await alice((m) => m.voice === 'lounge')).clip, undefined);
    a.send({ t: 'clip', on: 'yes' }); // junk
    a.send({ t: 'clip', on: true });
    assert.equal((await alice((m) => m.clip)).voice, 'lounge');
    assert.equal(await noticeLike(b, /clip buffer/), 'alice turned on the clip buffer: the last few minutes of this call can be saved.');
    assert.ok(!a.inbox.some((m) => m.t === 'notice'));
    a.send({ t: 'voice', joined: false });
    assert.equal((await alice((m) => !m.voice)).clip, undefined);
    a.send({ t: 'voice', joined: true, channel: 'lounge' });
    assert.equal((await alice((m) => m.voice === 'lounge')).clip, undefined); // stays off on the way back
  },
  'seamless reconnect: the same id back for its secret (also over a socket not closed yet), a new id for a spent or wrong one': async (s) => {
    const a = await member(s, 'alice');
    const b = await member(s, 'bob');
    a.close();
    await a.closed;
    const a2 = await member(s, 'alice', { resume: { id: a.id, secret: a.welcome.resume } });
    assert.ok(a2.id === a.id && a2.welcome.resumed === true && a2.welcome.resume !== a.welcome.resume && !a.welcome.resumed);
    for (const resume of [{ id: a.id, secret: a.welcome.resume }, { id: b.id, secret: a2.welcome.resume }, 'junk']) {
      const x = await member(s, 'mallory', { resume });
      assert.ok(![a.id, b.id].includes(x.id) && !x.welcome.resumed, JSON.stringify(resume));
      x.close();
    }
    const a3 = await member(s, 'alice', { resume: { id: a.id, secret: a2.welcome.resume } }); // a blip not seen yet
    assert.equal(a3.id, a.id);
    await a2.closed;
    assert.deepEqual(
      (await roster(b, (m) => m.length === 2 && m[0].id === a.id)).map((m) => [m.id, m.name]),
      [
        [a.id, 'alice'],
        [b.id, 'bob']
      ]
    );
  },
  "a seamless reconnect can't take the name of someone here": async (s, D) => {
    await member(s, 'alice', undefined, '10.0.0.1');
    const b = await member(s, 'bob', undefined, '10.0.0.2');
    const c = connect(s, '10.0.0.3');
    await c.join('Alice', 'pw', { ownerKey: 'another-installs-owner-key-0123456789', resume: { id: b.id, secret: b.welcome.resume } });
    const got = await Promise.race([c.next('welcome'), c.next('error')]);
    if (D.resumeName) assert.match(got.msg, /already called Alice/);
    else assert.equal(got.t, 'welcome');
  },
  "a seamless reconnect passes by the same person's other computer: its lite socket has the name too": async (s) => {
    for (const stillHere of [true, false]) {
      const name = stillHere ? 'alice' : 'carol';
      const a = await member(s, name, undefined, '10.0.0.1');
      // false: every socket went (a deploy), and the laptop is back first
      if (!stillHere) (a.close(), await a.closed);
      const laptop = connect(s, '10.0.0.2');
      await laptop.join(name, 'pw', { ownerKey: 'the-laptops-owner-key-0123456789abc', lite: { since: {} } });
      assert.equal((await laptop.next('welcome')).lite, true);
      const back = connect(s, '10.0.0.3');
      await back.join(name, 'pw', { resume: { id: a.id, secret: a.welcome.resume } });
      const got = await Promise.race([back.next('welcome'), back.next('error')]);
      assert.deepEqual([got.t, got.id, got.resumed], ['welcome', a.id, true]);
      const both = await roster(back, (m) => m.filter((x) => x.name === name).length === 2);
      assert.equal(both.filter((x) => x.name === name && x.lite).length, 1, 'the laptop stays');
    }
  },
  'two reconnects with one secret at once: one gets the id back, the other is a new join that still needs a free name': async (s) => {
    const a = await member(s, 'alice');
    const b = await member(s, 'bob');
    a.close();
    await a.closed;
    const [x, y] = [connect(s), connect(s)];
    const resume = { id: a.id, secret: a.welcome.resume };
    await Promise.all([x.join('alice', 'pw', { resume }), y.join('alice', 'pw', { resume })]);
    const got = await Promise.all([x, y].map((c) => Promise.race([c.next('welcome'), c.next('error')])));
    assert.ok(
      got.some((m) => m.id === a.id && m.resumed),
      JSON.stringify(got)
    );
    // the roster once it settles: the loser was a new join, so the name check let only one alice stay (here the same
    // address's, so the newer gives way), and no id is held twice
    let last, m;
    while ((m = await b.next('members', 500))) last = m.members;
    const ids = last.map((x) => x.id);
    assert.equal(new Set(ids).size, ids.length, JSON.stringify(last));
    assert.deepEqual(last.map((x) => x.name).sort(), ['alice', 'bob'], JSON.stringify(last));
  },
  'jam songs: new (to everyone, created for its maker), open (its chat, then the song), an unknown one, its jam voice, delete': async (s) => {
    const a = await member(s, 'alice');
    const b = await member(s, 'bob');
    a.send({ t: 'jam', do: 'new', name: 'Riff' });
    const made = await a.next('jamSong');
    const song = made.song;
    assert.deepEqual([made.from, made.created, song.name], [a.id, true, 'Riff']);
    const seen = await b.next('jamSong');
    assert.deepEqual([seen.song.id, seen.from, seen.created], [song.id, a.id, true]); // everyone: \`from\` says whose app opens it
    assert.deepEqual(
      (await b.next('jams')).jams.map((j) => [j.id, j.name]),
      [[song.id, 'Riff']]
    );
    b.send({ t: 'jam', do: 'open', song: song.id });
    const chat = await b.next('jamChat');
    assert.deepEqual([chat.channel, chat.msgs, chat.mine], [`jam:${song.id}`, [], []]); // its system lines come beside msgs (#637)
    assert.deepEqual(await b.next('jamSong'), { t: 'jamSong', song: { ...song, mine: [] } }); // mine: per member (bob made nothing)
    b.send({ t: 'jam', do: 'open', song: 'nope' });
    assert.deepEqual(await b.next('jamSong'), { t: 'jamSong', song: { id: 'nope', deleted: true } });
    b.send({ t: 'voice', joined: true, channel: `jam:${song.id}` });
    await roster(a, (m) => m.find((x) => x.id === b.id)?.voice === `jam:${song.id}`);
    a.send({ t: 'jam', do: 'delsong', song: song.id });
    assert.deepEqual(await b.next('jamSong'), { t: 'jamSong', song: { id: song.id, deleted: true }, from: a.id });
    assert.deepEqual((await until(b, 'jams', (m) => !m.jams.length)).jams, []);
    await roster(a, (m) => m.find((x) => x.id === b.id)?.voice === false); // its jam voice went with it
  },
  "a deleted channel's and a deleted song's message numbers are never given out again (#1608)": async (s) => {
    const a = await member(s, 'alice');
    const say = async (channel, text) => {
      a.send({ t: 'chat', channel, text });
      return (await until(a, 'chat', (m) => m.msg.text === text)).msg.id;
    };
    await say('general', 'stays');
    a.send({ t: 'jam', do: 'new', name: 'Riff' });
    const { song } = await a.next('jamSong');
    await say(`jam:${song.id}`, 'in the song');
    a.send({ t: 'admin', do: 'newchannel', name: 'doomed' });
    await until(a, 'channels', (m) => m.channels.includes('doomed'));
    const newest = await say('doomed', 'newest');
    a.send({ t: 'admin', do: 'deletechannel', name: 'doomed' });
    await until(a, 'channels', (m) => !m.channels.includes('doomed'));
    // a second delete, of older numbers, before anything new: what is remembered must not go down
    a.send({ t: 'jam', do: 'delsong', song: song.id });
    await until(a, 'jamSong', (m) => m.song.deleted);
    const after = await say('general', 'after');
    assert.ok(after > newest, `${after} after ${newest}`);
    // the newest in a song's chat, too
    a.send({ t: 'jam', do: 'new', name: 'Two' });
    const two = (await until(a, 'jamSong', (m) => m.song.name === 'Two')).song;
    const inSong = await say(`jam:${two.id}`, 'newest in a song');
    a.send({ t: 'jam', do: 'delsong', song: two.id });
    await until(a, 'jamSong', (m) => m.song.deleted);
    const later = await say('general', 'later');
    assert.ok(later > inSong, `${later} after ${inSong}`);
  },
  "song news (#631): a song chat's messages since your mark, else since `since`; nothing without either or nothing newer": async (s) => {
    const a = await member(s, 'alice');
    a.send({ t: 'jam', do: 'new', name: 'Riff' });
    const { song } = await a.next('jamSong');
    const chat = `jam:${song.id}`;
    a.send({ t: 'chat', channel: chat, text: '@bob listen' });
    const said = (await until(a, 'chat', (m) => m.msg.text === '@bob listen')).msg;
    const b = await member(s, 'bob');
    b.send({ t: 'songNews', reads: {}, since: said.ts - 1 });
    const news = await b.next('songNews');
    assert.deepEqual([Object.keys(news.history), news.history[chat].at(-1).text, news.mine], [[chat], '@bob listen', []]);
    const c = await member(s, 'carol');
    c.send({ t: 'songNews', reads: {} }); // a new device: quiet
    c.send({ t: 'songNews', reads: { [chat]: said.ts }, since: 1 }); // the mark wins over since: read
    await nothing(c, 'songNews');
    const d = connect(s); // a background room's connection asks the same, for the rail
    await d.join('dee', 'pw', { lite: {} });
    await d.next('welcome');
    d.send({ t: 'songNews', reads: {}, since: said.ts - 1 });
    assert.equal((await d.next('songNews')).history[chat].at(-1).text, '@bob listen');
  },
  "song notes (#708): a note and a reply reach everyone, each with their own mine; a stranger can't delete it (on the host everyone on loopback is an admin)": async (s, D) => {
    const a = await member(s, 'alice');
    const b = await member(s, 'bob');
    a.send({ t: 'jam', do: 'new', name: 'Riff' });
    const { song } = await a.next('jamSong');
    await b.next('jamSong');
    a.send({ t: 'jam', do: 'comment', song: song.id, at: 48000, len: 96000, text: 'drums too busy @bob', color: 2 });
    const [mine, theirs] = [await until(a, 'jamSong', (m) => m.song.comments), await until(b, 'jamSong', (m) => m.song.comments)];
    const note = theirs.song.comments[0];
    assert.deepEqual({ ...note, ts: 0 }, { id: 1, by: 'alice', ts: 0, at: 48000, len: 96000, text: 'drums too busy @bob', color: 2 }); // no byKey
    assert.deepEqual([mine.song.mine, theirs.song.mine], [[song.id, 1], []]);
    b.send({ t: 'jam', do: 'comment', song: song.id, comment: 1, reply: 'on it' });
    assert.deepEqual(
      (await until(a, 'jamSong', (m) => m.song.comments?.[0].replies)).song.comments[0].replies.map((r) => [r.by, r.text]),
      [['bob', 'on it']]
    );
    if (D.everyoneAdmin) return;
    b.send({ t: 'jam', do: 'comment', song: song.id, comment: 1, del: true });
    assert.deepEqual(await b.next('notice'), { t: 'notice', text: 'Only whoever wrote it (or an admin) can change a note.' });
  },
  'song notes follow their region to another track, and keep it when the old track is deleted': async (s) => {
    const a = await member(s, 'alice');
    a.send({ t: 'jam', do: 'new', name: 'Riff' });
    const sid = (await a.next('jamSong')).song.id;
    const jam = async (msg, ok) => {
      a.send({ t: 'jam', song: sid, ...msg });
      return (await until(a, 'jamSong', (m) => ok(m.song))).song;
    };
    const region = { do: 'midi', start: 0, length: 96000, sound: { kind: 'keys' } };
    await jam(region, (x) => x.tracks.length === 1);
    const [from, to] = (await jam(region, (x) => x.tracks.length === 2)).tracks;
    const clip = from.clips[0].id;
    await jam({ do: 'comment', at: 100, text: 'here', track: from.id, clip }, (x) => x.comments);
    const note = (song) => [song.comments[0].clip, song.comments[0].track, song.comments[0].at];
    const moved = await jam({ do: 'clip', track: from.id, clip, to: to.id }, (x) => x.tracks[1].clips.length === 2);
    assert.deepEqual(note(moved), [clip, to.id, 100]);
    const gone = await jam({ do: 'deltrack', track: from.id }, (x) => x.tracks.length === 1);
    assert.deepEqual(note(gone), [clip, to.id, 100]);
  },
  'riff tickets: refusals as {t:"jamTicket", req, error}, a ticket when it fits, at most 4 open per member': async (s) => {
    const a = await member(s, 'alice');
    const ask = async (req, more) => {
      a.send({ t: 'jam', do: 'riff', req, channel: 'general', size: 1000, length: 2, peaks: [0.5], ...more });
      return until(a, 'jamTicket', (m) => m.req === req);
    };
    assert.deepEqual(await ask(1, { channel: 'nope' }), { t: 'jamTicket', req: 1, error: 'That channel is gone.' });
    assert.deepEqual(await ask(2, { length: 0 }), { t: 'jamTicket', req: 2, error: 'A riff is up to 60 seconds.' });
    assert.deepEqual(await ask(3, { size: 3 * 2 ** 20 }), { t: 'jamTicket', req: 3, error: 'A riff can be up to 2 MB.' });
    for (let req = 4; req < 8; req++) {
      const t = await ask(req);
      assert.ok(Object.keys(t).length === 3 && /^[\w-]{36}$/.test(t.ticket), JSON.stringify(t));
    }
    assert.deepEqual(await ask(8), { t: 'jamTicket', req: 8, error: 'You have 4 uploads going: wait for one to finish.' });
  },
  'kick and ban: admins only; not an admin, not yourself, not your own connection; the kicked get an error, the roster names who went': async (s, D) => {
    const [a, b] = await adminAndMember(s);
    const c = await member(s, 'carol');
    b.send({ t: 'admin', do: 'kick', id: a.id });
    assert.equal(await noticeLike(b, /admins/), 'Only room admins can do that.');
    a.send({ t: 'admin', do: 'kick', id: a.id });
    assert.equal(await noticeLike(a, /yourself/), "You can't do that to yourself.");
    a.send({ t: 'admin', do: 'kick', id: 999 });
    assert.equal(await noticeLike(a, /aren't in/), "They aren't in the room.");
    if (!D.everyoneAdmin) {
      // on host.ts carol is an admin (loopback); the room server's isn't
      a.send({ t: 'admin', do: 'admin', id: c.id });
      await noticeLike(c, /carol is now an admin/);
    }
    a.send({ t: 'admin', do: 'kick', id: c.id });
    assert.equal(await noticeLike(a, /Admins can't/), "Admins can't be removed. Take away their admin first.");
    a.send({ t: 'admin', do: 'ban', id: b.id }); // every test socket shares one address
    assert.equal(await noticeLike(a, /connection/), 'They share your internet connection: kick them instead.');
    a.send({ t: 'admin', do: 'kick', id: b.id });
    assert.deepEqual(await b.next('error'), { t: 'error', msg: 'alice removed you from the room.' });
    await b.closed;
    const kicked = await until(c, 'members', (m) => m.gone !== undefined);
    assert.ok(kicked.gone === b.id && !kicked.members.some((m) => m.id === b.id), JSON.stringify(kicked));
    assert.equal(await noticeLike(c, /removed bob/), 'alice removed bob.');
    a.send({ t: 'admin', do: 'unban' });
    assert.equal(await noticeLike(a, /banned/), 'Everyone banned can join again.');
  },
  'leave (#610): {t:"leave"} is taken quietly (the socket closes after it); a guest who leaves is never listed as Offline': async (s, D) => {
    const a = await member(s, 'alice');
    const b = await member(s, 'bob');
    await b.send({ t: 'leave' });
    await nothing(b, 'error');
    b.close();
    await roster(a, (m) => m.length === 1);
    assert.deepEqual((await member(s, 'carol')).welcome.offline, D.offline ? [] : undefined);
  },
  'an unknown admin command is answered': async (s) => {
    const a = await member(s, 'alice');
    a.send({ t: 'admin', do: 'nope' });
    assert.equal((await a.next('notice', 500))?.text, 'Unknown command.');
  },
  'admin and unadmin: everyone told, the roster shows it; a promoted member gets a key only on the room server': async (s, D) => {
    const [a, b] = await adminAndMember(s);
    a.send({ t: 'admin', do: 'admin', id: b.id });
    assert.equal(await noticeLike(a, /now an admin/), 'bob is now an admin.');
    assert.deepEqual(
      (await roster(a, (m) => m[1].admin)).map((m) => m.admin),
      [true, true]
    );
    const key = await b.next('key', 300);
    assert.equal(!!key, D.adminKeys);
  },
  "forward: into a channel with who wrote it (never the sender's claim), or as a DM; gone sources and channels refused": async (s) => {
    const [a, b] = await adminAndMember(s);
    a.send({ t: 'chat', channel: 'general', text: 'original' });
    const src = (await b.next('chat')).msg;
    b.send({ t: 'forward', channel: 'random', src: { channel: 'general', id: src.id }, text: 'not this' });
    const fwd = (await until(a, 'chat', (m) => m.msg.fwd)).msg;
    assert.deepEqual([fwd.channel, fwd.name, fwd.text, fwd.fwd], ['random', 'bob', 'original', { name: 'alice', channel: 'general', ts: src.ts }]);
    b.send({ t: 'forward', channel: 'nope', src: { channel: 'general', id: src.id } });
    assert.equal((await b.next('notice')).text, 'That channel is gone.');
    b.send({ t: 'forward', channel: 'random', src: { channel: 'random', id: src.id } }); // the id is in another channel
    assert.equal((await b.next('notice')).text, 'That message is gone.');
    b.send({ t: 'dm', to: a.id, src: { channel: 'general', id: src.id } });
    const dm = (await a.next('dm')).msg;
    assert.deepEqual([dm.from, dm.to, dm.text, dm.fwd.name], [b.id, a.id, 'original', 'alice']);
  },
  'forward as a DM: a refused one says why with its nonce, as every other DM refusal': async (s) => {
    const [a, b] = await adminAndMember(s);
    b.send({ t: 'dm', to: a.id, src: { channel: 'general', id: 999 }, nonce: 'f-1' });
    assert.deepEqual(await b.next('notice'), { t: 'notice', text: 'That message is gone.', nonce: 'f-1' });
  },
  'mute, deafen and status: in the roster (the first two only while in voice); no change, no roster': async (s) => {
    const a = await member(s, 'alice');
    const b = await member(s, 'bob');
    const alice = (ok) => memberIn(b, a.id, ok);
    a.send({ t: 'mic', muted: true, deafened: false }); // not in voice: ignored
    a.send({ t: 'status', status: ' writing ', presence: 'dnd', activity: 'Reaper', x: 1 });
    assert.deepEqual(await alice((m) => m.status), { id: a.id, name: 'alice', voice: false, admin: true, status: 'writing', presence: 'dnd', activity: 'Reaper' });
    a.send({ t: 'status', status: 'writing', presence: 'dnd', activity: 'Reaper' }); // the same: no roster
    await nothing(b, 'members');
    a.send({ t: 'voice', joined: true, channel: 'lounge' });
    await alice((m) => m.voice === 'lounge');
    a.send({ t: 'mic', muted: 'yes', deafened: false }); // junk
    a.send({ t: 'mic', muted: true, deafened: true });
    const muted = await alice((m) => m.muted);
    assert.deepEqual([muted.muted, muted.deafened], [true, true]);
    a.send({ t: 'voice', joined: false });
    const out = await alice((m) => !m.voice);
    assert.deepEqual([out.muted, out.deafened, out.status], [undefined, undefined, 'writing']);
  },
  'statuses (#743): an emoji, up to 128 characters and Invisible in the roster, the same on both servers; never baby talk': async (s) => {
    const a = await member(s, 'alice');
    const b = await member(s, 'bob');
    const alice = (ok) => memberIn(b, a.id, ok);
    a.send({ t: 'admin', do: 'babytalk', on: true });
    await b.next('babytalk');
    a.send({ t: 'status', status: `three little rabbits ${'x'.repeat(200)}`, emoji: '🎸', presence: 'idle' });
    const m = await alice((x) => x.emoji);
    assert.deepEqual([[...m.status].length, m.status.slice(0, 20), m.emoji, m.presence], [128, 'three little rabbits', '🎸', 'idle']); // as typed
    a.send({ t: 'status', status: 'secret', emoji: '🎸', presence: 'invisible', activity: 'Reaper' }); // Invisible says nothing more
    assert.deepEqual(await alice((x) => x.presence === 'invisible'), { id: a.id, name: 'alice', voice: false, admin: true, presence: 'invisible' });
    a.send({ t: 'status', status: 'back', emoji: '🎸🎸', presence: 'away' }); // two emoji, an unknown presence: left out
    assert.deepEqual(await alice((x) => x.status === 'back'), { id: a.id, name: 'alice', voice: false, admin: true, status: 'back' });
  },
  "an old app's raise hand (removed, #658): ignored, no roster, no notice; the connection carries on": async (s) => {
    const a = await member(s, 'alice');
    const b = await member(s, 'bob');
    a.send({ t: 'voice', joined: true, channel: 'lounge' });
    await memberIn(b, a.id, (m) => m.voice === 'lounge');
    a.send({ t: 'hand', up: true });
    await Promise.all([nothing(b, 'members'), nothing(a, 'notice')]);
    a.send({ t: 'mic', muted: true, deafened: false });
    assert.equal((await memberIn(b, a.id, (m) => m.muted)).hand, undefined);
  },
  'channel topics: admins set and clear them; everyone gets the channels with their topics; a deleted channel takes its topic': async (s) => {
    const [a, b] = await adminAndMember(s);
    b.send({ t: 'admin', do: 'topic', name: 'general', text: 'mine' });
    assert.equal(await noticeLike(b, /admins/), 'Only room admins can do that.');
    a.send({ t: 'admin', do: 'topic', name: '#Random', text: '  links  ' });
    assert.deepEqual(await b.next('channels'), { t: 'channels', channels: ['general', 'random'], topics: { random: 'links' } });
    assert.equal(await noticeLike(b, /topic/), 'alice set the topic of #random.');
    a.send({ t: 'admin', do: 'topic', name: 'nope', text: 'x' });
    assert.equal(await noticeLike(a, /There's no/), "There's no #nope.");
    assert.deepEqual((await member(s, 'carol')).welcome.topics, { random: 'links' });
    a.send({ t: 'admin', do: 'topic', name: 'random', text: '' });
    assert.deepEqual((await b.next('channels')).topics, {});
    assert.equal(await noticeLike(b, /topic/), 'alice cleared the topic of #random.');
    a.send({ t: 'admin', do: 'topic', name: 'random', text: 'again' });
    await b.next('channels');
    a.send({ t: 'admin', do: 'deletechannel', name: 'random' });
    assert.deepEqual(await until(b, 'channels', (m) => !m.channels.includes('random')), { t: 'channels', channels: ['general'], topics: {} });
  },
  'soundboard: anyone adds and removes MyInstants sounds (everyone gets the board, joiners too); a play reaches the voice channel only': async (s) => {
    const [a, b] = await adminAndMember(s);
    const c = await member(s, 'carol');
    const url = 'https://www.myinstants.com/media/sounds/bruh.mp3';
    b.send({ t: 'board', do: 'add', name: 'bruh', url: 'https://evil.example/x.mp3' });
    assert.equal((await b.next('notice')).text, "That isn't a MyInstants sound.");
    b.send({ t: 'board', do: 'add', name: ' bruh ', url });
    assert.deepEqual(await a.next('board'), { t: 'board', sounds: [{ name: 'bruh', url }] });
    assert.deepEqual((await member(s, 'dave')).welcome.board, [{ name: 'bruh', url }]);
    b.send({ t: 'sound', url }); // not in voice: nothing
    for (const x of [a, b]) x.send({ t: 'voice', joined: true, channel: 'lounge' });
    await roster(c, (m) => m.filter((x) => x.voice === 'lounge').length === 2);
    b.send({ t: 'sound', url: 'https://www.myinstants.com/media/sounds/nope.mp3' }); // not on the board: nothing
    b.send({ t: 'sound', url });
    for (const x of [a, b]) assert.deepEqual(await x.next('sound'), { t: 'sound', from: b.id, name: 'bruh', url });
    await nothing(c, 'sound');
    b.send({ t: 'board', do: 'remove', name: 'bruh', url });
    await until(c, 'board', (m) => !m.sounds.length);
  },
  'soundboard edits are rationed per address (LIMITS.board: each is a write)': async (s) => {
    const [, b] = await adminAndMember(s); // bob: host.ts doesn't ration its own admin
    for (let i = 0; i < 6; i++) b.send({ t: 'board', do: 'add', name: `s${i}`, url: `https://www.myinstants.com/media/sounds/s${i}.mp3` });
    assert.equal((await b.next('notice', 1000))?.text, 'Slow down: too many soundboard changes at once.');
  },
  'room stickers: admins add and remove them; a welcome lists their names, each picture is asked for; a sticker message stays one': async (s, D) => {
    if (!D.stickers) return;
    const [a, b] = await adminAndMember(s);
    // a PNG's header at w x 1: what a server reads of it
    const png = (w, extra = 0) => {
      const b = Buffer.alloc(33 + extra);
      b.write('\x89PNG\r\n\x1a\n\0\0\0\rIHDR', 'latin1');
      b.writeUInt32BE(w, 16);
      b.writeUInt32BE(1, 20);
      return `data:image/png;base64,${b.toString('base64')}`;
    };
    const pic = png(320, 200 * 1024); // past the 256 KB a socket message used to take
    b.send({ t: 'sticker', do: 'add', name: 'party', pic });
    assert.equal((await b.next('notice')).text, 'Only room admins can change the room stickers.');
    for (const bad of [png(321), png(1, 256 * 1024)]) {
      a.send({ t: 'sticker', do: 'add', name: 'party', pic: bad });
      assert.match((await a.next('notice')).text, /up to 320 px and 256 KB/);
    }
    a.send({ t: 'sticker', do: 'add', name: 'party', pic });
    assert.deepEqual(await b.next('stickers'), { t: 'stickers', stickers: ['party'] });
    b.send({ t: 'sticker', do: 'get', name: 'party' });
    assert.deepEqual(await b.next('sticker'), { t: 'sticker', name: 'party', pic });
    assert.deepEqual((await member(s, 'carol')).welcome.stickers, ['party']);
    a.send({ t: 'admin', do: 'babytalk', on: true });
    await b.next('babytalk');
    a.send({ t: 'chat', channel: 'general', text: '[sticker: party]' });
    assert.equal((await b.next('chat')).msg.text, '[sticker: party]');
    a.send({ t: 'sticker', do: 'remove', name: 'party' });
    assert.deepEqual(await b.next('stickers'), { t: 'stickers', stickers: [] });
  },
  'room emoji: admins add and remove them; everyone and joiners get the list; :name: reacts only while the room has it': async (s) => {
    const [a, b] = await adminAndMember(s);
    const pic = 'data:image/png;base64,iVBORw0KGgoAAAA=';
    b.send({ t: 'emoji', do: 'add', name: 'party', pic });
    assert.equal((await b.next('notice')).text, 'Only room admins can change the room emoji.');
    a.send({ t: 'emoji', do: 'add', name: 'party', pic: 'data:image/svg+xml;base64,PHN2Zz4=' });
    assert.match((await a.next('notice')).text, /PNG or GIF/);
    a.send({ t: 'emoji', do: 'add', name: 'party', pic });
    assert.deepEqual(await b.next('emoji'), { t: 'emoji', emoji: [{ name: 'party', pic }] });
    assert.deepEqual((await member(s, 'carol')).welcome.emoji, [{ name: 'party', pic }]);
    a.send({ t: 'chat', channel: 'general', text: 'hi' });
    const { msg } = await b.next('chat');
    b.send({ t: 'react', channel: 'general', id: msg.id, emoji: ':party:' });
    assert.deepEqual((await b.next('update')).msg.reactions, { ':party:': ['bob'] });
    a.send({ t: 'emoji', do: 'remove', name: 'party' });
    assert.deepEqual(await b.next('emoji'), { t: 'emoji', emoji: [] });
    b.send({ t: 'react', channel: 'general', id: msg.id, emoji: ':nope:' });
    assert.equal(await noticeLike(b, /reaction/), 'Unknown reaction.');
  },
  "a room's display name and picture: admins only, limited and checked by the server; everyone and joiners get them; removable": async (s) => {
    const [a, b] = await adminAndMember(s);
    const pic = 'data:image/png;base64,iVBORw0KGgoAAAA=';
    const admin = (c, op) => c.send({ t: 'admin', ...op });
    admin(b, { do: 'roomname', name: 'Nope' });
    assert.equal((await b.next('notice')).text, 'Only room admins can do that.');
    admin(b, { do: 'roompic', pic });
    assert.equal((await b.next('notice')).text, 'Only room admins can do that.');
    // nothing set: the welcome is as it was before these fields
    const before = (await member(s, 'carol')).welcome;
    assert.ok(!('roomName' in before) && !('roomPic' in before));
    // cleaned like other text (no newlines), 40 characters
    admin(a, { do: 'roomname', name: '  The\nBand ' + 'x'.repeat(60) });
    const name = 'The Band ' + 'x'.repeat(31);
    assert.deepEqual(await b.next('roomLook'), { t: 'roomLook', name });
    for (const c of [a, b]) await until(c, 'notice', (m) => m.text === 'alice renamed the room to ' + name + '.');
    for (const bad of ['data:image/svg+xml;base64,PHN2Zz4=', 'https://example.com/x.png', 'data:image/png;base64,iVBORw0KGgo' + 'A'.repeat(65536), 7]) {
      admin(a, { do: 'roompic', pic: bad });
      assert.match((await a.next('notice', 2000)).text, /PNG or GIF up to 64 KB/);
    }
    admin(a, { do: 'roompic', pic });
    assert.deepEqual(await b.next('roomLook'), { t: 'roomLook', name, pic });
    const { welcome } = await member(s, 'dave');
    assert.equal(welcome.roomName, name);
    assert.equal(welcome.roomPic, pic);
    admin(a, { do: 'roompic', pic: null });
    assert.deepEqual(await b.next('roomLook'), { t: 'roomLook', name });
    admin(a, { do: 'roomname', name: '' });
    assert.deepEqual(await b.next('roomLook'), { t: 'roomLook' });
    await until(b, 'notice', (m) => m.text === "alice removed the room's name.");
  },
  "/ee (admins): the phrase list to everyone and in a joiner's welcome, what was done to the admin only; a non-admin, junk and limits refused; rationed": async (s, D) => {
    const [a, b] = await adminAndMember(s);
    const ee = (op, phrase) => a.send({ t: 'admin', do: 'ee', op, phrase });
    b.send({ t: 'admin', do: 'ee', op: 'add', phrase: 'purple monkey' });
    assert.equal((await b.next('notice')).text, 'Only room admins can do that.');
    ee('add', 'x');
    assert.match((await a.next('notice')).text, /2–60/);
    ee('zap', 'ok ok');
    assert.equal((await a.next('notice')).text, 'Unknown command.');
    ee('add', { toString: 1 });
    assert.match((await a.next('notice')).text, /2–60/);
    ee('add', 'Purple  Monkey!');
    assert.deepEqual(await b.next('ee'), { t: 'ee', ee: ['purple monkey'] });
    assert.equal((await a.next('notice')).text, 'Added "purple monkey".');
    assert.deepEqual((await member(s, 'carol')).welcome.ee, ['purple monkey']);
    ee('add', 'purple monkey'); // the 5th in 10 s
    assert.match((await a.next('notice')).text, /already on the list/);
    ee('remove', 'purple monkey');
    if (D.eeLimited) assert.equal((await a.next('notice')).text, 'Slow down: too many changes at once.');
    else assert.deepEqual(await b.next('ee'), { t: 'ee', ee: [] });
    await nothing(b, 'notice'); // never told what the admin did
  },
  'magic words (#721): the list to admins only (on asking and on every change), never in a welcome; a new message carries markers, never the words; toggled off, none; baby talk never stops one':
    async (s) => {
      const [a, b] = await adminAndMember(s);
      assert.ok(!('magic' in a.welcome) && !('magic' in b.welcome));
      b.send({ t: 'admin', do: 'magic', op: 'get' });
      assert.equal(await noticeLike(b, /admins/), 'Only room admins can do that.');
      a.send({ t: 'admin', do: 'magic', op: 'get' });
      assert.deepEqual(await a.next('magic'), { t: 'magic', magic: { off: [], custom: [] } });
      const say = async (text) => {
        b.send({ t: 'chat', channel: 'general', text });
        const [toA, toB] = await Promise.all([a.next('chat'), b.next('chat')]);
        assert.deepEqual(toA.fx, toB.fx);
        return toB.fx;
      };
      assert.deepEqual(await say('a RAINY day'), [{ id: 'rain' }]);
      assert.equal(await say('a brainy day'), undefined);
      a.send({ t: 'admin', do: 'magic', op: 'toggle', id: 'rain', on: false });
      assert.deepEqual((await a.next('magic')).magic.off, ['rain']);
      assert.equal(await say('a rainy day'), undefined);
      a.send({ t: 'admin', do: 'magic', op: 'save', word: 'x', style: 'burst', emoji: ['🐒'] });
      assert.match(await noticeLike(a, /magic word/), /2–40/);
      a.send({ t: 'admin', do: 'magic', op: 'save', word: ' Purple  Monkey ', style: 'burst', emoji: ['🐒'], sound: 'pop' });
      assert.deepEqual((await a.next('magic')).magic.custom, [{ word: 'purple monkey', style: 'burst', emoji: ['🐒'], sound: 'pop', on: true }]);
      a.send({ t: 'admin', do: 'babytalk', on: true });
      await Promise.all([a.next('babytalk'), b.next('babytalk')]);
      const fx = await say('really, I love a purple monkey');
      assert.deepEqual(fx, [{ style: 'burst', emoji: ['🐒'], sound: 'pop' }, { id: 'love' }]);
      await nothing(b, 'magic'); // a non-admin never gets the list
      const c = await member(s, 'carol', undefined, '10.0.0.3');
      assert.ok(!('magic' in c.welcome));
    },
  'scheduled jams: after the welcome, to everyone on a change (each their own mine, never a byKey); Going; only its maker or an admin deletes': async (s) => {
    const [a, b] = await adminAndMember(s);
    const keyed = await member(s, 'carol', { ownerKey: 'k'.repeat(32) });
    assert.deepEqual(await keyed.next('events'), { t: 'events', events: [], mine: [] });
    const when = Date.now() + 864e5;
    keyed.send({ t: 'event', do: 'add', title: ' Friday   jam ', when, voice: 'lounge' });
    const added = await b.next('events');
    const e = added.events[0];
    assert.deepEqual([added.events.length, e.title, e.when, e.voice, e.by, e.going, 'byKey' in e, added.mine], [1, 'Friday jam', when, 'lounge', 'carol', ['carol'], false, []]);
    assert.deepEqual((await keyed.next('events')).mine, [e.id]);
    b.send({ t: 'event', do: 'rsvp', id: e.id, going: true });
    await until(a, 'events', (m) => m.events[0]?.going.join() === 'carol,bob');
    b.send({ t: 'event', do: 'delete', id: e.id });
    assert.equal((await b.next('notice')).text, 'Only whoever made it, or an admin, can delete it.');
    b.send({ t: 'event', do: 'add', title: 'x', when: Date.now() - 864e5 });
    assert.equal((await b.next('notice')).text, 'Pick a time in the coming year.');
    b.send({ t: 'event', do: 'edit', id: e.id, title: 'Late', when });
    assert.equal((await b.next('notice')).text, 'Only whoever made it, or an admin, can change it.');
    keyed.send({ t: 'event', do: 'edit', id: e.id, title: ' Late  jam ', when: when + 1000 });
    const ed = await until(b, 'events', (m) => m.events[0]?.title === 'Late jam');
    assert.deepEqual([ed.events[0].when, ed.events[0].voice, ed.events[0].going], [when + 1000, undefined, ['carol', 'bob']]);
    keyed.send({ t: 'event', do: 'edit', id: e.id, title: 'x', when: 5 });
    assert.equal((await keyed.next('notice')).text, 'Pick a time in the coming year.');
    a.send({ t: 'event', do: 'delete', id: e.id });
    assert.deepEqual(await until(b, 'events', (m) => !m.events.length), { t: 'events', events: [], mine: [] });
  },
  'ring: to the one rung only, from someone in voice; not someone already in your channel; once per pair per 30 s': async (s) => {
    const [a, b, c] = [await member(s, 'alice'), await member(s, 'bob'), await member(s, 'carol')];
    a.send({ t: 'ring', to: b.id });
    assert.equal((await a.next('notice')).text, 'Join a voice channel first, then ring them.');
    a.send({ t: 'voice', joined: true, channel: 'lounge' });
    await a.next('click');
    a.send({ t: 'ring', to: 999 });
    assert.equal((await a.next('notice')).text, "They aren't in the room anymore.");
    a.send({ t: 'ring', to: b.id });
    assert.deepEqual(await b.next('ring'), { t: 'ring', from: a.id, channel: 'lounge' });
    a.send({ t: 'ring', to: b.id });
    assert.equal((await a.next('notice')).text, 'You just rang them: wait 30 seconds before ringing again.');
    c.send({ t: 'voice', joined: true, channel: 'lounge' });
    await c.next('click');
    a.send({ t: 'ring', to: c.id }); // already here: ignored
    await nothing(c, 'ring');
  },
  'search: case aside beyond ASCII too (É finds é)': async (s) => {
    const a = await member(s, 'alice');
    a.send({ t: 'chat', channel: 'general', text: 'Élan vital' });
    await a.next('chat');
    a.send({ t: 'search', q: 'élan' });
    assert.deepEqual(
      (await a.next('search')).results.map((r) => r.text),
      ['Élan vital']
    );
  },
  'jam track groups (#672): made, renamed, reordered, a copy joins and a deleted track leaves, the same on every server': async (s) => {
    const a = await member(s, 'alice');
    a.send({ t: 'jam', do: 'new', name: 'Kit' });
    let song = (await a.next('jamSong')).song;
    let req = 0;
    const go = async (msg) => {
      a.send({ t: 'jam', song: song.id, req: ++req, ...msg });
      song = (await a.next('jamSong')).song;
      return song;
    };
    for (const name of ['Kick', 'Bass', 'Snare']) await go({ do: 'addtrack', name });
    const [kick, bass, snare] = song.tracks.map((t) => t.id);
    const view = () => [song.tracks.map((t) => t.id), song.groups];
    const id = song.next;
    await go({ do: 'group', tracks: [snare, kick], name: 'Drums', color: 2 });
    assert.deepEqual(view(), [[kick, snare, bass], [{ id, name: 'Drums', color: 2, tracks: [kick, snare] }]]);
    await go({ do: 'duptrack', track: kick });
    const copy = song.tracks[1].id;
    assert.deepEqual(view(), [[kick, copy, snare, bass], [{ id, name: 'Drums', color: 2, tracks: [kick, snare, copy] }]]);
    await go({ do: 'order', tracks: [bass, kick, snare, copy] });
    await go({ do: 'deltrack', track: copy });
    await go({ do: 'group', group: id, name: 'Kit', color: 4 });
    await go({ do: 'group', group: id, tracks: [bass], order: [kick, bass, snare] });
    assert.deepEqual(view(), [[kick, bass, snare], [{ id, name: 'Kit', color: 4, tracks: [bass] }]]);
    await go({ do: 'group', group: id, tracks: [] });
    assert.equal('groups' in song, false);
    a.send({ t: 'jam', song: song.id, req: ++req, do: 'group', group: 999, tracks: [kick] });
    assert.equal((await a.next('notice')).text, 'That group is gone.');
  },
  'jam dry upload (#476): the maker only, its bytes over HTTP, set on every song that names the take; downloadable, freed with the last': async (s) => {
    const a = await member(s, 'alice');
    const b = await member(s, 'bob');
    const base = `http://127.0.0.1:${s.port}/room/${s.room}/jam`;
    const flac = (size) => {
      const bytes = Buffer.alloc(size, 1);
      bytes.write('fLaC', 0, 'latin1');
      return bytes;
    };
    a.send({ t: 'jam', do: 'new', name: 'Dry' });
    const { id: song } = (await a.next('jamSong')).song;
    const send = async (c, msg, req) => {
      c.send({ t: 'jam', song, req, ...msg });
      return until(c, 'jamTicket', (m) => m.req === req);
    };
    const post = async (ticket, size) => {
      const up = await fetch(`${base}/${ticket}`, { method: 'POST', body: flac(size) });
      assert.equal(up.status, 200);
      return (await up.json()).blob;
    };
    const get = async (blob) => (await fetch(`${base}/blob/${blob}?key=${b.welcome.jamKey}`)).status;
    const upload = { do: 'upload', ext: 'flac', size: 2000, start: 0, in: 0, length: 48000, dry: { key: 'k1' } };
    await post((await send(a, upload, 1)).ticket, 2000);
    a.send({ t: 'jam', do: 'dupsong', song });
    const { id: copy } = (await until(a, 'jamSong', (m) => m.created && m.song.id !== song)).song;
    const ask = { do: 'dry', key: 'k1', size: 1000, ext: 'flac' };
    assert.deepEqual(await send(b, ask, 2), { t: 'jamTicket', req: 2, error: 'Only its maker can upload a dry take.' });
    const blob = await post((await send(a, ask, 3)).ticket, 1000);
    const want = { key: 'k1', blob, ext: 'flac', size: 1000, by: 'alice' };
    for (const id of [song, copy]) {
      const got = (await until(b, 'jamSong', (m) => m.song.id === id && m.song.tracks[0]?.clips[0].dry.blob)).song;
      assert.deepEqual(got.tracks[0].clips[0].dry, want);
    }
    assert.equal(await get(blob), 200);
    assert.deepEqual(await send(a, ask, 4), { t: 'jamTicket', req: 4, error: 'That dry take is uploaded already.' });
    a.send({ t: 'jam', do: 'delsong', song: copy });
    await until(b, 'jamSong', (m) => m.song.deleted);
    assert.equal(await get(blob), 200, 'the first song still has it');
    a.send({ t: 'jam', do: 'delsong', song });
    await until(b, 'jamSong', (m) => m.song.id === song && m.song.deleted);
    for (let i = 0; i < 50 && (await get(blob)) !== 404; i++) await new Promise((r) => setTimeout(r, 100));
    assert.equal(await get(blob), 404, 'gone with the last song');
  },
  'riff audio over HTTP: the ticket POSTs once (its chat message follows), only audio, downloads with a member key; the record lock shows as rec': async (s) => {
    const a = await member(s, 'alice');
    const b = await member(s, 'bob');
    const base = `http://127.0.0.1:${s.port}/room/${s.room}/jam`;
    const ticket = async (req) => {
      a.send({ t: 'jam', do: 'riff', req, channel: 'general', size: 2000, length: 2.5, peaks: [0.25, 0.75] });
      return (await until(a, 'jamTicket', (m) => m.req === req)).ticket;
    };
    const bytes = Buffer.alloc(2000, 7);
    bytes.write('\xff\xfb\x90\x64', 0, 'latin1'); // an MPEG frame header: riffs are mp3
    const t1 = await ticket(1);
    const t2 = await ticket(2);
    const bad = await fetch(`${base}/${t2}`, { method: 'POST', body: Buffer.alloc(2000, 7) });
    assert.deepEqual([bad.status, await bad.json()], [415, { error: "That file isn't mp3 audio." }]);
    const retry = await fetch(`${base}/${t2}`, { method: 'POST', body: Buffer.alloc(2000, 7) }); // nothing landed: a new ticket's needed
    assert.deepEqual([retry.status, await retry.json()], [403, { error: 'That upload ticket was used, or is unknown.' }]);
    const up = await fetch(`${base}/${t1}`, { method: 'POST', body: bytes });
    assert.equal(up.status, 200);
    const { blob } = await up.json();
    const { msg } = await b.next('chat');
    assert.deepEqual([msg.text, msg.name, msg.riff], ['🎸 Riff (0:03)', 'alice', { blob, ext: 'mp3', size: 2000, length: 2.5, peaks: [0.25, 0.75] }]);
    const again = await fetch(`${base}/${t1}`, { method: 'POST', body: bytes }); // a retry whose answer was lost (#1078)
    assert.deepEqual([again.status, await again.json()], [200, { blob }], 'the same blob, not a second riff');
    const unknown = await fetch(`${base}/${t1}x`, { method: 'POST', body: bytes });
    assert.deepEqual([unknown.status, await unknown.json()], [403, { error: 'That upload ticket was used, or is unknown.' }]);
    const down = await fetch(`${base}/blob/${blob}?key=${b.welcome.jamKey}`);
    assert.deepEqual([down.status, Buffer.from(await down.arrayBuffer()).equals(bytes)], [200, true]);
    const no = await fetch(`${base}/blob/${blob}?key=nope`);
    assert.deepEqual([no.status, await no.json()], [403, { error: 'Join the room first.' }]);
    a.send({ t: 'jam', do: 'new', name: 'Riff' });
    const song = (await a.next('jamSong')).song;
    a.send({ t: 'jam', do: 'lock', song: song.id });
    assert.equal((await memberIn(b, a.id, (m) => m.rec)).rec, song.id);
    a.send({ t: 'jam', do: 'unlock' });
    await memberIn(b, a.id, (m) => !m.rec);
  },
  // #637: the lines have their own frame and jamChat field, so an app from before them shows and counts nothing
  "jam events (#637): a song's creation, someone joining its jam voice (once per 10 minutes) and a take are system lines in its chat; nobody can send or change one": async (s) => {
    const [a, b] = await adminAndMember(s);
    a.send({ t: 'jam', do: 'new', name: 'Riff' });
    const { song } = await a.next('jamSong');
    const channel = `jam:${song.id}`;
    const line = async (c) => {
      const { msg } = await c.next('system');
      return [msg.channel, msg.system, msg.text];
    };
    const made = (await b.next('system')).msg;
    assert.deepEqual([made.channel, made.system, made.name, made.text], [channel, 'song', 'alice', 'alice made this song']);
    await a.next('system');
    b.send({ t: 'voice', joined: true, channel });
    assert.deepEqual(await line(a), [channel, 'voice', 'bob started jamming']);
    b.send({ t: 'voice', joined: false });
    b.send({ t: 'voice', joined: true, channel });
    await nothing(a, 'system'); // once per 10 minutes per song, whoever joins
    a.send({ t: 'jam', do: 'upload', song: song.id, ext: 'mp3', size: 2000, start: 0, in: 0, length: 48000, req: 1 });
    const { ticket } = await a.next('jamTicket');
    const bytes = Buffer.alloc(2000, 7);
    bytes.write('\xff\xfb\x90\x64', 0, 'latin1');
    const posted = await fetch(`http://127.0.0.1:${s.port}/room/${s.room}/jam/${ticket}`, { method: 'POST', body: bytes });
    assert.equal(posted.status, 200);
    assert.deepEqual(await line(b), [channel, 'voice', 'bob started jamming']); // (b's own, sent before the take's)
    assert.deepEqual(await line(b), [channel, 'take', 'alice added a take']);
    b.send({ t: 'jam', do: 'open', song: song.id });
    const chat = await b.next('jamChat');
    assert.deepEqual([chat.msgs, chat.system.map((m) => m.system)], [[], ['song', 'voice', 'take']]);
    // a person's message never carries the flag
    a.inbox.length = 0;
    a.send({ t: 'chat', channel: 'general', text: 'mine', system: 'take' });
    assert.equal((await a.next('chat')).msg.system, undefined);
    for (const f of [
      { t: 'react', channel, id: made.id, emoji: '👍' },
      { t: 'delete', channel, id: made.id },
      { t: 'pin', channel, id: made.id, pinned: true },
      { t: 'forward', channel: 'general', src: { channel, id: made.id } }
    ]) {
      a.send(f);
      assert.equal((await a.next('notice'))?.text, 'That message is gone.', f.t);
    }
    a.send({ t: 'search', q: 'this song' });
    assert.deepEqual((await a.next('search')).results, []);
  },
  'song settings (#629): key, count-in, loop and who may edit are saved in the song; bad values are refused; settings wait for a take': async (s) => {
    const [a, b] = await adminAndMember(s);
    a.send({ t: 'jam', do: 'new', name: 'Riff' });
    const { song } = await a.next('jamSong');
    await b.next('jamSong');
    assert.deepEqual(['key', 'countIn', 'loop', 'editors'].filter((k) => k in song), [], 'a song without them behaves as before');
    const edit = (c, change) => c.send({ t: 'jam', do: 'edit', song: song.id, ...change });
    const got = async () => (await Promise.all([a.next('jamSong'), b.next('jamSong')]))[1].song;
    edit(b, { key: ' F#m ', countIn: 2, loop: { from: 2, to: 6, more: 1 } }); // anyone who may edit
    const set = await got();
    assert.deepEqual([set.key, set.countIn, set.loop], ['F#m', 2, { from: 2, to: 6 }]);
    for (const bad of [{ countIn: 3 }, { countIn: '1' }, { loop: { from: 4, to: 4 } }, { loop: { from: -1, to: 2 } }, { loop: 'x' }, { key: 5 }, { editors: 'bob' }]) {
      edit(a, bad);
      assert.ok((await a.next('notice'))?.text, JSON.stringify(bad));
    }
    edit(a, { key: '', countIn: null, loop: null });
    const cleared = await got();
    assert.deepEqual(['key', 'countIn', 'loop'].filter((k) => k in cleared), []);
    edit(b, { editors: 'creator' }); // not bob's song
    await noticeLike(b, /maker or a room admin can change who/);
    a.send({ t: 'jam', do: 'lock', song: song.id, tracks: [], takes: 1 }); // a whole-song lock refuses everything anyway
    await memberIn(b, a.id, (m) => m.rec);
    for (const change of [{ key: 'C' }, { countIn: 1 }, { loop: { from: 0, to: 4 } }]) {
      edit(b, change);
      await noticeLike(b, /is recording: the song's settings wait/);
    }
  },
  'song settings (#629): with editing limited to the maker and admins, every change and take from anyone else is refused, with why': async (s) => {
    const [a, b] = await adminAndMember(s);
    a.send({ t: 'jam', do: 'new', name: 'Riff' });
    const { song } = await a.next('jamSong');
    await b.next('jamSong');
    a.send({ t: 'jam', do: 'edit', song: song.id, editors: 'creator' });
    assert.equal((await b.next('jamSong')).song.editors, 'creator');
    await a.next('jamSong');
    const why = "Only the song's maker or a room admin can record or edit this song.";
    const ids = { song: song.id, track: 1, clip: 2 };
    for (const m of [
      { do: 'lock' },
      { do: 'edit', name: 'Mine now' },
      { do: 'addtrack' },
      { do: 'duptrack' },
      { do: 'track', mute: true },
      { do: 'deltrack' },
      { do: 'order', tracks: [] },
      { do: 'clip', start: 0 },
      { do: 'copy', start: 0 },
      { do: 'split', at: 1 },
      { do: 'join', with: 3 },
      { do: 'delclip' },
      { do: 'dellane', lane: 0 },
      { do: 'midi', start: 0, length: 48000, sound: { kind: 'keys' } },
      { do: 'marker', at: 0 },
      { do: 'batch', ops: [{ do: 'addtrack' }] }
    ]) {
      b.send({ t: 'jam', ...ids, ...m });
      assert.equal((await b.next('notice'))?.text, why, m.do);
    }
    for (const m of [{}, { bounce: 2 }, { clip: 2 }]) {
      b.send({ t: 'jam', do: 'upload', song: song.id, track: 1, ext: 'mp3', size: 2000, start: 0, in: 0, length: 48000, req: 1, ...m });
      assert.equal((await b.next('jamTicket')).error, why, JSON.stringify(m));
    }
    // talk stays open (a note), and a copy of the song is the copier's own, unlimited
    b.send({ t: 'jam', do: 'comment', song: song.id, at: 0, text: 'louder here?' });
    assert.equal((await b.next('jamSong')).song.comments.length, 1);
    b.send({ t: 'jam', do: 'dupsong', song: song.id });
    const copy = (await b.next('jamSong')).song;
    assert.ok(copy.id !== song.id && !('editors' in copy));
  },
  'song settings (#629): a take ticketed before editing was limited is refused when it lands; the maker (no admin) records, an admin edits': async (s) => {
    const [a, b] = await adminAndMember(s);
    a.send({ t: 'jam', do: 'new', name: 'Riff' });
    const { song } = await a.next('jamSong');
    await b.next('jamSong');
    const bytes = Buffer.alloc(2000, 7);
    bytes.write('\xff\xfb\x90\x64', 0, 'latin1');
    const take = async (c, id) => {
      c.send({ t: 'jam', do: 'upload', song: id, ext: 'mp3', size: 2000, start: 0, in: 0, length: 48000, req: 1 });
      const { ticket, error } = await c.next('jamTicket');
      assert.equal(error, undefined);
      return () => fetch(`http://127.0.0.1:${s.port}/room/${s.room}/jam/${ticket}`, { method: 'POST', body: bytes });
    };
    const post = await take(b, song.id);
    a.send({ t: 'jam', do: 'edit', song: song.id, editors: 'creator' });
    await a.next('jamSong');
    const late = await post();
    assert.deepEqual([late.status, await late.json()], [409, { error: "Only the song's maker or a room admin can record or edit this song." }]);
    b.send({ t: 'jam', do: 'new', name: 'Bob' });
    const own = (await until(b, 'jamSong', (m) => m.created)).song;
    b.send({ t: 'jam', do: 'edit', song: own.id, editors: 'creator' });
    await until(b, 'jamSong', (m) => m.song.editors === 'creator');
    assert.equal((await (await take(b, own.id))()).status, 200, "the maker's take");
    a.send({ t: 'jam', do: 'edit', song: own.id, name: 'Ours', editors: 'everyone' });
    const open = (await until(b, 'jamSong', (m) => m.song.name === 'Ours')).song;
    assert.ok(!('editors' in open) && open.tracks.length === 1);
  },
  // ---------- declared differences: each backend's own answer
  'link previews: what each server says for a link with none (DIFFERENT: the room server fetches them)': async (s, D) => {
    const a = await member(s, 'alice');
    a.send({ t: 'preview', url: 'https://127.0.0.1/x' }); // (the room server fetches any public link: this one it refuses)
    assert.deepEqual(await a.next('preview'), { t: 'preview', url: 'https://127.0.0.1/x', error: D.preview });
  },
  'claim and password change: what each server says (DIFFERENT)': async (s, D) => {
    const a = await member(s, 'alice');
    a.send({ t: 'admin', do: 'claim' });
    assert.equal((await a.next('notice')).text, D.claim);
    a.send({ t: 'admin', do: 'password', password: 'pw' }); // the same password: later cases' joins stay valid
    assert.equal((await a.next('notice')).text, D.password);
  },
  'access by who: what each server says to a grant and to the access list (DIFFERENT: the room server keeps grants)': async (s, D) => {
    const a = await member(s, 'alice'); // admin on both
    a.send({ t: 'grant', who: 'g:0123456789abcdef' });
    const said = await Promise.race([a.next('grant'), a.next('notice')]);
    assert.equal(said.t === 'grant' ? 'given' : said.text, D.grant);
    a.send({ t: 'admin', do: 'access' });
    assert.ok(await a.next(D.access));
  },
  'invite links: only the room server offers and makes them (DIFFERENT); a code never stands in for a hosted room\'s password': async (s, D) => {
    const a = await member(s, 'alice');
    assert.equal(a.welcome.links, D.links);
    a.send({ t: 'link' });
    const { code = 'A'.repeat(22) } = (await a.next('link', 500)) ?? {};
    assert.equal(code !== 'A'.repeat(22), !!D.links);
    const b = connect(s, '10.0.0.2');
    await b.join('bob', 'nope', { inv: code, ownerKey: 'bob-owner-key-0123456789' });
    assert.ok(await b.next(D.links ? 'welcome' : 'error', 3000));
  },
  "GIF search: an error that says why (DIFFERENT: the key is the room server's)": async (s, D) => {
    const a = await member(s, 'alice');
    a.send({ t: 'gifs', q: 'cat' });
    const g = await a.next('gifs');
    assert.ok(g.q === 'cat' && D.gifs.test(g.error), JSON.stringify(g));
  },
  "sticker search: the answer says it is one, so an app never takes GIFs for stickers": async (s) => {
    const a = await member(s, 'alice');
    a.send({ t: 'gifs', q: 'cat', stickers: true });
    assert.equal((await a.next('gifs')).stickers, s.backend === 'host' ? undefined : true);
  },
  'Drive status: only the room server answers (DIFFERENT)': async (s, D) => {
    const a = await member(s, 'alice');
    a.send({ t: 'drive', do: 'status' });
    const d = await a.next('drive', 500);
    assert.equal(!!d, D.drive);
    // #644: how full the room is rides along; no Google set up here, so nothing is offered
    if (d) assert.deepEqual([d.linked, d.used, d.max > 0, d.unset], [false, 0, true, true]);
  },
  // #421: junk behind a valid gate (a real do, id, reply.id, song): the String()/.slice() past the gate is what throws.
  // worker.js logs an uncaught throw; host.ts's guard logs "message dropped": neither may appear.
  'junk in every field behind a valid do/id/reply.id/join never throws, and the room still answers': async (s) => {
    const logged = [],
      [out, err, sounds] = [process.stdout.write, process.stderr.write, process.env.MYINSTANTS];
    const spy =
      (w) =>
      (chunk, ...rest) => {
        logged.push(String(chunk));
        return w(chunk, ...rest);
      };
    process.stdout.write = spy(out.bind(process.stdout));
    process.stderr.write = spy(err.bind(process.stderr));
    process.env.MYINSTANTS = 'http://127.0.0.1:9'; // host.ts's sounds search: refused at once, never the real site
    try {
      const a = await member(s, 'alice'); // admin on both (the room's maker)
      a.send({ t: 'chat', channel: 'general', text: 'one' });
      const one = (await a.next('chat')).msg;
      a.send({ t: 'jam', do: 'new', name: 'Riff' });
      const song = (await a.next('jamSong')).song;
      const J = { toString: 1 }; // String(J) throws
      const valid = [
        { t: 'chat', channel: 'general', text: 'x', reply: { id: one.id, name: 'alice', text: 'q' } },
        { t: 'react', channel: 'general', id: one.id, emoji: '👍' },
        { t: 'edit', channel: 'general', id: one.id, text: 'y' },
        { t: 'jam', do: 'open', song: song.id },
        { t: 'jam', do: 'uploaded', ticket: 'x', file: 'f', req: 1 },
        ...['topic', 'newchannel', 'deletechannel', 'newvoice', 'deletevoice'].map((d) => ({ t: 'admin', do: d, name: d === 'topic' ? 'random' : 'zz', text: 't' })), // never #general: still here goes there
        { t: 'admin', do: 'password', password: 'pw' },
        { t: 'gifs', q: 'cat' },
        { t: 'sounds', q: 'cat' },
        { t: 'search', q: 'one' }
      ];
      for (const f of valid) {
        for (const k of Object.keys(f)) if (k !== 't' && k !== 'do') a.send({ ...f, [k]: J }); // one slot junk, the gate valid
        if (f.reply) a.send({ ...f, reply: { id: one.id, name: J, text: J } });
      }
      const stranger = connect(s, '10.0.0.9'); // no account, no password needed to send it
      await stranger.join('mallory', J);
      assert.equal((await stranger.next('error', 3000))?.msg, 'Wrong password', 'a junk password is refused, not dropped');
      a.send({ t: 'chat', channel: 'general', text: 'still here' });
      await until(a, 'chat', (m) => m.msg.text === 'still here');
      await new Promise((r) => setTimeout(r, 300)); // a slow throw (the sounds search) lands
    } finally {
      [process.stdout.write, process.stderr.write] = [out, err];
      process.env.MYINSTANTS = sounds;
      if (sounds === undefined) delete process.env.MYINSTANTS;
    }
    assert.deepEqual(
      logged.filter((l) => /Uncaught|message dropped/.test(l)),
      [],
      'no frame throws'
    );
  }
};

// ---------- the same cases on each server
for (const [backend, server] of Object.entries(SERVERS)) {
  describe(backend, { skip: backend === 'relay' && !fs.existsSync(server.bin) }, () => {
    if (server.setup) {
      before(() => server.setup());
      after(() => server.teardown());
    }
    let room;
    afterEach(async () => {
      open.forEach((ws) => ws.terminate());
      open.clear();
      await room?.close();
      room = undefined;
    });
    const D = Object.fromEntries(Object.entries(DIFFERENT).map(([k, v]) => [k, v[backend === 'relay' && !('relay' in v) ? 'host' : backend]]));
    for (const [name, c] of Object.entries(cases)) {
      const { run, todo } = typeof c === 'function' ? { run: c } : c; // todo: { backend: the difference found, not intended }
      test(name, { timeout: 20000, todo: todo?.[backend === 'relay' ? 'host' : backend] }, async () => {
        room = await server.start();
        await run(room, D);
      });
    }
  });
}
after(() => fs.rmSync(tmp, { recursive: true, force: true }));
