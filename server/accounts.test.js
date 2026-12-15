// Optional accounts (accounts.js) on a local workerd: sign-up, sign-in and its lockouts, sessions, settings sync, junk.
const test = require('node:test');
const assert = require('node:assert');
const fs = require('fs');
const { unstable_dev } = require('wrangler');
const { SYNC_MAX } = require('../renderer/sync.js');

let worker;
test.before(async () => {
  worker = await unstable_dev('worker.js', { config: 'wrangler.toml', ip: '127.0.0.1', persist: false, logLevel: 'error', experimental: { disableExperimentalWarning: true } });
});
test.after(() => worker?.stop());

// POST /account/<what> as the app sends it (text/plain JSON), from an address (each test its own: the rations are per address)
async function call(what, body, ip, raw) {
  const res = await fetch(`http://127.0.0.1:${worker.port}/account/${what}`, { method: 'POST', headers: { 'CF-Connecting-IP': ip }, body: raw ?? JSON.stringify(body) });
  return { status: res.status, cors: res.headers.get('Access-Control-Allow-Origin'), ...(await res.json()) };
}

test('wrangler.toml: Accounts is a new SQLite class in migration v2, after v1 (Room)', () => {
  const toml = fs.readFileSync(`${__dirname}/wrangler.toml`, 'utf8');
  const tags = [...toml.matchAll(/tag = "(v\d+)"\s+new_sqlite_classes = \["(\w+)"\]/g)].map((m) => `${m[1]}:${m[2]}`);
  assert.deepStrictEqual(tags, ['v1:Room', 'v2:Accounts']);
  assert.match(toml, /name = "ACCOUNTS"[^\n]*\nclass_name = "Accounts"/);
});

test('sign-up: checked, a token and a recovery code once; a taken username says so; sign-in, wrong and unknown alike', async () => {
  const ip = '10.0.0.1';
  assert.equal((await call('signup', { user: 'a', password: 'longenough' }, ip)).status, 400);
  assert.equal((await call('signup', { user: 'ann', password: 'short' }, ip)).status, 400);
  assert.equal((await call('signup', { user: 'ann', password: 'nine char' }, ip)).status, 400); // 10 at least
  assert.equal((await call('signup', { user: 'ann space', password: 'longenough' }, ip)).status, 400);
  const t0 = Date.now();
  const up = await call('signup', { user: ' Ann ', password: 'correct horse', device: 'Test app' }, ip);
  const signupMs = Date.now() - t0;
  assert.equal(up.status, 200);
  assert.equal(up.cors, '*');
  assert.equal(up.user, 'ann');
  assert.match(up.token, /^[\w-]{43}$/);
  assert.match(up.recovery, /^([A-HJ-NP-Z2-9]{4}-){4}[A-HJ-NP-Z2-9]{4}$/);
  assert.equal((await call('signup', { user: 'ANN', password: 'another one' }, ip)).status, 409);

  const t1 = Date.now();
  const inn = await call('login', { user: 'ann', password: 'correct horse', device: 'Phone' }, ip);
  const loginMs = Date.now() - t1;
  assert.equal(inn.status, 200);
  assert.notEqual(inn.token, up.token);
  assert.equal(inn.recovery, undefined); // shown at sign-up only
  const t2 = Date.now();
  await call('refresh', { token: inn.token }, ip);
  const refreshMs = Date.now() - t2;
  // PBKDF2 (100,000 iterations) is the difference between a sign-in and a refresh
  test.diagnostic?.(`local workerd: sign-up ${signupMs} ms, sign-in ${loginMs} ms, refresh ${refreshMs} ms`);
  console.log(`# PBKDF2 timing (local workerd): sign-up ${signupMs} ms, sign-in ${loginMs} ms, refresh ${refreshMs} ms`);

  const wrong = await call('login', { user: 'ann', password: 'nope nope' }, ip);
  const unknown = await call('login', { user: 'nobody', password: 'nope nope' }, ip);
  assert.deepStrictEqual([wrong.status, wrong.error], [403, 'Wrong username or password.']);
  assert.deepStrictEqual([unknown.status, unknown.error], [403, 'Wrong username or password.']);
  // the answer never carries the password or its hash
  assert.doesNotMatch(JSON.stringify(inn), /correct horse|pbkdf2/);
});

