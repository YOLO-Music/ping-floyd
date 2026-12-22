// Optional accounts (accounts.js) on a local workerd: sign-up, sign-in and its lockouts, sessions, settings sync, junk.
const test = require('node:test');
const assert = require('node:assert');
const fs = require('fs');
const { unstable_dev } = require('wrangler');
const crypto = require('crypto');
const { SYNC_MAX, GONE_KEEP, syncKey, sealValue, openValue, sealedOf } = require('../renderer/sync.ts');
const fakeDiscord = require('../scripts/fake-discord.js');

let worker, dc;
test.before(async () => {
  dc = await fakeDiscord();
  worker = await unstable_dev('worker.ts', {
    config: 'wrangler.toml',
    ip: '127.0.0.1',
    persist: false,
    logLevel: 'error',
    vars: {
      ACCOUNTS_TEST: '1',
      DISCORD_CLIENT_ID: 'dcid',
      DISCORD_CLIENT_SECRET: 'dsecret',
      DISCORD_AUTH: `${dc.url}/oauth2/authorize`,
      DISCORD_API: `${dc.url}/api`,
      DISCORD_REDIRECT: 'http://127.0.0.1/auth/discord'
    },
    experimental: { disableExperimentalWarning: true }
  });
});
test.after(() => {
  dc?.server.close();
  return worker?.stop();
});

// POST /account/<what> as the app sends it (text/plain JSON), from an address (each test its own: the rations are per address)
// cookie: sent as the browser would (the web's Discord proof); a Set-Cookie in the answer comes back as setCookie
async function call(what, body, ip, raw, cookie) {
  const res = await fetch(`http://127.0.0.1:${worker.port}/account/${what}`, {
    method: 'POST',
    headers: { 'CF-Connecting-IP': ip, ...(cookie && { Cookie: cookie }) },
    body: raw ?? JSON.stringify(body)
  });
  const setCookie = res.headers.get('Set-Cookie');
  return { status: res.status, cors: res.headers.get('Access-Control-Allow-Origin'), ...(setCookie && { setCookie }), ...(await res.json()) };
}

// crates/pf-proto/fixtures/ holds the samples the Rust client round-trips; the server must answer in the same shapes
const fixture = (sub, name) => {
  const v = JSON.parse(fs.readFileSync(`${__dirname}/../crates/pf-proto/fixtures/${sub}/${name}.json`, 'utf8'));
  return Array.isArray(v) ? v : [v];
};
const shape = ({ status, cors, setCookie, ...body }) => Object.keys(body).sort();
const keys = (o) => Object.keys(o).sort();
// each field's JSON type (one level into objects), so a fixture's values are checked too, not only its key names
const kind = (v) => (v === null ? 'null' : Array.isArray(v) ? 'array' : typeof v);
const types = ({ status, cors, setCookie, ...body }) =>
  Object.fromEntries(Object.entries(body).map(([k, v]) => [k, kind(v) === 'object' ? Object.fromEntries(Object.entries(v).map(([k2, v2]) => [k2, kind(v2)])) : kind(v)]));

test("pf-proto fixtures: the account answers have the fixtures' fields", async () => {
  const ip = '10.0.8.1';
  const [signup] = fixture('http', 'signup-req');
  const up = await call('signup', signup, ip);
  assert.equal(up.status, 200);
  assert.deepStrictEqual(shape(up), keys(fixture('http', 'signup')[0]));
  assert.deepStrictEqual(types(up), types(fixture('http', 'signup')[0]));
  const [login] = fixture('http', 'login-req');
  const inn = await call('login', login, ip);
  assert.deepStrictEqual(shape(inn), keys(fixture('http', 'login')[0]));
  assert.deepStrictEqual(types(inn), types(fixture('http', 'login')[0]));
  const [write, read] = fixture('http', 'settings-req').map((r) => ({ ...r, token: up.token }));
  const [wrote, got] = fixture('http', 'settings');
  const w = await call('settings', write, ip);
  assert.equal(w.status, 200);
  assert.deepStrictEqual(shape(w), keys(wrote));
  assert.deepStrictEqual(types(w).ksalt, types(wrote).ksalt);
  assert.deepStrictEqual(types(w.settings), types(wrote.settings)); // {v: string | null, t: number}
  assert.deepStrictEqual(w.settings.statusText, wrote.settings.statusText);
  assert.deepStrictEqual(shape(await call('settings', read, ip)), keys(wrote)); // skipped only comes after a skipping write
  const skip = await call('settings', { token: up.token, set: { bogus: { v: 'x', t: 1 } } }, ip); // not a synced key: skipped
  assert.deepStrictEqual(shape(skip), keys(got));
  assert.deepStrictEqual(skip.skipped, got.skipped);
  const [idReq] = fixture('http', 'identity-req');
  const id = await call('identity', { ...idReq, token: up.token }, ip);
  assert.deepStrictEqual(shape(id), keys(fixture('http', 'identity-answer')[0]));
  assert.deepStrictEqual(types(id), types(fixture('http', 'identity-answer')[0]));
  const taken = await call('signup', signup, ip);
  assert.equal(taken.status, 409);
  assert.deepStrictEqual(shape(taken), keys(fixture('http', 'account-error')[0]));
  assert.deepStrictEqual(types(taken), types(fixture('http', 'account-error')[0]));
  // recover answers as signup does (pf-proto's SignupAnswer)
  const back = await call('recover', { user: signup.user, code: up.recovery, password: signup.password, device: 'x' }, '10.0.8.2');
  assert.equal(back.status, 200);
  assert.deepStrictEqual(types(back), types(fixture('http', 'signup')[0]));
});

test('pf-proto fixtures: the magic sample is what the server keeps', () => {
  const { magicOf } = require('../shared/rules.ts');
  for (const { magic } of fixture('server', 'magic')) assert.deepStrictEqual(magicOf(magic), magic);
});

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
  // Argon2id is the difference between a sign-in and a refresh
  console.log(`# Argon2id timing (local workerd): sign-up ${signupMs} ms, sign-in ${loginMs} ms, refresh ${refreshMs} ms`);
  assert.match((await call('peek', { user: 'ann' }, ip)).pass, /^argon2id\$m=19456,t=2,p=1\$[\w-]{22}\$[\w-]{43}$/);
  assert.match(up.ksalt, /^[\w-]{22}$/);
  assert.equal(inn.ksalt, up.ksalt);

  const wrong = await call('login', { user: 'ann', password: 'nope nope' }, ip);
  const unknown = await call('login', { user: 'nobody', password: 'nope nope' }, ip);
  assert.deepStrictEqual([wrong.status, wrong.error], [403, 'Wrong username or password.']);
  assert.deepStrictEqual([unknown.status, unknown.error], [403, 'Wrong username or password.']);
  // the answer never carries the password or its hash
  assert.doesNotMatch(JSON.stringify(inn), /correct horse|pbkdf2|argon2/);
  // the hash alone: wrong passwords for an unknown name (the dummy hash, no row written) against refreshes
  const time = async (f) => {
    const t = performance.now();
    for (let i = 0; i < 8; i++) await f(i);
    return (performance.now() - t) / 8;
  };
  const hashMs = await time((i) => call('login', { user: 'nobody', password: 'nope nope' }, `10.0.0.${50 + i}`));
  const plainMs = await time(() => call('refresh', { token: inn.token }, '10.0.0.70'));
  console.log(`# Argon2id per hash (local workerd): ~${(hashMs - plainMs).toFixed(1)} ms (a wrong sign-in ${hashMs.toFixed(1)} ms, a refresh ${plainMs.toFixed(1)} ms)`);
});

test('two first sign-ins of an older account at once agree on one ksalt', async () => {
  await call('signup', { user: 'twice', password: 'twice password' }, '10.0.0.40');
  const salt = crypto.randomBytes(16),
    b64u = (b) => b.toString('base64url');
  await call('peek', { user: 'twice', pass: `pbkdf2$100000$${b64u(salt)}$${b64u(crypto.pbkdf2Sync('twice password', salt, 100000, 32, 'sha256'))}` }, '10.0.0.40');
  const [a, b] = await Promise.all(['10.0.0.41', '10.0.0.42'].map((ip) => call('login', { user: 'twice', password: 'twice password' }, ip)));
  assert.deepStrictEqual([a.status, b.status], [200, 200]);
  assert.equal(a.ksalt, b.ksalt);
  assert.equal((await call('peek', { user: 'twice' }, '10.0.0.40')).ksalt, a.ksalt);
});

