// You (the me-panel by your name): User settings (the gear by your name) and your status (Online, Idle, Do Not Disturb, Invisible, a custom status,
// the DAW you're in). A page module, loaded after dms.ts (split from people.js, S6; load-time code uses only earlier files).
import './dms.js';
import { el, iconOf, state, $, send, setPressed, openWhatsNew, desktop } from './app.js';
import type { Member } from './app.js';
import { uiRow, uiPicker } from './ui.js';
import { paintSwitches, openEmoji } from './chat.js';
import { paintMe } from './voice.js';
import { openMenu } from './menu.js';
import { capital, openProfile } from './profiles.js';

// theme.js's (a classic script: it runs before the modules)
declare const THEMES: Record<string, string>, ACCENTS: Record<string, string>;
declare function themeKey(): string;
declare function schemeOf(t: string): string;
declare function applyTheme(): void;

// ---------- user settings: your own settings in one place (the gear by your name), like Discord's; the profile and keyboard
// shortcuts dialogs stay their own and open from it
// User settings > App, mac: the menu bar item and the Dock icon (main.js placeApp; the Dock icon hides only with the item on)
const paintMenuBar = (m: { noMenuBar?: boolean; noDock?: boolean; dockNote?: string }) => {
  setPressed($('us-menubar'), !m.noMenuBar);
  setPressed($('us-dock'), !m.noDock);
  $('us-dock').disabled = m.noMenuBar; // the Dock icon stays while there's no menu bar item
  $('us-dock-note').firstElementChild.textContent = m.dockNote ?? ''; // #628: macOS's recent apps can still show it (main's dockNote, only as it's turned off). A live region kept in the page, so it's read out
  $('us-dock-open').hidden = !m.dockNote;
};
const menuBar = (changes?: { noMenuBar: boolean; noDock: boolean }) => window.pingFloyd?.menuBar?.(changes).then(paintMenuBar);
$('us-menubar').onclick = () => menuBar({ noMenuBar: $('us-menubar').getAttribute('aria-pressed') === 'true', noDock: false });
$('us-dock').onclick = () => menuBar({ noMenuBar: false, noDock: $('us-dock').getAttribute('aria-pressed') === 'true' });
$('us-dock-open').onclick = () => window.pingFloyd?.openDockSettings?.();
$('me-settings').onclick = () => {
  paintSwitches();
  menuBar();
  $('user-settings').showModal();
};
const fromSettings = (id: string, go?: () => void) =>
  $(id).addEventListener('click', () => {
    $('user-settings').close();
    go?.();
  });
