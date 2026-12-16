/* global jam, $, el, RATE, playable, trackChain, balance, clipGain, bufferOf, songEnd, loopRange, jamStatus, jamFile, barOf, cacheOf, jamWin, state, rtc, writeMid, notesHeard, eqApply */
// ---------- the jam room's Export (desktop): the song mixed offline exactly as Web Audio plays it (playable(), the
// same track chain, gains, fades, mute and your solo), then main encodes and saves it (jamFile export: WAV 24/16, MP3
// 320/192; the page never names a path). Stems: a file per track with audio in the range, each at its own gain and pan
// (mute and solo aside), into one folder picked once (exportDir).
// shortcut: the whole range is decoded and rendered in memory (~23 MB a stereo minute); upgrade: render in windows if long songs run out.
import './jam-play.js';
import { balance, eqApply, rtc } from './rtc.js';
import { $, el, state, jamWin } from './app.js';
import { playable, notesHeard } from './jam-pass.js';
import { writeMid } from './smf.js';
import { RATE, jam, bufferOf, loopRange, songEnd, jamStatus, jamFile, barOf, cacheOf } from './jam.js';
import { trackChain, clipGain } from './jam-play.js';
const EXPORT_MAX = RATE * 60 * 30; // main's cap (export-file.js MAX)

// The song from sample `from` to `to`: [L, R] Float32Arrays at 48 kHz. Only track `only` (an id) for a stem.
async function mixdown({ from, to, only }, song = jam.song) {
  const play = playable(song),
    ctx = new OfflineAudioContext(2, Math.max(1, Math.round(to - from)), RATE);
  const on = (t) => (only !== undefined ? t.id === only : !t.mute && (!jam.solo.size || jam.solo.has(t.id)));
  const parts = song.tracks.flatMap((t, i) => (on(t) ? play[i].filter((c) => c.start < to && c.start + c.length > from).map((c) => ({ t, c })) : []));
  const bufs = await Promise.all(parts.map(({ c }) => bufferOf(c))),
    chains = new Map();
  parts.forEach(({ t, c }, k) => {
    if (!chains.has(t.id)) {
      const ch = trackChain(ctx, ctx.destination);
      ch.gain.channelCount = t.stereo ? 2 : 1;
      ch.gain.gain.value = t.gain;
      balance(t.pan).forEach((v, j) => {
        [ch.l, ch.r][j].gain.value = v;
      });
      eqApply(ch.eq, t.eq, (p, v) => (p.value = v));
      chains.set(t.id, ch);
    }
    c = { ...c, length: Math.min(c.length, bufs[k].length - c.in) }; // cut at the file's end, as playback does
    const a = Math.max(c.start, from),
      b = Math.min(c.start + c.length, to);
    if (b <= a) return;
    const src = new AudioBufferSourceNode(ctx, { buffer: bufs[k] });
    src.connect(clipGain(ctx, c, a, -from / RATE)).connect(chains.get(t.id).gain);
    src.start((a - from) / RATE, (c.in + a - c.start) / RATE, (b - a) / RATE);
  });
  const out = await ctx.startRendering();
  return [out.getChannelData(0), out.getChannelData(1)];
}
function peakOf(channels) {
  let m = 0;
  for (const c of channels)
    for (let i = 0; i < c.length; i++) {
      const v = Math.abs(c[i]);
      if (v > m) m = v;
    }
  return m;
}
// Export's Normalize: the channels scaled in place so their peak is at db dBFS (silence and near-silence, under −100 dBFS, stay as they are: no hiss boosted to full scale); the peak before
function normalize(channels, db = -1) {
  const peak = peakOf(channels),
    k = peak > 1e-5 && 10 ** (db / 20) / peak;
  if (k) for (const c of channels) for (let i = 0; i < c.length; i++) c[i] *= k;
  return peak;
}

$('jam-export').addEventListener('click', () => {
  $('jam-export-range').value = jam.loop.on ? 'cycle' : 'song';
});
$('jam-export-go').onclick = async () => {
  const song = jam.song;
  if (jam.exporting || !song) return;
  const what = $('jam-export-what').value,
    format = $('jam-export-format').value,
    name = song.name || 'Song';
  const { start: from, end: to } = $('jam-export-range').value === 'cycle' ? loopRange() : { start: 0, end: songEnd() };
  const play = playable(song),
    filled = song.tracks.filter((t, i) => play[i].some((c) => c.start < to && c.start + c.length > from));
  $('jam-export-pop').hidePopover();
  if (!filled.length) return jamStatus('Nothing to export: no takes in that range.');
  if (to - from > EXPORT_MAX) return jamStatus('Export is limited to 30 minutes: export the cycle instead.');
  jam.exporting = true;
  $('jam-export-go').disabled = true;
  try {
    let token,
      clipped = false;
    const norm = $('jam-export-norm').checked;
    if (what === 'stems') {
      const d = await jamFile('exportDir');
      if (d.canceled) return;
      token = d.token;
    }
    const jobs = what === 'stems' ? filled.map((t) => ({ only: t.id, name: `${name} - ${t.name}` })) : [{ name }],
      saved = [];
    for (const [k, job] of jobs.entries()) {
      const of = jobs.length > 1 ? `stem ${k + 1} of ${jobs.length}: ` : '';
      jamStatus(`Exporting ${of}mixing…`);
      const channels = await mixdown({ from, to, only: job.only }, song);
      clipped ||= !norm && peakOf(channels) > 1;
      if (norm) normalize(channels);
      jamStatus(`Exporting ${of}saving…`);
      const r = await window.pingFloyd.jamFile('export', { name: job.name, format, channels, ...(token && { token }) }, (p) => {
        // every 10%: a live region reads each change
        const pc = Math.floor(p * 10) * 10;
        if (pc !== job.pc) jamStatus(`Exporting ${of}encoding MP3… ${(job.pc = pc)}%`);
      });
      if (r.canceled) return jamStatus('');
      saved.push(r.saved);
    }
    jamStatus(`${clipped ? 'Export clipped: turn tracks down. ' : ''}Saved ${saved.length > 1 ? `${saved.length} stems` : `“${saved[0]}”`}. `);
    $('jam-status').append(el('button', { type: 'button', className: 'link', textContent: 'Show in folder', onclick: () => jamFile('reveal') }));
  } catch (e) {
    jamStatus(`Export failed: ${e.message}`);
  } finally {
    jam.exporting = false;
    $('jam-export-go').disabled = false;
  }
};

