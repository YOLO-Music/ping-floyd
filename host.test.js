const test = require('node:test');
const assert = require('node:assert');
const fs = require('fs');
const os = require('os');
const path = require('path');
const WebSocket = require('ws');
const { startHost } = require('./host');
const { mungeOpus } = require('./renderer/sdp');
const { profileOf, NAME_COLORS, NAME_FONTS } = require('./rules');

const PORT = 17777 + (Number(process.env.PF_PORT_OFFSET) || 0); // PF_PORT_OFFSET: parallel runs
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

test('voice channels: join one (older apps: the first), add/delete (admins), kept in chat.json next to an old-format history', async () => {
  const df = path.join(fs.mkdtempSync(path.join(os.tmpdir(), 'ping-floyd-')), 'chat.json');
  fs.writeFileSync(df, JSON.stringify({ general: [{ text: 'old', name: 'x', ts: 1 }] })); // a file from before voice channels
  let host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile: df });
  await host.ready;
  const a = client();
  await a.join('host', 'pw');
  const wa = await a.next('welcome');
  assert.deepEqual([wa.channels, wa.voiceChannels, wa.history.general[0].text], [['general'], ['lounge'], 'old']);
  const b = client();
  await b.join('bob', 'pw');
  const wb = await b.next('welcome');
  const said = async (c, re) => { let t; do t = (await c.next('notice')).text; while (!re.test(t)); return t; }; // skips other notices
  const voiceOf = async (id) => { let r; do r = (await a.next('members')).members; while (!r.find((m) => m.id === id)); return r.find((m) => m.id === id).voice; };
  await voiceOf(wb.id);
  b.send({ t: 'voice', joined: true }); // an older app: the first channel
  assert.equal(await voiceOf(wb.id), 'lounge');
  b.send({ t: 'voice', joined: true, channel: 'nope' }); // not a channel: ignored (no roster), so the next one shows
  b.send({ t: 'voice', joined: false });
  assert.equal(await voiceOf(wb.id), false);
  a.send({ t: 'admin', do: 'newvoice', name: 'Movie Night' });
  assert.deepEqual((await b.next('voiceChannels')).voiceChannels, ['lounge', 'movie-night']);
  await said(b, /host added 🔊 movie-night/);
  b.send({ t: 'voice', joined: true, channel: 'movie-night' });
  assert.equal(await voiceOf(wb.id), 'movie-night');
  a.send({ t: 'admin', do: 'newvoice', name: 'movie-night' });
  await said(a, /^🔊 movie-night already exists\.$/);
  a.send({ t: 'admin', do: 'deletevoice', name: 'movie-night' }); // bob is in it: out of voice
  assert.deepEqual((await b.next('voiceChannels')).voiceChannels, ['lounge']);
  assert.equal(await voiceOf(wb.id), false);
  a.send({ t: 'admin', do: 'deletevoice', name: 'lounge' });
  await said(a, /^A room needs at least one voice channel\.$/);
  a.send({ t: 'admin', do: 'unadmin', id: wb.id }); // both are on this machine, so both start as admins
  await said(b, /no longer an admin/);
  b.send({ t: 'admin', do: 'newvoice', name: 'mine' });
  await said(b, /^Only room admins can do that\.$/);
  for (let i = 0; i < 9; i++) a.send({ t: 'admin', do: 'newvoice', name: `v${i}` });
  let n;
  do n = (await a.next('voiceChannels')).voiceChannels.length; while (n < 10);
  a.send({ t: 'admin', do: 'newvoice', name: 'one-more' });
  await said(a, /^A room can have 10 voice channels\.$/);
  a.ws.close();
  b.ws.close();
  await host.close();
  host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile: df });
  await host.ready;
  const c = client();
  await c.join('carol', 'pw');
  const wc = await c.next('welcome');
  assert.deepEqual([wc.channels, wc.voiceChannels.length], [['general'], 10]); // "!voice" is no text channel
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

test('noise gate worklet: shut when quiet, opens at once, holds through gaps, then fades out', () => {
  let Proc;
  require('vm').runInNewContext(fs.readFileSync(path.join(__dirname, 'renderer/noise-gate.js'), 'utf8'), {
    AudioWorkletProcessor: class { constructor() { this.port = {}; } },
    registerProcessor: (_name, cls) => { Proc = cls; },
    sampleRate: 48000, Float32Array,
  });
  const p = new Proc();
  const block = (amp) => { const out = [new Float32Array(128)]; p.process([[new Float32Array(128).fill(amp)]], [out], { threshold: [-30] }); return out[0]; };
  assert.equal(block(0.01).at(-1), 0); // -40 dB: shut
  assert.equal(block(0.1).at(-1), Math.fround(0.1)); // -20 dB: open, fully within one block (2 ms attack)
  assert.equal(block(0.025).at(-1), Math.fround(0.025)); // -32 dB: under the line but within 6 dB of it, stays open
  for (let i = 0; i < 90; i++) block(0); // ~240 ms of silence: still held
  assert.equal(block(0.001).at(-1), Math.fround(0.001));
  for (let i = 0; i < 10; i++) block(0.001);
  const fading = block(0.001).at(-1);
  assert.ok(fading > 0 && fading < Math.fround(0.001), 'fades, no click');
  for (let i = 0; i < 40; i++) block(0.001);
  assert.equal(block(0.001).at(-1), 0); // shut after the 80 ms release
  p.port.onmessage({ data: 'destroy' });
  assert.equal(p.process([[new Float32Array(128)]], [[new Float32Array(128)]], { threshold: [-30] }), false);
});

