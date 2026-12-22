// Recording a take in the browser (#868): one mic, one armed track, a count-in, and the take lands on the timeline as a
// desktop take does (the record lock, the room's upload ticket, its place from pf-core). Nothing is processed: echo
// cancellation, noise suppression and AGC are off. The take is on this device (take-store.js) until the room has it.
// The call's mic is pf-core's business: it mutes you on the take's lock and unmutes at its end, as on desktop.
import { core, send, session } from './core.svelte.js';
import { player, audio, current, playTake, pause, beforeRelease } from './jam-play.svelte.js';
import { takeStart, takePlace } from './pkg/pf_wasm.js';
import * as store from './take-store.js';

const RATE = 48000;
/** The room's cap on one file (JAM.FILE_MAX), as 24-bit mono frames: a take stops there. */
const MAX_FRAMES = Math.floor((50 * 2 ** 20 - 44) / 3);
const MIC = { audio: { echoCancellation: false, noiseSuppression: false, autoGainControl: false, channelCount: 1 } };

export const rec = $state({
  arm: null, // { song, track }: track 'new' on a song with none
  state: '', // '' | 'starting' | 'recording' | 'saving' | 'measuring'
  status: '',
  countIn: Number(localStorage.jamCountIn ?? 1),
  latency: Number(localStorage.jamWebLatency) || null, // measured round trip, seconds
  pending: [], // takes on this device the room doesn't have: { id, song, songName, trackName, why, busy }
  askPhones: false // the headphones question is up
});

let take = null; // the one being recorded
let stopping = null;

/** Held while a take is recorded or sent, so another tab doesn't offer it as left behind. Resolves to its release,
 *  which resolves once the lock is free. */
const hold = (id) =>
  new Promise((taken) => {
    if (!navigator.locks) return taken(async () => {});
    const free = navigator.locks.request(`pf-take:${id}`, () => new Promise((release) => taken(() => (release(), free))));
  });
const busy = async () => new Set((await navigator.locks?.query())?.held.map((l) => l.name.replace('pf-take:', '')) ?? []);

export function arm(song, track) {
  if (rec.state) return;
  rec.arm = rec.arm?.track === track && rec.arm.song === song ? null : { song, track };
  rec.status = '';
  if (rec.arm && !localStorage.jamHeadphones) rec.askPhones = true;
}
export const phonesSeen = () => ((localStorage.jamHeadphones = '1'), (rec.askPhones = false));

/** Bars counted in: the song's (#629), else your own. */
export const countIn = (song) => song.countIn ?? rec.countIn;

export function cycleCountIn() {
  rec.countIn = (rec.countIn + 1) % 3;
  localStorage.jamCountIn = rec.countIn;
}

async function mic(ctx) {
  const stream = await navigator.mediaDevices.getUserMedia(localStorage.micId ? { audio: { ...MIC.audio, deviceId: localStorage.micId } } : MIC);
  try {
    await ctx.audioWorklet.addModule('rec-worklet.js');
    const source = ctx.createMediaStreamSource(stream);
    const node = new AudioWorkletNode(ctx, 'take-rec', { numberOfOutputs: 0, channelCount: 1, channelCountMode: 'explicit' });
    source.connect(node);
    let ended;
    const end = new Promise((r) => (ended = r));
    return {
      node,
      latency: stream.getAudioTracks()[0]?.getSettings().latency ?? 0,
      lost: stream.getAudioTracks()[0],
      async close() {
        node.port.postMessage('stop');
        await Promise.race([end, new Promise((r) => setTimeout(r, 1000))]); // a stopped context answers nothing
        source.disconnect();
        stream.getTracks().forEach((t) => t.stop());
      },
      on: (chunk) => (node.port.onmessage = ({ data }) => (data.end ? ended() : chunk(data)))
    };
  } catch (e) {
    stream.getTracks().forEach((t) => t.stop());
    throw e;
  }
}

const locked = () => core.jam.open?.locks.some((l) => l.mine);
async function until(test, ms) {
  for (const end = Date.now() + ms; !test(); await new Promise((r) => setTimeout(r, 50))) if (Date.now() > end) return false;
  return true;
}

