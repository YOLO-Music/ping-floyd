// The open song's mix on Web Audio (#1134): pf-core says what plays (`jamPlan`:
// pieces with their windows, gain and fades, in samples at 48 kHz); this downloads and decodes the takes, lays them on one
// context and keeps the playhead, the loop and the click. Solo, loop and click are your own; gain, pan and mute are the
// song's. A take (record.svelte.js) plays along through `playTake`. No editing.
import { jamPlan } from './pkg/pf_wasm.js';
import { put } from './core.svelte.js';
import { takeSeconds } from './take-length.js';

const RATE = 48000;
/** Decoded audio of a song's takes, summed (~0.4 MB a second): past this a phone runs out of memory (shortcut: decode on demand to lift it). */
const MAX_SECONDS = 400;
const TOO_BIG = 'This song is too big to play on a phone: open it on a computer.';
/** How far ahead the loop's passes are laid: a hidden tab's timer runs once a second. */
const LEAD = 2.5;

// a `jam:<song>@<bar>` chat link waiting for its song to open (Song.svelte seeks to the bar)
export const want = $state({ id: '', bar: 0 });
/** `loop` is in seconds (whole bars), `decoded` counts takes as they arrive (the waveforms redraw). */
export const player = $state({ song: null, playing: false, pos: 0, len: 0, loading: false, error: '', loopOn: false, loop: null, click: false, solo: {}, decoded: 0, take: false });

let ctx = null;
let buffers = new Map(); // blob id -> AudioBuffer, for the open song
let peakCache = new Map(); // blob id -> peaks, 100 a second
let plan = [];
let tracks = [];
let sources = [];
let passes = []; // {at: context time it starts, t0: context time of the song's 0}, oldest first
let next = null; // when the loop's next pass is due (context time), once a pass ends at the loop's end
let frame = 0;
let timer = 0; // lays the loop while the tab is hidden (no frames then)
let press = 0; // which Play press is waiting for the takes
let urlOf = null;
let key = ''; // the plan and mix last used: an update that changes neither keeps playing untouched
let gen = 0; // bumped when the song goes or a load is cancelled: what finishes after it plays nothing
let fetching = null;
let spb = 2; // seconds per bar
let beats = 4;

/** The end of the last piece, in seconds (what the playhead runs to). */
export const lengthOf = (pieces) => Math.max(0, ...pieces.flat().map((p) => (p.start + p.length) / RATE));
/** The pieces that play on the `i`th track (the waveforms draw them). */
export const piecesOf = (i) => plan[i] ?? [];

/** The loudest sample of every 10 ms of a take, or null while it is still coming. */
export function peaksOf(blob) {
  let p = peakCache.get(blob);
  const buf = buffers.get(blob);
  if (!p && buf) {
    const data = buf.getChannelData(0);
    const step = buf.sampleRate / 100;
    p = new Float32Array(Math.ceil(data.length / step));
    for (let i = 0; i < data.length; i++) {
      const v = Math.abs(data[i]);
      const k = (i / step) | 0;
      if (v > p[k]) p[k] = v;
    }
    peakCache.set(blob, p);
  }
  return p ?? null;
}

// the loop is yours, kept per song on this device, in seconds
const readLoop = (id) => {
  try {
    const l = JSON.parse(localStorage[`jamLoop:${id}`]);
    return l.to > l.from && l.from >= 0 ? l : null;
  } catch {
    return null;
  }
};

function forget() {
  gen++;
  stop(true);
  buffers = new Map();
  peakCache = new Map();
  fetching = null;
  key = '';
}

