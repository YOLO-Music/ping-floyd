// Clip that (gap analysis #3; desktop): ✂ in the call bar's ⋯ More opens #clip-pop (so does the bar's Clip chip while it's on). With the clip buffer on (off by default,
// each call: leaving voice turns it off), the app keeps the last 2–5 minutes of the call in memory: your own mix (what
// friends hear: a clone of rtc.mic's track, silent while you're muted, as a riff) and each friend's received voice, a
// clip-ring.js ring each (16-bit mono 48 kHz: 5.8 MB a minute a person; CLIP_STREAMS rings at most, so ≤ 5 min × 6 =
// ~173 MB). Everyone in the channel sees "● clip buffer on" on your tile (the roster's clip: {t:'clip', on}; the servers
// also say it in the channel), so nobody is recorded without knowing: no ring starts until the roster shows our own clip
// (a server that ignores it turns the buffer off after CLIP_CONFIRM_MS), and the buffer stops if the roster drops it.
// Clip that (or its global hotkey) takes the last 30 s / 1 min / 2 min / all of it at once,
// every ring lined up on the context's clock (clipAlign); then Save as a jam song (a new song, a track per person named
// after them, all starting at 0: WAV 16 through the jam upload path and its caps) or Make it a riff (everyone summed, the
// last ≤ 60 s, into the riff bar: play, Send or Discard). Nothing leaves this computer until you save it.
// A page module importing app.js's names, loaded after the jam scripts and riff.js (upload, roomAsk, makeRiff).
import './together.js';
import './clip-ring.js';
import { rtc } from './rtc.js';
import { $, setPressed, state, send, nameOf } from './app.js';
import { clock } from './native-strip.js';
import { notice } from './admin.js';
import { riff, RIFF_SECONDS, makeRiff } from './riff.js';
import { setView } from './voice.js';
import { JAM_MEMBER_MAX, jamFile, upload } from './jam.js';
import { clipAlign, wav16 } from './clip-ring.js';
const CLIP_STREAMS = 6,
  CLIP_RATE = 48000,
  CLIP_MB = 5.76,
  CLIP_CONFIRM_MS = 5000; // MB a minute a stream
// on: the user's switch; shown: the roster has shown our clip since (rings run only then); since: when it was turned on
// a person's ring, fed by a clone of each of their tracks
type Ring = { srcs: Map<MediaStreamTrack, { clone: MediaStreamTrack; src: MediaStreamAudioSourceNode }>; node: AudioWorkletNode };
// a clip taken: its length (frames) and a part per person, until saved or discarded
type Grab = { length: number; parts: { name: string; pcm: Int16Array }[]; at: Date };
type Song = { id: string; name: string };
const clip = {
  on: false,
  shown: false,
  since: 0,
  rings: new Map<number, Ring>(),
  grab: null as Grab | null,
  sink: null as GainNode | null,
  timer: 0,
  made: null as ((song: Song) => boolean) | null,
  busy: false,
  full: false,
  grabbing: false
};
$('clip-minutes').value = String([2, 3, 4, 5].includes(+localStorage.clipMinutes) ? +localStorage.clipMinutes : 2);
$('clip-len').value = ['30', '60', '120', '0'].includes(localStorage.clipLen) ? localStorage.clipLen : '60';
$('clip-minutes').onchange = (e: Event & { target: HTMLSelectElement }) => {
  localStorage.clipMinutes = e.target.value;
  paintClip();
};
$('clip-len').onchange = (e: Event & { target: HTMLSelectElement }) => {
  localStorage.clipLen = e.target.value;
};
$('clip-on').onclick = () => (clip.on ? clipOff() : clipOn().catch((e: Error) => clipSay(`Couldn't start the clip buffer: ${e.message}`)));
$('clip-btn').onclick = () => clipThat();
$('clip-song').onclick = () => clipSong();
$('clip-riff').onclick = () => clipRiff();
$('clip-drop').onclick = () => {
  clip.grab = null;
  clipSay('');
  paintClip();
};
$('leave-btn').addEventListener('click', () => clipOff()); // after its own handler (the room ended ours with voice)
const clipSay = (text: string) => {
  $('clip-status').textContent = text;
};
// the hotkey works with the popover shut (or the window hidden): say it in chat too
const clipTell = (text: string) => {
  clipSay(text);
  if (!$('clip-pop').matches(':popover-open')) notice(text);
};

