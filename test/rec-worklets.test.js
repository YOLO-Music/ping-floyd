// The two capture worklets (renderer/jam-rec.js, renderer/riff-rec.js) in a vm: what goes in comes out in order across
// quanta, no frame lost or doubled, and stop flushes the tail.
const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const path = require('path');
const vm = require('vm');

const load = (file, g = {}) => {
  let Proc;
  const ctx = {
    AudioWorkletProcessor: class {
      constructor() {
        this.port = {
          posts: [],
          postMessage(m) {
            this.posts.push(m);
          }
        };
      }
    },
    registerProcessor: (_n, cls) => {
      Proc = cls;
    },
    currentFrame: 0,
    Uint8Array,
    Float32Array,
    Math,
    ...g
  };
  vm.runInNewContext(fs.readFileSync(path.join(__dirname, '../renderer', file), 'utf8'), ctx);
  return { Proc, ctx };
};
const ramp = (from, n, k) => Float32Array.from({ length: n }, (_, i) => ((((from + i) * k) % 2001) - 1000) / 1000); // -1..1, distinct per frame

test('jam-rec: 24-bit interleaved PCM in order across chunks, from the first block, the tail flushed on stop', () => {
  const { Proc, ctx } = load('jam-rec.js');
  const p = new Proc({ processorOptions: { channels: 2 } });
  ctx.currentFrame = 4800;
  const total = 128 * 100 + 128 * 3; // past one 12288-frame chunk, ending mid-chunk
  for (let q = 0; q < total / 128; q++) {
    assert.equal(p.process([[ramp(q * 128, 128, 7), ramp(q * 128, 128, 13)]]), true);
    ctx.currentFrame += 128;
  }
  p.port.onmessage({ data: 'other' }); // anything but 'stop' is ignored
  assert.equal(p.port.posts.filter((m) => m.end).length, 0);
  p.port.onmessage({ data: 'stop' });
  const posts = p.port.posts,
    end = posts.at(-1);
  assert.deepEqual({ ...end }, { end: true, from: 4800, frames: total });
  const bytes = Buffer.concat(posts.filter((m) => m.bytes).map((m) => Buffer.from(m.bytes)));
  assert.equal(posts.filter((m) => m.bytes).length, 2, 'one full chunk, then the tail');
  assert.equal(bytes.length, total * 2 * 3, 'no frame lost or doubled');
  const L = ramp(0, total, 7),
    R = ramp(0, total, 13);
  for (const i of [0, 1, 127, 128, 12287, 12288, total - 1]) {
    // either side of the chunk border
    assert.equal(bytes.readIntLE(i * 2 * 3, 3), Math.round(L[i] * 8388607), `L ${i}`);
    assert.equal(bytes.readIntLE((i * 2 + 1) * 3, 3), Math.round(R[i] * 8388607), `R ${i}`);
  }
  assert.equal(p.process([[new Float32Array(128)]]), false, 'ended');
  p.port.onmessage({ data: 'stop' }); // twice: nothing more
  assert.equal(p.port.posts.length, posts.length);
});

test("jam-rec: clamps, a missing channel repeats the first, no input records silence that keeps the take's time, stop before any block", () => {
  const { Proc, ctx } = load('jam-rec.js');
  const p = new Proc({ processorOptions: { channels: 2 } });
  p.process([[Float32Array.of(2, -2, 0.5)]]); // mono in, stereo out; hot samples clamped
  p.process([[]]); // its strip went: 128 frames of silence
  p.port.onmessage({ data: 'stop' });
  const b = Buffer.from(p.port.posts[0].bytes);
  assert.equal(b.readIntLE(0, 3), 8388607);
  assert.equal(b.readIntLE(3, 3), 8388607); // L, then R = L
  assert.equal(b.readIntLE(6, 3), -8388607);
  assert.equal(b.length, (3 + 128) * 2 * 3);
  assert.equal(p.port.posts.at(-1).frames, 3 + 128);
  const q = new Proc({}); // default 2 channels; stopped before any block runs: nothing but the end
  ctx.currentFrame = 999;
  q.port.onmessage({ data: 'stop' });
  assert.deepEqual(
    q.port.posts.map((m) => ({ ...m })),
    [{ end: true, from: 999, frames: 0 }]
  );
});