test('an older PBKDF2 account signs in and is rehashed with Argon2id once (and given a sync key salt); wrong passwords still fail', async () => {
  const ip = '10.0.0.30';
  await call('signup', { user: 'old', password: 'old password' }, ip);
  const salt = crypto.randomBytes(16),
    b64u = (b) => b.toString('base64url');
  const pbkdf2 = `pbkdf2$100000$${b64u(salt)}$${b64u(crypto.pbkdf2Sync('old password', salt, 100000, 32, 'sha256'))}`;
  assert.equal((await call('peek', { user: 'old', pass: pbkdf2 }, ip)).pass, pbkdf2); // as an account from before Argon2id
  assert.equal((await call('login', { user: 'old', password: 'wrong password' }, ip)).status, 403);
  assert.equal((await call('peek', { user: 'old' }, ip)).pass, pbkdf2, 'a wrong password changes nothing');
  const inn = await call('login', { user: 'old', password: 'old password' }, ip);
  assert.equal(inn.status, 200);
  const row = await call('peek', { user: 'old' }, ip);
  assert.match(row.pass, /^argon2id\$m=19456,t=2,p=1\$/);
  assert.equal(inn.ksalt, row.ksalt);
  assert.match(row.ksalt, /^[\w-]{22}$/);
  const again = await call('login', { user: 'old', password: 'old password' }, ip);
  assert.equal(again.status, 200);
  assert.deepStrictEqual(await call('peek', { user: 'old' }, ip), row, 'the second sign-in writes nothing to the account');
  assert.equal((await call('login', { user: 'old', password: 'old passwore' }, ip)).status, 403);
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
  assert.deepStrictEqual([r.user, r.discord], ['cat', false]);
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
    name: { v: 'Dee', t: now },
    profile: { v: JSON.stringify({ color: 'teal', font: 'mono', about: 'hi', evil: '<b>' }), t: now },
    statusText: { v: '🎸 back at 9', t: now },
    statusEmoji: { v: '🎸', t: now },
    statusUntil: { v: String(now + 1800000), t: now },
    presence: { v: 'invisible', t: now },
    presenceUntil: { v: 'soon', t: now }, // not a time: left out
    rooms: { v: JSON.stringify([{ address: 'band', password: 'pw', extra: 1 }]), t: now },
    'adminKey:wss://ping.shittydev.com/room/band': { v: 'abc-123-def', t: now },
    'notify:wss://ping.shittydev.com/room/band': { v: '{"general":"all"}', t: now },
    dnd: { v: '1', t: now },
    msgSoundKind: { v: 'custom', t: now },
    notifyToast: { v: 'off', t: now },
    soundJoin: { v: 'off', t: now },
    songLevel: { v: 'none', t: now },
    'notifyRoom:wss://ping.shittydev.com/room/band': { v: 'mentions', t: now },
    'mute:wss://ping.shittydev.com/room/band': { v: '0', t: now },
    'mute:wss://ping.shittydev.com/room/band:general': { v: String(now + 60000), t: now },
    notifyBadge: { v: 'on', t: now },
    songLevel2: { v: 'x', t: now },
    'mute:wss://x/room/y': { v: 'later', t: now },
    'notifyRoom:wss://x/room/y': { v: 'loud', t: now }, // junk: left out
    people: { v: JSON.stringify({ sam: { volume: 0.5, muted: false } }), t: now },
    inputs: { v: '[]', t: now },
    zoom: { v: '1.25', t: now },
    'jamOffset:x': { v: '12', t: now }, // device-only: left out
    pic: { v: 'data:image/png;base64,AAAA', t: now },
    chatFont: { v: 'url(x)', t: now },
    theme: { v: 'slate', t: now },
    accent: { v: 'red;}', t: now }, // not a #rrggbb: left out
    pttKey: { v: 5, t: now },
    msgSound: { v: 'off', t: 'soon' } // bad values: left out
  };
  const out = await call('settings', { token, set }, ip);
  assert.equal(out.status, 200);
  assert.deepStrictEqual(
    Object.keys(out.settings).sort(),
    [
      'adminKey:wss://ping.shittydev.com/room/band',
      'dnd',
      'msgSoundKind',
      'mute:wss://ping.shittydev.com/room/band',
      'mute:wss://ping.shittydev.com/room/band:general',
      'name',
      'notify:wss://ping.shittydev.com/room/band',
      'notifyRoom:wss://ping.shittydev.com/room/band',
      'notifyToast',
      'people',
      'profile',
      'rooms',
      'soundJoin',
      'songLevel',
      'statusText',
      'statusEmoji',
      'statusUntil',
      'presence',
      'theme'
    ].sort()
  );
  assert.deepStrictEqual(out.skipped.sort(), [
    'accent',
    'chatFont',
    'inputs',
    'jamOffset:x',
    'msgSound',
    'mute:wss://x/room/y',
    'notifyBadge',
    'notifyRoom:wss://x/room/y',
    'pic',
    'presenceUntil',
    'pttKey',
    'songLevel2',
    'zoom'
  ]);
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
  // removed keys (kept as removals) don't hold the cap: after 50 removed, a new one is kept (#575)
  const gone50 = Object.fromEntries(
    Object.keys(keys)
      .slice(0, 50)
      .map((k) => [k, { v: null, t: Date.now() + 1 }])
  );
  assert.equal((await call('settings', { token: other2, set: gone50 }, '10.0.5.2')).status, 200);
  const fresh = await call('settings', { token: other2, set: { 'adminKey:wss://x/room/new': { v: 'abcdefgh', t: Date.now() + 2 } } }, '10.0.5.2');
  assert.deepStrictEqual([fresh.skipped, fresh.settings['adminKey:wss://x/room/new']?.v], [undefined, 'abcdefgh']);
  // and a removed one coming back is a new live key: 49 more fill the prefix, then r0 again is skipped
  const more = Object.fromEntries(Array.from({ length: 49 }, (_, i) => [`adminKey:wss://x/room/m${i}`, { v: 'abcdefgh', t: Date.now() + 3 }]));
  assert.equal((await call('settings', { token: other2, set: more }, '10.0.5.2')).skipped, undefined);
  const back = await call('settings', { token: other2, set: { 'adminKey:wss://x/room/r0': { v: 'abcdefgh', t: Date.now() + 4 } } }, '10.0.5.2');
  assert.deepStrictEqual(back.skipped, ['adminKey:wss://x/room/r0']);
  const after = await call('settings', { token }, ip);
  assert.equal(after.settings.pic.v, pic);
  assert.ok(JSON.stringify(after.settings).length <= SYNC_MAX);
});

test("settings: Next's effect racks are only kept encrypted, outside the 64 KB, and never aged out (#1093)", async () => {
  const ip = '10.0.77.1';
  const up = await call('signup', { user: 'racks-user', password: 'rack password 1' }, ip);
  const token = up.token;
  const key = await syncKey('rack password 1', up.ksalt);
  const big = await sealValue(key, 'racks', 'x'.repeat(96 * 1024));
  const plain = await call('settings', { token, enc: 'v1', set: { racks: { v: '{"inputs":[]}', t: 1 } } }, ip);
  assert.equal(plain.racks, true);
  assert.deepStrictEqual(plain.skipped, ['racks']);
  const kept = await call('settings', { token, enc: 'v1', set: { racks: { v: big, t: 1 } } }, ip);
  assert.equal(kept.settings.racks.v, big);
  // t = 1 is long past GONE_KEEP: the next write must not prune it, and a full 64 KB doc still takes the rest
  const later = await call('settings', { token, enc: 'v1', set: { saved: { v: '[]', t: 2 }, name: { v: 'Rack', t: 2 } } }, ip);
  assert.equal(later.settings.racks.v, big);
  assert.equal(later.settings.name.v, 'Rack');
  const huge = await sealValue(key, 'racks', 'x'.repeat(100 * 1024));
  assert.deepStrictEqual((await call('settings', { token, enc: 'v1', set: { racks: { v: huge, t: 3 } } }, ip)).skipped, ['racks']);
  assert.equal((await call('settings', { token }, ip)).settings.racks, undefined); // an app without enc never gets it
  const reset = await call('recover', { user: 'racks-user', code: up.recovery, password: 'rack password 2' }, ip);
  assert.equal((await call('settings', { token: reset.token, enc: 'v1' }, ip)).settings.racks, undefined);
});

test('direct message history (#625): sealed rows apart from the settings, written only over the rev they came from, bounded, and gone with the key', async () => {
  const ip = '10.0.78.1';
  const pw = 'message password 1';
  const up = await call('signup', { user: 'dm-user', password: pw }, ip);
  const token = up.token;
  const other = (await call('login', { user: 'dm-user', password: pw }, ip)).token;
  const key = await syncKey(pw, up.ksalt);
  const id = (n) => String(n).padEnd(43, 'x');
  const seal = (n, text) => sealValue(key, `dm:${id(n)}`, text);
  const [one, two, mine] = [await seal(1, 'one'), await seal(1, 'one, two'), await seal(1, 'one, mine')];
  const dms = (body, t = token) => call('dms', { token: t, ...body }, ip);

  assert.equal((await call('settings', { token }, ip)).dms, true); // Next asks only a server that says so
  assert.deepStrictEqual((await dms({ set: { [id(1)]: { v: one, base: 0 } } })).revs, { [id(1)]: 1 });
  const row = (await call('peek', { user: 'dm-user' }, ip)).rowsWritten;
  assert.equal(row, 1, 'a new conversation costs one row');
  assert.deepStrictEqual((await dms({ set: { [id(1)]: { v: two, base: 1 } } }, other)).revs, { [id(1)]: 2 });
  assert.equal((await call('peek', { user: 'dm-user' }, ip)).rowsWritten, 1, 'a changed one too');
  // made from rev 1: refused, with what's there now
  const stale = await dms({ set: { [id(1)]: { v: mine, base: 1 } } });
  assert.deepStrictEqual([stale.revs, stale.rows], [{}, { [id(1)]: { v: two, rev: 2 } }]);
  assert.deepStrictEqual((await dms({ set: { [id(9)]: { v: mine, base: 4 } } })).rows, { [id(9)]: null });
  assert.deepStrictEqual((await dms({})).rows, { [id(1)]: { v: two, rev: 2 } });
  assert.deepStrictEqual((await dms({ known: { [id(1)]: 2 } })).rows, {});

  // junk
  const plain = '{"lines":[]}';
  for (const set of [{}, [], { short: { v: one, base: 0 } }, { [id(2)]: { v: plain, base: 0 } }, { [id(2)]: { v: one } }, { [id(2)]: null }])
    assert.equal((await dms({ set })).status, 400, JSON.stringify(set));
  assert.equal((await call('dms', { token: 'nope', set: {} }, ip)).status, 401);

  // today's app: its settings never show them, and its saves leave them alone
  const old = await call('settings', { token, set: { name: { v: 'Dee', t: 5 } } }, ip);
  assert.deepStrictEqual(Object.keys(old.settings), ['name']);
  assert.equal(Object.keys((await dms({})).rows).length, 1);

  // the account's 2 MB: a conversation too many is said, not kept; smaller ones and rewrites that shrink still go
  const big = await seal(3, 'x'.repeat(98000));
  let full = [];
  for (let n = 10; n < 30 && !full.length; n++) full = (await dms({ set: { [id(n)]: { v: big, base: 0 } } }, n % 2 ? token : other)).full;
  assert.equal(full.length, 1);
  assert.deepStrictEqual((await dms({ set: { [id(10)]: { v: one, base: 1 } } })).revs, { [id(10)]: 2 });

  // an old one making room goes before the one that needs it, whatever their order in the request
  assert.deepStrictEqual((await dms({ set: { [id(40)]: { v: big, base: 0 } } })).full, []);
  assert.deepStrictEqual((await dms({ set: { [id(41)]: { v: big, base: 0 } } })).full, [id(41)]);
  const swap = await dms({ set: { [id(41)]: { v: big, base: 0 }, [id(11)]: { v: one, base: 1 } } });
  assert.deepStrictEqual([swap.full, Object.keys(swap.revs).sort()], [[], [id(11), id(41)]]);

  // a full account comes in parts, each going on from what arrived, and all of it once
  const known = {};
  let parts = 0;
  for (let more = true; more; parts++) {
    const a = await dms({ known });
    const size = Object.values(a.rows).reduce((n, r) => n + r.v.length, 0);
    assert.ok(size > 0 && size <= 256 * 1024, `a part of ${size}`);
    for (const [k, r] of Object.entries(a.rows)) {
      assert.ok(!(k in known), 'none twice');
      known[k] = r.rev;
    }
    more = a.more;
  }
  assert.ok(parts > 5, `${parts} parts`);
  assert.deepStrictEqual(await dms({ known }).then((a) => [a.rows, a.more]), [{}, false]);

  // a password change drops them in the same write (the old key sealed them), and a wrong password doesn't
  await call('password', { token, password: 'wrong password 1', next: 'message password 2' }, ip);
  assert.equal((await dms({})).more, true, 'all still there');
  assert.equal((await call('password', { token, password: pw, next: 'message password 2' }, ip)).status, 200);
  assert.deepStrictEqual((await dms({})).rows, {});
  assert.equal((await dms({ set: { [id(1)]: { v: one, base: 0 } } }, other)).status, 401);
  await dms({ set: { [id(1)]: { v: one, base: 0 } } });
  const back = await call('recover', { user: 'dm-user', code: up.recovery, password: 'message password 3' }, '10.0.78.2');
  assert.deepStrictEqual((await dms({}, back.token)).rows, {});

  // 500 conversations at most, and 1,000 written a day; the settings' own ration isn't touched
  const many = (base) => Object.fromEntries(Array.from({ length: 500 }, (_, n) => [id(n + 1000), { v: one, base }]));
  assert.equal(Object.keys((await dms({ set: many(0) }, back.token)).revs).length, 500);
  assert.deepStrictEqual((await dms({ set: { [id(1)]: { v: one, base: 0 } } }, back.token)).full, [id(1)]);
  const last = await dms({ set: many(1) }, back.token);
  assert.ok(Object.keys(last.revs).length < 500, 'some of today went before');
  assert.equal((await dms({ set: { [id(1499)]: { v: one, base: 1 } } }, back.token)).status, 429);
  assert.equal((await call('settings', { token: back.token, set: { name: { v: 'Dee', t: 9 } } }, ip)).settings.name.v, 'Dee');
});