function paintClip() {
  const mins = +$('clip-minutes').value,
    g = clip.grab;
  $('clip-chip').hidden = !clip.on;
  setPressed($('clip-on'), clip.on);
  $('clip-on').textContent = clip.on ? 'Turn the clip buffer off' : 'Turn the clip buffer on';
  $('clip-minutes').disabled = clip.on;
  $('clip-about').textContent = clip.on
    ? clip.shown
      ? `Keeping the last ${mins} min of everyone in the call, also people you muted: ${clip.rings.size} stream${clip.rings.size === 1 ? '' : 's'}, about ${Math.round(mins * CLIP_MB * clip.rings.size)} MB, in this app's memory only. Everyone in the call sees "● clip buffer on" on your tile.`
      : 'Waiting for the room to show friends your clip buffer…'
    : `Off. On, this app keeps the last ${mins} min of everyone in the call, also people you muted (about ${Math.round(mins * CLIP_MB)} MB each), in memory until you save a clip. Everyone in the call sees that it's on.`;
  $('clip-got').hidden = !g;
  if (g) $('clip-what').textContent = `Your clip: ${clock(g.length / CLIP_RATE)} of ${g.parts.map((p) => p.name).join(', ')}.`;
  $('clip-song').disabled = $('clip-riff').disabled = $('clip-drop').disabled = clip.busy;
}
paintClip();