// ---------- a region dragged out to the desktop, a folder or a DAW (desktop): the grip in its tools. The OS drag must
// start during dragstart (main's startDrag while the button is still down), so the file is made before: while the pointer
// rests on the grip (a rendered region up to HOVER_MAX; a longer one when the grip is clicked). A region that plays its
// whole file as is (an untouched import) is a copy of the cached file (its own format); any other (trimmed, split, a loop
// take's pass, a comp, gain, fades) is rendered by mixdown alone (its window, gain, fades and comp; unity, centre) and
// main writes it as a WAV 24 in a worker thread. Not during a call with pf-host's or an app's sound: Windows' drag loop
// may hold main's thread, which forwards that sound (not measured: automation can't hold a real drag).
jam.drags = new Map(); // a region's state -> the promise of its file, then main's { id, name, size }
jam.out = new Set(); // `${name}|${size}` of every file made to drag: one dropped back on the song isn't imported again
const HOVER_MAX = RATE * 120;
const plainClip = (c) => !c.in && c.end === undefined && !c.lanes && !c.comp && (c.gain ?? 1) === 1 && !c.fadeIn && !c.fadeOut;
const callSound = () => state.inVoice && rtc.inputs.some((i) => i.app || i.type === 'guitar'); // main forwards it to the call
function dragGrip(t, c) {
  const nameOf = () => `${jam.song.name || 'Song'} - ${t.name} - bar ${barOf(c.start)}`,
    keyOf = () => JSON.stringify([jam.song.id, nameOf(), c]); // a renamed song isn't a new row
  const g = el('button', { type: 'button', className: 'jam-tool jam-grip', draggable: true, textContent: '⇱', title: 'Drag to your desktop or DAW: a file of this region' });
  g.setAttribute('aria-label', `Drag the take by ${c.by} at bar ${barOf(c.start)} out as a file`);
  const ready = () => {
    const key = keyOf(),
      name = nameOf();
    if (!jam.drags.has(key)) {
      jam.drags.set(
        key,
        (async () => {
          if (c.notes)
            return jamFile('dragFile', { name, mid: writeMid([{ name: t.name, channel: t.sound?.kind === 'drums' ? 9 : 0, notes: notesHeard(c, jam.song.bpm) }], jam.song.bpm, jam.song.beats) }); // a MIDI region: the notes it plays
          if (plainClip(c)) {
            await cacheOf(c);
            return jamFile('dragFile', { name, blob: c.blob, ext: c.ext });
          }
          const channels = await mixdown({ from: c.start, to: c.start + c.length, only: t.id }, { tracks: [{ ...t, gain: 1, pan: 0, stereo: true, mute: false, clips: [c] }] });
          return jamFile('dragFile', { name, channels });
        })().then(
          (r) => {
            jam.drags.set(key, r);
            jam.out.add(`${r.name}|${r.size}`);
            return r;
          },
          (e) => {
            jam.drags.delete(key);
            jamStatus(`Couldn't make the file to drag: ${e.message}`);
          }
        )
      );
    }
    return jam.drags.get(key);
  };
  let timer = 0;
  g.onpointerenter = () => {
    if (c.notes || plainClip(c) || c.length <= HOVER_MAX) timer = setTimeout(ready, 150);
  }; // a copy is cheap; not every pointer passing by
  g.onpointerleave = () => clearTimeout(timer);
  g.ondragstart = (e) => {
    e.preventDefault(); // main's OS drag instead, with a file
    if (callSound()) return jamStatus('Drag regions out after the call (it would pause your sound for friends).');
    const key = keyOf(),
      r = jam.drags.get(key);
    if (!r?.id) {
      ready();
      return jamStatus('Making the file… drag it when ready.');
    }
    jamFile('drag', { id: r.id, pop: !!jamWin }).catch((err) => {
      if (/gone/.test(err.message)) jam.drags.delete(key);
      jamStatus(`Couldn't drag it out: ${err.message}`);
    });
  };
  g.onclick = async () => {
    if (jam.drags.get(keyOf())?.id) return jamStatus('Drag this onto your desktop, a folder or your DAW for a file of this region.');
    jamStatus('Making the file… drag it when ready.');
    if ((await ready())?.id) jamStatus('Ready: drag it onto your desktop, a folder or your DAW.');
  };
  return g;
}

// S4's global bridge: the e2e scripts' page.evaluate and theme.js (a classic script) reach these as globals (shrink it)
Object.entries({ mixdown: { get: () => mixdown }, plainClip: { get: () => plainClip }, peakOf: { get: () => peakOf }, normalize: { get: () => normalize } }).forEach(
  ([k, d]) => Object.hasOwn(globalThis, k) || Object.defineProperty(globalThis, k, { ...d, configurable: true })
);
export { dragGrip };
