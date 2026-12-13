// Native low-latency monitor probe: interface in -> NAM (vendored wasm) -> cab -> interface out, via audify (RtAudio,
// prebuilt N-API: ASIO/WASAPI/DS on Windows, CoreAudio on mac, ALSA/Pulse/JACK on Linux).
//   node native-monitor/monitor.mjs list
//   node native-monitor/monitor.mjs <asio|wasapi|ds|core|alsa|pulse|jack> <inId> <outId> [frames=64] [seconds=10] [model.nam] [cab.wav]
// SAFETY: the output is written as exact zeros (OUT_GAIN = 0): this spike must never make sound on this PC.
// It still runs the full chain on the real input and measures timing, CPU, underruns and the block lag.
import { createRequire } from 'node:module';
import { readFileSync } from 'node:fs';
import { createNam, createCab, readWav } from './nam-node.mjs';

const { RtAudio } = createRequire(import.meta.url)('audify');
const APIS = { core: 1, alsa: 2, jack: 3, pulse: 4, asio: 6, wasapi: 7, ds: 8 };
const FLOAT32 = 0x10, SCHEDULE_REALTIME = 0x8, MINIMIZE_LATENCY = 0x2;
const OUT_GAIN = 0; // never change in a test run on a machine with speakers

const [apiName, inArg, outArg, framesArg = '64', secsArg = '10', modelPath, cabPath] = process.argv.slice(2);
if (apiName === 'list' || !apiName) {
  const seen = new Set();
  for (const api of Object.values(APIS)) {
    const rt = new RtAudio(api); // an API not compiled in falls back to the default one
    if (seen.has(rt.getApi())) continue;
    seen.add(rt.getApi());
    console.log(`== ${rt.getApi()}`);
    for (const d of rt.getDevices()) console.log(`  ${d.id} ${d.name}  in ${d.inputChannels} out ${d.outputChannels} pref ${d.preferredSampleRate}`);
  }
  process.exit(0);
}

const rt = new RtAudio(APIS[apiName]);
const dev = (id) => rt.getDevices().find((d) => d.id === +id) ?? (() => { throw new Error(`no device ${id}`); })();
const inDev = dev(inArg), outDev = dev(outArg);
const nam = modelPath ? await createNam() : null;
if (nam) console.log('model', await nam.load(readFileSync(modelPath, 'utf8')));
const cab = cabPath ? createCab(readWav(readFileSync(cabPath)).samples) : null;

let inputs = 0, outputs = 0, dropped = 0, lagSum = 0, lagMax = 0;
const gaps = [], work = [], queued = []; // queued: input index of each block waiting in audify's queue
let last = 0, mono, wet, outBuf, outF;
const frames = rt.openStream(
  { deviceId: outDev.id, nChannels: 2, firstChannel: 0 },
  { deviceId: inDev.id, nChannels: 1, firstChannel: 0 }, // guitar on In 1
  FLOAT32, 48000, +framesArg, 'ping-floyd-monitor',
  (pcm) => { // one input block, delivered to JS from the driver thread (thread-safe function)
    const t0 = performance.now();
    if (last) gaps.push(t0 - last);
    last = t0;
    inputs++;
    const n = pcm.length / 4;
    mono ??= new Float32Array(n); wet ??= new Float32Array(n);
    outBuf ??= Buffer.alloc(n * 8); outF ??= new Float32Array(outBuf.buffer, outBuf.byteOffset, n * 2);
    mono.set(new Float32Array(pcm.buffer, pcm.byteOffset, n));
    if (nam) nam.process(mono, wet); else wet.set(mono);
    if (cab) cab(wet, wet);
    for (let i = 0; i < n; i++) outF[2 * i] = outF[2 * i + 1] = wet[i] * OUT_GAIN;
    // Keep at most one block queued: a late block would otherwise add a block of delay for good.
    if (queued.length >= 1) dropped++;
    else { rt.write(outBuf); queued.push(inputs - 1); }
    work.push(performance.now() - t0);
  },
  () => { // a queued block was just played, by driver callback number `inputs` (its input event comes right after)
    outputs++;
    const lag = inputs - queued.shift(); // callbacks between capture and play: 1 = the very next one
    lagSum += lag; lagMax = Math.max(lagMax, lag);
  },
  SCHEDULE_REALTIME | MINIMIZE_LATENCY,
  (type, msg) => console.log('rtaudio', type, msg),
);
const ms = (f) => (f / 48).toFixed(2);
console.log(`${rt.getApi()} in "${inDev.name}" out "${outDev.name}" frames ${frames} (${ms(frames)} ms), rate ${rt.getStreamSampleRate()}`);
rt.start();
await new Promise((r) => setTimeout(r, +secsArg * 1000));
const lat = rt.getStreamLatency();
rt.stop(); rt.closeStream();
await nam?.destroy();

const q = (a, p) => [...a].sort((x, y) => x - y)[Math.min(a.length - 1, Math.floor(a.length * p))] ?? 0;
const expected = (+secsArg * 48000) / frames;
const underruns = inputs - outputs; // each callback plays a queued block or silence
const avgLag = outputs ? lagSum / outputs : 0;
console.log(JSON.stringify({
  callbacks: inputs, expected: Math.round(expected),
  gapMs: { p50: +q(gaps, 0.5).toFixed(2), p99: +q(gaps, 0.99).toFixed(2), max: +q(gaps, 1).toFixed(2) },
  jsWorkMs: { avg: +(work.reduce((a, b) => a + b, 0) / work.length).toFixed(3), p99: +q(work, 0.99).toFixed(3), max: +q(work, 1).toFixed(3) },
  underruns, dropped, lagBlocks: { avg: +avgLag.toFixed(2), max: lagMax },
  driverLatencyFrames: lat,
  roundTripMs: +((lat + avgLag * frames) / 48).toFixed(2), // driver in+out (ASIO reports the converters too) + blocks waiting for JS
}, null, 1));
