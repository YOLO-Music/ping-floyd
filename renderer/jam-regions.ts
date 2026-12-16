// ---------- regions (clips): a region's box, its menu, moving and nudging it, take folders, trims, fades, gain, split and
// join with undo, the selection
import { MAC } from './sdp.js';
import { $, desktop, el, send } from './app.js';
import { edgeHold } from './drag.js';
import { ask } from './admin.js';
import { dbText, toDb, fromDb } from './fader.js';
import { notesHeard, trimmed, clipEdit, COMP, swipeComp, editStep, stepSent, remapPart, sameLanes } from './jam-pass.js';
import { jam, canEdit, mine, jamStatus, RATE, bar, beat, barOf, jview } from './jam.js';
import { canBounce, needsBounce, bounceTrack, rebounce } from './jam-bounce.js';
import { hasDry, setMix, mixFlips } from './jam-song.js';
import { nowPos } from './jam-play.js';
import { dragGrip } from './jam-export.js';
import { openMenu, contextMenu } from './menu.js';
import { addNote } from './jam-notes.js';
import { darker, renderSong, recOn, headW, seekAt } from './jam-timeline.js';
import { toggle, jamFader } from './jam-rows.js';
import { addMarker } from './jam-ruler.js';
import { loadWave, paintWave } from './jam-waves.js';
import type { Track } from './jam-timeline.js';
import type { Clip, Edit, Pass } from './jam-pass.js';

type Take = Clip & Required<Pick<Clip, 'lanes' | 'lane'>>; // a loop take: its take folder's lanes
type Comp = NonNullable<Clip['comp']>;