test('noise settings pick the chain: lone input direct unless Strong or the gate; music mode has its own choice', () => {
  const rtc = require('vm').runInNewContext(`${fs.readFileSync(path.join(__dirname, 'renderer/rtc.js'), 'utf8')}\nrtc`, {});
  const mic = {};
  const ns = () => rtc.micConstraints(mic).audio.noiseSuppression;
  assert.deepEqual([rtc.noise(mic), rtc.processed(mic), ns()], [{ ns: 'standard', gate: false }, false, true]); // as before
  rtc.stereo = true;
  assert.deepEqual([rtc.noise(mic), rtc.processed(mic), ns()], [{ ns: 'off', gate: false }, false, false]);
  mic.ns = 'strong'; // picked in voice mode only
  assert.equal(rtc.processed(mic), false);
  rtc.stereo = false;
  assert.deepEqual([rtc.processed(mic), ns()], [true, false]); // RNNoise instead of the browser's, not both
  Object.assign(mic, { ns: 'off', gate: true });
  assert.deepEqual([rtc.noise(mic), rtc.processed(mic), ns()], [{ ns: 'off', gate: true }, true, false]);
  assert.equal(rtc.processed({ app: 'Music.exe', gate: true, ns: 'strong' }), false); // apps are never processed
  rtc.noiseError = 'no AudioWorklet'; // failed to load: Strong becomes Standard, the gate is skipped, the mic still works
  Object.assign(mic, { ns: 'strong' });
  assert.deepEqual([rtc.noise(mic), rtc.processed(mic), ns()], [{ ns: 'standard', gate: false }, false, true]);
});

test('vendored noise suppressor files are the installed package\'s', () => {
  const dist = path.join(__dirname, 'node_modules/@sapphi-red/web-noise-suppressor/dist');
  const read = (f) => fs.readFileSync(f).toString('latin1').replace(/\r\n/g, '\n'); // git may check text out with CRLF
  assert.equal(read(path.join(__dirname, 'renderer/vendor/noise/rnnoise.js')), read(path.join(dist, 'rnnoise/workletProcessor.js')));
  assert.ok(fs.readFileSync(path.join(__dirname, 'renderer/vendor/noise/rnnoise_simd.wasm')).equals(fs.readFileSync(path.join(dist, 'rnnoise_simd.wasm'))));
});

test('a guitar input is never voice-processed (its sound comes from pf-host)', () => {
  const rtc = require('vm').runInNewContext(`${fs.readFileSync(path.join(__dirname, 'renderer/rtc.js'), 'utf8')}\nrtc`, {});
  const guitar = { type: 'guitar', channel: 0, ns: 'strong', gate: true };
  assert.deepEqual(rtc.noise(guitar), { ns: 'off', gate: false });
  assert.equal(rtc.processed(guitar), false);
});