test('lockouts: 5 wrong from one address lock it (even with the right password); 10 on one username lock it from anywhere', async () => {
  await call('signup', { user: 'bob', password: 'bob password' }, '10.0.1.1');
  for (let i = 0; i < 5; i++) assert.equal((await call('login', { user: 'bob', password: `bad ${i} pass` }, '10.0.1.2')).status, 403);
  const locked = await call('login', { user: 'bob', password: 'bob password' }, '10.0.1.2');
  assert.deepStrictEqual([locked.status, locked.error], [429, 'Too many wrong tries. Wait a minute, then try again.']);
  assert.equal((await call('login', { user: 'bob', password: 'bob password' }, '10.0.1.3')).status, 200); // another address; clears bob's count
  // IPv6: one /64 is one address
  for (let i = 0; i < 5; i++) await call('login', { user: 'bob', password: `bad ${i} pass` }, `2001:db8:1:2::${i + 1}`);
  assert.equal((await call('login', { user: 'bob', password: 'bob password' }, '2001:db8:1:2::99')).status, 429);
  // many addresses on one username: 10 wrong in all lock the username itself
  for (let i = 0; i < 10; i++) await call('login', { user: 'bob', password: 'bad password' }, `10.0.2.${i}`);
  assert.equal((await call('login', { user: 'bob', password: 'bob password' }, '10.0.3.1')).status, 429);
});

test('sessions: refresh, devices, sign out this device, another device, everywhere', async () => {
  const ip = '10.0.4.1';
  const a = await call('signup', { user: 'cat', password: 'cat password', device: 'Windows app' }, ip);
  const b = await call('login', { user: 'cat', password: 'cat password', device: 'iPhone browser' }, ip);
  const c = await call('login', { user: 'cat', password: 'cat password', device: 'Mac app' }, ip);
  const r = await call('refresh', { token: a.token }, ip);
  assert.equal(r.user, 'cat');
  assert.deepStrictEqual((await call('refresh', { token: 'x'.repeat(43) }, ip)).status, 401);
  assert.deepStrictEqual((await call('refresh', {}, ip)).status, 401);
  const list = (await call('devices', { token: a.token }, ip)).devices;
  assert.deepStrictEqual(list.map((d) => d.label).sort(), ['Mac app', 'Windows app', 'iPhone browser']);
  // a refresh within a day writes nothing (its last-used time stays the sign-in's): launches don't spend the day's row writes
  assert.equal(list.find((d) => d.current).last, list.find((d) => d.current).created);
  assert.equal(list.find((d) => d.current).label, 'Windows app');
  // A signs B out
  await call('logout', { token: a.token, device: list.find((d) => d.label === 'iPhone browser').id }, ip);
  assert.equal((await call('refresh', { token: b.token }, ip)).status, 401);
  // C signs itself out
  await call('logout', { token: c.token }, ip);
  assert.equal((await call('refresh', { token: c.token }, ip)).status, 401);
  assert.equal((await call('refresh', { token: a.token }, ip)).status, 200);
  // everywhere
  const d = await call('login', { user: 'cat', password: 'cat password' }, ip);
  await call('logout', { token: d.token, all: true }, ip);
  for (const t of [a.token, d.token]) assert.equal((await call('refresh', { token: t }, ip)).status, 401);
});