async function clipOn() {
  if (!state.inVoice) return clipSay('Join voice first: the buffer keeps the call.');
  const ctx = rtc.audio();
  await ctx.resume();
  await rtc.module('clip-ring.js');
  if (!state.inVoice || clip.on) return; // left (or a second click) while it loaded
  if (!clip.sink) (clip.sink = new GainNode(ctx, { gain: 0 })).connect(ctx.destination); // pulls the rings, silent
  send({ t: 'clip', on: true }); // first: the rings wait for the roster to show it (clipSync)
  Object.assign(clip, { on: true, shown: false, since: Date.now(), full: false });
  clip.timer = window.setInterval(clipSync, 1000);
  clipSay('');
  paintClip();
}
// a reconnect (app.js resumed): the room may have forgotten the flag; as at clipOn, it must show it again within
// CLIP_CONFIRM_MS or the buffer stops
function clipAgain() {
  Object.assign(clip, { shown: false, since: Date.now() });
  send({ t: 'clip', on: true });
  paintClip();
}
function clipOff() {
  if (!clip.on) return;
  clip.on = false;
  clip.shown = false;
  clearInterval(clip.timer);
  for (const r of clip.rings.values()) dropRing(r);
  clip.rings.clear();
  if (state.inVoice) send({ t: 'clip', on: false }); // out of voice the room has ended it already
  paintClip();
}
function dropRing(r: Ring) {
  for (const s of r.srcs.values()) {
    s.src.disconnect();
    s.clone.stop();
  }
  r.node.port.postMessage('stop');
  r.node.disconnect();
}
// The rings follow the call (every second, on each roster, on Mute/Deafen from applyMicState and on a mix swap), and
// only while the roster shows our clip: one per person, fed by every track of theirs (yours: your mix and your guitar
// track; a friend's: each audio stream but a share's, so their voice and guitar), summed into it; a track that changed
// (your mix swapped direct <-> mixed, a friend's new stream) moves its source, the ring goes on. shortcut: a friend
// who leaves takes their ring (their part of the last minutes) with them; keep it until it ages out if that's missed.
function clipSync() {
  if (!clip.on) return;
  const shown = !!state.members.find((m) => m.id === state.me)?.clip;
  if (!shown) {
    if (clip.shown) {
      clipOff();
      return clipTell('The room stopped showing your clip buffer to friends, so it stopped.');
    }
    if (Date.now() - clip.since > CLIP_CONFIRM_MS) {
      clipOff();
      return clipTell("This room's server can't show the clip buffer to friends, so it stays off.");
    }
    return; // not yet: nothing recorded
  }
  if (!clip.shown) {
    clip.shown = true;
    paintClip();
  }
  const want = new Map<number, MediaStreamTrack[]>(),
    mine = [rtc.mic, rtc.guitar].map((s) => s?.getAudioTracks()[0]).filter((t) => !!t),
    had = clip.rings.size;
  if (mine.length) want.set(state.me!, mine);
  state.media.forEach((m) => {
    const t = !m.tile && !m.camera && m.stream?.getAudioTracks()[0];
    if (t) want.set(m.peerId, [...(want.get(m.peerId) ?? []), t]);
  });
  for (const [id, r] of clip.rings)
    if (!want.has(id)) {
      dropRing(r);
      clip.rings.delete(id);
    }
  for (const [id, tracks] of want) {
    let r = clip.rings.get(id);
    if (!r) {
      if (clip.rings.size >= CLIP_STREAMS) {
        if (!clip.full) clipTell(`The clip buffer keeps ${CLIP_STREAMS} people at most: ${nameOf(id)} isn't in it.`);
        clip.full = true;
        continue;
      }
      const frames = +$('clip-minutes').value * 60 * CLIP_RATE;
      r = { srcs: new Map(), node: new AudioWorkletNode(rtc.actx!, 'clip-ring', { channelCount: 2, channelCountMode: 'explicit', outputChannelCount: [1], processorOptions: { frames } }) };
      r.node.connect(clip.sink!);
      clip.rings.set(id, r);
    }
    for (const [t, s] of r.srcs)
      if (!tracks.includes(t)) {
        s.src.disconnect();
        s.clone.stop();
        r.srcs.delete(t);
      }
    for (const track of tracks) {
      let s = r.srcs.get(track);
      if (!s) {
        const clone = track.clone(); // a second MediaStreamSource on a track starved both (see the mixer)
        r.srcs.set(track, (s = { clone, src: rtc.actx!.createMediaStreamSource(new MediaStream([clone])) }));
        s.src.connect(r!.node); // the ring's input sums them
      }
      s.clone.enabled = track.enabled; // muted (or a direct mic's Send off): friends hear silence, so does the clip
    }
  }
  if (clip.rings.size !== had) paintClip();
}

// Clip that: the last N seconds of every ring, lined up, kept here until saved or discarded
async function clipThat() {
  if (!clip.on || !clip.rings.size) return clipTell('Turn the clip buffer on first (✂ in the voice bar).');
  if (clip.grabbing) return; // a second press while the rings answer (each port has one answer handler)
  clip.grabbing = true;
  const secs = +$('clip-len').value || +$('clip-minutes').value * 60,
    frames = secs * CLIP_RATE;
  const rings = [...clip.rings];
  // each ring answers in pieces (clip-ring.js), put together here
  const answers = await Promise.all(
    rings.map(
      ([, r]) =>
        new Promise<{ end: number; pcm: Int16Array } | null>((res) => {
          let pcm: Int16Array | null = null;
          r.node.port.onmessage = ({ data: m }: MessageEvent<{ end: number; total: number; at: number; pcm: Int16Array }>) => {
            pcm ??= new Int16Array(m.total);
            pcm.set(m.pcm, m.at);
            if (m.at + m.pcm.length >= m.total) res({ end: m.end, pcm });
          };
          r.node.port.postMessage(frames);
          setTimeout(() => res(null), 5000); // a ring stopped meanwhile (that friend left) never finishes
        })
    )
  ).finally(() => {
    clip.grabbing = false;
  });
  const got = rings.flatMap(([id], i) => (answers[i] ? [{ id, ...answers[i] }] : []));
  const { length, pcm } = got.length ? clipAlign(got, frames) : { length: 0, pcm: [] };
  const sounds = (a: Int16Array) => {
    for (let i = 0; i < a.length; i++) if (a[i]) return true;
    return false;
  };
  const parts = got.map((p, i) => ({ name: nameOf(p.id), pcm: pcm[i] })).filter((p) => sounds(p.pcm)); // silent the whole time: nothing to keep
  if (length < CLIP_RATE / 2 || !parts.length) return clipTell('Nothing to clip yet: the buffer holds under half a second, or only silence.');
  clip.grab = { length, parts, at: new Date() };
  clipTell(`Clipped ${clock(length / CLIP_RATE)}: save it as a jam song or a riff (✂ in the voice bar).`);
  paintClip();
}