test('the mix bus soft clip: exact up to −6 dBFS, smooth and rising, never past −1 dBFS', () => {
  const curve = require('vm').runInNewContext(`${fs.readFileSync(path.join(__dirname, 'renderer/rtc.js'), 'utf8')}\nSOFT_CLIP`, {});
  const at = (v) => curve[Math.round((v / 4 + 1) * 2048)]; // the bus gain 0.25 maps ±4 to the curve's ends
  for (const v of [0, 0.125, 0.25, -0.25, 0.5, -0.5]) // on the curve's points assert.ok(Math.abs(at(v) - v) < 1e-6, `${v}`);
  for (let k = 1; k < curve.length; k++) assert.ok(curve[k] >= curve[k - 1]); // flat only where float32 runs out, at the ends
  assert.ok(Math.max(...curve) < 0.891 && Math.min(...curve) > -0.891);
  assert.ok(Math.abs((curve[2305] - curve[2304]) / (4 / 2048) - 1) < 0.01); // no kink at the knee (index 2304 is −6 dBFS)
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
test('profileOf keeps known name colors and fonts and plain, capped text; drops the rest', () => {
  assert.equal(profileOf('teal'), undefined);
  assert.equal(profileOf(null), undefined);
  assert.equal(profileOf([]), undefined);
  assert.deepEqual(profileOf({}), {});
  assert.deepEqual(profileOf({ color: 'teal', font: 'mono', about: '  hi\nthere\u202e!  ', pronouns: 'x', css: 'red' }), { color: 'teal', font: 'mono', about: 'hi there !' });
  assert.deepEqual(profileOf({ color: '#f00', font: 'Comic Sans; color: red', about: 5 }), {});
  assert.deepEqual(profileOf({ color: 'constructor', font: '__proto__', about: '\u0000\u0007' }), {});
  assert.equal(profileOf({ about: '🎸'.repeat(300) }).about, '🎸'.repeat(190)); // by characters: no broken emoji
});

test("the app's name colors are the rooms' keys, its fonts too, and each color reads on the dark theme (4.5:1)", () => {
  const app = fs.readFileSync(path.join(__dirname, 'renderer/app.js'), 'utf8');
  const colors = Function(`return ${app.match(/const NAME_COLORS = (\{[^}]*\})/)[1]}`)();
  const fonts = Function(`return ${app.match(/const NAME_FONTS = (\{[^}]*\})/)[1]}`)();
  assert.deepEqual(Object.keys(colors), NAME_COLORS);
  assert.deepEqual(Object.keys(fonts), NAME_FONTS);
  const lum = (hex) => [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16) / 255)
    .map((v) => (v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4)).reduce((s, v, i) => s + v * [0.2126, 0.7152, 0.0722][i], 0);
  for (const [name, hex] of Object.entries(colors)) for (const bg of ['#313338', '#2b2d31']) {
    assert.ok((lum(hex) + 0.05) / (lum(bg) + 0.05) >= 4.5, `${name} on ${bg}`);
  }
});

test('profiles go to the room and later joiners, and leave with their owner; junk is ignored', async () => {
  const host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile });
  await host.ready;
  const a = client();
  await a.join('alice', 'pw');
  const wa = await a.next('welcome');
  assert.deepEqual(wa.profiles, {});
  a.send({ t: 'profile', profile: 'teal' });
  a.send({ t: 'profile', profile: { color: 'teal', font: 'nope', about: ' bass ', x: 1 } });
  assert.deepEqual(await a.next('profile'), { t: 'profile', id: wa.id, profile: { color: 'teal', about: 'bass' } });
  const b = client();
  await b.join('bob', 'pw');
  const wb = await b.next('welcome');
  assert.deepEqual(wb.profiles, { [wa.id]: { color: 'teal', about: 'bass' } });
  a.ws.close();
  // b's own join also sends a roster, so wait for the one without alice (macOS CI got the join's first)
  while ((await b.next('members')).members.some((m) => m.id === wa.id));
  const c = client();
  await c.join('carol', 'pw');
  assert.deepEqual((await c.next('welcome')).profiles, {});
  b.ws.close();
  c.ws.close();
  await host.close();
});
test('typing is relayed to the others (one per member per 2 s, known channels only); search finds chat in every channel', async () => {
  const df = path.join(fs.mkdtempSync(path.join(os.tmpdir(), 'ping-floyd-')), 'chat.json');
  const host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile: df });
  await host.ready;
  const quiet = (c, t) => Promise.race([c.next(t).then(() => t), new Promise((r) => setTimeout(() => r('none'), 300))]);
  const a = client();
  await a.join('alice', 'pw');
  const wa = await a.next('welcome');
  const b = client();
  await b.join('bob', 'pw');
  await b.next('welcome');
  a.send({ t: 'typing', channel: 'general' });
  assert.deepEqual(await b.next('typing'), { t: 'typing', id: wa.id, channel: 'general' });
  a.send({ t: 'typing', channel: 'general' }); // too soon
  a.send({ t: 'typing', channel: 'nope' });
  assert.equal(await quiet(b, 'typing'), 'none');
  assert.equal(await quiet(a, 'typing'), 'none'); // not back to the typer

  for (const [channel, text] of [['general', 'Hello World'], ['random', 'hello again'], ['general', '100% sure'], ['general', 'bye']]) {
    a.send({ t: 'chat', channel, text });
    await a.next('chat');
    await new Promise((r) => setTimeout(r, 5)); // distinct times, for the order
  }
  b.send({ t: 'search', q: ' HELLO ' });
  const found = await b.next('search');
  assert.equal(found.q, 'HELLO');
  assert.deepEqual(found.results.map((r) => [r.channel, r.name, r.text]), [['random', 'alice', 'hello again'], ['general', 'alice', 'Hello World']]);
  assert.ok(found.results.every((r) => r.ts > 0));
  b.send({ t: 'search', q: '0%' });
  assert.deepEqual((await b.next('search')).results.map((r) => r.text), ['100% sure']);
  b.send({ t: 'search', q: 'x' }); // too short: no answer
  assert.equal(await quiet(b, 'search'), 'none');
  a.ws.close(); b.ws.close();
  await host.close();
});