test('settings: an allowlist, newest per key wins, removals, caps, junk left out', async () => {
  const ip = '10.0.5.1';
  const { token } = await call('signup', { user: 'dee', password: 'dee password' }, ip);
  const now = Date.now();
  const set = {
    name: { v: 'Dee', t: now }, profile: { v: JSON.stringify({ color: 'teal', font: 'mono', about: 'hi', evil: '<b>' }), t: now },
    rooms: { v: JSON.stringify([{ address: 'band', password: 'pw', extra: 1 }]), t: now }, 'adminKey:wss://ping.shittydev.com/room/band': { v: 'abc-123-def', t: now },
    'notify:wss://ping.shittydev.com/room/band': { v: '{"general":"all"}', t: now }, dnd: { v: '1', t: now },
    msgSoundKind: { v: 'custom', t: now }, notifyToast: { v: 'off', t: now }, soundJoin: { v: 'off', t: now }, songLevel: { v: 'none', t: now }, 'notifyRoom:wss://ping.shittydev.com/room/band': { v: 'mentions', t: now },
    'mute:wss://ping.shittydev.com/room/band': { v: '0', t: now }, 'mute:wss://ping.shittydev.com/room/band:general': { v: String(now + 60000), t: now },
    notifyBadge: { v: 'on', t: now }, songLevel2: { v: 'x', t: now }, 'mute:wss://x/room/y': { v: 'later', t: now }, 'notifyRoom:wss://x/room/y': { v: 'loud', t: now }, // junk: left out
    people: { v: JSON.stringify({ sam: { volume: 0.5, muted: false } }), t: now },
    inputs: { v: '[]', t: now }, zoom: { v: '1.25', t: now }, 'jamOffset:x': { v: '12', t: now }, // device-only: left out
    pic: { v: 'data:image/png;base64,AAAA', t: now }, chatFont: { v: 'url(x)', t: now }, pttKey: { v: 5, t: now }, msgSound: { v: 'off', t: 'soon' }, // bad values: left out
  };
  const out = await call('settings', { token, set }, ip);
  assert.equal(out.status, 200);
  assert.deepStrictEqual(Object.keys(out.settings).sort(), ['adminKey:wss://ping.shittydev.com/room/band', 'dnd', 'msgSoundKind', 'mute:wss://ping.shittydev.com/room/band', 'mute:wss://ping.shittydev.com/room/band:general', 'name', 'notify:wss://ping.shittydev.com/room/band', 'notifyRoom:wss://ping.shittydev.com/room/band', 'notifyToast', 'people', 'profile', 'rooms', 'soundJoin', 'songLevel'].sort());
  assert.deepStrictEqual(out.skipped.sort(), ['chatFont', 'inputs', 'jamOffset:x', 'msgSound', 'mute:wss://x/room/y', 'notifyBadge', 'notifyRoom:wss://x/room/y', 'pic', 'pttKey', 'songLevel2', 'zoom']);
  assert.deepStrictEqual(JSON.parse(out.settings.profile.v), { color: 'teal', font: 'mono', about: 'hi' }); // only what profileOf keeps
  assert.deepStrictEqual(JSON.parse(out.settings.rooms.v), [{ address: 'band', password: 'pw' }]);

  // another device reads it back
  const other = await call('login', { user: 'dee', password: 'dee password' }, ip);
  const got = await call('settings', { token: other.token }, ip);
  assert.deepStrictEqual(got.settings, out.settings);
  // older than kept: ignored; newer: wins; a clock in the future is held to now; null removes (kept as a removal)
  await call('settings', { token: other.token, set: { name: { v: 'Old', t: now - 1000 }, dnd: { v: null, t: now + 1 } } }, ip);
  const later = await call('settings', { token, set: { name: { v: 'Future', t: now + 864e5 * 365 } } }, ip);
  assert.equal(later.settings.name.v, 'Future');
  assert.ok(later.settings.name.t <= Date.now());
  assert.deepStrictEqual(later.settings.dnd, { v: null, t: now + 1 });

  // a picture is a JPEG data: URL (rules.js avatarOf)
  const pic = `data:image/jpeg;base64,${'A'.repeat(1000)}`;
  assert.equal((await call('settings', { token, set: { pic: { v: pic, t: Date.now() } } }, ip)).settings.pic.v, pic);

  // caps: 64 KB in all, 50 keys per prefix; a key past either is skipped alone, the rest kept
  const levels = JSON.stringify(Object.fromEntries(Array.from({ length: 100 }, (_, i) => [`chan${i}`, 'mentions'])));
  assert.ok(levels.length < 2048);
  const big = await call('settings', { token, set: Object.fromEntries(Array.from({ length: 40 }, (_, i) => [`notify:wss://x/room/r${i}`, { v: levels, t: Date.now() }])) }, ip);
  assert.equal(big.status, 200);
  assert.ok(big.skipped.length > 0 && big.skipped.length < 40, String(big.skipped.length));
  assert.ok(big.skipped.every((k) => k.startsWith('notify:wss://x/')));
  assert.ok(JSON.stringify(big.settings).length <= SYNC_MAX, String(JSON.stringify(big.settings).length));
  const other2 = (await call('signup', { user: 'dee2', password: 'dee2 password' }, '10.0.5.2')).token;
  const keys = Object.fromEntries(Array.from({ length: 51 }, (_, i) => [`adminKey:wss://x/room/r${i}`, { v: 'abcdefgh', t: Date.now() }]));
  const fifty = await call('settings', { token: other2, set: keys }, '10.0.5.2');
  assert.deepStrictEqual([fifty.status, fifty.skipped, Object.keys(fifty.settings).length], [200, ['adminKey:wss://x/room/r50'], 50]);
  const after = await call('settings', { token }, ip);
  assert.equal(after.settings.pic.v, pic);
  assert.ok(JSON.stringify(after.settings).length <= SYNC_MAX);
});