// A region's ⋯ and right-click (#772 h): an icon on every row, its keys on the right, Delete in red; the trims only where
// they'd change it, Join only with a part split off it, right after it
const delTake = (t: Track, c: Clip) => ask(`Delete this take by ${c.by} for everyone?`, 'Delete', () => send({ t: 'jam', do: 'delclip', song: jam.song.id, track: t.id, clip: c.id }));
function clipItems(t: Track, c: Clip, box: any) {
  const at = Math.max(0, Math.round(nowPos())),
    b = partAfter(t, c);
  const trim = (edge: 'start' | 'end') => {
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
    ...(desktop && mixFlips()?.includes(c.id) && jam.racks[`jam-${jam.song.id}-${t.id}`] && !jam.rec && !jam.rebouncing
      ? [{ text: 'Rebounce through the rack', icon: 'repeat', act: () => rebounce(t, c) }]
      : []), // Dry through the track's rack into a new take (#480, #514)
    '-',
    { text: 'Gain…', icon: 'volume-2', act: () => openEdit(box, t, c, 'gain') },
    { text: 'Fades…', icon: 'audio-lines', act: () => openEdit(box, t, c, 'fadeIn') },
    { text: 'Add note', icon: 'pin', key: 'N', act: () => addNote({ at: c.start, len: c.length, track: t.id, clip: c.id }) }, // jam-notes.js
    ...(mine(c) ? ['-', { text: 'Delete take', icon: 'trash-2', key: 'Del', danger: true, act: () => delTake(t, c) }] : [])
  ];
}
// A region (a clip): a slider (its place, by bar) holding its name strip and waveform; beside it, not inside, a loop take's
// take folder (takeFolder) and the tools (× and ⋯, shown on hover or focus). The wrapper moves as one, placed by CSS (--x, --w in s).
function clipBox(t: Track, c: Clip, color: string, ro: boolean, lane: HTMLElement) {
  const w = el('div', { className: 'jam-clipw' });
  if (!jam.seenClips.has(c.id)) {
    // a region lands (style.css): once, not when its row is made again,
    jam.seenClips.add(c.id); // and not a split's part (another region of the track plays its file)
    if (!c.blob || !t.clips.some((o) => o !== c && o.blob === c.blob)) w.classList.add('new');
  }
  w.style.setProperty('--w', c.length / RATE);
  const box = el('div', { className: 'jam-clip', tabIndex: 0, title: `Take by ${c.by}${ro ? '' : ': drag to move (snaps to beats; Alt or Shift: free), its edges to trim, its top corners to fade'}` });
  box.setAttribute('role', 'slider');
  box.dataset.f = `clip-${c.id}`;
  const gain = (c.gain ?? 1) === 1 ? '' : dbText(toDb(c.gain!)),
    which = c.lanes && (c.comp ? 'Comp' : `Take ${c.lane! + 1}`);
  // a MIDI region: its notes drawn (paintNotes); its bounce plays, or none yet, or an old one ("Out of date")
  const waits = c.stale && jam.staleBy.get(c.id); // whose change left it stale: their app bounces it
  const midi = c.notes && (waits ? `Waiting for ${waits}'s app to bounce` : c.blob ? (c.stale ? 'Out of date' : '') : 'Not bounced yet');
  box.setAttribute(
    'aria-label',
    `${c.notes ? `MIDI region by ${c.by}, ${notesHeard(c, jam.song.bpm).length / 4} notes` : `Take by ${c.by}`}, ${(c.length / RATE).toFixed(1)} s${which ? `, ${which.toLowerCase()} of ${c.lanes!.length}` : ''}${gain && `, gain ${gain}`}${midi ? `, ${waits ? midi : midi.toLowerCase()}` : ''}`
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
  if (c.lanes) takeFolder(w, t, c as Take, color, ro);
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
  const arrow = (e: KeyboardEvent) => (e.key === 'ArrowLeft' || e.key === 'ArrowRight') && !e.ctrlKey && !e.metaKey; // Ctrl/⌘ + arrows zoom
  box.onkeydown = (e: KeyboardEvent) => {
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
  box.onkeyup = (e: KeyboardEvent) => arrow(e) && commitNudge();
  return w;
}
const moveClip = (t: Track, c: Clip, start: number, was: { start: number } = c) => start !== was.start && doEdit(clipEdit(t, c, { start }, was));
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
function takeFolder(w: HTMLElement, t: Track, c: Take, color: string, ro: boolean) {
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
function takeLane(panel: any, t: Track, c: Take, k: number, color: string, ro: boolean) {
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
  lane.onpointerdown = (e: PointerEvent) => swipeTake(e, panel, lane, t, c, k);
  lane.onkeydown = (e: KeyboardEvent) => takeKey(e, panel, t, c, k);
  lane.onblur = () => {
    if (takeMark?.id === c.id && takeMark.k === k) {
      takeMark = null;
      compPreview(panel, c, c.comp);
    }
  };
  return lane;
}
const pickTake = (t: Track, c: Clip, k: number) => (k !== c.lane || c.comp) && doEdit(clipEdit(t, c, { lane: k }));
// a take out of the folder (rules.js dellane): who recorded it (a retake's own by), or an admin; not the last one
const canDelLane = (c: Take, k: number) => c.lanes.length > 1 && mine(c.lanes[k].by ? c.lanes[k] : c);
const delLane = (t: Track, c: Clip, k: number) =>
  ask(`Delete Take ${k + 1} of this folder for everyone?`, 'Delete', () => send({ t: 'jam', do: 'dellane', song: jam.song.id, track: t.id, clip: c.id, lane: k }));
const COMP_CAP = `A take's comp has ${COMP} pieces at most: swipe over whole pieces to join them.`;
function sendComp(t: Track, c: Clip, comp: Comp | null) {
  // false: nothing changed
  if (JSON.stringify(comp) === JSON.stringify(c.comp ?? null)) return false;
  doEdit(clipEdit(t, c, { comp }));
  return true;
}
// the comp lit on each lane (none: the take's own lane, whole)
function paintComp(panel: any, c: Clip, comp: Comp | null | undefined) {
  const segs = comp?.length ? comp : [{ lane: c.lane, from: 0 }];
  for (const lane of panel.children) {
    lane.querySelectorAll('.jam-comp').forEach((x: any) => x.remove());
    segs.forEach((s, i) => {
      if (s.lane !== Number(lane.dataset.lane)) return;
      const x = el('span', { className: 'jam-comp' });
      x.style.setProperty('--a', s.from / RATE);
      x.style.setProperty('--b', (segs[i + 1]?.from ?? c.length) / RATE);
      lane.insertBefore(x, lane.querySelector('canvas')); // under the waveform
    });
  }
}
function compPreview(panel: any, c: Clip, comp: Comp | null | undefined) {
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
function swipeTake(e: PointerEvent, panel: any, lane: HTMLElement, t: Track, c: Take, k: number) {
  if (e.button !== 0 || !canEdit() || (e.target as Element).closest('.jam-take-head, .jam-take-del')) return; // the header and × are clicks (a capture would take them)
  try {
    lane.setPointerCapture(e.pointerId);
  } catch {}
  // timeline samples under the pointer, measured each time (the view may scroll under it while playing: followHead)
  const pos = (ev: PointerEvent) => c.start + ((ev.clientX - lane.getBoundingClientRect().left) / jam.pps) * RATE,
    x0 = pos(e);
  let comp = c.comp ?? null,
    moved = false,
    over = false;
  lane.onpointermove = (ev: PointerEvent) => {
    if (!moved && Math.abs(ev.clientX - e.clientX) < 3) return;
    moved = true;
    const next = swipeComp(c, k, x0, pos(ev), ev.altKey ? 1 : jam.snap ? beat() : RATE / 100);
    over = next === undefined;
    if (next !== undefined) compPreview(panel, c, (comp = next));
  };
  lane.onpointerup = lane.onpointercancel = (ev: PointerEvent) => {
    lane.onpointermove = lane.onpointerup = lane.onpointercancel = null;
    if (over && ev.type === 'pointerup') jamStatus(COMP_CAP);
    if (!moved || over || ev.type !== 'pointerup' || !sendComp(t, c, comp)) compPreview(panel, c, c.comp); // sent: redrawn when the room answers
  };
}
let takeMark: { id: number; k: number; from: number; to: number } | null = null; // the keyboard's swipe: { id, k, from, to } in timeline samples, from the playhead
function takeKey(e: KeyboardEvent, panel: any, t: Track, c: Take, k: number) {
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
      bb = (x: number) => `${Math.floor(x / bar()) + 1}.${Math.floor((x % bar()) / beat()) + 1}`;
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
const fadeVars = (box: any, c: { fadeIn?: number; fadeOut?: number }) => {
  box.style.setProperty('--fi', (c.fadeIn ?? 0) / RATE);
  box.style.setProperty('--fo', (c.fadeOut ?? 0) / RATE);
};
// a trim with the fades the room would shorten to fit it (rules.js fitFades), so undo puts them back too
function fitted(c: Clip, p: Pass) {
  const fi = Math.min(c.fadeIn ?? 0, p.length),
    fo = Math.min(c.fadeOut ?? 0, p.length - fi);
  return { ...p, ...(fi !== (c.fadeIn ?? 0) && { fadeIn: fi }), ...(fo !== (c.fadeOut ?? 0) && { fadeOut: fo }) };
}
function doEdit(e: Edit) {
  // a clip edit as sent (a nudge has moved the region here already); a split or join as the song is now
  const msg = e.kind === 'clip' ? { do: 'clip', track: e.track, clip: e.clip, ...e.after } : editStep(jam.song, e, 'redo');
  if (!msg || !canEdit() || recOn(msg.track)) return;
  jam.undo.push(e);
  if (jam.undo.length > 100) jam.undo.shift();
  jam.redo = [];
  sendStep(e, msg);
}
// one edit on its way: undo waits for the room's answer (the next step checks the song as it comes back)
function sendStep(e: Edit, msg: any) {
  jam.editWait = true;
  jam.remap = stepSent(e, msg) ?? jam.remap;
  send({ t: 'jam', song: jam.song.id, ...msg });
}
function undoRedo(dir: 'undo' | 'redo') {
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
function editDone(refused: boolean) {
  jam.editWait = false;
  if (jam.remap && (refused || remapPart(jam.song, jam.remap, [jam.undo, jam.redo]))) jam.remap = null;
}
const splitAt = (t: Track, c: Clip, at: number) => doEdit({ kind: 'split', track: t.id, clip: c.id, at, whole: { start: c.start, length: c.length } });
// a part split off this take, right after it (the same file, on the timeline and in the file) and at its gain: Join
// what join takes (rules.js): a split's other half; MIDI regions side by side whatever their bounces
const partAfter = (t: Track, c: Clip) =>
  t.clips.find((b) => b !== c && b.start === c.start + c.length && (b.gain ?? 1) === (c.gain ?? 1) && (c.notes && b.notes ? true : b.blob === c.blob && b.in === c.in + c.length && sameLanes(b, c)));
const joinWith = (t: Track, c: Clip, b: Clip) => doEdit({ kind: 'join', track: t.id, clip: c.id, at: b.start, whole: { start: c.start, length: c.length + b.length } });
// The handles on a region (shown on hover or selection; the keyboard has the ⋯ menu): its outer edges trim (snapping
// like a move: whole beats with Snap, Alt or Shift free), its top corners set the fades (drawn as a ramp over it)
function editHandles(box: any, w: HTMLElement, t: Track, c: Clip) {
  const look = (p: object) => {
    // the region as it would be
    const v: Clip = { ...c, ...p };
    w.style.setProperty('--x', String(v.start / RATE));
    w.style.setProperty('--w', String(v.length / RATE));
    fadeVars(box, v);
    box.wave.c = v;
    paintWave(box);
  };
  const snapped = (d: number, ev: PointerEvent) => (!jam.snap || ev.altKey || ev.shiftKey ? d : Math.round(d / beat()) * beat());
  const fade = (k: 'fadeIn' | 'fadeOut', d: number) => ({ [k]: Math.round(Math.max(0, Math.min(c.length - (c[k === 'fadeIn' ? 'fadeOut' : 'fadeIn'] ?? 0), (c[k] ?? 0) + d))) });
  for (const [cls, title, change] of [
    ['jam-trim l', 'Drag to trim the start', (d: number, ev: PointerEvent) => fitted(c, trimmed(c, 'start', c.start + snapped(d, ev)))],
    ['jam-trim r', 'Drag to trim the end', (d: number, ev: PointerEvent) => fitted(c, trimmed(c, 'end', c.start + c.length + snapped(d, ev)))],
    ['jam-fh in', 'Drag to fade in', (d: number) => fade('fadeIn', d)],
    ['jam-fh out', 'Drag to fade out', (d: number) => fade('fadeOut', -d)]
  ] as [string, string, (d: number, ev: PointerEvent) => Record<string, number>][]) {
    const h = el('span', { className: `jam-h ${cls}`, title });
    h.setAttribute('aria-hidden', 'true');
    box.append(h);
    h.onpointerdown = (e: PointerEvent) => {
      if (e.button !== 0 || !canEdit() || recOn(t.id)) return;
      e.stopPropagation(); // not a move
      if (!jam.sel.has(c.id)) select(c, false);
      try {
        h.setPointerCapture(e.pointerId);
      } catch {}
      const x0 = e.clientX,
        view = $('jam-tracks'),
        s0 = view.scrollLeft;
      let p: Record<string, number> | null = null;
      const go = (ev: PointerEvent) => look((p = change(((ev.clientX - x0 + view.scrollLeft - s0) / jam.pps) * RATE, ev))); // the view scrolled under it counts too
      const edge = edgeHold(view, true, headW(), go); // near the view's edge it scrolls (drag.js)
      h.onpointermove = (ev: PointerEvent) => {
        if (!p && Math.abs(ev.clientX - x0) < 3) return;
        edge.at(ev);
        go(ev);
      };
      h.onpointerup = h.onpointercancel = (ev: PointerEvent) => {
        edge.stop();
        h.onpointermove = h.onpointerup = h.onpointercancel = null;
        const keys = p ? Object.keys(p).filter((k) => p![k] !== (c[k as keyof Clip] ?? 0)) : [];
        if (ev.type === 'pointerup' && keys.length)
          doEdit(clipEdit(t, c, p!)); // one edit: the row is redrawn when the room answers
        else look({});
      };
    };
  }
}
// Gain… and Fades… (the ⋯ menu): sliders that change the region at once and send one edit once they rest (or close)
const editPop = el('div', { className: 'jam-menu jam-edit', role: 'dialog' });
editPop.popover = 'auto';
editPop.setAttribute('aria-label', 'Gain and fades');
$('jam-dialog').append(editPop);
let editFlush: (() => void) | null = null,
  editFor: string | null = null; // sends what the open sliders changed, if anything; the region they edit
editPop.ontoggle = (e: ToggleEvent) => {
  if (e.newState !== 'closed') return;
  editFlush?.();
  const d = jview().document; // Escape: the keyboard back on the region (a click elsewhere keeps its own focus)
  if (!d.activeElement || d.activeElement === d.body) $('jam-rows').querySelector(`[data-f="${editFor}"]`)?.focus();
};
function openEdit(anchor: HTMLElement, t: Track, c: Clip, first: string) {
  editFlush?.();
  editFor = `clip-${c.id}`;
  const v = { gain: c.gain ?? 1, fadeIn: c.fadeIn ?? 0, fadeOut: c.fadeOut ?? 0 },
    sent = { ...v };
  const boxOf = () => $('jam-rows').querySelector(`[data-f="${editFor}"]`);
  let timer = 0;
  const commit = (editFlush = () => {
    clearTimeout(timer);
    const change = Object.fromEntries(Object.entries(v).filter(([k, x]) => x !== sent[k as keyof typeof sent]));
    if (!Object.keys(change).length || !jam.song?.tracks.find((x: Track) => x.id === t.id)?.clips.some((x: Clip) => x.id === c.id)) return;
    doEdit(clipEdit(t, c, change, { ...sent }));
    Object.assign(sent, v);
  });
  const ms = (s: number) => `${Math.round((s / RATE) * 1000)} ms`;
  const slider = (key: string, label: string, min: number, max: number, step: number, value: number, text: (x: number) => string, set: (x: number) => number) => {
    const f = jamFader({
      label,
      value,
      min,
      max,
      step,
      text,
      oninput: (x: number) => {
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
    slider('gain', 'Gain', -60, 12, 0.5, Math.max(-60, Math.min(12, toDb(v.gain))), dbText, (db: number) => {
      v.gain = fromDb(db);
      return db;
    }),
    slider('fadeIn', 'Fade in', 0, c.length, 480, v.fadeIn, ms, (s: number) => (v.fadeIn = Math.min(s, c.length - v.fadeOut))),
    slider('fadeOut', 'Fade out', 0, c.length, 480, v.fadeOut, ms, (s: number) => (v.fadeOut = Math.min(s, c.length - v.fadeIn)))
  );
  if (!editPop.matches(':popover-open')) editPop.showPopover();
  const at = anchor.getBoundingClientRect();
  editPop.style.left = `${Math.max(8, Math.min(at.left, jview().innerWidth - editPop.offsetWidth - 8))}px`;
  editPop.style.top = `${Math.min(at.bottom + 4, jview().innerHeight - editPop.offsetHeight - 8)}px`;
  editPop.querySelector(`[data-k="${first}"]`)?.focus();
}
// The selected regions, or the focused one when it isn't selected
function targets(): [Track, Clip][] {
  const f = jview().document.activeElement?.closest?.('.jam-clip')?.wave?.c,
    ids = f && !jam.sel.has(f.id) ? [f.id] : [...jam.sel];
  return (jam.song?.tracks ?? []).filter((t: Track) => !recOn(t.id)).flatMap((t: Track) => t.clips.filter((c: Clip) => ids.includes(c.id)).map((c: Clip): [Track, Clip] => [t, c])); // not on a track being recorded
}
// S splits at the playhead, M adds a marker there, Delete deletes (yours: asks), Ctrl/⌘ + Z undoes, Ctrl/⌘ + Shift + Z (Windows: Ctrl + Y too) redoes; not in text fields
$('jam-dialog').addEventListener('keydown', (e: KeyboardEvent) => {
  if (!jam.song || !canEdit() || (e.target as Element).closest('input, select, textarea, #fx-dialog, .jam-rack-pop')) return;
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
function select(c: Clip, add: boolean) {
  if (!add) jam.sel.clear();
  if (add && jam.sel.has(c.id)) jam.sel.delete(c.id);
  else jam.sel.add(c.id);
  paintSel();
}
const paintSel = () =>
  $('jam-rows')
    .querySelectorAll('.jam-clip')
    .forEach((b: any) => b.classList.toggle('sel', jam.sel.has(b.wave.c.id)));
// A region: a click selects it (read-only: moves the playhead), a drag moves its start for everyone. Snapping moves it by whole beats, so a take keeps its own timing.
function draggable(box: any, w: HTMLElement, t: Track, c: Clip, ro: boolean, lane: HTMLElement) {
  box.onpointerdown = (e: PointerEvent) => {
    if (e.button !== 0) return;
    const add = e.shiftKey || e.ctrlKey || e.metaKey;
    if (!ro && !add && !jam.sel.has(c.id)) select(c, false);
    try {
      box.setPointerCapture(e.pointerId);
    } catch {}
    const x0 = e.clientX,
      view = $('jam-tracks'),
      s0 = view.scrollLeft;
    let moved = false,
      start = c.start;
    const place = (ev: PointerEvent) => {
      const dx = ((ev.clientX - x0 + view.scrollLeft - s0) / jam.pps) * RATE; // the view scrolled under it counts too
      const free = !jam.snap || ev.altKey || ev.shiftKey;
      start = Math.max(0, Math.round(c.start + (free ? dx : Math.round(dx / beat()) * beat())));
      w.style.setProperty('--x', String(start / RATE));
      paintWave(box); // a wide region's slice follows it into view
    };
    const edge = edgeHold(view, true, headW(), place); // held near the view's left or right edge: it scrolls (drag.js)
    box.onpointermove = (ev: PointerEvent) => {
      if (ro || (!moved && Math.abs(ev.clientX - x0) < 3)) return;
      moved = true;
      edge.at(ev);
      place(ev);
    };
    box.onpointerup = box.onpointercancel = () => {
      edge.stop();
      box.onpointermove = box.onpointerup = box.onpointercancel = null;
      if (!moved) return ro ? seekAt(e, lane) : select(c, add); // the web app (read-only): a tap moves the playhead
      paintWave(box);
      moveClip(t, c, start);
    };
  };
}
function set$editFlush(v: (() => void) | null) {
  return (editFlush = v);
}
export { clipItems, clipBox, commitNudge, takeMark, fitted, editDone, openEdit, editPop, editFlush, set$editFlush, targets, select, paintSel };
