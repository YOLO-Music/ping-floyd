// native-host.js's disk side without Electron: a stub electron module, userData a temporary folder
const test = require('node:test');
const assert = require('node:assert');
const fs = require('fs');
const os = require('os');
const path = require('path');

process.env.PF_NATIVE_NULL = '1'; // pf-host's null device only (no audio I/O), as in a test copy
const userData = fs.mkdtempSync(path.join(os.tmpdir(), 'pf-native-'));
const app = { getPath: () => userData, isPackaged: false };
require.cache[require.resolve('electron')] = { loaded: true, exports: { app, net: {}, ipcMain: {}, dialog: {}, BrowserWindow: {}, MessageChannelMain: class {}, nativeImage: {}, shell: {} } };
const { native, strand, writeJson, presetRun, jamWhole, nativeRun } = require('../desktop/native-host');
test.after(() => fs.rmSync(userData, { recursive: true, force: true }));

const quit = async () => {
  const p = native.proc;
  if (!p) return;
  const gone = new Promise((r) => p.once('exit', r));
  p.stdin.end();
  await gone;
}; // nativeExit has run: no proc
const EXE = path.join(__dirname, '../native/engine/build/out/pf-host_artefacts/Release', process.platform === 'win32' ? 'pf-host.exe' : 'pf-host');
const NATIVE = { skip: (!['darwin', 'win32'].includes(process.platform) || !fs.existsSync(EXE)) && 'pf-host not built' };
test('pf-host started only to list devices (a mixer with browser strips) quits at the first idle tick, 5 s; the next command starts a new one', NATIVE, async (t) => {
  t.mock.timers.enable({ apis: ['setInterval'] }); // pf-host's idle poll (its replies' timeouts stay real)
  assert.ok((await nativeRun('list')).length);
  const first = native.proc,
    gone = new Promise((r) => first.once('exit', r));
  t.mock.timers.tick(5000);
  assert.strictEqual(native.proc, null, 'stopped at 5 s');
  await gone;
  assert.ok((await nativeRun('list')).length, 'started again on demand');
  assert.ok(native.proc && native.proc !== first);
  await quit();
});

test("after an idle quit, reopening the interface brings the strip's effects back", NATIVE, async (t) => {
  t.mock.timers.enable({ apis: ['setInterval'] }); // pf-host's idle poll (its replies' timeouts stay real)
  const [{ type, outputs }] = await nativeRun('list');
  const open = () => nativeRun('open', { type, device: outputs[0], buffer: 64 }),
    strips = () => nativeRun('strips', { list: [{ key: 'idle1' }] });
  await open();
  await strips();
  const rack = await nativeRun('add', { key: 'idle1', side: 'post', uid: 'builtin:reverb' });
  assert.strictEqual(rack.post.length, 1);
  await nativeRun('close');
  const first = native.proc;
  await nativeRun('list'); // the mixer reopened: a list on a running pf-host keeps its 30 s
  t.mock.timers.tick(25000);
  assert.strictEqual(native.proc, first, 'still there at 25 s');
  t.mock.timers.tick(5000);
  assert.strictEqual(native.proc, null, 'quit 30 s after the close');
  await open();
  assert.ok(native.proc && native.proc !== first, 'a new pf-host');
  const back = (await strips()).strips.idle1.rack;
  assert.deepStrictEqual(
    back.post.map((e) => e.name),
    rack.post.map((e) => e.name),
    'the effect is back'
  );
  await nativeRun('close');
  await quit();
});

test('a plug-in window still shown keeps pf-host running after the interface closes; hiding it lets it quit', NATIVE, async (t) => {
  t.mock.timers.enable({ apis: ['setInterval'] }); // pf-host's idle poll (its replies' timeouts stay real)
  await nativeRun('list');
  const proc = native.proc;
  native.editors.add('main:0'); // as nativeRun('editor', { key, show: true }) leaves it (a real window would open on screen here)
  t.mock.timers.tick(60000);
  assert.strictEqual(native.proc, proc, 'still running at 60 s');
  await nativeRun('editor', { show: false }); // every window hidden (main.js on a reload)
  assert.strictEqual(native.editors.size, 0);
  t.mock.timers.tick(30000);
  assert.strictEqual(native.proc, null, 'quit 30 s after');
});