test('code highlighting: comments, strings, keywords, numbers, names per language; unknown languages stay plain', () => {
  const Highlight = require('./renderer/highlight');
  const marked = (code, lang) => Highlight.tokens(code, lang).filter(([cls]) => cls).map(([cls, text]) => `${cls}:${text}`);
  const whole = (code, lang) => Highlight.tokens(code, lang).map(([, text]) => text).join('');
  const js = 'const s = "a // not a comment"; // yes\nfoo(0x1F, `t`)';
  assert.deepEqual(marked(js, 'javascript'), ['keyword:const', 'string:"a // not a comment"', 'comment:// yes', 'fn:foo', 'number:0x1F', 'string:`t`']);
  assert.equal(whole(js, 'js'), js); // every character comes back, in order
  assert.deepEqual(marked('def f(x):\n    """doc"""\n    return None  # c', 'py'), ['keyword:def', 'fn:f', 'string:"""doc"""', 'keyword:return', 'keyword:None', 'comment:# c']);
  assert.deepEqual(marked('{"a": [1.5, true, "b"]}', 'json'), ['attr:"a"', 'number:1.5', 'keyword:true', 'string:"b"']);
  assert.deepEqual(marked("select name from t where x = 'it''s' -- c", 'SQL'), ['keyword:select', 'keyword:from', 'keyword:where', "string:'it'", "string:'s'", 'comment:-- c']);
  assert.deepEqual(marked('echo "$HOME" $PATH # c', 'bash'), ['keyword:echo', 'string:"$HOME"', 'attr:$PATH', 'comment:# c']);
  assert.deepEqual(marked('Get-ChildItem $env:TEMP <# c #>', 'powershell'), ['fn:Get-ChildItem', 'attr:$env:TEMP', 'comment:<# c #>']);
  assert.deepEqual(marked('fn main() { let v: Vec<u8> = vec![]; }', 'rs'), ['keyword:fn', 'fn:main', 'keyword:let', 'type:Vec', 'keyword:u8']);
  assert.deepEqual(marked('<a href="x">hi</a><!-- c -->', 'html'), ['keyword:<a', 'attr:href', 'string:"x"', 'keyword:>', 'keyword:</a', 'keyword:>', 'comment:<!-- c -->']);
  assert.deepEqual(marked('a { color: #fff; margin: 2px; } /* c */', 'css'), ['attr:color', 'number:#fff', 'attr:margin', 'number:2px', 'comment:/* c */']);
  assert.deepEqual(marked('key: yes # c\n- item: 2', 'yml'), ['attr:key', 'keyword:yes', 'comment:# c', 'attr:item', 'number:2']);
  assert.deepEqual(marked('local x = [[s]] -- c', 'lua'), ['keyword:local', 'string:[[s]]', 'comment:-- c']);
  assert.deepEqual(marked('@@ -1 +1 @@\n-old\n+new\n same', 'diff'), ['meta:@@ -1 +1 @@', 'del:-old', 'add:+new']);
  for (const lang of ['ts', 'c', 'cpp', 'c++', 'cs', 'java', 'go', 'kotlin', 'swift']) assert.deepEqual(marked('return x; // c', lang), ['keyword:return', 'comment:// c'], lang);
  assert.deepEqual(Highlight.tokens('<b>x</b>', 'nope'), [[null, '<b>x</b>']]);
  assert.deepEqual(Highlight.tokens('x', undefined), [[null, 'x']]);
  // a hostile 4000-character message must not freeze everyone's app (a css number rule once took 16 s on this)
  const start = Date.now();
  for (const lang of ['css', 'html', 'js', 'py', 'yaml']) for (const s of ['1'.repeat(3999) + 'x', 'a'.repeat(3999) + '(', ' '.repeat(3990) + 'a: x']) Highlight.tokens(s, lang);
  assert.ok(Date.now() - start < 1000, `${Date.now() - start} ms`);
});

// A MyInstants search page as the site writes it (trimmed): one good result, then ones the parser must drop.
const INSTANTS = `<div class="instants result-page">
<div class="instant"><button class="small-button" onclick="play('/media/sounds/bruh.mp3', 'loader-1', 'bruh')" type="button"></button>
<a href="/en/instant/bruh/" class="instant-link link-secondary">  BRUH &amp; co&#39;s  </a></div>
<div class="instant"><button onclick="play('https://evil.example/x.mp3', 'loader-2', 'x')"></button><a class="instant-link link-secondary">Elsewhere</a></div>
<div class="instant"><button onclick="play('/media/sounds/../../x.mp3', 'loader-3', 'x')"></button><a class="instant-link link-secondary">Up</a></div>
<div class="instant"><button onclick="play('/media/sounds/untitled.mp3', 'loader-4', 'x')"></button></div>
<div class="instant"><a class="instant-link link-secondary">No button</a></div>
</div>`;
const BRUH = { name: "BRUH & co's", url: 'https://www.myinstants.com/media/sounds/bruh.mp3' };

