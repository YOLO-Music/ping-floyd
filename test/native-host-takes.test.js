// native-host.ts's jam takes (takeDone, strand) over a temp userData, with electron stubbed as native-pick.test.js does:
// a finished take is recorded and offered once; a take with no file is forgotten.
const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const os = require('os');
const path = require('path');

const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'pf-takes-'));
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
const { native, takeDone, strand } = require('../desktop/native-host.ts');
const { audioOk, JAM } = require('../shared/rules.ts');
require('../desktop/jam-files.ts').setup({ native, strand, NATIVE_TEST: true, win: () => null, pops: new Map() });
test.after(() => fs.rmSync(dir, { recursive: true, force: true }));

const takes = path.join(dir, 'takes');
fs.mkdirSync(takes, { recursive: true });
const put = (name, bytes = 6000) => {
  const f = path.join(takes, name);
  fs.writeFileSync(f, Buffer.alloc(bytes, 1));
  return f;
};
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
  const first = await pending(),
    second = await pending();
  assert.deepEqual(
    first.map((t) => t.take),
    ['t1'],
    'offered once, not doubled'
  );
  assert.deepEqual(
    second.map((t) => t.take),
    ['t1']
  );
  assert.equal(first[0].crashed, undefined, 'not mistaken for a stranded take');
  await handlers['jam-file']({}, 'drop', { take: 't1' }); // uploaded or dropped: no longer offered
  assert.deepEqual(await pending(), []);
  assert.equal(fs.existsSync(file), false);
});

test('takeDone: a .flac.wav (pf-host could not convert) becomes <take>.wav; a multi-strip take has one entry per file', () => {
  native.takes.clear();
  native.takes.set('a1', null);
  native.takes.set('a2', null);
  const f1 = put('a1.flac.wav'),
    f2 = put('a2.flac', 7000);
  const m = takeDone({
    event: 'take.done',
    takes: [
      { strip: undefined, file: f1, latencySamples: 1, passes: 1 },
      { strip: undefined, file: f2, latencySamples: 2, passes: 1 }
    ]
  });
  assert.deepEqual(
    m.takes.map((t) => [t.take, t.ext, t.size]),
    [
      ['a1', 'wav', 6000],
      ['a2', 'flac', 7000]
    ]
  );
  assert.ok(fs.existsSync(path.join(takes, 'a1.wav')) && !fs.existsSync(f1));
  assert.deepEqual([...native.takes.keys()].sort(), ['a1', 'a2']);
});

test('takeDone: a dry copy (Record a dry copy) reaches the page as the browser takes give it, {key, ext, size, passes}; none: no dry; pending never offers it as a take', async () => {
  native.takes.clear();
  for (const t of ['d1', 'd2']) native.takes.set(t, null);
  const passes = [{ in: 0, start: 10, length: 100 }];
  const m = takeDone({
    event: 'take.done',
    takes: [
      { file: put('d1.flac'), latencySamples: 1, passes, dry: { file: put('d1-dry.flac.wav', 5000), latencySamples: 1, passes } },
      { file: put('d2.flac'), latencySamples: 1, passes }
    ]
  });
  assert.deepEqual(m.takes[0].dry, { key: 'd1', ext: 'wav', size: 5000, passes });
  assert.ok(fs.existsSync(path.join(takes, 'd1-dry.wav')), 'a dry .flac.wav becomes <take>-dry.wav');
  assert.equal('dry' in m.takes[1], false);
  const offered = (await pending()).map((t) => t.take);
  assert.ok(offered.includes('d1') && !offered.some((t) => t.endsWith('-dry')), `the dry file is no take of its own: ${offered}`);
  // kept (uploaded): the take becomes its blob, its dry copy userData/dry/<take>.<ext> (#512), off the pending list
  await handlers['jam-file']({}, 'keep', { take: 'd1', blob: 'blob-d1', ext: 'flac' });
  assert.ok(fs.existsSync(path.join(dir, 'dry', 'd1.wav')) && !fs.existsSync(path.join(takes, 'd1-dry.wav')), 'the dry copy kept in dry/');
  assert.deepEqual(await handlers['jam-file']({}, 'dry', { keys: ['d1', 'd2'] }), ['d1']);
  fs.rmSync(path.join(takes, 'd2.flac'));
  native.takes.clear();
});

