// What the page itself shows (not the room's state): the tab, the open conversation, the drawer, and the browser's
// own jobs: the phone layout, keeping the screen on in a call, and staying on the deployed version.
import { core, session } from './core.svelte.js';

// web.md: phones are ≤700 px wide, or a touch screen ≤500 px tall (on its side)
const PHONE = '(max-width: 700px), (pointer: coarse) and (max-height: 500px)';
const phoneQuery = matchMedia(PHONE);

export const ui = $state({
  phone: phoneQuery.matches,
  tab: 'chat', // chat | voice | jams | people (phones; a computer shows them all)
  view: { kind: 'channel', name: '' }, // or { kind: 'dm', with: id }
  drawer: false,
  preview: '', // a voice channel picked in the drawer while out of a call (Voice tab)
  typing: false, // the message box has the focus on a phone: tabs and voice bar hide for the keyboard
  update: false // a new version is up: the green "tap to reload" button
});
phoneQuery.addEventListener('change', () => (ui.phone = phoneQuery.matches));

// --- The screen stays on in a call: a phone browser may cut the mic when it sleeps (web.md) ---
let lock = null;
export async function keepAwake(on) {
  if (!on) return lock?.release().catch(() => {}), (lock = null);
  if (lock || document.visibilityState !== 'visible' || !navigator.wakeLock) return;
  try {
    lock = await navigator.wakeLock.request('screen');
    lock.addEventListener('release', () => (lock = null)); // the browser drops it when the tab hides
  } catch {
    lock = null; // refused (battery saver): nothing to do
  }
}

// --- The web app stays on the deployed version (web.md, today's checkBuild) ---
// The deploy stamps <meta name="build">; when the tab comes back, on a back/forward restore and every 5 min the page
// asks for the live one. A new build reloads and rejoins, unless that would cut a call or a half-typed password: then
// the green button. A dev build never checks.
const mine = document.querySelector('meta[name="build"]')?.content;
export const inVoice = () => core.people.members.some((m) => m.isMe && m.voice !== false);
export let typedPassword = () => false; // the join card sets it

export async function checkBuild() {
  if (!mine || mine === 'dev' || ui.update) return;
  let live;
  try {
    live = (await (await fetch('/', { cache: 'no-store' })).text()).match(/<meta name="build" content="([^"]+)"/)?.[1];
  } catch {
    return;
  }
  if (!live || live === mine) return;
  if (inVoice() || typedPassword()) ui.update = true;
  else reloadForUpdate();
}
export const setTypedPassword = (f) => (typedPassword = f);

// a reload that rejoins (an update): this tab's room, password, voice, mute and deafen, as today's saveRetry
export function reloadForUpdate() {
  const self = core.people.members.find((m) => m.isMe);
  if (core.room.phase.kind === 'joined' || core.room.phase.kind === 'reconnecting')
    sessionStorage.retry = JSON.stringify({
      address: session.address,
      password: session.password,
      voice: self && self.voice !== false ? self.voice : null,
      muted: !!self?.muted,
      deafened: !!self?.deafened
    });
  location.reload();
}

document.addEventListener('visibilitychange', () => {
  if (document.visibilityState !== 'visible') return;
  checkBuild();
  if (inVoice()) keepAwake(true);
});
addEventListener('pageshow', (e) => e.persisted && checkBuild());
setInterval(checkBuild, 5 * 60 * 1000);
