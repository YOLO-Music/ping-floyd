// Runs the room server locally (wrangler's workerd) and checks it the way the app uses it.
const test = require('node:test');
const assert = require('node:assert');
const { unstable_dev } = require('wrangler');

let worker;
test.before(async () => {
  worker = await unstable_dev('worker.js', {
    config: 'wrangler.toml', ip: '127.0.0.1', persist: false, logLevel: 'error',
    experimental: { disableExperimentalWarning: true },
  });
});
test.after(() => worker?.stop());

// A member of a room: next(type) resolves with the next message of that type.
function client(room) {
  const ws = new WebSocket(`ws://127.0.0.1:${worker.port}/room/${room}`);
  const inbox = [];
  const waiters = [];
  ws.onmessage = ({ data }) => {
    const msg = data === 'pong' ? { t: 'pong' } : JSON.parse(data);
    const i = waiters.findIndex((w) => w.t === msg.t);
    if (i >= 0) waiters.splice(i, 1)[0].res(msg); else inbox.push(msg);
  };
  const closed = new Promise((res) => { ws.onclose = res; });
  const next = (t) => {
    const i = inbox.findIndex((m) => m.t === t);
    if (i >= 0) return Promise.resolve(inbox.splice(i, 1)[0]);
    return new Promise((res) => waiters.push({ t, res }));
  };
  const opened = new Promise((res) => { ws.onopen = res; });
  const send = async (m) => { await opened; ws.send(typeof m === 'string' ? m : JSON.stringify(m)); };
  return { ws, next, closed, send, join: (name, password) => send({ t: 'join', name, password }) };
}

test('first join sets the password; members, signaling, chat history, roster on leave, ping', async () => {
  const blank = client('band');
  await blank.join('eve', '');
  assert.match((await blank.next('error')).msg, /first person into a new room picks it/);

  const a = client('band');
  await a.join('alice', 'pw');
  const wa = await a.next('welcome');
  assert.deepEqual(wa.channels, ['general', 'random']);
  assert.equal(wa.iceServers, undefined); // no TURN secrets set

  const bad = client('band');
  await bad.join('mallory', 'nope');
  assert.equal((await bad.next('error')).msg, 'Wrong password');
  await bad.closed;

  const b = client('band');
  await b.join('bob', 'pw');
  const wb = await b.next('welcome');
  assert.notEqual(wa.id, wb.id);
  assert.deepEqual((await b.next('members')).members.map((m) => m.name), ['alice', 'bob']);

  a.send({ t: 'signal', to: wb.id, data: { description: 'offer' } });
  assert.deepEqual(await b.next('signal'), { t: 'signal', from: wa.id, data: { description: 'offer' } });

  a.send({ t: 'chat', channel: 'general', text: 'hello' });
  a.send({ t: 'chat', channel: 'nope', text: 'dropped' });
  assert.equal((await b.next('chat')).msg.text, 'hello');

  b.send({ t: 'voice', joined: true });
  let roster; // alice also has the rosters from her own and bob's joins queued
  do roster = (await a.next('members')).members; while (!roster.find((m) => m.name === 'bob')?.voice);

  b.send('ping');
  await b.next('pong');

  b.ws.close();
  assert.deepEqual((await a.next('members')).members.map((m) => m.name), ['alice']);

  const c = client('band');
  await c.join('carol', 'pw');
  assert.deepEqual((await c.next('welcome')).history.general.map((m) => m.text), ['hello']);
  a.ws.close(); c.ws.close();
});

test('rooms are separate', async () => {
  const a = client('one');
  await a.join('alice', 'pw1');
  await a.next('welcome');
  a.send({ t: 'chat', channel: 'general', text: 'only in one' });
  await a.next('chat');
  const b = client('two');
  await b.join('bob', 'pw2');
  assert.deepEqual((await b.next('welcome')).history.general, []);
  a.ws.close(); b.ws.close();
});

test('5 wrong passwords lock that address out for a minute, even with the right one', async () => {
  const owner = client('locked');
  await owner.join('owner', 'right');
  await owner.next('welcome');
  for (let i = 0; i < 5; i++) {
    const c = client('locked');
    await c.join('mallory', 'wrong');
    assert.equal((await c.next('error')).msg, 'Wrong password');
  }
  const c = client('locked');
  await c.join('mallory', 'right');
  assert.match((await c.next('error')).msg, /Too many wrong passwords/);
  owner.ws.close();
});

test('oversized and junk messages are dropped without taking the room down', async () => {
  const c = client('junk');
  await c.send('x'.repeat(300 * 1024));
  await c.closed;
  const d = client('junk');
  await d.send('not json');
  await d.send('null');
  await d.join('dan', 'pw');
  assert.ok((await d.next('welcome')).id);
  d.ws.close();
});

test('the web app is served at /, beside /room/<name>; other paths are 404', async () => {
  const url = (p) => `http://127.0.0.1:${worker.port}${p}`;
  const page = await fetch(url('/'));
  assert.equal(page.status, 200);
  assert.match(await page.text(), /<title>Ping Floyd<\/title>/);
  assert.equal((await fetch(url('/manifest.webmanifest'))).status, 200);
  assert.equal((await fetch(url('/nope'))).status, 404);
  assert.equal((await fetch(url('/room/Bad_Name'))).status, 404);
  assert.equal((await fetch(url('/room/ok'))).status, 426);
});

test('/update/<file> needs the GITHUB_TOKEN secret, and only serves files of the latest release', async (t) => {
  const res = await fetch(`http://127.0.0.1:${worker.port}/update/latest.yml`);
  assert.equal(res.status, 404);
  assert.match(await res.text(), /not set up/);
  assert.equal((await fetch(`http://127.0.0.1:${worker.port}/update/a%2Fb`)).status, 404); // not a file name

  // The real lookup needs a token that can read the repo: GITHUB_TOKEN=$(gh auth token) npm test
  if (!process.env.GITHUB_TOKEN) return t.diagnostic('GITHUB_TOKEN not set: skipped the GitHub part');
  const withToken = await unstable_dev('worker.js', {
    config: 'wrangler.toml', ip: '127.0.0.1', persist: false, logLevel: 'error', vars: { GITHUB_TOKEN: process.env.GITHUB_TOKEN },
    experimental: { disableExperimentalWarning: true },
  });
  try {
    const latest = await (await fetch('https://api.github.com/repos/awgibson/ping-floyd/releases/latest', {
      headers: { Authorization: `Bearer ${process.env.GITHUB_TOKEN}` } })).json();
    const file = latest.assets[0].name;
    const hit = await fetch(`http://127.0.0.1:${withToken.port}/update/${file}`, { redirect: 'manual' });
    assert.equal(hit.status, 302, file);
    assert.match(hit.headers.get('Location'), /^https:\/\//);
    assert.doesNotMatch(hit.headers.get('Location'), new RegExp(process.env.GITHUB_TOKEN)); // the token stays on the server
    assert.equal((await fetch(`http://127.0.0.1:${withToken.port}/update/nope.yml`)).status, 404);
  } finally {
    await withToken.stop();
  }
});
