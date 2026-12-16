// ---------- the ruler (desktop and web): its canvas, the markers, the cycle and punch braces, the playhead's keys
import { $, el, send } from './app.js';
import { jam, jview, px, bar, beat, canEdit, RATE, songEnd } from './jam.js';
import { shareSpot } from './jam-song.js';
import { seek, nowPos, paintLoop, loopChanged, paintPunch, paintTransport } from './jam-play.js';
import { headW, seekAt } from './jam-timeline.js';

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
const barOfBeat = (at: number) => Math.floor(at / (jam.song?.beats ?? 4)) + 1;
const markerEdit = (change: Record<string, unknown>) => send({ t: 'jam', do: 'marker', song: jam.song.id, ...change });
function paintMarkers() {
  const ro = !canEdit(),
    key = JSON.stringify([jam.song?.markers, jam.song?.bpm, jam.song?.beats, ro]),
    box = $('jam-markers');
  if (box.key === key) return; // renderSong runs on every roster: a rebuild would drop a marker's focus
  box.key = key;
  const focus = jview().document.activeElement?.dataset?.m;
  box.replaceChildren(
    ...(jam.song?.markers ?? []).map((m: any) => {
      const b = el('button', { type: 'button', className: 'jam-marker', textContent: m.name, title: `${m.name}, bar ${barOfBeat(m.at)}` });
      b.setAttribute('aria-label', `Marker ${m.name}, bar ${barOfBeat(m.at)}`);
      b.dataset.m = m.id;
      b.style.setProperty('--x', (m.at * beat()) / RATE);
      b.onpointerdown = (e: PointerEvent) => markerDrag(e, b, m, ro);
      b.onclick = () => {
        if (b.dragged) b.dragged = false;
        else openMarker(b, m);
      }; // a drag's own click opens nothing
      b.oncontextmenu = (e: MouseEvent) => {
        e.preventDefault();
        openMarker(b, m);
      };
      b.onkeydown = (e: KeyboardEvent) => {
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
function markerDrag(e: PointerEvent, b: any, m: any, ro: boolean) {
  e.stopPropagation(); // not the ruler's seek or cycle brace
  b.dragged = false;
  if (ro || e.button !== 0 || jam.rec) return;
  const x0 = e.clientX;
  let at = m.at;
  try {
    b.setPointerCapture(e.pointerId);
  } catch {}
  b.onpointermove = (ev: PointerEvent) => {
    if (!b.dragged && Math.abs(ev.clientX - x0) < 3) return;
    b.dragged = true;
    at = Math.max(0, m.at + Math.round((ev.clientX - x0) / px(beat())));
    b.style.setProperty('--x', (at * beat()) / RATE);
  };
  b.onpointerup = b.onpointercancel = (ev: PointerEvent) => {
    b.onpointermove = b.onpointerup = b.onpointercancel = null;
    if (ev.type === 'pointercancel') b.dragged = false;
    if (b.dragged && at !== m.at) markerEdit({ marker: m.id, at });
    else b.style.setProperty('--x', (m.at * beat()) / RATE);
  };
}
// a new marker at a beat; named in its popover
const addMarker = (at: number) => markerEdit({ at: Math.max(0, at), name: `Marker ${(jam.song.markers?.length ?? 0) + 1}` });
$('jam-markers').ondblclick = (e: MouseEvent) => {
  if (e.target !== e.currentTarget || !canEdit() || !jam.song) return;
  addMarker(Math.round((e.clientX - (e.currentTarget as HTMLElement).getBoundingClientRect().left) / px(beat())));
};
const markPop = el('div', { className: 'jam-menu jam-mark-pop', role: 'dialog' });
markPop.popover = 'auto';
markPop.setAttribute('aria-label', 'Marker');
$('jam-dialog').append(markPop);
function openMarker(b: any, m: any) {
  if (!jam.rec) seek(m.at * beat());
  const ro = !canEdit(),
    name = el('input', { value: m.name, maxLength: 24, readOnly: ro, autocomplete: 'off' });
  name.setAttribute('aria-label', 'Marker name');
  name.onchange = () => name.value.trim() && name.value !== m.name && markerEdit({ marker: m.id, name: name.value });
  name.onkeydown = (e: KeyboardEvent) => {
    if (e.key === 'Escape') name.onchange = null;
    if (e.key === 'Enter') {
      name.onchange();
      name.onchange = null;
      markPop.hidePopover();
      b.focus();
    }
  };
  const item = (text: string, act: () => void) =>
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
// The cycle brace on the ruler's top: drag its body to move it, an end to resize it, or along the empty top to draw a new
// one (whole bars; the same loop as Loop bars in ⚙). A click on it turns Loop on or off; lower down a click moves the playhead.
// The punch brace (desktop, Punch on) just under it works the same, in whole beats with Snap, else whole bars; a click on
// it turns Punch off.
// The keyboard: the ruler's canvas is the playhead's slider (a role on #jam-ruler would hide the markers in it): ← → a beat,
// Shift a bar, Home the start, End the song's end. Its value is painted with the playhead (jam-play.js paintHead).
$('jam-ruler-canvas').onkeydown = (e: KeyboardEvent) => {
  if (jam.rec || e.ctrlKey || e.metaKey || e.altKey) return; // Ctrl/⌘ + ← → zoom
  const step = e.shiftKey ? bar() : beat(),
    at = nowPos() / step;
  const to = { ArrowLeft: (Math.ceil(at - 1e-6) - 1) * step, ArrowRight: (Math.floor(at + 1e-6) + 1) * step, Home: 0, End: songEnd() }[e.key];
  if (to === undefined) return;
  e.preventDefault();
  seek(Math.max(0, Math.round(to)));
};
$('jam-ruler').onpointerdown = (e: PointerEvent) => {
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
  const line = (x: number) => Math.max(0, Math.round((x - left) / u / step) * step),
    cell = (x: number) => Math.max(0, Math.floor((x - left) / u / step) * step);
  const x0 = e.clientX,
    mode = !onBand ? 'new' : x0 - r.left < 8 ? 'start' : r.right - x0 < 8 ? 'end' : 'move';
  const put = (a: number, b: number) => {
    if (punch) jam.punch = { ...jam.punch, from: a, to: b };
    else jam.loop = { ...jam.loop, from: a + 1, to: b + 1 };
  };
  let moved = false;
  try {
    ruler.setPointerCapture(e.pointerId);
  } catch {}
  ruler.onpointermove = (ev: PointerEvent) => {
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
// S4's global bridge, what's left of it (S6): theme.js (a classic script) redraws the ruler with it
Object.entries({
  paintRuler: { get: () => paintRuler }
}).forEach(([k, d]) => Object.hasOwn(globalThis, k) || Object.defineProperty(globalThis, k, { ...d, configurable: true }));
export { paintRuler, paintMarkers, addMarker, markPop };
