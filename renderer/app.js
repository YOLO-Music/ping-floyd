/* global rtc, jam, openSong */
let mixWin = null, jamWin = null; // desktop: the mixer's and the song's own windows while open (popOut); same realm, so all code stays here
const $ = (id) => document.getElementById(id) ?? mixWin?.document.getElementById(id) ?? jamWin?.document.getElementById(id);
const PORT = 7777;
// The same page runs in the desktop app (preload.js gives window.pingFloyd) and as the web app on the room server,
// for phones: there, desktop-only parts (hosting, zoom, app sound, updates; screen share on phones) are hidden.
const desktop = !!window.pingFloyd;
document.body.classList.toggle('web', !desktop);
const iphone = !desktop && (/iPhone|iPad|iPod/.test(navigator.userAgent) || (/Macintosh/.test(navigator.userAgent) && navigator.maxTouchPoints > 1));
// Phones: the tab bar shows one section at a time (style.css, by body[data-tab]); hidden on wider screens.
document.body.dataset.tab = 'chat';
document.querySelectorAll('.tabs button').forEach((b) => {
  b.onclick = () => {
    document.body.dataset.tab = b.dataset.tab;
    document.querySelectorAll('.tabs button').forEach((x) => x.setAttribute('aria-current', x === b));
    openDrawer(false);
  };
});
const showTab = (tab) => document.querySelector(`.tabs [data-tab="${tab}"]`).click(); // phones; it also closes the drawer
// Phones, like Discord's app: a drawer with your rooms (the rail) and the channel list (style.css, body.drawer-open).
// ☰ or a swipe right from the left edge opens it; the scrim, a swipe left or a pick (showTab) closes it.
function openDrawer(open) {
  if (open) document.activeElement?.blur(); // the keyboard goes down (typing-open off): a swipe, or a tap on ☰ on an iPhone, keeps the focus
  document.body.classList.toggle('drawer-open', open);
  $('menu-btn').setAttribute('aria-expanded', open);
}
$('menu-btn').onclick = $('voice-pick').onclick = () => openDrawer(true);
$('scrim').onclick = () => openDrawer(false);
let swipe = null; // where a touch began: at the left edge, or anywhere while the drawer is open
document.addEventListener('touchstart', (e) => {
  const { clientX: x, clientY: y } = e.touches[0];
  swipe = e.touches.length === 1 && (x < 24 || document.body.classList.contains('drawer-open')) ? { x, y } : null;
}, { passive: true });
document.addEventListener('touchend', (e) => {
  const { clientX: x, clientY: y } = e.changedTouches[0];
  const dx = swipe ? x - swipe.x : 0;
  if (Math.abs(dx) > 60 && Math.abs(dx) > Math.abs(y - swipe.y)) openDrawer(dx > 0); // sideways, not a scroll
  swipe = null;
}, { passive: true });
// Browsers start sound only from a tap: wake the audio engine on every tap (also after a phone call paused it).
document.addEventListener('pointerdown', () => rtc.actx?.resume());

const state = {
  ws: null, joined: false, me: null, channels: [], channel: 'general', history: {},
  members: [], inVoice: false, muted: false, deafened: false,
  voiceChannels: [], voice: false, // the room's voice channels; the one we're in (false: none)
  speaking: new Set(),
  pics: new Map(), // member id -> profile picture (data: URL)
  latency: new Map(), // peerId -> one-way ms
  latencyLog: new Map(), // peerId -> [{ t, ms }] for the last LOG_MS, drawn in the person dialog
  media: new Map(), // streamId -> { el, peerId, stopLevel }
  stopMicLevel: null,
};

const send = (msg) => state.ws?.readyState === 1 && state.ws.send(JSON.stringify(msg));
const nameOf = (id) => state.members.find((m) => m.id === id)?.name ?? 'someone';

// ---------- zoom: the select, or Ctrl/Cmd + = - 0 like Discord ----------
const ZOOMS = [0.67, 0.8, 0.9, 1, 1.1, 1.25, 1.5, 1.75, 2];
const setZoom = (z) => { window.pingFloyd?.setZoom(z); localStorage.zoom = z; $('zoom').value = z; };
$('zoom').append(...ZOOMS.map((z) => new Option(`${Math.round(z * 100)}%`, z)));
$('zoom').onchange = (e) => setZoom(Number(e.target.value));
setZoom(ZOOMS.includes(Number(localStorage.zoom)) ? Number(localStorage.zoom) : 1);
function zoomKeys(e) { // also on the mixer's and the song's own windows (popOut)
  if (!(e.ctrlKey || e.metaKey) || e.altKey || !desktop) return; // a browser zooms by itself
  const i = ZOOMS.indexOf(Number(localStorage.zoom));
  const next = { '=': i + 1, '+': i + 1, '-': i - 1, 0: ZOOMS.indexOf(1) }[e.key];
  if (next === undefined) return;
  e.preventDefault(); // also stops the built-in View-menu zoom from stepping a second time
  setZoom(ZOOMS[Math.max(0, Math.min(ZOOMS.length - 1, next))]);
}
document.addEventListener('keydown', zoomKeys);