test('jam-rec: a dry input (#477) records beside the take in the same chunks, late by `lag` frames, so both are the same length from the same frame', () => {
  const { Proc, ctx } = load('jam-rec.js');
  const lag = 992,
    p = new Proc({ processorOptions: { channels: 2, dry: true, lag } });
  ctx.currentFrame = 4800;
  const total = 128 * 100; // past one chunk
  for (let q = 0; q < total / 128; q++) p.process([[ramp(q * 128, 128, 7), ramp(q * 128, 128, 13)], [ramp(q * 128, 128, 11)]]); // the dry side mono: both channels
  p.process([[ramp(total, 128, 7)], []]); // the dry tap gone (a rebuild): silence, still in time
  p.port.onmessage({ data: 'stop' });
  const chunks = p.port.posts.filter((m) => m.bytes);
  assert.ok(
    chunks.every((m) => m.dry?.length === m.bytes.length),
    'each chunk has its dry chunk, the same size'
  );
  const dry = Buffer.concat(chunks.map((m) => Buffer.from(m.dry))),
    wet = Buffer.concat(chunks.map((m) => Buffer.from(m.bytes)));
  assert.equal(dry.length, (total + 128) * 2 * 3);
  assert.equal(wet.length, dry.length);
  assert.deepEqual({ ...p.port.posts.at(-1) }, { end: true, from: 4800, frames: total + 128 });
  const D = ramp(0, total, 11),
    at = (i, c) => dry.readIntLE((i * 2 + c) * 3, 3);
  for (const i of [0, 1, lag - 1]) assert.deepEqual([at(i, 0), at(i, 1)], [0, 0], `zeros first ${i}`);
  for (const i of [lag, lag + 1, 12287, 12288, total - 1]) for (const c of [0, 1]) assert.equal(at(i, c), Math.round(D[i - lag] * 8388607), `dry ${i} ${c}`);
  assert.equal(at(total + 127, 0), Math.round(D[total + 127 - lag] * 8388607), 'the tap gone: the delay line still comes out');

  const q = new Proc({ processorOptions: { channels: 1, dry: true } }); // no lag (the gate alone adds none): sample for sample
  q.process([[Float32Array.of(0.5, 0)], [Float32Array.of(0.25, -0.25)]]);
  q.process([[Float32Array.of(0.5)], []]); // the dry tap gone: silence
  q.port.onmessage({ data: 'stop' });
  assert.equal(q.port.posts[0].dry.length, 9);
  assert.equal(Buffer.from(q.port.posts[0].dry).readIntLE(6, 3), 0);
  assert.equal(Buffer.from(q.port.posts[0].dry).readIntLE(0, 3), Math.round(0.25 * 8388607));
  assert.equal(Buffer.from(q.port.posts[0].dry).readIntLE(3, 3), Math.round(-0.25 * 8388607));
  const plain = new Proc({ processorOptions: { channels: 1 } }); // no dry: none posted
  plain.process([[Float32Array.of(0.5)]]);
  plain.port.onmessage({ data: 'stop' });
  assert.equal(plain.port.posts[0].dry, undefined);
});

test('riff-rec: both channels in order in 4096-frame batches, stop sends the tail then done', () => {
  const { Proc } = load('riff-rec.js');
  const p = new Proc();
  const total = 128 * 34; // one batch (32 quanta) and a tail of 2 quanta
  const L = ramp(0, total, 7),
    R = ramp(0, total, 13);
  let q = 0;
  for (; q < 33; q++) assert.equal(p.process([[L.subarray(q * 128, q * 128 + 128), R.subarray(q * 128, q * 128 + 128)]]), true);
  assert.equal(p.port.posts.length, 1, 'a batch at 4096 frames');
  p.process([[L.subarray(33 * 128, 34 * 128), R.subarray(33 * 128, 34 * 128)]]);
  p.port.onmessage({ data: 'stop' });
  assert.equal(p.process([[new Float32Array(128), new Float32Array(128)]]), false);
  const posts = p.port.posts;
  assert.equal(posts.at(-1), 'done');
  const got = [0, 1].map((k) => Float32Array.from(posts.filter(Array.isArray).flatMap((m) => [...m[k]])));
  assert.equal(got[0].length, total, 'no frame lost or doubled');
  assert.deepEqual(got[0], L);
  assert.deepEqual(got[1], R);
  assert.deepEqual(
    posts.filter(Array.isArray).map((m) => m[0].length),
    [4096, 256]
  );
});

test('riff-rec: a mono or unconnected input is copied to both channels or silence', () => {
  const { Proc } = load('riff-rec.js');
  const p = new Proc();
  p.process([[Float32Array.from({ length: 128 }, () => 0.5)]]); // mono: R = L
  p.process([[]]); // nothing connected: silence keeps time
  p.port.onmessage({ data: 'stop' });
  p.process([[]]);
  const [l, r] = p.port.posts[0];
  assert.equal(l.length, 256);
  assert.equal(l[5], 0.5);
  assert.equal(r[5], 0.5);
  assert.equal(l[200], 0);
  assert.equal(r[200], 0);
});
