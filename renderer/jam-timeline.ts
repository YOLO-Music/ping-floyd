// ---------- the jam room's timeline (state in jam.js): the song view, painted on every change (renderSong), the lanes'
// layout, zoom and scrolling, the selection's keys, the playhead following. Its jobs: jam-rows.ts (track rows and heights),
// jam-racks.ts (a track's Input, meters and racks), jam-regions.ts (regions, take folders, edits and dragging),
// jam-waves.ts (waveforms and transfers in place), jam-ruler.ts (the ruler, markers, the cycle and punch braces)
import './jam-bounce.js';
import { rtc } from './rtc.js';
import { $, desktop, el, state, iconOf } from './app.js';
import { colorOf, rgbOf, phoneLayout } from './people.js';
import { heightSize, HEIGHTS, SIZES } from './jam-pass.js';
import { jview, HEAD_W, INS_W, jam, canEdit, songBusy, mine, jamStatus, RATE, songEnd, bar, loopRange, px, beat, myLock, heldBy, recorders } from './jam.js';
import { mixFlips, findDry, addTrackMenu } from './jam-song.js';
import { canBounce } from './jam-bounce.js';
import { paintMove } from './jam-audio.js';
import { paintLoop, trackInputOf, stripName, lateWhy, recStrips, paintHead, seek } from './jam-play.js';
import { paintPins } from './jam-notes.js';
import { racking, rackPop, paintRack, inMeter } from './jam-racks.js';
import { paintMarkers, paintRuler } from './jam-ruler.js';
import { rowH, slotsFor, trackRow, heights, hSeg, setHeights } from './jam-rows.js';
import { paintSel } from './jam-regions.js';
import { WAVES, paintTransfers, paintWaves, paintWave } from './jam-waves.js';
import './jam-racks.js'; // its parts load before it (the page's chain: scripts/check-scripts.js)
import './jam-ruler.js';
import './jam-rows.js';
import './jam-regions.js';
import './jam-waves.js';
import type { Clip } from './jam-pass.js';

// a song's track as the room sends it (shared/rules.ts jamChange)
type Track = {
  id: number;
  name: string;
  by: string;
  color?: number;
  gain: number;
  pan: number;
  mute?: boolean;
  stereo?: boolean;
  sound?: { kind: string; name?: string };
  eq?: unknown;
  clips: Clip[];
};

// Track colors: a track's own `color` (0–11) when it has one, else its maker's name color
const JAM_COLORS = ['#ff7b7b', '#ff9f43', '#f5c542', '#a3e635', '#4ade80', '#2dd4bf', '#38bdf8', '#7fa7ff', '#b69bff', '#d68cff', '#ff7eb6', '#c7ccd4'];
const trackColor = (t: Track) => JAM_COLORS[t.color!] ?? colorOf(t.by);
const darker = (hex: string, t: number) =>
  `rgb(${rgbOf(hex)
    .map((v) => Math.round(v * (1 - t)))
    .join()})`; // the waveform: the region's hue, darker
