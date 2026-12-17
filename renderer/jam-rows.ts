// ---------- the track rows: a track's header (its name, color, M S R, volume, pan, EQ, grip) and lane, the console's
// strip (Mix), and the tracks' heights (#745)
import { $, desktop, el, send, state, iconOf, knob, roomId } from './app.js';
import { uiSegments, uiHoverTip } from './ui.js';
import { eqOn, eqOf } from './presets.js';
import { dragOrder } from './drag.js';
import { eqControls, panShort, panText } from './mixer.js';
import { ask } from './admin.js';
import { inkOn } from './people.js';
import { uiFader, gainDb, fromDb } from './fader.js';
import { HEIGHTS, SIZES, clampHeight, heightSize, heightsOf, fitSize } from './jam-pass.js';
import { jam, mine, jamStatus, soundName, jview } from './jam.js';
import { editTrack } from './jam-song.js';
import { needsBounce, bounceTrack } from './jam-bounce.js';
import { trackInputOf, stripName, lateWhy, lateFix, recStrips, applyMix, setTrackInput } from './jam-play.js';
import { openMenu, trackItems } from './menu.js';
import { JAM_COLORS, trackColor, renderSong, seekAt } from './jam-timeline.js';
import { inputMenu, racking, trackRack, insertColumn, trackInput, outMeterBox, rackPop } from './jam-racks.js';
import { paintSel, clipBox } from './jam-regions.js';
import type { Track } from './jam-timeline.js';
import type { Strip } from './jam-racks.js';
import type { Clip } from './jam-pass.js';

// shortcut: fader.js's JSDoc infers onchange as null, so strict refuses a callback there; type it in fader.js when it turns .ts
const jamFader = uiFader as (o: Record<string, any>) => any;