/** A song to play: its plan and tracks. Loading it again for the same song (a new take, an edit) keeps what's decoded. */
export function use(song, blobUrl) {
  if (player.song !== song.id) {
    takeStop(); // another song opened over a take
    forget();
    player.solo = {};
    player.error = '';
    const saved = readLoop(song.id);
    player.loopOn = !!saved?.on;
    player.loop = saved ? [saved.from, saved.to] : null;
  }
  player.song = song.id;
  urlOf = blobUrl;
  tracks = song.tracks ?? [];
  beats = song.beats || 4;
  spb = (beats * 60) / (song.bpm || 120);
  if (!player.loop && song.loop) player.loop = [song.loop.from * spb, song.loop.to * spb]; // the song's default (#629), off until you turn it on
  const planned = jamPlan(JSON.stringify(song));
  const now = planned + JSON.stringify([tracks.map((t) => [t.gain, t.pan, t.mute]), song.bpm, beats]);
  if (now === key) return;
  key = now;
  plan = JSON.parse(planned);
  player.len = lengthOf(plan);
  if (player.pos > end()) player.pos = 0;
  load()
    .then(() => player.playing && !player.take && restart(here())) // an edit or a new take while playing: the mix follows (after your own take)
    .catch(() => {}); // Play says what went wrong
}

let takeStop = () => Promise.resolve();
export const beforeRelease = (f) => (takeStop = f);
export function release() {
  const c = ctx;
  const done = takeStop(); // a take under way flushes on this context before it closes
  forget();
  player.song = null;
  ctx = null;
  done.finally(() => c?.close().catch(() => {}));
}

export function setLoop(from, to, on = true) {
  if (player.take) return; // a take keeps the timeline it began on
  if (on && player.loopOn && player.loop?.[0] === from && player.loop[1] === to) return; // a drag within a bar
  const at = here();
  player.loop = [from, to];
  player.loopOn = on;
  put(`jamLoop:${player.song}`, JSON.stringify({ from, to, on }));
  if (player.playing) restart(at);
}

export function toggleLoop() {
  const spbNow = spb;
  const [from, to] = player.loop ?? [0, Math.max(1, Math.ceil(player.len / spbNow)) * spbNow];
  setLoop(from, to, !player.loopOn);
}

export function toggleClick() {
  if (player.take) return;
  player.click = !player.click;
  if (player.playing) restart(here());
}

export function toggleSolo(id) {
  if (player.take) return;
  player.solo = { ...player.solo, [id]: !player.solo[id] };
  if (player.playing) restart(here());
}

export const audio = () => context();
/** Whether `c` is still the context the song plays on (not one a `release` or a dead output left behind). */
export const current = (c) => c === ctx;
function context() {
  if (ctx) return ctx;
  const c = new AudioContext({ sampleRate: RATE }); // takes are recorded on it, at the room's rate
  // the output picked in the mixer plays the song too; a browser that can't choose keeps its default
  if (localStorage.outId) c.setSinkId?.(localStorage.outId).catch(() => {});
  c.onerror = () => {
    if (ctx !== c) return;
    press++; // a Play still starting is taken back
    takeStop();
    stop(false);
    ctx = null;
    c.close().catch(() => {});
    player.error = 'The sound output stopped. Press Play to try again.';
  };
  return (ctx = c);
}

/** Downloads and decodes the takes the plan plays; one load after another. */
function load() {
  const mine = gen;
  const run = async () => {
    const used = new Map(); // blob -> seconds of it that play
    for (const p of plan.flat()) used.set(p.blob, Math.max(used.get(p.blob) ?? 0, (p.in + p.length) / RATE));
    for (const b of buffers.keys()) if (!used.has(b)) (buffers.delete(b), peakCache.delete(b)); // a replaced take
    if ([...used.values()].reduce((a, b) => a + b, 0) > MAX_SECONDS) throw new Error(TOO_BIG);
    // whole files are decoded, however little of them plays
    const held = () => [...buffers.values()].reduce((a, b) => a + b.duration, 0);
    if (held() > MAX_SECONDS) throw new Error(TOO_BIG);
    const wanted = [...used.keys()].filter((b) => !buffers.has(b));
    // three download at once; one decodes at a time, so a long song stops before it fills the memory
    let turn = Promise.resolve();
    for (let i = 0; i < wanted.length && mine === gen; i += 3)
      await Promise.all(
        wanted.slice(i, i + 3).map(async (blob) => {
          const url = urlOf.replace('{blob}', encodeURIComponent(blob));
          let r = await fetch(url);
          if (r.status >= 500) r = await (await new Promise((done) => setTimeout(done, 500)), fetch(url)); // one more try
          if (!r.ok) throw new Error(`A take didn't download (${r.status}).`);
          const bytes = await r.arrayBuffer();
          await (turn = turn.then(async () => {
            if (mine !== gen) return; // left: no new context for a song that is gone
            if (held() + takeSeconds(bytes) > MAX_SECONDS) throw new Error(TOO_BIG);
            const decoded = await context().decodeAudioData(bytes);
            if (mine !== gen) return;
            if (held() + decoded.duration > MAX_SECONDS) throw new Error(TOO_BIG);
            buffers.set(blob, decoded);
            player.decoded++;
          }));
        })
      );
  };
  return (fetching = (fetching ?? Promise.resolve()).catch(() => {}).then(run));
}

