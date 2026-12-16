// ---------- waveforms and MIDI notes on the regions, and transfers in place (#643)
import { $, desktop, el, iconOf } from './app.js';
import { notesHeard, filesOf, sourceAt, tickSamples } from './jam-pass.js';
import { jam, jview, px, barOf, jamFile, RATE } from './jam.js';
import { bufferOf, cacheAll } from './jam-audio.js';
import { engHas, eng, engineSync, engError } from './jam-play.js';
import { openMenu } from './menu.js';
import { headW } from './jam-timeline.js';
import type { Track } from './jam-timeline.js';
import type { Clip } from './jam-pass.js';

// Waveforms are drawn only for regions in or near view (waveSeen), and a wide region only around the view: a canvas past
// ~4096 px gets stretched or dropped. A region's waveform is redrawn on zoom, a new track height, or when a scroll leaves
// the slice it has.
const WAVES = '.jam-clip, .jam-take'; // a region, a take folder's lane
const paintWaves = () =>
  $('jam-rows')
    .querySelectorAll(WAVES)
    .forEach((b: any) => b.seen && paintWave(b));
// A region's canvas sized to what to draw: the whole region, or around the view when it's wide. -> { W, a, b, dpr } in
// CSS px (the region's width, the slice drawn), or null when nothing shows or the last drawing still covers what shows
// (same(box.drawn): its data is unchanged)
function fitCanvas(box: any, same: any) {
  const { c, canvas } = box.wave,
    view = $('jam-tracks'),
    d = box.drawn,
    dpr = jview().devicePixelRatio || 1;
  const vw = view.clientWidth - headW(),
    W = Math.max(2, px(c.length)),
    L = Number(box.closest('.jam-clipw').style.getPropertyValue('--x')) * jam.pps;
  const lo = Math.max(0, view.scrollLeft - L),
    hi = Math.min(W, view.scrollLeft + vw - L);
  const h = canvas.offsetHeight; // a track's height changed (#745): drawn again
  if (d && same(d) && d.c === c && d.pps === jam.pps && d.dpr === dpr && d.a <= lo && d.b >= hi && canvas.height === Math.round(h * dpr)) return null;
  const [a, b] = W <= vw * 1.5 ? [0, W] : [Math.max(0, lo - vw / 4), Math.min(W, hi + vw / 4)];
  if (b <= a || !h) return null;
  canvas.style.left = `${a}px`;
  canvas.style.width = `${b - a}px`;
  canvas.width = Math.round((b - a) * dpr);
  canvas.height = Math.round(h * dpr);
  return { W, a, b, dpr };
}
// the loudest sample per pixel column, mirrored around the middle (a comp's pieces each from its pass)
function paintWave(box: any) {
  if (box.wave.c.notes) return paintNotes(box);
  const { c, canvas, color } = box.wave,
    peaks = filesOf(c).map((f) => jam.peaks.get(f.blob)); // a take folder's files
  if (!peaks.some(Boolean)) {
    box.wave.waited = true;
    return;
  } // drawn once they decode: then it fades in (canvas.drawn)
  if (!box.isConnected) return;
  const fit = fitCanvas(box, (d: any) => d.peaks?.length === peaks.length && d.peaks.every((p: any, i: any) => p === peaks[i]));
  if (!fit) return;
  const { W, a, b, dpr } = fit,
    g = canvas.getContext('2d'),
    per = c.length / 240 / W / dpr,
    mid = canvas.height / 2; // a peak per 240 samples (5 ms)
  const gain = c.gain ?? 1,
    fi = c.fadeIn ?? 0,
    fo = c.fadeOut ?? 0;
  g.fillStyle = color;
  for (let x = 0; x < canvas.width; x++) {
    const u = (a * dpr + x) * per * 240,
      s = sourceAt(c, u),
      from = (u + s.off) / 240; // samples into the clip: drawn as it plays, its gain and fades applied
    const pk = jam.peaks.get(s.blob) ?? [];
    let p = 0;
    for (let i = Math.max(Math.floor(from), Math.floor(s.lo / 240)), end = Math.min(Math.max(Math.floor(from) + 1, Math.floor(from + per)), Math.ceil(s.hi / 240), pk.length); i < end; i++)
      p = Math.max(p, pk[i]);
    p *= gain * Math.min(1, fi ? u / fi : 1, fo ? (c.length - u) / fo : 1);
    const y = Math.max(dpr / 2, Math.min(1, p) * mid * 0.9);
    g.fillRect(x, mid - y, 1, 2 * y);
  }
  if (box.wave.waited) canvas.classList.add('drawn');
  box.drawn = { peaks, c, pps: jam.pps, dpr, a, b };
}
// A MIDI region's notes as bars (a mini piano roll: its lowest to highest key, at least an octave), placed by the song's
// tempo; like a waveform, a wide region draws only around the view
function paintNotes(box: any) {
  const { c, canvas, color } = box.wave;
  if (!box.isConnected) return;
  const fit = fitCanvas(box, (d: any) => d.notes === c.notes && d.bpm === jam.song.bpm);
  if (!fit) return;
  const { W, a, b, dpr } = fit,
    n = notesHeard(c, jam.song.bpm),
    g = canvas.getContext('2d');
  let k0 = 127,
    k1 = 0;
  for (let i = 2; i < n.length; i += 4) {
    k0 = Math.min(k0, n[i]);
    k1 = Math.max(k1, n[i]);
  }
  if (k1 - k0 < 12) {
    k1 = Math.min(127, Math.max(k0, k1) + Math.ceil((12 - Math.max(0, k1 - k0)) / 2));
    k0 = k1 - 12;
  } // at least an octave
  const row = canvas.height / (k1 - k0 + 1),
    x = (t: number) => (px(tickSamples(jam.song.bpm, t)) - a) * dpr;
  g.fillStyle = color;
  for (let i = 0; i < n.length; i += 4) {
    const x0 = x(n[i]),
      x1 = Math.min(x(n[i] + n[i + 1]), (W - a) * dpr); // cut at the region's end, as it plays
    if (x1 < 0 || x0 > canvas.width) continue;
    g.globalAlpha = 0.45 + 0.55 * (n[i + 3] / 127);
    g.fillRect(x0, (k1 - n[i + 2]) * row, Math.max(dpr, x1 - x0 - dpr / 2), Math.max(dpr, row - dpr / 2));
  }
  g.globalAlpha = 1;
  box.drawn = { notes: c.notes, c, pps: jam.pps, dpr, bpm: jam.song.bpm, a, b };
}
// The clip's waveform. A take that won't download or decode says why on the clip itself (the status line gets
// overwritten), with Retry: it drops the failed download, the cached file and the buffer, and loads it again.
function loadWave(w: HTMLElement, box: any, c: Clip) {
  const files = filesOf(c).filter((f) => !jam.peaks.has(f.blob)); // a take folder's retakes have files of their own
  if (!files.length) return;
  Promise.all(files.map(bufferOf))
    .then(() => w.querySelectorAll(WAVES).forEach((b: any) => paintWave(b)))
    .catch((e) => {
      const label = box.wave.label,
        why = `Couldn't load: ${e.message}`;
      box.classList.add('failed'); // amber, the reason on hover (#643)
      box.dataset.title ??= box.title;
      box.title = why;
      const msg = el('span', { className: 'jam-clip-err', textContent: why });
      const retry = el('button', { type: 'button', className: 'jam-retry', textContent: 'Retry' });
      retry.setAttribute('aria-label', `Retry loading the take by ${c.by} at bar ${barOf(c.start)}`);
      retry.onclick = async () => {
        msg.remove();
        retry.remove();
        box.classList.remove('failed');
        box.title = box.dataset.title;
        box.setAttribute('aria-label', label);
        box.focus();
        files.forEach((f) => jam.downloads.delete(f.blob)); // a download that worked but won't decode (a failed one is dropped already)
        if (desktop) await jamFile('forget', { clips: files.map(({ blob, ext }) => ({ blob, ext })) }).catch(() => {});
        loadWave(w, box, c);
        if (engHas())
          cacheAll()
            .then(() => eng(engineSync))
            .catch(engError); // pf-host skipped it: load the song again
      };
      box.setAttribute('aria-label', `${label}. ${why}`);
      box.append(msg);
      w.append(retry);
    })
    .finally(paintTransfers);
}
// ---------- transfers in place (#643, Ableton's and Logic's): a region still downloading shimmers (reduced motion: a
// still tint) with a bar along its bottom; your take on its way up is a ghost region where it lands with a ring (Waiting
// while queued), then a tick on the region once it's saved for everyone; a track's header has a ring while any of its
// regions move; a chip by the transport counts the takes still loading and lists them. Nothing waits on them: playback
// skips what isn't ready, as before. Painted on every render and as bytes move (jam.js transfersSoon).
const pctText = (p: number | null | undefined) => (p == null ? '' : `, ${Math.round(p * 100)}%`);
// a region still to draw (an audio one with no waveform yet): how far its files are (0–1; null: not known), else false
function loadOf(c: Clip) {
  if (c.notes) return false;
  const fs = filesOf(c);
  if (fs.some((f) => jam.peaks.has(f.blob))) return false;
  const known = fs.map((f) => jam.loading.get(f.blob)).filter((x) => x !== undefined);
  return known.length ? known.reduce((a, x) => a + x, 0) / known.length : null;
}
const mean = (ps: (number | null)[]) => (ps.some((p) => p != null) ? ps.reduce((a: number, p) => a + (p ?? 0), 0) / ps.length : null);
function paintTransfers() {
  const rows = $('jam-rows');
  if (!jam.song || !rows) return;
  const busy = new Map<string, { down: (number | null)[]; up: (number | null)[] }>(), // track id -> { down: [p], up: [p] }
    loading: { box: any; c: Clip; p: number | null; name: string }[] = [];
  const at = (id: string) => busy.get(id) ?? busy.set(id, { down: [], up: [] }).get(id)!;
  for (const box of rows.querySelectorAll('.jam-clip')) {
    const c = box.wave?.c;
    if (!c) continue;
    const p = box.classList.contains('failed') ? false : loadOf(c),
      id = box.closest('.jam-row')?.dataset.id;
    box.classList.toggle('loading', p !== false);
    if (p === false) {
      if (!box.classList.contains('failed') && box.getAttribute('aria-label') !== box.wave.label) box.setAttribute('aria-label', box.wave.label);
      continue;
    }
    box.style.setProperty('--p', p ?? 0);
    box.setAttribute('aria-label', `${box.wave.label}, downloading${pctText(p)}`);
    at(id).down.push(p);
    loading.push({ box, c, p, name: jam.song.tracks.find((t: Track) => String(t.id) === id)?.name ?? '' });
  }
  // your takes on their way up: a ghost region each, on its track or a New track row under the tracks
  jam.flyEls ??= new Map();
  let fresh = false;
  for (const [take, f] of jam.sending) {
    if (f.song !== jam.song.id) continue;
    const row = f.track !== undefined && rows.querySelector(`.jam-row[data-id="${f.track}"]`);
    if (!row) fresh = true;
    let g = jam.flyEls.get(take);
    if (!g) jam.flyEls.set(take, (g = el('div', { className: 'jam-fly', role: 'img' }, el('span', { className: 'jam-fly-name', textContent: 'Your take' }), el('span', { className: 'jam-ring' }))));
    g.style.setProperty('--x', f.start / RATE);
    g.style.setProperty('--w', f.length / RATE);
    g.style.setProperty('--p', f.p ?? 0);
    g.classList.toggle('known', f.p != null);
    g.classList.toggle('wait', f.wait);
    g.title = f.wait ? 'Waiting to upload' : `Uploading${f.p == null ? '…' : ` ${Math.round(f.p * 100)}%`}`;
    g.setAttribute('aria-label', `Your take, ${f.wait ? 'waiting to upload' : `uploading${pctText(f.p)}`}`);
    const lane = (
      row || (jam.flyRow ??= el('div', { className: 'jam-row jam-drop-new' }, el('div', { className: 'jam-head-cell', textContent: 'New track' }), el('div', { className: 'jam-lane' })))
    ).querySelector('.jam-lane');
    if (g.parentElement !== lane) lane.append(g);
    if (row && !f.wait) at(String(f.track)).up.push(f.p);
  }
  for (const [take, g] of jam.flyEls) if (!jam.sending.has(take) || jam.sending.get(take).song !== jam.song.id) (g.remove(), jam.flyEls.delete(take));
  if (fresh && jam.flyRow.parentElement !== rows) rows.append(jam.flyRow);
  else if (!fresh) jam.flyRow?.remove();
  // the headers' rings: a track's downloads and your upload onto it
  for (const row of rows.querySelectorAll(':scope > .jam-row[data-id]')) {
    const ring = row.querySelector('.jam-busy'),
      b = busy.get(row.dataset.id);
    if (!ring) continue;
    ring.hidden = !b;
    if (!b) continue;
    const p = mean([...b.down, ...b.up]),
      what = [b.up.length && 'uploading your take', b.down.length && `downloading ${b.down.length === 1 ? 'a take' : `${b.down.length} takes`}`].filter(Boolean).join(', ');
    ring.style.setProperty('--p', p ?? 0);
    ring.classList.toggle('known', p != null);
    ring.title = `${what[0].toUpperCase()}${what.slice(1)}${pctText(p)}`;
    ring.setAttribute('aria-label', ring.title);
  }
  // the chip by the transport: what's still loading, a list of them on a click
  const chip = $('jam-loading');
  chip.hidden = !loading.length;
  chip.textContent = `${loading.length} ${loading.length === 1 ? 'take' : 'takes'} still loading`;
  chip.onclick = () =>
    openMenu(
      chip,
      loading.map(({ box, c, p, name }) => ({
        text: `${name} · ${c.by}`,
        icon: 'download',
        hint: p == null ? '…' : `${Math.round(p * 100)}%`,
        act: () => {
          box.scrollIntoView({ block: 'nearest', inline: 'center' });
          box.focus();
        }
      }))
    );
}
// your take is in the room: a tick on its region for a moment, and said once
function takeSaved(blob: string) {
  $('jam-said').textContent = '';
  setTimeout(() => ($('jam-said').textContent = 'Your take is saved for everyone.'), 50); // a new line, said again
  const box = [...$('jam-rows').querySelectorAll('.jam-clip')].find((b) => b.wave && filesOf(b.wave.c).some((f) => f.blob === blob));
  if (!box) return;
  const tick = el('span', { className: 'jam-saved', ariaHidden: 'true' }, iconOf('check'));
  box.append(tick);
  setTimeout(() => tick.remove(), 1500);
}
export { WAVES, paintWaves, paintWave, loadWave, paintTransfers, takeSaved };
