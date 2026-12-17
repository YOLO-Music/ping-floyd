// The page's end of pf-core (ADR-026): the latest view models, commands out. Nothing here decides what the room is.
import init, { App, roomUrl } from './pkg/pf_wasm.js';

export const core = $state({
  ready: false,
  room: { phase: { kind: 'idle' }, me: null, voiceChannels: [], open: true, key: null },
  chat: { channels: [], dms: [], search: null },
  people: { members: [], offline: [] },
  notice: ''
});

// where we are: the room's address as typed, its socket URL, and the password that worked (saved once joined)
export const session = $state({ address: '', url: '', password: '' });

let app;
let noticeTimer;
export function notice(text) {
  core.notice = text;
  clearTimeout(noticeTimer);
  noticeTimer = setTimeout(() => (core.notice = ''), 5000);
}

function onEvent({ t, c }) {
  if (t === 'notice') notice(c);
  else if (t === 'key' && session.url) localStorage[`adminKey:${session.url}`] = c; // the room's admin key: join with it next time
  else if (t === 'moved') notice('Your voice moved to your other device.');
}

export async function start() {
  await init();
  app = new App((kind, json) => {
    const v = JSON.parse(json);
    if (kind === 'event') onEvent(v);
    else core[kind] = v;
  });
  app.setSpeaker(iphone && speaker.on);
  // browsers keep sound started outside a tap silent: the speaker path starts in every tap (a touch's pointerdown isn't one)
  addEventListener('pointerup', () => app.resumeAudio(), { capture: true });
  core.ready = true;
}

/** One command in pf-core's serde form: send('sendChat', {channel, text}). */
export const send = (t, c = null) => app.send(JSON.stringify({ t, c }));

// --- The call's media (pf-wasm's calls): the mic, and on an iPhone the loudspeaker or the earpiece (web.md) ---
export const iphone = /iPhone|iPad|iPod/.test(navigator.userAgent) || (/Macintosh/.test(navigator.userAgent) && navigator.maxTouchPoints > 1);
// WebKit plays <audio> from the earpiece while the mic is open (bug 230902), Web Audio from the loudspeaker
export const speaker = $state({ on: localStorage.speaker !== 'off' });
export function setSpeaker(on) {
  speaker.on = on;
  localStorage.speaker = on ? 'on' : 'off';
  app.setSpeaker(iphone && on);
}
/** Opens the mic, in the tap that joins voice; rejects in the browser's words. */
export const openMic = () => app.openMic();
export const closeMic = () => app?.closeMic();

// who made what (jam songs and takes), per install, as today's connect.ts ownerKey
const ownerKey = () =>
  (localStorage.ownerKey ??= btoa(String.fromCharCode(...crypto.getRandomValues(new Uint8Array(24))))
    .replace(/\+/g, '-')
    .replace(/\//g, '_'));

/** Joins `address` (a room name); throws the Room box's reason when it can't be joined from a browser. */
export function join(address, name, password, retry = false) {
  const url = roomUrl(location.origin, address);
  Object.assign(session, { address: address.trim().toLowerCase(), url, password });
  localStorage.name = name;
  localStorage.address = session.address;
  send('join', { url, name, password, key: localStorage[`adminKey:${url}`] ?? null, ownerKey: ownerKey(), retry });
}

// Rooms joined on this device, newest first, with the password that worked (today's localStorage.rooms)
const stored = () => {
  try {
    const r = JSON.parse(localStorage.rooms ?? '[]');
    return Array.isArray(r) ? r.filter((x) => typeof x?.address === 'string') : [];
  } catch {
    return [];
  }
};
export const saved = $state({ rooms: stored() });
const keep = (rooms) => {
  saved.rooms = rooms;
  localStorage.rooms = JSON.stringify(rooms);
};
export const saveRoom = (address, password) =>
  keep([{ address, password, t: Date.now() }, ...saved.rooms.filter((r) => r.address !== address)].slice(0, 10));
export const forgetRoom = (address) => keep(saved.rooms.filter((r) => r.address !== address));

export const me = () => core.people.members.find((m) => m.isMe);
/** The voice channel we're in, or null. */
export const myVoice = () => {
  const v = me()?.voice;
  return v === undefined || v === false ? null : v;
};
