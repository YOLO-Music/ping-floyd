// renderer/sync.js: which settings follow an account (the page and server/accounts.ts share it).
const test = require('node:test');
const assert = require('node:assert');
const fs = require('fs');
const path = require('path');
const { SYNC_KEYS, isSynced, pruneSettings, GONE_KEEP, roomsUnion, syncHash, isSecret, sealedOf, syncKey, sealValue, openValue, roomOwnerKey } = require('../renderer/sync.js');

test('the allowlist: the shared settings, never what belongs to a device', () => {
  for (const k of [
    'name',
    'pic',
    'profile',
    'statusText',
    'statusEmoji',
    'statusUntil',
    'presence',
    'presenceUntil',
    'chatFont',
    'theme',
    'accent',
    'rooms',
    'ownerKey',
    'people',
    'pttKey',
    'dnd',
    'msgSound',
    'msgSoundKind',
    'jamVoice',
    'jamSongs',
    'jamTakes',
    'notify',
    'notifyToast',
    'notifyBadge',
    'notifyFlash',
    'soundJoin',
    'soundMute',
    'soundBoard',
    'songLevel',
    'notifyRoom:wss://ping.shittydev.com/room/band',
    'mute:wss://ping.shittydev.com/room/band',
    'mute:wss://ping.shittydev.com/room/band:general',
    'scenes',
    'stripPresets',
    'saved',
    'adminKey:wss://ping.shittydev.com/room/band',
    'notify:wss://ping.shittydev.com/room/band'
  ])
    assert.ok(isSynced(k), k);
  for (const k of [
    'inputs',
    'outputId',
    'camera',
    'speaker',
    'zoom',
    'jamOffset:Mic',
    'jamTake:1',
    'midi',
    'account',
    'accountSync',
    'address',
    'accountKey',
    'accountKsalt',
    'adminKey:',
    'notify:',
    'mute:',
    'notifyRoom:',
    `adminKey:${'x'.repeat(200)}`,
    'notifyAsked',
    'seen:x',
    'drafts:wss://ping.shittydev.com/room/band',
    'soundVolume'
  ])
    assert.ok(!isSynced(k), k);
  // every synced key is one the page really uses
  const src = fs
    .readdirSync(path.join(__dirname, '../renderer'))
    .filter((f) => f.endsWith('.js'))
    .map((f) => require('./classic')(f))
    .join('\n');
  // statusStore(): people.js's status (#743), in localStorage when signed in
  for (const k of SYNC_KEYS) assert.match(src, new RegExp(`(localStorage|statusStore\\(\\))(\\.${k}\\b|\\['${k}'\\])`), k);
});

test("saved for later: a synced key whose capped list (50 rows, clamped fields) fits the account's size limit", () => {
  const { SYNC_MAX } = require('../renderer/sync.js');
  assert.ok(SYNC_KEYS.includes('saved'));
  const row = {
    room: 'wss://ping.shittydev.com/room/' + 'r'.repeat(40),
    channel: 'jam:' + 'c'.repeat(30),
    id: 999999,
    ts: 1797225438292,
    name: 'n'.repeat(32),
    snippet: 's'.repeat(80),
    remindAt: 1797225438292,
    done: 1
  };
  assert.ok(JSON.stringify(Array(50).fill(row)).length < SYNC_MAX / 2, "the worst case is under half the account's budget");
});

test("roomsUnion: the account's rooms first, then this device's others, 10 kept; junk is no rooms", () => {
  const r = (...a) => JSON.stringify(a.map((address) => ({ address, password: 'pw' })));
  assert.deepStrictEqual(
    JSON.parse(roomsUnion(r('a', 'b'), r('b', 'c'))).map((x) => x.address),
    ['a', 'b', 'c']
  );
  assert.deepStrictEqual(
    JSON.parse(roomsUnion(r('a'), undefined)).map((x) => x.address),
    ['a']
  );
  assert.deepStrictEqual(
    JSON.parse(roomsUnion('not json', r('z'))).map((x) => x.address),
    ['z']
  );
  assert.equal(JSON.parse(roomsUnion(r(...'abcdefgh'), r(...'ijklmn'))).length, 10);
});

test('syncHash: equal values alike, a change differs', () => {
  assert.equal(syncHash('{"color":"teal"}'), syncHash('{"color":"teal"}'));
  assert.notEqual(syncHash('{"color":"teal"}'), syncHash('{"color":"tea1"}'));
  assert.notEqual(syncHash(''), syncHash('a'));
});