function toggle(cls: string, text: string, title: string, label: string, pressed: boolean | undefined, onclick: () => void, disabled?: boolean) {
  const b = el('button', { type: 'button', className: `jam-tog ${cls}`, textContent: text, title, disabled });
  b.setAttribute('aria-pressed', !!pressed);
  b.setAttribute('aria-label', label);
  b.onclick = onclick;
  return b;
}
// A track's header: color chip, name (× on hover; who made it after it unless the name says so) the whole row, then M S R and the volume,
// then pan and mono on hover/focus (or the input R routes here).
// rec: who records on it ('You' or a name: REC on the header; its takes, R and × wait; its mix and name don't)
function trackRow(t: Track, i: number, ro: boolean, rec: string) {
  const held = ro || !!rec,
    con = $('jam-dialog').classList.contains('console'); // Mix's console (#738): the track as the mixer's strip (mixer.js renderMixer's markup, style.css's .strip)
  const color = trackColor(t),
    name = t.name;
  const label = el('input', { className: 'jam-label', value: name, maxLength: 40, readOnly: ro, autocomplete: 'off' });
  label.setAttribute('aria-label', `Name of track ${i + 1}`);
  label.onchange = () => editTrack(t, { name: label.value });
  // its volume in dB, the same scale as the mixer's (fader.js: −∞ to +6, the track's gain 0 to 2): Jam's head a compact
  // fader in the track's colour, the console's a strip with its dB under it; live as it moves, one edit once let go
  const vol = jamFader({
    kind: con ? 'strip' : 'compact',
    label: `Volume of ${name}`,
    value: gainDb(t.gain, 6),
    max: 6,
    disabled: ro,
    oninput: (db: number) => {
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
  let io: any = null; // its Input's box (trackInput)
  if (desktop && !t.sound) {
    // an instrument track records no audio. R arms its Input; with none, it asks for one (just one strip: that one)
    const late = armed && !jam.rec && lateWhy(here); // armed without Low latency (not mid-take: the mixer's switch waits for it too): an amber ! on its R, its popover the warning and its fix (#645)
    const r = toggle(
      'r',
      'R',
      here ? `Record ${stripName(here)} onto this track` : 'Pick an input and record onto this track',
      `Record onto ${name}`,
      armed,
      () => {
        const all = recStrips();
        if (here || all.length === 1) setTrackInput(t, here || all[0], !armed);
        else inputMenu(io.querySelector('.jam-route'), here, (i: Strip | null) => i && setTrackInput(t, i, true));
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
    const at = () => jam.song.tracks.findIndex((x: Track) => x.id === t.id); // its place now (a friend may have moved it since)
    grip.onclick = () => {
      if (grip.moved) return; // a drop, not a click (dragOrder)
      const k = at();
      openMenu(grip, [
        ...(k > 0 ? [{ text: `Move ${back.toLowerCase()}`, icon: 'arrow-up', hint: con ? '←' : '↑', act: () => moveTrack(t, at() - 1) }] : []),
        ...(k < jam.song.tracks.length - 1 ? [{ text: `Move ${on.toLowerCase()}`, icon: 'arrow-down', hint: con ? '→' : '↓', act: () => moveTrack(t, at() + 1) }] : [])
      ]);
    };
    grip.onkeydown = (e: KeyboardEvent) => {
      const d = { [`Arrow${back}`]: -1, [`Arrow${on}`]: 1 }[e.key];
      if (d) {
        e.preventDefault();
        if (!e.repeat) moveTrack(t, at() + d);
      }
    }; // held: one edit, not 30 a second
    grip.onpointerdown = (e: PointerEvent) =>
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
    // the mixer's strip, top to bottom: cap and name, inserts + EQ ST, Input, pan, dB, meter + fader, M S R. A track with
    // no Input or R (an instrument's) keeps their places, so every strip's controls line up
    const plate = el('span', { className: 'strip-name', textContent: name });
    uiHoverTip(plate, label.title ? `${name}\n${label.title}` : name); // one line, the whole (and who made it) on hover, inside the window
    label.replaceWith(plate);
    title.className = 'strip-head';
    const meter = el('div', { className: rk ? 'meter jam-in' : 'meter', ariaHidden: 'true' }, el('i'), el('b'), el('u')); // its level after the inserts and fader (inMeter)
    if (rk) Object.assign(meter, { input: trackRack(t), max: 6 });
    const body = el('div', { className: 'strip-body' }, meter, vol.node);
    body.style.setProperty('--max', 6);
    if (!ctl.querySelector('.r')) ctl.append(el('span', { className: 'lamp-none', ariaHidden: 'true' })); // no R (an instrument's, or no Input here): its cell kept, so M S R line up
    ctl.classList.add('lamps');
    // the mixer's narrow strip (.strip.cs, channel-strip.svelte's zones): one width in both consoles (#891)
    const strip = el(
      'section',
      { className: `strip cs jam-strip${t.mute ? ' muted' : ''}${held ? ' held' : ''}`, ariaLabel: name },
      title,
      el('div', { className: 'strip-top' }, ...(racking() ? [insertColumn(t, name, slotsFor(t))] : []), more),
      desktop && !t.sound ? (io = trackInput(t, name, here, held && !armed)) : el('div', { className: 'jam-io' }),
      el('div', { className: 'cs-pan' }, el('div', { className: 'pan-zone' }, pan, panV)),
      el('div', { className: 'readouts' }, readout),
      body,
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
        onpointerdown: (e: PointerEvent) => sizeDrag(e, t),
        ondblclick: () => setTrackH(t, null)
      })
    ); // its bottom edge (the keyboard: ⋯ > Height)
  lane.onpointerdown = (e: PointerEvent) => {
    if (e.target !== lane) return;
    jam.sel.clear();
    paintSel();
    seekAt(e, lane);
  }; // empty lane: deselect, move the playhead
  for (const c of t.clips) lane.append(clipBox(t, c, color, held, lane));
  const takes = Math.max(0, ...t.clips.filter((c: Clip) => c.lanes && jam.folds.has(c.id)).map((c: Clip) => c.lanes!.length));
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
              jamFader({
                label: `Pan of ${name}`,
                value: Math.round(t.pan * 100),
                min: -100,
                max: 100,
                step: 1,
                text: (v: number) => panText(v / 100),
                disabled: ro,
                oninput: (v: number) => ((t.pan = v / 100), applyMix()),
                onchange: (v: number) => editTrack(t, { pan: v / 100 })
              }).node
            ),
            ...(ro
              ? []
              : [
                  { text: 'EQ…', icon: 'sliders-vertical', act: () => openEq(dots, t) },
                  { text: 'Mono', icon: 'headphones', toggle: !t.stereo, act: () => editTrack(t, { stereo: !t.stereo }) }
                ]),
            ...(io && !io.querySelector('.jam-route').disabled
              ? [{ text: 'Input…', icon: 'mic', hint: here ? stripName(here) : 'None', act: () => inputMenu(dots, here, (i: Strip | null) => setTrackInput(t, i, jam.armed.has(t.id))) }]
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
function chipButton(t: Track, name: string) {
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
function moveTrack(t: Track, to: number) {
  const ids = jam.song.tracks.map((x: Track) => x.id).filter((id: number) => id !== t.id);
  to = Math.max(0, Math.min(ids.length, to));
  if (jam.song.tracks[to]?.id === t.id) return;
  ids.splice(to, 0, t.id);
  send({ t: 'jam', do: 'order', song: jam.song.id, tracks: ids });
  jamStatus(`“${t.name}” moved to place ${to + 1} of ${ids.length}.`);
}
// A track's EQ (song data: everyone hears it, as its volume and pan): mixer.js eqControls in a popover, live through
// applyMix (pf-host's jam.mix on desktop), sent once let go. The track is looked up by id each time: a song update
// replaces its object while the popover is open.
const eqPop = el('div', { className: 'jam-menu jam-edit', role: 'dialog' });
eqPop.popover = 'auto';
$('jam-dialog').append(eqPop);
function openEq(anchor: HTMLElement, t: Track) {
  const cur = () => jam.song?.tracks.find((x: Track) => x.id === t.id);
  eqPop.setAttribute('aria-label', `EQ of ${t.name}`);
  eqPop.replaceChildren(
    el(
      'div',
      { className: 'pop-body' },
      ...eqControls(
        `EQ of ${t.name}:`,
        () => cur()?.eq,
        (e: any) => {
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
  eqPop.querySelector('.ui-picker')?.focus(); // the high-pass first
}
// ---------- track heights (#745; jam-pass.js HEIGHTS): S M L XL for every track (the segments beside − +, Alt + wheel, Fit
// with Shift+Z), a track's own (its bottom edge dragged, ⋯ > Height), kept per song on this device (jamH:<room>:<song>);
// a song never sized takes Settings > Jam room's default (jamTrackH)
const hKey = () => `jamH:${roomId(state.address!)}:${jam.openId}`;
function heights() {
  if (jam.hFor !== hKey()) Object.assign(jam, { hFor: hKey(), heights: heightsOf(localStorage[hKey()], localStorage.jamTrackH) });
  return jam.heights;
}
const rowH = (t: Track) => heights().tracks[t.id] ?? HEIGHTS[heights().all];
const slotsFor = (t: Track) => (jam.console ? 4 : ({ S: 0, M: 3 }[heightSize(rowH(t))] ?? 4)); // the insert column's (Mix)
function setHeights(all: string, tracks = heights().tracks) {
  jam.heights = { all, tracks };
  localStorage[hKey()] = JSON.stringify(jam.heights);
  renderSong();
}
const setTrackH = (t: Track, h: number | null) => {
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
function heightItem(t: Track) {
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
function sizeDrag(e: PointerEvent, t: Track) {
  if (e.button !== 0) return;
  e.preventDefault();
  const w = jview(),
    y = e.clientY,
    h0 = rowH(t),
    g = e.currentTarget as HTMLElement;
  g.classList.add('on');
  const move = (m: PointerEvent) => {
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
// every track that size, dragged ones too (as Fit); a click on the size already picked counts (a radio sends no change)
hSeg.onclick = (e: MouseEvent) => (e.target as HTMLInputElement).matches('input') && setHeights((e.target as HTMLInputElement).value, {});
$('jam-zoom-out').before(hSeg);
// User settings' Default track height: jam.ts (it's there before a song opens)
// Shift+Z fits every track in the window (outside text fields)
$('jam-dialog').addEventListener('keydown', (e: KeyboardEvent) => {
  if (e.key.toLowerCase() !== 'z' || !e.shiftKey || e.ctrlKey || e.metaKey || e.altKey || !jam.song || (e.target as Element).closest('input, select, textarea, #fx-dialog, .jam-rack-pop')) return;
  e.preventDefault();
  fitAll();
});
export { jamFader, toggle, trackRow, moveTrack, openEq, eqPop, heights, rowH, slotsFor, setHeights, heightItem, hSeg };
