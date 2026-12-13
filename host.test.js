const test = require('node:test');
const assert = require('node:assert');
const fs = require('fs');
const os = require('os');
const path = require('path');
const WebSocket = require('ws');
const { startHost } = require('./host');
const { mungeOpus } = require('./renderer/sdp');

const PORT = 17777;
const dataFile = path.join(fs.mkdtempSync(path.join(os.tmpdir(), 'ping-floyd-')), 'chat.json');

// Opens a client and returns { ws, next(type) } where next resolves with the next message of that type.
function client() {
  const ws = new WebSocket(`ws://127.0.0.1:${PORT}`);
  ws.on('error', () => {}); // the host may cut us off on purpose
  const inbox = [];
  const waiters = [];
  ws.on('message', (raw) => {
    const msg = JSON.parse(raw);
    const i = waiters.findIndex((w) => w.t === msg.t);
    if (i >= 0) waiters.splice(i, 1)[0].res(msg); else inbox.push(msg);
  });
  const next = (t) => {
    const i = inbox.findIndex((m) => m.t === t);
    if (i >= 0) return Promise.resolve(inbox.splice(i, 1)[0]);
    return new Promise((res) => waiters.push({ t, res }));
  };
  const opened = new Promise((res) => ws.once('open', res));
  const join = async (name, password) => { await opened; ws.send(JSON.stringify({ t: 'join', name, password })); };
  return { ws, next, join, inbox, send: (m) => ws.send(JSON.stringify(m)) };
}
// the next notice matching re (others are skipped)
const noticeLike = async (c, re) => { let text; do text = (await c.next('notice')).text; while (!re.test(text)); return text; };

test('join, password, signaling relay, chat history', async () => {
  let host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile });
  await host.ready;

  const bad = client();
  await bad.join('mallory', 'nope');
  assert.equal((await bad.next('error')).msg, 'Wrong password');

  const a = client();
  await a.join('alice', 'pw');
  const wa = await a.next('welcome');
  const b = client();
  await b.join('bob', 'pw');
  const wb = await b.next('welcome');
  assert.notEqual(wa.id, wb.id);

  // signal goes only to its target, tagged with the sender
  a.send({ t: 'signal', to: wb.id, data: { description: 'offer' } });
  const sig = await b.next('signal');
  assert.deepEqual(sig, { t: 'signal', from: wa.id, data: { description: 'offer' } });

  a.send({ t: 'chat', channel: 'general', text: 'hello' });
  a.send({ t: 'chat', channel: 'nope', text: 'dropped' });
  assert.equal((await b.next('chat')).msg.text, 'hello');
  // a picture preview: only a JPEG data: URL is kept
  a.send({ t: 'chat', channel: 'random', text: 'pic', image: 'data:image/jpeg;base64,/9j/', w: 10, h: 20 });
  a.send({ t: 'chat', channel: 'random', text: 'bad', image: 'javascript:alert(1)' });
  assert.deepEqual([(await b.next('chat')).msg].map((m) => [m.image, m.w, m.h]), [['data:image/jpeg;base64,/9j/', 10, 20]]);
  assert.equal((await b.next('chat')).msg.image, undefined);

  a.ws.close(); b.ws.close();
  await host.close();

  // history survives a host restart
  host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile });
  await host.ready;
  const c = client();
  await c.join('carol', 'pw');
  const wc = await c.next('welcome');
  assert.deepEqual(wc.history.general.map((m) => m.text), ['hello']);
  assert.deepEqual(wc.history.random.map((m) => m.text), ['pic', 'bad']);
  // only the newest 20 pictures keep their preview; older ones keep their text
  for (let i = 0; i < 21; i++) c.send({ t: 'chat', channel: 'general', text: `p${i}`, image: 'data:image/jpeg;base64,/9j/' });
  for (let i = 0; i < 21; i++) await c.next('chat');
  const d = client();
  await d.join('dave', 'pw');
  const pics = (await d.next('welcome')).history.general.filter((m) => m.text.startsWith('p'));
  assert.deepEqual(pics.map((m) => !!m.image), [false, ...Array(20).fill(true)]);
  d.ws.close();
  c.ws.close();
  await host.close();
});

