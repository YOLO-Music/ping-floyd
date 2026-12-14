// native-host.js's disk side without Electron: a stub electron module, userData a temporary folder
const test = require('node:test');
const assert = require('node:assert');
const fs = require('fs');
const os = require('os');
const path = require('path');

const userData = fs.mkdtempSync(path.join(os.tmpdir(), 'pf-native-'));
const app = { getPath: () => userData, isPackaged: false };
require.cache[require.resolve('electron')] = { loaded: true, exports: { app, net: {}, ipcMain: {}, dialog: {}, BrowserWindow: {}, MessageChannelMain: class {}, nativeImage: {}, shell: {} } };
const { native, strand, writeJson } = require('./native-host');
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
