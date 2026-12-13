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
  return { ws, next, join, send: (m) => ws.send(JSON.stringify(m)) };
}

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

test('message ids, reactions, replies, edits, deletes and pins; kept across a restart', async () => {
  const df = path.join(fs.mkdtempSync(path.join(os.tmpdir(), 'ping-floyd-')), 'chat.json');
  // an old message without an id: nothing can be done to it
  fs.writeFileSync(df, JSON.stringify({ general: [{ channel: 'general', from: 7, name: 'old', text: 'before ids', ts: 1 }], random: [] }));
  let host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile: df });
  await host.ready;
  const a = client();
  await a.join('alice', 'pw');
  const wa = await a.next('welcome');
  assert.ok(wa.id > 7, 'member ids start after the stored ones, so nobody owns an older visit\'s messages');
  const b = client();
  await b.join('bob', 'pw');
  await b.next('welcome');
  const update = async () => (await Promise.all([a.next('update'), b.next('update')]))[0].msg; // both see each change

  a.send({ t: 'chat', channel: 'general', text: 'one' });
  const one = (await b.next('chat')).msg;
  await a.next('chat');
  assert.equal(one.id, 1);
  b.send({ t: 'chat', channel: 'general', text: 'reply', reply: { id: one.id, name: 'alice', text: 'x'.repeat(500) } });
  const reply = (await a.next('chat')).msg;
  assert.deepEqual([reply.id, reply.reply.id, reply.reply.text.length], [2, 1, 100]);
  b.send({ t: 'chat', channel: 'general', text: 'junk reply', reply: { id: 'x' } });
  assert.equal((await a.next('chat')).msg.reply, undefined);

  b.send({ t: 'react', channel: 'general', id: one.id, emoji: '👍' });
  assert.deepEqual((await update()).reactions, { '👍': ['bob'] });
  a.send({ t: 'react', channel: 'general', id: one.id, emoji: '👍' });
  assert.deepEqual((await update()).reactions, { '👍': ['bob', 'alice'] });
  b.send({ t: 'react', channel: 'general', id: one.id, emoji: '👍' }); // again: takes it back
  assert.deepEqual((await update()).reactions, { '👍': ['alice'] });
  b.send({ t: 'react', channel: 'general', id: one.id, emoji: '💩' });
  assert.equal((await b.next('notice')).text, 'Unknown reaction.');

  b.send({ t: 'edit', channel: 'general', id: one.id, text: 'hijack' });
  assert.match((await b.next('notice')).text, /only edit your own/);
  a.send({ t: 'edit', channel: 'general', id: one.id, text: 'one!' });
  assert.deepEqual([(await update())].map((m) => [m.text, m.edited, m.reactions['👍']]), [['one!', true, ['alice']]]);
  a.send({ t: 'edit', channel: 'general', id: 999, text: 'nope' });
  assert.equal((await a.next('notice')).text, 'That message is gone.');
  a.send({ t: 'react', channel: 'general', id: undefined, emoji: '👍' }); // the old message has no id: ignored

  b.send({ t: 'pin', channel: 'general', id: one.id, pinned: true });
  assert.equal((await update()).pinned, true);
  b.send({ t: 'pins', channel: 'general' });
  assert.deepEqual((await b.next('pins')).msgs.map((m) => m.text), ['one!']);

  a.send({ t: 'delete', channel: 'general', id: reply.id }); // bob's, and alice is admin here (loopback)
  assert.deepEqual(await update(), { id: reply.id, channel: 'general', deleted: true });
  a.send({ t: 'react', channel: 'general', id: reply.id, emoji: '👍' });
  assert.equal((await a.next('notice')).text, 'That message is gone.');
  a.ws.close(); b.ws.close();
  await host.close();

  host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile: df });
  await host.ready;
  const c = client();
  await c.join('carol', 'pw');
  const wc = await c.next('welcome');
  assert.deepEqual(wc.history.general.map((m) => [m.id, m.text, !!m.pinned]), [[undefined, 'before ids', false], [1, 'one!', true], [3, 'junk reply', false]]);
  c.send({ t: 'chat', channel: 'general', text: 'after restart' });
  assert.equal((await c.next('chat')).msg.id, 4); // ids carry on, the deleted one's included
  c.send({ t: 'edit', channel: 'general', id: 1, text: 'mine now?' }); // an earlier visit's message
  assert.match((await c.next('notice')).text, /only edit your own/);
  c.ws.close();
  await host.close();
});

test('a pinned message outlives the history trim; an unpinned one does not', async () => {
  const { KEEP } = require('./rules');
  const df = path.join(fs.mkdtempSync(path.join(os.tmpdir(), 'ping-floyd-')), 'chat.json');
  const host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile: df });
  await host.ready;
  const a = client();
  await a.join('alice', 'pw');
  await a.next('welcome');
  for (const text of ['pinned', 'unpinned']) a.send({ t: 'chat', channel: 'general', text });
  const [p, u] = [(await a.next('chat')).msg, (await a.next('chat')).msg];
  a.send({ t: 'pin', channel: 'general', id: p.id, pinned: true });
  a.send({ t: 'pin', channel: 'general', id: u.id, pinned: true });
  a.send({ t: 'pin', channel: 'general', id: u.id, pinned: false });
  for (let i = 0; i < 3; i++) await a.next('update');
  for (let i = 0; i < KEEP; i++) a.send({ t: 'chat', channel: 'general', text: `m${i}` });
  for (let i = 0; i < KEEP; i++) await a.next('chat');
  a.send({ t: 'pins', channel: 'general' });
  assert.deepEqual((await a.next('pins')).msgs.map((m) => m.text), ['pinned']);
  const stored = JSON.parse(fs.readFileSync(df, 'utf8')).general;
  assert.deepEqual([stored.length, stored[0].text, stored[1].text], [KEEP + 1, 'pinned', 'm0']);
  a.ws.close();
  await host.close();
});

test('pins are capped per channel; unpinning always works', () => {
  const { messageChange } = require('./rules');
  const m = { id: 1, channel: 'general', from: 2, name: 'a', text: 'hi' };
  const pin = (pinned, n, msg = m) => messageChange(msg, { t: 'pin', channel: 'general', id: 1, pinned }, { id: 3 }, () => n);
  assert.equal(pin(true, 49).entry.pinned, true);
  assert.match(pin(true, 50).error, /50 pinned/);
  assert.equal(pin(false, 50).entry.pinned, false);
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