test('the host is the admin: kick, admin, channels (kept with the chat); a non-admin is refused', async () => {
  const df = path.join(fs.mkdtempSync(path.join(os.tmpdir(), 'ping-floyd-')), 'chat.json');
  let host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile: df });
  await host.ready;
  const a = client();
  await a.join('host', 'pw');
  const wa = await a.next('welcome');
  const b = client();
  await b.join('bob', 'pw');
  const wb = await b.next('welcome');
  let roster;
  do roster = (await a.next('members')).members; while (roster.length < 2);
  assert.deepEqual(roster.map((m) => m.admin), [true, true]); // both from this machine in a test
  a.send({ t: 'admin', do: 'unadmin', id: wb.id });
  assert.match((await b.next('notice')).text, /bob is no longer an admin/);
  b.send({ t: 'admin', do: 'kick', id: wa.id });
  assert.equal((await b.next('notice')).text, 'Only room admins can do that.');
  a.send({ t: 'admin', do: 'newchannel', name: 'Games' });
  assert.deepEqual((await b.next('channels')).channels, ['general', 'random', 'games']);
  a.send({ t: 'admin', do: 'deletechannel', name: 'general' });
  assert.deepEqual((await b.next('channels')).channels, ['random', 'games']);
  a.send({ t: 'admin', do: 'kick', id: wb.id });
  assert.equal((await b.next('error')).msg, 'host removed you from the room.');
  a.ws.close();
  await host.close();
  host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile: df });
  await host.ready;
  const c = client();
  await c.join('carol', 'pw');
  assert.deepEqual((await c.next('welcome')).channels, ['random', 'games']);
  c.ws.close();
  await host.close();
});

test('an oversized message before login is dropped without taking the host down', async () => {
  const host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile });
  await host.ready;
  const bad = client();
  await new Promise((res) => bad.ws.once('open', res));
  const closed = new Promise((res) => bad.ws.once('close', res));
  bad.ws.send('x'.repeat(300 * 1024)); // over maxPayload: used to throw an unhandled 'error' and crash the host
  await closed;
  const ok = client();
  await ok.join('alice', 'pw');
  assert.equal((await ok.next('welcome')).t, 'welcome');
  ok.ws.close();
  await host.close();
});

test('hosting needs a password, and a new one replaces the old', async () => {
  assert.throws(() => startHost({ host: '127.0.0.1', port: PORT, password: '', dataFile }), /room password/);
  const host = startHost({ host: '127.0.0.1', port: PORT, password: 'old', dataFile });
  await host.ready;
  assert.throws(() => host.setPassword(''), /room password/);
  host.setPassword('new');
  const stale = client();
  await stale.join('a', 'old');
  assert.equal((await stale.next('error')).msg, 'Wrong password');
  const fresh = client();
  await fresh.join('b', 'new');
  assert.equal((await fresh.next('welcome')).t, 'welcome');
  fresh.ws.close();
  await host.close();
});

test('5 wrong passwords lock that address out for a minute, even with the right one', async () => {
  const host = startHost({ host: '127.0.0.1', port: PORT, password: 'right', dataFile });
  await host.ready;
  for (let i = 0; i < 5; i++) {
    const c = client();
    await c.join('guess', `wrong${i}`);
    assert.equal((await c.next('error')).msg, 'Wrong password');
  }
  const c = client();
  await c.join('guess', 'right');
  assert.match((await c.next('error')).msg, /Too many wrong passwords/);
  await host.close();
});

