// renderer/sync.js: which settings follow an account (the page and server/accounts.js share it).
const test = require('node:test');
const assert = require('node:assert');
const fs = require('fs');
const path = require('path');
const { SYNC_KEYS, isSynced, roomsUnion, syncHash } = require('./renderer/sync.js');

test('the allowlist: the shared settings, never what belongs to a device', () => {
  for (const k of ['name', 'pic', 'profile', 'chatFont', 'rooms', 'ownerKey', 'people', 'pttKey', 'dnd', 'msgSound', 'msgSoundKind', 'jamAlerts', 'notify', 'notifyToast', 'notifyBadge', 'notifyFlash', 'soundJoin', 'soundBoard', 'songLevel',
    'notifyRoom:wss://ping.shittydev.com/room/band', 'mute:wss://ping.shittydev.com/room/band', 'mute:wss://ping.shittydev.com/room/band:general',
    'scenes', 'stripPresets', 'adminKey:wss://ping.shittydev.com/room/band', 'notify:wss://ping.shittydev.com/room/band']) assert.ok(isSynced(k), k);
  for (const k of ['inputs', 'outputId', 'camera', 'speaker', 'zoom', 'jamOffset:Mic', 'jamTake:1', 'midi', 'account', 'accountSync', 'address',
    'adminKey:', 'notify:', 'mute:', 'notifyRoom:', `adminKey:${'x'.repeat(200)}`, 'notifyAsked', 'seen:x', 'soundVolume']) assert.ok(!isSynced(k), k);
  // every synced key is one the page really uses
  const src = fs.readdirSync(path.join(__dirname, 'renderer')).filter((f) => f.endsWith('.js')).map((f) => fs.readFileSync(path.join(__dirname, 'renderer', f), 'utf8')).join('\n');
  for (const k of SYNC_KEYS) assert.match(src, new RegExp(`localStorage(\\.${k}\\b|\\['${k}'\\])`), k);
});

test('roomsUnion: the account\'s rooms first, then this device\'s others, 10 kept; junk is no rooms', () => {
  const r = (...a) => JSON.stringify(a.map((address) => ({ address, password: 'pw' })));
  assert.deepStrictEqual(JSON.parse(roomsUnion(r('a', 'b'), r('b', 'c'))).map((x) => x.address), ['a', 'b', 'c']);
  assert.deepStrictEqual(JSON.parse(roomsUnion(r('a'), undefined)).map((x) => x.address), ['a']);
  assert.deepStrictEqual(JSON.parse(roomsUnion('not json', r('z'))).map((x) => x.address), ['z']);
  assert.equal(JSON.parse(roomsUnion(r(...'abcdefgh'), r(...'ijklmn'))).length, 10);
});

test('syncHash: equal values alike, a change differs', () => {
  assert.equal(syncHash('{"color":"teal"}'), syncHash('{"color":"teal"}'));
  assert.notEqual(syncHash('{"color":"teal"}'), syncHash('{"color":"tea1"}'));
  assert.notEqual(syncHash(''), syncHash('a'));
});
