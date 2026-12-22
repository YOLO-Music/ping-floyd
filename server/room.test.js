// Runs the room server locally (wrangler's workerd) and checks it the way the app uses it.
const test = require('node:test');
const assert = require('node:assert');
const { unstable_dev } = require('wrangler');
const WS = require('ws'); // the built-in WebSocket can't set headers
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
// the next notice matching re (others, e.g. "alice added #x", are skipped)
const noticeLike = async (c, re) => {
  let text;
  do text = (await c.next('notice')).text;
  while (!re.test(text));
  return text;
};
// a body that starts the way its extension says (rules.js audioOk), in place
const audio = (b, ext = 'flac') => {
  b.set(Buffer.from({ flac: 'fLaC', mp3: '\xff\xfb\x90\x64', wav: 'RIFF\0\0\0\0WAVE', aiff: 'FORM\0\0\0\0AIFF' }[ext], 'latin1'), 0);
  return b;
};

let worker;
test.before(async () => {
  worker = await unstable_dev('worker.ts', {
    config: 'wrangler.toml',
    ip: '127.0.0.1',
    persist: false,
    logLevel: 'error',
    vars: { JAM_ROOM_MAX: String(3 * 2 ** 20), CHAT_KEEP: '5', BUSY_CACHE_MS: '0', PEEK_SCAN: '5' }, // a small jam cap, to reach it; the chat trim keeps 5 (each 50th message); /busy asks every time; a peek's summary reads 5 unread rows
    experimental: { disableExperimentalWarning: true }
  });
});
test.after(() => worker?.stop());

const { client: connect } = require('./test-client');
const client = (room, o = {}) => connect(room, { port: worker.port, ...o }); // the shared worker unless a test starts its own

test('an upload under way when its room is deleted lands nowhere: 410, and the next room of that name has none of it (#1448)', async () => {
  const a = client('gone-mid');
  await a.join('ann', 'pw');
  await a.next('welcome');
  const body = Buffer.alloc(4000);
  body.set([0xff, 0xfb, 0x90, 0x64]); // an mp3 frame header
  a.send({ t: 'jam', do: 'riff', channel: 'general', size: body.length, length: 5, peaks: [0.5], req: 1 });
  const { ticket } = await a.next('jamTicket');
  let post;
  const answer = new Promise((ok, no) => {
    post = require('node:http').request({ host: '127.0.0.1', port: worker.port, method: 'POST', path: `/room/gone-mid/jam/${ticket}`, headers: { 'Content-Length': body.length } }, (res) => {
      let s = '';
      res.on('data', (c) => (s += c));
      res.on('end', () => ok([res.statusCode, JSON.parse(s).error]));
    });
    post.on('error', no);
  });
  post.write(body.subarray(0, 2000));
  await sleep(500);
  a.send({ t: 'admin', do: 'deleteroom' });
  await a.closed;
  const b = client('gone-mid', { ip: '10.0.0.11' });
  await b.join('bob', 'another'); // made again before the upload ends
  await b.next('welcome');
  post.end(body.subarray(2000));
  assert.deepEqual(await answer, [410, 'The room was deleted.']);
  assert.equal(await b.next('chat', 500), undefined);
});

test('a landed upload is remembered for good, not for an hour: a retry much later adds nothing (#1589)', async () => {
  const w = await unstable_dev('test-clock.js', { config: 'wrangler.toml', ip: '127.0.0.1', persist: false, logLevel: 'error', experimental: { disableExperimentalWarning: true } });
  try {
    const a = connect('late', { port: w.port });
    await a.join('ann', 'pw');
    await a.next('welcome');
    const riff = async (req) => {
      a.send({ t: 'jam', do: 'riff', req, channel: 'general', size: 2000, length: 5, peaks: [] });
      return (await a.next('jamTicket')).ticket;
    };
    const post = (ticket) => fetch(`http://127.0.0.1:${w.port}/room/late/jam/${ticket}`, { method: 'POST', body: audio(new Uint8Array(2000), 'mp3') });
    const ticket = await riff(1);
    const { blob } = await (await post(ticket)).json();
    assert.ok(blob);
    await fetch(`http://127.0.0.1:${w.port}/__ahead?ms=${2 * 3600e3}`);
    assert.ok(await riff(2)); // the next ask is what throws old tickets out
    const again = await post(ticket);
    assert.deepEqual([again.status, await again.json()], [200, { blob }]);
    a.ws.close();
  } finally {
    await w.stop();
  }
});

test('scheduled jams: one storage value, to everyone and in a welcome; Going by name; its maker deletes it (by ownerKey), nobody else; rationed; never a byKey (#401)', async () => {
  const raw = []; // everything any client gets
  const listen = (x) => {
    x.ws.addEventListener('message', ({ data }) => raw.push(String(data)));
    return x;
  };
  const a = listen(client('jams-cal')); // alice made the room: admin
  await a.join('alice', 'pw');
  await a.next('welcome');
  assert.deepEqual((await a.next('events')).events, []); // its own message after the welcome
  const b = listen(client('jams-cal'));
  await b.send({ t: 'join', name: 'bob', password: 'pw', ownerKey: 'bob-owner-key-0123456789abcdef' });
  await b.next('welcome');
  await b.next('events');
  b.send({ t: 'event', do: 'add', title: ' Thursday   jam ', when: Date.now() + 3600e3, voice: 'lounge' });
  const got = await a.next('events'),
    [ev] = got.events;
  assert.deepEqual([ev.title, ev.voice, ev.by, ev.going, got.mine], ['Thursday jam', 'lounge', 'bob', ['bob'], []]);
  assert.deepEqual((await b.next('events')).mine, [ev.id]); // the maker's own list: theirs
  a.send({ t: 'event', do: 'rsvp', id: ev.id, going: true });
  assert.deepEqual((await a.next('events')).events[0].going, ['bob', 'alice']);
  const c = listen(client('jams-cal'));
  await c.join('bob2', 'pw'); // another install: not bob's key
  await c.next('welcome');
  const wc = await c.next('events');
  assert.deepEqual([wc.events.map((e) => [e.title, e.going]), wc.mine], [[['Thursday jam', ['bob', 'alice']]], []]);
  c.send({ t: 'event', do: 'delete', id: ev.id });
  assert.match(await noticeLike(c, /delete|Slow/), /Only whoever made it/);
  b.send({ t: 'event', do: 'add', title: 'Past', when: Date.now() - 3600e3 });
  assert.equal(await noticeLike(b, /time/), 'Pick a time in the coming year.');
  b.send({ t: 'event', do: 'delete', id: ev.id }); // its maker, by key
  assert.deepEqual((await a.next('events')).events, []);
  a.send({ t: 'event', do: 'add', title: 'Mine', when: Date.now() + 60e3 });
  const mine = (await a.next('events')).events[0];
  // ten changes per 10 s per address: the rest refused with a notice (each is a write)
  for (let i = 0; i < 10; i++) a.send({ t: 'event', do: 'rsvp', id: mine.id, going: i % 2 === 1 });
  assert.match(await noticeLike(a, /Slow down/), /scheduled jams/);
  assert.ok(raw.length > 10 && !raw.some((r) => r.includes('byKey')), 'no byKey reaches a client');
  for (const x of [a, b, c]) x.ws.close();
});

test('scheduled jams: edit by its maker or an admin only; Going stays; the same limits as add; junk and oversized input refused', async () => {
  const a = client('jams-edit'); // alice: admin
  await a.join('alice', 'pw');
  await a.next('welcome');
  await a.next('events');
  const b = client('jams-edit');
  await b.send({ t: 'join', name: 'bob', password: 'pw', ownerKey: 'bob-owner-key-0123456789abcdef' });
  await b.next('welcome');
  await b.next('events');
  const c = client('jams-edit');
  await c.join('carol', 'pw');
  await c.next('welcome');
  await c.next('events');
  b.send({ t: 'event', do: 'add', title: 'Thursday jam', when: Date.now() + 3600e3, voice: 'lounge' });
  const [ev] = (await a.next('events')).events;
  a.send({ t: 'event', do: 'rsvp', id: ev.id, going: true });
  await a.next('events');
  const edit = (x, o) => x.send({ t: 'event', do: 'edit', id: ev.id, title: 'Late jam', when: Date.now() + 7200e3, ...o });
  edit(c);
  assert.match(await noticeLike(c, /change|Slow/), /Only whoever made it, or an admin, can change it/);
  edit(b, { title: '  ', when: 'x' });
  assert.equal(await noticeLike(b, /title/), 'Give the jam a title.');
  edit(b, { when: '1' + 'x'.repeat(100000) });
  assert.equal(await noticeLike(b, /time/), 'Pick a time in the coming year.');
  edit(b, { title: { a: 1 } });
  assert.equal(await noticeLike(b, /title/), 'Give the jam a title.');
  edit(b, { title: ' Longer   jam ' + 'z'.repeat(100000), voice: 'nowhere' });
  const edited = (await a.next('events')).events[0];
  assert.deepEqual([edited.title.length, edited.voice, edited.going, edited.by], [80, undefined, ['bob', 'alice'], 'bob']);
  a.send({ t: 'event', do: 'edit', id: ev.id, title: 'Admin jam', when: Date.now() + 9000e3, voice: 'lounge' }); // an admin
  const adm = (await a.next('events')).events[0];
  assert.deepEqual([adm.title, adm.voice, adm.going], ['Admin jam', 'lounge', ['bob', 'alice']]);
  b.send({ t: 'event', do: 'edit', id: ev.id, title: 'Same time', when: adm.when }); // an unchanged time passes whatever it is
  assert.equal((await a.next('events')).events[0].title, 'Same time');
  for (const x of [a, b, c]) x.ws.close();
});

test("peek: a member's key gives each channel's newest message time (deleted ones skipped), cached a minute; anyone else gets a bare 403; a new password, a kick or a ban ends the key", async () => {
  const at = (room, q = '') => fetch(`http://127.0.0.1:${worker.port}/room/${room}/peek${q}`);
  const no = async (r) => [r.status, await r.text()];
  assert.deepEqual(await no(await at('peeky')), [403, 'No.']); // no such room: the same answer as a wrong key
  const a = client('peeky');
  await a.join('alice', 'pw');
  await a.next('welcome');
  const w = await a.next('peek'); // its own message after the welcome
  assert.match(w.peek, /^[0-9a-f]{64}$/);
  const b = client('peeky');
  await b.join('bob', 'pw');
  await b.next('welcome');
  assert.equal((await b.next('peek')).peek, w.peek); // one key per room (and password)
  for (const q of ['', '?key=', '?key=nope', `?key=${w.peek.toUpperCase()}`]) assert.deepEqual(await no(await at('peeky', q)), [403, 'No.'], q);
  const other = client('peeky-2');
  await other.join('eve', 'pw'); // same password, another room: another key
  await other.next('welcome');
  assert.notEqual((await other.next('peek')).peek, w.peek);
  assert.deepEqual(await no(await at('peeky-2', `?key=${w.peek}`)), [403, 'No.']);
  assert.equal((await fetch(`http://127.0.0.1:${worker.port}/room/peeky/peek?key=${w.peek}`, { method: 'POST' })).status, 405);
  const empty = await at('peeky', `?key=${w.peek}`);
  assert.equal(empty.headers.get('access-control-allow-origin'), '*'); // the desktop app's page is a file
  assert.deepEqual(await empty.json(), { latest: {} });
  a.send({ t: 'chat', channel: 'general', text: 'one' });
  const one = (await b.next('chat')).msg;
  a.send({ t: 'chat', channel: 'random', text: 'two' });
  const two = (await b.next('chat')).msg;
  a.send({ t: 'chat', channel: 'random', text: 'three' });
  const three = (await b.next('chat')).msg;
  a.send({ t: 'delete', channel: 'random', id: three.id });
  await b.next('update');
  // a fresh URL (another cache entry); the first is answered from the cache until it's a minute old
  assert.deepEqual(await (await at('peeky', `?key=${w.peek}&n=2`)).json(), { latest: { general: one.ts, random: two.ts } });
  assert.deepEqual(await (await at('peeky', `?key=${w.peek}`)).json(), { latest: {} });
  // admin's /password: the old key is refused; everyone here and the next welcome get the new one
  a.send({ t: 'admin', do: 'password', password: 'new' });
  await noticeLike(a, /Password changed/);
  const told = (await b.next('peek')).peek;
  assert.deepEqual(await no(await at('peeky', `?key=${w.peek}&n=3`)), [403, 'No.']);
  const c = client('peeky');
  await c.join('carol', 'new');
  const wc = await c.next('welcome'),
    fresh = (await c.next('peek')).peek;
  assert.deepEqual([fresh !== w.peek, told], [true, fresh]);
  assert.deepEqual(Object.keys((await (await at('peeky', `?key=${fresh}`)).json()).latest), ['general', 'random']);
  // a kick or ban (one path) ends the key too: the removed member's stops working, everyone still here gets the new one
  a.send({ t: 'admin', do: 'kick', id: wc.id });
  await c.next('error');
  const rotated = (await b.next('peek', 5000))?.peek;
  assert.match(rotated, /^[0-9a-f]{64}$/);
  assert.notEqual(rotated, fresh);
  assert.deepEqual(await no(await at('peeky', `?key=${fresh}&n=4`)), [403, 'No.']);
  assert.deepEqual(Object.keys((await (await at('peeky', `?key=${rotated}&n=4`)).json()).latest), ['general', 'random']);
  assert.ok(!c.inbox.some((m) => m.t === 'peek'), 'the removed member is not sent the new key');
  const d = client('peeky');
  await d.join('dave', 'new');
  await d.next('welcome');
  assert.equal((await d.next('peek')).peek, rotated, 'the next welcome gives the new key');
  for (const x of [a, b, c, d, other]) x.ws.close();
});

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
  assert.deepEqual(
    (await b.next('members')).members.map((m) => m.name),
    ['alice', 'bob']
  );

  a.send({ t: 'signal', to: wb.id, data: { description: 'offer' } });
  assert.deepEqual(await b.next('signal'), { t: 'signal', from: wa.id, data: { description: 'offer' } });

  a.send({ t: 'chat', channel: 'general', text: 'hello' });
  a.send({ t: 'chat', channel: 'nope', text: 'dropped' });
  assert.equal((await b.next('chat')).msg.text, 'hello');

  b.send({ t: 'voice', joined: true });
  let roster; // alice also has the rosters from her own and bob's joins queued
  do roster = (await a.next('members')).members;
  while (!roster.find((m) => m.name === 'bob')?.voice);

  b.send('ping');
  await b.next('pong');

  b.ws.close();
  assert.deepEqual(
    (await a.next('members')).members.map((m) => m.name),
    ['alice']
  );

  const c = client('band');
  await c.join('carol', 'pw');
  assert.deepEqual(
    (await c.next('welcome')).history.general.map((m) => m.text),
    ['hello']
  );
  a.ws.close();
  c.ws.close();
});

test('a picture preview is kept with its message (valid JPEG data: URLs only), on the newest 20 per channel', async () => {
  const a = client('pics');
  await a.join('alice', 'pw');
  await a.next('welcome');
  const jpeg = 'data:image/jpeg;base64,/9j/4AAQ';
  a.send({ t: 'chat', channel: 'general', text: 'bad', image: 'data:text/html;base64,PHA+', w: 5, h: 5 });
  assert.equal((await a.next('chat')).msg.image, undefined);
  a.send({ t: 'chat', channel: 'general', text: 'huge', image: jpeg + 'A'.repeat(100000) });
  assert.equal((await a.next('chat')).msg.image, undefined);
  for (let i = 0; i < 21; i++) {
    a.send({ t: 'chat', channel: 'general', text: `pic ${i}`, image: jpeg, w: 9999, h: 3 });
    await sleep(300);
  } // under the rate limit
  let last;
  for (let i = 0; i < 21; i++) last = (await a.next('chat')).msg;
  assert.deepEqual([last.image, last.w, last.h], [jpeg, 800, 3]);
  const b = client('pics');
  await b.join('bob', 'pw');
  const pics = (await b.next('welcome')).history.general.filter((m) => m.text.startsWith('pic '));
  assert.deepEqual(
    pics.map((m) => !!m.image),
    [false, ...Array(20).fill(true)]
  ); // the oldest lost its preview, kept its text
  a.ws.close();
  b.ws.close();
});

test('the password lockout key: an IPv4 address, or a global IPv6 /64; other IPv6 per address', async () => {
  const { lockoutKey } = await import('./ip.ts');
  assert.equal(lockoutKey('203.0.113.7'), '203.0.113.7');
  assert.equal(lockoutKey('2001:db8:aa:bb:1:2:3:4'), '2001:db8:aa:bb::/64');
  assert.equal(lockoutKey('2001:db8:aa:bb::9'), '2001:db8:aa:bb::/64'); // same /64, another address
  assert.equal(lockoutKey('2001:DB8::1'), '2001:db8:0:0::/64');
  assert.equal(lockoutKey('3fff:1::5'), '3fff:1:0:0::/64'); // the top of 2000::/3
  assert.equal(lockoutKey('::ffff:203.0.113.7'), '203.0.113.7'); // IPv4 as a dual-stack socket reports it: its own key
  assert.notEqual(lockoutKey('::ffff:1.2.3.4'), lockoutKey('::ffff:1.2.3.5'));
  assert.notEqual(lockoutKey('fd7a:115c:a1e0::1'), lockoutKey('fd7a:115c:a1e0::2')); // Tailscale's ULA: per address
  assert.equal(lockoutKey('fe80::1'), 'fe80::1');
  assert.equal(lockoutKey('::1'), '::1');
  assert.equal(lockoutKey('local'), 'local');
});