fromSettings('us-profile', openProfile);
fromSettings('us-rename', () => $('me-name').click());
fromSettings('us-mixer', () => $('mixer-open').click());
fromSettings('us-whats-new', openWhatsNew);
fromSettings('keys-open'); // shortcuts.js opens #keys-dialog
// Appearance (theme.js): a gallery of THEMES, each card a mini app in that theme's own tokens (data-theme on it; Follow
// system: Dark and Light, split), and the accent: Default (the theme's own), ACCENTS, or any color from the picker
const themeMini = (t: string) => {
  const m = el(
    'span',
    { className: 'theme-mini' },
    el('span', { className: 'theme-side' }, el('i'), el('i'), el('i')),
    el('span', { className: 'theme-chat' }, el('b', { className: 'theme-av' }), el('i', { className: 'theme-bubble' }), el('i', { className: 'theme-btn' }))
  );
  Object.assign(m.dataset, { theme: t, scheme: schemeOf(t) });
  return m;
};
$('us-themes').append(
  ...Object.entries(THEMES).map(([key, name]) => {
    const radio = el('input', { type: 'radio', name: 'theme', value: key });
    return el(
      'label',
      { className: 'theme-card' },
      radio,
      el('span', { className: 'theme-minis' }, ...(key === 'system' ? ['dark', 'light'] : [key]).map(themeMini)),
      el('span', { textContent: name })
    );
  })
);
$('us-accents').append(
  ...['', ...Object.keys(ACCENTS)].map((key) => {
    const radio = el('input', { type: 'radio', name: 'accent', value: ACCENTS[key] ?? '' });
    radio.setAttribute('aria-label', key ? capital(key) : 'Theme default');
    const swatch = el('label', { className: 'swatch', title: key ? capital(key) : 'Theme default' }, radio);
    if (key) swatch.style.setProperty('--swatch', ACCENTS[key]);
    return swatch;
  }),
  el('label', { className: 'swatch accent-custom', title: 'Custom colour' }, el('input', { id: 'us-accent-custom', type: 'color', ariaLabel: 'Custom accent colour' }))
);
// each in a uiRow (ui.js), where it was: the label and one line, the rest in the ⓘ
for (const [id, label, line, info] of [
  ['us-themes', 'Theme', 'Applies at once, on every device you sign in on', 'Follow system switches between Dark and Light with your computer.'],
  ['us-accents', 'Accent colour', 'Buttons, links and focus rings', 'A colour too light or too dark for the theme is adjusted, so text on it and links stay readable.']
]) {
  const at = $(id).nextSibling;
  at.before(uiRow(label, line, $(id), info));
}
function paintAppearance() {
  const a = localStorage.accent ?? '';
  for (const r of document.getElementsByName('theme') as NodeListOf<HTMLInputElement>) r.checked = r.value === themeKey();
  for (const r of document.getElementsByName('accent') as NodeListOf<HTMLInputElement>) r.checked = r.value === a;
  const custom = !!a && !Object.values(ACCENTS).includes(a);
  $('us-accent-custom').parentElement.classList.toggle('on', custom);
  $('us-accent-custom').parentElement.style.setProperty('--swatch', custom ? a : null);
  if (custom) $('us-accent-custom').value = a;
  const root = document.documentElement.dataset;
  Object.assign(document.querySelector('#us-accents .swatch')!.dataset, { theme: root.theme, scheme: root.scheme }); // shows the theme's own accent
}
$('us-themes').onchange = (e: Event) => {
  const t = (e.target as HTMLInputElement).value;
  if (t === 'dark') delete localStorage.theme;
  else localStorage.theme = t;
  applyTheme();
  paintAppearance();
};
$('us-accents').oninput = (e: Event) => {
  const a = (e.target as HTMLInputElement).value;
  if (a) localStorage.accent = a;
  else delete localStorage.accent;
  applyTheme();
  paintAppearance();
};
paintAppearance();

// ---------- status (#743; rules.js statusOf): the one you choose (Online, Idle, Do Not Disturb, Invisible) and a custom
// status (an emoji and a line), each with a Clear after; idle on its own after 10 minutes without input (the page's, and on
// desktop the whole computer's); and (desktop, opt-in) the DAW that's open: main's `daws` runs a child process, so it's
// asked once a minute, only while the window shows or you're in voice. Sent only on a change. Signed in, they're kept in
// localStorage (sync.js: every device); a guest's last for the session. Do Not Disturb is the existing one (chat.js
// dnd-btn, localStorage.dnd: no sounds or pop-ups). Invisible: others list you under Offline.
const IDLE_MS = 10 * 60000;
const PRESENCE: Record<string, string> = { online: 'Online', idle: 'Idle', dnd: 'Do Not Disturb', offline: 'Offline' }; // presenceOf's, in words
const STATUS_OPTS = [
  { value: 'online', label: 'Online', icon: 'st-online' },
  { value: 'idle', label: 'Idle', desc: 'Shown as away', icon: 'st-idle' },
  { value: 'dnd', label: 'Do Not Disturb', desc: 'No sounds or pop-ups', icon: 'st-dnd' },
  { value: 'invisible', label: 'Invisible', desc: 'Shown as offline', icon: 'st-invisible' }
];
const CLEAR_OPTS = [
  ['never', 'Never'],
  ['30m', '30 minutes'],
  ['1h', '1 hour'],
  ['2h', '2 hours'],
  ['4h', '4 hours'],
  ['today', 'Today']
].map(([value, label]) => ({ value, label, icon: 'timer' }));
let lastInput = Date.now(),
  idle = false,
  daw: string | undefined,
  sentStatus = '';
