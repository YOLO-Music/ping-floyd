// Keybinds (keys.js has the pure helpers): the shortcuts dialog (Ctrl/⌘ + /), the quick switcher (Ctrl/⌘ + K), Alt + ↑ ↓
// through the channels, in-app push-to-talk, the global Mute/Deafen hotkeys (main.js globalShortcut; desktop) and a MIDI
// pedal (Web MIDI; desktop). A page module importing app.js's names, loaded after the jam scripts (closeSong); MAC is sdp.js's.
import './clip.js';
import { MAC } from './sdp.js';
import { comboText, globalOk, comboOf, rank, midiEvent, midiAction, midiText } from './keys.js';
import { $, el, desktop, setPressed, state, applyMicState, iconOf, listKeys, storedJson } from './app.js';
import { dms } from './dms.js';
import { jam, closeSong } from './jam.js';

// ---------- the shortcuts dialog
const keysStatus = (text: string) => {
  $('keys-status').textContent = text;
};
const inField = (e: Event) => !!(e.target as Element).closest?.('input, textarea, select, [contenteditable="true"]');
let recording: { k: string; set: (acc: string) => void } | null = null; // while a key button waits for the new keys
// put focus back on the row control that had it (rows are made again on each change)
function keepFocus(render: () => void) {
  const k = document.activeElement?.dataset.k;
  render();
  const at = (key: string) => document.querySelector<HTMLButtonElement>(`#keys-dialog [data-k="${key}"]`);
  if (k) (at(k)?.disabled ? at(k.replace(/-x$/, '')) : at(k))?.focus(); // a cleared key's × is gone: its key button
}
// a binding's row: its name, a button showing what's bound ([text, what a screen reader says], then verb) and its × (none: onClear)
function bindRow(k: string, label: string, [text, said]: [string, string], verb: string, onclick: () => void, onClear: (() => void) | null | undefined | '', what = 'key') {
  const b = el('button', { type: 'button', textContent: text, onclick });
  b.dataset.k = k;
  b.setAttribute('aria-label', `${label}: ${said}. ${verb}`);
  const x = el('button', { type: 'button', className: 'set-del', textContent: '×', title: 'None', onclick: onClear });
  x.dataset.k = `${k}-x`;
  x.setAttribute('aria-label', `No ${what} for ${label}`);
  x.disabled = !onClear; // nothing set: nothing to clear (hidden, its place kept)
  return el('li', {}, el('span', { className: 'set-name', textContent: label }), b, x);
}
// a key's row: a click waits for the new keys (appKeys)
const keyRow = (k: string, label: string, text: string, onSet: (acc: string) => void, onClear?: (() => void) | null | '') =>
  bindRow(
    k,
    label,
    recording?.k === k ? ['Press keys… (Esc cancels)', 'press the new keys, Escape cancels'] : [text, text],
    'Change',
    () => {
      recording = { k, set: onSet };
      keepFocus(renderKeys);
    },
    onClear
  );

// global hotkeys: main keeps and registers them (userData), the page only shows and changes them
const HOT: Record<string, string> = { mute: 'Mute', deafen: 'Deafen', clip: 'Clip that', overlay: 'Overlay controls' }; // a press clicks #<action>-btn (app.js onTray); overlay's makes the in-game overlay clickable (desktop/overlay.ts)
let hot: { keys: Record<string, string | null>; status: Record<string, string> } = { keys: {}, status: {} };
async function setHot(keys: Record<string, string | null>) {
  try {
    hot = await window.pingFloyd.keys(keys);
  } catch (e) {
    keysStatus((e as Error).message);
  }
  keepFocus(renderKeys);
  const bad = Object.entries(hot.status).filter(([, why]) => why);
  if (bad.length) keysStatus(bad.map(([a, why]) => `${HOT[a]}: ${why}`).join(' '));
}
if (desktop)
  window.pingFloyd
    .keys()
    .then((r: typeof hot) => {
      hot = r;
    })
    .catch(() => {});

