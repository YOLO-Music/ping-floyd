const test = require('node:test');
const assert = require('node:assert');
const fs = require('fs');
const os = require('os');
const path = require('path');
const WebSocket = require('ws');
const hostJs = require('../desktop/host.ts');
const { openStore } = require('../desktop/host-store.ts');
// what a host stored (chat.db beside its chat.json), in chat.json's shape: { channel: [msgs], '!key': value }
const stored = (df) => {
  const s = openStore(df.replace(/\.json$/, '.db'), (e) => e);
  s.close();
  return s.data;
};
const { mungeOpus, QUALITY, micRate, struggling, qualityOf, qualityText, lossOf, statsOf, cut, backoff } = require('../renderer/sdp.ts');
const { profileOf, NAME_COLORS, NAME_FONTS } = require('../shared/rules.ts');
// a body that starts the way its extension says (rules.js audioOk), in place
const audio = (b, ext = 'flac') => {
  b.set(Buffer.from({ flac: 'fLaC', mp3: '\xff\xfb\x90\x64', wav: 'RIFF\0\0\0\0WAVE' }[ext], 'latin1'), 0);
  return b;
};

const PORT = 17777 + (Number(process.env.PF_PORT_OFFSET) || 0); // PF_PORT_OFFSET: parallel runs
const dataFile = path.join(fs.mkdtempSync(path.join(os.tmpdir(), 'ping-floyd-')), 'chat.json');
// every host a test starts is closed after it: one failed test left PORT bound and failed every later one (EADDRINUSE)
const running = new Set();
function startHost(opts) {
  const h = hostJs.startHost(opts),
    close = h.close;
  running.add(h);
  h.close = () => {
    running.delete(h);
    return close();
  };
  return h;
}
test.afterEach(() => Promise.all([...running].map((h) => h.close())));

// Opens a client and returns { ws, next(type) } where next resolves with the next message of that type.
function client(opts) {
  // opts: ws's own, e.g. localAddress
  const ws = new WebSocket(`ws://127.0.0.1:${PORT}`, opts);
  ws.on('error', () => {}); // the host may cut us off on purpose
  const inbox = [];
  const waiters = [];
  ws.on('message', (raw) => {
    const msg = JSON.parse(raw);
    const i = waiters.findIndex((w) => w.t === msg.t);
    if (i >= 0) waiters.splice(i, 1)[0].res(msg);
    else inbox.push(msg);
  });
  const next = (t) => {
    const i = inbox.findIndex((m) => m.t === t);
    if (i >= 0) return Promise.resolve(inbox.splice(i, 1)[0]);
    return new Promise((res) => waiters.push({ t, res }));
  };
  const opened = new Promise((res, rej) => {
    ws.once('open', res);
    ws.once('error', (e) => rej(new Error(`connect: ${e.message}`)));
  }); // a failed connect fails the test, not hangs it
  opened.catch(() => {}); // (thrown by join)
  const join = async (name, password, more) => {
    await opened;
    ws.send(JSON.stringify({ t: 'join', name, password, ...more }));
  };
  return { ws, next, join, inbox, send: (m) => ws.send(JSON.stringify(m)) };
}
// the next notice matching re (others are skipped)
const noticeLike = async (c, re) => {
  let text;
  do text = (await c.next('notice')).text;
  while (!re.test(text));
  return text;
};

test('scheduled jams (rules.js eventChange): add (going), validated; Going by name; delete by its maker or an admin; capped; a day past is dropped', () => {
  const { eventChange, eventsNow, EVENTS } = require('../shared/rules.ts');
  const now = 1.8e12,
    at = now + 3600e3,
    ann = { name: 'ann', byKey: 'k-ann' },
    bob = { name: 'bob' },
    opts = { voices: ['lounge'], now };
  const add = (events, msg, me = ann, o = opts) => eventChange(events, { do: 'add', title: 'Jam', when: at, ...msg }, me, o);
  const one = add([], { title: '  Thursday \n jam ', voice: 'lounge' }).events;
  assert.deepEqual(
    one.map(({ id, ...e }) => e),
    [{ title: 'Thursday jam', when: at, voice: 'lounge', by: 'ann', byKey: 'k-ann', going: ['ann'] }]
  );
  assert.match(one[0].id, /^[0-9a-f]{8}$/);
  assert.equal(add([], { voice: 'nope' }).events[0].voice, undefined); // not one of the room's voice channels: none
  for (const bad of [{ title: '' }, { title: '   ' }, { title: 5 }, { when: 'x' }, { when: now - 120e3 }, { when: now + EVENTS.AHEAD_MS + 1 }, { when: null }])
    assert.ok(add([], bad).error, JSON.stringify(bad));
  assert.equal(add([], { title: 'x'.repeat(200) }).events[0].title.length, EVENTS.TITLE);
  assert.equal(add([], { title: 'Jam\u202e nim 01\u0007 ' }).events[0].title, 'Jam  nim 01'); // no bidi override or control character (plain)
  const full = Array.from({ length: EVENTS.MAX }, (_, i) => ({ ...one[0], id: `e${i}` }));
  assert.match(add(full, {}).error, /holds 20/);
  const id = one[0].id;
  const going = eventChange(one, { do: 'rsvp', id, going: true }, bob, opts).events;
  assert.deepEqual(going[0].going, ['ann', 'bob']);
  assert.deepEqual(eventChange(going, { do: 'rsvp', id, going: true }, bob, opts).events[0].going, ['ann', 'bob']); // once each
  assert.deepEqual(eventChange(going, { do: 'rsvp', id, going: false }, ann, opts).events[0].going, ['bob']);
  assert.ok(eventChange(going, { do: 'rsvp', id, going: 'yes' }, bob, opts).error);
  assert.match(eventChange(one, { do: 'rsvp', id: 'gone', going: true }, bob, opts).error, /gone/);
  assert.match(eventChange(one, { do: 'delete', id }, bob, opts).error, /Only whoever made it/);
  assert.match(eventChange(one, { do: 'delete', id }, { name: 'ann' }, opts).error, /Only whoever made it/); // the name alone isn't her key
  for (const me of [ann, { name: 'x', byKeys: ['k-ann'] }]) assert.deepEqual(eventChange(one, { do: 'delete', id }, me, opts).events, []);
  assert.deepEqual(eventChange(one, { do: 'delete', id }, bob, { ...opts, admin: true }).events, []);
  const keyless = add([], {}, bob).events;
  assert.deepEqual(eventChange(keyless, { do: 'delete', id: keyless[0].id }, { name: 'bob' }, opts).events, []); // no key: by name
  assert.match(eventChange(one, { do: 'rename', id }, ann, opts).error, /Unknown/);
  // a day past its time it's dropped; the list stays sorted by time
  assert.deepEqual(eventsNow([{ when: now - 864e5 - 1 }, { when: now - 3600e3 }, null, 'x'], now), [{ when: now - 3600e3 }]);
  assert.deepEqual(
    add(one, { title: 'Sooner', when: now + 60e3 }).events.map((e) => e.title),
    ['Sooner', 'Thursday jam']
  );
});

test("host: scheduled jams go to everyone, come in a welcome, survive a restart; a friend can't delete another's, the host can; never a byKey (#401)", async () => {
  const df = path.join(fs.mkdtempSync(path.join(os.tmpdir(), 'ping-floyd-')), 'chat.json');
  let host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile: df });
  await host.ready;
  const a = client(),
    b = client(),
    raw = []; // everything any client gets
  for (const x of [a, b]) x.ws.on('message', (r) => raw.push(String(r)));
  await a.join('alice', 'pw');
  await a.next('welcome');
  assert.deepEqual((await a.next('events')).events, []); // its own message after the welcome
  await b.join('bob', 'pw', { ownerKey: 'bob-install-key-0123456789' });
  a.send({ t: 'admin', do: 'unadmin', id: (await b.next('welcome')).id }); // b: a friend, not admin (127.0.0.2 isn't on a Mac's loopback)
  await b.next('events');
  await noticeLike(b, /no longer an admin/);
  b.send({ t: 'event', do: 'add', title: 'Jam', when: Date.now() + 3600e3, voice: 'lounge' });
  const got = await a.next('events'),
    [ev] = got.events;
  assert.deepEqual([ev.title, ev.voice, ev.by, ev.going, got.mine], ['Jam', 'lounge', 'bob', ['bob'], []]);
  assert.deepEqual((await b.next('events')).mine, [ev.id]); // the sender's own list too: theirs
  a.send({ t: 'event', do: 'rsvp', id: ev.id, going: true });
  assert.deepEqual((await b.next('events')).events, (await a.next('events')).events);
  a.send({ t: 'event', do: 'add', title: 'Mine', when: Date.now() + 7200e3 });
  const mine = (await b.next('events')).events.find((e) => e.title === 'Mine');
  b.send({ t: 'event', do: 'delete', id: mine.id });
  assert.match((await b.next('notice')).text, /Only whoever made it/);
  b.send({ t: 'event', do: 'add', title: '' });
  assert.equal((await b.next('notice')).text, 'Give the jam a title.');
  b.send({ t: 'event', do: 'add', title: 'Gone', when: Date.now() + 9000e3 });
  const gone = (await b.next('events')).events.find((e) => e.title === 'Gone');
  b.send({ t: 'event', do: 'delete', id: gone.id }); // its maker deletes it (a friend, by ownerKey)
  assert.ok(!(await b.next('events')).events.some((e) => e.id === gone.id));
  a.send({ t: 'event', do: 'delete', id: mine.id }); // alice is the host: admin
  assert.deepEqual(
    (await b.next('events')).events.map((e) => [e.title, e.going]),
    [['Jam', ['bob', 'alice']]]
  );
  a.ws.close();
  b.ws.close();
  await host.close();
  assert.equal(stored(df)['!events'][0].byKey?.length, 64); // kept on the host
  host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile: df });
  await host.ready;
  const c = client();
  c.ws.on('message', (r) => raw.push(String(r)));
  await c.join('carol', 'pw', { ownerKey: 'bob-install-key-0123456789' }); // bob's install, renamed
  const wc = await c.next('welcome'),
    ec = await c.next('events');
  assert.deepEqual([ec.events.map((e) => e.title), ec.mine.length, wc.channels], [['Jam'], 1, ['general', 'random']]); // not a channel
  assert.ok(raw.length > 10 && !raw.some((r) => r.includes('byKey')), 'no byKey reaches a client');
  c.ws.close();
  await host.close();
});

test("other rooms' rail dot: a channel newer than seen there, not one set to Nothing; none for a room new to this device or junk", () => {
  const { roomUnread } = require('../renderer/alerts.ts');
  const lv = (c) => (c === 'quiet' ? 'none' : 'mentions');
  assert.equal(roomUnread({ general: 200 }, { general: 100 }, lv), true);
  assert.equal(roomUnread({ general: 100, random: 50 }, { general: 100, random: 50 }, lv), false);
  // #744: the red count, only for channels still unread here and not set to Nothing
  const { roomMentions } = require('../renderer/alerts.ts');
  const lvn = (c) => (c === 'quiet' ? 'none' : 'mentions');
  assert.equal(roomMentions({ general: 2, random: 1, quiet: 4 }, { general: 200, random: 50, quiet: 300 }, { general: 100, random: 50 }, lvn), 2);
  assert.equal(roomMentions(undefined, { general: 200 }, {}, lvn), 0);
  assert.equal(roomMentions({ general: 2 }, { general: 200 }, null, lvn), 0);
  assert.equal(roomUnread({ general: 100, new: 5 }, { general: 100 }, lv), true); // a channel made since: all of it is new
  assert.equal(roomUnread({ quiet: 900 }, { quiet: 1 }, lv), false); // Nothing
  assert.equal(roomUnread({ general: 200 }, null, lv), false); // never opened here: nothing is new
  for (const junk of [null, undefined, 'x', 5, { general: 'x' }, { general: null }]) assert.equal(roomUnread(junk, { general: 1 }, lv), false, JSON.stringify(junk));
});

test('invite links: the room and password from the fragment, only a room name, the password ≤ 200; a link round-trips', () => {
  const { inviteOf, inviteLink } = require('../renderer/invite.ts');
  assert.deepEqual(inviteOf('#join=Band&pw=s3cret'), { address: 'band', password: 's3cret' });
  assert.deepEqual(inviteOf('https://ping.shittydev.com/#join=band-2&pw=a%20b%26c%3D'), { address: 'band-2', password: 'a b&c=' }); // a whole pasted link
  assert.deepEqual(inviteOf('#join=band'), { address: 'band', password: '' });
  for (const bad of [
    '',
    '#',
    '#pw=x',
    '#join=',
    '#join=10.0.0.1',
    '#join=a:7777',
    '#join=../x',
    '#join=a%2Fb',
    `#join=${'a'.repeat(41)}`,
    `#join=a&pw=${'x'.repeat(201)}`,
    null,
    undefined,
    `#join=a&pw=${'x'.repeat(1000)}`
  ])
    assert.equal(inviteOf(bad), null, String(bad));
  for (const pw of ['plain', 'a b+c&d=e#f%g', 'ünï 🎸', '']) assert.deepEqual(inviteOf(inviteLink('https://ping.shittydev.com', 'band', pw)), { address: 'band', password: pw });
  assert.equal(inviteLink('https://ping.shittydev.com', 'band', 'x y'), 'https://ping.shittydev.com/#join=band&pw=x+y');
  for (const pasted of ['Join us: https://ping.shittydev.com/#join=band&pw=x+y see you', 'https://ping.shittydev.com/#join=band&pw=x+y \n'])
    assert.deepEqual(inviteOf(pasted), { address: 'band', password: 'x y' }); // text after the link isn't the password
});

test('the Host port: 7777, shifted by PF_PORT_OFFSET only for a test copy (main.js reads the env only then)', () => {
  assert.strictEqual(hostJs.hostPort(false), 7777); // a real app: main passes TEST_COPY && …, false
  assert.strictEqual(hostJs.hostPort(undefined), 7777);
  assert.strictEqual(hostJs.hostPort('0'), 7777);
  assert.strictEqual(hostJs.hostPort('2100'), 9877);
  for (const junk of ['', '-5', '1e3', '99999', '20 ', 'x']) assert.strictEqual(hostJs.hostPort(junk), 7777, junk);
  assert.match(fs.readFileSync(path.join(__dirname, '../desktop/main.ts'), 'utf8'), /^const PORT = hostPort\(TEST_COPY && process\.env\.PF_PORT_OFFSET\);/m);
});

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
  assert.deepEqual(
    [(await b.next('chat')).msg].map((m) => [m.image, m.w, m.h]),
    [['data:image/jpeg;base64,/9j/', 10, 20]]
  );
  assert.equal((await b.next('chat')).msg.image, undefined);

  a.ws.close();
  b.ws.close();
  await host.close();

  // history survives a host restart
  host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile });
  await host.ready;
  const c = client();
  await c.join('carol', 'pw');
  const wc = await c.next('welcome');
  assert.deepEqual(
    wc.history.general.map((m) => m.text),
    ['hello']
  );
  assert.deepEqual(
    wc.history.random.map((m) => m.text),
    ['pic', 'bad']
  );
  // only the newest 20 pictures keep their preview; older ones keep their text
  for (let i = 0; i < 21; i++) c.send({ t: 'chat', channel: 'general', text: `p${i}`, image: 'data:image/jpeg;base64,/9j/' });
  for (let i = 0; i < 21; i++) await c.next('chat');
  const d = client();
  await d.join('dave', 'pw');
  const pics = (await d.next('welcome')).history.general.filter((m) => m.text.startsWith('p'));
  assert.deepEqual(
    pics.map((m) => !!m.image),
    [false, ...Array(20).fill(true)]
  );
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
  do roster = (await a.next('members')).members;
  while (roster.length < 2);
  assert.deepEqual(
    roster.map((m) => m.admin),
    [true, true]
  ); // both from this machine in a test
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
  const said = async (c, re) => {
    let t;
    do t = (await c.next('notice')).text;
    while (!re.test(t));
    return t;
  }; // skips other notices
  const voiceOf = async (id) => {
    let r;
    do r = (await a.next('members')).members;
    while (!r.find((m) => m.id === id));
    return r.find((m) => m.id === id).voice;
  };
  await voiceOf(wb.id);
  b.send({ t: 'voice', joined: true }); // an older app: the first channel
  assert.equal(await voiceOf(wb.id), 'lounge');
  b.send({ t: 'voice', joined: true, channel: 'nope' }); // not a channel: ignored (no roster), so the next one shows
  b.send({ t: 'voice', joined: false });
  const left = await a.next('members'); // gone: a hangs up at once, even on a ghost (a Leave while reconnecting)
  assert.deepEqual([left.members.find((m) => m.id === wb.id).voice, left.gone], [false, wb.id]);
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
  do n = (await a.next('voiceChannels')).voiceChannels.length;
  while (n < 10);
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

test('fields that throw on String() are read as no text (rules.js str), before and after joining, and the host goes on', async () => {
  const host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile });
  await host.ready;
  const bad = client();
  await bad.join('mallory', { toString: 1 }); // String() of it throws: an uncaught throw took the app down
  assert.equal((await bad.next('error')).msg, 'Wrong password'); // refused, not dropped unanswered
  const ok = client();
  await ok.join('alice', 'pw');
  assert.equal((await ok.next('welcome')).t, 'welcome');
  ok.send({ t: 'chat', channel: 'general', text: 'quote', reply: { id: 1, name: { toString: 1 }, text: { toString: 1 } } }); // posted, its quote empty
  ok.send({ t: 'chat', channel: 'general', text: 'still here' });
  const quote = (await ok.next('chat')).msg;
  assert.deepEqual([quote.text, quote.reply], ['quote', { id: 1, name: '', text: '' }]);
  assert.equal((await ok.next('chat')).msg.text, 'still here');
  ok.ws.close();
  bad.ws.close();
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

// Joins from a made-up remote address: host.ts reads req.socket.remoteAddress, which Node takes from _getpeername. A
// server-side socket (it has .server) gets `peer` while it is set; the client's own sockets are left alone.
const net = require('net');
let peer = null;
const realPeer = net.Socket.prototype._getpeername;
net.Socket.prototype._getpeername = function () {
  const p = realPeer.call(this);
  return this.server && peer ? { ...p, address: peer } : p;
};
async function from(address, name, password) {
  // a client whose socket the host sees as `address`; resolves when it's in or refused
  peer = address;
  const c = client();
  await c.join(name, password);
  peer = null; // read at 'connection', which comes before the client's open
  return c;
}
const answer = (c) => Promise.race([c.next('welcome'), c.next('error')]);

test('lockout addresses (rules.js lockoutKey): a global IPv6 /64 is one; ::ffff: IPv4 and other IPv6 are per address', () => {
  const { lockoutKey } = require('../shared/rules.ts');
  assert.equal(lockoutKey('2001:db8:1:2::a'), lockoutKey('2001:db8:1:2:ffff::b'));
  assert.notEqual(lockoutKey('2001:db8:1:2::a'), lockoutKey('2001:db8:1:3::a'));
  assert.equal(lockoutKey('::ffff:1.2.3.4'), '1.2.3.4');
  assert.notEqual(lockoutKey('::ffff:1.2.3.4'), lockoutKey('::ffff:1.2.3.5'));
  assert.notEqual(lockoutKey('fd7a:115c:a1e0::1'), lockoutKey('fd7a:115c:a1e0::2'));
  assert.equal(lockoutKey('::ffff:127.0.0.1'), '127.0.0.1'); // still the host's own app (LOOPBACK)
  assert.equal(lockoutKey(undefined), 'undefined'); // a socket already gone: never a throw in the relay
});

test('the hosted lockout covers an IPv6 /64, not every IPv4 or Tailscale address', async () => {
  const host = startHost({ host: '127.0.0.1', port: PORT, password: 'right', dataFile });
  await host.ready;
  const lockOut = async (address) => {
    for (let i = 0; i < 5; i++) assert.equal((await answer(await from(address, 'guess', `wrong${i}`))).msg, 'Wrong password');
  };
  await lockOut('2001:db8:1:2::a');
  assert.match((await answer(await from('2001:db8:1:2::b', 'next door', 'right'))).msg, /Too many wrong passwords/, 'the same /64 is locked out');
  await lockOut('::ffff:1.2.3.4');
  assert.equal((await answer(await from('::ffff:1.2.3.5', 'friend', 'right'))).t, 'welcome', 'another IPv4 address is not');
  await lockOut('fd7a:115c:a1e0::1');
  assert.equal((await answer(await from('fd7a:115c:a1e0::2', 'tailnet friend', 'right'))).t, 'welcome', 'another Tailscale address is not');
  assert.equal((await answer(await from('2001:db8:1:3::a', 'next /64', 'right'))).t, 'welcome', 'nor another /64');
  await host.close();
});

test("one address holds at most 16 sockets that haven't joined (#574); a join still works once one goes", async () => {
  const host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile });
  await host.ready;
  const mine = [];
  try {
    peer = '203.0.113.9';
    const waiting = Array.from({ length: 16 }, () => client());
    mine.push(...waiting);
    await Promise.all(waiting.map((c) => new Promise((r) => c.ws.once('open', r))));
    const extra = client();
    mine.push(extra);
    assert.ok(await new Promise((r) => (extra.ws.once('close', () => r(true)), setTimeout(r, 2000, false))), 'the 17th is cut off at once');
    assert.ok(waiting.every((c) => c.ws.readyState === 1));
    peer = '203.0.113.10';
    const other = client(); // another address is not affected
    mine.push(other);
    await new Promise((r) => other.ws.once('open', r));
    peer = null;
    await waiting[0].join('first', 'pw'); // a joined socket stops counting: a slot is free
    assert.equal((await answer(waiting[0])).t, 'welcome');
    assert.equal((await answer(await from('203.0.113.9', 'friend', 'pw'))).t, 'welcome');
  } finally {
    peer = null;
    mine.forEach((c) => c.ws.terminate()); // the host's close waits for sockets that never joined
  }
  await host.close();
});

test("Delete room (#772) on a hosted room: only the host's own app; then everyone is out and it starts over empty, after a restart too", async () => {
  const df = path.join(fs.mkdtempSync(path.join(os.tmpdir(), 'ping-floyd-')), 'chat.json');
  let host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile: df });
  await host.ready;
  const own = client(); // the host's own app: loopback, admin
  await own.join('host', 'pw');
  await own.next('welcome');
  const friend = await from('2001:db8:9:9::1', 'friend', 'pw');
  const { id } = await friend.next('welcome');
  own.send({ t: 'admin', do: 'admin', id }); // an admin, but not the host
  own.send({ t: 'board', do: 'add', name: 'boom', url: 'https://www.myinstants.com/media/sounds/boom.mp3' });
  assert.equal((await friend.next('board')).sounds.length, 1);
  own.send({ t: 'chat', channel: 'general', text: 'keep?' });
  await friend.next('chat');
  friend.send({ t: 'admin', do: 'deleteroom' });
  let said;
  do said = (await friend.next('notice')).text;
  while (/admin/.test(said)); // "friend is now an admin." first
  assert.equal(said, 'Only the host can delete a hosted room.');
  own.send({ t: 'admin', do: 'deleteroom' });
  for (const c of [own, friend]) assert.deepEqual(await c.next('error'), { t: 'error', msg: 'host deleted the room.', code: 'deleted' });
  await host.close();
  host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile: df }); // the app closed and opened again
  await host.ready;
  const back = client();
  await back.join('host', 'pw');
  const w = await back.next('welcome');
  assert.deepEqual([w.history.general, w.board, w.channels], [[], [], ['general', 'random']]);
  assert.deepEqual([stored(df).general, stored(df)['!board']], [[], []]);
  back.ws.close();
  await host.close();
});

test("a hosted ban covers the banned member's IPv6 /64, and lasts after a restart until unban", async () => {
  const df = path.join(fs.mkdtempSync(path.join(os.tmpdir(), 'ping-floyd-')), 'chat.json');
  let host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile: df });
  await host.ready;
  const admin = client(); // the host's own app: loopback, admin
  await admin.join('host', 'pw');
  await admin.next('welcome');
  const bad = await from('2001:db8:5:6::1', 'mallory', 'pw');
  const { id } = await bad.next('welcome');
  admin.send({ t: 'admin', do: 'ban', id });
  assert.match((await bad.next('error')).msg, /removed you/);
  assert.equal((await answer(await from('2001:db8:5:6::99', 'mallory2', 'pw'))).msg, 'You are banned from this room.');
  assert.equal((await answer(await from('2001:db8:5:7::1', 'someone else', 'pw'))).t, 'welcome');
  admin.ws.close();
  await host.close();
  host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile: df }); // the app closed and opened again
  await host.ready;
  assert.equal((await answer(await from('2001:db8:5:6::2', 'mallory3', 'pw'))).msg, 'You are banned from this room.');
  const again = client();
  await again.join('host', 'pw');
  await again.next('welcome');
  again.send({ t: 'admin', do: 'unban' });
  assert.match((await again.next('notice')).text, /can join again/);
  assert.equal((await answer(await from('2001:db8:5:6::3', 'mallory4', 'pw'))).t, 'welcome');
  assert.deepEqual(stored(df)['!bans'], []);
  await host.close();
});

test('an unreadable history file is kept aside, not overwritten', async () => {
  const file = path.join(fs.mkdtempSync(path.join(os.tmpdir(), 'ping-floyd-')), 'chat.json');
  fs.writeFileSync(file, '{"general":[{"text":"half-writ'); // what a crash mid-write used to leave
  const host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile: file });
  await host.ready;
  const bad = fs.readdirSync(path.dirname(file)).filter((f) => f.startsWith('chat.json.bad-'));
  assert.equal(bad.length, 1);
  assert.equal(fs.readFileSync(path.join(path.dirname(file), bad[0]), 'utf8'), '{"general":[{"text":"half-writ');
  const c = client();
  await c.join('a', 'pw');
  assert.deepEqual((await c.next('welcome')).history.general, []);
  c.send({ t: 'chat', channel: 'general', text: 'after' });
  await c.next('chat');
  c.ws.close();
  await host.close(); // saves are async; close writes what's left
  assert.equal(stored(file).general[0].text, 'after');
});

test('mungeOpus adds stereo, cbr + 10 ms params to every opus fmtp line, idempotently', () => {
  const sdp = [
    'm=audio 9 UDP/TLS/RTP/SAVPF 111 63',
    'a=rtpmap:111 opus/48000/2',
    'a=fmtp:111 minptime=10;useinbandfec=1',
    'a=rtpmap:63 red/48000/2',
    'a=fmtp:63 111/111',
    'm=audio 9 UDP/TLS/RTP/SAVPF 111',
    'a=rtpmap:111 opus/48000/2',
    'a=fmtp:111 minptime=10;useinbandfec=1;cbr=0',
    'a=ptime:20',
    ''
  ].join('\r\n');
  const once = mungeOpus(sdp);
  // cbr=1: a constant rate (the owner: no auto adjusting), also over a remote's own cbr=0
  assert.match(once, /a=fmtp:111 minptime=10;useinbandfec=1;stereo=1;sprop-stereo=1;maxaveragebitrate=510000;cbr=1\r\na=ptime:10\r\n/);
  assert.match(once, /a=fmtp:111 minptime=10;useinbandfec=1;cbr=1;stereo=1;sprop-stereo=1;maxaveragebitrate=510000\r\na=ptime:10\r\n/);
  // both audio sections (mic + shared audio) get the same params, or bundled negotiation fails
  assert.equal(
    once
      .match(/a=fmtp:111 [^\r]*/g)
      .map((l) => l.split(';').sort().join())
      .filter((l, i, a) => l === a[0]).length,
    2
  );
  assert.equal(once.match(/a=ptime/g).length, 2);
  assert.match(once, /a=fmtp:63 111\/111\r\n/);
  assert.equal(mungeOpus(once), once);
  assert.equal(mungeOpus('v=0\r\n'), 'v=0\r\n');
});

test('audio quality: the rates per choice, and "losing packets" only when sustained', () => {
  assert.deepEqual(Object.keys(QUALITY), ['max', 'high', 'saver']); // the first is the default's order in the pickers
  // the voice track: quality × music on it × Max everything; the instrument track: the quality's instrument rate
  const rates = Object.keys(QUALITY).map((q) => [micRate(q, false, false), micRate(q, true, false), micRate(q, false, true), micRate(q, true, true), QUALITY[q].instrument]);
  assert.deepEqual(rates, [
    [128000, 510000, 510000, 510000, 510000],
    [96000, 320000, 320000, 320000, 320000],
    [64000, 128000, 128000, 128000, 128000]
  ]);
  const ok = { lost: 0.02 },
    lossy = { lost: 0.1 };
  assert.equal(struggling([lossy, lossy, lossy, lossy]), false); // not yet 10 s
  assert.equal(struggling([ok, lossy, lossy, lossy, lossy, lossy]), true);
  assert.equal(struggling([lossy, lossy, lossy, lossy, ok]), false); // a good poll ends it
  // a friend's connection bars: the worst of delay, loss and jitter
  const good = { ms: 45, loss: 0.004, jitter: 3 };
  assert.deepEqual(
    [good, { ...good, ms: 90 }, { ...good, loss: 0.02 }, { ...good, jitter: 12 }, { ...good, ms: 200 }, { ...good, loss: 0.08 }, { ...good, jitter: 40 }].map(qualityOf),
    [3, 2, 2, 2, 1, 1, 1]
  );
  assert.equal(qualityText(good), '45 ms · 0.4% loss · 3 ms jitter');
  // loss over the window: the change in the totals, not the totals; none expected (first poll) or fewer lost reads 0
  assert.equal(lossOf({ lost: 100, got: 5000 }, { lost: 102, got: 5098 }), 0.02);
  assert.equal(lossOf({ lost: 3, got: 10 }, { lost: 3, got: 10 }), 0);
  assert.equal(lossOf({ lost: 5, got: 10 }, { lost: 4, got: 110 }), 0);
});

test('voice stats (#747): the nominated pair, Direct or Relayed, the voice inbound, and the tooltip parts', () => {
  const report = (local, remote, more = []) =>
    new Map(
      [
        { id: 'p0', type: 'candidate-pair', nominated: false, currentRoundTripTime: 0.5, localCandidateId: 'l', remoteCandidateId: 'r' },
        { id: 'p1', type: 'candidate-pair', nominated: true, currentRoundTripTime: 0.04, availableOutgoingBitrate: 900000, localCandidateId: 'l', remoteCandidateId: 'r' },
        { id: 'l', type: 'local-candidate', candidateType: local },
        { id: 'r', type: 'remote-candidate', candidateType: remote },
        { id: 'ri', type: 'remote-inbound-rtp', kind: 'audio', fractionLost: 0.03 },
        { id: 'i2', type: 'inbound-rtp', kind: 'audio', mid: '2' },
        { id: 'i0', type: 'inbound-rtp', kind: 'audio', mid: '0' },
        ...more
      ].map((r) => [r.id, r])
    );
  const s = statsOf(report('host', 'host'));
  assert.deepEqual([s.rtt, s.out, s.path, s.lost, s.mic.id], [0.04, 900000, 'Direct (host)', 0.03, 'i0']);
  assert.equal(statsOf(report('srflx', 'prflx')).path, 'Direct (srflx)');
  assert.equal(statsOf(report('host', 'prflx')).path, 'Direct (host)');
  assert.equal(statsOf(report('host', 'relay')).path, 'Relayed');
  assert.deepEqual(statsOf(new Map()), { rtt: null, out: null, path: null, lost: 0, mic: null }); // not connected yet
  // the transport's selected pair wins over a stale nominated one (a network change)
  const moved = report('host', 'host', [{ id: 't', type: 'transport', selectedCandidatePairId: 'p0' }]);
  assert.deepEqual([statsOf(moved).rtt, statsOf(moved).out], [0.5, null]);
  const q = { ms: 72, loss: 0, jitter: 3 };
  assert.equal(qualityText({ ...q, path: 'Direct (srflx)', half: 20, buffer: 42 }), 'Direct (srflx) · 72 ms (RTT/2 20 + buffer 42 + packet 10) · 0.0% loss · 3 ms jitter');
});

test('upload strain back-off (#747): up when the estimate falls short or the round trip climbs, down after 10 s calm', () => {
  const need = (lv) => 128000 + cut(510000, lv, 64000); // the voice and an instrument
  assert.deepEqual(
    [0, 1, 2, 3, 4].map((lv) => cut(510000, lv, 64000)),
    [510000, 255000, 127500, 64000, 64000]
  );
  const run = (b, polls) => polls.reduce((x, p) => backoff(x, { need, ...p }), b);
  const calm = { out: 2e6, rtt: 0.03 };
  assert.equal(run(undefined, [calm, calm]).level, 0);
  assert.equal(run(undefined, [calm, { out: 400000, rtt: 0.03 }]).level, 1); // fell under 0.8 × 638k
  // a call's start: the estimate starts low and climbs; not falling, so no back-off (cutting would hold it down)
  assert.equal(
    run(
      undefined,
      [300000, 350000, 420000, 500000].map((out) => ({ out, rtt: 0.03 }))
    ).level,
    0
  );
  assert.equal(run(undefined, [calm, { out: 2e6, rtt: 0.12 }]).level, 1); // 90 ms over its best: a queue
  assert.equal(run(undefined, [calm, ...Array(6).fill({ out: 2e6, rtt: 0.3 })]).level, 3); // capped
  const up = run(undefined, [calm, { out: 2e6, rtt: 0.2 }, { out: 2e6, rtt: 0.2 }]);
  assert.equal(up.level, 2);
  assert.equal(run(up, Array(4).fill(calm)).level, 2); // not yet 10 s
  assert.equal(run(up, Array(5).fill(calm)).level, 1);
  assert.equal(run(up, Array(10).fill(calm)).level, 0);
  // no estimate (an older browser): the round trip alone decides
  assert.equal(
    run(undefined, [
      { out: null, rtt: 0.03 },
      { out: null, rtt: 0.03 }
    ]).level,
    0
  );
  // a new, longer route (30 to 230 ms): its trip becomes the baseline (best creeps 5 ms a poll), back to none in ~80 s
  assert.equal(run(undefined, [calm, ...Array(40).fill({ out: 2e6, rtt: 0.23 })]).level, 0);
});

// main's PCM port, handed to the worklet as rtc.pcmInto does: chunks go to its onmessage
const pcmPort = (proc) => {
  const pcm = {
    close() {
      pcm.closed = true;
    }
  };
  proc.port.onmessage({ data: { pcm } });
  return pcm;
};

test('app-audio worklet waits for 20 ms, plays in order, refills after running dry, and drops backlog; float32 unclipped', () => {
  // run the worklet file with stand-ins for the AudioWorklet globals
  let Proc;
  const vm = require('vm');
  vm.runInNewContext(require('./classic')('app-audio.js'), {
    AudioWorkletProcessor: class {
      constructor() {
        this.port = {
          sent: [],
          postMessage(m, t) {
            this.sent.push(structuredClone(m, { transfer: t }));
          }
        };
      }
    },
    registerProcessor: (_name, cls) => {
      Proc = cls;
    },
    Int16Array,
    Float32Array
  });
  const p = new Proc(),
    pcm = pcmPort(p);
  let next = 0; // frame counter: left = n, right = -n, so order and channels are checkable
  const send = (frames) => {
    const chunk = new Int16Array(frames * 2);
    for (let i = 0; i < frames; i++) {
      chunk[i * 2] = next % 30000;
      chunk[i * 2 + 1] = -(next % 30000);
      next++;
    }
    pcm.onmessage({ data: new Uint8Array(chunk.buffer) });
  };
  const quantum = () => {
    const out = [new Float32Array(128), new Float32Array(128)];
    p.process([], [out]);
    return out;
  };

  send(480); // 10 ms: not enough to start
  assert.equal(quantum()[0][5], 0);
  send(480); // 20 ms queued: plays from the first frame
  const [l, r] = quantum();
  assert.equal(Math.round(l[5] * 32768), 5);
  assert.equal(Math.round(r[5] * 32768), -5);
  for (let i = 0; i < 6; i++) quantum(); // 896 of 960 frames played
  assert.equal(quantum()[0][0], 0); // only 64 left: ran dry, silent until 20 ms is queued again
  assert.deepEqual(p.port.sent, ['dry']); // the e2e counts these
  send(5000); // a stall's backlog (> 100 ms): drop to the newest 20 ms instead of staying late
  assert.equal(p.queued, 960);
  assert.equal(Math.round(quantum()[0][0] * 32768), (next - 960) % 30000);

  // pf-host's call bus: float32, played as is, past full scale (the mix's soft clip shapes it later)
  const f = new Proc({ processorOptions: { float: true } });
  const hot = new Float32Array(960 * 2).map((_, i) => (i % 2 ? -1.5 : 1.5));
  pcmPort(f).onmessage({ data: new Uint8Array(hot.buffer) });
  const out = [new Float32Array(128), new Float32Array(128)];
  f.process([], [out]);
  assert.deepEqual([out[0][5], out[1][5]], [1.5, -1.5]);
  p.port.onmessage({ data: 'close' }); // the strip went: main stops posting to it
  assert.ok(pcm.closed);
  assert.equal(p.process([], [[new Float32Array(128), new Float32Array(128)]]), false); // ended: collectable
});

test('app-audio worklet tracks ±0.1% clock drift for 2 minutes: no dropout, no skip, a continuous sine', () => {
  let Proc;
  require('vm').runInNewContext(require('./classic')('app-audio.js'), {
    AudioWorkletProcessor: class {
      constructor() {
        this.port = { postMessage() {} };
      }
    },
    registerProcessor: (_name, cls) => {
      Proc = cls;
    },
    Int16Array,
    Float32Array
  });
  for (const ratio of [1.001, 0.999]) {
    const p = new Proc(),
      port = pcmPort(p);
    const w = (2 * Math.PI * 440) / 48000 / ratio; // a 440 Hz sine at the sender's clock
    let sent = 0,
      started = false,
      last = null,
      worst = 0;
    const out = [new Float32Array(128), new Float32Array(128)];
    for (let q = 0; q < (120 * 48000) / 128; q++) {
      // 10 ms chunks (480 frames of the sender's clock) that have arrived by this quantum
      while (sent / (48000 * ratio) <= (q * 128) / 48000) {
        const pcm = new Int16Array(960);
        for (let i = 0; i < 480; i++) pcm[i * 2] = pcm[i * 2 + 1] = Math.round(16384 * Math.sin(w * (sent + i)));
        sent += 480;
        const q0 = p.queued;
        port.onmessage({ data: new Uint8Array(pcm.buffer) });
        assert.equal(p.queued, q0 + 480, `${ratio}: backlog dropped at ${q} quanta`);
      }
      out[0].fill(0);
      p.process([], [out]);
      if (p.playing) started = true;
      else assert.ok(!started, `${ratio}: ran dry at ${((q * 128) / 48000).toFixed(1)} s`);
      if (!started) continue;
      for (const v of out[0]) {
        if (last !== null) worst = Math.max(worst, Math.abs(v - last));
        last = v;
      }
    }
    // a sine step is at most 0.5·w, plus 0.2% steering; a skip or silence would be far bigger
    assert.ok(worst < 0.5 * w * 1.002 + 2 / 32768, `${ratio}: jump of ${worst}`);
    assert.ok(Math.abs(p.level - 960) < 240, `${ratio}: buffer near 20 ms (${p.level})`);
  }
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
  assert.ok(wa.id > 7, "member ids start after the stored ones, so nobody owns an older visit's messages");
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
  b.send({ t: 'react', channel: 'general', id: one.id, emoji: '💩' }); // any one emoji
  assert.deepEqual((await update()).reactions, { '👍': ['alice'], '💩': ['bob'] });
  b.send({ t: 'react', channel: 'general', id: one.id, emoji: '💩' });
  await update();
  b.send({ t: 'react', channel: 'general', id: one.id, emoji: 'lol' });
  assert.equal((await b.next('notice')).text, 'Unknown reaction.');

  b.send({ t: 'edit', channel: 'general', id: one.id, text: 'hijack' });
  assert.match((await b.next('notice')).text, /only edit your own/);
  a.send({ t: 'edit', channel: 'general', id: one.id, text: 'one!' });
  assert.deepEqual(
    [await update()].map((m) => [m.text, m.edited, m.reactions['👍']]),
    [['one!', true, ['alice']]]
  );
  a.send({ t: 'edit', channel: 'general', id: 999, text: 'nope' });
  assert.equal((await a.next('notice')).text, 'That message is gone.');
  a.send({ t: 'react', channel: 'general', id: undefined, emoji: '👍' }); // the old message has no id: ignored

  b.send({ t: 'pin', channel: 'general', id: one.id, pinned: true });
  assert.equal((await update()).pinned, true);
  b.send({ t: 'pins', channel: 'general' });
  assert.deepEqual(
    (await b.next('pins')).msgs.map((m) => m.text),
    ['one!']
  );

  a.send({ t: 'delete', channel: 'general', id: reply.id }); // bob's, and alice is admin here (loopback)
  assert.deepEqual(await update(), { id: reply.id, channel: 'general', deleted: true });
  a.send({ t: 'react', channel: 'general', id: reply.id, emoji: '👍' });
  assert.equal((await a.next('notice')).text, 'That message is gone.');
  a.ws.close();
  b.ws.close();
  await host.close();

  host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile: df });
  await host.ready;
  const c = client();
  await c.join('carol', 'pw');
  const wc = await c.next('welcome');
  assert.deepEqual(
    wc.history.general.map((m) => [m.id, m.text, !!m.pinned]),
    [
      [undefined, 'before ids', false],
      [1, 'one!', true],
      [3, 'junk reply', false]
    ]
  );
  c.send({ t: 'chat', channel: 'general', text: 'after restart' });
  assert.equal((await c.next('chat')).msg.id, 4); // ids carry on, the deleted one's included
  c.send({ t: 'edit', channel: 'general', id: 1, text: 'mine now?' }); // an earlier visit's message
  assert.match((await c.next('notice')).text, /only edit your own/);
  c.ws.close();
  await host.close();
});

test('own messages by install key: the same ownerKey edits and deletes after a reconnect and a host restart; the key hash never reaches clients', async () => {
  const df = path.join(fs.mkdtempSync(path.join(os.tmpdir(), 'ping-floyd-')), 'chat.json');
  const K1 = 'alice-install-key-0123456789',
    hash = require('crypto').createHash('sha256').update(K1).digest('hex');
  let host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile: df });
  await host.ready;
  const raw = []; // everything any client gets
  const join = async (name, more) => {
    const c = client();
    c.ws.on('message', (r) => raw.push(String(r)));
    await c.join(name, 'pw', more);
    return [c, await c.next('welcome')];
  };
  const [h] = await join('host'); // stays an admin: it takes everyone else's (all on this machine)
  const friend = async (name, more) => {
    const [c, w] = await join(name, more);
    h.send({ t: 'admin', do: 'unadmin', id: w.id });
    await noticeLike(c, /no longer an admin/);
    return [c, w];
  };
  const [a] = await friend('alice', { ownerKey: K1 });
  a.send({ t: 'chat', channel: 'general', text: 'typo', byKey: 'f'.repeat(64) }); // a byKey of its own is ignored
  const one = (await a.next('chat')).msg;
  a.send({ t: 'chat', channel: 'general', text: 'two' });
  const two = (await a.next('chat')).msg;
  h.send({ t: 'jam', do: 'new', name: 'Song' }); // the host's (no ownerKey): a jam item carries its maker's byKey
  const song = (await a.next('jamSong')).song.id;
  a.send({ t: 'chat', channel: `jam:${song}`, text: 'in the song' });
  const three = (await a.next('chat')).msg;
  const [o] = await friend('olda'); // no ownerKey (an older app): its message is its visit's only, as before
  o.send({ t: 'chat', channel: 'general', text: 'old style' });
  const old = (await o.next('chat')).msg;
  o.send({ t: 'edit', channel: 'general', id: old.id, text: 'old style!' });
  assert.equal((await o.next('update')).msg.text, 'old style!');
  a.ws.close();
  o.ws.close();
  h.ws.close();
  await host.close();
  assert.equal(stored(df).general.find((m) => m.id === one.id).byKey, hash, 'kept on the host');

  host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile: df });
  await host.ready;
  const [h2] = await join('host');
  const friend2 = async (name, more) => {
    const [c, w] = await join(name, more);
    h2.send({ t: 'admin', do: 'unadmin', id: w.id });
    await noticeLike(c, /no longer an admin/);
    return [c, w];
  };
  const [a2, w2] = await friend2('alice', { ownerKey: K1 });
  assert.ok(w2.id !== one.from, 'a new id');
  assert.deepEqual(w2.mine, [one.id, two.id]);
  const [m, wm] = await friend2('mallory', { ownerKey: 'mallory-install-key-0123456' });
  assert.deepEqual(wm.mine, []);
  m.send({ t: 'edit', channel: 'general', id: one.id, text: 'hijack', from: w2.id, byKey: hash }); // forged fields are ignored
  assert.match((await m.next('notice')).text, /only edit your own/);
  m.send({ t: 'delete', channel: 'general', id: one.id });
  assert.match((await m.next('notice')).text, /only delete your own/);
  const [f] = await friend2('forger', { ownerKey: hash }); // the hash as a key: hashed again, not hers
  f.send({ t: 'edit', channel: 'general', id: one.id, text: 'hijack' });
  assert.match((await f.next('notice')).text, /only edit your own/);
  const [o2, wo] = await friend2('olda'); // the older app's message: a new visit can't, as before
  assert.deepEqual(wo.mine, []);
  o2.send({ t: 'edit', channel: 'general', id: old.id, text: 'again' });
  assert.match((await o2.next('notice')).text, /only edit your own/);

  a2.send({ t: 'edit', channel: 'general', id: one.id, text: 'fixed' });
  assert.deepEqual(
    [(await a2.next('update')).msg].map((x) => [x.text, x.edited]),
    [['fixed', true]]
  );
  a2.send({ t: 'pin', channel: 'general', id: one.id, pinned: true });
  await a2.next('update');
  a2.send({ t: 'pins', channel: 'general' });
  assert.deepEqual(
    (await a2.next('pins')).msgs.map((x) => x.text),
    ['fixed']
  );
  a2.send({ t: 'jam', do: 'open', song });
  assert.deepEqual((await a2.next('jamChat')).mine, [three.id]);
  m.send({ t: 'jam', do: 'open', song });
  assert.deepEqual((await m.next('jamChat')).mine, []);
  a2.send({ t: 'delete', channel: 'general', id: two.id });
  assert.equal((await a2.next('update')).msg.deleted, true);
  assert.ok(raw.length > 20 && raw.every((r) => !r.includes(hash)), 'no client ever gets the hash');
  for (const c of [a2, m, f, o2, h2]) c.ws.close();
  await host.close();
});

test('a pinned message outlives the history trim; an unpinned one does not', async () => {
  const { KEEP } = require('../shared/rules.ts');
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
  assert.deepEqual(
    (await a.next('pins')).msgs.map((m) => m.text),
    ['pinned']
  );
  a.ws.close();
  await host.close();
  const kept = stored(df).general;
  assert.deepEqual([kept.length, kept[0].text, kept[1].text], [KEEP + 1, 'pinned', 'm0']);
});

test("a member's floods are refused (chat, message changes, jam edits), not the host's own app; every message on disk", async () => {
  const df = path.join(fs.mkdtempSync(path.join(os.tmpdir(), 'ping-floyd-')), 'chat.json');
  const host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile: df });
  await host.ready;
  const [a, b] = [client(), client()];
  await a.join('host', 'pw');
  await a.next('welcome');
  await b.join('bob', 'pw');
  const wb = await b.next('welcome');
  a.send({ t: 'admin', do: 'unadmin', id: wb.id }); // both are on this machine: bob is a friend now
  await noticeLike(b, /bob is no longer an admin/);
  for (let i = 0; i < 11; i++) b.send({ t: 'chat', channel: 'general', text: `b${i}` });
  assert.equal(await noticeLike(b, /Slow down/), 'Slow down: too many messages at once.');
  const { msg } = await a.next('chat');
  for (let i = 0; i < 11; i++) b.send({ t: 'react', channel: 'general', id: msg.id, emoji: '👍' });
  assert.equal(await noticeLike(b, /Slow down/), 'Slow down: too many changes at once.');
  for (let i = 0; i < 21; i++) b.send({ t: 'jam', do: 'unlock' });
  assert.equal(await noticeLike(b, /Slow down/), 'Slow down: too many jam changes at once.');
  for (let i = 0; i < 30; i++) a.send({ t: 'chat', channel: 'general', text: `a${i}` }); // the host's own app
  let last;
  do last = (await a.next('chat')).msg.text;
  while (last !== 'a29');
  assert.ok(!a.inbox.some((m) => m.t === 'notice' && /Slow down/.test(m.text)));
  a.ws.close();
  b.ws.close();
  await host.close();
  const kept = stored(df).general.map((m) => m.text);
  assert.deepEqual([kept.length, kept.at(-1)], [40, 'a29']); // bob's 10 and the host's 30, all on disk
});

test("a friend's read saves and pins lists share the room server's LIMITS.change (each read is a save, a pins list up to 200k characters)", async () => {
  const host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile: path.join(fs.mkdtempSync(path.join(os.tmpdir(), 'ping-floyd-')), 'chat.json') });
  await host.ready;
  const [a, b] = [client(), client()];
  await a.join('host', 'pw');
  await a.next('welcome');
  await b.join('bob', 'pw', { ownerKey: 'bob-install-key-0123456789' });
  const wb = await b.next('welcome');
  a.send({ t: 'admin', do: 'unadmin', id: wb.id });
  await noticeLike(b, /bob is no longer an admin/);
  for (let i = 1; i <= 10; i++) b.send({ t: 'read', reads: { general: i } }); // a newer time each go: a save each, silent
  b.send({ t: 'pins', channel: 'general' }); // the 11th change
  assert.equal(await noticeLike(b, /Slow down/), 'Slow down: too many changes at once.');
  assert.ok(!b.inbox.some((m) => m.t === 'pins'));
  a.ws.close();
  b.ws.close();
  await host.close();
});

test('jam edits sent at once all land (each changes the song as the one before left it)', async () => {
  const host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile: path.join(fs.mkdtempSync(path.join(os.tmpdir(), 'ping-floyd-')), 'chat.json') });
  await host.ready;
  const a = client();
  await a.join('host', 'pw');
  await a.next('welcome');
  a.send({ t: 'jam', do: 'new', name: 'Quick' });
  const song = (await a.next('jamSong')).song.id;
  for (let i = 1; i <= 11; i++) a.send({ t: 'jam', do: 'addtrack', song, name: 'T' + i });
  let last;
  for (let i = 0; i < 11; i++) last = (await a.next('jamSong')).song;
  assert.deepEqual(
    last.tracks.map((t) => t.name).filter((n) => /^T\d+$/.test(n)),
    Array.from({ length: 11 }, (_, i) => 'T' + (i + 1))
  );
  a.ws.close();
});

test("the room server's rations for a friend (voice, song opens, searches, signals), not for the host's own app", async () => {
  const host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile: path.join(fs.mkdtempSync(path.join(os.tmpdir(), 'ping-floyd-')), 'chat.json') });
  await host.ready;
  const [a, b] = [client(), client()];
  await a.join('host', 'pw');
  const wa = await a.next('welcome');
  await b.join('bob', 'pw');
  const wb = await b.next('welcome');
  a.send({ t: 'admin', do: 'unadmin', id: wb.id }); // both on this machine: bob is a friend now
  await noticeLike(b, /bob is no longer an admin/);
  for (let i = 0; i < 31; i++) b.send({ t: 'voice', channel: i % 2 ? 'lounge' : false });
  assert.equal(await noticeLike(b, /Slow down/), 'Slow down: too many changes at once.'); // LIMITS.state, shared with clip
  // song opens: the chat history they read has its own ration (LIMITS.open, per member); the song itself always comes
  a.send({ t: 'jam', do: 'new', name: 'Rationed' });
  const song = (await b.next('jamSong')).song.id;
  for (let i = 0; i < 11; i++) b.send({ t: 'jam', do: 'open', song });
  for (let i = 0; i < 11; i++) assert.equal((await b.next('jamSong')).song.id, song);
  const chats = b.inbox.filter((m) => m.t === 'jamChat');
  assert.deepEqual([chats.length, chats.filter((m) => Array.isArray(m.msgs)).length], [11, 10]);
  assert.deepEqual(chats.at(-1), { t: 'jamChat', channel: `jam:${song}`, rationed: true }, 'the 11th open: the song, its chat without history');
  for (let i = 0; i < 11; i++) b.send({ t: 'search', q: 'hello' });
  let s;
  do s = await b.next('search');
  while (!s.error);
  assert.match(s.error, /too many searches/);
  for (let i = 0; i < 1001; i++) b.send({ t: 'signal', to: wa.id, data: i });
  b.send({ t: 'typing', channel: 'general' }); // relayed after the signals: they're all in by then
  await a.next('typing');
  assert.equal(a.inbox.filter((m) => m.t === 'signal').length, 1000); // the 1001st dropped without a word
  for (let i = 0; i < 31; i++) a.send({ t: 'voice', channel: i % 2 ? 'lounge' : false }); // the host's own app: none
  a.inbox.splice(0); // the host's own app opens it without a ration
  for (let i = 0; i < 11; i++) a.send({ t: 'jam', do: 'open', song });
  for (let i = 0; i < 11; i++) assert.ok(Array.isArray((await a.next('jamChat')).msgs));
  for (let i = 0; i < 11; i++) a.send({ t: 'search', q: 'hello' });
  for (let i = 0; i < 11; i++) assert.ok(!(await a.next('search')).error);
  assert.ok(!a.inbox.some((m) => m.t === 'notice' && /Slow down/.test(m.text)));
  a.ws.close();
  b.ws.close();
  await host.close();
});

test('a keepalive ping gets its pong; a socket silent 75 s, or not joined in 10 s, is dropped', async (t) => {
  t.mock.timers.enable({ apis: ['setInterval', 'Date'], now: Date.now() });
  const host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile: path.join(fs.mkdtempSync(path.join(os.tmpdir(), 'ping-floyd-')), 'chat.json') });
  await host.ready;
  const raw = () => {
    const ws = new WebSocket(`ws://127.0.0.1:${PORT}`);
    ws.on('error', () => {});
    return ws;
  };
  const closed = (ws) => new Promise((r) => (ws.readyState === 3 ? r() : ws.once('close', r)));
  const lurker = raw(),
    friend = raw();
  await Promise.all([lurker, friend].map((ws) => new Promise((r) => ws.once('open', r))));
  friend.send(JSON.stringify({ t: 'join', name: 'f', password: 'pw' }));
  await new Promise((r) => friend.on('message', (m) => String(m).includes('"welcome"') && r()));
  friend.send('ping');
  assert.equal(String(await new Promise((r) => friend.on('message', (m) => String(m) === 'pong' && r(m)))), 'pong');
  t.mock.timers.tick(11000);
  await closed(lurker); // never joined
  assert.equal(friend.readyState, 1);
  friend.send('ping'); // seen
  await new Promise((r) => friend.on('message', (m) => String(m) === 'pong' && r()));
  t.mock.timers.tick(70000);
  assert.equal(friend.readyState, 1); // 70 s since it was last heard
  t.mock.timers.tick(10000);
  await closed(friend);
  await host.close();
});

test("chat.json.quit (flush's rename failed at quit) is the chat at the next start", async () => {
  const file = path.join(fs.mkdtempSync(path.join(os.tmpdir(), 'ping-floyd-')), 'chat.json');
  fs.writeFileSync(file, JSON.stringify({ general: [{ id: 1, text: 'older', ts: 1 }] }));
  fs.writeFileSync(
    `${file}.quit`,
    JSON.stringify({
      general: [
        { id: 1, text: 'older', ts: 1 },
        { id: 2, text: 'newest', ts: 2 }
      ]
    })
  );
  const host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile: file });
  await host.ready;
  const c = client();
  await c.join('a', 'pw');
  assert.deepEqual(
    (await c.next('welcome')).history.general.map((m) => m.text),
    ['older', 'newest']
  );
  assert.ok(!fs.existsSync(`${file}.quit`));
  c.ws.close();
  await host.close();
});

test('a welcome keeps its history within WELCOME_MAX: newest first, then older previews and older messages left out', () => {
  const { fitHistory, WELCOME_MAX, SEND, PIC_KEEP } = require('../shared/rules.ts');
  const image = `data:image/jpeg;base64,${'A'.repeat(99970)}`;
  const full = (c) => Array.from({ length: SEND }, (_, i) => ({ id: i, channel: c, text: 'x'.repeat(4000), ...(i >= SEND - PIC_KEEP && { image, w: 800, h: 600 }) }));
  const two = { general: full('general'), random: full('random') }; // a default room, full to the brim: sent whole
  assert.deepEqual(fitHistory(two), two);
  const many = Object.fromEntries(Array.from({ length: 20 }, (_, k) => [`c${k}`, full(`c${k}`)])); // 20 such channels: ~56 MB
  const fit = fitHistory(many);
  assert.ok(JSON.stringify(fit).length <= WELCOME_MAX);
  for (const msgs of Object.values(fit)) {
    assert.ok(msgs.length > PIC_KEEP && msgs.at(-1).id === SEND - 1, `${msgs.length} messages, the newest last`);
    const pics = msgs.map((m) => !!m.image);
    assert.ok(pics.at(-1) && pics.indexOf(true) > 0 && pics.slice(pics.indexOf(true)).every(Boolean), 'only the newest keep their previews');
  }
  // one busy channel among 19 quiet ones: it fits, so it goes whole (an equal share would have cut its previews)
  const quiet = (c) => Array.from({ length: 30 }, (_, i) => ({ id: i, channel: c, text: 'hi' }));
  const busy = { ...Object.fromEntries(Array.from({ length: 19 }, (_, k) => [`q${k}`, quiet(`q${k}`)])), band: full('band') };
  assert.deepEqual(fitHistory(busy), busy);
  // still over: the quiet channels whole, the busy ones share the rest
  const over = { ...busy, band2: full('band2'), band3: full('band3') };
  const cut = fitHistory(over);
  assert.ok(JSON.stringify(cut).length <= WELCOME_MAX);
  assert.deepEqual(Object.keys(cut), Object.keys(over));
  for (let k = 0; k < 19; k++) assert.deepEqual(cut[`q${k}`], over[`q${k}`]);
  assert.ok(cut.band.length > PIC_KEEP && cut.band.at(-1).image, 'the busy channels keep their newest previews');
});

test('pins are capped per channel; unpinning always works', () => {
  const { messageChange } = require('../shared/rules.ts');
  const m = { id: 1, channel: 'general', from: 2, name: 'a', text: 'hi' };
  const pin = (pinned, n, msg = m) => messageChange(msg, { t: 'pin', channel: 'general', id: 1, pinned }, { id: 3 }, () => n);
  assert.equal(pin(true, 49).entry.pinned, true);
  assert.match(pin(true, 50).error, /50 pinned/);
  assert.equal(pin(false, 50).entry.pinned, false);
});

test('a reaction is any one emoji (a ZWJ family, a flag, a keycap, a skin tone), never text or two; 20 different per message', () => {
  const { messageChange, reactionOk, REACTION_KINDS } = require('../shared/rules.ts');
  for (const e of ['👍', '❤️', '👨‍👩‍👧‍👦', '🏴󠁧󠁢󠁥󠁮󠁧󠁿', '1️⃣', '🇺🇸', '👍🏽', '🫨']) assert.ok(reactionOk(e), e);
  for (const e of ['', 'a', ':)', '👍👍', '👍 ', '❤', '👍'.repeat(20), 1, null, ['👍']]) assert.ok(!reactionOk(e), String(e));
  const all = [...'😀😃😄😁😆😅🤣😂🙂🙃🫠😉😊😇🥰😍🤩😘😗☺️'.matchAll(/\p{RGI_Emoji}/gv)].map(([e]) => e).slice(0, REACTION_KINDS);
  const m = { id: 1, channel: 'general', from: 2, name: 'a', text: 'hi', reactions: Object.fromEntries(all.map((e) => [e, ['a']])) };
  const react = (emoji) => messageChange(m, { t: 'react', channel: 'general', id: 1, emoji }, { id: 3, name: 'b' });
  assert.equal(Object.keys(m.reactions).length, 20);
  assert.match(react('🔥').error, /20 different/);
  assert.deepEqual(react(all[0]).entry.reactions[all[0]], ['a', 'b']); // one already there still takes more names
});

test('noise gate worklet: shut when quiet, opens at once, holds through gaps, then fades out', () => {
  let Proc;
  require('vm').runInNewContext(require('./classic')('noise-gate.js'), {
    AudioWorkletProcessor: class {
      constructor() {
        this.port = {};
      }
    },
    registerProcessor: (_name, cls) => {
      Proc = cls;
    },
    sampleRate: 48000,
    Float32Array
  });
  const p = new Proc();
  const block = (amp) => {
    const out = [new Float32Array(128)];
    p.process([[new Float32Array(128).fill(amp)]], [out], { threshold: [-30] });
    return out[0];
  };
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
  const rtc = require('vm').runInNewContext(`${require('./classic').rtc()}\nrtc`, {});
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
  const agc = (input) => rtc.micConstraints(input).audio.autoGainControl; // Auto level: the browser's, voice mode only
  rtc.stereo = false;
  assert.deepEqual([agc({}), agc({ agc: false }), agc({ agc: true })], [true, false, true]);
  rtc.stereo = true;
  assert.deepEqual([agc({}), agc({ agc: true })], [false, false], 'never on music');
});

test("vendored noise suppressor files are the installed package's", () => {
  const dist = path.join(__dirname, '../node_modules/@sapphi-red/web-noise-suppressor/dist');
  const read = (f) => fs.readFileSync(f).toString('latin1').replace(/\r\n/g, '\n'); // git may check text out with CRLF
  assert.equal(read(path.join(__dirname, '../renderer/vendor/noise/rnnoise.js')), read(path.join(dist, 'rnnoise/workletProcessor.js')));
  assert.ok(fs.readFileSync(path.join(__dirname, '../renderer/vendor/noise/rnnoise_simd.wasm')).equals(fs.readFileSync(path.join(dist, 'rnnoise_simd.wasm'))));
});

test('setLocal: our own SDP is munged; a refused edit falls back to the plain one, but glare never does', async () => {
  const rtc = require('vm').runInNewContext(`${require('./classic').rtc()}\nrtc`, { mungeOpus, console: { warn() {} } });
  const SDP = 'a=rtpmap:111 opus/48000/2\r\na=fmtp:111 minptime=10\r\n';
  const fake = (refuse) => {
    const pc = {
      signalingState: 'stable',
      set: [],
      createOffer: async () => ({ type: 'offer', sdp: SDP }),
      async setLocalDescription(d) {
        this.set.push(d);
        if (d) refuse(this);
      }
    };
    return pc;
  };
  const ok = fake(() => {});
  assert.equal(await rtc.setLocal(ok), true);
  assert.match(ok.set[0].sdp, /stereo=1;sprop-stereo=1/);
  const refused = fake(() => {
    throw new Error('munging refused');
  }); // (a) state unchanged: one plain fallback
  assert.equal(await rtc.setLocal(refused), true);
  assert.deepEqual(
    refused.set.map((d) => d?.type ?? 'plain'),
    ['offer', 'plain']
  );
  const glare = fake((pc) => {
    pc.signalingState = 'have-remote-offer';
    throw new Error('InvalidStateError');
  }); // (b) their offer landed
  assert.equal(await rtc.setLocal(glare), false);
  assert.equal(glare.set.length, 1);
});

test('a guitar input is never voice-processed (its sound comes from pf-host)', () => {
  const rtc = require('vm').runInNewContext(`${require('./classic').rtc()}\nrtc`, {});
  const guitar = { type: 'guitar', channel: 0, ns: 'strong', gate: true };
  assert.deepEqual(rtc.noise(guitar), { ns: 'off', gate: false });
  assert.equal(rtc.processed(guitar), false);
});
test('strip order never picks the interface: mainNative keeps the strip that opened it (then its device), firstGuitar agrees', () => {
  const src = require('./classic').rtc(),
    { INTERFACE } = require('../renderer/native-pick.ts');
  const ctx = { INTERFACE, rtc: null },
    rtc = require('vm').runInNewContext(`${src}\nrtc`, ctx);
  ctx.rtc = rtc; // native-strip.js's firstGuitar, as written there
  const firstGuitar = require('vm').runInNewContext(`${require('./classic')('native-strip.js').match(/^const firstGuitar = (.*);\r?$/m)[1]}`, ctx);
  const strip = (key, device, extra) => ({ key, type: 'guitar', native: { type: 'WASAPI', device, buffer: 128, ...extra } });
  const a = strip('a', 'Scarlett'),
    b = strip('b', 'Scarlett', { buffer: 64 }),
    c = strip('c', 'Focusrite USB');
  rtc.inputs = [a, b, c];
  assert.equal(rtc.mainNative(rtc.inputs), a.native); // nothing open yet: the first of its tier
  rtc.natOpen = { key: 'a', device: 'Scarlett' }; // openNatives opened a's
  for (const order of [
    [b, a, c],
    [c, b, a],
    [b, c, a]
  ]) {
    rtc.inputs = order;
    assert.equal(rtc.mainNative(rtc.inputs), a.native, order.map((x) => x.key).join());
    assert.deepEqual(rtc.inputs.filter(firstGuitar), [a]);
  }
  rtc.inputs = [c, b]; // a removed: a strip on the open device before one on another, whatever its place
  assert.equal(rtc.mainNative(rtc.inputs), b.native);
  assert.deepEqual(rtc.inputs.filter(firstGuitar), [b]);
  rtc.natOpen = { key: 'b', device: 'Scarlett' }; // ASIO still comes first (its tier), wherever it sits
  const asio = strip('d', 'ASIO4ALL', { type: 'ASIO' });
  rtc.inputs = [b, c, asio];
  assert.equal(rtc.mainNative(rtc.inputs), asio.native);
  assert.deepEqual(rtc.inputs.filter(firstGuitar), [asio]);
  assert.equal(firstGuitar({ type: 'guitar' }), false); // no native: never
});
test("wasapiCheck looks at the device openNatives opened (rtc.mainNative), not the first strip's: a Vocal on the laptop mic added first", () => {
  const { INTERFACE } = require('../renderer/native-pick.ts');
  const rtc = require('vm').runInNewContext(`${require('./classic').rtc()}\nrtc`, { INTERFACE });
  const vocal = { key: 'v', type: 'guitar', vocal: true, native: { type: 'WASAPI', device: 'Microphone Array (Realtek)' } };
  const guitar = { key: 'g', type: 'guitar', native: { type: 'WASAPI', device: 'Analogue 1 + 2 (Focusrite USB Audio)' } };
  rtc.inputs = [{ id: '' }, vocal, guitar];
  const asked = [],
    reopened = [];
  const ctx = { rtc, sharedNow: (n) => n?.device, jamTaking: () => false, changeInputs: () => reopened.push(1), hintAction: (n) => (asked.push(n), 'reopen') };
  require('vm').runInNewContext(`${require('./classic')('native-strip.js').match(/^function wasapiCheck\(\) \{[\s\S]*?^\}/m)[0]}\nwasapiCheck()`, ctx);
  assert.deepEqual(asked, [guitar.native]);
  assert.equal(reopened.length, 1);
});
test('the last release: a mix of only Low latency strips waits out the grace (a new hold keeps it); one with a mic, or a playing backing track, stops at once', () => {
  const timers = [];
  const rtc = require('vm').runInNewContext(`${require('./classic').rtc()}\nrtc`, {
    setTimeout: (f, ms) => timers.push({ f, ms }) - 1,
    clearTimeout: (id) => {
      if (timers[id]) timers[id].cleared = true;
    }
  });
  let stops = 0;
  rtc.stopMic = () => {
    stops++;
  };
  rtc.mic = {};
  rtc.mixParts = [{ native: {} }];
  rtc.holds.add('jam');
  rtc.release('jam');
  assert.equal(stops, 0);
  assert.equal(timers[0].ms, 30000);
  rtc.hold('mixer');
  assert.ok(timers[0].cleared); // reopened in time: the same mix, the interface never closed
  rtc.release('mixer');
  timers[1].f();
  assert.equal(stops, 1); // the grace ran out
  rtc.mixParts = [{ native: {} }, { input: {} }];
  rtc.holds.add('voice');
  rtc.release('voice');
  assert.equal(stops, 2);
  assert.equal(timers.length, 2); // a mic is open: no grace
  rtc.mixParts = [{ native: {} }];
  rtc.trackPlaying = true;
  rtc.holds.add('jam');
  rtc.release('jam');
  assert.equal(stops, 3);
  assert.equal(timers.length, 2); // a backing track playing: no grace (it would play on unseen, then stop mid-bar)
});
test("worklet modules carry the web deploy's build (?v=), none in dev or without the meta", () => {
  const src = require('./classic').rtc();
  const url = (meta) => require('vm').runInNewContext(`${src}\nworkletUrl('app-audio.js')`, { document: { querySelector: (q) => (q === 'meta[name="build"]' && meta ? { content: meta } : null) } });
  assert.equal(url('3f2c1ab'), 'app-audio.js?v=3f2c1ab');
  assert.equal(url('dev'), 'app-audio.js');
  assert.equal(url(null), 'app-audio.js');
});

test('the mix bus soft clip: exact up to −6 dBFS, smooth and rising, never past −1 dBFS', () => {
  const curve = require('vm').runInNewContext(`${require('./classic').rtc()}\nSOFT_CLIP`, {});
  const at = (v) => curve[Math.round((v / 4 + 1) * 2048)]; // the bus gain 0.25 maps ±4 to the curve's ends
  for (const v of [0, 0.125, 0.25, -0.25, 0.5, -0.5])
    // on the curve's points assert.ok(Math.abs(at(v) - v) < 1e-6, `${v}`);
    for (let k = 1; k < curve.length; k++) assert.ok(curve[k] >= curve[k - 1]); // flat only where float32 runs out, at the ends
  assert.ok(Math.max(...curve) < 0.891 && Math.min(...curve) > -0.891);
  assert.ok(Math.abs((curve[2305] - curve[2304]) / (4 / 2048) - 1) < 0.01); // no kink at the knee (index 2304 is −6 dBFS)
});

test("mix strips: levels in dBFS; web Mute gates the send, not the fader; set() at once, a live change glides; native is pf-host's, the Song's Plays for sets the track's Send", () => {
  const calls = [],
    levels = { g: { peak: -3, rms: -9 } };
  const { rtc, dbfs, trimOf, panOf, balance } = require('vm').runInNewContext(`${require('./classic').rtc()}\n({ rtc, dbfs, trimOf, panOf, balance })`, {
    window: {
      pingFloyd: {
        native: {
          call: async (cmd, args) => {
            calls.push([cmd, args]);
          }
        }
      }
    },
    nativeState: { levels },
    eqOf: require('../renderer/presets.ts').eqOf,
    eqOn: require('../renderer/presets.ts').eqOn
  });
  const near = (a, b) => Math.abs(a - b) < 0.01;
  assert.deepEqual(dbfs(new Float32Array(512)), { peak: -100, rms: -100 });
  const sine = dbfs(Float32Array.from({ length: 480 }, (_, k) => 0.5 * Math.sin((2 * Math.PI * k) / 48)));
  assert.ok(near(sine.peak, -6.02) && near(sine.rms, -9.03), JSON.stringify(sine));
  const node = () => ({
    gain: {
      value: 1,
      setTargetAtTime(v) {
        this.value = v;
        this.glided = true;
      }
    },
    to: [],
    connect(n) {
      this.to.push(n);
      return n;
    },
    disconnect() {
      this.to = [];
    }
  });
  rtc.actx = { currentTime: 0 };
  rtc.monitor = node();
  const voice = { gain: 0.5, muted: false, listen: true },
    guitar = { key: 'g', type: 'guitar', gain: 2, muted: true, listen: true },
    gn = node();
  const web = rtc.strip({ input: voice, pre: node(), gain: node(), send: node(), meter: { getFloatTimeDomainData: (b) => b.fill(-0.25) } });
  const nat = rtc.strip({ input: guitar, native: {}, gain: gn, send: node() });
  rtc.inputs = [voice, guitar];
  rtc.applyStrips([web, nat]); // a mix being built: at once, not heard yet
  assert.deepEqual([web.gain.gain.value, web.send.gain.value, !!web.gain.gain.glided, web.gain.to.length], [0.5, 1, false, 0]);
  rtc.mixParts = [web, nat];
  web.set(); // on air: Listen after the fader
  assert.deepEqual(web.gain.to, [rtc.monitor]);
  rtc.setInputMuted(0, true); // friends stop hearing it; its fader, meter and Listen stay
  assert.deepEqual([web.send.gain.value, web.send.gain.glided, web.gain.gain.value, voice.muted, web.gain.to.length], [0, true, 0.5, true, 1]);
  guitar.solo = true;
  web.set(); // another strip soloed: this one isn't heard
  assert.deepEqual([web.gain.to.length, web.pre.to.length], [0, 0]);
  assert.ok(near(web.level().peak, -12.04) && near(web.level().rms, -12.04));
  calls.length = 0;
  rtc.setGain(1, 1);
  assert.deepEqual(calls, [['mix', { key: 'g', gain: 0, send: false, monitor: true, solo: true, trim: 0, pan: 0 }]]); // the app's Mute is pf-host's send
  assert.deepEqual([gn.gain.value, nat.send.gain.value], [1, 1]); // no second fader or gate here: pf-host mixes what is sent
  // the track bus's Send: the Song's Plays for Into the call only (rtc.playsFor), never the guitars' sends
  calls.length = 0;
  rtc.setInputMuted(1, false);
  assert.ok(!calls.some(([, a]) => a.track), 'a guitar Send leaves the track alone');
  rtc.setPlaysFor('call');
  assert.deepEqual(calls.at(-1), ['mix', { track: true, send: true }]);
  rtc.setPlaysFor('all');
  assert.deepEqual(calls.at(-1), ['mix', { track: true, send: false }], 'Everyone: never through the call too');
  rtc.setPlaysFor('me');
  rtc.setInputMuted(1, true);
  assert.deepEqual([rtc.playsFor, rtc.trackSend, calls.filter(([, a]) => a.track).map(([, a]) => a.send)], ['me', false, [true, false, false]]);
  assert.strictEqual(nat.send.gain.value, 1);
  assert.deepEqual(nat.level(), { peak: -3, rms: -9 });
  delete levels.g;
  assert.deepEqual(nat.level(), { peak: -100, rms: -100 });
  // the input trim: half-dB steps within ±24 (junk 0), live on a web strip's trim node and pf-host's mix; a lone mic
  // with one leaves the direct path; the input level is the raw peak plus the trim
  assert.deepEqual([trimOf(6.26), trimOf(-30), trimOf(99), trimOf('3'), trimOf('x'), trimOf(null), trimOf(undefined), trimOf(Infinity)], [6.5, -24, 24, 3, 0, 0, 0, 0]);
  web.trim = node();
  web.raw = { getFloatTimeDomainData: (b) => b.fill(0.5) };
  rtc.setTrim(0, 6);
  assert.ok(near(web.trim.gain.value, 1.995) && web.trim.gain.glided, 'live, glides');
  assert.ok(near(web.inLevel().raw, -6.02) && near(web.inLevel().peak, -0.02), JSON.stringify(web.inLevel()));
  calls.length = 0;
  rtc.setTrim(1, -3.2);
  assert.deepEqual(calls[0], ['mix', { key: 'g', gain: 0, send: false, monitor: true, solo: true, trim: -3, pan: 0 }]);
  levels.g = { peak: -3, rms: -9, in: -1 };
  assert.deepEqual(nat.inLevel(), { raw: -1, peak: -4 });
  rtc.setTrim(0, 0);
  assert.strictEqual(voice.trim, undefined, 'unset at 0: saved as nothing');
  // the pan: hundredths within ±1 (junk: centre), a balance (pf-host's law: unity on both sides at centre), live and
  // gliding on a web strip's side gains, in pf-host's mix; Listen hears it (after the fader and pan); unset at centre
  assert.deepEqual([panOf(0.333), panOf(-3), panOf(2), panOf('0.5'), panOf('x'), panOf(null), panOf(undefined), panOf(Infinity)], [0.33, -1, 1, 0.5, 0, 0, 0, 0]);
  assert.deepEqual(
    [balance(0), balance(-1), balance(1), balance(-0.5), balance(0.25)],
    [
      [1, 1],
      [1, 0],
      [0, 1],
      [1, 0.5],
      [0.75, 1]
    ]
  );
  web.pan = { l: node(), r: node(), merge: node(), nodes: [] };
  rtc.setPan(0, -1);
  assert.deepEqual([web.pan.l.gain.value, web.pan.r.gain.value, web.pan.r.gain.glided, voice.pan], [1, 0, true, -1]);
  calls.length = 0;
  rtc.setPan(1, 0.25);
  assert.deepEqual(calls[0], ['mix', { key: 'g', gain: 0, send: false, monitor: true, solo: true, trim: -3, pan: 0.25 }]);
  // the EQ (presets.js eqOf, rtc.js eqNodes: high-pass, low, mid, high): live and gliding on a web strip's filters, the
  // high-pass a 0 dB shelf while off; saved as cleaned; a lone mic with a band off flat leaves the direct path
  const band = () => ({ type: 'lowshelf', gain: node().gain, frequency: node().gain });
  web.eq = [band(), band(), band(), band()];
  rtc.setEq(0, { low: 3.2, mid: -20, freq: 300, hp: 80 });
  const [hp, low, mid, high] = web.eq;
  assert.deepEqual([hp.type, hp.frequency.value, low.gain.value, mid.gain.value, mid.frequency.value, high.gain.value, low.gain.glided], ['highpass', 80, 3, -12, 300, 0, true]);
  assert.deepEqual(voice.eq, { low: 3, mid: -12, freq: 300, high: 0, hp: 80 });
  rtc.setEq(0, {});
  assert.deepEqual([hp.type, low.gain.value, mid.frequency.value], ['lowshelf', 0, 1000], 'flat: the high-pass off');
  guitar.solo = false;
  web.set();
  assert.deepEqual([web.pan.merge.to, web.gain.to], [[rtc.monitor], []], 'Listen after the pan');
  rtc.setPan(0, 0);
  assert.deepEqual([web.pan.l.gain.value, web.pan.r.gain.value, voice.pan], [1, 1, undefined], 'centre: unity, saved as nothing');
  rtc.inputs = [{ id: '', gain: 1 }];
  assert.strictEqual(rtc.direct(), true);
  rtc.inputs[0].pan = 0.5;
  assert.strictEqual(rtc.direct(), false, 'a pan needs Web Audio');
  delete rtc.inputs[0].pan;
  rtc.inputs[0].trim = 2;
  assert.strictEqual(rtc.direct(), false, 'a trim needs Web Audio');
  delete rtc.inputs[0].trim;
  rtc.inputs[0].eq = { low: 0, mid: 0, freq: 300, high: 0, hp: 0 };
  assert.strictEqual(rtc.direct(), true, 'a flat EQ stays direct');
  rtc.inputs[0].eq.hp = 80;
  assert.strictEqual(rtc.direct(), false, 'an EQ needs Web Audio');
  assert.deepEqual(rtc.strip({ input: {} }).inLevel(), null, 'no raw tap: no input level');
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
  for (let i = 0; i < 10; i++) a.send({ t: 'dm', to: wb.id, text: `m${i}` });
  assert.equal(await noticeLike(a, /Slow down/), 'Slow down: too many messages at once.');
  [a, b, c, d].forEach((x) => x.ws.close());
  await host.close();
  assert.doesNotMatch(JSON.stringify(stored(df)), /psst/);
});

test('a ring reaches only the one rung, from someone in voice; junk ignored; per pair and per address limits', async () => {
  const host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile: path.join(fs.mkdtempSync(path.join(os.tmpdir(), 'ping-floyd-')), 'chat.json') });
  await host.ready;
  const [a, b, c] = [client(), client(), client()];
  await a.join('alice', 'pw');
  const wa = await a.next('welcome');
  await b.join('bob', 'pw');
  const wb = await b.next('welcome');
  await c.join('carol', 'pw');
  const wc = await c.next('welcome');
  b.send({ t: 'ring', to: wa.id }); // bob isn't in voice
  assert.equal(await noticeLike(b, /voice/), 'Join a voice channel first, then ring them.');
  a.send({ t: 'voice', joined: true });
  while (!(await b.next('members')).members.find((m) => m.id === wa.id)?.voice);
  for (const junk of [{ t: 'ring' }, { t: 'ring', to: String(wb.id) }, { t: 'ring', to: wa.id }, { t: 'ring', to: { id: wb.id } }, { t: 'ring', to: NaN }]) a.send(junk);
  a.send({ t: 'ring', to: 999 });
  assert.match(await noticeLike(a, /room/), /aren't in the room/);
  a.send({ t: 'ring', to: wb.id });
  assert.deepEqual(await b.next('ring'), { t: 'ring', from: wa.id, channel: 'lounge' });
  a.send({ t: 'ring', to: wb.id }); // the same pair within 30 s
  assert.match(await noticeLike(a, /rang/), /wait 30 seconds/);
  const a2 = client(); // the caller again under a new member id (a rejoin): still the same pair
  await a2.join('alice2', 'pw');
  const wa2 = await a2.next('welcome');
  a2.send({ t: 'voice', joined: true });
  while (!(await a2.next('members')).members.find((m) => m.id === wa2.id)?.voice);
  a2.send({ t: 'ring', to: wb.id });
  assert.match(await noticeLike(a2, /rang/), /wait 30 seconds/);
  a.send({ t: 'ring', to: wc.id });
  assert.deepEqual(await c.next('ring'), { t: 'ring', from: wa.id, channel: 'lounge' });
  a.send({ t: 'ring', to: wc.id }); // the 5th this minute from this address
  await noticeLike(a, /rang/);
  a.send({ t: 'ring', to: wc.id });
  assert.equal(await noticeLike(a, /Slow down/), 'Slow down: too many rings this minute.');
  c.send({ t: 'voice', joined: true });
  while (!(await a.next('members')).members.find((m) => m.id === wc.id)?.voice);
  b.send({ t: 'voice', joined: true }); // bob rings carol, already in his channel: ignored
  while (!(await b.next('members')).members.find((m) => m.id === wb.id)?.voice);
  b.send({ t: 'ring', to: wc.id });
  b.send({ t: 'chat', channel: 'general', text: 'after' }); // relayed in order: a ring would have come first
  await c.next('chat');
  await a.next('chat');
  assert.ok(![a, b].some((x) => x.inbox.some((m) => m.t === 'ring')), 'only the one rung gets it');
  assert.ok(!c.inbox.some((m) => m.t === 'ring'), 'no ring within one channel');
  [a, a2, b, c].forEach((x) => x.ws.close());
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
  do roster = (await b.next('members')).members;
  while (roster[0].name === 'alice');
  assert.deepEqual(
    roster.map((m) => m.name),
    [name, 'bob']
  );
  assert.equal(await noticeLike(b, /is now/), `alice is now ${name}.`);
  a.send({ t: 'rename', name: 'Al' });
  assert.match(await noticeLike(a, /Wait/), /Wait a few seconds/);
  a.ws.close();
  b.ws.close();
  await host.close();
});
test("join: names are unique (case aside), as for a rename; this install's or this address's lingering socket gives way; a resume is that member back, never refused", async () => {
  const { joinName } = require('../shared/rules.ts');
  // another address (the tests all come from loopback): someone else's name is refused; the same address's gives way
  const there = [{ name: 'Bo', ip: '10.0.0.5' }];
  assert.equal(joinName('bo', there, [], '10.0.0.5').ghost, there[0]);
  assert.equal(joinName('bo', there, [], '10.0.0.6').error, 'Someone here is already called bo.');
  assert.equal(joinName('bo', [{ name: 'Bo', ip: '10.0.0.5', byKey: 'k' }], ['k'], '10.0.0.6').ghost.name, 'Bo'); // the same install
  const host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile });
  await host.ready;
  const key = 'alice-install-key-0123456789ab';
  const a = client();
  await a.join('alice', 'pw', { ownerKey: key });
  const wa = await a.next('welcome');
  // a blip the host hasn't noticed: the resume gets her id back, not refused as her own duplicate
  const r = client();
  await r.join('alice', 'pw', { ownerKey: key, resume: { id: wa.id, secret: wa.resume } });
  const wr = await r.next('welcome');
  assert.deepEqual([wr.id, wr.resumed], [wa.id, true]);
  // the same address (another key, another case): the socket here gives way
  const b = client();
  await b.join(' ALICE ', 'pw', { ownerKey: 'other-install-key-0123456789ab' });
  const wb = await b.next('welcome');
  assert.deepEqual(
    (await b.next('members')).members.map((m) => [m.id, m.name]),
    [[wb.id, 'ALICE']]
  );
  await new Promise((res) => (r.ws.readyState === 3 ? res() : r.ws.once('close', res)));
  b.ws.close();
  await host.close();
});

test("only the app may connect: a web page's Origin is refused (loopback is the admin); the app's file:// page and none (Node clients) are taken", async () => {
  const host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile });
  await host.ready;
  const opens = (origin) =>
    new Promise((res) => {
      const ws = new WebSocket(`ws://127.0.0.1:${PORT}`, origin === undefined ? {} : { origin });
      ws.on('open', () => {
        ws.close();
        res('open');
      });
      ws.on('unexpected-response', (req, r) => res(r.statusCode));
    });
  assert.equal(await opens('https://evil.example'), 401);
  assert.equal(await opens('http://localhost:3000'), 401);
  assert.equal(await opens('null'), 401); // a sandboxed frame on any site
  assert.equal(await opens('file://'), 'open'); // what Electron sends for the app's page (checked in Electron 45)
  assert.equal(await opens(undefined), 'open');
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

test("the app's name colors are the rooms' keys, its fonts too, and each color reads on the dark and light themes (4.5:1)", () => {
  const app = require('./classic')('profiles.js');
  const colors = Function(`return ${app.match(/const NAME_COLORS\s*= (\{[^}]*\})/)[1]}`)();
  const fonts = Function(`return ${app.match(/const NAME_FONTS\s*= (\{[^}]*\})/)[1]}`)();
  assert.deepEqual(Object.keys(colors), NAME_COLORS);
  assert.deepEqual(Object.keys(fonts), NAME_FONTS);
  const lum = (hex) =>
    [1, 3, 5]
      .map((i) => parseInt(hex.slice(i, i + 2), 16) / 255)
      .map((v) => (v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4))
      .reduce((s, v, i) => s + v * [0.2126, 0.7152, 0.0722][i], 0);
  for (const [name, hex] of Object.entries(colors))
    for (const bg of ['#313338', '#2b2d31']) {
      assert.ok((lum(hex) + 0.05) / (lum(bg) + 0.05) >= 4.5, `${name} on ${bg}`);
    }
  const light = Function(`return ${app.match(/const NAME_COLORS_LIGHT\s*= (\{[^}]*\})/)[1]}`)();
  assert.deepEqual(Object.keys(light), NAME_COLORS);
  for (const [name, hex] of Object.entries(light))
    for (const bg of ['#ffffff', '#f2f3f5']) {
      assert.ok((lum(bg) + 0.05) / (lum(hex) + 0.05) >= 4.5, `${name} on ${bg} (light)`);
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

  for (const [channel, text] of [
    ['general', 'Hello World'],
    ['random', 'hello again'],
    ['general', '100% sure'],
    ['general', 'bye']
  ]) {
    a.send({ t: 'chat', channel, text });
    await a.next('chat');
    await new Promise((r) => setTimeout(r, 5)); // distinct times, for the order
  }
  b.send({ t: 'search', q: ' HELLO ' });
  const found = await b.next('search');
  assert.equal(found.q, 'HELLO');
  assert.deepEqual(
    found.results.map((r) => [r.channel, r.name, r.text]),
    [
      ['random', 'alice', 'hello again'],
      ['general', 'alice', 'Hello World']
    ]
  );
  assert.ok(found.results.every((r) => r.ts > 0));
  b.send({ t: 'search', q: '0%' });
  assert.deepEqual(
    (await b.next('search')).results.map((r) => r.text),
    ['100% sure']
  );
  const ask = async (m) => {
    b.send({ t: 'search', q: '', ...m });
    return (await b.next('search')).results?.map((r) => r.text);
  };
  assert.deepEqual(await ask({ from: 'ALICE', in: 'random' }), ['hello again']);
  assert.deepEqual(await ask({ q: 'hello', in: 'general' }), ['Hello World']);
  assert.deepEqual(await ask({ from: 'bob' }), []);
  assert.deepEqual(await ask({ has: 'link' }), []);
  assert.deepEqual(await ask({ before: 1 }), []);
  assert.equal((await ask({ after: 1 })).length, 4);
  b.send({ t: 'search', q: 'x' }); // too short: no answer
  assert.equal(await quiet(b, 'search'), 'none');
  b.send({ t: 'search', q: '', from: { x: 1 }, in: 5, has: 'x' }); // junk filters alone are no search
  assert.equal(await quiet(b, 'search'), 'none');
  a.ws.close();
  b.ws.close();
  await host.close();
});

test('search filters: the box parses from:/in:/has:/before:/after:, the servers validate them', () => {
  const { searchFilters } = require('../renderer/alerts.ts');
  const { searchSpec, searchMatch } = require('../shared/rules.ts');
  assert.deepEqual(searchFilters('take'), { q: 'take' });
  assert.deepEqual(searchFilters('from:alex in:#gear has:Link new  take'), { q: 'new take', from: 'alex', in: 'gear', has: 'link' });
  assert.deepEqual(searchFilters('from:"Alex B" x'), { q: 'x', from: 'Alex B' });
  const d = (y, m, day) => new Date(y, m - 1, day).getTime();
  assert.deepEqual(searchFilters('before:2026-12-01 after:2026-11-01'), { q: '', before: d(2026, 12, 1), after: d(2026, 11, 2) });
  assert.deepEqual(searchFilters('after:2026-13-99 before:2026-02-30 x'), { q: 'after:2026-13-99 before:2026-02-30 x' }); // impossible dates stay text
  assert.deepEqual(searchFilters('has:cat before:soon from:a from:b'), { q: 'has:cat before:soon from:b', from: 'a' }); // bad values and repeats stay text
  assert.equal(searchSpec({ t: 'search', q: 'x' }), null);
  assert.equal(searchSpec({ t: 'search', q: '', from: '  ' }), null);
  assert.deepEqual(searchSpec({ q: ' hi ', from: 'a', in: 3, has: 'cat', before: 'x', after: -1 }), { q: 'hi', from: 'a' });
  assert.deepEqual(searchSpec({ has: 'riff', before: 5.7 }), { q: '', has: 'riff', before: 5 });
  assert.equal(searchSpec({ from: 'x'.repeat(41) }), null);
  const e = { name: 'Alex', channel: 'gear', text: 'see https://y.be/x', ts: 100 };
  assert.ok(searchMatch(searchSpec({ from: 'alex', in: 'gear', has: 'link', after: 99, before: 101 }), e));
  assert.ok(!searchMatch(searchSpec({ has: 'file' }), e) && !searchMatch(searchSpec({ before: 100 }), e));
});

test('code highlighting: comments, strings, keywords, numbers, names per language; unknown languages stay plain', () => {
  const Highlight = require('../renderer/highlight.ts').Highlight;
  const marked = (code, lang) =>
    Highlight.tokens(code, lang)
      .filter(([cls]) => cls)
      .map(([cls, text]) => `${cls}:${text}`);
  const whole = (code, lang) =>
    Highlight.tokens(code, lang)
      .map(([, text]) => text)
      .join('');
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
  const { parseSounds, soundOf, LIMITS } = require('../shared/rules.ts');
  assert.deepEqual(parseSounds(INSTANTS), [BRUH]);
  assert.equal(soundOf({ ...BRUH, url: BRUH.url.replace('bruh', 'b'.repeat(201)) }), null); // every welcome carries the board
  assert.equal(parseSounds(INSTANTS.repeat(50).replace(/bruh\.mp3/g, () => `s${Math.random()}.mp3`)).length, 36); // one page at most
  const calls = [];
  const fake = require('http').createServer((req, res) => {
    calls.push(`${req.url} ${/Mozilla/.test(req.headers['user-agent'])}`);
    res.end(INSTANTS);
  });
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
    a.send({ t: 'sounds', q: 'bruh moment' }); // cached, as on the room server (room-core.ts searchOnce, #504)
    assert.deepEqual((await a.next('sounds')).results, [BRUH]);
    assert.equal(calls.length, 2, 'no second fetch');

    const b = client();
    await b.join('bob', 'pw');
    a.send({ t: 'admin', do: 'unadmin', id: (await b.next('welcome')).id }); // bob: a friend, not the host's own app
    await Promise.all([noticeLike(a, /no longer an admin/), noticeLike(b, /no longer an admin/)]);
    for (let i = 0; i <= LIMITS.sounds.n; i++) b.send({ t: 'sounds', q: `q${i}` });
    const answers = [];
    for (let i = 0; i <= LIMITS.sounds.n; i++) answers.push(await b.next('sounds'));
    assert.ok(
      answers.some((m) => /Slow down/.test(m.error ?? '')),
      "a friend's searches are rationed per address (LIMITS.sounds), as on the room server"
    );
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
    do roster = (await a.next('members')).members;
    while (!roster.every((m) => m.voice));
    a.send({ t: 'sound', url: BRUH.url }); // not on the board: ignored
    a.send({ t: 'sound', url: vine.url });
    const wa = await b.next('sound');
    assert.deepEqual([wa.name, wa.url], [vine.name, vine.url]);
    assert.equal((await a.next('sound')).url, vine.url); // the sender hears it too
    a.send({ t: 'sound', url: vine.url });
    assert.equal((await a.next('notice')).text, 'Wait a moment between sounds.');
    a.ws.close();
    b.ws.close();
    await host.close();

    // the board survives a restart; chat.json keeps its channels as before
    const saved = stored(df);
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

test('room emoji: a PNG or GIF ≤ 8 KB named a-z 0-9 _; admins add and remove them (kept in chat.json under !emoji); :name: reacts', async () => {
  const { emojiOf, emojiChange, messageChange, EMOJI_MAX } = require('../shared/rules.ts');
  const PNG = 'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=';
  const GIF = 'data:image/gif;base64,R0lGODlhAQABAIAAAP///wAAACH5BAEAAAAALAAAAAABAAEAAAICRAEAOw==';
  assert.deepEqual(emojiOf({ name: 'party_parrot', pic: PNG, by: 'x' }), { name: 'party_parrot', pic: PNG });
  assert.deepEqual(emojiOf({ name: 'g1', pic: GIF }), { name: 'g1', pic: GIF });
  for (const bad of [
    { name: 'a', pic: PNG },
    { name: 'Big', pic: PNG },
    { name: 'x'.repeat(33), pic: PNG },
    { name: 'ok:', pic: PNG },
    { name: 'ok' },
    { name: 'ok', pic: 'data:image/svg+xml;base64,PHN2Zz4=' },
    { name: 'ok', pic: GIF.replace('gif', 'png') },
    { name: 'ok', pic: `${PNG}")` },
    { name: 'ok', pic: PNG.replace('=', 'A'.repeat(8192)) },
    null,
    'ok'
  ])
    assert.equal(emojiOf(bad), null, JSON.stringify(bad)?.slice(0, 60));
  const admin = { admin: true },
    list = [{ name: 'g1', pic: GIF }];
  assert.match(emojiChange(list, { do: 'add', name: 'p', pic: PNG }, {}).error, /Only room admins/);
  assert.deepEqual(emojiChange(list, { do: 'add', name: 'p1', pic: PNG }, admin).emoji, [...list, { name: 'p1', pic: PNG }]);
  assert.match(emojiChange(list, { do: 'add', name: 'g1', pic: PNG }, admin).error, /already/);
  assert.match(emojiChange(list, { do: 'add', name: 'p', pic: PNG }, admin).error, /PNG or GIF/);
  assert.match(
    emojiChange(
      Array.from({ length: EMOJI_MAX }, (_, i) => ({ name: `e${i}`, pic: PNG })),
      { do: 'add', name: 'p1', pic: PNG },
      admin
    ).error,
    /50 emoji/
  );
  assert.deepEqual(emojiChange(list, { do: 'remove', name: 'g1' }, admin).emoji, []);
  assert.match(emojiChange(list, { do: 'remove', name: 'nope' }, admin).error, /no :nope:/);
  const m = { id: 1, channel: 'general', from: 2, name: 'a', text: 'hi' };
  const react = (emoji, names) => messageChange(m, { t: 'react', channel: 'general', id: 1, emoji }, { id: 3, name: 'b' }, undefined, names);
  assert.deepEqual(react(':g1:', ['g1']).entry.reactions, { ':g1:': ['b'] });
  assert.equal(react(':g1:', []).error, 'Unknown reaction.'); // not this room's
  assert.equal(react(':g1:').error, 'Unknown reaction.');

  const df = path.join(fs.mkdtempSync(path.join(os.tmpdir(), 'ping-floyd-')), 'chat.json');
  let host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile: df });
  await host.ready;
  try {
    const a = client();
    await a.join('host', 'pw');
    assert.deepEqual((await a.next('welcome')).emoji, []);
    const b = client();
    await b.join('bob', 'pw');
    const wb = await b.next('welcome');
    a.send({ t: 'admin', do: 'unadmin', id: wb.id }); // both are on this machine: bob is an admin until then
    await b.next('notice');
    b.send({ t: 'emoji', do: 'add', name: 'bobface', pic: PNG });
    assert.match((await b.next('notice')).text, /Only room admins/);
    a.send({ t: 'emoji', do: 'add', name: 'party', pic: PNG });
    assert.deepEqual((await b.next('emoji')).emoji, [{ name: 'party', pic: PNG }]);
    a.send({ t: 'chat', channel: 'general', text: 'hi :party:' });
    const hi = (await b.next('chat')).msg;
    b.send({ t: 'react', channel: 'general', id: hi.id, emoji: ':party:' });
    assert.deepEqual((await a.next('update')).msg.reactions, { ':party:': ['bob'] });
    b.send({ t: 'react', channel: 'general', id: hi.id, emoji: ':nope:' });
    assert.equal((await b.next('notice')).text, 'Unknown reaction.');
    a.send({ t: 'emoji', do: 'add', name: 'gif', pic: GIF });
    await b.next('emoji');
    a.send({ t: 'emoji', do: 'remove', name: 'party' });
    assert.deepEqual((await b.next('emoji')).emoji, [{ name: 'gif', pic: GIF }]);
    a.ws.close();
    b.ws.close();
    await host.close();

    assert.deepEqual(stored(df)['!emoji'], [{ name: 'gif', pic: GIF }]); // kept apart from the channels
    host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile: df });
    await host.ready;
    const c = client();
    await c.join('carol', 'pw');
    const wc = await c.next('welcome');
    assert.deepEqual([wc.emoji, wc.channels], [[{ name: 'gif', pic: GIF }], ['general', 'random']]);
    c.ws.close();
  } finally {
    await host.close();
  }
});

test('jam rules: a region moves to another track, and a copy shares its file (#1119, #1117)', () => {
  const { jamChange } = require('../shared/rules.ts');
  const me = { id: 1, name: 'alice' };
  const song = {
    id: 's1', name: 'T', bpm: 120, beats: 4, by: 'alice', next: 10,
    tracks: [
      { id: 1, name: 'Gtr', by: 'alice', clips: [{ id: 2, blob: 'b1', ext: 'wav', size: 100, by: 'alice', start: 0, in: 0, length: 96000 }] },
      { id: 4, name: 'Bass', by: 'alice', clips: [] },
      { id: 5, name: 'Keys', by: 'alice', sound: { kind: 'synth' }, clips: [] }
    ]
  };
  const j = (m, locks = []) => jamChange([song], { song: 's1', ...m }, me, { locks });
  const ids = (r) => r.song.tracks.map((t) => t.clips.map((c) => [c.id, c.start]));
  assert.deepEqual(ids(j({ do: 'clip', track: 1, clip: 2, start: 48000, to: 4 })), [[], [[2, 48000]], []]);
  assert.match(j({ do: 'clip', track: 1, clip: 2, to: 5 }).error, /plays an instrument/);
  assert.equal(j({ do: 'clip', track: 1, clip: 2, to: 9 }).error, 'That track is gone.');
  const other = [{ id: 2, name: 'bob', song: 's1', tracks: [4], takes: 1 }];
  assert.match(j({ do: 'clip', track: 1, clip: 2, to: 4 }, other).error, /bob is recording on “Bass”/);
  const c = j({ do: 'copy', track: 1, clip: 2, start: 200000, to: 4 });
  assert.equal(c.song.next, 11);
  assert.deepEqual(c.song.tracks[1].clips.map((x) => [x.id, x.blob, x.start]), [[10, 'b1', 200000]]);
  assert.equal(c.song.tracks[0].clips.length, 1, 'the original stays');
  assert.match(j({ do: 'copy', track: 1, clip: 2, start: -5 }).error, /before the song/);
  assert.match(j({ do: 'copy', track: 1, clip: 2, start: 0, to: 5 }).error, /plays an instrument/);
});

test('jam rules: the timeline doc (tracks, mix, clips, loop lanes), who may delete, upload limits, room full, the record lock', () => {
  const { JAM, jamChange, jamAdd, jamList, jamShown, jamSongFor, jamLocksOf, recOf, ownerKeyOf, ownerKeysOf } = require('../shared/rules.ts');
  const alice = { id: 1, name: 'alice' },
    bob = { id: 2, name: 'bob' },
    admin = { id: 3, name: 'ann', admin: true };
  const now = 1000;
  let songs = [];
  const apply = (c) => {
    assert.ok(!c.error, c.error);
    songs = c.removed ? songs.filter((s) => s.id !== c.removed) : [...songs.filter((s) => s.id !== c.song.id), c.song];
    return c;
  };
  const s = apply(jamChange(songs, { do: 'new', name: ' Riff\u0000 ', bpm: 97.4, beats: 3 }, alice, { now })).song;
  assert.deepEqual([s.name, s.bpm, s.beats, s.by, s.tracks], ['Riff', 97, 3, 'alice', []]);
  assert.match(jamChange(songs, { do: 'edit', song: s.id, beats: 13 }, bob).error, /1 to 12/);
  assert.match(jamChange(songs, { do: 'edit', song: s.id, bpm: 400 }, bob).error, /30 to 300/);
  apply(jamChange(songs, { do: 'edit', song: s.id, bpm: 120, beats: 4 }, bob)); // anyone edits
  apply(jamChange(songs, { do: 'addtrack', song: s.id }, bob));
  let t = songs[0].tracks[0];
  assert.deepEqual([t.name, t.by, t.gain, t.pan, t.stereo, t.mute, t.clips], ["bob's track", 'bob', 1, 0, true, false, []]);
  apply(jamChange(songs, { do: 'track', song: s.id, track: t.id, gain: 9, pan: -0.25, stereo: false, mute: 'yes', name: 'Bass' }, alice));
  t = songs[0].tracks[0];
  assert.deepEqual([t.name, t.gain, t.pan, t.stereo, t.mute], ['Bass', 2, -0.25, false, false], 'clamped, and only booleans');
  // its EQ (song data, #515): the mixer's checks (presets.js eqOf), kept only off flat; anything but an object refused
  apply(jamChange(songs, { do: 'track', song: s.id, track: t.id, eq: { low: 20, mid: -3.3, freq: 3000, hp: 80, x: 1 } }, bob));
  assert.deepEqual(songs[0].tracks[0].eq, { low: 12, mid: -3.5, freq: 3000, high: 0, hp: 80 });
  assert.match(jamChange(songs, { do: 'track', song: s.id, track: t.id, eq: 'loud' }, bob).error, /EQ/);
  apply(jamChange(songs, { do: 'track', song: s.id, track: t.id, eq: { freq: 300 } }, bob));
  assert.ok(!('eq' in songs[0].tracks[0]), 'flat: none');

  // uploads: a take into a track, a file as a new track; checked before the ticket and again when the bytes are in
  const take = { do: 'upload', song: s.id, track: t.id, ext: 'flac', size: 1000, start: 48000, in: 128, length: 96000 };
  assert.match(jamChange(songs, { ...take, ext: 'exe' }, alice).error, /FLAC/);
  assert.match(jamChange(songs, { ...take, size: JAM.FILE_MAX + 1 }, alice).error, /50 MB/);
  assert.match(jamChange(songs, { ...take, start: -1 }, alice).error, /no place/);
  assert.match(jamChange(songs, { ...take, lanes: [{ start: 0, in: 0, length: 0 }] }, alice).error, /no place/);
  assert.match(jamChange(songs, { ...take, track: 99 }, alice).error, /gone/);
  assert.match(jamChange(songs, take, alice, { roomMax: 500 }).error, /room is full/);
  // a loop take: three passes in one file, the last one plays
  const lanes = [0, 1, 2].map((k) => ({ start: 96000, in: 128 + k * 96000, length: 96000 }));
  const up = jamChange(songs, { ...take, lanes }, alice).upload;
  assert.deepEqual([up.track, up.ext, up.start, up.in, up.lanes.length], [t.id, 'flac', 48000, 128, 3]);
  apply(jamAdd(songs, up, 'blob-1', alice, { now }));
  let c = songs[0].tracks[0].clips[0];
  assert.deepEqual([c.blob, c.by, c.lane, c.start, c.in, c.length], ['blob-1', 'alice', 2, 96000, 128 + 2 * 96000, 96000]);
  apply(jamChange(songs, { do: 'clip', song: s.id, track: t.id, clip: c.id, lane: 0 }, bob));
  c = songs[0].tracks[0].clips[0];
  assert.deepEqual([c.lane, c.in], [0, 128]);
  assert.match(jamChange(songs, { do: 'clip', song: s.id, track: t.id, clip: c.id, lane: 3 }, bob).error, /pass/);
  apply(jamChange(songs, { do: 'clip', song: s.id, track: t.id, clip: c.id, start: 100000 }, bob)); // moves its lanes too
  c = songs[0].tracks[0].clips[0];
  assert.deepEqual([c.start, c.lanes.map((l) => l.start)], [100000, [100000, 100000, 100000]]);
  assert.match(jamChange(songs, { do: 'clip', song: s.id, track: t.id, clip: c.id, start: -5 }, bob).error, /before the song/);
  // an imported file: a new track named after it (and the track it named went meanwhile: a new one too)
  const imp = jamChange(songs, { do: 'upload', song: s.id, name: 'Drums', ext: 'mp3', size: 10, start: 0, in: 0, length: 4800 }, bob).upload;
  apply(jamAdd(songs, imp, 'blob-2', bob));
  assert.deepEqual(
    songs[0].tracks.map((x) => [x.name, x.clips.map((y) => y.blob)]),
    [
      ['Bass', ['blob-1']],
      ['Drums', ['blob-2']]
    ]
  );
  assert.equal(new Set(songs[0].tracks.flatMap((x) => [x.id, ...x.clips.map((y) => y.id)])).size, 4, 'ids are never reused');
  assert.deepEqual(
    jamList(songs).map((x) => [x.name, x.beats, x.trackCount]),
    [['Riff', 4, 2]]
  );
  // the track order: exactly a permutation of the song's track ids (anyone); each track keeps its clips
  const [ta, tb] = songs[0].tracks.map((x) => x.id);
  for (const tracks of [[ta], [ta, ta], [ta, tb, 99], [tb, String(ta)], 'x', null, [{}, {}]]) {
    assert.match(jamChange(songs, { do: 'order', song: s.id, tracks }, bob).error, /changed meanwhile/, JSON.stringify(tracks));
  }
  apply(jamChange(songs, { do: 'order', song: s.id, tracks: [tb, ta] }, bob));
  assert.deepEqual(
    songs[0].tracks.map((x) => [x.name, x.clips.map((y) => y.blob)]),
    [
      ['Drums', ['blob-2']],
      ['Bass', ['blob-1']]
    ]
  );
  apply(jamChange(songs, { do: 'order', song: s.id, tracks: [ta, tb] }, bob));

  // deletes: a take by its recorder or an admin; a track with others' takes only by an admin; a song by its maker or an admin
  const drums = songs[0].tracks[1];
  assert.match(jamChange(songs, { do: 'delclip', song: s.id, track: t.id, clip: c.id }, bob).error, /recorded it/);
  assert.match(jamChange(songs, { do: 'deltrack', song: s.id, track: t.id }, bob).error, /admin/);
  assert.match(jamChange(songs, { do: 'delsong', song: s.id }, bob).error, /made the song/);
  assert.deepEqual(apply(jamChange(songs, { do: 'deltrack', song: s.id, track: drums.id }, bob)).freed, ['blob-2']);
  assert.deepEqual(apply(jamChange(songs, { do: 'delclip', song: s.id, track: t.id, clip: c.id }, admin)).freed, ['blob-1']);

  // an older app's record lock (no tracks): its whole song; everyone else's changes there (and their lock) are refused
  // until it goes; other songs and new songs stay open (track locks: the next test)
  assert.deepEqual(jamChange(songs, { do: 'lock', song: s.id }, bob, { now }).lock, { song: s.id, since: now });
  const members = [{ ...alice }, { ...bob, jamLock: { song: s.id, since: now } }];
  const locks = jamLocksOf(members, now + 1000);
  assert.deepEqual(locks, [{ id: 2, name: 'bob', song: s.id, tracks: null, takes: 0 }]);
  for (const msg of [
    { do: 'lock', song: s.id },
    { do: 'lock', song: s.id, tracks: [] },
    { do: 'edit', song: s.id, bpm: 90 },
    { do: 'edit', song: s.id, name: 'x' },
    { do: 'addtrack', song: s.id },
    { do: 'track', song: s.id, track: t.id, gain: 1 },
    { ...take, track: undefined }
  ]) {
    assert.match(jamChange(songs, msg, alice, { locks }).error, /bob is recording/, msg.do);
  }
  assert.ok(jamChange(songs, { do: 'new' }, alice, { locks }).song, 'a new song is open');
  const other = jamChange(songs, { do: 'new' }, alice, { now }).song;
  assert.ok(jamChange([...songs, other], { do: 'addtrack', song: other.id }, alice, { locks }).song, 'other songs are open');
  assert.match(jamChange(songs, { do: 'delsong', song: s.id }, admin, { locks }).error, /bob is recording/, 'admins too');
  assert.ok(jamChange(songs, { ...take, track: undefined }, bob, { locks }).upload, 'the recorder may');
  assert.ok(jamChange(songs, { do: 'unlock' }, bob, { locks }).unlock);
  assert.deepEqual(jamLocksOf(members, now + JAM.LOCK_MS + 1), [], 'a stuck lock expires');
  assert.deepEqual(jamLocksOf([alice, bob]), []);
  // the roster's rec (older apps read only it) and recTracks: gone with an expired lock too
  assert.deepEqual(recOf({ jamLock: { song: 'x', since: Date.now() } }), { rec: 'x' });
  assert.deepEqual(recOf({ jamLock: { song: 'x', tracks: [], takes: 1, since: Date.now() } }), { rec: 'x', recTracks: [] });
  assert.deepEqual(recOf({ jamLock: { song: 'x', since: Date.now() - JAM.LOCK_MS - 1 } }), {});
  assert.deepEqual(recOf({}), {});

  // ownership: byKey (the hash of an install's ownerKey) when the item has one, else the name
  const uuid = crypto.randomUUID();
  assert.deepEqual(['a'.repeat(22), 'b'.repeat(64), uuid, 'a'.repeat(21), 'b'.repeat(65), 'has space in it 0123456', 7].map(ownerKeyOf), [
    'a'.repeat(22),
    'b'.repeat(64),
    uuid,
    null,
    null,
    null,
    null
  ]);
  songs = [];
  const real = { id: 4, name: 'dave', byKey: 'k-dave' },
    fake = { id: 5, name: 'dave', byKey: 'k-other' },
    keyless = { id: 6, name: 'dave' };
  const ds = apply(jamChange(songs, { do: 'new', name: 'Mine' }, real)).song;
  apply(jamChange(songs, { do: 'addtrack', song: ds.id }, real));
  const dt = songs[0].tracks[0];
  apply(jamAdd(songs, jamChange(songs, { ...take, song: ds.id, track: dt.id }, real).upload, 'blob-d', real));
  const dc = songs[0].tracks[0].clips[0];
  assert.deepEqual([ds.byKey, dt.byKey, dc.byKey, dc.by], ['k-dave', 'k-dave', 'k-dave', 'dave']);
  for (const who of [fake, keyless]) {
    assert.match(jamChange(songs, { do: 'delclip', song: ds.id, track: dt.id, clip: dc.id }, who).error, /recorded it/);
    assert.match(jamChange(songs, { do: 'deltrack', song: ds.id, track: dt.id }, who).error, /admin/);
    assert.match(jamChange(songs, { do: 'delsong', song: ds.id }, who).error, /made the song/);
  }
  assert.ok(jamChange(songs, { do: 'delsong', song: ds.id }, { ...fake, admin: true }).removed, 'admins still can');
  // signed in to an account (account.js): the account's key, and the install's own as an older one (byKeys)
  assert.ok(jamChange(songs, { do: 'delsong', song: ds.id }, { ...fake, byKeys: ['k-x', 'k-dave'] }).removed);
  assert.match(jamChange(songs, { do: 'delsong', song: ds.id }, { ...fake, byKeys: ['k-x'] }).error, /made the song/);
  assert.deepEqual([undefined, 'x', [7, 'a'.repeat(22), 'short', 'a'.repeat(22), 'b'.repeat(22), 'c'.repeat(22)]].map(ownerKeysOf), [[], [], ['a'.repeat(22), 'b'.repeat(22)]]);
  // what goes out (jamSong, #317): no byKey anywhere, and mine: each member's own ids (a take folder's takes by their file)
  const lane = (blob, by, byKey) => ({ start: 0, in: 0, length: 1, blob, by, byKey });
  const folder = { ...dc, lanes: [lane('blob-d', 'dave', 'k-dave'), lane('blob-e', 'erin', 'k-erin'), { start: 1, in: 0, length: 1 }], lane: 0 };
  const fs2 = { ...songs[0], tracks: [{ ...dt, clips: [folder, { id: 98, by: 'dave', blob: 'blob-old' }] }] }; // 98: from before byKey
  assert.ok(!JSON.stringify(jamShown(fs2)).includes('byKey') && JSON.stringify(fs2).includes('k-erin'));
  assert.deepEqual(jamSongFor(fs2, real).mine, [ds.id, dt.id, dc.id, 98, 'blob-d']);
  assert.deepEqual(
    [fake, keyless, { id: 7, name: 'erin', byKey: 'k-erin' }].map((m) => jamSongFor(fs2, m).mine),
    [[98], [98], ['blob-e']]
  );
  assert.deepEqual({ ...jamSongFor(fs2, real, jamShown(fs2)), mine: 0 }, { ...jamShown(fs2), mine: 0 });
  assert.deepEqual(jamChange(songs, { do: 'deltrack', song: ds.id, track: dt.id }, { ...real, name: 'renamed' }).freed, ['blob-d']);
  assert.deepEqual(jamChange(songs, { do: 'delsong', song: ds.id }, real).freed, ['blob-d']);
});

test('jam rules: song notes (text with its line breaks, anyone, ≤ 4000 characters) and Duplicate song (its blobs shared, freed with the last song)', () => {
  const { JAM, jamChange, jamAdd, jamMove } = require('../shared/rules.ts');
  const alice = { id: 1, name: 'alice', byKey: 'k-alice' },
    bob = { id: 2, name: 'bob' };
  let songs = [];
  const apply = (c) => {
    assert.ok(!c.error, c.error);
    songs = c.removed ? songs.filter((s) => s.id !== c.removed) : [...songs.filter((s) => s.id !== c.song.id), c.song];
    return c;
  };
  const s = apply(jamChange(songs, { do: 'new', name: 'Riff' }, alice, { now: 1 })).song;
  const notes = () => songs.find((x) => x.id === s.id).text;
  // notes: line breaks kept (CRLF to LF), other control and bidi characters become spaces, the end trimmed; anyone, even during a take
  const locks = [{ id: 3, name: 'carol', song: s.id, tracks: [], takes: 1 }];
  apply(jamChange(songs, { do: 'edit', song: s.id, text: 'Verse: Am F C G\r\nChorus\u0000x2\u202e\tend  \n\n' }, bob, { locks }));
  assert.equal(notes(), 'Verse: Am F C G\nChorus x2  end');
  apply(jamChange(songs, { do: 'edit', song: s.id, name: 'Riff 2' }, bob));
  assert.equal(notes(), 'Verse: Am F C G\nChorus x2  end', 'a rename keeps them');
  assert.ok(jamChange(songs, { do: 'edit', song: s.id, text: '😀'.repeat(4000) }, bob).song, '4000 characters (not UTF-16 units)');
  for (const text of ['é'.repeat(4001), 5, null]) assert.match(jamChange(songs, { do: 'edit', song: s.id, text }, bob).error, /up to 4000 characters/);
  apply(jamChange(songs, { do: 'edit', song: s.id, text: ' \n ' }, bob));
  assert.ok(!('text' in JSON.parse(JSON.stringify(songs[0]))), 'cleared: no text kept');
  apply(jamChange(songs, { do: 'edit', song: s.id, text: 'Intro x4' }, bob));

  // Duplicate song (anyone): the copy is its maker's, with the same tracks and notes, playing the same blob
  apply(jamChange(songs, { do: 'addtrack', song: s.id }, alice));
  const t = songs[0].tracks[0],
    take = { do: 'upload', song: s.id, track: t.id, ext: 'flac', size: 1000, start: 0, in: 0, length: 4800 };
  apply(jamAdd(songs, jamChange(songs, take, alice).upload, 'blob-1', alice));
  const copy = apply(jamChange(songs, { do: 'dupsong', song: s.id }, bob, { now: 5 })).song,
    orig = songs.find((x) => x.id === s.id);
  assert.deepEqual([copy.name, copy.by, copy.byKey, copy.ts, copy.changed, copy.text, copy.id !== s.id], ['Riff 2 copy', 'bob', undefined, 5, 5, 'Intro x4', true]);
  assert.deepEqual(copy.tracks, orig.tracks);
  const moved = jamMove(songs, { song: s.id, track: t.id, clip: orig.tracks[0].clips[0].id, blob: 'blob-1' }, 'drive-1');
  assert.deepEqual([moved.freed, moved.song.tracks[0].clips[0].blob], [[], 'drive-1'], 'moving the original to the Drive keeps the blob the copy plays');
  assert.equal(jamChange([{ ...orig, name: 'n'.repeat(40) }], { do: 'dupsong', song: s.id }, bob).song.name, `${'n'.repeat(35)} copy`, 'a long name keeps " copy"');
  assert.ok(jamChange(songs, { ...take, song: copy.id, track: undefined, name: 'x' }, bob, { roomMax: 2000 }).upload, 'the shared blob counts once against the room');
  assert.match(jamChange(songs, { do: 'delsong', song: copy.id }, alice).error, /made the song/, "the copy is bob's");
  assert.deepEqual(apply(jamChange(songs, { do: 'delsong', song: s.id }, alice)).freed, [], 'the copy still plays it');
  assert.deepEqual(apply(jamChange(songs, { do: 'delsong', song: copy.id }, bob)).freed, ['blob-1'], 'freed with the last song');
  assert.match(jamChange(songs, { do: 'dupsong', song: s.id }, bob).error, /gone/);
  songs = Array.from({ length: JAM.SONGS }, (_, k) => ({ ...copy, id: `s${k}` }));
  assert.match(jamChange(songs, { do: 'dupsong', song: 's0' }, bob).error, /holds 20 songs/);
});

test('jam rules: track locks (several recorders; their tracks, the tempo and the song held; room kept for their takes)', () => {
  const { JAM, jamChange, jamAdd, jamMove, jamLocksOf } = require('../shared/rules.ts');
  const alice = { id: 1, name: 'alice' },
    bob = { id: 2, name: 'bob' },
    admin = { id: 3, name: 'ann', admin: true };
  const now = 5000;
  let songs = [];
  const apply = (c) => {
    assert.ok(!c.error, c.error);
    songs = [...songs.filter((s) => s.id !== c.song.id), c.song];
    return c;
  };
  const s = apply(jamChange(songs, { do: 'new', name: 'Locks' }, alice, { now })).song;
  apply(jamChange(songs, { do: 'addtrack', song: s.id, name: 'Gtr' }, alice));
  apply(jamChange(songs, { do: 'addtrack', song: s.id, name: 'Bass' }, bob));
  const [A, B] = songs[0].tracks.map((t) => t.id);
  const lanes = [0, 1].map((k) => ({ start: 0, in: k * 96000, length: 96000 }));
  const put = (track, blob, who, more = {}) =>
    apply(jamAdd(songs, jamChange(songs, { do: 'upload', song: s.id, track, ext: 'flac', size: 10, start: 0, in: 0, length: 96000, ...more }, who).upload, blob, who));
  put(A, 'a-1', alice, { lanes });
  put(B, 'b-1', bob);
  const clipOn = (id) => songs[0].tracks.find((t) => t.id === id).clips[0].id;
  const [ca, cb] = [clipOn(A), clipOn(B)];

  // alice records two strips: one onto Gtr (armed), one onto a new track
  assert.match(jamChange(songs, { do: 'lock', song: s.id, tracks: 'x' }, alice).error, /Bad tracks/);
  assert.match(jamChange(songs, { do: 'lock', song: s.id, tracks: [A], takes: 0 }, alice).error, /Bad tracks/);
  assert.match(jamChange(songs, { do: 'lock', song: s.id, tracks: [99] }, alice).error, /track is gone/);
  const al = jamChange(songs, { do: 'lock', song: s.id, tracks: [A, A], takes: 2 }, alice, { now }).lock;
  assert.deepEqual(al, { song: s.id, tracks: [A], takes: 2, since: now });
  let locks = jamLocksOf([{ ...alice, jamLock: al }, bob], now + 1);
  assert.deepEqual(locks, [{ id: 1, name: 'alice', song: s.id, tracks: [A], takes: 2 }]);
  const as = (who, msg) => jamChange(songs, { song: s.id, ...msg }, who, { locks, drive: true });

  // refused on her track, for admins too: its takes (edits, retakes into them, moves), the track, the tempo and meter, the song
  for (const msg of [
    { do: 'clip', track: A, clip: ca, start: 48000 },
    { do: 'clip', track: A, clip: ca, lane: 0 },
    { do: 'copy', track: A, clip: ca, start: 48000 },
    { do: 'split', track: A, clip: ca, at: 48000 },
    { do: 'join', track: A, clip: ca, with: ca },
    { do: 'delclip', track: A, clip: ca },
    { do: 'dellane', track: A, clip: ca, lane: 0 },
    { do: 'deltrack', track: A },
    { do: 'upload', track: A, ext: 'wav', size: 10, start: 0, in: 0, length: 10 },
    { do: 'upload', track: A, into: ca, ext: 'wav', size: 10, start: 0, in: 0, length: 10 },
    { do: 'upload', track: A, clip: ca, blob: 'a-1' }
  ]) {
    for (const who of [bob, admin]) assert.match(as(who, msg).error, /alice is recording on “Gtr”/, `${msg.do} ${who.name}`);
  }
  for (const msg of [{ do: 'edit', bpm: 90 }, { do: 'edit', beats: 3 }, { do: 'delsong' }]) assert.match(as(admin, msg).error, /alice is recording/, JSON.stringify(msg));
  assert.match(as(bob, { do: 'lock', tracks: [A] }).error, /alice is recording on that track/);
  assert.match(as(bob, { do: 'lock' }).error, /alice is recording/, "an older app can't lock the song");
  // open: her track's mix and name, the song's name, other tracks' takes, uploads and moves, new tracks, other songs, her own edits
  for (const msg of [
    { do: 'track', track: A, gain: 0.5, pan: 0.2, mute: true, name: 'G' },
    { do: 'edit', name: 'Renamed', bpm: s.bpm },
    { do: 'clip', track: B, clip: cb, start: 48000 },
    { do: 'split', track: B, clip: cb, at: 48000 },
    { do: 'copy', track: B, clip: cb, start: 48000 },
    { do: 'addtrack' },
    { do: 'upload', track: B, ext: 'wav', size: 10, start: 0, in: 0, length: 10 },
    { do: 'upload', ext: 'wav', size: 10, start: 0, in: 0, length: 10 },
    { do: 'upload', track: B, clip: cb, blob: 'b-1' }
  ]) {
    assert.ok(!as(bob, msg).error, `${msg.do}: ${as(bob, msg).error}`);
  }
  assert.ok(jamChange([...songs, { ...s, id: 'other' }], { do: 'edit', song: 'other', bpm: 90 }, bob, { locks }).song, "another song's tempo");
  assert.ok(as(alice, { do: 'clip', track: A, clip: ca, start: 48000 }).song, 'the recorder may');
  // a move landing on the Drive: refused on her track only
  assert.match(jamMove(songs, { id: 2, song: s.id, track: A, clip: ca, blob: 'a-1' }, 'drv', { locks }).error, /alice is recording/);
  assert.ok(jamMove(songs, { id: 2, song: s.id, track: B, clip: cb, blob: 'b-1' }, 'drv', { locks }).song);
  assert.ok(jamMove(songs, { id: 1, song: s.id, track: A, clip: ca, blob: 'a-1' }, 'drv', { locks }).song, 'hers');

  // bob records at the same time, on his own track: both locks hold
  const bl = as(bob, { do: 'lock', tracks: [B], takes: 1 }).lock;
  assert.deepEqual(bl.tracks, [B]);
  locks = jamLocksOf(
    [
      { ...alice, jamLock: al },
      { ...bob, jamLock: bl }
    ],
    now + 1
  );
  assert.equal(locks.length, 2);
  assert.match(as(alice, { do: 'clip', track: B, clip: cb, start: 48000 }).error, /bob is recording on “Bass”/);
  assert.match(as(admin, { do: 'edit', bpm: 90 }).error, /is recording/);

  // room for their takes: 13 more tracks make 15; alice's second take needs the 16th, so others can't take it
  for (let i = 0; i < 13; i++) apply(jamChange(songs, { do: 'addtrack', song: s.id }, admin));
  locks = jamLocksOf([{ ...alice, jamLock: al }], now + 1);
  assert.match(as(bob, { do: 'addtrack' }).error, /16 tracks, counting the takes being recorded/);
  assert.match(as(bob, { do: 'upload', ext: 'wav', size: 10, start: 0, in: 0, length: 10 }).error, /16 tracks, counting/);
  assert.match(as(bob, { do: 'lock', tracks: [], takes: 1 }).error, /16 tracks/, 'a take onto a new track');
  assert.ok(as(bob, { do: 'lock', tracks: [B], takes: 1 }).lock, 'onto his own track: no new track');
  assert.ok(jamChange(songs, { do: 'addtrack', song: s.id }, bob).song, 'free again once she stops');
  // and her two takes (two clips, two pieces): 125 clips + 2 is the cap, so others may add 1
  const fill = (n, comp) => {
    const t = songs[0].tracks.find((x) => x.id === B);
    const fake = Array.from({ length: n }, (_, i) => ({
      id: 1000 + i,
      blob: `f-${i}`,
      ext: 'wav',
      by: 'bob',
      size: 1,
      start: 0,
      in: 0,
      length: 10,
      ...(comp && { comp: Array.from({ length: comp }, (_, k) => ({ lane: 0, from: k })) })
    }));
    songs = [{ ...songs[0], tracks: songs[0].tracks.map((x) => (x === t ? { ...t, clips: [...t.clips, ...fake] } : x)) }];
  };
  fill(JAM.CLIPS - 3 - songs[0].tracks.flatMap((t) => t.clips).length);
  assert.equal(songs[0].tracks.flatMap((t) => t.clips).length, JAM.CLIPS - 3);
  assert.ok(as(bob, { do: 'split', track: B, clip: cb, at: 48000 }).song, 'the 126th');
  songs = [{ ...songs[0], tracks: songs[0].tracks.map((t) => (t.id === B ? { ...t, clips: [...t.clips, { ...t.clips[0], id: 2000 }] } : t)) }];
  assert.match(as(bob, { do: 'split', track: B, clip: cb, at: 48000 }).error, /128 takes, counting/);
  assert.match(as(bob, { do: 'upload', track: B, ext: 'wav', size: 10, start: 0, in: 0, length: 10 }).error, /128 takes, counting/);
  assert.ok(as(bob, { do: 'upload', track: B, into: cb, ext: 'wav', size: 10, start: 0, in: 0, length: 10 }).upload, 'a retake into a folder adds no clip');
  assert.match(jamChange(songs, { do: 'lock', song: s.id, tracks: songs[0].tracks.slice(0, 3).map((t) => t.id), takes: 3 }, alice).error, /128 takes/, 'nor may a lock promise more than fits');
  // and pieces: 510 played, her 2 make the cap
  songs = [{ ...songs[0], tracks: songs[0].tracks.map((t) => (t.id === B ? { ...t, clips: t.clips.slice(0, 1) } : t)) }];
  fill(1, JAM.SEGMENTS - 2 - songs[0].tracks.flatMap((t) => t.clips).length);
  assert.match(as(bob, { do: 'upload', track: B, ext: 'wav', size: 10, start: 0, in: 0, length: 10 }).error, /512 pieces at most, counting/);
});

test('jam rules: trim, gain, fades, comp, lane pick keeps a trim, split/join, track color, blob refcount, segment cap, old songs', () => {
  const { JAM, jamChange, jamAdd, jamMove } = require('../shared/rules.ts');
  const alice = { id: 1, name: 'alice' },
    bob = { id: 2, name: 'bob' };
  let songs = [];
  const apply = (c) => {
    assert.ok(!c.error, c.error);
    songs = c.removed ? songs.filter((s) => s.id !== c.removed) : [...songs.filter((s) => s.id !== c.song.id), c.song];
    return c;
  };
  const s = apply(jamChange(songs, { do: 'new', name: 'Edit me' }, alice)).song;
  apply(jamChange(songs, { do: 'addtrack', song: s.id }, alice));
  const t = songs[0].tracks[0];
  // a loop take: three passes of 96000 in one file (128 .. 288128), the last plays
  const lanes = [0, 1, 2].map((k) => ({ start: 96000, in: 128 + k * 96000, length: 96000 }));
  apply(jamAdd(songs, jamChange(songs, { do: 'upload', song: s.id, track: t.id, ext: 'flac', size: 1000, start: 96000, in: 128, length: 96000, lanes }, alice).upload, 'blob-1', alice));
  const clips = () => songs[0].tracks[0].clips;
  const id = clips()[0].id;
  const edit = (more, who = bob) => jamChange(songs, { do: 'clip', song: s.id, track: t.id, clip: id, ...more }, who);
  const clip = () => clips().find((c) => c.id === id);
  const win = (c = clip()) => [c.start, c.in, c.length];

  // trim (anyone): the window moves over the file, the lanes stay; never past what the room knows of the file
  apply(edit({ start: 120000, in: 128 + 2 * 96000 + 24000, length: 48000 }));
  assert.deepEqual([...win(), clip().end, clip().lanes[0].start], [120000, 216128, 48000, 288128, 96000]);
  assert.match(edit({ length: 96000 }).error, /past the end/, 'in + length past the last pass');
  assert.match(edit({ in: -1 }).error, /no place/);
  apply(edit({ length: 72000 })); // grows back up to the file's known end
  assert.deepEqual(win(), [120000, 216128, 72000]);
  // a lane pick keeps the trimmed window: in = lane.in + (start - lane.start)
  apply(edit({ lane: 0 }));
  assert.deepEqual([...win(), clip().lane], [120000, 128 + 24000, 72000, 0]);
  apply(edit({ lane: 1 }));
  assert.deepEqual(win(), [120000, 96128 + 24000, 72000]);
  // a window before the pass: cut (kept in time), never shifted
  apply(edit({ start: 50000, in: 128 + 96000 - 46000, length: 100000 }));
  apply(edit({ lane: 0 }));
  assert.deepEqual(win(), [95872, 0, 54128], 'the part before the file is cut, the rest stays in time');
  // an untrimmed window takes the whole pass, as older apps do
  apply(edit({ start: 96000, in: 128 + 96000, length: 96000 }));
  apply(edit({ lane: 1 }));
  apply(edit({ lane: 2 }));
  assert.deepEqual(win(), [96000, 192128, 96000]);
  // a move still takes the lanes with it
  apply(edit({ start: 100000 }));
  assert.deepEqual([clip().start, clip().in, clip().lanes.map((l) => l.start)], [100000, 192128, [100000, 100000, 100000]]);

  // gain: 0-4, clamped; fades: whole samples, together no longer than the take, shortened by a trim
  apply(edit({ gain: 9 }));
  assert.equal(clip().gain, JAM.GAIN_MAX);
  apply(edit({ gain: 0.5, fadeIn: 1000, fadeOut: 2000 }));
  assert.deepEqual([clip().gain, clip().fadeIn, clip().fadeOut], [0.5, 1000, 2000]);
  assert.match(edit({ fadeIn: 1.5 }).error, /whole number/);
  assert.match(edit({ fadeIn: -1 }).error, /whole number/);
  assert.match(edit({ fadeIn: 95000 }).error, /longer than the take/);
  apply(edit({ in: 192128 + 96000 - 1500, start: 100000 + 96000 - 1500, length: 1500 }));
  assert.deepEqual([clip().length, clip().fadeIn, clip().fadeOut], [1500, 1000, 500], 'the fade-in first, then what is left');
  apply(edit({ start: 100000, in: 192128, length: 96000, fadeIn: 0, fadeOut: 0, gain: 1 }));

  // comp: [{lane, from}], first at 0, rising, inside the take, lanes that exist, at most 32; null clears it
  const comp = [
    { lane: 0, from: 0 },
    { lane: 1, from: 30000 },
    { lane: 2, from: 60000 }
  ];
  for (const bad of [
    [{ lane: 0, from: 5 }],
    [
      { lane: 0, from: 0 },
      { lane: 1, from: 0 }
    ],
    [
      { lane: 0, from: 0 },
      { lane: 1, from: 96000 }
    ],
    [
      { lane: 0, from: 0 },
      { lane: 3, from: 10 }
    ],
    [],
    'x',
    [{ lane: 0, from: 0, extra: 1 }, null],
    Array.from({ length: 33 }, (_, i) => ({ lane: i % 3, from: i }))
  ])
    assert.match(edit({ comp: bad }).error, /comp/, JSON.stringify(bad));
  apply(edit({ comp: [...comp.slice(0, 1).map((x) => ({ ...x, extra: 'dropped' })), ...comp.slice(1)] }));
  assert.deepEqual(clip().comp, comp, 'only lane and from are kept');
  apply(edit({ lane: 1 }));
  assert.equal(clip().comp, undefined, 'a lane pick clears the comp');
  apply(edit({ comp }));
  apply(edit({ start: 100000 + 40000, in: 192128 + 40000, length: 40000 })); // a trim cuts the comp to the window
  assert.deepEqual(clip().comp, [
    { lane: 1, from: 0 },
    { lane: 2, from: 20000 }
  ]);
  apply(edit({ start: 100000, in: 192128, length: 96000 }));
  assert.deepEqual(
    clip().comp,
    [
      { lane: 1, from: 0 },
      { lane: 2, from: 60000 }
    ],
    'grown back: the first piece reaches the start'
  );
  apply(edit({ comp: null }));
  assert.equal(clip().comp, undefined);
  const plain = songs[0];

  // split (anyone): two clips on one blob; the first keeps the fade-in, the second the fade-out; a comp is cut
  apply(edit({ fadeIn: 100, fadeOut: 200, gain: 2, comp }));
  assert.match(jamChange(songs, { do: 'split', song: s.id, track: t.id, clip: id, at: 100000 }, bob).error, /inside/);
  assert.match(jamChange(songs, { do: 'split', song: s.id, track: t.id, clip: id, at: 196000 }, bob).error, /inside/);
  apply(jamChange(songs, { do: 'split', song: s.id, track: t.id, clip: id, at: 145000 }, bob));
  let [a, b] = clips();
  assert.match(jamChange(songs, { do: 'delclip', song: s.id, track: t.id, clip: b.id }, bob).error, /Only whoever/, "a split part is still its recorder's");
  assert.deepEqual([a.id, a.blob, a.start, a.in, a.length, a.fadeIn, a.fadeOut, a.gain, a.comp], [id, 'blob-1', 100000, 192128, 45000, 100, undefined, 2, comp.slice(0, 2)]);
  assert.deepEqual([b.blob, b.start, b.in, b.length, b.fadeIn, b.fadeOut, b.gain, b.lanes, b.by], ['blob-1', 145000, 237128, 51000, undefined, 200, 2, a.lanes, 'alice']);
  assert.deepEqual(b.comp, [
    { lane: 1, from: 0 },
    { lane: 2, from: 15000 }
  ]);
  assert.equal(songs[0].next, b.id + 1, 'a new id, never reused');
  // join (anyone): the halves back into one, the same take as before
  assert.match(jamChange(songs, { do: 'join', song: s.id, track: t.id, clip: id, with: 999 }, bob).error, /gone/);
  assert.match(jamChange(songs, { do: 'join', song: s.id, track: t.id, clip: id, with: id }, bob).error, /gone/);
  apply(jamChange(songs, { do: 'clip', song: s.id, track: t.id, clip: b.id, gain: 1 }, bob));
  assert.match(jamChange(songs, { do: 'join', song: s.id, track: t.id, clip: id, with: b.id }, bob).error, /same gain/);
  apply(jamChange(songs, { do: 'clip', song: s.id, track: t.id, clip: b.id, gain: 2 }, bob));
  apply(jamChange(songs, { do: 'clip', song: s.id, track: t.id, clip: b.id, start: 145001 }, bob));
  assert.match(jamChange(songs, { do: 'join', song: s.id, track: t.id, clip: id, with: b.id }, bob).error, /side by side/);
  apply(jamChange(songs, { do: 'clip', song: s.id, track: t.id, clip: b.id, start: 145000 }, bob));
  apply(jamChange(songs, { do: 'join', song: s.id, track: t.id, clip: b.id, with: id }, bob)); // either order
  assert.deepEqual(clips(), [{ ...plain.tracks[0].clips[0], fadeIn: 100, fadeOut: 200, gain: 2, comp }]);

  // refcount: deleting one half keeps the blob; deleting both frees it once; the room's caps count it once
  apply(edit({ fadeIn: 0, fadeOut: 0, gain: 1, comp: null }));
  apply(jamChange(songs, { do: 'split', song: s.id, track: t.id, clip: id, at: 150000 }, bob));
  [a, b] = clips();
  const up = { do: 'upload', song: s.id, ext: 'wav', size: 1000, start: 0, length: 10 };
  assert.ok(jamChange(songs, up, bob, { roomMax: 2000 }).upload, 'a split blob counts once against the room');
  assert.ok(jamChange(songs, { ...up, size: 1 }, alice, { memberMax: 1001 }).upload, 'and once against its maker');
  const del = (c, who = alice) => jamChange(songs, { do: 'delclip', song: s.id, track: t.id, clip: c.id }, who);
  assert.deepEqual([del(a).freed, del(a).trash], [[], []], 'the other half still plays it');
  assert.deepEqual(jamChange(songs, { do: 'delsong', song: s.id }, alice).freed, ['blob-1'], 'a song frees it once');
  assert.deepEqual(jamChange(songs, { do: 'deltrack', song: s.id, track: t.id }, alice).freed, ['blob-1']);
  apply(del(a));
  assert.deepEqual(apply(del(b)).freed, ['blob-1']);
  // on a Drive: trashed only when no clip plays it
  const drive = { ...b, id: 50, blob: 'drive-file', drive: true };
  songs = [{ ...songs[0], next: 51, tracks: [{ ...songs[0].tracks[0], clips: [drive] }] }];
  apply(jamChange(songs, { do: 'split', song: s.id, track: t.id, clip: 50, at: 160000 }, bob));
  assert.deepEqual(jamChange(songs, { do: 'delclip', song: s.id, track: t.id, clip: 50 }, alice).trash, []);
  const gone = jamChange(songs, { do: 'deltrack', song: s.id, track: t.id }, alice);
  assert.deepEqual([gone.freed, gone.trash], [[], ['drive-file']]);

  // a move to the Drive swaps every clip that plays the stored blob, and frees its rows once
  songs = [
    {
      ...songs[0],
      tracks: [
        {
          ...songs[0].tracks[0],
          clips: [
            { ...b, id: 60 },
            { ...b, id: 61, start: 200000 },
            { ...b, id: 62, blob: 'blob-2' }
          ]
        }
      ]
    }
  ];
  const moved = jamMove(songs, { id: 2, song: s.id, track: t.id, clip: 61, blob: 'blob-1' }, 'drive-1');
  assert.deepEqual(
    [moved.freed, moved.song.tracks[0].clips.map((c) => [c.blob, c.drive])],
    [
      ['blob-1'],
      [
        ['drive-1', true],
        ['drive-1', true],
        ['blob-2', undefined]
      ]
    ]
  );

  // track color: 0-11, anything else ignored
  apply(jamChange(songs, { do: 'track', song: s.id, track: t.id, color: 11 }, bob));
  apply(jamChange(songs, { do: 'track', song: s.id, track: t.id, color: 12 }, bob));
  apply(jamChange(songs, { do: 'track', song: s.id, track: t.id, color: 'red' }, bob));
  assert.equal(songs[0].tracks[0].color, 11);

  // the caps: a song plays JAM.SEGMENTS pieces (a comp's each count); a split is a take (JAM.CLIPS)
  const full = Array.from({ length: 32 }, (_, i) => ({ lane: i % 3, from: i * 1000 }));
  const many = Array.from({ length: JAM.SEGMENTS / 32 }, (_, i) => ({ ...b, id: 100 + i, comp: full }));
  songs = [{ ...songs[0], next: 200, tracks: [{ ...songs[0].tracks[0], clips: many }] }];
  assert.match(jamChange(songs, { ...up, size: 1 }, alice).error, /512 pieces/);
  assert.match(jamChange(songs, { do: 'split', song: s.id, track: t.id, clip: 100, at: 155500 }, bob).error, /512 pieces/);
  assert.ok(jamChange(songs, { do: 'split', song: s.id, track: t.id, clip: 100, at: 155000 }, bob).song, "on a piece's edge: no new piece");
  songs[0].tracks[0].clips = [{ ...many[0], comp: full.slice(0, 31) }, ...many.slice(1), { ...b, id: 120 }]; // 512 again
  assert.match(jamChange(songs, { do: 'clip', song: s.id, track: t.id, clip: 100, comp: full }, bob).error, /512 pieces/);
  // two uploads that raced past the cap (513): edits that add no piece still go; ones that add are refused
  songs[0].tracks[0].clips = [...many, { ...b, id: 121 }];
  assert.ok(jamChange(songs, { do: 'clip', song: s.id, track: t.id, clip: 121, gain: 0.5 }, bob).song, 'over the cap: a gain still changes');
  assert.ok(jamChange(songs, { do: 'clip', song: s.id, track: t.id, clip: 100, comp: full.slice(0, 2) }, bob).song, 'and a comp that drops pieces');
  assert.match(jamChange(songs, { do: 'split', song: s.id, track: t.id, clip: 100, at: 155500 }, bob).error, /512 pieces/);
  songs[0].tracks[0].clips = Array.from({ length: JAM.CLIPS }, (_, i) => ({ ...b, id: 100 + i }));
  assert.match(jamChange(songs, { do: 'split', song: s.id, track: t.id, clip: 100, at: 155000 }, bob).error, /128 takes/);

  // an older server's song (no end, gain, fades, comp, color) still edits, and fields it doesn't know stay
  songs = [
    {
      id: 'old',
      name: 'Old',
      bpm: 120,
      beats: 4,
      by: 'x',
      ts: 1,
      changed: 1,
      next: 3,
      tracks: [
        {
          id: 1,
          name: 'T',
          by: 'x',
          gain: 1,
          pan: 0,
          stereo: true,
          mute: false,
          clips: [{ id: 2, blob: 'old-blob', ext: 'wav', by: 'x', size: 10, ts: 1, start: 0, in: 0, length: 48000, future: 'kept' }]
        }
      ]
    }
  ];
  const old = (more) => jamChange(songs, { song: 'old', track: 1, clip: 2, ...more }, bob);
  assert.match(old({ do: 'clip', length: 48001 }).error, /past the end/, 'its window is all the room knows of the file');
  apply(old({ do: 'clip', start: 1000, gain: 0.5 }));
  apply(old({ do: 'split', at: 25000 }));
  assert.deepEqual(
    songs[0].tracks[0].clips.map((c) => [c.id, c.start, c.in, c.length, c.future, c.end]),
    [
      [2, 1000, 0, 24000, 'kept', 48000],
      [3, 25000, 24000, 24000, 'kept', 48000]
    ]
  );
  apply(old({ do: 'join', with: 3 }));
  assert.deepEqual(songs[0].tracks[0].clips, [{ id: 2, blob: 'old-blob', ext: 'wav', by: 'x', size: 10, ts: 1, start: 1000, in: 0, length: 48000, future: 'kept', gain: 0.5, end: 48000 }]);
  assert.match(old({ do: 'clip', comp: [{ lane: 0, from: 0 }] }).error, /comp/, 'no lanes: no comp');
});

test('jam markers: anyone adds, moves, renames and deletes them; whole beats, names cut to 24, 32 a song, junk refused', () => {
  const { JAM, jamChange } = require('../shared/rules.ts');
  const alice = { id: 1, name: 'alice' },
    bob = { id: 2, name: 'bob' };
  let song = jamChange([], { do: 'new', name: 'Riff' }, alice).song;
  const ch = (msg, me = bob, locks) => jamChange([song], { do: 'marker', song: song.id, ...msg }, me, { now: 5, locks });
  const ok = (msg, me) => {
    const r = ch(msg, me);
    assert.ok(!r.error, r.error);
    song = r.song;
    return r;
  };
  ok({ at: 16, name: ' Chorus\u0000is where the band comes in ' });
  ok({ at: 4 }); // no name: 'Marker'
  assert.deepEqual(
    song.markers,
    [
      { id: 2, at: 4, name: 'Marker' },
      { id: 1, at: 16, name: 'Chorus is where the band' }
    ],
    'sorted by beat, ids from next'
  );
  assert.deepEqual([song.next, song.changed], [3, 5]);
  ok({ marker: 1, at: 0 }, alice); // a move keeps the name
  ok({ marker: 2, name: 'Verse' }); // a rename keeps the place
  ok({ marker: 2, name: '  ' }); // a blank name keeps the old one
  assert.deepEqual(song.markers, [
    { id: 1, at: 0, name: 'Chorus is where the band' },
    { id: 2, at: 4, name: 'Verse' }
  ]);
  for (const at of [-1, 2.5, '8', null, song.bpm * 60 + 1, NaN]) assert.match(ch({ at }).error, /whole beat/, String(at)); // past an hour of the song
  assert.ok(!ch({ at: song.bpm * 60 }).error, 'an hour in is fine');
  for (const marker of [99, '1', null, {}]) assert.match(ch({ marker, at: 1 }).error, /gone/, JSON.stringify(marker));
  assert.match(ch({ del: true }).error, /gone/);
  assert.match(jamChange([song], { do: 'marker', song: 'nope', at: 1 }, bob).error, /song is gone/);
  assert.match(ch({ at: 1 }, bob, [{ id: 1, name: 'alice', song: song.id, tracks: null }]).error, /alice is recording/); // an older app's whole-song lock
  assert.ok(!ch({ at: 1 }, bob, [{ id: 1, name: 'alice', song: song.id, tracks: [], takes: 1 }]).error, 'a track lock leaves the markers open');
  ok({ marker: 1, del: true });
  assert.deepEqual(
    song.markers.map((m) => m.id),
    [2]
  );
  while (song.markers.length < JAM.MARKERS) ok({ at: song.markers.length });
  assert.match(ch({ at: 1 }).error, /32 markers/);
  ok({ marker: 2, at: 99 }); // a full song still moves its markers
  assert.ok(JSON.stringify(song.markers).length < 2000, 'a full set stays small in the song row');
});
test('song notes (#708): create, reply, resolve, edit, delete, caps, a note following its region, mine', () => {
  const { JAM, jamChange, jamAdd, jamSongFor, commentAt } = require('../shared/rules.ts');
  const alice = { id: 1, name: 'alice', byKey: 'ka' },
    bob = { id: 2, name: 'bob', byKey: 'kb' },
    admin = { id: 3, name: 'root', admin: true };
  let song = jamChange([], { do: 'new', name: 'Riff' }, alice).song;
  song = { ...song, next: 3, tracks: [{ id: 1, name: 'Gtr', by: 'alice', clips: [{ id: 2, blob: 'b', ext: 'wav', by: 'alice', size: 9, start: 48000, in: 1000, length: 96000 }] }] };
  const ch = (msg, me = bob) => jamChange([song], { do: 'comment', song: song.id, ...msg }, me, { now: 7, locks: [{ id: 1, name: 'alice', song: song.id, tracks: [1], takes: 1 }] });
  const ok = (msg, me) => {
    const r = ch(msg, me);
    assert.ok(!r.error, r.error);
    song = r.song;
  };
  ok({ at: 0, len: 48000, text: ' verse 2:\r\ndrums\u0000too busy @alice ', color: 3 }, bob); // during alice's take too
  ok({ at: 60000, track: 1, clip: 2, text: 'redo this solo' }, alice);
  assert.deepEqual(song.comments, [
    { id: 3, by: 'bob', byKey: 'kb', ts: 7, at: 0, len: 48000, text: 'verse 2:\ndrums too busy @alice', color: 3 },
    { id: 4, by: 'alice', byKey: 'ka', ts: 7, at: 12000, track: 1, clip: 2, text: 'redo this solo' } // from the region's start
  ]);
  assert.equal(commentAt(song, song.comments[1]), 60000);
  assert.deepEqual(jamSongFor(song, bob).mine, [3]);
  assert.ok(!JSON.stringify(jamSongFor(song, bob)).includes('ka'), 'no byKey goes out');
  // a move takes the note along, a trim (its window shifts) leaves it where it sounds; a ruler note stays put
  const move = (msg) => (song = jamChange([song], { do: 'clip', song: song.id, track: 1, clip: 2, ...msg }, alice, { now: 8 }).song);
  move({ start: 96000 });
  assert.deepEqual([commentAt(song, song.comments[0]), commentAt(song, song.comments[1])], [0, 108000]);
  move({ start: 97000, in: 2000, length: 95000 });
  assert.equal(commentAt(song, song.comments[1]), 108000);
  // split before the note: it goes with the right part (moving that part moves it); joined again, back on the whole
  const edit = (msg) => (song = jamChange([song], { song: song.id, track: 1, ...msg }, alice, { now: 8 }).song);
  edit({ do: 'split', clip: 2, at: 100000 });
  const right = song.tracks[0].clips[1].id;
  assert.deepEqual([song.comments[1].clip, commentAt(song, song.comments[1])], [right, 108000]);
  edit({ do: 'clip', clip: right, start: 101000 });
  assert.equal(commentAt(song, song.comments[1]), 109000);
  edit({ do: 'clip', clip: right, start: 100000 });
  edit({ do: 'join', clip: 2, with: right });
  assert.deepEqual([song.comments[1].clip, commentAt(song, song.comments[1])], [2, 108000]);
  // another pass of a take folder (its window over another part of the file) leaves it where it sounds too
  song.tracks[0].clips[0] = {
    ...song.tracks[0].clips[0],
    lanes: [
      { start: 97000, in: 2000, length: 95000 },
      { start: 90000, in: 50000, length: 99000 }
    ],
    lane: 0
  };
  edit({ do: 'clip', clip: 2, lane: 1 });
  assert.deepEqual([song.tracks[0].clips[0].start, commentAt(song, song.comments[1])], [90000, 108000]);
  edit({ do: 'clip', clip: 2, lane: 0 });
  // a retake folder's takes (each its own file, the same pre-roll `in`) that start at different places: the same
  const take = (start, length, blob) => ({ start, in: 2000, length, blob, ext: 'flac', size: 10, by: 'alice' });
  song.tracks[0].clips[0] = { ...song.tracks[0].clips[0], lanes: [take(97000, 95000, 'r1'), take(90000, 99000, 'r2')], lane: 0 };
  edit({ do: 'clip', clip: 2, lane: 1 });
  assert.deepEqual([song.tracks[0].clips[0].start, commentAt(song, song.comments[1])], [90000, 108000]);
  edit({ do: 'clip', clip: 2, lane: 0 });
  ok({ comment: 4, text: 'redo this solo' }, alice); // ids moved on: the note is still 4
  assert.match(ch({ comment: 4 }, alice).error, /Unknown note change/);
  // a MIDI region's bounce (its pre-roll is its `in`) leaves its notes where they were
  let m = jamChange([], { do: 'new', name: 'M' }, alice).song;
  m = jamChange([m], { do: 'midi', song: m.id, sound: { kind: 'keys' }, start: 48000, length: 48000 }, alice).song;
  const reg = m.tracks[0].clips[0];
  m = jamChange([m], { do: 'comment', song: m.id, track: m.tracks[0].id, clip: reg.id, at: 60000, text: 'x' }, alice).song;
  m = jamAdd([m], { song: m.id, track: m.tracks[0].id, bounce: reg.id, ext: 'flac', size: 10, pre: 4800, tail: 0, end: 60000, v: reg.v }, 'blob', alice).song;
  assert.deepEqual([m.tracks[0].clips[0].in, commentAt(m, m.comments[0])], [4800, 60000]);
  // replies and resolving: anyone; edit and delete: the writer or an admin
  ok({ comment: 4, reply: 'on it' });
  ok({ comment: 4, done: true });
  assert.deepEqual(song.comments[1].replies, [{ by: 'bob', byKey: 'kb', ts: 7, text: 'on it' }]);
  assert.deepEqual(song.comments[1].done, { by: 'bob', ts: 7 });
  ok({ comment: 4, done: false }, alice);
  assert.equal(song.comments[1].done, undefined);
  assert.match(ch({ comment: 4, text: 'mine now' }).error, /Only whoever wrote it/);
  assert.match(ch({ comment: 4, del: true }).error, /Only whoever wrote it/);
  ok({ comment: 4, text: 'redo the solo', color: 1 }, alice);
  assert.deepEqual([song.comments[1].text, song.comments[1].color, song.comments[1].edited], ['redo the solo', 1, true]);
  ok({ comment: 4, color: null }, admin);
  assert.equal(song.comments[1].color, undefined);
  // a move (an at alone): on a region it counts from its start, only the writer (or an admin), not an edit
  ok({ comment: 4, at: 120000 }, alice); // the region starts at 97000
  assert.deepEqual([song.comments[1].at, commentAt(song, song.comments[1]), song.comments[1].edited], [23000, 120000, true]);
  ok({ comment: 3, at: 5 }, bob);
  assert.deepEqual([song.comments[0].at, song.comments[0].edited], [5, undefined]);
  assert.match(ch({ comment: 4, at: 120000 }).error, /Only whoever wrote it/);
  assert.match(ch({ comment: 4, at: 96999 }, alice).error, /no place/); // before its region
  assert.match(ch({ comment: 3, at: -1 }, bob).error, /no place/);
  // junk
  for (const m of [{ text: '' }, { text: '   ' }, { text: 'x'.repeat(501) }, { text: 5 }]) assert.match(ch({ at: 0, ...m }).error, /500 characters/, JSON.stringify(m));
  for (const m of [{ at: -1 }, { at: 1.5 }, { at: '9' }, { at: 0, len: -1 }]) assert.match(ch({ text: 'x', ...m }).error, /no place/, JSON.stringify(m));
  assert.match(ch({ at: 0, text: 'x', color: 12 }).error, /color/);
  assert.match(ch({ at: 0, text: 'x', track: 9 }).error, /track is gone/);
  assert.match(ch({ at: 0, text: 'x', track: 1, clip: 9 }).error, /take is gone/);
  assert.match(ch({ at: 0, text: 'x', track: 1, clip: 2 }).error, /no place/, 'before its recording');
  for (const comment of [99, '3', null]) assert.match(ch({ comment, reply: 'x' }).error, /gone/);
  // the region goes: its note stays where it was, on its track; the track goes: the whole song's
  const at = commentAt(song, song.comments[1]);
  song = jamChange([song], { do: 'delclip', song: song.id, track: 1, clip: 2 }, alice, { now: 9 }).song;
  assert.deepEqual([song.comments[1].at, song.comments[1].track, song.comments[1].clip], [at, 1, undefined]);
  song = jamChange([song], { do: 'deltrack', song: song.id, track: 1 }, alice, { now: 9 }).song;
  assert.deepEqual([song.comments[1].at, song.comments[1].track], [at, undefined]);
  ok({ comment: 3, del: true }, admin);
  assert.deepEqual(
    song.comments.map((n) => n.id),
    [4]
  );
  // caps: replies a note, notes a song, and all their text together
  for (let i = 0; i < JAM.REPLIES - 1; i++) ok({ comment: 4, reply: `r${i}` });
  assert.match(ch({ comment: 4, reply: 'one more' }).error, /20 replies/);
  while (song.comments.length < JAM.COMMENTS) ok({ at: song.comments.length, text: 'n' });
  assert.match(ch({ at: 0, text: 'x' }).error, /200 notes/);
  song = { ...song, comments: song.comments.slice(0, 170).map((n) => ({ ...n, text: 'x'.repeat(JAM.COMMENT_TEXT) })), next: 999 };
  assert.match(ch({ at: 0, text: 'x' }).error, /full/);
  assert.ok(!ch({ comment: 4, done: true }).error, 'a full song still resolves');
});
test('jam take folders: a take recorded over a clip goes into it (lanes with their own file), caps, dellane, refcount, moves', () => {
  const { JAM, jamChange, jamAdd, jamMove } = require('../shared/rules.ts');
  const { playable } = require('../renderer/jam-pass.ts');
  const alice = { id: 1, name: 'alice' },
    bob = { id: 2, name: 'bob' };
  let songs = [];
  const apply = (c) => {
    assert.ok(!c.error, c.error);
    songs = c.removed ? songs.filter((s) => s.id !== c.removed) : [...songs.filter((s) => s.id !== c.song.id), c.song];
    return c;
  };
  const s = apply(jamChange(songs, { do: 'new', name: 'Retakes' }, alice)).song;
  apply(jamChange(songs, { do: 'addtrack', song: s.id }, alice));
  const t = songs[0].tracks[0].id;
  const clips = () => songs[0].tracks[0].clips;
  const up = (msg, who, blob, caps) => {
    const r = jamChange(songs, { do: 'upload', song: s.id, track: t, ...msg }, who, caps);
    assert.ok(r.upload, r.error);
    return apply(jamAdd(songs, r.upload, blob, who));
  };
  const ch = (msg, who = bob) => jamChange(songs, { song: s.id, track: t, ...msg }, who);
  // alice's loop take (two passes of one file), then bob's two passes recorded over it
  const A = [0, 1].map((k) => ({ start: 96000, in: 128 + k * 96000, length: 96000 }));
  up({ ext: 'flac', size: 1000, ...A[1], lanes: A }, alice, 'blob-A');
  const id = clips()[0].id;
  const B = [0, 1].map((k) => ({ start: 96000, in: k * 96000, length: 96000 }));
  assert.equal(jamChange(songs, { do: 'upload', song: s.id, track: t, into: id, ext: 'wav', size: 500, ...B[1], lanes: B }, bob).upload.into, id);
  assert.match(jamChange(songs, { do: 'upload', song: s.id, track: t, into: 999, ext: 'wav', size: 5, start: 0, length: 9 }, bob).error, /gone/);
  up({ into: id, ext: 'wav', size: 500, ...B[1], lanes: B }, bob, 'blob-B');
  const fa = { blob: 'blob-A', ext: 'flac', size: 1000, by: 'alice' },
    fb = { blob: 'blob-B', ext: 'wav', size: 500, by: 'bob' };
  let c = clips()[0];
  assert.equal(clips().length, 1, 'no clip of its own');
  assert.deepEqual(c.lanes, [
    { ...A[0], ...fa },
    { ...A[1], ...fa },
    { ...B[0], ...fb },
    { ...B[1], ...fb }
  ]);
  assert.deepEqual(
    [c.lane, c.blob, c.ext, c.size, c.by, c.start, c.in, c.length, c.comp],
    [3, 'blob-B', 'wav', 500, 'alice', 96000, 96000, 96000, undefined],
    "the newest plays; the folder stays alice's"
  );
  // the caps count each file once, as its recorder's
  const probe = { do: 'upload', song: s.id, ext: 'wav', size: 1, start: 0, length: 10 };
  assert.match(jamChange(songs, probe, bob, { memberMax: 500 }).error, /You have/);
  assert.ok(jamChange(songs, probe, bob, { memberMax: 501 }).upload);
  assert.match(jamChange(songs, probe, alice, { memberMax: 1000 }).error, /You have/);
  assert.match(jamChange(songs, probe, alice, { roomMax: 1500 }).error, /room is full/);
  assert.ok(jamChange(songs, probe, alice, { roomMax: 1501 }).upload);
  // a pick plays that lane's file; a comp across files plays each piece from its own
  apply(ch({ do: 'clip', clip: id, lane: 0 }));
  c = clips()[0];
  assert.deepEqual([c.blob, c.ext, c.size, c.in], ['blob-A', 'flac', 1000, 128]);
  apply(
    ch({
      do: 'clip',
      clip: id,
      comp: [
        { lane: 1, from: 0 },
        { lane: 3, from: 48000 }
      ]
    })
  );
  const pieces = playable(songs[0])[0];
  assert.deepEqual(
    pieces.map((p) => [p.blob, p.ext, p.in - (p.start - 96000)]),
    [
      ['blob-A', 'flac', 96128],
      ['blob-B', 'wav', 96000]
    ],
    'each piece in time in its own file'
  );
  // dellane: by its recorder or an admin; the playing one hands over to the newest other; a file goes when no lane plays it
  apply(ch({ do: 'clip', clip: id, lane: 3 }));
  assert.match(ch({ do: 'dellane', clip: id, lane: 3 }, alice).error, /Only whoever/);
  assert.match(ch({ do: 'dellane', clip: id, lane: 0 }).error, /Only whoever/);
  assert.match(ch({ do: 'dellane', clip: id, lane: 4 }).error, /No such pass/);
  let r = apply(ch({ do: 'dellane', clip: id, lane: 3 }));
  c = clips()[0];
  assert.deepEqual([r.freed, r.trash, c.lanes.length, c.lane, c.blob, c.in], [[], [], 3, 2, 'blob-B', 0], 'blob-B still plays in lane 2');
  r = apply(ch({ do: 'dellane', clip: id, lane: 2 }));
  c = clips()[0];
  assert.deepEqual([r.freed, c.lanes.length, c.lane, c.blob, c.ext, c.size, c.in], [['blob-B'], 2, 1, 'blob-A', 'flac', 1000, 96128]);
  r = apply(ch({ do: 'dellane', clip: id, lane: 0 }, { ...bob, admin: true }));
  c = clips()[0];
  assert.deepEqual([r.freed, c.lanes, c.lane, c.blob, c.by, c.in, c.length], [[], undefined, undefined, 'blob-A', 'alice', 96128, 96000], 'one take left: a plain clip');
  assert.match(ch({ do: 'dellane', clip: id, lane: 0 }).error, /No such pass/);

  // over part of a plain clip: the folder grows to span both, the new take comped in where it was recorded (Logic's)
  up({ ext: 'wav', size: 100, start: 300000, in: 0, length: 96000 }, alice, 'blob-P');
  const p = clips().at(-1).id;
  up({ into: p, ext: 'wav', size: 50, start: 348000, in: 0, length: 96000 }, bob, 'blob-Q');
  c = clips().at(-1);
  assert.deepEqual(
    [c.id, c.start, c.in, c.length, c.blob, c.lane, c.comp],
    [
      p,
      300000,
      0,
      144000,
      'blob-P',
      0,
      [
        { lane: 0, from: 0 },
        { lane: 1, from: 48000 }
      ]
    ]
  );
  assert.deepEqual(
    c.lanes,
    [
      { start: 300000, in: 0, length: 96000, blob: 'blob-P', ext: 'wav', size: 100, by: 'alice' },
      { start: 348000, in: 0, length: 96000, blob: 'blob-Q', ext: 'wav', size: 50, by: 'bob' }
    ],
    'the whole take'
  );
  // no pass inside the clip, or the clip gone meanwhile: a clip of its own
  const n = clips().length;
  up({ into: p, ext: 'wav', size: 5, start: 900000, length: 1000 }, bob, 'blob-far');
  assert.equal(clips().length, n + 1);
  // a folder holds JAM.LANES takes
  up({ ext: 'wav', size: 5, start: 500000, length: 1000, lanes: Array.from({ length: 31 }, () => ({ start: 500000, in: 0, length: 1000 })) }, alice, 'blob-31');
  const x = clips().at(-1).id,
    two = [
      { start: 500000, in: 0, length: 1000 },
      { start: 500000, in: 1000, length: 1000 }
    ];
  assert.match(jamChange(songs, { do: 'upload', song: s.id, track: t, into: x, ext: 'wav', size: 5, ...two[1], lanes: two }, bob).error, /folder holds 32/);
  assert.ok(jamChange(songs, { do: 'upload', song: s.id, track: t, into: x, ext: 'wav', size: 5, ...two[1] }, bob).upload);
  assert.equal(JAM.LANES, 32);

  // a lane's own file moves to the Drive like a take's: every lane playing it swaps, its rows go
  const mv = jamChange(songs, { do: 'upload', song: s.id, track: t, clip: p, blob: 'blob-Q' }, bob, { drive: true }).upload;
  assert.deepEqual([mv.blob, mv.size, mv.ext, mv.move], ['blob-Q', 50, 'wav', true]);
  assert.match(jamChange(songs, { do: 'upload', song: s.id, track: t, clip: p, blob: 'nope' }, bob, { drive: true }).error, /gone/);
  apply(jamChange(songs, { do: 'split', song: s.id, track: t, clip: p, at: 360000 }, bob)); // a split shares the lanes' files
  const moved = apply(jamMove(songs, { ...mv, id: 2 }, 'drive-Q'));
  assert.deepEqual(moved.freed, ['blob-Q']);
  assert.deepEqual(
    clips()
      .filter((k) => k.lanes?.length === 2)
      .map((k) => [k.blob, k.lanes[1].blob, k.lanes[1].drive]),
    [
      ['blob-P', 'drive-Q', true],
      ['blob-P', 'drive-Q', true]
    ]
  );
  assert.match(jamChange(songs, { do: 'upload', song: s.id, track: t, clip: p, blob: 'drive-Q' }, bob, { drive: true }).error, /on the Drive already/);
  // deleting the folder frees its files once nothing plays them (the split part still does)
  const parts = clips().filter((k) => k.lanes?.length === 2),
    admin = { ...alice, admin: true };
  assert.match(ch({ do: 'delclip', clip: parts[0].id }, alice).error, /Only whoever/, "bob's take is in alice's folder");
  assert.match(ch({ do: 'deltrack' }, alice).error, /Only an admin/);
  r = apply(ch({ do: 'delclip', clip: parts[0].id }, admin));
  assert.deepEqual([r.freed, r.trash], [[], []]);
  r = ch({ do: 'delclip', clip: parts[1].id }, admin);
  assert.deepEqual([r.freed, r.trash], [['blob-P'], ['drive-Q']]);
  assert.deepEqual(jamChange(songs, { do: 'delsong', song: s.id }, alice).freed.sort(), ['blob-31', 'blob-A', 'blob-P', 'blob-far']);

  // a split, a retake into its second half: the halves can't be joined (the retake's file would be lost), nor undone into one
  const { editStep } = require('../renderer/jam-pass.ts');
  songs = [{ ...songs[0], next: 300, tracks: [{ ...songs[0].tracks[0], clips: [] }] }];
  up({ ext: 'wav', size: 10, start: 0, in: 0, length: 96000 }, alice, 'blob-S');
  const sid = clips()[0].id;
  apply(ch({ do: 'split', clip: sid, at: 48000 }));
  const half = clips()[1].id;
  up({ into: half, ext: 'wav', size: 10, start: 48000, in: 0, length: 48000 }, alice, 'blob-R');
  assert.deepEqual([clips().length, clips()[1].blob, clips()[1].lanes.length], [2, 'blob-R', 2]);
  apply(ch({ do: 'clip', clip: half, lane: 0 })); // both halves on blob-S again, but only one has the retake
  assert.match(ch({ do: 'join', clip: sid, with: half }).error, /different takes/);
  assert.equal(editStep(songs[0], { kind: 'split', track: t, clip: sid, at: 48000, whole: { start: 0, length: 96000 } }, 'undo'), null, 'undo offers no join');
  assert.deepEqual(
    clips().flatMap((k) => (k.lanes ?? [k]).map((l) => l.blob ?? k.blob)),
    ['blob-S', 'blob-S', 'blob-R'],
    'nothing freed'
  );

  // into: a fallback to a clip of its own still counts JAM.CLIPS; a full comp or the song's piece cap: the take joins unplayed
  const fill = Array.from({ length: JAM.CLIPS - 2 }, (_, i) => ({ ...clips()[0], id: 400 + i, start: 200000 + i * 1000, length: 500 }));
  songs[0].tracks[0].clips.push(...fill);
  const miss = jamChange(songs, { do: 'upload', song: s.id, track: t, into: sid, ext: 'wav', size: 5, start: 0, length: 1000 }, alice).upload;
  assert.match(jamAdd(songs, { ...miss, start: 900000 }, 'blob-x', alice).error, /128 takes/, 'missed the folder: no 129th clip');
  songs[0].tracks[0].clips = songs[0].tracks[0].clips.slice(0, 2);
  const full = Array.from({ length: JAM.COMP }, (_, i) => ({ lane: i % 2, from: i * 100 }));
  songs[0].tracks[0].clips[1] = { ...clips()[1], comp: full };
  up({ into: half, ext: 'wav', size: 5, start: 60000, in: 0, length: 1000 }, alice, 'blob-full');
  c = clips()[1];
  assert.deepEqual([c.lanes.length, c.lane, c.blob, c.comp, c.start, c.length], [3, 0, 'blob-S', full, 48000, 48000], 'a full comp: the new take joins unplayed');
  const capped = { ...clips()[0], comp: undefined };
  songs[0].tracks[0].clips = [capped, ...Array.from({ length: JAM.SEGMENTS - 2 }, (_, i) => ({ ...capped, id: 500 + i, start: 300000 + i * 1000, length: 500 }))];
  up({ into: sid, ext: 'wav', size: 5, start: 10000, in: 0, length: 1000 }, alice, 'blob-seg');
  c = clips()[0];
  assert.deepEqual([c.lanes.length, c.comp, c.blob], [2, undefined, 'blob-S'], 'one piece under the cap: a comp-in (3 pieces) would pass it, so added unplayed');

  // Logic's: a take over part of a clip grows the folder to span both, the old take playing where only it was recorded;
  // deleting the take puts the clip back as it was
  songs[0].tracks[0].clips = [];
  up({ ext: 'wav', size: 5, start: 100000, in: 500, length: 50000 }, alice, 'blob-O');
  const o = clips()[0].id,
    was = [100000, 500, 50000, 'blob-O', undefined, undefined];
  const now = () => [clips()[0].start, clips()[0].in, clips()[0].length, clips()[0].blob, clips()[0].lane, clips()[0].comp];
  up({ into: o, ext: 'wav', size: 5, start: 125000, in: 0, length: 50000 }, bob, 'blob-L'); // from its middle past its end
  assert.deepEqual(now(), [
    100000,
    500,
    75000,
    'blob-O',
    0,
    [
      { lane: 0, from: 0 },
      { lane: 1, from: 25000 }
    ]
  ]);
  assert.deepEqual(clips()[0].lanes[1], { start: 125000, in: 0, length: 50000, blob: 'blob-L', ext: 'wav', size: 5, by: 'bob' }, 'not cut');
  assert.deepEqual(
    playable(songs[0])[0].map((p) => [p.blob, p.start, p.start + p.length]),
    [
      ['blob-O', 100000, 125120],
      ['blob-L', 125000, 175000]
    ]
  );
  // a pick plays that take alone (never past what it recorded), and its undo (lane, window, comp) gives the folder back
  const grown = clips()[0];
  apply(ch({ do: 'clip', clip: o, lane: 0 }));
  assert.deepEqual(now(), was.slice(0, 4).concat(0, undefined));
  apply(ch({ do: 'clip', clip: o, lane: 0, start: grown.start, in: grown.in, length: grown.length, comp: grown.comp }));
  assert.deepEqual(now(), [grown.start, grown.in, grown.length, grown.blob, grown.lane, grown.comp]);
  apply(ch({ do: 'dellane', clip: o, lane: 1 }));
  assert.deepEqual([...now(), clips()[0].lanes], [...was, undefined], 'back as it was');
  up({ into: o, ext: 'wav', size: 5, start: 80000, in: 0, length: 40000 }, bob, 'blob-E'); // from before it to its middle
  assert.deepEqual(now(), [
    80000,
    0,
    70000,
    'blob-E',
    1,
    [
      { lane: 1, from: 0 },
      { lane: 0, from: 40000 }
    ]
  ]);
  // a rebounce (#512) of the folder: a new top lane over its whole window, playing it all
  up({ into: o, ext: 'flac', size: 5, start: 80000, in: 0, length: 70000 }, alice, 'blob-RB');
  assert.deepEqual([...now(), clips()[0].lanes.length, clips().length], [80000, 0, 70000, 'blob-RB', 2, undefined, 3, 1]);
  apply(ch({ do: 'dellane', clip: o, lane: 2 }, alice));
  apply(ch({ do: 'dellane', clip: o, lane: 1 }));
  assert.deepEqual([...now(), clips()[0].lanes], [...was, undefined], 'back as it was');
  // a loop take's folder (two passes, the second playing) keeps its lanes when the retake goes, and its range too (#711)
  songs[0].tracks[0].clips = [];
  const P = [0, 1].map((k) => ({ start: 200000, in: 128 + k * 40000, length: 40000 }));
  up({ ext: 'flac', size: 5, ...P[1], lanes: P }, alice, 'blob-P');
  const loop = clips()[0].id,
    looped = JSON.stringify(now());
  up({ into: loop, ext: 'wav', size: 5, start: 220000, in: 0, length: 50000 }, bob, 'blob-Q'); // from its middle past its end
  assert.deepEqual([clips()[0].length, clips()[0].lanes.length], [70000, 3], 'grown');
  apply(ch({ do: 'dellane', clip: loop, lane: 2 }));
  assert.deepEqual([JSON.stringify(now()), clips()[0].lanes.length], [looped, 2], 'back as it was');
});

test('jam dry upload (#476): its maker only, within the caps; lands on every clip and lane with the key, counted once, freed once with the last of them', () => {
  const { jamChange, jamAdd, jamMove, jamUsed, jamFiles } = require('../shared/rules.ts');
  const alice = { id: 1, name: 'alice', byKey: 'ka' },
    bob = { id: 2, name: 'bob', byKey: 'kb' };
  let songs = [];
  const put = (song) => (songs = songs.some((s) => s.id === song.id) ? songs.map((s) => (s.id === song.id ? song : s)) : [...songs, song]);
  const apply = (c) => {
    assert.ok(!c.error, c.error);
    if (c.removed) songs = songs.filter((s) => s.id !== c.removed);
    else (c.songs ?? [c.song]).forEach(put);
    return c;
  };
  const sid = apply(jamChange(songs, { do: 'new', name: 'Dry' }, alice)).song.id;
  apply(jamChange(songs, { do: 'addtrack', song: sid }, alice));
  const t = songs[0].tracks[0].id;
  const song = () => songs.find((s) => s.id === sid);
  const clips = () => song().tracks[0].clips;
  const take = (msg, who = alice) => jamChange(songs, { do: 'upload', song: sid, track: t, ext: 'flac', size: 1000, start: 0, in: 0, length: 96000, ...msg }, who);
  const key = 'dry-1';
  apply(jamAdd(songs, take({ dry: { key } }).upload, 'wet-1', alice));
  const id = clips()[0].id;
  const ask = (msg = {}, who = alice, caps) => jamChange(songs, { do: 'dry', song: sid, key, size: 500, ext: 'flac', ...msg }, who, caps);
  for (const k of [undefined, 'nope', '../x', 7]) assert.equal(ask({ key: k }).error, 'That take is gone.', String(k));
  assert.equal(ask({}, bob).error, 'Only its maker can upload a dry take.');
  assert.equal(ask({ ext: 'mp3' }).error, 'A dry take is FLAC or WAV.');
  for (const size of [0, 1.5, 51 * 1024 * 1024]) assert.match(ask({ size }).error, /up to/, String(size));
  assert.match(ask({}, alice, { roomMax: 1499 }).error, /room is full/);
  assert.match(ask({}, alice, { memberMax: 1499 }).error, /You have/);
  assert.match(ask({}, alice, { drive: true, driveMax: 499 }).error, /Drive is full/);
  assert.deepEqual(ask({}, alice, { drive: true }).upload, { song: sid, dryKey: key, name: 'Dry take', ext: 'flac', size: 500, drive: true });
  const up = ask().upload;
  assert.match(jamAdd(songs, up, 'x', alice, { roomMax: 1499 }).error, /room is full/, 'filled up meanwhile');
  // a split, a loop take recorded over one half (alice's and bob's lanes), and a duplicated song
  apply(jamChange(songs, { do: 'split', song: sid, track: t, clip: id, at: 48000 }, bob));
  apply(jamAdd(songs, take({ into: id, length: 48000 }, bob).upload, 'wet-bob', bob));
  apply(jamChange(songs, { do: 'clip', song: sid, track: t, clip: id, lane: 0 }, bob));
  apply(jamChange(songs, { do: 'dupsong', song: sid }, bob));
  const changed = songs.map((s) => s.changed);
  apply(jamAdd(songs, up, 'dry-blob', alice));
  const stored = { key, blob: 'dry-blob', ext: 'flac', size: 500, by: 'alice' };
  const drys = () => songs.flatMap((s) => s.tracks.flatMap((x) => x.clips.flatMap((c) => [c, ...(c.lanes ?? [])]))).map((x) => x.dry).filter(Boolean);
  assert.equal(songs.length, 2);
  assert.ok(drys().length >= 6);
  assert.deepEqual([...new Set(drys().map((d) => JSON.stringify(d)))], [JSON.stringify(stored)], 'every clip and lane, both songs');
  assert.deepEqual(songs.map((s) => s.changed), changed, 'where the bytes live is no musical change');
  // counted once, against its maker
  assert.equal(jamUsed(songs), 2500);
  assert.equal(jamUsed(songs, 'alice'), 1500);
  assert.equal(jamFiles(songs).filter((f) => f.blob === 'dry-blob').length > 0, true);
  assert.equal(ask().error, 'That dry take is uploaded already.');
  assert.equal(jamAdd(songs, up, 'again', alice).error, 'That dry take is uploaded already.', 'two tickets: the second is refused');
  // bob rebounces alice's uploaded dry take: it keeps the whole stored one, whatever he sent
  apply(jamAdd(songs, take({ into: id, length: 48000, size: 10, dry: { key, blob: 'forged' } }, bob).upload, 'rebounce', bob));
  assert.deepEqual(clips().find((c) => c.id === id).lanes.at(-1).dry, stored);
  assert.equal(jamUsed(songs), 2510);
  // an older app's edits carry it along untouched
  apply(jamChange(songs, { do: 'clip', song: sid, track: t, clip: id, gain: 0.5 }, bob));
  apply(jamChange(songs, { do: 'copy', song: sid, track: t, clip: id, start: 960000 }, bob));
  assert.deepEqual([...new Set(drys().map((d) => JSON.stringify(d)))], [JSON.stringify(stored)]);
  // freed only with the last clip or lane that names it, and once
  const freed = [];
  const run = (msg, who = { id: 9, name: 'root', admin: true }) => freed.push(...(apply(jamChange(songs, msg, who)).freed ?? []));
  const dup = songs.find((s) => s.id !== sid).id;
  run({ do: 'delsong', song: dup });
  assert.deepEqual(freed, [], 'the first song still plays everything');
  const all = clips().map((c) => c.id);
  all.slice(1).forEach((c) => run({ do: 'delclip', song: sid, track: t, clip: c }));
  assert.ok(!freed.includes('dry-blob'));
  run({ do: 'delclip', song: sid, track: t, clip: all[0] });
  assert.equal(freed.filter((b) => b === 'dry-blob').length, 1);
  assert.equal(jamUsed(songs), 0);
});

test('jam dry upload (#476): a dellane, a track, a song and a batch free it; a move to the Drive takes it too; a take gone meanwhile is refused', () => {
  const { jamChange, jamAdd, jamMove, jamUsed } = require('../shared/rules.ts');
  const alice = { id: 1, name: 'alice' };
  let songs = [];
  const apply = (c) => {
    assert.ok(!c.error, c.error);
    if (c.removed) songs = songs.filter((s) => s.id !== c.removed);
    else for (const n of c.songs ?? [c.song]) songs = [...songs.filter((s) => s.id !== n.id), n];
    return c;
  };
  const sid = apply(jamChange(songs, { do: 'new', name: 'Dry' }, alice)).song.id;
  apply(jamChange(songs, { do: 'addtrack', song: sid }, alice));
  const t = songs[0].tracks[0].id;
  const clip = () => songs[0].tracks[0].clips[0];
  const take = (msg) => jamChange(songs, { do: 'upload', song: sid, track: t, ext: 'flac', size: 1000, start: 0, in: 0, length: 96000, ...msg }, alice).upload;
  const dry = (key) => jamChange(songs, { do: 'dry', song: sid, key, size: 500, ext: 'wav' }, alice).upload;
  apply(jamAdd(songs, take({ dry: { key: 'k1' } }), 'wet-1', alice));
  apply(jamAdd(songs, take({ into: clip().id, dry: { key: 'k2' } }), 'wet-2', alice));
  const late = dry('k2');
  apply(jamAdd(songs, dry('k1'), 'dry-1', alice));
  apply(jamAdd(songs, late, 'dry-2', alice));
  assert.equal(jamUsed(songs), 3000);
  const base = songs;
  const lane = apply(jamChange(songs, { do: 'dellane', song: sid, track: t, clip: clip().id, lane: 0 }, alice));
  assert.deepEqual([...lane.freed].sort(), ['dry-1', 'wet-1']);
  assert.equal(jamUsed(songs), 1500);
  for (const msg of [{ do: 'deltrack', song: sid, track: t }, { do: 'delsong', song: sid }, { do: 'batch', song: sid, ops: [{ do: 'delclip', track: t, clip: clip().id }] }]) {
    songs = base;
    assert.deepEqual([...apply(jamChange(songs, msg, alice)).freed].sort(), ['dry-1', 'dry-2', 'wet-1', 'wet-2'], msg.do);
  }
  // moved to the Drive: the dry blob swaps like any file
  songs = base;
  const move = jamChange(songs, { do: 'upload', song: sid, track: t, clip: clip().id, blob: 'dry-1' }, alice, { drive: true }).upload;
  assert.deepEqual([move.size, move.ext], [500, 'wav']);
  const moved = apply(jamMove(songs, move, 'on-drive'));
  assert.deepEqual([moved.freed, clip().lanes[0].dry.blob, clip().lanes[0].dry.drive, clip().lanes[0].blob], [['dry-1'], 'on-drive', true, 'wet-1']);
  assert.equal(jamUsed(songs, undefined, [], true), 500);
  // every take with the key went while its bytes came
  songs = base;
  apply(jamChange(songs, { do: 'dellane', song: sid, track: t, clip: clip().id, lane: 0 }, alice));
  assert.equal(jamAdd(songs, { ...late, dryKey: 'k1' }, 'x', alice).error, 'That take is gone.');
});

test('jam dry takes (#512): the upload names its dry copy (checked), the clip and a split carry it, a take folder lane keeps its own, the caps never count it', () => {
  const { jamChange, jamAdd } = require('../shared/rules.ts');
  const alice = { id: 1, name: 'alice' },
    bob = { id: 2, name: 'bob' };
  let songs = [];
  const apply = (c) => {
    assert.ok(!c.error, c.error);
    songs = [...songs.filter((s) => s.id !== c.song.id), c.song];
    return c;
  };
  const s = apply(jamChange(songs, { do: 'new', name: 'Dry' }, alice)).song;
  apply(jamChange(songs, { do: 'addtrack', song: s.id }, alice));
  const t = songs[0].tracks[0].id;
  const clips = () => songs[0].tracks[0].clips;
  const ask = (msg, who = alice, caps) => jamChange(songs, { do: 'upload', song: s.id, track: t, ext: 'flac', size: 1000, start: 0, in: 0, length: 96000, ...msg }, who, caps);
  for (const dry of [{ key: '../x' }, { key: 'k'.repeat(65) }, { key: 7 }, 'k', null, {}]) assert.match(ask({ dry }).error, /dry copy/, JSON.stringify(dry));
  const key = 'a1b2c3d4-0000-4000-8000-000000000001';
  const r = ask({ dry: { key, extra: 1 } });
  assert.deepEqual(r.upload.dry, { key }, 'only the key goes on');
  assert.equal(ask({}).upload.dry, undefined);
  apply(jamAdd(songs, r.upload, 'blob-A', alice));
  assert.deepEqual(clips()[0].dry, { key });
  assert.match(ask({ dry: { key } }, bob).error, /dry copy/, "someone else's key: refused");
  assert.ok(ask({ dry: { key } }).upload, 'its maker may (a retry)');
  // the caps: what the files hold, the dry copy nothing (it stays on its recorder's computer)
  assert.match(ask({ size: 1 }, alice, { memberMax: 1000 }).error, /You have/);
  assert.ok(ask({ size: 1 }, alice, { memberMax: 1001 }).upload);
  assert.ok(ask({ size: 1 }, alice, { roomMax: 1001 }).upload);
  // a split: both halves play the one take, so both name its dry copy
  const id = clips()[0].id;
  apply(jamChange(songs, { do: 'split', song: s.id, track: t, clip: id, at: 48000 }, bob));
  assert.deepEqual(
    clips().map((c) => c.dry),
    [{ key }, { key }]
  );
  // a take recorded into it: its lane carries its own dry copy, and the window names the playing lane's (none: none)
  const key2 = 'a1b2c3d4-0000-4000-8000-000000000002';
  apply(jamAdd(songs, ask({ into: id, length: 48000, dry: { key: key2 } }, bob).upload, 'blob-B', bob));
  let c = clips().find((x) => x.id === id);
  assert.deepEqual(
    c.lanes.map((l) => l.dry),
    [{ key }, { key: key2 }]
  );
  assert.deepEqual([c.blob, c.dry], ['blob-B', { key: key2 }]);
  apply(jamChange(songs, { do: 'clip', song: s.id, track: t, clip: id, lane: 0 }, bob));
  c = clips().find((x) => x.id === id);
  assert.deepEqual([c.blob, c.dry], ['blob-A', { key }]);
  apply(jamAdd(songs, ask({ into: id, length: 48000 }, bob).upload, 'blob-C', bob));
  c = clips().find((x) => x.id === id);
  assert.deepEqual([c.blob, c.dry, c.lanes[2].dry], ['blob-C', undefined, undefined], 'a take with no dry copy plays as one');
});

test('jam room on the host: songs, ticketed HTTP upload, download with the member key, files on disk, the record lock', async () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'ping-floyd-'));
  const df = path.join(dir, 'chat.json');
  let host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile: df });
  await host.ready;
  const base = `http://127.0.0.1:${PORT}`;
  try {
    const a = client();
    await a.join('alice', 'pw', { ownerKey: 'alice-install-key-0123456789' });
    const wa = await a.next('welcome');
    assert.deepEqual(wa.jams, []);
    assert.match(wa.jamKey, /^[\w-]{36}$/);
    const b = client();
    const frames = []; // all bob gets: alice's key hash never among it (#317)
    b.ws.on('message', (raw) => frames.push(String(raw)));
    await b.join('bob', 'pw');
    const wb = await b.next('welcome');
    assert.notEqual(wa.jamKey, wb.jamKey);
    // alice's install signed in to an account: what her old key made stays hers (ownerKeysOld → byKeys)
    a.send({ t: 'jam', do: 'new', name: 'Old key' });
    const oldSong = (await b.next('jamSong')).song;
    await b.next('jams');
    await a.next('jamSong');
    await a.next('jams');
    const a2 = client(); // her app on another name: names are unique in a room
    await a2.join('alicia', 'pw', { ownerKey: 'alice-account-key-0123456789', ownerKeysOld: ['alice-install-key-0123456789'] });
    const w2 = await a2.next('welcome');
    const c3 = client();
    await c3.join('carol', 'pw');
    const w3 = await c3.next('welcome');
    for (const [x, w] of [
      [a2, w2],
      [c3, w3]
    ]) {
      // everyone on this machine is an admin, and admins may delete anything
      a.send({ t: 'admin', do: 'unadmin', id: w.id });
      await noticeLike(x, /no longer an admin/);
    }
    c3.send({ t: 'jam', do: 'delsong', song: oldSong.id });
    assert.match(await noticeLike(c3, /made the song/), /Only whoever made the song/);
    a2.send({ t: 'jam', do: 'delsong', song: oldSong.id });
    assert.equal((await b.next('jamSong')).song.deleted, true);
    await b.next('jams');
    await a.next('jamSong');
    await a.next('jams');
    for (let i; (i = a.inbox.findIndex((m) => m.t === 'members')) >= 0;) a.inbox.splice(i, 1);
    a2.ws.close();
    c3.ws.close();
    while ((await a.next('members')).members.length > 2); // gone before the roster checks below

    a.send({ t: 'jam', do: 'new', name: 'Song', bpm: 100 });
    const made = await b.next('jamSong');
    assert.equal(made.from, wa.id);
    assert.equal(made.created, true);
    assert.deepEqual([made.song.byKey, made.song.mine], [undefined, []]); // her key's hash stays here (#317)
    const s = made.song.id;
    assert.deepEqual(
      (await b.next('jams')).jams.map((j) => [j.name, j.trackCount]),
      [['Song', 0]]
    );
    assert.deepEqual((await a.next('jamSong')).song.mine, [s]); // alice's own copy: hers

    // bob records: he takes the lock, the roster says so, alice can't change anything meanwhile
    b.send({ t: 'jam', do: 'lock', song: s });
    let roster;
    do roster = (await a.next('members')).members;
    while (!roster.some((m) => m.rec));
    assert.deepEqual(
      roster.map((m) => [m.name, m.rec]),
      [
        ['alice', undefined],
        ['bob', s]
      ]
    );
    a.send({ t: 'jam', do: 'edit', song: s, bpm: 90 });
    assert.match(await noticeLike(a, /recording/), /bob is recording/);
    a.send({ t: 'jam', do: 'upload', song: s, ext: 'wav', size: 10, start: 0, length: 10, req: 9 });
    assert.match((await a.next('jamTicket')).error, /bob is recording/);

    const bytes = audio(Buffer.from(Array.from({ length: 3000 }, (_, i) => i & 255)));
    b.send({ t: 'jam', do: 'upload', song: s, ext: 'flac', size: 51 * 2 ** 20, start: 0, length: 10, req: 1 });
    assert.deepEqual(await b.next('jamTicket'), { t: 'jamTicket', req: 1, error: 'A file can be up to 50 MB.' });
    b.send({ t: 'jam', do: 'upload', song: s, ext: 'flac', size: bytes.length, name: 'Bass', start: 96000, in: 128, length: 48000, req: 2 });
    const { ticket, req } = await b.next('jamTicket');
    assert.equal(req, 2);
    b.send({ t: 'jam', do: 'upload', song: s, ext: 'wav', size: 10, start: 0, length: 10, req: 3 }); // a second before the first is used
    const t3 = (await b.next('jamTicket')).ticket;
    b.send({ t: 'jam', do: 'unlock' }); // the take is done: the lock goes before the upload
    do roster = (await a.next('members')).members;
    while (roster.some((m) => m.rec));
    const bad = await fetch(`${base}/jam/${ticket}x`, { method: 'POST', body: bytes });
    assert.equal(bad.status, 403);
    const up = await fetch(`${base}/jam/${ticket}`, { method: 'POST', body: bytes });
    assert.equal(up.status, 200);
    assert.equal(up.headers.get('access-control-allow-origin'), '*');
    const { blob } = await up.json();
    const song = (await a.next('jamSong')).song;
    await b.next('jamSong');
    assert.deepEqual(
      song.tracks.map((t) => [t.name, t.by, t.clips.map((c) => [c.blob, c.by, c.ext, c.start, c.in, c.length, c.size])]),
      [['Bass', 'bob', [[blob, 'bob', 'flac', 96000, 128, 48000, 3000]]]]
    );
    assert.deepEqual(fs.readFileSync(path.join(dir, 'jam', blob)), bytes); // a file beside chat.json
    // one use: a ticket posted again answers with the blob it made (a retry after a lost reply, #1078), and writes nothing
    const stored = fs.readdirSync(path.join(dir, 'jam'));
    const again = await fetch(`${base}/jam/${ticket}`, { method: 'POST', body: Buffer.alloc(bytes.length, 7) });
    assert.equal(again.status, 200);
    assert.deepEqual(await again.json(), { blob });
    assert.deepEqual(fs.readdirSync(path.join(dir, 'jam')), stored);
    assert.deepEqual(fs.readFileSync(path.join(dir, 'jam', blob)), bytes);

    const get = (key) => fetch(`${base}/jam/blob/${blob}${key ? `?key=${key}` : ''}`);
    assert.equal((await get()).status, 403);
    assert.equal((await get('nope')).status, 403);
    const down = await get(wa.jamKey);
    assert.equal(down.status, 200);
    assert.match(down.headers.get('cache-control'), /immutable/);
    assert.deepEqual(Buffer.from(await down.arrayBuffer()), bytes);
    // a short body is refused (and its ticket is spent), a longer one too
    assert.equal((await fetch(`${base}/jam/${t3}`, { method: 'POST', body: Buffer.alloc(5) })).status, 400);
    assert.equal((await fetch(`${base}/jam/${t3}`, { method: 'POST', body: Buffer.alloc(10) })).status, 403);
    const settle = async (n) => {
      for (let i = 0; i < 50 && fs.readdirSync(path.join(dir, 'jam')).length !== n; i++) await new Promise((r) => setTimeout(r, 20)); // a refused upload is unlinked after the reply
    };
    const before4 = fs.readdirSync(path.join(dir, 'jam')).length;
    b.send({ t: 'jam', do: 'upload', song: s, ext: 'wav', size: 10, start: 0, length: 10, req: 4 });
    const t4 = (await b.next('jamTicket')).ticket;
    assert.equal((await fetch(`${base}/jam/${t4}`, { method: 'POST', body: Buffer.alloc(11) })).status, 413);
    await settle(before4);
    // a .flac that is something else (an executable): refused, never stored, so pf-host never decodes it
    b.send({ t: 'jam', do: 'upload', song: s, ext: 'flac', size: 100, start: 0, length: 10, req: 5 });
    const t5 = (await b.next('jamTicket')).ticket,
      mz = Buffer.alloc(100, 1);
    mz.write('MZ');
    const files = fs.readdirSync(path.join(dir, 'jam')).length;
    const refused = await fetch(`${base}/jam/${t5}`, { method: 'POST', body: mz });
    assert.deepEqual([refused.status, (await refused.json()).error], [415, "That file isn't flac audio."]);
    await settle(files);
    assert.equal(fs.readdirSync(path.join(dir, 'jam')).length, files);
    assert.equal((await fetch(`${base}/nope`)).status, 404); // other HTTP: no crash

    const track = song.tracks[0],
      clip = track.clips[0];
    a.send({ t: 'jam', do: 'track', song: s, track: track.id, gain: 0.5, pan: 1 });
    const mixed = (await b.next('jamSong')).song.tracks[0];
    assert.deepEqual([mixed.gain, mixed.pan], [0.5, 1]);
    a.send({ t: 'jam', do: 'clip', song: s, track: track.id, clip: clip.id, start: 1000 });
    assert.equal((await b.next('jamSong')).song.tracks[0].clips[0].start, 1000);

    // a track lock: the roster names its tracks; its mix stays open, its takes wait; it ends with its recorder's connection
    b.send({ t: 'jam', do: 'lock', song: s, tracks: [track.id], takes: 1 });
    do roster = (await a.next('members')).members;
    while (!roster.some((m) => m.rec));
    assert.deepEqual(
      roster.map((m) => [m.name, m.rec, m.recTracks]),
      [
        ['alice', undefined, undefined],
        ['bob', s, [track.id]]
      ]
    );
    a.send({ t: 'jam', do: 'clip', song: s, track: track.id, clip: clip.id, start: 2000 });
    assert.match(await noticeLike(a, /recording/), /bob is recording on “Bass”/);
    a.send({ t: 'jam', do: 'track', song: s, track: track.id, gain: 0.25 });
    let held;
    do held = (await b.next('jamSong')).song.tracks[0];
    while (held.gain !== 0.25);
    const aliceHash = require('crypto').createHash('sha256').update('alice-install-key-0123456789').digest('hex');
    assert.ok(frames.length > 10 && !frames.some((f) => f.includes(aliceHash) || f.includes('byKey')));
    b.ws.close();
    do roster = (await a.next('members')).members;
    while (roster.some((m) => m.rec) || roster.length > 1);
    a.send({ t: 'jam', do: 'deltrack', song: s, track: track.id }); // bob's take, but the host's own socket is admin here
    let left;
    do left = (await a.next('jamSong')).song.tracks;
    while (left.length); // (alice's copies of the edits above come first)
    for (let i = 0; i < 20 && fs.existsSync(path.join(dir, 'jam', blob)); i++) await new Promise((r) => setTimeout(r, 50));
    assert.ok(!fs.existsSync(path.join(dir, 'jam', blob)), 'the file is deleted with its track');
    assert.equal((await get(wa.jamKey)).status, 404);

    // MIDI: an instrument track, a region (junk notes refused, no crash), its bounce replacing the file on disk
    a.send({ t: 'jam', do: 'addtrack', song: s, name: 'Keys', sound: { kind: 'keys' } });
    let keys;
    do keys = (await a.next('jamSong')).song.tracks[0];
    while (!keys?.sound);
    a.send({ t: 'jam', do: 'midi', song: s, track: keys.id, start: 0, length: 48000, notes: [0, 480, 'C4', 100] });
    assert.match(await noticeLike(a, /notes/), /A region holds up to 4096 notes/);
    a.send({ t: 'jam', do: 'midi', song: s, track: keys.id, start: 0, length: 48000, notes: [0, 480, 60, 100] });
    let region;
    do region = (await a.next('jamSong')).song.tracks[0].clips[0];
    while (!region);
    const bounce = async (req, n) => {
      a.send({ t: 'jam', do: 'upload', song: s, track: keys.id, bounce: region.id, ext: 'flac', size: n, pre: 24000, end: 72000, v: region.v, req });
      const { ticket: tk } = await a.next('jamTicket');
      return (await (await fetch(`${base}/jam/${tk}`, { method: 'POST', body: audio(Buffer.alloc(n, req)) })).json()).blob;
    };
    const b1 = await bounce(5, 100);
    let r1;
    do r1 = (await a.next('jamSong')).song.tracks[0].clips[0];
    while (r1.blob !== b1);
    assert.deepEqual([r1.in, r1.stale, fs.statSync(path.join(dir, 'jam', b1)).size], [24000, undefined, 100]);
    const b2 = await bounce(6, 200);
    do r1 = (await a.next('jamSong')).song.tracks[0].clips[0];
    while (r1.blob !== b2);
    for (let i = 0; i < 20 && fs.existsSync(path.join(dir, 'jam', b1)); i++) await new Promise((r) => setTimeout(r, 50));
    assert.ok(!fs.existsSync(path.join(dir, 'jam', b1)), 'the old bounce is deleted');
    a.send({ t: 'jam', do: 'deltrack', song: s, track: keys.id });
    do left = (await a.next('jamSong')).song.tracks;
    while (left.length);
    a.ws.close();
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

test('riff rules: the length and peaks kept (clamped, capped), the text old apps show, the caps count riffs both ways, a delete frees', () => {
  const { RIFF, JAM, riffOf, riffText, riffsIn, riffChange, riffAdd, jamChange, messageChange } = require('../shared/rules.ts');
  const alice = { id: 1, name: 'alice' },
    bob = { id: 2, name: 'bob' };
  assert.deepEqual(riffOf({ length: 42.04, peaks: [0.123, -1, 2, 'x', null, 0.5] }), { length: 42, peaks: [0.12, 0, 1, 0, 0, 0.5] });
  assert.equal(riffOf({ length: 99, peaks: Array(500).fill(0.5) }).peaks.length, RIFF.PEAKS);
  assert.equal(riffOf({ length: 99, peaks: [] }).length, RIFF.SECONDS, 'a longer length is cut to 60 s');
  for (const bad of [{ length: 0, peaks: [] }, { length: -1, peaks: [] }, { length: 'x', peaks: [] }, { length: 3 }, { length: 3, peaks: 'no' }, null]) assert.equal(riffOf(bad), undefined);
  assert.deepEqual([riffText(42.4), riffText(59.6), riffText(0.2), riffText(60)], ['🎸 Riff (0:42)', '🎸 Riff (1:00)', '🎸 Riff (0:00)', '🎸 Riff (1:00)']);

  const ask = { do: 'riff', channel: 'general', size: 1000, length: 2.04, peaks: [0.5, 1] };
  assert.deepEqual(riffChange([], ask, alice, ['general']), { upload: { riff: true, channel: 'general', ext: 'mp3', size: 1000, length: 2, peaks: [0.5, 1] } });
  assert.match(riffChange([], { ...ask, channel: 'gone' }, alice, ['general']).error, /channel is gone/);
  assert.match(riffChange([], { ...ask, length: 0 }, alice, ['general']).error, /60 seconds/);
  assert.match(riffChange([], { ...ask, size: RIFF.FILE_MAX + 1 }, alice, ['general']).error, /up to 2 MB/);
  assert.match(riffChange([], { ...ask, size: 1.5 }, alice, ['general']).error, /up to 2 MB/);
  const { upload } = riffChange([], ask, alice, ['general']);
  const { entry } = riffAdd([], upload, 'blob-1', alice, ['general'], { now: 5 });
  assert.deepEqual(entry, { channel: 'general', from: 1, name: 'alice', text: '🎸 Riff (0:02)', ts: 5, riff: { blob: 'blob-1', ext: 'mp3', size: 1000, length: 2, peaks: [0.5, 1] } });
  assert.match(riffAdd([], upload, 'b', alice, ['random']).error, /channel is gone/, 'its channel went meanwhile');

  // riffs count in the room's and their sender's budgets, for riffs and takes alike
  const riffs = riffsIn([{ text: 'hi' }, { ...entry, id: 1 }]);
  assert.deepEqual(riffs, [{ blob: 'blob-1', size: 1000, by: 'alice' }]);
  const caps = { roomMax: 2500, memberMax: 1500, riffs };
  assert.match(riffChange([], ask, bob, ['general'], { ...caps, roomMax: 1999 }).error, /room is full/);
  assert.match(riffChange([], ask, alice, ['general'], caps).error, /You have 0 MB/, 'per name');
  assert.ok(riffChange([], ask, bob, ['general'], caps).upload, 'another name has room');
  assert.match(riffAdd([], upload, 'b2', alice, ['general'], caps).error, /You have/, 'checked again when the bytes land');
  const song = jamChange([], { do: 'new' }, alice).song;
  const take = { do: 'upload', song: song.id, ext: 'flac', size: 1000, start: 0, length: 10 };
  assert.match(jamChange([song], take, alice, caps).error, /You have/, 'a take counts the riffs');
  assert.ok(jamChange([song], take, bob, caps).upload);
  assert.match(jamChange([song], take, bob, { ...caps, roomMax: 1999 }).error, /room is full/);
  assert.equal(JAM.FILE_MAX > RIFF.FILE_MAX, true);

  // deleting a riff's message frees its audio; an edit keeps the riff
  assert.deepEqual(messageChange({ ...entry, id: 1 }, { t: 'delete', channel: 'general', id: 1 }, alice), { entry: { id: 1, channel: 'general', deleted: true }, freed: ['blob-1'] });
  assert.deepEqual(messageChange({ id: 2, channel: 'general', from: 1, text: 'x' }, { t: 'delete', channel: 'general', id: 2 }, alice).freed, []);
  assert.deepEqual(messageChange({ ...entry, id: 1 }, { t: 'edit', channel: 'general', id: 1, text: 'take 2' }, alice).entry.riff, entry.riff);
});

test('riffs on the host: a ticket, the bytes over HTTP post the chat message, download with the key; a delete, the trim and a deleted channel free the file', async () => {
  const { KEEP } = require('../shared/rules.ts');
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'ping-floyd-'));
  const host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile: path.join(dir, 'chat.json') });
  await host.ready;
  const base = `http://127.0.0.1:${PORT}`;
  const file = (blob) => path.join(dir, 'jam', blob);
  const gone = async (blob) => {
    for (let i = 0; i < 20 && fs.existsSync(file(blob)); i++) await new Promise((r) => setTimeout(r, 50));
    return !fs.existsSync(file(blob));
  };
  try {
    const a = client();
    await a.join('alice', 'pw');
    const wa = await a.next('welcome');
    const riff = async (channel = 'general', req = 1) => {
      const bytes = audio(Buffer.from(Array.from({ length: 2000 }, (_, i) => (i * 3) & 255)), 'mp3');
      a.send({ t: 'jam', do: 'riff', req, channel, size: bytes.length, length: 2.5, peaks: [0.25, 0.75] });
      const { ticket, error } = await a.next('jamTicket');
      assert.ok(ticket, error);
      const up = await fetch(`${base}/jam/${ticket}`, { method: 'POST', body: bytes });
      assert.equal(up.status, 200);
      const { blob } = await up.json();
      const { msg } = await a.next('chat');
      assert.deepEqual([msg.text, msg.name, msg.channel, msg.riff], ['🎸 Riff (0:03)', 'alice', channel, { blob, ext: 'mp3', size: 2000, length: 2.5, peaks: [0.25, 0.75] }]);
      assert.deepEqual(fs.readFileSync(file(blob)), bytes);
      return msg;
    };
    a.send({ t: 'jam', do: 'riff', req: 7, channel: 'nope', size: 10, length: 1, peaks: [] });
    assert.deepEqual(await a.next('jamTicket'), { t: 'jamTicket', req: 7, error: 'That channel is gone.' });
    const m1 = await riff();
    const down = await fetch(`${base}/jam/blob/${m1.riff.blob}?key=${wa.jamKey}`);
    assert.equal(down.status, 200);
    assert.equal((await down.arrayBuffer()).byteLength, 2000);
    a.send({ t: 'delete', channel: 'general', id: m1.id });
    await a.next('update');
    assert.ok(await gone(m1.riff.blob), 'a deleted message frees its riff');

    const m2 = await riff('random', 2);
    a.send({ t: 'admin', do: 'deletechannel', name: 'random' });
    assert.ok(await gone(m2.riff.blob), 'a deleted channel frees its riffs');

    const m3 = await riff('general', 3);
    a.send({ t: 'chat', channel: 'general', text: 'fake', riff: m3.riff }); // a member can't post a riff itself
    assert.equal((await a.next('chat')).msg.riff, undefined);
    const m4 = await riff('general', 4);
    a.send({ t: 'pin', channel: 'general', id: m4.id, pinned: true });
    assert.equal((await a.next('update')).msg.pinned, true);
    for (let i = 0; i < KEEP; i++) a.send({ t: 'chat', channel: 'general', text: `m${i}` });
    for (let i = 0; i < KEEP; i++) await a.next('chat');
    assert.ok(await gone(m3.riff.blob), 'the history trim frees a trimmed riff');
    assert.ok(fs.existsSync(file(m4.riff.blob)), 'a pinned riff outlives the trim, and so does its file');
    a.ws.close();
  } finally {
    await host.close();
  }
});

test('forward rules: a copy from the stored source, never from the sender; a riff by reference, counted once under its first sender; files and gone messages refused', () => {
  const { forwardEntry, riffsIn, messageChange } = require('../shared/rules.ts');
  const bob = { id: 2, name: 'bob' };
  const src = { id: 7, channel: 'general', from: 1, name: 'alice', text: 'try this', ts: 100, reactions: { '👍': ['x'] }, pinned: true, reply: { id: 1, name: 'z', text: 'q' } };
  assert.deepEqual(forwardEntry(src, bob, 'random', 500), { entry: { channel: 'random', from: 2, name: 'bob', text: 'try this', ts: 500, fwd: { name: 'alice', channel: 'general', ts: 100 } } });
  const again = forwardEntry(forwardEntry(src, bob, 'random', 500).entry, { id: 3, name: 'cy' }, 'x', 600).entry;
  assert.deepEqual(again.fwd, { name: 'alice', channel: 'general', ts: 100 }, 'a forward of a forward keeps the first author');
  const riff = { blob: 'b1', ext: 'mp3', size: 1000, length: 2, peaks: [0.5] };
  const fr = forwardEntry({ ...src, riff }, bob, 'random', 500).entry;
  assert.deepEqual(fr.riff, riff, 'by reference: the same blob');
  assert.equal(forwardEntry(src, { ...bob, byKey: 'k1' }, 'random').entry.byKey, 'k1', "the sender's byKey, as chatEntry keeps it");
  assert.equal(forwardEntry(src, { ...bob, byKey: 'k1' }, { id: 1, name: 'alice' }).entry.byKey, undefined, 'a DM is never stored');
  const dm = forwardEntry({ ...src, riff }, bob, { id: 1, name: 'alice' }).entry;
  assert.deepEqual([dm.from, dm.to, dm.text, dm.fwd.name, dm.riff], [2, 1, 'try this', 'alice', undefined], 'a DM is text only');
  assert.match(forwardEntry(src, bob, bob).error, /yourself/);
  for (const bad of [null, undefined, { ...src, deleted: true }]) assert.match(forwardEntry(bad, bob, 'random').error, /gone/);
  assert.match(forwardEntry({ ...src, text: 'pic [file:ab-12]' }, bob, 'random').error, /Files/);
  assert.match(
    messageChange({ ...fr, id: 9 }, { t: 'edit', channel: 'random', id: 9, text: 'words in sam' }, bob).error,
    /forwarded message can't be edited/,
    'an edit would keep the label naming the first author'
  );
  // the room's caps count a shared blob once, under the original's sender, in any order
  const msgs = [
    { ...fr, ts: 500, id: 9 },
    { ...src, riff, ts: 100 }
  ];
  assert.deepEqual(riffsIn(msgs), [{ blob: 'b1', size: 1000, by: 'alice' }]);
  assert.equal(riffsIn(msgs.reverse()).length, 1);
  assert.deepEqual(messageChange({ ...fr, id: 9 }, { t: 'delete', channel: 'random', id: 9 }, bob).freed, ['b1'], 'the rule frees; the server keeps a blob another message lists');
});

test('forward on the host: the copy is the forwarder own by install key (deletable in a new visit), and its echo never carries byKey', async () => {
  const host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile: path.join(fs.mkdtempSync(path.join(os.tmpdir(), 'ping-floyd-')), 'chat.json') });
  await host.ready;
  const raw = [];
  const join = async (name, more) => {
    const c = client();
    c.ws.on('message', (r) => raw.push(String(r)));
    await c.join(name, 'pw', more);
    return [c, await c.next('welcome')];
  };
  try {
    const K = 'alice-install-key-0123456789';
    const [h] = await join('host');
    const friend = async () => {
      const [c, w] = await join('alice', { ownerKey: K });
      h.send({ t: 'admin', do: 'unadmin', id: w.id });
      await noticeLike(c, /no longer an admin/);
      return [c, w];
    }; // on this machine everyone starts an admin
    const [a] = await friend();
    a.send({ t: 'chat', channel: 'general', text: 'hi' });
    const hi = (await a.next('chat')).msg;
    a.send({ t: 'forward', channel: 'random', src: { channel: 'general', id: hi.id } });
    const f = (await a.next('chat')).msg;
    a.ws.close();
    const [a2, w2] = await friend();
    assert.ok(w2.mine.includes(f.id), 'the forward is hers after a new visit');
    a2.send({ t: 'delete', channel: 'random', id: f.id });
    assert.equal((await a2.next('update')).msg.deleted, true);
    assert.ok(!raw.some((r) => r.includes('byKey')), 'no client ever got a byKey');
    a2.ws.close();
    h.ws.close();
  } finally {
    await host.close();
  }
});

test('forward on the host: a copy with its author, refused sources, a DM, a riff by reference kept until the last message (delete, deleted channel, trim)', async () => {
  const { KEEP } = require('../shared/rules.ts');
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'ping-floyd-'));
  const host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile: path.join(dir, 'chat.json') });
  await host.ready;
  const base = `http://127.0.0.1:${PORT}`;
  const file = (blob) => path.join(dir, 'jam', blob);
  const wait = (ms) => new Promise((r) => setTimeout(r, ms));
  const gone = async (blob) => {
    for (let i = 0; i < 20 && fs.existsSync(file(blob)); i++) await wait(50);
    return !fs.existsSync(file(blob));
  };
  const until = async (c, t, ok) => {
    let m;
    do m = await c.next(t);
    while (!ok(m));
    return m;
  };
  try {
    const a = client(),
      b = client();
    await a.join('alice', 'pw');
    await b.join('bob', 'pw');
    const wa = await a.next('welcome');
    const wb = await b.next('welcome');
    const say = async (text, channel = 'general') => {
      a.send({ t: 'chat', channel, text });
      return (await until(b, 'chat', (m) => m.msg.text === text)).msg;
    };
    const hello = await say('hello');
    const src = { channel: 'general', id: hello.id };
    b.send({ t: 'forward', channel: 'random', src, text: 'evil', riff: { blob: 'x' } });
    const f = (await until(b, 'chat', (m) => m.msg.channel === 'random')).msg;
    assert.deepEqual([f.text, f.name, f.fwd, f.riff], ['hello', 'bob', { name: 'alice', channel: 'general', ts: hello.ts }, undefined], 'the server copies the message; the sender names only where');
    b.send({ t: 'forward', channel: 'general', src: { channel: 'random', id: f.id } });
    assert.equal((await until(b, 'chat', (m) => m.msg.channel === 'general' && m.msg.fwd)).msg.fwd.name, 'alice');
    b.send({ t: 'edit', channel: 'random', id: f.id, text: "words in alice's name" }); // the label would name her
    await noticeLike(b, /forwarded message can't be edited/);

    const gonedmsg = await say('bye');
    a.send({ t: 'delete', channel: 'general', id: gonedmsg.id });
    const file1 = await say('pic [file:ab-12]');
    for (const [m, re] of [
      [{ channel: 'random', src: { channel: 'nope', id: 1 } }, /gone/],
      [{ channel: 'random', src: { channel: 'general', id: 99999 } }, /gone/],
      [{ channel: 'random', src: { channel: 'random', id: hello.id } }, /gone/],
      [{ channel: 'random', src: { channel: 'general', id: gonedmsg.id } }, /gone/],
      [{ channel: 'random' }, /gone/],
      [{ channel: 'random', src: { channel: 'general', id: file1.id } }, /Files/],
      [{ channel: 'nope', src }, /channel is gone/]
    ]) {
      b.send({ t: 'forward', ...m });
      await noticeLike(b, re);
    }

    // a DM goes the DM way: text and where it came from, never stored
    b.send({ t: 'dm', to: wa.id, src });
    const dm = (await a.next('dm')).msg;
    assert.deepEqual([dm.text, dm.name, dm.fwd.name], ['hello', 'bob', 'alice']);
    b.send({ t: 'dm', to: wb.id, src });
    await noticeLike(b, /yourself/);

    // a riff: forwarded by reference to the same file
    const riff = async (channel, req) => {
      const bytes = audio(Buffer.from(Array.from({ length: 2000 }, (_, i) => (i * 5) & 255)), 'mp3'); // a riff upload must look like MP3 (audioOk)
      a.send({ t: 'jam', do: 'riff', req, channel, size: bytes.length, length: 2.5, peaks: [0.25] });
      const { ticket } = await a.next('jamTicket');
      const { blob } = await (await fetch(`${base}/jam/${ticket}`, { method: 'POST', body: bytes })).json();
      return (await until(a, 'chat', (m) => m.msg.riff?.blob === blob)).msg;
    };
    const fwd = async (m, channel) => {
      b.send({ t: 'forward', channel, src: { channel: m.channel, id: m.id } });
      return (await until(b, 'chat', (x) => x.msg.channel === channel && x.msg.fwd && x.msg.riff)).msg;
    };
    const m1 = await riff('general', 1);
    const f1 = await fwd(m1, 'random');
    assert.equal(f1.riff.blob, m1.riff.blob);
    b.send({ t: 'dm', to: wa.id, src: { channel: 'general', id: m1.id } });
    assert.equal((await a.next('dm')).msg.riff, undefined, 'a DM carries no audio');
    a.send({ t: 'delete', channel: 'general', id: m1.id });
    await until(a, 'update', (m) => m.msg.id === m1.id);
    await wait(300);
    assert.ok(fs.existsSync(file(m1.riff.blob)), 'the original deleted: the forward still lists the audio');
    a.send({ t: 'delete', channel: 'random', id: f1.id });
    assert.ok(await gone(m1.riff.blob), 'the last message gone: the audio goes');

    // a deleted channel, then the trim, each with a forward elsewhere
    const m2 = await riff('random', 2);
    const f2 = await fwd(m2, 'general');
    a.send({ t: 'admin', do: 'deletechannel', name: 'random' });
    await wait(300);
    assert.ok(fs.existsSync(file(m2.riff.blob)), 'its channel deleted: the forward keeps the audio');
    for (let i = 0; i < KEEP; i++) a.send({ t: 'chat', channel: 'general', text: `m${i}` });
    for (let i = 0; i < KEEP; i++) await a.next('chat');
    assert.ok(await gone(m2.riff.blob), `the trim of the last message (${f2.id}) frees it`);
    a.ws.close();
    b.ws.close();
  } finally {
    await host.close();
  }
});

test('jam: a take goes to Google Drive from disk in 5 MiB pieces with Content-Range, resuming from what Google says it has', async () => {
  const { driveUpload, PIECE } = require('../desktop/drive-upload.ts');
  const bytes = new Uint8Array(PIECE * 2 + 1000).map((_, i) => i & 255);
  const file = path.join(fs.mkdtempSync(path.join(os.tmpdir(), 'pf-drive-')), 'take.flac');
  fs.writeFileSync(file, bytes);
  const got = new Uint8Array(bytes.length),
    seen = [];
  let have = -1;
  const fake = async (url, { method, body, headers }) => {
    // Google: keeps only half of the first piece
    seen.push([method, url, headers['Content-Range']]);
    const [, from, to, total] = headers['Content-Range'].match(/bytes (\d+)-(\d+)\/(\d+)/).map(Number);
    assert.equal(to - from + 1, body.length);
    const keep = from === 0 ? body.length / 2 : body.length;
    got.set(body.subarray(0, keep), from);
    have = from + keep - 1;
    if (have + 1 < total) return new Response(null, { status: 308, headers: { Range: `bytes=0-${have}` } });
    return Response.json({ id: 'file-id-123456' });
  };
  assert.equal(await driveUpload('https://x/session', file, { fetch: fake }), 'file-id-123456');
  assert.deepEqual(got, bytes);
  assert.deepEqual(
    seen.map((s) => s[2]),
    [`bytes 0-${PIECE - 1}/${bytes.length}`, `bytes ${PIECE / 2}-${PIECE * 1.5 - 1}/${bytes.length}`, `bytes ${PIECE * 1.5}-${bytes.length - 1}/${bytes.length}`]
  );
  await assert.rejects(driveUpload('https://x/session', file, { fetch: async () => Response.json({ error: 'no' }, { status: 403 }) }), /refused the upload \(403\)/);
});

test('jam MIDI: instrument tracks, regions (notes checked, sorted, capped), edits that stale the bounce, split/join, tempo, bounces', () => {
  const { JAM, jamChange, jamAdd, jamLocksOf } = require('../shared/rules.ts');
  const { playable, clipEdit, editStep } = require('../renderer/jam-pass.ts');
  const alice = { id: 1, name: 'alice' },
    bob = { id: 2, name: 'bob' };
  let songs = [];
  const apply = (c) => {
    assert.ok(!c.error, c.error);
    songs = c.removed ? songs.filter((s) => s.id !== c.removed) : [...songs.filter((s) => s.id !== c.song.id), c.song];
    return c;
  };
  const s = apply(jamChange(songs, { do: 'new', name: 'Grooves', bpm: 120 }, alice)).song;
  const ch = (msg, who = bob, opts) => jamChange(songs, { song: s.id, ...msg }, who, opts);
  const song = () => songs.find((x) => x.id === s.id);

  // the sound: a built-in kind, or a plug-in (name, vendor, hex class id, rt); anything else refused; a state never comes this way
  assert.equal(ch({ do: 'addtrack', sound: { kind: 'organ' } }).error, 'Unknown sound.');
  assert.equal(ch({ do: 'addtrack', sound: { kind: 'plugin', name: 'EZdrummer 3', cid: 'not hex' } }).error, 'Unknown sound.');
  apply(ch({ do: 'addtrack', name: 'Drums', sound: { kind: 'plugin', name: 'E'.repeat(80), vendor: 'Toontrack', cid: 'ABCDEF0123456789', rt: true, state: { blob: 'x' } } }));
  assert.deepEqual(song().tracks[0].sound, { kind: 'plugin', name: 'E'.repeat(64), vendor: 'Toontrack', cid: 'ABCDEF0123456789', rt: true });
  apply(ch({ do: 'addtrack', name: 'Keys', sound: { kind: 'keys', extra: 1 } }));
  apply(ch({ do: 'addtrack', name: 'Gtr' }));
  const [drums, keys, gtr] = song().tracks;
  assert.deepEqual(keys.sound, { kind: 'keys' });
  assert.equal(gtr.sound, undefined);

  // a region: instrument tracks only; notes [t, dur, key, vel] whole and in range, sorted by t then key
  assert.equal(ch({ do: 'midi', track: gtr.id, start: 0, length: 96000, notes: [] }).error, 'MIDI goes on an instrument track.');
  assert.match(ch({ do: 'upload', track: keys.id, ext: 'wav', size: 10, start: 0, length: 10 }).error, /Audio goes on an audio track/);
  for (const notes of [[0, 1, 60], [0, 0, 60, 100], [0, 1, 128, 100], [0, 1, 60, 0], [-1e9, 1, 60, 100], [0.5, 1, 60, 100], [0, 1, 60, '100'], 'x', Array(4 * JAM.NOTES + 4).fill(1)]) {
    assert.match(ch({ do: 'midi', track: keys.id, start: 0, length: 96000, notes }).error, /A region holds up to 4096 notes/, JSON.stringify(notes).slice(0, 40));
  }
  apply(ch({ do: 'midi', track: keys.id, start: 48000, length: 96000, notes: [960, 480, 64, 90, 0, 480, 67, 100, 0, 480, 60, 100] }));
  let r = song().tracks[1].clips[0];
  assert.deepEqual([r.notes, r.start, r.in, r.length, r.v, r.stale, r.by, r.blob], [[0, 480, 60, 100, 0, 480, 67, 100, 960, 480, 64, 90], 48000, 0, 96000, 1, true, 'bob', undefined]);
  apply(ch({ do: 'midi', track: drums.id, start: 0, length: 96000 })); // empty is fine
  // no track: a new instrument track with it, in one change (a .mid's part)
  assert.equal(ch({ do: 'midi', name: 'Bass', start: 0, length: 9 }).error, 'Unknown sound.');
  assert.equal(ch({ do: 'midi', track: 99, start: 0, length: 9 }).error, 'That track is gone.');
  const made = apply(ch({ do: 'midi', name: 'Bass', sound: { kind: 'bass' }, start: 0, length: 96000, notes: [0, 480, 40, 100] })).song;
  assert.deepEqual([made.tracks.length, made.tracks[3].name, made.tracks[3].sound, made.tracks[3].clips.map((c) => [c.id, c.notes.length])], [4, 'Bass', { kind: 'bass' }, [[made.next - 1, 4]]]);
  apply(ch({ do: 'deltrack', track: made.tracks[3].id }));
  // the song's note cap counts every region (a full region's message stays far under the 256 KB one)
  const full = Array.from({ length: JAM.NOTES }, (_, i) => [i, 1, 36, 100]).flat();
  assert.ok(JSON.stringify({ t: 'jam', do: 'midi', song: s.id, track: drums.id, start: 0, length: 96000, notes: full.map((_, i) => (i % 4 < 2 ? 8640000 : 127)) }).length < 100 * 1024);
  apply(ch({ do: 'midi', track: drums.id, start: 96000, length: 96000, notes: full }));
  const r2 = song().tracks[0].clips[1];
  assert.match(ch({ do: 'midi', track: drums.id, start: 0, length: 9, notes: full }).error, /A song holds 8192 notes/);
  assert.match(ch({ do: 'clip', track: drums.id, clip: song().tracks[0].clips[0].id, notes: full }).error, /A song holds 8192 notes/);

  // edits: notes, a trim or a new sound stale the bounce (v++); a move, gain or fades don't
  const edit = (more, who = bob) => apply(ch({ do: 'clip', track: keys.id, clip: r.id, ...more }, who));
  const now = () => song().tracks[1].clips[0];
  edit({ start: 96000, gain: 0.5, fadeIn: 100 });
  assert.deepEqual([now().start, now().v, now().stale], [96000, 1, true]);
  // a bounce: a ticket like a take's (onto that region), then jamAdd replaces its file; up to date only for its version
  assert.match(ch({ do: 'upload', track: keys.id, bounce: 999, ext: 'flac', size: 10, pre: 0, end: 1, v: 1 }).error, /region is gone/);
  assert.match(ch({ do: 'upload', track: keys.id, bounce: r.id, ext: 'mp3', size: 10, pre: 0, end: 1, v: 1 }).error, /FLAC or WAV/);
  assert.match(ch({ do: 'upload', track: keys.id, bounce: r.id, ext: 'flac', size: 10, pre: 24000, tail: JAM.TAIL_MAX + 1, end: 1, v: 1 }).error, /no place/);
  const bounce = (v, blob, more) =>
    apply(jamAdd(songs, ch({ do: 'upload', track: keys.id, bounce: r.id, ext: 'flac', size: 1000, pre: 24000, tail: 48000, end: 24000 + 96000 + 30000, v, ...more }).upload, blob, bob));
  bounce(0, 'b-old'); // rendered before an edit: the audio is kept, still stale
  assert.deepEqual([now().blob, now().in, now().tail, now().end, now().stale], ['b-old', 24000, 48000, 150000, true]);
  const swap = bounce(1, 'b-1');
  assert.deepEqual([now().blob, now().stale, swap.freed], ['b-1', undefined, ['b-old']], 'the current version: up to date, the old file freed');
  // it plays its window and its decay, cut at the file's end (older apps play the window)
  assert.deepEqual(playable(song())[1], [{ blob: 'b-1', ext: 'flac', start: 96000, in: 24000, length: 126000, gain: 0.5, fadeIn: 100, fadeOut: 0 }]);
  assert.deepEqual(playable(song())[0], [], 'regions with no bounce yet play nothing');
  edit({ start: 100000 });
  assert.equal(now().stale, undefined, 'a move keeps the bounce');
  edit({ notes: [0, 960, 48, 100] });
  assert.deepEqual([now().v, now().stale, now().blob], [2, true, 'b-1'], 'notes: v++, the old bounce plays on');
  bounce(2, 'b-2');
  // a trim from the left: start and in move together (the old bounce stays in place), the notes stay where they sound
  edit({ start: 100000 + 24000, in: 48000, length: 72000 });
  assert.deepEqual([now().in, now().length, now().notes, now().v, now().stale], [48000, 72000, [-480, 960, 48, 100], 3, true], 'the note before the cut stays, hidden');
  edit({ start: 100000, in: 24000, length: 96000 });
  assert.deepEqual(now().notes, [0, 960, 48, 100], 'its undo brings it back');
  bounce(4, 'b-3');
  edit({ length: 960000 });
  assert.deepEqual([now().length, now().stale], [960000, true], 'a region may grow past its bounce: it renders anew');
  edit({ length: 96000 });
  bounce(6, 'b-4');

  // a split: notes at the seam (t < seam left, the rest rebased), the halves share the bounce, the left without a tail
  edit({ notes: [0, 480, 60, 100, 959, 10, 61, 100, 960, 480, 62, 100] });
  bounce(7, 'b-5');
  apply(ch({ do: 'split', track: keys.id, clip: r.id, at: 100000 + 48000 }));
  const [L, R] = song().tracks[1].clips;
  assert.equal(L.v, 8, 'the left half is a new version: a bounce of the whole still on its way lands stale');
  assert.deepEqual(
    [L.notes, L.tail, L.length, L.stale, R.notes, R.tail, R.in, R.length, R.blob],
    [[0, 480, 60, 100, 959, 10, 61, 100], undefined, 48000, undefined, [0, 480, 62, 100], 48000, 72000, 48000, 'b-5']
  );
  assert.deepEqual(
    playable(song())[1].map((c) => [c.start, c.in, c.length]),
    [
      [100000, 24000, 48000],
      [148000, 72000, 78000]
    ],
    'the right part plays the decay'
  );
  // a bounce of one half keeps the shared file while the other plays it
  const half = jamAdd(songs, ch({ do: 'upload', track: keys.id, bounce: L.id, ext: 'flac', size: 10, pre: 24000, end: 72000, v: L.v }).upload, 'b-L', bob);
  assert.deepEqual([half.freed, half.trash], [[], []]);
  apply(ch({ do: 'join', track: keys.id, clip: L.id, with: R.id })); // the same file, side by side: back into one
  const J = song().tracks[1].clips[0];
  assert.deepEqual([J.notes, J.length, J.tail, J.stale, J.v], [[0, 480, 60, 100, 959, 10, 61, 100, 960, 480, 62, 100], 96000, 48000, undefined, 9]);

  // a tempo change moves every MIDI region with the beat (audio stays put) and stales it
  apply(jamAdd(songs, ch({ do: 'upload', track: gtr.id, ext: 'wav', size: 10, start: 48000, in: 0, length: 48000 }).upload, 'b-gtr', bob));
  apply(ch({ do: 'edit', bpm: 60 }));
  const [d2, k2, g2] = song().tracks;
  assert.deepEqual([k2.clips[0].start, k2.clips[0].length, k2.clips[0].v, k2.clips[0].stale, k2.clips[0].notes], [200000, 192000, J.v + 1, true, J.notes], 'notes stay in ticks');
  assert.deepEqual([d2.clips[1].start, g2.clips[0].start, g2.clips[0].length], [192000, 48000, 48000]);
  // a new sound: every region on that track is bounced again; an audio track has none to change
  const vs = () => song().tracks[0].clips.map((c) => c.v);
  const before = vs();
  apply(ch({ do: 'track', track: drums.id, sound: { kind: 'drums' } }));
  assert.deepEqual(
    vs(),
    before.map((v) => v + 1)
  );
  apply(ch({ do: 'track', track: drums.id, sound: { kind: 'drums' } }));
  assert.deepEqual(
    vs(),
    before.map((v) => v + 1),
    'the same sound again changes nothing'
  );
  assert.match(ch({ do: 'track', track: gtr.id, sound: { kind: 'keys' } }).error, /plays audio/);
  assert.equal(ch({ do: 'track', track: drums.id, sound: { kind: 'flute' } }).error, 'Unknown sound.');

  // undo and redo of a notes edit, as the room applies it
  const was = now(),
    change = { notes: [0, 480, 72, 64] };
  const e = clipEdit(k2, was, change);
  assert.deepEqual(e.before.notes, was.notes);
  edit(change);
  apply(ch(editStep(song(), e, 'undo')));
  assert.deepEqual(now().notes, was.notes);
  assert.equal(editStep(song(), e, 'undo'), null, 'already undone');
  assert.deepEqual(
    editStep({ tracks: [{ id: 1, clips: [{ id: 2 }] }] }, { kind: 'clip', track: 1, clip: 2, before: { notes: [0, 1, 1, 1] }, after: { notes: [] } }, 'undo').notes,
    [0, 1, 1, 1],
    'no notes reads as []'
  );
  assert.equal(ch({ do: 'clip', track: gtr.id, clip: g2.clips[0].id, notes: [] }).error, 'Notes go on an instrument track.');

  // someone recording on the track: no new region, no notes edit there
  const locks = jamLocksOf([{ id: alice.id, name: 'alice', jamLock: { song: s.id, tracks: [keys.id], takes: 1, since: Date.now() } }]);
  assert.match(ch({ do: 'midi', track: keys.id, start: 0, length: 10 }, bob, { locks }).error, /alice is recording on “Keys”/);
  assert.match(ch({ do: 'clip', track: keys.id, clip: J.id, notes: [] }, bob, { locks }).error, /alice is recording/);
  assert.ok(!ch({ do: 'midi', track: drums.id, start: 0, length: 10 }, bob, { locks }).error, 'other tracks stay open');
  // deleting a region frees its bounce
  assert.deepEqual(apply(ch({ do: 'delclip', track: keys.id, clip: J.id })).freed, ['b-5']);
  assert.ok(r2);
  // an instrument track can't be armed: an older app would record a take refused at upload
  assert.match(ch({ do: 'lock', tracks: [drums.id] }).error, /instrument track/);
});

test('jam MIDI bounces: which regions a change makes due (jam.js bounceSoon), and their notes for pf-host in samples', () => {
  const { jamChange, jamAdd } = require('../shared/rules.ts');
  const { bounceDue, renderNotes } = require('../renderer/jam-pass.ts');
  const bob = { id: 2, name: 'bob' };
  let song = jamChange([], { do: 'new', name: 'B', bpm: 120 }, bob).song;
  const step = (msg) => {
    const was = song,
      r = jamChange([song], { song: song.id, ...msg }, bob);
    assert.ok(!r.error, r.error);
    song = r.song;
    return bounceDue(was, song);
  };
  assert.deepEqual(step({ do: 'addtrack', name: 'Gtr' }), [], 'an audio track has none');
  const made = step({ do: 'midi', name: 'Keys', sound: { kind: 'keys' }, start: 0, length: 96000, notes: [0, 480, 60, 100] });
  const t = song.tracks[1],
    id = t.clips[0].id;
  assert.deepEqual(made, [id], 'a new region (never bounced)');
  assert.deepEqual(step({ do: 'clip', track: t.id, clip: id, start: 48000 }), [], 'a move keeps its bounce (none yet: nothing new to bounce)');
  assert.deepEqual(step({ do: 'clip', track: t.id, clip: id, notes: [0, 480, 62, 100] }), [id], 'a notes edit');
  // its bounce lands: nothing due, nor after a move or a gain change
  const up = jamChange([song], { song: song.id, do: 'upload', track: t.id, bounce: id, ext: 'flac', size: 9, pre: 24000, tail: 0, end: 120000, v: song.tracks[1].clips[0].v }, bob).upload;
  let was = song;
  song = jamAdd([song], up, 'b-1', bob).song;
  assert.deepEqual([bounceDue(was, song), song.tracks[1].clips[0].stale], [[], undefined], 'bounced: fresh');
  assert.deepEqual(step({ do: 'clip', track: t.id, clip: id, start: 0, gain: 0.5 }), []);
  assert.deepEqual(step({ do: 'edit', bpm: 100 }), [id], 'a tempo change');
  assert.deepEqual(step({ do: 'track', track: t.id, sound: { kind: 'pad' } }), [id], 'a new sound');
  // a bounce that lands after another edit stays stale, but isn't due again: whoever made that edit bounces it
  was = song;
  const late = jamChange([song], { song: song.id, do: 'upload', track: t.id, bounce: id, ext: 'flac', size: 9, pre: 24000, tail: 0, end: 120000, v: 1 }, bob).upload;
  song = jamAdd([song], late, 'b-2', bob).song;
  assert.deepEqual([bounceDue(was, song), song.tracks[1].clips[0].stale], [[], true]);
  assert.deepEqual(bounceDue(null, song), [], "just opened: none (nobody's change)");
  assert.deepEqual(bounceDue({ ...song, id: 'other' }, song), [], 'another song');
  // notes in samples from the region's start at the song's tempo, a hidden note left out, one past the end cut there
  assert.deepEqual(renderNotes({ length: 48000, notes: [-480, 960, 60, 100, 0, 480, 62, 90, 900, 480, 64, 80] }, 120), [0, 24000, 62, 90, 45000, 3000, 64, 80]);
});

test('jam MIDI: a split while a bounce is on its way, then joined across bounces; a join after a tempo change', () => {
  const { jamChange, jamAdd } = require('../shared/rules.ts');
  const bob = { id: 2, name: 'bob' };
  let songs = [];
  const apply = (c) => {
    assert.ok(!c.error, c.error);
    songs = [...songs.filter((s) => s.id !== c.song.id), c.song];
    return c;
  };
  const s = apply(jamChange(songs, { do: 'new', name: 'Groove', bpm: 120 }, bob)).song;
  const ch = (msg) => jamChange(songs, { song: s.id, ...msg }, bob);
  const clips = () => songs[0].tracks[0].clips;
  apply(ch({ do: 'midi', name: 'Keys', sound: { kind: 'keys' }, start: 0, length: 96000, notes: [0, 480, 60, 100, 960, 480, 62, 100] }));
  const t = songs[0].tracks[0].id,
    id = clips()[0].id;
  const ticket = (clip, v) => ch({ do: 'upload', track: t, bounce: clip, ext: 'flac', size: 10, pre: 24000, tail: 4800, end: 24000 + 96000 + 4800, v }).upload;
  apply(jamAdd(songs, ticket(id, 1), 'b-0', bob));
  // the whole region's bounce is asked for, then it's split: it lands on the left half stale (its decay holds the right's notes)
  const fly = ticket(id, 1);
  apply(ch({ do: 'split', track: t, clip: id, at: 48000 }));
  apply(jamAdd(songs, fly, 'b-fly', bob));
  const [L, R] = clips();
  assert.deepEqual([L.blob, L.stale, L.v, R.blob, R.stale], ['b-fly', true, 2, 'b-0', undefined]);
  // parts with different bounces, side by side: joined, stale, b's bounce freed
  const j = apply(ch({ do: 'join', track: t, clip: L.id, with: R.id }));
  assert.deepEqual(
    [clips().length, clips()[0].notes, clips()[0].length, clips()[0].stale, clips()[0].v, clips()[0].blob, j.freed],
    [1, [0, 480, 60, 100, 960, 480, 62, 100], 96000, true, 3, 'b-fly', ['b-0']]
  );
  // a tempo change rescales both ends of every region: split halves stay side by side and join again
  apply(ch({ do: 'split', track: t, clip: id, at: 48000 }));
  apply(ch({ do: 'edit', bpm: 70 }));
  const [a, b] = clips();
  assert.deepEqual([a.start, a.length, b.start, b.length], [0, 82286, 82286, 164571 - 82286]);
  apply(ch({ do: 'join', track: t, clip: a.id, with: b.id }));
  assert.deepEqual([clips().length, clips()[0].length, clips()[0].notes, clips()[0].stale], [1, 164571, [0, 480, 60, 100, 960, 480, 62, 100], true]);
});

test('jam: a take plays its last full pass (a short first pass punched in mid-loop, a short last one cut by Stop)', () => {
  const { takePlace, punchEnds } = require('../renderer/jam-pass.ts');
  const p = (start, at, length) => ({ start, in: at, length, extra: 1 });
  assert.deepEqual(takePlace([]), { place: undefined });
  assert.deepEqual(takePlace([p(4800, 100, 96000)]), { place: { start: 4800, in: 100, length: 96000 } });
  const loop = [p(60000, 0, 55200), p(0, 55200, 115200), p(0, 170400, 115200), p(0, 285600, 30000)];
  const got = takePlace(loop);
  assert.deepEqual([got.lane, got.place, got.lanes.length, got.lanes[0]], [2, { start: 0, in: 170400, length: 115200 }, 4, { start: 60000, in: 0, length: 55200 }]);
  assert.equal(takePlace([p(0, 0, 115200), p(0, 115200, 115200)]).lane, 1);
  // punch in/out: a take recorded from a pre-roll (its file starts 300 samples of round trip before the punch-in) is cut to it
  assert.deepEqual(takePlace([p(95700, 0, 140000)], { start: 96000, end: 192000 }), { place: { start: 96000, in: 300, length: 96000 } });
  assert.deepEqual(takePlace([p(0, 0, 50000)], { start: 96000, end: 192000 }), { place: undefined }); // stopped before the punch-in
  assert.deepEqual(takePlace([p(100000, 0, 50000)], { start: 96000, end: 192000 }).place, { start: 100000, in: 0, length: 50000 }); // punched in late, stopped early
  // Loop + punch: each pass's lane cut to the range (bar 2 of a 2-bar loop), the last full one playing; one that misses it goes
  const lp = takePlace([p(95700, 0, 96300), p(0, 96300, 192000), p(0, 288300, 192000), p(0, 480300, 50000)], { start: 96000, end: 192000 });
  assert.deepEqual(
    [lp.lane, lp.place, lp.lanes],
    [
      2,
      { start: 96000, in: 384300, length: 96000 },
      [
        { start: 96000, in: 300, length: 96000 },
        { start: 96000, in: 192300, length: 96000 },
        { start: 96000, in: 384300, length: 96000 }
      ]
    ]
  );
  // the take ends itself at the punch-out unless the punch overlaps a running loop
  const pr = { start: 96000, end: 192000 };
  assert.deepEqual(
    [
      punchEnds(pr, null),
      punchEnds(pr, { start: 0, end: 192000 }),
      punchEnds(pr, { start: 150000, end: 300000 }),
      punchEnds(pr, { start: 0, end: 96000 }),
      punchEnds(pr, { start: 192000, end: 288000 })
    ],
    [true, false, false, true, true]
  );
  // the loop wraps only from before its end; a take by where it starts: a punch past the loop plays on through its pre-roll (#404)
  const { loopUntil } = require('../renderer/jam-pass.ts'),
    l1 = { start: 0, end: 96000 };
  assert.deepEqual([loopUntil(l1, 0), loopUntil(l1, 96000), loopUntil(false, 0), loopUntil(l1, 48000, 0), loopUntil(l1, 48000, 144000)], [96000, Infinity, Infinity, 96000, Infinity]);
  // and pass() (the browser path) uses it: a pre-roll from 1 s inside the loop plays on to the punch at 3 s
  const pass = require('vm').runInNewContext(require('./classic')('jam-play.js').match(/\nfunction pass\([\s\S]*?\n\}/)[0] + '\npass', {
    RATE: 48000,
    beat: () => 24000,
    loopRange: () => l1,
    loopUntil,
    heard: () => [],
    jam: { loop: { on: true }, rec: { at: 144000 }, song: null }
  });
  assert.ok(pass(1, 0).until * 48000 > 144000);
  // Play from the song's end on starts at the top (#439), but not while looping nor in an empty song (frame() stops neither)
  const playFrom = (pos, end, on = false) =>
    require('vm').runInNewContext(require('./classic')('jam-play.js').match(/\nconst playFrom = .*/)[0] + '\nplayFrom()', {
      nowPos: () => pos,
      songEnd: () => end,
      jam: { loop: { on } }
    });
  assert.deepEqual([playFrom(300000, 288000), playFrom(288000, 288000), playFrom(100000, 288000), playFrom(300000, 288000, true), playFrom(300000, 0)], [0, 0, 100000, 300000, 300000]);
});

test("jam: a pf-host take stops at the room's file cap from its FLAC size so far (engState), not with a linked Drive or an older pf-host", () => {
  const { JAM } = require('../shared/rules.ts');
  const said = [],
    ctx = {
      RATE: 48000,
      JAM_FILE_MAX: JAM.FILE_MAX,
      JAM_FULL: 'full',
      performance,
      jamStatus: (x) => said.push(x),
      stopRecording: () => said.push('stop'),
      paintTransport() {},
      paintHead() {},
      jamPlaying: () => true,
      state: {},
      jam: { rec: { state: 'recording', takes: [{}] } }
    };
  const engState = require('vm').runInNewContext(require('./classic')('jam-play.js').match(/\nfunction engState\([\s\S]*?\n\}/)[0] + '\nengState', ctx);
  const ev = (bytes, encoded = 48000 * 200) => ({ playing: true, recording: true, recorded: 48000 * 200, encoded, bytes });
  engState(ev(JAM.FILE_MAX - 400000)); // 200 s of take at 50 MB less 400 KB: room for the last second at its worst
  engState(ev(undefined)); // an older pf-host: no bytes
  ctx.state.drive = { linked: true };
  engState(ev(JAM.FILE_MAX));
  assert.deepEqual(said, []);
  ctx.state.drive = null;
  engState(ev(JAM.FILE_MAX - 400000, 48000 * 199)); // a second not encoded yet: it might not fit
  assert.deepEqual(said, ['full', 'stop']);
});

test('jam: Play and Pause work on the first press while pf-host plays the song, even before its state catches up (#679)', async () => {
  const src = require('./classic')('jam-play.js');
  const part = (re) => src.match(re)[0];
  const sent = [];
  let reply = (cmd) => ({ playing: cmd === 'jam.play' ? false : undefined, pos: 0 }); // a device that reports playing later, by event
  const ctx = {
    RATE: 48000,
    performance,
    together: { joined: false },
    rtc: { playsFor: 'me' },
    desktop: false,
    state: {},
    jam: { openId: 's', eng: { loaded: 's', playing: false, pos: 0 }, queue: Promise.resolve(), loop: { on: false } },
    engineOn: () => true,
    engineSync: async () => true,
    syncTempo: async () => {},
    syncLoop: async () => {},
    ncall: async (cmd) => (sent.push(cmd), reply(cmd)),
    browserPlay() {},
    browserStop() {},
    paintTransport() {},
    paintHead() {},
    jamStatus() {},
    songEnd: () => 0,
    nowPos: () => 0,
    roomNow: () => 0,
    setTimeout
  };
  const fns = [/\nconst engHas[\s\S]*?\nfunction seek/, /\nconst eng = .*/, /\nfunction engState\([\s\S]*?\n\}/, /\nfunction engError\([\s\S]*?\n\}/]
    .map(part)
    .join('\n')
    .replace('\nfunction seek', '');
  const { togglePlay, jamPlaying, engState, play, stopPlayback } = require('vm').runInNewContext(`${fns}\n({ togglePlay, jamPlaying, engState, play, stopPlayback })`, ctx);
  const settle = () => ctx.jam.queue.catch(() => {});
  togglePlay();
  assert.equal(jamPlaying(), true, 'Pause shows at once');
  await settle();
  assert.equal(jamPlaying(), true, "pf-host's late playing:false doesn't undo the press");
  engState({ event: 'jam', playing: true, pos: 4800 });
  togglePlay();
  assert.equal(jamPlaying(), false, 'one press pauses');
  await settle();
  assert.deepEqual(sent.slice(-2), ['jam.play', 'jam.stop']);
  // Pause pressed while Play still syncs: nothing plays
  sent.length = 0;
  togglePlay();
  togglePlay();
  await settle();
  assert.deepEqual([sent, jamPlaying()], [['jam.stop'], false]);
  // pf-host refuses: its own state shows again
  reply = () => Promise.reject(new Error('no'));
  togglePlay();
  await settle();
  assert.equal(jamPlaying(), false);
  // pf-host's real replies (jam.play says playing at once): Play, Pause, Play quickly ends playing, with one jam.play
  reply = (cmd) => ({ playing: cmd === 'jam.play' || (cmd !== 'jam.stop' && ctx.jam.eng.playing), pos: 0 });
  sent.length = 0;
  togglePlay();
  togglePlay();
  togglePlay();
  await settle();
  assert.deepEqual([sent, jamPlaying(), ctx.jam.eng.playing], [['jam.stop', 'jam.seek', 'jam.play'], true, true]);
  // a play for everyone replaced while the first still waits for its start (together.js endTogether, joinPlay): the new one plays
  togglePlay();
  await settle();
  sent.length = 0;
  ctx.together.play = { song: 'a' };
  play(0, 30);
  await new Promise((r) => setTimeout(r, 10)); // its chain waits for the start now
  ctx.together.play = { song: 'b' };
  stopPlayback();
  play(0, 40);
  await settle();
  assert.deepEqual([sent, jamPlaying()], [['jam.seek', 'jam.stop', 'jam.seek', 'jam.play'], true]);
});

test("jam: a browser strip's take is placed as pf-host places its own (passesOf), on pf-host's clock when it plays (pfOffset, fileRate)", () => {
  const { passesOf, pfOffset, fileRate, takePlace } = require('../renderer/jam-pass.ts');
  // no loop: the file starts `latency` before the record point; the count-in before it (head) stays in the file, unplayed
  assert.deepEqual(passesOf({ at: 96000, recorded: 48000, latency: 300, loop: null }), [{ in: 0, start: 95700, length: 48000 }]);
  assert.deepEqual(passesOf({ at: 96000, recorded: 48000, latency: 300, loop: null, head: 1000 }), [{ in: 1000, start: 95700, length: 48000 }]);
  assert.deepEqual(passesOf({ at: 0, recorded: 48000, latency: 300, loop: null }), [{ in: 300, start: 0, length: 47700 }]); // nothing before the song
  assert.deepEqual(passesOf({ at: 96000, recorded: 48000, latency: 0, loop: null, head: -500 }), [{ in: 0, start: 96500, length: 47500 }]); // began late
  // a loop from its start: each pass starts `latency` after its wrap in the file; a last pass under 0.25 s goes (pf-host's numbers)
  assert.deepEqual(passesOf({ at: 0, recorded: 200000, latency: 300, loop: { start: 0, end: 96000 } }), [
    { in: 300, start: 0, length: 96000 },
    { in: 96300, start: 0, length: 96000 }
  ]);
  assert.deepEqual(passesOf({ at: 60000, recorded: 300000, latency: 0, loop: { start: 0, end: 115200 } }).slice(0, 2), [
    { in: 0, start: 60000, length: 55200 },
    { in: 55200, start: 0, length: 115200 }
  ]);
  assert.equal(takePlace(passesOf({ at: 0, recorded: 400000, latency: 300, loop: { start: 0, end: 96000 }, head: 96000 })).lanes[0].in, 96300);
  // the e2e's loop take (bar 1 at 100 BPM, a bar of count-in in the file, ~2.5 passes): a lane per pass, each from the loop's start
  const e2eLoop = passesOf({ at: 0, recorded: 288000, latency: 1440, loop: { start: 0, end: 115200 }, head: 115200 });
  assert.deepEqual(e2eLoop, [
    { in: 116640, start: 0, length: 115200 },
    { in: 231840, start: 0, length: 115200 },
    { in: 347040, start: 0, length: 56160 }
  ]);
  assert.deepEqual([takePlace(e2eLoop).lanes.length, takePlace(e2eLoop).lane, takePlace(e2eLoop).place.start], [3, 1, 0]); // the last full pass plays
  // pf-host's playhead as seen here: true offset 1000 ms, each event 0.2–6 ms late, the loop (2 s) wrapping between them
  const loop = { start: 0, end: 96000 },
    late = [3, 0.2, 5, 1, 6, 2.5, 4, 0.9];
  const events = Array.from({ length: 40 }, (_, i) => ({ t: 1000 + i * 250 + late[i % late.length], pos: (i * 12000) % 96000 }));
  assert.ok(Math.abs(pfOffset(events, loop) - 1000.2) < 1e-9);
  assert.ok(Math.abs(pfOffset(events, loop, 1000 + 25 * 250) - 1000.2) < 1e-9); // the last seconds only, past the 3rd wrap: still 0.2 ms
  assert.ok(Math.abs(pfOffset(events.slice(0, 8), null) - 1000.2) < 1e-9); // before any wrap, no loop
  assert.equal(pfOffset(events, loop, 1e9), null);
  assert.ok(Math.abs(pfOffset(events, loop, 1000 + 2 * 250, 1000 + 4 * 250) - 1001) < 1e-9); // events 3 and 4 only (5 and 1 ms late)
  // the WAV rate for pf-host's clock 100 ppm slow over 2 minutes; short takes and nonsense stay 48000
  assert.equal(fileRate(48000 * 120, 48000 * 120 * (1 - 1e-4)), 48005);
  assert.equal(fileRate(48000 * 30, 48000 * 30 * (1 - 1e-4)), 48000);
  assert.equal(fileRate(48000 * 120, 48000 * 120 * 0.99), 48000);
});

test('jam: a file dropped on the timeline lands where it was dropped, on the nearest beat with Snap, never before the song', () => {
  const { dropStart } = require('../renderer/jam-pass.ts');
  const beat = 28800; // 100 BPM
  assert.equal(dropStart(100, 40, beat, false), 120000); // 2.5 s at 40 px a second
  assert.equal(dropStart(100, 40, beat, true), 115200); // beat 4.17 → 4
  assert.equal(dropStart(110, 40, beat, true), 144000); // beat 4.58 → 5
  assert.equal(dropStart(-50, 40, beat, true), 0);
  assert.equal(dropStart(0.01, 400, beat, false), 1); // whole samples
});

test("jam editing: trims stay inside what was recorded; undo and redo (as the room applies them) put a take back, never over someone else's edit", () => {
  const { trimmed, clipEdit, editStep } = require('../renderer/jam-pass.ts');
  const { jamChange } = require('../shared/rules.ts');
  // a plain clip: the file runs 0..96000 (end), the window 24000..72000 at timeline 48000
  const c = { id: 1, blob: 'b', start: 48000, in: 24000, length: 48000, end: 96000 };
  assert.deepEqual(trimmed(c, 'start', 40000), { start: 40000, in: 16000, length: 56000 });
  assert.deepEqual(trimmed(c, 'start', 0), { start: 24000, in: 0, length: 72000 }, 'not before the file starts');
  assert.deepEqual(trimmed(c, 'start', 200000), { start: 95520, in: 71520, length: 480 }, 'never shorter than 10 ms');
  assert.deepEqual(trimmed(c, 'end', 200000), { start: 48000, in: 24000, length: 72000 }, 'not past the file');
  assert.deepEqual(trimmed({ ...c, start: 1000 }, 'start', -5000), { start: 0, in: 23000, length: 49000 }, 'not before the song');
  // a MIDI region renders anew: past its bounce's end, and its start back past the file's (the room clamps in at 0)
  const m = { ...c, notes: [0, 480, 60, 100] };
  assert.deepEqual(trimmed(m, 'end', 200000), { start: 48000, in: 24000, length: 152000 });
  assert.deepEqual(trimmed(m, 'start', 0), { start: 0, in: -24000, length: 96000 });
  // what a region plays (and draws and exports) at 120 BPM: notes starting in its window, cut at its end; hidden ones not
  const { tickSamples, notesHeard } = require('../renderer/jam-pass.ts');
  assert.deepEqual([tickSamples(60, 960), tickSamples(120, 480)], [96000, 24000]);
  assert.deepEqual(notesHeard({ length: 48000, notes: [-480, 960, 60, 100, 0, 480, 62, 90, 900, 480, 64, 80, 960, 10, 65, 70] }, 120), [0, 480, 62, 90, 900, 60, 64, 80]);
  // a loop take's pass: the next pass's audio follows it in the file, so the pass is the bound
  const loop = {
    id: 2,
    blob: 'l',
    start: 0,
    in: 100000,
    length: 100000,
    lanes: [
      { start: 0, in: 0, length: 100000 },
      { start: 0, in: 100000, length: 100000 }
    ],
    lane: 1
  };
  assert.deepEqual(trimmed(loop, 'end', 300000), { start: 0, in: 100000, length: 100000 });
  assert.deepEqual(trimmed(loop, 'end', 60000), { start: 0, in: 100000, length: 60000 });

  const me = { id: 1, name: 'ann', byKey: 'k' };
  let songs = [
    {
      id: 's',
      name: 'S',
      bpm: 120,
      beats: 4,
      by: 'ann',
      byKey: 'k',
      ts: 0,
      changed: 0,
      next: 5,
      tracks: [{ id: 't', name: 'T', by: 'ann', gain: 1, pan: 0, stereo: true, mute: false, clips: [{ ...c, ext: 'flac', by: 'ann', size: 1 }] }]
    }
  ];
  const t = songs[0].tracks[0];
  const apply = (msg) => {
    assert.ok(msg, 'a step');
    const r = jamChange(songs, { song: 's', ...msg }, me);
    assert.ok(!r.error, r.error);
    songs = [r.song];
    return r.song;
  };
  const clip = () => songs[0].tracks[0].clips;
  // a trim, gain and fades, each undone and redone
  const trim = clipEdit(t, c, { ...trimmed(c, 'end', 72000) }),
    gain = clipEdit(t, c, { gain: 0.5, fadeIn: 4800 });
  apply({ do: 'clip', track: 't', clip: 1, ...trim.after });
  apply({ do: 'clip', track: 't', clip: 1, ...gain.after });
  assert.deepEqual([clip()[0].length, clip()[0].gain, clip()[0].fadeIn], [24000, 0.5, 4800]);
  apply(editStep(songs[0], gain, 'undo'));
  assert.deepEqual([clip()[0].gain, clip()[0].fadeIn], [1, 0]);
  assert.equal(editStep(songs[0], gain, 'undo'), null, 'undone already');
  apply(editStep(songs[0], trim, 'undo'));
  assert.equal(clip()[0].length, 48000);
  apply(editStep(songs[0], trim, 'redo'));
  assert.equal(clip()[0].length, 24000);
  // a split undone is a join (the second part found by place, its id the room's), and redone is a split again
  const split = { kind: 'split', track: 't', clip: 1, at: 60000, whole: { start: 48000, length: 24000 } };
  apply(editStep(songs[0], split, 'redo'));
  assert.deepEqual(
    clip().map((x) => [x.id, x.start, x.length]),
    [
      [1, 48000, 12000],
      [5, 60000, 12000]
    ]
  );
  apply(editStep(songs[0], split, 'undo'));
  assert.deepEqual(
    clip().map((x) => [x.id, x.start, x.length]),
    [[1, 48000, 24000]]
  );
  apply(editStep(songs[0], split, 'redo'));
  assert.deepEqual(
    clip().map((x) => x.id),
    [1, 6]
  );
  // someone else moves the take: your edit isn't undone over theirs
  apply({ do: 'clip', track: 't', clip: 6, start: 70000 });
  assert.equal(editStep(songs[0], split, 'undo'), null);
  const moved = clipEdit(t, clip()[0], { start: 0 });
  apply({ do: 'clip', track: 't', clip: 1, start: 0 });
  apply({ do: 'clip', track: 't', clip: 1, start: 9600 }); // someone else's
  assert.equal(editStep(songs[0], moved, 'undo'), null);
});

test('jam editing: undo restores a trimmed comp; a split undone and redone keeps edits on its second part (new id); never joins over a seam fade', () => {
  const { clipEdit, editStep, stepSent, remapPart } = require('../renderer/jam-pass.ts');
  const { jamChange } = require('../shared/rules.ts');
  const me = { id: 1, name: 'ann', byKey: 'k' };
  const lanes = [
    { start: 0, in: 0, length: 96000 },
    { start: 0, in: 96000, length: 96000 }
  ];
  const take = {
    id: 1,
    blob: 'b',
    ext: 'flac',
    by: 'ann',
    size: 1,
    start: 0,
    in: 96000,
    length: 96000,
    lanes,
    lane: 1,
    comp: [
      { lane: 1, from: 0 },
      { lane: 0, from: 48000 }
    ]
  };
  let song = {
    id: 's',
    name: 'S',
    bpm: 120,
    beats: 4,
    by: 'ann',
    byKey: 'k',
    ts: 0,
    changed: 0,
    next: 5,
    tracks: [{ id: 't', name: 'T', by: 'ann', gain: 1, pan: 0, stereo: true, mute: false, clips: [take] }]
  };
  const undo = [],
    redo = [];
  let remap = null;
  const send = (e, msg) => {
    assert.ok(msg, 'a step');
    remap = stepSent(e, msg) ?? remap;
    const r = jamChange([song], { song: 's', ...msg }, me);
    assert.ok(!r.error, r.error);
    song = r.song;
    if (remap && remapPart(song, remap, [undo, redo])) remap = null;
  };
  const step = (dir) => {
    const [from, to] = dir === 'undo' ? [undo, redo] : [redo, undo],
      e = from.pop();
    to.push(e);
    send(e, editStep(song, e, dir));
  };
  const clips = () => song.tracks[0].clips;
  const t = song.tracks[0];
  // a trim that cuts the comp to one piece; undo puts both pieces back
  const trim = clipEdit(t, take, { start: 0, in: 96000, length: 24000 });
  undo.push(trim);
  send(trim, { do: 'clip', track: 't', clip: 1, ...trim.after });
  assert.deepEqual(clips()[0].comp, [{ lane: 1, from: 0 }]);
  step('undo');
  assert.deepEqual([clips()[0].length, clips()[0].comp], [96000, take.comp]);
  step('redo');
  step('undo');
  // split, then a gain on the second part; undo both, redo both: the gain lands on the part the redo made (a new id)
  redo.length = 0;
  const split = { kind: 'split', track: 't', clip: 1, at: 48000, whole: { start: 0, length: 96000 } };
  undo.push(split);
  send(split, editStep(song, split, 'redo'));
  const b = clips()[1];
  const gain = clipEdit(t, b, { gain: 0.5 });
  undo.push(gain);
  send(gain, { do: 'clip', track: 't', clip: b.id, ...gain.after });
  step('undo');
  step('undo');
  assert.equal(clips().length, 1);
  step('redo');
  step('redo');
  assert.deepEqual(
    clips().map((c) => [c.start, c.length, c.gain ?? 1]),
    [
      [0, 48000, 1],
      [48000, 48000, 0.5]
    ]
  );
  assert.notEqual(clips()[1].id, b.id, 'the room gave the part a new id');
  // someone fades the seam in: undoing the split would drop it, so it isn't
  step('undo'); // the gain
  assert.ok(editStep(song, split, 'undo'), 'joinable');
  song = jamChange([song], { song: 's', do: 'clip', track: 't', clip: clips()[1].id, fadeIn: 4800 }, me).song;
  assert.equal(editStep(song, split, 'undo'), null);
});

test('jam routing: a strip onto a track, one strip per track (the one there moves off), off again', () => {
  const { routeStrip } = require('../renderer/jam-pass.ts');
  const mic = { name: 'Mic' }; // keys are the input objects (jam.routes); strings stand in for the others here
  let r = routeStrip(new Map(), 'g1', 't1');
  r = routeStrip(r, mic, 't2');
  assert.deepEqual(
    [...r],
    [
      ['g1', 't1'],
      [mic, 't2']
    ]
  );
  assert.deepEqual(
    [...routeStrip(r, 'g1', 't3')],
    [
      [mic, 't2'],
      ['g1', 't3']
    ],
    'a strip moves to its new track'
  );
  assert.deepEqual(
    [...routeStrip(r, 'g2', 't1')],
    [
      [mic, 't2'],
      ['g2', 't1']
    ],
    'a track takes one strip: g1 goes back to a new track'
  );
  assert.deepEqual([...routeStrip(r, mic, null)], [['g1', 't1']], 'off');
  assert.equal(r.size, 2, 'the old map is left alone');
});

test("jam arms (#719): one state, each track's Input and R; Record takes the armed tracks, else the default onto a new track", () => {
  const { setInput, takePlan } = require('../renderer/jam-pass.ts');
  const strips = ['g1', 'mic', 'g2'],
    tracks = ['t1', 't2', 't3'];
  let a = { routes: new Map(), armed: new Set() };
  a = setInput(a, 'g1', 't1', false); // Input picked, R off
  assert.deepEqual(takePlan(a, strips, tracks, 'g1'), [['g1', undefined]], 'nothing armed: the default onto a new track');
  a = setInput(a, 'g1', 't1', true);
  a = setInput(a, 'mic', 't2', true);
  assert.deepEqual(
    takePlan(a, strips, tracks, 'g1'),
    [
      ['g1', 't1'],
      ['mic', 't2']
    ],
    'two armed tracks: both in one take'
  );
  a = setInput(a, 'mic', 't1', true);
  assert.deepEqual([...a.armed], ['t1'], "a strip moved onto another track: the one it left (no Input) isn't armed");
  assert.deepEqual(takePlan(a, strips, tracks, 'g1'), [['mic', 't1']]);
  a = setInput(a, null, 't1', true);
  assert.deepEqual([a.routes.size, a.armed.size], [0, 0], 'No input: off, and disarmed');
  a = setInput(setInput(a, 'g2', 't3', true), 'g1', 't2', true);
  assert.deepEqual(takePlan(a, ['g1'], tracks, 'g1'), [['g1', 't2']], "a strip that can't record (Low latency closed) is left out");
  assert.deepEqual(takePlan(a, strips, ['t2'], 'g1'), [['g1', 't2']], 'a deleted track is left out');
  assert.deepEqual(takePlan({ routes: new Map(), armed: new Set() }, [], tracks, undefined), [], 'no strips: nothing');
});

test('jam take folders: a swipe over a lane writes a comp (snapped, cut to the pass, merged, capped) the room takes; a whole take and undo', () => {
  const { swipeComp, sourceAt, clipEdit, editStep, COMP } = require('../renderer/jam-pass.ts');
  const { jamChange, JAM } = require('../shared/rules.ts');
  assert.equal(COMP, JAM.COMP);
  // 120 BPM (a beat: 24000); a short first pass punched in mid-loop, then two full ones; the last plays
  const lanes = [
    { start: 60000, in: 0, length: 84000 },
    { start: 48000, in: 84000, length: 96000 },
    { start: 48000, in: 180000, length: 96000 }
  ];
  const c = { id: 1, blob: 'b', ext: 'flac', by: 'ann', size: 1, start: 48000, in: 180000, length: 96000, lanes, lane: 2 };
  const beat = 24000,
    at = (b) => c.start + b * beat;
  const one = [
    { lane: 2, from: 0 },
    { lane: 1, from: 24000 },
    { lane: 2, from: 48000 }
  ];
  assert.deepEqual(swipeComp(c, 1, at(1.2), at(1.9), beat), one, 'beat 2 of the take, snapped to the beats');
  assert.deepEqual(swipeComp(c, 1, at(1.9), at(1.2), beat), one, 'either way');
  assert.deepEqual(
    swipeComp(c, 1, at(1.2), at(1.9), 480),
    [
      { lane: 2, from: 0 },
      { lane: 1, from: 28800 },
      { lane: 2, from: 45600 }
    ],
    '10 ms'
  );
  assert.deepEqual(swipeComp(c, 1, at(1.2) + 7, at(1.9), 1)[1], { lane: 1, from: 28807 }, 'Alt: free');
  assert.deepEqual(swipeComp(c, 1, at(1.2), at(1.4), beat), null, 'under half a beat: nothing (no comp yet)');
  const merged = swipeComp({ ...c, comp: one }, 1, at(2), at(3), beat);
  assert.deepEqual(
    merged,
    [
      { lane: 2, from: 0 },
      { lane: 1, from: 24000 },
      { lane: 2, from: 72000 }
    ],
    'next to the same lane: one piece'
  );
  assert.deepEqual(swipeComp({ ...c, comp: one }, 1, at(1.5), at(1.6), beat), one, 'a swipe over nothing keeps the comp');
  assert.equal(swipeComp({ ...c, comp: merged }, 2, at(0), at(4), beat), null, "all the take's own lane: no comp");
  assert.deepEqual(
    swipeComp(c, 0, at(0), at(2), 1),
    [
      { lane: 2, from: 0 },
      { lane: 0, from: 12000 },
      { lane: 2, from: 48000 }
    ],
    'cut to what the pass recorded'
  );
  assert.deepEqual(
    swipeComp(c, 1, -99999, at(1), beat),
    [
      { lane: 1, from: 0 },
      { lane: 2, from: 24000 }
    ],
    "from the take's start"
  );
  assert.deepEqual(
    swipeComp(c, 1, at(3), at(99), beat),
    [
      { lane: 2, from: 0 },
      { lane: 1, from: 72000 }
    ],
    'to its end'
  );
  // the cap: a piece cut in the middle adds two
  const many = (n) => ({ ...c, comp: Array.from({ length: n }, (_, i) => ({ lane: i % 2 ? 1 : 2, from: i * 2400 })) });
  assert.equal(swipeComp(many(30), 0, at(0) + 13000, at(0) + 13500, 1).length, 32);
  assert.equal(swipeComp(many(31), 0, at(0) + 13000, at(0) + 13500, 1), undefined, 'past JAM.COMP pieces');
  // what draws the region: the pass each piece plays
  assert.deepEqual(sourceAt({ ...c, comp: one }, 30000), { blob: 'b', off: 84000, lo: 84000, hi: 180000 });
  assert.deepEqual(sourceAt({ ...c, comp: one }, 50000), { blob: 'b', off: 180000, lo: 180000, hi: 276000 });
  assert.deepEqual(sourceAt(c, 50000), { blob: 'b', off: 180000, lo: 180000, hi: 276000 });
  assert.equal(sourceAt({ ...c, lanes: c.lanes.map((l, i) => (i ? { ...l, blob: 'retake' } : l)), comp: one }, 50000).blob, 'retake', 'a retake lane: its own file');
  // the room takes it; a whole take (lane) clears it; undo puts the comp back, then none
  const me = { id: 1, name: 'ann', byKey: 'k' };
  let songs = [
    { id: 's', name: 'S', bpm: 120, beats: 4, by: 'ann', byKey: 'k', ts: 0, changed: 0, next: 5, tracks: [{ id: 't', name: 'T', by: 'ann', gain: 1, pan: 0, stereo: true, mute: false, clips: [c] }] }
  ];
  const t = songs[0].tracks[0],
    clip = () => songs[0].tracks[0].clips[0];
  const apply = (msg) => {
    assert.ok(msg, 'a step');
    const r = jamChange(songs, { song: 's', ...msg }, me);
    assert.ok(!r.error, r.error);
    songs = [r.song];
  };
  const swipe = clipEdit(t, c, { comp: one });
  assert.deepEqual(swipe.before, { comp: null });
  apply({ do: 'clip', track: 't', clip: 1, ...swipe.after });
  assert.deepEqual(clip().comp, one);
  const whole = clipEdit(t, clip(), { lane: 1 });
  apply({ do: 'clip', track: 't', clip: 1, ...whole.after });
  assert.deepEqual([clip().lane, clip().in, clip().comp], [1, 84000, undefined]);
  apply(editStep(songs[0], whole, 'undo'));
  assert.deepEqual([clip().lane, clip().in, clip().comp], [2, 180000, one]);
  assert.equal(editStep(songs[0], whole, 'undo'), null, 'undone already');
  apply(editStep(songs[0], swipe, 'undo'));
  assert.equal(clip().comp, undefined);
  apply(editStep(songs[0], swipe, 'redo'));
  apply({ do: 'clip', track: 't', clip: 1, comp: merged }); // someone else's swipe
  assert.equal(editStep(songs[0], swipe, 'undo'), null, "not over someone else's comp");
  assert.match(jamChange(songs, { song: 's', do: 'clip', track: 't', clip: 1, comp: many(33).comp }, me).error, /up to 32 pieces/);
  // a trimmed take with a comp: picking Take 1 (its pass starts later) cuts the window; undo puts back the lane, the
  // window and the comp exactly
  const trimmedTake = { ...c, length: 72000, end: 276000, comp: one };
  songs = [{ ...songs[0], tracks: [{ ...t, clips: [trimmedTake] }] }];
  const pick = clipEdit(t, trimmedTake, { lane: 0 });
  assert.deepEqual(pick.before, { lane: 2, start: 48000, in: 180000, length: 72000, comp: one });
  apply({ do: 'clip', track: 't', clip: 1, ...pick.after });
  assert.deepEqual([clip().lane, clip().start, clip().in, clip().length, clip().comp], [0, 60000, 0, 60000, undefined]);
  apply(editStep(songs[0], pick, 'undo'));
  assert.deepEqual([clip().lane, clip().start, clip().in, clip().length, clip().comp], [2, 48000, 180000, 72000, one]);
  apply(editStep(songs[0], pick, 'redo'));
  assert.deepEqual([clip().lane, clip().start, clip().length], [0, 60000, 60000]);
});

test('jam: playable() gives pf-host and Web Audio plain clips; a comp is a sub-clip per segment with constant-sum 5 ms crossfades', () => {
  const { playable, levelAt, SEAM } = require('../renderer/jam-pass.ts');
  const base = { id: 1, blob: 'b1', ext: 'flac', by: 'ann', size: 9, start: 4800, in: 100, length: 4000 };
  assert.deepEqual(
    playable({ tracks: [{ clips: [base] }, { clips: [] }] }),
    [[{ blob: 'b1', ext: 'flac', start: 4800, in: 100, length: 4000, gain: 1, fadeIn: 0, fadeOut: 0 }], []],
    'no new fields: as before'
  );
  assert.deepEqual(
    playable({ tracks: [{ clips: [{ ...base, gain: 2, fadeIn: 5000, fadeOut: 10 }] }] })[0][0],
    { blob: 'b1', ext: 'flac', start: 4800, in: 100, length: 4000, gain: 2, fadeIn: 4000, fadeOut: 0 },
    'fades cut to the clip'
  );
  assert.deepEqual(playable(null), []);
  // at most 512 pieces in all (pf-host refuses more): a song one over (racing uploads) still plays, without its last
  const many = playable({ tracks: [{ clips: Array.from({ length: 300 }, () => base) }, { clips: Array.from({ length: 213 }, () => base) }, { clips: [base] }] });
  assert.deepEqual(
    many.map((x) => x.length),
    [300, 212, 0]
  );

  // passes 0 and 1 cover the whole window; pass 2 only 3000-8000 (cut short); lane 9 doesn't exist (the clip's own window)
  const lanes = [
    { start: 0, in: 0, length: 20000 },
    { start: 0, in: 20000, length: 20000 },
    { start: 3000, in: 40000, length: 5000 }
  ];
  const comp = {
    ...base,
    start: 1000,
    in: 0,
    length: 10000,
    gain: 0.5,
    fadeIn: 100,
    fadeOut: 200,
    lanes,
    lane: 0,
    comp: [
      { lane: 0, from: 0 },
      { lane: 1, from: 4000 },
      { lane: 2, from: 6000 }
    ]
  };
  const got = playable({ tracks: [{ clips: [comp] }] })[0];
  const c = (start, at, length, fadeIn, fadeOut) => ({ blob: 'b1', ext: 'flac', start, in: at, length, gain: 0.5, fadeIn, fadeOut });
  assert.equal(SEAM, 240);
  assert.deepEqual(got, [c(1000, 1000, 4120, 100, 240), c(4880, 24880, 2240, 240, 240), c(6880, 43880, 1120, 240, 200)]);
  // every sample plays its segment's pass (file position = lane.in + (s − lane.start)), and the seams sum to the clip's gain
  for (const [k, s] of [
    [0, 1000],
    [1, 5000],
    [2, 7500]
  ]) {
    const l = lanes[comp.comp[k].lane];
    assert.equal(got[k].in + (s - got[k].start), l.in + (s - l.start));
  }
  for (let s = 1000; s < 8000; s++) {
    const sum = got.reduce((v, x) => v + levelAt(x, s), 0),
      want = s < 1100 ? (0.5 * (s - 1000)) / 100 : s >= 7800 ? (0.5 * (8000 - s)) / 200 : 0.5;
    assert.ok(Math.abs(sum - want) < 1e-12, `sample ${s}: ${sum}, not ${want}`);
  }
  assert.deepEqual(playable({ tracks: [{ clips: [{ ...comp, comp: [{ lane: 9, from: 0 }] }] }] })[0], [c(1000, 0, 10000, 100, 200)], "a lane that isn't there: the clip's own window");
  assert.deepEqual(
    playable({ tracks: [{ clips: [{ ...comp, comp: [{ lane: 2, from: 0 }] }] }] })[0],
    [c(3000, 40000, 5000, 100, 200)],
    "one segment: only what its pass recorded, with the clip's fades"
  );
  // never above the clip's gain, never three pieces at once: a fade-in longer than the first segment (the seam wins), and
  // segments shorter than a seam (50 and 250 samples: each seam at most half the shorter neighbour)
  const whole = [
    { start: 0, in: 0, length: 20000 },
    { start: 0, in: 20000, length: 20000 }
  ];
  for (const [fadeIn, cuts] of [
    [5000, [0, 3000, 6000]],
    [0, [0, 100, 150, 400, 410]],
    [300, [0, 100, 150, 400, 410]]
  ]) {
    const pieces = playable({
      tracks: [{ clips: [{ ...base, start: 0, in: 0, length: 1000 + cuts.at(-1), gain: 0.5, fadeIn, fadeOut: 0, lanes: whole, comp: cuts.map((from, k) => ({ lane: k % 2, from })) }] }]
    })[0];
    for (let s = 0; s < 1000 + cuts.at(-1); s++) {
      const on = pieces.filter((x) => levelAt(x, s) > 0),
        sum = on.reduce((v, x) => v + levelAt(x, s), 0);
      assert.ok(sum <= 0.5 + 1e-12 && on.length <= 2, `fade-in ${fadeIn}, cuts ${cuts}, sample ${s}: ${sum} from ${on.length} pieces`);
      if (s >= fadeIn + SEAM) assert.ok(Math.abs(sum - 0.5) < 1e-12, `past the fade-in, sample ${s}: ${sum}`);
    }
  }
});

test("jam: a clip's level (gain × linear fades, pf-host's formula) and the Web Audio ramp points that draw it exactly", () => {
  const { levelAt, levelPoints } = require('../renderer/jam-pass.ts');
  const c = { start: 1000, length: 1000, gain: 0.5, fadeIn: 100, fadeOut: 200 };
  assert.deepEqual(
    [999, 1000, 1050, 1100, 1799, 1800, 1900, 1999, 2000].map((s) => levelAt(c, s)),
    [0, 0, 0.25, 0.5, 0.5, 0.5, 0.25, 0.5 / 200, 0]
  );
  assert.deepEqual(levelPoints(c, 0), [
    [1000, 0],
    [1100, 0.5],
    [1800, 0.5],
    [2000, 0]
  ]);
  assert.deepEqual(
    levelPoints(c, 1050),
    [
      [1050, 0.25],
      [1100, 0.5],
      [1800, 0.5],
      [2000, 0]
    ],
    'starting mid-fade: the value there first'
  );
  assert.deepEqual(levelPoints(c, 1900), [
    [1900, 0.25],
    [2000, 0]
  ]);
  assert.deepEqual(
    levelPoints({ ...c, fadeIn: 0, fadeOut: 0 }, 0),
    [
      [1000, 0.5],
      [2000, 0.5]
    ],
    'no fades: a flat gain to the end'
  );
  // straight lines between the points are the level at every sample of the clip
  for (const from of [0, 1050, 1900]) {
    const pts = levelPoints(c, from);
    for (let s = pts[0][0]; s < 2000; s++) {
      const k = pts.findLastIndex(([x]) => x <= s),
        [x0, v0] = pts[k],
        [x1, v1] = pts[k + 1] ?? pts[k];
      const v = x1 === x0 ? v0 : v0 + ((v1 - v0) * (s - x0)) / (x1 - x0);
      assert.ok(Math.abs(v - levelAt(c, s)) < 1e-12, `from ${from}, sample ${s}: ${v} vs ${levelAt(c, s)}`);
    }
  }
});

test('the Beth easter egg: the ways people say it, not names or words that only start the same', () => {
  const { BETH } = require('../renderer/beth.ts');
  for (const s of [
    'beth is gay',
    'beths gay',
    "beth's gay",
    'beth’s gay',
    'beth is so gay',
    'Beth is sooo very gay',
    'beth iz gay',
    'beth = gay',
    'beth=gay',
    'BETH IS GAY!!!',
    'gay beth',
    'lol beth is totally gayyy',
    'beth gay'
  ])
    assert.ok(BETH.test(s), s);
  for (const s of ["bethany's gaye", 'bethgay', 'elizabeth is gay', 'beth is not gay', "beth isn't gay", 'gay bethany', "beth's gaming", 'beth is great', 'beth is gaye', 'gaye beth'])
    assert.ok(!BETH.test(s), s);
});

test("/ee: admins' extra phrases, normalised like the matcher, whole words; 2–60 characters, 20 a room; junk refused; kept across a host restart", async () => {
  const { eeNorm, eeHit } = require('../renderer/beth.ts');
  const { eeChange, eeOf, EE_MAX } = require('../shared/rules.ts');
  assert.equal(eeNorm("  Rock'n   ROLL!! "), 'rockn roll');
  for (const s of ['rockn roll', "ROCK'N ROLL!!!", 'lol rock’n  rolll', 'rrockn roll']) assert.equal(eeHit(s, ['rockn roll']), 'rockn roll', s);
  for (const s of ['rockn rolled', 'xrockn roll', 'rock roll', '']) assert.ok(!eeHit(s, ['rockn roll']), s);
  assert.equal(eeHit('rockn roll', []), null);
  assert.equal(eeHit('rock, rockn roll', ['x', 'rockn roll', 'rock']), 'rockn roll'); // the first in stored order
  assert.ok(!eeHit('rockn roll', [1, null])); // a host's junk list: no throw
  // limits and junk: never a throw
  for (const phrase of ['a', 'aa', 'OOO!', '!!', ' x ', 'x'.repeat(61), 'x'.repeat(201), 5, null, { toString: 1 }, ['ab']])
    assert.match(eeChange([], { op: 'add', phrase }).error, /2–60/, typeof phrase);
  for (const op of [undefined, 'list', 'ADD', {}]) assert.equal(eeChange([], { op, phrase: 'hello' }).error, 'Unknown command.');
  assert.deepEqual(eeChange([], { op: 'add', phrase: 'Hi  There' }), { ee: ['hi there'], text: 'Added "hi there".' });
  assert.match(eeChange(['hi there'], { op: 'add', phrase: 'HI THERE' }).error, /already/);
  assert.deepEqual(eeChange(['hi there'], { op: 'remove', phrase: 'hi, there' }).ee, []);
  assert.match(eeChange([], { op: 'remove', phrase: 'hi there' }).error, /isn't on the list/);
  const full = Array.from({ length: EE_MAX }, (_, i) => `p${i}`);
  assert.match(eeChange(full, { op: 'add', phrase: 'one more' }).error, /20 phrases/);
  assert.deepEqual(eeOf(['ok', 'NOT NORMAL', 'x', 7, null, 'fine one']), ['ok', 'fine one']);
  assert.deepEqual(eeOf({ length: 3 }), []);

  const df = path.join(fs.mkdtempSync(path.join(os.tmpdir(), 'ping-floyd-')), 'chat.json');
  let host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile: df });
  await host.ready;
  try {
    const a = client();
    await a.join('host', 'pw');
    assert.equal((await a.next('welcome')).ee, undefined); // none yet: no field
    a.send({ t: 'admin', do: 'ee', op: 'add', phrase: 'Purple Monkey' });
    assert.deepEqual(await a.next('ee'), { t: 'ee', ee: ['purple monkey'] });
    assert.equal((await a.next('notice')).text, 'Added "purple monkey".');
    a.ws.close();
    await host.close();
    assert.deepEqual(stored(df)['!ee'], ['purple monkey']); // kept apart from the channels
    host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile: df });
    await host.ready;
    const c = client();
    await c.join('carol', 'pw');
    const wc = await c.next('welcome');
    assert.deepEqual([wc.ee, wc.channels], [['purple monkey'], ['general', 'random']]);
    c.ws.close();
  } finally {
    await host.close();
  }
});

test('alerts: per-channel level, mentions and DMs, away/here, Do Not Disturb, deafened, sound off; the badge', () => {
  const { alertOf, badgeOf, LEVELS } = require('../renderer/alerts.ts');
  const a = (o) => alertOf({ away: true, ...o });
  assert.deepEqual(LEVELS, ['all', 'mentions', 'none']);
  // Mentions (the default): only a mention notifies, sounds and flashes
  assert.deepEqual(a({}), { notify: false, sound: false, attention: false });
  assert.deepEqual(a({ mention: true }), { notify: true, sound: true, attention: true });
  // All: every message notifies and sounds; only a mention flashes
  assert.deepEqual(a({ level: 'all' }), { notify: true, sound: true, attention: false });
  // Nothing: not even a mention
  assert.deepEqual(a({ level: 'none', mention: true }), { notify: false, sound: false, attention: false });
  // a DM always counts, whatever the level
  assert.deepEqual(a({ dm: true, level: 'none' }), { notify: true, sound: true, attention: true });
  // focused: no notification or flash; the sound only when that channel isn't the one on screen
  assert.deepEqual(alertOf({ mention: true }), { notify: false, sound: true, attention: false });
  const { pingsOf } = require('../renderer/alerts.ts');
  assert.equal(pingsOf({ text: '@bob' }, true), true);
  assert.equal(pingsOf({ text: '@bob', fwd: { name: 'sam' } }, true), false, 'a forward never pings by @mention again: no highlight, count or alert');
  assert.equal(pingsOf({ text: 'hi' }, false), false);
  assert.deepEqual(alertOf({ mention: true, here: true }), { notify: false, sound: false, attention: false });
  // Do Not Disturb silences all three; deafened and sound off only the sound
  assert.deepEqual(a({ dm: true, dnd: true }), { notify: false, sound: false, attention: false });
  assert.deepEqual(a({ mention: true, deafened: true }), { notify: true, sound: false, attention: true });
  assert.deepEqual(a({ mention: true, sound: false }), { notify: true, sound: false, attention: true });
  // the badge: mentions + DMs as a number, else a dot for other unread; Nothing channels don't count
  const levels = { quiet: 'none' },
    levelOf = (c) => levels[c] ?? 'mentions';
  assert.deepEqual(badgeOf([], levelOf), { count: 0, dot: false });
  assert.deepEqual(badgeOf([['general', { n: 3, mentions: 0 }]], levelOf), { count: 0, dot: true });
  assert.deepEqual(
    badgeOf(
      [
        ['general', { n: 3, mentions: 1 }],
        ['quiet', { n: 9, mentions: 4 }]
      ],
      levelOf,
      2
    ),
    { count: 3, dot: false }
  );
  assert.deepEqual(badgeOf([['quiet', { n: 9, mentions: 4 }]], levelOf), { count: 0, dot: false });
  // User settings' switches: desktop notifications and the taskbar flash are each off for good; the message sound is `sound`
  assert.deepEqual(a({ mention: true, toast: false }), { notify: false, sound: true, attention: true });
  assert.deepEqual(a({ mention: true, flash: false }), { notify: true, sound: true, attention: false });
  assert.deepEqual(a({ dm: true, toast: false, flash: false, sound: false }), { notify: false, sound: false, attention: false });
  // a muted channel or room acts like Nothing (no toast, sound or flash), a DM still counts; Do Not Disturb still wins
  assert.deepEqual(a({ mention: true, muted: true }), { notify: false, sound: false, attention: false });
  assert.deepEqual(a({ level: 'all', muted: true }), { notify: false, sound: false, attention: false });
  assert.deepEqual(a({ dm: true, muted: true }), { notify: true, sound: true, attention: true });
  assert.deepEqual(a({ dm: true, muted: true, dnd: true }), { notify: false, sound: false, attention: false });
  // jam events (#630): only while away, never your own, never in Do Not Disturb or with the switch off; a song's jam voice
  // notifies once per 10 minutes
  const { jamAlertOf } = require('../renderer/alerts.ts');
  const j = (o) => jamAlertOf({ away: true, now: 1e9, ...o });
  assert.equal(j({}), true);
  assert.equal(j({ mine: true }), false);
  assert.equal(j({ away: false }), false);
  assert.equal(j({ dnd: true }), false);
  assert.equal(j({ on: false }), false);
  assert.equal(j({ last: 1e9 - 9 * 60e3 }), false);
  assert.equal(j({ last: 1e9 - 10 * 60e3 }), true);
  // a mute is a time: 0 forever, a future time on, a past one (ended), junk or none off
  const { muteOn } = require('../renderer/alerts.ts');
  assert.equal(muteOn('0'), true);
  assert.equal(muteOn(String(Date.now() + 60000)), true);
  assert.equal(muteOn(String(Date.now() - 1)), false);
  assert.equal(muteOn(5000, 4000), true);
  assert.equal(muteOn(5000, 6000), false);
  for (const v of [null, undefined, '', 'x', NaN]) assert.equal(muteOn(v), false);
  // the badge: a muted channel gives only a dot, never a number; Nothing still gives none; Unread badge off sends none
  const mute = (c) => c === 'loud';
  assert.deepEqual(badgeOf([['loud', { n: 3, mentions: 2 }]], levelOf, 0, mute), { count: 0, dot: true });
  assert.deepEqual(
    badgeOf(
      [
        ['loud', { n: 3, mentions: 2 }],
        ['general', { n: 1, mentions: 1 }]
      ],
      levelOf,
      0,
      mute
    ),
    { count: 1, dot: false }
  );
  assert.deepEqual(
    badgeOf([['quiet', { n: 3, mentions: 2 }]], levelOf, 0, () => true),
    { count: 0, dot: false }
  );
  assert.deepEqual(
    badgeOf([['general', { n: 3, mentions: 2 }]], levelOf, 4, () => false, false),
    { count: 0, dot: false }
  );
});

test('room clock: the quickest round trip gives the offset (±rtt/2); beats from a room time', () => {
  const { clockOf, beatFrom } = require('../renderer/clock.ts');
  assert.equal(clockOf([]), null);
  // our clock is 1000 ms behind the room's; replies took 10, 4 (uneven: 3 out, 1 back) and 30 ms
  const samples = [
    { c: 0, s: 1005, r: 10 },
    { c: 100, s: 1103, r: 104 },
    { c: 200, s: 1220, r: 230 }
  ];
  const k = clockOf(samples);
  assert.deepEqual(k, { offset: 1001, rtt: 4 }); // 1 ms off the truth: within rtt / 2
  assert.ok(Math.abs(k.offset - 1000) <= k.rtt / 2);
  assert.equal(clockOf([{ c: 10, s: 5, r: 9 }]), null); // an answer before its question is junk
  // 120 BPM from room time 1000: beats every 500 ms; the first at or after t
  assert.deepEqual(beatFrom(1000, 120, 0), { n: 0, time: 1000, period: 500 }); // not started yet: beat 0
  assert.deepEqual(beatFrom(1000, 120, 1000), { n: 0, time: 1000, period: 500 });
  assert.deepEqual(beatFrom(1000, 120, 1001), { n: 1, time: 1500, period: 500 });
  assert.deepEqual(beatFrom(1000, 120, 2500), { n: 3, time: 2500, period: 500 });
  const odd = beatFrom(0, 90, 10 * (60000 / 90)); // float steps land on the beat, not one past it
  assert.equal(odd.n, 10);
});

test('playing together: time answered (rate limited), click and play relayed to the voice channel only, a latecomer gets the click', async () => {
  const host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile });
  await host.ready;
  const [a, b, c] = [client(), client(), client()];
  for (const [x, n] of [
    [a, 'alice'],
    [b, 'bob'],
    [c, 'cy']
  ]) {
    await x.join(n, 'pw');
    await x.next('welcome');
  }
  const before = Date.now();
  a.send({ t: 'time', c: 12.5 });
  const t = await a.next('time');
  assert.equal(t.c, 12.5);
  assert.ok(t.s >= before && t.s <= Date.now());
  for (let i = 0; i < 25; i++) a.send({ t: 'time', c: i });
  await new Promise((r) => setTimeout(r, 200));
  assert.equal(a.inbox.filter((m) => m.t === 'time').length, 19); // 20 per 10 s, one used above

  a.send({ t: 'voice', joined: true, channel: 'lounge' });
  b.send({ t: 'voice', joined: true, channel: 'lounge' });
  assert.deepEqual(await a.next('click'), { t: 'click' }); // none running there
  await b.next('click');
  const wa = (await a.next('members')).members.find((m) => m.name === 'alice');
  const at = Date.now() + 400;
  a.send({ t: 'click', bpm: 120, beats: 4, at });
  const want = { t: 'click', bpm: 120, beats: 4, at, id: wa.id };
  assert.deepEqual(await a.next('click'), want); // the sender too: everyone starts from the same message
  assert.deepEqual(await b.next('click'), want);
  a.send({ t: 'click', bpm: 1000, beats: 4, at }); // refused
  a.send({ t: 'click', bpm: 120, beats: 4, at: Date.now() + 60000 }); // refused: a minute away from the room's clock
  a.send({ t: 'play', song: 's-1', from: 48000, at, loop: { from: 1, to: 3 } });
  assert.deepEqual(await b.next('play'), { t: 'play', song: 's-1', from: 48000, at, loop: { from: 1, to: 3 }, id: wa.id });
  assert.equal(
    b.inbox.some((m) => m.t === 'click'),
    false
  ); // neither refused click was relayed
  c.send({ t: 'click', bpm: 90, beats: 3, at }); // not in voice: nothing
  c.send({ t: 'voice', joined: true, channel: 'lounge' }); // a latecomer gets the running click
  assert.deepEqual(await c.next('click'), want);
  assert.equal(
    c.inbox.some((m) => m.t === 'play'),
    false
  );
  b.send({ t: 'click' }); // anyone stops it
  assert.deepEqual(await c.next('click'), { t: 'click', id: (await b.next('click')).id });
  for (let i = 0; i < 10; i++) a.send({ t: 'play' }); // a was at 3 of 10 per 10 s
  assert.match(await noticeLike(a, /Slow down/), /playing together/);
  [a, b, c].forEach((x) => x.ws.close());
  await host.close();
});

test('jam voice: jam:<song> only for a song in the room (never stored), its play kept for a latecomer, the song deleted drops its members out of voice', async () => {
  const df = path.join(fs.mkdtempSync(path.join(os.tmpdir(), 'ping-floyd-')), 'chat.json');
  const host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile: df });
  await host.ready;
  const until = async (x, t, ok) => {
    let m;
    do m = await x.next(t);
    while (!ok(m));
    return m;
  };
  const [a, b, c] = [client(), client(), client()];
  const ids = [];
  for (const [x, n] of [
    [a, 'alice'],
    [b, 'bob'],
    [c, 'cy']
  ]) {
    await x.join(n, 'pw');
    ids.push((await x.next('welcome')).id);
  }
  const voiceIs = (x, want) => until(x, 'members', (m) => ids.every((id, i) => m.members.find((y) => y.id === id)?.voice === want[i]));
  a.send({ t: 'jam', do: 'new', name: 'Riff' });
  const s = (await until(a, 'jamSong', (m) => m.song.name === 'Riff')).song.id,
    jv = `jam:${s}`;
  for (const channel of ['jam:', 'jam:nope', `jam:${s}x`, `JAM:${s}`, 42, { s }]) a.send({ t: 'voice', joined: true, channel }); // ignored: no roster
  a.send({ t: 'voice', joined: true, channel: jv });
  b.send({ t: 'voice', joined: true, channel: 'lounge' });
  await voiceIs(c, [jv, 'lounge', false]);
  assert.deepEqual(await a.next('click'), { t: 'click' }); // the only answer: none of the junk was taken
  assert.equal(
    a.inbox.some((m) => m.t === 'click'),
    false
  );
  a.send({ t: 'play', song: 'another-song', from: 0, at: Date.now() + 400 }); // dropped: a jam voice plays only its own song
  const at = Date.now() + 400;
  a.send({ t: 'play', song: s, from: 96000, at, loop: { from: 1, to: 3 } });
  const want = { t: 'play', song: s, from: 96000, at, loop: { from: 1, to: 3 }, id: ids[0] };
  assert.deepEqual(await a.next('play'), want);
  c.send({ t: 'voice', joined: true, channel: jv }); // a latecomer: the click (none), then the song playing for everyone
  assert.deepEqual(await c.next('click'), { t: 'click' });
  assert.deepEqual(await c.next('play'), want);
  await new Promise((r) => setTimeout(r, 200));
  assert.equal(
    b.inbox.some((m) => m.t === 'play'),
    false
  ); // Lounge never hears of it
  c.send({ t: 'play' }); // stopped: a later latecomer gets none
  assert.equal((await a.next('play')).song, undefined);
  await c.next('play');
  b.send({ t: 'voice', joined: true, channel: jv });
  await b.next('click');
  await new Promise((r) => setTimeout(r, 200));
  assert.equal(
    b.inbox.some((m) => m.t === 'play'),
    false
  );
  const d = client();
  await d.join('dee', 'pw');
  assert.deepEqual((await d.next('welcome')).voiceChannels, ['lounge']); // never stored as a channel
  a.send({ t: 'play', song: s, from: 0, at: Date.now() + 400 });
  await Promise.all([a, b, c].map((x) => x.next('play')));
  a.send({ t: 'jam', do: 'delsong', song: s }); // its jam voice goes: everyone in it is out of voice
  await until(d, 'jamSong', (m) => m.song.deleted);
  await voiceIs(d, [false, false, false]);
  a.send({ t: 'voice', joined: true, channel: jv }); // gone: ignored
  a.send({ t: 'voice', joined: true, channel: 'lounge' }); // the kept play went with it: none here
  await voiceIs(d, ['lounge', false, false]);
  await new Promise((r) => setTimeout(r, 200));
  assert.equal(
    a.inbox.some((m) => m.t === 'play'),
    false
  );
  [a, b, c, d].forEach((x) => x.ws.close());
  await host.close();
});

test('song chat: jam:<song> takes messages only while that song is in the room (never a channel, never in the welcome), its history when the song is opened, kept in chat.json; deleting the song deletes its chat and frees its riffs', async () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'ping-floyd-')),
    df = path.join(dir, 'chat.json');
  let host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile: df });
  await host.ready;
  const until = async (x, t, ok) => {
    let m;
    do m = await x.next(t);
    while (!ok(m));
    return m;
  };
  const [a, b] = [client(), client()];
  await a.join('alice', 'pw');
  await a.next('welcome');
  await b.join('bob', 'pw');
  await b.next('welcome');
  a.send({ t: 'jam', do: 'new', name: 'Riff' });
  const s = (await until(a, 'jamSong', (m) => m.song.name === 'Riff')).song.id,
    c = `jam:${s}`;
  for (const channel of ['jam:', 'jam:nope', `jam:${s}x`, `JAM:${s}`, 42]) a.send({ t: 'chat', channel, text: 'junk' }); // dropped: no such song
  a.send({ t: 'react', channel: c, id: 1, emoji: '🔥' }); // a song chat with no message yet
  assert.match(await noticeLike(a, /gone/), /That message is gone/);
  a.send({ t: 'chat', channel: c, text: 'x'.repeat(5000) }); // a channel's limits: 4000 characters
  const first = (await b.next('chat')).msg; // live to everyone, like any channel's
  assert.deepEqual([first.channel, first.text.length], [c, 4000]);
  b.send({ t: 'react', channel: c, id: first.id, emoji: '🔥' });
  assert.deepEqual((await until(a, 'update', (m) => m.msg.id === first.id)).msg.reactions, { '🔥': ['bob'] });
  a.send({ t: 'pins', channel: c });
  assert.deepEqual((await a.next('pins')).msgs, []);
  // a riff into it
  const bytes = audio(Buffer.alloc(500, 7), 'mp3');
  a.send({ t: 'jam', do: 'riff', req: 1, channel: c, size: bytes.length, length: 1, peaks: [0.5] });
  const { ticket } = await a.next('jamTicket');
  const { blob } = await (await fetch(`http://127.0.0.1:${PORT}/jam/${ticket}`, { method: 'POST', body: bytes })).json();
  assert.equal((await until(b, 'chat', (m) => m.msg.riff)).msg.channel, c);
  const file = path.join(dir, 'jam', blob);
  assert.ok(fs.existsSync(file));

  // kept across a restart; a join gets neither the channel nor its history: that comes with the song
  [a, b].forEach((x) => x.ws.close());
  await host.close();
  host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile: df });
  await host.ready;
  const d = client();
  await d.join('dee', 'pw');
  const wd = await d.next('welcome');
  assert.deepEqual(
    [wd.channels, Object.keys(wd.history)],
    [
      ['general', 'random'],
      ['general', 'random']
    ]
  );
  d.send({ t: 'jam', do: 'open', song: s });
  const hist = await d.next('jamChat');
  assert.deepEqual([hist.channel, hist.msgs.map((m) => m.text.slice(0, 4))], [c, ['xxxx', '🎸 R']]);
  assert.equal((await d.next('jamSong')).song.id, s);
  d.send({ t: 'admin', do: 'newchannel', name: 'more' }); // the host's own app is admin: channelChange sees only channels
  assert.deepEqual((await d.next('channels')).channels, ['general', 'random', 'more']);

  // the song deleted: its chat goes, and its riff's audio
  d.send({ t: 'jam', do: 'delsong', song: s });
  await until(d, 'jamSong', (m) => m.song.deleted);
  for (let i = 0; i < 20 && fs.existsSync(file); i++) await new Promise((r) => setTimeout(r, 50));
  assert.equal(fs.existsSync(file), false, "the song chat's riff went with the song");
  d.send({ t: 'chat', channel: c, text: 'gone?' });
  d.send({ t: 'chat', channel: 'general', text: 'after' });
  assert.equal((await d.next('chat')).msg.text, 'after');
  d.send({ t: 'jam', do: 'open', song: s });
  assert.equal((await d.next('jamSong')).song.deleted, true);
  assert.equal(
    d.inbox.some((m) => m.t === 'jamChat'),
    false
  );
  d.ws.close();
  await host.close();
  assert.equal(
    Object.keys(stored(df)).some((k) => k.startsWith('jam:')),
    false,
    'not in chat.json any more'
  );
});

test("seamless reconnect: the same id back for its secret (also over a socket not closed yet), never for a wrong one or junk; a rejoin's click", async () => {
  const host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile });
  await host.ready;
  const closed = (x) => new Promise((r) => (x.ws.readyState === 3 ? r() : x.ws.once('close', r)));
  const [a, b] = [client(), client()];
  await a.join('alice', 'pw');
  const wa = await a.next('welcome');
  await b.join('bob', 'pw');
  const wb = await b.next('welcome');
  assert.match(wa.resume, /^[\w-]{36}$/);
  a.ws.close();
  await closed(a);
  // back after a drop: the same id, a new secret; bob sees one alice
  const a2 = client();
  await a2.join('alice', 'pw', { resume: { id: wa.id, secret: wa.resume } });
  const wa2 = await a2.next('welcome');
  assert.equal(wa2.id, wa.id);
  assert.notEqual(wa2.resume, wa.resume);
  assert.ok(wa2.resumed && !wa.resumed && !wb.resumed);
  const rosterWhen = async (ok) => {
    let r;
    do r = (await b.next('members')).members;
    while (!ok(r));
    return r;
  };
  await rosterWhen((r) => r.length === 1); // alice gone
  assert.deepEqual(
    (await rosterWhen((r) => r.length === 2)).map((m) => [m.id, m.name]),
    [
      [wa.id, 'alice'],
      [wb.id, 'bob']
    ]
  );
  // the old secret is spent; a wrong one, another member's id or junk: a new id, and nobody is thrown out
  for (const resume of [{ id: wa.id, secret: wa.resume }, { id: wb.id, secret: wa2.resume }, { id: wa.id, secret: 'x'.repeat(36) }, { id: 'x', secret: wa2.resume }, 'junk', null]) {
    const x = client();
    await x.join('mallory', 'pw', { resume });
    const w = await x.next('welcome');
    assert.ok(![wa.id, wb.id].includes(w.id) && !w.resumed, JSON.stringify(resume));
    x.ws.close();
    await rosterWhen((r) => r.length === 2); // its join's roster, then its leave's: b's next roster is a3's
  }
  // a blip the host hasn't noticed: the newer socket gets the id, the older one is closed and speaks for nobody
  const a3 = client();
  await a3.join('alice', 'pw', { resume: { id: wa.id, secret: wa2.resume } });
  assert.equal((await a3.next('welcome')).id, wa.id);
  await closed(a2);
  assert.deepEqual(
    (await b.next('members')).members.map((m) => [m.id, m.name]),
    [
      [wa.id, 'alice'],
      [wb.id, 'bob']
    ]
  );
  // ids go on past every one given out
  const d = client();
  await d.join('dave', 'pw');
  const { id: dId, resume: dResume } = await d.next('welcome');
  assert.ok(dId > wb.id + 5);
  assert.deepEqual(
    (await b.next('members')).members.map((m) => m.name),
    ['alice', 'bob', 'dave'],
    "a2's close dropped nobody"
  );
  // a rejoin's running click (re-timed to now): the channel's when nobody else is there; else the channel's own (none)
  const at = Date.now() - 2000;
  a3.send({ t: 'voice', joined: true, channel: 'lounge', click: { bpm: 120, beats: 4, at, id: wb.id } });
  assert.deepEqual(await a3.next('click'), { t: 'click', bpm: 120, beats: 4, at, id: wb.id });
  b.send({ t: 'voice', joined: true, channel: 'lounge', click: { bpm: 90, beats: 3, at } });
  assert.deepEqual(await b.next('click'), { t: 'click', bpm: 120, beats: 4, at, id: wb.id }); // alice's, not bob's
  d.send({ t: 'voice', joined: true, channel: 'lounge', click: { bpm: 1000, beats: 3, at } }); // junk: the channel's
  assert.equal((await d.next('click')).bpm, 120);
  // a deliberate leave after a resume: everyone's next roster has her out of voice at once (their apps hang up)
  b.inbox.length = 0;
  a3.send({ t: 'voice', joined: false });
  assert.equal((await rosterWhen((r) => r.find((m) => m.id === wa.id)?.voice === false)).find((m) => m.id === wb.id).voice, 'lounge');
  // kicked: the roster names who went (apps hang up at once), and the secret no longer gives that id back
  a3.send({ t: 'admin', do: 'unadmin', id: dId }); // everyone here is an admin (this machine)
  await d.next('notice');
  await new Promise((r) => setTimeout(r, 100));
  b.inbox.length = 0;
  a3.send({ t: 'admin', do: 'kick', id: dId });
  const kicked = await b.next('members');
  assert.ok(kicked.gone === dId && !kicked.members.some((m) => m.id === dId), JSON.stringify(kicked));
  await closed(d);
  const d2 = client();
  await d2.join('dave', 'pw', { resume: { id: dId, secret: dResume } });
  const wd2 = await d2.next('welcome');
  assert.ok(wd2.id !== dId && !wd2.resumed);
  [a3, b, d2].forEach((x) => x.ws.close());
  await host.close();
});

test('clip ring (renderer/clip-ring.ts): 16-bit mono, wraps, answers its last n oldest first in pieces from process(); clips line up on the context clock; WAV 16', () => {
  const { ringPut, ringRead, clipAlign, wav16 } = require('../renderer/clip-ring.ts');
  const ring = new Int16Array(5);
  let w = ringPut(ring, 0, [Float32Array.of(0.5, 2, -2), Float32Array.of(-0.5, 2, -2)], 3); // (L + R) / 2, clamped
  assert.deepEqual([...ring.subarray(0, 3)], [0, 32767, -32767]);
  w = ringPut(ring, w, [Float32Array.of(0.25, 0.5, 1)], 3); // mono: L alone; wraps past the end
  assert.equal(w, 1);
  assert.deepEqual([...ring], [32767, 32767, -32767, 8192, 16384]);
  assert.deepEqual([...ringRead(ring, 2, 4)], [-32767, 8192, 16384, 32767]); // across the wrap
  assert.deepEqual([...ringRead(ring, w + 5, 5)], [32767, -32767, 8192, 16384, 32767]); // any index past the end wraps
  w = ringPut(ring, 0, undefined, 2); // nothing connected: silence keeps time
  assert.deepEqual([...ring.subarray(0, 2)], [0, 0]);

  // the worklet itself (stand-ins for its globals): a whole-ring answer while it keeps recording comes in pieces, one per
  // quantum, read before that quantum's write, so it is exactly the ring as it was when asked
  let Proc;
  const g = {
    AudioWorkletProcessor: class {
      constructor() {
        this.port = {
          sent: [],
          postMessage(m) {
            this.sent.push(m);
          }
        };
      }
    },
    registerProcessor: (_n, cls) => {
      Proc = cls;
    },
    currentFrame: 0,
    Int16Array,
    Math
  };
  require('vm').runInNewContext(require('./classic')('clip-ring.js'), g);
  const frames = 60000,
    proc = new Proc({ processorOptions: { frames } });
  const block = (v) => {
    proc.process([[new Float32Array(128).fill(v)]]);
    g.currentFrame += 128;
  };
  for (let i = 0; i < 500; i++) block(((i % 200) - 100) / 128); // 64,000 frames: the ring has wrapped
  const asked = g.currentFrame,
    want = new Int16Array(frames);
  for (let k = 0; k < frames; k++) {
    const i = Math.floor((asked - frames + k) / 128);
    want[k] = Math.round((((i % 200) - 100) / 128) * 32767);
  }
  proc.port.onmessage({ data: 1e9 }); // more than it holds: all of it
  for (let i = 0; i < 5; i++) block(0.9); // writes go on meanwhile
  const pieces = proc.port.sent;
  assert.deepEqual(
    pieces.map((m) => [m.at, m.pcm.length, m.total, m.end]),
    [
      [0, 24000, frames, asked],
      [24000, 24000, frames, asked],
      [48000, 12000, frames, asked]
    ]
  );
  const got = new Int16Array(frames);
  pieces.forEach((m) => got.set(m.pcm, m.at));
  assert.deepEqual(got, want);
  proc.port.sent.length = 0;
  proc.port.onmessage({ data: 256 });
  block(0);
  assert.deepEqual([...proc.port.sent[0].pcm], new Array(128).fill(29490).concat(new Array(128).fill(29490))); // 0.9: the 5 blocks above
  proc.port.onmessage({ data: 'stop' });
  assert.equal(proc.process([[]]), false);

  // three rings asked a block apart: a ends at frame 1000 (10 samples), b one block later (1128: 128 more), c joined late
  const a = { end: 1000, pcm: Int16Array.from({ length: 10 }, (_, i) => i + 1) };
  const b = { end: 1128, pcm: Int16Array.from({ length: 138 }, (_, i) => 100 + i) };
  const c = { end: 1000, pcm: Int16Array.of(7, 8) };
  const { length, pcm } = clipAlign([a, b, c], 6);
  assert.equal(length, 6);
  assert.deepEqual([...pcm[0]], [5, 6, 7, 8, 9, 10]);
  assert.deepEqual([...pcm[1]], [104, 105, 106, 107, 108, 109]); // b's last 128 are after the window: dropped, same instants as a
  assert.deepEqual([...pcm[2]], [0, 0, 0, 0, 7, 8]); // a late joiner: silence first, so every track starts at 0
  assert.equal(pcm[0].buffer, a.pcm.buffer); // already full length: a view, not a copy
  assert.equal(clipAlign([a, c], 60).length, 10); // no longer than the longest stream
  assert.equal(clipAlign([{ end: 5, pcm: new Int16Array(0) }], 60).length, 0);

  const wav = wav16(Int16Array.of(1, -2, 300));
  const d = new DataView(wav.buffer);
  assert.equal(Buffer.from(wav.subarray(0, 4)).toString(), 'RIFF');
  assert.equal(d.getUint32(4, true), 36 + 6);
  assert.equal(Buffer.from(wav.subarray(8, 16)).toString(), 'WAVEfmt ');
  assert.deepEqual([d.getUint16(20, true), d.getUint16(22, true), d.getUint32(24, true), d.getUint32(28, true), d.getUint16(32, true), d.getUint16(34, true)], [1, 1, 48000, 96000, 2, 16]);
  assert.equal(d.getUint32(40, true), 6);
  assert.deepEqual([d.getInt16(44, true), d.getInt16(46, true), d.getInt16(48, true)], [1, -2, 300]);
  assert.equal(wav.length, 50);
});

test('clip buffer: the roster shows clip only while in voice, and the voice channel is told; leaving voice or the room ends it', async () => {
  const host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile });
  await host.ready;
  const [a, b] = [client(), client()];
  for (const [x, n] of [
    [a, 'alice'],
    [b, 'bob']
  ]) {
    await x.join(n, 'pw');
    await x.next('welcome');
  }
  const alice = async (ok) => {
    let m;
    do m = (await b.next('members')).members.find((x) => x.name === 'alice');
    while (!ok(m));
    return m;
  };
  b.send({ t: 'voice', joined: true, channel: 'lounge' }); // bob in the call: he is told
  a.send({ t: 'clip', on: true }); // not in voice: ignored
  a.send({ t: 'voice', joined: true, channel: 'lounge' });
  assert.equal((await alice((m) => m.voice === 'lounge')).clip, undefined);
  a.send({ t: 'clip', on: 'yes' }); // junk: ignored
  a.send({ t: 'clip', on: true });
  assert.equal((await alice((m) => m.clip)).voice, 'lounge');
  assert.equal(await noticeLike(b, /clip buffer/), 'alice turned on the clip buffer: the last few minutes of this call can be saved.');
  assert.equal(
    a.inbox.some((m) => m.t === 'notice'),
    false
  ); // not to herself
  a.send({ t: 'voice', joined: false });
  assert.equal((await alice((m) => !m.voice)).clip, undefined); // leaving voice ends it
  a.send({ t: 'voice', joined: true, channel: 'lounge' });
  assert.equal((await alice((m) => m.voice === 'lounge')).clip, undefined); // and it stays off on the way back
  a.send({ t: 'clip', on: true });
  await alice((m) => m.clip);
  a.send({ t: 'clip', on: false });
  await alice((m) => !m.clip);
  a.send({ t: 'clip', on: true });
  await alice((m) => m.clip);
  a.ws.close();
  let left;
  do left = (await b.next('members')).members;
  while (left.some((m) => m.name === 'alice')); // the roster drops it with its member
  b.ws.close();
  await host.close();
});

test('status: the roster carries the status line, presence and activity, cleaned (rules.js statusOf); junk is left out', async () => {
  const host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile });
  await host.ready;
  const [a, b] = [client(), client()];
  for (const [x, n] of [
    [a, 'alice'],
    [b, 'bob']
  ]) {
    await x.join(n, 'pw');
    await x.next('welcome');
  }
  const alice = async (ok) => {
    let m;
    do m = (await b.next('members')).members.find((x) => x.name === 'alice');
    while (!ok(m));
    return m;
  };
  a.send({ t: 'status', status: `🎸 ${'x'.repeat(200)}\n`, presence: 'idle', activity: 'Reaper' });
  const m = await alice((x) => x.status);
  assert.deepEqual([[...m.status].length, m.presence, m.activity], [128, 'idle', 'Reaper']);
  a.send({ t: 'status', status: 'back at 9', emoji: 'x', presence: 'away', activity: 'notepad', extra: 'x'.repeat(1000) }); // junk: left out
  assert.deepEqual(await alice((x) => x.status === 'back at 9'), { id: m.id, name: 'alice', voice: false, admin: true, status: 'back at 9' });
  a.send({ t: 'status', presence: 'dnd' });
  const off = await alice((x) => x.presence === 'dnd');
  assert.equal(off.status, undefined);
  a.send({ t: 'status', status: 'secret', emoji: '🌙', presence: 'invisible' }); // Invisible (#743): listed under Offline, saying nothing more
  assert.deepEqual(await alice((x) => x.presence === 'invisible'), { id: m.id, name: 'alice', voice: false, admin: true, presence: 'invisible' });
  a.ws.close();
  b.ws.close();
  await host.close();
});

test('mute and deafen: the roster shows them only while in voice; junk ignored; leaving voice clears them', async () => {
  const host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile });
  await host.ready;
  const [a, b] = [client(), client()];
  for (const [x, n] of [
    [a, 'alice'],
    [b, 'bob']
  ]) {
    await x.join(n, 'pw');
    await x.next('welcome');
  }
  const alice = async (ok) => {
    let m;
    do m = (await b.next('members')).members.find((x) => x.name === 'alice');
    while (!ok(m));
    return m;
  };
  a.send({ t: 'mic', muted: true, deafened: false }); // not in voice: ignored
  a.send({ t: 'voice', joined: true, channel: 'lounge' });
  assert.equal((await alice((m) => m.voice === 'lounge')).muted, undefined);
  a.send({ t: 'mic', muted: 'yes', deafened: false }); // junk: ignored
  a.send({ t: 'mic', muted: true });
  a.send({ t: 'mic', muted: true, deafened: true });
  const both = await alice((m) => m.deafened);
  assert.deepEqual([both.muted, both.deafened], [true, true]);
  a.send({ t: 'mic', muted: true, deafened: false });
  assert.deepEqual(
    Object.keys(await alice((m) => !m.deafened)).filter((k) => /muted|deafened/.test(k)),
    ['muted']
  ); // only what's on
  a.send({ t: 'voice', joined: false });
  assert.equal((await alice((m) => !m.voice)).muted, undefined); // leaving voice clears them
  a.send({ t: 'voice', joined: true, channel: 'lounge' });
  assert.equal((await alice((m) => m.voice === 'lounge')).muted, undefined); // and they stay off on the way back
  a.ws.close();
  b.ws.close();
  await host.close();
});

test("Protect: the call buses' limiter holds its ceiling at once, adds no lag, and is bit-exact below it (an offline render of the worklet)", () => {
  let Proc;
  require('vm').runInNewContext(require('./classic')('protect.js'), {
    sampleRate: 48000,
    AudioWorkletProcessor: class {
      constructor() {
        this.port = { postMessage: (m) => this.posts.push(m) };
        this.posts = [];
      }
    },
    registerProcessor: (_, c) => {
      Proc = c;
    }
  });
  // renders a stereo signal through it, 128 frames at a time, as the audio thread would
  const render = (p, sig) => {
    const out = [new Float32Array(sig.length), new Float32Array(sig.length)];
    for (let i = 0; i < sig.length; i += 128) {
      const inp = [sig.subarray(i, i + 128), sig.subarray(i, i + 128).map((v) => -v)],
        o = [new Float32Array(128), new Float32Array(128)];
      p.process([inp], [o]);
      out[0].set(o[0], i);
      out[1].set(o[1], i);
    }
    return out;
  };
  const sine = (amp, s) => Float32Array.from({ length: Math.round(s * 375) * 128 }, (_, k) => amp * Math.sin((2 * Math.PI * 440 * k) / 48000));
  const quiet = sine(0.49, 0.5),
    p = new Proc({ processorOptions: { ceiling: 0.5 } });
  const [qL, qR] = render(p, quiet);
  assert.ok(qL.every((v, k) => v === quiet[k]) && qR.every((v, k) => v === -quiet[k]), 'bit-exact below the ceiling (−6.2 dBFS)');
  const loud = sine(4, 0.5); // +12 dBFS
  const [L, R] = render(p, loud);
  assert.ok(Math.max(...L.map(Math.abs), ...R.map(Math.abs)) <= 0.5 + 1e-7, 'the ceiling held from the first sample');
  assert.ok(
    L.every((v, k) => v === -R[k]),
    'stereo linked: one gain for both sides'
  );
  const xcorr = (lag) => loud.reduce((s, v, k) => s + v * (L[k + lag] ?? 0), 0);
  const lags = [-3, -2, -1, 0, 1, 2, 3].map(xcorr);
  assert.strictEqual(lags.indexOf(Math.max(...lags)), 3, `no lag: the cross-correlation peaks at 0 (${lags.map((x) => x.toFixed(0))})`);
  assert.ok(Math.min(...p.posts.map((m) => m.gr)) < -18 && Math.min(...p.posts.map((m) => m.gr)) > -18.2, `gain reduction posted: ${JSON.stringify(p.posts.slice(0, 3))}`);
  const rest = sine(0.49, 1.5),
    [back] = render(p, rest); // recovers (~80 ms, exact within a second) and is bit-exact again
  assert.ok(
    back.subarray(48000).every((v, k) => v === rest[48000 + k]),
    'at rest again: bit-exact'
  );
  const posted = p.posts.length;
  render(p, sine(0.49, 0.5));
  assert.ok(p.posts.at(-1).gr === 0 && p.posts.length === posted, `at rest: one 0 once it stops reducing, then nothing posted (${p.posts.length - posted} more)`);
  p.port.onmessage({ data: { on: false } }); // off: the samples as they are, however loud
  assert.ok(render(p, loud)[0].every((v, k) => v === loud[k]));
  p.port.onmessage({ data: 'close' }); // its bus dropped: the worklet ends
  assert.strictEqual(p.process([[]], [[new Float32Array(128)]]), false);
});

test('limited(): counts per key, and a map past LIMIT_KEYS drops its stalest keys (expired first), never the one just counted', () => {
  const { limited, LIMIT_KEYS } = require('../shared/rules.ts');
  const l = { n: 2, ms: 60000, error: 'no' };
  const times = new Map();
  assert.equal(limited(times, 'a', l), null);
  assert.equal(limited(times, 'a', l), null);
  assert.equal(limited(times, 'a', l), 'no');
  times.clear();
  for (let i = 0; i < LIMIT_KEYS; i++) times.set(`old${i}`, [Date.now() - 120000]); // expired
  times.set('live', [Date.now()]);
  assert.equal(limited(times, 'new', l), null);
  assert.deepEqual([...times.keys()], ['live', 'new']);
  for (let i = 0; i < LIMIT_KEYS; i++) limited(times, `k${i}`, l); // all live: cut to 80% once it passes the cap
  assert.ok(times.size <= LIMIT_KEYS && times.size >= LIMIT_KEYS * 0.8, String(times.size));
  assert.ok(times.has(`k${LIMIT_KEYS - 1}`));
});

test(
  "joins from a LAN address: 10 a minute, the 11th refused, a member's resume and the host's own 127.0.0.1 still let in",
  { skip: process.platform !== 'linux' && 'needs 127.0.0.2 as a source address (Linux)' },
  async () => {
    const { LIMITS } = require('../shared/rules.ts');
    const host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile });
    await host.ready;
    const lan = { localAddress: '127.0.0.2' }; // not in host.ts's LOOPBACK list: counted like a friend on the LAN
    const keep = client(lan);
    await keep.join('keep', 'pw');
    const wk = await keep.next('welcome');
    for (let i = 1; i < 10; i++) {
      const c = client(lan);
      await c.join(`p${i}`, 'pw');
      await c.next('welcome');
      c.ws.close();
    }
    const over = client(lan);
    await over.join('p10', 'pw');
    assert.equal((await over.next('error')).msg, LIMITS.join.error);
    const back = client(lan); // keep's seamless reconnect: its resume secret isn't counted
    await back.join('keep', 'pw', { resume: { id: wk.id, secret: wk.resume } });
    assert.equal((await back.next('welcome')).id, wk.id);
    const own = client(); // the host's own app, on 127.0.0.1
    await own.join('host', 'pw');
    await own.next('welcome');
    [back, own].forEach((c) => c.ws.close());
    await host.close();
  }
);

test('message sound choices: the file checks (200 KB, 3 s) and the fallback for a synced custom with no file', () => {
  const { msgSoundError, msgSoundKind, MSG_FILE_MAX, MSG_SEC_MAX } = require('../renderer/msg-sound.ts');
  assert.equal(msgSoundError(MSG_FILE_MAX, MSG_SEC_MAX), ''); // the limits themselves pass
  assert.match(msgSoundError(MSG_FILE_MAX + 1, 1), /200 KB/);
  assert.match(msgSoundError(1000, MSG_SEC_MAX + 0.1), /3 seconds/);
  for (const s of [0, NaN, -1, Infinity]) assert.notEqual(msgSoundError(1000, s), '', String(s)); // empty or junk lengths
  assert.equal(msgSoundKind(undefined, false), 'uhoh'); // the default
  assert.equal(msgSoundKind('classic', false), 'classic');
  assert.equal(msgSoundKind('custom', true), 'custom');
  assert.equal(msgSoundKind('custom', false), 'uhoh'); // synced from another device: no file here
  assert.equal(msgSoundKind('nonsense', true), 'uhoh');
});

test('channel topics (admins, kept with the chat) and polls (validated, one vote per name)', async () => {
  const df = path.join(fs.mkdtempSync(path.join(os.tmpdir(), 'ping-floyd-')), 'chat.json');
  let host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile: df });
  await host.ready;
  const a = client();
  const raw = []; // everything the clients get: a poll carries its maker's byKey on the server only
  a.ws.on('message', (r) => raw.push(String(r)));
  await a.join('alice', 'pw', { ownerKey: 'poll-install-key-0123456789' });
  const wa = await a.next('welcome');
  const b = client();
  b.ws.on('message', (r) => raw.push(String(r)));
  await b.join('bob', 'pw');
  const wb = await b.next('welcome');
  a.send({ t: 'admin', do: 'unadmin', id: wb.id }); // in a test both are the host's own machine
  await b.next('notice');
  const like = async (c, re) => {
    let text;
    do text = (await c.next('notice')).text;
    while (!re.test(text));
    return text;
  }; // others' notices are broadcast
  assert.deepEqual(wa.topics, {});
  // topics: admins only, plain text up to 200, '' clears, a deleted channel's goes; every member gets the list
  b.send({ t: 'admin', do: 'topic', name: 'general', text: 'nope' });
  await like(b, /Only room admins/);
  a.send({ t: 'admin', do: 'topic', name: 'general', text: '  Setlist\u202e for Saturday ' + 'x'.repeat(300) });
  const set = await b.next('channels');
  assert.deepEqual(Object.keys(set.topics), ['general']);
  assert.equal(set.topics.general.length, 200);
  assert.ok(set.topics.general.startsWith('Setlist  for Saturday x'), 'bidi and control characters become spaces');
  a.send({ t: 'admin', do: 'topic', name: 'nowhere', text: 'x' });
  assert.match(await like(a, /There's no #nowhere/), /nowhere/);
  a.send({ t: 'admin', do: 'topic', name: 'random', text: 'gear' });
  assert.equal((await b.next('channels')).topics.random, 'gear');
  a.send({ t: 'admin', do: 'topic', name: 'general', text: '' });
  assert.deepEqual((await b.next('channels')).topics, { random: 'gear' });
  a.send({ t: 'admin', do: 'deletechannel', name: 'random' });
  assert.deepEqual((await b.next('channels')).topics, {});

  // polls: the server validates and sets the end; one vote per name, the last wins, the same option again takes it back
  const chat = async () => (await Promise.all([a.next('chat'), b.next('chat')]))[0].msg;
  const update = async () => (await Promise.all([a.next('update'), b.next('update')]))[0].msg;
  a.send({ t: 'chat', channel: 'general', text: 'q', poll: { question: 'Which song?', options: ['Creep', 'Wonderwall', '<b>x</b>'], hours: 1, votes: { eve: 0 }, ends: 1 } });
  const poll = await chat();
  assert.equal(poll.text, '📊 Which song?\n1. Creep\n2. Wonderwall\n3. <b>x</b>'); // what older apps show
  assert.deepEqual([poll.poll.question, poll.poll.options.length, poll.poll.votes], ['Which song?', 3, {}]);
  assert.ok(poll.poll.ends > Date.now() + 3500000 && poll.poll.ends < Date.now() + 3700000);
  a.send({ t: 'chat', channel: 'general', text: 'one option', poll: { question: 'x', options: ['only'] } });
  assert.equal((await chat()).poll, undefined); // not a poll: plain text
  a.send({ t: 'chat', channel: 'general', text: 'q', poll: { question: 'x', options: Array.from({ length: 11 }, (_, i) => String(i)) } });
  assert.equal((await chat()).poll.options.length, 10);
  // a host without polls stores only the text: what the app sends (renderer/chat.js) must carry the options
  const sent = new Function('return ' + require('./classic')('chat.js').match(/const pollText = (.*?); \/\/ same as/)[1])()({
    question: 'Which song?',
    options: ['Creep', 'Wonderwall']
  });
  assert.equal(sent, '📊 Which song?\n1. Creep\n2. Wonderwall');
  const vote = (c, option, id = poll.id) => c.send({ t: 'vote', channel: 'general', id, option });
  vote(b, 1);
  assert.deepEqual((await update()).poll.votes, { bob: 1 });
  vote(a, 1);
  assert.deepEqual((await update()).poll.votes, { bob: 1, alice: 1 });
  vote(b, 2);
  assert.deepEqual((await update()).poll.votes, { alice: 1, bob: 2 });
  vote(b, 2);
  assert.deepEqual((await update()).poll.votes, { alice: 1 });
  vote(a, null);
  assert.deepEqual((await update()).poll.votes, {});
  vote(b, 3);
  await like(b, /Unknown option/);
  vote(b, '1');
  await like(b, /Unknown option/);
  vote(b, 0, 9999);
  await like(b, /That message is gone/);
  a.send({ t: 'edit', channel: 'general', id: poll.id, text: 'changed' });
  await like(a, /A poll can't be edited/);
  assert.ok(raw.some((r) => r.includes('"poll"')) && !raw.some((r) => r.includes('byKey')), "a poll and its votes reach clients without their maker's byKey");
  a.send({ t: 'admin', do: 'topic', name: 'general', text: 'kept' });
  await b.next('channels');
  a.ws.close();
  b.ws.close();
  await host.close();
  host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile: df });
  await host.ready;
  const c = client();
  await c.join('carol', 'pw');
  assert.deepEqual((await c.next('welcome')).topics, { general: 'kept' });
  c.ws.close();
  await host.close();
});

test('rules: pollOf, votes on a closed poll, the voter cap, topicChange', () => {
  const { pollOf, messageChange, topicChange, POLL } = require('../shared/rules.ts');
  assert.equal(pollOf({ options: ['a', 'b'] }, ''), undefined); // no question
  assert.equal(pollOf({ question: 'q', options: ['a', ' '] }), undefined); // an empty option
  assert.equal(pollOf({ question: 'q', options: 'ab' }), undefined);
  assert.equal(pollOf({ question: 'q', options: ['a', 'b'], hours: 99999 }).ends - Date.now() <= 168 * 3600000, true);
  const p = { id: 1, channel: 'general', poll: { question: 'q', options: ['a', 'b'], votes: {}, ends: Date.now() - 1 } };
  assert.equal(messageChange(p, { t: 'vote', channel: 'general', id: 1, option: 0 }, { name: 'x' }).error, 'That poll is closed.');
  const open = { ...p, poll: { ...p.poll, ends: undefined, votes: Object.fromEntries(Array.from({ length: POLL.VOTERS }, (_, i) => ['v' + i, 0])) } };
  assert.equal(messageChange(open, { t: 'vote', channel: 'general', id: 1, option: 0 }, { name: 'late' }).error, 'That poll is full.');
  assert.ok(messageChange(open, { t: 'vote', channel: 'general', id: 1, option: 1 }, { name: 'v3' }).entry, 'a voter can still change theirs');
  assert.equal(messageChange({ id: 1, channel: 'general' }, { t: 'vote', channel: 'general', id: 1, option: 0 }, { name: 'x' }).error, "That isn't a poll.");
  assert.deepEqual(topicChange(['a'], { a: 'x' }, { name: '#A', text: '' }).topics, {});
});

test("the room's Drive: its takes and kept chat files share one budget, a member half of it (#390)", () => {
  const { jamRoom, jamChange, JAM } = require('../shared/rules.ts');
  const song = {
    id: 's',
    name: 'S',
    bpm: 120,
    beats: 4,
    next: 3,
    tracks: [
      {
        id: 1,
        name: 'T',
        clips: [
          { id: 1, blob: 'on-drive', drive: true, size: 4000, by: 'alice', ext: 'flac', start: 0, in: 0, length: 48000 },
          { id: 2, blob: 'stored', size: 2000, by: 'bob', ext: 'flac', start: 0, in: 0, length: 48000 }
        ]
      }
    ]
  };
  const kept = [
    { blob: 'kept-1', size: 3000, by: 'bob', drive: 1 },
    { blob: 'kept-1', size: 3000, by: 'bob', drive: 1 }
  ]; // a blob counts once
  const drive = { drive: true, kept, driveMax: 10000 };
  const alice = { name: 'alice' },
    bob = { name: 'bob' },
    carol = { name: 'carol' };
  assert.equal(jamRoom([song], 3000, carol, drive), null, "4000 + 3000 + 3000 = the room's 10000");
  assert.match(jamRoom([song], 3001, carol, drive), /room's Google Drive is full/);
  assert.match(jamRoom([song], 1001, alice, drive), /You have .* in the room's Google Drive/, "alice's 4000 + 1001 passes half");
  assert.equal(jamRoom([song], 1000, alice, drive), null);
  assert.equal(jamRoom([song], 10, alice, { drive: true }), null, 'the default: 10 GB');
  assert.equal(JAM.DRIVE_ROOM_MAX, 10 * 2 ** 30);
  assert.equal(jamRoom([song], 2 ** 20, alice, { roomMax: 2 ** 20 + 2000 }), null, "the room's own storage still counts only its own bytes");
  // a move to the Drive counts the take's bytes, under its maker's name
  const move = { do: 'upload', song: 's', track: 1, clip: 2, name: 'Old take' };
  assert.ok(jamChange([song], move, alice, { ...drive, driveMax: 11000 }).upload);
  assert.match(jamChange([song], move, alice, { ...drive, driveMax: 8000 }).error, /room's Google Drive is full/);
  assert.match(jamChange([song], move, alice, { drive: true, driveMax: 10000, kept: [{ blob: 'k', size: 4000, by: 'bob', drive: 1 }] }).error, /You have/);
  // a take uploaded to the Drive: refused past the budget before its ticket
  const take = { do: 'upload', song: 's', track: 1, ext: 'flac', size: 3001, start: 0, length: 48000 };
  assert.match(jamChange([song], take, carol, drive).error, /room's Google Drive is full/);
  assert.ok(jamChange([song], { ...take, size: 3000 }, carol, drive).upload.drive);
});

test('chat.json: a key this version does not know is skipped, not a channel', async () => {
  const df = path.join(fs.mkdtempSync(path.join(os.tmpdir(), 'ping-floyd-')), 'chat.json');
  fs.writeFileSync(df, JSON.stringify({ general: [], '!future': { x: 1 }, '!more': [{ id: 1 }], broken: 5 }));
  const host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile: df });
  await host.ready;
  const a = client();
  await a.join('alice', 'pw');
  assert.deepEqual(Object.keys((await a.next('welcome')).history), ['general']);
  a.ws.close();
  await host.close();
});

test('jam Mix (#478): a clip flipped to Dry plays its dry take, a comp each pass its own; other clips, and no flips, as before', () => {
  const { playable } = require('../renderer/jam-pass.ts');
  const pass = (blob, ext, key) => ({ start: 400, in: 0, length: 200, blob, ext, ...(key && { dry: { key } }) });
  const song = {
    tracks: [
      {
        clips: [
          { id: 1, blob: 'w1', ext: 'flac', start: 0, in: 0, length: 100, dry: { key: 'd1' } },
          { id: 2, blob: 'w2', ext: 'flac', start: 200, in: 0, length: 100, dry: { key: 'd2' } },
          {
            id: 3,
            ...pass('wb', 'wav', 'db'),
            lanes: [pass('wa', 'flac', 'da'), pass('wb', 'wav', 'db'), pass('wc', 'wav')],
            lane: 1,
            comp: [
              { lane: 0, from: 0 },
              { lane: 2, from: 100 }
            ]
          }
        ]
      }
    ]
  };
  const heard = (dry) => playable(song, dry)[0].map((p) => p.dryTake ?? p.blob);
  assert.deepEqual(heard(), ['w1', 'w2', 'wa', 'wc']);
  assert.deepEqual(heard(new Set()), ['w1', 'w2', 'wa', 'wc']);
  assert.deepEqual(heard(new Set([1, 3])), ['d1', 'w2', 'da', 'wc'], 'a pass nothing processed has no dry take: its own file');
  assert.equal(playable(song, new Set([1]))[0][0].blob, 'w1', 'the wet file stays named (downloaded, and the fallback)');
});

test('/babytalk (#683) is kept in chat.json: after a restart it is still on, with the same babies, and new messages still come out as baby talk', async () => {
  const { babyTalk } = require('../shared/rules.ts');
  const df = path.join(fs.mkdtempSync(path.join(os.tmpdir(), 'ping-floyd-')), 'chat.json');
  let host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile: df });
  await host.ready;
  const a = client();
  await a.join('alice', 'pw');
  assert.equal((await a.next('welcome')).babytalk, undefined);
  a.send({ t: 'admin', do: 'babytalk', on: true });
  const { seed } = await a.next('babytalk');
  a.ws.close();
  await host.close();
  assert.equal(stored(df)['!babytalk'], seed); // its seed for the babies (#718)
  host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile: df });
  await host.ready;
  const b = client();
  await b.join('bob', 'pw');
  const wb = await b.next('welcome');
  assert.deepEqual([wb.babytalk, wb.babySeed, wb.channels], [true, seed, ['general', 'random']]); // not a channel
  b.send({ t: 'chat', channel: 'general', text: 'really' });
  assert.equal((await b.next('chat')).msg.text, babyTalk('really'));
  b.ws.close();
  await host.close();
});

test('jam track heights (#745): clamps, the header layout per height, the saved per-song state, Fit', () => {
  const { HEIGHTS, SIZES, clampHeight, heightSize, heightsOf, fitSize } = require('../renderer/jam-pass.ts');
  assert.deepEqual(SIZES, ['S', 'M', 'L', 'XL']);
  assert.deepEqual([clampHeight(10), clampHeight(120.4), clampHeight(5000), clampHeight('x')], [HEIGHTS.S, 120, 2 * HEIGHTS.XL, HEIGHTS.M]);
  assert.deepEqual([55, 56, 95, 96, 149, 150, 214, 215, 430].map(heightSize), ['S', 'S', 'S', 'M', 'M', 'L', 'L', 'XL', 'XL']);
  // saved per song: a size for all and each track's own px; missing or bad text is the default (else M)
  assert.deepEqual(heightsOf(JSON.stringify({ all: 'L', tracks: { 3: 80, 4: 9999, 5: 'tall' } }), 'S'), { all: 'L', tracks: { 3: 80, 4: 430 } });
  assert.deepEqual(heightsOf(undefined, 'XL'), { all: 'XL', tracks: {} });
  assert.deepEqual(heightsOf('{not json', 'huge'), { all: 'M', tracks: {} });
  assert.deepEqual(heightsOf(JSON.stringify({ all: 'Q', tracks: null })), { all: 'M', tracks: {} });
  // Fit: the biggest size where every track (and its 1 px border) fits; S when none does
  assert.equal(fitSize(4, 900), 'XL');
  assert.equal(fitSize(6, 906), 'L');
  assert.equal(fitSize(6, 905), 'M');
  assert.equal(fitSize(9, 900), 'M');
  assert.equal(fitSize(40, 900), 'S');
});

test('jam rules: jamBatch is all or none, each op sees the one before, freed files once and only if nothing plays them', () => {
  const { jamChange, jamAdd, jamBatch } = require('../shared/rules.ts');
  const alice = { id: 1, name: 'alice', byKey: 'k-alice' };
  let songs = [jamChange([], { do: 'new', name: 'B' }, alice, { now: 1 }).song];
  const s = songs[0].id,
    put = (c) => (songs = [c.song]);
  put(jamChange(songs, { do: 'addtrack', song: s }, alice));
  const t = songs[0].tracks[0].id,
    take = { do: 'upload', song: s, track: t, ext: 'flac', size: 1000, start: 0, in: 0, length: 4800 };
  put(jamAdd(songs, jamChange(songs, take, alice).upload, 'blob-1', alice));
  const c = songs[0].tracks[0].clips[0];
  const before = JSON.stringify(songs);
  // ops see each other: a rename then a track named from the new state; delclip frees its blob once, even listed twice
  const ok = jamBatch(
    songs,
    {
      do: 'batch',
      song: s,
      ops: [
        { do: 'edit', name: 'Two' },
        { do: 'addtrack', song: s },
        { do: 'delclip', track: t, clip: c.id }
      ]
    },
    alice,
    { now: 9 }
  );
  assert.deepEqual([ok.song.name, ok.song.tracks.length, ok.song.changed, ok.freed], ['Two', 2, 9, ['blob-1']]);
  assert.equal(jamChange(songs, { do: 'batch', song: s, ops: [{ do: 'edit', name: 'Two' }] }, alice).song.name, 'Two', 'jamChange takes batch too');
  // the first error refuses it all
  const bad = jamBatch(
    songs,
    {
      do: 'batch',
      song: s,
      ops: [
        { do: 'edit', name: 'Three' },
        { do: 'track', track: 999, name: 'x' }
      ]
    },
    alice
  );
  assert.match(bad.error, /track is gone/);
  assert.equal(JSON.stringify(songs), before, 'nothing changed');
  // bounds and forbidden ops (also nested)
  const tooMany = Array.from({ length: 17 }, () => ({ do: 'edit', name: 'n' }));
  assert.match(jamBatch(songs, { do: 'batch', song: s, ops: tooMany }, alice).error, /1 to 16/);
  assert.ok(jamBatch(songs, { do: 'batch', song: s, ops: tooMany.slice(1) }, alice).song, '16 is fine');
  for (const op of ['batch', 'upload', 'lock', 'unlock', 'new', 'dupsong', 'delsong', 'open', 'riff', 'file', 'uploaded'])
    assert.match(jamBatch(songs, { do: 'batch', song: s, ops: [{ do: op, ops: [] }] }, alice).error, /can't go in a batch/, op);
  assert.match(jamBatch(songs, { do: 'batch', song: s, ops: [{ do: 'edit', song: 'other' }] }, alice).error, /can't go in a batch/);
  assert.match(jamBatch(songs, { do: 'batch', song: s, ops: [] }, alice).error, /1 to 16/);
  assert.match(jamBatch(songs, { do: 'batch', song: s }, alice).error, /1 to 16/);
});

test('jam req: echoed to the sender only (on the song and on a refusal), a batch is one broadcast; no req changes nothing', async () => {
  const host = startHost({ host: '127.0.0.1', port: PORT, password: 'pw', dataFile: path.join(fs.mkdtempSync(path.join(os.tmpdir(), 'ping-floyd-')), 'chat.json') });
  await host.ready;
  const [a, b] = [client(), client()];
  await a.join('host', 'pw');
  await a.next('welcome');
  await b.join('bob', 'pw');
  await b.next('welcome');
  a.send({ t: 'jam', do: 'new', name: 'R' });
  const song = (await a.next('jamSong')).song.id;
  await b.next('jamSong');
  a.send({ t: 'jam', do: 'addtrack', song, req: 7 });
  const [ma, mb] = [await a.next('jamSong'), await b.next('jamSong')];
  assert.deepEqual([ma.req, mb.req], [7, undefined], 'only the sender gets it');
  a.send({ t: 'jam', do: 'addtrack', song });
  assert.equal('req' in (await a.next('jamSong')), false, 'no req, none echoed');
  await b.next('jamSong');
  for (const req of [0, -1, 1.5, '3', 2 ** 31 + 1]) {
    a.send({ t: 'jam', do: 'edit', song, name: 'x', req });
    assert.equal('req' in (await a.next('jamSong')), false, String(req));
    await b.next('jamSong');
  }
  a.send({ t: 'jam', do: 'edit', song: 'nope', req: 9 });
  const n = await a.next('notice');
  assert.deepEqual([n.text, n.req], ['That song is gone.', 9]);
  // a batch: one jamSong each, req on the sender's; a bad one is refused whole with the op's text
  a.send({ t: 'jam', do: 'batch', song, req: 11, ops: [{ do: 'edit', name: 'Y' }, { do: 'addtrack' }] });
  const [ba, bb] = [await a.next('jamSong'), await b.next('jamSong')];
  assert.deepEqual([ba.req, bb.req, ba.song.name, ba.song.tracks.length, bb.song.name], [11, undefined, 'Y', 3, 'Y']);
  a.send({
    t: 'jam',
    do: 'batch',
    song,
    req: 12,
    ops: [
      { do: 'edit', name: 'Z' },
      { do: 'track', track: 999 }
    ]
  });
  const bad = await a.next('notice');
  assert.deepEqual([bad.text, bad.req], ['That track is gone.', 12]);
  a.send({ t: 'jam', do: 'batch', song, req: 13, ops: Array.from({ length: 17 }, () => ({ do: 'edit', name: 'Q' })) });
  assert.match((await a.next('notice')).text, /1 to 16/);
  a.send({ t: 'jam', do: 'batch', song, ops: [{ do: 'batch', ops: [] }] });
  assert.match((await a.next('notice')).text, /can't go in a batch/);
  a.send({ t: 'jam', do: 'open', song });
  await a.next('jamChat');
  assert.equal((await a.next('jamSong')).song.name, 'Y', 'refused batches changed nothing');
  a.ws.close();
  b.ws.close();
});

test('jam dry upload (#476): in a song only its maker may edit, the maker’s dry take still lands (#629)', () => {
  const { jamChange, jamAdd } = require('../shared/rules.ts');
  const alice = { id: 1, name: 'alice' };
  let songs = [jamChange([], { do: 'new', name: 'Dry' }, alice).song];
  const put = (c) => (assert.ok(!c.error, c.error), (songs = c.songs ?? [c.song]));
  put(jamChange(songs, { do: 'addtrack', song: songs[0].id }, alice));
  const take = { do: 'upload', song: songs[0].id, track: songs[0].tracks[0].id, ext: 'flac', size: 9, start: 0, in: 0, length: 960, dry: { key: 'k' } };
  put(jamAdd(songs, jamChange(songs, take, alice).upload, 'wet', alice));
  put(jamChange(songs, { do: 'edit', song: songs[0].id, editors: 'creator' }, alice));
  put(jamAdd(songs, jamChange(songs, { do: 'dry', song: songs[0].id, key: 'k', size: 5, ext: 'flac' }, alice).upload, 'drb', alice));
  assert.equal(songs[0].tracks[0].clips[0].dry.blob, 'drb');
});

// Track groups (#672)
const groupMaker = { id: 1, name: 'alice' };
const groupRoom = () => {
  let songs = [require('../shared/rules.ts').jamChange([], { do: 'new', name: 'Kit' }, groupMaker).song];
  const go = (msg, me = groupMaker, o) => {
    const c = require('../shared/rules.ts').jamChange(songs, { song: songs[0].id, ...msg }, me, o);
    if (c.song) songs = [c.song];
    return c;
  };
  for (const n of ['Kick', 'Bass', 'Snare', 'Hat']) go({ do: 'addtrack', name: n });
  const [kick, bass, snare, hat] = songs[0].tracks.map((t) => t.id);
  return { go, song: () => songs[0], order: () => songs[0].tracks.map((t) => t.id), kick, bass, snare, hat };
};

test('jam groups (#672): make one, its tracks gathered where its first is; rename, recolour, add, take out, ungroup', () => {
  const r = groupRoom(),
    { kick, bass, snare, hat } = r;
  const next = r.song().next;
  r.go({ do: 'group', tracks: [kick, snare], name: ' Drums ', color: 3 });
  assert.deepEqual(r.song().groups, [{ id: next, name: 'Drums', color: 3, tracks: [kick, snare] }]);
  assert.equal(r.song().next, next + 1);
  assert.deepEqual(r.order(), [kick, snare, bass, hat]);
  r.go({ do: 'group', group: next, name: 'Kit' });
  r.go({ do: 'group', group: next, color: 5 });
  r.go({ do: 'group', group: next, tracks: [hat, kick, snare] });
  assert.deepEqual(r.song().groups, [{ id: next, name: 'Kit', color: 5, tracks: [kick, snare, hat] }]);
  assert.deepEqual(r.order(), [kick, snare, hat, bass]);
  r.go({ do: 'group', group: next, tracks: [kick], order: [kick, bass, snare, hat] });
  assert.deepEqual([r.song().groups[0].tracks, r.order()], [[kick], [kick, bass, snare, hat]]);
  r.go({ do: 'group', group: next, tracks: [] });
  assert.equal('groups' in r.song(), false);
  // an undo (or redo) brings it back under the number it had
  r.go({ do: 'group', group: next, name: 'Kit', color: 5, tracks: [kick, snare] });
  assert.deepEqual(r.song().groups, [{ id: next, name: 'Kit', color: 5, tracks: [kick, snare] }]);
});

test('jam groups (#672): no track in two, no empty one, refusals', () => {
  const r = groupRoom(),
    { kick, bass, snare, hat } = r;
  const a = r.go({ do: 'group', tracks: [kick, bass] }).song.groups[0];
  assert.deepEqual([a.name, a.color], ['Group', 0]);
  r.go({ do: 'group', tracks: [bass, snare] });
  assert.deepEqual(
    r.song().groups.map((g) => g.tracks),
    [[kick], [bass, snare]]
  );
  r.go({ do: 'group', tracks: [kick] });
  assert.equal(r.song().groups.length, 2, 'the one left empty is gone');
  for (const [msg, error] of [
    [{ tracks: [] }, 'Which tracks?'],
    [{ tracks: [999] }, 'That track is gone.'],
    [{ tracks: 'all' }, 'Which tracks?'],
    [{ group: 999, tracks: [kick] }, 'That group is gone.'],
    [{ group: 999, name: 'x' }, 'That group is gone.'],
    [{ tracks: [hat], order: [hat] }, 'The tracks changed meanwhile: try again.']
  ])
    assert.equal(r.go({ do: 'group', ...msg }).error, error, JSON.stringify(msg));
  assert.equal(require('../shared/rules.ts').JAM.TRACKS, 16, 'as many groups as tracks, no limit of their own');
});

test('jam groups (#672): a deleted track leaves its group, a copy joins it, a reorder keeps each group together', () => {
  const r = groupRoom(),
    { kick, bass, snare, hat } = r;
  r.go({ do: 'group', tracks: [kick, snare], name: 'Drums' });
  r.go({ do: 'duptrack', track: snare });
  const copy = r.song().groups[0].tracks.at(-1);
  assert.deepEqual(r.order(), [kick, snare, copy, bass, hat]);
  // today's app moves tracks one at a time and knows no groups
  r.go({ do: 'order', tracks: [kick, bass, snare, copy, hat] });
  assert.deepEqual(r.order(), [kick, snare, copy, bass, hat]);
  r.go({ do: 'order', tracks: [bass, kick, snare, copy, hat] });
  assert.deepEqual(r.order(), [bass, kick, snare, copy, hat]);
  r.go({ do: 'edit', bpm: 90 });
  assert.equal(r.song().groups.length, 1, 'other changes keep them');
  for (const track of [kick, snare, copy]) r.go({ do: 'deltrack', track });
  assert.equal('groups' in r.song(), false);
});
