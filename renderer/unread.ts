// Unread and notifications: what you haven't seen per channel (saved per room, and on the room server when signed in),
// the badge, the bell's levels and mutes, desktop notifications, Do Not Disturb, User settings > Notifications. A page
// module (load-time code uses only earlier files).
import './song-chat.js';
import { fromMe, openChannel, paintNewBar, renderChannels, renderMessages } from './chat.js';
import { mentionsMe } from './chat-format.js';
import { paintTyping, typing } from './chat-send.js';
import { chatName, isSongChat, paintSongChat, songChannel, songChatInView, songChatShown, songOf } from './song-chat.js';
import { admin, amAdmin, ask, notice } from './admin.js';
import { LEVELS, alertOf, badgeOf, muteOn } from './alerts.js';
import { $, desktop, el, renderRail, setIcon, setPressed, setToggle, state, storedJson, urlFor } from './app.js';
import { FILE_TAG } from './files.js';
import { renderJams } from './jam.js';
import { copyText, openMenu } from './menu.js';
import { MSG_FILE_MAX, msgSoundError, msgSoundKind } from './msg-sound.js';
import { dms, phoneLayout } from './people.js';
import { openSettings } from './settings-nav.js';
import * as soundboard from './soundboard.js';
import { playCue, set$cueCtx, set$customBuf, set$soundHas, soundHas, soundPut } from './soundboard.js';
import { uiSegments } from './ui.js';
import type { Msg } from './chat.js';
// Unread: per channel, messages newer than the last one seen (by ts, saved per room), and how many mention you.
const unread = new Map<string, { n: number; mentions: number }>(); // channel -> { n, mentions }
let seen: Record<string, number> = {}; // channel -> ts of the newest message seen
const seenKey = () => `seen:${urlFor(state.address!)}`;
const newest = (c: string): number => state.history[c]?.at(-1)?.ts ?? 0;
const chatInView = () =>
  !state.dm && document.visibilityState === 'visible' && document.hasFocus() && (phoneLayout.matches ? document.body.dataset.tab === 'chat' : document.body.dataset.view !== 'call');
function loadUnread() {
  // on welcome
  const stored = storedJson(seenKey(), null);
  seen = rules.dict(stored ?? Object.fromEntries(state.channels.map((c) => [c, newest(c)]))); // a room new on this device: nothing is new
  guessed = new Set(stored ? [] : state.channels); // ...until the room server says what your account read there (gotRead)
  unread.clear();
  loadLevels();
  state.channels.forEach(recount);
  paintUnread(); // welcome's renderMessages marks the open channel seen (after drawing its New line)
  askToNotify();
}
function recount(c: string) {
  // a channel's unread from its history (on welcome; after an unread message is edited or deleted)
  unread.delete(c);
  for (const m of state.history[c] ?? []) if (m.ts > (seen[c] ?? 0) && !fromMe(m)) countUnread(c, m);
}
function countUnread(c: string, m: Msg) {
  const u = unread.get(c) ?? { n: 0, mentions: 0 };
  u.n++;
  if (mentionsMe(m)) u.mentions++;
  unread.set(c, u);
}
// Mark as read / unread: seen[c] is a time, so unread is everything after it. A channel marked unread while open stays so until you leave it.
let kept: string | null = null;
function markChannelSeen(c: string, ts: number) {
  seen[c] = ts;
  saveSeen(c);
  recount(c);
  renderChannels();
  paintUnread();
}
function markRead(c: string) {
  const held = kept === c;
  if (held) kept = null;
  markChannelSeen(c, Math.max(seen[c] ?? 0, newest(c)));
  if (held)
    renderMessages(); // its New line goes
  else if (c === state.channel && !state.dm) {
    $('messages').querySelector('.new-line')?.remove();
    paintNewBar();
  }
}
// the whole room: every channel and song chat with unread (Shift+Esc, the room's right-click menu)
const markRoomRead = () => [...unread.keys()].forEach(markRead);
// Esc marks the open channel read, Shift+Esc the room (#744, like Discord): only when nothing else took the key (a reply,
// an edit, suggestions, a menu, a dialog) and the chat is on screen
document.addEventListener('keydown', (e: KeyboardEvent) => {
  if (e.key !== 'Escape' || e.defaultPrevented || e.altKey || e.ctrlKey || e.metaKey || !state.joined || document.querySelector('dialog:modal, :popover-open')) return;
  if (e.target !== document.body && !(e.target as Element).closest?.('.main')) return;
  if (phoneLayout.matches ? document.body.dataset.tab !== 'chat' : document.body.dataset.view === 'call') return;
  if (e.shiftKey) markRoomRead();
  else if (!state.dm) markRead(state.channel);
});
function markUnread(m: Msg) {
  if (!state.channels.includes(m.channel) || m.ts <= 1) return;
  kept = m.channel;
  markChannelSeen(m.channel, m.ts - 1);
  if (m.channel === state.channel) renderMessages(); // its New line moves here
}
function chatShown() {
  // the open channel counts as seen while it's on screen
  songChatShown(); // and an open song's chat
  paintTyping();
  if (kept && kept !== state.channel) kept = null;
  if (!state.joined || !chatInView() || kept) return;
  seen[state.channel] = Math.max(seen[state.channel] ?? 0, newest(state.channel));
  saveSeen(state.channel);
  if (unread.delete(state.channel)) {
    renderChannels();
    paintUnread();
  }
}
// Read state on the room server (#744): signed in, the seen times newer than the server's go up (gathered: flushReads), and the server's (after a join, and from your other devices) come back here (gotRead): the newest
// wins. Guests keep it on this device only.
// Only channels really seen here go up (toSend), never loadUnread's guesses for a room new on this device (guessed).
const sentReads: Record<string, number> = {}, // channel -> the time the server has
  toSend = new Set<string>();