// ---------- updates (main.js checkForUpdates): version, download progress, then a Restart button like Discord's ----------
// On the connect card and in the sidebar footer: someone who can't connect needs the update most.
function renderUpdate(u) {
  document.querySelectorAll('.version').forEach((el) => { el.textContent = `v${u.current}`; });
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
if (!desktop) renderUpdate({ current: document.querySelector('meta[name="version"]')?.content ?? 'dev' });

// The web app stays on the deployed version: phones keep tabs for days and can restore one with old files. The deploy
// stamps <meta name="build"> (and ?v= on the script and style links, so a page always gets its own files). When the tab
// comes back (or every 5 min) it checks the live page; on a new build it reloads, rejoining the room, unless that would
// interrupt a call or a half-typed password: then a "tap to reload" button.
async function checkBuild() {
  const mine = document.querySelector('meta[name="build"]')?.content;
  if (desktop || !mine || mine === 'dev' || !$('web-update').hidden) return;
  let live;
  try { live = (await (await fetch('/', { cache: 'no-store' })).text()).match(/<meta name="build" content="([^"]+)"/)?.[1]; } catch { return; }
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
  sessionStorage.retry = JSON.stringify({ address, password: $('password').value, voice: state.voice, muted: state.muted && !jam.recMuted, deafened: state.deafened,
    listen: rtc.inputs.flatMap((x, i) => (x.listen ? [i] : [])), mixer: $('mixer').open, song: $('jam-dialog').open ? jam.openId : null, n: 0 });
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
if (!desktop) $('address').placeholder = 'your room name';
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
function addressError(address) { // also for the room switcher's Join another room
  if (!address) return 'Enter a room name or the host\'s address, or host a server yourself.';
  if (!/[.:]/.test(address) && !/^[a-z0-9-]{1,40}$/i.test(address)) return 'Room names use letters, numbers and dashes (up to 40).';
  // an https page may not open ws://, so a friend's hosted server is out of reach here
  if (!desktop && !isRoom(address)) return 'In the browser, join by room name. A server on someone\'s computer needs the desktop app.';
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
const roomId = (address) => { const a = address.trim(); return isRoom(a) ? a.toLowerCase() : a; };
function savedRooms() { try { return JSON.parse(localStorage.rooms ?? '[]'); } catch { return []; } }
const savedRoom = (address) => savedRooms().find((r) => r.address === roomId(address));
function saveRooms(rooms) { localStorage.rooms = JSON.stringify(rooms.slice(0, 10)); renderRooms(); }
const forgetRoom = (address) => saveRooms(savedRooms().filter((r) => r.address !== address));
function saveRoom(address, password) {
  if (address === '127.0.0.1') return; // hosting: friends use this computer's address, not this one
  saveRooms([{ address: roomId(address), password }, ...savedRooms().filter((r) => r.address !== roomId(address))]);
}
function renderRooms() {
  const rooms = savedRooms();
  $('recent').hidden = !rooms.length;
  $('recent-list').replaceChildren(...rooms.map(({ address, password }) => {
    const go = el('button', { type: 'button', className: 'secondary', textContent: address });
    go.onclick = () => { $('address').value = address; $('password').value = password; $('connect-form').requestSubmit(); };
    const forget = el('button', { type: 'button', className: 'link', textContent: '×', title: 'Forget this room' });
    forget.setAttribute('aria-label', `Forget ${address}`);
    forget.onclick = () => {
      forgetRoom(address);
      if (roomId($('address').value) === address) $('password').value = '';
    };
    return el('li', {}, go, forget);
  }));
}

function showConnectError(msg) { $('connect-error').textContent = msg; }
// .joining: while a join runs by itself (launch, reconnect, switch), the card shows only its status and Cancel
const stopRetry = () => { clearTimeout(state.retryTimer); delete sessionStorage.retry; $('connect').classList.remove('joining'); };
$('connect-cancel').onclick = () => { stopRetry(); sessionStorage.left = 1; state.ws?.close(); state.ws = null; showConnectError(''); $(localStorage.name ? 'address' : 'name').focus(); };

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
const ownerKey = () => (localStorage.ownerKey ??= btoa(String.fromCharCode(...crypto.getRandomValues(new Uint8Array(24)))).replace(/\+/g, '-').replace(/\//g, '_'));

$('password').value = savedRoom($('address').value)?.password ?? '';
$('address').oninput = () => { const r = savedRoom($('address').value); if (r) $('password').value = r.password; };
renderRooms();

function connect(address) {
  state.ws?.close(); // an earlier attempt still connecting must not join (or reload us) later
  localStorage.name = $('name').value.trim();
  if (address !== '127.0.0.1') localStorage.address = address;
  showConnectError('Connecting…');
  state.address = address;
  const ws = new WebSocket(urlFor(address));
  state.ws = ws;
  const ping = setInterval(() => ws.readyState === 1 && ws.send('ping'), 30000); // so a quiet connection isn't dropped as idle
  ws.onopen = () => ws.send(JSON.stringify({ t: 'join', name: $('name').value.trim(), password: $('password').value, key: localStorage[keyFor(address)], ownerKey: ownerKey() }));
  ws.onmessage = (e) => { if (state.ws === ws && e.data !== 'pong') { handle(JSON.parse(e.data)); renderAdmin(); } };
  ws.onclose = () => {
    clearInterval(ping);
    if (state.ws !== ws) return; // replaced by a newer attempt
    if (state.joined) {
      // Start clean: reload, then join again (and rejoin voice) from sessionStorage, which lasts until the app closes.
      saveRetry(address);
      return location.reload();
    }
    let retry = sessionStorage.retry && JSON.parse(sessionStorage.retry);
    if (retry?.switch) { stopRetry(); retry = null; } // a failed switch to another room: the join screen, no retrying
    if (retry) {
      const wait = Math.min(60, 2 ** retry.n); // 1, 2, 4 … 60 s, so a server that's down isn't hammered
      sessionStorage.retry = JSON.stringify({ ...retry, n: retry.n + 1 });
      showConnectError(`Could not connect. Trying again in ${wait} s…`);
      state.retryTimer = setTimeout(() => connect(address), wait * 1000);
    } else if ($('connect-error').textContent === 'Connecting…') {
      showConnectError(isRoom(address) ? 'Could not reach the room server. Check your internet connection.'
        : `Could not reach ${address}. Is the host's app open and Tailscale on?`);
    }
  };
}

function handle(msg) {
  switch (msg.t) {
    case 'error':
      stopRetry();
      if (!state.joined) return showConnectError(msg.msg);
      // removed by an admin: start clean on the join screen, without rejoining
      sessionStorage.removed = msg.msg;
      state.ws = null; // so its close doesn't reconnect
      return location.reload();
    case 'key':
      localStorage[keyFor(state.address)] = msg.key;
      return;
    case 'drive': // the room's Google Drive for jam audio (server/drive.js): its status, or the sign-in page for an admin
      if (msg.url) { window.open(msg.url, '_blank'); $('set-drive-go').href = msg.url; $('set-drive-go').hidden = false; } // desktop: main opens the browser
      else state.drive = { linked: msg.linked, email: msg.email, error: msg.error };
      window.paintMove?.(); // an open song's Move to Google Drive button
      return renderAdmin();
    case 'notice':
      window.gotJamNotice?.(msg.text); // a refused jam change: said in the song too
      return notice(msg.text);
    case 'channels':
      state.channels = msg.channels;
      for (const c of msg.channels) state.history[c] ??= [];
      if (!msg.channels.includes(state.channel)) state.channel = msg.channels[0];
      renderChannels();
      renderMessages();
      return;
    case 'welcome':
      if (msg.key) localStorage[keyFor(state.address)] = msg.key; // a new room: whoever made it is its admin
      saveRoom(state.address, $('password').value);
      delete sessionStorage.left;
      state.joined = true;
      state.drive = null;
      if (isRoom(state.address)) send({ t: 'drive', do: 'status' }); // only the room server has Drive
      state.me = msg.id;
      rtc.myId = msg.id;
      state.channels = msg.channels;
      state.history = msg.history;
      if (!msg.channels.includes(state.channel)) state.channel = msg.channels[0];
      loadUnread();
      $('connect').hidden = true;
      $('app').hidden = false;
      $('me-name').textContent = $('name').value.trim();
      $('room-name').textContent = state.address === '127.0.0.1' ? 'Your hosted room' : roomId(state.address);
      document.title = `${$('room-name').textContent} · Ping Floyd`;
      renderChannels();
      renderMessages();
      renderRail();
      if (!phoneLayout.matches) $('chat-input').focus(); // phones: no keyboard comes up here, and the focus would hide the tabs (typing-open)
      if (msg.iceServers) rtc.iceServers = msg.iceServers; // the room server's TURN logins
      syncClock(); // the room clock (together.js)
      state.pics = new Map(Object.entries(msg.pics ?? {}).map(([id, pic]) => [Number(id), pic]));
      if (localStorage.pic) send({ t: 'avatar', pic: localStorage.pic });
      gotProfiles(msg.profiles);
      state.board = msg.board ?? []; // the soundboard
      state.jamStart = [msg.jams ?? [], msg.jamKey]; // the jam room: jam.js may still be loading (it picks this up)
      window.gotJams?.(...state.jamStart);
      state.voiceChannels = msg.voiceChannels ?? ['lounge']; // an older host has one
      renderVoiceChannels();
      { // rejoin the voice channel we were in (true: an older app's, the first one), after the roster, as muted, deafened
        // and listening as before (saveRetry)
        const { voice: v, muted, deafened, listen = [], mixer, song } = JSON.parse(sessionStorage.retry ?? '{}');
        Object.assign(state, { muted: !!muted, deafened: !!deafened });
        applyMicState();
        listen.forEach((i) => { if (rtc.inputs[i]) rtc.inputs[i].listen = true; });
        if (v) setTimeout(() => joinVoice(state.voiceChannels.includes(v) ? v : state.voiceChannels[0]));
        // the mixer and an open song come back too (desktop: Electron resumes audio without a tap), so monitoring goes on
        if (desktop && song && window.togglePlay && jam.list.some((s) => s.id === song)) openSong(song); // togglePlay: jam-play.js, the last jam file: openSong needs all three
        if (desktop && mixer) $('mixer-open').click();
      }
      stopRetry();
      return;
    case 'members': {
      for (const m of msg.members) if (m.voice === true) m.voice = state.voiceChannels[0]; // an older host
      rosterChanged(msg.members);
      // cues and calls: only people in our own voice channel
      const was = new Set(state.members.filter((m) => sameVoice(m) && m.id !== state.me).map((m) => m.id));
      const now = new Set(msg.members.filter((m) => sameVoice(m) && m.id !== state.me).map((m) => m.id));
      if (state.inVoice && !state.deafened) {
        if ([...now].some((id) => !was.has(id))) playCue('join');
        else if ([...was].some((id) => !now.has(id))) playCue('leave');
      }
      state.members = msg.members;
      renderMembers();
      renderVoice();
      window.gotJamRoster?.(); // the record lock (rec)
      window.clipSync?.(); // the clip buffer runs only while the roster shows it (clip)
      // start calls only once the room has us in this channel: it sends this roster to everyone before relaying our
      // offers, so theirs accept them. A roster with us elsewhere (an older one after a quick switch back and forth)
      // makes the others hang up on us, so hang up too, or the next roster would find our stale ends and not redial.
      if (state.inVoice) rtc.syncPeers(sameVoice(msg.members.find((m) => m.id === state.me)) ? [...now] : []);
      return;
    }
    case 'avatar':
      if (msg.pic) state.pics.set(msg.id, msg.pic); else state.pics.delete(msg.id);
      renderMembers();
      renderVoice();
      return;
    case 'profile':
      return gotProfile(msg);
    case 'chat': {
      const h = state.history[msg.msg.channel];
      h.push(msg.msg);
      const here = msg.msg.channel === state.channel && !state.dm;
      if (here) $('messages').append(...breaksBefore(msg.msg, h.at(-2), false)); // a new day
      const li = here && appendMessage(msg.msg);
      if (li) { $('messages').querySelector('.arrive')?.classList.remove('arrive'); li.classList.add('arrive'); } // it rises in (live only; one at a time, so showing the list again replays none but the last)
      if (li && !atBottom()) { below++; stuck = false; paintJump(); } // it came in below the view (a resize scrolls nothing: ask, don't trust stuck)
      noteChat(msg.msg);
      if (BETH.test(msg.msg.text)) bethParty(li); // live messages only, never history
      return;
    }
    case 'signal':
      if (msg.data?.file) return fileSignal(msg.from, msg.data.file);
      // calls only with people in our voice channel: anyone else must not get our mic by sending an offer. The room must
      // have us there too: until it does, an offer is a late one from before our switch
      return [msg.from, state.me].every((id) => sameVoice(state.members.find((m) => m.id === id))) && rtc.handleSignal(msg.from, msg.data);
    case 'gifs':
      return gotGifs(msg);
    case 'dm':
      return gotDm(msg.msg);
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
      return window.gotJams?.(msg.jams);
    case 'jamSong':
      return window.gotJamSong?.(msg);
    case 'jamTicket':
      return window.gotJamTicket?.(msg);
    case 'voiceChannels':
      state.voiceChannels = msg.voiceChannels;
      if (state.voice && !msg.voiceChannels.includes(state.voice)) { // ours was deleted: the room has us out of voice
        $('leave-btn').click();
        notice('Your voice channel was deleted, so you left voice.');
      }
      renderVoiceChannels();
      return;
  }
}

rtc.sendSignal = (to, data) => send({ t: 'signal', to, data });

// ---------- room switcher: your rooms in a rail like Discord's servers (computers), in the drawer (phones) ----------
// Switching reloads into the other room through the reconnect path (sessionStorage.retry), so nothing of this room
// (call, peers, media) is torn down by hand. A failed switch lands on the join screen with that room filled in.
// Sorted by name, not newest first like the join screen: the rail would reshuffle on every switch.
function renderRail() {
  const here = roomId(state.address);
  $('rail-rooms').replaceChildren(...savedRooms().sort((a, b) => a.address.localeCompare(b.address)).map(({ address }) => {
    const av = el('span', { className: 'avatar' }, railLabel(address));
    av.style.setProperty('--color', colorOf(address));
    const b = el('button', { type: 'button', className: 'rail-room', title: `${address} (right-click to forget)` }, av);
    b.setAttribute('aria-label', address);
    b.setAttribute('aria-current', address === here);
    b.onclick = () => address !== here && switchRoom(address, savedRoom(address)?.password ?? '');
    b.oncontextmenu = (e) => { // also Shift+F10 or the menu key on the focused button
      e.preventDefault();
      ask(`Forget ${address}? This device drops it and its saved password${address === here ? `, and you leave it.${state.inVoice ? " You'll leave the call too." : ''}` : '.'}`, 'Forget', () => {
        forgetRoom(address);
        if (address === here) leaveRoom(); else renderRail();
      });
    };
    return el('li', {}, b);
  }));
}
// up to 2 words' first letters and the last digits, so "band" and "band2" differ: "B", "B2"; "movie-night-3": "MN3"
const railLabel = (address) => address.split(/[-._\s]+/).filter((w) => /\D/.test(w)).slice(0, 2).map((w) => [...w][0]).join('').toUpperCase()
  + (address.match(/\d+$/)?.[0].slice(-2) ?? '');
function switchRoom(address, password) {
  const go = () => {
    localStorage.address = address; // the join screen shows this room if the switch fails
    sessionStorage.retry = JSON.stringify({ address, password, voice: false, n: 0, switch: true });
    state.ws = null; // so this room's socket closing during the reload doesn't rejoin it (ws.onclose)
    location.reload();
  };
  if (state.inVoice) askLeaveCall(roomId(state.address), go); else go();
}
const askLeaveCall = (room, then) => ask(`You'll leave the call in ${room}.`, 'Leave call', then);
// Leave: back to the join screen, with no auto-join until the app (or tab) closes or you join again
function leaveRoom() { sessionStorage.left = 1; state.ws = null; location.reload(); }
$('leave-room').onclick = () => ask(`Leave ${$('room-name').textContent}?${state.inVoice ? " You'll leave the call too." : ''}`, 'Leave', leaveRoom);
$('rail-add').onclick = () => { $('room-form').reset(); $('room-error').textContent = ''; $('room-dialog').showModal(); };
$('room-cancel').onclick = () => $('room-dialog').close(); // type="button": Enter submits with the form's first submit button, Join
$('room-address').oninput = () => { const r = savedRoom($('room-address').value); if (r) $('room-password').value = r.password; };
$('room-form').onsubmit = (e) => {
  e.preventDefault();
  const address = $('room-address').value.trim();
  const bad = addressError(address) || (roomId(address) === roomId(state.address) ? 'You\'re in this room already.' : '');
  if (bad) $('room-error').textContent = bad;
  else switchRoom(address, $('room-password').value);
};

function setPressed(btn, on) { btn.setAttribute('aria-pressed', on); }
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
  btn.title = label;
  btn.setAttribute('aria-label', label);
  return btn;
}
// For call controls: the icon and label show what the button does now; aria-pressed shows the state.
function setToggle(btn, on, [onIcon, onLabel], [offIcon, offLabel]) {
  setPressed(btn, on);
  setIcon(btn, on ? onIcon : offIcon, on ? onLabel : offLabel);
}
// your own Mute: a jam take's end no longer undoes it
function toggleMute() { state.muted = !state.muted; if (typeof jam === 'object') jam.recMuted = false; applyMicState(); }
function applyMicState() {
  rtc.setMicOn(!state.muted && !state.deafened);
  rtc.deaf = state.deafened; // Deafen silences Listen and Solo too
  if (rtc.monitor) rtc.applyMonitor();
  setToggle($('mute-btn'), state.muted || state.deafened, ['mic-off', 'Unmute'], ['mic', 'Mute']);
  setToggle($('deafen-btn'), state.deafened, ['headphone-off', 'Undeafen'], ['headphones', 'Deafen']);
  setPressed($('master-mute'), state.muted || state.deafened);
  state.media.forEach(applyVolume);
  window.paintLock?.(); // the jam room's "muted in voice while recording"
  window.clipSync?.(); // the clip buffer hears your mix only as friends do (muted: silence)
  trayState();
}
// main's tray: Mute/Deafen labels, and whether X may restart into a ready update (not in voice)
function trayState() {
  window.pingFloyd?.trayState({ muted: state.muted || state.deafened, deafened: state.deafened, inVoice: state.inVoice });
}
window.pingFloyd?.onTray((what) => $(`${what}-btn`).click()); // the tray's Mute/Deafen (and the Clip that hotkey): the buttons' own handlers

// Your own mix: a volume (0–100%) and mute per person, only on your side. Saved by name (ids change every join).

// ---------- mixer ----------
// Inputs (one or more, mixed) and output. A virtual cable (VB-Cable, BlackHole) as an input
// sends a DAW mix; as the output it lets a DAW record friends.
try {
  const saved = JSON.parse(localStorage.inputs ?? 'null');
  if (Array.isArray(saved) && saved.length) {
    rtc.inputs = saved.map((i) => ({ id: String(i?.id ?? ''), label: typeof i?.label === 'string' ? i.label : undefined, app: i?.app ? String(i.app) : undefined, gain: Number.isFinite(+i?.gain) ? +i.gain : 1, muted: !!i?.muted, send: i?.send !== false, channel: [0, 1].includes(i?.channel) ? i.channel : null,
      name: typeof i?.name === 'string' && i.name.trim() ? i.name.trim().slice(0, 24) : undefined, color: typeof i?.color === 'string' ? i.color : undefined, music: i?.music === true || undefined, ...noiseSaved(i), ...guitarSaved(i) })); // Listen/Solo aren't restored: Listen on speakers would feed back at launch
  }
} catch {} // bad saved value: keep the default input
const saveInputs = () => { localStorage.inputs = JSON.stringify(rtc.inputs); };
// the track bus's Send (rtc.trackSend): kept across launches and reconnects, so a private track never goes out after a blip
const loadTrackSend = () => { rtc.trackSend = { true: true, false: false }[localStorage.trackSend]; };
loadTrackSend();
state.outputId = localStorage.outputId ?? '';
rtc.setOutput(state.outputId);
state.devices = [];
state.apps = []; // [{ name, label }] open apps whose sound can be mixed (Windows)

async function fillDevices() {
  window.pingFloyd?.listApps().then((apps) => { state.apps = apps; renderMixer(); }).catch(() => {}); // Windows only; slow-ish, so not awaited
  state.devices = await navigator.mediaDevices.enumerateDevices();
  await listNative();
  $('output-device').replaceChildren(...state.devices.filter((d) => d.kind === 'audiooutput')
    .map((d) => new Option(d.label || 'Unnamed device', d.deviceId, false, d.deviceId === state.outputId)));
  renderMixer();
}
// An unplugged device's track ends; a saved device plugged back in isn't in the mix yet (a guitar sat silent, a voice on
// the default): either way, rebuild the mix. Also run when the mixer opens. On Linux the event can come before
// PulseAudio/PipeWire has made the source, and no second one follows: so look once more 2 s later.
navigator.mediaDevices.ondevicechange = async (e) => {
  if (e) setTimeout(() => navigator.mediaDevices.ondevicechange(), 2000);
  await fillDevices();
  const stale = rtc.inputs.some((x) => {
    const track = rtc.part(x)?.stream?.getAudioTracks()[0];
    return track?.readyState === 'ended' || (x.id && state.devices.some((d) => d.deviceId === x.id) && track?.getSettings().deviceId !== x.id);
  });
  if (rtc.mic && stale) swapMic(() => rtc.restartMic()).then(() => { renderMixer(); wasapiCheck(); });
  else wasapiCheck(); // the default mic or output may have moved onto (or off) the Windows audio strip's device
};
const routeOutput = (el) => state.outputId && el.setSinkId(state.outputId).catch((e) => console.warn('setSinkId', e));

const hasFaders = () => rtc.inputs.length > 1 || rtc.inputs.some((x) => x.app || x.type);
// A strip made Guitar never starts muted: an old Mute carried through left friends hearing nothing. Its ASIO driver is
// picked now (the other guitar strips' interface: one at a time), or by listNative once one is listed. A new one starts
// on the next input after the other guitar strips' (main.js falls back to the first if the interface has fewer).
const GUITARS = 16; // pf-host's strips
// Stored as type 'guitar' (older versions read it): "Low latency" in the UI, any source on the engine's device
const asVoice = (input) => { delete input.type; input.channel = null; }; // keeps its key: back on finds its rack; a voice's channel pick is opt-in
// What a new input starts as: an interface's input (by its name) runs in pf-host, a mic you talk into in the browser
const INTERFACE = /focusrite|scarlett|clarett|audient|evo\b|motu|presonus|behringer|umc|steinberg|universal audio|apollo|volt\b|ssl\b|rme|babyface|fireface|quad cortex|helix|line ?6|boss|tascam|roland|m-audio|komplete|arturia|minifuse|irig|apogee|antelope|zoom [a-z]?\d|analogue|analog \d|instrument|hi-?z|\d ?\+ ?\d/i;
const lowLatencyFirst = (label) => rtc.nativeOk && !!nativeState.devices?.length && INTERFACE.test(label ?? ''); // an ASIO/CoreAudio device is listed
// A strip's name (its own, else from its source) and color (a small fixed palette; none: the console's gray)
const STRIP_COLORS = { red: '#f23f43', orange: '#f0883e', yellow: '#f2c94c', green: '#3ecf6e', teal: '#2dbdb6', blue: '#00a8fc', purple: '#a970ff', pink: '#ec6cb9' };
function sourceName(input) {
  if (input.app) return state.apps.find((a) => a.name === input.app)?.label ?? input.app;
  const mic = state.devices.find((d) => d.kind === 'audioinput' && d.deviceId === (input.id || 'default'))?.label ?? input.label;
  return shortLabel((input.type && input.native?.device) || mic || 'Input');
}
const asGuitar = (input) => {
  // the first input no other Low latency strip uses (null: the pair In 1 + 2)
  const used = new Set(rtc.inputs.filter((x) => x !== input && x.type === 'guitar').flatMap((x) => (x.channel == null ? [0, 1] : [x.channel])));
  let free = 0;
  while (used.has(free)) free++;
  Object.assign(input, { type: 'guitar', channel: input.channel ?? free, key: input.key ?? crypto.randomUUID(), muted: false, native: input.native ?? {} });
  useNative(input);
  return input;
};
// The Low latency switch in plain words, with this computer's figures where there are any (a dialog: focus, Esc)
function lowLatencyHelp(from) {
  const ms = nativeState.stats?.open && nativeState.stats.roundTripMs;
  const part = rtc.mixParts.find((p) => p.stream && !p.native), web = part && rtc.selfLatency(part.stream.getAudioTracks()[0]);
  $('ll-on').textContent = `On: you hear yourself almost instantly (a few ms${ms ? `; here ${ms.toFixed(1)} ms` : ''}), you can use amp and effect plug-ins, and you can record on the jam timeline. All Low latency inputs share one audio device. Wear headphones when recording, or the song gets recorded too.${DRIVER === 'ASIO'
    ? ' No special driver needed: an ASIO driver from your interface\'s maker is best; without one it uses Windows audio in exclusive mode, which takes the device over (other apps can\'t use it meanwhile), else shared mode (a little more delay).' : ''}`;
  $('ll-off').textContent = `Off: best for talking. It uses noise suppression and echo cancelling, but hearing yourself lags (about ${web ? Math.round(web * 1000) : 70} ms${web ? ' here' : ''}), and you can't use plug-ins or record on the timeline. While any input is Low latency, Off inputs lose echo cancelling too: wear headphones.`;
  const label = from.getAttribute('aria-label'); // the strips may be re-made meanwhile: back to the same strip's ?
  $('ll-help').onclose = () => (from.isConnected ? from : $('mixer').querySelector(`[aria-label="${CSS.escape(label)}"]`))?.focus();
  $('ll-help').showModal();
}

// Add input asks what the new input is for (#add-dialog), with a guess from the next unused device already focused (a
// virtual cable: DAW / Music; an interface: Instrument; else Voice), so Enter or one click adds it. A preset only sets the
// input's usual fields (Low latency, channel, noise, gate, name, color, music): all stay editable on the strip and its row.
function choosePreset(mics, unusedMic) {
  const labelOf = (id) => mics.find((d) => d.deviceId === (id || 'default'))?.label ?? '';
  const isInterface = (l) => INTERFACE.test(l) && !VIRTUAL.test(l);
  const fits = rtc.nativeOk && rtc.inputs.filter((x) => x.type).length < GUITARS;
  // Low latency at once when it's an interface, another input of the interface pf-host already has open, or nothing but
  // that interface is left (id '', on the next free input of it)
  const open = rtc.inputs.find((x) => x.type && x.native?.device)?.native.device;
  const lowFirst = (id) => fits && ((open && (!id || brandWords(open).some((w) => brandWords(labelOf(id)).includes(w)))) || lowLatencyFirst(labelOf(id)));
  const realMic = () => unusedMic((l) => !VIRTUAL.test(l)); // a mic or interface, never a virtual cable
  const onInterface = () => unusedMic(isInterface) || (open ? '' : realMic()); // an instrument or a sung mic: the interface first
  const off = { ns: 'off', nsMusic: 'off', gate: false }; // nothing that eats music
  const talkers = rtc.inputs.some((x) => !x.type && !x.app && !x.music); // mics that lose echo cancelling in music mode
  const presets = [
    { key: 'voice', title: 'Voice', about: rtc.stereo ? 'A mic you talk into: noise suppression. Music mode is on, so no echo cancelling: wear headphones.' : 'A mic you talk into: noise suppression and echo cancelling.', id: () => realMic() || unusedMic(),
      set: (input) => Object.assign(input, { ns: 'standard', nsMusic: 'standard', gate: false }) },
    rtc.nativeOk && { key: 'instrument', title: 'Instrument / Low latency', about: 'Guitar, bass or keys on an audio interface: you hear yourself in a few ms, with plug-ins.', id: onInterface,
      set: (input) => (fits ? asGuitar(input) : Object.assign(input, off)) },
    { key: 'vocal', title: 'Vocal', about: `A mic you sing into: no noise suppression or gate, so notes aren't cut.${rtc.nativeOk ? ' Low latency on an interface.' : ''}`, id: rtc.nativeOk ? onInterface : realMic,
      set: (input) => (lowFirst(input.id) ? asGuitar(input) : Object.assign(input, off)) },
    // a DAW's stereo out, no voice processing: music mode (input.music holds it on while the strip is there, rtc.getMic)
    (desktop || mics.some((d) => VIRTUAL.test(d.label))) && { key: 'daw', title: 'DAW / Music', about: `Your DAW or a music app through a virtual cable: stereo, no voice processing.${talkers && !rtc.stereo ? ' It turns on music mode, so your talking mic loses echo cancelling: wear headphones.' : ''}`, id: () => unusedMic((l) => VIRTUAL.test(l)),
      set: (input) => {
        Object.assign(input, off, { channel: null, name: 'DAW', color: 'purple', music: true });
        if (fits && !open && dawLowLatency(labelOf(input.id), nativeState.devices ?? [])) asGuitar(input).channel = null; // Voicemeeter's ASIO driver: In 1 + 2
      } },
  ].filter(Boolean);
  const first = unusedMic();
  const guess = VIRTUAL.test(first && labelOf(first)) ? 'daw' : lowFirst(first) ? 'instrument' : 'voice'; // DAW shows when a cable is listed; lowFirst needs pf-host
  $('add-presets').replaceChildren(...presets.map((p) => {
    const id = p.id(), none = p.key === 'daw' && !id; // no unused virtual cable: how to get one instead of a strip on a mic
    const b = el('button', { type: 'button', className: 'preset', autofocus: p.key === guess },
      el('b', { textContent: p.title }), el('span', { textContent: p.about }),
      el('small', { textContent: none ? 'No virtual cable found: see how to set one up' : `Uses ${shortLabel(id === '' && open && ['instrument', 'vocal'].includes(p.key) ? open : labelOf(id) || 'the default mic')}` }));
    b.dataset.preset = p.key;
    b.onclick = () => {
      if (none) return dawHelp(b);
      $('add-dialog').close();
      changeInputs(() => { const input = { id, gain: 1, muted: false }; p.set(input); rtc.inputs.push(input); });
    };
    if (p.key !== 'daw') return b;
    const why = el('button', { type: 'button', className: 'lamp-help', textContent: '?', ariaLabel: 'How to send your DAW here', title: 'How to send your DAW here' });
    why.onclick = () => dawHelp(why);
    return el('div', { className: 'preset-row' }, b, why);
  }));
  $('add-dialog').showModal();
}
function dawHelp(from) {
  $('daw-get').hidden = state.devices.some((d) => d.kind === 'audioinput' && VIRTUAL.test(d.label));
  $('daw-help').onclose = () => from.isConnected && from.focus();
  $('daw-help').showModal();
}

function changeInputs(edit) {
  edit();
  if (!rtc.inputs.length) rtc.inputs.push({ id: '', gain: 1, muted: false }); // a lone app strip removed: the default mic
  if (!hasFaders()) Object.assign(rtc.inputs[0], { gain: 1, muted: false });
  if (!rtc.inputs.some((x) => x.type)) rtc.inputs.forEach((x) => { x.gain = Math.min(x.gain, 2); }); // faders stop at +6 dB without a guitar
  rtc.inputs.forEach((x) => { x.label = state.devices.find((d) => d.kind === 'audioinput' && d.deviceId === x.id)?.label ?? x.label; }); // the device's name finds it on another port
  saveInputs();
  renderMixer();
  return swapMic(() => rtc.restartMic()).then(renderMixer);
}

const toDb = (gain) => (gain <= 0.001 ? -60 : 20 * Math.log10(gain));
const fromDb = (db) => (db <= -60 ? 0 : 10 ** (db / 20));
const dbText = (db) => (db <= -60 ? '−∞' : `${db > 0 ? '+' : db < 0 ? '−' : ''}${Math.abs(db).toFixed(1)} dB`);
const shortLabel = (label) => label.replace(/^(Default|Communications) - /, '').replace(/\s*\([0-9a-f]{4}:[0-9a-f]{4}\)$/i, '').replace(/\s*\((Built-in|Virtual|Bluetooth|Aggregate)\)$/, '').replace(/ Microphone$/, ' Mic').replace(/^MacBook (Pro|Air) /, '');

let meters = []; // [{ el, level }] while the mixer is open; level() -> { peak, rms } dBFS
let streamTaps = []; // analysers we made on whole streams, disconnected on re-render

// a whole stream's level(), for the master meter
function tap(stream) {
  const actx = rtc.audio();
  const analyser = new AnalyserNode(actx, { fftSize: 512 });
  const src = actx.createMediaStreamSource(stream);
  src.connect(analyser);
  streamTaps.push(src);
  return () => rtc.levelOf(analyser);
}

function el(tag, props = {}, ...children) {
  const node = Object.assign(document.createElement(tag), props);
  node.append(...children);
  return node;
}

function lamp(kind, label, title, pressed, toggle) {
  const b = el('button', { className: `lamp ${kind}`, textContent: label, title });
  b.setAttribute('aria-pressed', !!pressed);
  b.onclick = () => { toggle(); saveInputs(); renderMixer(); };
  return b;
}

// The devices to pick for a voice input (a guitar's tape lists ASIO drivers: nativeOptions)
function micOptions(input, mics) {
  const id = input.id || 'default';
  return mics.map((d) => new Option(shortLabel(d.label || 'Unnamed device'), d.deviceId, false, d.deviceId === id));
}

// One live region for the mixer (the error lines are re-made on every render, so they can't be their own)
const announce = (text) => { if ($('mixer-status').textContent !== text) $('mixer-status').textContent = text; };

function renderMixer() {
  if (!$('mixer').open) return;
  // the strips and rows are re-made: keep the keyboard on the control it was on (by name, else by place)
  const controls = () => [...$('mixer').querySelectorAll('button, select, input')];
  const focused = $('mixer').ownerDocument.activeElement, name = focused?.getAttribute('aria-label'), at = controls().indexOf(focused); // its own window's focus when popped out
  streamTaps.forEach((s) => s.disconnect());
  streamTaps = [];
  meters = [];
  trackLines = [];
  const mics = state.devices.filter((d) => d.kind === 'audioinput');
  const mixing = hasFaders(); // a guitar is always in Web Audio: it gets a fader
  const guitar = rtc.inputs.some((x) => x.type);

  const strips = rtc.inputs.map((input, i) => {
    const n = i + 1;
    const low = !!input.type, lowFull = !low && rtc.inputs.filter((x) => x.type).length >= GUITARS;
    const meter = el('div', { className: 'meter', ariaHidden: 'true' }, el('i'));
    if (rtc.part(input)?.level) meters.push({ el: meter, level: rtc.part(input).level }); // post-fader: Send off still shows

    const body = el('div', { className: 'strip-body' }, meter);
    const error = rtc.part(input)?.error;
    if (error && !input.type) body.append(el('p', { className: 'strip-error', textContent: error })); // a guitar's shows in its row below
    let readout = null;
    if (mixing) {
      const db = toDb(input.gain);
      readout = el('output', { className: 'db', value: dbText(db), ariaHidden: 'true' }); // the fader says it (aria-valuetext)
      // +18 dB with a guitar: a quiet capture (no loudness in the file) needs ~+13 to sit with voices; the bus soft-clips.
      // Every strip then, so 0 dB sits at one height across the console.
      const fader = el('input', { type: 'range', className: 'fader', min: -60, max: guitar ? 18 : 6, step: 0.5, value: db, ariaLabel: `Input ${n} level`, ariaValueText: dbText(db) });
      fader.oninput = () => {
        rtc.setGain(i, fromDb(+fader.value));
        readout.value = fader.ariaValueText = dbText(+fader.value);
        saveInputs();
      };
      fader.ondblclick = () => { fader.value = 0; fader.oninput(); }; // console habit: double-click resets to unity
      body.append(el('div', { className: 'fader-slot' }, fader));
    } else {
      body.append(el('p', { className: 'direct', textContent: rtc.direct() ? 'Sent direct, no mixing delay. Add an input to mix.' : input.send === false ? 'Send is off: only you hear it.'
        : `Through Web Audio for ${rtc.processed(input) ? 'noise processing' : 'its channel pick'} (a little delay).` }));
    }

    // its name (a scribble strip: its own, else the source's) and color: a numbered dot with an invisible select over it
    const name = el('input', { className: 'strip-name', value: input.name ?? '', placeholder: sourceName(input), maxLength: 24, ariaLabel: `Input ${n} name`, title: 'Name this input' });
    name.oninput = () => { input.name = name.value.trim() || undefined; saveInputs(); }; // saved as you type
    const color = el('select', { className: 'strip-color', ariaLabel: `Input ${n} color`, title: 'Color' }, new Option('No color', ''),
      ...Object.keys(STRIP_COLORS).map((c) => new Option(c[0].toUpperCase() + c.slice(1), c, false, c === input.color)));
    color.onchange = () => { input.color = color.value || undefined; saveInputs(); renderMixer(); };
    const head = el('div', { className: 'strip-head' }, el('span', { className: 'swatch' }, el('span', { className: 'strip-num', ariaHidden: 'true', textContent: n }), color), name);
    const strip = el('section', { className: 'strip', ariaLabel: `Input ${n}` }, head);
    if (STRIP_COLORS[input.color]) strip.style.setProperty('--strip-color', STRIP_COLORS[input.color]);
    const top = input.type && nativeTop(input, n); // a guitar: its inserts, amp and backing track above the fader, like a DAW strip
    if (top) strip.classList.add('native');
    const taking = typeof jam === 'object' && !!jam?.rec, held = taking && (low || !!jam.rec.strips?.includes(input)); // a take records the Low latency strips and the armed ones: they stay until it stops
    if (rtc.inputs.length > 1 || input.app) {
      const rm = el('button', { className: 'strip-remove', textContent: '×', ariaLabel: `Remove input ${n}`, title: held ? 'Stop the take first' : 'Remove input', disabled: held });
      rm.onclick = () => changeInputs(() => { rtc.inputs.splice(i, 1); if (input.key && rtc.nativeOk) window.pingFloyd.native.call('forget', { key: input.key }).catch(() => {}); });
      head.append(rm);
    }
    // the source picker (a pill under the name)
    const tape = el('select', { className: 'tape', ariaLabel: `Input ${n} ${input.app ? 'app' : 'device'}`, title: `Choose the ${input.app ? 'app' : 'device'} for this input` });
    if (input.app) {
      const apps = state.apps.some((a) => a.name === input.app) ? state.apps : [{ name: input.app, label: input.app }, ...state.apps];
      tape.append(...apps.map((a) => new Option(`♪ ${a.label}`, a.name, false, a.name === input.app)));
      tape.onchange = () => changeInputs(() => { input.app = tape.value; });
    } else if (input.type) {
      tape.append(...nativeOptions(input));
      tape.onchange = () => changeInputs(() => pickNative(input, tape.value));
    } else {
      tape.append(...micOptions(input, mics));
      tape.onchange = () => changeInputs(() => { input.id = tape.value; });
    }
    strip.append(tape);
    // Low latency: the strip runs in pf-host (never an app; only where pf-host is, but a saved one can always be turned off)
    if (!input.app && (rtc.nativeOk || low)) {
      const ll = el('button', { type: 'button', className: 'lamp low', textContent: 'Low latency', ariaLabel: `Input ${n} low latency`, disabled: lowFull || taking,
        title: taking ? 'Stop the take first' : lowFull ? `${GUITARS} Low latency inputs at most` : 'Hear yourself in a few ms, with plug-ins, and record on the jam timeline. Off: noise suppression, for talking.' });
      ll.setAttribute('aria-pressed', low);
      ll.onclick = () => changeInputs(() => (input.type ? asVoice(input) : asGuitar(input)))
        .then(() => input.type && [...$('noise').querySelectorAll('.guitar-row')].at(-1)?.scrollIntoView({ block: 'nearest', behavior: 'smooth' }));
      const why = el('button', { type: 'button', className: 'lamp-help', textContent: '?', ariaLabel: `Input ${n}: what is Low latency?`, title: 'What is Low latency?' });
      why.onclick = () => lowLatencyHelp(why);
      strip.append(el('div', { className: 'low-row' }, ll, why));
    }
    // the dB readout above the fader: everything under the fader is the same on every strip, so faders line up
    strip.append(...(top ? [top] : []), ...(readout ? [readout] : []), body);
    // Send: in what friends hear in voice (off: practise privately, still heard with Listen). Listen and Solo change only
    // what you hear yourself; Mute changes what friends hear
    const send = lamp('send', '', 'Send to voice: friends hear this input. Off: only you hear it (Listen), to practise privately.', input.send !== false,
      () => swapMic(() => rtc.setSend(i, input.send === false)).then(renderMixer));
    send.replaceChildren(iconOf('send'));
    send.setAttribute('aria-label', `Input ${n} send to voice`);
    strip.append(el('div', { className: 'lamps' },
      send,
      lamp('listen', 'Listen', input.type ? 'Hear yourself (and the backing track) on your interface\'s outputs, at the driver\'s latency. Not sent to friends.'
        : 'Hear this input yourself, after its fader. Not sent to friends. Use headphones.', input.listen, () => rtc.setListen(i, !input.listen)),
      lamp('solo', 'Solo', 'Hear only soloed inputs yourself, before the fader. Friends still hear the normal mix.', input.solo, () => rtc.setSolo(i, !input.solo)),
      mixing
        ? lamp('mute', 'Mute', 'Friends stop hearing this input. You still see its meter and hear it with Listen.', input.muted, () => rtc.setInputMuted(i, !input.muted))
        : lamp('mute', 'Mute', 'Friends stop hearing you (same as the master Mute).', state.muted || state.deafened, toggleMute),
    ));
    return strip;
  });

  // Windows lists one mic as "default", "communications" and its own name: skip hardware already in the mix
  // (want: only devices whose label it accepts)
  const unusedMic = (want = () => true) => {
    const groupOf = (id) => mics.find((d) => d.deviceId === (id || 'default'))?.groupId;
    const used = new Set(rtc.inputs.map((x) => groupOf(x.id)).filter(Boolean));
    return mics.find((d) => !['default', 'communications'].includes(d.deviceId)
      && !rtc.inputs.some((x) => x.id === d.deviceId) && !used.has(d.groupId) && want(d.label))?.deviceId ?? '';
  };
  const add = el('button', { className: 'strip add', ariaLabel: 'Add input to the mix' }, el('span', { textContent: '+' }), 'Add input');
  add.onclick = () => choosePreset(mics, unusedMic);
  const addApp = el('button', { className: 'strip add', ariaLabel: 'Add app to the mix' }, el('span', { textContent: '♪' }), 'Add app');
  addApp.onclick = async () => {
    try { state.apps = await window.pingFloyd.listApps(); } catch (e) { return (mixWin ?? window).alert(e.message); }
    const unused = state.apps.find((a) => !rtc.inputs.some((x) => x.app === a.name));
    if (!unused) return (mixWin ?? window).alert('No other open apps found. Open the app (Apple Music, Chrome…) and try again.');
    changeInputs(() => rtc.inputs.push({ id: '', app: unused.name, gain: 1, muted: false }));
  };
  $('strips').replaceChildren(...strips, add, ...(desktop ? [addApp] : []));

  // after the bus soft clip (tops out at 0.89) its LED means squashing: the bus driven ~3 dB over full scale
  // the louder of the voice track and the guitar track (read off its bus: no second source on a sent track)
  if (rtc.mic) {
    const voice = tap(rtc.mic), g = rtc.gbus?.meter;
    meters.push({ el: $('master-meter'), level: () => { const a = voice(), b = g && rtc.micOn && rtc.levelOf(g); return b?.peak > a.peak ? b : a; }, clip: toDb(rtc.direct() ? 0.99 : 0.88) });
  }
  $('master-mute').setAttribute('aria-pressed', state.muted || state.deafened);
  $('stereo').checked = rtc.stereo;
  const stereoLamp = $('stereo').parentElement;
  stereoLamp.dataset.title ??= stereoLamp.title;
  stereoLamp.title = (rtc.guitarStereo ? 'On because a Low latency or DAW input is in the mix. ' : '') + stereoLamp.dataset.title;
  renderNoise();
  announce([...$('mixer').querySelectorAll('.strip-error')].map((p) => p.textContent).join(' '));
  if (at >= 0 && !$('mixer').contains($('mixer').ownerDocument.activeElement)) (name && $('mixer').querySelector(`[aria-label="${CSS.escape(name)}"]`) || controls()[at])?.focus();
}

let lateAt = 0, meterAt = 0;
function drawMeters(now) { // now: the frame's time (rAF), so a late callback doesn't skip a frame
  if (!$('mixer').open) return;
  // 30 fps: each drawn frame costs a composite of the window (renderer + GPU); 60 fps meters doubled that for no visible gain
  if (now - meterAt < 30) return nextMeters();
  const dt = Math.min(100, now - meterAt);
  meterAt = now;
  for (const m of meters) {
    const { peak, rms } = m.level();
    if (m.gate) { // a gate's level bar: RMS, as the gate measures; green while it's open
      m.cover ??= m.el.insertBefore(document.createElement('b'), m.el.querySelector('i').nextSibling); // under the slider
      paintMeter(m, 'drawn', Math.min(1, Math.max(0, 1 - rms / GATE_MIN)), (v) => { m.cover.style.transform = `scaleX(${1 - v})`; });
      m.el.classList.toggle('open', rms > +m.gate.value);
      continue;
    }
    const level = Math.min(1, Math.max(0, (peak + 60) / 60)); // -60..0 dBFS
    m.shown = Math.max(level, (m.shown ?? 0) - dt * 0.0015); // fast attack, slow fall (full scale in ~0.7 s), like a real meter
    if (level >= (m.hold ?? 0) || now - m.holdAt > 1000) Object.assign(m, { hold: level, holdAt: now }); // peak hold, 1 s
    if (peak >= (m.clip ?? toDb(0.99))) {
      if (m.clipped && now - clipSaid > 5000) { announce(m.clipped); clipSaid = now; } // the meters are visual only
      m.clipAt = now; // at full scale: the clip LED holds 1 s
    }
    m.cover ??= m.el.querySelector('b') ?? m.el.appendChild(document.createElement('b')); // the master meter's element outlives a render
    m.peak ??= m.el.querySelector('u') ?? m.el.appendChild(document.createElement('u'));
    paintMeter(m, 'drawn', m.shown, (v) => { m.cover.style.transform = `scaleY(${1 - v})`; });
    paintMeter(m, 'peakShown', m.hold, (v) => { m.peak.style.transform = `translateY(${(1 - v) * 100}%)`; });
    m.el.classList.toggle('clip', now - (m.clipAt ?? -1e9) < 1000);
  }
  if (now - lateAt > 1000) { lateAt = now; lateLines.forEach((show) => show()); }
  nextMeters();
}
// the mixer's own window's frames (this one's stop while it's minimized), its time moved onto this page's clock
function nextMeters() {
  const w = $('mixer').ownerDocument.defaultView;
  w.requestAnimationFrame((t) => drawMeters(t + w.performance.timeOrigin - performance.timeOrigin));
}
let clipSaid = 0;
// a meter's style is written only when it moves visibly (1/500 of its height): a still meter costs nothing
function paintMeter(m, key, v, write) {
  if (Math.abs(v - (m[key] ?? -1)) < 0.002) return;
  m[key] = v;
  write(v);
}

// Opens any time on desktop (the footer's button; the web app's only in voice): the open mixer holds the mix, so inputs,
// meters, Listen and the guitar's interface work without voice (rtc.hold)
$('mixer-btn').onclick = $('mixer-open').onclick = async () => {
  if (mixWin) return window.pingFloyd.focusPop('pf-mixer'); // already open in its window: to the front
  rtc.audio().resume(); // inside the tap: Listen must be heard
  if (!desktop || !popMixer()) $('mixer').showModal();
  await navigator.mediaDevices.ondevicechange(); // renders the mixer; a re-plugged interface the system was late with comes back
  if ($('mixer').open) await swapMic(() => rtc.hold('mixer')); // after the devices: a guitar picks its interface first
  renderMixer();
  nextMeters();
};
// Desktop: a dialog in its own window, to drag anywhere (owner: the mixer, the song). The node moves into an empty
// about:blank window of this page's realm (main.js allows only pf-mixer and pf-jam), so rtc, the meters and IPC all stay
// in this page. gone() runs when the window goes (its ×, Alt+F4, quitting): it docks first, so the dialog's close event
// fires in this page. Returns the window, or null.
function popOut(node, kind, title, gone) {
  const w = window.open('', `pf-${kind}`, 'popup'); // main.js gives it its last size and place
  if (!w) return null;
  const d = w.document;
  d.title = `${title} · Ping Floyd`;
  d.head.append(Object.assign(d.createElement('link'), { rel: 'stylesheet', href: document.querySelector('link[rel="stylesheet"]').href })); // a file, not <style>: the CSP
  d.body.className = `${kind}-window`;
  d.addEventListener('keydown', zoomKeys);
  for (const type of ['keydown', 'keyup']) d.addEventListener(type, appKeys, true); // shortcuts.js: push-to-talk, Ctrl/⌘ + K and /
  w.addEventListener('blur', () => pttUp('key'));
  for (const type of ['dragover', 'drop']) d.addEventListener(type, (e) => { if (e.dataTransfer?.types.includes('Files')) e.preventDefault(); }); // a dropped file would open in its place
  d.body.append(document.querySelector('svg.icons').cloneNode(true), node); // <use href="#i-…"> finds only its own document's icons
  setZoom(Number(localStorage.zoom) || 1); // its window too (main.js): zoom isn't shared between windows
  w.addEventListener('pagehide', gone);
  return w;
}
// a popped-out node back into this page and its window w closed
function dock(node, w) {
  if (!w) return;
  w.document.querySelectorAll('dialog[open]').forEach((x) => x !== node && x.close()); // else #fx-dialog comes back open (not modal) and showModal throws; ask()'s too
  document.body.append(node, ...w.document.querySelectorAll('#confirm-dialog')); // ask() may have moved it there
  w.close();
}
function popMixer() {
  mixWin = popOut($('mixer'), 'mixer', 'Mixer', () => { dockMixer(); $('mixer').close(); });
  if (mixWin) $('mixer').show();
  return !!mixWin;
}
function dockMixer() { const m = $('mixer'), w = mixWin; mixWin = null; dock(m, w); } // $ finds the node in mixWin: look it up first
addEventListener('pagehide', () => { mixWin?.close(); jamWin?.close(); }); // a reload (reconnect) or quit: main.js closes them too
$('mixer-close').onclick = () => $('mixer').close();
$('mixer').onclose = () => { streamTaps.forEach((s) => s.disconnect()); streamTaps = []; meters = []; rtc.release('mixer'); dockMixer(); };
$('master-mute').onclick = toggleMute;

$('output-device').onchange = (e) => {
  state.outputId = localStorage.outputId = e.target.value;
  state.media.forEach(({ el }) => el && routeOutput(el));
  rtc.setOutput(state.outputId); // Listen and Solo too
  wasapiCheck(); // a Windows audio strip may now share friends' output, or no longer
};

// ---------- noise suppression
// A row per mic input under the mixer's console: suppression Off / Standard / Strong, and the gate with its threshold
// over a live level, like Discord's input sensitivity. Saved on the input (localStorage.inputs); music mode keeps its
// own suppression choice (rtc.noise). Changes rebuild the mic through the queue; the threshold applies live.
function noiseSaved(i) {
  const ns = (v) => (['off', 'standard', 'strong'].includes(v) ? v : undefined);
  const db = i?.threshold == null ? NaN : Number(i.threshold);
  return { ns: ns(i?.ns), nsMusic: ns(i?.nsMusic), gate: i?.gate === true, threshold: Number.isFinite(db) ? Math.min(0, Math.max(-100, db)) : undefined };
}
const GATE_MIN = -80; // dB at the threshold slider's left end

function renderNoise() {
  lateLines = [];
  const rows = rtc.inputs.map((input, i) => {
    const n = i + 1;
    if (input.app) { // the track you jam to belongs on the guitar strip: friends get it there in sync with you
      return rtc.nativeOk && el('div', { className: 'noise-row' }, el('span', { className: 'noise-name', textContent: `Input ${n}` }),
        el('p', { className: 'hint', textContent: 'Jamming to a track? Load it as a Backing track on a Low latency input; it stays in sync for friends.' }));
    }
    const head = [el('span', { className: 'noise-name', textContent: `Input ${n}${input.name ? `: ${input.name}` : ''}` })];
    if (input.type) return nativeRow(input, i, head);
    const key = rtc.stereo ? 'nsMusic' : 'ns';
    const pick = el('select', { ariaLabel: `Input ${n} noise suppression`, title: 'Noise suppression' },
      new Option('Off', 'off'), new Option('Standard', 'standard'), new Option('Strong (RNNoise)', 'strong'));
    pick.value = input[key] ?? (rtc.stereo ? 'off' : 'standard');
    pick.onchange = () => changeInputs(() => { input[key] = pick.value; });
    // music mode opens 2 channels: a vocal mic on an interface's In 2 would carry the guitar on In 1 too. A mono device
    // (a laptop mic) has no inputs to pick.
    const mono = rtc.part(input)?.stream?.getAudioTracks()[0]?.getSettings().channelCount === 1 && input.channel !== 1;
    if (rtc.stereo && !mono) head.push(channelPick(input, n, 'In 1 + 2 (stereo)'));
    return el('div', { className: 'noise-row' }, ...head, el('label', {}, 'Noise suppression ', pick), ...gateControls(input, i, n));
  }).filter(Boolean);
  const note = rtc.noiseError ? `Strong and the gate couldn't load here (${rtc.noiseError}), so Standard is used.`
    : `Standard is ${desktop ? 'the app\'s' : 'your browser\'s'} own. Strong (RNNoise) removes more, but delays you ~20 ms${rtc.stereo ? ' and can color music' : ''}. Strong and the gate send your mic through Web Audio, a little more delay. The gate sends silence while you're below its line: set it just above your level when quiet.`;
  // a guitar turns music mode on for every input: say what that does to a voice mic (it used to happen silently)
  const voiceToo = rtc.guitarStereo && rtc.inputs.some((x) => !x.type && !x.app && !x.music)
    && el('p', { className: 'hint', textContent: 'A Low latency or DAW input turns off echo cancellation on the other inputs: use headphones.',
      title: 'A Low latency or DAW input put you in music mode, so the other inputs have no echo cancellation or auto gain, and their noise suppression is music mode\'s (Off unless you pick one).' });
  $('noise').replaceChildren(...rows, ...(voiceToo ? [voiceToo] : []), el('p', { className: 'hint', textContent: note }));
}

// The gate's checkbox, and while on, its threshold slider over the live level (rtc.denoise).
function gateControls(input, i, n) {
  const gate = el('input', { type: 'checkbox', checked: !!input.gate, ariaLabel: `Input ${n} noise gate` });
  gate.onchange = () => changeInputs(() => { input.gate = gate.checked; });
  const parts = [el('label', { className: 'gate-toggle' }, gate, ' Noise gate')];
  if (input.gate) {
    const db = input.threshold ?? -50;
    const out = el('output', { value: `${db} dB`, ariaHidden: 'true' });
    const slider = el('input', { type: 'range', min: GATE_MIN, max: 0, step: 1, value: db, ariaLabel: `Input ${n} gate threshold`, ariaValueText: `${db} dB`, title: 'Below this level friends hear silence' });
    slider.oninput = () => { rtc.setThreshold(i, +slider.value); out.value = slider.ariaValueText = `${slider.value} dB`; saveInputs(); };
    const bar = el('div', { className: 'gate-level' }, el('i'), slider); // the level under the slider; its thumb marks the threshold
    const heard = rtc.part(input)?.gateLevel; // what the gate hears
    if (heard) meters.push({ el: bar, level: () => rtc.levelOf(heard), gate: slider }); // drawn by drawMeters
    parts.push(el('div', { className: 'gate' }, bar, out));
  }
  return parts;
}

// Which input of a 2-channel device (rtc.pick): In 1, In 2, or both (stereo)
function channelPick(input, n, both) {
  const channel = el('select', { ariaLabel: `Input ${n} channel`, title: 'The input of your audio interface it is plugged into' },
    new Option('In 1', '0'), new Option('In 2', '1'), new Option(both, 'both'));
  channel.value = input.channel ?? 'both';
  channel.onchange = () => changeInputs(() => { input.channel = channel.value === 'both' ? null : +channel.value; });
  return channel;
}

// ---------- native guitar engine
// A Guitar strip (desktop, only where main.js found pf-host: Windows and macOS) runs in pf-host: the interface (ASIO
// on Windows, CoreAudio on macOS) and the strip's rack (PRE effects, the TONE3000 plug-in or none, POST effects) in the driver's callback, a few
// ms to hear yourself (rtc.openNatives). Up to 16 guitar strips, each an input (or pair) of the one interface with its own
// rack, fader, Send and Listen (pf-host's mix). main.js saves each rack (channels, effects, plug-in states) per strip
// (input.key) and restores it; the page only draws main's answer (part.native.rack).
const T3K_PLUGIN = 'https://www.tone3000.com/plugin/download';
const DRIVER = /^Mac/.test(navigator.platform) ? 'CoreAudio' : 'ASIO'; // what pf-host opens (main.js; Windows: else WASAPI)
const nativeState = { devices: null, stats: null, dropAt: -1e9, note: '', track: null, levels: null }; // devices: [{ type, name }], listed when the mixer opens; track: pf-host's last track event; levels: each strip's meter (key -> { peak, rms } dBFS)
let lateLines = []; // the guitar row's latency and dropout lines, refreshed each second by drawMeters
window.pingFloyd?.native?.available().then((ok) => {
  rtc.nativeOk = ok;
  if (ok) window.pingFloyd.native.onEvent(nativeEvent);
  renderMixer();
}).catch(() => {});

// A saved guitar strip. Saved In-app ones (engine 'app' or none, no ASIO device) become native: listNative picks their
// driver by the interface they were on.
function guitarSaved(i) {
  if (!desktop || i?.type !== 'guitar') return typeof i?.key === 'string' ? { key: i.key } : {}; // a guitar made Voice keeps its key
  const n = i.native ?? {};
  return { type: 'guitar', key: typeof i.key === 'string' ? i.key : crypto.randomUUID(), ...(Number.isInteger(i.channel) && i.channel >= 0 && i.channel < 64 && { channel: i.channel }), // any input of the interface
    native: { type: String(n.type ?? 'ASIO'), device: typeof n.device === 'string' ? n.device : '', buffer: [64, 128, 256].includes(n.buffer) ? n.buffer : 64, ...(typeof n.output === 'string' && { output: n.output }), ...(n.shared === true && { shared: true }) } };
}

// shortcut: moves a plug-in state saved by 0.2.32 or older (IndexedDB 'tones') to main.js once; drop after a few releases
rtc.legacyState = (input) => new Promise((ok) => {
  const req = indexedDB.open('tones');
  req.onupgradeneeded = () => req.transaction.abort(); // no such database: don't make one
  req.onerror = () => ok(null);
  req.onsuccess = () => {
    const db = req.result;
    try {
      const get = db.transaction('tones').objectStore('tones').get(`native:${input.key}`);
      get.onsuccess = () => { db.close(); if (get.result) indexedDB.deleteDatabase('tones'); ok(typeof get.result === 'string' ? get.result : null); };
      get.onerror = () => { db.close(); ok(null); };
    } catch { db.close(); ok(null); }
  };
});

async function listNative() {
  if (!rtc.nativeOk) return;
  const types = await window.pingFloyd.native.call('list').catch(() => []);
  nativeState.devices = types.flatMap((t) => t.inputs.map((name) => ({ type: t.type, name })));
  nativeState.outputs = types.filter((t) => t.type !== 'ASIO').flatMap((t) => t.outputs); // to hear an input-only device on (an ASIO driver is both)
  rtc.inputs.filter((x) => x.type === 'guitar' && x.native?.device).forEach((x) => pickNative(x, x.native.device)); // outputs may have changed
  // a guitar with no driver yet (new, or saved In-app) gets one as soon as one is listed (plugged in later)
  const fresh = rtc.inputs.filter((x) => x.type === 'guitar' && !x.native?.device);
  fresh.forEach(useNative);
  if (fresh.some((x) => x.native?.device)) await changeInputs(() => {});
}

function nativeEvent(ev) {
  if (ev.event === 'levels') { nativeState.levels = ev.strips; return; } // 20x a second: drawMeters reads them
  window.gotJamEngine?.(ev); // jam-play.js sees every engine event (its own, restarts, errors, stats)
  if (ev.event === 'jam' || ev.event === 'take.done') return;
  if (ev.event === 'track') {
    const was = nativeState.track;
    nativeState.track = ev;
    if (was?.playing !== ev.playing || was?.loop !== ev.loop || was?.name !== ev.name) renderMixer(); else trackLines.forEach((f) => f());
  } else if (ev.event === 'stats') {
    if (ev.dropouts > (nativeState.stats?.dropouts ?? ev.dropouts)) nativeState.dropAt = performance.now(); // counts since the device opened
    nativeState.stats = ev; // drawn by the row's lateLines
    if (rtc.hintWaiting) wasapiCheck(); // after the take
  } else if (ev.event !== 'editor') {
    nativeState.note = { restarting: 'The low latency engine stopped: restarting it…', restarted: '', closed: 'Your interface stopped (unplugged?). Plug it back in, then pick it again.' }[ev.event] ?? ev.message ?? '';
    if (ev.event === 'restarted' || ev.event === 'closed') nativeState.stats = null;
    if (ev.event === 'restarted') { // pf-host gave the effects new ids
      for (const part of rtc.mixParts.filter((x) => x.native)) window.pingFloyd.native.call('rack', { key: part.input.key }).then((r) => { part.native.rack = r; renderMixer(); }, () => {});
    }
    renderMixer();
  }
}

// The device of the strip's interface (native-pick.js: its ASIO driver, else Windows audio; tests list only the null
// device). Never muted: a strip made Guitar that stayed muted sent friends nothing.
function useNative(input) {
  const devices = nativeState.devices ?? [];
  if (!devices.length) return;
  const mics = state.devices.filter((x) => x.kind === 'audioinput');
  const other = rtc.inputs.find((x) => x !== input && x.type === 'guitar' && devices.some((d) => d.name === x.native?.device))?.native; // one interface at a time
  const d = other ? { type: other.type, name: other.device } : nativeFor(mics.find((x) => x.deviceId === input.id)?.label ?? input.label, devices, mics.map((x) => x.label));
  input.muted = false;
  input.native = { buffer: other?.buffer ?? 64, ...input.native, type: d.type, device: d.name };
  pickNative(input, d.name);
}
const labelOf = (kind, id) => state.devices.find((d) => d.kind === kind && d.deviceId === id)?.label;
// WASAPI exclusive takes the device over (native-pick.js): shared when chosen, or when a browser strip or friends' output
// needs the device. Never changed during a jam take (a reopen would cut it): wasapiCheck applies it after.
const sharedNow = (native) => wasapiShared(native, rtc.inputs.filter((x) => !x.type && !x.app).map((x) => labelOf('audioinput', x.id || 'default') ?? x.label),
  labelOf('audiooutput', state.outputId || 'default'));
const jamTaking = () => typeof jam === 'object' && !!jam?.rec; // jam.js
rtc.wasapiShared = (native) => hintToSend(sharedNow(native), rtc.wasapiSharedSent, jamTaking());
// A default device, Play friends through or Use shared mode changed what the open WASAPI device should be: reopen it, or
// after the take (nativeEvent's stats look again while one waits)
function wasapiCheck() {
  const first = rtc.inputs.find((x) => x.type === 'guitar' && x.native?.device)?.native;
  const act = hintAction(first, sharedNow(first), rtc.wasapiSharedSent, jamTaking());
  rtc.hintWaiting = act === 'defer';
  if (act === 'reopen') changeInputs(() => {});
}

// A muted guitar says so in its row: the strip's small Mute lamp was missed and friends heard nothing
function mutedLine(input, i, n) {
  if (!input.muted) return [];
  const un = el('button', { type: 'button', className: 'file-btn', textContent: 'Unmute', ariaLabel: `Input ${n} unmute` });
  un.onclick = () => { rtc.setInputMuted(i, false); saveInputs(); renderMixer(); };
  return [el('p', { className: 'muted-line' }, 'Muted: friends can\'t hear this input. ', un)];
}

// The interfaces to pick (the strip's tape and its row), the saved one first if it's gone
function nativeOptions(input) {
  const { device } = input.native ?? {}, devices = nativeState.devices ?? [];
  const option = (d) => new Option(d.name, d.name, false, d.name === device);
  const types = [...new Set(devices.map((d) => d.type))]; // Windows: ASIO drivers, then every device through Windows audio
  const options = types.length > 1 ? types.map((t) => el('optgroup', { label: { ASIO: 'ASIO (best)', WASAPI: 'Windows audio' }[t] ?? t }, ...devices.filter((d) => d.type === t).map(option)))
    : devices.map(option);
  if (device && !devices.some((d) => d.name === device)) options.unshift(new Option(`${device} (not found)`, device, true, true));
  return options.length ? options : [new Option('No audio device found', '')];
}
function pickNative(input, name) {
  const d = nativeState.devices?.find((x) => x.name === name);
  if (d && d.name !== input.native.device) delete input.native.shared; // Use shared mode was for the old device
  if (d) Object.assign(input.native, { type: d.type, device: d.name });
  // a device with no outputs (a Mac's built-in or a USB mic, any Windows audio input) plays you back on another: the
  // system's output at first
  const outs = nativeState.outputs ?? [];
  if (d?.type === 'ASIO' || outs.includes(input.native.device)) delete input.native.output;
  else if (!outs.includes(input.native.output)) input.native.output = outputMatch(state.devices.find((x) => x.kind === 'audiooutput' && x.deviceId === 'default')?.label, outs);
}

function nativeRow(input, i, head) {
  const n = i + 1, part = rtc.part(input);
  if (!rtc.nativeOk) return el('div', { className: 'noise-row guitar-row' }, ...head, el('p', { className: 'hint', textContent: 'Low latency runs in the Windows and Mac desktop apps. Turn it off on this input, or remove it.' }));
  const native = input.native ??= {}, rack = part?.native?.rack;
  const buffer = el('select', { ariaLabel: `Input ${n} buffer`, title: 'Smaller is less late; bigger if you hear clicks' },
    ...[64, 128, 256].map((b) => new Option(`${b} samples`, b, false, b === (native.buffer ?? 64))));
  buffer.onchange = () => changeInputs(() => { native.buffer = +buffer.value; });
  // what doesn't fit on the strip: the monitor outputs, the buffer, the readouts and prompts
  const row = el('div', { className: 'noise-row guitar-row' }, ...head, ...(rack && firstGuitar(input) ? [el('label', {}, 'Hear on ', routePick(input, n, rack, 'outputs'))] : []), // the interface's monitor pair, for every strip
    ...(!firstGuitar(input) ? [] : part?.native?.path === 'WASAPI shared' ? [el('span', { className: 'buffer-text', title: 'Windows sets it in shared mode', textContent: `Buffer ${part.native.buffer} samples` })]
      : [el('label', {}, 'Buffer ', buffer)]), el('div', { className: 'row-break' })); // the buffer is the interface's too
  if (native.output && firstGuitar(input)) { // an input-only device (a Mac's or a Windows audio mic): you hear yourself and the song on another
    const out = el('select', { ariaLabel: `Input ${n} hear on device`, title: 'Where you hear yourself and the song' },
      ...(nativeState.outputs ?? []).map((o) => new Option(o, o, false, o === native.output)));
    out.onchange = () => changeInputs(() => { native.output = out.value; });
    row.insertBefore(el('label', {}, 'Hear on device ', out), row.lastChild);
    row.append(el('p', { className: 'hint', textContent: 'Wear headphones while you record: from speakers the song bleeds into the mic.' }));
  }
  if (!nativeState.devices?.length) {
    row.append(el('p', { className: 'strip-error', textContent: 'Low latency needs an audio device: none is listed.' }),
      el('p', { className: 'hint', textContent: DRIVER === 'ASIO' ? 'Plug in your mic or interface (its maker\'s ASIO driver is best, if it has one), then open the mixer again.'
        : 'Plug it in (most need no driver on a Mac), set it to 48 kHz in Audio MIDI Setup, then open the mixer again.' }));
    return row;
  }
  if (rack?.ampOn !== false && part?.native?.missing) {
    const check = el('button', { type: 'button', className: 'file-btn', textContent: 'Check again', ariaLabel: `Input ${n} check for TONE3000` });
    check.onclick = () => changeInputs(() => {});
    row.append(el('a', { className: 'file-btn primary big', href: T3K_PLUGIN, target: '_blank', textContent: 'Install the TONE3000 plug-in (free)' }), check,
      el('span', { textContent: 'Friends hear your dry sound until it\'s installed.' }), el('div', { className: 'row-break' }));
  } else if (part?.native && rack?.ampOn !== false) row.append(el('span', { className: 'powered', textContent: 'Powered by TONE3000' }));
  if (!part?.native) row.append(el('p', { className: 'hint', textContent: 'Your effects and backing track show on the strip once your interface opens.' }));

  // the driver's own figures (in + out + this strip's plug-ins), not a cable measurement
  const late = el('p', { className: 'hint late' }), count = el('p', { className: 'hint plugin-count' });
  const drops = el('p', { className: 'cpu-warn', hidden: true, textContent: 'Dropouts (clicks): pick a bigger buffer.' });
  // exclusive mode that clicks: shared instead, kept for this device (wasapiShared; after a take, wasapiCheck)
  const useShared = part?.native?.path === 'WASAPI exclusive' && firstGuitar(input)
    && el('button', { type: 'button', className: 'file-btn', hidden: true, textContent: 'Use shared mode', ariaLabel: `Input ${n} use shared mode`, title: 'Windows mixes it with other apps: a little more delay, fewer clicks' });
  if (useShared) useShared.onclick = () => { native.shared = true; saveInputs(); renderMixer(); wasapiCheck(); };
  const show = () => {
    const s = nativeState.stats?.open ? nativeState.stats : part?.native, mine = nativeState.stats?.strips?.find((x) => x.key === input.key);
    // roundTripMs counts the first strip's plug-ins: this strip's instead
    const ms = s?.roundTripMs && s.roundTripMs + ((mine?.latencySamples ?? rack?.latencySamples ?? 0) - (s.pluginLatencySamples ?? 0)) / 48;
    late.textContent = ms ? `You hear yourself ${ms.toFixed(1)} ms late: ${ms < 10 ? 'feels instant' : ms < 15 ? 'playable' : ms < 25 ? 'OK' : 'laggy'}` : '';
    late.title = ms ? `The driver's figure at ${s.buffer} samples (in + out + plug-ins), not a cable measurement` : '';
    count.textContent = mine ? `${mine.plugins} plug-in${mine.plugins === 1 ? '' : 's'} on this strip` : '';
    const hide = performance.now() - nativeState.dropAt > 10000;
    if (drops.hidden && !hide) announce(drops.textContent);
    drops.hidden = hide;
    if (useShared) useShared.hidden = hide;
  };
  show();
  lateLines.push(show);
  row.append(late, count, drops, ...(useShared ? [useShared] : []));
  const path = part?.native?.path; // what main.js opened (native-pick.js)
  if (path && firstGuitar(input)) { // the device is every strip's
    row.append(el('p', { className: 'hint path', textContent: `Running on ${path}${{
      'WASAPI exclusive': `: Ping Floyd has ${native.device} to itself while the mixer runs (other apps can't use it).`,
      'WASAPI shared': `: Windows mixes it with other apps, which adds delay. ${native.shared ? 'You chose shared mode.' : part.native.refused ? `Exclusive mode didn't work (${part.native.refused}).` : 'Exclusive mode would take the device from your other inputs or from friends\' sound.'} An ASIO driver is quickest, if the device has one.`,
    }[path] ?? '.'}` }));
    if (native.shared && path === 'WASAPI shared') { // the choice back (Use shared mode)
      const ex = el('button', { type: 'button', className: 'file-btn', textContent: 'Try exclusive mode', ariaLabel: `Input ${n} try exclusive mode` });
      ex.onclick = () => { delete native.shared; saveInputs(); renderMixer(); wasapiCheck(); };
      row.append(ex);
    }
  }
  if (rack) {
    if (!rack.pre.length && !rack.post.length) row.append(el('div', { className: 'hint fx-empty' }, 'Add effects: chorus, delay, reverb… (any VST3 you\'ve installed) ', freeEffects()));
    const slow = [...rack.pre, ...rack.post].filter((s) => s.latencySamples > 0);
    if (slow.length) {
      row.append(el('p', { className: 'cpu-warn', textContent: `Adds delay to what you hear: ${slow.map((s) => `${s.name} +${(s.latencySamples / 48).toFixed(1)} ms`).join(', ')}. Bypassing keeps it; remove it for the least delay.` }));
    }
  }
  if (nativeState.track?.loaded && firstGuitar(input)) {
    const sync = el('span', { className: 'track-sync', title: 'Friends get the track this much later, the time your playing takes to come back through your interface and plug-ins, so it lines up with you' });
    trackLines.push(() => { sync.textContent = `Track synced (+${nativeState.track.syncMs.toFixed(1)} ms)`; });
    row.append(sync);
    if (!input.listen) row.append(el('p', { className: 'hint', textContent: 'Turn on Listen to hear yourself and the track.' }));
  }
  row.append(...mutedLine(input, i, n));
  const error = part?.error ?? nativeState.note;
  if (error) row.append(el('p', { className: 'strip-error', textContent: error }));
  trackLines.forEach((f) => f());
  return row;
}

// The backing track sits on the first guitar strip (pf-host has one, on its track bus)
const firstGuitar = (input) => rtc.inputs.find((x) => x.type === 'guitar') === input;

// The guitar's input (one, or a stereo pair kept stereo) or the output pair you hear it on, by the driver's names
function routePick(input, n, rack, which) {
  const pairs = (names) => names.slice(0, -1).flatMap((x, c) => (c % 2 ? [] : [new Option(`${x} + ${names[c + 1]}`, `${c},${c + 1}`)]));
  const pick = which === 'inputs'
    ? el('select', { ariaLabel: `Input ${n} input channels`, title: 'Where your guitar is plugged in: one input, or a stereo pair (kept stereo)' },
      el('optgroup', { label: 'One input' }, ...rack.inputNames.map((x, c) => new Option(x, `${c}`))), el('optgroup', { label: 'Stereo pair' }, ...pairs(rack.inputNames)))
    : el('select', { ariaLabel: `Input ${n} monitor outputs`, title: 'The outputs you hear yourself and the backing track on' }, ...pairs(rack.outputNames));
  pick.value = rack[which].join(',');
  pick.onchange = () => rackDo(input, 'route', { inputs: rack.inputs, outputs: rack.outputs, [which]: pick.value.split(',').map(Number) });
  return pick;
}

// ---------- the guitar's channel strip (native guitar)
// Like a DAW mixer strip, top to bottom: the input, PRE inserts, the AMP slot, POST inserts, the backing track, Hear
// (then the strip's usual meter, fader, Listen/Solo/Mute and tape). Every change goes through main.js, which answers
// with the whole rack (part.native.rack). Effects are any VST3 the user installed (pf-host --scan), picked by uid.
let drag = null; // the insert being dragged: { s, side, k }
function nativeTop(input, n) {
  const part = rtc.part(input), rack = part?.native?.rack;
  if (!rack) return null;
  const call = window.pingFloyd.native.call, oops = (e) => { nativeState.note = e.message; renderMixer(); };
  const button = (props, text) => el('button', { type: 'button', textContent: text, ...props });
  // a drop lands before the slot it's on (or last, on +): one place along the chain, across the amp too
  const dropAt = (side, idx) => ({
    ondragover: (e) => { if (drag) { e.preventDefault(); e.currentTarget.classList.add('drop'); } },
    ondragleave: (e) => e.currentTarget.classList.remove('drop'),
    ondrop: (e) => {
      e.preventDefault();
      const d = drag;
      drag = null;
      if (!d) return;
      const index = d.side === side && d.k < idx ? idx - 1 : idx;
      if (d.side !== side || index !== d.k) rackDo(input, 'move', { slot: d.s.slot, side, index });
      else renderMixer();
    },
  });
  const slot = (s, side, k) => {
    const list = rack[side], other = side === 'pre' ? 'post' : 'pre';
    const pos = (side === 'pre' ? k : rack.pre.length + k) + 1;
    const move = (to, index) => () => rackDo(input, 'move', { slot: s.slot, side: to, index });
    const led = button({ className: 'slot-led', ariaLabel: `${s.name} on`, title: s.bypass ? 'Bypassed: click to turn on' : 'On: click to bypass', onclick: () => rackDo(input, 'bypass', { slot: s.slot, on: !s.bypass }) });
    led.setAttribute('aria-pressed', !s.bypass);
    const name = button({ className: 'slot-name', ariaLabel: `Insert ${pos}: ${s.name}, ${s.bypass ? 'bypassed' : 'on'}`, title: s.hasEditor ? `${s.name}: open its window (drag to move)` : `${s.name} has no window`,
      disabled: !s.hasEditor, onclick: () => call('editor', { key: input.key, slot: s.slot, show: true }).catch(oops) }, s.name);
    // the menu: what dragging does, for the keyboard too
    const items = [
      ['Replace…', `Replace ${s.name}`, () => openFx(input, side, s)],
      ['Move up', `Move ${s.name} up`, side === 'pre' ? move('pre', k - 1) : k ? move('post', k - 1) : move('pre', rack.pre.length), side === 'pre' && k === 0],
      ['Move down', `Move ${s.name} down`, side === 'post' ? move('post', k + 1) : k + 1 < list.length ? move('pre', k + 1) : move('post', 0), side === 'post' && k === list.length - 1],
      [`Move to ${other.toUpperCase()}`, `Move ${s.name} to ${other.toUpperCase()}`, move(other, side === 'pre' ? 0 : rack.pre.length), rack[other].length >= 6],
      ['Remove', `Remove ${s.name}`, () => rackDo(input, 'remove', { slot: s.slot })],
    ];
    const pop = el('div', { className: 'slot-pop', popover: 'auto' }, ...items.map(([text, ariaLabel, onclick, disabled]) =>
      button({ ariaLabel, disabled: !!disabled, onclick: () => { pop.hidePopover(); onclick(); } }, text)));
    const menu = button({ className: 'slot-menu', ariaLabel: `${s.name} options`, title: 'Replace, move, remove' }, '▾');
    menu.popoverTargetElement = pop;
    pop.ontoggle = (e) => {
      menu.ariaExpanded = e.newState === 'open';
      if (e.newState !== 'open') return;
      const r = menu.getBoundingClientRect();
      Object.assign(pop.style, { left: `${Math.min(r.left, pop.ownerDocument.defaultView.innerWidth - pop.offsetWidth - 8)}px`, top: `${r.bottom + 2}px` });
      pop.querySelector('button:not(:disabled)')?.focus();
    };
    return el('div', { className: `slot${s.bypass ? ' off' : ''}`, draggable: true, ondragstart: (e) => { drag = { s, side, k }; e.dataTransfer.setData('text/plain', String(s.slot)); }, ondragend: () => { drag = null; }, ...dropAt(side, k) },
      led, name, menu, pop);
  };
  const inserts = (side) => {
    const add = button({ className: 'slot-add', ariaLabel: `Add an effect ${side === 'pre' ? 'before' : 'after'} the amp`, title: side === 'pre' ? 'Before the amp: drive, compressor, wah…' : 'After the amp: chorus, delay, reverb…',
      disabled: rack[side].length >= 6, onclick: () => openFx(input, side), ...dropAt(side, rack[side].length) }, '+');
    return [el('b', { className: 'ins-label', textContent: side.toUpperCase() }), ...rack[side].map((s, k) => slot(s, side, k)), add];
  };
  const amp = el('select', { className: 'amp-pick', ariaLabel: `Input ${n} amp`, title: 'TONE3000\'s plug-in, or none when you play through a hardware amp or modeler' },
    new Option('TONE3000', 'on', false, rack.ampOn), new Option('None (hardware amp)', 'off', false, !rack.ampOn));
  amp.onchange = () => rackDo(input, 'amp', { on: amp.value === 'on' });
  const ampName = !rack.ampOn ? el('span', { className: 'slot-name', textContent: 'None (hardware amp)' })
    : part.native.missing ? el('span', { className: 'slot-name', textContent: 'TONE3000 (not installed)' })
      : button({ className: 'slot-name', ariaLabel: `Input ${n} open TONE3000`, title: 'The TONE3000 plug-in\'s window: pick a tone, set the amp', onclick: () => call('editor', { key: input.key, show: true }).catch(oops) }, 'TONE3000');
  const hear = el('select', { className: 'strip-select', ariaLabel: `Input ${n} hear`, title: 'What Listen plays on your interface. Track only: your hardware amp or modeler already lets you hear your guitar' },
    new Option('Input + track', 'both', false, rack.hear === 'both'), new Option('Track only', 'track', false, rack.hear === 'track'));
  hear.onchange = () => rackDo(input, 'hear', { mode: hear.value });
  return el('div', { className: 'strip-top' },
    el('label', { className: 'strip-in' }, el('b', { className: 'ins-label', textContent: 'IN' }), routePick(input, n, rack, 'inputs')),
    el('div', { className: 'inserts', role: 'group', ariaLabel: `Input ${n} effects` },
      ...inserts('pre'), el('div', { className: `amp-slot${rack.ampOn ? '' : ' none'}` }, el('b', { className: 'ins-label', textContent: 'AMP' }), ampName,
        el('span', { className: 'amp-menu', title: 'Change the amp: TONE3000, or none for a hardware amp' }, '▾', amp)), ...inserts('post')),
    ...(firstGuitar(input) ? [trackStrip()] : []), el('label', { className: 'strip-in' }, el('b', { className: 'ins-label', textContent: 'HEAR' }), hear));
}

// ---------- backing track (native guitar)
// A song to play along to, picked in main's file dialog and played by pf-host after the rack: on your monitor outputs,
// and in the call delayed by your round trip, so friends hear it in time with your playing ("Track synced").
let trackLines = []; // refresh the time, position and sync readout from pf-host's track events (4x a second)
const clock = (s) => `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, '0')}`;
async function trackDo(args, file) {
  try { nativeState.track = await window.pingFloyd.native.call(file ? 'trackFile' : 'track', args); nativeState.note = ''; } catch (e) { nativeState.note = e.message; }
  renderMixer();
}
function trackStrip() {
  const t = nativeState.track, button = (props, text) => el('button', { type: 'button', textContent: text, ...props });
  // pf-host's track bus has its own Send: the backing track and the jam song in what friends hear (rtc.trackSends)
  const send = button({ className: 'track-btn', ariaLabel: 'Track send to voice', title: 'Send to voice: friends hear the backing track and the jam song, in time with you. Off: only you hear them. Until you press it, it follows your guitar\'s Send.',
    onclick: () => { rtc.setTrackSend(!rtc.trackSends()); localStorage.trackSend = rtc.trackSend; renderMixer(); } });
  send.replaceChildren(iconOf('send'));
  send.setAttribute('aria-pressed', rtc.trackSends());
  if (!t?.loaded) {
    return el('div', { className: 'strip-track' }, el('div', { className: 'track-controls' },
      button({ className: 'slot-add', ariaLabel: 'Load a backing track', title: 'A song to play along to (WAV, AIFF, FLAC, Ogg or MP3): friends hear it in time with you', onclick: () => trackDo({}, true) }, '+ Backing track'), send));
  }
  const name = button({ className: 'track-name', ariaLabel: 'Change the backing track', title: `${t.name}: click to pick another song`, onclick: () => trackDo({}, true) }, t.name);
  const play = button({ className: 'track-btn', ariaLabel: 'Backing track play', title: t.playing ? 'Pause' : 'Play', onclick: () => trackDo({ play: !t.playing }) }, t.playing ? '❚❚' : '▶');
  play.setAttribute('aria-pressed', !!t.playing);
  const loop = button({ className: 'track-btn', ariaLabel: 'Backing track loop', title: 'Play it again from the start when it ends', onclick: () => trackDo({ loop: !t.loop }) }, '⟳');
  loop.setAttribute('aria-pressed', !!t.loop);
  const remove = button({ className: 'track-btn', ariaLabel: 'Remove the backing track', title: 'Remove', onclick: () => trackDo({ unload: true }) }, '×');
  const seek = el('input', { type: 'range', className: 'track-seek', min: 0, max: t.dur || 0, step: 0.1, value: t.pos, ariaLabel: 'Backing track position' });
  const time = el('span', { className: 'track-time', ariaHidden: 'true' });
  let dragging = false;
  seek.oninput = () => { dragging = true; time.textContent = `${clock(+seek.value)} / ${clock(t.dur)}`; };
  seek.onchange = () => { dragging = false; trackDo({ seek: +seek.value }); };
  const volume = el('input', { type: 'range', className: 'track-seek', min: 0, max: 1, step: 0.01, value: t.volume, ariaLabel: 'Backing track volume', title: 'Its level for you and for friends' });
  volume.setAttribute('aria-valuetext', `${Math.round(t.volume * 100)}%`);
  volume.oninput = () => { volume.setAttribute('aria-valuetext', `${Math.round(volume.value * 100)}%`); window.pingFloyd.native.call('track', { volume: +volume.value }).catch(() => {}); };
  trackLines.push(() => {
    const now = nativeState.track;
    if (!now?.loaded || dragging) return;
    seek.max = now.dur;
    seek.value = now.pos;
    time.textContent = `${clock(now.pos)} / ${clock(now.dur)}`;
    seek.setAttribute('aria-valuetext', `${clock(now.pos)} of ${clock(now.dur)}`);
  });
  return el('div', { className: 'strip-track', role: 'group', ariaLabel: 'Backing track' }, el('div', { className: 'strip-in' }, el('b', { className: 'ins-label', textContent: 'TRACK' }), name),
    el('div', { className: 'track-controls' }, play, loop, time, send, remove), seek, el('label', { className: 'track-vol', title: 'Volume' }, el('span', { ariaHidden: 'true', textContent: 'VOL' }), volume));
}

// ---------- effects (native guitar)
const FREE_EFFECTS = [ // official download pages, for the empty rack
  ['BYOD (amps and pedals)', 'https://github.com/Chowdhury-DSP/BYOD/releases'],
  ['Dragonfly Reverb', 'https://github.com/michaelwillis/dragonfly-reverb/releases'],
  ['Airwindows Consolidated', 'https://www.airwindows.com/consolidated/'],
  ['Surge XT (its effects)', 'https://surge-synth-team.org/surge-xt/'],
  ['TAL-Chorus-LX', 'https://tal-software.com/products/tal-chorus-lx'],
  ['Valhalla Supermassive', 'https://valhalladsp.com/shop/reverb/valhalla-supermassive/'],
  ['Kilohearts Essentials', 'https://kilohearts.com/products/kilohearts_essentials'],
];
// Install free effects: main.js downloads its own pinned list (fx-install.js) into the per-user VST3 folder, then a rescan
const FX_INSTALLS = DRIVER === 'CoreAudio' ? 'BYOD (amps and pedals), ChowTapeModel, Dragonfly Reverb and Surge XT Effects'
  : 'Dragonfly Reverb and Surge XT Effects';
const fxGet = { busy: false, text: '' }; // its progress or result, on every free-effects box
const freeEffects = () => el('details', { className: 'free-fx', open: fxGet.busy || !!fxGet.text }, el('summary', { textContent: 'Get free effects' }),
  el('p', {}, el('button', { type: 'button', className: 'file-btn', textContent: 'Install free effects', disabled: fxGet.busy, onclick: installFx }),
    ` ${FX_INSTALLS} (chorus, phaser, flanger, delay, reverb…), from their makers, for you only.`),
  el('p', { className: 'fx-status', role: 'status', textContent: fxGet.text }), el('p', { textContent: 'More from their sites:' }),
  el('ul', {}, ...FREE_EFFECTS.map(([name, href]) => el('li', {}, el('a', { href, target: '_blank', textContent: name })))));
async function installFx() {
  const show = (text) => { fxGet.text = text; $('mixer').querySelectorAll('.fx-status').forEach((s) => { s.textContent = text; }); };
  fxGet.busy = true;
  $('mixer').querySelectorAll('.free-fx button').forEach((b) => { b.disabled = true; });
  try {
    const r = await window.pingFloyd.native.installFx(show);
    show([r.installed.length && `Installed ${r.installed.join(', ')}: pick one with +.`, r.skipped.length && `Already there: ${r.skipped.join(', ')}.`,
      ...r.failed.map((f) => `Couldn't install ${f}.`)].filter(Boolean).join(' '));
    if (r.installed.length) await loadFx(true); // the rescan, so + lists them
  } catch (e) { show(e.message); }
  fxGet.busy = false;
  renderMixer();
}
const fx = { input: null, side: 'pre', replace: null, list: null }; // the effects dialog: for which strip, side and insert; list: the scanned effects

async function rackDo(input, cmd, args) {
  const part = rtc.part(input);
  try {
    const rack = await window.pingFloyd.native.call(cmd, { key: input.key, ...args });
    if (part?.native) part.native.rack = rack;
    nativeState.note = '';
  } catch (e) { nativeState.note = e.message; }
  renderMixer();
  return !nativeState.note;
}

function openFx(input, side, replace = null) {
  Object.assign(fx, { input, side, replace });
  $('fx-title').textContent = replace ? `Replace ${replace.name}` : side === 'pre' ? 'Add an effect before the amp' : 'Add an effect after the amp';
  $('fx-search').value = '';
  $('fx-dialog').showModal();
  loadFx(false);
}
async function loadFx(rescan) {
  $('fx-error').textContent = '';
  if (!fx.list || rescan) {
    $('fx-list').replaceChildren(el('p', { className: 'hint', textContent: 'Looking for your plug-ins…' }));
    fx.list = await window.pingFloyd.native.call('plugins', { rescan }).catch((e) => { $('fx-error').textContent = e.message; return null; });
  }
  drawFx();
}
// a pick: added at the end of its side, or in the replaced insert's place. The old one goes only once the new one
// loaded (a plug-in that fails to load lost it and its settings), unless the side is full.
async function pickFx(p) {
  $('fx-dialog').close();
  const { input, side, replace } = fx, rack = rtc.part(input)?.native?.rack;
  const index = replace ? rack?.[side].findIndex((s) => s.slot === replace.slot) : 6, full = rack?.[side].length >= 6;
  if (replace && full && !await rackDo(input, 'remove', { slot: replace.slot })) return;
  if (await rackDo(input, 'add', { side, index, uid: p.uid }) && replace && !full) rackDo(input, 'remove', { slot: replace.slot });
}
// the scanned effects, grouped by their VST3 category, filtered by the search
function drawFx() {
  const q = $('fx-search').value.trim().toLowerCase();
  const kind = (p) => p.category.split('|').find((c) => !['Fx', 'Stereo', 'Mono', 'Surround'].includes(c)) ?? 'Other';
  const hits = (fx.list ?? []).filter((p) => `${p.name} ${p.vendor} ${p.category}`.toLowerCase().includes(q));
  const groups = [...Map.groupBy(hits, kind)].sort(([a], [b]) => a.localeCompare(b));
  $('fx-list').replaceChildren(...groups.map(([group, list]) => el('section', {}, el('h3', { textContent: group }),
    ...list.map((p) => el('button', { type: 'button', className: 'fx-pick', ariaLabel: `Add ${p.name}`, onclick: () => pickFx(p) },
      el('b', { textContent: p.name }), el('small', { textContent: p.vendor }))))));
  if (fx.list && !fx.list.length) $('fx-list').append(el('p', { className: 'hint', textContent: 'No VST3 effects found. Install one, then Rescan.' }), freeEffects());
  else if (fx.list && !hits.length) $('fx-list').append(el('p', { className: 'hint', textContent: 'No effect matches.' }));
}
$('fx-search').oninput = drawFx;
$('fx-search').onkeydown = (e) => { if (e.key === 'Enter') e.preventDefault(); }; // the dialog form would close
$('fx-rescan').onclick = () => loadFx(true);