test('soundboard: search (a fake MyInstants), anyone edits the board (kept in chat.json), plays go to the same voice channel', async () => {
  const { parseSounds, soundOf } = require('./rules');
  assert.deepEqual(parseSounds(INSTANTS), [BRUH]);
  assert.equal(soundOf({ ...BRUH, url: BRUH.url.replace('bruh', 'b'.repeat(201)) }), null); // every welcome carries the board
  assert.equal(parseSounds(INSTANTS.repeat(50).replace(/bruh\.mp3/g, () => `s${Math.random()}.mp3`)).length, 36); // one page at most
  const calls = [];
  const fake = require('http').createServer((req, res) => { calls.push(`${req.url} ${/Mozilla/.test(req.headers['user-agent'])}`); res.end(INSTANTS); });
  await new Promise((r) => fake.listen(0, '127.0.0.1', r));
  process.env.MYINSTANTS = `http://127.0.0.1:${fake.address().port}`;
  const df = path.join(fs.mkdtempSync(path.join(os.tmpdir(), 'ping-floyd-')), 'chat.json');
  let host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile: df });
  await host.ready;
  try {
    const a = client();
    await a.join('alice', 'pw');
    assert.deepEqual((await a.next('welcome')).board, []);
    a.send({ t: 'sounds', q: ' Bruh Moment ' });
    assert.deepEqual(await a.next('sounds'), { t: 'sounds', q: 'bruh moment', results: [BRUH] });
    assert.deepEqual(calls, ['/en/search/?name=bruh%20moment true']);
    a.send({ t: 'sounds', q: '\ud800' }); // a lone surrogate (only a hand-made client sends one): answered, not a crash
    assert.deepEqual((await a.next('sounds')).results, [BRUH]);

    const b = client();
    await b.join('bob', 'pw');
    await b.next('welcome');
    a.send({ t: 'board', do: 'add', name: 'x', url: 'https://evil.example/media/sounds/x.mp3' });
    assert.equal((await a.next('notice')).text, "That isn't a MyInstants sound.");
    a.send({ t: 'board', do: 'add', ...BRUH });
    assert.deepEqual((await b.next('board')).sounds, [BRUH]);
    const vine = { name: 'vine', url: 'https://www.myinstants.com/media/sounds/vine-boom.mp3' };
    a.send({ t: 'board', do: 'add', ...vine });
    assert.deepEqual((await b.next('board')).sounds, [BRUH, vine]);
    b.send({ t: 'board', do: 'remove', ...BRUH }); // bob removes alice's sound: anyone may
    const seen = [];
    for (let i = 0; i < 3; i++) seen.push((await a.next('board')).sounds.map((s) => s.name));
    assert.deepEqual(seen, [[BRUH.name], [BRUH.name, 'vine'], ['vine']]);

    a.send({ t: 'sound', url: vine.url }); // not in voice: ignored
    a.send({ t: 'voice', joined: true });
    b.send({ t: 'voice', joined: true });
    let roster;
    do roster = (await a.next('members')).members; while (!roster.every((m) => m.voice));
    a.send({ t: 'sound', url: BRUH.url }); // not on the board: ignored
    a.send({ t: 'sound', url: vine.url });
    const wa = (await b.next('sound'));
    assert.deepEqual([wa.name, wa.url], [vine.name, vine.url]);
    assert.equal((await a.next('sound')).url, vine.url); // the sender hears it too
    a.send({ t: 'sound', url: vine.url });
    assert.equal((await a.next('notice')).text, 'Wait a moment between sounds.');
    a.ws.close(); b.ws.close();
    await host.close();

    // the board survives a restart; chat.json keeps its channels as before
    const saved = JSON.parse(fs.readFileSync(df, 'utf8'));
    assert.deepEqual(saved['!board'], [vine]);
    host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile: df });
    await host.ready;
    const c = client();
    await c.join('carol', 'pw');
    const wc = await c.next('welcome');
    assert.deepEqual([wc.board, wc.channels], [[vine], ['general', 'random']]);
    c.ws.close();
  } finally {
    await host.close();
    fake.close();
    delete process.env.MYINSTANTS;
  }
});