let readTimer = 0,
  guessed = new Set<string>();
function saveSeen(c: string) {
  localStorage[seenKey()] = JSON.stringify(seen);
  guessed.delete(c);
  if (!localStorage.account) return;
  toSend.add(c);
  readTimer ||= setTimeout(flushReads, 30e3);
}
// at most every 30 s (each send spends the room's daily writes for your address), and at once when the page is hidden or
// goes: your other devices need it once you look away
function flushReads() {
  clearTimeout(readTimer);
  readTimer = 0;
  if (!state.joined || !toSend.size || sessionStorage.left) return; // kept for the next one; none after Leave (the room just forgot you, #610)
  const reads = rules.newerReads(sentReads, Object.fromEntries([...toSend].map((x) => [x, seen[x]])));
  if (Object.keys(reads).length) {
    // state.room, not send(): a room switch or Leave nulls state.ws before its reload's pagehide (as app.js's pagehide)
    if (state.reconnecting || state.room?.readyState !== 1) return void (readTimer = setTimeout(flushReads, 30e3)); // kept, tried again
    state.room.send(JSON.stringify({ t: 'read', reads }));
    Object.assign(sentReads, reads);
  }
  toSend.clear();
}
document.addEventListener('visibilitychange', () => document.hidden && flushReads());
addEventListener('pagehide', flushReads);
function gotRead(raw: unknown) {
  const reads: Record<string, number> = rules.readsOf(raw);
  Object.assign(sentReads, rules.newerReads(sentReads, reads));
  const got: Record<string, number> = rules.newerReads(seen, reads);
  for (const c of guessed) if (Object.hasOwn(reads, c)) got[c] = reads[c]; // new on this device: what the account read, not the guess
  guessed.clear();
  if (!Object.keys(got).length) return;
  Object.assign(seen, got);
  localStorage[seenKey()] = JSON.stringify(seen);
  Object.keys(got).forEach(recount);
  if (got[state.channel] && !state.dm) {
    $('messages').querySelector('.new-line')?.remove(); // read on another device
    paintNewBar();
  }
  renderChannels();
  paintUnread();
}
function unreadBadge(b: HTMLElement, c: string) {
  // called by renderChannels
  const u = unread.get(c);
  b.classList.toggle('unread', !!u && !isMuted(c)); // a muted channel never looks unread (#744)
  b.classList.toggle('muted', isMuted(c));
  if (u?.mentions && !isMuted(c)) b.append(el('span', { className: 'badge', textContent: u.mentions, title: `${u.mentions} mentioning you` })); // a muted channel: the dot only
}
let songsPainted = '';
function paintUnread() {
  // a song chat's dot in the Jams list (jam.js): the list is rebuilt only when which songs have one changes (a rebuild
  // drops keyboard focus), not per message; the open song's Chat count is painted on its own
  const songs = [...unread]
    .filter(([c]) => isSongChat(c))
    .map(([c, u]) => `${c}:${isMuted(c) ? 0 : u.mentions}`)
    .sort()
    .join();
  if (songs !== songsPainted) {
    songsPainted = songs;
    renderJams?.();
  } else paintSongChat();
  const counted = ([c]: [string, ...unknown[]]) => state.channels.includes(c) || !!songOf(c); // a deleted channel's or song's doesn't count
  const n = [...unread].reduce((sum, [c, u]) => sum + (counted([c]) ? u.n : 0), 0);
  document.title = `${n ? `(${n}) ` : ''}${document.title.replace(/^\(\d+\) /, '')}`; // keeps whatever title the page has
  document.querySelector('.tabs [data-tab="chat"]')!.classList.toggle('unread', n > 0 || [...dms.values()].some((c) => c.unread)); // phones (and ☰)
  // desktop: the taskbar overlay / Dock badge and the tray icon (main.js); a number for mentions and DMs, else a dot
  const b = badgeOf(
    [...unread].filter(counted),
    levelOf,
    [...dms.values()].reduce((s, c) => s + (c.unread || 0), 0),
    isMuted,
    localStorage.notifyBadge !== 'off'
  );
  if (!window.pingFloyd || `${b.count}/${b.dot}` === badgeSent) return;
  badgeSent = `${b.count}/${b.dot}`;
  window.pingFloyd.badge({ ...b, image: b.count || b.dot ? badgeImage(b.count) : '' });
}
let badgeSent = '0/false'; // main starts with none
function badgeImage(count: number) {
  // Windows' taskbar overlay: a red circle with the number (9+), or a smaller dot
  const c = document.createElement('canvas'),
    g = c.getContext('2d')!;
  c.width = c.height = 32;
  g.fillStyle = '#f23f43';
  g.beginPath();
  g.arc(16, 16, count ? 16 : 10, 0, 2 * Math.PI);
  g.fill();
  if (count) {
    Object.assign(g, { fillStyle: '#fff', font: 'bold 20px sans-serif', textAlign: 'center', textBaseline: 'middle' });
    g.fillText(count > 9 ? '9+' : String(count), 16, 17);
  }
  return c.toDataURL('image/png');
}
function noteChat(m: Msg) {
  // every chat message that arrives (a song chat's too)
  typing.delete(m.from);
  if (m.fwd && m.from === state.me) notice(`Forwarded to ${chatName(m.channel)}.`);
  const song = isSongChat(m.channel);
  const here = song ? songChatInView(m.channel) : m.channel === state.channel && chatInView();
  if (here) (song ? songChatShown : chatShown)();
  else if (!fromMe(m)) {
    countUnread(m.channel, m);
    if (!song) renderChannels();
    paintUnread();
    paintTyping();
  } // a song chat isn't in the channel list
  raise(m, { level: levelOf(m.channel), here, title: `${m.name} in ${chatName(m.channel)}`, tag: `chat-${m.channel}`, open: () => openChannel(m.channel, m.ts) });
}
document.addEventListener('visibilitychange', chatShown);
addEventListener('focus', chatShown); // read only once you look: chatInView needs the window focused
document.querySelectorAll('.tabs button').forEach((b) => b.addEventListener('click', chatShown));