/** Where the loop plays from and to, when the playhead is before its end. */
const looping = (from) => (player.loopOn && player.loop && from < player.loop[1] - 0.01 ? player.loop : null);
const end = () => Math.max(player.len, player.loopOn && player.loop ? player.loop[1] : 0);

/** The song from `from` to `to` (seconds), starting at context time `at`. */
function schedule(from, to, at) {
  const t0 = at - from;
  passes.push({ at, t0 });
  const soloed = Object.values(player.solo).some(Boolean);
  plan.forEach((pieces, i) => {
    const t = tracks[i];
    if (!t) return;
    const quiet = soloed ? !player.solo[t.id] : t.mute;
    const out = new GainNode(ctx, { gain: quiet ? 0 : Number.isFinite(t.gain) ? t.gain : 1 });
    out.connect(new StereoPannerNode(ctx, { pan: Math.max(-1, Math.min(1, t.pan || 0)) })).connect(ctx.destination);
    for (const p of pieces) {
      const buf = buffers.get(p.blob);
      const start = p.start / RATE;
      const pieceEnd = start + p.length / RATE;
      const stopAt = Math.min(pieceEnd, to);
      if (!buf || stopAt <= from || start >= to) continue;
      const skip = Math.max(0, from - start); // a play from the middle of a piece
      const when = Math.max(at, t0 + start);
      const g = new GainNode(ctx, { gain: p.gain });
      const fi = p.fadeIn / RATE;
      const fo = p.fadeOut / RATE;
      if (fi > 0 && skip < fi) {
        g.gain.setValueAtTime(p.gain * (skip / fi), when);
        g.gain.linearRampToValueAtTime(p.gain, when + (fi - skip));
      }
      if (fo > 0) {
        const fade = t0 + pieceEnd - fo;
        // a play that starts inside the fade-out starts part way down it
        g.gain.setValueAtTime(fade < when ? p.gain * Math.max(0, (t0 + pieceEnd - when) / fo) : p.gain, Math.max(when, fade));
        g.gain.linearRampToValueAtTime(0, t0 + pieceEnd);
      }
      const src = new AudioBufferSourceNode(ctx, { buffer: buf });
      src.connect(g).connect(out);
      src.start(when, p.in / RATE + skip, stopAt - start - skip);
      sources.push(src);
    }
  });
  if (!player.click) return;
  const beat = spb / beats;
  // a take's metronome goes on past the song's end (as long as one take can be)
  for (let n = Math.ceil(from / beat - 1e-6); n * beat < Math.min(to, player.take ? from + 400 : end()) - 1e-6; n++) {
    const osc = new OscillatorNode(ctx, { frequency: n % beats ? 1000 : 1500 });
    const g = new GainNode(ctx, { gain: 0 });
    const when = Math.max(at, t0 + n * beat);
    g.gain.setValueAtTime(0.25, when);
    g.gain.exponentialRampToValueAtTime(0.001, when + 0.04);
    osc.connect(g).connect(ctx.destination);
    osc.start(when);
    osc.stop(when + 0.05);
    sources.push(osc);
  }
}

/** Where the playhead is now (seconds). */
function here() {
  if (!player.playing || !ctx) return player.pos;
  const pass = passes.findLast((p) => p.at <= ctx.currentTime) ?? passes[0];
  return pass ? Math.max(0, Math.min(player.take ? Infinity : end(), ctx.currentTime - pass.t0)) : player.pos;
}

