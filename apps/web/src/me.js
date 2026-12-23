// You, on this device: presence, status and profile, kept in localStorage by today's names (`presence`, `statusText`,
// `profile`) and sent to the room after every join (the core keeps them only while the page lives).
import { send } from './core.svelte.js';

export const PRESENCE = [
  ['online', 'Online'],
  ['idle', 'Idle'],
  ['dnd', 'Do Not Disturb'],
  ['invisible', 'Invisible']
];
export const FONTS = [
  ['serif', 'Serif', 'Georgia, serif'],
  ['mono', 'Mono', 'ui-monospace, Menlo, monospace'],
  ['rounded', 'Rounded', 'ui-rounded, "Arial Rounded MT Bold", sans-serif'],
  ['hand', 'Hand', '"Comic Sans MS", "Bradley Hand", cursive'],
  ['narrow', 'Narrow', '"Arial Narrow", "Roboto Condensed", sans-serif']
];
// the keys the rooms take (rules.ts NAME_COLORS); style.css has each one's ink, dark and light
export const COLORS = ['red', 'orange', 'gold', 'lime', 'green', 'teal', 'sky', 'blue', 'violet', 'purple', 'pink', 'silver'];

export const presence = () => (PRESENCE.some(([k]) => k === localStorage.presence) ? localStorage.presence : 'online');
/** Today's status badge (me.ts presenceOf): Invisible reads as Offline. */
export const badgeOf = (p) => (p === 'idle' || p === 'dnd' ? p : p === 'invisible' ? 'offline' : 'online');
/** A name drawn anywhere wears its owner's colour and font (style.css [data-name-color], [data-font]). */
export const nameOf = (profile) => ({ 'data-name-color': profile?.color, 'data-font': profile?.font });
export const statusText = () => localStorage.statusText ?? '';
export function profile() {
  try {
    const p = JSON.parse(localStorage.profile ?? '{}');
    return p && typeof p === 'object' ? p : {};
  } catch {
    return {};
  }
}

export function sendStatus() {
  const p = presence();
  send('setStatus', { status: statusText() || null, emoji: null, presence: p === 'online' ? null : p, activity: null });
}
export function setPresence(p) {
  if (p === 'online') delete localStorage.presence;
  else localStorage.presence = p;
  sendStatus();
}
export function setStatusText(t) {
  const text = t.trim().slice(0, 60);
  if (text) localStorage.statusText = text;
  else delete localStorage.statusText;
  sendStatus();
}
export function setProfile(next) {
  const p = Object.fromEntries(Object.entries({ ...profile(), ...next }).filter(([, v]) => v));
  localStorage.profile = JSON.stringify(p);
  send('setProfile', p);
}
/** A picture file as the rooms take it: the middle square, 128 px, a JPEG data URL (as today's app and the desktop). */
export async function avatarFrom(file) {
  const bmp = await createImageBitmap(file);
  try {
    const s = Math.min(bmp.width, bmp.height);
    const c = document.createElement('canvas');
    c.width = c.height = 128;
    const g = c.getContext('2d');
    g.fillStyle = '#fff'; // a JPEG has no transparency
    g.fillRect(0, 0, 128, 128);
    g.drawImage(bmp, (bmp.width - s) / 2, (bmp.height - s) / 2, s, s, 0, 0, 128, 128);
    return c.toDataURL('image/jpeg', 0.85); // ~10 KB; the rooms take up to 100,000 characters
  } finally {
    bmp.close();
  }
}
export const avatar = () => localStorage.pic ?? null;
export function setAvatar(pic) {
  if (pic) localStorage.pic = pic;
  else delete localStorage.pic;
  send('setAvatar', pic); // the core keeps it and says it after every join
}

/** After a join: what was set before. */
export function restoreMe() {
  if (presence() !== 'online' || statusText()) sendStatus();
  if (avatar()) send('setAvatar', avatar());
  if (Object.keys(profile()).length) send('setProfile', profile());
}
