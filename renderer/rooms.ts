// The room switcher: your rooms in a rail (computers) or the drawer (phones), other rooms' unread from their peeks,
// switching and leaving. A page module, loaded after connect.ts.
import './connect.js';
import { ask } from './admin.js';
import { clip } from './clip.js';
import { closeSong, jam } from './jam.js';
import { identityFor } from './account.js';
import { levelIn } from './chat.js';
import { muteOn, roomMentions, roomUnread } from './alerts.js';
import { paintOwnAvatar, showMyName, tint } from './profiles.js';
import { riff } from './riff.js';
import { $, el, isRoom, roomId, send, state, urlFor } from './app.js';
import { addressError, autofill, connect, savedRoom, savedRooms, stopRetry } from './connect.js';
import { isLive, liveSync } from './rooms-live.js';
// ---------- room switcher: your rooms in a rail like Discord's servers (computers), in the drawer (phones) ----------
// Switching reloads into the other room through the reconnect path (sessionStorage.retry), so nothing of this room
// (call, peers, media) is torn down by hand. A failed switch lands on the join screen with that room filled in.
// Sorted by name, not newest first like the join screen: the rail would reshuffle on every switch.
function renderRail() {
  const here = roomId(state.address!),
    focused = (document.activeElement as HTMLElement | null)?.closest?.('#rail-rooms') && (document.activeElement as HTMLElement).dataset.address;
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
        const u = urlFor(address),
          p = peeked.get(address),
          read = readIn(u, p?.reads),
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
  if (focused)
    $('rail-rooms')
      .querySelector(`[data-address="${CSS.escape(focused)}"]`)
      ?.focus(); // a live room's news re-renders it (rooms-live.ts)
  liveSync();
}
// what you read in a room: this device's, and (signed in) the room server's from its peek or live socket, the newest winning (#744)
function readIn(u: string, reads?: Record<string, number>) {
  const local = parsed(`seen:${u}`);
  return local || reads ? { ...local, ...rules.newerReads(local, reads) } : null;
}
// Other rooms' unread on phones, and on computers for a room not live (rooms-live.ts): each saved room's newest message time per channel, from its peek
// (the room server's; with the key its welcome gave, never the password), against what this device saw there (seen:<url>).
// Asked only while the window shows: every 5 minutes and on focus, at most once a minute; the server caches answers a minute.
const peeked = new Map(); // address -> its peek: { latest: { channel: ts } } (signed in also reads and mentions, #744)
function keepPeek(key: string) {
  if (/^[0-9a-f]{64}$/.test(key)) localStorage[`peek:${urlFor(state.address!)}`] = key;
} // this room's (its welcome's)
let peekAt = 0;
async function peekRooms() {
  if (document.hidden || !state.joined || Date.now() - peekAt < 60e3) return;
  peekAt = Date.now();
  const was = JSON.stringify([...peeked]);
  for (const { address } of savedRooms()) {
    const u = urlFor(address),
      key = localStorage[`peek:${u}`];
    if (!key || !isRoom(address) || address === roomId(state.address!) || isLive(address)) continue;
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
const parsed = (k: string) => {
  try {
    return JSON.parse(localStorage[k] ?? 'null');
  } catch {
    return null;
  }
};
// another room's notification level per channel (chat.js levelOf for this one)
const roomLevels = (u: string) => {
  const lv = parsed(`notify:${u}`) ?? {};
  return (c: string) => lv[c] ?? levelIn(localStorage[`notifyRoom:${u}`], localStorage.notify === 'all' ? 'all' : 'mentions');
};
// up to 2 words' first letters and the last digits, so "band" and "band2" differ: "B", "B2"; "movie-night-3": "MN3"
// a room's letter icon, the same in the rail and the join screen's Your rooms (the button's name says the room)
function roomIcon(address: string) {
  const av = el('span', { className: 'avatar' }, railLabel(address));
  av.setAttribute('aria-hidden', 'true');
  tint(av, address);
  return av;
}
const railLabel = (address: string) =>
  address
    .split(/[-._\s]+/)
    .filter((w: string) => /\D/.test(w))
    .slice(0, 2)
    .map((w: string) => [...w][0])
    .join('')
    .toUpperCase() + (address.match(/\d+$/)?.[0].slice(-2) ?? '');
function switchRoom(address: string, password: string) {
  const go = () => {
    localStorage.address = address; // the join screen shows this room if the switch fails
    sessionStorage.retry = JSON.stringify({ address, password, voice: false, n: 0, switch: true });
    state.ws = null; // so this room's socket closing during the reload doesn't rejoin it (ws.onclose)
    location.reload();
  };
  if (jam.rec) return closeSong(); // mid-take: it asks to stop first (the take is kept and uploads), as the quick switcher does
  const lose = unsent();
  if (state.inVoice || lose) ask(`${state.inVoice ? `You'll leave the call in ${roomId(state.address!)}.` : `Switch to ${address}?`}${lose}`, state.inVoice ? 'Leave call' : 'Switch', go);
  else go();
}
// After a switch's reload (theme.js .switching, boot.js) the app shows at once with the new room's name, the rail and a
// "Connecting to …" pill, not the join card: like Discord changing servers (#484). The welcome fills it in.
function roomShell(address: string) {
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
// the join screen after a reload: Leave, and a sign-out (account-dialog.ts signOutHere)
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
$('room-form').onsubmit = (e: SubmitEvent) => {
  e.preventDefault();
  const address = $('room-address').value.trim();
  const bad = addressError(address) || (roomId(address) === roomId(state.address!) ? "You're in this room already." : '');
  if (bad) $('room-error').textContent = bad;
  else switchRoom(address, $('room-password').value);
};
export { keepPeek, leaveRoom, parsed, peekRooms, peeked, readIn, renderRail, roomIcon, roomLevels, roomShell, switchRoom, toStart, unsent, unswitch };
