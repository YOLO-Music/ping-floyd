// export-file.js: the jam room's Export in main (WAV writer, MP3 worker, names, never overwriting, the page's checks)
const test = require('node:test');
const assert = require('node:assert');
const fs = require('fs');
const os = require('os');
const path = require('path');
const { checkAudio, clamp, wavBytes, encode, safeName, writeNew, dragTarget, MAX } = require('../desktop/export-file.ts');

test('wav (in the worker): header fields, 24-bit samples, clamped', async () => {
  const b = await encode('wav24', [Float32Array.of(0, 0.5, 2, -3), Float32Array.of(-1, 1, NaN, 0)]);
  assert.strictEqual(b.length, 44 + 4 * 2 * 3);
  assert.strictEqual(b.toString('latin1', 0, 4), 'RIFF');
  assert.strictEqual(b.readUInt32LE(4), b.length - 8);
  assert.strictEqual(b.toString('latin1', 8, 16), 'WAVEfmt ');
  assert.deepStrictEqual(
    [b.readUInt32LE(16), b.readUInt16LE(20), b.readUInt16LE(22), b.readUInt32LE(24), b.readUInt32LE(28), b.readUInt16LE(32), b.readUInt16LE(34)],
    [16, 1, 2, 48000, 48000 * 6, 6, 24]
  );
  assert.strictEqual(b.toString('latin1', 36, 40), 'data');
  assert.strictEqual(b.readUInt32LE(40), 24);
  const s = [...Array(8)].map((_, i) => b.readIntLE(44 + i * 3, 3));
  const top = 2 ** 23 - 1;
  assert.deepStrictEqual(s, [0, -top, Math.round(0.5 * top), top, top, 0, -top, 0]); // interleaved L R; over 1 clamped, NaN silent
});

test('wav: 16-bit TPDF dither stays within ±1 LSB of the signal and averages out', async () => {
  const n = 20000,
    b = await encode('wav16', [new Float32Array(n).fill(0.25)]);
  assert.deepStrictEqual([b.readUInt16LE(22), b.readUInt32LE(28), b.readUInt16LE(32), b.readUInt16LE(34), b.readUInt32LE(40)], [1, 96000, 2, 16, n * 2]);
  const want = 0.25 * 32767,
    got = [...Array(n)].map((_, i) => b.readInt16LE(44 + i * 2));
  assert.ok(
    got.every((v) => Math.abs(v - want) <= 1.5),
    'within the dither'
  );
  assert.ok(new Set(got).size >= 2, 'dithered, not just rounded');
  assert.ok(Math.abs(got.reduce((a, v) => a + v, 0) / n - want) < 0.05, 'no DC from the dither');
  const ones = [Float32Array.of(1, -1, 0)],
    fixed = (clamp(ones), wavBytes(ones, 16, () => 0.5)); // a known rand: no dither, full scale exact
  assert.deepStrictEqual(
    [0, 1, 2].map((i) => fixed.readInt16LE(44 + i * 2)),
    [32767, -32767, 0]
  );
});

test('mp3: encoded in a worker thread (input over full scale clamped first), with progress', async () => {
  const n = 48000,
    tone = Float32Array.from({ length: n }, (_, i) => 1.5 * Math.sin(i / 10)),
    ps = [];
  const mp3 = await encode('mp3-192', [tone, tone.slice()], (p) => ps.push(p));
  assert.deepStrictEqual([mp3[0], mp3[1]], [0xff, 0xfb]);
  assert.ok(Math.abs(mp3.length - ((192000 / 8) * (n + 1057 + 1152)) / 48000) < 2000, `about a second at 192k: ${mp3.length}`);
  assert.strictEqual(ps.at(-1), 1);
  await assert.rejects(encode('mp3-999', [new Float32Array(10)]), /kbps/); // a bad rate fails the worker, not main
});

test("the page's audio is checked: 1–2 Float32Arrays of one length, ≤ 30 min, a known format", () => {
  const ok = new Float32Array(4);
  assert.doesNotThrow(() => checkAudio('wav24', [ok, ok]));
  assert.doesNotThrow(() => checkAudio('mp3-320', [ok]));
  for (const [f, ch] of [
    ['flac', [ok]],
    ['toString', [ok]],
    ['wav16', []],
    ['wav16', [ok, ok, ok]],
    ['wav16', [ok, new Float32Array(5)]],
    ['wav16', [[0, 1]]],
    ['wav16', [new Float64Array(4)]],
    ['wav16', [new Float32Array(0)]],
    ['wav16', 'x'],
    ['wav16', [Object.create(Float32Array.prototype, { length: { value: MAX + 1 } })]]
  ]) {
    assert.throws(() => checkAudio(f, ch), undefined, `${f} ${ch?.length}`);
  }
});

