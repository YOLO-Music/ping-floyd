// ---------- a track's Input and Rack (desktop), the input meters, and Mix's insert columns and track racks
import { rtc } from './rtc.js';
import { $, desktop, el } from './app.js';
import { uiToggle, uiRow } from './ui.js';
import { fx, rackBody, nativeState, rackDo, openFx } from './native-strip.js';
import { paintMeter, STRIP_COLORS } from './mixer.js';
import { jam, jamStatus, jview, engineOn } from './jam.js';
import { mixFlips, hasDry, setMix } from './jam-song.js';
import { stripName, recStrips, setTrackInput } from './jam-play.js';
import { openMenu } from './menu.js';
import { renderSong } from './jam-timeline.js';
import type { Track } from './jam-timeline.js';
import type { Clip } from './jam-pass.js';

type Strip = any; // an input strip (rtc.inputs), or a track's stand-in (trackRack)
const STRIP_COLOR: Record<string, string | undefined> = STRIP_COLORS; // a strip's color by its name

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
    const db = rtc.part(m.input)?.level?.().peak ?? -100,
      v = Math.min(1, Math.max(0, (db + 60) / (60 + (m.max ?? 0)))); // −60…0 dBFS (a console strip's: to its fader's top, as the mixer's)
    m.shown = Math.max(v, (m.shown ?? 0) - Math.min(100, now - (m.at ?? now)) * 0.0015); // fast attack, slow fall (as the mixer's)
    m.at = now;
    if (v >= (m.hold ?? 0) || now - m.holdAt > 1000) Object.assign(m, { hold: v, holdAt: now }); // peak hold, 1 s
    if (db >= -0.1) m.clipAt = now;
    if (v > 0 || !m.heard) m.heard = now;
    paintMeter(m, 'drawn', m.shown, (x: number) => m.style.setProperty('--lv', x));
    paintMeter(m, 'peakShown', m.hold, (x: number) => m.style.setProperty('--pk', x));
    m.classList.toggle('clip', now - (m.clipAt ?? -1e9) < 2000); // the lamp holds 2 s
    m.classList.toggle('quiet', now - m.heard > 3000); // armed but silent 3 s: No signal (a wrong input, its fader down)
  }
}
// A strip's input meter (desktop: a track's Input chip, the input menus): its color on the edge; green, amber and red
// segments, the peak hold, the clip lamp; its name, or No signal
function inMeterBox(i: Strip) {
  const name = stripName(i);
  const box = el(
    'div',
    { className: 'jam-in', title: `${name} records onto this track (its level after the fader)` },
    el('div', { className: 'jam-in-meter', ariaHidden: 'true' }, el('i'), el('b'), el('u')),
    el('span', { className: 'jam-in-lamp', ariaHidden: 'true' }),
    el('span', { className: 'jam-route', textContent: `← ${name}` }),
    el('span', { className: 'jam-in-none', textContent: 'No signal', title: `Nothing from ${name} for 3 s: check its input and fader in the Mixer` })
  );
  if (STRIP_COLOR[i.color]) box.style.setProperty('--rc', STRIP_COLOR[i.color]);
  return Object.assign(box, { input: i });
}
// A track's Input and Rack (desktop; Logic's track inspector, Pro Tools' I/O and inserts), under its volume: the Input, a
// chip (its strip's color, name and meter), opens the inputs that can record and picks the one recording onto the track
// (its R arms it); "No input" clears it. Mid-take inputs stay as the take started (pf-host can't re-arm a running take),
// so it's off; the Rack (a Low latency input's) works throughout, as pf-host takes rack changes during a take.
function trackInput(t: Track, name: string, here: Strip, held: boolean, out?: HTMLElement) {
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
  if (STRIP_COLOR[here?.color]) chip.style.setProperty('--rc', STRIP_COLOR[here.color]);
  chip.onclick = () => inputMenu(chip, here, (i: Strip) => setTrackInput(t, i, jam.armed.has(t.id)));
  const box = el('div', { className: 'jam-io' }, ...(out ? [out] : []), chip);
  // a tiny DRY tag while it's armed and its strip also records a dry copy (#639; the strip's DRY chip)
  if (here && jam.armed.has(t.id) && (here.type ? rtc.part(here)?.native?.rack?.dry : here.recordDry))
    box.append(
      el('span', { className: 'ui-chip green jam-dry-tag', title: `${stripName(here)} also records a dry copy` }, 'DRY', el('span', { className: 'sr-only', textContent: ': also records a dry copy' }))
    );
  // Jam: the rack of the Low latency input recording onto it; Mix: the insert column's ⋯ opens the track's own (insertColumn)
  if (!racking() && here && rtc.part(here)?.native?.rack) box.append(rackButton(name, `${stripName(here)}'s rack: its input, amp and effects (the mixer's, here)`, () => here));
  return box;
}
// The inputs that can record, each with its color, live meter and ⚡ LL when Low latency (pf-host's, #645), and "No input"
// (none: off the + Track menu, whose rows are actions, not a choice): a track's Input, + Track's. pick(strip or null).
const inputItems = (cur: Strip, pick: (i: Strip | null) => void, none = true) => [
  ...recStrips().map((i) => ({
    text: stripName(i),
    act: () => pick(i),
    ...(none ? { check: i === cur } : { icon: 'mic' }),
    dot: STRIP_COLOR[i.color] ?? 'var(--line-2)',
    tail: Object.assign(inMeterBox(i), { title: '' }),
    hint: rtc.part(i)?.native ? '⚡ LL' : undefined
  })),
  ...(none ? [{ text: 'No input', act: () => pick(null), check: !cur }] : [])
];
function inputMenu(anchor: HTMLElement, cur: Strip, pick: (i: Strip | null) => void) {
  openMenu(anchor, inputItems(cur, pick));
  jam.meter ||= setInterval(inMeter, 50); // its meters move while it's open
}
// The Rack's popover: the mixer strip's rack (native-strip.js rackBody, its effects dialog opening in the song's dialog),
// made again by every renderMixer (each rack change and pf-host event goes through it), keeping the keyboard where it was
const rackPop = el('div', { className: 'strip-pop jam-rack-pop', role: 'dialog' });
rackPop.popover = 'auto';
$('jam-dialog').append(rackPop);
rackPop.onbeforetoggle = (e: ToggleEvent) => {
  if (e.newState === 'open' && !paintRack(true)) e.preventDefault(); // its input removed, or its interface closed
};
const rackOpener = () => rackPop.label && $('jam-rows').querySelector(`[aria-label="${CSS.escape(rackPop.label)}"]`); // its Rack now (rows are made again)
rackPop.ontoggle = (e: ToggleEvent) => {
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
function rackButton(name: string, title: string, input: () => Strip) {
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
const rackHead = (title: string, rack: any) => {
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
  rackPop.replaceChildren(rackHead(`${stripName(input)}: rack`, rtc.part(input)!.native!.rack), body);
  if (focus) rackPop.querySelector(`[aria-label="${CSS.escape(focus)}"]`)?.focus();
  return true;
}
// A mix track's own rack (#479, #693; desktop, Mix): main's strip on the track, its rack (the track's inserts) saved by
// song and track. It plays the track's clips as recorded, a clip flipped to Dry its dry copy; empty, it passes them
// through. rackBody draws it through a stand-in input (rtc.part finds its part: jam.racks' entry), one per track so an
// open rack stays open across loads.
const trackInputs = new Map();
const racking = () => desktop && !!mixFlips() && engineOn(); // the track racks show: Mix, an interface open
function trackRack(t: Track) {
  const key = `jam-${jam.song.id}-${t.id}`;
  if (!trackInputs.has(key)) trackInputs.set(key, { key, jamTrack: t.id });
  const input = trackInputs.get(key);
  input.jamPart = jam.racks[key] && { input, native: jam.racks[key], level: () => nativeState.levels?.[key] ?? { peak: -100, rms: -100 } };
  return input;
}
// Its level after the inserts and the fader (inMeter paints it, as an input's)
function outMeterBox(t: Track, name: string) {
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
const fxColor = (s: any) => FX_COLORS[[...s.uid].reduce((h, ch) => (h * 31 + ch.charCodeAt(0)) >>> 0, 0) % FX_COLORS.length];
let insDrag: { input: Strip; s: any; side: string; k: number } | null = null; // { input, s, side, k } of the slot being dragged
function insertColumn(t: Track, name: string, max: number) {
  const input = trackRack(t),
    rack = input.jamPart?.native.rack,
    call = window.pingFloyd.native.call,
    oops = (e: Error) => jamStatus(e.message);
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
  const list = [...rack.pre.map((s: any, k: number) => ({ s, side: 'pre', k })), ...(rack.ampOn !== false ? [{ amp: true }] : []), ...rack.post.map((s: any, k: number) => ({ s, side: 'post', k }))];
  const drop = (side: string, index: number) => ({
    ondragover: (e: DragEvent) => insDrag && (e.preventDefault(), (e.currentTarget as HTMLElement).classList.add('drop')),
    ondragleave: (e: DragEvent) => (e.currentTarget as HTMLElement).classList.remove('drop'),
    ondrop: (e: DragEvent) => {
      e.preventDefault();
      const d = insDrag;
      insDrag = null;
      (e.currentTarget as HTMLElement).classList.remove('drop');
      if (!d || d.input !== input) return; // another track's insert: a move is within one rack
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
        ondragstart: (e: DragEvent) => {
          insDrag = { input, s, side, k };
          e.dataTransfer!.setData('text/plain', String(s.slot));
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
  const t = racking() && jam.song?.tracks.find((x: Track) => x.id === rackPop.input.jamTrack),
    input = t && trackRack(t),
    rack = input?.jamPart?.native.rack;
  if (!rack) return (rackPop.matches(':popover-open') && rackPop.hidePopover(), false); // out of Mix, the track or the song gone, the interface closed, or no strip
  const name = t.name || 'the track';
  const focus = rackPop.contains(rackPop.ownerDocument.activeElement) && rackPop.ownerDocument.activeElement.getAttribute('aria-label');
  // Re-amp this track: all its takes with a dry copy here flipped to Dry (#478's flips), so the rack plays those; a
  // setting row (ui.js), its toggle on the right. Only for a track with one.
  const flips = mixFlips() ?? [],
    dryable = t.clips.filter(hasDry).map((c: Clip) => c.id),
    on = dryable.length > 0 && dryable.every((id: number) => flips.includes(id));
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
export type { Strip };
export { inMeter, inMeterBox, trackInput, inputItems, inputMenu, rackPop, paintRack, racking, trackRack, outMeterBox, insertColumn, paintRacks };
