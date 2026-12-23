// What the page itself shows (not the room's state): the tab, the open conversation, the drawer, and the browser's
// own jobs: the phone layout, keeping the screen on in a call, and staying on the deployed version.
import { core, signin, session, send, me, myVoice, openMic, closeMic, notice, inbox } from './core.svelte.js';

// web.md: phones are ≤700 px wide, or a touch screen ≤500 px tall (on its side)
const PHONE = '(max-width: 700px), (pointer: coarse) and (max-height: 500px)';
const phoneQuery = matchMedia(PHONE);

export const ui = $state({
  phone: phoneQuery.matches,
  visible: document.visibilityState === 'visible', // read only while it's shown
  tab: 'chat', // chat | voice | jams | people (phones; a computer shows them all)
  view: { kind: 'channel', name: '' }, // or the inbox: { kind: 'dm', with: conversation key or null, from: channel }
  dm: null, // the inbox's last conversation: a computer's inbox opens on it
  drawer: false,
  preview: '', // a voice channel picked in the drawer while out of a call (Voice tab)
  call: false, // a computer's main column shows the call, not the conversation
  jam: false, // …or the open song
  songChat: '', // a song whose chat was asked for: it scrolls there once open
  ears: null, // the quick popover: { id, at: the clicked element's rect }
  card: null, // the person whose card is open
  mention: null, // a name the message box takes at its caret (the card's Mention)
  rung: {}, // id -> when you last rang them
  typing: false, // the message box has the focus on a phone: tabs and voice bar hide for the keyboard
  whatsNew: false, // Settings asked for the release notes
  update: false // a new version is up: the green "tap to reload" button
});
phoneQuery.addEventListener('change', () => (ui.phone = phoneQuery.matches));

// --- The screen stays on in a call: a phone browser may cut the mic when it sleeps (web.md) ---
let lock = null; // the request's promise, so two calls never ask twice and a leave during the request still releases
let want = false;
export function keepAwake(on) {
  want = on;
  if (!on) {
    lock?.then((l) => l?.release()).catch(() => {});
    lock = null;
    return;
  }
  if (lock || document.visibilityState !== 'visible' || !navigator.wakeLock) return;
  const asked = navigator.wakeLock.request('screen').catch(() => null); // refused (battery saver): nothing to do
  lock = asked;
  asked.then((l) => {
    if (lock !== asked) l?.release(); // the call ended meanwhile
    else if (!l) lock = null;
    else l.addEventListener('release', () => lock === asked && (lock = null)); // the browser drops it when the tab hides
  });
}

// --- The web app stays on the deployed version (web.md, today's checkBuild) ---
// The deploy stamps <meta name="build">; when the tab comes back, on a back/forward restore and every 5 min the page
// asks for the live one. A new build reloads and rejoins, unless that would cut a call or a half-typed password: then
// the green button. A dev build never checks.
const mine = document.querySelector('meta[name="build"]')?.content;
let typedPassword = () => false; // the join card sets it while it's up
export const setTypedPassword = (f) => (typedPassword = f);

export async function checkBuild() {
  if (!mine || mine === 'dev' || ui.update) return;
  let live;
  try {
    live = (await (await fetch('/', { cache: 'no-store' })).text()).match(/<meta name="build" content="([^"]+)"/)?.[1];
  } catch {
    return;
  }
  if (!live || live === mine) return;
  // the recovery code is shown once, and an account request may be about to show it
  if (myVoice() || typedPassword() || signin.recovery || core.account.busy) ui.update = true;
  else reloadForUpdate();
}

// a reload that rejoins (an update): this tab's room, password, voice, mute and deafen, as today's saveRetry
export function reloadForUpdate() {
  const self = me();
  if (core.room.phase.kind === 'joined' || core.room.phase.kind === 'reconnecting')
    sessionStorage.retry = JSON.stringify({
      address: session.address,
      password: session.password,
      voice: myVoice(),
      muted: !!self?.muted,
      deafened: !!self?.deafened
    });
  location.reload();
}

document.addEventListener('visibilitychange', () => {
  ui.visible = document.visibilityState === 'visible';
  if (!ui.visible) return;
  checkBuild();
  if (want) keepAwake(true);
});
addEventListener('pageshow', (e) => e.persisted && checkBuild());
setInterval(checkBuild, 5 * 60 * 1000);

// joining a voice channel (the Voice tab and the drawer's menu): the mic first, in the tap; the preview card is done with
/** A voice channel's name for people: a song's own voice is the song's. */
export const channelName = (c) => (c?.startsWith('jam:') ? (core.jam.songs.find((s) => `jam:${s.id}` === c)?.name ?? 'Song') : c && c[0].toUpperCase() + c.slice(1).replace(/[-_]/g, ' '));
export const voiceIcon = (c) => (c?.startsWith('jam:') ? 'music' : 'volume-2');

export async function joinVoice(c) {
  const room = session.address;
  try {
    await openMic();
  } catch (e) {
    return notice(`Could not use your microphone: ${e?.message ?? e}`);
  }
  // left the room while the browser asked: nothing may stay open
  if (session.address !== room || !['joined', 'reconnecting'].includes(core.room.phase.kind)) return void (myVoice() || closeMic());
  send('setVoice', c);
  ui.preview = '';
  ui.call = !c.startsWith('jam:'); // a song's voice is joined from the song: stay on it
}

export function openEars(m, from) {
  if (!m.isMe && m.voice) ui.ears = { id: m.id, at: from?.getBoundingClientRect() };
}

// the inbox takes the channel's place (one conversation, or the list); `from` is where Back goes
export function showInbox(key = null) {
  const from = ui.view.kind === 'channel' ? ui.view.name : ui.view.from;
  ui.view = { kind: 'dm', with: key, from };
  ui.dm = key ?? ui.dm;
  ui.tab = 'chat';
  ui.drawer = false;
}

// today's mention: @name into the conversation's message box (from a song, the call or the inbox, back to the channel)
export function mention(name) {
  ui.card = null;
  if (ui.view.kind === 'dm') ui.view = { kind: 'channel', name: ui.view.from ?? '' };
  ui.call = ui.jam = ui.drawer = false;
  ui.tab = 'chat';
  ui.mention = name;
}

export function message(p) {
  ui.card = null;
  showInbox(inbox('open', p.id) ?? null);
}
