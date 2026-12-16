// The page's core: its elements ($), state, the room message out (send), the phone tabs and drawer, zoom, what's new,
// updates, room addresses, the shared UI helpers (el, icons, toggles, knob) and the pop-out windows. The connection is
// connect.ts, the room switcher rooms.ts. A page module (index.html's order; load-time code uses only earlier files).
import './rtc.js';
import './highlight.js';
import './native-pick.js';
import './keys.js';
import './beth.js';
import './magic.js';
import './alerts.js';
import './clock.js';
import './invite.js';
import './whats-new.js';
import { appKeys, pttUp } from './shortcuts.js';
import { applyVolume, renderVoice } from './voice.js';
import { chatShown } from './chat.js';
import { clipSync } from './clip.js';
import { jam, room } from './jam.js';
import { launchNote, notesSince } from './whats-new.js';
import { rtc } from './rtc.js';
import { stateCue } from './soundboard.js';
import { savedRoom } from './connect.js';
import { openMenu } from './menu.js';
let mixWin: Window | null = null,
  jamWin: Window | null = null,
  shareWin: Window | null = null; // desktop: the mixer's, the song's and a screen share's own windows while open (popOut); same realm, so all code stays here
const $ = (id: string): any => document.getElementById(id) ?? mixWin?.document.getElementById(id) ?? jamWin?.document.getElementById(id);
const PORT = Number(new URLSearchParams(location.search).get('pfPort')) || 7777; // the hosted relay's; main.js adds pfPort only for a test copy shifted by PF_PORT_OFFSET
// The same page runs in the desktop app (preload.js gives window.pingFloyd) and as the web app on the room server,
// for phones: there, desktop-only parts (hosting, zoom, app sound, updates; screen share on phones) are hidden.
const desktop = !!window.pingFloyd;
document.body.classList.toggle('web', !desktop);
const iphone = !desktop && (/iPhone|iPad|iPod/.test(navigator.userAgent) || (/Macintosh/.test(navigator.userAgent) && navigator.maxTouchPoints > 1));
// Phones: the tab bar shows one section at a time (style.css, by body[data-tab]); hidden on wider screens.
document.body.dataset.tab = 'chat';
document.querySelectorAll<HTMLElement>('.tabs button').forEach((b) => {
  b.onclick = () => {
    document.body.dataset.tab = b.dataset.tab;
    document.querySelectorAll('.tabs button').forEach((x) => x.setAttribute('aria-current', x === b));
    openDrawer(false);
  };
});
const showTab = (tab: string) => document.querySelector<HTMLElement>(`.tabs [data-tab="${tab}"]`)!.click(); // phones; it also closes the drawer
// Phones (#649): the Jams tab has the songs (moved from the drawer, which keeps the rooms and channels) and Scheduled jams;
// the top bar keeps ☰, the channel and Search, with Pins, Mentions, Saved and the bell behind ⋯ (a bottom sheet)
const phone = matchMedia('(max-width: 700px), (pointer: coarse) and (max-height: 500px)'); // people.js phoneLayout's query: that module loads after this one
const placeJams = () => (phone.matches ? $('jams-tab').append($('jams')) : $('jams-head').after($('jams')));
placeJams();
phone.addEventListener?.('change', placeJams);
$('jams-events').onclick = () => $('events-btn').click();
$('head-more').onclick = () =>
  openMenu(
    $('head-more'),
    (
      [
        ['pins-btn', 'Pinned messages', 'pin'],
        ['mentions-btn', 'Mentions', 'at-sign'],
        ['saved-btn', 'Saved messages', 'bookmark'],
        ['notify-btn', 'Notifications', 'bell'] // its sheet: the bell's levels and mutes
      ] as const
    )
      .filter(([id]) => !$(id).hidden) // a DM has no bell
      .map(([id, text, icon]) => ({ text, icon, hint: id === 'notify-btn' ? $(id).ariaLabel?.split(': ')[1] : undefined, act: () => $(id).click() })) // the bell's level on its row
  );