test('admins: the maker of a room; kick, admin, channels, password, claim; others are refused', async () => {
  const a = client('adm');
  await a.join('alice', 'pw');
  const wa = await a.next('welcome');
  assert.match(wa.key, /^[0-9a-f-]{36}$/);
  const b = client('adm');
  await b.join('bob', 'pw');
  const wb = await b.next('welcome');
  assert.equal(wb.key, undefined);
  let roster;
  do roster = (await a.next('members')).members;
  while (roster.length < 2);
  assert.deepEqual(
    roster.map((m) => [m.name, m.admin]),
    [
      ['alice', true],
      ['bob', false]
    ]
  );

  b.send({ t: 'admin', do: 'kick', id: wa.id });
  assert.equal((await b.next('notice')).text, 'Only room admins can do that.');
  b.send({ t: 'admin', do: 'claim' });
  assert.equal((await b.next('notice')).text, 'This room already has an admin.');

  a.send({ t: 'admin', do: 'newchannel', name: '#Movie Night' });
  assert.deepEqual((await b.next('channels')).channels, ['general', 'random', 'movie-night']);
  b.send({ t: 'chat', channel: 'movie-night', text: 'popcorn' });
  assert.equal((await a.next('chat')).msg.channel, 'movie-night');
  a.send({ t: 'admin', do: 'deletechannel', name: 'random' });
  assert.deepEqual((await b.next('channels')).channels, ['general', 'movie-night']);

  a.send({ t: 'admin', do: 'admin', id: wb.id });
  const { key } = await b.next('key');
  a.send({ t: 'admin', do: 'kick', id: wb.id });
  await noticeLike(a, /bob is now an admin/);
  await noticeLike(a, /Admins can't be removed/);
  a.send({ t: 'admin', do: 'unadmin', id: wb.id });
  await noticeLike(a, /no longer an admin/);
  a.send({ t: 'admin', do: 'kick', id: wb.id });
  assert.equal((await b.next('error')).msg, 'alice removed you from the room.');
  await b.closed;

  // bob's old key no longer works; alice's does
  const b2 = client('adm');
  await b2.join('bob', 'pw', key);
  await b2.next('welcome');
  do roster = (await b2.next('members')).members;
  while (!roster.some((m) => m.name === 'bob'));
  assert.equal(roster.find((m) => m.name === 'bob').admin, false);

  a.send({ t: 'admin', do: 'password', password: 'new' });
  await noticeLike(a, /Password changed/);
  const old = client('adm');
  await old.join('carol', 'pw');
  assert.equal((await old.next('error')).msg, 'Wrong password');
  a.ws.close();
  b2.ws.close();
  const a2 = client('adm');
  await a2.join('alice', 'new', wa.key);
  const back = await a2.next('welcome');
  assert.deepEqual(back.channels, ['general', 'movie-night']);
  do roster = (await a2.next('members')).members;
  while (!roster.some((m) => m.id === back.id));
  assert.equal(roster.find((m) => m.id === back.id).admin, true);
  a2.ws.close();
});

test("a member can't make themselves admin with do 'admin' and their own id (only /claim, in a room with none)", async () => {
  const a = client('selfadm');
  await a.join('alice', 'pw');
  await a.next('welcome');
  const b = client('selfadm');
  await b.join('bob', 'pw');
  const wb = await b.next('welcome');
  b.send({ t: 'admin', do: 'admin', id: wb.id });
  assert.equal((await b.next('notice')).text, 'Only room admins can do that.');
  b.send('ping');
  await b.next('pong'); // everything the request caused has arrived
  assert.equal(
    b.inbox.some((m) => m.t === 'key'),
    false
  );
  const rosters = b.inbox.filter((m) => m.t === 'members');
  assert.equal(rosters.at(-1).members.find((m) => m.id === wb.id).admin, false);
  b.send({ t: 'admin', do: 'password', password: 'mine' }); // still no admin rights
  assert.equal((await b.next('notice')).text, 'Only room admins can do that.');
  a.ws.close();
  b.ws.close();
});

test('/claim (no id, as admin.js sends it) in a room with no admin, e.g. after its sole admin stepped down; names are cleaned like text', async () => {
  const a = client('claim');
  await a.join('alice', 'pw');
  const wa = await a.next('welcome');
  const b = client('claim');
  await b.join(' bob\n\u202eevil ', 'pw'); // a newline and a right-to-left override
  await b.next('welcome');
  let roster;
  do roster = (await a.next('members')).members;
  while (roster.length < 2);
  assert.deepEqual(
    roster.map((m) => m.name),
    ['alice', 'bob evil']
  );
  a.send({ t: 'admin', do: 'unadmin', id: wa.id }); // allowed on yourself: now the room has no admin, like one made before admins
  await noticeLike(a, /alice is no longer an admin/);
  b.send({ t: 'admin', do: 'claim', name: '' });
  const { key } = await b.next('key');
  assert.match(key, /^[0-9a-f-]{36}$/);
  await noticeLike(a, /bob evil is now an admin/);
  a.send({ t: 'admin', do: 'claim', name: '' });
  assert.equal(await noticeLike(a, /admin\.$/), 'This room already has an admin.');
  a.ws.close();
  b.ws.close();
  // bob's key makes him admin again on a rejoin; alice's old one no longer does
  for (const [name, k, admin] of [
    ['bob', key, true],
    ['alice', wa.key, false]
  ]) {
    const c = client('claim');
    await c.join(name, 'pw', k);
    const w = await c.next('welcome');
    do roster = (await c.next('members')).members;
    while (!roster.some((m) => m.id === w.id));
    assert.equal(roster.find((m) => m.id === w.id).admin, admin, name);
    c.ws.close();
  }
});

test("an open room (#483): an admin's key alone makes them admin; who walked in without the password can't /claim it; closing it changes the peek key", async () => {
  const a = client('open-claim');
  await a.join('alice', 'pw');
  const wa = await a.next('welcome');
  const peek = (await a.next('peek')).peek;
  a.send({ t: 'admin', do: 'open', open: true });
  await a.next('open');
  a.ws.close();
  const a2 = client('open-claim');
  await a2.join('alice', '', wa.key); // no password: admin by the key
  const w2 = await a2.next('welcome');
  let roster;
  do roster = (await a2.next('members')).members;
  while (!roster.some((m) => m.id === w2.id));
  assert.equal(roster.find((m) => m.id === w2.id).admin, true);
  a2.send({ t: 'admin', do: 'unadmin', id: w2.id }); // now nobody is admin
  await noticeLike(a2, /no longer an admin/);
  const m = client('open-claim', { ip: '10.9.9.9' });
  await m.join('mallory', '');
  await m.next('welcome');
  assert.equal((await m.next('peek')).peek, peek); // a stranger here gets the rail's key too, while it's open
  m.send({ t: 'admin', do: 'claim' });
  assert.equal(await noticeLike(m, /claim/), 'Join with the room password to claim it.');
  const f = client('open-claim', { ip: '10.9.9.8' });
  await f.join('frank', 'pw');
  await f.next('welcome');
  f.send({ t: 'admin', do: 'claim' });
  await f.next('key');
  f.send({ t: 'admin', do: 'open', open: false });
  await f.next('open');
  assert.notEqual((await m.next('peek')).peek, peek); // mallory's old key ended (she's still here, so she gets the new one)
  for (const x of [a2, m, f]) x.ws.close();
});

test('the welcome: a default room full to the brim (200 long messages and 20 full-size previews a channel) arrives whole', { timeout: 60000 }, async () => {
  const { SEND, PIC_KEEP, WELCOME_MAX } = require('../shared/rules.ts');
  const image = `data:image/jpeg;base64,${'A'.repeat(99970)}`; // PIC_MAX
  // its own room server: the shared one trims the chat to 5 (CHAT_KEEP)
  const full = await unstable_dev('worker.ts', { config: 'wrangler.toml', ip: '127.0.0.1', persist: false, logLevel: 'error', experimental: { disableExperimentalWarning: true } });
  const { port } = full;
  const senders = [];
  for (let i = 0; i < 20; i++) {
    const c = client('full', { ip: `198.51.100.${100 + i}`, port });
    await c.join(`s${i}`, 'pw');
    await c.next('welcome');
    senders.push(c);
  }
  for (let r = 0; r < 20; r++) {
    // 20 senders × 20: each its own chat ration (10 per 2 s)
    if (r === 10) {
      for (let i = 0; i < SEND; i++) await senders[0].next('chat');
      await sleep(2100);
    } // the first half landed
    senders.forEach((c, i) => {
      const k = r * 20 + i,
        n = k % SEND;
      c.send({ t: 'chat', channel: k < SEND ? 'general' : 'random', text: `${k} ${'x'.repeat(3990)}`, ...(n >= SEND - PIC_KEEP && { image }) });
    });
  }
  for (let i = 0; i < SEND; i++) await senders[0].next('chat');
  assert.ok(!senders.some((c) => c.inbox.some((m) => m.t === 'notice')), 'none refused');
  const raw = await new Promise((res, rej) => {
    const ws = new WS(`ws://127.0.0.1:${port}/room/full`);
    ws.on('open', () => ws.send(JSON.stringify({ t: 'join', name: 'reader', password: 'pw' })));
    ws.on('message', (d) => {
      if (String(d).startsWith('{"t":"welcome"')) {
        res(d);
        ws.close();
      }
    });
    ws.on('error', rej);
  });
  const w = JSON.parse(raw);
  assert.deepEqual(
    ['general', 'random'].map((c) => [w.history[c].length, w.history[c].filter((m) => m.image).length]),
    [
      [SEND, PIC_KEEP],
      [SEND, PIC_KEEP]
    ]
  );
  assert.ok(raw.length > 5e6 && raw.length < WELCOME_MAX, `${raw.length} bytes`);
  console.log(`a full default room's welcome: ${(raw.length / 2 ** 20).toFixed(2)} MiB`);
  senders.forEach((c) => c.ws.close());
  await full.stop();
});

test('ban keeps that address out until unban; not yourself or your own connection', async () => {
  const a = client('bans', { ip: '203.0.113.1' });
  await a.join('alice', 'pw');
  await a.next('welcome');
  const m = client('bans', { ip: '198.51.100.7' });
  await m.join('mallory', 'pw');
  const wm = await m.next('welcome');
  const housemate = client('bans', { ip: '203.0.113.1' });
  await housemate.join('hal', 'pw');
  const wh = await housemate.next('welcome');
  a.send({ t: 'admin', do: 'ban', id: wh.id });
  assert.match((await a.next('notice')).text, /share your internet connection/);
  a.send({ t: 'admin', do: 'ban', id: wm.id });
  assert.equal((await m.next('error')).msg, 'alice removed you from the room.');
  const again = client('bans', { ip: '198.51.100.7' });
  await again.join('mallory', 'pw');
  assert.equal((await again.next('error')).msg, 'You are banned from this room.');
  a.send({ t: 'admin', do: 'unban' });
  await noticeLike(a, /Everyone banned can join again/);
  const back = client('bans', { ip: '198.51.100.7' });
  await back.join('mallory', 'pw');
  assert.equal((await back.next('welcome')).t, 'welcome');
  a.ws.close();
  housemate.ws.close();
  back.ws.close();
});

test('message ids, reactions, replies, edits, deletes (own, or an admin), pins', async () => {
  const a = client('msgs'); // the room's maker: admin
  await a.join('alice', 'pw');
  await a.next('welcome');
  const b = client('msgs');
  await b.join('bob', 'pw');
  await b.next('welcome');
  const chat = async () => (await Promise.all([a.next('chat'), b.next('chat')]))[0].msg;
  const update = async () => (await Promise.all([a.next('update'), b.next('update')]))[0].msg; // both see each change

  a.send({ t: 'chat', channel: 'general', text: 'one' });
  const one = await chat();
  b.send({ t: 'chat', channel: 'general', text: 'two', reply: { id: one.id, name: 'alice', text: 'x'.repeat(500) } });
  const two = await chat();
  assert.deepEqual([two.id - one.id, two.reply.id, two.reply.name, two.reply.text.length], [1, one.id, 'alice', 100]);

  b.send({ t: 'react', channel: 'general', id: one.id, emoji: '🔥' });
  assert.deepEqual((await update()).reactions, { '🔥': ['bob'] });
  b.send({ t: 'react', channel: 'general', id: one.id, emoji: '🔥' });
  assert.deepEqual((await update()).reactions, {});
  // any one emoji (workerd runs rules.js's /v regex); kept, since LIMITS.change allows this test only 10 changes
  b.send({ t: 'react', channel: 'general', id: one.id, emoji: '👨‍👩‍👧‍👦' });
  assert.deepEqual((await update()).reactions, { '👨‍👩‍👧‍👦': ['bob'] });
  b.send({ t: 'react', channel: 'random', id: one.id, emoji: '🔥' }); // the wrong channel
  assert.equal((await b.next('notice')).text, 'That message is gone.');

  b.send({ t: 'edit', channel: 'general', id: one.id, text: 'mine' });
  assert.match((await b.next('notice')).text, /only edit your own/);
  b.send({ t: 'delete', channel: 'general', id: one.id });
  assert.match((await b.next('notice')).text, /only delete your own/);
  b.send({ t: 'edit', channel: 'general', id: two.id, text: 'two!' });
  assert.deepEqual(
    [await update()].map((m) => [m.text, m.edited, m.reply.id]),
    [['two!', true, one.id]]
  );

  b.send({ t: 'pin', channel: 'general', id: one.id, pinned: true });
  assert.equal((await update()).pinned, true);
  a.send({ t: 'delete', channel: 'general', id: two.id }); // bob's: alice is an admin
  assert.deepEqual(await update(), { id: two.id, channel: 'general', deleted: true });

  // a later join gets the edits but not the deleted message; the pins come on request
  const c = client('msgs');
  await c.join('carol', 'pw');
  const wc = await c.next('welcome');
  assert.deepEqual(
    wc.history.general.map((m) => [m.id, m.text, !!m.pinned]),
    [[one.id, 'one', true]]
  );
  c.send({ t: 'pins', channel: 'general' });
  assert.deepEqual(
    (await c.next('pins')).msgs.map((m) => m.id),
    [one.id]
  );
  a.send({ t: 'chat', channel: 'general', text: 'three' });
  assert.equal((await chat()).id, two.id + 1); // the deleted id isn't reused
  c.ws.close();
  a.ws.close();
  b.ws.close();
});

test('message changes are rate limited per address', async () => {
  const a = client('slow');
  await a.join('alice', 'pw');
  await a.next('welcome');
  a.send({ t: 'chat', channel: 'general', text: 'hi' });
  const { id } = (await a.next('chat')).msg;
  for (let i = 0; i < 11; i++) a.send({ t: 'react', channel: 'general', id, emoji: '👍' });
  assert.equal((await a.next('notice')).text, 'Slow down: too many changes at once.');
  a.ws.close();
});

test('chat is rate limited per address', async () => {
  const a = client('flood');
  await a.join('alice', 'pw');
  await a.next('welcome');
  for (let i = 0; i < 11; i++) a.send({ t: 'chat', channel: 'general', text: `m${i}` });
  assert.equal((await a.next('notice')).text, 'Slow down: too many messages at once.');
  a.ws.close();
});

test('/babytalk (#683) is rate limited per address (each is a write and a notice to everyone)', async () => {
  const a = client('baby-flood'); // the maker: admin
  await a.join('alice', 'pw');
  await a.next('welcome');
  for (let i = 0; i < 6; i++) a.send({ t: 'admin', do: 'babytalk', on: i % 2 === 0 });
  assert.equal(await noticeLike(a, /Slow/), 'Slow down: too many changes at once.');
  a.ws.close();
});

test("names are unique at join too (case aside): someone else's is refused; this install's lingering socket gives way; a resume of the same member never is; unknown admin commands are answered", async () => {
  const key = 'alice-install-key-0123456789ab';
  const a = client('names');
  await a.send({ t: 'join', name: 'alice', password: 'pw', ownerKey: key });
  const wa = await a.next('welcome');
  a.send({ t: 'admin', do: 'nope' }); // alice made the room: an admin
  assert.equal(await noticeLike(a, /command/), 'Unknown command.');
  for (const [name, ownerKey] of [
    ['ALICE', 'other-install-key-0123456789ab'],
    [' alice ', undefined]
  ]) {
    const b = client('names', { ip: '198.51.100.80' }); // another address (alice's is the test's own)
    await b.send({ t: 'join', name, password: 'pw', ownerKey });
    assert.equal((await b.next('error')).msg, `Someone here is already called ${name.trim()}.`);
    await b.closed;
  }
  // her network blips and the app resumes before the room saw the old socket close: her id back, not her own duplicate
  const r = client('names');
  await r.send({ t: 'join', name: 'alice', password: 'pw', ownerKey: key, resume: { id: wa.id, secret: wa.resume } });
  const wr = await r.next('welcome');
  assert.deepEqual([wr.id, wr.resumed], [wa.id, true]);
  await a.closed;
  // the same install reloads (a fresh join, no resume) while that socket still lingers: it gives way
  const reload = client('names');
  await reload.send({ t: 'join', name: 'Alice', password: 'pw', ownerKey: key });
  const wl = await reload.next('welcome');
  assert.ok(wl.id > wa.id);
  assert.deepEqual(
    (await reload.next('members')).members.map((m) => [m.id, m.name]),
    [[wl.id, 'Alice']]
  );
  await r.closed;
  // signed in meanwhile: the account's key now, this install's as an older one (ownerKeysOld): still its own socket
  const signedIn = client('names');
  await signedIn.send({ t: 'join', name: 'alice', password: 'pw', ownerKey: 'alice-account-key-0123456789ab', ownerKeysOld: [key] });
  const ws2 = await signedIn.next('welcome');
  assert.deepEqual(
    (await signedIn.next('members')).members.map((m) => [m.id, m.name]),
    [[ws2.id, 'alice']]
  );
  await reload.closed;
  // signed out meanwhile (the ownerKey wiped: no key in common), from the same address: its own lingering socket too
  const out = client('names');
  await out.send({ t: 'join', name: 'alice', password: 'pw', ownerKey: 'a-fresh-install-key-0123456789' });
  const wo = await out.next('welcome');
  assert.deepEqual(
    (await out.next('members')).members.map((m) => [m.id, m.name]),
    [[wo.id, 'alice']]
  );
  await signedIn.closed;
  out.ws.close();
});

test(
  "the account-wide jam cap (a ledger across rooms: tickets reserve, uploads and frees report each room's total; a deleted room frees); TURN logins only with company or a day's age, for an hour; /busy cached",
  { timeout: 60000 },
  async () => {
    const fakeTurn = require('node:http').createServer((req, res) => {
      let body = '';
      req.on('data', (d) => {
        body += d;
      });
      req.on('end', () => {
        turnAsks.push([req.url, req.headers.authorization, JSON.parse(body)]);
        res.setHeader('Content-Type', 'application/json');
        res.end(JSON.stringify({ iceServers: [{ urls: ['turn:fake'] }] }));
      });
    });
    const turnAsks = [];
    await new Promise((r) => fakeTurn.listen(0, '127.0.0.1', r));
    const w = await unstable_dev('worker.ts', {
      config: 'wrangler.toml',
      ip: '127.0.0.1',
      persist: false,
      logLevel: 'error',
      vars: { JAM_ACCOUNT_MAX: String(2.5 * 2 ** 20), ROOM_IDLE_MS: '1500', TURN_KEY_ID: 'kid', TURN_KEY_API_TOKEN: 'tok', TURN_API: `http://127.0.0.1:${fakeTurn.address().port}/keys` },
      experimental: { disableExperimentalWarning: true }
    });
    const { port } = w;
    const until = async (c, t, ok) => {
      let m;
      do m = await c.next(t);
      while (!ok(m));
      return m;
    };
    const member = async (room, name, ip) => {
      const c = client(room, { ip, port });
      await c.join(name, 'pw');
      return [c, await c.next('welcome')];
    };
    const riff = async (c, size, req) => {
      c.send({ t: 'jam', do: 'riff', req, channel: 'general', size, length: 5, peaks: [] });
      return until(c, 'jamTicket', (m) => m.req === req);
    };
    const post = (room, ticket, size) => fetch(`http://127.0.0.1:${port}/room/${room}/jam/${ticket}`, { method: 'POST', body: audio(new Uint8Array(size), 'mp3') }); // a riff is an MP3: its first bytes (audioOk)
    const MB = 2 ** 20;
    try {
      // TURN: a new room's first member gets no logins (nor by resuming alone); a second member does, asked for an hour
      const [t1, wt1] = await member('turn', 'ann', '198.51.100.60');
      assert.equal(wt1.iceServers, undefined);
      const again = client('turn', { ip: '198.51.100.60', port });
      await again.send({ t: 'join', name: 'ann', password: 'pw', resume: { id: wt1.id, secret: wt1.resume } });
      assert.equal((await again.next('welcome')).iceServers, undefined);
      assert.deepEqual(turnAsks, []);
      const [t2, wt2] = await member('turn', 'ben', '198.51.100.61');
      assert.deepEqual(wt2.iceServers, [{ urls: ['turn:fake'] }]);
      assert.deepEqual(turnAsks, [['/keys/kid/credentials/generate-ice-servers', 'Bearer tok', { ttl: 3600 }]]);

      // /busy: answered from a 30 s cache, so a voice join right after doesn't show yet (nor wakes every room per call)
      const busy = async () => (await (await fetch(`http://127.0.0.1:${port}/busy`)).json()).inVoice;
      assert.equal(await busy(), 0);
      t2.send({ t: 'voice', joined: true });
      await until(again, 'members', (m) => m.members.some((x) => x.voice));
      assert.equal(await busy(), 0);
      again.ws.close();
      t2.ws.close();
      t1.ws.close();

      // 2.5 MB for every room together: one room's 1.5 MB riff leaves another room 1 MB, open tickets counted
      const [a] = await member('q1', 'alice', '198.51.100.62');
      const { ticket: ta } = await riff(a, 1.5 * MB, 1);
      const landed = await post('q1', ta, 1.5 * MB);
      assert.equal(landed.status, 200);
      const { blob } = await landed.json();
      assert.deepEqual(await (await post('q1', ta, 10)).json(), { blob }, 'a retry whose answer was lost: the same blob (#1078)');
      const { msg } = await a.next('chat');
      const [b] = await member('q2', 'bob', '198.51.100.63');
      assert.equal((await riff(b, 1.5 * MB, 2)).error, 'The server is full of recordings (all rooms together): delete a song, some takes or riffs first.');
      const { ticket: tb } = await riff(b, 0.5 * MB, 3);
      assert.ok(tb);
      assert.match((await riff(a, Math.round(0.6 * MB), 4)).error, /server is full/); // bob's open ticket holds its 0.5 MB
      assert.equal((await post('q2', tb, 0.5 * MB)).status, 200);
      // a delete frees across rooms
      a.send({ t: 'delete', channel: 'general', id: msg.id });
      await until(a, 'update', (m) => m.msg.deleted);
      const { ticket: tb2 } = await riff(b, 1.5 * MB, 5);
      assert.ok(tb2, 'the deleted riff left the ledger');
      assert.equal((await post('q2', tb2, 1.5 * MB)).status, 200);
      assert.match((await riff(a, 1 * MB, 6)).error, /server is full/); // bob's room holds 2 MB now
      // a room nobody joins for its idle time (1.5 s here) is deleted, and its audio leaves the ledger
      b.ws.close();
      await sleep(3500);
      assert.ok((await riff(a, 2 * MB, 7)).ticket, 'the deleted room freed its 2 MB');
      a.ws.close();
    } finally {
      await w.stop();
      fakeTurn.close();
    }
  }
);

test('the jam ledger per address: its open tickets hold at most JAM_ADDR_HELD across every room, and it asks for JAM_ADDR_DAY a day', { timeout: 60000 }, async () => {
  const MB = 2 ** 20;
  const w = await unstable_dev('worker.ts', {
    config: 'wrangler.toml',
    ip: '127.0.0.1',
    persist: false,
    logLevel: 'error',
    vars: { JAM_ADDR_HELD: String(MB), JAM_ADDR_DAY: String(3 * MB) },
    experimental: { disableExperimentalWarning: true }
  });
  const { port } = w;
  const until = async (c, t, ok) => {
    let m;
    do m = await c.next(t);
    while (!ok(m));
    return m;
  };
  const member = async (room, name, ip) => {
    const c = client(room, { ip, port });
    await c.join(name, 'pw');
    await c.next('welcome');
    return c;
  };
  let req = 0;
  const riff = async (c, size) => {
    const r = ++req;
    c.send({ t: 'jam', do: 'riff', req: r, channel: 'general', size, length: 5, peaks: [] });
    return until(c, 'jamTicket', (m) => m.req === r);
  };
  const post = (room, ticket, size) => fetch(`http://127.0.0.1:${port}/room/${room}/jam/${ticket}`, { method: 'POST', body: audio(new Uint8Array(size), 'mp3') }); // a riff is an MP3: its first bytes (audioOk)
  try {
    const a = await member('h1', 'ann', '198.51.100.70');
    const { ticket } = await riff(a, MB);
    assert.ok(ticket);
    const a2 = await member('h2', 'ann', '198.51.100.70'); // the same address in another room: still its tickets
    assert.equal((await riff(a2, MB / 2)).error, 'Too many uploads going from your connection: wait for one to finish.');
    const b = await member('h2', 'ben', '198.51.100.71');
    assert.ok((await riff(b, MB)).ticket, 'another address is not held up');
    assert.equal((await post('h1', ticket, MB)).status, 200); // landed: no longer held
    for (let i = 0; i < 2; i++) {
      const { ticket: t } = await riff(a2, MB);
      assert.ok(t);
      assert.equal((await post('h2', t, MB)).status, 200);
    }
    assert.equal((await riff(a, MB / 2)).error, 'Your connection has uploaded a lot of audio today: try again tomorrow.');
    a.ws.close();
    a2.ws.close();
    b.ws.close();
  } finally {
    await w.stop();
  }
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
  a.ws.close();
  b.ws.close();
});

test("joins: 10 a minute per address and room (the 11th refused like a lockout), never a member's seamless reconnect", async () => {
  const { LIMITS } = require('../shared/rules.ts');
  const ip = '198.51.100.20';
  const keep = client('joins', { ip });
  await keep.join('keep', 'pw');
  const wk = await keep.next('welcome');
  for (let i = 1; i < 10; i++) {
    const c = client('joins', { ip });
    await c.join(`p${i}`, 'pw');
    await c.next('welcome');
    c.ws.close();
  }
  const over = client('joins', { ip });
  await over.join('p10', 'pw');
  assert.equal((await over.next('error')).msg, LIMITS.join.error);
  await over.closed;
  const other = client('joins', { ip: '198.51.100.21' }); // another address has its own count
  await other.join('other', 'pw');
  await other.next('welcome');
  const back2 = client('joins', { ip }); // keep's reconnect from the same address: its resume secret passes
  back2.send({ t: 'join', name: 'keep', password: 'pw', resume: { id: wk.id, secret: wk.resume } });
  const w = await back2.next('welcome');
  assert.equal(w.id, wk.id);
  assert.equal(w.resumed, true);
  other.ws.close();
  back2.ws.close();
});

test('the daily write budget (#523): one address saves at most ADDR_WRITES messages that write a UTC day in a room (joins and resumes too; a wrong password costs 10); then a notice with the nonce and no joins from it. Other addresses and kicks are not held up; the next day it resets; closed and resumed sockets still count', async () => {
  const DAY = 4000; // WRITES_DAY_MS: a short "day"
  const w = await unstable_dev('worker.ts', {
    config: 'wrangler.toml',
    ip: '127.0.0.1',
    persist: false,
    logLevel: 'error',
    vars: { ADDR_WRITES: '6', WRITES_DAY_MS: String(DAY) },
    experimental: { disableExperimentalWarning: true }
  });
  const [A, B, C] = ['198.51.100.80', '198.51.100.81', '198.51.100.82'];
  const c = (ip) => client('daily', { port: w.port, ip });
  const say = async (x, text) => {
    x.send({ t: 'chat', channel: 'general', text });
    while ((await x.next('chat')).msg.text !== text); // others' come too
  };
  try {
    await sleep(DAY - (Date.now() % DAY) + 300); // a new day starts
    const a = c(A);
    await a.join('ann', 'pw'); // 1: a join (ann made the room: admin)
    const wa = await a.next('welcome');
    await say(a, 'one'); // 2
    const a2 = c(A); // a seamless reconnect: 3; the old socket's 2 still count
    a2.send({ t: 'join', name: 'ann', password: 'pw', key: wa.key, resume: { id: wa.id, secret: wa.resume } });
    assert.equal((await a2.next('welcome')).resumed, true);
    await a.closed;
    await say(a2, 'two'); // 4
    const b = c(A);
    await b.join('ben', 'pw'); // 5
    await b.next('welcome');
    await say(b, 'three'); // 6
    b.ws.close(); // its count stays
    await b.closed;
    await sleep(200);
    a2.send({ t: 'chat', channel: 'general', text: 'four', nonce: 'n4' });
    const no = await a2.next('notice');
    assert.deepEqual([no.text, no.nonce], ['Slow down: your connection has saved a lot in this room today. Messages and changes work again at 00:00 UTC.', 'n4']);
    a2.send({ t: 'drive', do: 'unlink' }); // Drive changes count too; asking how it is doesn't (#1448)
    assert.match((await a2.next('notice')).text, /saved a lot/);
    a2.send({ t: 'drive', do: 'status' });
    assert.equal((await a2.next('drive')).linked, false);
    const late = c(A); // a new join from it is refused too
    await late.join('cat', 'pw');
    assert.match((await late.next('error')).msg, /saved a lot/);
    const d = c(B); // another address: its own budget
    await d.join('dan', 'pw');
    const wd = await d.next('welcome');
    await say(d, 'hi');
    a2.send({ t: 'admin', do: 'kick', id: wd.id }); // a kick is never refused
    assert.match((await d.next('error')).msg, /removed you/);
    const e = c(C);
    await e.join('eve', 'nope');
    assert.equal((await e.next('error')).msg, 'Wrong password'); // 10: over at once
    const e2 = c(C);
    await e2.join('eve', 'pw');
    assert.match((await e2.next('error')).msg, /saved a lot/);
    await sleep(DAY - (Date.now() % DAY) + 300); // the next day
    await say(a2, 'four');
    a2.ws.close();
    // a chat file's ticket costs its rows too (#642): 1 + 2 for 2 MB, so after the join and 2 chats the 3rd is refused
    const f = c('198.51.100.83');
    await f.join('fay', 'pw'); // 1
    await f.next('welcome');
    f.send({ t: 'jam', do: 'file', req: 1, channel: 'general', size: 2 * 2 ** 20, text: '📎 a.pdf (2.1 MB)\n[file:0123456789abcdef]' }); // 2 + 2
    assert.ok((await f.next('jamTicket')).ticket);
    await say(f, 'five'); // 5
    await say(f, 'six'); // 6
    f.send({ t: 'chat', channel: 'general', text: 'seven' });
    assert.match((await f.next('notice')).text, /^Slow down/);
    f.ws.close();
    // a read (#744) costs a row per channel it moves, and one past the budget is dropped without a notice
    const g = c('198.51.100.84');
    await g.send({ t: 'join', name: 'gus', password: 'pw', ownerKey: 'gus-owner-key-0123456789' }); // 1
    await g.next('welcome');
    g.send({ t: 'read', reads: { general: Date.now() - 1000, random: Date.now() - 1000 } }); // 2 + 3
    for (const t of ['g1', 'g2', 'g3']) await say(g, t); // 4, 5, 6
    g.send({ t: 'chat', channel: 'general', text: 'g4' });
    assert.match((await g.next('notice')).text, /^Slow down/);
    g.send({ t: 'read', reads: { general: Date.now() } });
    assert.equal(await g.next('notice', 300), undefined);
    g.ws.close();
    // an invite-only room (no password, #544) keeps a closed socket's count too: a reconnect doesn't reset it
    await sleep(DAY - (Date.now() % DAY) + 300); // a new day
    const ivy = () => client('daily-invite', { port: w.port, ip: '198.51.100.85' });
    const i = ivy();
    await i.send({ t: 'join', name: 'ivy', password: 'pw', ownerKey: 'ivy-owner-key-0123456789' }); // 1
    await i.next('welcome');
    i.send({ t: 'admin', do: 'password', password: '' }); // 2
    await noticeLike(i, /removed the room password/);
    for (const t of ['i1', 'i2', 'i3', 'i4']) await say(i, t); // 3, 4, 5, 6
    i.ws.close();
    await i.closed;
    await sleep(200);
    const i2 = ivy();
    await i2.send({ t: 'join', name: 'ivy', password: '', ownerKey: 'ivy-owner-key-0123456789', v: 2 });
    assert.match((await i2.next('error')).msg, /saved a lot/);
  } finally {
    await w.stop();
  }
});

test('one address makes at most 5 rooms in a room lifetime (#523); joining a room that exists, and other addresses, are not held up', async () => {
  const ip = '198.51.100.90';
  const made = async (room, from = ip) => {
    const x = client(room, { ip: from });
    await x.join('ann', 'pw');
    const m = await Promise.race([x.next('welcome'), x.next('error')]);
    x.ws.close();
    return m.t === 'welcome' ? 'ok' : m.msg;
  };
  for (let i = 1; i <= 5; i++) assert.equal(await made(`made-${i}`), 'ok');
  assert.equal(await made('made-6'), 'Too many new rooms from your address lately. Join one you have, or try again in a few weeks.');
  assert.equal(await made('made-1'), 'ok'); // one it made: a join
  assert.equal(await made('made-6', '198.51.100.91'), 'ok');
});

test("sockets: at most 16 per address wait without joining (429 past that); members' sockets and other addresses don't count", async () => {
  const url = `ws://127.0.0.1:${worker.port}/room/sockets`;
  const open = (ip) =>
    new Promise((res) => {
      const ws = new WS(url, { headers: { 'CF-Connecting-IP': ip } });
      ws.on('open', () => res(ws));
      ws.on('unexpected-response', (req, r) => res(r.statusCode));
      ws.on('error', () => {});
    });
  const m = client('sockets', { ip: '198.51.100.30' }); // a member from that address first
  await m.join('member', 'pw');
  await m.next('welcome');
  const waiting = [];
  for (let i = 0; i < 16; i++) waiting.push(await open('198.51.100.30'));
  assert.ok(waiting.every((w) => typeof w === 'object'));
  assert.equal(await open('198.51.100.30'), 429);
  const elsewhere = await open('198.51.100.31');
  assert.equal(typeof elsewhere, 'object');
  waiting[0].close();
  await sleep(200);
  const again = await open('198.51.100.30'); // one fewer waiting: room again
  assert.equal(typeof again, 'object');
  [...waiting, elsewhere, again].forEach((w) => w.close?.());
  m.ws.close();
});

test('chat search: per address, and at most LIMITS.roomSearch an hour per room', async () => {
  const { LIMITS, SEARCH_PER_MINUTE } = require('../shared/rules.ts');
  const members = [];
  for (let i = 0; members.length * SEARCH_PER_MINUTE < LIMITS.roomSearch.n + 1; i++) {
    const c = client('searchy', { ip: `198.51.100.${40 + i}` });
    await c.join(`s${i}`, 'pw');
    await c.next('welcome');
    members.push(c);
  }
  let n = 0,
    refused;
  for (const c of members)
    for (let i = 0; i < SEARCH_PER_MINUTE && !refused; i++) {
      c.send({ t: 'search', q: 'hello' });
      const r = await Promise.race([c.next('search'), sleep(5000).then(() => ({ error: 'no answer' }))]); // searchOnce's shared runs once broke it
      if (r.error) refused = r.error;
      else {
        assert.ok(Array.isArray(r.results));
        n++;
      }
    }
  assert.equal(n, LIMITS.roomSearch.n);
  assert.equal(refused, LIMITS.roomSearch.error);
  members.forEach((c) => c.ws.close());
});

test('oversized and junk messages are dropped without taking the room down', async () => {
  const c = client('junk');
  await c.send('x'.repeat(400 * 1024));
  await c.closed;
  const d = client('junk');
  await d.send('not json');
  await d.send('null');
  await d.join('dan', 'pw');
  assert.ok((await d.next('welcome')).id);
  d.ws.close();
});

test('junk frames of every type (wrong types, huge strings, missing fields, nested junk) never throw or close anyone, and the room still answers', async (t) => {
  const logged = []; // the worker logs an uncaught throw (it keeps running, so a socket check alone would miss it)
  const spy =
    (w) =>
    (chunk, ...rest) => {
      logged.push(String(chunk));
      return w(chunk, ...rest);
    };
  const [out, err] = [process.stdout.write, process.stderr.write];
  process.stdout.write = spy(out.bind(process.stdout));
  process.stderr.write = spy(err.bind(process.stderr));
  t.after(() => {
    [process.stdout.write, process.stderr.write] = [out, err];
  }); // a failure before the restore below must not leave them swapped
  const a = client('junk2', { ip: '10.9.0.1' }),
    b = client('junk2', { ip: '10.9.0.2' });
  await a.join('alice', 'pw');
  await a.next('welcome');
  await b.join('bob', 'pw');
  await b.next('welcome');
  const types = [
    'chat',
    'forward',
    'voice',
    'mic',
    'hand', // gone (#658): an old app's is ignored
    'clip',
    'status',
    'avatar',
    'profile',
    'time',
    'click',
    'play',
    'signal',
    'admin',
    'drive',
    'gifs',
    'preview',
    'search',
    'edit',
    'delete',
    'react',
    'pins',
    'sounds',
    'event',
    'board',
    'emoji',
    'sound',
    'dm',
    'ring',
    'jam',
    'rename',
    'join',
    'nope',
    '',
    5,
    null,
    { toString: 1 }
  ];
  const fields = [
    'channel',
    'text',
    'do',
    'id',
    'name',
    'to',
    'url',
    'q',
    'song',
    'clip',
    'key',
    'blob',
    'ext',
    'on',
    'n',
    'tracks',
    'reply',
    'msgs',
    'title',
    'when',
    'going',
    'emoji',
    'data',
    'sdp',
    'ice',
    'kind',
    'a',
    'b',
    'at',
    'track',
    'lane',
    'password',
    'pos',
    'has',
    'from',
    'in',
    'before',
    'after',
    'ticket',
    'file',
    'pic',
    'topic',
    'secret'
  ];
  const nested = (n) => (n ? { a: nested(n - 1), toString: 1, 0: [n] } : 'end'); // 40 deep
  const junk = [{ toString: 1 }, 5, -1, null, true, [], [[{}]], {}, 'x'.repeat(5000), nested(40), 'general', '\0\u{1F600}'];
  for (const t of types) {
    a.send({ t }); // no other field
    a.send(JSON.stringify({ t, x: 1, toString: 1 }));
    for (const v of junk) a.send(JSON.stringify({ t, ...Object.fromEntries(fields.map((f) => [f, v])) }));
    for (const v of junk) a.send(JSON.stringify({ t, do: v, channel: 'general', id: v }));
  }
  for (const t of ['chat', 'dm', 'forward', 'gifs', 'event', 'jam', 'sounds', 'sound', 'search', 'profile', 'rename', 'status']) {
    for (const f of ['text', 'name', 'url', 'q', 'title']) a.send(JSON.stringify({ t, [f]: 'x'.repeat(200 * 1024), channel: 'general' })); // one huge string, under the cap
  }
  for (const raw of ['', ' ', '[]', '[1,2]', '"str"', '42', 'true', '{', '{"t":', '\u0000', '{"t":"chat","text":"\ud800"}', '{"__proto__":{"t":"chat"}}']) a.send(raw);
  await sleep(500); // the room handles them in turn
  [process.stdout.write, process.stderr.write] = [out, err];
  assert.deepEqual(
    logged.filter((l) => /Uncaught/.test(l)),
    [],
    'no frame throws'
  );
  assert.equal(a.ws.readyState, 1, 'the sender stays connected');
  assert.equal(b.ws.readyState, 1, 'a friend is never closed by it');
  // still answers a valid message, to both, from a fresh address
  const c = client('junk2', { ip: '10.9.0.3' });
  await c.join('cy', 'pw');
  assert.ok((await c.next('welcome')).id);
  c.send({ t: 'chat', channel: 'general', text: 'still here' });
  for (const x of [a, b, c]) {
    let m;
    do m = (await x.next('chat')).msg;
    while (m.text !== 'still here');
  } // junk with a valid shape may have been posted: skip it
  for (const x of [a, b, c]) x.ws.close();
});

test('the web app is served at /, beside /room/<name>; other paths are 404', async () => {
  const url = (p) => `http://127.0.0.1:${worker.port}${p}`;
  const page = await fetch(url('/'));
  assert.equal(page.status, 200);
  assert.match(await page.text(), /<title>Ping Floyd<\/title>/);
  // no other site may frame it (renderer/_headers: a <meta> CSP can't say this)
  assert.deepEqual([page.headers.get('Content-Security-Policy'), page.headers.get('X-Frame-Options')], ["frame-ancestors 'none'", 'DENY']);
  assert.equal((await fetch(url('/_headers'))).status, 404, 'not served');
  assert.equal((await fetch(url('/manifest.webmanifest'))).status, 200);
  assert.equal((await fetch(url('/nope'))).status, 404);
  assert.equal((await fetch(url('/room/Bad_Name'))).status, 404);
  assert.equal((await fetch(url('/room/ok'))).status, 426);
});

test('/update/<file> redirects to that file of the latest GitHub release; only plain file names', async () => {
  const at = (p) => fetch(`http://127.0.0.1:${worker.port}${p}`, { redirect: 'manual' });
  for (const file of ['latest.yml', 'PingFloyd-0.2.33-win-x64.exe.blockmap']) {
    const res = await at(`/update/${file}`);
    assert.equal(res.status, 302, file);
    assert.equal(res.headers.get('Location'), `https://github.com/YOLO-Music/ping-floyd/releases/latest/download/${file}`);
  }
  assert.equal((await at('/update/a%2Fb')).status, 404); // not a file name
  assert.equal((await at('/update/')).status, 404);
});

test("on workers.dev only /busy, updates and ci-health-* rooms answer (the deploy's wait and health check); the rest is 404", async () => {
  const dev = await unstable_dev('worker.ts', {
    config: 'wrangler.toml',
    ip: '127.0.0.1',
    persist: false,
    logLevel: 'error',
    localUpstream: 'ping-floyd.x.workers.dev',
    experimental: { disableExperimentalWarning: true }
  });
  try {
    const at = (p) => fetch(`http://127.0.0.1:${dev.port}${p}`, { redirect: 'manual' });
    assert.deepEqual(await (await at('/busy')).json(), { inVoice: 0 });
    for (const p of ['/room/ok', '/room/ci-health-1/peek', '/oauth/google', '/account/discord']) {
      const res = await at(p);
      assert.deepEqual([res.status, await res.text()], [404, 'Not here.'], p);
    }
    assert.equal((await at('/update/latest.yml')).status, 302);
    assert.equal((await at('/room/ci-health-1a2b')).status, 426); // the room route: a WebSocket only
    const c = client('ci-health-3c4d', { port: dev.port });
    await c.join('ci-health', 'pw');
    assert.ok(await c.next('welcome'));
    c.ws.close();
  } finally {
    await dev.stop();
  }
});

test('GIF search: members only, no key = a clear error; with a key: KLIPY results trimmed, cached, rationed', async () => {
  const stranger = client('gifs');
  await stranger.send({ t: 'gifs', q: 'cat' }); // not joined: ignored (it would be a join attempt)
  const a = client('gifs');
  await a.join('alice', 'pw');
  await a.next('welcome');
  a.send({ t: 'gifs', q: 'cat' });
  const none = await a.next('gifs');
  assert.equal(none.q, 'cat');
  assert.match(none.error, /isn't set up/);
  a.ws.close();
  stranger.ws.close();

  // a fake KLIPY (its Tenor-style v2 API): one result, one ad-like entry without media, counting calls
  const http = require('node:http');
  const calls = [];
  const fake = http.createServer((req, res) => {
    const u = new URL(req.url, 'http://x');
    calls.push(`${u.pathname} ${u.searchParams.get('q') ?? ''} key=${u.searchParams.get('key')}${u.searchParams.has('pos') ? ` pos=${u.searchParams.get('pos')}` : ''}`);
    res.setHeader('Content-Type', 'application/json');
    // stickers (#623): featured answers `media`, with the transparent formats
    if (u.searchParams.get('searchfilter') === 'sticker')
      return res.end(JSON.stringify({ results: [{ title: 'hi', media: { tinywebp_transparent: { url: 'https://static.klipy.com/ii/s.webp', dims: [220, 200] } } }] }));
    res.end(
      JSON.stringify({
        results: [
          {
            id: '1',
            content_description: 'a cat',
            media_formats: {
              tinygif: { url: 'https://static.klipy.com/ii/abc/tiny.gif', dims: [120, 90] },
              mediumgif: { url: 'https://static.klipy.com/ii/abc/medium.gif', dims: [320, 240] }
            }
          },
          { id: 'ad', type: 'ad' }
        ],
        next: '1'
      })
    );
  });
  await new Promise((r) => fake.listen(0, '127.0.0.1', r));
  const keyed = await unstable_dev('worker.ts', {
    config: 'wrangler.toml',
    ip: '127.0.0.1',
    persist: false,
    logLevel: 'error',
    vars: { KLIPY_API_KEY: 'k123', KLIPY_API: `http://127.0.0.1:${fake.address().port}/v2` },
    experimental: { disableExperimentalWarning: true }
  });
  try {
    const ws = new WebSocket(`ws://127.0.0.1:${keyed.port}/room/gifs`);
    const inbox = [];
    let wake;
    ws.onmessage = ({ data }) => {
      inbox.push(JSON.parse(data));
      wake?.();
    };
    const next = async (t) => {
      for (;;) {
        const i = inbox.findIndex((m) => m.t === t);
        if (i >= 0) return inbox.splice(i, 1)[0];
        await new Promise((r) => {
          wake = r;
        });
      }
    };
    await new Promise((r) => {
      ws.onopen = r;
    });
    ws.send(JSON.stringify({ t: 'join', name: 'bob', password: 'pw' }));
    await next('welcome');
    ws.send(JSON.stringify({ t: 'gifs', q: '' }));
    const trending = await next('gifs');
    assert.deepEqual(trending.results, [{ title: 'a cat', preview: 'https://static.klipy.com/ii/abc/tiny.gif', url: 'https://static.klipy.com/ii/abc/medium.gif', w: 320, h: 240 }]);
    assert.equal(trending.next, '1'); // where More GIFs continues
    ws.send(JSON.stringify({ t: 'gifs', q: '  Cat ' }));
    assert.equal((await next('gifs')).q, 'cat');
    ws.send(JSON.stringify({ t: 'gifs', q: 'cat' })); // cached: no new call
    await next('gifs');
    ws.send(JSON.stringify({ t: 'gifs', q: 'cat', pos: '1' })); // More GIFs: the next page, its own cache entry
    assert.equal((await next('gifs')).pos, '1');
    assert.deepEqual(calls, ['/v2/featured  key=k123', '/v2/search cat key=k123', '/v2/search cat key=k123 pos=1']);
    ws.send(JSON.stringify({ t: 'gifs', q: '', stickers: true })); // its own cache entry
    const s = await next('gifs');
    assert.deepEqual([s.stickers, s.results], [true, [{ title: 'hi', preview: 'https://static.klipy.com/ii/s.webp', url: 'https://static.klipy.com/ii/s.webp', w: 220, h: 200 }]]);
    for (let i = 0; i < 12; i++) ws.send(JSON.stringify({ t: 'gifs', q: `q${i}` }));
    const answers = [];
    for (let i = 0; i < 12; i++) answers.push(await next('gifs'));
    assert.ok(
      answers.some((m) => /Slow down/.test(m.error ?? '')),
      'rationed per member'
    );
    assert.ok(calls.length <= 10, `${calls.length} calls to KLIPY in a minute`);
    ws.close();
  } finally {
    await keyed.stop();
    fake.close();
  }
});

test('link previews: only the allowed URL shapes, oEmbed built by the server, fields checked, no redirects, size cap, cache, rationed; any other link: its GIF (#709)', async () => {
  // a fake provider at <PREVIEW_API>/<host>/<path>: every request recorded
  const http = require('node:http');
  const calls = [];
  const yt = {
    title: 'Never\u0000 Gonna',
    author_name: 'Rick',
    provider_name: 'YouTube',
    html: '<iframe src="x">',
    thumbnail_url: 'https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg',
    thumbnail_width: 480,
    thumbnail_height: 360
  };
  const fake = http.createServer((req, res) => {
    const u = new URL(req.url, 'http://x');
    const asked = u.searchParams.get('url');
    calls.push(`${u.pathname} ${asked ?? ''}`);
    const json = (body) => {
      res.setHeader('Content-Type', 'application/json');
      res.end(JSON.stringify(body));
    };
    if (u.pathname === '/www.youtube.com/oembed') return json(yt);
    if (u.pathname === '/open.spotify.com/oembed') return json({ title: 'Song', thumbnail_url: 'https://evil.example/x.jpg', thumbnail_width: 300, thumbnail_height: 300 });
    if (u.pathname === '/soundcloud.com/oembed') {
      if (asked.endsWith('/big')) return json({ title: 'x'.repeat(100 * 1024) }); // past the cap: cut, so not JSON
      if (asked.endsWith('/junk')) return res.end('<html>not json');
      if (asked.endsWith('/moved')) {
        res.writeHead(302, { Location: `http://127.0.0.1:${fake.address().port}/www.youtube.com/oembed` });
        return res.end();
      }
      if (asked.endsWith('/notitle')) return json({ author_name: 'a' });
      if (asked.endsWith('/gone')) {
        res.statusCode = 404;
        return res.end();
      }
      if (asked.endsWith('/busy')) {
        res.statusCode = 503;
        return res.end();
      }
      if (asked.endsWith('/slow')) return setTimeout(() => json({ title: 'Slow' }), 500);
      return json({ title: 'T'.repeat(300), author_name: 'Artist', thumbnail_url: 'http://i1.sndcdn.com/a.jpg' });
    }
    // GIFs from any site (#709): Tenor's short link is a 301 to its page, whose og:image is the GIF; other sites' pages and files
    const moved = (to) => {
      res.writeHead(301, { Location: to });
      res.end();
    };
    const page = (head) => {
      res.setHeader('Content-Type', 'text/html; charset=utf-8');
      res.end(`<html><head>${head}</head>`);
    };
    if (u.pathname === '/tenor.com/r6CDmIVAKk2.gif') return moved('https://tenor.com/view/monkey-day-gif-15059456602677193618');
    if (u.pathname === '/tenor.com/elsewhere.gif') return moved(`http://127.0.0.1:${fake.address().port}/tenor.com/view/monkey-day-gif-15059456602677193618`);
    if (u.pathname === '/tenor.com/twohops.gif') return moved('/twohops2.gif');
    if (u.pathname === '/tenor.com/twohops2.gif') return moved('/view/monkey-day-gif-15059456602677193618');
    const tenorPage = (img) =>
      page(
        `<meta class="dynamic" property="og:title" content="Monkey Day GIF - Discover &amp; Share GIFs"><meta class="dynamic" property="og:image" content="${img}">` +
          '<meta class="dynamic" property="og:image:width" content="498"><meta class="dynamic" property="og:image:height" content="280">'
      );
    if (u.pathname === '/tenor.com/view/monkey-day-gif-15059456602677193618') return tenorPage('https://media1.tenor.com/m/0P3v_eD8K5IAAAAC/monkey-day.gif');
    if (u.pathname === '/tenor.com/view/local-gif-12345') return tenorPage('https://127.0.0.1/x.gif');
    if (u.pathname === '/imgur.com/clip')
      return page(
        '<meta content=\'https://gifs.example.com/clip.jpg\' property=\'og:image\'><meta name="twitter:player:stream" content="https://cdn.example.com/clip.mp4"><meta property="og:video:width" content="320">'
      );
    if (u.pathname === '/news.example.com/story.webm') return page('<meta property="og:video" content="https://cdn.example.com/story.mp4">'); // a real video: not a GIF
    if (u.pathname === '/example.com/notmedia.gif') return page('<meta property="og:image" content="https://example.com/page.html"><meta name="twitter:image" content="/still.png">');
    if (u.pathname === '/example.com/backtrack.gif') return page(`<meta ${'a'.repeat(60000)}>${'<meta '.repeat(500)}`); // a page made to make a parser backtrack
    if (u.pathname === '/example.com/page.gif') return page('<title>a .gif that is a page</title>'); // no GIF on it
    if (u.pathname === '/example.com/real.gif') {
      res.setHeader('Content-Type', 'image/gif');
      return res.end('GIF89a');
    }
    if (u.pathname === '/example.com/file.mp4') {
      res.setHeader('Content-Type', 'video/mp4');
      return res.end('mp4');
    }
    if (u.pathname === '/band.bandcamp.com/album/beacons') {
      return res.end(
        '<html><head><meta property="og:title" content="Beacons, by Cloud&amp;kicker &#39;&#x41;&quot;">\n<meta property="og:site_name" content="Cloudkicker">' +
          '<meta property="og:image" content="https://f4.bcbits.com/img/a1_5.jpg"></head>'
      );
    }
    res.statusCode = 404;
    res.end();
  });
  await new Promise((r) => fake.listen(0, '127.0.0.1', r));
  const w = await unstable_dev('worker.ts', {
    config: 'wrangler.toml',
    ip: '127.0.0.1',
    persist: false,
    logLevel: 'error',
    vars: { PREVIEW_API: `http://127.0.0.1:${fake.address().port}` },
    experimental: { disableExperimentalWarning: true }
  });
  try {
    const a = connect('previews', { port: w.port });
    await a.join('alice', 'pw');
    await a.next('welcome');
    const ask = async (url) => {
      a.send({ t: 'preview', url });
      return a.next('preview');
    };

    const got = await ask('https://www.youtube.com/watch?v=dQw4w9WgXcQ&t=10');
    assert.deepEqual(got, {
      t: 'preview',
      url: 'https://www.youtube.com/watch?v=dQw4w9WgXcQ&t=10',
      preview: { provider: 'youtube', title: 'Never  Gonna', author: 'Rick', thumb: 'https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg', w: 480, h: 360 }
    }); // no html, no provider_url
    assert.deepEqual(calls, ['/www.youtube.com/oembed https://www.youtube.com/watch?v=dQw4w9WgXcQ']); // built from the id
    assert.equal((await ask('https://youtu.be/dQw4w9WgXcQ')).preview.title, 'Never  Gonna'); // the same video: cached
    assert.equal(calls.length, 1);

    // refused without a fetch: not https, other hosts, look-alikes, a login or port, bad ids, junk
    for (const url of [
      'http://www.youtube.com/watch?v=dQw4w9WgXcQ',
      'https://u:p@www.youtube.com/watch?v=dQw4w9WgXcQ',
      'https://www.youtube.com:8443/watch?v=dQw4w9WgXcQ',
      'https://youtu.be/short',
      'https://www.youtube.com/watch?v=dQw4w9WgXcQ/../x',
      'https://127.0.0.1/',
      'https://[::1]/x.gif',
      'https://localhost/x.gif',
      'https://intranet/x.gif',
      'https://bank.example/reset?token=abc123', // not a GIF link: never fetched (a one-time link would be used up)
      'https://example.com/page',
      'https://www.youtube.com.evil.com/watch?v=dQw4w9WgXcQ',
      'https://open.spotify.com/track/../../oembed',
      'https://bandcamp.com/album/x',
      'https://a.b.bandcamp.com/album/x',
      'https://soundcloud.com/a/b/c/d',
      'https://soundcloud.com/a%2F..%2Fb',
      42,
      null,
      'x'.repeat(501)
    ]) {
      const r = await ask(url);
      assert.equal(r.error, 'No preview for that link.', String(url));
      assert.equal(r.preview, undefined);
    }
    assert.equal(calls.length, 1);

    const spotify = await ask('https://open.spotify.com/intl-de/track/4cOdK2wGLETKBW3PvgPWqT?si=abc');
    assert.deepEqual(spotify.preview, { provider: 'spotify', title: 'Song' }); // a thumbnail on another host is dropped, and its size
    assert.equal(calls.at(-1), '/open.spotify.com/oembed https://open.spotify.com/track/4cOdK2wGLETKBW3PvgPWqT');
    const sc = (await ask('https://soundcloud.com/Artist/Song/')).preview;
    assert.deepEqual(sc, { provider: 'soundcloud', title: 'T'.repeat(200), author: 'Artist' }); // capped; an http thumbnail dropped
    for (const bad of ['big', 'junk', 'notitle', 'gone']) assert.equal((await ask(`https://soundcloud.com/a/${bad}`)).error, 'No preview for that link.', bad);
    for (const bad of ['moved', 'busy']) assert.equal((await ask(`https://soundcloud.com/a/${bad}`)).error, 'No preview right now.', bad);
    assert.ok(!calls.includes('/www.youtube.com/oembed '), 'the redirect was not followed');
    let fetched = calls.length;
    assert.equal((await ask('https://soundcloud.com/a/gone')).error, 'No preview for that link.'); // the provider's no is cached too
    assert.equal(calls.length, fetched);
    assert.equal((await ask('https://soundcloud.com/a/busy')).error, 'No preview right now.'); // a 503 isn't: fetched again
    assert.equal(calls.length, fetched + 1);
    // five friends asking at once while it is fetched: one fetch
    fetched = calls.length;
    const friends = await Promise.all(
      [1, 2, 3, 4].map(async (i) => {
        const f = connect('previews', { port: w.port });
        await f.join(`f${i}`, 'pw');
        await f.next('welcome');
        return f;
      })
    );
    [a, ...friends].forEach((f) => f.send({ t: 'preview', url: 'https://soundcloud.com/a/slow' }));
    const slow = await Promise.all([a, ...friends].map((f) => f.next('preview')));
    assert.ok(
      slow.every((m) => m.preview?.title === 'Slow'),
      JSON.stringify(slow)
    );
    assert.equal(calls.length, fetched + 1);
    friends.forEach((f) => f.ws.close());
    const bc = (await ask('https://band.bandcamp.com/album/Beacons')).preview;
    assert.deepEqual(bc, { provider: 'bandcamp', title: 'Beacons, by Cloud&kicker \'A"', author: 'Cloudkicker', thumb: 'https://f4.bcbits.com/img/a1_5.jpg' });
    assert.equal(calls.at(-1), '/band.bandcamp.com/album/beacons ');

    // a GIF link (a GIF site, or a .gif .gifv .mp4 .webm path): its GIF. Tenor's short link: one redirect to its page, whose og:image is the GIF, with its size
    fetched = calls.length;
    const gif = await ask('https://tenor.com/r6CDmIVAKk2.gif');
    assert.deepEqual(gif.preview, { provider: 'gif', thumb: 'https://media1.tenor.com/m/0P3v_eD8K5IAAAAC/monkey-day.gif', w: 498, h: 280 });
    assert.deepEqual(calls.slice(fetched), ['/tenor.com/r6CDmIVAKk2.gif ', '/tenor.com/view/monkey-day-gif-15059456602677193618 ']);
    // a page's GIF-style clip (twitter:player:stream, attributes in either order), a .gif that is a GIF
    assert.deepEqual((await ask('https://imgur.com/clip#top')).preview, { provider: 'gif', thumb: 'https://cdn.example.com/clip.mp4', video: true, w: 320 });
    assert.deepEqual((await ask('https://example.com/real.gif')).preview, { provider: 'gif', thumb: 'https://example.com/real.gif' });
    // never a page, another file, a real video, a GIF on a private address, nor a second redirect or one to http
    fetched = calls.length;
    for (const bad of [
      'https://news.example.com/story.webm',
      'https://example.com/notmedia.gif',
      'https://example.com/page.gif',
      'https://example.com/file.mp4',
      'https://example.com/gone.gif',
      'https://tenor.com/view/local-gif-12345'
    ])
      assert.deepEqual(await ask(bad), { t: 'preview', url: bad, preview: null, error: 'No preview for that link.' }, bad);
    for (const bad of ['elsewhere', 'twohops']) assert.equal((await ask(`https://tenor.com/${bad}.gif`)).error, 'No preview for that link.', bad);
    assert.equal(calls.length - fetched, 9, calls.slice(fetched).join()); // each once: twohops's second hop isn't followed
    const started = Date.now();
    assert.equal((await ask('https://example.com/backtrack.gif')).error, 'No preview for that link.');
    assert.ok(Date.now() - started < 1000, `a page made to backtrack: ${Date.now() - started} ms (the room waits meanwhile)`);
    assert.ok(!calls.includes('/tenor.com/view/monkey-day-gif-15059456602677193618 ', fetched), 'nor is the hop to http');

    // rationed per address
    const n = calls.length;
    for (let i = 0; i < 25; i++) a.send({ t: 'preview', url: `https://youtu.be/${String(i).padStart(11, 'x')}` });
    const answers = [];
    for (let i = 0; i < 25; i++) answers.push(await a.next('preview'));
    assert.ok(
      answers.some((m) => m.error === 'Too many link previews this minute.'),
      'rationed'
    );
    assert.ok(calls.length - n < 20, `${calls.length - n} fetches`);
    a.ws.close();
  } finally {
    await w.stop();
    fake.close();
  }
});

test('profile pictures go to the room and later joiners, and go when their owner leaves; /busy counts people in voice', async () => {
  const pic = 'data:image/jpeg;base64,/9j/AA==';
  const busy = async () => (await (await fetch(`http://127.0.0.1:${worker.port}/busy`)).json()).inVoice;
  const until = async (ok) => {
    for (let i = 0; i < 50; i++) {
      if (await ok()) return;
      await sleep(100);
    }
    assert.fail('timed out');
  };
  const before = await busy(); // other tests' members may still be in voice

  const a = client('pics');
  await a.join('alice', 'pw');
  const wa = await a.next('welcome');
  assert.deepEqual(wa.pics, {});
  a.send({ t: 'avatar', pic: 'https://example.com/me.png' }); // not a JPEG data: URL: ignored
  a.send({ t: 'avatar', pic });
  assert.deepEqual(await a.next('avatar'), { t: 'avatar', id: wa.id, pic });

  const b = client('pics');
  await b.join('bob', 'pw');
  assert.deepEqual((await b.next('welcome')).pics, { [wa.id]: pic });

  a.send({ t: 'voice', joined: true });
  await until(async () => (await busy()) === before + 1);
  a.ws.close();
  await until(async () => (await busy()) === before);

  const c = client('pics');
  await c.join('carol', 'pw');
  assert.deepEqual((await c.next('welcome')).pics, {});
  b.ws.close();
  c.ws.close();
});

test('room emoji: admins add and remove them (one storage value, rationed), checked; joiners get them; :name: reacts only when the room has it', async () => {
  const PNG = 'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=';
  const a = client('emo');
  await a.join('alice', 'pw');
  assert.deepEqual((await a.next('welcome')).emoji, []);
  const b = client('emo');
  await b.join('bob', 'pw');
  await b.next('welcome');
  b.send({ t: 'emoji', do: 'add', name: 'bobface', pic: PNG });
  assert.match((await b.next('notice')).text, /Only room admins/);
  a.send({ t: 'emoji', do: 'add', name: 'evil', pic: 'data:image/svg+xml;base64,PHN2Zz4=' });
  assert.match(await noticeLike(a, /PNG or GIF/), /PNG or GIF/);
  a.send({ t: 'emoji', do: 'add', name: 'party', pic: PNG });
  assert.deepEqual((await b.next('emoji')).emoji, [{ name: 'party', pic: PNG }]);
  a.send({ t: 'chat', channel: 'general', text: 'hi :party:' });
  const hi = (await b.next('chat')).msg;
  b.send({ t: 'react', channel: 'general', id: hi.id, emoji: ':party:' });
  assert.deepEqual((await a.next('update')).msg.reactions, { ':party:': ['bob'] });
  b.send({ t: 'react', channel: 'general', id: hi.id, emoji: ':nope:' });
  assert.equal((await b.next('notice')).text, 'Unknown reaction.');
  for (let i = 0; i < 5; i++) a.send({ t: 'emoji', do: 'add', name: `e${i}`, pic: PNG }); // 5 tries per 10 s per address: 3 here already (bob's too)
  assert.match(await noticeLike(a, /Slow down/), /emoji changes/);
  const c = client('emo');
  await c.join('carol', 'pw');
  assert.deepEqual(
    (await c.next('welcome')).emoji.map((e) => e.name),
    ['party', 'e0', 'e1']
  );
  for (const x of [a, b, c]) x.ws.close();
});

test('direct messages reach only the two of them and are never stored; strangers and floods are refused', async () => {
  const [a, b, c] = [client('dms'), client('dms'), client('dms')];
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
  const d = client('dms');
  await d.join('dave', 'pw');
  const wd = await d.next('welcome');
  assert.deepEqual(
    wd.history.general.map((m) => m.text),
    ['public']
  );
  assert.doesNotMatch(JSON.stringify(wd), /psst/);
  for (let i = 0; i < 10; i++) a.send({ t: 'dm', to: wb.id, text: `m${i}` });
  assert.equal(await noticeLike(a, /Slow down/), 'Slow down: too many messages at once.');
  const seen = [];
  for (let i = 0; i < 9; i++) seen.push((await b.next('dm')).msg.text); // psst + 9 more fit in the 10 per 2 s
  assert.deepEqual(seen, ['m0', 'm1', 'm2', 'm3', 'm4', 'm5', 'm6', 'm7', 'm8']);
  c.send('ping');
  await c.next('pong');
  assert.equal(await Promise.race([c.next('dm'), sleep(300)]), undefined, 'carol saw no DM');
  [a, b, c, d].forEach((x) => x.ws.close());
});

test('a ring reaches only the one rung, from someone in voice; junk ignored; per pair and per address limits', async () => {
  const a = client('rings', { ip: '203.0.113.7' }),
    b = client('rings', { ip: '198.51.100.7' }),
    c = client('rings', { ip: '192.0.2.7' });
  await a.join('alice', 'pw');
  const wa = await a.next('welcome');
  await b.join('bob', 'pw');
  const wb = await b.next('welcome');
  await c.join('carol', 'pw');
  const wc = await c.next('welcome');
  const inVoice = async (x, id) => {
    while (!(await x.next('members')).members.find((m) => m.id === id)?.voice);
  };
  b.send({ t: 'ring', to: wa.id }); // bob isn't in voice
  assert.equal(await noticeLike(b, /voice/), 'Join a voice channel first, then ring them.');
  a.send({ t: 'voice', joined: true });
  await inVoice(b, wa.id);
  for (const junk of [{ t: 'ring' }, { t: 'ring', to: String(wb.id) }, { t: 'ring', to: wa.id }, { t: 'ring', to: { id: wb.id } }, { t: 'ring', to: 1.5 }]) a.send(junk);
  a.send({ t: 'ring', to: 999 });
  assert.match(await noticeLike(a, /room/), /aren't in the room/);
  a.send({ t: 'ring', to: wb.id });
  assert.deepEqual(await b.next('ring'), { t: 'ring', from: wa.id, channel: 'lounge' });
  a.send({ t: 'ring', to: wb.id }); // the same pair within 30 s
  assert.match(await noticeLike(a, /rang/), /wait 30 seconds/);
  const a2 = client('rings', { ip: '203.0.113.7' }); // alice again under a new member id (a rejoin): still the same pair
  await a2.join('alice2', 'pw');
  const wa2 = await a2.next('welcome');
  a2.send({ t: 'voice', joined: true });
  await inVoice(a2, wa2.id);
  a2.send({ t: 'ring', to: wb.id });
  assert.match(await noticeLike(a2, /rang/), /wait 30 seconds/);
  a.send({ t: 'ring', to: wc.id });
  assert.deepEqual(await c.next('ring'), { t: 'ring', from: wa.id, channel: 'lounge' });
  a.send({ t: 'ring', to: wc.id }); // the 5th this minute from alice's address
  await noticeLike(a, /rang/);
  a.send({ t: 'ring', to: wc.id });
  assert.equal(await noticeLike(a, /Slow down/), 'Slow down: too many rings this minute.');
  c.send({ t: 'voice', joined: true });
  await inVoice(a, wc.id);
  b.send({ t: 'voice', joined: true });
  await inVoice(b, wb.id);
  b.send({ t: 'ring', to: wc.id }); // carol is already in bob's channel: ignored
  b.send({ t: 'chat', channel: 'general', text: 'after' }); // relayed in order: a ring would have come first
  await c.next('chat');
  await a.next('chat');
  assert.ok(![a, b, c].some((x) => x.inbox.some((m) => m.t === 'ring')), 'only the one rung gets it, once');
  [a, a2, b, c].forEach((x) => x.ws.close());
});

test('rename: trimmed, unique (case aside), rate limited per address; the roster and a notice tell everyone', async () => {
  const a = client('names', { ip: '203.0.113.5' });
  await a.join('alice', 'pw');
  await a.next('welcome');
  const b = client('names', { ip: '198.51.100.9' });
  await b.join('bob', 'pw');
  await b.next('welcome');
  a.send({ t: 'rename', name: '   ' });
  assert.match(await noticeLike(a, /character/), /at least one character/);
  a.send({ t: 'rename', name: 'BOB' });
  assert.match(await noticeLike(a, /already/), /Someone here is already called BOB/);
  a.send({ t: 'rename', name: ' Alicia ' });
  let roster;
  do roster = (await b.next('members')).members;
  while (roster[0].name === 'alice');
  assert.deepEqual(
    roster.map((m) => m.name),
    ['Alicia', 'bob']
  );
  assert.equal(await noticeLike(b, /is now/), 'alice is now Alicia.');
  a.send({ t: 'rename', name: 'Al' });
  assert.match(await noticeLike(a, /Wait/), /Wait a few seconds/);
  b.send({ t: 'rename', name: 'Bobby' }); // another address: its own limit
  assert.equal(await noticeLike(a, /bob is now/), 'bob is now Bobby.');
  // the new name is in the socket's attachment: it survives the room sleeping, and a later joiner sees it
  const c = client('names', { ip: '203.0.113.5' }); // alice's address: a new socket shares her limit
  await c.join('carol', 'pw');
  await c.next('welcome');
  assert.deepEqual(
    (await c.next('members')).members.map((m) => m.name),
    ['Alicia', 'Bobby', 'carol']
  );
  c.send({ t: 'rename', name: 'Cee' });
  assert.match(await noticeLike(c, /Wait/), /Wait a few seconds/);
  a.ws.close();
  b.ws.close();
  c.ws.close();
});

test('profiles are checked, go to the room and later joiners, go when their owner leaves, one change per 2 s per address', async () => {
  const a = client('profiles');
  await a.join('alice', 'pw');
  const wa = await a.next('welcome');
  assert.deepEqual(wa.profiles, {});
  a.send({ t: 'profile', profile: 'teal' }); // not an object: ignored, and not counted against the rate
  a.send({ t: 'profile', profile: { color: 'teal', font: 'comic', about: ' bass\u0000 ', pronouns: 'x' } });
  const profile = { color: 'teal', about: 'bass' };
  assert.deepEqual(await a.next('profile'), { t: 'profile', id: wa.id, profile });

  const b = client('profiles');
  await b.join('bob', 'pw');
  const wb = await b.next('welcome');
  assert.deepEqual(wb.profiles, { [wa.id]: profile });
  b.send({ t: 'profile', profile: { color: 'gold' } }); // same address within 2 s, but bob's first: taken
  assert.deepEqual(await a.next('profile'), { t: 'profile', id: wb.id, profile: { color: 'gold' } });
  await b.next('profile');
  a.send({ t: 'profile', profile: { color: 'red' } }); // within 2 s of the last: dropped
  a.send({ t: 'chat', channel: 'general', text: 'after' });
  await b.next('chat');
  assert.equal(await Promise.race([b.next('profile'), sleep(300).then(() => 'none')]), 'none');

  a.ws.close();
  await b.next('members');
  const c = client('profiles');
  await c.join('carol', 'pw');
  assert.deepEqual((await c.next('welcome')).profiles, { [wb.id]: { color: 'gold' } }); // alice's went with her
  b.ws.close();
  c.ws.close();
});

test('typing is relayed to the others (one per member per 2 s, known channels only); search: every channel, newest first, escaped, rationed', async () => {
  const quiet = (c, t) => Promise.race([c.next(t).then(() => t), sleep(300).then(() => 'none')]);
  const a = client('finder', { ip: '203.0.113.50' });
  await a.join('alice', 'pw');
  const wa = await a.next('welcome');
  const b = client('finder', { ip: '203.0.113.51' });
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
    ['general', 'a_b'],
    ['general', 'axb']
  ]) {
    a.send({ t: 'chat', channel, text, image: 'data:image/jpeg;base64,/9j/' });
    await a.next('chat');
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
  assert.ok(found.results.every((r) => r.ts > 0 && !('image' in r)));
  b.send({ t: 'search', q: '0%' }); // % and _ are text, not LIKE wildcards
  assert.deepEqual(
    (await b.next('search')).results.map((r) => r.text),
    ['100% sure']
  );
  b.send({ t: 'search', q: 'a_b' });
  assert.deepEqual(
    (await b.next('search')).results.map((r) => r.text),
    ['a_b']
  );
  const answers = [];
  for (let i = 0; i < 8; i++) {
    b.send({ t: 'search', q: 'hello' });
    answers.push(await b.next('search'));
  }
  assert.match(answers.at(-1).error ?? '', /Slow down/); // 10 a minute per address
  assert.ok(answers.slice(0, 7).every((m) => m.results));
  b.send({ t: 'search', q: 'x' }); // too short: no answer (last: quiet() leaves a waiter)
  assert.equal(await quiet(b, 'search'), 'none');
  a.ws.close();
  b.ws.close();
});

test('chat search filters: from, in, has, before/after run in SQL inside the same rationed search; junk is no search', async () => {
  const quiet = (c, t) => Promise.race([c.next(t).then(() => t), sleep(300).then(() => 'none')]);
  const a = client('filtery', { ip: '203.0.113.60' });
  await a.join('alice', 'pw');
  await a.next('welcome');
  const b = client('filtery', { ip: '203.0.113.61' });
  await b.join('bob', 'pw');
  await b.next('welcome');
  for (const [c, channel, text] of [
    [a, 'general', 'plain one'],
    [b, 'random', 'see https://y.be/x'],
    [a, 'random', 'a [file:0123] 📎 song.wav'],
    [b, 'general', 'pic.PNG here']
  ]) {
    c.send({ t: 'chat', channel, text });
    await c.next('chat');
    await sleep(5);
  }
  let turn = 0; // 10 searches a minute per address: alternate
  const ask = async (m) => {
    const c = turn++ % 2 ? a : b;
    c.send({ t: 'search', q: '', ...m });
    return (await c.next('search')).results?.map((r) => r.text);
  };
  assert.deepEqual(await ask({ from: 'BOB' }), ['pic.PNG here', 'see https://y.be/x']);
  assert.deepEqual(await ask({ from: 'bob', in: 'RANDOM' }), ['see https://y.be/x']);
  assert.deepEqual(await ask({ has: 'link' }), ['see https://y.be/x']);
  assert.deepEqual(await ask({ has: 'file' }), ['a [file:0123] 📎 song.wav']);
  assert.deepEqual(await ask({ has: 'image' }), ['pic.PNG here']);
  assert.deepEqual(await ask({ has: 'riff' }), []);
  assert.deepEqual(await ask({ q: 'here', from: 'alice' }), []);
  assert.deepEqual(await ask({ q: '100%', from: 'alice' }), []);
  assert.equal((await ask({ after: 1 })).length, 4);
  assert.deepEqual(await ask({ before: 1 }), []);
  assert.deepEqual(await ask({ in: 'general', after: Date.now() - 60000, before: Date.now() + 60000 }), ['pic.PNG here', 'plain one']);
  a.send({ t: 'search', q: '', from: { x: 1 }, in: 5, has: 'x', before: 'now' }); // junk alone: no search, no ration
  assert.equal(await quiet(a, 'search'), 'none');
  a.ws.close();
  b.ws.close();
});

test('soundboard: MyInstants search through a fake (parsed, cached, rationed); anyone edits the board (rationed); plays reach the same voice channel only', async () => {
  const http = require('node:http');
  const calls = [];
  const page = (title, file) => `<div class="instant"><button class="small-button" onclick="play('/media/sounds/${file}', 'loader-1', 'x')"></button>
    <a href="/en/instant/x/" class="instant-link link-secondary">${title}</a></div>`;
  const fake = http.createServer((req, res) => {
    calls.push(`${req.url} ${/Mozilla/.test(req.headers['user-agent'])}`);
    if (req.url.includes('nothing')) {
      res.statusCode = 404;
      return res.end('no results');
    } // MyInstants' "no results"
    res.end(
      req.url.startsWith('/en/index/')
        ? page('VINE BOOM', 'vine-boom.mp3')
        : page('BRUH &amp; co', 'bruh.mp3') +
            page('Elsewhere', '../x.mp3') +
            `<div class="instant"><button onclick="play('https://evil.example/a.mp3', 'l', 'x')"></button><a class="instant-link">Evil</a></div>`
    );
  });
  await new Promise((r) => fake.listen(0, '127.0.0.1', r));
  const dev = await unstable_dev('worker.ts', {
    config: 'wrangler.toml',
    ip: '127.0.0.1',
    persist: false,
    logLevel: 'error',
    vars: { MYINSTANTS: `http://127.0.0.1:${fake.address().port}` },
    experimental: { disableExperimentalWarning: true }
  });
  const vine = { name: 'VINE BOOM', url: 'https://www.myinstants.com/media/sounds/vine-boom.mp3' };
  const bruh = { name: 'BRUH & co', url: 'https://www.myinstants.com/media/sounds/bruh.mp3' };
  try {
    const a = client('sb', { port: dev.port });
    await a.join('alice', 'pw');
    assert.deepEqual((await a.next('welcome')).board, []);
    a.send({ t: 'sounds', q: '' });
    assert.deepEqual(await a.next('sounds'), { t: 'sounds', q: '', results: [vine] }); // the top list
    a.send({ t: 'sounds', q: ' Bruh ' });
    assert.deepEqual(await a.next('sounds'), { t: 'sounds', q: 'bruh', results: [bruh] }); // only real sound paths, our URL
    a.send({ t: 'sounds', q: 'bruh' }); // cached
    await a.next('sounds');
    a.send({ t: 'sounds', q: 'nothing' });
    assert.deepEqual((await a.next('sounds')).results, []);
    assert.deepEqual(calls, ['/en/index/us/ true', '/en/search/?name=bruh true', '/en/search/?name=nothing true']);
    for (let i = 0; i < 10; i++) a.send({ t: 'sounds', q: `q${i}` });
    const answers = [];
    for (let i = 0; i < 10; i++) answers.push(await a.next('sounds'));
    assert.ok(
      answers.some((m) => /Slow down/.test(m.error ?? '')),
      'rationed per address'
    );

    const b = client('sb', { port: dev.port });
    await b.join('bob', 'pw');
    await b.next('welcome');
    a.send({ t: 'board', do: 'add', ...vine });
    assert.deepEqual((await b.next('board')).sounds, [vine]);
    a.send({ t: 'board', do: 'add', name: 'evil', url: 'https://evil.example/media/sounds/a.mp3' });
    assert.equal(await noticeLike(a, /MyInstants/), "That isn't a MyInstants sound.");
    a.send({ t: 'board', do: 'add', ...vine });
    assert.match(await noticeLike(a, /already/), /already on the board/);
    b.send({ t: 'board', do: 'add', ...bruh });
    assert.deepEqual((await b.next('board')).sounds, [vine, bruh]);
    b.send({ t: 'board', do: 'remove', ...vine }); // bob removes alice's sound: anyone may
    assert.deepEqual((await b.next('board')).sounds, [bruh]);
    a.send({ t: 'board', do: 'add', ...vine }); // the 6th change in 10 s from one address
    assert.match(await noticeLike(a, /Slow down/), /soundboard/);

    const c = client('sb', { port: dev.port }); // in the room, not in voice
    await c.join('carol', 'pw');
    assert.deepEqual((await c.next('welcome')).board, [bruh]);
    a.send({ t: 'voice', joined: true });
    b.send({ t: 'voice', joined: true });
    let roster;
    do roster = (await c.next('members')).members;
    while (roster.filter((m) => m.voice).length < 2);
    a.send({ t: 'sound', url: vine.url }); // not on the board (any more): ignored
    a.send({ t: 'sound', url: bruh.url, name: 'ignored: the board has the name' });
    const got = await b.next('sound');
    assert.deepEqual(got, { t: 'sound', from: got.from, ...bruh });
    assert.equal((await a.next('sound')).url, bruh.url); // the sender hears it too
    a.send({ t: 'sound', url: bruh.url });
    assert.equal(await noticeLike(a, /moment/), 'Wait a moment between sounds.');
    c.send({ t: 'sound', url: bruh.url }); // not in voice: ignored
    assert.equal(await Promise.race([c.next('sound'), sleep(500).then(() => null)]), null); // and carol hears nothing
    a.ws.close();
    b.ws.close();
    c.ws.close();
  } finally {
    await dev.stop();
    fake.close();
  }
});

test('voice channels: join one (older apps: the first), admins add/delete (members move out), /busy counts every channel', async () => {
  const busy = async () => (await (await fetch(`http://127.0.0.1:${worker.port}/busy`)).json()).inVoice;
  const until = async (ok) => {
    for (let i = 0; i < 50; i++) {
      if (await ok()) return;
      await sleep(100);
    }
    assert.fail('timed out');
  };
  const before = await busy();
  const a = client('vc');
  await a.join('alice', 'pw');
  const wa = await a.next('welcome');
  assert.deepEqual(wa.voiceChannels, ['lounge']);
  const b = client('vc');
  await b.join('bob', 'pw');
  const wb = await b.next('welcome');
  const voiceOf = async (id, want) => {
    let r;
    do r = (await a.next('members')).members;
    while (r.find((m) => m.id === id)?.voice !== want);
  };

  b.send({ t: 'admin', do: 'newvoice', name: 'mine' });
  assert.equal((await b.next('notice')).text, 'Only room admins can do that.');
  a.send({ t: 'admin', do: 'newvoice', name: 'Jam Room' });
  assert.deepEqual((await b.next('voiceChannels')).voiceChannels, ['lounge', 'jam-room']);
  a.send({ t: 'voice', joined: true }); // an older app: the first channel
  await voiceOf(wa.id, 'lounge');
  b.send({ t: 'voice', joined: true, channel: 'nope' }); // no such channel: ignored
  b.send({ t: 'voice', joined: true, channel: 'jam-room' });
  await voiceOf(wb.id, 'jam-room');
  await until(async () => (await busy()) === before + 2); // both, in different channels

  a.send({ t: 'admin', do: 'deletevoice', name: 'jam-room' });
  assert.deepEqual((await b.next('voiceChannels')).voiceChannels, ['lounge']);
  await voiceOf(wb.id, false);
  await until(async () => (await busy()) === before + 1);
  a.send({ t: 'admin', do: 'deletevoice', name: 'lounge' });
  assert.equal(await noticeLike(a, /at least one/), 'A room needs at least one voice channel.');
  a.send({ t: 'admin', do: 'newvoice', name: 'late' });
  await b.next('voiceChannels');

  a.ws.close();
  b.ws.close();
  const c = client('vc');
  await c.join('carol', 'pw');
  assert.deepEqual((await c.next('welcome')).voiceChannels, ['lounge', 'late']); // kept in storage
  c.ws.close();
  await until(async () => (await busy()) === before);
});

test('jam room: the timeline doc, upload tickets (size, room full, rate), upload + download with the member key, permissions, the record lock, delete frees the audio', async () => {
  const http = (p, init) => fetch(`http://127.0.0.1:${worker.port}/room/jamr${p}`, init);
  const a = client('jamr');
  await a.join('alice', 'pw'); // made the room: its admin
  const wa = await a.next('welcome');
  assert.deepEqual(wa.jams, []);
  assert.match(wa.jamKey, /^[\w-]{36}$/);
  const b = client('jamr');
  await b.join('bob', 'pw');
  const wb = await b.next('welcome');
  // the next message of a type that passes ok (each change sends the song and the list to everyone, the changer too)
  const until = async (c, t, ok) => {
    let m;
    do m = await c.next(t);
    while (!ok(m));
    return m;
  };

  b.send({ t: 'jam', do: 'new', name: 'Blues', bpm: 90, beats: 3 });
  const made = await a.next('jamSong');
  assert.deepEqual([made.song.name, made.song.bpm, made.song.beats, made.song.by, made.from, made.created], ['Blues', 90, 3, 'bob', wb.id, true]);
  const s = made.song.id;
  assert.deepEqual(
    (await a.next('jams')).jams.map((j) => [j.name, j.trackCount]),
    [['Blues', 0]]
  );
  b.send({ t: 'jam', do: 'addtrack', song: s, name: 'Guitar' });
  const gtr = (await until(a, 'jamSong', (m) => m.song.tracks?.length)).song.tracks[0];
  assert.deepEqual([gtr.name, gtr.by, gtr.clips], ['Guitar', 'bob', []]);

  // a ticket: refused past 50 MB, past the room's cap (3 MB in this test); else a one-time ticket for that size
  const place = { start: 48000, in: 128, length: 96000 };
  const ticket = async (c, size, more = {}, req = 1) => {
    c.send({ t: 'jam', do: 'upload', song: s, ext: 'flac', size, ...place, req, ...more });
    return c.next('jamTicket');
  };
  assert.deepEqual(await ticket(b, 51 * 2 ** 20, {}, 7), { t: 'jamTicket', req: 7, error: 'A file can be up to 50 MB.' });
  assert.match((await ticket(b, 4 * 2 ** 20)).error, /room is full \(3 MB/);

  // bob records into his track: the lock is his (the roster's rec), alice can change nothing meanwhile
  b.send({ t: 'jam', do: 'lock', song: s });
  const locked = await until(a, 'members', (m) => m.members.some((x) => x.rec));
  assert.deepEqual(
    locked.members.map((x) => [x.name, x.rec]),
    [
      ['alice', undefined],
      ['bob', s]
    ]
  );
  a.send({ t: 'jam', do: 'edit', song: s, bpm: 100 });
  assert.match(await noticeLike(a, /recording/), /bob is recording/);
  a.send({ t: 'jam', do: 'lock', song: s });
  assert.match(await noticeLike(a, /recording/), /bob is recording/);
  assert.match((await ticket(a, 10)).error, /bob is recording/);
  const lanes = [0, 1].map((k) => ({ start: 48000, in: 128 + k * 96000, length: 96000 }));
  const big = audio(new Uint8Array(1.5 * 2 ** 20).map((_, i) => (i * 7) & 255)); // two 1 MB rows
  const { ticket: t1 } = await ticket(b, big.length, { track: gtr.id, lanes });
  b.send({ t: 'jam', do: 'unlock' });
  await until(a, 'members', (m) => !m.members.some((x) => x.rec));
  // a refusal answers before the body is read: a big body then sometimes loses wrangler dev's connection (a 500), so a small one
  assert.equal((await http(`/jam/${t1}x`, { method: 'POST', body: new Uint8Array(10) })).status, 403);
  const up = await http(`/jam/${t1}`, { method: 'POST', body: big });
  assert.equal(up.status, 200);
  assert.equal(up.headers.get('access-control-allow-origin'), '*');
  const { blob } = await up.json();
  assert.deepEqual(await (await http(`/jam/${t1}`, { method: 'POST', body: new Uint8Array(10) })).json(), { blob }); // one use: a retry gets its blob (#1078)
  const song = (await until(a, 'jamSong', (m) => m.song.tracks?.[0]?.clips.length)).song;
  const clip = song.tracks[0].clips[0];
  assert.deepEqual([clip.blob, clip.by, clip.ext, clip.size, clip.lane, clip.in, clip.lanes.length], [blob, 'bob', 'flac', big.length, 1, 128 + 96000, 2]);
  await until(a, 'jams', (m) => m.jams[0]?.trackCount === 1);

  const get = (id, key) => http(`/jam/blob/${id}${key === undefined ? '' : `?key=${key}`}`);
  assert.equal((await get(blob)).status, 403);
  assert.equal((await get(blob, 'wrong')).status, 403);
  const down = await get(blob, wa.jamKey);
  assert.equal(down.status, 200);
  assert.deepEqual([down.headers.get('cache-control'), down.headers.get('etag')], ['public, max-age=31536000, immutable', `"${blob}"`]);
  assert.deepEqual(new Uint8Array(await down.arrayBuffer()), big);

  const { ticket: t2 } = await ticket(a, 1000, { name: 'Drums', ext: 'wav' }); // a short body is refused, and spends its ticket
  assert.equal((await http(`/jam/${t2}`, { method: 'POST', body: new Uint8Array(10) })).status, 400);
  const { ticket: t4 } = await ticket(a, 1000, { name: 'Drums', ext: 'wav' }); // a longer body: 413, and its ticket is spent
  assert.equal((await http(`/jam/${t4}`, { method: 'POST', body: new Uint8Array(1001) })).status, 413);
  assert.equal((await http(`/jam/${t4}`, { method: 'POST', body: new Uint8Array(1000) })).status, 403);
  // a .flac that is something else (an executable): refused and not stored, so pf-host never decodes it
  const { ticket: t5 } = await ticket(a, 1000, { name: 'Exe' });
  const mz = new Uint8Array(1000).fill(1);
  mz.set([0x4d, 0x5a]); // MZ
  const refused = await http(`/jam/${t5}`, { method: 'POST', body: mz });
  assert.deepEqual([refused.status, (await refused.json()).error], [415, "That file isn't flac audio."]);
  const { ticket: t3 } = await ticket(a, 2 ** 20, { name: 'Drums', ext: 'wav' }); // an imported file: a new track
  assert.equal((await http(`/jam/${t3}`, { method: 'POST', body: audio(new Uint8Array(2 ** 20), 'wav') })).status, 200);
  const drums = (await until(a, 'jamSong', (m) => m.song.tracks?.length === 2)).song.tracks[1];
  assert.deepEqual([drums.name, drums.by, drums.clips[0].ext], ['Drums', 'alice', 'wav']);
  assert.match((await ticket(a, 2 ** 20)).error, /room is full/); // 2.5 MB of 3 used

  // anyone mixes and moves; deletes: whoever recorded it or an admin
  a.send({ t: 'jam', do: 'track', song: s, track: gtr.id, gain: 0.8, pan: -0.5, stereo: false, mute: true });
  const t = (await until(b, 'jamSong', (m) => m.song.tracks?.[0]?.mute)).song.tracks[0];
  assert.deepEqual([t.gain, t.pan, t.stereo, t.mute], [0.8, -0.5, false, true]);
  a.send({ t: 'jam', do: 'clip', song: s, track: gtr.id, clip: clip.id, lane: 0 });
  assert.equal((await until(b, 'jamSong', (m) => m.song.tracks?.[0]?.clips[0]?.lane === 0)).song.tracks[0].clips[0].in, 128);
  b.send({ t: 'jam', do: 'deltrack', song: s, track: drums.id }); // alice's file
  assert.match(await noticeLike(b, /admin/), /Only an admin/);
  b.send({ t: 'jam', do: 'delclip', song: s, track: gtr.id, clip: clip.id }); // his own take: gone, and its rows with it
  await until(a, 'jamSong', (m) => m.song.tracks?.[0]?.clips.length === 0);
  assert.equal((await get(blob, wa.jamKey)).status, 404);
  assert.ok((await ticket(a, 2 ** 20)).ticket, 'the freed space is free again');

  // a lock goes with its recorder's connection
  b.send({ t: 'jam', do: 'lock', song: s });
  await until(a, 'members', (m) => m.members.some((x) => x.rec));
  b.ws.close();
  await until(a, 'members', (m) => !m.members.some((x) => x.rec) && m.members.length === 1);
  a.send({ t: 'jam', do: 'edit', song: s, name: 'Blues in E' });
  assert.equal((await until(a, 'jamSong', (m) => m.song.name === 'Blues in E')).song.bpm, 90);

  // a later member gets the list in welcome, and the song on open
  const c = client('jamr');
  await c.join('carol', 'pw');
  const wc = await c.next('welcome');
  assert.deepEqual(
    wc.jams.map((j) => [j.name, j.bpm, j.beats, j.by, j.trackCount]),
    [['Blues in E', 90, 3, 'bob', 2]]
  );
  c.send({ t: 'jam', do: 'open', song: s });
  const kept = (await c.next('jamSong')).song.tracks[1].clips[0];
  assert.equal((await get(kept.blob, wc.jamKey)).status, 200);
  c.send({ t: 'jam', do: 'delsong', song: s });
  assert.match(await noticeLike(c, /made the song/), /Only whoever made the song/);
  a.send({ t: 'jam', do: 'delsong', song: s }); // an admin
  assert.deepEqual((await until(c, 'jamSong', (m) => m.song.deleted)).song, { id: s, deleted: true });
  await until(c, 'jams', (m) => !m.jams.length);
  assert.equal((await get(kept.blob, wc.jamKey)).status, 404); // its audio went with it
  c.ws.close();
  assert.equal((await get(kept.blob, wc.jamKey)).status, 403); // a key is good only while its member is here

  // uploads: 4 open tickets per member, 10 tickets a minute per address
  const d = client('jamr', { ip: '198.51.100.9' });
  await d.join('dan', 'pw');
  await d.next('welcome');
  d.send({ t: 'jam', do: 'new', name: 'Rationed' });
  const s2 = (await d.next('jamSong')).song.id;
  const answers = [];
  for (let i = 0; i < 11; i++) {
    d.send({ t: 'jam', do: 'upload', song: s2, ext: 'flac', size: 10, start: 0, length: 10, req: i });
    answers.push(await d.next('jamTicket'));
  }
  assert.ok(answers.slice(0, 4).every((m) => m.ticket));
  assert.deepEqual(
    answers.slice(4, 10).map((m) => m.error),
    Array(6).fill('You have 4 uploads going: wait for one to finish.')
  );
  assert.match(answers[10].error, /too many uploads/);
  a.ws.close();
  d.ws.close();
});

test("jam track locks: two record at once, each on their own track; the other's takes there, the tempo and the song wait; mixes and other tracks don't", { timeout: 30000 }, async () => {
  const until = async (c, t, ok) => {
    let m;
    do m = await c.next(t);
    while (!ok(m));
    return m;
  };
  const a = client('jamlocks');
  await a.join('alice', 'pw'); // made the room: its admin (refused all the same)
  await a.next('welcome');
  const b = client('jamlocks', { ip: '198.51.100.50' }); // its own jam edit ration: the order checks add edits
  await b.join('bob', 'pw');
  await b.next('welcome');
  a.send({ t: 'jam', do: 'new', name: 'Duet' });
  const s = (await until(b, 'jamSong', (m) => m.song.name === 'Duet')).song.id;
  b.send({ t: 'jam', do: 'addtrack', song: s, name: 'Guitar' });
  a.send({ t: 'jam', do: 'addtrack', song: s, name: 'Drums' });
  const tracks = (await until(b, 'jamSong', (m) => m.song.tracks?.length === 2)).song.tracks; // added at once from two sockets: either may land first
  const gtr = tracks.find((t) => t.name === 'Guitar'),
    drums = tracks.find((t) => t.name === 'Drums');
  b.send({ t: 'jam', do: 'lock', song: s, tracks: [gtr.id], takes: 1 });
  a.send({ t: 'jam', do: 'lock', song: s, tracks: [drums.id], takes: 2 });
  const both = await until(a, 'members', (m) => m.members.filter((x) => x.rec).length === 2);
  assert.deepEqual(
    both.members.map((x) => [x.name, x.rec, x.recTracks]),
    [
      ['alice', s, [drums.id]],
      ['bob', s, [gtr.id]]
    ]
  );
  a.send({ t: 'jam', do: 'deltrack', song: s, track: gtr.id });
  assert.match(await noticeLike(a, /recording/), /bob is recording on “Guitar”/);
  b.send({ t: 'jam', do: 'upload', song: s, track: drums.id, ext: 'wav', size: 10, start: 0, in: 0, length: 10, req: 1 });
  assert.match((await b.next('jamTicket')).error, /alice is recording on “Drums”/);
  b.send({ t: 'jam', do: 'edit', song: s, bpm: 100 });
  assert.match(await noticeLike(b, /recording/), /alice is recording: the tempo/);
  b.send({ t: 'jam', do: 'lock', song: s, tracks: [drums.id] });
  assert.match(await noticeLike(b, /recording/), /alice is recording on that track/);
  a.send({ t: 'jam', do: 'lock', song: s }); // an older app's lock: the song is busy
  assert.match(await noticeLike(a, /recording/), /bob is recording/);
  // open: her mix on his track, a new track, an upload onto her own track
  a.send({ t: 'jam', do: 'track', song: s, track: gtr.id, pan: 0.3 });
  await until(b, 'jamSong', (m) => m.song.tracks?.find((t) => t.id === gtr.id)?.pan === 0.3); // either track may be first
  b.send({ t: 'jam', do: 'addtrack', song: s, name: 'Keys' });
  const keys = (await until(a, 'jamSong', (m) => m.song.tracks?.length === 3)).song.tracks[2];
  // the track order: anyone, mid-take too (locks go by id); exactly the song's track ids, else refused
  for (const tracks of [[drums.id, gtr.id], [keys.id, keys.id, gtr.id], [keys.id, gtr.id, drums.id, 99], 'junk']) {
    b.send({ t: 'jam', do: 'order', song: s, tracks });
    assert.match(await noticeLike(b, /changed meanwhile/), /try again/, JSON.stringify(tracks));
  }
  b.send({ t: 'jam', do: 'order', song: s, tracks: [keys.id, drums.id, gtr.id] });
  const moved = (await until(a, 'jamSong', (m) => m.song.tracks?.[0]?.id === keys.id)).song;
  assert.deepEqual(
    moved.tracks.map((x) => x.name),
    ['Keys', 'Drums', 'Guitar']
  );
  assert.equal(moved.tracks[2].pan, 0.3, 'a track keeps its mix');
  b.send({ t: 'jam', do: 'upload', song: s, track: gtr.id, ext: 'wav', size: 10, start: 0, in: 0, length: 10, req: 2 });
  assert.ok((await b.next('jamTicket')).ticket);
  a.send({ t: 'jam', do: 'unlock' });
  b.send({ t: 'jam', do: 'unlock' });
  await until(a, 'members', (m) => !m.members.some((x) => x.rec));
  b.send({ t: 'jam', do: 'edit', song: s, bpm: 100 });
  assert.equal((await until(a, 'jamSong', (m) => m.song.bpm === 100)).song.bpm, 100);
  a.ws.close();
  b.ws.close();
});

test(
  "riffs: a ticket, the bytes post the chat message, download with the key; kept by a join's orphan cleanup; counted in the caps; a delete and the trim free the audio",
  { timeout: 60000 },
  async () => {
    const http = (p, init) => fetch(`http://127.0.0.1:${worker.port}/room/riffs${p}`, init);
    const until = async (c, t, ok) => {
      let m;
      do m = await c.next(t);
      while (!ok(m));
      return m;
    };
    const a = client('riffs', { ip: '198.51.100.40' });
    await a.join('alice', 'pw');
    const wa = await a.next('welcome');
    const bytes = audio(
      new Uint8Array(1.5 * 2 ** 20).map((_, i) => (i * 11) & 255),
      'mp3'
    ); // two 1 MB rows, half the room's 3 MB
    const ask = (size, req, more = {}) => {
      a.send({ t: 'jam', do: 'riff', req, channel: 'general', size, length: 42.04, peaks: [0.5, 9, -1], ...more });
      return until(a, 'jamTicket', (m) => m.req === req);
    };
    assert.equal((await ask(3 * 2 ** 20, 1)).error, 'A riff can be up to 2 MB.');
    assert.equal((await ask(10, 2, { channel: 'nope' })).error, 'That channel is gone.');
    const { ticket } = await ask(bytes.length, 3);
    const up = await http(`/jam/${ticket}`, { method: 'POST', body: bytes });
    assert.equal(up.status, 200);
    const { blob } = await up.json();
    const { msg } = await a.next('chat');
    assert.deepEqual([msg.text, msg.name, msg.riff], ['🎸 Riff (0:42)', 'alice', { blob, ext: 'mp3', size: bytes.length, length: 42, peaks: [0.5, 1, 0] }]);
    const get = (key = wa.jamKey) => http(`/jam/blob/${blob}?key=${key}`);
    assert.deepEqual(new Uint8Array(await (await get()).arrayBuffer()), bytes);

    // Range: a media element streams and seeks with 206s, across the 1 MB row boundary too
    const ranged = (r) => http(`/jam/blob/${blob}?key=${wa.jamKey}`, { headers: { Range: r } });
    const whole = await get();
    assert.deepEqual([whole.status, whole.headers.get('Accept-Ranges')], [200, 'bytes']);
    const edge = 2 ** 20;
    for (const [r, from, to] of [['bytes=0-9', 0, 9], [`bytes=${edge - 5}-${edge + 4}`, edge - 5, edge + 4], [`bytes=${edge + 7}-`, edge + 7, bytes.length - 1], ['bytes=-100', bytes.length - 100, bytes.length - 1]]) {
      const res = await ranged(r);
      assert.equal(res.status, 206, r);
      assert.equal(res.headers.get('Content-Range'), `bytes ${from}-${to}/${bytes.length}`, r);
      assert.deepEqual(new Uint8Array(await res.arrayBuffer()), bytes.subarray(from, to + 1), r);
    }
    assert.equal((await ranged(`bytes=${bytes.length + 5}-`)).status, 416);

    // a join deletes audio rows no song lists: a riff's are listed by its message, so they stay
    const b = client('riffs', { ip: '198.51.100.41' });
    await b.join('bob', 'pw');
    const wb = await b.next('welcome');
    assert.deepEqual(
      wb.history.general.map((m) => m.riff?.blob),
      [blob]
    );
    assert.equal((await get(wb.jamKey)).status, 200, "the join's orphan cleanup kept the riff's audio");

    // the riff counts in the room's 3 MB: for a take and for another riff
    a.send({ t: 'jam', do: 'new', name: 'Full' });
    const s = (await until(a, 'jamSong', (m) => m.song.name === 'Full')).song.id;
    a.send({ t: 'jam', do: 'upload', song: s, ext: 'flac', size: 2 * 2 ** 20, start: 0, length: 10, req: 4 });
    assert.match((await until(a, 'jamTicket', (m) => m.req === 4)).error, /room is full/);
    const full = (await ask(2 * 2 ** 20, 5)).error;
    assert.match(full, /room is full/);
    assert.doesNotMatch(full, /Google Drive/, 'riffs never go to the Drive');

    // only its sender (or an admin) deletes it; that frees the audio and the room
    b.send({ t: 'delete', channel: 'general', id: msg.id });
    assert.match(await noticeLike(b, /own messages/), /only delete your own/);
    a.send({ t: 'delete', channel: 'general', id: msg.id });
    assert.equal((await until(b, 'update', (m) => m.msg.id === msg.id)).msg.deleted, true);
    assert.equal((await get()).status, 404);
    a.send({ t: 'jam', do: 'upload', song: s, ext: 'flac', size: 2 * 2 ** 20, start: 0, length: 10, req: 6 });
    assert.ok((await until(a, 'jamTicket', (m) => m.req === 6)).ticket, 'the freed space is free again');

    // the history trim (each 50th message; CHAT_KEEP 5 here) frees a trimmed riff's audio
    const { ticket: t2 } = await ask(1000, 7);
    assert.equal((await http(`/jam/${t2}`, { method: 'POST', body: audio(new Uint8Array(1000), 'mp3') })).status, 200);
    const m2 = (await until(a, 'chat', (m) => m.msg.riff)).msg;
    const blob2 = m2.riff.blob;
    assert.equal((await http(`/jam/blob/${blob2}?key=${wa.jamKey}`)).status, 200);
    // a member can't post a riff itself: chat drops the field (else it could point at anyone's audio)
    a.send({ t: 'chat', channel: 'general', text: 'fake', riff: { blob: blob2, ext: 'mp3', length: 1, peaks: [] } });
    assert.equal((await until(a, 'chat', (m) => m.msg.text === 'fake')).msg.riff, undefined);
    // a pinned riff outlives the trim, and so does its audio
    const { ticket: t3 } = await ask(1000, 8);
    assert.equal((await http(`/jam/${t3}`, { method: 'POST', body: audio(new Uint8Array(1000), 'mp3') })).status, 200);
    const m3 = (await until(a, 'chat', (m) => m.msg.riff && m.msg.id > m2.id)).msg;
    a.send({ t: 'pin', channel: 'general', id: m3.id, pinned: true });
    assert.equal((await until(a, 'update', (m) => m.msg.id === m3.id)).msg.pinned, true);
    const senders = [b, ...[42, 43, 44, 45, 46].map((k) => client('riffs', { ip: `198.51.100.${k}` }))]; // 10 messages per 2 s per address
    for (const [i, c] of senders.slice(1).entries()) {
      await c.join(`p${i}`, 'pw');
      await c.next('welcome');
    }
    for (let n = m2.id + 1, i = 0; n % 50 !== 1; n++, i++) senders[Math.floor(i / 10)].send({ t: 'chat', channel: 'general', text: `m${n}` });
    await until(a, 'chat', (m) => m.msg.id % 50 === 0);
    assert.equal((await http(`/jam/blob/${blob2}?key=${wa.jamKey}`)).status, 404, 'trimmed with its message');
    assert.equal((await http(`/jam/blob/${m3.riff.blob}?key=${wa.jamKey}`)).status, 200, 'a pinned riff keeps its audio');
    for (const c of [a, ...senders]) c.ws.close();
  }
);

test(
  'chat files (#642): stored in the room, downloaded with the sender gone; refused over 25 MB (peer to peer); a full room drops its oldest unpinned files; a delete frees them; the account-wide cap; 30 days (CHAT_FILE_MS) unless pinned',
  { timeout: 60000 },
  async () => {
    const MB = 2 ** 20;
    const w = await unstable_dev('worker.ts', {
      config: 'wrangler.toml',
      ip: '127.0.0.1',
      persist: false,
      logLevel: 'error',
      vars: { JAM_ROOM_MAX: String(3 * MB), JAM_ACCOUNT_MAX: String(5 * MB), CHAT_FILE_MS: '4000' }, // the "30 days": 4 s here
      experimental: { disableExperimentalWarning: true }
    });
    const until = async (c, t, ok) => {
      let m;
      do m = await c.next(t);
      while (!ok(m));
      return m;
    };
    const http = (room, p, init) => fetch(`http://127.0.0.1:${w.port}/room/${room}${p}`, init);
    const member = async (room, name, ip) => {
      const c = client(room, { port: w.port, ip });
      await c.join(name, 'pw');
      return [c, await c.next('welcome')];
    };
    const bytes = (size) => new Uint8Array(size).map((_, i) => (i * 13) & 255); // any bytes: no audio check
    const GIF = 'data:image/gif;base64,R0lGODlhAQABAIAAAP///wAAACH5BAEAAAAALAAAAAABAAEAAAICRAEAOw==';
    let r = 0;
    const ask = (c, size, more = {}) => {
      const req = ++r;
      c.send({ t: 'jam', do: 'file', req, channel: 'general', size, text: `📎 f${req}.pdf (1 MB)\n[file:0123456789abcd${req}]`, ...more });
      return until(c, 'jamTicket', (m) => m.req === req);
    };
    const share = async (c, room, size, more) => {
      const { ticket, error } = await ask(c, size, more);
      assert.ok(ticket, error);
      const res = await http(room, `/jam/${ticket}`, { method: 'POST', body: bytes(size) });
      assert.equal(res.status, 200);
      const { blob } = await res.json();
      return (await until(c, 'chat', (m) => m.msg.file?.blob === blob)).msg;
    };
    try {
      const [a, wa] = await member('cf', 'alice', '198.51.100.150');
      const [b, wb] = await member('cf', 'bob', '198.51.100.151');
      assert.equal(wa.fileMax, 25 * MB, 'the welcome says files are stored here (host.ts: none, parity.test.js)');
      // refusals: the app then sends the file peer to peer
      assert.equal((await ask(a, 25 * MB + 1)).error, 'Files up to 25 MB are kept in the room.');
      assert.equal((await ask(a, 10, { text: 'hello' })).error, "That isn't a file.");
      assert.equal((await http('cf', '/jam/some-ticket', { method: 'OPTIONS' })).status, 204, "the upload's progress needs a preflight");

      // alice shares 1.5 MB (with its preview) and leaves; bob downloads it from the room, byte for byte
      const f1 = await share(a, 'cf', 1.5 * MB, { image: GIF, w: 1, h: 1 });
      assert.deepEqual([f1.name, f1.text, f1.image, f1.file.size, f1.byKey], ['alice', `📎 f3.pdf (1 MB)\n[file:0123456789abcd3]`, GIF, 1.5 * MB, undefined]);
      a.ws.close();
      await until(b, 'members', (m) => !m.members.some((x) => x.name === 'alice'));
      const got = await http('cf', `/jam/blob/${f1.file.blob}?key=${wb.jamKey}`);
      assert.deepEqual(new Uint8Array(await got.arrayBuffer()), bytes(1.5 * MB));
      // a member can't post a file itself
      b.send({ t: 'chat', channel: 'general', text: 'fake', file: f1.file });
      assert.equal((await until(b, 'chat', (m) => m.msg.text === 'fake')).msg.file, undefined);

      // the room's 3 MB: bob's pinned 1 MB stays; his 1.5 MB more drops the oldest unpinned (alice's), whose message stays
      const f2 = await share(b, 'cf', MB);
      b.send({ t: 'pin', channel: 'general', id: f2.id, pinned: true });
      await until(b, 'update', (m) => m.msg.id === f2.id && m.msg.pinned);
      const ask3 = await ask(b, 1.5 * MB);
      assert.ok(ask3.ticket, 'a ticket: dropping would make room');
      assert.equal((await http('cf', `/jam/blob/${f1.file.blob}?key=${wb.jamKey}`)).status, 200, 'nothing goes until the bytes land');
      const up3 = await http('cf', `/jam/${ask3.ticket}`, { method: 'POST', body: bytes(1.5 * MB) });
      assert.equal(up3.status, 200);
      const { blob: blob3 } = await up3.json();
      const f3 = (await until(b, 'chat', (m) => m.msg.file?.blob === blob3)).msg;
      const dropped = (await until(b, 'update', (m) => m.msg.id === f1.id)).msg;
      assert.deepEqual([dropped.text, dropped.file, dropped.deleted], [f1.text, undefined, undefined]);
      assert.equal((await http('cf', `/jam/blob/${f1.file.blob}?key=${wb.jamKey}`)).status, 404);
      // nothing goes when even every unpinned file wouldn't make room
      assert.match((await ask(b, 3 * MB)).error, /^The room is full/);
      assert.equal((await http('cf', `/jam/blob/${f3.file.blob}?key=${wb.jamKey}`)).status, 200);

      // deleting the message frees its storage: 2 MB fits beside the pinned 1 MB again
      b.send({ t: 'delete', channel: 'general', id: f3.id });
      await until(b, 'update', (m) => m.msg.id === f3.id && m.msg.deleted);
      assert.equal((await http('cf', `/jam/blob/${f3.file.blob}?key=${wb.jamKey}`)).status, 404);
      assert.ok((await ask(b, 2 * MB)).ticket, 'the freed space is free again'); // held (unused) in the account's ledger

      // the account-wide cap (5 MB here): this room's 1 MB and the open 2 MB ticket leave another room 2 MB
      const [c] = await member('cf2', 'carol', '198.51.100.152');
      assert.match((await ask(c, 2.5 * MB)).error, /server is full/);
      assert.ok((await ask(c, 1.5 * MB)).ticket);

      // 30 days (4 s here) after it was shared, a file's stored copy goes at the next join, unless pinned
      const [d] = await member('cf-old', 'dan', '198.51.100.153');
      const g1 = await share(d, 'cf-old', 1000);
      const g2 = await share(d, 'cf-old', 1000);
      d.send({ t: 'pin', channel: 'general', id: g2.id, pinned: true });
      await until(d, 'update', (m) => m.msg.id === g2.id && m.msg.pinned);
      await sleep(4200);
      const [e, we] = await member('cf-old', 'eve', '198.51.100.154');
      assert.equal((await until(d, 'update', (m) => m.msg.id === g1.id)).msg.file, undefined);
      assert.deepEqual(
        we.history.general.filter((m) => m.text.startsWith('📎')).map((m) => !!m.file),
        [false, true]
      );
      assert.equal((await http('cf-old', `/jam/blob/${g1.file.blob}?key=${we.jamKey}`)).status, 404);
      assert.equal((await http('cf-old', `/jam/blob/${g2.file.blob}?key=${we.jamKey}`)).status, 200);
      for (const x of [b, c, d, e]) x.ws.close();
    } finally {
      await w.stop();
    }
  }
);

test(
  'forward: the server copies a message it can see (author kept), refuses what it must not, a DM goes the DM way; a riff is shared by reference: counted once, kept until its last message goes',
  { timeout: 60000 },
  async () => {
    const http = (p, init) => fetch(`http://127.0.0.1:${worker.port}/room/fwd${p}`, init);
    const until = async (c, t, ok) => {
      let m;
      do m = await c.next(t);
      while (!ok(m));
      return m;
    };
    const a = client('fwd', { ip: '198.51.100.60' }),
      b = client('fwd', { ip: '198.51.100.61' });
    await a.join('alice', 'pw');
    const wa = await a.next('welcome');
    await b.join('bob', 'pw');
    await b.next('welcome');
    a.send({ t: 'chat', channel: 'general', text: 'hello' });
    const hello = (await until(b, 'chat', (m) => m.msg.text === 'hello')).msg;
    b.send({ t: 'forward', channel: 'random', src: { channel: 'general', id: hello.id }, text: 'evil', riff: { blob: 'x' } });
    const f = (await until(b, 'chat', (m) => m.msg.channel === 'random')).msg;
    assert.deepEqual([f.text, f.name, f.fwd, f.riff], ['hello', 'bob', { name: 'alice', channel: 'general', ts: hello.ts }, undefined]);
    assert.equal(wa.history.random.length, 0);
    b.send({ t: 'edit', channel: 'random', id: f.id, text: "words in alice's name" }); // the label would name her
    await noticeLike(b, /forwarded message can't be edited/);

    a.send({ t: 'chat', channel: 'general', text: 'pic [file:ab-12]' });
    const file = (await until(b, 'chat', (m) => m.msg.text.includes('[file:'))).msg;
    a.send({ t: 'chat', channel: 'general', text: 'bye' });
    const bye = (await until(b, 'chat', (m) => m.msg.text === 'bye')).msg;
    a.send({ t: 'delete', channel: 'general', id: bye.id });
    await until(b, 'update', (m) => m.msg.id === bye.id);
    for (const [m, re] of [
      [{ channel: 'random', src: { channel: 'nope', id: 1 } }, /gone/],
      [{ channel: 'random', src: { channel: 'general', id: 99999 } }, /gone/],
      [{ channel: 'random', src: { channel: 'random', id: hello.id } }, /gone/],
      [{ channel: 'random', src: { channel: 'general', id: bye.id } }, /gone/],
      [{ channel: 'random' }, /gone/],
      [{ channel: 'random', src: { channel: 'general', id: file.id } }, /Files/],
      [{ channel: 'nope', src: { channel: 'general', id: hello.id } }, /channel is gone/]
    ]) {
      b.send({ t: 'forward', ...m });
      await noticeLike(b, re);
    }
    b.send({ t: 'dm', to: wa.id, src: { channel: 'general', id: hello.id } });
    const dm = (await a.next('dm')).msg;
    assert.deepEqual([dm.text, dm.name, dm.fwd.name], ['hello', 'bob', 'alice']);

    // a riff shared by reference
    const riff = async (channel, req, size = 1000) => {
      a.send({ t: 'jam', do: 'riff', req, channel, size, length: 2, peaks: [0.5] });
      const { ticket, error } = await until(a, 'jamTicket', (m) => m.req === req);
      assert.ok(ticket, error);
      const { blob } = await (await http(`/jam/${ticket}`, { method: 'POST', body: audio(new Uint8Array(size).fill(7), 'mp3') })).json();
      return (await until(a, 'chat', (m) => m.msg.riff?.blob === blob)).msg;
    };
    const has = async (blob, key = wa.jamKey) => (await http(`/jam/blob/${blob}?key=${key}`)).status === 200;
    const fwd = async (m, channel) => {
      b.send({ t: 'forward', channel, src: { channel: m.channel, id: m.id } });
      return (await until(b, 'chat', (x) => x.msg.channel === channel && x.msg.fwd && x.msg.riff)).msg;
    };
    const m1 = await riff('general', 1, 1.5 * 2 ** 20);
    const f1 = await fwd(m1, 'random');
    assert.equal(f1.riff.blob, m1.riff.blob);
    b.send({ t: 'dm', to: wa.id, src: { channel: 'general', id: m1.id } });
    assert.equal((await a.next('dm')).msg.riff, undefined, 'a DM carries no audio');
    // counted once in the 3 MB: a 1.25 MB riff still fits (twice: 4.25 MB)
    const m1b = await riff('general', 2, 1.25 * 2 ** 20);
    assert.ok(await has(m1b.riff.blob));
    a.send({ t: 'delete', channel: 'general', id: m1b.id });
    // a join's orphan cleanup lists both messages' blob
    const c = client('fwd', { ip: '198.51.100.62' });
    await c.join('cy', 'pw');
    const wc = await c.next('welcome');
    assert.ok(await has(m1.riff.blob, wc.jamKey), "the join's orphan cleanup kept the shared audio");
    // the original deleted: the forward keeps the audio; the last one deleted: it goes
    a.send({ t: 'delete', channel: 'general', id: m1.id });
    await until(b, 'update', (m) => m.msg.id === m1.id);
    assert.ok(await has(m1.riff.blob), 'the original deleted: the forward still lists it');
    a.send({ t: 'delete', channel: 'random', id: f1.id });
    await until(b, 'update', (m) => m.msg.id === f1.id);
    assert.equal(await has(m1.riff.blob), false, 'the last message gone: the audio goes');
    // a deleted channel: a forward elsewhere keeps the audio
    a.send({ t: 'admin', do: 'newchannel', name: 'tmp' });
    await until(a, 'channels', (m) => m.channels.includes('tmp'));
    const m3 = await riff('tmp', 3);
    const f3 = await fwd(m3, 'general');
    a.send({ t: 'admin', do: 'deletechannel', name: 'tmp' });
    await until(b, 'channels', (m) => !m.channels.includes('tmp'));
    assert.ok(await has(m3.riff.blob), 'its channel deleted: the forward keeps the audio');
    a.send({ t: 'delete', channel: 'general', id: f3.id });
    await until(b, 'update', (m) => m.msg.id === f3.id);
    assert.equal(await has(m3.riff.blob), false);
    for (const x of [a, b, c]) x.ws.close();
  }
);

test('forward: the history trim keeps the riff audio while either message lists it, and frees it once neither does (CHAT_KEEP 5)', { timeout: 60000 }, async () => {
  const http = (p, init) => fetch(`http://127.0.0.1:${worker.port}/room/fwdtrim${p}`, init);
  const until = async (c, t, ok) => {
    let m;
    do m = await c.next(t);
    while (!ok(m));
    return m;
  };
  const a = client('fwdtrim', { ip: '198.51.100.70' });
  await a.join('alice', 'pw');
  const wa = await a.next('welcome');
  const pads = [71, 72, 73, 74, 75].map((k) => client('fwdtrim', { ip: `198.51.100.${k}` })); // 10 messages per 2 s per address
  for (const [i, c] of pads.entries()) {
    await c.join(`p${i}`, 'pw');
    await c.next('welcome');
  }
  a.send({ t: 'jam', do: 'riff', req: 1, channel: 'general', size: 1000, length: 1, peaks: [0.5] });
  const { ticket } = await until(a, 'jamTicket', (m) => m.req === 1);
  const { blob } = await (await http(`/jam/${ticket}`, { method: 'POST', body: audio(new Uint8Array(1000).fill(3), 'mp3') })).json();
  const m1 = (await until(a, 'chat', (m) => m.msg.riff?.blob === blob)).msg;
  a.send({ t: 'forward', channel: 'random', src: { channel: 'general', id: m1.id } });
  const f = (await until(a, 'chat', (m) => m.msg.channel === 'random' && m.msg.fwd)).msg;
  assert.equal(m1.id, 1);
  assert.equal(f.id, 2);
  const has = async () => (await http(`/jam/blob/${blob}?key=${wa.jamKey}`)).status === 200;
  const flood = async (channel, upto) => {
    // messages 3..upto, the last one (n % 50 === 0) trims its channel
    for (let n = 3, i = 0; n <= upto; n++, i++) pads[Math.floor(i / 10)].send({ t: 'chat', channel, text: `m${n}` });
    await until(a, 'chat', (m) => m.msg.id === upto);
  };
  await flood('general', 50);
  assert.ok(await has(), 'the original trimmed: the forward in #random still lists the audio');
  await new Promise((r) => setTimeout(r, 2200)); // the per-address ration
  for (let n = 51, i = 0; n <= 100; n++, i++) pads[Math.floor(i / 10)].send({ t: 'chat', channel: 'random', text: `m${n}` });
  await until(a, 'chat', (m) => m.msg.id === 100);
  assert.equal(await has(), false, 'the forward trimmed too: neither lists it, the audio is freed');
  for (const c of [a, ...pads]) c.ws.close();
});

test('forward: the copy is the forwarder own by install key (deletable in a new visit), and its echo and the history never carry byKey', { timeout: 30000 }, async () => {
  const raw = []; // everything any client gets
  let ip = 80;
  const as = async (name, more = {}) => {
    const c = client('fwdkey', { ip: `198.51.100.${ip++}` });
    const take = c.ws.onmessage;
    c.ws.onmessage = (e) => {
      raw.push(String(e.data));
      take(e);
    };
    await c.send({ t: 'join', name, password: 'pw', ...more });
    return [c, await c.next('welcome')];
  };
  const K = 'alice-install-key-0123456789';
  await as('admin');
  const [a] = await as('alice', { ownerKey: K });
  a.send({ t: 'chat', channel: 'general', text: 'hi' });
  const hi = (await a.next('chat')).msg;
  a.send({ t: 'forward', channel: 'random', src: { channel: 'general', id: hi.id } });
  const f = (await a.next('chat')).msg;
  assert.equal(f.channel, 'random');
  a.ws.close();
  const [a2, w2] = await as('alice', { ownerKey: K });
  assert.ok(w2.mine.includes(f.id), 'the forward is hers after a new visit');
  assert.ok(w2.history.random.every((m) => !('byKey' in m)));
  a2.send({ t: 'delete', channel: 'random', id: f.id });
  assert.equal((await a2.next('update')).msg.deleted, true);
  assert.ok(!raw.some((r) => r.includes('byKey')), 'no client ever got a byKey');
  a2.ws.close();
});

test('jam: split takes share their audio (counted once, kept until the last part goes), join, trim, lane pick, comp', { timeout: 30000 }, async () => {
  const http = (p, init) => fetch(`http://127.0.0.1:${worker.port}/room/jamsplit${p}`, init);
  const until = async (c, t, ok) => {
    let m;
    do m = await c.next(t);
    while (!ok(m));
    return m;
  };
  const a = client('jamsplit', { ip: '198.51.100.30' });
  await a.join('alice', 'pw');
  const wa = await a.next('welcome');
  a.send({ t: 'jam', do: 'new', name: 'Cut' });
  const s = (await a.next('jamSong')).song.id;
  const lanes = [0, 1].map((k) => ({ start: 48000, in: k * 96000, length: 96000 }));
  const bytes = audio(new Uint8Array(2 * 2 ** 20).map((_, i) => (i * 5) & 255)); // 2 of the room's 3 MB
  a.send({ t: 'jam', do: 'upload', song: s, ext: 'flac', size: bytes.length, start: 48000, in: 96000, length: 96000, lanes, req: 1 });
  const { ticket } = await a.next('jamTicket');
  const { blob } = await (await http(`/jam/${ticket}`, { method: 'POST', body: bytes })).json();
  const song = (await until(a, 'jamSong', (m) => m.song.tracks?.[0]?.clips.length)).song;
  const track = song.tracks[0].id,
    id = song.tracks[0].clips[0].id;
  const change = async (more, ok) => {
    a.send({ t: 'jam', song: s, track, ...more });
    return (await until(a, 'jamSong', (m) => m.song.id === s && ok(m.song.tracks[0].clips))).song.tracks[0].clips;
  };

  // a trimmed window, then the other pass: the window stays, over that pass
  let clips = await change({ do: 'clip', clip: id, start: 60000, in: 108000, length: 60000, gain: 0.5, fadeOut: 4800 }, (c) => c[0].length === 60000);
  assert.deepEqual([clips[0].start, clips[0].in, clips[0].gain, clips[0].fadeOut, clips[0].end], [60000, 108000, 0.5, 4800, 192000]);
  clips = await change({ do: 'clip', clip: id, lane: 0 }, (c) => c[0].lane === 0);
  assert.deepEqual([clips[0].start, clips[0].in, clips[0].length], [60000, 12000, 60000]);
  clips = await change(
    {
      do: 'clip',
      clip: id,
      comp: [
        { lane: 0, from: 0 },
        { lane: 1, from: 30000 }
      ]
    },
    (c) => c[0].comp
  );
  a.send({ t: 'jam', do: 'clip', song: s, track, clip: id, comp: [{ lane: 2, from: 0 }] });
  assert.match(await noticeLike(a, /comp/), /comp needs passes/);

  // split: two clips on one blob, which counts once against the room's 3 MB
  clips = await change({ do: 'split', clip: id, at: 90000 }, (c) => c.length === 2);
  assert.deepEqual(
    clips.map((c) => [c.blob, c.start, c.in, c.length, c.comp]),
    [
      [blob, 60000, 12000, 30000, [{ lane: 0, from: 0 }]],
      [blob, 90000, 42000, 30000, [{ lane: 1, from: 0 }]]
    ]
  );
  a.send({ t: 'jam', do: 'upload', song: s, ext: 'wav', size: 2 ** 20 / 2, start: 0, length: 10, req: 2 });
  assert.ok((await a.next('jamTicket')).ticket, 'a split blob counts once against the room');
  // join undoes it
  clips = await change({ do: 'join', clip: clips[1].id, with: id }, (c) => c.length === 1);
  assert.deepEqual(
    [clips[0].start, clips[0].in, clips[0].length, clips[0].comp],
    [
      60000,
      12000,
      60000,
      [
        { lane: 0, from: 0 },
        { lane: 1, from: 30000 }
      ]
    ]
  );
  clips = await change({ do: 'split', clip: id, at: 90000 }, (c) => c.length === 2);

  // deleting one part keeps the audio for the other; deleting the last frees it
  const get = () => http(`/jam/blob/${blob}?key=${wa.jamKey}`);
  await change({ do: 'delclip', clip: id }, (c) => c.length === 1);
  const kept = await get();
  assert.equal(kept.status, 200);
  assert.deepEqual(new Uint8Array(await kept.arrayBuffer()), bytes);
  await change({ do: 'delclip', clip: clips[1].id }, (c) => !c.length);
  assert.equal((await get()).status, 404);

  // a track's color
  a.send({ t: 'jam', do: 'track', song: s, track, color: 7 });
  assert.equal((await until(a, 'jamSong', (m) => m.song.tracks?.[0]?.color !== undefined)).song.tracks[0].color, 7);
  a.ws.close();
});

test("jam MIDI: a worst-case song of notes stays under 256 KB; an instrument track can't be armed; a bounce replaces its file and frees the old", { timeout: 30000 }, async () => {
  const http = (p, init) => fetch(`http://127.0.0.1:${worker.port}/room/jammidi${p}`, init);
  const until = async (c, t, ok) => {
    let m;
    do m = await c.next(t);
    while (!ok(m));
    return m;
  };
  const a = client('jammidi', { ip: '198.51.100.50' });
  await a.join('alice', 'pw');
  const wa = await a.next('welcome');
  const b = client('jammidi', { ip: '198.51.100.51' });
  await b.join('bob', 'pw');
  await b.next('welcome');
  a.send({ t: 'jam', do: 'new', name: 'Grooves' });
  const s = (await until(a, 'jamSong', (m) => m.song.name === 'Grooves')).song.id;
  const sound = { kind: 'plugin', name: '𝄞'.repeat(64), vendor: '𝄞'.repeat(64), cid: 'f'.repeat(64), rt: true };
  a.send({ t: 'jam', do: 'addtrack', song: s, name: '𝄞'.repeat(40), sound });
  const track = (await until(a, 'jamSong', (m) => m.song.tracks?.length === 1)).song.tracks[0].id;
  // the song's 8192 notes at their widest (two full regions, each message ~100 KB): the row stays under the 256 KB message
  const notes = Array.from({ length: 4096 }, () => [8640000, 8640000, 127, 127]).flat();
  for (let k = 0; k < 2; k++) a.send({ t: 'jam', do: 'midi', song: s, track, start: 3600 * 48000 - 2, length: 1, notes });
  const full = await until(a, 'jamSong', (m) => m.song.tracks?.[0]?.clips.length === 2);
  const row = JSON.stringify(full.song).length;
  assert.ok(row < 200 * 1024, `${row} characters`);
  a.send({ t: 'jam', do: 'midi', song: s, track, start: 0, length: 1, notes: [0, 1, 60, 1] });
  assert.match(await noticeLike(a, /notes/), /A song holds 8192 notes/);
  const [r] = full.song.tracks[0].clips;
  a.send({ t: 'jam', do: 'delclip', song: s, track, clip: full.song.tracks[0].clips[1].id });
  await until(a, 'jamSong', (m) => m.song.tracks?.[0]?.clips.length === 1);

  // an older app arming it would record a take refused at upload (a region held while its track records: host.test.js)
  b.send({ t: 'jam', do: 'lock', song: s, tracks: [track], takes: 1 });
  assert.match(await noticeLike(b, /instrument/), /An instrument track takes MIDI/);

  // a bounce: its file replaces the region's; the next one frees it (its rows go)
  const post = async (req, v, n) => {
    const bytes = audio(new Uint8Array(n).fill(req));
    a.send({ t: 'jam', do: 'upload', song: s, track, bounce: r.id, ext: 'flac', size: n, pre: 24000, tail: 4800, end: 30000, v, req });
    const { ticket, error } = await until(a, 'jamTicket', (m) => m.req === req);
    assert.ok(ticket, error);
    return (await (await http(`/jam/${ticket}`, { method: 'POST', body: bytes })).json()).blob;
  };
  const first = await post(2, r.v, 100);
  let clip = (await until(a, 'jamSong', (m) => m.song.tracks?.[0]?.clips[0]?.blob === first)).song.tracks[0].clips[0];
  assert.deepEqual([clip.in, clip.tail, clip.end, clip.stale, clip.ext], [24000, 4800, 30000, undefined, 'flac']);
  const second = await post(3, r.v - 1, 200); // rendered from older notes: played, still out of date
  clip = (await until(a, 'jamSong', (m) => m.song.tracks?.[0]?.clips[0]?.blob === second)).song.tracks[0].clips[0];
  assert.equal(clip.stale, true);
  assert.equal((await http(`/jam/blob/${first}?key=${wa.jamKey}`)).status, 404, 'the old bounce was freed');
  assert.equal((await http(`/jam/blob/${second}?key=${wa.jamKey}`)).status, 200);
  a.ws.close();
  b.ws.close();
});

test("jam: a take recorded over a clip goes into its folder (its own file), survives a join's cleanup, and a deleted lane frees its rows", { timeout: 30000 }, async () => {
  const http = (p, init) => fetch(`http://127.0.0.1:${worker.port}/room/jaminto${p}`, init);
  const until = async (c, t, ok) => {
    let m;
    do m = await c.next(t);
    while (!ok(m));
    return m;
  };
  const a = client('jaminto', { ip: '198.51.100.40' });
  await a.join('alice', 'pw');
  const wa = await a.next('welcome');
  a.send({ t: 'jam', do: 'new', name: 'Over' });
  const s = (await a.next('jamSong')).song.id;
  const take = async (req, bytes, more) => {
    a.send({ t: 'jam', do: 'upload', song: s, ext: 'flac', size: bytes.length, req, ...more });
    const { ticket, error } = await a.next('jamTicket');
    assert.ok(ticket, error);
    return (await (await http(`/jam/${ticket}`, { method: 'POST', body: bytes })).json()).blob;
  };
  const one = audio(new Uint8Array(1000).fill(1)),
    two = audio(new Uint8Array(2000).fill(2));
  const lanes = [0, 1].map((k) => ({ start: 48000, in: k * 96000, length: 96000 }));
  const first = await take(1, one, { start: 48000, in: 96000, length: 96000, lanes });
  let song = (await until(a, 'jamSong', (m) => m.song.tracks?.[0]?.clips.length)).song;
  const track = song.tracks[0].id,
    id = song.tracks[0].clips[0].id;
  const second = await take(2, two, { track, into: id, start: 48000, in: 96000, length: 96000, lanes });
  song = (await until(a, 'jamSong', (m) => m.song.tracks[0].clips[0].lanes?.length === 4)).song;
  const c = song.tracks[0].clips[0];
  assert.deepEqual([song.tracks[0].clips.length, c.lane, c.blob, c.size, c.lanes.map((l) => l.blob)], [1, 3, second, 2000, [first, first, second, second]]);
  // a join deletes rows no song lists: the first file is only in lanes now, and stays
  const b = client('jaminto', { ip: '198.51.100.41' });
  await b.join('bob', 'pw');
  await b.next('welcome');
  const get = (blob) => http(`/jam/blob/${blob}?key=${wa.jamKey}`);
  const kept = await get(first);
  assert.equal(kept.status, 200);
  assert.deepEqual(new Uint8Array(await kept.arrayBuffer()), one);
  // a third file over 3 MB in all? the caps count the lanes' files: 1000 + 2000 bytes are in
  a.send({ t: 'jam', do: 'upload', song: s, ext: 'wav', size: 3 * 2 ** 20 - 2999, start: 0, length: 10, req: 3 });
  assert.match((await a.next('jamTicket')).error, /room is full/);
  // deleting the first file's lanes frees its rows once the last goes
  a.send({ t: 'jam', do: 'dellane', song: s, track, clip: id, lane: 0 });
  await until(a, 'jamSong', (m) => m.song.tracks[0].clips[0].lanes?.length === 3);
  assert.equal((await get(first)).status, 200, 'lane 1 still plays it');
  a.send({ t: 'jam', do: 'dellane', song: s, track, clip: id, lane: 0 });
  song = (await until(a, 'jamSong', (m) => m.song.tracks[0].clips[0].lanes?.length === 2)).song;
  assert.equal((await get(first)).status, 404);
  assert.equal((await get(second)).status, 200);
  a.send({ t: 'jam', do: 'dellane', song: s, track, clip: id, lane: 5 });
  assert.match(await noticeLike(a, /pass/), /No such pass/);
  a.ws.close();
  b.ws.close();
});

test(
  "own messages by install key: a reconnect with the same ownerKey (or an older one of its install) edits and deletes; others and forged fields can't; the hash never reaches clients",
  { timeout: 30000 },
  async () => {
    const hash = require('node:crypto').createHash('sha256').update('alice-install-key-0123456789').digest('hex');
    const raw = []; // everything any client gets
    let ip = 30;
    const as = async (name, more = {}) => {
      const c = client('ownmsg', { ip: `198.51.100.${ip++}` });
      const take = c.ws.onmessage;
      c.ws.onmessage = (e) => {
        raw.push(String(e.data));
        take(e);
      };
      await c.send({ t: 'join', name, password: 'pw', ...more });
      return [c, await c.next('welcome')];
    };
    const [admin] = await as('admin'); // the room's maker (no ownerKey): an admin
    const [a, wa] = await as('alice', { ownerKey: 'alice-install-key-0123456789' });
    a.send({ t: 'chat', channel: 'general', text: 'typo', byKey: 'f'.repeat(64) }); // a byKey of its own is ignored
    const one = (await a.next('chat')).msg;
    a.send({ t: 'chat', channel: 'general', text: 'two' });
    const two = (await a.next('chat')).msg;
    admin.send({ t: 'jam', do: 'new', name: 'Song' }); // the admin's: a jam item carries its maker's byKey
    const song = (await a.next('jamSong')).song.id;
    a.send({ t: 'chat', channel: `jam:${song}`, text: 'in the song' });
    const three = (await a.next('chat')).msg;
    const [o] = await as('olda'); // no ownerKey (an older app): its message is its visit's only, as before
    o.send({ t: 'chat', channel: 'general', text: 'old style' });
    const old = (await o.next('chat')).msg;
    o.send({ t: 'edit', channel: 'general', id: old.id, text: 'old style!' });
    assert.equal((await o.next('update')).msg.text, 'old style!');
    a.ws.close();
    o.ws.close();

    const [a2, w2] = await as('alice', { ownerKey: 'alice-install-key-0123456789' }); // a new visit, a new id
    assert.notEqual(w2.id, wa.id);
    assert.deepEqual(w2.mine, [one.id, two.id]);
    const [m, wm] = await as('mallory', { ownerKey: 'mallory-install-key-0123456' });
    assert.deepEqual(wm.mine, []);
    m.send({ t: 'edit', channel: 'general', id: one.id, text: 'hijack', from: w2.id, byKey: hash }); // forged fields are ignored
    assert.match((await m.next('notice')).text, /only edit your own/);
    m.send({ t: 'delete', channel: 'general', id: one.id });
    assert.match((await m.next('notice')).text, /only delete your own/);
    const [f] = await as('forger', { ownerKey: hash }); // the hash as a key: hashed again, not hers
    f.send({ t: 'edit', channel: 'general', id: one.id, text: 'hijack' });
    assert.match((await f.next('notice')).text, /only edit your own/);
    const [o2, wo] = await as('olda'); // the older app's message: a new visit can't, as before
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
    // her install signed in to an account: the old key still owns what it sent (ownerKeysOld)
    const [s, ws2] = await as('alice', { ownerKey: 'alice-account-key-0123456789', ownerKeysOld: ['alice-install-key-0123456789'] });
    assert.deepEqual(ws2.mine, [one.id, two.id]);
    s.send({ t: 'delete', channel: 'general', id: two.id });
    assert.equal((await s.next('update')).msg.deleted, true);
    assert.ok(raw.length > 20 && raw.every((r) => !r.includes(hash)), 'no client ever gets the hash');
    for (const c of [admin, a2, m, f, o2, s]) c.ws.close();
  }
);

test("jam ownership: byKey (the hash of the join's ownerKey) decides deletes, not the name; admins still can", { timeout: 30000 }, async () => {
  const { createHash } = require('node:crypto');
  const hex = (s) => createHash('sha256').update(s).digest('hex');
  const until = async (c, t, ok) => {
    let m;
    do m = await c.next(t);
    while (!ok(m));
    return m;
  };
  const a = client('jamown', { ip: '198.51.100.20' });
  await a.join('alice', 'pw'); // the admin
  await a.next('welcome');
  const as = async (ip, name, ownerKey) => {
    const c = client('jamown', { ip });
    await c.send({ t: 'join', name, password: 'pw', ownerKey });
    await c.next('welcome');
    return c;
  };
  const bobKey = 'bob-install-key-0123456789abcdef';
  const b = await as('198.51.100.21', 'bob', bobKey);
  const frames = []; // every frame alice and bob get: the hash never goes out (#317)
  for (const c of [a, b]) c.ws.addEventListener('message', ({ data }) => frames.push(String(data)));
  b.send({ t: 'jam', do: 'new', name: "Bob's" });
  const song = (await b.next('jamSong')).song;
  assert.deepEqual([song.by, song.byKey, song.mine], ['bob', undefined, [song.id]]); // instead each member's own ids
  assert.deepEqual((await until(a, 'jamSong', (m) => m.song.id === song.id)).song.mine, []);
  b.send({ t: 'jam', do: 'addtrack', song: song.id });
  const track = (await until(b, 'jamSong', (m) => m.song.tracks?.length)).song;
  assert.deepEqual([track.tracks[0].byKey, track.mine], [undefined, [song.id, track.tracks[0].id]]);

  // names are unique while he's here; once he's gone, another "bob": with his own key, with none, or with junk (ignored: no byKey)
  const imposter = client('jamown', { ip: '198.51.100.22' });
  await imposter.send({ t: 'join', name: 'BOB', password: 'pw', ownerKey: 'another-install-key-0123456789' });
  assert.equal((await imposter.next('error')).msg, 'Someone here is already called BOB.');
  b.send({ t: 'jam', do: 'new', name: "Bob's 2" });
  const song2 = (await until(b, 'jamSong', (m) => m.song.name === "Bob's 2")).song;
  const leaves = async (c) => {
    a.inbox.splice(0);
    c.ws.close();
    await until(a, 'members', (m) => !m.members.some((x) => x.name === 'bob'));
  };
  await leaves(b);
  for (const [ip, key] of [
    ['198.51.100.22', 'another-install-key-0123456789'],
    ['198.51.100.23', undefined],
    ['198.51.100.24', 'short']
  ]) {
    const imp = await as(ip, 'bob', key);
    imp.send({ t: 'jam', do: 'open', song: song.id });
    assert.deepEqual((await imp.next('jamSong')).song.mine, []); // the name alone isn't bob's
    imp.send({ t: 'jam', do: 'delsong', song: song.id });
    assert.match(await noticeLike(imp, /made the song/), /Only whoever made the song/);
    await leaves(imp);
  }
  // bob's install signed in to an account: the account's key now, his own as an older one (ownerKeysOld, ≤ 2, junk ignored)
  const signedIn = client('jamown', { ip: '198.51.100.26' });
  await signedIn.send({ t: 'join', name: 'bob', password: 'pw', ownerKey: 'account-key-0123456789abcdefgh', ownerKeysOld: [7, 'short', bobKey, 'x'.repeat(22)] });
  await signedIn.next('welcome');
  signedIn.send({ t: 'jam', do: 'delsong', song: song2.id });
  assert.deepEqual((await until(a, 'jamSong', (m) => m.song.id === song2.id && m.song.deleted)).song, { id: song2.id, deleted: true });
  await leaves(signedIn);
  const bob2 = await as('198.51.100.25', 'bobby', bobKey); // the real one, renamed and reconnected: same install
  bob2.send({ t: 'jam', do: 'open', song: song.id });
  assert.deepEqual((await bob2.next('jamSong')).song.mine, [song.id, track.tracks[0].id]);
  bob2.send({ t: 'jam', do: 'delsong', song: song.id });
  assert.deepEqual((await until(a, 'jamSong', (m) => m.song.deleted)).song, { id: song.id, deleted: true });
  a.send({ t: 'jam', do: 'new', name: 'No key' });
  const plain = (await a.next('jamSong')).song;
  assert.deepEqual([plain.byKey, plain.mine], [undefined, [plain.id]]); // alice sent no ownerKey: items fall back to the name
  assert.deepEqual((await until(bob2, 'jamSong', (m) => m.song.id === plain.id)).song.mine, []);
  bob2.send({ t: 'jam', do: 'delsong', song: plain.id });
  assert.match(await noticeLike(bob2, /made the song/), /Only whoever made the song/);
  assert.ok(frames.length > 4 && !frames.some((f) => f.includes(hex(bobKey)) || f.includes('byKey')));
  for (const c of [a, bob2]) c.ws.close();
});

test('jam: the worst-case member attachment stays well under its 2 KB; a join during an upload keeps its rows', { timeout: 30000 }, async () => {
  const v8 = require('node:v8');
  const until = async (c, t, ok) => {
    let m;
    do m = await c.next(t);
    while (!ok(m));
    return m;
  };
  const room = 'jamworst-'.padEnd(40, 'x'); // the longest room name (worker.js: 1-40 characters)
  const http = (p, init) => fetch(`http://127.0.0.1:${worker.port}/room/${room}${p}`, init);
  // the attachment (worker.js join, jamLock): an admin's keyHash, the byKey, the longest name, room name and address (an IPv6 /64), the join time (at), the voice channel,
  // a profile, the record lock (a track lock on all 16 tracks), the channel's click and a jam voice's play (playing together; a jam voice's name is longer than a channel's), two older ownerKeys' hashes (byKeys: account.js), the longest status (st: people.js); tickets are in room storage, so 32 lanes add nothing here
  const name = '𝄞'.repeat(32),
    voice = `jam:${crypto.randomUUID()}`,
    ip = 'ffff:ffff:ffff:ffff::/64'; // lockoutKey's longest
  const att = {
    ip,
    room,
    at: Date.now(),
    id: 1e6,
    name,
    voice,
    admin: true,
    keyHash: 'f'.repeat(64),
    jamKey: crypto.randomUUID(),
    byKey: 'f'.repeat(64),
    profiled: true,
    jamLock: { song: crypto.randomUUID(), tracks: Array.from({ length: 16 }, (_, k) => 1e6 + k), takes: 16, since: Date.now() },
    click: { t: 'click', bpm: 299.5, beats: 12, at: 1e14 - 0.5, id: 1e6 },
    play: { t: 'play', song: crypto.randomUUID(), from: 2 ** 40 - 1, at: 1e14 - 0.5, loop: { from: 9998.5, to: 9999 }, id: 1e6 },
    clip: true,
    mic: { muted: true, deafened: true },
    byKeys: ['e'.repeat(64), 'd'.repeat(64)],
    who: `a:${crypto.randomUUID()}`, // an account's (#541): longer than a guest's
    dev: 'x'.repeat(12), // its device and label (#560)
    dl: 'x'.repeat(24),
    st: { status: '𝄞'.repeat(128), emoji: '👨‍👩‍👧‍👦', presence: 'idle', activity: 'Bitwig Studio' }
  };
  // workerd refuses past 2048: ~1461 bytes with an 88-character status (~350 bytes of astral characters), Mute/Deafen and a raised hand (gone since, #658); the account's who, device and label (#541, #560) add ~95; a 128-character status and its emoji (#743) ~200; this margin keeps ~250 spare
  assert.ok(v8.serialize(att).length < 1800, `${v8.serialize(att).length} bytes`);

  // the same in the room (workerd refuses an attachment over 2 KB, so each step would fail)
  const w = client(room, { ip: 'ffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff' });
  await w.send({ t: 'join', name: '𝄞'.repeat(40), password: 'pw', ownerKey: 'k'.repeat(64), ownerKeysOld: ['j'.repeat(64), 'i'.repeat(64), 'h'.repeat(64)] });
  await w.next('welcome');
  w.send({ t: 'profile', profile: { color: 'red', font: 'mono', about: 'x'.repeat(190) } });
  await w.next('profile');
  w.send({ t: 'jam', do: 'new', name: 'Worst' });
  const s = (await until(w, 'jamSong', (m) => m.song.name === 'Worst')).song.id;
  w.send({ t: 'voice', joined: true, channel: `jam:${s}` });
  await w.next('click');
  w.send({ t: 'click', bpm: 299.5, beats: 12, at: Date.now() + 400 });
  w.send({ t: 'play', song: s, from: 2 ** 40 - 1, at: Date.now() + 400, loop: { from: 9998.5, to: 9999 } });
  await w.next('play');
  w.send({ t: 'clip', on: true });
  w.send({ t: 'status', status: '𝄞'.repeat(200), emoji: '👨‍👩‍👧‍👦', presence: 'idle', activity: 'Bitwig Studio' });
  w.send({ t: 'mic', muted: true, deafened: true });
  for (let i = 0; i < 16; i++) w.send({ t: 'jam', do: 'addtrack', song: s });
  const ids = (await until(w, 'jamSong', (m) => m.song.tracks?.length === 16)).song.tracks.map((t) => t.id);
  w.send({ t: 'jam', do: 'lock', song: s, tracks: ids, takes: 16 });
  await until(
    w,
    'members',
    (m) =>
      m.members[0].rec === s &&
      m.members[0].recTracks?.length === 16 &&
      m.members[0].voice === `jam:${s}` &&
      m.members[0].clip &&
      m.members[0].status?.length === 256 &&
      m.members[0].emoji &&
      m.members[0].deafened
  );
  const H = 3600 * 48000 - 2;
  const lanes = Array.from({ length: 32 }, () => ({ start: H, in: H, length: 1 }));
  const size = 2 ** 20 + 10; // two rows
  w.send({ t: 'jam', do: 'upload', song: s, track: ids[0], name: '𝄞'.repeat(40), ext: 'aiff', size, start: H, in: H, length: 1, lanes, req: 1 });
  const { ticket } = await w.next('jamTicket');
  assert.ok(ticket);
  w.send({ t: 'jam', do: 'unlock' });
  await until(w, 'members', (m) => !m.members[0].rec);

  // the upload streams in; someone joins meanwhile: its first row, not yet in any song, must stay
  let push;
  const body = new ReadableStream({
    start: (c) => {
      push = c;
    }
  });
  const bytes = audio(
    new Uint8Array(size).map((_, i) => (i * 13) & 255),
    'aiff'
  );
  const up = http(`/jam/${ticket}`, { method: 'POST', body, duplex: 'half' });
  push.enqueue(bytes.slice(0, 2 ** 20 + 5));
  await sleep(300);
  const j = client(room, { ip: '2001:db8:9::1' });
  await j.join('joiner', 'pw');
  const wj = await j.next('welcome');
  push.enqueue(bytes.slice(2 ** 20 + 5));
  push.close();
  const res = await up;
  assert.equal(res.status, 200);
  const { blob } = await res.json();
  const down = await http(`/jam/blob/${blob}?key=${wj.jamKey}`);
  assert.deepEqual(new Uint8Array(await down.arrayBuffer()), bytes);
  w.ws.close();
  j.ws.close();
});

test('clip buffer: the roster shows clip only while in voice, and the voice channel is told; leaving voice or the room ends it', async () => {
  const a = client('clipbuf');
  await a.join('alice', 'pw');
  await a.next('welcome');
  const b = client('clipbuf');
  await b.join('bob', 'pw');
  await b.next('welcome');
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
  let out;
  do out = await b.next('members');
  while (out.members.find((x) => x.name === 'alice').voice);
  assert.equal(out.members.find((x) => x.name === 'alice').clip, undefined); // leaving voice ends it
  assert.equal(out.gone, out.members.find((x) => x.name === 'alice').id); // gone: bob hangs up at once, even on a ghost (a Leave while reconnecting)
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
});

test('status: the roster carries the status line, presence and activity, cleaned; junk left out; rate limited (LIMITS.state)', async () => {
  const a = client('status');
  await a.join('alice', 'pw');
  await a.next('welcome');
  const b = client('status');
  await b.join('bob', 'pw');
  await b.next('welcome');
  const alice = async (ok) => {
    let m;
    do m = (await b.next('members')).members.find((x) => x.name === 'alice');
    while (!ok(m));
    return m;
  };
  a.send({ t: 'status', status: `🎸 ${'𝄞'.repeat(200)}‮`, presence: 'idle', activity: 'Bitwig Studio' });
  const m = await alice((x) => x.status);
  assert.deepEqual([[...m.status].length, m.presence, m.activity], [128, 'idle', 'Bitwig Studio']);
  a.send({ t: 'status', status: { x: 1 }, emoji: '<b>', presence: 'away', activity: '<img src=x>' }); // junk: left out (online, nothing to say)
  assert.deepEqual(Object.keys(await alice((x) => !x.status && !x.presence)), ['id', 'name', 'voice', 'admin']);
  for (let i = 0; i < 31; i++) a.send({ t: 'status', status: `s${i}` });
  assert.equal(await noticeLike(a, /Slow down/), 'Slow down: too many changes at once.');
  a.ws.close();
  b.ws.close();
});

test('mute and deafen: the roster shows them only while in voice; junk ignored; leaving voice clears them', async () => {
  const a = client('micflags');
  await a.join('alice', 'pw');
  await a.next('welcome');
  const b = client('micflags');
  await b.join('bob', 'pw');
  await b.next('welcome');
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
});

test('playing together: the room clock answers (rate limited per member), click and play go to that voice channel only, a latecomer gets the running click', async () => {
  const a = client('together');
  await a.join('alice', 'pw');
  const wa = await a.next('welcome');
  const b = client('together');
  await b.join('bob', 'pw');
  await b.next('welcome');
  const c = client('together');
  await c.join('cy', 'pw');
  await c.next('welcome');
  const before = Date.now();
  a.send({ t: 'time', c: 7.25 });
  const t = await a.next('time');
  assert.equal(t.c, 7.25);
  assert.ok(t.s >= before - 5 && t.s <= Date.now() + 5, `${t.s - before}`); // the room's Date.now() (local workerd: ours)
  for (let i = 0; i < 25; i++) a.send({ t: 'time', c: i });
  a.send({ t: 'time', c: 'x' }); // junk: no answer
  let n = 0;
  await Promise.race([
    (async () => {
      for (;;) {
        await a.next('time');
        n++;
      }
    })(),
    sleep(1500)
  ]);
  assert.equal(n, 19); // 20 per 10 s per member, one used above

  a.send({ t: 'admin', do: 'newvoice', name: 'other' });
  await c.next('voiceChannels');
  a.send({ t: 'voice', joined: true, channel: 'lounge' });
  assert.deepEqual(await a.next('click'), { t: 'click' }); // none running there
  b.send({ t: 'voice', joined: true, channel: 'lounge' });
  await b.next('click');
  c.send({ t: 'voice', joined: true, channel: 'other' });
  await c.next('click');
  const at = Date.now() + 400;
  a.send({ t: 'click', bpm: 96, beats: 3, at });
  const want = { t: 'click', bpm: 96, beats: 3, at, id: wa.id };
  assert.deepEqual(await a.next('click'), want); // the sender too: every app starts from the same message
  assert.deepEqual(await b.next('click'), want);
  a.send({ t: 'click', bpm: 96, beats: 13, at }); // refused: 1–12 beats
  a.send({ t: 'click', bpm: 96, beats: 3, at: Date.now() - 60000 }); // refused: a minute off the room's clock
  a.send({ t: 'play', song: 'abc-123', from: 96000, at });
  assert.deepEqual(await b.next('play'), { t: 'play', song: 'abc-123', from: 96000, at, id: wa.id });
  assert.equal(
    b.inbox.some((m) => m.t === 'click'),
    false
  ); // neither refused click was relayed
  assert.equal((await a.next('play')).song, 'abc-123');
  b.send({ t: 'play' }); // anyone stops it
  const stop = await b.next('play');
  assert.equal(stop.song, undefined);
  assert.deepEqual(await a.next('play'), stop);
  await sleep(300);
  assert.deepEqual(
    c.inbox.filter((m) => m.t === 'click' || m.t === 'play'),
    []
  ); // another channel: nothing
  c.send({ t: 'voice', joined: true, channel: 'lounge' }); // a latecomer: the running click, from the others' attachments
  assert.deepEqual(await c.next('click'), want);
  await sleep(300);
  assert.equal(
    c.inbox.some((m) => m.t === 'play'),
    false
  ); // a song playing isn't replayed to latecomers
  for (let i = 0; i < 10; i++) a.send({ t: 'click' }); // alice used 2 of 10 per 10 s (the refused one isn't counted)
  assert.match(await noticeLike(a, /Slow down/), /playing together/);
  [a, b, c].forEach((x) => x.ws.close());
});

test('jam voice: jam:<song> only for a song in the room (never stored), its play kept for a latecomer, the song deleted drops its members out of voice', async () => {
  const until = async (c, t, ok) => {
    let m;
    do m = await c.next(t);
    while (!ok(m));
    return m;
  };
  const [a, b, c] = [client('jamvoice'), client('jamvoice'), client('jamvoice')];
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
  await sleep(300);
  assert.equal(
    b.inbox.some((m) => m.t === 'play'),
    false
  ); // Lounge never hears of it
  c.send({ t: 'play' }); // stopped: a later latecomer gets none
  assert.equal((await a.next('play')).song, undefined);
  await c.next('play');
  b.send({ t: 'voice', joined: true, channel: jv });
  await b.next('click');
  await sleep(300);
  assert.equal(
    b.inbox.some((m) => m.t === 'play'),
    false
  );
  const d = client('jamvoice');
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
  await sleep(300);
  assert.equal(
    a.inbox.some((m) => m.t === 'play'),
    false
  );
  [a, b, c, d].forEach((x) => x.ws.close());
});

test(
  'song chat: jam:<song> takes messages only while that song is in the room (never a channel, never in the welcome), its history when the song is opened, the same limits and tools; deleting the song deletes its chat and frees its riffs',
  { timeout: 30000 },
  async () => {
    const http = (p, init) => fetch(`http://127.0.0.1:${worker.port}/room/songchat${p}`, init);
    const until = async (c, t, ok) => {
      let m;
      do m = await c.next(t);
      while (!ok(m));
      return m;
    };
    const [a, b] = [client('songchat', { ip: '198.51.100.60' }), client('songchat', { ip: '198.51.100.61' })];
    await a.join('alice', 'pw');
    const wa = await a.next('welcome');
    await b.join('bob', 'pw');
    await b.next('welcome');
    a.send({ t: 'jam', do: 'new', name: 'Riff' });
    const s = (await until(a, 'jamSong', (m) => m.song.name === 'Riff')).song.id,
      c = `jam:${s}`;
    for (const channel of ['jam:', 'jam:nope', `jam:${s}x`, `JAM:${s}`, 42]) a.send({ t: 'chat', channel, text: 'junk' }); // dropped: no such song
    a.send({ t: 'chat', channel: c, text: 'x'.repeat(5000) }); // a channel's limits: 4000 characters
    const first = (await b.next('chat')).msg; // live to everyone, like any channel's
    assert.deepEqual([first.channel, first.name, first.text.length], [c, 'alice', 4000]);
    b.send({ t: 'chat', channel: c, text: 'nice one', reply: { id: first.id, name: 'alice', text: 'xx' } });
    const reply = (await until(a, 'chat', (m) => m.msg.text === 'nice one')).msg;
    assert.deepEqual(reply.reply, { id: first.id, name: 'alice', text: 'xx' });
    b.send({ t: 'react', channel: c, id: first.id, emoji: '🔥' });
    assert.deepEqual((await until(a, 'update', (m) => m.msg.id === first.id)).msg.reactions, { '🔥': ['bob'] });
    a.send({ t: 'pin', channel: c, id: first.id, pinned: true });
    await until(a, 'update', (m) => m.msg.pinned);
    a.send({ t: 'pins', channel: c });
    assert.deepEqual(
      (await a.next('pins')).msgs.map((m) => m.id),
      [first.id]
    );
    a.send({ t: 'edit', channel: 'general', id: first.id, text: 'moved?' }); // a message stays in its own chat
    assert.match(await noticeLike(a, /gone/), /That message is gone/);
    a.send({ t: 'search', q: 'nice one' });
    assert.deepEqual(
      (await a.next('search')).results.map((r) => r.channel),
      [c]
    );
    // a riff into it: its ticket, then the message the bytes post
    a.send({ t: 'jam', do: 'riff', req: 1, channel: c, size: 1000, length: 1, peaks: [0.5] });
    const { ticket } = await until(a, 'jamTicket', (m) => m.req === 1);
    const { blob } = await (await http(`/jam/${ticket}`, { method: 'POST', body: audio(new Uint8Array(1000), 'mp3') })).json();
    assert.equal((await until(b, 'chat', (m) => m.msg.riff)).msg.channel, c);

    // a join: not a channel, no history of it (it comes with the song), and the orphan cleanup keeps its riff's audio
    const d = client('songchat', { ip: '198.51.100.62' });
    await d.join('dee', 'pw');
    const wd = await d.next('welcome');
    assert.deepEqual(wd.channels, ['general', 'random']);
    assert.deepEqual(Object.keys(wd.history), ['general', 'random']);
    assert.equal((await http(`/jam/blob/${blob}?key=${wa.jamKey}`)).status, 200, "the join's orphan cleanup kept the song chat's riff");
    d.send({ t: 'jam', do: 'open', song: s }); // opening the song: its chat's history first, then the song
    const hist = await d.next('jamChat');
    assert.deepEqual([hist.channel, hist.msgs.map((m) => m.text.slice(0, 8))], [c, ['x'.repeat(8), 'nice one', '🎸 Riff ']]);
    assert.equal((await d.next('jamSong')).song.id, s);
    // the chat history an open reads is rationed (10 a minute per member); the song itself always comes (the app has
    // already cleared the one it showed)
    for (let i = 0; i < 10; i++) d.send({ t: 'jam', do: 'open', song: s });
    for (let i = 0; i < 10; i++) assert.equal((await d.next('jamSong')).song.id, s);
    const chats = d.inbox.filter((m) => m.t === 'jamChat'); // the first was taken above
    assert.deepEqual([chats.length, chats.filter((m) => Array.isArray(m.msgs)).length], [10, 9]);
    assert.deepEqual(chats.at(-1), { t: 'jamChat', channel: c, rationed: true }, 'the 11th open of the minute: the song, its chat without history');
    assert.ok(!d.inbox.some((m) => m.t === 'notice'));

    // the chat ration per address, as in a channel
    for (let i = 0; i < 11; i++) d.send({ t: 'chat', channel: c, text: `m${i}` });
    assert.match(await noticeLike(d, /Slow down/), /too many messages/);

    // the song deleted: its chat goes (messages, pins, the riff's audio); later messages to it are dropped
    a.send({ t: 'jam', do: 'delsong', song: s });
    await until(b, 'jamSong', (m) => m.song.deleted);
    assert.equal((await http(`/jam/blob/${blob}?key=${wa.jamKey}`)).status, 404, "the song chat's riff went with the song");
    a.send({ t: 'chat', channel: c, text: 'gone?' });
    a.send({ t: 'pins', channel: c });
    a.send({ t: 'chat', channel: 'general', text: 'after' });
    assert.equal((await until(b, 'chat', (m) => m.msg.text !== 'm0' && !/^m\d/.test(m.msg.text))).msg.text, 'after');
    a.send({ t: 'search', q: 'nice one' });
    assert.deepEqual((await a.next('search')).results, [], 'its messages are deleted');
    a.send({ t: 'jam', do: 'new', name: 'Again' }); // another song starts with an empty chat
    const s2 = (await until(a, 'jamSong', (m) => m.song.name === 'Again')).song.id;
    b.send({ t: 'jam', do: 'open', song: s2 });
    assert.deepEqual((await b.next('jamChat')).msgs, []);
    assert.equal(
      a.inbox.some((m) => m.t === 'pins'),
      false
    );
    [a, b, d].forEach((x) => x.ws.close());
  }
);

test(
  "seamless reconnect: the same id back for its secret (resumed), over a socket not closed yet (voice, click and clip handed over) and after the room restarts (sockets gone, storage kept); never for an id in use, a wrong secret, junk or a kicked id; ids go on past it; a rejoin's click; a leave after it",
  { timeout: 120000 },
  async () => {
    const fs = require('fs'),
      os = require('os'),
      path = require('path');
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'pf-resume-'));
    const start = () => unstable_dev('worker.ts', { config: 'wrangler.toml', ip: '127.0.0.1', persistTo: dir, logLevel: 'error', experimental: { disableExperimentalWarning: true } });
    let w = await start();
    try {
      const at = (port) => (name, resume, key) => {
        const c = client('resumes', { port });
        c.send({ t: 'join', name, password: 'pw', ...(resume !== undefined && { resume }), ...(key && { key }) });
        return c;
      };
      let join = at(w.port);
      const a = join('alice'),
        wa = await a.next('welcome');
      const b = join('bob'),
        wb = await b.next('welcome');
      assert.match(wa.resume, /^[\w-]{36}$/);
      // a blip the room hasn't noticed: the new socket gets the id and a new secret, the old one is closed and out of the roster
      const a2 = join('alice', { id: wa.id, secret: wa.resume }),
        wa2 = await a2.next('welcome');
      assert.equal(wa2.id, wa.id);
      assert.notEqual(wa2.resume, wa.resume);
      assert.ok(wa2.resumed && !wa.resumed && !wb.resumed && wa.key);
      await a.closed;
      let roster;
      do roster = (await b.next('members')).members;
      while (roster.length !== 2 || b.inbox.some((m) => m.t === 'members'));
      assert.deepEqual(
        roster.map((m) => [m.id, m.name]),
        [
          [wa.id, 'alice'],
          [wb.id, 'bob']
        ]
      );
      // the spent secret, another member's id, a wrong secret, junk: a new id, nobody thrown out
      for (const resume of [
        { id: wa.id, secret: wa.resume },
        { id: wb.id, secret: wa2.resume },
        { id: wa.id, secret: 'x'.repeat(36) },
        { id: 1e308, secret: wa2.resume },
        { id: wa.id, secret: 7 },
        'junk',
        null
      ]) {
        const x = join('mallory', resume),
          wx = await x.next('welcome');
        assert.ok(wx.id > wb.id && !wx.resumed, JSON.stringify(resume));
        x.ws.close();
      }
      // alice runs a click in the lounge
      const click = { bpm: 120, beats: 4, at: Date.now() + 400 };
      a2.send({ t: 'voice', joined: true, channel: 'lounge' });
      await a2.next('click');
      a2.send({ t: 'click', ...click });
      await a2.next('click');
      a2.send({ t: 'clip', on: true });
      // another blip: the new socket keeps her voice channel and click, so bob's roster never shows her out of voice
      await sleep(300);
      b.inbox.length = 0; // the rosters so far
      const a2b = join('alice', { id: wa.id, secret: wa2.resume }),
        wa2b = await a2b.next('welcome');
      await a2.closed;
      await new Promise((r) => setTimeout(r, 300));
      const seen = b.inbox
        .filter((m) => m.t === 'members')
        .map((m) => m.members.find((x) => x.id === wa.id))
        .map((m) => m && [m.voice, m.clip]);
      assert.ok(seen.length && seen.every((v) => v?.join() === 'lounge,true'), JSON.stringify(seen));
      b.send({ t: 'voice', joined: true, channel: 'lounge' });
      assert.equal((await b.next('click')).bpm, 120); // hers, kept in the new socket
      b.send({ t: 'voice', joined: false });

      const k = join('kim', undefined, wa.key); // an admin (the maker's key): /ee's phrases are kept too
      await k.next('welcome');
      k.send({ t: 'admin', do: 'ee', op: 'add', phrase: 'purple monkey' });
      assert.deepEqual((await k.next('ee')).ee, ['purple monkey']);
      k.ws.close();
      // the room restarts (as a deploy does): every socket goes, the storage stays
      await w.stop();
      await Promise.all([a2b.closed, b.closed]);
      w = await start();
      join = at(w.port);
      const b2 = join('bob', { id: wb.id, secret: wb.resume }),
        wb2 = await b2.next('welcome');
      const a3 = join('alice', { id: wa.id, secret: wa2b.resume }, wa.key),
        wa3 = await a3.next('welcome');
      assert.deepEqual([wa3.id, wb2.id], [wa.id, wb.id]);
      const d = join('dave'),
        wd = await d.next('welcome');
      assert.ok(wd.id > wb.id + 7, 'ids go on past every one given out');
      assert.deepEqual(wd.ee, ['purple monkey']);
      // the click the room forgot: each app sends its own with its voice; the first back in the lounge sets it, the others get that
      b2.send({ t: 'voice', joined: true, channel: 'lounge', click: { bpm: 90, beats: 3, at: Date.now() } }); // first back: his
      assert.equal((await b2.next('click')).bpm, 90);
      a3.send({ t: 'voice', joined: true, channel: 'lounge', click: { ...click, id: wa.id } });
      assert.equal((await a3.next('click')).bpm, 90); // bob was back first: the lounge's click is his
      d.send({ t: 'voice', joined: true, channel: 'lounge', click: { bpm: 1000, beats: 3, at: Date.now() } }); // junk ignored: the lounge's
      assert.equal((await d.next('click')).bpm, 90);
      // a deliberate leave right after the resume: the next roster has her out of voice (apps hang up at once)
      await sleep(300);
      b2.inbox.length = 0;
      a3.send({ t: 'voice', joined: false });
      assert.equal((await b2.next('members')).members.find((m) => m.id === wa.id).voice, false);
      // kicked: the roster names who went (apps hang up at once), and the secret no longer gives that id back
      await sleep(300);
      b2.inbox.length = 0;
      a3.send({ t: 'admin', do: 'kick', id: wd.id });
      const kicked = await b2.next('members');
      assert.ok(kicked.gone === wd.id && !kicked.members.some((m) => m.id === wd.id), JSON.stringify(kicked));
      await d.closed;
      const d2 = join('dave', { id: wd.id, secret: wd.resume }),
        wd2 = await d2.next('welcome');
      assert.ok(wd2.id !== wd.id && !wd2.resumed);
      [a3, b2, d2].forEach((x) => x.ws.close());
    } finally {
      await w.stop();
    }
  }
);

test('channel topics and polls on the room server', async () => {
  const a = client('topics');
  const raw = []; // everything the clients get: a poll carries its maker's byKey on the server only
  {
    const take = a.ws.onmessage;
    a.ws.onmessage = (e) => {
      raw.push(String(e.data));
      take(e);
    };
  }
  await a.send({ t: 'join', name: 'alice', password: 'pw', ownerKey: 'poll-install-key-0123456789' });
  const wa = await a.next('welcome');
  const b = client('topics');
  {
    const take = b.ws.onmessage;
    b.ws.onmessage = (e) => {
      raw.push(String(e.data));
      take(e);
    };
  }
  await b.join('bob', 'pw');
  const wb = await b.next('welcome');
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
  const c = client('topics');
  await c.join('carol', 'pw');
  assert.deepEqual((await c.next('welcome')).topics, { general: 'kept' }); // stored with the room
  a.ws.close();
  b.ws.close();
  c.ws.close();
});

test('who (#541): a valid signed identity makes who the account (a:<id>); a bad one joins as a guest', async () => {
  const { identityOf } = await import('./identity.ts');
  const http = (p, body) => fetch(`http://127.0.0.1:${worker.port}${p}`, { method: 'POST', headers: { 'CF-Connecting-IP': '10.0.9.51' }, body: JSON.stringify(body) }).then((r) => r.json());
  const { token } = await http('/account/signup', { user: 'whoami', password: 'correct horse' });
  const aud = 'ws://ping.shittydev.com'; // the room's own origin: wrangler dev hands it wrangler.toml's route, over http (live: https, so wss)
  const { identity } = await http('/account/identity', { token, aud });
  const key = await (await fetch(`http://127.0.0.1:${worker.port}/account/identity-key`)).json();
  const { sub } = await identityOf(identity, aud, key);
  const elsewhere = (await http('/account/identity', { token, aud: 'ws://10.0.0.5:7777' })).identity;
  const [body, sig] = identity.split('.');
  const changed = `${body}.${sig[0] === 'A' ? 'B' : 'A'}${sig.slice(1)}`;
  const watch = client('who-signed');
  await watch.send({ t: 'join', name: 'watch', password: 'pw' });
  await watch.next('welcome');
  const join = async (name, ident) => {
    const c = client('who-signed');
    await c.send({ t: 'join', name, password: 'pw', ownerKey: `${name}-owner-key-0123456789`, ...(ident && { identity: ident }) });
    return (await c.next('welcome')).id;
  };
  const ids = { ok: await join('ann', identity), other: await join('bea', elsewhere), bad: await join('cat', changed), none: await join('dan') };
  let m;
  do m = (await watch.next('members')).members;
  while (m.length < 5);
  const who = (id) => m.find((x) => x.id === id).who;
  assert.equal(who(ids.ok), `a:${sub}`);
  for (const k of ['other', 'bad', 'none']) assert.match(who(ids[k]), /^g:[0-9a-f]{16}$/, k);
});

test('peek summary (#744): a signed-in peeker gets its read times and, per channel, the mentions after them; a guest only the newest times', async () => {
  const http = (p, body) => fetch(`http://127.0.0.1:${worker.port}${p}`, { method: 'POST', headers: { 'CF-Connecting-IP': '10.0.9.74' }, body: JSON.stringify(body) }).then((r) => r.json());
  const { token } = await http('/account/signup', { user: 'reader744', password: 'correct horse' });
  const { identity } = await http('/account/identity', { token, aud: 'ws://ping.shittydev.com' });
  const room = 'peek-summary';
  const ann = client(room);
  await ann.send({ t: 'join', name: 'ann', password: 'pw', ownerKey: 'ann-owner-key-0123456789', identity });
  await ann.next('welcome');
  const key = (await ann.next('peek')).peek;
  const bob = client(room);
  await bob.join('bob', 'pw');
  await bob.next('welcome');
  const say = async (channel, text) => {
    bob.send({ t: 'chat', channel, text });
    return (await ann.next('chat')).msg.ts;
  };
  const read = await say('general', '@ann before the read');
  ann.send({ t: 'read', reads: { general: read } });
  for (const t of ['@ann after', '@everyone too', '@annie is someone else', 'plain']) await say('general', t);
  await say('random', '@ann but never read here'); // no read time for #random: not counted
  const peek = (q = '') => fetch(`http://127.0.0.1:${worker.port}/room/${room}/peek?key=${key}${q}`).then((r) => r.json());
  const signed = await peek(`&id=${encodeURIComponent(identity)}`);
  assert.deepEqual(signed.reads, { general: read });
  assert.deepEqual(signed.mentions, { general: 2 });
  assert.ok(signed.latest.general > read && signed.latest.random);
  assert.deepEqual(Object.keys(await peek('&n=2')), ['latest']); // a guest (no identity): as before
  // rows already read don't spend the scan (PEEK_SCAN 5 here): one new message in a #general of 5 read ones, and the
  // @mention in #random is still counted
  const latest = signed.latest;
  ann.send({ t: 'read', reads: latest });
  await say('general', 'plain again');
  await say('random', '@ann after the read');
  assert.deepEqual((await peek(`&id=${encodeURIComponent(identity)}&n=3`)).mentions, { random: 1 });
  ann.ws.close();
  bob.ws.close();
});

test('access by who (#544): grants, the password only as a fallback, invite-only, revoke, the ration and the migration', async () => {
  const room = 'grants-room';
  const whoOf = (ownerKey) => 'g:' + require('crypto').createHash('sha256').update(`who:${room}:${ownerKey}`).digest('hex').slice(0, 16);
  const ok = (name) => `${name}-owner-key-0123456789`;
  const join = async (name, password, ip, more = {}) => {
    const c = client(room, { ip });
    await c.send({ t: 'join', name, password, ownerKey: ok(name), ...more });
    const w = await Promise.race([c.next('welcome'), c.next('error')]);
    return Object.assign(c, w.t === 'welcome' ? { id: w.id, key: w.key } : { error: w.msg });
  };
  const said = async (c, re) => noticeLike(c, re);
  const given = async (c, who) => assert.deepStrictEqual(await c.next('grant'), { t: 'grant', who });
  const notGiven = async (c, re) => assert.match((await c.next('grant')).error, re);
  const alice = await join('alice', 'pw', '10.1.0.1'); // makes it: admin, and a migration grant
  let bob = await join('bob', 'pw', '10.1.0.2'); // in by the password: a grant
  const list = async () => {
    alice.send({ t: 'admin', do: 'access' });
    return (await alice.next('access')).grants;
  };
  bob.ws.close();
  bob = await join('bob', 'pw', '10.1.0.2'); // the migration grant is written once
  const g1 = await list();
  assert.deepStrictEqual(
    g1.map((g) => [g.who, g.by]),
    [
      [whoOf(ok('alice')), 'admin'],
      [whoOf(ok('bob')), 'password']
    ]
  );
  // the password only for people without a grant: bob gets in with a wrong one, a stranger doesn't
  bob.ws.close();
  bob = await join('bob', 'nope', '10.1.0.2');
  assert.ok(bob.id, 'a grant needs no password');
  assert.equal((await join('mal', 'nope', '10.1.0.9')).error, 'Wrong password');
  // only admins remove the password; then the room is invite-only
  bob.send({ t: 'admin', do: 'password', password: '' });
  await said(bob, /Only room admins/);
  alice.send({ t: 'admin', do: 'password', password: '' });
  await said(bob, /removed the room password/);
  await said(alice, /removed the room password/);
  const peek = alice.inbox.filter((m) => m.t === 'peek').at(-1).peek; // the new key, sent before the notice
  assert.equal((await fetch(`http://127.0.0.1:${worker.port}/room/${room}/peek?key=${peek}`)).status, 200); // the rail dot still works
  assert.equal((await join('carol', 'pw', '10.1.0.3')).error, 'This room is invite-only. Ask someone in it for an invite or update Ping Floyd.');
  assert.equal((await join('carol', '', '10.1.0.3', { v: 2 })).error, 'This room is invite-only. Ask someone in it for an invite.');
  // a member gives access (invites: members, the default), and carol is in without a password
  bob.send({ t: 'grant', who: whoOf(ok('carol')) });
  await given(bob, whoOf(ok('carol')));
  const carol = await join('carol', '', '10.1.0.3');
  assert.ok(carol.id);
  carol.send({ t: 'grant', who: 'nobody' });
  await notGiven(carol, /isn't someone/);
  // revoked while still here: carol can't give herself access back
  const peekBefore = alice.inbox.filter((m) => m.t === 'peek').at(-1).peek;
  alice.send({ t: 'admin', do: 'revoke', who: whoOf(ok('carol')) });
  await said(alice, /access is removed/);
  // and her peek key with it: those here get a new one, carol doesn't (n: past the Worker's peek cache)
  const peekAfter = alice.inbox.filter((m) => m.t === 'peek').at(-1).peek;
  assert.notEqual(peekAfter, peekBefore);
  assert.ok(!carol.inbox.some((m) => m.t === 'peek' && m.peek === peekAfter));
  assert.equal((await fetch(`http://127.0.0.1:${worker.port}/room/${room}/peek?key=${peekBefore}&n=7`)).status, 403);
  assert.equal((await fetch(`http://127.0.0.1:${worker.port}/room/${room}/peek?key=${peekAfter}&n=7`)).status, 200);
  carol.send({ t: 'grant', who: whoOf(ok('carol')) });
  await notGiven(carol, /Only room admins can give access here/);
  // only admins, once switched
  alice.send({ t: 'admin', do: 'invites', invites: 'admins' });
  await said(bob, /only admins/);
  bob.send({ t: 'grant', who: whoOf(ok('dan')) });
  await notGiven(bob, /Only room admins can give access here/);
  alice.send({ t: 'grant', who: whoOf(ok('dan')) });
  await given(alice, whoOf(ok('dan')));
  // revoked, carol can't come back; a ban removes bob's
  carol.ws.close();
  assert.match((await join('carol', '', '10.1.0.3', { v: 2 })).error, /invite-only/);
  alice.send({ t: 'admin', do: 'ban', id: bob.id });
  await said(alice, /banned bob/);
  assert.deepStrictEqual(
    (await list()).map((g) => g.who),
    [whoOf(ok('alice')), whoOf(ok('dan'))]
  );
  // revokeall: nobody but an admin key gets in
  alice.send({ t: 'admin', do: 'revokeall' });
  await said(alice, /removed everyone's access/);
  assert.deepStrictEqual(await list(), []);
  assert.match((await join('dan', '', '10.1.0.4', { v: 2 })).error, /invite-only/);
  const again = await join('alice2', '', '10.1.0.1', { key: alice.key }); // the admin key still lets its holder in
  assert.ok(again.id);
});

test('access by who (#544): a member gives access at most 20 times a day', async () => {
  const room = 'grants-ration';
  const c = client(room, { ip: '10.1.1.1' });
  await c.send({ t: 'join', name: 'giver', password: 'pw', ownerKey: 'giver-owner-key-0123456789' });
  await c.next('welcome');
  const b = client(room, { ip: '10.1.1.2' });
  await b.send({ t: 'join', name: 'member', password: 'pw', ownerKey: 'member-owner-key-0123456789' });
  await b.next('welcome');
  const said = [];
  for (let i = 0; i < 21; i++) {
    b.send({ t: 'grant', who: `g:${i.toString(16).padStart(16, '0')}` });
    said.push((await b.next('grant')).error);
  }
  assert.deepStrictEqual([said.filter((t) => !t).length, said[20]], [20, "Slow down: you've given access to a lot of people today."]);
});

// Invites by identity (#547). account(user, ip): a signed identity for this room server
const tokens = new Map(); // user -> their session
const account = async (user, ip) => {
  const http = (p, body) => fetch(`http://127.0.0.1:${worker.port}${p}`, { method: 'POST', headers: { 'CF-Connecting-IP': ip }, body: JSON.stringify(body) }).then((r) => r.json());
  const { token } = await http('/account/signup', { user, password: 'correct horse' });
  tokens.set(user, token);
  return (await http('/account/identity', { token, aud: 'ws://ping.shittydev.com' })).identity;
};
const joinAs = async (room, name, ip, identity, password = 'pw') => {
  const c = client(room, { ip });
  await c.send({ t: 'join', v: 2, name, password, ownerKey: `${name}-owner-key-0123456789`, ...(identity && { identity }) });
  const w = await Promise.race([c.next('welcome'), c.next('error')]);
  if (w.t === 'error') return Object.assign(c, { error: w.msg });
  let me;
  do me = (await c.next('members')).members.find((m) => m.id === w.id);
  while (!me);
  return Object.assign(c, { id: w.id, who: me.who, mayInvite: w.mayInvite });
};

test('invite by who (#547): access in one room, the invite through a room you share, to that account only, and they join with no password', async () => {
  const bobId = await account('invited547', '10.3.0.2');
  const ann = await joinAs('inv-shared', 'ann', '10.3.0.1');
  const bob = await joinAs('inv-shared', 'bob', '10.3.0.2', bobId);
  const cat = await joinAs('inv-shared', 'cat', '10.3.0.3');
  const band = await joinAs('inv-band', 'ann', '10.3.0.1');
  assert.equal(band.mayInvite, true);
  assert.match((await joinAs('inv-band', 'bob', '10.3.0.2', bobId, '')).error, /password/i);
  band.send({ t: 'grant', who: bob.who });
  assert.deepStrictEqual(await band.next('grant'), { t: 'grant', who: bob.who });
  band.send({ t: 'grant', who: bob.who }); // access already: fine, and nothing is written
  assert.deepStrictEqual(await band.next('grant'), { t: 'grant', who: bob.who });
  ann.send({ t: 'invite', who: bob.who, room: 'INV-band' });
  assert.deepStrictEqual(await bob.next('invite'), { t: 'invite', from: ann.id, room: 'inv-band' });
  assert.deepStrictEqual(await ann.next('invited'), { t: 'invited', who: bob.who });
  assert.ok((await joinAs('inv-band', 'bob', '10.3.0.2', bobId, '')).id);
  // nobody else hears of it, nor of the room
  cat.send({ t: 'time', c: 1 });
  await cat.next('time');
  assert.ok(!cat.inbox.some((m) => m.t === 'invite' || JSON.stringify(m).includes('inv-band')));
});

test('invite by who (#547): a guest, someone not here, yourself and anything that is not a room name are refused; an address never goes through', async () => {
  const ann = await joinAs('inv-bad', 'ann', '10.3.1.1', await account('inviter547', '10.3.1.1'));
  const bob = await joinAs('inv-bad', 'bob', '10.3.1.2', await account('target547', '10.3.1.2'));
  const guest = await joinAs('inv-bad', 'gus', '10.3.1.3');
  const no = async (who, room, re) => {
    ann.send({ t: 'invite', who, room });
    assert.match((await ann.next('invited')).error, re);
  };
  await no(guest.who, 'band', /guest.*invite link/);
  await no('a:not-here', 'band', /aren't in the room/);
  await no(ann.who, 'band', /aren't in the room/);
  await no({ toString: 1 }, 'band', /aren't in the room/);
  for (const room of ['10.0.0.9:7777', 'wss://evil.example/room/x', 'evil.example', '', 'x'.repeat(41), 7, null, { a: 1 }]) await no(bob.who, room, /isn't a room/);
  bob.send({ t: 'time', c: 1 });
  await bob.next('time');
  assert.ok(!bob.inbox.some((m) => m.t === 'invite'));
});

test('invite by who (#547): 20 a day per person, whatever they reconnect as; every device of the account hears it', async () => {
  const annId = await account('many547', '10.3.2.1'),
    bobId = await account('devices547', '10.3.2.2');
  let ann = await joinAs('inv-ration', 'ann', '10.3.2.1', annId);
  const bob = await joinAs('inv-ration', 'bob', '10.3.2.2', bobId);
  const phone = await joinAs('inv-ration', 'bobphone', '10.3.2.3', bobId);
  const said = [];
  for (let i = 0; i < 21; i++) {
    if (i === 10) {
      ann.ws.close();
      ann = await joinAs('inv-ration', 'ann2', '10.3.2.9', annId);
    }
    ann.send({ t: 'invite', who: bob.who, room: `band-${i}` });
    said.push((await ann.next('invited')).error);
  }
  assert.deepStrictEqual([said.filter((t) => !t).length, said[20]], [20, "You've sent a lot of invites today: try again tomorrow."]);
  for (const c of [bob, phone]) assert.equal((await c.next('invite')).room, 'band-0');
});

test('invite by who (#547): the welcome says who may invite', async () => {
  const a = await joinAs('inv-may', 'ann', '10.3.3.1');
  const b = await joinAs('inv-may', 'bea', '10.3.3.2');
  assert.deepStrictEqual([a.mayInvite, b.mayInvite], [true, true]);
  a.send({ t: 'admin', do: 'invites', invites: 'admins' });
  await noticeLike(a, /only admins/i);
  b.ws.close();
  assert.equal((await joinAs('inv-may', 'bea', '10.3.3.2')).mayInvite, undefined);
  a.send({ t: 'admin', do: 'open', on: true });
  await noticeLike(a, /./);
  assert.equal((await joinAs('inv-may', 'eve', '10.3.3.4', null, '')).mayInvite, undefined);
});

test('a ban follows an account (#495): another device, another address; someone else signed in behind the same address gets in', async () => {
  const [bobId, catId] = [await account('banned495', '10.4.8.2'), await account('other495', '10.4.8.4')];
  const ann = await joinAs('ban-account', 'ann', '10.4.8.1');
  const bob = await joinAs('ban-account', 'bob', '10.4.8.2', bobId);
  ann.send({ t: 'admin', do: 'ban', id: bob.id });
  await noticeLike(ann, /banned bob/);
  assert.equal((await joinAs('ban-account', 'laptop', '10.4.8.3', bobId)).error, 'You are banned from this room.');
  assert.ok((await joinAs('ban-account', 'cat', '10.4.8.3', catId)).id);
});

// what waits for the account that identity is of, as its app asks; answered: rooms it answers first
const waiting = async (token, body = {}) =>
  (await (await fetch(`http://127.0.0.1:${worker.port}/account/invites`, { method: 'POST', headers: { 'CF-Connecting-IP': '10.4.9.9' }, body: JSON.stringify({ token, ...body }) })).json()).invites;

test('invite someone away (#548): access and an invite that waits for them, once per sender and room, gone when answered', async () => {
  const [annId, bobId] = [await account('sender548', '10.4.0.1'), await account('away548', '10.4.0.2')];
  const bob = await joinAs('later-shared', 'bob', '10.4.0.2', bobId);
  const who = bob.who;
  bob.ws.close();
  const ann = await joinAs('later-band', 'ann', '10.4.0.1', annId);
  const later = async (c, to) => {
    c.send({ t: 'grant', who: to, later: true });
    return c.next('grant');
  };
  const said = await later(ann, who);
  assert.deepStrictEqual(said, { t: 'grant', who });
  assert.deepStrictEqual(await later(ann, who), said, 'again: the newer takes its place');
  assert.deepStrictEqual(await waiting(tokens.get('away548')), [{ room: 'later-band', by: ann.who, name: 'ann' }]);
  // what became of it is never said: an account nobody has gets the same answer, and nothing waits for anyone else
  assert.deepStrictEqual(await later(ann, 'a:nobody-has-this'), { t: 'grant', who: 'a:nobody-has-this' });
  assert.deepStrictEqual(await waiting(tokens.get('sender548')), []);
  assert.deepStrictEqual(await waiting(tokens.get('sender548'), { answered: [{ room: 'later-band' }] }), [], "answering someone else's does nothing");
  assert.equal((await waiting(tokens.get('away548'))).length, 1);
  assert.ok((await joinAs('later-band', 'bob', '10.4.0.2', bobId, '')).id, 'they get in with no password');
  assert.deepStrictEqual(await waiting(tokens.get('away548'), { answered: [7, { a: 1 }, 'later-band', { room: 'later-band', by: 'a:someone-else' }] }).then((l) => l.length), 1);
  assert.deepStrictEqual(await waiting(tokens.get('away548'), { answered: [{ room: 'later-band', by: ann.who }] }), []);
});

test("invite someone away (#548): only a signed-in sender who may invite, only an account, 20 a day; a plain grant leaves nothing", async () => {
  const [annId, bobId] = [await account('rations548', '10.4.1.1'), await account('target548', '10.4.1.2')];
  const ann = await joinAs('later-no', 'ann', '10.4.1.1', annId);
  const who = (await joinAs('later-else', 'bob', '10.4.1.2', bobId)).who;
  const gus = await joinAs('later-no', 'gus', '10.4.1.3');
  const no = async (c, to, re) => {
    c.send({ t: 'grant', who: to, later: true });
    assert.match((await c.next('grant')).error, re);
  };
  await no(gus, who, /^Sign in to invite/);
  await no(ann, gus.who, /guest/);
  const left = () => waiting(tokens.get('target548'));
  assert.match((await joinAs('later-no', 'bob', '10.4.1.2', bobId, '')).error, /password/i, 'refused: no access either');
  ann.send({ t: 'admin', do: 'invites', invites: 'admins' });
  await noticeLike(ann, /only admins/i);
  const cat = await joinAs('later-no', 'cat', '10.4.1.4', await account('member548', '10.4.1.4'));
  await no(cat, who, /Only room admins/);
  ann.send({ t: 'grant', who, later: 'yes' });
  assert.equal((await ann.next('grant')).error, undefined);
  assert.deepStrictEqual(await left(), []);
  for (let i = 0; i < 20; i++) {
    ann.send({ t: 'grant', who, later: true });
    assert.equal((await ann.next('grant')).error, undefined);
  }
  await no(ann, who, /lot of invites today/);
  assert.equal((await left()).length, 1);
});

// Invite links (#545). inviteRoom(room, port?): join as a friend's app does, answering { id, key, links } or { error }
const inviteRoom = (room, port = worker.port) => {
  const ownerKey = (name) => `${name}-owner-key-0123456789`;
  const whoOf = (name) => 'g:' + require('crypto').createHash('sha256').update(`who:${room}:${ownerKey(name)}`).digest('hex').slice(0, 16);
  const join = async (name, ip, more = {}) => {
    const c = client(room, { ip, port });
    const raw = [];
    c.ws.addEventListener('message', ({ data }) => raw.push(String(data)));
    await c.send({ t: 'join', v: 2, name, password: '', ownerKey: ownerKey(name), ...more });
    const w = await Promise.race([c.next('welcome'), c.next('error')]);
    return Object.assign(c, { raw }, w.t === 'welcome' ? { id: w.id, key: w.key, links: w.links, resume: w.resume } : { error: w.msg });
  };
  // a new link's { code }, or the { error } that refused it
  const link = async (c) => {
    c.send({ t: 'link' });
    const { t, ...m } = await c.next('link');
    return m;
  };
  return { join, link, whoOf };
};
const DEAD = "That invite link doesn't work: it was used, it's over a week old, or it was taken back. Ask for a new one.";

test('invite links (#545): a link lets one person in, once, with access of their own; the code reaches nobody else', async () => {
  const { join, link, whoOf } = inviteRoom('links-once');
  const alice = await join('alice', '10.2.0.1', { password: 'pw' });
  assert.equal(alice.links, true, 'the welcome says the room makes links');
  const bob = await join('bob', '10.2.0.2', { password: 'pw' });
  const { code } = await link(bob); // a member, the default
  assert.match(code, /^[\w-]{22}$/);
  assert.notEqual((await link(bob)).code, code);
  // having access already (a grant, an admin key, the right password) leaves it unused
  bob.ws.close();
  assert.ok((await join('bob', '10.2.0.2', { inv: code })).id);
  assert.ok((await join('pat', '10.2.0.3', { inv: code, password: 'pw' })).id);
  assert.ok((await join('key', '10.2.0.3', { inv: code, key: alice.key })).id);
  // two at the same moment: one gets in
  const both = await Promise.all([join('carol', '10.2.0.4', { inv: code }), join('dan', '10.2.0.5', { inv: code })]);
  const [won, lost] = both[0].id ? [both[0], both[1]] : [both[1], both[0]];
  assert.ok(won.id);
  assert.equal(lost.error, DEAD);
  const name = won === both[0] ? 'carol' : 'dan';
  // the grant is the redeemer's, by whoever made the link; and a reconnect (with the used link still, or without) is in
  alice.send({ t: 'admin', do: 'access' });
  const { grants } = await alice.next('access');
  assert.deepEqual(
    grants.filter((g) => g.who === whoOf(name)).map((g) => g.by),
    [whoOf('bob')]
  );
  won.ws.close();
  const again = await join(name, '10.2.0.4', { inv: code });
  assert.ok(again.id);
  again.ws.close();
  assert.ok((await join(name, '10.2.0.4')).id);
  assert.equal((await join('eve', '10.2.0.6', { inv: code })).error, DEAD);
  // nobody but bob was ever sent it, nor its hash
  const hash = require('crypto').createHash('sha256').update(code).digest('hex');
  for (const c of [alice, won, lost, again]) assert.ok(!c.raw.some((r) => r.includes(code) || r.includes(hash)));
});

test('invite links (#545): a guessed or used code counts as a wrong password for the lockout, in an invite-only room too', async () => {
  const { join, link } = inviteRoom('links-guess');
  const alice = await join('alice', '10.2.1.1', { password: 'pw' });
  const { code } = await link(alice);
  alice.send({ t: 'admin', do: 'password', password: '' });
  await noticeLike(alice, /removed the room password/);
  for (const inv of ['x', 'A'.repeat(22), `${code}A`, { toString: 1 }, 7]) assert.equal((await join('mal', '10.2.1.9', { inv })).error, DEAD, String(typeof inv));
  assert.equal((await join('mal', '10.2.1.9', { inv: code })).error, 'Too many wrong passwords. Wait a minute, then try again.');
  assert.ok((await join('bob', '10.2.1.2', { inv: code })).id, 'the lockout left the link unused');
  // no link at all says invite-only and counts for nothing
  for (let i = 0; i < 6; i++) assert.match((await join('eve', '10.2.1.8')).error, /invite-only/);
});

test('invite links (#545): who may make one, and a link stops with its maker: revoked, banned, no longer admin, only admins invite, everyone removed', async () => {
  const { join, link, whoOf } = inviteRoom('links-maker');
  const alice = await join('alice', '10.2.2.1', { password: 'pw' });
  const admin = async (msg, re) => (alice.send({ t: 'admin', ...msg }), noticeLike(alice, re));
  let bob = await join('bob', '10.2.2.2', { password: 'pw' });
  let ip = 10;
  const works = async (code) => {
    const c = await join(`new${++ip}`, `10.2.2.${ip}`, { inv: code });
    c.ws.close();
    return c.id ? true : assert.equal(c.error, DEAD) ?? false;
  };
  // revoked: his link can't let him, or anyone, back in; nor can he make another
  let { code } = await link(bob);
  await admin({ do: 'revoke', who: whoOf('bob') }, /access is removed/);
  assert.equal((await link(bob)).error, 'Only people with access to this room can invite.');
  bob.ws.close();
  assert.equal((await join('bob', '10.2.2.2', { inv: code })).error, DEAD);
  assert.equal(await works(code), false);
  // only admins invite: members' links wait, admins' work
  bob = await join('bob', '10.2.2.2', { password: 'pw' });
  ({ code } = await link(bob));
  const mine = (await link(alice)).code;
  await admin({ do: 'invites', invites: 'admins' }, /only admins/);
  await noticeLike(bob, /only admins/);
  assert.equal((await link(bob)).error, 'Only room admins can invite here.');
  assert.equal(await works(code), false);
  assert.equal(await works(mine), true);
  // an admin's link, once they aren't admin
  await admin({ do: 'admin', id: bob.id }, /now an admin/);
  await bob.next('key');
  await noticeLike(bob, /now an admin/);
  ({ code } = await link(bob));
  const second = (await link(bob)).code;
  assert.equal(await works(code), true);
  await admin({ do: 'unadmin', id: bob.id }, /no longer an admin/);
  await noticeLike(bob, /no longer an admin/);
  assert.equal(await works(second), false);
  await admin({ do: 'invites', invites: 'members' }, /let members/);
  await noticeLike(bob, /let members/);
  // everyone's access removed: every open link goes, an admin's too
  const [his, hers] = [(await link(bob)).code, (await link(alice)).code];
  await admin({ do: 'revokeall' }, /removed everyone's access/);
  assert.deepEqual([await works(his), await works(hers)], [false, false]);
  // banned: his link stops, and a link someone else gave him doesn't let him in from another address
  bob.ws.close();
  bob = await join('bob', '10.2.2.2', { password: 'pw' });
  const [banned, given] = [(await link(bob)).code, (await link(alice)).code];
  await admin({ do: 'ban', id: bob.id }, /banned bob/);
  assert.equal(await works(banned), false);
  assert.equal((await join('bob', '10.2.2.2', { inv: given })).error, 'You are banned from this room.');
  assert.equal((await join('bob', '10.2.2.3', { inv: given })).error, 'You are banned from this room.');
  await admin({ do: 'unban' }, /can join again/);
  assert.ok((await join('bob', '10.2.2.4', { inv: given })).id, 'and it was never used up');
});

test('a ban follows the person (#495): from another address too, whatever would let them in; nobody else is refused', async () => {
  const room = 'ban-person';
  const { join, link, whoOf } = inviteRoom(room);
  const refused = async (ip, more) => assert.equal((await join('bob', ip, more)).error, 'You are banned from this room.', JSON.stringify(more));
  const alice = await join('alice', '10.4.9.1', { password: 'pw' });
  const { code } = await link(alice);
  const phone = await join('bobs phone', '10.4.9.6', { password: 'pw', ownerKey: 'bob-owner-key-0123456789' });
  const resume = { id: phone.id, secret: phone.resume };
  phone.ws.close();
  const bob = await join('bob', '10.4.9.2', { password: 'pw' });
  alice.send({ t: 'admin', do: 'ban', id: bob.id });
  await noticeLike(alice, /banned bob/);
  await refused('10.4.9.2', { password: 'pw' }); // the address, as before
  await refused('10.4.9.3', { password: 'pw' });
  await refused('10.4.9.3', { inv: code });
  await refused('10.4.9.3', { password: 'pw', lite: {} });
  await refused('10.4.9.6', { password: 'pw', resume }); // another device's way back
  await refused('10.4.9.3', { password: 'pw', name: 'someone new', who: whoOf('cat') }); // what an app claims counts for nothing
  alice.send({ t: 'grant', who: whoOf('bob') });
  assert.equal((await alice.next('grant')).error, undefined);
  await refused('10.4.9.3'); // access given since
  alice.send({ t: 'admin', do: 'open', open: true });
  await noticeLike(alice, /let anyone join/);
  await refused('10.4.9.3');
  // not banned: someone else where they tried from, and two people whose apps send no key
  const cat = await join('cat', '10.4.9.3', { password: 'pw' });
  assert.ok(cat.id);
  assert.ok((await join('old app', '10.4.9.4', { ownerKey: undefined })).id);
  const old = await join('older app', '10.4.9.5', { ownerKey: undefined });
  alice.send({ t: 'admin', do: 'ban', id: old.id });
  await noticeLike(alice, /banned older app/);
  assert.ok((await join('third app', '10.4.9.7', { ownerKey: undefined })).id, 'one with no key is banned by address only');
  alice.send({ t: 'admin', do: 'unban' });
  await noticeLike(alice, /can join again/);
  assert.ok((await join('bob', '10.4.9.3', { password: 'pw' })).id);
});

test('invite links (#545): an open room, a guest with no key, a room that was never made, and one deleted and made again', async () => {
  const room = 'links-rooms';
  const { join, link } = inviteRoom(room);
  assert.equal((await join('eve', '10.2.3.9', { inv: 'A'.repeat(22), password: 'x' })).error, DEAD); // and no room is made
  const alice = await join('alice', '10.2.3.1', { password: 'pw' });
  assert.ok(alice.key, 'the first with a password makes it');
  const { code } = await link(alice);
  alice.send({ t: 'admin', do: 'open', open: true });
  await noticeLike(alice, /let anyone join/);
  // in only because it's open: can't invite, and the reason says what to do
  const walkin = await join('walkin', '10.2.3.2');
  assert.equal((await link(walkin)).error, 'This room is open: anyone can join it by its name, with no link.');
  // a link redeemed while it's open still gives access that lasts
  const bob = await join('bob', '10.2.3.3', { inv: code });
  assert.ok(bob.id);
  bob.ws.close();
  alice.send({ t: 'admin', do: 'open', open: false });
  await noticeLike(alice, /back on/);
  assert.ok((await join('bob', '10.2.3.3')).id);
  assert.equal((await join('walkin2', '10.2.3.2')).error, 'Wrong password');
  // an app that sends no owner key has no identity to give access to: refused, the link unused
  const left = (await link(alice)).code;
  assert.equal((await join('nokey', '10.2.3.4', { inv: left, ownerKey: undefined })).error, DEAD);
  // deleted: its links go with it
  alice.send({ t: 'admin', do: 'deleteroom' });
  await alice.closed;
  assert.equal((await join('carol', '10.2.3.5', { inv: left })).error, DEAD);
  assert.ok((await join('mallory', '10.2.3.6', { password: 'new' })).key);
  assert.equal((await join('carol', '10.2.3.5', { inv: left })).error, DEAD);
});

test('invite links (#545): 20 a day per person, even sent all at once; a link ends after its week', async () => {
  const w = await unstable_dev('worker.ts', { config: 'wrangler.toml', ip: '127.0.0.1', persist: false, logLevel: 'error', vars: { LINK_MS: '1500' }, experimental: { disableExperimentalWarning: true } });
  try {
    const { join, link } = inviteRoom('links-ration', w.port);
    const alice = await join('alice', '10.2.4.1', { password: 'pw' });
    const late = (await link(alice)).code;
    await sleep(1600);
    assert.equal((await join('bob', '10.2.4.2', { inv: late })).error, DEAD);
    const got = await Promise.all(Array.from({ length: 22 }, () => link(alice)));
    assert.deepEqual([got.filter((g) => g.code).length, got.at(-1).error], [20, "You've made a lot of invite links today: try again tomorrow."]);
  } finally {
    await w.stop();
  }
});

test('one account is one person (#560): its devices share a name; joining voice on one moves it from the other, which stays in the room', async () => {
  const { identityOf } = await import('./identity.ts');
  const http = (p, body, ip = '10.0.9.61') => fetch(`http://127.0.0.1:${worker.port}${p}`, { method: 'POST', headers: { 'CF-Connecting-IP': ip }, body: JSON.stringify(body) }).then((r) => r.json());
  const aud = 'ws://ping.shittydev.com'; // the room's own origin under wrangler dev (see the #541 test)
  const mac = await http('/account/signup', { user: 'twodev', password: 'correct horse', device: 'Mac app' });
  const win = await http('/account/login', { user: 'twodev', password: 'correct horse', device: 'Windows app' });
  const idOf = async (token) => (await http('/account/identity', { token, aud })).identity;
  const join = async (name, identity, ip, ownerKey = 'shared-owner-key-0123456789') => {
    const c = client('two-devices', { ip });
    await c.send({ t: 'join', name, password: 'pw', ownerKey, ...(identity && { identity }) }); // a synced ownerKey: the same on both
    const w = await c.next('welcome', 3000);
    return Object.assign(c, { id: w?.id, error: !w && (await c.next('error', 1000))?.msg });
  };
  const a = await join('ann', await idOf(mac.token), '10.0.9.62');
  const b = await join('ann', await idOf(win.token), '10.0.9.62'); // the same household: one address too
  assert.ok(a.id && b.id && a.id !== b.id, 'both devices are in, under one name');
  const key = await (await fetch(`http://127.0.0.1:${worker.port}/account/identity-key`)).json();
  const sub = (await identityOf(await idOf(mac.token), aud, key)).sub;
  let m;
  do m = (await a.next('members')).members;
  while (m.length < 2);
  assert.deepStrictEqual(
    m.map((x) => [x.who, x.device]),
    [
      [`a:${sub}`, 'Mac app'],
      [`a:${sub}`, 'Windows app']
    ]
  );
  assert.equal((await join('ann', undefined, '10.0.9.63', 'other-owner-key-0123456789')).error, 'Someone here is already called ann.'); // anyone else still can't
  a.send({ t: 'voice', joined: true, channel: 'lounge' });
  do m = (await b.next('members')).members;
  while (m.find((x) => x.id === a.id).voice !== 'lounge');
  b.send({ t: 'voice', joined: true, channel: 'lounge' });
  assert.deepStrictEqual(await a.next('moved'), { t: 'moved' });
  let r;
  do r = await a.next('members');
  while (r.members.find((x) => x.id === b.id).voice !== 'lounge');
  assert.equal(r.members.find((x) => x.id === a.id).voice, false); // out of voice, still here
  assert.equal(r.gone, a.id); // so friends hang up on it at once
  const c = await join('cat', undefined, '10.0.9.64', 'cat-owner-key-0123456789'); // guests: never moved
  const d = await join('dan', undefined, '10.0.9.64', 'dan-owner-key-0123456789');
  c.send({ t: 'voice', joined: true, channel: 'lounge' });
  d.send({ t: 'voice', joined: true, channel: 'lounge' });
  do m = (await c.next('members')).members;
  while (m.filter((x) => x.voice === 'lounge').length < 3);
  assert.equal(await c.next('moved', 300), undefined);
});

test('room admin follows the account (#749): an admin key joining signed in records it; its other device is admin with no key; removing admin clears both; a guest with no key is not', async () => {
  const http = (p, body) => fetch(`http://127.0.0.1:${worker.port}${p}`, { method: 'POST', headers: { 'CF-Connecting-IP': '10.0.9.71' }, body: JSON.stringify(body) }).then((r) => r.json());
  const aud = 'ws://ping.shittydev.com'; // the room's own origin under wrangler dev (see the #541 test)
  const mac = await http('/account/signup', { user: 'admin749', password: 'correct horse', device: 'Mac app' });
  const win = await http('/account/login', { user: 'admin749', password: 'correct horse', device: 'Windows app' });
  const idOf = async (token) => (await http('/account/identity', { token, aud })).identity;
  const join = async (name, more, ip = '10.0.9.72') => {
    const c = client('acct-admin', { ip });
    await c.send({ t: 'join', name, password: 'pw', ownerKey: `${name}-owner-key-0123456789`, ...more });
    return Object.assign(c, await c.next('welcome'));
  };
  // the next roster c gets that ok passes, as { id: admin }
  const admins = async (c, ok) => {
    let r;
    do r = Object.fromEntries((await c.next('members')).members.map((x) => [x.id, x.admin]));
    while (!ok(r));
    return r;
  };
  const maker = await join('ann'); // a guest makes the room: its key only
  assert.match(maker.key, /^[0-9a-f-]{36}$/);
  maker.ws.close();
  await maker.closed;
  const a = await join('ann', { key: maker.key, identity: await idOf(mac.token) }); // the key, now signed in: recorded
  const b = await join('ann', { identity: await idOf(win.token) }, '10.0.9.73'); // the account's other device: no key
  const g = await join('gus', {}, '10.0.9.74'); // a guest, no key
  let r = await admins(a, (r) => g.id in r);
  assert.deepStrictEqual([r[a.id], r[b.id], r[g.id]], [true, true, false]);
  assert.equal(b.key, undefined); // admin by the account, not a key
  a.send({ t: 'admin', do: 'admin', id: g.id });
  await g.next('key');
  g.send({ t: 'admin', do: 'unadmin', id: b.id }); // taken from one device: from the account and every key it came with
  await noticeLike(a, /ann is no longer an admin/);
  r = await admins(g, (r) => !r[a.id]);
  assert.deepStrictEqual([r[a.id], r[b.id], r[g.id]], [false, false, true]);
  a.ws.close();
  b.ws.close();
  await Promise.all([a.closed, b.closed]);
  const a2 = await join('ann', { key: maker.key, identity: await idOf(mac.token) }); // the old key no longer works either
  const b2 = await join('ann', { identity: await idOf(win.token) }, '10.0.9.73');
  r = await admins(g, (r) => a2.id in r && b2.id in r);
  assert.deepStrictEqual([r[a2.id], r[b2.id]], [false, false]);
  for (const c of [a2, b2, g]) c.ws.close();
  // removed from a device holding the account's key but signed out now: the account loses it too, on every device
  const join2 = async (name, more, ip) => {
    const c = client('acct-admin2', { ip });
    await c.send({ t: 'join', name, password: 'pw', ownerKey: `${name}-owner-key-0123456789`, ...more });
    return Object.assign(c, await c.next('welcome'));
  };
  const m = await join2('ann', { identity: await idOf(mac.token) }, '10.0.9.75'); // makes it signed in: key and account
  const w = await join2('ann', { identity: await idOf(win.token) }, '10.0.9.76');
  const out = await join2('ann-out', { key: m.key }, '10.0.9.77'); // the same key, signed out
  r = await admins(m, (r) => out.id in r);
  assert.deepStrictEqual([r[m.id], r[w.id], r[out.id]], [true, true, true]);
  w.send({ t: 'admin', do: 'unadmin', id: out.id });
  r = await admins(m, (r) => !r[out.id]);
  assert.deepStrictEqual([r[m.id], r[w.id], r[out.id]], [false, false, false]);
  for (const c of [m, w, out]) c.ws.close();
});

test('a lite join (#542) writes 1 row (nextId): no resume row, no alarm move, no cleanup; a full join right after writes 2 (its resume and nextId): the idle alarm moves at most once a day. A lite welcome sends at most 50 messages a channel, the newest; 10 rooms take lite joins from one address', async () => {
  const fs = require('fs'),
    os = require('os'),
    path = require('path');
  const { DatabaseSync } = require('node:sqlite');
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'pf-lite-'));
  const w = await unstable_dev('worker.ts', { config: 'wrangler.toml', ip: '127.0.0.1', persist: true, persistTo: dir, logLevel: 'error', experimental: { disableExperimentalWarning: true } });
  // the room's rows (every table: chat, resumes, the kv, the alarm), each as text, read from workerd's SQLite file
  const rows = () => {
    const at = path.join(dir, 'v3/do/ping-floyd-Room');
    const files = fs.readdirSync(at).filter((f) => /^[0-9a-f]{64}\.sqlite$/.test(f));
    assert.equal(files.length, 1);
    const db = new DatabaseSync(path.join(at, files[0]), { readOnly: true });
    const all = db
      .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")
      .all()
      .flatMap(({ name }) => {
        const q = db.prepare(`SELECT * FROM "${name}"`);
        q.setReadBigInts(true); // the alarm's time
        return q.all().map((r) => name + JSON.stringify(r, (k, v) => (typeof v === 'bigint' ? String(v) : v)));
      });
    db.close();
    return new Set(all);
  };
  // rows written: each changed row is one gone and one new
  const written = (before, after) => Math.max([...after].filter((r) => !before.has(r)).length, [...before].filter((r) => !after.has(r)).length);
  const c = (ip, room = 'lite') => client(room, { port: w.port, ip });
  const open = [];
  const lite = async (x, name, since) => {
    open.push(x);
    await x.send({ t: 'join', name, password: 'pw', lite: { since } });
    return x.next('welcome');
  };
  try {
    const a = c(undefined); // loopback: no quota object, so the room's is the only SQLite file
    open.push(a);
    await a.join('alice', 'pw'); // makes the room (and sets its alarm)
    await a.next('welcome');
    await a.next('events'); // the join's last message
    let before = rows();
    assert.equal((await lite(c('198.51.100.91'), 'bob', {})).resume, undefined);
    assert.equal(written(before, rows()), 1);
    before = rows();
    const d = c('198.51.100.92');
    open.push(d);
    await d.join('dan', 'pw');
    await d.next('events');
    assert.equal(written(before, rows()), 2);

    // 55 messages from 6 addresses (10 each: the per-address rate), one at a time
    const xs = [a];
    for (let i = 1; i < 6; i++) {
      const x = c(`198.51.100.${110 + i}`);
      open.push(x);
      await x.join(`m${i}`, 'pw');
      await x.next('welcome');
      xs.push(x);
    }
    let last;
    for (let i = 0; i < 55; i++) {
      xs[Math.floor(i / 10)].send({ t: 'chat', channel: 'general', text: `t${i}` });
      while ((last = (await a.next('chat')).msg).text !== `t${i}`);
    }
    const wl = await lite(c('198.51.100.120'), 'lee', { general: 0 });
    assert.deepEqual(
      wl.history.general.map((m) => m.text),
      Array.from({ length: 50 }, (_, i) => `t${i + 5}`)
    );
    assert.deepEqual(wl.latest, { general: last.ts });
    // a lite join never makes a room; 10 rooms (made by full joins from loopback: ROOMS_MADE) take lite joins from one address
    const none = c('198.51.100.121', 'lite-none');
    open.push(none);
    await none.send({ t: 'join', name: 'lee', password: 'pw', lite: {} });
    assert.equal((await none.next('error')).msg, 'No such room.');
    for (let i = 0; i < 10; i++) {
      const m = c(undefined, `lite-${i}`);
      open.push(m);
      await m.join('maker', 'pw');
      await m.next('welcome');
    }
    const rooms = await Promise.all(Array.from({ length: 10 }, async (_, i) => (await lite(c('198.51.100.121', `lite-${i}`), 'lee', {})).lite));
    assert.deepEqual(rooms, Array(10).fill(true));
  } finally {
    for (const x of open) x.ws.close();
    await w.stop();
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test(
  'offline (#610): a signed-in account that leaves is listed as Offline (name, picture, time last seen), at most OFFLINE_MAX, guests never; a join writes once a day per account, a close each time; Leave, kick and ban forget it',
  { timeout: 60000 },
  async () => {
    const fs = require('fs'),
      os = require('os'),
      path = require('path');
    const { DatabaseSync } = require('node:sqlite');
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'pf-offline-'));
    const w = await unstable_dev('worker.ts', {
      config: 'wrangler.toml',
      ip: '127.0.0.1',
      persist: true,
      persistTo: dir,
      logLevel: 'error',
      vars: { OFFLINE_MAX: '2', JOIN_LIMIT: '100' }, // every socket here is loopback: one address's joins
      experimental: { disableExperimentalWarning: true }
    });
    // the room's rows, as the lite test reads them (one SQLite file: every socket is loopback, so no quota object)
    const rows = () => {
      const at = path.join(dir, 'v3/do/ping-floyd-Room');
      const [file] = fs.readdirSync(at).filter((f) => /^[0-9a-f]{64}\.sqlite$/.test(f));
      const db = new DatabaseSync(path.join(at, file), { readOnly: true });
      const all = db
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")
        .all()
        .flatMap(({ name }) => {
          const q = db.prepare(`SELECT * FROM "${name}"`);
          q.setReadBigInts(true);
          return q.all().map((r) => name + JSON.stringify(r, (k, v) => (typeof v === 'bigint' ? String(v) : v)));
        });
      db.close();
      return new Set(all);
    };
    const written = (before, after) => Math.max([...after].filter((r) => !before.has(r)).length, [...before].filter((r) => !after.has(r)).length);
    const seenRows = () => [...rows()].filter((r) => r.startsWith('seen{'));
    const http = (p, body, ip) => fetch(`http://127.0.0.1:${w.port}${p}`, { method: 'POST', headers: { 'CF-Connecting-IP': ip }, body: JSON.stringify(body) }).then((r) => r.json());
    const aud = 'ws://ping.shittydev.com'; // the room's own origin under wrangler dev (see the #541 test)
    const account = async (user, ip) => (await http('/account/identity', { token: (await http('/account/signup', { user, password: 'correct horse' }, ip)).token, aud }, ip)).identity;
    const open = [];
    const join = async (name, identity, ip) => {
      const c = client('offline', { port: w.port, ip });
      open.push(c);
      await c.send({ t: 'join', name, password: 'pw', ownerKey: `${name}-owner-key-0123456789`, ...(identity && { identity }) });
      const welcome = await c.next('welcome');
      await c.next('events'); // the join's last message
      return Object.assign(c, { id: welcome.id, welcome });
    };
    const day = Math.floor(Date.now() / 864e5) * 864e5;
    try {
      const watch = await join('watch'); // a guest, and the room's admin
      assert.deepEqual(watch.welcome.offline, []);
      const [annId, bobId, cyId] = [await account('ann610', '10.0.61.1'), await account('bob610', '10.0.61.2'), await account('cy610', '10.0.61.3')];
      // a signed-in first join of the day writes its seen row besides a guest's 2 (its resume and nextId), and here the
      // room's copy of the Accounts key (idkey: once per room, #541), and in by the password its grant (#544's migration)
      let before = rows();
      const ann = await join('ann', annId);
      assert.equal(written(before, rows()), 5);
      let m;
      do m = (await watch.next('members')).members.find((x) => x.id === ann.id);
      while (!m);
      const { who } = m;
      const pic = 'data:image/jpeg;base64,/9j/AA==';
      ann.send({ t: 'avatar', pic });
      await watch.next('avatar');
      ann.ws.close();
      const off = await watch.next('offline');
      assert.deepEqual(off, { t: 'offline', who, name: 'ann', pic, seen: off.seen });
      assert.ok(off.seen > day && off.seen <= Date.now(), 'the time, not the UTC day: the page counts local days'); // #765 (14)
      assert.equal(seenRows().length, 1);
      // again the same day: no seen write at the join (it writes what a guest's does); its close writes the time it left (#765)
      before = rows();
      const ann2 = await join('ann', annId);
      assert.equal(written(before, rows()), 2);
      assert.deepEqual(ann2.welcome.offline, []); // here: not Offline
      await sleep(2100); // LIMITS.avatar: one a 2 s per address
      ann2.send({ t: 'avatar', pic }); // as the app does after each join
      await watch.next('avatar');
      const kept = seenRows();
      ann2.ws.close();
      const left = (await watch.next('offline')).seen;
      assert.notDeepEqual(seenRows(), kept);
      assert.ok(
        seenRows().some((r) => r.includes(`"seen":"${left}"`)),
        'the stored time is the one sent'
      );
      // a guest who leaves is never Offline
      const gus = await join('gus');
      gus.ws.close();
      assert.equal(await watch.next('offline', 500), undefined);
      // at most OFFLINE_MAX (2 here), last seen first
      for (const [name, id] of [
        ['bob', bobId],
        ['cy', cyId]
      ]) {
        const x = await join(name, id);
        x.ws.close();
        await watch.next('offline');
      }
      const late = await join('late');
      assert.equal(late.welcome.offline.length, 2);
      assert.ok(late.welcome.offline.every((r) => r.seen > day && !r.who.startsWith('g:')));
      // Leave forgets at once, and its close lists nothing
      const ann3 = await join('ann', annId);
      await ann3.send({ t: 'leave' });
      ann3.ws.close();
      assert.equal(await watch.next('offline', 500), undefined);
      assert.ok(!seenRows().some((r) => r.includes(who)));
      // so do kick and ban (the admin's; a ban from another address: not watch's own connection)
      for (const [name, id, how, ip] of [
        ['bob', bobId, 'kick'],
        ['cy', cyId, 'ban', '10.0.61.9']
      ]) {
        const x = await join(name, id, ip);
        watch.send({ t: 'admin', do: how, id: x.id });
        await x.closed;
        await noticeLike(watch, how === 'ban' ? /banned/ : /removed/);
      }
      assert.deepEqual((await join('last')).welcome.offline, []);
      // Leave with another device of the account here: that device's close doesn't bring it back
      const [mac, phone] = [await join('ann', annId), await join('ann-phone', annId)];
      await mac.send({ t: 'leave' });
      mac.ws.close();
      phone.ws.close();
      assert.equal(await watch.next('offline', 1000), undefined);
    } finally {
      for (const x of open) x.ws.close();
      await w.stop();
      fs.rmSync(dir, { recursive: true, force: true });
    }
  }
);

test('jam req and batch (room server): req echoed to the sender only and on a refusal; a batch is one broadcast, one ration unit, all or none', async () => {
  const a = client('jamreq');
  await a.join('alice', 'pw');
  await a.next('welcome');
  const b = client('jamreq');
  await b.join('bob', 'pw');
  await b.next('welcome');
  a.send({ t: 'jam', do: 'new', name: 'R' });
  const song = (await a.next('jamSong')).song.id;
  await b.next('jamSong');
  a.send({ t: 'jam', do: 'addtrack', song, req: 7 });
  const [ma, mb] = [await a.next('jamSong'), await b.next('jamSong')];
  assert.deepEqual([ma.req, mb.req, ma.song.tracks.length], [7, undefined, 1]);
  a.send({ t: 'jam', do: 'edit', song, name: 'x', req: 2 ** 31 + 1 });
  assert.equal('req' in (await a.next('jamSong')), false, 'a req out of range is ignored');
  await b.next('jamSong');
  a.send({ t: 'jam', do: 'edit', song: 'nope', req: 9 });
  const n = await a.next('notice');
  assert.deepEqual([n.text, n.req], ['That song is gone.', 9]);
  a.send({ t: 'jam', do: 'batch', song, req: 11, ops: [{ do: 'edit', name: 'Y' }, { do: 'addtrack' }] });
  const [ba, bb] = [await a.next('jamSong'), await b.next('jamSong')];
  assert.deepEqual([ba.req, bb.req, ba.song.name, ba.song.tracks.length, bb.song.tracks.length], [11, undefined, 'Y', 2, 2]);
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
  a.send({ t: 'jam', do: 'batch', song, ops: [{ do: 'delsong' }] });
  assert.match((await a.next('notice')).text, /can't go in a batch/);
  a.send({ t: 'jam', do: 'open', song });
  assert.equal((await a.next('jamSong')).song.name, 'Y', 'refused batches changed nothing');
  // one ration unit each: LIMITS.jamEdit is 20 in 10 s, so new + 19 two-op batches pass and the next is refused
  const c = client('jamreq2');
  await c.join('cat', 'pw');
  await c.next('welcome');
  c.send({ t: 'jam', do: 'new', name: 'L' });
  const s2 = (await c.next('jamSong')).song.id;
  for (let i = 0; i < 19; i++)
    c.send({
      t: 'jam',
      do: 'batch',
      song: s2,
      ops: [
        { do: 'edit', name: 'n' + i },
        { do: 'edit', name: 'm' + i }
      ]
    });
  for (let i = 0; i < 19; i++) await c.next('jamSong');
  c.send({ t: 'jam', do: 'batch', song: s2, ops: [{ do: 'edit', name: 'z' }] });
  assert.match((await c.next('notice')).text, /Slow down/);
});

test("renaming a text channel costs the rows it rewrites (#667): refused before anything changes when the sender's day or the room's can't take it", async () => {
  const w = await unstable_dev('worker.ts', {
    config: 'wrangler.toml',
    ip: '127.0.0.1',
    persist: false,
    logLevel: 'error',
    vars: { ADDR_WRITES: '30', RENAME_ROWS: '30' },
    experimental: { disableExperimentalWarning: true }
  });
  const open = [];
  const c = (ip) => open[open.push(client('renames', { port: w.port, ip })) - 1];
  try {
    const a = c('198.51.100.90');
    await a.join('ann', 'pw'); // 1
    const { key } = await a.next('welcome');
    const say = async (channel, text) => {
      a.send({ t: 'chat', channel, text });
      while ((await a.next('chat')).msg.text !== text);
    };
    const rename = (name, to) => a.send({ t: 'admin', do: 'renamechannel', name, to });
    a.send({ t: 'admin', do: 'newchannel', name: 'big' }); // 2
    await a.next('channels');
    for (let i = 0; i < 10; i++) await say('big', `b${i}`); // 12
    await sleep(2100); // chat's own ration
    for (let i = 0; i < 4; i++) await say('general', `g${i}`); // 16
    rename('big', 'huge'); // 22 rows: a rename needs min(rows, half the day) left, and 13 are
    let note;
    while (!/renam/i.test((note = (await a.next('notice')).text)));
    assert.match(note, /^Not renamed/);
    const d = c('198.51.100.91');
    await d.join('dan', 'pw');
    const { channels, history } = await d.next('welcome');
    assert.deepEqual([channels, history.big.length, history.huge], [['general', 'random', 'big'], 10, undefined]); // nothing changed
    rename('general', 'lobby'); // 4 messages: 10 rows, not 1
    assert.equal((await a.next('channelRenamed')).to, 'lobby');
    let left = 0;
    for (; left < 30; left++) {
      a.send({ t: 'chat', channel: 'big', text: `x${left}`, nonce: `n${left}` });
      if (!(await a.next('chat', 1000))) break; // refused: no message comes back
    }
    assert.ok(left < 6, `the rename's rows were charged: ${left} messages still fitted`);
    // the room's own day of rewritten rows (RENAME_ROWS 30): another admin address has a fresh budget, not a fresh room
    const e = c('198.51.100.92');
    e.send({ t: 'join', name: 'ann2', password: 'pw', key });
    await e.next('welcome');
    const again = (name, to) => e.send({ t: 'admin', do: 'renamechannel', name, to });
    for (const [from, to] of [['lobby', 'hall'], ['hall', 'yard']]) {
      again(from, to); // 20, then 30 rows
      assert.equal((await e.next('channelRenamed')).to, to);
    }
    again('yard', 'shed');
    let full;
    while (!/renamed:/i.test((full = (await e.next('notice')).text)));
    assert.match(full, /^Not renamed/);
    d.send({ t: 'admin', do: 'renamechannel', name: 'big', to: 'huge' }); // dan isn't an admin: the usual answer
    let told;
    while (!/admins/.test((told = (await d.next('notice')).text)));
    assert.equal(told, 'Only room admins can do that.');
  } finally {
    for (const x of open) x.ws.close();
    await w.stop();
  }
});