function renderKeys() {
  $('keys-list').replaceChildren(
    ...[
      ['CommandOrControl+K', 'Quick switcher: rooms, channels, people, songs (in the message box: add a link)'],
      ['CommandOrControl+B', 'In the message box: bold (I italic, U underline, E code; Shift + X strike, C code block, 9 quote, 7 and 8 lists)'],
      ['Alt+F10', 'In the message box: the formatting bar'],
      ['Alt+Up', 'Previous channel'],
      ['Alt+Down', 'Next channel'],
      ['Alt+Shift+Up', 'Previous channel with unread'],
      ['Alt+Shift+Down', 'Next channel with unread'],
      ['Up', 'In the message box: bring back your earlier messages (Down: newer, Esc: put back)'],
      ['Right', 'On a brought-back message: edit it'],
      ['CommandOrControl+/', 'This list'],
      ['Space', 'In a song: play or stop']
    ].flatMap(([acc, what]) => [el('dt', {}, el('kbd', { textContent: comboText(acc, MAC) })), el('dd', { textContent: what })])
  );
  if (desktop) {
    $('keys-global').replaceChildren(
      ...Object.entries(HOT).map(([a, label]) =>
        keyRow(
          a,
          label,
          comboText(hot.keys[a], MAC),
          (acc: string) => (globalOk(acc) ? setHot({ ...hot.keys, [a]: acc }) : (keysStatus('Use Ctrl, Alt or ⌘ with the key (or F13–F24): it works in every app.'), keepFocus(renderKeys))),
          hot.keys[a] && (() => setHot({ ...hot.keys, [a]: null }))
        )
      )
    );
  }
  // on or off as a switch, like every other setting (off forgets the key, on asks for one), beside its key's button
  const ptt = keyRow('ptt', 'Hold to talk', localStorage.pttKey ? comboText(localStorage.pttKey, MAC) : 'Set key', (acc: string) => {
    localStorage.pttKey = acc;
    keepFocus(renderKeys);
  });
  const sw = el('button', { type: 'button', className: 'btn-ghost btn-icon us-dnd us-sw', title: 'Push-to-talk on or off' });
  sw.dataset.k = 'ptt-sw';
  sw.setAttribute('aria-label', 'Push-to-talk');
  setPressed(sw, !!localStorage.pttKey);
  sw.onclick = () => {
    if (localStorage.pttKey) {
      delete localStorage.pttKey;
      return keepFocus(renderKeys);
    }
    recording = {
      k: 'ptt',
      set: (acc: string) => {
        localStorage.pttKey = acc;
        keepFocus(renderKeys);
      }
    };
    renderKeys();
    document.querySelector('#keys-dialog [data-k="ptt"]')!.focus(); // the button that says "press the new keys"
  };
  ptt.lastChild.replaceWith(sw);
  $('keys-ptt').replaceChildren(ptt);
  renderMidi();
}
function openKeys() {
  if (!$('keys-dialog').open) {
    keysStatus('');
    renderKeys();
    $('keys-dialog').showModal();
  }
  if (desktop) startMidi();
}
$('keys-open').onclick = openKeys;
$('keys-dialog').onclose = () => {
  recording = null;
  learning = null;
};

// ---------- push-to-talk: unmuted while the key (or the pedal) is held, if you were muted
let talking: 'key' | 'pedal' | null = null; // only what pressed it lets go
function pttDown(by: 'key' | 'pedal') {
  if (talking || !state.muted || state.deafened || jam.recMuted) return; // a jam take's mute holds
  talking = by;
  state.muted = false;
  applyMicState(false);
}
function pttUp(by: 'key' | 'pedal') {
  if (talking !== by) return;
  talking = null;
  jam.recMuted = false; // your Mute now (toggleMute's rule): a take's end mustn't undo it
  state.muted = true;
  applyMicState(false);
}
addEventListener('blur', () => pttUp('key')); // the key-up may go to another app

// ---------- the page's keys: this document and the mixer's and the song's own windows (app.js popOut), in the capture
// phase so a held push-to-talk key never reaches the song's Space
function appKeys(e: KeyboardEvent) {
  if (recording) {
    // the shortcuts dialog waits for keys
    if (e.type !== 'keydown') return;
    e.preventDefault();
    e.stopPropagation();
    const cancel = e.key === 'Escape' || e.key === 'Tab',
      acc = cancel ? null : comboOf(e, MAC); // Tab leaves, as it would anywhere
    if (!cancel && !acc) return; // a modifier alone: wait for the key
    const { set } = recording;
    recording = null;
    return acc ? set(acc) : keepFocus(renderKeys);
  }
  const ptt = localStorage.pttKey;
  if (e.type === 'keyup') {
    if (talking === 'key') {
      e.preventDefault();
      pttUp('key');
    }
    return;
  }
  const acc = comboOf(e, MAC),
    popped = e.currentTarget !== document;
  if (ptt && acc === ptt && !(inField(e) && !/(CommandOrControl|Control|Super|Alt)\+/.test(ptt))) {
    // a plain key stays a letter in a text field
    e.preventDefault();
    e.stopPropagation();
    return pttDown('key');
  }
  // in a message box Ctrl/⌘ + K adds a link instead (composer.js)
  if ((acc === 'CommandOrControl+K' && !(e.target as Element).closest?.('.rich')) || acc === 'CommandOrControl+/' || ((e.ctrlKey || e.metaKey) && e.key === '/')) {
    e.preventDefault();
    if (popped) window.pingFloyd?.showWindow(); // the dialogs live in the app's window
    return acc === 'CommandOrControl+K' ? openSwitcher() : openKeys();
  }
  const step = acc && ({ 'Alt+Up': [-1], 'Alt+Down': [1], 'Alt+Shift+Up': [-1, true], 'Alt+Shift+Down': [1, true] } as Record<string, [number, boolean?]>)[acc];
  if (step && !popped && !document.querySelector('dialog:modal') && !(inField(e) && (e.target as HTMLInputElement).value)) {
    e.preventDefault();
    stepChannel(...step);
  }
}
for (const type of ['keydown', 'keyup'] as const) document.addEventListener(type, appKeys, true);

