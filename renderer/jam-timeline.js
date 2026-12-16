// ---------- the jam room's timeline (state in jam.js): the song view, track headers, regions (clips), waveforms, dragging,
// selection, the ruler and its cycle brace, zoom and scrolling
import './jam.js';
import { MAC } from './sdp.js';
import { rtc } from './rtc.js';
import { $, desktop, el, send, state, iconOf, knob, roomId, nameOf } from './app.js';
import { uiToggle, uiRow, uiSegments } from './ui.js';
import { fx, rackBody, nativeState, rackDo, openFx } from './native-strip.js';
import { eqOn, eqOf } from './presets.js';
import { dragOrder, edgeHold } from './drag.js';
import { paintMeter, STRIP_COLORS, eqControls, panShort } from './mixer.js';
import { ask } from './admin.js';
import { colorOf, rgbOf, phoneLayout, inkOn } from './people.js';
import { uiFader, gainDb, dbText, toDb, fromDb } from './fader.js';
import {
  notesHeard,
  trimmed,
  clipEdit,
  COMP,
  swipeComp,
  editStep,
  stepSent,
  remapPart,
  sameLanes,
  filesOf,
  sourceAt,
  tickSamples,
  HEIGHTS,
  SIZES,
  clampHeight,
  heightSize,
  heightsOf,
  fitSize
} from './jam-pass.js';
import {
  jview,
  HEAD_W,
  INS_W,
  jam,
  canEdit,
  songBusy,
  mine,
  mixFlips,
  findDry,
  canBounce,
  paintMove,
  jamStatus,
  RATE,
  songEnd,
  bar,
  loopRange,
  px,
  beat,
  shareSpot,
  myLock,
  heldBy,
  recorders,
  addTrackMenu,
  editTrack,
  soundName,
  needsBounce,
  bounceTrack,
  barOf,
  hasDry,
  setMix,
  engineOn,
  bufferOf,
  jamFile,
  cacheAll,
  record
} from './jam.js';
import {
  paintLoop,
  trackInputOf,
  stripName,
  lateWhy,
  lateFix,
  recStrips,
  paintHead,
  seek,
  applyMix,
  setTrackInput,
  nowPos,
  engHas,
  eng,
  engineSync,
  engError,
  loopChanged,
  paintPunch,
  paintTransport,
  jamClock
} from './jam-play.js';
import { dragGrip } from './jam-export.js';
import { openMenu, contextMenu, trackItems } from './menu.js';
import { paintPins, addNote } from './jam-notes.js';

