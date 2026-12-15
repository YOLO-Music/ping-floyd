// native-host.js's jam takes (takeDone, strand) over a temp userData, with electron stubbed as native-pick.test.js does:
// a finished take is recorded and offered once; a take with no file is forgotten.
const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const os = require('os');
const path = require('path');

const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'pf-takes-'));
const handlers = {};
require.cache[require.resolve('electron')] = { loaded: true, exports: { app: { isPackaged: false, getPath: () => dir }, BrowserWindow: {}, dialog: {}, shell: {}, nativeImage: {},
  ipcMain: { handle: (ch, fn) => { handlers[ch] = fn; }, on() {} }, MessageChannelMain: {} } };
const { native, takeDone, strand } = require('./native-host');
require('./jam-files').setup({ native, strand, NATIVE_TEST: true, win: () => null, pops: new Map() });
test.after(() => fs.rmSync(dir, { recursive: true, force: true }));

const takes = path.join(dir, 'takes');
fs.mkdirSync(takes, { recursive: true });
const put = (name, bytes = 6000) => { const f = path.join(takes, name); fs.writeFileSync(f, Buffer.alloc(bytes, 1)); return f; };
const pending = () => handlers['jam-file']({}, 'pending', {});

test('takeDone: a finished take is recorded with its size, no path reaches the page, and it is offered once', async () => {
  native.takes.clear();
  native.takes.set('t1', null); // armed
  const file = put('t1.flac');
  const m = takeDone({ event: 'take.done', file, latencySamples: 96, passes: 2, dropped: 0, underruns: 1 });
  assert.equal(m.file, undefined);
  assert.equal(JSON.stringify(m).includes(dir.replaceAll('\\', '\\\\')), false, 'no path');
  assert.deepEqual({ take: m.take, ext: m.ext, size: m.size, latencySamples: m.latencySamples, passes: m.passes }, { take: 't1', ext: 'flac', size: 6000, latencySamples: 96, passes: 2 });
  assert.equal(m.takes.length, 1);
  const first = await pending(), second = await pending();
  assert.deepEqual(first.map((t) => t.take), ['t1'], 'offered once, not doubled');
  assert.deepEqual(second.map((t) => t.take), ['t1']);
  assert.equal(first[0].crashed, undefined, 'not mistaken for a stranded take');
  await handlers['jam-file']({}, 'drop', { take: 't1' }); // uploaded or dropped: no longer offered
  assert.deepEqual(await pending(), []);
  assert.equal(fs.existsSync(file), false);
});

test('takeDone: a .flac.wav (pf-host could not convert) becomes <take>.wav; a multi-strip take has one entry per file', () => {
  native.takes.clear(); native.takes.set('a1', null); native.takes.set('a2', null);
  const f1 = put('a1.flac.wav'), f2 = put('a2.flac', 7000);
  const m = takeDone({ event: 'take.done', takes: [{ strip: undefined, file: f1, latencySamples: 1, passes: 1 }, { strip: undefined, file: f2, latencySamples: 2, passes: 1 }] });
  assert.deepEqual(m.takes.map((t) => [t.take, t.ext, t.size]), [['a1', 'wav', 6000], ['a2', 'flac', 7000]]);
  assert.ok(fs.existsSync(path.join(takes, 'a1.wav')) && !fs.existsSync(f1));
  assert.deepEqual([...native.takes.keys()].sort(), ['a1', 'a2']);
});

test('strand: a take cut short is kept as crashed; its half-written FLAC is cleared; a take with no file is forgotten', async () => {
  native.takes.clear();
  put('a1.flac'); put('a2.flac'); // the files the test above left, made here so this one stands alone
  put('c1.part.flac'); put('c1.flac.wav', 9000);
  strand('c1');
  assert.deepEqual({ ...native.takes.get('c1') }, { take: 'c1', ext: 'wav', size: 9000, crashed: true });
  assert.ok(!fs.existsSync(path.join(takes, 'c1.part.flac')));
  native.takes.set('gone', null); // armed, its file never appeared
  strand('gone');
  assert.equal(native.takes.has('gone'), false, 'forgotten');
  // the page's pending asks main to strand every unknown file on disk, once
  put('d1.flac');
  const list = await pending();
  assert.deepEqual(list.map((t) => t.take).sort(), ['a1', 'a2', 'c1', 'd1']); // a1, a2 left by the test above
  assert.equal((await pending()).length, 4, 'asked again: still once each');
});

test('put: a cached file must start the way its extension says (pf-host decodes it by extension): a .flac that is an executable is refused', async () => {
  const put = (ext, head) => { const bytes = new Uint8Array(64).fill(1); bytes.set(Buffer.from(head, 'latin1')); return handlers['jam-file']({}, 'put', { blob: `b-${ext}-${head.length}`, ext, bytes }); };
  await assert.rejects(put('flac', 'MZ'), /isn't flac audio/);
  await assert.rejects(put('wav', 'fLaC'), /isn't wav audio/);
  assert.ok(!fs.existsSync(path.join(dir, 'jam-cache', 'b-flac-2.flac')));
  for (const [ext, head] of [['flac', 'fLaC'], ['flac', 'ID3'], ['wav', 'RIFF\0\0\0\0WAVE'], ['aiff', 'FORM\0\0\0\0AIFC'], ['aif', 'FORM\0\0\0\0AIFF'], ['ogg', 'OggS'], ['mp3', 'ID3'], ['mp3', '\xff\xfb']]) {
    await put(ext, head);
    assert.ok(fs.existsSync(path.join(dir, 'jam-cache', `b-${ext}-${head.length}.${ext}`)), `${ext} ${JSON.stringify(head)}`);
  }
});
