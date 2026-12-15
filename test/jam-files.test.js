// jam-files.js over a temp userData, electron stubbed as native-host-takes.test.js does: keep's rename retry, the
// browser take writer (recTake), and the drag folders' pruning
const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const os = require('os');
const path = require('path');

const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'pf-jamfiles-'));
const handlers = {};
require.cache[require.resolve('electron')] = {
  loaded: true,
  exports: {
    app: { isPackaged: false, getPath: () => dir },
    BrowserWindow: {},
    dialog: {},
    shell: {},
    nativeImage: {},
    ipcMain: {
      handle: (ch, fn) => {
        handlers[ch] = fn;
      },
      on() {}
    },
    MessageChannelMain: {}
  }
};
const { native, strand } = require('../desktop/native-host');
const jamFiles = require('../desktop/jam-files');
jamFiles.setup({ native, strand, NATIVE_TEST: true, win: () => null, pops: new Map() });
test.after(() => fs.rmSync(dir, { recursive: true, force: true }));

const call = (cmd, a) => handlers['jam-file']({}, cmd, a);
const wait = (ms) => new Promise((r) => setTimeout(r, ms));
const takes = path.join(dir, 'takes'),
  cache = path.join(dir, 'jam-cache');

test('keep: a take held twice (EPERM) is retried, lands as its blob with the same bytes and leaves the pending list; ENOENT fails at once', async (t) => {
  fs.mkdirSync(takes, { recursive: true });
  const bytes = Buffer.from(Array.from({ length: 5000 }, (_, i) => i & 255));
  fs.writeFileSync(path.join(takes, 't.flac'), bytes);
  native.takes.clear();
  native.takes.set('t', { take: 't', ext: 'flac', size: bytes.length });
  const rename = fs.promises.rename;
  let calls = 0,
    held = 0;
  fs.promises.rename = async (from, to) => {
    calls++;
    if (from.endsWith(`${path.sep}t.flac`) && held < 2) {
      held++;
      throw Object.assign(new Error('held'), { code: 'EPERM' });
    }
    return rename(from, to);
  };
  t.after(() => {
    fs.promises.rename = rename;
  });
  await call('keep', { take: 't', blob: 'b1' });
  assert.equal(held, 2);
  assert.deepEqual(fs.readFileSync(path.join(cache, 'b1.flac')), bytes);
  assert.equal(fs.existsSync(path.join(takes, 't.flac')), false);
  assert.equal(native.takes.has('t'), false);

  calls = 0;
  await assert.rejects(call('keep', { take: 'nope', blob: 'b2' }), /ENOENT/);
  assert.equal(calls, 1, 'not retried, so no backoff');
});

test('rec: a browser take: overlapping appends, its header, a partial frame refused, the end rate; a reload leaves it crashed and pending', async () => {
  native.takes.clear();
  const { take } = await call('rec', { open: true, channels: 2 });
  const file = path.join(takes, `${take}.wav`),
    head = () => fs.readFileSync(file).subarray(0, 44);
  assert.equal(native.takes.get(take), null, 'recording: not pending');
  const one = Buffer.from([1, 2, 3, 4, 5, 6]),
    two = Buffer.from([7, 8, 9, 10, 11, 12]);
  await Promise.all([call('rec', { take, bytes: one }), call('rec', { take, bytes: two })]); // at once: each its own place
  assert.equal(head().readUInt32LE(40), 12);
  assert.deepEqual(fs.readFileSync(file).subarray(44), Buffer.concat([one, two]));
  await assert.rejects(call('rec', { take, bytes: Buffer.alloc(5) }), /too long/); // not whole 24-bit stereo frames
  const done = await call('rec', { take, end: true, rate: 48010, passes: [] });
  assert.deepEqual(done, { take, ext: 'wav', size: 56, passes: [] });
  const h = head();
  assert.deepEqual([h.readUInt32LE(24), h.readUInt32LE(40), h.readUInt16LE(22), h.readUInt32LE(4)], [48010, 12, 2, 36 + 12]);
  assert.equal(fs.statSync(file).size, 56);
  await assert.rejects(call('rec', { take, bytes: one }), /take is over/);

  // the page reloads mid-take: the file stays, offered as a crashed take
  const r = await call('rec', { open: true, channels: 1 });
  await call('rec', { take: r.take, bytes: Buffer.alloc(3 * 2000, 9) });
  jamFiles.recsGone();
  let offered; // once its file handle has closed
  for (let i = 0; i < 100 && !(offered = (await call('pending', {})).find((x) => x.take === r.take)); i++) await wait(10);
  assert.deepEqual({ ...offered }, { take: r.take, ext: 'wav', size: 44 + 6000, crashed: true });
});

test('drag folders: jam-dragged is never pruned; jam-drag keeps the newest 8', async () => {
  const dragged = path.join(dir, 'jam-dragged');
  for (const d of ['a', 'b']) fs.mkdirSync(path.join(dragged, d, 'x'), { recursive: true });
  const day = 24 * 3600;
  fs.utimesSync(path.join(dragged, 'a'), Date.now() / 1000 - 31 * day, Date.now() / 1000 - 31 * day);
  assert.deepEqual(fs.readdirSync(dragged).sort(), ['a', 'b'], 'old folders stay');

  const mid = new Uint8Array(Buffer.from('MThd\0\0\0\x06\0\0\0\x01\0\x60'));
  const ids = [];
  for (let i = 0; i < 9; i++) ids.push((await call('dragFile', { name: `r${i}`, mid })).id);
  const drag = path.join(dir, 'jam-drag'),
    left = () => fs.readdirSync(drag).sort();
  for (let i = 0; i < 50 && left().length > 8; i++) await wait(20); // its rm isn't awaited
  assert.deepEqual(left(), ids.slice(1).sort(), 'the oldest went');
  await assert.rejects(call('drag', { id: ids[0] }), /gone/);
});

test("get: a piece flipped to Dry (Mix, #478) reads its take's kept dry copy, else its own file; a bad take id is refused", async () => {
  fs.mkdirSync(cache, { recursive: true });
  fs.mkdirSync(path.join(dir, 'dry'), { recursive: true });
  fs.writeFileSync(path.join(cache, 'wet-1.flac'), 'wet');
  fs.writeFileSync(path.join(dir, 'dry', 'take-1.wav'), 'dry');
  const get = async (a) => String(await call('get', { blob: 'wet-1', ext: 'flac', ...a }));
  assert.equal(await get({}), 'wet');
  assert.equal(await get({ dryTake: 'take-1' }), 'dry');
  assert.equal(await get({ dryTake: 'take-2' }), 'wet', 'not on this computer: the take everyone hears');
  await assert.rejects(get({ dryTake: '../take-1' }), /No such clip/);
});