const headW = () => ((jview() === window ? phoneLayout : jview().matchMedia(phoneLayout.media)).matches ? 0 : HEAD_W + ($('jam-dialog').classList.contains('racks') ? INS_W : 0)); // phones: each head sits above its lane (by the song's window)
// ---------- drawing
function renderSong() {
  const s = jam.song;
  if (!s) return;
  const ro = !canEdit(),
    focused = jview().document.activeElement;
  for (const [id, v] of [
    ['jam-name', s.name],
    ['jam-bpm', s.bpm],
    ['jam-beats', s.beats],
    ['jam-notes', s.text ?? '']
  ])
    if (focused !== $(id)) $(id).value = v;
  $('jam-name').readOnly = $('jam-notes').readOnly = ro;
  $('jam-notes').placeholder = ro ? 'No notes yet.' : 'Lyrics, chords, structure… (for everyone)';
  $('jam-dup').disabled = ro;
  $('jam-bpm').readOnly = $('jam-beats').readOnly = ro || songBusy() || !!jam.rec; // the grid under a take
  $('jam-add-track').disabled = $('jam-import').disabled = $('jam-new-track').disabled = ro;
  $('jam-delete').hidden = !mine(s);
  $('jam-delete').disabled = ro || songBusy();
  const flips = desktop && mixFlips(),
    mix = flips && JSON.stringify([flips, [...jam.dryHere]]); // the rows' Dry/Wet flips
  $('jam-mode-jam').setAttribute('aria-pressed', String(!flips));
  $('jam-mode-mix').setAttribute('aria-pressed', String(!!flips));
  // Mix tints the song (an accent band, darker lanes); with an interface open its heads get insert columns (racks), and
  // the console view shows the tracks as channel strips. Before layout(): headW reads it.
  const box = $('jam-dialog');
  box.classList.toggle('mixing', !!flips);
  box.classList.toggle('racks', racking());
  box.classList.toggle('console', !!flips && jam.console);
  $('jam-console').hidden = !flips;
  $('jam-console').setAttribute('aria-pressed', String(!!flips && jam.console));
  if (flips) findDry();
  paintLock();
  layout();
  paintLoop();
  paintMarkers();
  if (rackPop.input?.jamTrack !== undefined) paintRack(); // a track's rack follows Mix, the track and the engine (closed without them)
  if (jam.seenFor !== s.id) {
    jam.seenFor = s.id;
    if (desktop && !localStorage.jamCoach) coachMark();
    else if (desktop && !localStorage.jamArmHint) queueMicrotask(armHint); // once its rows are drawn
    jam.seenClips = new Set(s.tracks.flatMap((t: Track) => t.clips.map((c: Clip) => c.id)));
  } // what the song opened with doesn't land
  const rows = s.tracks.map((t: Track, i: number) => {
    const here = desktop && !t.sound && trackInputOf(t),
      rec = recOn(t.id),
      key = JSON.stringify([
        t,
        i,
        s.bpm,
        s.beats,
        jam.solo.has(t.id),
        here && [stripName(here), here.color, jam.armed.has(t.id), lateWhy(here)],
        desktop && !t.sound && [recStrips().map(stripName), !!(here && rtc.part(here)?.native?.rack)], // the Input's choices, the Rack
        !!jam.rec,
        racking() && [jam.racks[`jam-${s.id}-${t.id}`] ?? null, Object.keys(jam.racks).length > 0], // its inserts (#479, #693), or why none
        ro,
        rec,
        mine(t),
        t.clips.map(mine),
        t.clips.map((c: Clip) => jam.folds.has(c.id)),
        t.sound && [jam.bounceState.get(`${s.id} ${t.id}`), canBounce(), t.clips.map((c: Clip) => jam.staleBy.get(c.id))],
        s.tracks.length > 1, // its grip (#729)
        mix,
        jam.console,
        heightSize(rowH(t)), // its head's layout (#745)
        racking() && slotsFor(t)
      ]);
    const had = jam.rows.get(t.id);
    let row = had?.row;
    if (!had || (had.key !== key && !(had.row.contains(focused) && focused.matches('input, .knob')))) {
      row = trackRow(t, i, ro, rec);
      jam.rows.set(t.id, { key, row });
    } // else keep it (a row being typed in too)
    const own = heights().tracks[t.id]; // its height: its own, else the song's (on #jam-rows)
    own ? row.style.setProperty('--rh', `${own}px`) : row.style.removeProperty('--rh');
    row.dataset.h = heightSize(rowH(t));
    return row;
  });
  $('jam-rows').style.setProperty('--rh', `${HEIGHTS[heights().all]}px`);
  hSeg.value = heights().all;
  for (const id of jam.rows.keys()) if (!s.tracks.some((t: Track) => t.id === id)) jam.rows.delete(id);
  if (!rows.length) rows.push((jam.emptyCard ??= emptyCard()));
  if (rows.some((r: HTMLElement, i: number) => $('jam-rows').children[i] !== r) || $('jam-rows').children.length !== rows.length) {
    // a rebuilt row keeps the keyboard where it was: the same clip (data-f), else the control with the same name
    const focus = focused?.dataset?.f ?? focused?.getAttribute?.('aria-label');
    $('jam-rows').replaceChildren(...rows);
    if (jam.emptyCard?.contains(focused) && rows[0] !== jam.emptyCard)
      $('jam-rows').querySelector('.jam-label')?.focus(); // the card's + Track or Import: on to the new track
    else if (focus && !$('jam-rows').contains(jview().document.activeElement))
      [...$('jam-rows').querySelectorAll('[data-f], [aria-label]')].find((x) => (x.dataset.f ?? x.getAttribute('aria-label')) === focus)?.focus();
    waveSeen.disconnect(); // only the regions on the page now
    $('jam-rows')
      .querySelectorAll(WAVES)
      .forEach((b: any) => waveSeen.observe(b));
  }
  paintSel();
  paintView();
  paintHead();
  paintMove();
  paintPins(); // song notes' flags and bands (jam-notes.js)
  paintTransfers();
  if (!jam.meter && $('jam-rows').querySelector('.jam-in')) jam.meter = setInterval(inMeter, 50);
}
// The lanes' length, the zoom and the grid, as CSS variables: regions sit at calc(--x × --pps), so zooming moves no node
function layout() {
  const box = $('jam-tracks'),
    view = box.clientWidth - headW();
  const len = Math.max(30 * RATE, songEnd() + 2 * bar(), loopRange().end + bar(), (view / jam.pps) * RATE);
  box.style.setProperty('--pps', jam.pps);
  box.style.setProperty('--lane', `${Math.ceil(px(len))}px`);
  box.style.setProperty('--bar', `${px(bar())}px`);
  box.style.setProperty('--beat', `${px(beat()) >= 6 ? px(beat()) : px(bar())}px`); // beat lines only where they don't blur
  box.style.setProperty('--view', `${box.clientWidth}px`);
  // the playhead's height (.jam-ph): the view's, it sticks to the top. Floored: clientHeight rounds, and a line 0.5 px taller
  // than a fractional view (770.48) overflowed it and added a scrollbar (#713, Linux)
  box.style.setProperty('--tracks-h', `${Math.floor(box.getBoundingClientRect().height - box.offsetHeight + box.clientHeight)}px`);
}
const paintView = () => {
  paintRuler();
  paintWaves();
};
// Who records on a track: your own take ('You'), someone else's lock (their name), or '' (open)
const recOn = (id: number) => (myLock()?.rec === jam.openId && myLock()?.recTracks?.includes(id) ? 'You' : (heldBy(id)?.name ?? ''));
// The banner: a line per recorder (who, where, and what waits for their take: rules.js jamChange); the rest stays open
function paintLock() {
  const names = (ids: number[]) => ids.map((id: number) => `“${jam.song?.tracks.find((t: Track) => t.id === id)?.name ?? 'a track'}”`).join(' and ');
  $('jam-lock').textContent = recorders()
    .map((m) => {
      if (m.id === state.me)
        return `You are recording${state.muted ? ': muted in voice while recording' : state.voice === `jam:${jam.openId}` ? ': the jam voice hears it live' : ''}. ${m.recTracks?.length ? `${names(m.recTracks)}, the` : 'The'} tempo and the meter wait for your take; the rest stays open.`;
      if (m.rec !== jam.openId) return `${m.name} is recording in “${jam.list.find((x: any) => x.id === m.rec)?.name ?? 'another song'}”.`;
      if (!m.recTracks) return `${m.name} is recording. Nothing in this song can change until they stop; you'll hear the take when it lands.`; // an older app
      return `${m.name} is recording${m.recTracks.length ? ` on ${names(m.recTracks)}` : ''}: ${m.recTracks.length ? `${m.recTracks.length > 1 ? 'those tracks' : 'that track'}, ` : ''}the tempo and the meter wait for the take; you'll hear it when it lands.`;
    })
    .join(' ');
  $('jam-dialog').classList.toggle(
    'locked',
    recorders().some((m) => m.rec === jam.openId)
  ); // the red playhead
  if (!songBusy() && / is recording/.test($('jam-status').textContent)) jamStatus(''); // a refusal from while it was locked
}
// An empty song: the lane area is a drop zone (jam.js takes a drop anywhere on the song), with what to do first
function emptyCard() {
  if (!desktop) return el('div', { className: 'jam-empty-card' }, iconOf('file-audio'), el('p', { textContent: 'Nothing recorded yet. Record in the desktop app.' }));
  const b = (text: string, cls: string, act: (e: MouseEvent) => void) => el('button', { type: 'button', className: cls, textContent: text, onclick: act });
  return el(
    'div',
    { className: 'jam-empty-card' },
    iconOf('file-audio'),
    el('h3', { textContent: 'Drop audio files here' }),
    el('p', { textContent: 'Or record a part from any input, or import a file to play along with.' }),
    el(
      'div',
      { className: 'jam-empty-acts' },
      b('Record a part', 'jam-pill rec', () => ($('jam-rec').disabled ? jamStatus($('jam-rec-why').textContent || "Recording can't start right now.") : $('jam-rec').click())),
      b('Import a file', 'jam-pill', () => $('jam-import').click()),
      Object.assign(
        b('+ Track', 'jam-pill', (e) => addTrackMenu(e.currentTarget as HTMLElement)),
        { ariaHasPopup: 'menu' }
      )
    )
  );
}
// Once, the first time a song opens on a computer: what Jam and Mix are, under the switch
function coachMark() {
  localStorage.jamCoach = '1';
  const tip = el(
    'div',
    { className: 'jam-coach', role: 'note' },
    el('span', { textContent: 'Jam records together; Mix shapes the sound.' }),
    el('button', { type: 'button', className: 'jam-pill', textContent: 'Got it', onclick: () => tip.remove() })
  );
  $('jam-view').append(tip);
  $('jam-view').addEventListener('click', () => tip.remove(), { once: true });
  setTimeout(() => tip.remove(), 12000);
}
// Once, on a computer that saw the Jam and Mix hint: recording is set up on each track now (#719), at the first track's Input
function armHint() {
  const chip = $('jam-rows').querySelector('button.jam-route');
  if (!chip || localStorage.jamArmHint) return; // no audio track yet: the next song that has one
  localStorage.jamArmHint = '1';
  const tip = el(
    'div',
    { className: 'jam-coach jam-hint', role: 'note', popover: 'manual' },
    el('span', { textContent: 'Record is set up on each track now: pick its Input and press R' }),
    el('button', { type: 'button', className: 'jam-pill', textContent: 'Got it', onclick: () => tip.remove() })
  );
  $('jam-dialog').append(tip);
  tip.showPopover();
  const at = chip.getBoundingClientRect();
  Object.assign(tip.style, { left: `${Math.max(8, at.left)}px`, top: `${at.bottom + 10}px` });
  $('jam-dialog').addEventListener('click', () => tip.remove(), { once: true });
  setTimeout(() => tip.remove(), 12000);
}
function seekAt(e: MouseEvent, lane: HTMLElement) {
  if (jam.rec) return;
  seek(Math.max(0, Math.round(((e.clientX - lane.getBoundingClientRect().left) / jam.pps) * RATE)));
}
let waveSeen: IntersectionObserver, sized: ResizeObserver; // made in the song's window (watchView)
// ---------- zoom and scrolling. Zoom keeps the time under the pointer (or the middle of the view) in place.
function zoomTo(pps: number, ax?: number) {
  const box = $('jam-tracks');
  ax = Math.max(0, ax ?? (box.clientWidth - headW()) / 2);
  const at = (box.scrollLeft + ax) / jam.pps;
  jam.pps = Math.min(400, Math.max(4, pps));
  layout();
  box.scrollLeft = at * jam.pps - ax;
  paintView();
  paintLoop();
  paintHead();
}
let hWheel = 0; // Alt + wheel: a trackpad's small steps add up to one size