test('jam rules: songs, edits (anyone), deletes (who made it, or an admin), upload limits, quota', () => {
  const { JAM, jamChange, jamAdd, jamList } = require('./rules');
  const alice = { name: 'alice' }, bob = { name: 'bob' }, boss = { name: 'eve', admin: true };
  const made = jamChange([], { do: 'new', name: '  Blues in A\n', bpm: 96.4 }, alice, { now: 5 }).song;
  assert.deepEqual({ ...made, id: typeof made.id }, { id: 'string', name: 'Blues in A', bpm: 96, by: 'alice', ts: 5, changed: 5, next: 1, tracks: [] });
  assert.equal(jamChange([], { do: 'new', bpm: 999 }, alice).song.bpm, 120); // out of range: the default
  assert.equal(jamChange([], { do: 'new' }, alice).song.name, 'New song');
  assert.match(jamChange(Array(JAM.SONGS).fill(made), { do: 'new' }, alice).error, /20 songs/);
  let songs = [made];
  const s = made.id;
  assert.match(jamChange(songs, { do: 'edit', song: 'nope', bpm: 100 }, bob).error, /gone/);
  assert.match(jamChange(songs, { do: 'edit', song: s, bpm: 10 }, bob).error, /30 to 300/);
  assert.match(jamChange(songs, { do: 'edit', song: s, name: ' ' }, bob).error, /needs a name/);
  assert.deepEqual((({ name, bpm }) => ({ name, bpm }))(jamChange(songs, { do: 'edit', song: s, bpm: 140 }, bob).song), { name: 'Blues in A', bpm: 140 });

  // uploads: an integer size of 1 byte … 20 MB; takes up to 24; the room's total stays under its cap
  const ask = (size, kind = 'take', list = songs, opts) => jamChange(list, { do: 'upload', song: s, kind, size, label: 'Riff', offset: 1.5, dur: 4 }, bob, opts);
  assert.match(ask(0).error, /up to 20 MB/);
  assert.match(ask(JAM.FILE_MAX + 1).error, /up to 20 MB/);
  assert.match(ask(1.5).error, /up to 20 MB/);
  assert.match(ask('100').error, /up to 20 MB/);
  assert.match(ask(10, 'drums').error, /Unknown upload/);
  assert.deepEqual(ask(1000).upload, { song: s, kind: 'take', size: 1000, label: 'Riff', offset: 1.5, dur: 4 });
  let add = jamAdd(songs, ask(1000).upload, 'blob-1', bob, { now: 9 });
  songs = [add.song];
  assert.deepEqual(add.song.tracks, [{ id: 1, blob: 'blob-1', label: 'Riff', by: 'bob', offset: 1.5, dur: 4, gain: 1, muted: false, size: 1000, ts: 9 }]);
  assert.equal(add.song.changed, 9);
  assert.match(ask(600, 'take', songs, { roomMax: 1500 }).error, /storage is full/);
  assert.ok(ask(500, 'take', songs, { roomMax: 1500 }).upload);
  assert.match(ask(600, 'take', songs, { memberMax: 1500 }).error, /of recordings in this room/); // bob's own 1000 + 600
  assert.ok(jamChange(songs, { do: 'upload', song: s, kind: 'take', size: 600 }, alice, { memberMax: 1500 }).upload); // alice has none
  assert.match(jamAdd(songs, ask(600).upload, 'x', bob, { roomMax: 1500 }).error, /storage is full/); // filled up meanwhile
  const full = { ...songs[0], tracks: Array(JAM.TRACKS).fill(songs[0].tracks[0]) };
  assert.match(ask(10, 'take', [full]).error, /24 takes/);
  assert.ok(ask(10, 'backing', [full]).upload); // a backing track isn't a take
  // a backing track; a new one replaces it (its blob is freed)
  add = jamAdd(songs, ask(300, 'backing').upload, 'blob-b1', alice);
  assert.deepEqual([add.song.backing.blob, add.song.backing.offset, add.freed], ['blob-b1', 0, []]);
  add = jamAdd([add.song], ask(200, 'backing').upload, 'blob-b2', alice);
  assert.deepEqual([add.song.backing.blob, add.song.backing.id, add.freed], ['blob-b2', 3, ['blob-b1']]);
  // replacing deletes the old one: only its uploader or an admin, also when it arrived after the ticket
  assert.match(ask(10, 'backing', [add.song]).error, /uploaded the backing/);
  assert.match(jamAdd([add.song], ask(10, 'backing').upload, 'x', bob).error, /uploaded the backing/);
  assert.ok(jamChange([add.song], { do: 'upload', song: s, kind: 'backing', size: 10 }, boss).upload);
  songs = [add.song];
  assert.deepEqual(jamList(songs), [{ id: s, name: 'Blues in A', bpm: 96, by: 'alice', ts: 5, changed: songs[0].changed, trackCount: 1 }]);
  assert.match(jamAdd([], ask(10).upload, 'x', bob).error, /gone/);

  // anyone moves, levels, mutes and names a take (clamped); junk is ignored
  const t = jamChange(songs, { do: 'track', song: s, track: 1, offset: -99, gain: 7, muted: 'yes', label: ' Solo ' }, alice).song.tracks[0];
  assert.deepEqual([t.offset, t.gain, t.muted, t.label], [-30, 2, false, 'Solo']);
  assert.equal(jamChange(songs, { do: 'track', song: s, track: 3, muted: true }, bob).song.backing.muted, true);
  assert.match(jamChange(songs, { do: 'track', song: s, track: 99, gain: 1 }, bob).error, /gone/);
  // deletes: the recorder or an admin; the song: its maker or an admin; their audio is freed
  assert.match(jamChange(songs, { do: 'deltrack', song: s, track: 1 }, alice).error, /whoever recorded/);
  assert.deepEqual([jamChange(songs, { do: 'deltrack', song: s, track: 1 }, bob).song.tracks, jamChange(songs, { do: 'deltrack', song: s, track: 1 }, bob).freed], [[], ['blob-1']]);
  const noBacking = jamChange(songs, { do: 'deltrack', song: s, track: 3 }, boss);
  assert.deepEqual([noBacking.song.backing, noBacking.freed, noBacking.song.tracks.length], [undefined, ['blob-b2'], 1]);
  assert.match(jamChange(songs, { do: 'delsong', song: s }, bob).error, /whoever made/);
  assert.deepEqual(jamChange(songs, { do: 'delsong', song: s }, alice), { removed: s, freed: ['blob-b2', 'blob-1'] });
  assert.deepEqual(jamChange(songs, { do: 'delsong', song: s }, boss).removed, s);
  assert.match(jamChange(songs, { do: 'nope', song: s }, boss).error, /Unknown/);
});

