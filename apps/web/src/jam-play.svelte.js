// The open song's mix on Web Audio (the phones open songs read-only, #1134): pf-core says what plays (`jamPlan`: pieces
// with their windows, gain and fades, in samples at 48 kHz); this downloads and decodes the takes, lays them on one
// context and keeps the playhead. No recording, no editing, no solo: the song's own gain, pan and mute.
import { jamPlan } from './pkg/pf_wasm.js';

const RATE = 48000;
/** Decoded audio of a song's takes, summed (~0.4 MB a second): past this a phone runs out of memory (shortcut: decode on demand to lift it). */
const MAX_SECONDS = 400;

// a `jam:<song>@<bar>` chat link waiting for its song to open (Song.svelte seeks to the bar)
export const want = $state({ id: '', bar: 0 });
export const player = $state({ song: null, playing: false, pos: 0, len: 0, loading: false, error: '' });

let ctx = null;
let buffers = new Map(); // blob id -> AudioBuffer, for the open song
let plan = [];
let tracks = [];
let sources = [];
let from = 0; // the playhead (seconds) when the play began
let t0 = 0; // context time of `from`
let frame = 0;
let urlOf = null;
let key = ''; // the plan and mix last used: an update that changes neither keeps playing untouched
let gen = 0; // bumped when the song goes: a download that finishes after it plays nothing

/** The end of the last piece, in seconds (what the playhead runs to). */
export const lengthOf = (pieces) => Math.max(0, ...pieces.flat().map((p) => (p.start + p.length) / RATE));

/** A song to play: its plan and tracks. Loading it again for the same song (a new take, an edit) keeps what's decoded. */
export function use(song, blobUrl) {
  if (player.song !== song.id) (gen++, stop(true), (buffers = new Map()), (key = ''));
  player.song = song.id;
  urlOf = blobUrl;
  tracks = song.tracks ?? [];
  const planned = jamPlan(JSON.stringify(song));
  const now = planned + JSON.stringify(tracks.map((t) => [t.gain, t.pan, t.mute]));
  if (now === key) return;
  key = now;
  plan = JSON.parse(planned);
  player.len = lengthOf(plan);
  if (player.pos > player.len) player.pos = 0;
  if (player.playing) restart(); // an edit or a new take while playing: the mix follows
}

export function release() {
  gen++;
  stop(true);
  player.song = null;
  buffers = new Map();
}

async function fetchAll() {
  const used = new Map(); // blob -> seconds of it that play
  for (const p of plan.flat()) used.set(p.blob, Math.max(used.get(p.blob) ?? 0, (p.in + p.length) / RATE));
  for (const b of buffers.keys()) if (!used.has(b)) buffers.delete(b); // a replaced take
  if ([...used.values()].reduce((a, b) => a + b, 0) > MAX_SECONDS) throw new Error('This song is too big to play on a phone: open it on a computer.');
  const want = [...used.keys()].filter((b) => !buffers.has(b));
  ctx ??= new AudioContext();
  for (let i = 0; i < want.length; i += 3)
    await Promise.all(
      want.slice(i, i + 3).map(async (blob) => {
        const r = await fetch(urlOf.replace('{blob}', encodeURIComponent(blob)));
        if (!r.ok) throw new Error(`A take didn't download (${r.status}).`);
        buffers.set(blob, await ctx.decodeAudioData(await r.arrayBuffer()));
      })
    );
}

function schedule() {
  const now = ctx.currentTime + 0.05;
  t0 = now - from;
  plan.forEach((pieces, i) => {
    const t = tracks[i];
    if (!t) return;
    const out = new GainNode(ctx, { gain: t.mute ? 0 : Number.isFinite(t.gain) ? t.gain : 1 });
    out.connect(new StereoPannerNode(ctx, { pan: Math.max(-1, Math.min(1, t.pan || 0)) })).connect(ctx.destination);
    for (const p of pieces) {
      const buf = buffers.get(p.blob);
      const start = p.start / RATE;
      const end = start + p.length / RATE;
      if (!buf || end <= from) continue;
      const skip = Math.max(0, from - start); // a play from the middle of a piece
      const at = Math.max(now, t0 + start);
      const g = new GainNode(ctx, { gain: p.gain });
      const fi = p.fadeIn / RATE;
      const fo = p.fadeOut / RATE;
      if (fi > 0 && skip < fi) {
        g.gain.setValueAtTime(p.gain * (skip / fi), at);
        g.gain.linearRampToValueAtTime(p.gain, at + (fi - skip));
      }
      if (fo > 0) {
        const from0 = t0 + end - fo;
        // a play that starts inside the fade-out starts part way down it
        g.gain.setValueAtTime(from0 < at ? p.gain * Math.max(0, (t0 + end - at) / fo) : p.gain, Math.max(at, from0));
        g.gain.linearRampToValueAtTime(0, t0 + end);
      }
      const src = new AudioBufferSourceNode(ctx, { buffer: buf });
      src.connect(g).connect(out);
      src.start(at, p.in / RATE + skip, end - start - skip);
      sources.push(src);
    }
  });
}

function tick() {
  player.pos = Math.min(player.len, from + ctx.currentTime - t0);
  if (player.pos >= player.len) return stop(); // the end: back to the start
  frame = requestAnimationFrame(tick);
}

function halt() {
  cancelAnimationFrame(frame);
  for (const s of sources.splice(0)) {
    s.onended = null;
    try {
      s.stop();
    } catch {} // one that never started
  }
}

function restart() {
  halt();
  from = player.pos;
  schedule();
  frame = requestAnimationFrame(tick);
}

/** Play from the playhead (in a tap: the context starts there). */
export async function play() {
  if (player.playing || player.loading) return;
  player.error = '';
  player.loading = true;
  const mine = gen;
  try {
    ctx ??= new AudioContext();
    await ctx.resume();
    await fetchAll();
  } catch (e) {
    player.error = e?.message || String(e);
    return;
  } finally {
    player.loading = false;
  }
  if (mine !== gen) return; // the song was left while its takes came down
  if (!plan.flat().length) return void (player.error = 'Nothing to play yet.');
  player.playing = true;
  if (player.pos >= player.len) player.pos = 0;
  restart();
}

export function pause() {
  if (!player.playing) return;
  player.pos = Math.min(player.len, from + ctx.currentTime - t0);
  halt();
  player.playing = false;
}

/** Stop and (unless `keep`) rewind. */
export function stop(rewind = true) {
  halt();
  player.playing = false;
  if (rewind) player.pos = 0;
}

export function seek(seconds) {
  player.pos = Math.max(0, Math.min(player.len, seconds));
  if (player.playing) restart();
}