test('settings: mixer scenes and strip presets are cleaned by renderer/presets.js; junk and oversized ones left out', async () => {
  const ip = '10.0.5.9';
  const { token } = await call('signup', { user: 'mixer', password: 'mixer password' }, ip);
  const id = '00000000-0000-4000-8000-000000000001', t = Date.now();
  const scene = { id, name: 'Band', at: 1, inputs: [{ id: 'abc', label: 'USB Mic', gain: 99, listen: true, evil: '<b>' }], protect: true, extra: 1 };
  const preset = { id, name: 'Crunch', strip: { type: 'guitar', key: 'k1', trim: 3, id: 'device' } };
  const out = await call('settings', { token, set: { scenes: { v: JSON.stringify([scene, { id: 'bad' }]), t }, stripPresets: { v: JSON.stringify([preset]), t } } }, ip);
  assert.deepStrictEqual(JSON.parse(out.settings.scenes.v), [{ id, name: 'Band', at: 1, inputs: [{ id: 'abc', label: 'USB Mic', gain: 8 }], protect: true }]);
  assert.deepStrictEqual(JSON.parse(out.settings.stripPresets.v), [{ id, name: 'Crunch', at: 0, strip: { type: 'guitar', trim: 3, key: 'k1' } }]);
  const junk = await call('settings', { token, set: { scenes: { v: '{"a":1}', t: t + 1 }, stripPresets: { v: `[${'"x",'.repeat(5000)}"x"]`, t: t + 1 } } }, ip);
  assert.deepStrictEqual(junk.skipped.sort(), ['scenes', 'stripPresets']);
  assert.equal(JSON.parse(junk.settings.scenes.v).length, 1, 'the good one stays');
  const gone = await call('settings', { token, set: { presetsGone: { v: JSON.stringify([id, '../x', id, 5]), t: t + 2 } } }, ip);
  assert.deepStrictEqual(JSON.parse(gone.settings.presetsGone.v), [id], 'deleted ids: uuids only, once');
});


test('password change (others signed out) and the recovery code (a new one only with the password; recover signs out all)', async () => {
  const ip = '10.0.6.1';
  const up = await call('signup', { user: 'eve', password: 'eve password' }, ip);
  const other = await call('login', { user: 'eve', password: 'eve password' }, ip);
  assert.equal((await call('password', { token: up.token, password: 'wrong one', next: 'eve new password' }, ip)).status, 403);
  assert.equal((await call('password', { token: up.token, password: 'eve password', next: 'short' }, ip)).status, 400);
  assert.equal((await call('password', { token: up.token, password: 'eve password', next: 'eve new password' }, ip)).status, 200);
  assert.equal((await call('refresh', { token: other.token }, ip)).status, 401);
  assert.equal((await call('refresh', { token: up.token }, ip)).status, 200);
  assert.equal((await call('login', { user: 'eve', password: 'eve password' }, ip)).status, 403);
  assert.equal((await call('login', { user: 'eve', password: 'eve new password' }, ip)).status, 200);

  assert.equal((await call('recovery', { token: up.token, password: 'nope nope' }, ip)).status, 403);
  const { recovery } = await call('recovery', { token: up.token, password: 'eve new password' }, ip);
  assert.notEqual(recovery, up.recovery);
  // the first code no longer works; the new one does (in lower case, without dashes too)
  assert.equal((await call('recover', { user: 'eve', code: up.recovery, password: 'whatever pw' }, '10.0.6.2')).status, 403);
  const back = await call('recover', { user: 'eve', code: recovery.toLowerCase().replace(/-/g, ''), password: 'eve third password' }, '10.0.6.2');
  assert.equal(back.status, 200);
  assert.notEqual(back.recovery, recovery); // used up: a new one, shown once
  assert.equal((await call('refresh', { token: up.token }, ip)).status, 401);
  assert.equal((await call('login', { user: 'eve', password: 'eve third password' }, ip)).status, 200);
});

