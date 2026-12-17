// Writes pf-files' fixtures by running today's TypeScript: renderer/mp3.ts (encodeMp3), desktop/export-file.ts (clamp,
// wavBytes), and the jam Export's mixdown graph (jam-export.ts) with jam-pass.ts's playable and levelPoints and mix.ts's
// balance. Run from anywhere with Node 23.6+ (type stripping): node crates/pf-files/tests/fixtures/gen.mjs
// The inputs are made from integers only (an LCG, saws), so tests/fixtures.rs makes the same samples bit for bit.
import fs from 'fs';
import path from 'path';
import { stripTypeScriptTypes } from 'module';
import { pathToFileURL } from 'url';

const here = import.meta.dirname,
  root = path.join(here, '../../../..');
const ts = (f) => stripTypeScriptTypes(fs.readFileSync(path.join(root, f), 'utf8'));

const mod = {};
new Function('module', ts('renderer/mp3.ts'))(mod);
const { encodeMp3 } = mod.exports;
const { clamp, wavBytes } = await import(pathToFileURL(path.join(root, 'desktop/export-file.ts')).href);
const { playable, levelPoints } = await import(pathToFileURL(path.join(root, 'renderer/jam-pass.ts')).href);
// mix.ts loads the browser's mix; its one-line balance is taken from the source as is
const balance = new Function(`${ts('renderer/mix.ts').match(/^const balance = .*$/m)[0]} return balance;`)();

const lcg = (seed) => {
  let s = seed >>> 0;
  return () => (s = (Math.imul(s, 1664525) + 1013904223) >>> 0);
};
const noise = (r) => (r() >>> 8) / 8388608 - 1;
const saw = (i, p) => ((i % p) / p) * 2 - 1;
const write = (name, bytes) => fs.writeFileSync(path.join(here, name), bytes);

// MP3: a quarter each of silence, a saw with a little noise (L and R alike: M/S), noise (apart: L/R), a loud saw
function mp3Input(nch, n, seed) {
  const r = lcg(seed),
    ch = Array.from({ length: nch }, () => new Float32Array(n));
  for (let i = 0; i < n; i++) {
    const part = Math.floor((i * 4) / n);
    for (let c = 0; c < nch; c++) ch[c][i] = part === 0 ? 0 : part === 1 ? 0.5 * saw(i, 109) + 0.1 * noise(r) : part === 2 ? 0.4 * noise(r) : 0.9 * saw(i, 37 + 10 * c);
  }
  return ch;
}
const MP3 = [
  ['mp3-a', 2, 48000, 192, 19200, 1],
  ['mp3-b', 1, 44100, 128, 11025, 2],
  ['mp3-c', 2, 44100, 320, 8820, 3], // with NaN, Infinity and a peak over 1 (normalized)
  ['mp3-d', 2, 48000, 256, 1, 4],
  ['mp3-e', 1, 48000, 320, 4800, 5]
];
for (const [name, nch, rate, kbps, n, seed] of MP3) {
  const ch = mp3Input(nch, n, seed);
  if (name === 'mp3-c') {
    ch[0][100] = NaN;
    ch[1][200] = 1.75;
    ch[0][300] = Infinity;
  }
  write(`${name}.mp3`, encodeMp3(ch, rate, kbps));
}

// WAV: noise past full scale, clamped as Export does, with NaN, -0, ±1 and Infinity
function wavInput(nch, n, seed) {
  const r = lcg(seed),
    ch = Array.from({ length: nch }, () => new Float32Array(n));
  for (let i = 0; i < n; i++) for (let c = 0; c < nch; c++) ch[c][i] = 1.3 * noise(r);
  Object.assign(ch[0], { 5: NaN, 6: -0, 7: 1, 8: -1, 9: Infinity });
  clamp(ch);
  return ch;
}
const rand = lcg(99);
write('wav-16.wav', wavBytes(wavInput(2, 300, 6), 16, () => rand() / 4294967296));
write('wav-24.wav', wavBytes(wavInput(2, 300, 6), 24));
write('wav-24m.wav', wavBytes(wavInput(1, 100, 7), 24));