// Phones, like Discord's app: a drawer with your rooms (the rail) and the channel list (style.css, body.drawer-open).
// ☰ or a swipe right from the left edge opens it; the scrim, a swipe left or a pick (showTab) closes it.
// Open, what's behind it is inert and the focus goes into it; closed with the focus inside, the focus goes back to ☰.
function openDrawer(open: boolean) {
  const at = document.activeElement,
    inside = document.body.classList.contains('drawer-open') && (!at || at === document.body || at.closest('#rail, #drawer')); // body: a pick redrew its list (showChannel)
  if (open) document.activeElement?.blur(); // the keyboard goes down (typing-open off): a swipe, or a tap on ☰ on an iPhone, keeps the focus
  document.body.classList.toggle('drawer-open', open);
  $('menu-btn').setAttribute('aria-expanded', open);
  document.querySelectorAll('#app > :is(.main, .members, .tabs, .jams-tab), .me-panel').forEach((x) => {
    (x as HTMLElement).inert = open;
  });
  if (open) $('rail').querySelector('button')?.focus();
  else if (inside) $('menu-btn').focus();
}
document.addEventListener('keydown', (e) => {
  if (e.key === 'Escape' && document.body.classList.contains('drawer-open') && !document.querySelector('dialog:modal')) openDrawer(false);
});
$('menu-btn').onclick = () => openDrawer(true);
$('scrim').onclick = () => openDrawer(false);
let swipe: { x: number; y: number } | null = null; // where a touch began: at the left edge, or anywhere while the drawer is open
document.addEventListener(
  'touchstart',
  (e) => {
    const { clientX: x, clientY: y } = e.touches[0];
    swipe = e.touches.length === 1 && (x < 24 || document.body.classList.contains('drawer-open')) ? { x, y } : null;
  },
  { passive: true }
);
document.addEventListener(
  'touchend',
  (e) => {
    const { clientX: x, clientY: y } = e.changedTouches[0];
    const dx = swipe ? x - swipe.x : 0;
    if (Math.abs(dx) > 60 && Math.abs(dx) > Math.abs(y - swipe!.y)) openDrawer(dx > 0); // sideways, not a scroll
    swipe = null;
  },
  { passive: true }
);
// Browsers start sound only from a tap: wake the audio engine on every tap (also after a phone call paused it).
document.addEventListener('pointerdown', () => rtc.asleep || rtc.actx?.resume()); // not one stopMic put to sleep
// Chrome rings a dialog's × when a click opens it (the dialog focuses it as if by keyboard): its ring follows the last input
// instead (style.css .by-pointer); focus still lands on it
document.addEventListener('pointerdown', () => document.documentElement.classList.add('by-pointer'), true);
document.addEventListener(
  'keydown',
  (e) => {
    if (e.key === 'Tab' || !(e.target as Element).closest?.('.composer')) document.documentElement.classList.remove('by-pointer');
  },
  true
); // typing a message isn't moving by keyboard

// a room member as the room's roster sends it (rules.js memberOf): the fields the page reads are named; the rest pass through
type Member = { id: number; name: string; voice?: string | false; admin?: boolean; [k: string]: any };
// The page's state. The room fills most of it from its welcome and later messages (connect.ts handle).
interface State {
  ws: WebSocket | null;
  room?: WebSocket | null; // the socket that joined (pagehide's leave goes on it)
  address?: string; // the room we join or are in (urlFor's address): set by connect and roomShell
  joined: boolean;
  reconnecting?: number; // the seamless reconnect's tries (connect.ts ws.onclose)
  resume?: { id: number; secret: string } | null; // the welcome's: our id back after a reconnect
  retryTimer?: ReturnType<typeof setTimeout>;
  privateWait?: object | null; // a private server's one retry (connect.ts handle 'error')
  privateRetried?: boolean;
  me: number | null;
  byKeys?: string[]; // our ownerKeys' SHA-256s (connect.ts roomKeys)
  mine?: Set<string> | null; // the jam songs and takes we made
  channels: string[];
  channel: string;
  topics?: Record<string, string>;
  history: Record<string, any[]>; // channel -> its messages
  members: Member[];
  rawMembers?: Member[]; // the roster as the room sent it, before ghosts (connect.ts ghosted)
  ghosts?: Map<number, { until: number; m: Member }>;
  ghostTimer?: ReturnType<typeof setTimeout>;
  dm: number | null; // the direct message open (dms.ts openDm): their id
  fileMax?: number; // welcome.fileMax: chat files stored in the room up to this size
  drive?: { linked: boolean; email?: string; error?: string } | null; // the room's Drive (admin.js)
  driveAsked?: boolean;
  offline: Map<string, any> | null; // who -> { who, name, pic, seen }: signed-in accounts not here (#610); null on a host
  inVoice: boolean;
  joiningVoice?: boolean;
  muted: boolean;
  deafened: boolean;
  voiceChannels: string[];
  voice: string | false; // the voice channel we're in (false: none)
  voiceBack?: string | false;
  jamStart?: [any[], string | undefined]; // the welcome's jams, for jam.js once it's in (gotJams)
  speaking: Set<number>;
  pics: Map<number, string>; // member id -> profile picture (data: URL)
  latency: Map<number, number>; // peerId -> one-way ms
  latencyLog: Map<number, { t: number; ms: number }[]>; // peerId -> the last LOG_MS, drawn in the person dialog
  media: Map<string, any>; // streamId -> { el, peerId, stopLevel }
  stopMicLevel: (() => void) | null;
  devices?: MediaDeviceInfo[];
  outputId?: string;
  speaker?: boolean;
  canFlip?: boolean;
  guitarsOff?: boolean;
  apps?: any[];
  board: { name: string; url: string }[]; // the soundboard's sounds
  emoji?: any[]; // the room's own emoji
  ee?: any[];
  open: boolean; // an admin let anyone join without the password (#483): Room settings' switch
  magic: any; // the room's magic words (#721; rules.js magicOf): admins only, asked for on opening Room settings
  babytalk: boolean; // /babytalk (#683): the room turns new messages into baby talk (the 🍼 chip)
  babySeed: number; // and its seed for everyone's babies (#718; profiles.ts babyUrl)
}
const state: State = {
  ws: null,
  joined: false,
  me: null,
  channels: [],
  channel: 'general',
  history: {},
  members: [],
  dm: null,
  offline: null,
  inVoice: false,
  muted: false,
  deafened: false,
  voiceChannels: [],
  voice: false,
  speaking: new Set(),
  pics: new Map(),
  latency: new Map(),
  latencyLog: new Map(),
  media: new Map(),
  stopMicLevel: null,
  open: false,
  magic: null,
  board: [],
  babytalk: false,
  babySeed: 0
};

