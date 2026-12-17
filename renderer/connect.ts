// Joining a room: the join screen (names, saved rooms, invite links, hosting), the room's WebSocket, every message it
// sends (handle) and the seamless reconnect. A page module, loaded after menu.js (app.ts's names; load-time code uses
// only earlier files).
import './settings-nav.js';
import type { Member } from './app.js';
import {
  appendMessage,
  atBottom,
  below,
  chatNotice,
  gotEcho,
  gotGifs,
  gotPreview,
  gotRead,
  gotSearch,
  gotSongChat,
  gotSongHistory,
  gotTyping,
  loadUnread,
  messageUpdate,
  noteChat,
  paintBaby,
  paintJump,
  redraw,
  renderChannels,
  renderMessages,
  restoreDraft,
  sayChat,
  sendFailed,
  set$below,
  set$stuck,
  showPins,
  breaksBefore
} from './chat.js';
import { ask, notice, passwordNotice, renderAdmin } from './admin.js';
import { babyFanfare, bethParty, chocoParty, gotSound, gotSounds, magicParty, playCue, renderBoard } from './soundboard.js';
import { chatEffects } from './beth.js';
import { clip, clipAgain, clipSync } from './clip.js';
import { fileSignal } from './files.js';
import { gotClick, gotPlay, gotTime, roomNow, syncClock, together } from './together.js';
import { gotRing, phoneLayout, renderMembers, ringSync, rosterChanged } from './people.js';
import { gotProfile, gotProfiles, paintOwnAvatar, profiles, showMyName } from './profiles.js';
import { gotDm, renderDms } from './dms.js';
import { sendStatus } from './me.js';
import { gotEvents } from './events.js';
import { gotJamNotice, gotJamRoster, gotJamSong, gotJamTicket, gotJams, jam, jamVoiceJoined, openSong, room } from './jam.js';
import { identityFor } from './account.js';
import { signedToast } from './account-discord.js';
import { signinHint } from './account-dialog.js';
import { inviteLink, inviteOf } from './invite.js';
import { joinVoice, renderVoice, renderVoiceChannels, sameVoice, voiceThere } from './voice.js';
import { roomOwnerKey, roomsGoneUnion } from './sync.js';
import { rtc } from './rtc.js';
import { $, SERVER, applyMicState, desktop, el, iconOf, isRoom, keyFor, roomId, saveRetry, send, sendMic, state, storedJson, urlFor } from './app.js';
import { keepPeek, peekRooms, renderRail, roomIcon, switchRoom, unswitch } from './rooms.js';
// ---------- connect ----------
$('name').value = localStorage.name ?? '';
$('address').value = localStorage.address ?? '';
if (!desktop) $('address').placeholder = 'your room name, or an invite link';
// Sharing a screen from a browser works on computers; phone browsers can't (no getDisplayMedia, or touch only).
$('share-btn').hidden = !desktop && !(typeof navigator.mediaDevices?.getDisplayMedia === 'function' && matchMedia('(pointer: fine)').matches);

$('connect-form').onsubmit = (e: SubmitEvent) => {
  e.preventDefault();
  const address = $('address').value.trim();
  const bad = addressError(address);
  if (bad) return showConnectError(bad);
  stopRetry();
  connect(address);
};
function addressError(address: string) {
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
    showConnectError((e as Error).message);
  }
};
$('copy-ip').onclick = () => navigator.clipboard.writeText($('host-ip').textContent);

