// native-host.js's disk side without Electron: a stub electron module, userData a temporary folder
const test = require('node:test');
const assert = require('node:assert');
const fs = require('fs');
const os = require('os');
const path = require('path');

const userData = fs.mkdtempSync(path.join(os.tmpdir(), 'pf-native-'));
const app = { getPath: () => userData, isPackaged: false };
require.cache[require.resolve('electron')] = { loaded: true, exports: { app, net: {}, ipcMain: {}, dialog: {}, BrowserWindow: {}, MessageChannelMain: class {}, nativeImage: {}, shell: {} } };
const { native, strand, writeJson, presetRun, jamWhole } = require('./native-host');
test.after(() => fs.rmSync(userData, { recursive: true, force: true }));

test('strand: a take cut short is offered (a FLAC at any size); an armed, never recorded WAV (a header only) or none is forgotten', () => {
  const dir = path.join(userData, 'takes');
  fs.mkdirSync(dir, { recursive: true });
  fs.writeFileSync(path.join(dir, 'real.flac.wav'), Buffer.alloc(50000)); // pf-host's FLAC conversion never ran: the WAV is the take
  fs.writeFileSync(path.join(dir, 'empty.flac.wav'), Buffer.alloc(80)); // a WAV header
  fs.writeFileSync(path.join(dir, 'quiet.flac'), Buffer.alloc(200)); // a finished FLAC of silence: ~180 bytes a second
  for (const t of ['real', 'empty', 'quiet', 'none']) native.takes.set(t, null);
  for (const t of ['real', 'empty', 'quiet', 'none']) strand(t);
  assert.deepStrictEqual(native.takes.get('real'), { take: 'real', ext: 'wav', size: 50000, crashed: true });
  assert.deepStrictEqual(native.takes.get('quiet'), { take: 'quiet', ext: 'flac', size: 200, crashed: true });
  assert.deepStrictEqual(['empty', 'none'].map((t) => native.takes.has(t)), [false, false]);
  assert.deepStrictEqual(fs.readdirSync(dir).sort(), ['quiet.flac', 'real.wav']);
});

test('jamWhole: a jam position the page sends is refused unless whole and in range (never replaced); a missing one takes its default only where it has one', () => {
  assert.strictEqual(jamWhole(4800, 0, 9600, 'pos'), 4800);
  for (const bad of [1.5, -1, 9601, '4800', NaN, null, undefined]) assert.throws(() => jamWhole(bad, 0, 9600, 'pos'), /pos must be a whole number, 0 to 9600/, String(bad));
  assert.strictEqual(jamWhole(undefined, 0, 9600, 'pre', 24000), 24000);
  assert.throws(() => jamWhole(0.5, 0, 9600, 'pre', 24000), /pre must be/);
});

test('writeJson: an unchanged value is not written again', (t) => {
  const f = path.join(userData, 'racks', 'k.json');
  const writes = t.mock.method(fs, 'writeFileSync');
  writeJson(f, { amp: 'a', pre: [{ uid: 'x', slot: 3 }] });
  writeJson(f, { amp: 'a', pre: [{ uid: 'x', slot: 4 }] }); // slot isn't saved
  assert.strictEqual(writes.mock.callCount(), 1);
  writeJson(f, { amp: 'b', pre: [] });
  assert.strictEqual(writes.mock.callCount(), 2);
  assert.deepStrictEqual(JSON.parse(fs.readFileSync(f, 'utf8')), { amp: 'b', pre: [] });
});

test('presetRun load: a page-given `__proto__` key reads nothing inherited (no rack written, Object.prototype untouched)', async () => {
  const id = '11111111-2222-4333-8444-555555555555';
  fs.mkdirSync(path.join(userData, 'presets'), { recursive: true });
  fs.writeFileSync(path.join(userData, 'presets', `${id}.json`), JSON.stringify({ racks: { real: { pre: [] } } }));
  fs.mkdirSync(path.join(userData, 'racks'), { recursive: true });
  fs.writeFileSync(path.join(userData, 'racks', 'old.json'), JSON.stringify({ inputs: [0, 1] }));
  const r = await presetRun({ do: 'load', id, map: [['__proto__', 'fresh1', 'old'], ['constructor', 'fresh2'], ['real', 'fresh3', 'old']] });
  assert.deepStrictEqual(r, { loaded: ['fresh3'] });
  assert.equal(Object.prototype.inputs, undefined);
  assert.deepStrictEqual(['fresh1', 'fresh2'].map((k) => fs.existsSync(path.join(userData, 'racks', `${k}.json`))), [false, false]);
  assert.deepStrictEqual(JSON.parse(fs.readFileSync(path.join(userData, 'racks', 'fresh3.json'), 'utf8')), { pre: [], inputs: [0, 1] });
});