// joined and connected: not while reconnecting (a message then would be lost; the welcome re-sends what the room must know)
const online = () => !state.reconnecting && state.ws?.readyState === 1;
const send = (msg: object) => online() && (state.ws!.send(JSON.stringify(msg)), true);
const nameOf = (id: number) => state.members.find((m) => m.id === id)?.name ?? 'someone';

// ---------- zoom: the select, or Ctrl/Cmd + = - 0 like Discord ----------
const ZOOMS = [0.67, 0.8, 0.9, 1, 1.1, 1.25, 1.5, 1.75, 2];
const setZoom = (z: number) => {
  window.pingFloyd?.setZoom(z);
  localStorage.zoom = z;
  $('zoom').value = z;
};
$('zoom').append(...ZOOMS.map((z) => new Option(`${Math.round(z * 100)}%`, String(z))));
$('zoom').onchange = (e: Event) => setZoom(Number((e.target as HTMLSelectElement).value));
setZoom(ZOOMS.includes(Number(localStorage.zoom)) ? Number(localStorage.zoom) : 1);
function zoomKeys(e: KeyboardEvent) {
  // also on the mixer's and the song's own windows (popOut)
  if (!(e.ctrlKey || e.metaKey) || e.altKey || !desktop) return; // a browser zooms by itself
  const i = ZOOMS.indexOf(Number(localStorage.zoom));
  const next = ({ '=': i + 1, '+': i + 1, '-': i - 1, 0: ZOOMS.indexOf(1) } as Record<string, number>)[e.key];
  if (next === undefined) return;
  e.preventDefault();
  setZoom(ZOOMS[Math.max(0, Math.min(ZOOMS.length - 1, next))]);
}
document.addEventListener('keydown', zoomKeys);

// ---------- what's new (owner: "visible in the app somewhere after an update but not intrusive") ----------
// localStorage.lastVersion is the version whose notes you've seen. After an update a quiet pill by your name says so until
// you open or dismiss it; a first install (no name yet) just stores it, and dev builds never show it. The notes are
// whats-new.json (scripts/changelog.js writes it at release), shipped with the app: offline too. The decisions: whats-new.js.
let appVersion: string | null = null; // this run's version, once known ('' in a dev build)
function noteVersion(v: string) {
  if (appVersion !== null || !v) return; // the first word only: a later update event repeats it
  appVersion = v === 'dev' ? '' : v;
  const what = launchNote(v, localStorage.lastVersion, !!localStorage.name);
  if (what === 'pill') {
    $('whats-new-open').textContent = `Updated to ${v} · What's new`;
    $('whats-new-pill').hidden = false;
  } else if (what === 'store') localStorage.lastVersion = v;
}
function whatsNewSeen() {
  localStorage.lastVersion = appVersion;
  $('whats-new-pill').hidden = true;
}
// From the pill: the releases since the version you came from; from User settings: all the file has. Text only.
async function openWhatsNew() {
  const from = $('whats-new-pill').hidden ? null : localStorage.lastVersion;
  if (appVersion) whatsNewSeen();
  let all: any[] = [];
  try {
    all = await (await fetch('whats-new.json', { cache: 'no-cache' })).json();
  } catch {}
  $('whats-new-list').replaceChildren(
    ...notesSince(all, appVersion, from).map((n: { version: string; date: string; groups: Record<string, string[]> }) =>
      el(
        'section',
        { className: 'whats-new-rel' },
        el('h3', {}, n.version, ' ', el('small', {}, n.date)),
        ...Object.entries(n.groups).flatMap(([g, items]) => [...(g ? [el('h4', {}, g)] : []), el('ul', {}, ...items.map((t) => el('li', {}, t)))])
      )
    )
  );
  if (!all.length) $('whats-new-list').append(el('p', { className: 'hint' }, 'No release notes here yet.'));
  $('whats-new').showModal();
}
$('whats-new-open').onclick = openWhatsNew;
$('whats-new-x').onclick = whatsNewSeen;