// The empty row under the tracks (to the window's bottom): + New track, and a click there deselects and seeks like an empty lane (on click: a phone's swipe there only scrolls)
$('jam-new-track').onclick = () => addTrackMenu($('jam-new-track'));
$('jam-fill').querySelector('.jam-lane').onclick = (e: MouseEvent) => {
  jam.sel.clear();
  paintSel();
  seekAt(e, e.currentTarget as HTMLElement);
};
$('jam-zoom-in').onclick = () => zoomTo(jam.pps * 1.5);
$('jam-zoom-out').onclick = () => zoomTo(jam.pps / 1.5);
// Ctrl/⌘ + wheel (a trackpad pinch comes as Ctrl + wheel) zooms around the pointer; Alt + wheel sizes the tracks (#745);
// Shift + wheel scrolls sideways
$('jam-tracks').addEventListener(
  'wheel',
  (e: WheelEvent) => {
    const box = $('jam-tracks');
    if (e.ctrlKey || e.metaKey) {
      e.preventDefault();
      zoomTo(jam.pps * Math.exp(-e.deltaY * 0.002), e.clientX - box.getBoundingClientRect().left - headW());
    } else if (e.altKey && jam.song) {
      e.preventDefault(); // Alt + wheel: every track a size taller (up) or shorter (down)
      hWheel += e.deltaY || e.deltaX; // some systems send Alt + wheel sideways
      if (Math.abs(hWheel) < 40) return;
      const k = SIZES[SIZES.indexOf(heights().all) - Math.sign(hWheel)];
      hWheel = 0;
      if (k) setHeights(k, {});
    } else if (e.shiftKey && !e.deltaX) {
      e.preventDefault();
      box.scrollLeft += e.deltaY;
    }
  },
  { passive: false }
);
$('jam-dialog').addEventListener('keydown', (e: KeyboardEvent) => {
  // Ctrl/⌘ + ← → zoom (outside text fields)
  if (!(e.ctrlKey || e.metaKey) || e.altKey || !/^Arrow(Left|Right)$/.test(e.key) || (e.target as Element).closest('input, select, textarea, #fx-dialog, .jam-rack-pop')) return;
  e.preventDefault();
  zoomTo(jam.pps * (e.key === 'ArrowRight' ? 1.5 : 1 / 1.5));
});
$('jam-tracks').addEventListener('scroll', paintView, { passive: true });
// The observers belong to the window the song is shown in (jview: its own once popped out): another window's frames
// would drive them, and none come while that one is minimized. Made again when the song moves.
function watchView() {
  const w = jview(),
    box = $('jam-tracks');
  waveSeen?.disconnect();
  sized?.disconnect();
  waveSeen = new w.IntersectionObserver(
    (all: any) =>
      all.forEach((e: any) => {
        e.target.seen = e.isIntersecting;
        if (e.isIntersecting) paintWave(e.target);
      }),
    { root: box, rootMargin: '100px 50%' }
  );
  $('jam-rows')
    .querySelectorAll(WAVES)
    .forEach((b: any) => waveSeen.observe(b));
  sized = new w.ResizeObserver(() => {
    if (!jam.song || !$('jam-dialog').open) return;
    layout();
    paintView();
    paintLoop();
    paintHead();
  });
  sized.observe(box);
}
watchView();
// While playing, the view turns the page when the playhead leaves it (also back to the loop's start)
// only if it was in view the frame before (jam.headAt, a position; reset when playing starts): you can scroll or zoom elsewhere meanwhile
function followHead(pos: number) {
  const box = $('jam-tracks'),
    was = jam.headAt,
    shown = (p: number) => px(p) >= box.scrollLeft && px(p) <= box.scrollLeft + box.clientWidth - headW() - 24;
  jam.headAt = pos;
  if ((was === undefined || shown(was)) && !shown(pos)) box.scrollLeft = px(pos) - 24;
}
export type { Track };
export { JAM_COLORS, trackColor, darker, headW, renderSong, layout, recOn, paintLock, seekAt, zoomTo, watchView, followHead };
// what the rest of the page imports from the timeline, wherever its job lives now
export { eqPop } from './jam-rows.js';
export { paintRack, paintRacks, rackPop, inputItems, inMeter } from './jam-racks.js';
export { markPop } from './jam-ruler.js';
export { targets, commitNudge, editFlush, set$editFlush, editPop, paintSel, editDone } from './jam-regions.js';
export { paintTransfers, takeSaved } from './jam-waves.js';