/** The next passes are laid before this one ends, so the loop has no gap; true if it had to start over. */
function lay() {
  if (next === null) return false;
  // slept through it (a phone froze the tab): the missed passes must not all play at once
  if (ctx.currentTime >= next) return (restart(player.loop[0]), true);
  while (ctx.currentTime > next - LEAD) {
    const [from, to] = player.loop;
    schedule(from, to, next);
    next += to - from;
    sources.splice(0, sources.length - 2000);
  }
  while (passes.length > 1 && passes[1].at <= ctx.currentTime) passes.shift();
  return false;
}

function tick() {
  if (lay()) return;
  player.pos = here();
  if (next === null && !player.take && player.pos >= end()) return stop(); // the end: back to the start
  frame = requestAnimationFrame(tick);
}

function halt() {
  cancelAnimationFrame(frame);
  clearInterval(timer);
  for (const s of sources.splice(0)) {
    try {
      s.stop();
    } catch {} // one that never started
  }
  passes = [];
  next = null;
}

function restart(from = player.pos, lead = 0) {
  halt();
  const at = ctx.currentTime + 0.05 + lead;
  const loop = looping(from);
  schedule(from, loop ? loop[1] : Infinity, at);
  next = loop ? at + loop[1] - from : null;
  if (loop) timer = setInterval(lay, 500);
  frame = requestAnimationFrame(tick);
}

/** Play from the playhead (in a tap: the context starts there). */
export async function play() {
  if (player.playing || player.loading) return;
  player.error = '';
  player.loading = true;
  const mine = gen;
  const mineToo = ++press;
  try {
    await context().resume();
    await load();
  } catch (e) {
    if (mine === gen && mineToo === press) (player.error = e?.message || String(e)), (player.loading = false);
    return;
  }
  if (mine !== gen || mineToo !== press) return; // the song was left, or the press taken back, while its takes came down
  player.loading = false;
  if (!plan.flat().length && !player.click) return void (player.error = 'Nothing to play yet.');
  player.playing = true;
  if (player.pos >= end()) player.pos = 0;
  restart();
}

/** For a take (the context is running): the song from `from` s after `lead` s of the click alone, clicking from
 *  `countFrom` up to the record point. The context time of the song's 0. */
export async function playTake(from, lead, countFrom, point, alive) {
  const mine = gen;
  await load();
  if (mine !== gen) throw new Error('The song was closed.');
  if (!alive()) return null; // the take was stopped while its song loaded
  player.take = true;
  player.playing = true;
  player.pos = from;
  restart(from, lead);
  const { t0 } = passes[0];
  const beat = spb / beats;
  for (let n = Math.round(countFrom / beat); n * beat < point - 1e-6; n++) {
    if (player.click && n * beat >= from - 1e-6) continue; // the metronome has that one
    const osc = new OscillatorNode(ctx, { frequency: ((n % beats) + beats) % beats ? 1000 : 1500 });
    const g = new GainNode(ctx, { gain: 0 });
    g.gain.setValueAtTime(0.25, t0 + n * beat);
    g.gain.exponentialRampToValueAtTime(0.001, t0 + n * beat + 0.04);
    osc.connect(g).connect(ctx.destination);
    osc.start(t0 + n * beat);
    osc.stop(t0 + n * beat + 0.05);
    sources.push(osc);
  }
  return t0;
}

export function pause() {
  if (player.loading) return void (press++, (player.loading = false)); // not playing yet: it mustn't start (the takes still load)
  if (!player.playing) return;
  player.pos = here();
  halt();
  player.playing = false;
  player.take = false;
}

/** Stop and (unless `rewind` is false) rewind. */
export function stop(rewind = true) {
  halt();
  player.playing = false;
  player.take = false;
  player.loading = false;
  if (rewind) player.pos = 0;
}

export function seek(seconds) {
  if (player.take) return;
  player.pos = Math.max(0, seconds);
  if (player.playing) restart();
}