// Alt + ↑ ↓: the text channels, then the open DMs, as the sidebar lists them
// Alt + Shift + ↑ ↓: the same, but only the ones with unread (wrapping round)
function stepChannel(by: number, unreadOnly?: boolean) {
  const list = [...document.querySelectorAll('#channels .channel, #dms .channel.dm')];
  const at = state.dm ? state.channels.length + [...dms.keys()].indexOf(state.dm) : state.channels.indexOf(state.channel);
  if (!unreadOnly) return list[at + by]?.click();
  for (let i = 1; i < list.length; i++) {
    const b = list[(((at + by * i) % list.length) + list.length) % list.length]!;
    if (b.classList.contains('unread')) return b.click();
  }
}

// ---------- quick switcher: what the sidebar and the rail list, ranked by keys.js fuzzy
// a place the switcher can go: its name, what it is, the sidebar's or the rail's button
type Place = { label: string; kind: string; b: HTMLElement };
let found: Place[] = [],
  swPick = 0;
function places(): Place[] {
  const of = (sel: string, kind: string, name: (b: HTMLElement) => string | null | undefined) => [...document.querySelectorAll<HTMLElement>(sel)].map((b) => ({ label: name(b) ?? '', kind, b }));
  return [
    ...of('#channels .channel', 'Text channel', (b) => b.childNodes[1]!.textContent), // after its # icon
    ...of('#dms .channel.dm', 'Direct message', (b) => b.querySelector('.dm-name')!.textContent),
    ...of('#voice-channels .voice-channel', 'Voice channel', (b) => b.textContent),
    ...of('#jams .jam-song', 'Song', (b) => b.querySelector('.jam-song-name')!.textContent!.replace(/^♫ /, '')),
    ...of('#rail-rooms .rail-room', 'Room', (b) => b.getAttribute('aria-label'))
  ];
}
const SWITCH_ICONS: Record<string, string> = { 'Text channel': 'hash', 'Voice channel': 'volume-2', Song: 'music' }; // DMs and rooms: their picture
function switchMark(p: Place) {
  if (SWITCH_ICONS[p.kind]) return iconOf(SWITCH_ICONS[p.kind]);
  const av = p.b.querySelector('.avatar')!.cloneNode(true) as HTMLElement; // the DM's or the rail's
  av.className = 'avatar mini';
  av.setAttribute('aria-hidden', 'true'); // the name says who
  return av;
}
function renderSwitcher() {
  found = rank($('switcher-input').value, places()).slice(0, 30);
  swPick = Math.max(0, Math.min(swPick, found.length - 1));
  $('switcher-list').replaceChildren(
    ...found.map((p, i) => {
      const li = el('li', { id: `switch-${i}`, role: 'option', className: 'suggest-item' }, switchMark(p), el('strong', { textContent: p.label }), el('span', { textContent: p.kind }));
      li.setAttribute('aria-selected', i === swPick);
      li.onclick = () => go(p); // keyboard: the field's ↑ ↓ and Enter (aria-activedescendant)
      return li;
    })
  );
  const input = $('switcher-input');
  if (found.length) input.setAttribute('aria-activedescendant', `switch-${swPick}`);
  else input.removeAttribute('aria-activedescendant');
  $(`switch-${swPick}`)?.scrollIntoView({ block: 'nearest' });
}
function openSwitcher() {
  if ($('switcher').open) return $('switcher-input').select();
  $('switcher-input').value = '';
  swPick = 0;
  renderSwitcher();
  $('switcher').showModal();
}
function go(p: Place) {
  $('switcher').close();
  if (jam.rec && p.kind !== 'Song') return closeSong(); // mid-take: no room reload or voice move; it asks to stop first
  // what covers the sidebar (the docked song, the web app's mixer) closes first; a song goes to openSong as its button does
  document.querySelectorAll<HTMLDialogElement>('dialog:modal').forEach((d) => (d.id === 'jam-dialog' ? p.kind !== 'Song' && closeSong() : d.close()));
  p.b.click();
}
$('switcher-input').oninput = () => {
  swPick = 0;
  renderSwitcher();
};
$('switcher-input').onkeydown = (e: KeyboardEvent) => {
  const to = listKeys(e, found.length, swPick);
  if (to !== undefined) {
    swPick = to;
    renderSwitcher();
  } else if (e.key === 'Enter') {
    e.preventDefault();
    if (found[swPick]) go(found[swPick]);
  }
};