test('secrets: encrypted round trip, a new IV each time with the same fingerprint, a wrong key or key name fails cleanly', async () => {
  assert.deepStrictEqual(['rooms', 'ownerKey', 'adminKey:wss://x/room/a', 'name', 'notify:wss://x/room/a', 'people'].map(isSecret), [true, true, true, false, false, false]);
  const t0 = performance.now();
  const key = await syncKey('correct horse', 'c2FsdHNhbHRzYWx0c2FsdA');
  console.log(`# syncKey (PBKDF2-SHA256, 600,000 iterations) in Node: ${(performance.now() - t0).toFixed(0)} ms`);
  assert.match(key, /^[\w-]{43}$/);
  assert.equal(await syncKey('correct horse', 'c2FsdHNhbHRzYWx0c2FsdA'), key, 'the same password and salt: the same key on every device');
  assert.notEqual(await syncKey('correct horse', 'b3RoZXJzYWx0b3RoZXJzYQ'), key);
  const rooms = JSON.stringify([{ address: 'band', password: 'hunter22' }]);
  const a = await sealValue(key, 'rooms', rooms),
    b = await sealValue(key, 'rooms', rooms);
  assert.equal(sealedOf(a), a);
  assert.doesNotMatch(a, /hunter22|band/);
  assert.notEqual(a, b, 'a new IV each time');
  assert.equal(syncHash(await openValue(key, 'rooms', a)), syncHash(await openValue(key, 'rooms', b)), "the fingerprint is the plaintext's");
  assert.equal(await openValue(key, 'rooms', a), rooms);
  assert.equal(await openValue(await syncKey('wrong horse', 'c2FsdHNhbHRzYWx0c2FsdA'), 'rooms', a), null);
  assert.equal(await openValue(key, 'adminKey:wss://x/room/a', a), null, 'a value moved to another key');
  const o = JSON.parse(a);
  assert.equal(await openValue(key, 'rooms', JSON.stringify({ ...o, ct: o.ct.slice(0, -2) + (o.ct.endsWith('AA') ? 'BA' : 'AA') })), null, 'tampered');
  for (const v of [rooms, 'not json', null, '{"enc":"v1"}', JSON.stringify({ ...o, extra: 1 })]) {
    assert.equal(sealedOf(v), null);
    assert.equal(await openValue(key, 'rooms', v), null);
  }
});

test("roomOwnerKey: our room server's rooms get the ownerKey; any other host one of its own, the same each time (#418)", async () => {
  const { ownerKeyOf } = require('../shared/rules.ts');
  const S = 'wss://ping.shittydev.com',
    k = 'k'.repeat(32),
    host = 'ws://192.168.1.5:7777';
  assert.equal(await roomOwnerKey(k, `${S}/room/band`, S), k);
  const a = await roomOwnerKey(k, host, S);
  assert.notEqual(a, k);
  assert.equal(ownerKeyOf(a), a); // the servers take it as an ownerKey
  assert.equal(await roomOwnerKey(k, host, S), a); // stable: a reconnect or the host's restart keeps what you made yours
  for (const other of ['ws://192.168.1.6:7777', 'ws://192.168.1.5:7778', 'wss://ping.shittydev.com.evil.example/room/band', 'wss://evil.example/room/band'])
    assert.notEqual(await roomOwnerKey(k, other, S), a, other);
  for (const fake of [
    'wss://ping.shittydev.com.evil.example/room/band',
    'wss://ping.shittydev.com@evil.example/room/band',
    'wss://ping.shittydev.com:8443/room/band',
    'ws://ping.shittydev.com/room/band',
    'wss://evil.example/room/wss://ping.shittydev.com/room/',
    'wss://104.21.0.1/room/band',
    'wss://ping.shittydev.co/room/band'
  ])
    assert.notEqual(await roomOwnerKey(k, fake, S), k, fake); // a look-alike isn't ours
  assert.equal(await roomOwnerKey(k, 'WSS://Ping.ShittyDev.com:443/room/band', S), k); // ours however it is typed
  assert.equal(await roomOwnerKey(k, 'ws://192.168.1.5:7777/', S), a); // the same host typed another way: the same key
  assert.equal(await roomOwnerKey(k, 'ws://Host.Example:7777', S), await roomOwnerKey(k, 'ws://host.example:7777/', S));
  assert.notEqual(await roomOwnerKey('j'.repeat(32), host, S), a); // another install
});

test('pruneSettings: removals and keys no longer synced go once 60 days old; live values and newer ones stay (#599)', () => {
  const now = Date.now(),
    old = now - GONE_KEEP - 1;
  const doc = {
    name: { v: 'Ann', t: old },
    'mute:wss://x/room/a': { v: null, t: old },
    'mute:wss://x/room/b': { v: null, t: now - GONE_KEEP + 1000 },
    'adminKey:wss://x/room/a': { v: 'k', t: old },
    gone: { v: 'x', t: old },
    newer: { v: 'x', t: now } // a newer app's key under a rolled-back server: kept a while
  };
  assert.equal(pruneSettings(doc, now), true);
  assert.deepStrictEqual(Object.keys(doc), ['name', 'mute:wss://x/room/b', 'adminKey:wss://x/room/a', 'newer']);
  assert.equal(pruneSettings(doc, now), false, 'nothing more to drop');
});