// presenceUntil stays in localStorage beside dnd: a guest's Do Not Disturb with a Clear after still clears in a later session
const statusStore = () => (localStorage.account ? localStorage : sessionStorage);
const chosen = () => (localStorage.dnd === '1' ? 'dnd' : (statusStore().presence ?? 'online'));
// what others see: an invisible member is offline, as is someone not here
const presenceOf = (m: Member | undefined) => (!m || m.presence === 'invisible' ? 'offline' : (m.presence ?? 'online'));
const statusLine = (m: Member) => [[m.emoji, m.status].filter(Boolean).join(' '), m.activity && `In ${m.activity}`].filter(Boolean).join(' · ');
const shownLine = (m: Member) => (presenceOf(m) === 'offline' ? '' : statusLine(m)); // an invisible one says nothing
// Clear after: a status or custom status past its time goes back to Online, or to none
function expire(now = Date.now()) {
  if (+localStorage.presenceUntil <= now) {
    localStorage.removeItem('presenceUntil');
    statusStore().removeItem('presence');
    if (localStorage.dnd === '1') $('dnd-btn').click();
  }
  if (+statusStore().statusUntil <= now) for (const k of ['statusText', 'statusEmoji', 'statusUntil']) statusStore().removeItem(k);
}
function myStatus() {
  expire();
  const c = chosen();
  return { status: statusStore().statusText, emoji: statusStore().statusEmoji, presence: c !== 'online' ? c : idle ? 'idle' : undefined, activity: daw };
}
function sendStatus(again?: boolean) {
  if (again) sentStatus = ''; // a welcome: a new socket has none
  const st = myStatus();
  paintMe();
  if (!state.joined || JSON.stringify(st) === sentStatus) return;
  sentStatus = JSON.stringify(st);
  send({ t: 'status', ...st });
}
async function statusTick() {
  const away = Math.min(Date.now() - lastInput, desktop ? (await window.pingFloyd.idleTime()) * 1000 : Infinity);
  idle = away >= IDLE_MS;
  // hidden (the tray) and out of voice: not asked, so not claimed (a stale "In Reaper" would mislead)
  if (!desktop || localStorage.activity !== 'on' || (document.hidden && !state.inVoice)) daw = undefined;
  else daw = (await window.pingFloyd.daws().catch(() => []))[0];
  sendStatus();
}
setInterval(statusTick, 60000);
for (const e of ['pointerdown', 'pointermove', 'keydown', 'wheel']) {
  addEventListener(
    e,
    () => {
      lastInput = Date.now();
      if (idle) {
        idle = false;
        sendStatus();
      }
    },
    { capture: true, passive: true }
  );
}
// after chat.js's own handler (it set localStorage.dnd): Do Not Disturb switched in User settings is your status
$('dnd-btn').addEventListener('click', () => {
  statusStore().removeItem('presence');
  localStorage.removeItem('presenceUntil');
  sendStatus();
});
// after: a Clear after choice, or 'keep' (the time it has)
function setPresence(p: string, after: string) {
  const until = p === 'online' ? null : after === 'keep' ? localStorage.presenceUntil : rules.clearAt(after);
  if ((localStorage.dnd === '1') !== (p === 'dnd')) $('dnd-btn').click(); // chat.js's Do Not Disturb
  if (p === 'idle' || p === 'invisible') statusStore().presence = p;
  else statusStore().removeItem('presence');
  if (until) localStorage.presenceUntil = String(until);
  else localStorage.removeItem('presenceUntil');
  sendStatus();
}
function setCustom(text: string, emoji: string, after: string) {
  const until = after === 'keep' ? statusStore().statusUntil : rules.clearAt(after);
  for (const [k, v] of [
    ['statusText', rules.statusOf({ status: text }).status],
    ['statusEmoji', rules.statusOf({ emoji }).emoji],
    ['statusUntil', (text || emoji) && until && String(until)]
  ])
    if (v) statusStore()[k] = v;
    else statusStore().removeItem(k);
  sendStatus();
}
const at = (t: number) => new Date(t).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' });
// a Clear after picker: 'keep' (until <time>) while one is set
const clearPicker = (label: string, until: string | undefined) =>
  uiPicker({ ariaLabel: label }, [...(until ? [{ value: 'keep', label: `Until ${at(+until)}`, icon: 'timer' }] : []), ...CLEAR_OPTS], until ? 'keep' : 'never');
let customClear: any = null,
  statusTyped = false; // the line was edited since the last save: closing saves it (Escape fires no change)