test('settings: roomsGone (#765) is kept when well formed; a plain rooms list keeps its save times', async () => {
  const ip = '10.0.5.8';
  const { token } = await call('signup', { user: 'roomie', password: 'roomie password' }, ip);
  const now = Date.now(),
    gone = JSON.stringify([{ address: 'old-room', t: now - 5 }]),
    rooms = JSON.stringify([
      { address: 'band', password: 'pw', t: now - 9, extra: 1 },
      { address: 'undated', password: '' }
    ]);
  const out = await call('settings', { token, set: { roomsGone: { v: gone, t: now }, rooms: { v: rooms, t: now } } }, ip);
  assert.deepStrictEqual([out.skipped, out.settings.roomsGone.v], [undefined, gone]);
  assert.deepStrictEqual(JSON.parse(out.settings.rooms.v), [
    { address: 'band', password: 'pw', t: now - 9 },
    { address: 'undated', password: '' }
  ]);
  const junk = { roomsGone: { v: JSON.stringify([{ address: 'x' }]), t: now + 1 } };
  assert.deepStrictEqual((await call('settings', { token, set: junk }, ip)).skipped, ['roomsGone']);
});

test('settings: an older account full of old removals and keys no longer synced is cleaned at its next write, so a new key fits (#599)', async () => {
  const ip = '10.0.5.7';
  const { token } = await call('signup', { user: 'longtime', password: 'longtime password' }, ip);
  const now = Date.now(),
    old = now - GONE_KEEP - 864e5;
  // planted as stored before this: a live value from long ago, a recent removal, a key the app no longer syncs, then old removals up to the cap
  const doc = { name: { v: 'Kept', t: old }, dnd: { v: null, t: now - 864e5 }, oldSetting: { v: 'x', t: old } };
  for (let i = 0; JSON.stringify(doc).length < SYNC_MAX - 60; i++) doc[`mute:wss://x/room/r${i}:general`] = { v: null, t: old };
  await call('peek', { user: 'longtime', settings: doc }, ip);
  const out = await call('settings', { token, set: { 'adminKey:wss://x/room/new': { v: 'abcdefgh', t: now } } }, ip);
  assert.equal(out.status, 200);
  assert.equal(out.skipped, undefined);
  assert.deepStrictEqual(Object.keys(out.settings).sort(), ['adminKey:wss://x/room/new', 'dnd', 'name']);
  assert.deepStrictEqual([out.settings.name.v, out.settings.dnd.v], ['Kept', null]);
  assert.deepStrictEqual(JSON.parse((await call('peek', { user: 'longtime' }, ip)).settings), out.settings, 'stored cleaned');
});