// ---------- MIDI pedal (desktop): Web MIDI keeps delivering with the window in the background (main.js turns renderer
// backgrounding off). Bindings per device name: localStorage.midi = {device, binds: {<name>: {action: 'n0:64' | 'c0:64'}}}.
const PEDAL: Record<string, string> = { mute: 'Mute on/off', ptt: 'Push-to-talk (hold)', play: 'Song: Play/Stop', record: 'Song: Record' };
let midi: MIDIAccess | null = null,
  learning: string | null = null; // the action waiting for a pedal press
let pedal: { device?: string; binds: Record<string, Record<string, string>> } = storedJson('midi', {});
if (typeof pedal.binds !== 'object' || !pedal.binds) pedal = { binds: {} };
const savePedal = () => {
  localStorage.midi = JSON.stringify(pedal);
};
async function startMidi() {
  if (midi || !navigator.requestMIDIAccess) return;
  try {
    midi = await navigator.requestMIDIAccess();
  } catch (e) {
    return keysStatus(`MIDI isn't available: ${(e as Error).message}`);
  }
  midi.onstatechange = listenMidi; // a pedal plugged in or out
  listenMidi();
}
function listenMidi() {
  pttUp('pedal'); // a pedal unplugged (or another picked) mid-hold never sends its up
  for (const input of midi!.inputs.values()) input.onmidimessage = input.name === pedal.device ? gotMidi : null; // a handler opens the port
  keepFocus(renderMidi);
}
function gotMidi(e: MIDIMessageEvent) {
  const binds = (pedal.binds[pedal.device!] ??= {});
  if (learning) {
    const ev = midiEvent(e.data);
    if (!ev?.down) return;
    for (const a of Object.keys(binds)) if (binds[a] === ev.id) delete binds[a]; // one action per pedal
    binds[learning] = ev.id;
    learning = null;
    savePedal();
    return keepFocus(renderMidi);
  }
  const hit = midiAction(e.data, binds);
  if (!hit) return;
  if (hit.action === 'ptt') return hit.down ? pttDown('pedal') : pttUp('pedal');
  if (!hit.down) return;
  if (hit.action === 'mute')
    $('mute-btn').click(); // the tray's and the hotkeys' path
  else if ($('jam-dialog').open) $(hit.action === 'play' ? 'jam-play' : 'jam-rec').click(); // a disabled button does nothing
}
function renderMidi() {
  if (!desktop || !midi) return;
  const names = [...midi.inputs.values()].map((i) => i.name ?? '');
  $('midi-device').replaceChildren(
    new Option('None', ''),
    ...[...new Set([...names, pedal.device].filter((n): n is string => !!n))].map((n) => new Option(names.includes(n) ? n : `${n} (unplugged)`, n))
  );
  $('midi-device').value = pedal.device ?? '';
  const binds = pedal.binds[pedal.device!] ?? {};
  $('keys-midi').replaceChildren(
    ...(pedal.device ? Object.entries(PEDAL) : []).map(([a, label]) =>
      bindRow(
        `midi-${a}`,
        label,
        learning === a ? ['Press the pedal…', 'press the pedal'] : [binds[a] ? midiText(binds[a]) : 'Learn', midiText(binds[a])],
        'Learn',
        () => {
          learning = learning === a ? null : a;
          keepFocus(renderMidi);
        },
        binds[a] &&
          (() => {
            delete binds[a];
            savePedal();
            keepFocus(renderMidi);
          }),
        'pedal'
      )
    )
  );
}
$('midi-device').onchange = (e: Event) => {
  pedal.device = (e.target as HTMLSelectElement).value || undefined;
  learning = null;
  savePedal();
  listenMidi();
};
if (desktop && pedal.device) startMidi(); // the pedal works from launch

// the desktop e2e swaps in a fake MIDI device and resets the pedal
const set$midi = (v: MIDIAccess | null) => (midi = v);
const set$pedal = (v: typeof pedal) => (pedal = v);
export { appKeys, pttUp, found, pedal, hot, go, midi, openKeys, gotMidi, talking, places, recording, openSwitcher, renderSwitcher, set$midi, set$pedal };
