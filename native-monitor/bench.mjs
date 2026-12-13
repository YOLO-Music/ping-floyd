// CPU of the vendored NAM wasm in plain Node, per audio block: node native-monitor/bench.mjs <models dir> [frames]
// Feeds a DI recording (di_brit.wav) through each model; prints the time per block against the block's real-time budget.
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { createNam, createCab, readWav } from './nam-node.mjs';

const dir = process.argv[2];
const frames = +(process.argv[3] ?? 128);
const di = readWav(readFileSync(join(dir, 'di_brit.wav')));
if (di.rate !== 48000) console.log('DI rate', di.rate, '(fed as 48 kHz anyway; CPU only)');
const budget = frames / 48; // ms
const out = new Float32Array(frames);

function time(fn, blocks = 3000) {
  const t = [];
  for (let b = 0; b < blocks; b++) {
    const i = (b * frames) % (di.samples.length - frames);
    const t0 = performance.now();
    fn(di.samples.subarray(i, i + frames), out);
    t.push(performance.now() - t0);
  }
  t.sort((a, b) => a - b);
  const avg = t.reduce((a, b) => a + b) / t.length;
  return `avg ${avg.toFixed(3)} ms (${((avg / budget) * 100).toFixed(0)}% of ${budget.toFixed(2)} ms), p99 ${t[Math.floor(t.length * 0.99)].toFixed(3)}, max ${t.at(-1).toFixed(3)}`;
}

for (const m of ['t3_deluxe_a1', 'core_a1_standard', 't3_jcm_a2', 'core_A2']) {
  const nam = await createNam();
  const t0 = performance.now();
  const info = await nam.load(readFileSync(join(dir, m + '.nam'), 'utf8'));
  const loadMs = performance.now() - t0;
  time(nam.process, 500); // warm-up (JIT, fade-in)
  console.log(m.padEnd(18), `load ${loadMs.toFixed(0)} ms, ${info.sampleRate ?? '?'} Hz,`, time(nam.process));
  let peak = 0;
  for (let i = 0; i < 200; i++) { nam.process(di.samples.subarray(i * frames + 48000, (i + 1) * frames + 48000), out); for (const v of out) peak = Math.max(peak, Math.abs(v)); }
  if (!(peak > 0.001 && peak < 100)) throw new Error(`${m}: output peak ${peak}, not audio`);
  await nam.destroy();
}
const ir = readWav(readFileSync(join(dir, 't3_mesa_ir.wav')));
console.log('IR', ir.samples.length, 'samples at', ir.rate);
for (const taps of [1024, 2048]) console.log(`cab FIR ${taps} taps`.padEnd(18), time(createCab(ir.samples, taps)));