export async function record() {
  const open = core.jam.open;
  if (rec.state || !rec.arm || !open?.song || rec.arm.song !== open.id) return;
  const song = open.song;
  const track = song.tracks.find((t) => t.id === rec.arm.track);
  rec.state = 'starting';
  rec.status = '';
  navigator.storage?.persist?.().catch(() => {});
  let input = null;
  let release = null;
  let t = null;
  let ctx = null;
  let id = null;
  // the mic prompt and the lock take a while: leaving the song meanwhile (its context closes with it) starts nothing
  const stillHere = () => {
    if (core.jam.open?.id !== song.id || !current(ctx)) throw new Error('The song was closed.');
  };
  try {
    pause();
    ctx = audio();
    await ctx.resume();
    input = await mic(ctx);
    stillHere();
    send('jam', { Lock: { tracks: track ? [track.id] : [], takes: 1 } });
    if (!(await until(locked, 4000))) throw new Error(core.jam.status || "The room didn't give the record lock: someone else may be recording.");
    stillHere();
    const bar = (((song.beats || 4) * 60) / (song.bpm || 120)) * RATE;
    const loop = player.loopOn && player.loop ? player.loop.map((s) => s * RATE) : [0, 0];
    const lead = countIn(song);
    const at = JSON.parse(takeStart(player.pos * RATE, bar, lead, ...loop));
    id = crypto.randomUUID().replaceAll('-', '');
    release = await hold(id);
    const meta = { id, room: session.url, song: song.id, songName: song.name, track: track?.id ?? null, trackName: track?.name ?? 'a new track', clips: (track?.clips ?? []).filter((c) => !c.notes).map((c) => ({ id: c.id, start: c.start, length: c.length })), at: at.at, loop, rate: ctx.sampleRate, head: null, frames: 0, latency: 0, ts: Date.now() };
    await store.putTake(meta); // refused (a full or private browser): no take that couldn't be kept
    stillHere();
    t = take = { meta, input, release, n: 0, got: 0, t0: null, writes: Promise.resolve(), early: [] };
    input.on((c) => chunk(t, c));
    input.lost.onended = () => stop('The mic went away. ');
    t.t0 = await playTake(at.from / RATE, at.lead / RATE, at.at / RATE - (lead * bar) / RATE, at.at / RATE, () => !t.stopped);
    if (t.stopped) return; // while it was starting: stop() has it
    meta.latency = Math.round((rec.latency ?? ctx.outputLatency + ctx.baseLatency + input.latency) * RATE);
    t.early.splice(0).forEach((c) => chunk(t, c));
    rec.state = 'recording';
  } catch (e) {
    if (t?.stopped) return;
    await input?.close();
    release?.();
    if (id) store.dropTake(id).catch(() => {});
    take = null;
    send('jam', 'Unlock');
    pause();
    rec.state = '';
    rec.status = e?.name === 'NotAllowedError' ? "The browser didn't allow the mic." : e?.message || String(e);
  }
}

function chunk(t, c) {
  if (t.t0 === null) return void t.early.push(c); // the song isn't scheduled yet
  const m = t.meta;
  m.head ??= Math.round((t.t0 + m.at / RATE) * m.rate) - c.frame; // the file's frame where the record point was played
  t.got += c.pcm.length;
  const n = t.n++;
  t.writes = t.writes.then(async () => {
    if (t.failed) return; // a later one would leave a hole, and everything after it would land early
    await store.putChunk(m.id, n, c.pcm);
    m.frames += c.pcm.length;
    await store.putTake($state.snapshot(m));
  }).catch((e) => {
    t.failed = e?.message || 'the browser stopped keeping it';
    stop("This browser couldn't keep more of the take. ");
  });
  if (t.got >= MAX_FRAMES) stop('That is as long as one take can be. ');
}

/** Stop and send the take. Safe to call twice, and when nothing records. */
export function stop(why = '') {
  if (stopping || !take) return stopping ?? Promise.resolve();
  const t = take;
  t.stopped = true;
  rec.state = 'saving';
  return (stopping = (async () => {
    await t.input.close();
    await t.writes;
    pause();
    send('jam', 'Unlock');
    take = null;
    await t.release();
    rec.state = '';
    rec.status = why;
    stopping = null;
    await upload($state.snapshot(t.meta));
  })());
}
beforeRelease(() => stop()); // leaving the song stops the take before the sound goes

// ---- sending ----

const asks = new Map(); // take id -> the room's answer
/** pf-core's `fileTicket`/`fileRefused` for a take: true when it was one. */
export function onTicket(t, c) {
  const answer = asks.get(c.id);
  if (!answer) return false;
  asks.delete(c.id);
  answer(t === 'fileTicket' ? c : { error: c.text });
  return true;
}

const placeOf = (m) => m.head !== null && JSON.parse(takePlace(m.at, ((m.frames - m.head) * RATE) / m.rate, m.latency, ...m.loop, (m.head * RATE) / m.rate));

/** The clip of the track the take was recorded over (the one it overlaps most): it goes into that one's take folder. */
function over(m, passes) {
  let best = null;
  let most = 0;
  for (const c of m.clips) {
    const n = passes.reduce((a, p) => a + Math.max(0, Math.min(p.start + p.length, c.start + c.length) - Math.max(p.start, c.start)), 0);
    if (n > most) [best, most] = [c.id, n];
  }
  return best;
}