test('file names: no path or reserved characters, ≤ 80, never empty or a device name', () => {
  assert.strictEqual(safeName('My song'), 'My song');
  assert.strictEqual(safeName('a/b\\c:d*e?f"g<h>i|j'), 'a_b_c_d_e_f_g_h_i_j');
  assert.strictEqual(safeName('../../etc/passwd'), '_.._etc_passwd');
  assert.strictEqual(safeName('  ..hidden. '), 'hidden');
  assert.strictEqual(safeName('x'.repeat(200)).length, 80);
  assert.strictEqual(safeName(''), 'Song');
  assert.strictEqual(safeName('...'), 'Song');
  assert.strictEqual(safeName('CON'), '_CON');
  assert.strictEqual(safeName('nul.x'), '_nul.x');
  assert.strictEqual(safeName('Com1 .tar.gz'), '_Com1 .tar.gz');
  assert.strictEqual(safeName('conout$'), '_conout$');
  assert.strictEqual(safeName('console'), 'console');
  assert.strictEqual(safeName('tab\there\nnew'), 'tab_here_new');
});

test('writeNew never overwrites: " (2)", " (3)"', async () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'pf-export-'));
  try {
    const a = await writeNew(dir, 'Song', 'wav', Buffer.from('a')),
      b = await writeNew(dir, 'Song', 'wav', Buffer.from('b')),
      c = await writeNew(dir, 'Song', 'wav', Buffer.from('c'));
    assert.deepStrictEqual(
      [a, b, c].map((f) => path.basename(f)),
      ['Song.wav', 'Song (2).wav', 'Song (3).wav']
    );
    assert.strictEqual(fs.readFileSync(a, 'utf8'), 'a');
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test('a region dragged out: its own folder under the root, a safe name, never two alike', () => {
  const root = path.join(os.tmpdir(), 'jam-drag'),
    a = dragTarget(root, 'Song - ../Bass: take - bar 3', 'wav'),
    b = dragTarget(root, 'Song - ../Bass: take - bar 3', 'wav');
  assert.strictEqual(path.dirname(path.dirname(a)), root);
  assert.strictEqual(path.basename(a), 'Song - .._Bass_ take - bar 3.wav');
  assert.notStrictEqual(path.dirname(a), path.dirname(b));
  assert.strictEqual(path.basename(dragTarget(root, '', 'flac')), 'Song.flac');
});

test('a disk error reaches the page without its path; our own messages pass', () => {
  const { fileError } = require('../desktop/export-file.ts');
  const fsErr = (code, msg) => Object.assign(new Error(msg), { code, syscall: 'rename', path: 'C:\\Users\\x\\AppData\\takes\\a.flac' });
  assert.equal(fileError(fsErr('EPERM', "EPERM: operation not permitted, rename 'C:\\Users\\x\\takes\\a.flac' -> 'C:\\Users\\x\\jam-cache\\b.flac'")).message, 'the file is busy (EPERM)');
  assert.equal(fileError(fsErr('ENOENT', "ENOENT: no such file or directory, open '/Users/x/Library/a.wav'")).message, 'the file is gone (ENOENT)');
  assert.equal(fileError(fsErr('EWHAT', 'odd')).message, 'a file error (EWHAT)');
  assert.equal(fileError(new Error('bad /home/x/takes/a.wav')).message, 'a file error'); // a path in any message
  assert.equal(fileError(new Error('That take is over.')).message, 'That take is over.');
  for (const m of ['the file is busy (EPERM)', 'a file error']) assert.ok(!/[\\/]/.test(m));
});

test("pf-host's messages keep their file names, never a path, so fileError lets them through", () => {
  const { fileError, fileNames } = require('../desktop/export-file.ts');
  for (const [from, to] of [
    ['no plug-in in C:\\Program Files\\Common Files\\VST3\\My Amp.vst3', 'no plug-in in My Amp.vst3'],
    ['no plug-in in /Library/Audio/Plug-Ins/VST3/X.vst3', 'no plug-in in X.vst3'],
    ["can't write /Users/x/Library/Application Support/ping-floyd/takes/a.wav (.wav: 32-bit float, .flac: 24-bit)", "can't write a.wav (.wav: 32-bit float, .flac: 24-bit)"],
    ['Unable to load VST3 \\\\server\\share\\Y.vst3: bad bundle', 'Unable to load VST3 Y.vst3: bad bundle'],
    ['no such effect', 'no such effect'],
    ['8 to 768 kHz, 1/2 the rate', '8 to 768 kHz, 1/2 the rate']
  ]) {
    assert.equal(fileNames(from), to);
    assert.equal(fileError(new Error(fileNames(from))).message, to);
  }
});
