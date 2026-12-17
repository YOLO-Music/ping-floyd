// You, on this device: presence, status and profile, kept in localStorage by today's names (`presence`, `statusText`,
// `profile`) and sent to the room after every join (the core keeps them only while the page lives).
import { send } from './core.svelte.js';

export const PRESENCE = [
  ['online', 'Online'],
  ['idle', 'Idle'],
  ['dnd', 'Do Not Disturb'],
  ['invisible', 'Invisible']
];
export const COLORS = ['#f23f43', '#f0b232', '#23a55a', '#00a8fc', '#5865f2', '#eb459e'];

export const presence = () => (PRESENCE.some(([k]) => k === localStorage.presence) ? localStorage.presence : 'online');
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
/** After a join: what was set before. */
export function restoreMe() {
  if (presence() !== 'online' || statusText()) sendStatus();
  if (Object.keys(profile()).length) send('setProfile', profile());
}