test("strand: a crashed take's dry copy is rescued as the take is (its .flac.wav kept, its .part.flac gone), and goes with a forgotten take", () => {
  native.takes.clear();
  put('e1.flac.wav', 9000);
  put('e1-dry.flac.wav', 9000);
  put('e1-dry.part.flac');
  strand('e1');
  assert.equal(native.takes.get('e1')?.crashed, true);
  assert.deepEqual(
    ['e1-dry.wav', 'e1-dry.flac.wav', 'e1-dry.part.flac'].map((f) => fs.existsSync(path.join(takes, f))),
    [true, false, false]
  );
  put('e2.wav', 44); // armed, never recorded: forgotten
  put('e2-dry.flac.wav', 44);
  put('e2-dry.part.flac');
  strand('e2');
  assert.equal(native.takes.has('e2'), false);
  assert.deepEqual(
    ['e2-dry.wav', 'e2-dry.flac.wav', 'e2-dry.part.flac'].map((f) => fs.existsSync(path.join(takes, f))),
    [false, false, false]
  );
  for (const f of ['e1.wav', 'e1-dry.wav']) fs.rmSync(path.join(takes, f));
  native.takes.clear();
});

test('strand: a take cut short is kept as crashed; its half-written FLAC is cleared; a take with no file is forgotten', async () => {
  native.takes.clear();
  put('a1.flac');
  put('a2.flac'); // the files the test above left, made here so this one stands alone
  put('c1.part.flac');
  put('c1.flac.wav', 9000);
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
  const put = (ext, head, n = head.length + 64) => {
    const bytes = new Uint8Array(n).fill(1);
    bytes.set(Buffer.from(head, 'latin1'));
    return handlers['jam-file']({}, 'put', { blob: `b-${ext}-${head.length}`, ext, bytes });
  };
  await assert.rejects(put('flac', 'MZ'), /isn't flac audio/);
  await assert.rejects(put('wav', 'fLaC'), /isn't wav audio/);
  await assert.rejects(put('mp3', 'MZ'), /isn't mp3 audio/);
  assert.ok(!fs.existsSync(path.join(dir, 'jam-cache', 'b-flac-2.flac')));
  const frame = '\xff\xfb\x90\x64'; // MPEG-1 Layer III, 128 kbps, 44.1 kHz
  const tag = `ID3\x04\0\0\0\0\x01\0${'\0'.repeat(128)}`; // an ID3v2.4 tag of 128 bytes
  for (const [ext, head] of [
    ['flac', 'fLaC'],
    ['flac', 'ID3'],
    ['wav', 'RIFF\0\0\0\0WAVE'],
    ['wav', 'BW64\0\0\0\0WAVE'],
    ['aiff', 'FORM\0\0\0\0AIFC'],
    ['aif', 'FORM\0\0\0\0AIFF'],
    ['ogg', 'OggS'],
    ['mp3', frame],
    ['mp3', `${'\0'.repeat(700)}${frame}`],
    ['mp3', `${tag}${'\0'.repeat(300)}${frame}`]
  ]) {
    // zero padding before the first frame; a tag, then padding
    await put(ext, head);
    assert.ok(fs.existsSync(path.join(dir, 'jam-cache', `b-${ext}-${head.length}.${ext}`)), `${ext} ${JSON.stringify(head)}`);
  }
  await assert.rejects(put('mp3', `${tag}${'\0'.repeat(5000)}${frame}`, 6000), /isn't mp3 audio/); // no frame in the 4 KB after the tag
  await assert.rejects(put('mp3', `${'\0'.repeat(500)}\xff\xfb\xf0\x00`), /isn't mp3 audio/); // a sync with a reserved bitrate
  // a room's file from 0.3.0 (old: true): the frame may follow more than 4 KB of junk; other formats and no frame still fail
  const late = (ext, old, head = `${'\0'.repeat(5000)}\xff\xfb\x90\x64`) => {
    const bytes = new Uint8Array(6000).fill(1);
    bytes.set(Buffer.from(head, 'latin1'));
    return handlers['jam-file']({}, 'put', { blob: `late-${ext}-${old}`, ext, bytes, old });
  };
  await assert.rejects(late('mp3', false), /isn't mp3 audio/);
  await late('mp3', true);
  assert.ok(fs.existsSync(path.join(dir, 'jam-cache', 'late-mp3-true.mp3')));
  await assert.rejects(late('mp3', true, 'MZ'), /isn't mp3 audio/);
  await assert.rejects(late('flac', true), /isn't flac audio/);
  // the wide scan stops at the first MB (JAM.CHUNK): a big file of zeros can't stall the main thread
  const frameAt = (at) => {
    const b = new Uint8Array(JAM.CHUNK + 4096);
    b.set([0xff, 0xfb, 0x90, 0x64], at);
    return audioOk('mp3', b, false, true);
  };
  assert.deepEqual([frameAt(5000), frameAt(JAM.CHUNK + 100)], [true, false]);
  // the servers see only the first 1 MB: a tag running past it (big cover art) passes there, never in the whole file
  const big = Buffer.alloc(2000);
  Buffer.from('ID3\x03\0\0\0\x7f\x7f\x7f', 'latin1').copy(big);
  assert.deepEqual([audioOk('mp3', big, true), audioOk('mp3', big)], [true, false]);
});
