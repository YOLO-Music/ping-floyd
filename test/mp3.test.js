// renderer/mp3.js: the file's structure (frames, headers, Info tag, bit reservoir). Decoding it for real (SNR, delay,
// channel order) needs Chromium's decoder: node scripts/mp3-check.js.
const test = require('node:test');
const assert = require('node:assert');
const { encodeMp3 } = require('../renderer/mp3.js');

const tone = (n, sr, f) => Float32Array.from({ length: n }, (_, i) => 0.5 * Math.sin((2 * Math.PI * f * i) / sr));

// Walks the frames; returns each one's header fields and side info.
function frames(mp3, kbps, sr, nch) {
  const out = [],
    side = nch === 2 ? 32 : 17;
  let pos = 0;
  while (pos < mp3.length) {
    const h = mp3.subarray(pos, pos + 4);
    assert.deepStrictEqual([h[0], h[1]], [0xff, 0xfb], `sync, MPEG-1 Layer III, no CRC at ${pos}`);
    assert.strictEqual(h[2] >> 4, { 128: 9, 192: 11, 256: 13, 320: 14 }[kbps]);
    assert.strictEqual((h[2] >> 2) & 3, sr === 48000 ? 1 : 0);
    assert.strictEqual(h[3] >> 6, nch === 2 ? 1 : 3, 'joint stereo or mono');
    const padding = (h[2] >> 1) & 1,
      size = Math.floor((144000 * kbps) / sr) + padding;
    let bit = (pos + 4) * 8;
    const read = (n) => {
      let v = 0;
      for (let i = 0; i < n; i++, bit++) v = v * 2 + ((mp3[bit >> 3] >> (7 - (bit & 7))) & 1);
      return v;
    };
    const mdb = read(9);
    read(nch === 2 ? 3 : 5);
    read(4 * nch);
    let bits = 0;
    for (let g = 0; g < 2 * nch; g++) {
      bits += read(12);
      const bigValues = read(9);
      read(8);
      read(4);
      assert.strictEqual(read(1), 0, 'long blocks only');
      read(15 + 7 + 3);
      assert.ok(bigValues <= 288);
    }
    out.push({ pos, size, mdb, bits, cap: size - 4 - side, ms: ((h[3] >> 4) & 3) === 2 });
    pos += size;
  }
  assert.strictEqual(pos, mp3.length, 'the last frame ends the file');
  return out;
}

for (const [sr, kbps, nch] of [
  [48000, 192, 2],
  [44100, 192, 2],
  [48000, 128, 1],
  [44100, 320, 2],
  [48000, 256, 2]
]) {
  test(`mp3 structure: ${sr} Hz, ${kbps} kbps, ${nch} ch`, () => {
    const n = Math.round(sr * 2.5);
    const chs = [tone(n, sr, 440), tone(n, sr, 660)].slice(0, nch);
    const mp3 = encodeMp3(chs, sr, kbps);
    const fs = frames(mp3, kbps, sr, nch);
    assert.strictEqual(fs.length, 1 + Math.ceil((n + 1057) / 1152), 'Info frame + audio frames until the decoder delay is flushed');
    // padding spreads 144000*kbps/sr's fraction: the total stays exact
    assert.strictEqual(mp3.length, Math.floor((144000 * kbps * fs.length) / sr));
    assert.ok(Math.abs(mp3.length - ((n / sr) * kbps * 1000) / 8) < (3 * 144 * kbps * 1000) / sr, 'size ≈ duration × bitrate');
    // Info tag: frames and bytes
    const info = 4 + (nch === 2 ? 32 : 17),
      dv = new DataView(mp3.buffer);
    assert.strictEqual(String.fromCharCode(...mp3.subarray(info, info + 4)), 'Info');
    assert.strictEqual(dv.getUint32(info + 4), 3);
    assert.strictEqual(dv.getUint32(info + 8), fs.length - 1);
    assert.strictEqual(dv.getUint32(info + 12), mp3.length);
    assert.strictEqual(fs[0].bits, 0, 'the Info frame is silent');
    // bit reservoir: each frame's data starts mdb bytes back in earlier frames' data areas, after the previous frame's data,
    // and ends inside its own frame
    let streamEnd = 0,
      prevEnd = 0;
    for (const f of fs.slice(1)) {
      assert.ok(f.mdb <= 511 && f.mdb <= streamEnd);
      const start = streamEnd - f.mdb;
      assert.ok(start >= prevEnd, 'no overlap with the previous frame');
      prevEnd = start + Math.ceil(f.bits / 8);
      streamEnd += f.cap;
      assert.ok(prevEnd <= streamEnd, 'data ends inside its own frame');
    }
    assert.ok(
      fs.slice(1, -2).every((f) => f.bits > 0),
      'audio frames carry data'
    );
  });
}

test('mp3: M/S for a centred sound, L/R for a one-sided one; silence; bad input refused; progress', () => {
  const sr = 48000,
    n = sr,
    a = tone(n, sr, 440);
  assert.ok(
    frames(encodeMp3([a, a], sr), 192, sr, 2)
      .slice(1)
      .every((f) => f.ms)
  );
  assert.ok(frames(encodeMp3([a, new Float32Array(n)], sr), 192, sr, 2).every((f) => !f.ms));
  assert.ok(
    frames(encodeMp3([new Float32Array(n)], sr), 192, sr, 1).every((f) => f.bits === 0),
    'silence costs nothing'
  );
  assert.throws(() => encodeMp3([a], 22050), /44100 or 48000/);
  assert.throws(() => encodeMp3([a, a, a], sr), /1 or 2 channels/);
  assert.throws(() => encodeMp3([a], sr, 160), /kbps/);
  // over full scale (1e6 once overflowed frames into each other) and NaN/Infinity: still a valid file, input untouched
  const loud = tone(n, sr, 440).map((v) => v * 2e6),
    junk = tone(n, sr, 440).map((v, i) => (i % 100 ? v : i % 200 ? NaN : Infinity));
  const loudCopy = loud.slice(),
    junkCopy = junk.slice();
  assert.ok(
    frames(encodeMp3([loud, loud.slice()], sr), 192, sr, 2)
      .slice(1, -2)
      .every((f) => f.bits > 0)
  );
  assert.ok(
    frames(encodeMp3([junk], sr), 192, sr, 1)
      .slice(1, -2)
      .every((f) => f.bits > 0)
  );
  assert.deepStrictEqual([loud, junk], [loudCopy, junkCopy]);
  const seen = [];
  encodeMp3([new Float32Array(sr * 5)], sr, 192, (p) => seen.push(p));
  assert.ok(seen.length > 1 && seen.at(-1) === 1 && seen.every((p, i) => !i || p >= seen[i - 1]));
});

test('every Huffman table is a complete prefix code (no code starts another; Kraft sum 1)', () => {
  const { HUFF } = require('../renderer/mp3.js');
  for (const [k, t] of Object.entries(HUFF)) {
    const v = t.split(' ').map((s) => parseInt(s, 36)),
      len = v.map((x) => x & 31),
      code = v.map((x) => x >>> 5);
    assert.ok(
      len.every((l) => l > 0 && l < 32),
      `table ${k}: lengths`
    );
    assert.strictEqual(
      len.reduce((s, l) => s + 2 ** -l, 0),
      1,
      `table ${k}: Kraft sum`
    );
    const bits = v.map((_, i) => code[i].toString(2).padStart(len[i], '0')).sort();
    for (let i = 1; i < bits.length; i++) assert.ok(!bits[i].startsWith(bits[i - 1]), `table ${k}: ${bits[i - 1]} starts ${bits[i]}`);
  }
});
