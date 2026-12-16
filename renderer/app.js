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
import { rtc } from './rtc.js';
import { chatEffects } from './beth.js';
import { muteOn, roomUnread, roomMentions } from './alerts.js';
import { inviteOf, inviteLink } from './invite.js';
import { launchNote, notesSince } from './whats-new.js';
import { notice, renderAdmin, passwordNotice, ask } from './admin.js';
import {
  sendFailed,
  chatNotice,
  paintBaby,
  renderChannels,
  renderMessages,
  restoreDraft,
  loadUnread,
  gotRead,
  gotSongChat,
  breaksBefore,
  gotEcho,
  appendMessage,
  atBottom,
  set$below,
  below,
  set$stuck,
  paintJump,
  sayChat,
  noteChat,
  gotGifs,
  gotPreview,
  gotTyping,
  gotSearch,
  messageUpdate,
  showPins,
  redraw,
  gotSongHistory,
  levelIn,
  chatShown
} from './chat.js';
import { fileSignal } from './files.js';
import { riff } from './riff.js';
import { showMyName, paintOwnAvatar, phoneLayout, sendStatus, gotProfiles, profiles, rosterChanged, renderMembers, ringSync, renderDms, gotProfile, gotDm, gotRing, tint } from './people.js';
import { renderVoiceChannels, joinVoice, voiceThere, sameVoice, renderVoice, applyVolume } from './voice.js';
import { babyFanfare, playCue, bethParty, chocoParty, magicParty, gotSounds, renderBoard, gotSound, stateCue } from './soundboard.js';
import { jam, openSong, closeSong, paintMove, paintPending, gotJamNotice, gotJams, jamVoiceJoined, gotJamRoster, gotJamSong, gotJamTicket } from './jam.js';
import { paintLock } from './jam-timeline.js';
import { togglePlay } from './jam-play.js';
import { syncClock, gotTime, gotClick, gotPlay, together, roomNow } from './together.js';
import { clip, clipAgain, clipSync } from './clip.js';
import { appKeys, pttUp } from './shortcuts.js';
import { gotEvents } from './events.js';
import { roomOwnerKey, roomsGoneUnion } from './sync.js';
import { identityFor, signinHint, signedToast } from './account.js';
let mixWin = null,
  jamWin = null,
  shareWin = null; // desktop: the mixer's, the song's and a screen share's own windows while open (popOut); same realm, so all code stays here
const $ = (id) => document.getElementById(id) ?? mixWin?.document.getElementById(id) ?? jamWin?.document.getElementById(id);
const PORT = Number(new URLSearchParams(location.search).get('pfPort')) || 7777; // the hosted relay's; main.js adds pfPort only for a test copy shifted by PF_PORT_OFFSET
// The same page runs in the desktop app (preload.js gives window.pingFloyd) and as the web app on the room server,
// for phones: there, desktop-only parts (hosting, zoom, app sound, updates; screen share on phones) are hidden.
const desktop = !!window.pingFloyd;
document.body.classList.toggle('web', !desktop);
const iphone = !desktop && (/iPhone|iPad|iPod/.test(navigator.userAgent) || (/Macintosh/.test(navigator.userAgent) && navigator.maxTouchPoints > 1));
// Phones: the tab bar shows one section at a time (style.css, by body[data-tab]); hidden on wider screens.
document.body.dataset.tab = 'chat';
/** @type {NodeListOf<HTMLElement>} */ (document.querySelectorAll('.tabs button')).forEach((b) => {
  b.onclick = () => {
    document.body.dataset.tab = b.dataset.tab;
    document.querySelectorAll('.tabs button').forEach((x) => x.setAttribute('aria-current', x === b));
    openDrawer(false);
  };
});
const showTab = (tab) => document.querySelector(`.tabs [data-tab="${tab}"]`).click(); // phones; it also closes the drawer
// Phones, like Discord's app: a drawer with your rooms (the rail) and the channel list (style.css, body.drawer-open).
// ☰ or a swipe right from the left edge opens it; the scrim, a swipe left or a pick (showTab) closes it.
// Open, what's behind it is inert and the focus goes into it; closed with the focus inside, the focus goes back to ☰.
function openDrawer(open) {
  const at = document.activeElement,
    inside = document.body.classList.contains('drawer-open') && (!at || at === document.body || at.closest('#rail, #drawer')); // body: a pick redrew its list (showChannel)
  if (open) document.activeElement?.blur(); // the keyboard goes down (typing-open off): a swipe, or a tap on ☰ on an iPhone, keeps the focus
  document.body.classList.toggle('drawer-open', open);
  $('menu-btn').setAttribute('aria-expanded', open);
  document.querySelectorAll('#app > :is(.main, .members, .tabs), .me-panel').forEach((x) => {
    /** @type {HTMLElement} */ (x).inert = open;
  });
  if (open) $('rail').querySelector('button')?.focus();
  else if (inside) $('menu-btn').focus();
}
document.addEventListener('keydown', (e) => {
  if (e.key === 'Escape' && document.body.classList.contains('drawer-open') && !document.querySelector('dialog:modal')) openDrawer(false);
});
$('menu-btn').onclick = () => openDrawer(true);
$('scrim').onclick = () => openDrawer(false);
let swipe = null; // where a touch began: at the left edge, or anywhere while the drawer is open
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
    if (Math.abs(dx) > 60 && Math.abs(dx) > Math.abs(y - swipe.y)) openDrawer(dx > 0); // sideways, not a scroll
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
    if (e.key === 'Tab' || !(/** @type {Element} */ (e.target).closest?.('.composer'))) document.documentElement.classList.remove('by-pointer');
  },
  true
); // typing a message isn't moving by keyboard

const state = {
  ws: null,
  joined: false,
  me: null,
  channels: [],
  channel: 'general',
  history: /** @type {Record<string, any[]>} */ ({}), // channel -> its messages
  members: /** @type {any[]} */ ([]),
  dm: /** @type {string | null} */ (null), // the direct message open (people.js openDm): their id
  fileMax: /** @type {number | undefined} */ (undefined), // welcome.fileMax: chat files stored in the room up to this size
  drive: /** @type {{ linked: boolean, email?: string, error?: string } | null | undefined} */ (undefined), // the room's Drive (admin.js)
  offline: /** @type {Map<string, any> | null} */ (null), // who -> { who, name, pic, seen }: signed-in accounts not here (#610); null on a host
  inVoice: false,
  muted: false,
  deafened: false,
  voiceChannels: [],
  voice: /** @type {string | false} */ (false), // the room's voice channels; the one we're in (false: none)
  speaking: new Set(),
  pics: new Map(), // member id -> profile picture (data: URL)
  latency: new Map(), // peerId -> one-way ms
  latencyLog: new Map(), // peerId -> [{ t, ms }] for the last LOG_MS, drawn in the person dialog
  media: new Map(), // streamId -> { el, peerId, stopLevel }
  stopMicLevel: null,
  open: false, // an admin let anyone join without the password (#483): Room settings' switch
  magic: null, // the room's magic words (#721; rules.js magicOf): admins only, asked for on opening Room settings
  babytalk: false, // /babytalk (#683): the room turns new messages into baby talk (the 🍼 chip)
  babySeed: 0 // and its seed for everyone's babies (#718; people.js babyUrl)
};

// joined and connected: not while reconnecting (a message then would be lost; the welcome re-sends what the room must know)
const online = () => !state.reconnecting && state.ws?.readyState === 1;
const send = (msg) => online() && (state.ws.send(JSON.stringify(msg)), true);
const nameOf = (id) => state.members.find((m) => m.id === id)?.name ?? 'someone';