// A new song (its jamSong comes back through jam.js gotJamSong, which hands it here instead of opening it), then a
// track per person, one upload at a time (the jam caps and the upload ration apply, as for an import)
function clipMade(song: Song) {
  return !!clip.made?.(song);
}
async function clipSong() {
  const g = clip.grab;
  if (!g || clip.busy) return;
  // every track counts against your name in the room (rules.js JAM.MEMBER_MAX): refuse before making a song
  if (!state.drive?.linked && g.parts.reduce((n, p) => n + 44 + p.pcm.byteLength, 0) > JAM_MEMBER_MAX) return clipSay('Too big for the room: pick a shorter clip.');
  clip.busy = true;
  paintClip();
  let song: Song | null = null;
  try {
    clipSay('Making the song…');
    const name = `Clip ${g.at.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' })}`;
    const made: Song = await new Promise<Song>((res, rej) => {
      clip.made = (s) => s.name === name && (res(s), true); // not a Duplicate you clicked meanwhile
      send({ t: 'jam', do: 'new', name });
      setTimeout(() => rej(new Error("the room didn't make the song (a room holds 20).")), 15000);
    }).finally(() => {
      clip.made = null;
    });
    song = made;
    for (const [i, p] of g.parts.entries()) {
      clipSay(`Uploading ${p.name}'s track (${i + 1} of ${g.parts.length})…`);
      const bytes = wav16(p.pcm),
        tmp = `clip-${crypto.randomUUID()}`; // in the cache under a local name until the room names it
      await jamFile('put', { blob: tmp, ext: 'wav', bytes });
      const blob = await upload(made.id, { name: p.name, ext: 'wav', size: bytes.length, start: 0, in: 0, length: g.length }, { file: { blob: tmp, ext: 'wav' }, bytes }).catch((e: Error) => {
        jamFile('forget', { clips: [{ blob: tmp, ext: 'wav' }] }).catch(() => {});
        throw e;
      });
      await jamFile('move', { blob: tmp, ext: 'wav', to: blob });
    }
    clip.grab = null;
    clipSay(`Saved as “${made.name}” in Jams.`);
  } catch (e) {
    if (song) send({ t: 'jam', do: 'delsong', song: song.id }); // no half a clip in Jams: its tracks go with it (the clip stays here)
    clipSay(`Couldn't save the clip: ${(e as Error).message}`);
  }
  clip.busy = false;
  paintClip();
}

// Everyone summed at unity (as received: not your volume or mute for them; the encoder clamps), the last ≤ 60 s, into
// the riff bar of this channel
async function clipRiff() {
  const g = clip.grab;
  if (!g || clip.busy) return;
  if (riff.rec || riff.take) return clipSay('Send or discard the riff in chat first.');
  if (state.dm) return clipSay('Riffs go in a text channel: open one first.');
  const n = Math.min(g.length, RIFF_SECONDS * CLIP_RATE),
    from = g.length - n,
    sum = new Float32Array(n);
  for (const p of g.parts) for (let i = 0; i < n; i++) sum[i] += p.pcm[from + i] / 32768;
  clip.busy = true;
  paintClip();
  clipSay(`The last ${clock(n / CLIP_RATE)} is in #${state.channel}'s riff bar: play it, then Send.`);
  setView('chat'); // the riff bar is under the chat
  await makeRiff([sum], state.channel);
  clip.busy = false;
  paintClip();
}

export { clipOn, clipThat, clipOff, clip, clipAgain, clipSync, clipMade };