// ---------- updates (main.js checkForUpdates): version, download progress, then a Restart button like Discord's ----------
// On the connect card and in the sidebar footer: someone who can't connect needs the update most.
// main.js's update state (desktop), or the deployed version (web)
type Update = { current: string; dev?: boolean; state?: string; next?: string; percent?: number; reason?: string };
function renderUpdate(u: Update) {
  document.querySelectorAll('.version').forEach((el) => {
    el.textContent = `v${u.current}`;
  });
  noteVersion(u.dev ? 'dev' : u.current);
  // Check for updates by each version: it says Checking… and You're up to date itself; gone while an update is on its way
  document.querySelectorAll<HTMLButtonElement>('.check-update').forEach((b) => {
    b.textContent = u.state === 'checking' ? 'Checking…' : u.state === 'latest' ? "You're up to date" : u.state === 'failed' ? "Couldn't check: try again" : 'Check for updates';
    b.title = u.state === 'failed' ? (u.reason ?? '') : '';
    b.hidden = u.state === 'downloading' || u.state === 'ready';
  });
  document.querySelectorAll('.update').forEach((el) => {
    el.hidden = !u.state || u.state === 'checking' || u.state === 'latest';
    if (u.state === 'downloading') return el.replaceChildren(`Downloading update ${u.next}… ${u.percent}%`);
    if (u.state === 'failed') return el.replaceChildren(`Couldn't check for updates. ${u.reason}`);
    const b = document.createElement('button');
    b.type = 'button'; // the connect card is a form: don't submit it
    b.textContent = u.state === 'ready' ? `Restart to update to ${u.next}` : `Download Ping Floyd ${u.next}`;
    b.onclick = () => window.pingFloyd.installUpdate();
    el.replaceChildren(b);
    if (u.reason) el.append(u.reason); // a Mac that can't update in the app says why (main's own text)
  });
}
window.pingFloyd?.onUpdate(renderUpdate); // the web app is updated by reloading it
// The web app shows the release it was deployed with (stamped by the deploy, like <meta name="build">)
const webVersion = document.querySelector<HTMLMetaElement>('meta[name="version"]')?.content ?? 'dev';
if (!desktop) renderUpdate({ current: webVersion });
// By hand: main checks (its answer comes through onUpdate); the web app looks for a newer deploy and says how it went
let webChecks = 0;
async function checkUpdate() {
  if (desktop) return window.pingFloyd.checkUpdate();
  const n = ++webChecks; // a later click owns the button
  renderUpdate({ current: webVersion, state: 'checking' });
  const found = await checkBuild(true);
  renderUpdate({ current: webVersion, state: found === 'none' ? 'latest' : found === 'failed' ? 'failed' : undefined, reason: "The server didn't answer." });
  if (found === 'none' || found === 'failed') setTimeout(() => n === webChecks && renderUpdate({ current: webVersion }), found === 'none' ? 4000 : 10000);
}
document.querySelectorAll<HTMLButtonElement>('.check-update').forEach((b) => (b.onclick = checkUpdate));