test('settings: mixer scenes and strip presets are cleaned by renderer/presets.ts; junk and oversized ones left out', async () => {
  const ip = '10.0.5.9';
  const { token } = await call('signup', { user: 'mixer', password: 'mixer password' }, ip);
  const id = '00000000-0000-4000-8000-000000000001',
    t = Date.now();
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

test('settings: the Saved list is refs and short snippets, up to 50; junk is left out', async () => {
  const ip = '10.0.5.10',
    t = Date.now();
  const { token } = await call('signup', { user: 'saver', password: 'saver password' }, ip);
  const row = (id) => ({ room: 'wss://ping.shittydev.com/room/band', channel: 'general', id, ts: 1, name: 'alice', snippet: 'try this voicing', remindAt: 5 });
  const ok = await call('settings', { token, set: { saved: { v: JSON.stringify([row(1), row(2)]), t } } }, ip);
  assert.equal(JSON.parse(ok.settings.saved.v).length, 2);
  const bad = (x) => JSON.stringify(x);
  const junk = await call('settings', { token, set: { saved: { v: bad(Array.from({ length: 51 }, (_, i) => row(i + 1))), t: t + 1 } } }, ip);
  assert.deepStrictEqual(junk.skipped, ['saved'], 'over 50');
  for (const [i, v] of [[{ ...row(1), snippet: 'x'.repeat(81) }], [{ ...row(1), id: 'a' }], [{ ...row(1), channel: 'c'.repeat(41) }], ['x'], {}].entries()) {
    const r = await call('settings', { token, set: { saved: { v: bad(v), t: t + 2 + i } } }, ip);
    assert.deepStrictEqual(r.skipped, ['saved'], bad(v));
  }
  assert.equal(JSON.parse((await call('settings', { token, set: {} }, ip)).settings.saved.v).length, 2, 'the good list stays');
});

test("encrypted secrets: the server keeps only ciphertext; an older app's plaintext is still accepted and it never gets ciphertext; junk envelopes refused", async () => {
  const ip = '10.0.5.20';
  const up = await call('signup', { user: 'sec', password: 'sec password' }, ip);
  const key = await syncKey('sec password', up.ksalt);
  const rooms = JSON.stringify([{ address: 'band', password: 'hunter22' }]),
    admin = 'adminKey:wss://x/room/band',
    t = Date.now();
  const sealed = {
    rooms: await sealValue(key, 'rooms', rooms),
    [admin]: await sealValue(key, admin, 'abcdefgh12'),
    ownerKey: await sealValue(key, 'ownerKey', 'o'.repeat(30)),
    roomsGone: await sealValue(key, 'roomsGone', JSON.stringify([{ address: 'old-band', t }]))
  };
  const out = await call('settings', { token: up.token, enc: 'v1', set: Object.fromEntries(Object.entries(sealed).map(([k, v]) => [k, { v, t }])) }, ip);
  assert.equal(out.skipped, undefined);
  assert.equal(out.ksalt, up.ksalt);
  const stored = (await call('peek', { user: 'sec' }, ip)).settings;
  assert.doesNotMatch(stored, /hunter22|abcdefgh12|ooooo|address/);
  // a device that signs in with the password opens them; another password's key can't
  const doc = (await call('settings', { token: up.token, enc: 'v1' }, ip)).settings;
  assert.equal(await openValue(await syncKey('sec password', up.ksalt), 'rooms', doc.rooms.v), rooms);
  assert.equal(await openValue(await syncKey('sec password', up.ksalt), admin, doc[admin].v), 'abcdefgh12');
  assert.equal(await openValue(await syncKey('other password', up.ksalt), 'rooms', doc.rooms.v), null);
  // an older app never sees ciphertext (it would save it as its rooms); its plaintext never replaces ciphertext (no
  // wiping a keyed device's rooms, no downgrade), but where nothing is encrypted it is still checked and kept
  assert.deepStrictEqual((await call('settings', { token: up.token }, ip)).settings, {});
  const over = await call('settings', { token: up.token, set: { rooms: { v: JSON.stringify([{ address: 'b2', password: 'p' }]), t: t + 1 } } }, ip);
  assert.deepStrictEqual(over.skipped, ['rooms']);
  assert.equal((await call('settings', { token: up.token, enc: 'v1' }, ip)).settings.rooms.v, sealed.rooms);
  const plain = await call('settings', { token: up.token, set: { 'adminKey:wss://x/room/b2': { v: 'plainkey2', t: t + 1 } } }, ip);
  assert.equal(plain.settings['adminKey:wss://x/room/b2'].v, 'plainkey2');
  // junk envelopes: an extra field, a short IV, too long, not base64url; the jam key's and admin keys' cap is small
  const env = JSON.parse(sealed.rooms);
  for (const v of [
    { ...env, x: 1 },
    { ...env, iv: 'abc' },
    { ...env, ct: 'A'.repeat(9000) },
    { ...env, ct: '<b>'.repeat(10) },
    { enc: 'v2', iv: env.iv, ct: env.ct }
  ]) {
    assert.deepStrictEqual((await call('settings', { token: up.token, enc: 'v1', set: { rooms: { v: JSON.stringify(v), t: t + 2 } } }, ip)).skipped, ['rooms']);
  }
  assert.deepStrictEqual((await call('settings', { token: up.token, enc: 'v1', set: { ownerKey: { v: JSON.stringify({ ...env, ct: 'A'.repeat(300) }), t: t + 2 } } }, ip)).skipped, ['ownerKey']);
});

test('a password change keeps the secrets the app encrypted again; a recovery reset deletes the encrypted ones (nobody can read them) and gives a new ksalt', async () => {
  const ip = '10.0.6.20';
  const up = await call('signup', { user: 'rot', password: 'rot password' }, ip);
  const k1 = await syncKey('rot password', up.ksalt),
    t = Date.now();
  await call(
    'settings',
    {
      token: up.token,
      enc: 'v1',
      set: {
        rooms: { v: await sealValue(k1, 'rooms', '[]'), t },
        ownerKey: { v: await sealValue(k1, 'ownerKey', 'o'.repeat(30)), t },
        'adminKey:wss://x/room/p': { v: 'plainkey0', t },
        name: { v: 'Rot', t }
      }
    },
    ip
  );
  const k2 = await syncKey('rot new password', up.ksalt);
  // a client clock far behind (t: 1): the re-encrypted value still replaces the stored one, in the same write as the
  // password; the encrypted jam key it didn't send can't be opened any more, so it goes; plaintext stays
  const ch = await call('password', { token: up.token, password: 'rot password', next: 'rot new password', set: { rooms: { v: await sealValue(k2, 'rooms', '[]'), t: 1 } } }, ip);
  assert.deepStrictEqual([ch.status, ch.ksalt], [200, up.ksalt]);
  const doc = (await call('settings', { token: up.token, enc: 'v1' }, ip)).settings;
  assert.equal(await openValue(k2, 'rooms', doc.rooms.v), '[]');
  assert.ok(doc.rooms.t >= t);
  assert.deepStrictEqual(Object.keys(doc).sort(), ['adminKey:wss://x/room/p', 'name', 'rooms']);
  // a value the password change didn't seal (plaintext, or junk) is no replacement
  await call('password', { token: up.token, password: 'rot new password', next: 'rot newer password', set: { rooms: { v: '[]', t: Date.now() } } }, ip);
  assert.ok(!(await call('settings', { token: up.token, enc: 'v1' }, ip)).settings.rooms, 'still sealed under the old key: gone');
  await call('password', { token: up.token, password: 'rot newer password', next: 'rot new password' }, ip);
  // an older app's plaintext admin key: readable, so a reset keeps it
  await call('settings', { token: up.token, enc: 'v1', set: { 'adminKey:wss://x/room/a': { v: 'plainkey1', t: t + 2 }, rooms: { v: await sealValue(k2, 'rooms', '[]'), t: Date.now() } } }, ip);
  assert.ok(sealedOf((await call('settings', { token: up.token, enc: 'v1' }, ip)).settings.rooms.v));
  const { recovery } = await call('recovery', { token: up.token, password: 'rot new password' }, ip);
  const back = await call('recover', { user: 'rot', code: recovery, password: 'rot third password' }, '10.0.6.21');
  assert.equal(back.status, 200);
  assert.match(back.ksalt, /^[\w-]{22}$/);
  assert.notEqual(back.ksalt, up.ksalt);
  const after = (await call('settings', { token: back.token, enc: 'v1' }, '10.0.6.21')).settings;
  assert.deepStrictEqual(Object.keys(after).sort(), ['adminKey:wss://x/room/a', 'adminKey:wss://x/room/p', 'name']);
  assert.equal((await call('peek', { user: 'rot' }, ip)).ksalt, back.ksalt);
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
  for (const body of [
    { user: 5, password: 'x' },
    { user: 'ann', password: { a: 1 } },
    { user: ['ann'], password: 'p' },
    { user: 'ann', password: 'x'.repeat(300) }
  ]) {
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

// ---------- Sign in with Discord (accounts.js discordCallback), against the fake Discord (scripts/fake-discord.js)
// One round trip as the browser makes it: the app starts, Discord approves, the browser comes back to /auth/discord;
// finish() is the app picking it up with what the callback gave only the browser that approved it: the web page's proof
// (the callback's cookie) or the 6-digit code on the desktop's page, typed in the app; finish(other) with another or none.
// path: the callback Discord sends the browser to; approveAs: the redirect_uri the flow started with (an older flow's)
async function viaDiscord(ip, { token, web, state, error, path = '/auth/discord', approveAs } = {}) {
  const s = await call('discord/start', { device: 'Test app', ...(token && { link: true, token }), ...(web && { web: true }) }, ip);
  const q = new URL(s.url ?? 'http://x').searchParams;
  const authorize = new URL(s.url ?? 'http://x');
  if (approveAs) authorize.searchParams.set('redirect_uri', approveAs);
  const back = new URLSearchParams(error ? { error, state: state ?? q.get('state') } : { code: dc.approve(authorize.href), state: state ?? q.get('state') });
  const got = async (url, cookie) => {
    const res = await fetch(url, { headers: { 'CF-Connecting-IP': ip, ...(cookie && { Cookie: cookie }) }, redirect: 'manual' });
    return {
      status: res.status,
      text: await res.text(),
      csp: res.headers.get('Content-Security-Policy'),
      location: res.headers.get('Location'),
      cookie: res.headers.get('Set-Cookie'),
      headers: res.headers
    };
  };
  // cb: the callback's answer; page: what the browser shows (desktop: /auth/discord/done with the callback's cookie)
  const cb = await got(`http://127.0.0.1:${worker.port}${path}?${back}`);
  assert.ok([null, '/auth/discord/done', '/?discord=1'].includes(cb.location), `no code, state or proof in a Location: ${cb.location}`);
  const doneCookie = cb.cookie?.match(/^(pf_dc_done=[^;]*);/)?.[1];
  const page = !web && cb.location === '/auth/discord/done' ? await got(`http://127.0.0.1:${worker.port}/auth/discord/done`, doneCookie) : cb;
  const proof = web ? page.cookie?.match(/^pf_discord=([\w-]*);/)?.[1] : page.text.match(/href="pingfloyd:\/\/discord\?proof=(\d{6})"/)?.[1];
  return {
    s,
    q,
    cb,
    doneCookie,
    page,
    proof,
    finish: (p = proof) => (web ? call('discord/finish', { flow: s.flow }, ip, undefined, p ? `pf_discord=${p}` : undefined) : call('discord/finish', { flow: s.flow, code: p }, ip))
  };
}

test('Discord: on when both secrets exist; the authorize URL is fixed server-side (identify only, PKCE S256, a random state)', async () => {
  assert.deepStrictEqual(await (await fetch(`http://127.0.0.1:${worker.port}/account/discord`)).json(), { on: true, private: false });
  const old = await call('discord/start', { device: 'Test app', web: false, port: 54321 }, '10.2.0.1'); // an app before #529
  assert.deepStrictEqual([old.status, old.error], [400, 'Update Ping Floyd to sign in with Discord.']);
  const s = await call('discord/start', { device: 'Test app', web: false }, '10.2.0.1');
  const u = new URL(s.url),
    q = u.searchParams;
  assert.equal(`${u.origin}${u.pathname}`, `${dc.url}/oauth2/authorize`);
  assert.deepStrictEqual(
    [q.get('client_id'), q.get('response_type'), q.get('scope'), q.get('redirect_uri'), q.get('code_challenge_method'), q.get('prompt')],
    ['dcid', 'code', 'identify', 'http://127.0.0.1/auth/discord', 'S256', 'none']
  );
  assert.match(q.get('state'), /^[\w-]{43}$/);
  assert.match(q.get('code_challenge'), /^[\w-]{43}$/);
  assert.match(s.flow, /^[\w-]{22}$/);
  assert.ok(!s.url.includes(s.flow) && !s.url.includes('dsecret'), "the flow id (the app's secret) and the client secret never go in the URL");
  assert.deepStrictEqual(await call('discord/finish', { flow: s.flow }, '10.2.0.1'), { status: 200, cors: '*', waiting: true });
  for (const flow of [5, 'short', 'x'.repeat(22) + '!', undefined]) assert.equal((await call('discord/finish', { flow }, '10.2.0.1')).status, 400);
});

test('Discord: a first sign-in makes an account (Discord-only), a second finds it; the result goes once; no token kept; password sign-in refused', async () => {
  const ip = '10.2.1.1';
  dc.user = { id: '1111111111111111', username: 'Nelly.Nel' };
  const a = await viaDiscord(ip);
  // the callback sends the browser on to a clean path (#529: never to 127.0.0.1); the proof and name ride only in a cookie for that path
  assert.deepStrictEqual([a.cb.status, a.cb.location, a.cb.headers.get('Cache-Control'), a.cb.headers.get('Referrer-Policy')], [302, '/auth/discord/done', 'no-store', 'no-referrer']);
  assert.match(a.cb.cookie, /^pf_dc_done=\d{6}Nelly\.Nel; Path=\/auth\/discord\/done; Max-Age=120; HttpOnly; Secure; SameSite=Lax$/);
  // the page: the name, the app link (tried once on load), the code to type (older apps), copy; locked down
  assert.match(a.proof, /^\d{6}$/);
  assert.equal(a.page.status, 200);
  assert.match(a.page.text, /<h1 id="head">Almost done<\/h1><p id="lead" class="lead">Signed in to Discord as Nelly\.Nel\. Open Ping Floyd to finish\.<\/p>/);
  // #675: what the browser will ask, above the button; once the link is tried, the page says it's finishing in the app
  assert.match(a.page.text, /<p class="ask">Your browser may ask to open Ping Floyd: choose <strong>Open<\/strong>\.<\/p>\n<a id="open"/);
  assert.match(a.page.text, /iframe[\s\S]*'Finishing in Ping Floyd…'[\s\S]*'You can close this tab\.'\)/);
  assert.match(a.page.text, /<meta name="darkreader-lock">/);
  assert.match(a.page.text, new RegExp(`<code id="code">${a.proof.slice(0, 3)} ${a.proof.slice(3)}</code>`));
  assert.match(a.page.text, /Didn't open\? Type this code in Ping Floyd[\s\S]*Copy code[\s\S]*never share this code/);
  const nonce = a.page.text.match(/<script nonce="([\w-]{22})">/)?.[1];
  assert.ok(nonce, 'one inline script, with a nonce');
  assert.equal(
    a.page.csp,
    `default-src 'none'; style-src 'unsafe-inline'; img-src 'self'; frame-src pingfloyd:; script-src 'nonce-${nonce}'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'`
  );
  assert.deepStrictEqual(
    ['Cache-Control', 'Referrer-Policy', 'X-Robots-Tag'].map((h) => a.page.headers.get(h)),
    ['no-store', 'no-referrer', 'noindex']
  );
  assert.equal(a.page.cookie, 'pf_dc_done=; Path=/auth/discord/done; Max-Age=0; HttpOnly; Secure; SameSite=Lax', 'read once, then cleared');
  assert.doesNotMatch(a.page.text, new RegExp(`${a.s.flow}|dsecret|refresh-secret|code=|127\\.0\\.0\\.1|https?://`));
  // a reload (the cookie gone) or another tab shows no code
  const again0 = await fetch(`http://127.0.0.1:${worker.port}/auth/discord/done`);
  const text0 = await again0.text();
  assert.equal(again0.status, 410);
  assert.ok(!text0.includes(a.proof) && !text0.includes('pingfloyd:'), 'no code without the cookie');
  assert.match(text0, /<h1>This page was already used<\/h1>/, 'not "Couldn\'t sign in": the sign-in may well have worked');
  assert.equal(again0.headers.get('Set-Cookie'), 'pf_dc_done=; Path=/auth/discord/done; Max-Age=0; HttpOnly; Secure; SameSite=Lax');
  // a name that would be markup is shown as text; a junk cookie shows nothing
  const odd = await fetch(`http://127.0.0.1:${worker.port}/auth/discord/done`, { headers: { Cookie: `pf_dc_done=123456${encodeURIComponent('<img src=x>"')}` } });
  assert.match(await odd.text(), /Signed in to Discord as &#60;img src=x&#62;&#34;\. Open/);
  for (const junk of ['12345', 'abcdef', '']) {
    const r = await fetch(`http://127.0.0.1:${worker.port}/auth/discord/done`, { headers: { Cookie: `pf_dc_done=${junk}` } });
    assert.equal(r.status, 410, junk);
  }
  const badName = await fetch(`http://127.0.0.1:${worker.port}/auth/discord/done`, { headers: { Cookie: 'pf_dc_done=123456%E0%A4%A' } });
  assert.match(await badName.text(), /<p id="lead" class="lead">Signed in with Discord\. Open Ping Floyd to finish\.<\/p>/, 'a name that does not decode is left out');
  const first = await a.finish();
  assert.equal(first.status, 200);
  assert.equal(first.user, 'nelly.nel'); // Discord's username, lowercased, as our allowed characters
  assert.match(first.token, /^[\w-]{43}$/);
  assert.match(first.ksalt, /^[\w-]{22}$/);
  assert.equal(first.pass, false);
  assert.equal(first.made, true, "a new account: the app uploads this device's settings as at a sign-up");
  assert.equal(first.recovery, undefined);
  assert.equal((await a.finish()).status, 410, 'the result is picked up once');
  const row = await call('peek', { user: 'nelly.nel' }, ip);
  assert.deepStrictEqual([row.pass, row.discord], [null, '1111111111111111']);
  for (const t of dc.tokens.keys()) assert.ok(!JSON.stringify(row).includes(t), "Discord's token is never stored");
  const dev = await call('devices', { token: first.token }, ip);
  assert.deepStrictEqual([dev.pass, dev.discord, dev.devices[0].label], [false, true, 'Test app']);
  // again: the same account, a new session
  const again = await (await viaDiscord(ip)).finish();
  assert.deepStrictEqual([again.status, again.user, again.made], [200, 'nelly.nel', false]);
  assert.notEqual(again.token, first.token);
  // another Discord user with the same name: a suffix; a name of junk: "discord…"
  dc.user = { id: '2222222222222222', username: 'nelly.nel' };
  assert.match((await (await viaDiscord(ip)).finish()).user, /^nelly\.nel-[a-z0-9]{4}$/);
  dc.user = { id: '3333333333333333', username: '<b>✨</b>' };
  assert.equal((await (await viaDiscord('10.2.1.2')).finish()).user, 'discordbb');
  // the Discord-only account has no password: a password sign-in gets the same answer as a wrong one
  const pw = await call('login', { user: 'nelly.nel', password: 'any password at all' }, '10.2.1.3');
  assert.deepStrictEqual([pw.status, pw.error], [403, 'Wrong username or password.']);
  assert.equal((await call('recover', { user: 'nelly.nel', code: 'AAAA-AAAA-AAAA-AAAA-AAAA', password: 'any password at all' }, '10.2.1.4')).status, 403);
});

test('Discord: a bad or reused state is refused, a declined consent says so, an expired flow is gone, the web goes back only to /?discord=1 with the proof in a cookie', async () => {
  const ip = '10.2.2.1';
  dc.user = { id: '4444444444444444', username: 'stater' };
  const bad = await viaDiscord(ip, { state: 'A'.repeat(43) });
  assert.deepStrictEqual([bad.page.status, /used, ran out or is unknown/.test(bad.page.text)], [400, true]);
  assert.equal((await viaDiscord(ip, { state: '<script>' })).page.status, 400);
  assert.equal((await bad.finish()).waiting, true, 'a wrong state leaves the real flow waiting');
  // the right state once; the same callback again is refused
  const ok = await viaDiscord(ip);
  const replay = await fetch(`http://127.0.0.1:${worker.port}/auth/discord?code=${dc.approve(ok.s.url)}&state=${ok.q.get('state')}`, { headers: { 'CF-Connecting-IP': ip } });
  assert.equal(replay.status, 400);
  assert.equal((await ok.finish()).status, 200);
  // declined on Discord's screen: the app hears why, once
  const no = await viaDiscord(ip, { error: 'access_denied' });
  assert.deepStrictEqual([no.page.status, no.cb.location, no.cb.cookie], [400, null, null]);
  assert.match(no.page.text, /<h1>Couldn&#39;t sign in<\/h1><p class="lead">Discord was not linked: access was declined\.<\/p>/);
  assert.ok(!no.page.text.includes('pingfloyd:') && !no.page.text.includes('<script'), 'an error page has no link and no script');
  assert.deepStrictEqual(await no.finish(), { status: 400, cors: '*', error: 'Discord was not linked: access was declined.' });
  // ran out: neither the callback nor the app gets anything, and the row goes
  const late = await call('discord/start', {}, ip);
  await call('peek', { expire: late.flow }, ip);
  const cb = await fetch(`http://127.0.0.1:${worker.port}/auth/discord?code=${dc.approve(late.url)}&state=${new URL(late.url).searchParams.get('state')}`);
  assert.deepStrictEqual([cb.status, /used, ran out or is unknown/.test(await cb.text())], [400, true]);
  assert.equal((await call('discord/finish', { flow: late.flow }, ip)).status, 410);
  // the web page started it: the callback sends it back to its own origin with a flag only (#556: no secret in any URL);
  // the proof is a cookie only discord/finish gets, for 2 minutes, and that call clears it
  const web = await viaDiscord(ip, { web: true });
  assert.deepStrictEqual([web.page.status, web.page.location], [302, '/?discord=1']);
  assert.match(web.proof, /^[\w-]{43}$/);
  assert.equal(web.page.cookie, `pf_discord=${web.proof}; Path=/account/discord/finish; Max-Age=120; HttpOnly; Secure; SameSite=Lax`);
  const webNo = await viaDiscord(ip, { web: true, error: 'access_denied' }); // a failure goes back to the page too, and clears the cookie
  assert.deepStrictEqual([webNo.page.status, webNo.page.location, webNo.page.cookie], [302, '/?discord=1', 'pf_discord=; Path=/account/discord/finish; Max-Age=0; HttpOnly; Secure; SameSite=Lax']);
  assert.equal((await webNo.finish()).status, 400);
  // no cookie, a wrong one, or the proof in the body instead: waiting, nothing handed over
  assert.equal((await web.finish(null)).waiting, true);
  assert.equal((await web.finish('B'.repeat(43))).waiting, true);
  assert.equal((await call('discord/finish', { flow: web.s.flow, proof: web.proof }, ip)).waiting, true, 'a proof in the body is ignored');
  const got = await web.finish();
  assert.deepStrictEqual([got.user, got.setCookie], ['stater', 'pf_discord=; Path=/account/discord/finish; Max-Age=0; HttpOnly; Secure; SameSite=Lax']);
  assert.equal((await web.finish()).status, 410, 'once');
});

test('Discord: the new callback /auth/discord and the old /oauth/discord both finish; the token exchange uses the path the flow came back to', async () => {
  const ip = '10.2.2.5';
  dc.user = { id: '4545454545454545', username: 'pather' };
  const old = await viaDiscord(ip, { web: true, path: '/oauth/discord', approveAs: 'http://127.0.0.1/oauth/discord' }); // a flow started before the switch
  assert.deepStrictEqual([old.page.status, old.page.location], [302, '/?discord=1']);
  assert.equal((await old.finish()).user, 'pather');
  const oldDesk = await viaDiscord(ip, { path: '/oauth/discord', approveAs: 'http://127.0.0.1/oauth/discord' });
  assert.equal((await oldDesk.finish()).user, 'pather');
  // Discord approved /oauth/discord but the browser lands on /auth/discord: the exchange sends /auth/discord, Discord refuses
  const mixed = await viaDiscord(ip, { approveAs: 'http://127.0.0.1/oauth/discord' });
  assert.deepStrictEqual([mixed.page.status, /Discord sign-in failed/.test(mixed.page.text)], [400, true]);
  const fresh = await viaDiscord(ip, { web: true });
  assert.equal((await fresh.finish()).user, 'pather');
});

test('Discord: link to a password account (consent asked), refused when another account has it; unlink only with a password; a Discord-only account sets one', async () => {
  const ip = '10.2.3.1';
  const pw = await call('signup', { user: 'linker', password: 'linker password' }, ip);
  dc.user = { id: '5555555555555555', username: 'LinkMe' };
  const link = await viaDiscord(ip, { token: pw.token });
  assert.equal(link.q.get('prompt'), 'consent');
  assert.equal(link.page.status, 200);
  assert.deepStrictEqual(await link.finish(), { status: 200, cors: '*', linked: true, name: 'LinkMe' });
  assert.equal((await call('devices', { token: pw.token }, ip)).discord, true);
  assert.equal((await call('discord/start', { link: true, token: 'z'.repeat(43) }, ip)).status, 401);
  // that Discord user now signs in to linker
  assert.equal((await (await viaDiscord(ip)).finish()).user, 'linker');
  // another account can't take it
  const other = await call('signup', { user: 'linker2', password: 'linker2 password' }, '10.2.3.2');
  const taken = await viaDiscord('10.2.3.2', { token: other.token });
  assert.equal(taken.page.status, 200); // Discord approved: the refusal comes with the result
  assert.deepStrictEqual(
    [(await taken.finish()).error, (await call('devices', { token: other.token }, '10.2.3.2')).discord],
    ['That Discord account is already linked to another Ping Floyd account.', false]
  );
  // #765: a first link needs a recent sign-in (a copied token alone can't add the copier's Discord)
  await call('peek', { user: 'linker2', stale: true }, '10.2.3.2');
  assert.equal((await call('discord/start', { link: true, token: other.token }, '10.2.3.2')).status, 403);
  // a Discord-only account can't unlink (it would be locked out) until it sets a password, without a current one
  dc.user = { id: '6666666666666666', username: 'onlydiscord' };
  const only = await (await viaDiscord('10.2.3.3')).finish();
  // #765: a link never replaces the Discord linked now (a copied token would swap in the copier's, then sign in with it)
  dc.user = { id: '6666666666666667', username: 'copier' };
  assert.equal((await (await viaDiscord('10.2.3.3', { token: only.token })).finish()).error, 'Another Discord account is linked to this one. Unlink it first.');
  dc.user = { id: '6666666666666666', username: 'onlydiscord' };
  assert.equal((await call('discord/unlink', { token: only.token }, '10.2.3.3')).status, 400);
  assert.equal((await call('recovery', { token: only.token, password: 'whatever it is' }, '10.2.3.3')).status, 403);
  // #765: a first password needs a recent sign-in (a copied token alone can't take the account), and brings a recovery code
  await call('peek', { user: 'onlydiscord', stale: true }, '10.2.3.3');
  const staleSet = await call('password', { token: only.token, next: 'only new password' }, '10.2.3.3');
  assert.deepStrictEqual([staleSet.status, staleSet.error], [403, 'Sign out and sign in with Discord again first, then set your password.']);
  assert.equal((await call('peek', { user: 'onlydiscord' }, '10.2.3.3')).pass, null, 'no password set');
  Object.assign(only, await (await viaDiscord('10.2.3.3')).finish()); // signed in again: fresh
  const set = await call('password', { token: only.token, next: 'only new password' }, '10.2.3.3');
  assert.deepStrictEqual([set.status, set.ksalt], [200, only.ksalt]);
  assert.match(set.recovery, /^[A-Z0-9-]{20,}$/);
  assert.equal((await call('login', { user: 'onlydiscord', password: 'only new password' }, '10.2.3.4')).status, 200);
  assert.equal((await call('password', { token: only.token, next: 'only third password' }, '10.2.3.3')).status, 400, 'now the current one is needed');
  // a password account's device signed in with Discord opens the secrets with the password: unlock checks it
  assert.equal((await call('unlock', { token: only.token, password: 'wrong password' }, '10.2.3.3')).status, 403);
  assert.equal((await call('unlock', { token: only.token, password: 'only new password' }, '10.2.3.3')).ok, true);
  // Unlink needs a recent sign-in too
  await call('peek', { user: 'onlydiscord', stale: true }, '10.2.3.3');
  assert.equal((await call('discord/unlink', { token: only.token }, '10.2.3.3')).status, 403);
  Object.assign(only, await call('login', { user: 'onlydiscord', password: 'only new password' }, '10.2.3.4'));
  assert.equal((await call('discord/unlink', { token: only.token }, '10.2.3.4')).ok, true);
  assert.equal((await call('devices', { token: only.token }, '10.2.3.4')).discord, false);
  assert.match((await (await viaDiscord('10.2.3.3')).finish()).user, /^onlydiscord-[a-z0-9]{4}$/, 'unlinked: that Discord user is someone new');
  // the recovery code from the first password works
  assert.equal((await call('recover', { user: 'onlydiscord', code: set.recovery, password: 'only fourth password' }, '10.2.3.5')).status, 200);
});

test('Discord: a sign-in or link someone sends you gives them nothing (login CSRF): only the device that started it gets the proof', async () => {
  const ip = '10.2.4.1',
    victimIp = '10.2.4.9';
  dc.user = { id: '7777777777777777', username: 'victim' };
  await (await viaDiscord(victimIp)).finish(); // the victim signed in with Discord before: Discord now approves at once
  // the attacker starts a sign-in and sends its Discord link; the victim's browser approves it and shows the code (to the victim)
  const atk = await viaDiscord(ip);
  assert.equal(atk.page.status, 200);
  for (const p of [null, undefined, 5]) assert.deepStrictEqual(await atk.finish(p ?? null), { status: 200, cors: '*', waiting: true }, 'no code: no token');
  assert.deepStrictEqual(await call('discord/finish', { flow: atk.s.flow, proof: 'A'.repeat(43) }, ip), { status: 200, cors: '*', waiting: true }, 'a desktop flow takes no web proof');
  // the victim's own app, waiting on its own flow, can't use that code either (nothing to match yet: not a try)
  const own = await call('discord/start', {}, victimIp);
  assert.deepStrictEqual(await call('discord/finish', { flow: own.flow, code: atk.proof }, victimIp), { status: 200, cors: '*', waiting: true, wrong: true });
  // guessing: 3 wrong codes end the flow (a 6-digit code, 3 tries: 3 in a million per link the victim opens)
  const wrong = String((Number(atk.proof) + 1) % 1e6).padStart(6, '0');
  assert.deepStrictEqual(await atk.finish(wrong), { status: 200, cors: '*', waiting: true, wrong: true });
  assert.deepStrictEqual(await atk.finish('12a456'), { status: 200, cors: '*', waiting: true, wrong: true }, 'junk counts as a try');
  assert.deepStrictEqual(await atk.finish(wrong), { status: 400, cors: '*', error: 'That code was wrong 3 times. Start again.' });
  assert.equal((await atk.finish()).status, 410, 'gone: even the right code is too late');
  // the same through the web: the attacker's web flow, the victim's browser comes back with the proof, the attacker has none
  const atkWeb = await viaDiscord(ip, { web: true });
  assert.equal((await atkWeb.finish(null)).waiting, true);
  assert.ok(!atkWeb.page.location.includes(atkWeb.proof), 'the proof never goes in a Location');
  assert.deepStrictEqual(await call('discord/finish', { flow: atkWeb.s.flow, code: '123456' }, ip), { status: 200, cors: '*', waiting: true }, 'a web flow takes no code (nor counts it)');
  // a link: the attacker, signed in, sends their Link Discord to the victim, who approves: nothing linked without the code
  const acc = await call('signup', { user: 'attacker', password: 'attacker password' }, ip);
  const link = await viaDiscord(ip, { token: acc.token });
  assert.equal((await link.finish(null)).waiting, true);
  assert.equal((await call('devices', { token: acc.token }, ip)).discord, false, "the victim's Discord is not linked to the attacker");
  // the app that holds the code gets the result (here, the victim's own account), after a typo or two and with spaces
  const again = await viaDiscord(ip);
  assert.equal((await again.finish(wrong === again.proof ? '000000' : wrong)).wrong, true);
  assert.equal((await again.finish(`${again.proof.slice(0, 3)} ${again.proof.slice(3)}`)).user, 'victim');
  assert.equal((await again.finish()).status, 410, 'once');
});

test('Discord: no secrets configured: off, and the callback is a clean "not set up" page', async () => {
  const bare = await unstable_dev('worker.ts', { config: 'wrangler.toml', ip: '127.0.0.1', persist: false, logLevel: 'error', experimental: { disableExperimentalWarning: true } });
  try {
    const base = `http://127.0.0.1:${bare.port}`;
    assert.deepStrictEqual(await (await fetch(`${base}/account/discord`)).json(), { on: false, private: false });
    const cb = await fetch(`${base}/oauth/discord?code=x&state=${'A'.repeat(43)}`);
    assert.equal(cb.status, 503);
    assert.match(await cb.text(), /Sign in with Discord isn&#39;t set up on this server yet\./);
    assert.match(cb.headers.get('Content-Security-Policy'), /^default-src 'none'/);
    const start = await (await fetch(`${base}/account/discord/start`, { method: 'POST', body: '{}' })).json();
    assert.equal(start.error, "Sign in with Discord isn't set up on this server yet.");
  } finally {
    await bare.stop();
  }
});

test('row writes are rationed: 10 sign-ins an hour per address; 5 new accounts a day per address, 200 in all ("busy today")', async () => {
  const ip = '10.0.9.1';
  await call('signup', { user: 'gus', password: 'gus password' }, ip);
  for (let i = 0; i < 9; i++) assert.equal((await call('login', { user: 'gus', password: 'gus password' }, ip)).status, 200, String(i));
  const eleventh = await call('login', { user: 'gus', password: 'gus password' }, ip);
  assert.deepStrictEqual([eleventh.status, eleventh.error], [429, 'Too many sign-ins from here. Try again in an hour.']);
  assert.equal((await call('login', { user: 'gus', password: 'gus password' }, '10.0.9.2')).status, 200);
  // one address: 5 new accounts, then the day's ration says so (before the hourly one)
  for (let i = 0; i < 5; i++) assert.equal((await call('signup', { user: `day${i}`, password: 'day password' }, '10.0.9.5')).status, 200, String(i));
  const sixth = await call('signup', { user: 'day5', password: 'day password' }, '10.0.9.5');
  assert.deepStrictEqual([sixth.status, sixth.error], [429, 'Too many new accounts from here today. Try again tomorrow.']);
  assert.equal((await call('signup', { user: 'day5', password: 'day password' }, '10.0.9.6')).status, 200); // another address
  // in all (SIGNUPS_ALL makes it 3 here, of 200), across addresses
  const small = await unstable_dev('worker.ts', {
    config: 'wrangler.toml',
    ip: '127.0.0.1',
    persist: false,
    logLevel: 'error',
    vars: { SIGNUPS_ALL: '3' },
    experimental: { disableExperimentalWarning: true }
  });
  try {
    const at = async (user, ip) => {
      const res = await fetch(`http://127.0.0.1:${small.port}/account/signup`, { method: 'POST', headers: { 'CF-Connecting-IP': ip }, body: JSON.stringify({ user, password: 'many password' }) });
      return { status: res.status, ...(await res.json()) };
    };
    for (let i = 0; i < 3; i++) assert.equal((await at(`many${i}`, `10.1.${i}.1`)).status, 200, String(i));
    const refused = await at('many3', '10.1.3.1');
    assert.deepStrictEqual([refused.status, refused.error], [429, 'Sign-up is busy today. Try again tomorrow.']);
  } finally {
    await small.stop();
  }
  assert.equal((await call('login', { user: 'gus', password: 'gus password' }, '10.0.9.3')).status, 200); // sign-in goes on
});

test('settings writes are rationed a day: per account, then all accounts together ("Sync is busy today"); reading goes on', async () => {
  const small = await unstable_dev('worker.ts', {
    config: 'wrangler.toml',
    ip: '127.0.0.1',
    persist: false,
    logLevel: 'error',
    vars: { SYNC_WRITES_ACCOUNT: '3', SYNC_WRITES_ALL: '5', DM_READS: '4' },
    experimental: { disableExperimentalWarning: true }
  });
  const at = async (what, body, ip) => {
    const res = await fetch(`http://127.0.0.1:${small.port}/account/${what}`, { method: 'POST', headers: { 'CF-Connecting-IP': ip }, body: JSON.stringify(body) });
    return { status: res.status, ...(await res.json()) };
  };
  try {
    const ann = (await at('signup', { user: 'daily-ann', password: 'ann password' }, '10.2.0.1')).token;
    const bob = (await at('signup', { user: 'daily-bob', password: 'bob password' }, '10.2.0.2')).token;
    const write = (token, i) => at('settings', { token, set: { name: { v: `N${i}`, t: Date.now() } } }, '10.2.0.3');
    for (let i = 0; i < 3; i++) assert.equal((await write(ann, i)).status, 200, String(i));
    const fourth = await write(ann, 3);
    assert.deepStrictEqual([fourth.status, fourth.error], [429, 'Sync is busy today. Try again later.']);
    assert.equal((await at('settings', { token: ann }, '10.2.0.3')).settings.name.v, 'N2'); // reading is not a write
    for (let i = 0; i < 2; i++) assert.equal((await write(bob, i)).status, 200, String(i)); // 5 in all
    assert.deepStrictEqual([(await write(bob, 2)).status, (await write(bob, 3)).error], [429, 'Sync is busy today. Try again later.']);
    // reading direct messages is, per account (here one row a call), and the settings go on
    for (let i = 0; i < 4; i++) assert.equal((await at('dms', { token: ann }, '10.2.0.4')).status, 200, String(i));
    const fifth = await at('dms', { token: ann }, '10.2.0.4');
    assert.deepStrictEqual([fifth.status, fifth.error], [429, 'Sync is busy today. Try again later.']);
    assert.equal((await at('dms', { token: bob }, '10.2.0.4')).status, 200);
    assert.equal((await at('settings', { token: ann }, '10.2.0.4')).status, 200);
  } finally {
    await small.stop();
  }
});

test('signed identities (#541): one for a room origin, checked offline; a wrong aud, an expired one, a changed byte or another key is refused', async () => {
  const { newIdentityKey, signIdentity, identityOf, audOf } = await import('./identity.ts');
  const k = await newIdentityKey();
  const pub = { kid: k.kid, key: k.key };
  const aud = 'wss://ping.example';
  const t = await signIdentity(k, 'acct-1', aud);
  assert.deepEqual(await identityOf(t, aud, pub), { sub: 'acct-1', ok: false });
  assert.deepEqual(await identityOf(await signIdentity(k, 'acct-1', aud, Date.now(), { dev: 'd1', dl: 'Mac app' }), aud, pub), { sub: 'acct-1', ok: false, dev: 'd1', dl: 'Mac app' }); // the device (#560): an id and a short plain label, kept in the member's small attachment
  assert.deepEqual(await identityOf(await signIdentity(k, 'acct-1', aud, Date.now(), { ok: true }), aud, pub), { sub: 'acct-1', ok: true }); // a private server's allowed account
  assert.equal(await identityOf(t, 'ws://10.0.0.5:7777', pub), null); // a friend's host can't pass it on
  assert.equal(await identityOf(t, aud, pub, Date.now() + 3600001), null); // expired after an hour
  const [body, sig] = t.split('.');
  const flip = (s, i) => s.slice(0, i) + (s[i] === 'A' ? 'B' : 'A') + s.slice(i + 1);
  assert.equal(await identityOf(`${flip(body, 5)}.${sig}`, aud, pub), null);
  assert.equal(await identityOf(`${body}.${flip(sig, 5)}`, aud, pub), null);
  const other = await newIdentityKey();
  assert.equal(await identityOf(await signIdentity({ ...other, kid: k.kid }, 'acct-1', aud), aud, pub), null); // signed by another key under this kid
  assert.equal(await identityOf(await signIdentity(other, 'acct-1', aud), aud, pub), null); // an unknown kid
  for (const junk of [undefined, '', 'a.b', 'a.b.c', 'x'.repeat(2000)]) assert.equal(await identityOf(junk, aud, pub), null);
  assert.deepEqual(['wss://Ping.example:443/room/x', 'ws://10.0.0.5:7777/', 'https://ping.example', 'nope'].map(audOf), ['wss://ping.example', 'ws://10.0.0.5:7777', null, null]);

  // the server: signed in only, for a ws(s) origin; the public key at GET /account/identity-key checks it
  const ip = '10.0.9.41';
  const { token } = await call('signup', { user: 'idan', password: 'correct horse' }, ip);
  assert.equal((await call('identity', { aud }, ip)).status, 401);
  assert.equal((await call('identity', { token, aud: 'https://ping.example' }, ip)).status, 400);
  const got = await call('identity', { token, aud: 'wss://ping.example/room/x' }, ip);
  assert.ok(got.exp > Date.now() + 3500000 && got.exp <= Date.now() + 3600000);
  const res = await fetch(`http://127.0.0.1:${worker.port}/account/identity-key`);
  assert.match(res.headers.get('Cache-Control'), /public/);
  const key = await res.json();
  assert.deepEqual(Object.keys(key).sort(), ['key', 'kid']); // never the private key
  const { sub, dev, dl, ok } = await identityOf(got.identity, aud, key);
  assert.equal(ok, false); // an open server: no list, nobody needs it
  assert.match(sub, /^[\da-f-]{36}$/);
  assert.match(dev, /^[\w-]{12}$/);
  assert.equal(dl, 'A device'); // the label the sign-in gave (none here)
  assert.equal((await identityOf((await call('identity', { token, aud }, ip)).identity, aud, key)).sub, sub); // the same account, the same key
});

test('a private server (ALLOWED_DISCORD): only allowed Discord accounts make accounts, join, create and peek; others are refused with nothing stored; in-app names; renames count at the next sign-in; a hosted room needs none of it', async () => {
  const os = require('os'),
    path = require('path'),
    net = require('net');
  const { DatabaseSync } = require('node:sqlite');
  const { client } = require('./test-client');
  const { startHost } = require('../desktop/host.ts');
  const { identityOf } = await import('./identity.ts');
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'pf-private-'));
  const open = worker;
  // made-up names, any case and spacing: compared lowercase
  worker = await unstable_dev('worker.ts', {
    config: 'wrangler.toml',
    ip: '127.0.0.1',
    persist: true,
    persistTo: dir,
    logLevel: 'error',
    vars: {
      ACCOUNTS_TEST: '1',
      DISCORD_CLIENT_ID: 'dcid',
      DISCORD_CLIENT_SECRET: 'dsecret',
      DISCORD_AUTH: `${dc.url}/oauth2/authorize`,
      DISCORD_API: `${dc.url}/api`,
      DISCORD_REDIRECT: 'http://127.0.0.1/auth/discord',
      ALLOWED_DISCORD: ' Dev.One  devtwo,\n'
    },
    experimental: { disableExperimentalWarning: true }
  });
  const aud = 'ws://ping.shittydev.com'; // the rooms' origin under wrangler dev (room.test.js's who test)
  // every row of every room's SQLite file (chat, kv, alarm...), as text
  const roomRows = () => {
    const at = path.join(dir, 'v3/do/ping-floyd-Room');
    if (!fs.existsSync(at)) return new Set();
    const all = fs
      .readdirSync(at)
      .filter((f) => /^[0-9a-f]{64}\.sqlite$/.test(f))
      .flatMap((f) => {
        const db = new DatabaseSync(path.join(at, f), { readOnly: true });
        const rows = db
          .prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE '\\_\\_miniflare%' ESCAPE '\\'") // the local runtime's own
          .all()
          .flatMap(({ name }) => {
            const q = db.prepare(`SELECT * FROM "${name}"`);
            q.setReadBigInts(true);
            return q.all().map((r) => f + name + JSON.stringify(r, (k, v) => (typeof v === 'bigint' ? String(v) : v)));
          });
        db.close();
        return rows;
      });
    return new Set(all);
  };
  const sockets = [];
  const join = async (room, identity, ip) => {
    const c = client(room, { port: worker.port, ip });
    sockets.push(c);
    await c.send({ t: 'join', name: `n${sockets.length}`, password: 'pw', ...(identity && { identity }) });
    return { ...(await Promise.race([c.next('welcome'), c.next('error')])), c };
  };
  const signIn = async (id, username, ip) => {
    dc.user = { id, username };
    return (await viaDiscord(ip)).finish();
  };
  const idOf = async (token, ip) => (await call('identity', { token, aud }, ip)).identity;
  try {
    const key = await (await fetch(`http://127.0.0.1:${worker.port}/account/identity-key`)).json();
    const okOf = async (token, ip) => (await identityOf(await idOf(token, ip), aud, key))?.ok;
    // sign-up: a password one is refused; a Discord one by a name not on the list too, and makes no account
    const pw = await call('signup', { user: 'stranger', password: 'correct horse' }, '10.6.0.1');
    assert.deepStrictEqual([pw.status, pw.code], [403, 'privateServer']);
    assert.deepStrictEqual(types(pw), types(fixture('http', 'account-error')[1])); // pf-proto's privateServer sample
    const outsider = await signIn('6000000000000001', 'Outsider', '10.6.0.2');
    assert.deepStrictEqual([outsider.status, outsider.token, outsider.code, outsider.name], [403, undefined, 'privateServer', 'Outsider']); // the app's "not on the list" card names them
    assert.match(outsider.error, /private/);
    assert.deepStrictEqual(await (await fetch(`http://127.0.0.1:${worker.port}/account/discord`)).json(), { on: true, private: true });
    assert.equal((await call('peek', { user: 'outsider' }, '10.6.0.2')).discord, undefined);
    // an older Discord name ("dev.one#4321": not unique) never counts as the built-in one
    dc.user = { id: '6000000000000009', username: 'dev.one', discriminator: '4321' };
    assert.equal((await (await viaDiscord('10.6.0.9')).finish()).status, 403);
    // a built-in name (another case): an account, and its identities say ok
    const dev = await signIn('6000000000000002', 'DEV.one', '10.6.0.3');
    assert.deepStrictEqual([dev.status, dev.made], [200, true]);
    assert.equal((await call('peek', { user: 'dev.one' }, '10.6.0.3')).dname, 'dev.one');
    assert.equal(await okOf(dev.token, '10.6.0.3'), true);

    // rooms: signed out, junk, or no identity: refused at once with privateServer, for a new room (a create) and nothing stored
    for (const [identity, ip] of [
      [undefined, '10.6.1.1'],
      ['junk.token', '10.6.1.2']
    ]) {
      const e = await join('dev-room', identity, ip);
      assert.deepStrictEqual([e.t, e.code, e.msg], ['error', 'privateServer', 'This server is private. Host your own room with Host in the desktop app.']);
    }
    assert.deepStrictEqual([...roomRows()], [], 'a refused create stores nothing');
    // the allowed account creates (it gets the admin key) and joins
    const made = await join('dev-room', await idOf(dev.token, '10.6.0.3'), '10.6.1.3');
    assert.equal(made.t, 'welcome');
    assert.ok(made.key, 'its maker');

    // Server access: an allowed person sees both lists, adds a name; built-in names stay
    const devices = await call('devices', { token: dev.token }, '10.6.0.3');
    assert.deepStrictEqual(devices.access, { builtIn: ['dev.one', 'devtwo'], added: [] });
    const added = await call('access', { token: dev.token, add: ' DevThree ' }, '10.6.0.3');
    assert.deepStrictEqual(
      added.added.map(({ name, by }) => [name, by]),
      [['devthree', 'dev.one']]
    );
    assert.equal((await call('access', { token: dev.token, add: 'no spaces allowed' }, '10.6.0.3')).status, 400);
    assert.equal((await call('access', { token: dev.token, add: 5 }, '10.6.0.3')).status, 400);
    const builtIn = await call('access', { token: dev.token, remove: 'DevTwo' }, '10.6.0.3');
    assert.deepStrictEqual([builtIn.status, builtIn.error], [400, "Built-in names can't be removed in the app."]);
    // that Discord user can now make an account and join
    const three = await signIn('6000000000000003', 'devthree', '10.6.0.4');
    assert.deepStrictEqual([three.status, three.made], [200, true]);
    assert.equal((await join('dev-room', await idOf(three.token, '10.6.0.4'), '10.6.1.4')).t, 'welcome');
    // a refused join to the existing room writes nothing either
    let before = roomRows();
    assert.equal((await join('dev-room', undefined, '10.6.1.5')).code, 'privateServer');
    assert.deepStrictEqual(roomRows(), before);
    // peeks: an allowed identity only
    const peekKey = (await made.c.next('peek')).peek;
    const peek = (id) => fetch(`http://127.0.0.1:${worker.port}/room/dev-room/peek?key=${peekKey}${id ? `&id=${id}` : ''}`);
    const nope = await peek();
    assert.deepStrictEqual([nope.status, await nope.text()], [403, 'Private.']);
    assert.equal((await peek(await idOf(dev.token, '10.6.0.3'))).status, 200);

    // a rename on Discord counts at that person's next Discord sign-in
    assert.equal((await signIn('6000000000000003', 'Renamed3', '10.6.0.5')).made, false);
    assert.equal(await okOf(three.token, '10.6.0.4'), false);
    assert.equal((await signIn('6000000000000003', 'devthree', '10.6.0.6')).made, false);
    assert.equal(await okOf(three.token, '10.6.0.4'), true);

    // an account from before #613 (Discord linked, no name kept): its identity says relink until a Discord sign-in keeps one
    const relinkOf = async (token, ip) => (await call('identity', { token, aud }, ip)).relink;
    assert.equal(await relinkOf(dev.token, '10.6.0.3'), undefined);
    dc.user = { id: '6000000000000002', username: 'dev.one', discriminator: '1234' }; // no unique name: none kept
    assert.equal((await (await viaDiscord('10.6.0.7')).finish()).made, false);
    assert.deepStrictEqual([await relinkOf(dev.token, '10.6.0.3'), await okOf(dev.token, '10.6.0.3')], [true, false]);
    assert.deepStrictEqual(types(await call('identity', { token: dev.token, aud }, '10.6.0.3')), types(fixture('http', 'identity-answer')[1])); // pf-proto's relink sample
    assert.equal((await signIn('6000000000000002', 'dev.one', '10.6.0.8')).made, false);
    assert.deepStrictEqual([await relinkOf(dev.token, '10.6.0.3'), await okOf(dev.token, '10.6.0.3')], [undefined, true]);

    // removing an in-app name: no new ok tokens at once; the account still signs in, the rooms refuse it, it can't add
    assert.deepStrictEqual((await call('access', { token: dev.token, remove: 'devthree' }, '10.6.0.3')).added, []);
    const old = await idOf(three.token, '10.6.0.4');
    assert.equal((await identityOf(old, aud, key)).ok, false);
    assert.equal((await join('dev-room', old, '10.6.1.6')).code, 'privateServer');
    assert.equal((await call('refresh', { token: three.token }, '10.6.0.4')).status, 200);
    assert.equal((await call('devices', { token: three.token }, '10.6.0.4')).access, undefined);
    assert.equal((await call('access', { token: three.token, add: 'devthree' }, '10.6.0.4')).status, 403);
    before = roomRows();
    assert.equal((await peek(old)).status, 403);
    assert.deepStrictEqual(roomRows(), before);

    // a hosted room (desktop/host.ts) never asks: anyone joins as before
    const port = await new Promise((res) => {
      const s = net.createServer().listen(0, '127.0.0.1', () => {
        const p = s.address().port;
        s.close(() => res(p));
      });
    });
    const h = startHost({ host: '127.0.0.1', port, password: 'pw', dataFile: path.join(dir, 'chat.json') });
    await h.ready;
    try {
      const ws = new (require('ws'))(`ws://127.0.0.1:${port}`);
      ws.once('open', () => ws.send(JSON.stringify({ t: 'join', name: 'guest', password: 'pw' })));
      assert.ok(await new Promise((r) => ws.on('message', (d) => JSON.parse(d).t === 'welcome' && r(true))));
      ws.close();
    } finally {
      h.close();
    }
  } finally {
    for (const c of sockets) c.ws.close();
    await worker.stop();
    worker = open;
  }
});

test('invites waiting (#548): 20 at most, the oldest give way; gone after 30 days; only a room leaves one, and only its own site shows it', async () => {
  const ip = '10.6.5.1';
  const [ann, bob] = [await call('signup', { user: 'leaver548', password: 'long enough' }, ip), await call('signup', { user: 'waits548', password: 'long enough' }, ip)];
  const aud = 'ws://ping.shittydev.com';
  const identity = (await call('identity', { token: ann.token, aud }, ip)).identity;
  const who = `a:${JSON.parse(Buffer.from((await call('identity', { token: bob.token, aud }, ip)).identity.split('.').at(-2), 'base64url')).sub}`;
  const waits = async (more = {}) => (await call('invites', { token: bob.token, ...more }, ip)).invites.map((i) => i.room);
  const { client } = require('./test-client');
  for (let i = 0; i < 22; i++) {
    const c = client(`waits-${i}`, { port: worker.port, ip: `10.6.6.${i}` });
    await c.send({ t: 'join', v: 2, name: 'ann', password: 'pw', identity });
    assert.ok(await c.next('welcome'));
    await c.send({ t: 'grant', who, later: true });
    assert.equal((await c.next('grant')).error, undefined);
    c.ws.close();
  }
  assert.deepStrictEqual(
    await waits(),
    Array.from({ length: 20 }, (_, i) => `waits-${i + 2}`)
  );
  // no route leaves one, and none without a session
  for (const what of ['leaveInvite', 'leaveinvite', 'waiting']) assert.equal((await call(what, { token: ann.token, account: who.slice(2) }, ip)).status, 404);
  assert.equal((await call('invites', { token: 'x'.repeat(43) }, ip)).status, 401);
  assert.deepStrictEqual((await call('invites', { token: ann.token, answered: [{ room: 'waits-5' }] }, ip)).invites, []);
  assert.equal((await waits({ answered: [{ room: 'waits-5' }] })).length, 19);
  await call('peek', { user: 'waits548', site: 'next.shittydev.com' }, ip);
  assert.deepStrictEqual(await waits({ site: 'next.shittydev.com', answered: [{ room: 'waits-6' }] }), []);
  await call('peek', { user: 'waits548', site: '127.0.0.1' }, ip); // this Worker's own (DISCORD_REDIRECT above)
  assert.equal((await waits()).length, 19, 'answering here left the other site alone');
  await call('peek', { user: 'waits548', age: 31 * 864e5 }, ip);
  assert.deepStrictEqual(await waits(), []);
});
