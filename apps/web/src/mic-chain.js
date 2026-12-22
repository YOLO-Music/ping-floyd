// The mixer's Web Audio graph for the To call mic (the page's end of pf-wasm's calls, which only swap the sent track):
//   mic -> Trim gain -> (meter) -> Gate -> Pan -> Protect -> the track friends hear
//                 `-> Solo (before the fader)        `-> Hear (after Pan) -> your output
// The mic is sent direct (no Web Audio, no added delay) unless Trim, the gate or pan need the graph; the sent track
// changes only when that flips, never on a slider move (a swap is `replaceTrack`, no renegotiation). Protect and
// the gate are today's worklets (public/worklets.js, no look-ahead); if they can't load the mic still works without them.
// shortcut: Mute disables the mic track, so Hear and Solo go quiet with it; a track of its own would need a second tap.
const CEILING = 10 ** (-1 / 20); // Protect's ceiling, -1 dBFS: Opus overshoots a wave that touches 1.0
const lin = (db) => 10 ** (db / 20);

let app = null;
let hooks = { gr() {}, errors() {} };
const want = { trim: 0, pan: 0, gate: false, threshold: -50, protect: true, listen: false, solo: false, send: true, deaf: false, awake: false, sink: '' };
let g = null; // { ctx, mic, track, nodes… }
let building = null;
let via = false; // the sent track is the graph's

const needed = () => want.trim !== 0 || want.gate || want.pan !== 0 || !want.send; // Send off silences the sent track: it needs the graph
const active = () => needed() || want.listen || want.solo || want.awake;

export const init = (a, h) => ((app = a), (hooks = h));

/** Changes what is wanted (any of `want`'s keys) and brings the graph to it. */
export function set(patch) {
  const was = want.send;
  Object.assign(want, patch);
  if (want.send !== was) app?.holdMic(!want.send); // only on a change: it swaps the sent track
  return sync();
}

export async function sync() {
  const mic = app?.micStream();
  if (!mic || !active()) return drop();
  if (g && g.mic !== mic) drop(); // another mic: the graph listens to the new one
  if (!g) {
    g = await (building ??= build(mic).finally(() => (building = null)));
    if (g && g.mic !== app.micStream()) return (drop(), sync()); // the mic changed while the worklets loaded
    if (!g || !active()) return drop();
  }
  apply();
}

function drop() {
  if (via) app?.setSentTrack(undefined); // back to the mic itself, before its graph closes
  via = false;
  const old = g;
  g = null;
  // the swap back is queued: the old track keeps playing a moment, so friends hear no gap
  if (old) setTimeout(() => old.ctx.close().catch(() => {}), 500);
  hooks.gr(0);
}

/** A graph the browser suspended (a phone call, another app's sound) sends silence: started again. */
export function wake() {
  if (g && g.ctx.state !== 'running') g.ctx.resume().catch(() => {}); // refused without a tap: the next one tries
}

/** The mic closed (left voice): the graph goes with it. */
export const detach = () => drop();

async function build(mic) {
  const ctx = new AudioContext({ latencyHint: 'interactive' });
  ctx.onstatechange = wake;
  try {
    return await make(ctx, mic);
  } catch (e) {
    ctx.close().catch(() => {});
    throw e;
  }
}

async function make(ctx, mic) {
  const n = {};
  const src = ctx.createMediaStreamSource(mic);
  n.trim = ctx.createGain();
  n.an = ctx.createAnalyser();
  n.an.fftSize = 256; // a peak needs no more
  src.connect(n.trim);
  n.trim.connect(n.an);
  let head = n.trim;
  const load = (await ctx.audioWorklet?.addModule('worklets.js').then(() => '', (e) => String(e?.message || e))) ?? 'This browser has no audio worklets';
  if (!load) {
    n.gate = new AudioWorkletNode(ctx, 'noise-gate', { outputChannelCount: [1] });
    head.connect(n.gate);
    head = n.gate;
  }
  // pan is a balance: centre changes nothing, hard left silences the right and keeps the left as loud
  n.gl = ctx.createGain();
  n.gr = ctx.createGain();
  const merge = ctx.createChannelMerger(2);
  head.connect(n.gl);
  head.connect(n.gr);
  n.gl.connect(merge, 0, 0);
  n.gr.connect(merge, 0, 1);
  head = merge;
  if (!load) {
    n.protect = new AudioWorkletNode(ctx, 'protect', { outputChannelCount: [2], processorOptions: { ceiling: CEILING } });
    n.protect.port.onmessage = (e) => hooks.gr(e.data.gr);
    head.connect(n.protect);
    head = n.protect;
  }
  const dest = ctx.createMediaStreamDestination();
  n.out = ctx.createGain(); // Send: friends hear the graph through this; Hear taps before it
  head.connect(n.out).connect(dest);
  // Hear (after Pan) and Solo (before the fader) go to your output, which the Output picker moves
  n.hear = ctx.createGain();
  n.solo = ctx.createGain();
  merge.connect(n.hear).connect(ctx.destination);
  src.connect(n.solo).connect(ctx.destination);
  n.hear.gain.value = n.solo.gain.value = 0;
  hooks.errors({ gate: load && 'The gate could not load', protect: load && 'Protect could not load' });
  if (want.sink) ctx.setSinkId?.(want.sink).catch(() => {});
  return { ctx, mic, track: dest.stream.getAudioTracks()[0], ...n };
}

async function apply() {
  const { ctx } = g;
  const t = ctx.currentTime;
  const ramp = (p, v) => p.setTargetAtTime(v, t, 0.015); // a short ramp, so dragging doesn't click
  ramp(g.trim.gain, lin(want.trim));
  ramp(g.gl.gain, Math.min(1, 1 - want.pan));
  ramp(g.gr.gain, Math.min(1, 1 + want.pan));
  g.gate?.parameters.get('threshold').setValueAtTime(want.threshold, t);
  g.gate?.port.postMessage({ on: want.gate });
  g.protect?.port.postMessage({ on: want.protect });
  g.out.gain.setValueAtTime(want.send ? 1 : 0, t); // not a ramp: nothing to click, and Hear and Solo stay the last ramps
  const hear = !want.deaf && (want.listen || want.solo);
  ramp(g.hear.gain, hear && !want.solo ? 1 : 0);
  ramp(g.solo.gain, hear && want.solo ? 1 : 0);
  if (ctx.state !== 'running') await ctx.resume().catch(() => {}); // a suspended graph would send silence
  if (g?.ctx === ctx && needed() !== via) {
    via = needed();
    app.setSentTrack(via ? g.track : undefined);
  }
}

/** Where Hear and Solo play (the Output picker; empty: the default), where the browser can move a context. */
export function setSink(id) {
  want.sink = id;
  g?.ctx.setSinkId?.(id).catch(() => {});
}

/** The mic's peak and RMS now, 0 to 1 each, after Trim (the meter, the gate's threshold marker and the auto level). */
export function level() {
  if (!g) return { peak: 0, rms: 0 };
  wake();
  const buf = new Float32Array(g.an.fftSize);
  g.an.getFloatTimeDomainData(buf);
  let peak = 0;
  let sum = 0;
  for (const s of buf) (peak = Math.max(peak, Math.abs(s))), (sum += s * s);
  return { peak: Math.min(1, peak), rms: Math.min(1, Math.sqrt(sum / buf.length)) };
}