// The web app stays on the deployed version: phones keep tabs for days and can restore one with old files. The deploy
// stamps <meta name="build"> (and ?v= on the script and style links, so a page always gets its own files). When the tab
// comes back (or every 5 min) it checks the live page; on a new build it reloads, rejoining the room, unless that would
// interrupt a call or a half-typed password: then a "tap to reload" button.
// byHand (Check for updates): a dev build checks too (the server it came from serves dev), and it answers what it found.
async function checkBuild(byHand = false): Promise<'none' | 'failed' | 'new' | undefined> {
  const mine = document.querySelector<HTMLMetaElement>('meta[name="build"]')?.content;
  if (desktop || !mine || (mine === 'dev' && !byHand)) return;
  if (!$('web-update').hidden) return 'new'; // its tap to reload is up already
  let live;
  try {
    live = (await (await fetch('/', { cache: 'no-store' })).text()).match(/<meta name="build" content="([^"]+)"/)?.[1];
  } catch {
    return 'failed';
  }
  if (!live) return 'failed';
  if (live === mine) return 'none';
  const typed = $('password').value && $('password').value !== savedRoom($('address').value)?.password; // a saved one comes back
  if (state.inVoice || (!state.joined && typed)) $('web-update').hidden = false;
  else reloadForUpdate();
  return 'new';
}
function reloadForUpdate() {
  if (state.joined) saveRetry(state.address!);
  location.reload();
}
// A reload that rejoins (a dropped connection, an update) is the same session on the same output: it keeps voice, mute,
// deafen and Listen (never restored at launch: Listen on speakers would feed back). Not a take's mute: its end never comes.
function saveRetry(address: string) {
  sessionStorage.retry = JSON.stringify({
    address,
    password: $('password').value,
    voice: state.voice,
    muted: state.muted && !jam.recMuted,
    deafened: state.deafened,
    listen: rtc.inputs.flatMap((x: { listen?: boolean }, i: number) => (x.listen ? [i] : [])),
    mixer: $('mixer').open,
    song: $('jam-dialog').open ? jam.openId : null,
    n: 0
  });
}
$('web-update').onclick = reloadForUpdate;
if (!desktop) {
  document.addEventListener('visibilitychange', () => document.visibilityState === 'visible' && checkBuild());
  addEventListener('pageshow', (e) => e.persisted && checkBuild()); // restored from the back/forward cache
  setInterval(checkBuild, 5 * 60 * 1000);
}