test('an unreadable history file is kept aside, not overwritten', async () => {
  const file = path.join(fs.mkdtempSync(path.join(os.tmpdir(), 'ping-floyd-')), 'chat.json');
  fs.writeFileSync(file, '{"general":[{"text":"half-writ'); // what a crash mid-write used to leave
  const host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile: file });
  await host.ready;
  assert.equal(fs.readFileSync(`${file}.bad`, 'utf8'), '{"general":[{"text":"half-writ');
  const c = client();
  await c.join('a', 'pw');
  assert.deepEqual((await c.next('welcome')).history.general, []);
  c.send({ t: 'chat', channel: 'general', text: 'after' });
  await c.next('chat');
  assert.equal(JSON.parse(fs.readFileSync(file, 'utf8')).general[0].text, 'after');
  assert.ok(!fs.existsSync(`${file}.tmp`)); // saves go through a temp file and a rename
  c.ws.close();
  await host.close();
});

test('mungeOpus adds stereo + 10 ms params to every opus fmtp line, idempotently', () => {
  const sdp = [
    'm=audio 9 UDP/TLS/RTP/SAVPF 111 63',
    'a=rtpmap:111 opus/48000/2',
    'a=fmtp:111 minptime=10;useinbandfec=1',
    'a=rtpmap:63 red/48000/2',
    'a=fmtp:63 111/111',
    'm=audio 9 UDP/TLS/RTP/SAVPF 111',
    'a=rtpmap:111 opus/48000/2',
    'a=fmtp:111 minptime=10;useinbandfec=1',
    'a=ptime:20',
    '',
  ].join('\r\n');
  const once = mungeOpus(sdp);
  assert.match(once, /a=fmtp:111 minptime=10;useinbandfec=1;stereo=1;sprop-stereo=1;maxaveragebitrate=510000\r\na=ptime:10\r\n/);
  // both audio sections (mic + shared audio) get identical params, or bundled negotiation fails
  assert.equal(once.match(/stereo=1;sprop-stereo=1;maxaveragebitrate=510000\r\na=ptime:10\r\n/g).length, 2);
  assert.equal(once.match(/a=ptime/g).length, 2);
  assert.match(once, /a=fmtp:63 111\/111\r\n/);
  assert.equal(mungeOpus(once), once);
  assert.equal(mungeOpus('v=0\r\n'), 'v=0\r\n');
});

test('app-audio worklet waits for 20 ms, plays in order, refills after running dry, and drops backlog', () => {
  // run the worklet file with stand-ins for the AudioWorklet globals
  let Proc;
  const vm = require('vm');
  vm.runInNewContext(fs.readFileSync(path.join(__dirname, 'renderer/app-audio.js'), 'utf8'), {
    AudioWorkletProcessor: class { constructor() { this.port = {}; } },
    registerProcessor: (_name, cls) => { Proc = cls; },
    Int16Array, Float32Array,
  });
  const p = new Proc();
  let next = 0; // frame counter: left = n, right = -n, so order and channels are checkable
  const send = (frames) => {
    const pcm = new Int16Array(frames * 2);
    for (let i = 0; i < frames; i++) { pcm[i * 2] = next % 30000; pcm[i * 2 + 1] = -(next % 30000); next++; }
    p.port.onmessage({ data: new Uint8Array(pcm.buffer) });
  };
  const quantum = () => { const out = [new Float32Array(128), new Float32Array(128)]; p.process([], [out]); return out; };

  send(480); // 10 ms: not enough to start
  assert.equal(quantum()[0][5], 0);
  send(480); // 20 ms queued: plays from the first frame
  const [l, r] = quantum();
  assert.equal(Math.round(l[5] * 32768), 5);
  assert.equal(Math.round(r[5] * 32768), -5);
  for (let i = 0; i < 6; i++) quantum(); // 896 of 960 frames played
  assert.equal(quantum()[0][0], 0); // only 64 left: ran dry, silent until 20 ms is queued again
  send(5000); // a stall's backlog (> 100 ms): drop to the newest 20 ms instead of staying late
  assert.equal(p.queued, 960);
  assert.equal(Math.round(quantum()[0][0] * 32768), (next - 960) % 30000);
});