// Mixdown: the song through playable, then jam-export.ts's graph as Web Audio computes it (f32 buffers): per clip its
// levelPoints ramps (setValueAtTime, linearRampToValueAtTime) times the samples, summed into the track's gain node (a
// mono one down-mixes each input: += 0.5 L, += 0.5 R), times the track's gain, the balance per side, summed into the
// destination track by track. A flat EQ passes it as is.
const BUFS = { s1: [2, 2500, 10], s2: [2, 2000, 11], m1: [1, 1500, 12], m2: [1, 1500, 13] };
const bufs = {};
for (const [k, [nch, n, seed]] of Object.entries(BUFS)) {
  const r = lcg(seed);
  bufs[k] = Array.from({ length: nch }, () => new Float32Array(n));
  for (let i = 0; i < n; i++) for (let c = 0; c < nch; c++) bufs[k][c][i] = 0.5 * noise(r);
}
const song = {
  tracks: [
    { id: 1, gain: 0.8, pan: -0.3, stereo: true, mute: false, clips: [{ id: 11, blob: 's1', start: 500, in: 100, length: 2000, gain: 1.5, fadeIn: 300, fadeOut: 400 }, { id: 12, blob: 'm1', start: 2600, in: 0, length: 5000 }] },
    {
      id: 2,
      gain: 1.2,
      pan: 0.5,
      stereo: false,
      mute: false,
      clips: [
        { id: 21, blob: 's2', start: 1200, in: 0, length: 1800, fadeOut: 250 },
        { id: 22, blob: 'm2', start: 1500, in: 50, length: 1000, gain: 0.7, fadeIn: 100 },
        { id: 23, blob: 's1', start: 2800, in: 0, length: 1200, fadeIn: 50, fadeOut: 80, lanes: [{ start: 2800, in: 0, length: 1200 }, { start: 2800, in: 0, length: 1200, blob: 's2' }], comp: [{ lane: 0, from: 0 }, { lane: 1, from: 600 }] }
      ]
    },
    // fades past a cut clip's end: a fade-in longer than its file, and fades whose points come out of order
    { id: 4, gain: 0.9, pan: 0.2, stereo: true, mute: false, clips: [{ id: 41, blob: 'm2', start: 1000, in: 0, length: 4800, fadeIn: 2000 }, { id: 42, blob: 's2', start: 3000, in: 0, length: 4000, fadeIn: 1500, fadeOut: 1500 }] },
    { id: 3, gain: 1, pan: 0, stereo: true, mute: true, clips: [{ id: 31, blob: 's1', start: 1000, in: 0, length: 1000 }] }
  ]
};
const from = 1000,
  to = 4000;
const ramp = (pts, s) => {
  let i = 0;
  while (i + 1 < pts.length && pts[i + 1][0] <= s) i++;
  if (i + 1 >= pts.length) return pts[i][1];
  const [s0, v0] = pts[i],
    [s1, v1] = pts[i + 1];
  return v0 + ((v1 - v0) * (s - s0)) / (s1 - s0);
};
const play = playable(song),
  n = Math.max(1, Math.round(to - from)),
  out = [new Float32Array(n), new Float32Array(n)],
  tracks = [];
song.tracks.forEach((t, ti) => {
  if (t.mute) return; // jam-export's `on` (no solo here)
  tracks.push({ gain: t.gain, pan: t.pan, stereo: t.stereo, clips: play[ti] });
  const acc = [new Float32Array(n), new Float32Array(n)];
  for (let c of play[ti]) {
    const buf = bufs[c.blob];
    c = { ...c, length: Math.min(c.length, buf[0].length - c.in) };
    const a = Math.max(c.start, from),
      b = Math.min(c.start + c.length, to);
    if (b <= a) continue;
    // Web Audio sorts its events by time; none past the end plays (a fade longer than the cut clip)
    const pts = levelPoints(c, a)
      .filter(([s], i) => !i || s <= c.start + c.length)
      .sort((x, y) => x[0] - y[0]);
    for (let s = a; s < b; s++) {
      const g = Math.fround(ramp(pts, s)),
        k = s - from,
        x = buf.map((ch) => Math.fround(ch[c.in + s - c.start] * g));
      if (t.stereo) {
        acc[0][k] += x[0];
        acc[1][k] += x[x.length - 1];
      } else if (x.length === 1) acc[0][k] += x[0];
      else {
        acc[0][k] += Math.fround(0.5 * x[0]);
        acc[0][k] += Math.fround(0.5 * x[1]);
      }
    }
  }
  const g = Math.fround(t.gain),
    bal = balance(t.pan).map(Math.fround);
  for (let ch = 0; ch < 2; ch++) for (let k = 0; k < n; k++) out[ch][k] += Math.fround(Math.fround(acc[t.stereo ? ch : 0][k] * g) * bal[ch]);
});
write('mix.json', `${JSON.stringify({ from, to, buffers: BUFS, tracks }, null, 1)}\n`);
write('mix.f32', Buffer.concat(out.map((c) => Buffer.from(c.buffer))));