// ---------- room addresses ----------
// The room server (server/), on Cloudflare. The web app uses the server that served it (also wrangler dev).
const SERVER = desktop ? 'wss://ping.shittydev.com' : location.origin.replace(/^http/, 'ws');
// A name is a room on the room server; a dot or colon means a friend hosting (Tailscale or LAN); ws:// is used as is.
const isRoom = (address: string) => !/[.:]/.test(address);
function urlFor(address: string) {
  if (/^wss?:\/\//.test(address)) return address;
  if (isRoom(address)) return `${SERVER}/room/${address.toLowerCase()}`;
  return address.includes(':') ? `ws://${address}` : `ws://${address}:${PORT}`;
}

// A room admin's key, kept per room: the room server knows admins only by it.
const keyFor = (address: string) => `adminKey:${urlFor(address)}`;
// a room's name in any case, or a host's address as typed
const roomId = (address: string) => {
  const a = address.trim();
  return isRoom(a) ? a.toLowerCase() : a;
};

// an element with its properties (textContent, never innerHTML: names and text come from other people) and children
// shortcut: it returns any, as when app.js was JavaScript: the .js files hang their own fields on what it makes (row.input,
// pop.openers); HTMLElementTagNameMap[K] once they're TypeScript
function el(tag: string, props: Record<string, any> = {}, ...children: (Node | string)[]): any {
  const node = Object.assign(document.createElement(tag), props);
  node.append(...children);
  return node;
}
// a JSON value kept in storage (localStorage, or sessionStorage), or fallback when it's missing or not JSON
function storedJson(key: string, fallback: any, store = localStorage): any {
  try {
    return JSON.parse(store[key]) ?? fallback;
  } catch {
    return fallback;
  }
}
// a search box that runs after a pause in typing (searches are rationed on the room server), and at once on Enter
function searchBox(input: HTMLInputElement, run: () => void, ms: number) {
  let timer: ReturnType<typeof setTimeout> | undefined;
  input.oninput = () => {
    clearTimeout(timer);
    timer = setTimeout(run, ms);
  };
  input.onkeydown = (e: KeyboardEvent) => {
    if (e.key !== 'Enter') return;
    e.preventDefault(); // the dialog form would close
    clearTimeout(timer);
    run();
  };
}
// ↑ ↓ through a list of n (wrapping): the new pick, or undefined for any other key
function listKeys(e: KeyboardEvent, n: number, pick: number) {
  if (e.key !== 'ArrowDown' && e.key !== 'ArrowUp') return;
  e.preventDefault();
  return n ? (pick + (e.key === 'ArrowDown' ? 1 : n - 1)) % n : pick;
}

// A round dial, like a DAW's pan knob: an arc from 12 o'clock to the value and a pointer, shaped like the sliders (integers min..max, 0 = centre).
// Drag up or down (Shift: fine), wheel while focused, arrows (Shift: 1), Page Up/Down, Home/End, double-click: centre.
// live(v) on every change; done(v) on release, and 300 ms after the last key or wheel notch (one edit, not a flood).
function knob(cls: string, min: number, max: number, value: number, aria: string, text: (v: number) => string, live: (v: number) => void, done: (v: number) => void, ro?: boolean) {
  const NS = 'http://www.w3.org/2000/svg',
    svg = (tag: string, attr: Record<string, string | number>, ...kids: Node[]) => {
      const n = document.createElementNS(NS, tag);
      for (const k in attr) n.setAttribute(k, String(attr[k]));
      n.append(...kids);
      return n;
    };
  const ptr = svg('line', { class: 'k-ptr', x1: 14, y1: 14, x2: 14, y2: 5 }),
    arc = svg('path', { class: 'k-val', fill: 'none' }),
    tip = el('span', { className: 'knob-tip' });
  const k = el(
    'div',
    { className: `${cls} knob`, tabIndex: ro ? -1 : 0 },
    svg('svg', { viewBox: '0 0 28 28', 'aria-hidden': 'true' }, svg('circle', { class: 'k-body', cx: 14, cy: 14, r: 13 }), arc, ptr),
    tip
  );
  k.setAttribute('role', 'slider');
  k.setAttribute('aria-label', aria);
  k.setAttribute('aria-valuemin', min);
  k.setAttribute('aria-valuemax', max);
  if (ro) k.setAttribute('aria-disabled', 'true');
  let v = value,
    moved = false,
    t: ReturnType<typeof setTimeout> | undefined;
  const paint = () => {
    const a = (v / max) * 135,
      at = (d: number) => `${(14 + 10.5 * Math.sin((d * Math.PI) / 180)).toFixed(2)} ${(14 - 10.5 * Math.cos((d * Math.PI) / 180)).toFixed(2)}`;
    k.setAttribute('aria-valuenow', v);
    k.setAttribute('aria-valuetext', (tip.textContent = text(v)));
    ptr.style.transform = `rotate(${a}deg)`;
    arc.setAttribute('d', Math.abs(a) < 0.5 ? '' : `M ${at(0)} A 10.5 10.5 0 0 ${a > 0 ? 1 : 0} ${at(a)}`);
  };
  const set = (n: number) => {
    n = Math.max(min, Math.min(max, Math.round(n)));
    if (n === v) return;
    v = n;
    moved = true;
    paint();
    live(v);
  };
  const end = () => {
    clearTimeout(t);
    if (moved) done(v);
    moved = false;
  };
  const later = () => {
    clearTimeout(t);
    t = setTimeout(end, 300);
  };
  paint();
  if (ro) return k;
  let from: { y: number; v: number } | null = null,
    fine = false;
  k.onpointerdown = (e: PointerEvent) => {
    if (e.button) return;
    k.setPointerCapture(e.pointerId);
    from = { y: e.clientY, v };
    fine = e.shiftKey;
    k.classList.add('drag');
  };
  k.onpointermove = (e: PointerEvent) => {
    if (!from) return;
    if (e.shiftKey !== fine) {
      fine = e.shiftKey;
      from = { y: e.clientY, v };
    } // Shift mid-drag: no jump
    set(from.v + (from.y - e.clientY) * (fine ? 0.2 : 1.4)); // ~140 px for the whole range
  };
  k.onpointerup = k.onpointercancel = () => {
    if (from) {
      from = null;
      k.classList.remove('drag');
      end();
    }
  };
  k.ondblclick = () => {
    set(0);
    end();
  };
  k.addEventListener(
    'wheel',
    (e: WheelEvent) => {
      const d = e.deltaY || e.deltaX; // Shift + wheel and sideways swipes arrive as deltaX
      if (!k.matches(':focus') || !d) return; // otherwise the wheel scrolls the tracks
      e.preventDefault();
      set(v + (d < 0 ? 1 : -1) * (e.shiftKey ? 1 : 5));
      later();
    },
    { passive: false }
  );
  k.onkeydown = (e: KeyboardEvent) => {
    const s = e.shiftKey ? 1 : 5,
      d = ({ ArrowRight: s, ArrowUp: s, ArrowLeft: -s, ArrowDown: -s, PageUp: 25, PageDown: -25 } as Record<string, number>)[e.key];
    if (d) set(v + d);
    else if (e.key === 'Home') set(min);
    else if (e.key === 'End') set(max);
    else return;
    e.preventDefault();
    later();
  };
  return k;
}

function setPressed(btn: Element, on: boolean) {
  btn.setAttribute('aria-pressed', on);
}
// An icon button (sprite in index.html): the label is its tooltip and what screen readers say.
function iconOf(name: string) {
  const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
  svg.setAttribute('class', 'icon');
  svg.setAttribute('aria-hidden', 'true');
  const use = document.createElementNS('http://www.w3.org/2000/svg', 'use');
  use.setAttribute('href', `#i-${name}`);
  svg.append(use);
  return svg;
}
function setIcon<T extends HTMLElement>(btn: T, name: string, label: string): T {
  btn.replaceChildren(iconOf(name));
  btn.dataset.title = btn.dataset.tip = label; // placeVoice puts the title back out of the dock; tip: the dock's tooltip (style.css)
  if (!btn.closest('.call-dock')) btn.title = label; // the dock has its own tooltips (placeVoice)
  btn.setAttribute('aria-label', label);
  return btn;
}
// For toggles: a fixed name (the off one's: "Mute") with aria-pressed for the state; the icon and tooltip show what a click does now
function setToggle(btn: HTMLElement, on: boolean, [onIcon, onTitle]: [string, string], [offIcon, offTitle]: [string, string], label = offTitle) {
  setPressed(btn, on);
  setIcon(btn, on ? onIcon : offIcon, label);
  btn.dataset.title = btn.dataset.tip = on ? onTitle : offTitle; // what a click does, the dock's tooltip too
  if (!btn.closest('.call-dock')) btn.title = btn.dataset.title;
}
// your own Mute: a jam take's end no longer undoes it
function toggleMute() {
  state.muted = !state.muted;
  if (typeof jam === 'object') jam.recMuted = false;
  applyMicState();
  stateCue(state.muted ? 'mute' : 'unmute');
}
// tell: false for push-to-talk's presses (friends' badge would blink with each one: it stays "muted" while you hold the key)
function applyMicState(tell = true) {
  if (tell) sendMic();
  renderVoice(); // your own tile's badge, at once
  rtc.setMicOn(!state.muted && !state.deafened);
  rtc.deaf = state.deafened; // Deafen silences Listen and Solo too
  if (rtc.monitor) rtc.applyMonitor();
  setToggle($('mute-btn'), state.muted || state.deafened, ['mic-off', 'Unmute'], ['mic', 'Mute']);
  setToggle($('deafen-btn'), state.deafened, ['headphone-off', 'Undeafen'], ['headphones', 'Deafen']);
  setPressed($('master-mute'), state.muted || state.deafened);
  setPressed($('ears-deafen'), state.deafened); // My ears' copy
  state.media.forEach(applyVolume);
  room?.paintLock(); // the jam room's "muted in voice while recording"
  clipSync?.(); // the clip buffer hears your mix only as friends do (muted: silence)
  trayState();
}
// Mute and Deafen in the roster, for friends' tiles (rules.js micOf): only taken while in voice, so joinVoice and a resume send it too
const sendMic = () => state.inVoice && send({ t: 'mic', muted: state.muted, deafened: state.deafened });
// main's tray: Mute/Deafen labels, and whether X may restart into a ready update (not in voice)
function trayState() {
  window.pingFloyd?.trayState({ muted: state.muted || state.deafened, deafened: state.deafened, inVoice: state.inVoice });
}
window.pingFloyd?.onTray((what: string) => $(`${what}-btn`).click()); // the tray's Mute/Deafen (and the Clip that hotkey): the buttons' own handlers

// ---------- pop-out windows (desktop: the mixer, the song, a screen share)
// Desktop: a dialog in its own window, to drag anywhere (owner: the mixer, the song). The node moves into an empty
// about:blank window of this page's realm (main.js allows only pf-mixer, pf-jam and pf-share), so rtc, the meters and IPC all stay
// in this page. gone() runs when the window goes (its ×, Alt+F4, quitting): it docks first, so the dialog's close event
// fires in this page. Returns the window, or null.
function popOut(node: HTMLElement, kind: 'mixer' | 'jam' | 'share', title: string, gone: () => void) {
  const w = window.open('', `pf-${kind}`, 'popup'); // main.js gives it its last size and place
  if (!w) return null;
  const d = w.document;
  d.title = `${title} · Ping Floyd`;
  for (const l of document.querySelectorAll('link[rel="stylesheet"]')) d.head.append(Object.assign(d.createElement('link'), { rel: 'stylesheet', href: (l as HTMLLinkElement).href })); // files, not <style>: the CSP
  d.body.className = `${kind}-window`;
  d.documentElement.className = document.documentElement.className; // .mac (sdp.js): its scrollbars too
  Object.assign(d.documentElement.dataset, document.documentElement.dataset); // theme.js: kept in step while it's open
  d.documentElement.style.cssText = document.documentElement.style.cssText; // the accent (theme.js) and chat font
  d.addEventListener('keydown', zoomKeys);
  for (const type of ['keydown', 'keyup'] as const) d.addEventListener(type, appKeys, true); // shortcuts.js: push-to-talk, Ctrl/⌘ + K and /
  w.addEventListener('blur', () => pttUp('key'));
  w.addEventListener('focus', chatShown); // the song's chat counts as read once its window is looked at (chat.js)
  for (const type of ['dragover', 'drop'])
    d.addEventListener(type, (e: Event) => {
      if ((e as DragEvent).dataTransfer?.types.includes('Files')) e.preventDefault();
    }); // a dropped file would open in its place
  d.body.append(document.querySelector('svg.icons')!.cloneNode(true), node); // <use href="#i-…"> finds only its own document's icons
  setZoom(Number(localStorage.zoom) || 1); // its window too (main.js): zoom isn't shared between windows
  // only the current window's: one docked or closed (its ×, Alt+F4) closes late on Linux, maybe after a reopen made a new one
  w.addEventListener('pagehide', () => w.name && { mixer: mixWin, jam: jamWin, share: shareWin }[kind] === w && gone());
  return w;
}
// a popped-out node back into this page and its window w closed
function dock(node: HTMLElement, w: Window | null) {
  if (!w) return;
  w.document.querySelectorAll<HTMLDialogElement>('dialog[open]').forEach((x) => x !== node && x.close()); // else #fx-dialog comes back open (not modal) and showModal throws; ask()'s too
  document.body.append(node, ...w.document.querySelectorAll('#confirm-dialog, #emoji-dialog')); // ask() or openEmoji() may have moved it there
  w.name = ''; // closing takes a while on Linux: a reopen meanwhile must get a new window from window.open('', 'pf-…'), not this one
  w.close();
}
addEventListener('pagehide', () => {
  mixWin?.close();
  jamWin?.close();
  shareWin?.close(); // a reload or quit: main.js closes them too
  // leaving (quit, leave or switch rooms, an update): friends hang up now, not after a reconnect's grace (ghosted)
  if (state.inVoice && state.room?.readyState === 1) state.room.send(JSON.stringify({ t: 'voice', joined: false }));
});

// the e2e sets it back to unknown to replay a launch (web-e2e's what's new checks)
function set$appVersion(v: string | null) {
  appVersion = v;
}
function set$mixWin(v: Window | null) {
  return (mixWin = v);
}
function set$shareWin(v: Window | null) {
  return (shareWin = v);
}
function set$jamWin(v: Window | null) {
  return (jamWin = v);
}
// S4's global bridge, what's left of it (S6): theme.js (a classic script) and the leaf modules Node requires (ui.js,
// composer.js) read these as globals
Object.entries({
  $: { get: () => $ },
  mixWin: { get: () => mixWin },
  jamWin: { get: () => jamWin },
  el: { get: () => el },
  iconOf: { get: () => iconOf },
  setIcon: { get: () => setIcon }
}).forEach(([k, d]) => Object.hasOwn(globalThis, k) || Object.defineProperty(globalThis, k, { ...d, configurable: true }));
export type { Member, State };
export {
  set$appVersion,
  $,
  PORT,
  SERVER,
  appVersion,
  applyMicState,
  checkBuild,
  desktop,
  dock,
  el,
  iconOf,
  iphone,
  isRoom,
  jamWin,
  keyFor,
  knob,
  listKeys,
  mixWin,
  nameOf,
  noteVersion,
  online,
  openDrawer,
  openWhatsNew,
  popOut,
  reloadForUpdate,
  renderUpdate,
  roomId,
  saveRetry,
  searchBox,
  send,
  sendMic,
  set$jamWin,
  set$mixWin,
  set$shareWin,
  setIcon,
  setPressed,
  setToggle,
  setZoom,
  shareWin,
  showTab,
  state,
  storedJson,
  swipe,
  toggleMute,
  trayState,
  urlFor
};
// moved out of app.js (S6): the files not converted yet still import them from here
export { saveRoom, showConnectError, ownerKeysOld, addressError, connect, savedRooms, forgetRoom, copied, savedRoom, renderRooms, invite } from './connect.js';
export { renderRail, toStart, parsed, peeked, unsent, leaveRoom, roomShell } from './rooms.js';