// ---------- notifications (alerts.js decides): per channel All / Mentions / Nothing (the bell, saved per room), the
// message sound (profile dialog), Do Not Disturb (the moon by your name), the badge and taskbar flash (main.js).
// The web app asks for permission once, on the first click after joining (browsers want a click for it).
const away = () => document.hidden || !document.hasFocus();
const levelsKey = () => `notify:${urlFor(state.address!)}`;
let levels: Record<string, string> = {}; // channel -> level, this room's (loadLevels on welcome)
function loadLevels() {
  levels = rules.dict(storedJson(levelsKey(), {}));
}
// no level of its own: a song's chat follows User settings' Song chats (All), a text channel this room's default
// (`notifyRoom:<url>`), else the old single bell (`notify`), else Only @mentions
const levelIn = (v: string | undefined, d: string): string => (v !== undefined && LEVELS.includes(v) ? v : d);
const levelOf = (c: string): string =>
  levels[c] ??
  (isSongChat(c) ? levelIn(localStorage.songLevel, 'all') : levelIn(localStorage[`notifyRoom:${state.address ? urlFor(state.address) : ''}`], localStorage.notify === 'all' ? 'all' : 'mentions'));
// A mute is a time (ms since 1970; 0 = until turned back on) in `mute:<url>` (the room) or `mute:<url>:<channel>`, checked
// when used (alerts.js muteOn), never by a timer
const roomMuteKey = (address = state.address) => `mute:${urlFor(address!)}`;
const isMuted = (c: string) => !!state.address && (muteOn(localStorage[roomMuteKey()]) || muteOn(localStorage[`${roomMuteKey()}:${c}`]));
let pingAt = 0;
function raise(m: Msg, { dm = false, level, here, title, tag, open }: { dm?: boolean; level?: string; here: boolean; title: string; tag: string; open: () => void }) {
  if (fromMe(m)) return;
  const a = alertOf({
    level,
    dm,
    mention: mentionsMe(m),
    away: away(),
    here,
    dnd: localStorage.dnd === '1',
    deafened: state.deafened,
    sound: localStorage.msgSound !== 'off',
    toast: localStorage.notifyToast !== 'off',
    flash: localStorage.notifyFlash !== 'off',
    muted: isMuted(m.channel)
  });
  if (a.sound && Date.now() - pingAt > 1000) {
    // one ping a second at most
    pingAt = Date.now();
    playCue('message');
  }
  if (a.attention) window.pingFloyd?.attention();
  if (a.notify) toast(title, m.text, tag, open, a.sound);
}
const toastAt = new Map(); // tag -> when it last showed
function toast(title: string, body: string, tag: string, open: () => void, silent = false, test = false) {
  if (!('Notification' in window) || Notification.permission !== 'granted') return;
  if (localStorage.notifyToast === 'off' && !test) return; // Desktop notifications off: none, ever (the test button aside)
  if (Date.now() - (toastAt.get(tag) ?? 0) < 3000) return; // a burst in one channel (or song) is one notification
  toastAt.set(tag, Date.now());
  let n;
  try {
    n = new Notification(title, { body: body.replace(FILE_TAG, '').slice(0, 200), tag, silent });
  } catch {
    return;
  } // Android Chrome throws: it shows notifications only from a service worker
  n.onclick = () => {
    window.focus();
    window.pingFloyd?.showWindow();
    open();
    n.close();
  };
}
function askToNotify() {
  if (desktop || !('Notification' in window) || Notification.permission !== 'default' || localStorage.notifyAsked) return;
  addEventListener(
    'click',
    () => {
      localStorage.notifyAsked = 1;
      Notification.requestPermission()?.catch(() => {});
    },
    { once: true }
  );
}
// a level: its icon, its name, its short name (a value on the right, a segment)
const BELLS: Record<string, [string, string, string]> = { all: ['bell-ring', 'All messages', 'All'], mentions: ['bell', 'Only @mentions', '@mentions'], none: ['bell-off', 'Nothing', 'Nothing'] };
// when a mute stored as v ends: "until 3:40 PM", another day's with its weekday, or (0) until you unmute
function muteEnd(v: string) {
  if (!+v) return 'until you unmute';
  const d = new Date(+v);
  return `until ${d.toLocaleTimeString([], { ...(d.toDateString() !== new Date().toDateString() && { weekday: 'short' }), hour: 'numeric', minute: '2-digit' })}`;
}
// a channel's bell (or a song chat's: its panel has its own); its icon shows the level, a click opens bellMenu. Muted (the
// channel or the room) it's an amber bell-off (menu.css), so it reads apart from Nothing
function paintNotify(btn = $('notify-btn'), c = state.channel) {
  const muted = isMuted(c),
    end = muted && [localStorage[roomMuteKey()], localStorage[`${roomMuteKey()}:${c}`]].find((v) => muteOn(v));
  const [icon, what] = muted ? ['bell-off', `Muted ${muteEnd(end)}`] : BELLS[levelOf(c)];
  setIcon(btn, icon, `Notifications for ${chatName(c)}: ${what}`); // three levels: the name says which (no aria-pressed)
  btn.classList.toggle('bell-muted', muted);
}
paintNotify();
function paintBells() {
  paintNotify();
  if (!$('jam-chat').hidden) paintNotify($('jam-chat-bell'), songChannel());
}
function setLevel(c: string, v: string) {
  levels[c] = v;
  localStorage[levelsKey()] = JSON.stringify(levels);
  paintBells();
  paintUnread();
  renderChannels();
  if ('Notification' in window && Notification.permission === 'default') Notification.requestPermission()?.catch(() => {});
}
// a room's default level (`notifyRoom:<url>`): its channels' without their own
const roomLevel = (address: string) => levelIn(localStorage[`notifyRoom:${urlFor(address)}`], localStorage.notify === 'all' ? 'all' : 'mentions');
function setRoomLevel(address: string, v: string) {
  localStorage[`notifyRoom:${urlFor(address)}`] = v;
  paintBells();
  paintUnread();
  renderChannels();
  renderRail();
}
$('notify-btn').onclick = () => bellMenu(state.channel, $('notify-btn'));
$('jam-chat-bell').onclick = () => bellMenu(songChannel(), $('jam-chat-bell'));
const MUTES: [string, number][] = [
  ['15 minutes', 15 * 60e3],
  ['1 hour', 3600e3],
  ['8 hours', 8 * 3600e3],
  ['24 hours', 24 * 3600e3],
  ['Until I turn it back on', 0]
];
function setMute(key: string, ms?: number) {
  // ms undefined: unmute
  for (const k of Object.keys(localStorage)) if (k.startsWith('mute:') && !muteOn(localStorage[k])) delete localStorage[k]; // the ended ones
  if (ms === undefined) delete localStorage[key];
  else localStorage[key] = ms ? Date.now() + ms : 0;
  paintBells();
  renderChannels();
  renderRail();
  paintUnread();
}
// The menus' notification rows (#772 d): the three levels as radio items; "Mute <what> ▸" its durations, or once muted
// "Unmute <what>" with when it ends on the right. wrap: around each action (the channel list puts the focus back)
const levelItems = (now: string, pick: (v: string) => void) => Object.entries(BELLS).map(([v, [, text]]) => ({ text, act: () => pick(v), check: now === v }));
function muteItem(what: string, key: string, wrap = (f: () => void) => f) {
  const v = localStorage[key];
  return muteOn(v)
    ? { text: `Unmute ${what}`, icon: 'bell-ring', hint: muteEnd(v), act: wrap(() => setMute(key)) }
    : { text: `Mute ${what}`, icon: 'bell-off', sub: MUTES.map(([text, ms]) => ({ text, act: wrap(() => setMute(key, ms)) })) };
}
// a room's (its rail menu): Notifications ▸ showing its default level, and Mute room ▸
function roomNotifyItems(address: string) {
  const now = roomLevel(address);
  return [{ text: 'Notifications', icon: BELLS[now][0], hint: BELLS[now][2], sub: levelItems(now, (v) => setRoomLevel(address, v)) }, muteItem('room', roomMuteKey(address))];
}
// a text channel's right-click menu (menu.js): Mark as read, Notifications ▸ showing its level, Mute channel ▸, its link; admins delete it
function channelItems(c: string) {
  const back = (act: () => void) => () => {
    act();
    $('channels').querySelectorAll('.channel')[state.channels.indexOf(c)]?.focus();
  }; // the list was redrawn: its row again
  const now = levelOf(c);
  return [
    { text: 'Mark as read', icon: 'check-check', act: back(() => markRead(c)) },
    { text: 'Notifications', icon: BELLS[now][0], hint: BELLS[now][2], sub: levelItems(now, (v) => back(() => setLevel(c, v))()) },
    muteItem('channel', `${roomMuteKey()}:${c}`, back),
    '-',
    { text: 'Copy link', icon: 'link', act: () => copyText(`pf:${c}`) },
    // shortcut: no Rename: the room server has no op to rename a channel (its history and links go by name); add one with it (#667)
    ...(amAdmin()
      ? ['-', { text: 'Delete channel', icon: 'trash-2', danger: true, act: () => ask(`Delete #${c}? Its messages are deleted too.`, 'Delete', () => admin('deletechannel', { name: c })) }]
      : [])
  ];
}
// The bell (#772 d): this chat's level as segments (it stays open), Mute ▸ for it; then the room's, apart (its default and
// its mute, in Room ▸, showing its state), and the rest in User settings
function bellMenu(c: string, anchor: HTMLElement) {
  const song = isSongChat(c),
    seg = uiSegments(
      { ariaLabel: `Notify me about ${chatName(c)}` },
      Object.entries(BELLS).map(([v, [, text, short]]) => [v, short, text]),
      levelOf(c)
    );
  seg.onchange = () => setLevel(c, seg.value);
  const now = roomLevel(state.address!),
    roomKey = roomMuteKey();
  openMenu(anchor, [
    { heading: chatName(c) },
    el('div', { className: 'menu-seg' }, seg),
    muteItem(song ? 'song chat' : 'channel', `${roomKey}:${c}`),
    '-',
    {
      text: 'This room',
      icon: 'users',
      hint: muteOn(localStorage[roomKey]) ? 'Muted' : song ? '' : BELLS[now][2], // a song's chat has its own default (User settings)
      sub: [...(song ? [] : [{ heading: 'Room default' }, ...levelItems(now, (v) => setRoomLevel(state.address!, v)), '-']), muteItem('room', roomKey)]
    },
    { text: 'Notification settings', icon: 'settings', act: () => openSettings('us-notify-title') }
  ]);
}
function paintDnd() {
  setToggle($('dnd-btn'), localStorage.dnd === '1', ['moon', 'Do Not Disturb is on: no sounds or notifications. Turn it off'], ['moon', 'Do Not Disturb']);
}
paintDnd();
$('dnd-btn').onclick = () => {
  if (localStorage.dnd === '1') delete localStorage.dnd;
  else localStorage.dnd = '1';
  paintDnd();
};