// ---------- zoom: the select, or Ctrl/Cmd + = - 0 like Discord ----------
const ZOOMS = [0.67, 0.8, 0.9, 1, 1.1, 1.25, 1.5, 1.75, 2];
const setZoom = (z) => {
  window.pingFloyd?.setZoom(z);
  localStorage.zoom = z;
  $('zoom').value = z;
};
$('zoom').append(...ZOOMS.map((z) => new Option(`${Math.round(z * 100)}%`, String(z))));
$('zoom').onchange = (e) => setZoom(Number(e.target.value));
setZoom(ZOOMS.includes(Number(localStorage.zoom)) ? Number(localStorage.zoom) : 1);
function zoomKeys(e) {
  // also on the mixer's and the song's own windows (popOut)
  if (!(e.ctrlKey || e.metaKey) || e.altKey || !desktop) return; // a browser zooms by itself
  const i = ZOOMS.indexOf(Number(localStorage.zoom));
  const next = { '=': i + 1, '+': i + 1, '-': i - 1, 0: ZOOMS.indexOf(1) }[e.key];
  if (next === undefined) return;
  e.preventDefault();
  setZoom(ZOOMS[Math.max(0, Math.min(ZOOMS.length - 1, next))]);
}
document.addEventListener('keydown', zoomKeys);