test('profile pictures go to the room and later joiners; null removes one; junk is ignored', async () => {
  const host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile });
  await host.ready;
  const pic = 'data:image/jpeg;base64,/9j/AA==';
  const a = client();
  await a.join('alice', 'pw');
  const wa = await a.next('welcome');
  assert.deepEqual(wa.pics, {});
  a.send({ t: 'avatar', pic: 'javascript:alert(1)' });
  a.send({ t: 'avatar', pic });
  assert.deepEqual(await a.next('avatar'), { t: 'avatar', id: wa.id, pic });
  const b = client();
  await b.join('bob', 'pw');
  assert.deepEqual((await b.next('welcome')).pics, { [wa.id]: pic });
  a.send({ t: 'avatar', pic: null });
  assert.deepEqual(await b.next('avatar'), { t: 'avatar', id: wa.id, pic: null });
  a.ws.close();
  b.ws.close();
  await host.close();
});

test('direct messages reach only the two of them, are never stored; strangers and floods are refused', async () => {
  const df = path.join(fs.mkdtempSync(path.join(os.tmpdir(), 'ping-floyd-')), 'chat.json');
  const host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile: df });
  await host.ready;
  const [a, b, c] = [client(), client(), client()];
  await a.join('alice', 'pw');
  const wa = await a.next('welcome');
  await b.join('bob', 'pw');
  const wb = await b.next('welcome');
  await c.join('carol', 'pw');
  await c.next('welcome');
  a.send({ t: 'dm', to: wb.id, text: '  psst  ' });
  const got = await b.next('dm');
  assert.deepEqual(await a.next('dm'), got); // the sender gets the accepted copy
  assert.deepEqual([got.msg.from, got.msg.to, got.msg.name, got.msg.text], [wa.id, wb.id, 'alice', 'psst']);
  a.send({ t: 'dm', to: wa.id, text: 'to myself' }); // ignored
  a.send({ t: 'dm', to: 999, text: 'hello?' });
  assert.match((await a.next('notice')).text, /aren't in the room/);
  a.send({ t: 'chat', channel: 'general', text: 'public' });
  await c.next('chat');
  assert.ok(!c.inbox.some((m) => m.t === 'dm'), 'carol saw no DM');
  assert.ok(!a.inbox.some((m) => m.t === 'dm'), 'no DM to yourself');
  const d = client();
  await d.join('dave', 'pw');
  assert.doesNotMatch(JSON.stringify(await d.next('welcome')), /psst/);
  assert.doesNotMatch(fs.readFileSync(df, 'utf8'), /psst/);
  for (let i = 0; i < 10; i++) a.send({ t: 'dm', to: wb.id, text: `m${i}` });
  assert.equal(await noticeLike(a, /Slow down/), 'Slow down: too many messages at once.');
  [a, b, c, d].forEach((x) => x.ws.close());
  await host.close();
});

test('rename: trimmed, unique (case aside), rate limited; the roster and a notice tell everyone', async () => {
  const host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile });
  await host.ready;
  const [a, b] = [client(), client()];
  await a.join('alice', 'pw');
  await a.next('welcome');
  await b.join('bob', 'pw');
  await b.next('welcome');
  a.send({ t: 'rename', name: '   ' });
  assert.match(await noticeLike(a, /character/), /at least one character/);
  a.send({ t: 'rename', name: 'BOB' });
  assert.match(await noticeLike(a, /already/), /Someone here is already called BOB/);
  a.send({ t: 'rename', name: ` Alicia ${'x'.repeat(40)}` });
  const name = `Alicia ${'x'.repeat(25)}`; // cut to 32
  let roster;
  do roster = (await b.next('members')).members; while (roster[0].name === 'alice');
  assert.deepEqual(roster.map((m) => m.name), [name, 'bob']);
  assert.equal(await noticeLike(b, /is now/), `alice is now ${name}.`);
  a.send({ t: 'rename', name: 'Al' });
  assert.match(await noticeLike(a, /Wait/), /Wait a few seconds/);
  a.ws.close(); b.ws.close();
  await host.close();
});
