// nativeRun (desktop/native-host.ts): what the page may ask of pf-host, checked in main (the IPC trust boundary). A fake
// pf-host answers every command ok and records it, so this runs anywhere (Linux CI has no pf-host build): a refused
// command sends nothing, an accepted one sends only clamped values.
const test = require('node:test');
const assert = require('node:assert');
const fs = require('fs');
const os = require('os');
const path = require('path');

process.env.PF_NATIVE_NULL = '1';
const userData = fs.mkdtempSync(path.join(os.tmpdir(), 'pf-native-run-'));
const app = { getPath: () => userData, isPackaged: false };
require.cache[require.resolve('electron')] = { loaded: true, exports: { app, net: {}, ipcMain: {}, dialog: {}, BrowserWindow: {}, MessageChannelMain: class {}, nativeImage: {}, shell: {} } };
const { native, nativeRun } = require('../desktop/native-host.ts');
test.after(() => fs.rmSync(userData, { recursive: true, force: true }));

let sent = [];
const replies = { list: { types: [{ type: 'null', inputs: ['Mic A', 'Iface'], outputs: ['Out'] }] } };
test.beforeEach(() => {
  sent = [];
  native.proc = {
    stdin: {
      write(line) {
        const m = JSON.parse(line);
        sent.push(m);
        setImmediate(() => native.waiting.get(m.id)?.({ ok: true, ...replies[m.cmd] }));
      }
    }
  };
  native.ready = Promise.resolve();
  native.opened = { key: 'x', reply: { inputNames: ['In 1', 'In 2'], outputNames: ['Out 1', 'Out 2'] } };
  native.open = { device: 'Iface' };
  native.aux = null;
  native.track = null;
  native.strips = [{ key: 'g1', id: 3, applied: true, rack: { pre: [], post: [] }, mix: {} }];
});
const refused = async (cmd, args, re) => {
  await assert.rejects(nativeRun(cmd, args), re, `${cmd} ${JSON.stringify(args)}`);
  assert.deepStrictEqual(sent, [], `${cmd}: nothing reaches pf-host`);
};

test('nativeRun: an unknown command is refused', () => refused('quit', {}, /Unknown guitar engine command/));

test("nativeRun forget: a strip key that isn't a plain name (a path) is refused before any file is touched", async () => {
  const outside = path.join(userData, 'keep.json');
  fs.writeFileSync(outside, '{}');
  for (const key of ['../keep', 'a/b', '', 'x'.repeat(65), 'g1.json']) await refused('forget', { key }, /Bad guitar strip key/);
  assert.ok(fs.existsSync(outside));
  await nativeRun('forget', { key: 'g1' });
  assert.deepStrictEqual(native.strips, [], 'a plain key forgets the strip');
});

test('nativeRun strips: refused with no interface open, too many, a bad or repeated key, or an aux strip with no other input open', async () => {
  native.opened = null;
  await refused('strips', { list: [{ key: 'g1' }] }, /isn't open/);
  native.opened = { key: 'x', reply: {} };
  await refused('strips', { list: [] }, /1 to 16/);
  await refused('strips', { list: 'g1' }, /1 to 16/);
  await refused('strips', { list: Array.from({ length: 17 }, (_, i) => ({ key: `g${i}` })) }, /1 to 16/);
  await refused('strips', { list: [{ key: '../g' }] }, /Bad guitar strip key/);
  await refused('strips', { list: [{ key: 'g1' }, { key: 'g1' }] }, /Bad guitar strip key/);
  await refused('strips', { list: [{ key: 'g1', aux: true }] }, /other input isn't open/);
});

test("nativeRun mix: an unknown strip or a value that isn't a number is refused; levels are clamped before pf-host gets them", async () => {
  await refused('mix', { key: 'nope', gain: 0 }, /No such interface strip/);
  for (const [k, v] of [
    ['gain', '0'],
    ['gain', NaN],
    ['trim', Infinity],
    ['pan', null]
  ])
    await refused('mix', { key: 'g1', [k]: v }, /number/);
  await nativeRun('mix', { key: 'g1', gain: 1e9, trim: -1e9, pan: 7, send: 'yes', solo: true });
  assert.deepStrictEqual(
    sent.map(({ id, ...m }) => m),
    [{ cmd: 'mix', strip: 3, gain: 18, trim: -24, pan: 1, solo: true, monitor: false }],
    'send: not a boolean, left out'
  );
  sent = [];
  await nativeRun('mix', { key: 'g1', gain: -1e9, pan: -7 });
  assert.strictEqual(sent[0].gain, -100);
  assert.strictEqual(sent[0].pan, -1);
  sent = [];
  await refused('mix', { track: true, send: 1 }, /on or off/);
});

test('nativeRun track: volume clamped to 0-1, seek never negative, anything else not sent; no track loaded: nothing', async () => {
  assert.deepStrictEqual(await nativeRun('track', { play: true }), { loaded: false });
  assert.deepStrictEqual(sent, []);
  native.track = { load: 'x.wav', loop: false, volume: 0.8, seek: 0 };
  await nativeRun('track', { volume: 5, seek: -3, play: 'yes', loop: true, load: '/etc/passwd' });
  assert.deepStrictEqual(
    sent.map(({ id, ...m }) => m),
    [{ cmd: 'track', loop: true, volume: 1, seek: 0 }]
  );
  assert.strictEqual(native.track.load, 'x.wav', 'the page never names the file');
});

test("nativeRun rack commands: a strip that isn't applied, an effect slot that doesn't exist, or a channel off the interface is refused", async () => {
  await refused('add', { key: 'nope', uid: 'builtin:reverb' }, /isn't ready/);
  native.strips[0].applied = false;
  await refused('rack', { key: 'g1' }, /isn't ready/);
  native.strips[0].applied = true;
  for (const cmd of ['remove', 'move', 'bypass']) await refused(cmd, { key: 'g1', slot: 9 }, /No such effect/);
  for (const inputs of [[2], [1, 0], [0, 2], [-1], ['0'], [0, 1, 2]]) await refused('route', { key: 'g1', inputs, outputs: [0, 1] }, /No such channel/);
  await refused('route', { key: 'g1', inputs: [0], outputs: [1, 2] }, /No such channel/);
});

test('nativeRun aux: only another input the aux type lists, never the interface itself', async () => {
  native.opened = null;
  await refused('aux', { device: 'Mic A' }, /isn't open/);
  native.opened = { key: 'x', reply: {} };
  await assert.rejects(nativeRun('aux', { device: 'Nope' }), /No other input/);
  await assert.rejects(nativeRun('aux', { device: 'Iface' }), /No other input/);
  assert.ok(
    sent.every((m) => m.cmd === 'list'),
    'only asked what there is'
  );
});