test('jam room on the host: songs, ticketed HTTP upload, download with the member key, files on disk, delete', async () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'ping-floyd-'));
  const df = path.join(dir, 'chat.json');
  let host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile: df });
  await host.ready;
  const base = `http://127.0.0.1:${PORT}`;
  try {
    const a = client();
    await a.join('alice', 'pw');
    const wa = await a.next('welcome');
    assert.deepEqual(wa.jams, []);
    assert.match(wa.jamKey, /^[\w-]{36}$/);
    const b = client();
    await b.join('bob', 'pw');
    const wb = await b.next('welcome');
    assert.notEqual(wa.jamKey, wb.jamKey);

    a.send({ t: 'jam', do: 'new', name: 'Song', bpm: 100 });
    const made = await b.next('jamSong');
    assert.equal(made.from, wa.id);
    assert.equal(made.created, true);
    const s = made.song.id;
    assert.deepEqual((await b.next('jams')).jams.map((j) => [j.name, j.trackCount]), [['Song', 0]]);
    await a.next('jamSong'); // alice's own copy

    const bytes = Buffer.from(Array.from({ length: 3000 }, (_, i) => i & 255));
    b.send({ t: 'jam', do: 'upload', song: s, kind: 'take', size: 2 * 2 ** 20 * 11, req: 1 });
    assert.deepEqual(await b.next('jamTicket'), { t: 'jamTicket', req: 1, error: 'A file can be up to 20 MB.' });
    b.send({ t: 'jam', do: 'upload', song: s, kind: 'take', size: bytes.length, label: 'Bass', offset: 2, dur: 1, req: 2 });
    const { ticket, req } = await b.next('jamTicket');
    assert.equal(req, 2);
    const bad = await fetch(`${base}/jam/${ticket}x`, { method: 'POST', body: bytes });
    assert.equal(bad.status, 403);
    const up = await fetch(`${base}/jam/${ticket}`, { method: 'POST', body: bytes });
    assert.equal(up.status, 200);
    assert.equal(up.headers.get('access-control-allow-origin'), '*');
    const { blob } = await up.json();
    const song = (await a.next('jamSong')).song;
    await b.next('jamSong');
    assert.deepEqual(song.tracks.map((t) => [t.blob, t.label, t.by, t.offset, t.size]), [[blob, 'Bass', 'bob', 2, 3000]]);
    assert.equal((await fetch(`${base}/jam/${ticket}`, { method: 'POST', body: bytes })).status, 403); // one use
    assert.deepEqual(fs.readFileSync(path.join(dir, 'jam', blob)), bytes); // a file beside chat.json

    const get = (key) => fetch(`${base}/jam/blob/${blob}${key ? `?key=${key}` : ''}`);
    assert.equal((await get()).status, 403);
    assert.equal((await get('nope')).status, 403);
    const down = await get(wa.jamKey);
    assert.equal(down.status, 200);
    assert.match(down.headers.get('cache-control'), /immutable/);
    assert.deepEqual(Buffer.from(await down.arrayBuffer()), bytes);
    // a short body is refused (and its ticket is spent)
    b.send({ t: 'jam', do: 'upload', song: s, kind: 'backing', size: 10, req: 3 });
    const t3 = (await b.next('jamTicket')).ticket;
    assert.equal((await fetch(`${base}/jam/${t3}`, { method: 'POST', body: Buffer.alloc(5) })).status, 400);
    assert.equal((await fetch(`${base}/nope`)).status, 404); // other HTTP: no crash

    a.send({ t: 'jam', do: 'track', song: s, track: 1, offset: 4.25, gain: 0.5 });
    const moved = (await b.next('jamSong')).song.tracks[0];
    assert.deepEqual([moved.offset, moved.gain], [4.25, 0.5]);
    a.send({ t: 'jam', do: 'deltrack', song: s, track: 1 }); // alice didn't record it, but the host's own socket is admin here
    assert.deepEqual((await b.next('jamSong')).song.tracks, []);
    for (let i = 0; i < 20 && fs.existsSync(path.join(dir, 'jam', blob)); i++) await new Promise((r) => setTimeout(r, 50));
    assert.ok(!fs.existsSync(path.join(dir, 'jam', blob)), 'the file is deleted with its take');
    assert.equal((await get(wa.jamKey)).status, 404);
    a.ws.close(); b.ws.close();
    await host.close();

    // the songs survive a restart (chat.json "!jam")
    host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile: df });
    await host.ready;
    const c = client();
    await c.join('carol', 'pw');
    const wc = await c.next('welcome');
    assert.deepEqual([wc.jams.map((j) => j.name), wc.channels], [['Song'], ['general', 'random']]);
    c.send({ t: 'jam', do: 'open', song: s });
    assert.equal((await c.next('jamSong')).song.bpm, 100);
    c.send({ t: 'jam', do: 'delsong', song: s });
    assert.deepEqual((await c.next('jamSong')).song, { id: s, deleted: true });
    c.ws.close();
  } finally {
    await host.close();
  }
});