test('strand: a take cut short is offered (a FLAC at any size); an armed, never recorded WAV (a header only) or none is forgotten', () => {
  const dir = path.join(userData, 'takes');
  fs.mkdirSync(dir, { recursive: true });
  fs.writeFileSync(path.join(dir, 'real.flac.wav'), Buffer.alloc(50000)); // pf-host stopped mid-take: the WAV is the take
  fs.writeFileSync(path.join(dir, 'real.part.flac'), Buffer.alloc(30000)); // and its live FLAC, never finished: deleted
  fs.writeFileSync(path.join(dir, 'empty.flac.wav'), Buffer.alloc(80)); // a WAV header
  fs.writeFileSync(path.join(dir, 'quiet.flac'), Buffer.alloc(200)); // a finished FLAC of silence: ~180 bytes a second
  for (const t of ['real', 'empty', 'quiet', 'none']) native.takes.set(t, null);
  for (const t of ['real', 'empty', 'quiet', 'none']) strand(t);
  assert.deepStrictEqual(native.takes.get('real'), { take: 'real', ext: 'wav', size: 50000, crashed: true });
  assert.deepStrictEqual(native.takes.get('quiet'), { take: 'quiet', ext: 'flac', size: 200, crashed: true });
  assert.deepStrictEqual(
    ['empty', 'none'].map((t) => native.takes.has(t)),
    [false, false]
  );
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
  fs.writeFileSync(path.join(userData, 'presets', `${id}.json`), JSON.stringify({ racks: { real: { pre: [], dry: true } } }));
  fs.mkdirSync(path.join(userData, 'racks'), { recursive: true });
  fs.writeFileSync(path.join(userData, 'racks', 'old.json'), JSON.stringify({ inputs: [0, 1] }));
  const r = await presetRun({
    do: 'load',
    id,
    map: [
      ['__proto__', 'fresh1', 'old'],
      ['constructor', 'fresh2'],
      ['real', 'fresh3', 'old']
    ]
  });
  assert.deepStrictEqual(r, { loaded: ['fresh3'] });
  assert.equal(Object.prototype.inputs, undefined);
  assert.deepStrictEqual(
    ['fresh1', 'fresh2'].map((k) => fs.existsSync(path.join(userData, 'racks', `${k}.json`))),
    [false, false]
  );
  assert.deepStrictEqual(
    JSON.parse(fs.readFileSync(path.join(userData, 'racks', 'fresh3.json'), 'utf8')),
    { pre: [], inputs: [0, 1], dry: false },
    'the strip keeps its own channels and Record a dry copy'
  );
});

test("rules.js jamInt/jamNum with ?? fallback give what jam-files.js's old 4-argument copies gave, for every kind of input", () => {
  const { jamInt, jamNum } = require('../shared/rules');
  const oldInt = (v, lo, hi, fallback) => (Number.isInteger(v) && v >= lo && v <= hi ? v : fallback); // the copies this replaced
  const oldNum = (v, lo, hi, fallback) => (Number.isFinite(v) ? Math.min(hi, Math.max(lo, v)) : fallback);
  const inputs = [
    undefined,
    null,
    true,
    false,
    '',
    '5',
    '1e3',
    [],
    [3],
    {},
    NaN,
    Infinity,
    -Infinity,
    -0,
    0,
    0.5,
    1,
    4,
    12,
    13,
    -1,
    -48000,
    48000,
    48001,
    47952,
    48048,
    2 ** 53,
    -(2 ** 53),
    1e10,
    1e11,
    3.7
  ];
  const ranges = [
    [0, 2, 1],
    [-1, 1, 0],
    [1, 12, 4],
    [0, 1e10, 0],
    [47952, 48048, 48000],
    [-48000, 48000, 0],
    [0, 15, -1]
  ];
  for (const v of inputs)
    for (const [lo, hi, fb] of ranges) {
      assert.ok(Object.is(jamInt(v, lo, hi) ?? fb, oldInt(v, lo, hi, fb)), `jamInt(${String(v)}, ${lo}, ${hi})`);
      assert.ok(Object.is(jamNum(v, lo, hi) ?? fb, oldNum(v, lo, hi, fb)), `jamNum(${String(v)}, ${lo}, ${hi})`);
    }
});