// ---------- what's new (owner: "visible in the app somewhere after an update but not intrusive") ----------
// localStorage.lastVersion is the version whose notes you've seen. After an update a quiet pill by your name says so until
// you open or dismiss it; a first install (no name yet) just stores it, and dev builds never show it. The notes are
// whats-new.json (scripts/changelog.js writes it at release), shipped with the app: offline too. The decisions: whats-new.js.
let appVersion = null; // this run's version, once known ('' in a dev build)
function noteVersion(v) {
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
  let all = [];
  try {
    all = await (await fetch('whats-new.json', { cache: 'no-cache' })).json();
  } catch {}
  $('whats-new-list').replaceChildren(
    ...notesSince(all, appVersion, from).map((n) =>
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
function renderUpdate(u) {
  document.querySelectorAll('.version').forEach((el) => {
    el.textContent = `v${u.current}`;
  });
  noteVersion(u.dev ? 'dev' : u.current);
  document.querySelectorAll('.update').forEach((el) => {
    el.hidden = !u.state;
    if (u.state === 'downloading') return el.replaceChildren(`Downloading update ${u.next}… ${u.percent}%`);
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
if (!desktop) renderUpdate({ current: /** @type {HTMLMetaElement} */ (document.querySelector('meta[name="version"]'))?.content ?? 'dev' });

// The web app stays on the deployed version: phones keep tabs for days and can restore one with old files. The deploy
// stamps <meta name="build"> (and ?v= on the script and style links, so a page always gets its own files). When the tab
// comes back (or every 5 min) it checks the live page; on a new build it reloads, rejoining the room, unless that would
// interrupt a call or a half-typed password: then a "tap to reload" button.
async function checkBuild() {
  const mine = /** @type {HTMLMetaElement} */ (document.querySelector('meta[name="build"]'))?.content;
  if (desktop || !mine || mine === 'dev' || !$('web-update').hidden) return;
  let live;
  try {
    live = (await (await fetch('/', { cache: 'no-store' })).text()).match(/<meta name="build" content="([^"]+)"/)?.[1];
  } catch {
    return;
  }
  if (!live || live === mine) return;
  const typed = $('password').value && $('password').value !== savedRoom($('address').value)?.password; // a saved one comes back
  if (state.inVoice || (!state.joined && typed)) $('web-update').hidden = false;
  else reloadForUpdate();
}
function reloadForUpdate() {
  if (state.joined) saveRetry(state.address);
  location.reload();
}
// A reload that rejoins (a dropped connection, an update) is the same session on the same output: it keeps voice, mute,
// deafen and Listen (never restored at launch: Listen on speakers would feed back). Not a take's mute: its end never comes.
function saveRetry(address) {
  sessionStorage.retry = JSON.stringify({
    address,
    password: $('password').value,
    voice: state.voice,
    muted: state.muted && !jam.recMuted,
    deafened: state.deafened,
    listen: rtc.inputs.flatMap((x, i) => (x.listen ? [i] : [])),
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

// ---------- connect ----------
// The room server (server/), on Cloudflare. The web app uses the server that served it (also wrangler dev).
const SERVER = desktop ? 'wss://ping.shittydev.com' : location.origin.replace(/^http/, 'ws');
$('name').value = localStorage.name ?? '';
$('address').value = localStorage.address ?? '';
if (!desktop) $('address').placeholder = 'your room name, or an invite link';
// Sharing a screen from a browser works on computers; phone browsers can't (no getDisplayMedia, or touch only).
$('share-btn').hidden = !desktop && !(navigator.mediaDevices?.getDisplayMedia && matchMedia('(pointer: fine)').matches);

$('connect-form').onsubmit = (e) => {
  e.preventDefault();
  const address = $('address').value.trim();
  const bad = addressError(address);
  if (bad) return showConnectError(bad);
  stopRetry();
  connect(address);
};
function addressError(address) {
  // also for the room switcher's Join another room
  if (!address) return "Enter a room name or the host's address, or host a server yourself.";
  if (address.includes('#join=')) return "That invite link isn't valid: ask for a new one."; // (a good one fills in the room)
  if (!/[.:]/.test(address) && !/^[a-z0-9-]{1,40}$/i.test(address)) return 'Room names use letters, numbers and dashes (up to 40).';
  // an https page may not open ws://, so a friend's hosted server is out of reach here
  if (!desktop && !isRoom(address)) return "In the browser, join by room name. A server on someone's computer needs the desktop app.";
  return '';
}

$('host-btn').onclick = async () => {
  if (!$('name').reportValidity()) return;
  stopRetry();
  try {
    const { ips } = await window.pingFloyd.startHost($('password').value);
    $('host-ip').textContent = ips[0] ?? 'no network found';
    $('host-info').hidden = false;
    connect('127.0.0.1');
  } catch (e) {
    showConnectError(e.message);
  }
};
$('copy-ip').onclick = () => navigator.clipboard.writeText($('host-ip').textContent);

// Rooms joined on this device, newest first, with the password that worked: the password is typed once, and a room
// is one tap after that. The name stays a free field, so another device (or this one) can join under another name.
// shortcut: the password is kept as typed in localStorage (like the admin key); Forget (×) removes it from this device.
const roomId = (address) => {
  const a = address.trim();
  return isRoom(a) ? a.toLowerCase() : a;
};
function savedRooms() {
  const r = storedJson('rooms', []);
  return Array.isArray(r) ? r : [];
}
const savedRoom = (address) => savedRooms().find((r) => r.address === roomId(address));
function saveRooms(rooms) {
  localStorage.rooms = JSON.stringify(rooms.slice(0, 10));
  renderRooms();
}
const forgetRoom = (address) => {
  delete localStorage[`peek:${urlFor(address)}`];
  // signed in, synced: forgotten on your other devices too (#765); a guest's forgets never reach an account signed in to later
  if (localStorage.account) localStorage.roomsGone = roomsGoneUnion(JSON.stringify([{ address, t: Date.now() }]), localStorage.roomsGone);
  saveRooms(savedRooms().filter((r) => r.address !== address));
};
function saveRoom(address, password) {
  if (address === '127.0.0.1') return; // hosting: friends use this computer's address, not this one
  const top = savedRooms()[0],
    t = top?.address === roomId(address) && top.password === password && top.t ? top.t : Date.now(); // the same room again (a reconnect): nothing new to sync
  saveRooms([{ address: roomId(address), password, t }, ...savedRooms().filter((r) => r.address !== roomId(address))]);
}
function renderRooms() {
  const rooms = savedRooms();
  $('recent').hidden = !rooms.length;
  $('recent-list').replaceChildren(
    ...rooms.map(({ address, password }) => {
      const go = el('button', { type: 'button', className: 'recent-go', title: `Join ${address}` }, roomIcon(address), el('span', { className: 'recent-name', textContent: address }));
      go.onclick = () => {
        $('address').value = address;
        $('password').value = password;
        $('connect-form').requestSubmit();
      };
      const forget = el('button', { type: 'button', className: 'btn-ghost btn-icon', title: 'Forget this room' }, iconOf('x'));
      forget.setAttribute('aria-label', `Forget ${address}`);
      const drop = () => {
        forgetRoom(address);
        if (roomId($('address').value) === address) $('password').value = '';
      };
      // signed in, a forget reaches every device (roomsGone, #765): asked first
      forget.onclick = () => (localStorage.account ? ask(`Forget ${address}? Your signed-in devices drop it and its saved password.`, 'Forget', drop) : drop());
      return el('li', {}, go, forget);
    })
  );
}

function showConnectError(msg) {
  $('connect-error').textContent = msg;
  $('relink').hidden = true; // a private server's Sign in with Discord (handle 'error') shows only with its own message
  $('not-listed').hidden = true; // account.js acctError's card: a join (or its error) replaces it
}
// .joining: while a join runs by itself (launch, reconnect, switch), the card shows only its status and Cancel
const stopRetry = () => {
  state.privateWait = null; // a private server's retry (handle 'error') is off too
  clearTimeout(state.retryTimer);
  delete sessionStorage.retry;
  $('connect').classList.remove('joining');
};
$('connect-cancel').onclick = () => {
  stopRetry();
  sessionStorage.left = 1;
  state.ws?.close();
  state.ws = null;
  showConnectError('');
  $(localStorage.name ? 'address' : 'name').focus();
};

// A name is a room on the room server; a dot or colon means a friend hosting (Tailscale or LAN); ws:// is used as is.
const isRoom = (address) => !/[.:]/.test(address);
function urlFor(address) {
  if (/^wss?:\/\//.test(address)) return address;
  if (isRoom(address)) return `${SERVER}/room/${address.toLowerCase()}`;
  return address.includes(':') ? `ws://${address}` : `ws://${address}:${PORT}`;
}

// A room admin's key, kept per room: the room server knows admins only by it.
const keyFor = (address) => `adminKey:${urlFor(address)}`;
// who made what (jam songs and takes), per install: 32 random url-safe characters; the servers keep only its hash
// this install's ownerKeys from before an account's replaced it (account.js, ≤ 2): what they made stays ours
const ownerKeysOld = () => {
  const a = storedJson('ownerKeysOld', []);
  return Array.isArray(a) ? a.slice(0, 2) : [];
};
const ownerKey = () =>
  (localStorage.ownerKey ??= btoa(String.fromCharCode(...crypto.getRandomValues(new Uint8Array(24))))
    .replace(/\+/g, '-')
    .replace(/\//g, '_'));
// [ownerKey, ...ownerKeysOld] as this room knows them (sync.js roomOwnerKey), and their SHA-256s first (state.byKeys: an
// older server's byKey, jam.js owns)
async function roomKeys(address) {
  const keys = await Promise.all([ownerKey(), ...ownerKeysOld()].map((k) => roomOwnerKey(k, urlFor(address), SERVER)));
  state.byKeys = await Promise.all(keys.map(async (k) => [...new Uint8Array(await crypto.subtle.digest('SHA-256', new TextEncoder().encode(k)))].map((b) => b.toString(16).padStart(2, '0')).join('')));
  return keys;
}

// a saved room typed in: its password filled in (the join screen, the rail's +)
const autofill = (address, password) => {
  $(address).oninput = () => {
    if (pasted($(address), $(password))) return;
    const r = savedRoom($(address).value);
    if (r) $(password).value = r.password;
  };
};
$('password').value = savedRoom($('address').value)?.password ?? '';
autofill('address', 'password');

// Invite links (invite.js). Pasted into a Room box: its room and password (the desktop app's way in). In the web app's
// address: taken out at once (replaceState: not left in the address bar or history), then joined (boot.js launch).
const pasted = (box, pw) => {
  const inv = box.value.includes('#join=') && inviteOf(box.value);
  if (inv) {
    box.value = inv.address;
    pw.value = inv.password;
  }
  return inv;
};
function takeInvite() {
  if (!location.hash.startsWith('#join=')) return null;
  const inv = inviteOf(location.hash);
  history.replaceState(history.state, '', location.pathname + location.search);
  if (!inv) showConnectError("That invite link isn't valid: ask for a new one.");
  return inv;
}
// kept for this tab until launch takes it: a reload first (account.js's settings sync) would otherwise lose it
const invite = takeInvite() ?? JSON.parse(sessionStorage.invite ?? 'null');
if (invite) sessionStorage.invite = JSON.stringify(invite);
addEventListener('hashchange', () => {
  // a link opened in a tab that has the app already
  if (!location.hash.startsWith('#join=')) return;
  if (!state.joined) return location.reload(); // boot.js's launch takes it
  const inv = takeInvite();
  if (inv && inv.address !== roomId(state.address)) switchRoom(inv.address, inv.password);
});
const copied = (link, ok, fail) => navigator.clipboard.writeText(link).then(ok, fail);
$('invite-btn').onclick = () =>
  copied(
    inviteLink(SERVER.replace(/^ws/, 'http'), roomId(state.address), savedRoom(state.address)?.password ?? $('password').value),
    () => notice('Invite link copied. It carries the room password: share it only with friends.'),
    () => notice("Couldn't copy the invite link.")
  );
$('invite-app').onclick = () =>
  copied(
    inviteLink(location.origin, roomId($('address').value), $('password').value),
    () => showConnectError("Copied: paste it into the desktop app's Room box."),
    () => showConnectError("Couldn't copy the invite.")
  );

function connect(address) {
  state.ws?.close(); // an earlier attempt still connecting must not join (or reload us) later
  localStorage.name = $('name').value.trim();
  if (address !== '127.0.0.1') localStorage.address = address;
  showConnectError('Connecting…');
  state.address = address;
  const ws = new WebSocket(urlFor(address));
  state.ws = ws;
  const ping = setInterval(() => ws.readyState === 1 && ws.send('ping'), 30000); // so a quiet connection isn't dropped as idle
  ws.onopen = () =>
    Promise.all([roomKeys(address), identityFor(urlFor(address))]).then(([[own, ...old], identity]) =>
      ws.send(
        JSON.stringify({
          t: 'join',
          v: 2, // the protocol we speak (#544: an invite-only room tells older apps to update)
          name: $('name').value.trim(),
          password: $('password').value,
          key: localStorage[keyFor(address)],
          ownerKey: own,
          ...(old.length && { ownerKeysOld: old }),
          ...(identity && { identity }), // signed in: who we are (#541)
          ...(state.reconnecting && { resume: state.resume })
        })
      )
    ); // resume: our member id back, so calls keyed by it go on
  ws.onmessage = (e) => {
    if (state.ws === ws && e.data !== 'pong') {
      handle(JSON.parse(e.data));
      renderAdmin();
    }
  };
  ws.onclose = () => {
    clearInterval(ping);
    if (state.ws !== ws) return; // replaced by a newer attempt
    if (state.joined) {
      // Seamless reconnect (a room server restart, a network blip): calls are peer to peer and go on, so only the room's
      // socket comes back, in this page, asking for our id back (state.resume); the welcome re-sends what the room forgot.
      // 1, 2, 4 … 60 s, as the retry below.
      if (state.resume) {
        const n = (state.reconnecting = (state.reconnecting ?? 0) + 1);
        $('reconnecting').textContent = 'Reconnecting…'; // (a switch's shell said Connecting to …)
        $('reconnecting').hidden = false;
        state.retryTimer = setTimeout(() => connect(address), Math.min(60, 2 ** (n - 1)) * 1000);
        return;
      }
      // An older server (no resume): start clean: reload, then join again (and rejoin voice) from sessionStorage, which
      // lasts until the app closes.
      saveRetry(address);
      return location.reload();
    }
    let retry = storedJson('retry', null, sessionStorage);
    if (retry?.switch) {
      stopRetry();
      unswitch();
      retry = null;
    } // a failed switch to another room: the join screen, no retrying
    if (retry) {
      const wait = Math.min(60, 2 ** retry.n); // 1, 2, 4 … 60 s, so a server that's down isn't hammered
      sessionStorage.retry = JSON.stringify({ ...retry, n: retry.n + 1 });
      showConnectError(`Could not connect. Trying again in ${wait} s…`);
      state.retryTimer = setTimeout(() => connect(address), wait * 1000);
    } else if ($('connect-error').textContent === 'Connecting…') {
      showConnectError(isRoom(address) ? 'Could not reach the room server. Check your internet connection.' : `Could not reach ${address}. Is the host's app open and Tailscale on?`);
    }
  };
}

function handle(msg) {
  switch (msg.t) {
    case 'error':
      stopRetry();
      if (!state.joined) {
        // a private server (server/accounts.ts isPrivate): signed in, the join's 1 s identity wait may have run out (or held
        // an older token), so once more with a new one and 5 s; then the message, and Host (the desktop's) is the way
        if (msg.code === 'privateServer' && localStorage.account && !state.privateRetried) {
          const address = state.address,
            wait = (state.privateWait = {}); // Cancel, a new Join (stopRetry) or another attempt end the wait
          state.privateRetried = true;
          state.ws = null; // its close neither retries nor says "Could not reach"
          return identityFor(urlFor(address), 5000, true).then((id) => state.privateWait === wait && !state.ws && (id ? connect(address) : handle(msg)));
        }
        state.privateRetried = false;
        unswitch();
        // an account from before #613: Discord linked, its name not kept yet (the identity says relink): a Discord sign-in confirms it
        const relink = msg.code === 'privateServer' && localStorage.account && storedJson('accountIds', {}, sessionStorage)[new URL(urlFor(state.address)).origin]?.relink;
        showConnectError(relink ? 'Sign in with Discord again to confirm your access.' : msg.code === 'privateServer' && !desktop ? `${msg.msg} Host needs the desktop app.` : msg.msg);
        $('relink').hidden = !relink;
        return;
      }
      // removed by an admin: start clean on the join screen, without rejoining
      sessionStorage.removed = msg.msg;
      state.ws = null; // so its close doesn't reconnect
      return location.reload();
    case 'key':
      localStorage[keyFor(state.address)] = msg.key;
      return;
    case 'drive': // the room's Google Drive for jam audio (server/drive.ts): its status, or the sign-in page for an admin
      if (msg.url) {
        // only Google's sign-in, and only after our Link click: a server must not pop pages in our browser
        if (!state.driveAsked || !msg.url.startsWith('https://accounts.google.com/')) return;
        state.driveAsked = false;
        window.open(msg.url, '_blank');
        $('set-drive-go').href = msg.url;
        $('set-drive-go').hidden = false; // desktop: main opens the browser
      } else state.drive = { linked: msg.linked, email: msg.email, error: msg.error };
      paintMove?.(); // an open song's Move to Google Drive button
      paintPending?.(); // a take too big without a Drive: Save to a file, or Upload once one is linked
      return renderAdmin();
    case 'notice':
      if (msg.nonce) sendFailed(msg.nonce); // your message, refused: marked so, with Retry
      gotJamNotice?.(msg.text); // a refused jam change: said in the song too
      chatNotice(msg.text); // a refused message: back in the box
      passwordNotice(msg.text);
      return notice(msg.text);
    case 'open':
      state.open = msg.open === true;
      return;
    case 'babytalk': // /babytalk (#683): the room converts new messages; the chip says so
      if ((msg.on === true) !== state.babytalk) babyFanfare(msg.on === true); // turned on or off live (#726): a join shows just the chip
      state.babytalk = msg.on === true;
      state.babySeed = msg.seed ?? 0; // new each time it's turned on (#718): everyone's babies reshuffle
      return paintBaby();
    case 'read':
      return gotRead(msg.reads); // read state (#744): after a join, and from your other devices
    case 'peek':
      return keepPeek(msg.peek); // after each welcome, and when the password changes (the old key ended)
    case 'channels':
      state.channels = msg.channels;
      state.topics = msg.topics ?? {};
      for (const c of msg.channels) state.history[c] ??= [];
      if (!msg.channels.includes(state.channel)) state.channel = msg.channels[0];
      renderChannels();
      renderMessages();
      return;
    case 'welcome': {
      state.privateRetried = false;
      // a reconnect in this page (ws.onclose) must get our id back, for its secret: calls, DMs and the roster are keyed by
      // it. Anything else (an older server, a secret the room didn't know, a restarted host handing out the same id anew):
      // start clean, as before seamless reconnects
      const back = !!state.reconnecting;
      if (back && !(msg.resumed && msg.id === state.me)) {
        saveRetry(state.address);
        state.ws = null;
        return location.reload();
      }
      state.reconnecting = 0;
      state.room = state.ws; // our joined socket (pagehide; state.ws is nulled before some reloads)
      $('reconnecting').hidden = true;
      state.resume = msg.resume && { id: msg.id, secret: msg.resume }; // a new secret each welcome
      if (msg.key) localStorage[keyFor(state.address)] = msg.key; // a new room: whoever made it is its admin
      saveRoom(state.address, $('password').value);
      signinHint(); // account.js: once, for a guest who used the app before
      delete sessionStorage.left;
      state.joined = true;
      state.drive = null;
      state.open = msg.open === true;
      state.babytalk = msg.babytalk === true;
      state.babySeed = msg.babySeed ?? 0;
      if (isRoom(state.address)) send({ t: 'drive', do: 'status' }); // only the room server has Drive
      state.me = msg.id;
      rtc.myId = msg.id;
      state.channels = msg.channels;
      state.topics = msg.topics ?? {};
      state.history = rules.dict(msg.history); // by channel name: pf:toString/1 or a channel named constructor finds nothing (#765)
      // ids of our own messages, from any visit (chat.js); kept across a reconnect (same install: an open song chat's stay); an older server sends none
      state.mine = msg.mine && new Set([...(state.mine ?? []), ...msg.mine]);
      state.emoji = msg.emoji ?? []; // the room's own emoji, before the messages that use them are drawn
      state.ee = Array.isArray(msg.ee) ? msg.ee : []; // admin.js /ee
      state.magic = null; // magic words (#721): admins ask for them on opening Room settings (again here if it's open: a reconnect)
      if ($('settings-dialog').open) send({ t: 'admin', do: 'magic', op: 'get' });
      restoreDraft(); // a half-typed message and its channel, after a reload
      if (!msg.channels.includes(state.channel)) state.channel = msg.channels[0];
      loadUnread();
      $('connect').hidden = true;
      showConnectError(''); // its "Connecting…" (the card is hidden; a reconnect left it there)
      $('app').hidden = false;
      showMyName($('name').value.trim());
      paintOwnAvatar(); // the name may have been set without an input event (a saved room, a script)
      signedToast(); // account.js: a Discord sign-in or link that finished before this welcome
      $('room-name').textContent = state.address === '127.0.0.1' ? 'Your hosted room' : roomId(state.address);
      document.title = `${$('room-name').textContent} · Ping Floyd`;
      $('invite-btn').hidden = !isRoom(state.address); // an invite opens the room server's rooms: a web page can't reach a host
      renderChannels();
      renderMessages();
      renderRail();
      peekRooms();
      if (!back && !phoneLayout.matches) $('chat-input').focus(); // phones: no keyboard comes up here, and the focus would hide the tabs (typing-open); a reconnect leaves focus where it is
      if (msg.iceServers) rtc.iceServers = msg.iceServers; // the room server's TURN logins
      state.fileMax = msg.fileMax; // chat files stored in the room up to this size (files.js storeFile); a host sends none
      syncClock(); // the room clock (together.js)
      // a reconnect keeps the pictures and profiles of friends not back yet (a restarted room has only those sent again)
      state.pics = new Map([...(back ? state.pics : []), ...Object.entries(msg.pics ?? {}).map(([id, pic]) => /** @type {[number, any]} */ ([Number(id), pic]))]);
      if (localStorage.pic) send({ t: 'avatar', pic: localStorage.pic });
      // signed-in accounts not here (#610); a host sends none (no Guests or Offline there). A long list starts folded.
      state.offline = msg.offline && new Map(msg.offline.map((r) => [r.who, r]));
      if (!back) $('offline-group').open = !(msg.offline?.length > 10);
      sendStatus(true); // people.js: your status line, idle/DND, the DAW you're in
      gotProfiles(back ? { ...Object.fromEntries(profiles), ...msg.profiles } : msg.profiles);
      state.board = msg.board ?? []; // the soundboard
      state.jamStart = [msg.jams ?? [], msg.jamKey]; // the jam room: jam.js may still be loading (it picks this up)
      gotJams?.(...state.jamStart);
      state.voiceChannels = msg.voiceChannels ?? ['lounge']; // an older host has one
      renderVoiceChannels();
      if (back) {
        resumed();
        stopRetry();
        return;
      }
      {
        // rejoin the voice channel we were in (true: an older app's, the first one), after the roster, as muted, deafened
        // and listening as before (saveRetry)
        const { voice: v, muted, deafened, listen = [], mixer, song } = storedJson('retry', {}, sessionStorage);
        Object.assign(state, { muted: !!muted, deafened: !!deafened });
        applyMicState();
        listen.forEach((i) => {
          if (rtc.inputs[i]) rtc.inputs[i].listen = true;
        });
        if (v) setTimeout(() => joinVoice(voiceThere(v) ? v : state.voiceChannels[0])); // a song's jam voice too, if the song is still there
        // the mixer and an open song come back too (desktop: Electron resumes audio without a tap), so monitoring goes on
        if (desktop && song && togglePlay && jam.list.some((s) => s.id === song)) openSong(song); // togglePlay: jam-play.js, the last jam file: openSong needs all three
        if (desktop && mixer) $('mixer-open').click();
      }
      stopRetry();
      return;
    }
    case 'members': {
      for (const m of msg.members) if (m.voice === true) m.voice = state.voiceChannels[0]; // an older host
      jamVoiceJoined?.(state.rawMembers ?? [], msg.members); // "Ann started jamming on …" (jam.js)
      state.rawMembers = msg.members;
      msg = { ...msg, members: ghosted(msg.members, msg.gone) }; // who is reconnecting, as they were
      rosterChanged(msg.members);
      // cues and calls: only people in our own voice channel
      const was = new Set(state.members.filter((m) => sameVoice(m) && m.id !== state.me).map((m) => m.id));
      const now = new Set(msg.members.filter((m) => sameVoice(m) && m.id !== state.me).map((m) => m.id));
      if (state.inVoice && !state.deafened && localStorage.soundJoin !== 'off') {
        if ([...now].some((id) => !was.has(id))) playCue('join');
        else if ([...was].some((id) => !now.has(id))) playCue('leave');
      }
      state.members = msg.members;
      for (const m of state.rawMembers) state.offline?.delete(m.who); // here now (the room's list: a ghosted call-mate who just left is Offline): Online, and not Offline again unless the room says so
      renderMembers();
      renderVoice();
      gotJamRoster?.(); // the record lock (rec)
      clipSync?.(); // the clip buffer runs only while the roster shows it (clip)
      ringSync(); // a ring stops when its caller leaves their channel (people.js)
      // start calls only once the room has us in this channel: it sends this roster to everyone before relaying our
      // offers, so theirs accept them. A roster with us elsewhere (an older one after a quick switch back and forth)
      // makes the others hang up on us, so hang up too, or the next roster would find our stale ends and not redial.
      if (state.inVoice) rtc.syncPeers(sameVoice(msg.members.find((m) => m.id === state.me)) ? [...now] : []);
      return;
    }
    case 'offline': // an account's last device left (#610)
      state.offline?.set(msg.who, msg);
      return renderMembers();
    case 'moved': // our account joined voice on another device (#560): this one leaves voice and stays in the room
      if (state.inVoice) $('leave-btn').click();
      return notice('You joined voice on another device, so you left voice here.');
    case 'avatar':
      if (msg.pic) state.pics.set(msg.id, msg.pic);
      else state.pics.delete(msg.id);
      renderMembers();
      renderVoice();
      renderDms(); // DM rows show their picture too
      return;
    case 'profile':
      return gotProfile(msg);
    case 'chat': {
      const h = (state.history[msg.msg.channel] ??= []); // a song's chat not opened yet (chat.js song chat)
      h.push(msg.msg);
      if (msg.msg.from === state.me) state.mine?.add(msg.msg.id);
      if (h.length > 1000) h.shift(); // the server keeps 1000 too; older ones come from it (search, pins)
      gotSongChat(msg.msg);
      const here = msg.msg.channel === state.channel && !state.dm;
      if (here) $('messages').append(...breaksBefore(msg.msg, h.at(-2), false)); // a new day
      const mine = gotEcho(msg.nonce); // your own: its pending copy goes, this one takes its place (it already rose in)
      const li = here && appendMessage(msg.msg);
      if (li && !mine) {
        $('messages').querySelector('.arrive')?.classList.remove('arrive');
        li.classList.add('arrive');
      } // it rises in (live only; one at a time, so showing the list again replays none but the last)
      if (li && !atBottom()) {
        set$below(below + 1);
        set$stuck(false);
        paintJump();
      } // it came in below the view (a resize scrolls nothing: ask, don't trust stuck)
      if (li) sayChat(msg.msg);
      noteChat(msg.msg);
      for (const fx of chatEffects(msg.msg.text, state.ee, Array.isArray(msg.fx) ? msg.fx : [])) fx.kind === 'beth' ? bethParty(li, fx.text) : fx.kind === 'choco' ? chocoParty() : magicParty(fx.fx); // live messages only, never history; all of them, layered (#718)
      return;
    }
    case 'signal':
      if (msg.data?.file) return fileSignal(msg.from, msg.data.file);
      // calls only with people in our voice channel: anyone else must not get our mic by sending an offer. The room must
      // have us there too: until it does, an offer is a late one from before our switch. The sender as the room has it,
      // never a ghost (someone not back yet can't be sending)
      return sameVoice(state.rawMembers?.find((m) => m.id === msg.from)) && sameVoice(state.members.find((m) => m.id === state.me)) && rtc.handleSignal(msg.from, msg.data);
    case 'gifs':
      return gotGifs(msg);
    case 'preview':
      return gotPreview(msg);
    case 'dm':
      gotEcho(msg.nonce);
      return gotDm(msg.msg);
    case 'ring': // a friend ringing you into voice (people.js)
      return gotRing(msg);
    case 'typing':
      return gotTyping(msg);
    case 'search':
      return gotSearch(msg);
    case 'update':
      return messageUpdate(msg.msg);
    case 'pins':
      return showPins(msg);
    case 'sounds':
      return gotSounds(msg);
    case 'ee':
      state.ee = Array.isArray(msg.ee) ? msg.ee : [];
      return;
    case 'magic': // the room's magic words (#721): to admins only
      state.magic = msg.magic;
      return renderAdmin();
    case 'emoji': // the room's emoji changed: the messages and reactions using one drawn again, in place (the scroll stays)
      state.emoji = msg.emoji;
      if (!state.dm) (state.history[state.channel] ?? []).filter((m) => /:[a-z0-9_]{2,32}:/.test(m.text) || Object.keys(m.reactions ?? {}).some((k) => k[0] === ':')).forEach(redraw);
      return renderAdmin();
    case 'events':
      return gotEvents(msg.events, msg.mine);
    case 'board':
      state.board = msg.sounds;
      return renderBoard();
    case 'sound':
      return gotSound(msg);
    case 'time': // playing together (together.js): the room clock, the click for everyone, a song played for everyone
      return gotTime(msg);
    case 'click':
      return gotClick(msg);
    case 'play':
      return gotPlay(msg);
    case 'jams': // the jam room (jam.js)
      return gotJams?.(msg.jams);
    case 'jamChat': // a song's chat history, on opening it (chat.js)
      return gotSongHistory(msg);
    case 'jamSong':
      return gotJamSong?.(msg);
    case 'jamTicket':
      return gotJamTicket?.(msg);
    case 'voiceChannels':
      state.voiceChannels = msg.voiceChannels;
      if (state.voice && !voiceThere(state.voice)) {
        // ours was deleted: the room has us out of voice
        voiceGone();
      }
      renderVoiceChannels();
      return;
  }
}

rtc.sendSignal = (to, data) => send({ t: 'signal', to, data });

// ---------- seamless reconnect (ws.onclose): after the welcome that gave our id back, the room is told again what it forgot
// (a restarted room knows only its storage: the voice channel, the click, the clip flag, a take's record lock; the welcome
// itself re-sends the picture and profile and re-syncs the clock), and the song we have open is asked for again.
// ours was deleted (the room has us out of voice already)
function voiceGone() {
  $('leave-btn').click();
  notice('Your voice channel was deleted, so you left voice.');
}
const GHOST_MS = 20000; // friends not back yet stay as they were this long (their apps retry after 1, 2, 4 … s)
function resumed() {
  if (jam.rec?.lockMsg) send(jam.rec.lockMsg); // before voice: the roster that has us back in voice has it too
  if (state.voice && !voiceThere(state.voice)) voiceGone();
  else if (state.voice) {
    send({ t: 'voice', joined: true, channel: state.voice, ...(together.click && { click: clickNow() }) });
    sendMic();
    if (clip.on) clipAgain();
  } else send({ t: 'voice', joined: false }); // a Leave while away never reached the room (it may even have handed our old voice back)
  if ($('jam-dialog').open && jam.openId) send({ t: 'jam', do: 'open', song: jam.openId }); // changes made meanwhile
  // The roster fills up again as everyone's app comes back and re-sends its voice: until then everyone is ghosted (ghosted
  // below). Our own clip flag must come from the room (clipAgain).
  const until = Date.now() + GHOST_MS;
  state.ghosts = new Map(state.members.map((m) => [m.id, { until, m: m.id === state.me ? { ...m, voice: state.voice, clip: false } : m }]));
}
// our running click on its own grid, at the bar nearest now: the room takes a start within 10 s (rules.js togetherOf)
function clickNow() {
  const k = together.click,
    bar = (k.beats * 60000) / k.bpm;
  return { bpm: k.bpm, beats: k.beats, id: k.id, at: k.at + Math.round((roomNow() - k.at) / bar) * bar };
}
// A roster (raw, as the room sent it) with ghosts: members not back yet kept as they were, until they are back (in the room,
// and in voice again if they were) or GHOST_MS, so calls, tiles, cues, DMs and badges don't flicker. Ghosted: everyone,
// after our own reconnect; and a friend in our call who drops out of the room while the call itself is still connected
// (their app is reconnecting: an app that leaves says so first, pagehide). A ghost whose call drops, or who never comes
// back, goes: then we hang up on them (an older app, or the fallback reload, comes back under a new id: its ghost goes as soon as its name is back, and it is called anew).
function ghosted(list, gone) {
  const g = (state.ghosts ??= new Map()),
    now = Date.now(),
    raw = new Map(list.map((m) => [m.id, m]));
  const named = new Map(list.map((m) => [m.name.toLowerCase(), m.id])); // names are unique in a room: theirs under another id is them back anew (a reload)
  const up = (id) => rtc.peers.get(id)?.pc.connectionState === 'connected',
    had = g.size;
  g.delete(gone); // kicked or banned: hang up at once
  for (const m of state.members) if (m.id !== state.me && m.id !== gone && sameVoice(m) && !raw.has(m.id) && up(m.id) && !g.has(m.id)) g.set(m.id, { m, until: now + GHOST_MS });
  for (const [id, { m, until }] of g) {
    const r = raw.get(id);
    if ((r && (r.voice || !m.voice)) || (named.get(m.name.toLowerCase()) ?? id) !== id || now > until || (id === state.me ? m.voice !== state.voice : rtc.peers.has(id) && !up(id))) g.delete(id); // ours: we left or switched meanwhile
  }
  clearTimeout(state.ghostTimer);
  // looked at again each second while any is left: a call that dropped (they quit, or were kicked) ends the ghost
  if (g.size) state.ghostTimer = setTimeout(() => handle({ t: 'members', members: state.rawMembers }), 1000);
  // all back: an offer made while the room was away never arrived (a share started meanwhile): again
  else if (had) rtc.peers.forEach((p) => p.pc.signalingState === 'have-local-offer' && rtc.sendSignal(p.id, { description: p.pc.localDescription }));
  return g.size ? [...list.filter((m) => !g.has(m.id)), ...[...g.values()].map((x) => x.m)].sort((a, b) => a.id - b.id) : list; // join order, as the servers send it
}

// ---------- room switcher: your rooms in a rail like Discord's servers (computers), in the drawer (phones) ----------
// Switching reloads into the other room through the reconnect path (sessionStorage.retry), so nothing of this room
// (call, peers, media) is torn down by hand. A failed switch lands on the join screen with that room filled in.
// Sorted by name, not newest first like the join screen: the rail would reshuffle on every switch.
function renderRail() {
  const here = roomId(state.address);
  $('rail-rooms').replaceChildren(
    ...savedRooms()
      .sort((a, b) => a.address.localeCompare(b.address))
      .map(({ address }) => {
        const b = el('button', { type: 'button', className: 'rail-room', title: `${address} (right-click for more)` }, roomIcon(address));
        b.setAttribute('aria-label', address);
        b.setAttribute('aria-current', address === here);
        const muted = muteOn(localStorage[`mute:${urlFor(address)}`]);
        b.classList.toggle('muted', muted); // dimmed
        if (muted) b.setAttribute('aria-label', `${address} (muted)`);
        // what you read there: this device's, and (signed in) the room server's from its peek, the newest winning (#744)
        const u = urlFor(address),
          p = peeked.get(address),
          local = parsed(`seen:${u}`),
          read = local || p?.reads ? { ...local, ...rules.newerReads(local, p?.reads) } : null,
          dot = !muted && address !== here && roomUnread(p?.latest, read, roomLevels(u)),
          n = dot ? roomMentions(p?.mentions, p?.latest, read, roomLevels(u)) : 0;
        b.classList.toggle('unread', dot); // Discord's white pill
        if (n) b.append(el('span', { className: 'rail-count', textContent: n > 99 ? '99+' : String(n) })); // its mentions: the red count on the corner
        if (dot) b.setAttribute('aria-description', n ? `unread, ${n} mention${n > 1 ? 's' : ''}` : 'unread'); // (its label stays the room's name: tests find it by that)
        b.onclick = () => address !== here && switchRoom(address, savedRoom(address)?.password ?? '');
        b.dataset.address = address; // its right-click menu (menu.js roomItems)
        return el('li', {}, b);
      })
  );
}
// Other rooms' unread (only this one is connected): each saved room's newest message time per channel, from its peek
// (the room server's; with the key its welcome gave, never the password), against what this device saw there (seen:<url>).
// Asked only while the window shows: every 5 minutes and on focus, at most once a minute; the server caches answers a minute.
const peeked = new Map(); // address -> its peek: { latest: { channel: ts } } (signed in also reads and mentions, #744)
function keepPeek(key) {
  if (/^[0-9a-f]{64}$/.test(key)) localStorage[`peek:${urlFor(state.address)}`] = key;
} // this room's (its welcome's)
let peekAt = 0;
async function peekRooms() {
  if (document.hidden || !state.joined || Date.now() - peekAt < 60e3) return;
  peekAt = Date.now();
  const was = JSON.stringify([...peeked]);
  for (const { address } of savedRooms()) {
    const u = urlFor(address),
      key = localStorage[`peek:${u}`];
    if (!key || !isRoom(address) || address === roomId(state.address)) continue;
    try {
      // shortcut: the identity rides in the peek URL (an hour, this origin only), so Cloudflare's logs can hold it; a header needs a CORS preflight the peek doesn't answer
      const id = await identityFor(u); // a private server's peeks need an allowed account's, as its joins do
      const r = await fetch(`${u.replace(/^ws/, 'http')}/peek?key=${encodeURIComponent(key)}${id ? `&id=${encodeURIComponent(id)}` : ''}`);
      if (r.status === 403 && (await r.text()) === 'No.') {
        delete localStorage[`peek:${u}`];
        peeked.delete(address);
      } // its password changed: until you join it again
      else if (r.ok) peeked.set(address, await r.json());
    } catch {} // offline: the dots stay as they were
  }
  if (JSON.stringify([...peeked]) !== was) renderRail(); // a re-render drops a focused rail button's focus
}
setInterval(peekRooms, 5 * 60e3);
addEventListener('focus', peekRooms);
const parsed = (k) => {
  try {
    return JSON.parse(localStorage[k] ?? 'null');
  } catch {
    return null;
  }
};
// another room's notification level per channel (chat.js levelOf for this one)
const roomLevels = (u) => {
  const lv = parsed(`notify:${u}`) ?? {};
  return (c) => lv[c] ?? levelIn(localStorage[`notifyRoom:${u}`], localStorage.notify === 'all' ? 'all' : 'mentions');
};
// up to 2 words' first letters and the last digits, so "band" and "band2" differ: "B", "B2"; "movie-night-3": "MN3"
// a room's letter icon, the same in the rail and the join screen's Your rooms (the button's name says the room)
function roomIcon(address) {
  const av = el('span', { className: 'avatar' }, railLabel(address));
  av.setAttribute('aria-hidden', 'true');
  tint(av, address);
  return av;
}
const railLabel = (address) =>
  address
    .split(/[-._\s]+/)
    .filter((w) => /\D/.test(w))
    .slice(0, 2)
    .map((w) => [...w][0])
    .join('')
    .toUpperCase() + (address.match(/\d+$/)?.[0].slice(-2) ?? '');
function switchRoom(address, password) {
  const go = () => {
    localStorage.address = address; // the join screen shows this room if the switch fails
    sessionStorage.retry = JSON.stringify({ address, password, voice: false, n: 0, switch: true });
    state.ws = null; // so this room's socket closing during the reload doesn't rejoin it (ws.onclose)
    location.reload();
  };
  if (jam.rec) return closeSong(); // mid-take: it asks to stop first (the take is kept and uploads), as the quick switcher does
  const lose = unsent();
  if (state.inVoice || lose) ask(`${state.inVoice ? `You'll leave the call in ${roomId(state.address)}.` : `Switch to ${address}?`}${lose}`, state.inVoice ? 'Leave call' : 'Switch', go);
  else go();
}
// After a switch's reload (theme.js .switching, boot.js) the app shows at once with the new room's name, the rail and a
// "Connecting to …" pill, not the join card: like Discord changing servers (#484). The welcome fills it in.
function roomShell(address) {
  state.address = address; // renderRail's current room (connect sets the same)
  $('connect').hidden = true;
  $('app').hidden = false;
  $('room-name').textContent = roomId(address);
  showMyName($('name').value.trim());
  paintOwnAvatar();
  renderRail();
  $('reconnecting').textContent = `Connecting to ${roomId(address)}…`;
  $('reconnecting').hidden = false;
}
// a switch refused or unreachable: back to the join card, for its error and fields
function unswitch() {
  document.documentElement.classList.remove('switching');
  $('reconnecting').hidden = true;
  $('app').hidden = true;
  $('connect').hidden = false;
}
// what a reload loses that lives only in this page, said in the question
const unsent = () =>
  `${riff.rec || riff.take ? ' Your unsent riff will be lost.' : ''}${clip.grab ? ' Your clip will be lost.' : ''}${jam.uploading.size || jam.queued.size ? " Your take is still uploading: it waits on this computer until you're back in this room." : ''}`;
// Leave: back to the join screen, with no auto-join until the app (or tab) closes or you join again
function leaveRoom() {
  if (jam.rec) return closeSong();
  send({ t: 'leave' }); // the room forgets our account (#610): not listed as Offline
  toStart();
}
// the join screen after a reload: Leave, and a sign-out (account.js signOutHere)
function toStart() {
  stopRetry(); // a switch not joined yet (its shell has Leave) must not rejoin after the reload
  sessionStorage.left = 1;
  state.ws = null;
  location.reload();
}
$('leave-room').onclick = () => (jam.rec ? closeSong() : ask(`Leave ${$('room-name').textContent}?${state.inVoice ? " You'll leave the call too." : ''}${unsent()}`, 'Leave', leaveRoom));
$('rail-add').onclick = () => {
  $('room-form').reset();
  $('room-error').textContent = '';
  $('room-dialog').showModal();
};
$('room-cancel').onclick = () => $('room-dialog').close(); // type="button": Enter submits with the form's first submit button, Join
autofill('room-address', 'room-password');
$('room-form').onsubmit = (e) => {
  e.preventDefault();
  const address = $('room-address').value.trim();
  const bad = addressError(address) || (roomId(address) === roomId(state.address) ? "You're in this room already." : '');
  if (bad) $('room-error').textContent = bad;
  else switchRoom(address, $('room-password').value);
};

function el(tag, props = {}, ...children) {
  const node = Object.assign(document.createElement(tag), props);
  node.append(...children);
  return node;
}
// a JSON value kept in storage (localStorage, or sessionStorage), or fallback when it's missing or not JSON
function storedJson(key, fallback, store = localStorage) {
  try {
    return JSON.parse(store[key]) ?? fallback;
  } catch {
    return fallback;
  }
}
// a search box that runs after a pause in typing (searches are rationed on the room server), and at once on Enter
function searchBox(input, run, ms) {
  let timer = 0;
  input.oninput = () => {
    clearTimeout(timer);
    timer = setTimeout(run, ms);
  };
  input.onkeydown = (e) => {
    if (e.key !== 'Enter') return;
    e.preventDefault(); // the dialog form would close
    clearTimeout(timer);
    run();
  };
}
// ↑ ↓ through a list of n (wrapping): the new pick, or undefined for any other key
function listKeys(e, n, pick) {
  if (e.key !== 'ArrowDown' && e.key !== 'ArrowUp') return;
  e.preventDefault();
  return n ? (pick + (e.key === 'ArrowDown' ? 1 : n - 1)) % n : pick;
}

// A round dial, like a DAW's pan knob: an arc from 12 o'clock to the value and a pointer, shaped like the sliders (integers min..max, 0 = centre).
// Drag up or down (Shift: fine), wheel while focused, arrows (Shift: 1), Page Up/Down, Home/End, double-click: centre.
// live(v) on every change; done(v) on release, and 300 ms after the last key or wheel notch (one edit, not a flood).
function knob(cls, min, max, value, aria, text, live, done, ro) {
  const NS = 'http://www.w3.org/2000/svg',
    svg = (tag, attr, ...kids) => {
      const n = document.createElementNS(NS, tag);
      for (const k in attr) n.setAttribute(k, attr[k]);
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
    t = 0;
  const paint = () => {
    const a = (v / max) * 135,
      at = (d) => `${(14 + 10.5 * Math.sin((d * Math.PI) / 180)).toFixed(2)} ${(14 - 10.5 * Math.cos((d * Math.PI) / 180)).toFixed(2)}`;
    k.setAttribute('aria-valuenow', v);
    k.setAttribute('aria-valuetext', (tip.textContent = text(v)));
    ptr.style.transform = `rotate(${a}deg)`;
    arc.setAttribute('d', Math.abs(a) < 0.5 ? '' : `M ${at(0)} A 10.5 10.5 0 0 ${a > 0 ? 1 : 0} ${at(a)}`);
  };
  const set = (n) => {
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
  let from = null,
    fine = false;
  k.onpointerdown = (e) => {
    if (e.button) return;
    k.setPointerCapture(e.pointerId);
    from = { y: e.clientY, v };
    fine = e.shiftKey;
    k.classList.add('drag');
  };
  k.onpointermove = (e) => {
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
    (e) => {
      const d = e.deltaY || e.deltaX; // Shift + wheel and sideways swipes arrive as deltaX
      if (!k.matches(':focus') || !d) return; // otherwise the wheel scrolls the tracks
      e.preventDefault();
      set(v + (d < 0 ? 1 : -1) * (e.shiftKey ? 1 : 5));
      later();
    },
    { passive: false }
  );
  k.onkeydown = (e) => {
    const s = e.shiftKey ? 1 : 5,
      d = { ArrowRight: s, ArrowUp: s, ArrowLeft: -s, ArrowDown: -s, PageUp: 25, PageDown: -25 }[e.key];
    if (d) set(v + d);
    else if (e.key === 'Home') set(min);
    else if (e.key === 'End') set(max);
    else return;
    e.preventDefault();
    later();
  };
  return k;
}

function setPressed(btn, on) {
  btn.setAttribute('aria-pressed', on);
}
// An icon button (sprite in index.html): the label is its tooltip and what screen readers say.
function iconOf(name) {
  const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
  svg.setAttribute('class', 'icon');
  svg.setAttribute('aria-hidden', 'true');
  const use = document.createElementNS('http://www.w3.org/2000/svg', 'use');
  use.setAttribute('href', `#i-${name}`);
  svg.append(use);
  return svg;
}
function setIcon(btn, name, label) {
  btn.replaceChildren(iconOf(name));
  btn.dataset.title = btn.dataset.tip = label; // placeVoice puts the title back out of the dock; tip: the dock's tooltip (style.css)
  if (!btn.closest('.call-dock')) btn.title = label; // the dock has its own tooltips (placeVoice)
  btn.setAttribute('aria-label', label);
  return btn;
}
// For toggles: a fixed name (the off one's: "Mute") with aria-pressed for the state; the icon and tooltip show what a click does now
function setToggle(btn, on, [onIcon, onTitle], [offIcon, offTitle], label = offTitle) {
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
  paintLock?.(); // the jam room's "muted in voice while recording"
  clipSync?.(); // the clip buffer hears your mix only as friends do (muted: silence)
  trayState();
}
// Mute and Deafen in the roster, for friends' tiles (rules.js micOf): only taken while in voice, so joinVoice and a resume send it too
const sendMic = () => state.inVoice && send({ t: 'mic', muted: state.muted, deafened: state.deafened });
// main's tray: Mute/Deafen labels, and whether X may restart into a ready update (not in voice)
function trayState() {
  window.pingFloyd?.trayState({ muted: state.muted || state.deafened, deafened: state.deafened, inVoice: state.inVoice });
}
window.pingFloyd?.onTray((what) => $(`${what}-btn`).click()); // the tray's Mute/Deafen (and the Clip that hotkey): the buttons' own handlers

// ---------- pop-out windows (desktop: the mixer, the song, a screen share)
// Desktop: a dialog in its own window, to drag anywhere (owner: the mixer, the song). The node moves into an empty
// about:blank window of this page's realm (main.js allows only pf-mixer, pf-jam and pf-share), so rtc, the meters and IPC all stay
// in this page. gone() runs when the window goes (its ×, Alt+F4, quitting): it docks first, so the dialog's close event
// fires in this page. Returns the window, or null.
function popOut(node, kind, title, gone) {
  const w = window.open('', `pf-${kind}`, 'popup'); // main.js gives it its last size and place
  if (!w) return null;
  const d = w.document;
  d.title = `${title} · Ping Floyd`;
  for (const l of document.querySelectorAll('link[rel="stylesheet"]')) d.head.append(Object.assign(d.createElement('link'), { rel: 'stylesheet', href: /** @type {HTMLLinkElement} */ (l).href })); // files, not <style>: the CSP
  d.body.className = `${kind}-window`;
  d.documentElement.className = document.documentElement.className; // .mac (sdp.js): its scrollbars too
  Object.assign(d.documentElement.dataset, document.documentElement.dataset); // theme.js: kept in step while it's open
  d.documentElement.style.cssText = document.documentElement.style.cssText; // the accent (theme.js) and chat font
  d.addEventListener('keydown', zoomKeys);
  for (const type of ['keydown', 'keyup']) d.addEventListener(type, appKeys, true); // shortcuts.js: push-to-talk, Ctrl/⌘ + K and /
  w.addEventListener('blur', () => pttUp('key'));
  w.addEventListener('focus', chatShown); // the song's chat counts as read once its window is looked at (chat.js)
  for (const type of ['dragover', 'drop'])
    d.addEventListener(type, (/** @type {DragEvent} */ e) => {
      if (e.dataTransfer?.types.includes('Files')) e.preventDefault();
    }); // a dropped file would open in its place
  d.body.append(document.querySelector('svg.icons').cloneNode(true), node); // <use href="#i-…"> finds only its own document's icons
  setZoom(Number(localStorage.zoom) || 1); // its window too (main.js): zoom isn't shared between windows
  // only the current window's: one docked or closed (its ×, Alt+F4) closes late on Linux, maybe after a reopen made a new one
  w.addEventListener('pagehide', () => w.name && { mixer: mixWin, jam: jamWin, share: shareWin }[kind] === w && gone());
  return w;
}
// a popped-out node back into this page and its window w closed
function dock(node, w) {
  if (!w) return;
  w.document.querySelectorAll('dialog[open]').forEach((x) => x !== node && x.close()); // else #fx-dialog comes back open (not modal) and showModal throws; ask()'s too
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

function set$mixWin(v) {
  return (mixWin = v);
}
function set$shareWin(v) {
  return (shareWin = v);
}
function set$jamWin(v) {
  return (jamWin = v);
}
// S4's global bridge: the e2e scripts' page.evaluate and theme.js (a classic script) reach these as globals (shrink it)
Object.entries({
  el: {
    get: () => el,
    // @ts-expect-error: the e2e stubs this function
    set: (v) => (el = v)
  },
  iconOf: { get: () => iconOf },
  setIcon: { get: () => setIcon },
  connect: {
    get: () => connect,
    // @ts-expect-error: the e2e stubs this function
    set: (v) => (connect = v)
  },
  $: { get: () => $ },
  desktop: { get: () => desktop },
  send: { get: () => send },
  state: { get: () => state },
  mixWin: { get: () => mixWin, set: (v) => (mixWin = v) },
  nameOf: { get: () => nameOf },
  copied: { get: () => copied },
  applyMicState: { get: () => applyMicState },
  handle: {
    get: () => handle,
    // @ts-expect-error: the e2e stubs this function
    set: (v) => (handle = v)
  },
  jamWin: { get: () => jamWin, set: (v) => (jamWin = v) },
  switchRoom: { get: () => switchRoom },
  saveRetry: { get: () => saveRetry },
  swipe: { get: () => swipe, set: (v) => (swipe = v) },
  popOut: { get: () => popOut },
  ownerKey: { get: () => ownerKey },
  roomKeys: { get: () => roomKeys },
  SERVER: { get: () => SERVER },
  dock: {
    get: () => dock,
    // @ts-expect-error: the e2e stubs this function
    set: (v) => (dock = v)
  },
  setZoom: { get: () => setZoom },
  showTab: { get: () => showTab },
  renderUpdate: { get: () => renderUpdate },
  noteVersion: { get: () => noteVersion },
  shareWin: { get: () => shareWin, set: (v) => (shareWin = v) },
  stopRetry: { get: () => stopRetry },
  urlFor: { get: () => urlFor },
  showConnectError: { get: () => showConnectError },
  pasted: { get: () => pasted },
  invite: { get: () => invite },
  roomId: { get: () => roomId },
  savedRoom: { get: () => savedRoom },
  renderRail: { get: () => renderRail },
  peeked: { get: () => peeked },
  online: { get: () => online },
  renderRooms: { get: () => renderRooms },
  checkBuild: { get: () => checkBuild },
  iphone: { get: () => iphone },
  knob: { get: () => knob },
  openDrawer: { get: () => openDrawer },
  toggleMute: { get: () => toggleMute },
  unsent: { get: () => unsent },
  reloadForUpdate: { get: () => reloadForUpdate },
  keyFor: { get: () => keyFor },
  saveRooms: { get: () => saveRooms },
  savedRooms: { get: () => savedRooms },
  saveRoom: { get: () => saveRoom },
  ownerKeysOld: { get: () => ownerKeysOld },
  appVersion: { get: () => appVersion, set: (v) => (appVersion = v) },
  toStart: { get: () => toStart },
  PORT: { get: () => PORT }
}).forEach(([k, d]) => Object.hasOwn(globalThis, k) || Object.defineProperty(globalThis, k, { ...d, configurable: true }));
export {
  desktop,
  state,
  el,
  $,
  setPressed,
  knob,
  iconOf,
  toggleMute,
  mixWin,
  set$mixWin,
  popOut,
  dock,
  send,
  saveRoom,
  listKeys,
  showTab,
  isRoom,
  setIcon,
  searchBox,
  online,
  roomId,
  urlFor,
  storedJson,
  renderRail,
  setToggle,
  nameOf,
  openDrawer,
  showConnectError,
  openWhatsNew,
  trayState,
  sendMic,
  iphone,
  applyMicState,
  set$shareWin,
  shareWin,
  jamWin,
  set$jamWin,
  SERVER,
  ownerKeysOld,
  reloadForUpdate,
  addressError,
  connect,
  savedRooms,
  toStart,
  parsed,
  peeked,
  unsent,
  forgetRoom,
  leaveRoom,
  copied,
  savedRoom,
  renderRooms,
  roomShell,
  invite
};