test('jam audio: Ogg Opus pages (CRC, lacing, granules), WAV, the recorder chunks put back, peaks, calibration clicks', () => {
  const J = require('./renderer/jam-audio');
  assert.equal(J.crc(Buffer.from('123456789')), 0x89a1897f); // CRC-32 poly 04c11db7, init 0, not reflected, no final xor
  const packets = [{ data: new Uint8Array(300).fill(1), samples: 960 }, ...Array.from({ length: 120 }, (_, i) => ({ data: new Uint8Array(40).fill(i), samples: 960 }))];
  const ogg = Buffer.from(J.oggOpus(packets, { channels: 2, samples: 121 * 960 - 500 }));
  const pages = [];
  for (let at = 0; at < ogg.length;) {
    assert.equal(ogg.toString('latin1', at, at + 4), 'OggS');
    const n = ogg[at + 26], lacing = [...ogg.subarray(at + 27, at + 27 + n)];
    const len = 27 + n + lacing.reduce((a, b) => a + b, 0);
    const p = Buffer.from(ogg.subarray(at, at + len));
    const crc = p.readUInt32LE(22);
    p.writeUInt32LE(0, 22);
    assert.equal(J.crc(p), crc, `page ${pages.length} CRC`);
    pages.push({ flags: p[5], granule: Number(p.readBigInt64LE(6)), seq: p.readUInt32LE(18), lacing, body: p.subarray(27 + n) });
    at += len;
  }
  assert.equal(pages[0].body.toString('latin1', 0, 8), 'OpusHead');
  assert.deepEqual([pages[0].flags, pages[0].body[9], pages[0].body.readUInt16LE(10)], [2, 2, 312]); // first page, stereo, pre-skip
  assert.equal(pages[1].body.toString('latin1', 0, 8), 'OpusTags');
  assert.deepEqual(pages[2].lacing.slice(0, 3), [255, 45, 40]); // a 300-byte packet is 255 + 45
  assert.deepEqual(pages.map((p) => p.seq), pages.map((_, i) => i));
  assert.equal(pages.at(-1).flags, 4); // last page
  assert.equal(pages.at(-1).granule, 312 + 121 * 960 - 500); // trims the encoder's padding
  assert.equal(pages[2].granule, 50 * 960); // 50 packets (1 s) per page; starting at the pre-skip lost the take's last 6.5 ms in Chrome
  assert.equal(pages.slice(2).reduce((n, p) => n + p.lacing.filter((l) => l < 255).length, 0), 121);
  const head = Buffer.from(J.oggOpus(packets.slice(0, 2), { channels: 1, samples: 1920, head: Uint8Array.from([...Buffer.from('OpusHead'), 1, 1, 0x38, 1, 0x80, 0xbb, 0, 0, 0, 0, 0]) }));
  assert.equal(head.readUInt16LE(28 + 10), 312 + 0); // the encoder's own head is used as is…
  assert.equal(Number(head.readBigInt64LE(head.lastIndexOf('OggS') + 6)), 0x138 + 1920); // …and its pre-skip counts

  const w = Buffer.from(J.wav([Float32Array.of(0, 1, -1), Float32Array.of(0.5, 0, 0)], 48000));
  assert.deepEqual([w.toString('latin1', 0, 4), w.toString('latin1', 8, 16), w.readUInt16LE(22), w.readUInt32LE(24), w.readUInt32LE(40)], ['RIFF', 'WAVEfmt ', 2, 48000, 12]);
  assert.deepEqual([w.readInt16LE(44), w.readInt16LE(46), w.readInt16LE(48), w.readInt16LE(52)], [0, 16383, 32767, -32767]);

  const chunks = [{ frame: 100, data: [Float32Array.of(1, 2, 3, 4), Float32Array.of(5, 6, 7, 8)] }, { frame: 104, data: [Float32Array.of(9, 10)] }];
  assert.deepEqual(J.assemble(chunks, 102, 108).map((c) => [...c]), [[3, 4, 9, 10, 0, 0], [7, 8, 9, 10, 0, 0]]); // a mono chunk fills both
  assert.deepEqual([...J.peaks([Float32Array.of(0.25, -0.5, 0.125, 0.75)], 4, 2)], [0.5, 0.75]);

  // five clicks heard 12.3 ms late over a little noise; silence (or noise alone) is not a measurement
  const rate = 48000, rec = new Float32Array(rate * 3).map(() => (Math.random() - 0.5) * 0.01);
  const clicks = [0.3, 0.7, 1.1, 1.5, 1.9].map((s) => Math.round(s * rate) + 1000);
  for (const f of clicks) for (let i = 0; i < 200; i++) rec[f - 1000 + Math.round(0.0123 * rate) + i] += Math.sin(i / 3) * Math.exp(-i / 60) * 0.6;
  assert.ok(Math.abs(J.clickDelay(rec, 1000, clicks, rate) - 0.0123) < 0.0003, String(J.clickDelay(rec, 1000, clicks, rate)));
  assert.equal(J.clickDelay(new Float32Array(rate * 3), 1000, clicks, rate), null);
  assert.equal(J.clickDelay(rec.map(() => (Math.random() - 0.5) * 0.5), 1000, clicks, rate), null);
});
