// The effects dialog and Get free effects (native guitar), split from native-strip.ts (its importers still import these
// from there). A page module importing app.js's names; its load-time code wires the dialog (index.html's #fx-dialog).
import './app.js';
import { MAC } from './sdp.js';
import { rtc } from './rtc.js';
import { el, $, iconOf } from './app.js';
import { renderMixer } from './mixer.js';
import { rackDo } from './native-strip.js';
import type { Input } from './mix.js';
import type { Plugin, Rack, Side, Slot } from './native-strip.js';
// ---------- effects (native guitar)
const FREE_EFFECTS = [
  // official download pages, for the empty rack
  ['BYOD (amps and pedals)', 'https://github.com/Chowdhury-DSP/BYOD/releases'],
  ['Dragonfly Reverb', 'https://github.com/michaelwillis/dragonfly-reverb/releases'],
  ['Airwindows Consolidated', 'https://www.airwindows.com/consolidated/'],
  ['Surge XT (its effects)', 'https://surge-synth-team.org/surge-xt/'],
  ['TAL-Chorus-LX', 'https://tal-software.com/products/tal-chorus-lx'],
  ['Valhalla Supermassive', 'https://valhalladsp.com/shop/reverb/valhalla-supermassive/'],
  ['Kilohearts Essentials', 'https://kilohearts.com/products/kilohearts_essentials']
];
// Install free effects: main.js downloads its own pinned list (fx-install.js) into the per-user VST3 folder, then a rescan
const FX_INSTALLS = MAC ? 'BYOD (amps and pedals), ChowTapeModel, Dragonfly Reverb and Surge XT Effects' : 'Dragonfly Reverb and Surge XT Effects';
const fxGet = { busy: false, text: '' }; // its progress or result, on every free-effects box
const freeEffects = () =>
  el(
    'details',
    { className: 'free-fx', open: fxGet.busy || !!fxGet.text },
    el('summary', { textContent: 'Get free effects' }),
    el(
      'p',
      {},
      el('button', { type: 'button', className: 'file-btn', textContent: 'Install free effects', disabled: fxGet.busy, onclick: installFx }),
      ` ${FX_INSTALLS} (chorus, phaser, flanger, delay, reverb…), from their makers, for you only.`
    ),
    el('p', { className: 'fx-status', role: 'status', textContent: fxGet.text }),
    el('p', { textContent: 'More from their sites:' }),
    el('ul', {}, ...FREE_EFFECTS.map(([name, href]) => el('li', {}, el('a', { href, target: '_blank', textContent: name }))))
  );
async function installFx() {
  const show = (text: string) => {
    fxGet.text = text;
    $('mixer')
      .querySelectorAll('.fx-status')
      .forEach((s: Element) => {
        s.textContent = text;
      });
  };
  fxGet.busy = true;
  $('mixer')
    .querySelectorAll('.free-fx button')
    .forEach((b: HTMLButtonElement) => {
      b.disabled = true;
    });
  try {
    const r = await window.pingFloyd.native.installFx(show);
    show(
      [
        r.installed.length && `Installed ${r.installed.join(', ')}: pick one with +.`,
        r.skipped.length && `Already there: ${r.skipped.join(', ')}.`,
        ...r.failed.map((f: string) => `Couldn't install ${f}.`)
      ]
        .filter(Boolean)
        .join(' ')
    );
    if (r.installed.length) await loadFx(true); // the rescan, so + lists them
  } catch (e) {
    show((e as Error).message);
  }
  fxGet.busy = false;
  renderMixer();
}
const fx: { input: Input | null; side: Side; replace: Slot | null; list: Plugin[] | null; home: HTMLElement | null } = { input: null, side: 'pre', replace: null, list: null, home: null }; // the effects dialog: for which strip, side and insert, the dialog it opened in (null: the mixer); list: the scanned effects