test('junk: wrong methods, paths, bodies and types are refused and the server goes on', async () => {
  const ip = '10.0.7.1';
  const base = `http://127.0.0.1:${worker.port}/account`;
  assert.equal((await fetch(`${base}/login`)).status, 404); // GET
  assert.equal((await fetch(`${base}/nope`, { method: 'POST', body: '{}' })).status, 404);
  assert.equal((await fetch(`${base}/`, { method: 'POST', body: '{}' })).status, 404);
  assert.equal((await fetch(`${base}/login`, { method: 'OPTIONS' })).status, 204);
  for (const raw of ['not json', '[1,2]', 'null', '"x"', '{"user":', 'x'.repeat(300000)]) assert.equal((await call('login', null, ip, raw)).status, 400, raw.slice(0, 20));
  for (const body of [{ user: 5, password: 'x' }, { user: 'ann', password: { a: 1 } }, { user: ['ann'], password: 'p' }, { user: 'ann', password: 'x'.repeat(300) }]) {
    assert.equal((await call('login', body, ip)).status, 400);
  }
  for (const token of [5, null, '', 'a'.repeat(1000), { t: 1 }]) assert.equal((await call('settings', { token }, ip)).status, 401);
  const { token } = await call('signup', { user: 'fay', password: 'fay password' }, ip);
  for (const set of [5, 'x', [1], null]) assert.equal((await call('settings', { token, set }, ip)).status, 400);
  assert.equal((await call('logout', { token, device: 7 }, ip)).status, 200); // nothing to do; this session stays
  assert.equal((await call('refresh', { token }, ip)).status, 200);
});

test('every account call is rationed per address (60 a minute)', async () => {
  const ip = '10.0.8.1';
  let last;
  for (let i = 0; i < 61; i++) last = await call('refresh', { token: 'y'.repeat(43) }, ip);
  assert.equal(last.status, 429);
  assert.equal((await call('refresh', { token: 'y'.repeat(43) }, '10.0.8.2')).status, 401);
});

test('row writes are rationed: 10 sign-ins an hour per address; 50 new accounts a day in all ("busy today")', async () => {
  const ip = '10.0.9.1';
  await call('signup', { user: 'gus', password: 'gus password' }, ip);
  for (let i = 0; i < 9; i++) assert.equal((await call('login', { user: 'gus', password: 'gus password' }, ip)).status, 200, String(i));
  const eleventh = await call('login', { user: 'gus', password: 'gus password' }, ip);
  assert.deepStrictEqual([eleventh.status, eleventh.error], [429, 'Too many sign-ins from here. Try again in an hour.']);
  assert.equal((await call('login', { user: 'gus', password: 'gus password' }, '10.0.9.2')).status, 200);
  // new accounts in all, across addresses (5 an hour each): this file's earlier tests made some; the 51st is refused
  let made = 0, refused;
  for (let a = 0; a < 20 && !refused; a++) {
    for (let i = 0; i < 5 && !refused; i++) {
      const r = await call('signup', { user: `many${a}x${i}`, password: 'many password' }, `10.1.${a}.1`);
      if (r.status === 200) made++; else refused = r;
    }
  }
  assert.deepStrictEqual([refused?.status, refused?.error], [429, 'Sign-up is busy today. Try again tomorrow.']);
  assert.ok(made > 30 && made < 50, String(made));
  assert.equal((await call('login', { user: 'gus', password: 'gus password' }, '10.0.9.3')).status, 200); // sign-in goes on
});