async function post(m, place, file, track) {
  const into = track === null ? null : over(m, place.lanes ?? [place]);
  const ticket = await new Promise((answer) => {
    asks.set(m.id, answer);
    setTimeout(() => onTicket('fileRefused', { id: m.id, text: "The room didn't answer." }), 20000);
    send('storeTake', { id: m.id, take: { song: m.song, ...(track !== null && { track }), ext: 'wav', size: file.size, ...place, ...(into !== null && { into }) } });
  });
  if (ticket.error) throw new Error(ticket.error);
  const r = await fetch(ticket.url, { method: 'POST', body: file });
  const out = await r.json().catch(() => ({}));
  if (!r.ok) throw new Error(out.error ?? `The upload failed (${r.status}).`);
}

export async function upload(m) {
  const free = await hold(m.id);
  const row = () => rec.pending.find((p) => p.id === m.id);
  if (row()) row().busy = true;
  try {
    const place = placeOf(m);
    if (!place || place.length < RATE / 10) {
      await store.dropTake(m.id);
      rec.status ||= 'Stopped before the take began.';
      return;
    }
    if (core.jam.drive) throw new Error('This room keeps takes on Google Drive, which only the desktop app can send to.');
    const file = store.wav(await store.chunks(m.id), m.rate);
    try {
      await post(m, place, file, m.track);
    } catch (e) {
      // deleted meanwhile: its take folder, so a take of its own; its track, so a new one, as desktop's takes get
      if (e.message === 'That take is gone.') await post({ ...m, clips: [] }, place, file, m.track);
      else if (e.message === 'That track is gone.') await post(m, place, file, null);
      else throw e;
    }
    await store.dropTake(m.id);
  } catch (e) {
    const why = e instanceof TypeError ? "Couldn't reach the room." : e?.message || String(e);
    await store.putTake({ ...m, why }).catch(() => {});
  } finally {
    await free();
    await refresh();
  }
}

/** The takes this device still holds for this room. */
export async function refresh() {
  const held = await busy();
  const all = await store.takes().catch(() => []);
  rec.pending = all.filter((m) => m.room === session.url && m.id !== take?.meta.id && !held.has(m.id));
}

export async function save(m) {
  const a = document.createElement('a');
  a.href = URL.createObjectURL(store.wav(await store.chunks(m.id), m.rate));
  a.download = `${m.songName} ${new Date(m.ts).toISOString().slice(0, 19).replace('T', ' ').replaceAll(':', '-')}.wav`;
  a.click();
  setTimeout(() => URL.revokeObjectURL(a.href), 60000);
}

export const discard = async (m) => (await store.dropTake(m.id), await refresh());

addEventListener('beforeunload', (e) => (rec.state === 'recording' || rec.state === 'saving') && e.preventDefault());

// ---- tap to measure ----

/** Three clicks played and heard back through the mic: the round trip this device takes, for placing takes. */
export async function measure() {
  if (rec.state) return;
  rec.state = 'measuring';
  rec.status = 'Keep quiet, and hold an earphone to the mic…';
  let input = null;
  try {
    pause();
    const ctx = audio();
    await ctx.resume();
    input = await mic(ctx);
    const got = [];
    input.on((c) => got.push(c));
    const at = [0.5, 1, 1.5].map((s) => ctx.currentTime + s);
    for (const t of at) {
      const osc = new OscillatorNode(ctx, { frequency: 1500 });
      const g = new GainNode(ctx, { gain: 0.5 });
      g.gain.setValueAtTime(0.5, t);
      g.gain.exponentialRampToValueAtTime(0.001, t + 0.04);
      osc.connect(g).connect(ctx.destination);
      osc.start(t);
      osc.stop(t + 0.05);
    }
    await new Promise((r) => setTimeout(r, 2300));
    await input.close();
    const found = at.map((t) => heard(got, t, ctx.sampleRate)).filter((x) => x !== null).sort((a, b) => a - b);
    const mid = found[found.length >> 1];
    if (found.filter((x) => Math.abs(x - mid) < 0.005).length < 2) throw new Error("The mic didn't hear the clicks: turn the sound up and hold an earphone to it.");
    rec.latency = mid;
    localStorage.jamWebLatency = mid;
    rec.status = '';
  } catch (e) {
    await input?.close();
    rec.status = e?.name === 'NotAllowedError' ? "The browser didn't allow the mic." : e?.message || String(e);
  }
  rec.state = '';
}

/** How long after context time `t` the click was heard (s), or null. */
function heard(got, t, rate) {
  const from = Math.round(t * rate);
  let noise = 0;
  let n = 0;
  for (const { frame, pcm } of got)
    for (let i = Math.max(0, from - 4800 - frame); i < Math.min(pcm.length, from - frame); i++) (noise += pcm[i] * pcm[i]), n++;
  const floor = Math.max(0.02, 8 * Math.sqrt(noise / (n || 1)));
  for (const { frame, pcm } of got)
    for (let i = Math.max(0, from - frame); i < Math.min(pcm.length, from + rate * 0.45 - frame); i++) if (Math.abs(pcm[i]) > floor) return (frame + i - from) / rate;
  return null;
}
export const unmeasure = () => (localStorage.removeItem('jamWebLatency'), (rec.latency = null));