function openFx(input: Input, side: Side, replace: Slot | null = null, home: HTMLElement | null = null) {
  const d = $('fx-dialog');
  if (d.open) d.close(); // open in the other window (the mixer's or the song's): one strip's pick at a time
  Object.assign(fx, { input, side, replace, home });
  (home ?? $('mixer')).append(d); // the jam room's rack: a closed mixer shows nothing inside it (back on close)
  $('fx-title').textContent = replace ? `Replace ${replace.name}` : side === 'pre' ? 'Add an effect before the amp' : 'Add an effect after the amp';
  $('fx-search').value = '';
  $('fx-dialog').showModal();
  loadFx(false);
}
async function loadFx(rescan: boolean) {
  $('fx-error').textContent = '';
  if (!fx.list || rescan) {
    $('fx-list').replaceChildren(el('p', { className: 'hint', textContent: 'Looking for your plug-ins…' }));
    const r = await window.pingFloyd.native.call('plugins', { rescan }).catch((e: Error) => ({ error: e.message, plugins: null }));
    fx.list = r.plugins; // the built-ins even when the VST3 scan failed
    $('fx-error').textContent = r.error ?? '';
  }
  drawFx();
}
// a pick: added at the end of its side, or in the replaced insert's place. The old one goes only once the new one
// loaded (a plug-in that fails to load lost it and its settings), unless the side is full.
async function pickFx(p: Plugin) {
  $('fx-dialog').close();
  const { input, side, replace } = fx;
  if (!input) return; // openFx set it
  const rack: Rack | undefined = rtc.part(input)?.native?.rack;
  const index = replace ? rack?.[side].findIndex((s) => s.slot === replace.slot) : 6,
    full = (rack?.[side].length ?? 0) >= 6;
  if (replace && full && !(await rackDo(input, 'remove', { slot: replace.slot }))) return;
  if ((await rackDo(input, 'add', { side, index, uid: p.uid })) && replace && !full) rackDo(input, 'remove', { slot: replace.slot });
}
// the built-in effects first (category Built-in), then the scanned ones grouped by their VST3 category, filtered by the
// search. Each a picker row: an icon, its name over a line (what a built-in does, a plug-in's maker)
const FX_LINES: Record<string, string> = { 'builtin:reverb': 'Puts it in a room', 'builtin:delay': 'Echoes in time', 'builtin:eq': 'Low, mid, high', 'builtin:compressor': 'Evens out the level' };
function drawFx() {
  const q = $('fx-search').value.trim().toLowerCase();
  const kind = (p: Plugin) => p.category.split('|').find((c) => !['Fx', 'Stereo', 'Mono', 'Surround'].includes(c)) ?? 'Other';
  const hits = (fx.list ?? []).filter((p) => `${p.name} ${p.vendor} ${p.category}`.toLowerCase().includes(q));
  const groups = [...Map.groupBy(hits, kind)].sort(([a], [b]) => (b === 'Built-in') - (a === 'Built-in') || a.localeCompare(b));
  $('fx-list').replaceChildren(
    ...groups.map(([group, list]) =>
      el(
        'section',
        {},
        el('h3', { textContent: group }),
        ...list.map((p) =>
          el(
            'button',
            { type: 'button', className: 'fx-pick', ariaLabel: `Add ${p.name}`, onclick: () => pickFx(p) },
            el('span', { className: 'ui-ic' }, iconOf(kind(p) === 'Built-in' ? 'sliders-vertical' : 'audio-lines')),
            el('span', { className: 'ui-txt' }, el('b', { textContent: p.name }), el('small', { textContent: FX_LINES[p.uid] ?? p.vendor }))
          )
        )
      )
    )
  );
  if (fx.list?.every((p) => p.category === 'Built-in') && !q) $('fx-list').append(el('p', { className: 'hint', textContent: 'No VST3 effects found. Install one, then Rescan.' }));
  else if (fx.list && !hits.length) $('fx-list').append(el('p', { className: 'hint', textContent: 'No effect matches.' }));
  if (fx.list) $('fx-list').append(freeEffects()); // Get free effects: at the bottom of the picker (#639)
}
$('fx-search').oninput = drawFx;
$('fx-search').onkeydown = (e: KeyboardEvent) => {
  if (e.key === 'Enter') e.preventDefault();
}; // the dialog form would close
$('fx-rescan').onclick = () => loadFx(true);
$('fx-dialog').addEventListener('close', () => $('fx-dialog').open || $('mixer').contains($('fx-dialog')) || $('mixer').append($('fx-dialog'))); // its home (popMixer takes it along); not once reopened

export { fx, openFx };