// User settings > Notifications: switches (each saved as 'off' when off, so a missing key means on, as msgSound always was;
// those in OFF_BY_DEFAULT saved as 'on' when on). shortcut: jam events have global switches only, per song waits for #629.
const OFF_BY_DEFAULT = ['jamTakes'];
const switchOn = (key: string) => (OFF_BY_DEFAULT.includes(key) ? localStorage[key] === 'on' : localStorage[key] !== 'off');
const SWITCHES = {
  'us-toast': 'notifyToast',
  'us-badge': 'notifyBadge',
  'us-flash': 'notifyFlash',
  'us-snd-msg': 'msgSound',
  'us-snd-join': 'soundJoin',
  'us-snd-mute': 'soundMute',
  'us-snd-board': 'soundBoard',
  'us-jam-voice': 'jamVoice',
  'us-jam-song': 'jamSongs',
  'us-jam-take': 'jamTakes'
};
function paintSwitches() {
  for (const [id, key] of Object.entries(SWITCHES)) setPressed($(id), switchOn(key));
  $('us-song').value = levelIn(localStorage.songLevel, 'all');
  $('us-snd-kind').value = msgSoundKind(localStorage.msgSoundKind, soundHas);
  $('us-snd-pick').hidden = $('us-snd-kind').value !== 'custom';
  const blocked = 'Notification' in window && Notification.permission === 'denied';
  $('us-toast-hint').hidden = !blocked;
  $('us-toast').disabled = blocked; // not ON while nothing can show
  if (blocked) setPressed($('us-toast'), false);
  $('us-toast-hint').textContent = blocked
    ? desktop
      ? "Notifications are blocked: allow Ping Floyd in your system's notification settings."
      : 'Notifications are blocked: click the lock by the address, allow Notifications, then reload.'
    : '';
}
for (const [id, key] of Object.entries(SWITCHES)) {
  $(id).onclick = () => {
    if (switchOn(key) === OFF_BY_DEFAULT.includes(key)) delete localStorage[key];
    else localStorage[key] = OFF_BY_DEFAULT.includes(key) ? 'on' : 'off';
    paintSwitches();
    paintUnread(); // the badge switch
  };
}
// The message sound's choice. Custom: a file of ≤ 200 KB and ≤ 3 s, kept in IndexedDB on this device (soundboard.js)
const setKind = (k: string) => {
  if (k === 'uhoh') delete localStorage.msgSoundKind;
  else localStorage.msgSoundKind = k;
  paintSwitches();
};
$('us-snd-kind').onchange = () => {
  $('us-snd-err').textContent = '';
  const k = $('us-snd-kind').value;
  if (k === 'custom' && !soundHas) $('us-snd-pick').hidden = false;
  else setKind(k); // chosen only once a file passes; never a file dialog from change (arrow keys fire it)
};
$('us-snd-pick').onclick = () => $('us-snd-file').click();
$('us-snd-play').onclick = () => playCue('message');
$('us-snd-file').onchange = async () => {
  const f = $('us-snd-file').files[0];
  $('us-snd-file').value = '';
  $('us-snd-err').textContent = '';
  if (!f) return;
  const err = (t: string) => {
    $('us-snd-err').textContent = t;
    paintSwitches();
  };
  if (f.size > MSG_FILE_MAX) return err(msgSoundError(f.size, 1));
  const bytes = await f.arrayBuffer();
  const ctx: AudioContext = soundboard.cueCtx ?? set$cueCtx(new AudioContext()); // (by its namespace: its `let cueCtx = null` is too loose for strict by name)
  let buf;
  try {
    buf = await ctx.decodeAudioData(bytes.slice(0));
  } catch {
    return err("That isn't a sound this app can play.");
  }
  const bad = msgSoundError(f.size, buf.duration);
  if (bad) return err(bad);
  try {
    await soundPut({ name: f.name.slice(0, 80), bytes });
  } catch {
    return err("This browser won't keep the file.");
  }
  set$customBuf(buf);
  set$soundHas(true);
  setKind('custom');
  $('us-snd-note').textContent = `Using ${f.name.slice(0, 80)}. It stays on this device only.`;
};
$('us-song').onchange = () => {
  if ($('us-song').value === 'all') delete localStorage.songLevel;
  else localStorage.songLevel = $('us-song').value;
  paintUnread();
};
$('us-test-toast').onclick = async () => {
  if (!('Notification' in window)) return notice('This browser has no notifications.');
  if (Notification.permission === 'default') await Notification.requestPermission()?.catch(() => {});
  paintSwitches();
  toast('Ping Floyd', 'This is a test notification.', `test-${Date.now()}`, () => {}, false, true);
};
// the e2e's (scripts/e2e-lib.js)
function set$pingAt(v: number) {
  return (pingAt = v);
}
function set$levels(v: Record<string, string>) {
  return (levels = v);
}
export {
  away,
  channelItems,
  chatInView,
  chatShown,
  gotRead,
  isMuted,
  kept,
  levelIn,
  levelOf,
  levels,
  levelsKey,
  loadUnread,
  markRead,
  markRoomRead,
  markUnread,
  newest,
  noteChat,
  paintNotify,
  paintSwitches,
  paintUnread,
  pingAt,
  raise,
  recount,
  roomMuteKey,
  roomNotifyItems,
  saveSeen,
  seen,
  seenKey,
  toast,
  toastAt,
  unread,
  unreadBadge,
  set$pingAt,
  set$levels
};