// Track colors: a track's own `color` (0–11) when it has one, else its maker's name color
const JAM_COLORS = ['#ff7b7b', '#ff9f43', '#f5c542', '#a3e635', '#4ade80', '#2dd4bf', '#38bdf8', '#7fa7ff', '#b69bff', '#d68cff', '#ff7eb6', '#c7ccd4'];
const trackColor = (t) => JAM_COLORS[t.color] ?? colorOf(t.by);
const darker = (hex, t) =>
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
    jam.seenClips = new Set(s.tracks.flatMap((t) => t.clips.map((c) => c.id)));
  } // what the song opened with doesn't land
  const rows = s.tracks.map((t, i) => {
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
        t.clips.map((c) => jam.folds.has(c.id)),
        t.sound && [jam.bounceState.get(`${s.id} ${t.id}`), canBounce(), t.clips.map((c) => jam.staleBy.get(c.id))],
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
  for (const id of jam.rows.keys()) if (!s.tracks.some((t) => t.id === id)) jam.rows.delete(id);
  if (!rows.length) rows.push((jam.emptyCard ??= emptyCard()));
  if (rows.some((r, i) => $('jam-rows').children[i] !== r) || $('jam-rows').children.length !== rows.length) {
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
      .forEach((b) => waveSeen.observe(b));
  }
  paintSel();
  paintView();
  paintHead();
  paintMove();
  paintPins(); // song notes' flags and bands (jam-notes.js)
  paintTransfers();
  if (!jam.meter && $('jam-rows').querySelector('.jam-in')) jam.meter = setInterval(inMeter, 50);
}
// The input meters of the tracks' Inputs and the input menus (inMeterBox), 20 a second while one shows: the strip's post-fader
// peak, from pf-host's levels or the browser part's analyser (rtc.js level()). A browser strip is opened only by the whole
// mix (an open song alone holds only Low latency strips): 'arm' holds it while one shows, so its input shows before a take.
function inMeter() {
  const ms = $('jam-dialog').open ? [...$('jam-dialog').querySelectorAll('.jam-in')].filter((m) => m.checkVisibility()) : []; // the rows', an open input menu's
  const web = ms.some((m) => m.input.type !== 'guitar' && m.input.jamTrack === undefined); // a track's own meter (Mix) is pf-host's
  if (web !== rtc.holds.has('arm')) web ? rtc.hold('arm').catch((e) => jamStatus(`Your input didn't open: ${e.message}`)) : rtc.release('arm');
  if (!ms.length) {
    clearInterval(jam.meter);
    jam.meter = 0;
    return;
  }
  if (jview().document.hidden) return; // nobody sees it (the tray, minimized)
  const now = performance.now();
  for (const m of ms) {
    const db = rtc.part(m.input)?.level().peak ?? -100,
      v = Math.min(1, Math.max(0, (db + 60) / (60 + (m.max ?? 0)))); // −60…0 dBFS (a console strip's: to its fader's top, as the mixer's)
    m.shown = Math.max(v, (m.shown ?? 0) - Math.min(100, now - (m.at ?? now)) * 0.0015); // fast attack, slow fall (as the mixer's)
    m.at = now;
    if (v >= (m.hold ?? 0) || now - m.holdAt > 1000) Object.assign(m, { hold: v, holdAt: now }); // peak hold, 1 s
    if (db >= -0.1) m.clipAt = now;
    if (v > 0 || !m.heard) m.heard = now;
    paintMeter(m, 'drawn', m.shown, (x) => m.style.setProperty('--lv', x));
    paintMeter(m, 'peakShown', m.hold, (x) => m.style.setProperty('--pk', x));
    m.classList.toggle('clip', now - (m.clipAt ?? -1e9) < 2000); // the lamp holds 2 s
    m.classList.toggle('quiet', now - m.heard > 3000); // armed but silent 3 s: No signal (a wrong input, its fader down)
  }
}
// A strip's input meter (desktop: a track's Input chip, the input menus): its color on the edge; green, amber and red
// segments, the peak hold, the clip lamp; its name, or No signal
function inMeterBox(i) {
  const name = stripName(i);
  const box = el(
    'div',
    { className: 'jam-in', title: `${name} records onto this track (its level after the fader)` },
    el('div', { className: 'jam-in-meter', ariaHidden: 'true' }, el('i'), el('b'), el('u')),
    el('span', { className: 'jam-in-lamp', ariaHidden: 'true' }),
    el('span', { className: 'jam-route', textContent: `← ${name}` }),
    el('span', { className: 'jam-in-none', textContent: 'No signal', title: `Nothing from ${name} for 3 s: check its input and fader in the Mixer` })
  );
  if (STRIP_COLORS[i.color]) box.style.setProperty('--rc', STRIP_COLORS[i.color]);
  return Object.assign(box, { input: i });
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
// The ruler: one canvas as wide as the view (sticky over the lanes), redrawn on scroll, zoom and tempo: bar lines, numbers
// where they fit, beat ticks. The cycle brace is a node over it.
function paintRuler() {
  const box = $('jam-tracks'),
    cv = $('jam-ruler-canvas'),
    dpr = jview().devicePixelRatio || 1;
  const w = Math.max(1, box.clientWidth - headW()),
    h = cv.offsetHeight || 36;
  cv.style.left = `${headW()}px`;
  cv.style.width = `${w}px`;
  if (cv.width !== Math.round(w * dpr) || cv.height !== Math.round(h * dpr)) Object.assign(cv, { width: Math.round(w * dpr), height: Math.round(h * dpr) });
  const g = cv.getContext('2d'),
    x0 = box.scrollLeft,
    b = px(bar()),
    bt = px(beat()),
    beats = jam.song?.beats ?? 4;
  const css = getComputedStyle(cv),
    ink = css.getPropertyValue('--text').trim(),
    num = css.getPropertyValue('--text-2').trim(); // the theme's
  const every = [1, 2, 4, 8, 16, 32, 64].find((n) => n * b >= 44) ?? 128; // bar numbers that fit
  g.setTransform(dpr, 0, 0, dpr, 0, 0);
  g.clearRect(0, 0, w, h);
  g.font = '600 11px ui-monospace, "SF Mono", Consolas, monospace';
  for (let i = Math.max(0, Math.floor(x0 / b)); i * b < x0 + w; i++) {
    const x = Math.round(i * b - x0),
      big = i % every === 0;
    g.fillStyle = ink;
    g.globalAlpha = big ? 0.4 : 0.18;
    g.fillRect(x, big ? 17 : 25, 1, h);
    g.globalAlpha = 0.14;
    if (bt >= 8) for (let k = 1; k < beats; k++) g.fillRect(Math.round(i * b + k * bt - x0), h - 5, 1, 5);
    g.globalAlpha = 1;
    if (big) {
      g.fillStyle = num;
      g.fillText(String(i + 1), x + 4, 29);
    }
  }
}
// Markers (rules.js 'marker', for everyone): a flag each under the bar numbers, at a whole beat (--x in seconds, so zoom
// moves none). A click jumps there and opens its popover (name, Share in chat, Delete); a drag moves it by whole beats.
const barOfBeat = (at) => Math.floor(at / (jam.song?.beats ?? 4)) + 1;
const markerEdit = (change) => send({ t: 'jam', do: 'marker', song: jam.song.id, ...change });
function paintMarkers() {
  const ro = !canEdit(),
    key = JSON.stringify([jam.song?.markers, jam.song?.bpm, jam.song?.beats, ro]),
    box = $('jam-markers');
  if (box.key === key) return; // renderSong runs on every roster: a rebuild would drop a marker's focus
  box.key = key;
  const focus = jview().document.activeElement?.dataset?.m;
  box.replaceChildren(
    ...(jam.song?.markers ?? []).map((m) => {
      const b = el('button', { type: 'button', className: 'jam-marker', textContent: m.name, title: `${m.name}, bar ${barOfBeat(m.at)}` });
      b.setAttribute('aria-label', `Marker ${m.name}, bar ${barOfBeat(m.at)}`);
      b.dataset.m = m.id;
      b.style.setProperty('--x', (m.at * beat()) / RATE);
      b.onpointerdown = (e) => markerDrag(e, b, m, ro);
      b.onclick = () => {
        if (b.dragged) b.dragged = false;
        else openMarker(b, m);
      }; // a drag's own click opens nothing
      b.oncontextmenu = (e) => {
        e.preventDefault();
        openMarker(b, m);
      };
      b.onkeydown = (e) => {
        if (ro || (e.key !== 'Delete' && e.key !== 'Backspace')) return;
        e.preventDefault();
        e.stopPropagation(); // not the selected takes
        markerEdit({ marker: m.id, del: true });
      };
      return b;
    })
  );
  if (focus) box.querySelector(`[data-m="${focus}"]`)?.focus();
}
function markerDrag(e, b, m, ro) {
  e.stopPropagation(); // not the ruler's seek or cycle brace
  b.dragged = false;
  if (ro || e.button !== 0 || jam.rec) return;
  const x0 = e.clientX;
  let at = m.at;
  try {
    b.setPointerCapture(e.pointerId);
  } catch {}
  b.onpointermove = (ev) => {
    if (!b.dragged && Math.abs(ev.clientX - x0) < 3) return;
    b.dragged = true;
    at = Math.max(0, m.at + Math.round((ev.clientX - x0) / px(beat())));
    b.style.setProperty('--x', (at * beat()) / RATE);
  };
  b.onpointerup = b.onpointercancel = (ev) => {
    b.onpointermove = b.onpointerup = b.onpointercancel = null;
    if (ev.type === 'pointercancel') b.dragged = false;
    if (b.dragged && at !== m.at) markerEdit({ marker: m.id, at });
    else b.style.setProperty('--x', (m.at * beat()) / RATE);
  };
}
// a new marker at a beat; named in its popover
const addMarker = (at) => markerEdit({ at: Math.max(0, at), name: `Marker ${(jam.song.markers?.length ?? 0) + 1}` });
$('jam-markers').ondblclick = (e) => {
  if (e.target !== e.currentTarget || !canEdit() || !jam.song) return;
  addMarker(Math.round((e.clientX - e.currentTarget.getBoundingClientRect().left) / px(beat())));
};
const markPop = el('div', { className: 'jam-menu jam-mark-pop', role: 'dialog' });
markPop.popover = 'auto';
markPop.setAttribute('aria-label', 'Marker');
$('jam-dialog').append(markPop);
function openMarker(b, m) {
  if (!jam.rec) seek(m.at * beat());
  const ro = !canEdit(),
    name = el('input', { value: m.name, maxLength: 24, readOnly: ro, autocomplete: 'off' });
  name.setAttribute('aria-label', 'Marker name');
  name.onchange = () => name.value.trim() && name.value !== m.name && markerEdit({ marker: m.id, name: name.value });
  name.onkeydown = (e) => {
    if (e.key === 'Escape') name.onchange = null;
    if (e.key === 'Enter') {
      name.onchange();
      name.onchange = null;
      markPop.hidePopover();
      b.focus();
    }
  };
  const item = (text, act) =>
    el('button', {
      type: 'button',
      textContent: text,
      onclick: () => {
        markPop.hidePopover();
        b.focus();
        act();
      }
    });
  markPop.replaceChildren(
    el('label', {}, el('span', { textContent: `Bar ${barOfBeat(m.at)}` }), name),
    item('Share in chat', () => shareSpot(barOfBeat(m.at), m.name)),
    ...(ro ? [] : [item('Delete marker', () => markerEdit({ marker: m.id, del: true }))])
  );
  if (!markPop.matches(':popover-open')) markPop.showPopover();
  const at = b.getBoundingClientRect();
  markPop.style.left = `${Math.max(8, Math.min(at.left, jview().innerWidth - markPop.offsetWidth - 8))}px`;
  markPop.style.top = `${Math.min(at.bottom + 4, jview().innerHeight - markPop.offsetHeight - 8)}px`;
  (ro ? markPop.querySelector('button') : name).focus();
}
// Who records on a track: your own take ('You'), someone else's lock (their name), or '' (open)
const recOn = (id) => (myLock()?.rec === jam.openId && myLock().recTracks?.includes(id) ? 'You' : (heldBy(id)?.name ?? ''));
// The banner: a line per recorder (who, where, and what waits for their take: rules.js jamChange); the rest stays open
function paintLock() {
  const names = (ids) => ids.map((id) => `“${jam.song?.tracks.find((t) => t.id === id)?.name ?? 'a track'}”`).join(' and ');
  $('jam-lock').textContent = recorders()
    .map((m) => {
      if (m.id === state.me)
        return `You are recording${state.muted ? ': muted in voice while recording' : state.voice === `jam:${jam.openId}` ? ': the jam voice hears it live' : ''}. ${m.recTracks?.length ? `${names(m.recTracks)}, the` : 'The'} tempo and the meter wait for your take; the rest stays open.`;
      if (m.rec !== jam.openId) return `${m.name} is recording in “${jam.list.find((x) => x.id === m.rec)?.name ?? 'another song'}”.`;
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
  const b = (text, cls, act) => el('button', { type: 'button', className: cls, textContent: text, onclick: act });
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
        b('+ Track', 'jam-pill', (e) => addTrackMenu(e.currentTarget)),
        { ariaHasPopup: 'menu' }
      )
    )
  );
}
const panText = (p) => (Math.abs(p) < 0.01 ? 'Centre' : `${Math.round(Math.abs(p) * 100)}% ${p < 0 ? 'left' : 'right'}`);
function toggle(cls, text, title, label, pressed, onclick, disabled) {
  const b = el('button', { type: 'button', className: `jam-tog ${cls}`, textContent: text, title, disabled });
  b.setAttribute('aria-pressed', !!pressed);
  b.setAttribute('aria-label', label);
  b.onclick = onclick;
  return b;
}
// A track's header: color chip, name (× on hover; who made it after it unless the name says so) the whole row, then M S R and the volume,
// then pan and mono on hover/focus (or the input R routes here).
// rec: who records on it ('You' or a name: REC on the header; its takes, R and × wait; its mix and name don't)
function trackRow(t, i, ro, rec) {
  const held = ro || !!rec,
    con = $('jam-dialog').classList.contains('console'); // Mix's console (#738): the track as the mixer's strip (mixer.js renderMixer's markup, style.css's .strip)
  const color = trackColor(t),
    name = t.name;
  const label = el('input', { className: 'jam-label', value: name, maxLength: 40, readOnly: ro, autocomplete: 'off' });
  label.setAttribute('aria-label', `Name of track ${i + 1}`);
  label.onchange = () => editTrack(t, { name: label.value });
  // its volume in dB, the same scale as the mixer's (fader.js: −∞ to +6, the track's gain 0 to 2): Jam's head a compact
  // fader in the track's colour, the console's a strip with its dB under it; live as it moves, one edit once let go
  const vol = uiFader({
    kind: con ? 'strip' : 'compact',
    label: `Volume of ${name}`,
    value: gainDb(t.gain, 6),
    max: 6,
    disabled: ro,
    oninput: (db) => {
      t.gain = fromDb(db);
      applyMix();
    },
    onchange: () => editTrack(t, { gain: t.gain })
  });
  if (!con) vol.input.classList.add('jam-vol');
  const readout = vol.pill;
  const panV = con && el('output', { className: 'pan-value', value: panShort(Math.round(t.pan * 100)), ariaHidden: 'true' }); // the console's: under its dial
  const pan = knob(
    con ? 'strip-pan' : 'jam-pan',
    -100,
    100,
    Math.round(t.pan * 100),
    `Pan of ${name}`,
    (v) => panText(v / 100),
    (v) => {
      t.pan = v / 100;
      if (panV) panV.value = panShort(v);
      applyMix();
    },
    (v) => editTrack(t, { pan: v / 100 }),
    ro
  );
  pan.title = 'Pan (for everyone)';
  const ctl = el(
    'div',
    { className: 'jam-ctl' },
    toggle('m', 'M', ro && t.mute ? 'Muted for everyone by the song' : 'Mute (for everyone)', `Mute ${name}`, t.mute, () => editTrack(t, { mute: !t.mute }), ro),
    toggle('s', 'S', 'Solo (only for you)', `Solo ${name}`, jam.solo.has(t.id), () => {
      jam.solo.has(t.id) ? jam.solo.delete(t.id) : jam.solo.add(t.id);
      applyMix();
      renderSong();
    })
  );
  const here = desktop && !t.sound && trackInputOf(t), // its Input, and armed (its R)
    armed = !!here && jam.armed.has(t.id);
  let io = null;
  if (desktop && !t.sound) {
    // an instrument track records no audio. R arms its Input; with none, it asks for one (just one strip: that one)
    const late = armed && lateWhy(here); // armed without Low latency: an amber ! on its R, its popover the warning and its fix (#645)
    const r = toggle(
      'r',
      'R',
      here ? `Record ${stripName(here)} onto this track` : 'Pick an input and record onto this track',
      `Record onto ${name}`,
      armed,
      () => {
        const all = recStrips();
        if (here || all.length === 1) setTrackInput(t, here || all[0], !armed);
        else inputMenu(io.querySelector('.jam-route'), here, (i) => i && setTrackInput(t, i, true));
      },
      (held && !armed) || !recStrips().length || !!jam.rec
    ); // mid-take the arms stay as they were
    if (late) {
      const bang = el('button', { type: 'button', className: 'jam-late', textContent: '!', title: late });
      bang.setAttribute('aria-label', `Timing warning for ${name}`);
      bang.setAttribute('aria-haspopup', 'menu');
      bang.onclick = () => openMenu(bang, [el('p', { className: 'jam-late-why', textContent: late }), lateFix(here)]);
      ctl.append(el('span', { className: 'jam-rwrap' }, r, bang));
    } else ctl.append(r);
  }
  const title = el('div', { className: 'jam-title' }, ro ? el('span', { className: 'jam-chip' }) : chipButton(t, name), label);
  if (!ro && jam.song.tracks.length > 1) {
    // its place, for everyone: dragged by the grip, ↑ ↓ on it (the console's: ← →), or its menu
    const [back, on] = con ? ['Left', 'Right'] : ['Up', 'Down'];
    const grip = el('button', { type: 'button', className: 'jam-grip', title: `Drag to move this track (for everyone). ${con ? '← or →' : '↑ or ↓'} moves it too.` }, iconOf('grip-vertical'));
    grip.setAttribute('aria-label', `Move ${name}`);
    grip.setAttribute('aria-haspopup', 'menu');
    grip.setAttribute('aria-keyshortcuts', `Arrow${back} Arrow${on}`);
    grip.dataset.f = `grip-${t.id}`; // the focus stays on it when its row is made again
    const at = () => jam.song.tracks.findIndex((x) => x.id === t.id); // its place now (a friend may have moved it since)
    grip.onclick = () => {
      if (grip.moved) return; // a drop, not a click (dragOrder)
      const k = at();
      openMenu(grip, [
        ...(k > 0 ? [{ text: `Move ${back.toLowerCase()}`, icon: 'arrow-up', hint: con ? '←' : '↑', act: () => moveTrack(t, at() - 1) }] : []),
        ...(k < jam.song.tracks.length - 1 ? [{ text: `Move ${on.toLowerCase()}`, icon: 'arrow-down', hint: con ? '→' : '↓', act: () => moveTrack(t, at() + 1) }] : [])
      ]);
    };
    grip.onkeydown = (e) => {
      const d = { [`Arrow${back}`]: -1, [`Arrow${on}`]: 1 }[e.key];
      if (d) {
        e.preventDefault();
        if (!e.repeat) moveTrack(t, at() + d);
      }
    }; // held: one edit, not 30 a second
    grip.onpointerdown = (e) =>
      dragOrder(e, grip, {
        items: () => [...$('jam-rows').children].filter((x) => x.dataset.id),
        isIt: (x) => x.dataset.id === String(t.id),
        scroller: $('jam-tracks'),
        x: con, // the console's strips: sideways (#722's edge scroll)
        lift: (row) => (con ? row : row.firstChild), // its head lifts, not the whole timeline's width
        drop: (to) => moveTrack(t, to)
      });
    title.prepend(grip);
  }
  if (t.by) {
    // who made it (and its instrument sound): the name's tooltip, and after it unless a default name ("alice's track") already says
    label.title = `Made by ${t.by}`;
    const who = t.sound ? `${soundName(t.sound)} · ${t.by}` : t.by;
    if (!con && (t.sound || !name.includes(t.by))) title.append(el('span', { className: 'jam-who', textContent: who, title: label.title }));
  }
  title.append(el('span', { className: 'jam-busy', role: 'img', hidden: true })); // its regions moving (#643): paintTransfers
  if (rec) title.append(el('span', { className: 'jam-rec-dot', textContent: 'REC', title: `${rec} ${rec === 'You' ? 'are' : 'is'} recording on this track` }));
  const bouncing = t.sound && jam.bounceState.get(`${jam.song.id} ${t.id}`); // jam.js bounces: 'busy', or why the last one failed
  if (bouncing === 'busy')
    title.append(el('span', { className: 'jam-bounce', textContent: 'Bouncing…', title: 'Bouncing: rendering its MIDI to audio and uploading it' })); // the header's ring (#643), its word for screen readers
  else if (bouncing && t.clips.some(needsBounce)) {
    // Retry: the reason in its name and tooltip (bounced since by someone else: gone)
    const retry = el('button', { type: 'button', className: 'jam-bounce failed', textContent: 'Retry bounce', title: `Bounce failed: ${bouncing}`, onclick: () => bounceTrack(t) });
    retry.setAttribute('aria-label', `Bounce failed: ${bouncing.replace(/\.$/, '')}. Bounce ${name} again`);
    title.append(retry);
  }
  if (desktop && t.clips.every(mine)) {
    const del = el('button', { type: 'button', className: 'jam-del', title: 'Delete this track', disabled: held }, iconOf('x'));
    del.setAttribute('aria-label', `Delete ${name}`);
    del.onclick = () => ask(`Delete “${name}”${t.clips.length ? ' and its takes' : ''} for everyone?`, 'Delete', () => send({ t: 'jam', do: 'deltrack', song: jam.song.id, track: t.id }));
    title.append(del);
  }
  // ⋯: the track's menu, as a right-click on its head (menu.js trackItems, then row.more below)
  const dots = el('button', { type: 'button', className: 'jam-dots', title: 'More: height, and what a short track hides (or right-click)' }, iconOf('ellipsis'));
  dots.setAttribute('aria-label', `More for ${name}`);
  dots.setAttribute('aria-haspopup', 'menu');
  dots.onclick = () => openMenu(dots, trackItems(row));
  if (!con) title.append(dots); // a console strip has its own ⋯ (.jam-more)
  const eqBtn = toggle('eq', 'EQ', 'EQ (for everyone)', `EQ of ${name}`, eqOn(t.eq), () => openEq(eqBtn, t), ro);
  eqBtn.setAttribute('aria-haspopup', 'dialog');
  const more = el(
    'div',
    { className: 'jam-more' },
    eqBtn,
    toggle('st', t.stereo ? 'ST' : 'MO', 'Stereo or mono (for everyone)', `Mono ${name}`, !t.stereo, () => editTrack(t, { stereo: !t.stereo }), ro)
  );
  const rk = racking() && trackRack(t).jamPart; // Mix: its own strip in pf-host, its level after the inserts and fader
  if (con) {
    // the mixer's strip, top to bottom: cap and name, inserts + EQ ST, Input, meter + fader + pan, dB, M S R. A track with
    // no Input or R (an instrument's) keeps their places, so every strip's controls line up
    label.replaceWith(el('span', { className: 'strip-name', textContent: name, title: label.title ? `${name}\n${label.title}` : name })); // two lines, the rest on hover
    title.className = 'strip-head';
    const meter = el('div', { className: rk ? 'meter jam-in' : 'meter', ariaHidden: 'true' }, el('i'), el('b'), el('u')); // its level after the inserts and fader (inMeter)
    if (rk) Object.assign(meter, { input: trackRack(t), max: 6 });
    const body = el('div', { className: 'strip-body' }, meter, vol.node, el('div', { className: 'pan-zone' }, pan, panV));
    body.style.setProperty('--max', 6);
    if (!ctl.querySelector('.r')) ctl.append(el('span'));
    ctl.classList.add('lamps');
    const strip = el(
      'section',
      { className: `strip jam-strip${t.mute ? ' muted' : ''}${held ? ' held' : ''}`, ariaLabel: name },
      title,
      el('div', { className: 'strip-top' }, ...(racking() ? [insertColumn(t, name, slotsFor(t))] : []), more),
      desktop && !t.sound ? (io = trackInput(t, name, here, held && !armed)) : el('div', { className: 'jam-io' }),
      body,
      el('div', { className: 'readouts' }, readout),
      ctl
    );
    strip.dataset.id = t.id;
    strip.style.setProperty('--c', color);
    strip.style.setProperty('--strip-color', color);
    return strip;
  }
  const sub = el('div', { className: 'jam-sub' }, more);
  if (desktop && !t.sound)
    sub.append((io = trackInput(t, name, here, held && !armed, rk ? outMeterBox(t, name) : undefined))); // its Input (with its meter), and (Jam) its input's Rack
  else if (rk) sub.append(outMeterBox(t, name));
  const cell = el('div', { className: 'jam-head-cell' }, title, ctl, vol.node, pan, sub);
  if (racking()) cell.append(insertColumn(t, name, slotsFor(t)));
  const lane = el('div', { className: 'jam-lane' });
  for (const box of [cell, lane])
    box.append(
      Object.assign(el('div', { className: 'jam-hgrip', ariaHidden: 'true', title: "Drag to size this track; double-click: all tracks' height" }), {
        onpointerdown: (e) => sizeDrag(e, t),
        ondblclick: () => setTrackH(t, null)
      })
    ); // its bottom edge (the keyboard: ⋯ > Height)
  lane.onpointerdown = (e) => {
    if (e.target !== lane) return;
    jam.sel.clear();
    paintSel();
    seekAt(e, lane);
  }; // empty lane: deselect, move the playhead
  for (const c of t.clips) lane.append(clipBox(t, c, color, held, lane));
  const takes = Math.max(0, ...t.clips.filter((c) => c.lanes && jam.folds.has(c.id)).map((c) => c.lanes.length));
  if (takes) lane.style.setProperty('--takes', takes); // an open take folder: the row grows to show its lanes
  const row = el('div', { className: `jam-row${t.mute ? ' muted' : ''}${held ? ' held' : ''}` }, cell, lane);
  row.dataset.id = t.id;
  row.style.setProperty('--c', color);
  row.style.setProperty('--ink', inkOn(color));
  // its ⋯ and right-click's own: at S what its head hides (the pan, EQ, mono, Input, Rack), then the heights
  row.more = () => {
    const rack = io?.querySelector('.jam-rack');
    const hidden =
      row.dataset.h !== 'S' || jam.console
        ? []
        : [
            el(
              'label',
              { className: 'jam-edit-row' },
              el('span', { textContent: 'Pan' }),
              uiFader({
                label: `Pan of ${name}`,
                value: Math.round(t.pan * 100),
                min: -100,
                max: 100,
                step: 1,
                text: (v) => panText(v / 100),
                disabled: ro,
                oninput: (v) => ((t.pan = v / 100), applyMix()),
                onchange: (v) => editTrack(t, { pan: v / 100 })
              }).node
            ),
            ...(ro
              ? []
              : [
                  { text: 'EQ…', icon: 'sliders-vertical', act: () => openEq(dots, t) },
                  { text: 'Mono', icon: 'headphones', toggle: !t.stereo, act: () => editTrack(t, { stereo: !t.stereo }) }
                ]),
            ...(io && !io.querySelector('.jam-route').disabled
              ? [{ text: 'Input…', icon: 'mic', hint: here ? stripName(here) : 'None', act: () => inputMenu(dots, here, (i) => setTrackInput(t, i, jam.armed.has(t.id))) }]
              : []),
            ...(rack ? [{ text: 'Rack…', icon: 'columns-3', act: () => (Object.assign(rackPop, { label: dots.getAttribute('aria-label'), input: here }), rackPop.showPopover()) }] : []), // under ⋯, back to it
            '-'
          ];
    return [...hidden, heightItem(t)];
  };
  return row;
}
// The chip picks the track's color, for everyone: 12 swatches in the menu
const COLOR_NAMES = ['Red', 'Orange', 'Yellow', 'Lime', 'Green', 'Teal', 'Sky', 'Blue', 'Violet', 'Purple', 'Pink', 'Silver'];
function chipButton(t, name) {
  const b = el('button', { type: 'button', className: 'jam-chip', title: 'Track color (for everyone)' });
  b.setAttribute('aria-label', `Color of ${name}`);
  b.setAttribute('aria-haspopup', 'menu');
  b.onclick = () =>
    openMenu(
      b,
      JAM_COLORS.map((hex, k) => [COLOR_NAMES[k], () => editTrack(t, { color: k }), hex, k === t.color])
    );
  return b;
}
// A track to place `to` (0-based): the song's whole order, for everyone (rules.js 'order'); its clips, lanes, locks and
// routes go with its id. Not an undo step (track edits aren't: only regions'). The focus stays on its grip (by name)
function moveTrack(t, to) {
  const ids = jam.song.tracks.map((x) => x.id).filter((id) => id !== t.id);
  to = Math.max(0, Math.min(ids.length, to));
  if (jam.song.tracks[to]?.id === t.id) return;
  ids.splice(to, 0, t.id);
  doEdit({ kind: 'order', id: t.id, from: jam.song.tracks.indexOf(t), to }); // an undo step (#697)
  jamStatus(`“${t.name}” moved to place ${to + 1} of ${ids.length}.`);
}
// A region's ⋯ and right-click (#772 h): an icon on every row, its keys on the right, Delete in red; the trims only where
// they'd change it, Join only with a part split off it, right after it
const delTake = (t, c) => ask(`Delete this take by ${c.by} for everyone?`, 'Delete', () => send({ t: 'jam', do: 'delclip', song: jam.song.id, track: t.id, clip: c.id }));
function clipItems(t, c, box) {
  const at = Math.max(0, Math.round(nowPos())),
    b = partAfter(t, c);
  const trim = (edge) => {
    const p = trimmed(c, edge, at);
    return p.start !== c.start || p.length !== c.length ? () => doEdit(clipEdit(t, c, fitted(c, p))) : null;
  };
  return [
    { text: 'Move to the playhead', icon: 'magnet', act: () => moveClip(t, c, at) },
    ...(at > c.start && at < c.start + c.length ? [{ text: 'Split at the playhead', icon: 'scissors', key: 'S', act: () => splitAt(t, c, at) }] : []),
    ...(b ? [{ text: 'Join with the next part', icon: 'link', act: () => joinWith(t, c, b) }] : []),
    ...[
      { text: 'Trim start to the playhead', icon: 'brackets', act: trim('start') },
      { text: 'Trim end to the playhead', icon: 'brackets', act: trim('end') }
    ].filter((x) => x.act),
    ...(canBounce() && t.clips.some(needsBounce) ? [{ text: 'Bounce now', icon: 'file-audio', act: () => bounceTrack(t) }] : []), // the track's MIDI to audio here (jam.js)
    ...(desktop && mixFlips()?.includes(c.id) && jam.racks[`jam-${jam.song.id}-${t.id}`] && !jam.rec ? [{ text: 'Rebounce through the rack', icon: 'repeat', act: () => record({ t, c }) }] : []), // Dry through the track's rack into a new take (#480)
    '-',
    { text: 'Gain…', icon: 'volume-2', act: () => openEdit(box, t, c, 'gain') },
    { text: 'Fades…', icon: 'audio-lines', act: () => openEdit(box, t, c, 'fadeIn') },
    { text: 'Add note', icon: 'pin', key: 'N', act: () => addNote({ at: c.start, len: c.length, track: t.id, clip: c.id }) }, // jam-notes.js
    ...(mine(c) ? ['-', { text: 'Delete take', icon: 'trash-2', key: 'Del', danger: true, act: () => delTake(t, c) }] : [])
  ];
}
// A region (a clip): a slider (its place, by bar) holding its name strip and waveform; beside it, not inside, a loop take's
// take folder (takeFolder) and the tools (× and ⋯, shown on hover or focus). The wrapper moves as one, placed by CSS (--x, --w in s).
function clipBox(t, c, color, ro, lane) {
  const w = el('div', { className: 'jam-clipw' });
  if (!jam.seenClips.has(c.id)) {
    // a region lands (style.css): once, not when its row is made again,
    jam.seenClips.add(c.id); // and not a split's part (another region of the track plays its file)
    if (!c.blob || !t.clips.some((o) => o !== c && o.blob === c.blob)) w.classList.add('new');
  }
  w.style.setProperty('--w', c.length / RATE);
  const box = el('div', { className: 'jam-clip', tabIndex: 0, title: `Take by ${c.by}${ro ? '' : `: ${MOVED}, its edges to trim, its top corners to fade`}` });
  box.setAttribute('role', 'slider');
  box.dataset.f = `clip-${c.id}`;
  const gain = (c.gain ?? 1) === 1 ? '' : dbText(toDb(c.gain)),
    which = c.lanes && (c.comp ? 'Comp' : `Take ${c.lane + 1}`);
  // a MIDI region: its notes drawn (paintNotes); its bounce plays, or none yet, or an old one ("Out of date")
  const waits = c.stale && jam.staleBy.get(c.id); // whose change left it stale: their app bounces it
  const midi = c.notes && (waits ? `Waiting for ${waits}'s app to bounce` : c.blob ? (c.stale ? 'Out of date' : '') : 'Not bounced yet');
  box.setAttribute(
    'aria-label',
    `${c.notes ? `MIDI region by ${c.by}, ${notesHeard(c, jam.song.bpm).length / 4} notes` : `Take by ${c.by}`}, ${(c.length / RATE).toFixed(1)} s${which ? `, ${which.toLowerCase()} of ${c.lanes.length}` : ''}${gain && `, gain ${gain}`}${midi ? `, ${waits ? midi : midi.toLowerCase()}` : ''}`
  ); // not the name
  box.setAttribute('aria-valuemin', 1);
  box.setAttribute('aria-valuemax', Math.ceil((RATE * 3600) / bar()));
  if (ro) box.setAttribute('aria-readonly', 'true');
  else
    box.setAttribute(
      'aria-description',
      `Left and right arrows move it a beat (Shift: a bar, Alt: 10 ms); S splits it at the playhead${mine(c) ? '; Delete deletes it' : ''}; ${MOD}+Z undoes; the menu key for trims, gain, fades and more.`
    );
  const place = (start = c.start) => {
    w.style.setProperty('--x', start / RATE);
    box.setAttribute('aria-valuenow', barOf(start));
    box.setAttribute('aria-valuetext', `bar ${barOf(start)}`);
  };
  place();
  const canvas = el('canvas');
  if (c.notes) box.classList.add('midi');
  if (midi) box.classList.add('stale');
  box.append(
    el('span', { className: 'jam-clip-name', textContent: `${t.name}${which ? ` · ${which}` : ''}${gain && ` · ${gain}`}${midi ? ` · ${midi}` : ''}` }),
    canvas,
    el('span', { className: 'jam-fade in' }),
    el('span', { className: 'jam-fade out' })
  );
  box.wave = { c, canvas, color: darker(color, 0.62), label: box.getAttribute('aria-label') };
  fadeVars(box, c);
  w.append(box);
  if (c.lanes) takeFolder(w, t, c, color, ro);
  if (!c.notes) loadWave(w, box, c);
  draggable(box, w, t, c, ro, lane);
  editHandles(box, w, t, c); // drawn in the web app too, never shown there (body.web): its shots show them
  const flips = desktop && mixFlips();
  if (flips && hasDry(c)) {
    // Mix (#478): Dry plays its dry take (before the rack or noise suppression) for you alone, Wet the take everyone hears
    const on = flips.includes(c.id);
    const tip = on ? 'Dry: its dry take, before the rack or noise suppression. Only you hear it. Click for Wet' : 'Wet: as everyone hears it. Click for its dry take (only you hear Dry)';
    const flip = () => setMix(on ? flips.filter((id) => id !== c.id) : [...flips, c.id]);
    w.append(toggle('jam-dry', on ? 'Dry' : 'Wet', tip, `Dry take, the take by ${c.by} at bar ${barOf(c.start)}`, on, flip));
  }
  if (ro) return w;
  const del = () => delTake(t, c),
    items = () => clipItems(t, c, box);
  const tools = el('div', { className: 'jam-clip-tools' });
  if (mine(c)) {
    const x = el('button', { type: 'button', className: 'jam-tool', textContent: '×', title: 'Delete this take', onclick: del });
    x.setAttribute('aria-label', `Delete the take by ${c.by} at bar ${barOf(c.start)}`);
    tools.append(x);
  }
  const more = el('button', { type: 'button', className: 'jam-tool', textContent: '⋯', title: 'More' });
  more.setAttribute('aria-label', `More for the take by ${c.by} at bar ${barOf(c.start)}`);
  more.setAttribute('aria-haspopup', 'menu');
  more.onclick = () => openMenu(more, items());
  tools.append(dragGrip(t, c), more);
  w.append(tools);
  contextMenu(box, () => [box, items()]); // right-click, the menu key, Shift+F10 (menu.js)
  const arrow = (e) => (e.key === 'ArrowLeft' || e.key === 'ArrowRight') && !e.ctrlKey && !e.metaKey; // Ctrl/⌘ + arrows zoom
  box.onkeydown = (e) => {
    if (arrow(e)) {
      // moves here at once; sent once the keys rest
      e.preventDefault();
      if (jam.nudge?.c !== c) {
        commitNudge();
        jam.nudge = { c, t, from: c.start };
      }
      const step = e.shiftKey ? bar() : e.altKey ? RATE / 100 : beat();
      c.start = Math.max(0, Math.round(c.start + (e.key === 'ArrowLeft' ? -step : step)));
      place();
      paintWave(box);
      clearTimeout(jam.nudge.timer);
      jam.nudge.timer = setTimeout(commitNudge, 300);
    }
  };
  box.onkeyup = (e) => arrow(e) && commitNudge();
  return w;
}
const moveClip = (t, c, start, was = c) => start !== was.start && doEdit(clipEdit(t, c, { start }, was));
function commitNudge() {
  const n = jam.nudge;
  if (!n) return;
  clearTimeout(n.timer);
  jam.nudge = null;
  moveClip(n.t, n.c, n.c.start, { start: n.from });
}
// ---------- take folders (Logic's): ▸ on a loop take's name strip opens its passes as lanes under it (newest on top; open
// or closed is yours: jam.folds), each its waveform (from its own file for a take recorded over the clip), the comp lit. Desktop: a swipe across a lane plays
// that range from it (Quick Swipe Comping: `comp`, snapped like a move), a lane's header the whole take (`lane`, no comp);
// the keyboard: Enter on a lane, or Shift + ← → to mark from the playhead and then Enter. Both undo like any edit.
function takeFolder(w, t, c, color, ro) {
  const open = jam.folds.has(c.id),
    n = c.lanes.length,
    at = `at bar ${barOf(c.start)}`;
  const fold = el('button', {
    type: 'button',
    className: 'jam-fold',
    textContent: `${open ? '▾' : '▸'} ${n} takes`,
    title: open ? 'Close the take folder' : 'Open the take folder: pick or comp its takes'
  });
  fold.setAttribute('aria-expanded', open);
  fold.setAttribute('aria-label', `${n} takes of the take ${at}`);
  fold.dataset.f = `fold-${c.id}`;
  fold.onclick = () => {
    if (open) jam.folds.delete(c.id);
    else jam.folds.add(c.id);
    jam.foldOpened = !open && c.id;
    renderSong();
  };
  w.append(fold);
  w.classList.add('has-lanes');
  if (!open) return;
  const panel = el('div', { className: 'jam-takes', role: 'group' });
  if (jam.foldOpened === c.id) {
    jam.foldOpened = false;
    panel.classList.add('new');
  } // fades in when opened, not when its row is made again
  panel.setAttribute('aria-label', `Takes of the take ${at}`);
  for (let k = n - 1; k >= 0; k--) panel.append(takeLane(panel, t, c, k, color, ro));
  paintComp(panel, c, c.comp);
  panel.shown = JSON.stringify(c.comp ?? null);
  w.append(panel);
}
function takeLane(panel, t, c, k, color, ro) {
  const whole = k === c.lane && !c.comp,
    pieces = (c.comp ?? []).filter((s) => s.lane === k).length,
    l = c.lanes[k],
    by = l.by && l.by !== c.by ? ` by ${l.by}` : '';
  const lane = el('div', { className: 'jam-take', tabIndex: 0 });
  lane.setAttribute('role', 'button');
  lane.setAttribute('aria-pressed', whole);
  lane.setAttribute('aria-label', `Take ${k + 1} of ${c.lanes.length}${by}${whole ? ', playing' : pieces ? `, ${pieces} piece${pieces > 1 ? 's' : ''} of the comp` : ''}`);
  lane.dataset.lane = k;
  lane.dataset.f = `take-${c.id}-${k}`;
  const head = el('span', { className: 'jam-take-head', textContent: `Take ${k + 1}${by}`, title: ro ? '' : 'Play this whole take (for everyone)' });
  const canvas = el('canvas');
  lane.append(canvas, head);
  lane.wave = { c: { ...c, comp: [{ lane: k, from: 0 }], gain: 1, fadeIn: 0, fadeOut: 0 }, canvas, color: darker(color, 0.45) }; // drawn by paintWave: this pass under the region
  if (ro) {
    lane.setAttribute('aria-disabled', 'true');
    return lane;
  }
  const gone = canDelLane(c, k);
  lane.setAttribute('aria-description', `Enter plays this whole take; Shift + Left and Right arrows mark from the playhead, then Enter plays this take there${gone ? '; Delete deletes it' : ''}.`);
  head.onclick = () => pickTake(t, c, k);
  if (gone) lane.append(el('span', { className: 'jam-take-del', textContent: '×', title: 'Delete this take (for everyone)', onclick: () => delLane(t, c, k) }));
  lane.onpointerdown = (e) => swipeTake(e, panel, lane, t, c, k);
  lane.onkeydown = (e) => takeKey(e, panel, t, c, k);
  lane.onblur = () => {
    if (takeMark?.id === c.id && takeMark.k === k) {
      takeMark = null;
      compPreview(panel, c, c.comp);
    }
  };
  return lane;
}
const pickTake = (t, c, k) => (k !== c.lane || c.comp) && doEdit(clipEdit(t, c, { lane: k }));
// a take out of the folder (rules.js dellane): who recorded it (a retake's own by), or an admin; not the last one
const canDelLane = (c, k) => c.lanes.length > 1 && mine(c.lanes[k].by ? c.lanes[k] : c);
const delLane = (t, c, k) => ask(`Delete Take ${k + 1} of this folder for everyone?`, 'Delete', () => send({ t: 'jam', do: 'dellane', song: jam.song.id, track: t.id, clip: c.id, lane: k }));
const COMP_CAP = `A take's comp has ${COMP} pieces at most: swipe over whole pieces to join them.`;
function sendComp(t, c, comp) {
  // false: nothing changed
  if (JSON.stringify(comp) === JSON.stringify(c.comp ?? null)) return false;
  doEdit(clipEdit(t, c, { comp }));
  return true;
}
// the comp lit on each lane (none: the take's own lane, whole)
function paintComp(panel, c, comp) {
  const segs = comp?.length ? comp : [{ lane: c.lane, from: 0 }];
  for (const lane of panel.children) {
    lane.querySelectorAll('.jam-comp').forEach((x) => x.remove());
    segs.forEach((s, i) => {
      if (s.lane !== Number(lane.dataset.lane)) return;
      const x = el('span', { className: 'jam-comp' });
      x.style.setProperty('--a', s.from / RATE);
      x.style.setProperty('--b', (segs[i + 1]?.from ?? c.length) / RATE);
      lane.insertBefore(x, lane.querySelector('canvas')); // under the waveform
    });
  }
}
function compPreview(panel, c, comp) {
  // a swipe or a mark as it would play (comp: the room's again, to undo it)
  const key = JSON.stringify(comp ?? null);
  if (panel.shown === key) return; // a pointer move inside the same beat
  panel.shown = key;
  paintComp(panel, c, comp);
  const box = panel.parentNode.querySelector('.jam-clip');
  box.wave.c = { ...c, comp: comp ?? undefined };
  paintWave(box);
}
// A swipe across a lane: that range plays from it. Snap: whole beats; else 10 ms; Alt: free. One edit when it ends.
function swipeTake(e, panel, lane, t, c, k) {
  if (e.button !== 0 || !canEdit() || e.target.closest('.jam-take-head, .jam-take-del')) return; // the header and × are clicks (a capture would take them)
  try {
    lane.setPointerCapture(e.pointerId);
  } catch {}
  // timeline samples under the pointer, measured each time (the view may scroll under it while playing: followHead)
  const pos = (ev) => c.start + ((ev.clientX - lane.getBoundingClientRect().left) / jam.pps) * RATE,
    x0 = pos(e);
  let comp = c.comp ?? null,
    moved = false,
    over = false;
  lane.onpointermove = (ev) => {
    if (!moved && Math.abs(ev.clientX - e.clientX) < 3) return;
    moved = true;
    const next = swipeComp(c, k, x0, pos(ev), ev.altKey ? 1 : jam.snap ? beat() : RATE / 100);
    over = next === undefined;
    if (!over) compPreview(panel, c, (comp = next));
  };
  lane.onpointerup = lane.onpointercancel = (ev) => {
    lane.onpointermove = lane.onpointerup = lane.onpointercancel = null;
    if (over && ev.type === 'pointerup') jamStatus(COMP_CAP);
    if (!moved || over || ev.type !== 'pointerup' || !sendComp(t, c, comp)) compPreview(panel, c, c.comp); // sent: redrawn when the room answers
  };
}
let takeMark = null; // the keyboard's swipe: { id, k, from, to } in timeline samples, from the playhead
function takeKey(e, panel, t, c, k) {
  const m = takeMark?.id === c.id && takeMark.k === k ? takeMark : null;
  if (e.key === 'Enter' || e.key === ' ') {
    e.preventDefault();
    takeMark = null;
    if (!m) return pickTake(t, c, k);
    jamStatus('');
    const comp = swipeComp(c, k, m.from, m.to);
    if (comp === undefined) jamStatus(COMP_CAP);
    if (comp === undefined || !sendComp(t, c, comp)) compPreview(panel, c, c.comp);
  } else if (e.shiftKey && !e.ctrlKey && !e.metaKey && (e.key === 'ArrowLeft' || e.key === 'ArrowRight')) {
    e.preventDefault();
    const step = jam.snap && !e.altKey ? beat() : RATE / 100,
      from = m?.from ?? Math.round(nowPos() / step) * step;
    takeMark = { id: c.id, k, from, to: Math.max(0, (m?.to ?? from) + (e.key === 'ArrowRight' ? step : -step)) };
    const comp = swipeComp(c, k, takeMark.from, takeMark.to),
      bb = (x) => `${Math.floor(x / bar()) + 1}.${Math.floor((x % bar()) / beat()) + 1}`;
    jamStatus(comp === undefined ? COMP_CAP : `Bars ${bb(Math.min(from, takeMark.to))} to ${bb(Math.max(from, takeMark.to))}: Enter plays Take ${k + 1} there.`); // the screen reader hears it
    compPreview(panel, c, comp === undefined ? c.comp : comp);
  } else if ((e.key === 'Delete' || e.key === 'Backspace') && canDelLane(c, k)) {
    e.preventDefault();
    e.stopPropagation(); // not the selected regions
    delLane(t, c, k);
  } else if (e.key === 'Escape' && m) {
    // the mark goes (not the song)
    e.preventDefault();
    takeMark = null;
    jamStatus('');
    compPreview(panel, c, c.comp);
  }
}
// ---------- editing (desktop; anyone, like a move: rules.js jamChange): trim, fades, gain, split and join. A drag or a
// slider shows its change at once and sends one edit when it ends. Your own edits undo and redo (jam.undo/redo, per song,
// editStep in jam-pass.js), unless someone else changed that take since.
const MOD = MAC ? '⌘' : 'Ctrl';
const fadeVars = (box, c) => {
  box.style.setProperty('--fi', (c.fadeIn ?? 0) / RATE);
  box.style.setProperty('--fo', (c.fadeOut ?? 0) / RATE);
};
// a trim with the fades the room would shorten to fit it (rules.js fitFades), so undo puts them back too
function fitted(c, p) {
  const fi = Math.min(c.fadeIn ?? 0, p.length),
    fo = Math.min(c.fadeOut ?? 0, p.length - fi);
  return { ...p, ...(fi !== (c.fadeIn ?? 0) && { fadeIn: fi }), ...(fo !== (c.fadeOut ?? 0) && { fadeOut: fo }) };
}
function doEdit(e) {
  // a clip edit as sent (a nudge has moved the region here already); a split or join as the song is now
  const msg = e.kind === 'clip' ? { do: 'clip', track: e.track, clip: e.clip, ...e.after } : editStep(jam.song, e, 'redo');
  if (!msg || !canEdit() || recOn(msg.track)) return;
  jam.undo.push(e);
  if (jam.undo.length > 100) jam.undo.shift();
  jam.redo = [];
  sendStep(e, msg);
}
// one edit on its way: undo waits for the room's answer (the next step checks the song as it comes back)
function sendStep(e, msg) {
  jam.editWait = true;
  jam.remap = stepSent(e, msg) ?? jam.remap;
  send({ t: 'jam', song: jam.song.id, ...msg });
}
function undoRedo(dir) {
  if (jam.editWait) return; // a second Ctrl+Z before the first came back
  const [from, to] = dir === 'undo' ? [jam.undo, jam.redo] : [jam.redo, jam.undo],
    top = from.at(-1);
  const rec = top && recOn(top.track); // the room would refuse it: the step stays where it is, not lost to the refusal
  if (rec) return jamStatus(`${rec === 'You' ? 'You are' : `${rec} is`} recording on that track: ${dir} it after the take.`);
  const e = from.pop();
  if (!e) return jamStatus(`Nothing to ${dir}.`);
  const msg = editStep(jam.song, e, dir);
  if (!msg) return jamStatus(`That take was changed by someone else since: can't ${dir} it.`);
  to.push(e);
  jamStatus('');
  sendStep(e, msg);
}
// the room answered (a song, or a refusal: refused): a part a split brought back gets its new id in every entry
function editDone(refused) {
  jam.editWait = false;
  if (jam.remap && (refused || remapPart(jam.song, jam.remap, [jam.undo, jam.redo]))) jam.remap = null;
}
const splitAt = (t, c, at) => doEdit({ kind: 'split', track: t.id, clip: c.id, at, whole: { start: c.start, length: c.length } });
// a part split off this take, right after it (the same file, on the timeline and in the file) and at its gain: Join
// what join takes (rules.js): a split's other half; MIDI regions side by side whatever their bounces
const partAfter = (t, c) =>
  t.clips.find((b) => b !== c && b.start === c.start + c.length && (b.gain ?? 1) === (c.gain ?? 1) && (c.notes && b.notes ? true : b.blob === c.blob && b.in === c.in + c.length && sameLanes(b, c)));
const joinWith = (t, c, b) => doEdit({ kind: 'join', track: t.id, clip: c.id, at: b.start, whole: { start: c.start, length: c.length + b.length } });
// The handles on a region (shown on hover or selection; the keyboard has the ⋯ menu): its outer edges trim (snapping
// like a move: whole beats with Snap, Alt or Shift free), its top corners set the fades (drawn as a ramp over it)
function editHandles(box, w, t, c) {
  const look = (p) => {
    // the region as it would be
    const v = { ...c, ...p };
    w.style.setProperty('--x', v.start / RATE);
    w.style.setProperty('--w', v.length / RATE);
    fadeVars(box, v);
    box.wave.c = v;
    paintWave(box);
  };
  const snapped = (d, ev) => (!jam.snap || ev.altKey || ev.shiftKey ? d : Math.round(d / beat()) * beat());
  const fade = (k, d) => ({ [k]: Math.round(Math.max(0, Math.min(c.length - (c[k === 'fadeIn' ? 'fadeOut' : 'fadeIn'] ?? 0), (c[k] ?? 0) + d))) });
  for (const [cls, title, change] of /** @type {[string, string, (d: number, ev?: PointerEvent) => any][]} */ ([
    ['jam-trim l', 'Drag to trim the start', (d, ev) => fitted(c, trimmed(c, 'start', c.start + snapped(d, ev)))],
    ['jam-trim r', 'Drag to trim the end', (d, ev) => fitted(c, trimmed(c, 'end', c.start + c.length + snapped(d, ev)))],
    ['jam-fh in', 'Drag to fade in', (d) => fade('fadeIn', d)],
    ['jam-fh out', 'Drag to fade out', (d) => fade('fadeOut', -d)]
  ])) {
    const h = el('span', { className: `jam-h ${cls}`, title });
    h.setAttribute('aria-hidden', 'true');
    box.append(h);
    h.onpointerdown = (e) => {
      if (e.button !== 0 || !canEdit() || recOn(t.id)) return;
      e.stopPropagation(); // not a move
      if (!jam.sel.has(c.id)) select(c, false);
      try {
        h.setPointerCapture(e.pointerId);
      } catch {}
      const x0 = e.clientX,
        view = $('jam-tracks'),
        s0 = view.scrollLeft;
      let p = null;
      const go = (ev) => look((p = change(((ev.clientX - x0 + view.scrollLeft - s0) / jam.pps) * RATE, ev))); // the view scrolled under it counts too
      const edge = edgeHold(view, true, headW(), go); // near the view's edge it scrolls (drag.js)
      h.onpointermove = (ev) => {
        if (!p && Math.abs(ev.clientX - x0) < 3) return;
        edge.at(ev);
        go(ev);
      };
      h.onpointerup = h.onpointercancel = (ev) => {
        edge.stop();
        h.onpointermove = h.onpointerup = h.onpointercancel = null;
        const keys = p ? Object.keys(p).filter((k) => p[k] !== (c[k] ?? 0)) : [];
        if (ev.type === 'pointerup' && keys.length)
          doEdit(clipEdit(t, c, p)); // one edit: the row is redrawn when the room answers
        else look({});
      };
    };
  }
}
// A track's Input and Rack (desktop; Logic's track inspector, Pro Tools' I/O and inserts), under its volume: the Input, a
// chip (its strip's color, name and meter), opens the inputs that can record and picks the one recording onto the track
// (its R arms it); "No input" clears it. Mid-take inputs stay as the take started (pf-host can't re-arm a running take),
// so it's off; the Rack (a Low latency input's) works throughout, as pf-host takes rack changes during a take.
function trackInput(t, name, here, held, out) {
  const stop = !!jam.rec,
    none = !recStrips().length,
    ll = !!here && !!rtc.part(here)?.native; // a Low latency input (pf-host's)
  const chip = el(
    'button',
    { type: 'button', className: 'jam-route', disabled: stop || held || none },
    el('span', { className: 'jam-dot', ariaHidden: 'true' }),
    el('span', { className: 'jam-route-name', textContent: here ? stripName(here) : none ? 'No input: add one in the Mixer' : 'No input' }),
    ...(ll ? [el('span', { className: 'jam-ll', textContent: '⚡ LL', ariaHidden: 'true' })] : []), // #645: said in its name
    ...(here && !out ? [inMeterBox(here)] : []) // Mix: the track's own level, beside it
  );
  chip.setAttribute('aria-label', `Input of ${name}: ${here ? stripName(here) : 'none'}${ll ? ', Low latency' : ''}`);
  chip.setAttribute('aria-haspopup', 'menu');
  chip.title = stop ? 'Stop the take first' : here ? `${stripName(here)} records onto this track when its R is on` : 'Pick the input that records onto this track';
  if (STRIP_COLORS[here?.color]) chip.style.setProperty('--rc', STRIP_COLORS[here.color]);
  chip.onclick = () => inputMenu(chip, here, (i) => setTrackInput(t, i, jam.armed.has(t.id)));
  const box = el('div', { className: 'jam-io' }, ...(out ? [out] : []), chip);
  // Jam: the rack of the Low latency input recording onto it; Mix: the insert column's ⋯ opens the track's own (insertColumn)
  if (!racking() && here && rtc.part(here)?.native?.rack) box.append(rackButton(name, `${stripName(here)}'s rack: its input, amp and effects (the mixer's, here)`, () => here));
  return box;
}
// The inputs that can record, each with its color, live meter and ⚡ LL when Low latency (pf-host's, #645), and "No input"
// (none: off the + Track menu, whose rows are actions, not a choice): a track's Input, + Track's. pick(strip or null).
const inputItems = (cur, pick, none = true) => [
  ...recStrips().map((i) => ({
    text: stripName(i),
    act: () => pick(i),
    ...(none ? { check: i === cur } : { icon: 'mic' }),
    dot: STRIP_COLORS[i.color] ?? 'var(--line-2)',
    tail: Object.assign(inMeterBox(i), { title: '' }),
    hint: rtc.part(i)?.native ? '⚡ LL' : undefined
  })),
  ...(none ? [{ text: 'No input', act: () => pick(null), check: !cur }] : [])
];
function inputMenu(anchor, cur, pick) {
  openMenu(anchor, inputItems(cur, pick));
  jam.meter ||= setInterval(inMeter, 50); // its meters move while it's open
}
// The Rack's popover: the mixer strip's rack (native-strip.js rackBody, its effects dialog opening in the song's dialog),
// made again by every renderMixer (each rack change and pf-host event goes through it), keeping the keyboard where it was
const rackPop = el('div', { className: 'strip-pop jam-rack-pop', role: 'dialog' });
rackPop.popover = 'auto';
$('jam-dialog').append(rackPop);
rackPop.onbeforetoggle = (e) => {
  if (e.newState === 'open' && !paintRack(true)) e.preventDefault(); // its input removed, or its interface closed
};
const rackOpener = () => rackPop.label && $('jam-rows').querySelector(`[aria-label="${CSS.escape(rackPop.label)}"]`); // its Rack now (rows are made again)
rackPop.ontoggle = (e) => {
  const d = rackPop.ownerDocument;
  if (e.newState === 'open') {
    const at = (rackOpener() ?? rackPop).getBoundingClientRect();
    rackPop.style.left = `${Math.max(8, Math.min(at.left, jview().innerWidth - rackPop.offsetWidth - 8))}px`;
    rackPop.style.top = `${Math.max(8, Math.min(at.bottom + 4, jview().innerHeight - rackPop.offsetHeight - 8))}px`;
    if (!rackPop.contains(d.activeElement)) rackPop.querySelector('.pop-body button')?.focus();
  } else if (!d.activeElement || d.activeElement === d.body) rackOpener()?.focus(); // Escape: back on its Rack
};
// a header's Rack: the popover's own toggle (aria-expanded, and a click on it isn't a light dismiss); what it opens is
// set before it does (onbeforetoggle paints it), by its label, as rows are made again
function rackButton(name, title, input) {
  const b = el('button', { type: 'button', className: 'jam-tog jam-rack', textContent: 'Rack', title });
  b.setAttribute('aria-label', `Rack of ${name}`);
  b.popoverTargetElement = rackPop;
  b.onclick = () => rackPop.matches(':popover-open') || Object.assign(rackPop, { label: `Rack of ${name}`, input: input() });
  return b;
}
// an effect added or replaced from it: opening the effects dialog closed it (a modal hides popovers), so it opens again
$('fx-dialog').addEventListener('close', () => {
  const d = rackPop.ownerDocument;
  if (fx.home === $('jam-dialog') && !$('fx-dialog').open && (!d.activeElement || d.activeElement === d.body)) rackOpener()?.click();
});
// its head: the title, a chip counting the inserts, ×
const rackHead = (title, rack) => {
  const n = rack.pre.length + rack.post.length;
  return el(
    'div',
    { className: 'pop-head' },
    el('h3', { className: 'pop-title', textContent: title }),
    el('span', { className: 'ui-chip', textContent: n ? `${n} insert${n > 1 ? 's' : ''}` : 'No inserts' }),
    el('button', { type: 'button', className: 'pop-close', textContent: '×', ariaLabel: 'Close the rack', onclick: () => rackPop.hidePopover() })
  );
};
function paintRack(opening = false) {
  if (!opening && !rackPop.matches(':popover-open')) return false;
  if (rackPop.input?.jamTrack !== undefined) return paintTrackRack();
  const input = rackPop.input,
    n = rtc.inputs.indexOf(input) + 1,
    body = n && rackBody(input, n, $('jam-dialog'));
  if (!body) return (!opening && rackPop.hidePopover(), false); // removed, or its interface closed
  const focus = rackPop.contains(rackPop.ownerDocument.activeElement) && rackPop.ownerDocument.activeElement.getAttribute('aria-label');
  rackPop.setAttribute('aria-label', `Input ${n} rack`);
  rackPop.replaceChildren(rackHead(`${stripName(input)}: rack`, rtc.part(input).native.rack), body);
  if (focus) rackPop.querySelector(`[aria-label="${CSS.escape(focus)}"]`)?.focus();
  return true;
}
// A mix track's own rack (#479, #693; desktop, Mix): main's strip on the track, its rack (the track's inserts) saved by
// song and track. It plays the track's clips as recorded, a clip flipped to Dry its dry copy; empty, it passes them
// through. rackBody draws it through a stand-in input (rtc.part finds its part: jam.racks' entry), one per track so an
// open rack stays open across loads.
const trackInputs = new Map();
const racking = () => desktop && !!mixFlips() && engineOn(); // the track racks show: Mix, an interface open
function trackRack(t) {
  const key = `jam-${jam.song.id}-${t.id}`;
  if (!trackInputs.has(key)) trackInputs.set(key, { key, jamTrack: t.id });
  const input = trackInputs.get(key);
  input.jamPart = jam.racks[key] && { input, native: jam.racks[key], level: () => nativeState.levels?.[key] ?? { peak: -100, rms: -100 } };
  return input;
}
// Its level after the inserts and the fader (inMeter paints it, as an input's)
function outMeterBox(t, name) {
  const box = el(
    'div',
    { className: 'jam-in jam-out', title: `${name}: its level after its inserts and fader` },
    el('div', { className: 'jam-in-meter', ariaHidden: 'true' }, el('i'), el('b'), el('u')),
    el('span', { className: 'jam-in-lamp', ariaHidden: 'true' })
  );
  box.style.setProperty('--rc', 'var(--c)');
  return Object.assign(box, { input: trackRack(t) });
}
// The insert column (Mix): up to max slots (slotsFor: 3 at M; at S only a count chip), each its plug-in's name, a bypass
// dot and a colour (the amp's, the accent). A click opens its window (none: the rack), a drop moves the dragged one before
// it (on +: last); + adds after the amp, ⋯ (or +N, the slots not shown) opens the whole rack: the amp, Re-amp, moves by
// keyboard.
const FX_COLORS = Object.values(STRIP_COLORS);
const fxColor = (s) => FX_COLORS[[...s.uid].reduce((h, ch) => (h * 31 + ch.charCodeAt(0)) >>> 0, 0) % FX_COLORS.length];
let insDrag = null; // { input, s, side, k } of the slot being dragged
function insertColumn(t, name, max) {
  const input = trackRack(t),
    rack = input.jamPart?.native.rack,
    call = window.pingFloyd.native.call,
    oops = (e) => jamStatus(e.message);
  const box = el('div', { className: 'jam-ins', role: 'group', ariaLabel: `Inserts of ${name}` });
  // none: still loading (nothing said), an empty track (none needed), or the engine had no strip left for it
  if (!rack)
    return (
      box.append(
        el('span', {
          className: 'jam-ins-none',
          textContent: Object.keys(jam.racks).length && t.clips.length ? 'No room' : '',
          title: 'The low latency engine has no strip for this track: it plays as recorded'
        })
      ),
      box
    );
  const list = [...rack.pre.map((s, k) => ({ s, side: 'pre', k })), ...(rack.ampOn !== false ? [{ amp: true }] : []), ...rack.post.map((s, k) => ({ s, side: 'post', k }))];
  const drop = (side, index) => ({
    ondragover: (e) => insDrag && (e.preventDefault(), e.currentTarget.classList.add('drop')),
    ondragleave: (e) => e.currentTarget.classList.remove('drop'),
    ondrop: (e) => {
      e.preventDefault();
      const d = insDrag;
      insDrag = null;
      e.currentTarget.classList.remove('drop');
      if (d?.input !== input) return; // another track's insert: a move is within one rack
      const to = d.side === side && d.k < index ? index - 1 : index;
      if (d.side !== side || to !== d.k) rackDo(input, 'move', { slot: d.s.slot, side, index: to });
    }
  });
  if (!max) {
    // S: a count chip that opens the whole rack
    const n = list.length;
    box.append(
      Object.assign(
        rackButton(name, 'Its inserts: the whole rack', () => input),
        { className: 'jam-tog jam-ins-rack jam-ins-n', textContent: n ? `${n} insert${n > 1 ? 's' : ''}` : 'No inserts' }
      )
    );
    return box;
  }
  for (const { s, side, k, amp } of list.slice(0, max)) {
    const nm = amp ? (input.jamPart.native.missing ? 'TONE3000 (not installed)' : 'TONE3000') : s.name,
      on = amp || !s.bypass;
    const led = el('button', { type: 'button', className: 'slot-led', title: amp ? 'On: click for no amp' : on ? 'On: click to bypass' : 'Bypassed: click to turn on' });
    led.setAttribute('aria-label', `${nm} on, ${name}`);
    led.setAttribute('aria-pressed', String(on));
    led.onclick = () => (amp ? rackDo(input, 'amp', { on: false }) : rackDo(input, 'bypass', { slot: s.slot, on: !s.bypass }));
    const open = el('button', {
      type: 'button',
      className: 'slot-name',
      textContent: nm,
      title: amp || s.hasEditor ? `${nm}: open its window${amp ? '' : ' (drag to move)'}` : `${nm}: no window of its own (opens the rack)`
    });
    open.setAttribute('aria-label', `${nm}, ${on ? 'on' : 'bypassed'}: ${name}`);
    open.onclick = () => (amp || s.hasEditor ? call('editor', { key: input.key, ...(!amp && { slot: s.slot }), show: true }).catch(oops) : more.click());
    const slot = el('div', { className: `slot jam-slot${on ? '' : ' off'}` }, led, open);
    slot.style.setProperty('--fx', amp ? 'var(--accent)' : fxColor(s));
    if (!amp)
      Object.assign(slot, {
        draggable: true,
        ondragstart: (e) => {
          insDrag = { input, s, side, k };
          e.dataTransfer.setData('text/plain', String(s.slot));
        },
        ondragend: () => (insDrag = null),
        ...drop(side, k)
      });
    box.append(slot);
  }
  const add = el('button', {
    type: 'button',
    className: 'slot-add',
    textContent: '+',
    title: 'Add an effect',
    disabled: rack.post.length >= 6,
    onclick: () => openFx(input, 'post', null, $('jam-dialog')),
    ...drop('post', rack.post.length)
  });
  add.setAttribute('aria-label', `Add an effect to ${name}`);
  const more = Object.assign(
    rackButton(name, 'The whole rack: every insert, the amp, Re-amp', () => input),
    { className: 'slot-add jam-ins-rack', textContent: list.length > max ? `+${list.length - max}` : '⋯' }
  );
  box.append(el('div', { className: 'jam-ins-foot' }, add, more));
  return box;
}
function paintTrackRack() {
  const t = racking() && jam.song?.tracks.find((x) => x.id === rackPop.input.jamTrack),
    input = t && trackRack(t),
    rack = input?.jamPart?.native.rack;
  if (!rack) return (rackPop.matches(':popover-open') && rackPop.hidePopover(), false); // out of Mix, the track or the song gone, the interface closed, or no strip
  const name = t.name || 'the track';
  const focus = rackPop.contains(rackPop.ownerDocument.activeElement) && rackPop.ownerDocument.activeElement.getAttribute('aria-label');
  // Re-amp this track: all its takes with a dry copy here flipped to Dry (#478's flips), so the rack plays those; a
  // setting row (ui.js), its toggle on the right. Only for a track with one.
  const flips = mixFlips() ?? [],
    dryable = t.clips.filter(hasDry).map((c) => c.id),
    on = dryable.length > 0 && dryable.every((id) => flips.includes(id));
  const sw = uiToggle({ checked: on, ariaLabel: `Re-amp ${name}`, onchange: () => setMix(on ? flips.filter((id) => !dryable.includes(id)) : [...new Set([...flips, ...dryable])]) });
  const row = uiRow('Re-amp this track', on ? 'Its takes play their dry copies through this rack.' : 'Plays its takes as recorded.', sw);
  rackPop.setAttribute('aria-label', `${name} rack`);
  rackPop.replaceChildren(rackHead(`${name}: rack`, rack), ...(dryable.length ? [row] : []), rackBody(input, name, $('jam-dialog')));
  if (focus) rackPop.querySelector(`[aria-label="${CSS.escape(focus)}"]`)?.focus();
  return true;
}
// Every rack change and pf-host event goes through renderMixer: the open rack, and the heads' insert columns (Mix)
function paintRacks() {
  paintRack();
  if ($('jam-dialog').open && jam.song && Object.keys(jam.racks).length) renderSong();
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
// Gain… and Fades… (the ⋯ menu): sliders that change the region at once and send one edit once they rest (or close)
const editPop = el('div', { className: 'jam-menu jam-edit', role: 'dialog' });
editPop.popover = 'auto';
editPop.setAttribute('aria-label', 'Gain and fades');
$('jam-dialog').append(editPop);
let editFlush = null,
  editFor = null; // sends what the open sliders changed, if anything; the region they edit
editPop.ontoggle = (e) => {
  if (e.newState !== 'closed') return;
  editFlush?.();
  const d = jview().document; // Escape: the keyboard back on the region (a click elsewhere keeps its own focus)
  if (!d.activeElement || d.activeElement === d.body) $('jam-rows').querySelector(`[data-f="${editFor}"]`)?.focus();
};
function openEdit(anchor, t, c, first) {
  editFlush?.();
  editFor = `clip-${c.id}`;
  const v = { gain: c.gain ?? 1, fadeIn: c.fadeIn ?? 0, fadeOut: c.fadeOut ?? 0 },
    sent = { ...v };
  const boxOf = () => $('jam-rows').querySelector(`[data-f="${editFor}"]`);
  let timer = 0;
  const commit = (editFlush = () => {
    clearTimeout(timer);
    const change = Object.fromEntries(Object.entries(v).filter(([k, x]) => x !== sent[k]));
    if (!Object.keys(change).length || !jam.song?.tracks.find((x) => x.id === t.id)?.clips.some((x) => x.id === c.id)) return;
    doEdit(clipEdit(t, c, change, { ...sent }));
    Object.assign(sent, v);
  });
  const ms = (s) => `${Math.round((s / RATE) * 1000)} ms`;
  const slider = (key, label, min, max, step, value, text, set) => {
    const f = uiFader({
      label,
      value,
      min,
      max,
      step,
      text,
      oninput: (x) => {
        const y = set(x); // a fade stops where the other begins
        if (y !== x) f.set(y);
        const b = boxOf();
        if (b) {
          b.wave.c = { ...b.wave.c, ...v };
          fadeVars(b, v);
          paintWave(b);
        }
      },
      onchange: () => {
        clearTimeout(timer);
        timer = setTimeout(commit, 300);
      }
    });
    f.input.dataset.k = key;
    return el('label', { className: 'jam-edit-row' }, el('span', { textContent: label }), f.node);
  };
  editPop.replaceChildren(
    slider('gain', 'Gain', -60, 12, 0.5, Math.max(-60, Math.min(12, toDb(v.gain))), dbText, (db) => {
      v.gain = fromDb(db);
      return db;
    }),
    slider('fadeIn', 'Fade in', 0, c.length, 480, v.fadeIn, ms, (s) => (v.fadeIn = Math.min(s, c.length - v.fadeOut))),
    slider('fadeOut', 'Fade out', 0, c.length, 480, v.fadeOut, ms, (s) => (v.fadeOut = Math.min(s, c.length - v.fadeIn)))
  );
  if (!editPop.matches(':popover-open')) editPop.showPopover();
  const at = anchor.getBoundingClientRect();
  editPop.style.left = `${Math.max(8, Math.min(at.left, jview().innerWidth - editPop.offsetWidth - 8))}px`;
  editPop.style.top = `${Math.min(at.bottom + 4, jview().innerHeight - editPop.offsetHeight - 8)}px`;
  editPop.querySelector(`[data-k="${first}"]`)?.focus();
}
// A track's EQ (song data: everyone hears it, as its volume and pan): mixer.js eqControls in a popover, live through
// applyMix (pf-host's jam.mix on desktop), sent once let go. The track is looked up by id each time: a song update
// replaces its object while the popover is open.
const eqPop = el('div', { className: 'jam-menu jam-edit', role: 'dialog' });
eqPop.popover = 'auto';
$('jam-dialog').append(eqPop);
function openEq(anchor, t) {
  const cur = () => jam.song?.tracks.find((x) => x.id === t.id);
  eqPop.setAttribute('aria-label', `EQ of ${t.name}`);
  eqPop.replaceChildren(
    el(
      'div',
      { className: 'pop-body' },
      ...eqControls(
        `EQ of ${t.name}:`,
        () => cur()?.eq,
        (e) => {
          const c = cur();
          if (!c) return;
          c.eq = e;
          applyMix();
        },
        () => cur() && editTrack(t, { eq: cur().eq ?? eqOf({}) })
      )
    )
  );
  if (!eqPop.matches(':popover-open')) eqPop.showPopover();
  const at = anchor.getBoundingClientRect();
  eqPop.style.left = `${Math.max(8, Math.min(at.left, jview().innerWidth - eqPop.offsetWidth - 8))}px`;
  eqPop.style.top = `${Math.min(at.bottom + 4, jview().innerHeight - eqPop.offsetHeight - 8)}px`;
  eqPop.querySelector('select')?.focus();
}
// The selected regions, or the focused one when it isn't selected
function targets() {
  const f = jview().document.activeElement?.closest?.('.jam-clip')?.wave?.c,
    ids = f && !jam.sel.has(f.id) ? [f.id] : [...jam.sel];
  return (jam.song?.tracks ?? []).filter((t) => !recOn(t.id)).flatMap((t) => t.clips.filter((c) => ids.includes(c.id)).map((c) => [t, c])); // not on a track being recorded
}
// S splits at the playhead, M adds a marker there, Delete deletes (yours: asks), Ctrl/⌘ + Z undoes, Ctrl/⌘ + Shift + Z (Windows: Ctrl + Y too) redoes; not in text fields
$('jam-dialog').addEventListener('keydown', (e) => {
  if (!jam.song || !canEdit() || e.target.closest('input, select, textarea, #fx-dialog, .jam-rack-pop')) return;
  const k = e.key.toLowerCase(),
    mod = MAC ? e.metaKey : e.ctrlKey;
  if (mod && !e.altKey && (k === 'z' || (k === 'y' && !MAC))) {
    e.preventDefault();
    return undoRedo(k === 'y' || e.shiftKey ? 'redo' : 'undo');
  }
  if (e.ctrlKey || e.metaKey || e.altKey) return;
  if (k === 's') {
    if (e.repeat) return e.preventDefault(); // held down: one split
    const at = Math.round(nowPos()),
      all = targets().filter(([, c]) => at > c.start && at < c.start + c.length);
    if (!all.length) return;
    e.preventDefault();
    all.forEach(([t, c]) => splitAt(t, c, at));
  } else if (k === 'm') {
    // a marker at the playhead's nearest beat
    e.preventDefault();
    if (!e.repeat) addMarker(Math.round(nowPos() / beat()));
  } else if (k === 'delete' || k === 'backspace') {
    const all = targets(),
      own = all.filter(([, c]) => mine(c));
    if (!all.length) return;
    e.preventDefault();
    if (!own.length) return jamStatus('Only whoever recorded a take (or an admin) can delete it.');
    ask(own.length === 1 ? `Delete this take by ${own[0][1].by} for everyone?` : `Delete these ${own.length} takes for everyone?`, 'Delete', () =>
      own.forEach(([t, c]) => send({ t: 'jam', do: 'delclip', song: jam.song.id, track: t.id, clip: c.id }))
    );
  }
});

// Selection (yours only, not sent): a click selects a region, Shift, Ctrl or ⌘ adds or removes one; an empty lane or Escape clears it
function select(c, add) {
  if (!add) jam.sel.clear();
  if (add && jam.sel.has(c.id)) jam.sel.delete(c.id);
  else jam.sel.add(c.id);
  paintSel();
}
const paintSel = () =>
  $('jam-rows')
    .querySelectorAll('.jam-clip')
    .forEach((b) => b.classList.toggle('sel', jam.sel.has(b.wave.c.id)));
// openMenu: menu.js
// Waveforms are drawn only for regions in or near view (waveSeen), and a wide region only around the view: a canvas past
// ~4096 px gets stretched or dropped. A region's waveform is redrawn on zoom, a new track height, or when a scroll leaves
// the slice it has.
let waveSeen, sized; // made in the song's window (watchView)
const WAVES = '.jam-clip, .jam-take'; // a region, a take folder's lane
const paintWaves = () =>
  $('jam-rows')
    .querySelectorAll(WAVES)
    .forEach((b) => b.seen && paintWave(b));
// A region's canvas sized to what to draw: the whole region, or around the view when it's wide. -> { W, a, b, dpr } in
// CSS px (the region's width, the slice drawn), or null when nothing shows or the last drawing still covers what shows
// (same(box.drawn): its data is unchanged)
function fitCanvas(box, same) {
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
function paintWave(box) {
  if (box.wave.c.notes) return paintNotes(box);
  const { c, canvas, color } = box.wave,
    peaks = filesOf(c).map((f) => jam.peaks.get(f.blob)); // a take folder's files
  if (!peaks.some(Boolean)) {
    box.wave.waited = true;
    return;
  } // drawn once they decode: then it fades in (canvas.drawn)
  if (!box.isConnected) return;
  const fit = fitCanvas(box, (d) => d.peaks?.length === peaks.length && d.peaks.every((p, i) => p === peaks[i]));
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
function paintNotes(box) {
  const { c, canvas, color } = box.wave;
  if (!box.isConnected) return;
  const fit = fitCanvas(box, (d) => d.notes === c.notes && d.bpm === jam.song.bpm);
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
    x = (t) => (px(tickSamples(jam.song.bpm, t)) - a) * dpr;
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
function loadWave(w, box, c) {
  const files = filesOf(c).filter((f) => !jam.peaks.has(f.blob)); // a take folder's retakes have files of their own
  if (!files.length) return;
  Promise.all(files.map(bufferOf))
    .then(() => w.querySelectorAll(WAVES).forEach((b) => paintWave(b)))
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
const pctText = (p) => (p == null ? '' : `, ${Math.round(p * 100)}%`);
// a region still to draw (an audio one with no waveform yet): how far its files are (0–1; null: not known), else false
function loadOf(c) {
  if (c.notes) return false;
  const fs = filesOf(c);
  if (fs.some((f) => jam.peaks.has(f.blob))) return false;
  const known = fs.map((f) => jam.loading.get(f.blob)).filter((x) => x !== undefined);
  return known.length ? known.reduce((a, x) => a + x, 0) / known.length : null;
}
const mean = (ps) => (ps.some((p) => p != null) ? ps.reduce((a, p) => a + (p ?? 0), 0) / ps.length : null);
function paintTransfers() {
  const rows = $('jam-rows');
  if (!jam.song || !rows) return;
  const busy = new Map(), // track id -> { down: [p], up: [p] }
    loading = [];
  const at = (id) => busy.get(id) ?? busy.set(id, { down: [], up: [] }).get(id);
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
    loading.push({ box, c, p, name: jam.song.tracks.find((t) => String(t.id) === id)?.name ?? '' });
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
function takeSaved(blob) {
  $('jam-said').textContent = '';
  setTimeout(() => ($('jam-said').textContent = 'Your take is saved for everyone.'), 50); // a new line, said again
  const box = [...$('jam-rows').querySelectorAll('.jam-clip')].find((b) => b.wave && filesOf(b.wave.c).some((f) => f.blob === blob));
  if (!box) return;
  const tick = el('span', { className: 'jam-saved', ariaHidden: 'true' }, iconOf('check'));
  box.append(tick);
  setTimeout(() => tick.remove(), 1500);
}
function seekAt(e, lane) {
  if (jam.rec) return;
  seek(Math.max(0, Math.round(((e.clientX - lane.getBoundingClientRect().left) / jam.pps) * RATE)));
}
// A region: a click selects it (read-only: moves the playhead), a drag moves its start for everyone. Snapping moves it by
// whole beats, so a take keeps its own timing (Shift or ⌘/Ctrl: free). While dragging (#697) a tag says where it lands
// (bar.beat and time), the beat line it snaps to lights up, another track's lane under the pointer takes it there (of
// its kind: audio or instrument), and Alt leaves the original and drops a copy.
const MOVED = 'drag to move (snaps to beats; Shift or ⌘/Ctrl: free; Alt: a copy; onto another track to move it there)';
function draggable(box, w, t, c, ro, lane) {
  box.onpointerdown = (e) => {
    if (e.button !== 0) return;
    const add = e.shiftKey || e.ctrlKey || e.metaKey;
    if (!ro && !add && !jam.sel.has(c.id)) select(c, false);
    try {
      box.setPointerCapture(e.pointerId);
    } catch {}
    const x0 = e.clientX,
      view = $('jam-tracks'),
      s0 = view.scrollLeft,
      doc = jview().document;
    let moved = false,
      start = c.start,
      onto = null,
      copy = false;
    const tag = el('span', { className: 'jam-drag-tag', ariaHidden: 'true' }),
      line = el('span', { className: 'jam-snap-line', ariaHidden: 'true' });
    const place = (ev) => {
      const dx = ((ev.clientX - x0 + view.scrollLeft - s0) / jam.pps) * RATE; // the view scrolled under it counts too
      const free = !jam.snap || ev.shiftKey || ev.ctrlKey || ev.metaKey;
      start = Math.max(0, Math.round(c.start + (free ? dx : Math.round(dx / beat()) * beat())));
      copy = ev.altKey;
      // the lane under the pointer: another track's of the same kind, not being recorded on
      const row = doc.elementFromPoint(ev.clientX, ev.clientY)?.closest('#jam-rows > .jam-row[data-id]'),
        to = row && jam.song.tracks.find((x) => String(x.id) === row.dataset.id);
      onto = to && to.id !== t.id && !!to.sound === !!c.notes && !recOn(to.id) ? to : null;
      const at = onto ? row.querySelector('.jam-lane') : lane;
      w.style.setProperty('--x', start / RATE);
      w.style.translate = onto ? `0 ${at.getBoundingClientRect().top - lane.getBoundingClientRect().top}px` : '';
      w.classList.add('dragging');
      w.classList.toggle('copy', copy);
      tag.textContent = `${barOf(start)}.${Math.floor((start % bar()) / beat()) + 1} · ${jamClock(start / RATE)}${onto ? ` → ${onto.name}` : ''}${copy ? ' · copy' : ''}`;
      if (!tag.isConnected) w.append(tag);
      line.hidden = free;
      line.style.setProperty('--x', start / RATE);
      if (line.parentElement !== at) at.append(line);
      paintWave(box); // a wide region's slice follows it into view
      shareDrag(onto ?? t, start, c.length);
    };
    const edge = edgeHold(view, true, headW(), place); // held near the view's left or right edge: it scrolls (drag.js)
    box.onpointermove = (ev) => {
      if (ro || (!moved && Math.abs(ev.clientX - x0) < 3 && Math.abs(ev.clientY - e.clientY) < 3)) return;
      moved = true;
      edge.at(ev);
      place(ev);
    };
    box.onpointerup = box.onpointercancel = (ev) => {
      edge.stop();
      box.onpointermove = box.onpointerup = box.onpointercancel = null;
      tag.remove();
      line.remove();
      shareDrag(null);
      w.classList.remove('dragging', 'copy');
      w.style.translate = '';
      if (!moved) return ro ? seekAt(e, lane) : select(c, add); // the web app (read-only): a tap moves the playhead
      if (ev.type === 'pointercancel') return (w.style.setProperty('--x', c.start / RATE), paintWave(box));
      if (copy) {
        // shortcut: a copy isn't an undo step (its id is the room's to give, as a split's part); delete it to undo
        w.style.setProperty('--x', c.start / RATE);
        send({ t: 'jam', do: 'clip', song: jam.song.id, track: t.id, clip: c.id, start, copy: true, ...(onto && { to: onto.id }) });
      } else if (onto) doEdit({ kind: 'retrack', track: t.id, clip: c.id, to: onto.id, before: { start: c.start }, after: { start } });
      else moveClip(t, c, start);
      paintWave(box);
    };
  };
}
// Others see a drag (#697): a faint outline with the dragger's name where it would land, at most 10 sends a second,
// relayed by the room and never stored (rules.js jamDragOf); gone when it's let go, or after 2 s without word
let dragSent = 0,
  dragging = false;
function shareDrag(t, start, length) {
  if (!jam.song) return;
  if (!t) {
    if (dragging) send({ t: 'jamdrag', song: jam.song.id, end: true });
    dragging = false;
    return;
  }
  if (performance.now() - dragSent < 100) return;
  dragSent = performance.now();
  dragging = true;
  send({ t: 'jamdrag', song: jam.song.id, track: t.id, start, length });
}
function gotJamDrag(msg) {
  const peers = (jam.peers ??= new Map());
  let p = peers.get(msg.id);
  clearTimeout(p?.timer);
  if (msg.end || msg.song !== jam.song?.id) {
    p?.el.remove();
    peers.delete(msg.id);
    return;
  }
  if (!p) peers.set(msg.id, (p = { el: el('div', { className: 'jam-peer-drag', ariaHidden: 'true' }, el('span', { textContent: nameOf(msg.id) })) }));
  p.el.style.setProperty('--x', msg.start / RATE);
  p.el.style.setProperty('--w', msg.length / RATE);
  const lane = $('jam-rows').querySelector(`:scope > .jam-row[data-id="${msg.track}"] .jam-lane`);
  if (!lane) p.el.remove();
  else if (p.el.parentElement !== lane) lane.append(p.el);
  p.timer = setTimeout(() => gotJamDrag({ id: msg.id, end: true }), 2000);
}
// The cycle brace on the ruler's top: drag its body to move it, an end to resize it, or along the empty top to draw a new
// one (whole bars; the same loop as Loop bars in ⚙). A click on it turns Loop on or off; lower down a click moves the playhead.
// The punch brace (desktop, Punch on) just under it works the same, in whole beats with Snap, else whole bars; a click on
// it turns Punch off.
// The keyboard: the ruler's canvas is the playhead's slider (a role on #jam-ruler would hide the markers in it): ← → a beat,
// Shift a bar, Home the start, End the song's end. Its value is painted with the playhead (jam-play.js paintHead).
$('jam-ruler-canvas').onkeydown = (e) => {
  if (jam.rec || e.ctrlKey || e.metaKey || e.altKey) return; // Ctrl/⌘ + ← → zoom
  const step = e.shiftKey ? bar() : beat(),
    at = nowPos() / step;
  const to = { ArrowLeft: (Math.ceil(at - 1e-6) - 1) * step, ArrowRight: (Math.floor(at + 1e-6) + 1) * step, Home: 0, End: songEnd() }[e.key];
  if (to === undefined) return;
  e.preventDefault();
  seek(Math.max(0, Math.round(to)));
};
$('jam-ruler').onpointerdown = (e) => {
  const ruler = $('jam-ruler'),
    left = ruler.getBoundingClientRect().left,
    y = e.clientY - ruler.getBoundingClientRect().top;
  if (e.button !== 0 || jam.rec) return;
  const punch = e.target === $('jam-punch-band') || (canEdit() && jam.punch.on && e.target !== $('jam-loop-band') && y > 16 && y <= 25);
  const band = $(punch ? 'jam-punch-band' : 'jam-loop-band'),
    r = band.getBoundingClientRect(),
    onBand = e.target === band;
  if (!punch && !onBand && y > 16) return seekAt(e, ruler);
  // the brace as [a, b) in its units from 0: the cycle in bars, the punch in beats (stepped a bar at a time without Snap)
  const was = punch ? { ...jam.punch } : { ...jam.loop },
    a0 = punch ? was.from : was.from - 1,
    b0 = punch ? was.to : was.to - 1;
  const u = px(punch ? beat() : bar()),
    step = punch && !jam.snap ? (jam.song?.beats ?? 4) : 1,
    max = punch ? 999 * (jam.song?.beats ?? 4) : 999;
  const line = (x) => Math.max(0, Math.round((x - left) / u / step) * step),
    cell = (x) => Math.max(0, Math.floor((x - left) / u / step) * step);
  const x0 = e.clientX,
    mode = !onBand ? 'new' : x0 - r.left < 8 ? 'start' : r.right - x0 < 8 ? 'end' : 'move';
  const put = (a, b) => {
    if (punch) jam.punch = { ...jam.punch, from: a, to: b };
    else jam.loop = { ...jam.loop, from: a + 1, to: b + 1 };
  };
  let moved = false;
  try {
    ruler.setPointerCapture(e.pointerId);
  } catch {}
  ruler.onpointermove = (ev) => {
    if (!moved && Math.abs(ev.clientX - x0) < 3) return;
    moved = true;
    let a = a0,
      b = b0;
    if (mode === 'move') {
      a = Math.max(0, a0 + Math.round((ev.clientX - x0) / u / step) * step);
      b = a + b0 - a0;
    } else if (mode === 'start') a = Math.min(b0 - 1, line(ev.clientX));
    else if (mode === 'end') b = Math.max(a0 + 1, line(ev.clientX));
    else {
      a = Math.min(cell(x0), cell(ev.clientX));
      b = Math.max(cell(x0), cell(ev.clientX)) + step;
    }
    put(Math.min(a, max - 1), Math.min(b, max));
    paintLoop();
  };
  ruler.onpointercancel = () => {
    // a touch pan: no click, and the brace stays as it was
    ruler.onpointermove = ruler.onpointerup = ruler.onpointercancel = null;
    if (punch) jam.punch = was;
    else jam.loop = was;
    loopChanged();
  };
  ruler.onpointerup = () => {
    ruler.onpointermove = ruler.onpointerup = ruler.onpointercancel = null;
    if (!moved && !onBand) return seekAt(e, ruler);
    const brace = punch ? jam.punch : jam.loop;
    if (!moved || mode === 'new') brace.on = mode === 'new' || !brace.on;
    if (punch) {
      paintPunch();
      paintTransport();
    } else loopChanged();
  };
};

// ---------- zoom and scrolling. Zoom keeps the time under the pointer (or the middle of the view) in place.
function zoomTo(pps, ax) {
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
// ---------- track heights (#745; jam-pass.js HEIGHTS): S M L XL for every track (the segments beside − +, Alt + wheel, Fit
// with Shift+Z), a track's own (its bottom edge dragged, ⋯ > Height), kept per song on this device (jamH:<room>:<song>);
// a song never sized takes Settings > Jam room's default (jamTrackH)
const hKey = () => `jamH:${roomId(state.address)}:${jam.openId}`;
function heights() {
  if (jam.hFor !== hKey()) Object.assign(jam, { hFor: hKey(), heights: heightsOf(localStorage[hKey()], localStorage.jamTrackH) });
  return jam.heights;
}
const rowH = (t) => heights().tracks[t.id] ?? HEIGHTS[heights().all];
const slotsFor = (t) => (jam.console ? 4 : ({ S: 0, M: 3 }[heightSize(rowH(t))] ?? 4)); // the insert column's (Mix)
function setHeights(all, tracks = heights().tracks) {
  jam.heights = { all, tracks };
  localStorage[hKey()] = JSON.stringify(jam.heights);
  renderSong();
}
const setTrackH = (t, h) => {
  const { [t.id]: _, ...rest } = heights().tracks;
  setHeights(heights().all, h ? { ...rest, [t.id]: clampHeight(h) } : rest);
};
// Fit: every track in the window (own heights go; an open take folder's lanes count)
function fitAll() {
  const rows = [...$('jam-rows').querySelectorAll(':scope > .jam-row[data-id]')],
    extra = rows.reduce((n, r) => n + r.querySelector('.jam-lane').offsetHeight - parseFloat(getComputedStyle(r).getPropertyValue('--rh')), 0);
  if (rows.length) setHeights(fitSize(rows.length, $('jam-tracks').clientHeight - $('jam-tracks').querySelector('.jam-ruler-row').offsetHeight - extra), {});
}
// A track's ⋯ > Height ▸ (#772 h): its size on the right (px when dragged between sizes), S M L XL and Fit in the submenu
function heightItem(t) {
  const h = rowH(t);
  return {
    text: 'Height',
    icon: 'chevrons-up-down',
    hint: SIZES.find((k) => HEIGHTS[k] === h) ?? `${h} px`,
    sub: () => [
      ...SIZES.map((k) => ({ text: k, check: rowH(t) === HEIGHTS[k], act: () => setTrackH(t, HEIGHTS[k]) })),
      '-',
      ...(heights().tracks[t.id] ? [{ text: "All tracks' height", icon: 'list', act: () => setTrackH(t, null) }] : []),
      { text: 'Fit all tracks', icon: 'brackets', key: 'Shift+Z', act: fitAll }
    ]
  };
}
// Dragging a track's bottom edge: the row follows (made again when its head's layout changes), saved once let go
function sizeDrag(e, t) {
  if (e.button !== 0) return;
  e.preventDefault();
  const w = jview(),
    y = e.clientY,
    h0 = rowH(t),
    g = e.currentTarget;
  g.classList.add('on');
  const move = (m) => {
    const h = clampHeight(h0 + m.clientY - y),
      row = jam.rows.get(t.id)?.row;
    heights().tracks[t.id] = h;
    if (row?.dataset.h === heightSize(h)) row.style.setProperty('--rh', `${h}px`);
    else renderSong();
  };
  const up = () => {
    w.removeEventListener('pointermove', move);
    w.removeEventListener('pointerup', up);
    w.removeEventListener('pointercancel', up);
    g.classList.remove('on');
    if (heights().tracks[t.id]) setTrackH(t, heights().tracks[t.id]); // saved, the waveforms redrawn
  };
  w.addEventListener('pointermove', move);
  w.addEventListener('pointerup', up);
  w.addEventListener('pointercancel', up);
}
const hSeg = uiSegments(
  { className: 'ui-seg jam-heights', ariaLabel: 'Track height' },
  SIZES.map((k) => [k, k, `Every track ${k}: ${HEIGHTS[k]} px (Alt + wheel; Shift+Z fits them all)`]),
  'M'
);
hSeg.onchange = () => setHeights(hSeg.value);
$('jam-zoom-out').before(hSeg);
const hDefault = uiSegments(
  {},
  SIZES.map((k) => [k, k]),
  HEIGHTS[localStorage.jamTrackH] ? localStorage.jamTrackH : 'M'
);
hDefault.onchange = () => {
  localStorage.jamTrackH = hDefault.value;
  jam.hFor = null; // an open song never sized takes it now
  if (jam.song) renderSong();
};
$('us-jam').append(uiRow('Default track height', "For songs you haven't sized on this device", hDefault));
// Shift+Z fits every track in the window (outside text fields)
$('jam-dialog').addEventListener('keydown', (e) => {
  if (e.key.toLowerCase() !== 'z' || !e.shiftKey || e.ctrlKey || e.metaKey || e.altKey || !jam.song || e.target.closest('input, select, textarea, #fx-dialog, .jam-rack-pop')) return;
  e.preventDefault();
  fitAll();
});
let hWheel = 0; // Alt + wheel: a trackpad's small steps add up to one size

// The empty row under the tracks (to the window's bottom): + New track, and a click there deselects and seeks like an empty lane (on click: a phone's swipe there only scrolls)
$('jam-new-track').onclick = () => addTrackMenu($('jam-new-track'));
$('jam-fill').querySelector('.jam-lane').onclick = (e) => {
  jam.sel.clear();
  paintSel();
  seekAt(e, e.currentTarget);
};
$('jam-zoom-in').onclick = () => zoomTo(jam.pps * 1.5);
$('jam-zoom-out').onclick = () => zoomTo(jam.pps / 1.5);
// Ctrl/⌘ + wheel (a trackpad pinch comes as Ctrl + wheel) zooms around the pointer; Alt + wheel sizes the tracks (#745);
// Shift + wheel scrolls sideways
$('jam-tracks').addEventListener(
  'wheel',
  (e) => {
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
      if (k) setHeights(k);
    } else if (e.shiftKey && !e.deltaX) {
      e.preventDefault();
      box.scrollLeft += e.deltaY;
    }
  },
  { passive: false }
);
$('jam-dialog').addEventListener('keydown', (e) => {
  // Ctrl/⌘ + ← → zoom (outside text fields)
  if (!(e.ctrlKey || e.metaKey) || e.altKey || !/^Arrow(Left|Right)$/.test(e.key) || e.target.closest('input, select, textarea, #fx-dialog, .jam-rack-pop')) return;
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
    (all) =>
      all.forEach((e) => {
        e.target.seen = e.isIntersecting;
        if (e.isIntersecting) paintWave(e.target);
      }),
    { root: box, rootMargin: '100px 50%' }
  );
  $('jam-rows')
    .querySelectorAll(WAVES)
    .forEach((b) => waveSeen.observe(b));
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
function followHead(pos) {
  const box = $('jam-tracks'),
    was = jam.headAt,
    shown = (p) => px(p) >= box.scrollLeft && px(p) <= box.scrollLeft + box.clientWidth - headW() - 24;
  jam.headAt = pos;
  if ((was === undefined || shown(was)) && !shown(pos)) box.scrollLeft = px(pos) - 24;
}

function set$editFlush(v) {
  return (editFlush = v);
}
// S4's global bridge: the e2e scripts' page.evaluate and theme.js (a classic script) reach these as globals (shrink it)
Object.entries({
  paintTransfers: { get: () => paintTransfers },
  layout: { get: () => layout },
  select: { get: () => select },
  toggle: { get: () => toggle },
  JAM_COLORS: { get: () => JAM_COLORS },
  headW: { get: () => headW },
  paintSel: { get: () => paintSel },
  renderSong: { get: () => renderSong },
  trackRack: { get: () => trackRack },
  rackPop: { get: () => rackPop },
  takeMark: { get: () => takeMark, set: (v) => (takeMark = v) },
  openEdit: { get: () => openEdit },
  editPop: { get: () => editPop },
  sized: { get: () => sized, set: (v) => (sized = v) },
  targets: {
    get: () => targets,
    // @ts-expect-error: the e2e stubs this function
    set: (v) => (targets = v)
  },
  moveTrack: { get: () => moveTrack },
  openEq: { get: () => openEq },
  eqPop: { get: () => eqPop },
  panText: { get: () => panText },
  inMeterBox: { get: () => inMeterBox },
  inMeter: { get: () => inMeter },
  followHead: { get: () => followHead },
  zoomTo: { get: () => zoomTo },
  darker: { get: () => darker },
  fitted: { get: () => fitted },
  paintRuler: { get: () => paintRuler },
  clipItems: { get: () => clipItems },
  heightItem: { get: () => heightItem },
  inputItems: { get: () => inputItems }
}).forEach(([k, d]) => Object.hasOwn(globalThis, k) || Object.defineProperty(globalThis, k, { ...d, configurable: true }));
export {
  panText,
  gotJamDrag,
  paintTransfers,
  takeSaved,
  paintRacks,
  renderSong,
  commitNudge,
  editFlush,
  set$editFlush,
  editPop,
  markPop,
  eqPop,
  rackPop,
  watchView,
  paintSel,
  editDone,
  inputItems,
  inMeter,
  headW,
  recOn,
  followHead,
  paintRack,
  paintLock,
  JAM_COLORS,
  targets,
  zoomTo
};