function paintStatusEmoji(e: string | undefined) {
  $('status-emoji').dataset.emoji = e ?? '';
  $('status-emoji').replaceChildren(e ? el('span', { className: 'status-emoji', textContent: e }) : iconOf('smile'));
}
// Your status (#772 j, #654): a menu from your picture, like Discord's: the four presences (Do Not Disturb for a while in its
// submenu), then your custom status and Edit profile. Also from your own right-click menu and User settings (from: under
// that button). The dialog (editStatus) keeps what a menu can't hold: the custom status's field and the Clear after pickers.
function openStatus(from?: HTMLElement) {
  expire();
  const now = chosen(),
    until = localStorage.presenceUntil && `Until ${at(+localStorage.presenceUntil)}`,
    custom = [statusStore().statusEmoji, statusStore().statusText].filter(Boolean).join(' ');
  const pick =
    (p: string, after = 'never') =>
    () =>
      setPresence(p, after);
  const items = STATUS_OPTS.map(({ value, label, desc, icon }) => ({
    text: label,
    desc: (value === now && value !== 'online' && until) || desc,
    icon,
    check: value === now,
    ...(value === 'dnd' ? { sub: [...DND_FOR.map(([after, text]) => ({ text, act: pick('dnd', after) })), '-', { text: 'Custom…', act: () => editStatus('dnd') }] } : { act: pick(value) })
  }));
  openMenu(from instanceof HTMLElement ? from : $('me-pic'), [
    ...items,
    '-',
    { text: custom || 'Set a custom status', icon: 'smile', hint: custom ? 'Edit' : undefined, act: () => editStatus() },
    { text: 'Edit profile', icon: 'user', act: openProfile }
  ]);
}
// Do Not Disturb for a while (#654): CLEAR_AFTER's keys, as the dialog's Clear after
const DND_FOR = [
  ['never', 'Until I turn it off'],
  ['30m', 'For 30 minutes'],
  ['1h', 'For 1 hour'],
  ['2h', 'For 2 hours'],
  ['today', 'Until tomorrow']
];
// The status dialog: the presence with its Clear after, and the custom status (an emoji, a line, its Clear after); p: the
// presence to start on (Do Not Disturb's Custom…, its Clear after then focused)
function editStatus(p?: string) {
  expire();
  if (p && p !== chosen()) setPresence(p, 'never');
  const pick = uiPicker({ ariaLabel: 'Status', className: 'status-pick' }, STATUS_OPTS, chosen());
  const clear = clearPicker('Clear the status after', localStorage.presenceUntil);
  const clearRow = uiRow('Clear after', '', clear);
  const paint = () => (clearRow.hidden = pick.value === 'online');
  pick.onchange = () => {
    setPresence(pick.value, clear.value);
    if (!localStorage.presenceUntil) clear.value = 'never'; // Online dropped the time 'keep' showed
    paint();
  };
  clear.onchange = () => setPresence(pick.value, clear.value);
  paint();
  $('status-presence').replaceChildren(uiRow('Status', '', pick), clearRow);
  customClear?.parentElement.parentElement.remove(); // its row
  customClear = clearPicker('Clear the custom status after', statusStore().statusUntil);
  customClear.onchange = saveCustom;
  $('status-custom').append(uiRow('Clear after', '', customClear));
  $('status-text').value = statusStore().statusText ?? '';
  statusTyped = false;
  paintStatusEmoji(statusStore().statusEmoji);
  if (!$('status-dialog').open) $('status-dialog').showModal();
  if (p) clear.focus();
}
const saveCustom = () => {
  statusTyped = false;
  setCustom($('status-text').value, $('status-emoji').dataset.emoji, customClear.value);
};
$('status-text').onchange = saveCustom;
$('status-text').oninput = () => (statusTyped = true);
$('status-dialog').addEventListener('close', () => statusTyped && saveCustom());
$('status-emoji').onclick = () =>
  openEmoji((e: string) => {
    if (!rules.statusOf({ emoji: e }).emoji) return; // a room's own emoji is a picture: not a status
    paintStatusEmoji(e);
    saveCustom();
  });
$('status-clear').onclick = () => {
  setCustom('', '', 'never');
  editStatus();
};
$('status-profile').onclick = () => {
  $('status-dialog').close();
  openProfile();
};
$('me-pic').onclick = () => openStatus();
fromSettings('us-status', () => openStatus());
$('me-settings').addEventListener('click', () => setPressed($('us-activity'), localStorage.activity === 'on'));
$('us-activity').onclick = () => {
  if (localStorage.activity === 'on') delete localStorage.activity;
  else localStorage.activity = 'on';
  setPressed($('us-activity'), localStorage.activity === 'on');
  statusTick();
};

// the e2e sets these (scripts/e2e-lib.js assigns through set$<name>)
function set$idle(v: boolean) {
  idle = v;
}
function set$lastInput(v: number) {
  lastInput = v;
}
export { PRESENCE, daw, editStatus, fromSettings, idle, lastInput, myStatus, openStatus, presenceOf, sendStatus, set$idle, set$lastInput, setCustom, setPresence, shownLine, statusLine, statusTick };