// Rooms joined on this device, newest first, with the password that worked: the password is typed once, and a room
// is one tap after that. The name stays a free field, so another device (or this one) can join under another name.
// shortcut: the password is kept as typed in localStorage (like the admin key); Forget (×) removes it from this device.
// a room joined on this device and the password that worked (localStorage.rooms)
type SavedRoom = { address: string; password: string; t?: number }; // t: when saved (sync.js roomsUnion, #765)
function savedRooms(): SavedRoom[] {
  const r = storedJson('rooms', []);
  return Array.isArray(r) ? r : [];
}
const savedRoom = (address: string): SavedRoom | undefined => savedRooms().find((r) => r.address === roomId(address));
function saveRooms(rooms: SavedRoom[]) {
  localStorage.rooms = JSON.stringify(rooms.slice(0, 10));
  renderRooms();
}
const forgetRoom = (address: string) => {
  delete localStorage[`peek:${urlFor(address)}`];
  // signed in, synced: forgotten on your other devices too (#765); a guest's forgets never reach an account signed in to later
  if (localStorage.account) localStorage.roomsGone = roomsGoneUnion(JSON.stringify([{ address, t: Date.now() }]), localStorage.roomsGone);
  saveRooms(savedRooms().filter((r) => r.address !== address));
};
function saveRoom(address: string, password: string) {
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

function showConnectError(msg: string) {
  $('connect-error').textContent = msg;
  $('relink').hidden = true; // a private server's Sign in with Discord (handle 'error') shows only with its own message
  $('not-listed').hidden = true; // account-discord.ts acctError's card: a join (or its error) replaces it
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
async function roomKeys(address: string) {
  const keys = await Promise.all([ownerKey(), ...ownerKeysOld()].map((k) => roomOwnerKey(k, urlFor(address), SERVER)));
  state.byKeys = await Promise.all(keys.map(async (k) => [...new Uint8Array(await crypto.subtle.digest('SHA-256', new TextEncoder().encode(k)))].map((b) => b.toString(16).padStart(2, '0')).join('')));
  return keys;
}

// a saved room typed in: its password filled in (the join screen, the rail's +)
const autofill = (address: string, password: string) => {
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
const pasted = (box: HTMLInputElement, pw: HTMLInputElement) => {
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
  if (inv && inv.address !== roomId(state.address!)) switchRoom(inv.address, inv.password);
});
const copied = (link: string, ok: () => void, fail: () => void) => navigator.clipboard.writeText(link).then(ok, fail);
$('invite-btn').onclick = () =>
  copied(
    inviteLink(SERVER.replace(/^ws/, 'http'), roomId(state.address!), savedRoom(state.address!)?.password ?? $('password').value),
    () => notice('Invite link copied. It carries the room password: share it only with friends.'),
    () => notice("Couldn't copy the invite link.")
  );
$('invite-app').onclick = () =>
  copied(
    inviteLink(location.origin, roomId($('address').value), $('password').value),
    () => showConnectError("Copied: paste it into the desktop app's Room box."),
    () => showConnectError("Couldn't copy the invite.")
  );

function connect(address: string) {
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

// a message from the room: its shape is the room's (rules.js); each case reads what its type carries
function handle(msg: any): unknown {
  switch (msg.t) {
    case 'error':
      stopRetry();
      if (!state.joined) {
        // a private server (server/accounts.ts isPrivate): signed in, the join's 1 s identity wait may have run out (or held
        // an older token), so once more with a new one and 5 s; then the message, and Host (the desktop's) is the way
        if (msg.code === 'privateServer' && localStorage.account && !state.privateRetried) {
          const address = state.address!,
            wait = (state.privateWait = {}); // Cancel, a new Join (stopRetry) or another attempt end the wait
          state.privateRetried = true;
          state.ws = null; // its close neither retries nor says "Could not reach"
          return identityFor(urlFor(address), 5000, true).then((id) => state.privateWait === wait && !state.ws && (id ? connect(address) : handle(msg)));
        }
        state.privateRetried = false;
        unswitch();
        // an account from before #613: Discord linked, its name not kept yet (the identity says relink): a Discord sign-in confirms it
        const relink = msg.code === 'privateServer' && localStorage.account && storedJson('accountIds', {}, sessionStorage)[new URL(urlFor(state.address!)).origin]?.relink;
        showConnectError(relink ? 'Sign in with Discord again to confirm your access.' : msg.code === 'privateServer' && !desktop ? `${msg.msg} Host needs the desktop app.` : msg.msg);
        $('relink').hidden = !relink;
        return;
      }
      // removed by an admin, or the room deleted (#772: forgotten here too, so nothing rejoins and makes it again): start
      // clean on the join screen, without rejoining
      if (msg.code === 'deleted') forgetRoom(roomId(state.address!)); // saved by its id (lowercase), as typed may not be
      sessionStorage.removed = msg.msg;
      state.ws = null; // so its close doesn't reconnect
      return location.reload();
    case 'key':
      localStorage[keyFor(state.address!)] = msg.key;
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
      room?.paintMove(); // an open song's Move to Google Drive button
      room?.paintPending(); // a take too big without a Drive: Save to a file, or Upload once one is linked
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
        saveRetry(state.address!);
        state.ws = null;
        return location.reload();
      }
      state.reconnecting = 0;
      state.room = state.ws; // our joined socket (pagehide; state.ws is nulled before some reloads)
      $('reconnecting').hidden = true;
      state.resume = msg.resume && { id: msg.id, secret: msg.resume }; // a new secret each welcome
      if (msg.key) localStorage[keyFor(state.address!)] = msg.key; // a new room: whoever made it is its admin
      saveRoom(state.address!, $('password').value);
      signinHint(); // account-dialog.ts: once, for a guest who used the app before
      delete sessionStorage.left;
      state.joined = true;
      window.pingFloyd?.benchLog?.('joined'); // --bench-log (main.ts), and the room view's first frame: main keeps only the first interactive (boot.js)
      requestAnimationFrame(() => setTimeout(() => window.pingFloyd?.benchLog?.('interactive')));
      state.drive = null;
      state.open = msg.open === true;
      state.babytalk = msg.babytalk === true;
      state.babySeed = msg.babySeed ?? 0;
      if (isRoom(state.address!)) send({ t: 'drive', do: 'status' }); // only the room server has Drive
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
      signedToast(); // account-discord.ts: a Discord sign-in or link that finished before this welcome
      $('room-name').textContent = state.address === '127.0.0.1' ? 'Your hosted room' : roomId(state.address!);
      document.title = `${$('room-name').textContent} · Ping Floyd`;
      $('invite-btn').hidden = !isRoom(state.address!); // an invite opens the room server's rooms: a web page can't reach a host
      renderChannels();
      renderMessages();
      renderRail();
      peekRooms();
      if (!back && !phoneLayout.matches) $('chat-input').focus(); // phones: no keyboard comes up here, and the focus would hide the tabs (typing-open); a reconnect leaves focus where it is
      if (msg.iceServers) rtc.iceServers = msg.iceServers; // the room server's TURN logins
      state.fileMax = msg.fileMax; // chat files stored in the room up to this size (files.js storeFile); a host sends none
      syncClock(); // the room clock (together.js)
      // a reconnect keeps the pictures and profiles of friends not back yet (a restarted room has only those sent again)
      state.pics = new Map([...(back ? state.pics : []), ...Object.entries(msg.pics ?? {}).map(([id, pic]): [number, any] => [Number(id), pic])]);
      if (localStorage.pic) send({ t: 'avatar', pic: localStorage.pic });
      // signed-in accounts not here (#610); a host sends none (no Guests or Offline there). A long list starts folded.
      state.offline = msg.offline && new Map(msg.offline.map((r: { who: string }) => [r.who, r]));
      if (!back) $('offline-group').open = !(msg.offline?.length > 10);
      sendStatus(true); // me.ts: your status line, idle/DND, the DAW you're in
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
        listen.forEach((i: number) => {
          if (rtc.inputs[i]) rtc.inputs[i].listen = true;
        });
        if (v) setTimeout(() => joinVoice(voiceThere(v) ? v : state.voiceChannels[0])); // a song's jam voice too, if the song is still there
        // the mixer and an open song come back too (desktop: Electron resumes audio without a tap), so monitoring goes on
        if (desktop && song && jam.list.some((s: { id: string }) => s.id === song)) openSong(song);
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
      const now = new Set<number>(msg.members.filter((m: Member) => sameVoice(m) && m.id !== state.me).map((m: Member) => m.id));
      if (state.inVoice && !state.deafened && localStorage.soundJoin !== 'off') {
        if ([...now].some((id) => !was.has(id))) playCue('join');
        else if ([...was].some((id) => !now.has(id))) playCue('leave');
      }
      state.members = msg.members;
      for (const m of state.rawMembers!) state.offline?.delete(m.who); // here now (the room's list: a ghosted call-mate who just left is Offline): Online, and not Offline again unless the room says so
      renderMembers();
      renderVoice();
      gotJamRoster?.(); // the record lock (rec)
      clipSync?.(); // the clip buffer runs only while the roster shows it (clip)
      ringSync(); // a ring stops when its caller leaves their channel (people.ts)
      // start calls only once the room has us in this channel: it sends this roster to everyone before relaying our
      // offers, so theirs accept them. A roster with us elsewhere (an older one after a quick switch back and forth)
      // makes the others hang up on us, so hang up too, or the next roster would find our stale ends and not redial.
      if (state.inVoice) rtc.syncPeers(sameVoice(msg.members.find((m: Member) => m.id === state.me)) ? [...now] : []);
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
    case 'ring': // a friend ringing you into voice (people.ts)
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

rtc.sendSignal = (to: number, data: object) => send({ t: 'signal', to, data });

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
  const k = together.click!,
    bar = (k.beats * 60000) / k.bpm;
  return { bpm: k.bpm, beats: k.beats, id: k.id, at: k.at + Math.round((roomNow() - k.at) / bar) * bar };
}
// A roster (raw, as the room sent it) with ghosts: members not back yet kept as they were, until they are back (in the room,
// and in voice again if they were) or GHOST_MS, so calls, tiles, cues, DMs and badges don't flicker. Ghosted: everyone,
// after our own reconnect; and a friend in our call who drops out of the room while the call itself is still connected
// (their app is reconnecting: an app that leaves says so first, pagehide). A ghost whose call drops, or who never comes
// back, goes: then we hang up on them (an older app, or the fallback reload, comes back under a new id: its ghost goes as soon as its name is back, and it is called anew).
function ghosted(list: Member[], gone?: number) {
  const g = (state.ghosts ??= new Map()),
    now = Date.now(),
    raw = new Map(list.map((m) => [m.id, m]));
  const named = new Map(list.map((m) => [m.name.toLowerCase(), m.id])); // names are unique in a room: theirs under another id is them back anew (a reload)
  const up = (id: number) => rtc.peers.get(id)?.pc.connectionState === 'connected',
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
  else if (had) rtc.peers.forEach((p: any) => p.pc.signalingState === 'have-local-offer' && rtc.sendSignal(p.id, { description: p.pc.localDescription }));
  return g.size ? [...list.filter((m) => !g.has(m.id)), ...[...g.values()].map((x) => x.m)].sort((a, b) => a.id - b.id) : list; // join order, as the servers send it
}

// the e2e stubs these two (scripts/e2e-lib.js assigns through set$<name>)
function set$connect(v: typeof connect) {
  // @ts-expect-error: a function declaration, replaced only by an e2e stub
  connect = v;
}
function set$handle(v: typeof handle) {
  // @ts-expect-error: a function declaration, replaced only by an e2e stub
  handle = v;
}
export {
  addressError,
  autofill,
  connect,
  copied,
  forgetRoom,
  handle,
  invite,
  ownerKey,
  ownerKeysOld,
  pasted,
  renderRooms,
  roomKeys,
  saveRoom,
  saveRooms,
  savedRoom,
  savedRooms,
  set$connect,
  set$handle,
  showConnectError,
  stopRetry
};
