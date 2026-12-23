// The page's end of pf-core (ADR-026): the latest view models, commands out. Nothing here decides what the room is.
import { joined, forgotten } from './room-rules.js';
import { pictureShelf } from './pictures.js';
import init, { App, noticeIsError, roomUrl, roomsMax, roomsCut, fileLine, fileKind, scenesFrom, formatMessage, composeApply, composeActive, composeEnter, composeEnterSends, suggestions, emojiGroups, emojiFind } from './pkg/pf_wasm.js';
import { showAlerts, applyVm } from './notify.svelte.js';
import { onFileEvent } from './upload.svelte.js';
import { onTicket } from './record.svelte.js';
import { onEffects, babyFanfare } from './effects.svelte.js';
import * as chain from './mic-chain.js';
import { dropTake } from './take-store.js';
import { readInvite, codeFor, inviteAnswer } from './invite.svelte.js';
import { inviting, inviteStep, invited, waited } from './inviting.svelte.js';
export { fileLine, fileKind, formatMessage, composeApply, composeActive, composeEnter, composeEnterSends, suggestions, emojiGroups, emojiFind }; // pf-core's chat format and message box (pf-wasm chat.rs)

export const core = $state({
  ready: false,
  room: { phase: { kind: 'idle' }, me: null, voiceChannels: [], open: true, key: null, call: { up: [], speaking: [], cameras: [], instruments: [], shares: [] } },
  chat: { channels: [], songs: [], dms: [], search: null, emoji: [] },
  // pf-core's JamVm: the song list, the open song as the room will have it, and where a take downloads from
  jam: { songs: [], open: null, status: null, blobUrl: '', voices: {}, voice: null, me: '' },
  people: { members: [], offline: [] },
  // the direct message inbox across rooms (pf-wasm's inbox.rs); thread: the conversation the page shows
  inbox: { off: false, unread: 0, convs: [], blocked: [], thread: null },
  // pf-core's AccountVm: signedIn (null for a guest), discordOn, private, discordWaiting, busy, ready (the launch's sync)
  account: { ready: false, signedIn: null, discordOn: false, private: false, discordWaiting: false, busy: false },
  // pf-core's NotifyVm and the switches, as pf-wasm's notify host sends it (title, switches, mutes, levels too)
  notifyVm: { level: 'mentions', muted: null, channels: {}, badge: { count: 0, dot: false }, titleCount: 0, title: '', switches: [], mutes: [], levels: [] },
  notice: '',
  noticeBad: false
});

// where we are: the room's address as typed, its socket URL, and the password that worked (saved once joined)
export const session = $state({ address: '', url: '', password: '' });

let app;
let noticeTimer;
/** A localStorage write that never throws: a full or blocked storage (Safari private mode, quota) says so once, quietly. */
let storageNoted = false;
export function put(key, value) {
  try {
    localStorage.setItem(key, value); // (not the property: the e2e swaps setItem)
  } catch {
    if (!storageNoted) (storageNoted = true), notice("This browser won't keep your settings (its storage is full or off).");
  }
}
// news: the page's own line that nothing went wrong; anything else is read as desktop reads it (pf-core's tone)
export function notice(text, news = false) {
  let bad = !news;
  try {
    bad &&= noticeIsError(text);
  } catch {} // before the core has loaded: it stays
  core.notice = text;
  core.noticeBad = bad;
  clearTimeout(noticeTimer);
  if (!bad) noticeTimer = setTimeout(() => (core.notice = ''), 5000);
}
export const dismissNotice = () => (clearTimeout(noticeTimer), (core.notice = ''));

// The soundboard's player (#1003: the core decides who hears a sound; the player keeps 3 at once, each cut at 15 s, and
// stops them on Leave and Deafen): friends' sounds follow the "Friends' sounds" switch, your own always play.
export const boardSounds = $state({ on: localStorage.boardSounds !== 'off' });
export function setBoardSounds(on) {
  boardSounds.on = on;
  put('boardSounds', on ? 'on' : 'off');
}
const playing = [];
export const sounding = $state({ urls: [] });
/** The soundboard's volume, only for you (this device). */
export const boardVolume = $state({ v: Number.isFinite(+localStorage.soundVolume) ? Math.min(1, Math.max(0, +localStorage.soundVolume)) : 1 });
export function setBoardVolume(v) {
  boardVolume.v = v;
  put('soundVolume', String(v));
  for (const a of playing) a.volume = v;
}
function stopSound(a) {
  const i = playing.indexOf(a);
  if (i >= 0) playing.splice(i, 1);
  a.pause();
  sounding.urls = playing.map((p) => p.url);
}
export function stopSounds() {
  for (const a of [...playing]) stopSound(a);
}
function play(url) {
  if (!url.startsWith('https://')) return;
  while (playing.length >= 3) stopSound(playing[0]);
  const a = Object.assign(new Audio(), { volume: boardVolume.v });
  a.src = url;
  a.url = url; // .src may be normalized
  playing.push(a);
  a.onended = a.onerror = () => stopSound(a);
  setTimeout(() => stopSound(a), 15000);
  a.play().catch(() => stopSound(a));
  sounding.urls = playing.map((p) => p.url);
}
/** ▶ in Add sounds: only you hear it; again stops it. */
export function previewSound(url) {
  const on = playing.filter((a) => a.url === url);
  on.length ? on.forEach(stopSound) : play(url);
}
function playSound(from, url) {
  if (from === core.room.me || boardSounds.on) play(url);
}

/** The mic picker (Settings and the mixer): kept per device; gives back the id in use (the old one if refused). */
export async function pickMic(id) {
  const was = localStorage.micId ?? '';
  const keep = (v) => (v ? put('micId', v) : localStorage.removeItem('micId'));
  keep(id);
  if (await setInputDevice(id)) return id;
  keep(was);
  return was;
}

/** A friend's ring (`{from, channel}`), for Ring.svelte to take. */
export const ringed = $state({ call: null });
/** The room's Drive sign-in page an admin asked for (Link): only Google's own, shown as a link to tap (a tab opened after the
 *  room's answer would be a popup the browser blocks). */
export const driveSignIn = $state({ url: '' });
function onEvent({ t, c }) {
  if (t === 'sound') playSound(c.from, c.url);
  else if (t === 'notice') notice(c);
  else if (t === 'effects') onEffects(c);
  else if (t === 'babytalk') babyFanfare(c);
  else if (t === 'fileTicket' || t === 'fileRefused') onTicket(t, c) || onFileEvent(t, c);
  else if (t === 'key' && session.url)
    put(`adminKey:${session.url}`, c); // the room's admin key: join with it next time
  else if (t === 'inviteLink') inviteAnswer(c);
  else if (t === 'inviteRefused') inviteAnswer(null, c);
  else if (t === 'inviteAnswer') inviteStep(session.address, c);
  else if (t === 'invited') {
    const by = core.people.members.find((p) => p.id === c.from && !p.isMe);
    if (by) invited({ who: by.who, name: by.name, room: c.room });
  }
  else if (t === 'jam' && c.Opened) send('jam', { Open: c.Opened }); // a song we made opens
  else if (t === 'moved') notice('You joined voice on another device, so you left voice here.', true);
  else if (t === 'ring') ringed.call = c; // Ring.svelte shows it
  else if (t === 'driveSignIn') driveSignIn.url = typeof c === 'string' && c.startsWith('https://accounts.google.com/') ? c : '';
}

// Sign in with Discord (accounts.md): the join card's error line and "not on this server's list" card, and a sign-in
// on its way to Discord's page (the button stays busy while the page goes)
// `dialog` is the account dialog ('in' | 'manage' | null), `ask` the core's yes/no question ('addRooms' | 'removeSecrets',
// with `someStay` | 'passwordDms'), `recovery` the code to show once.
export const signin = $state({ error: '', notListed: '', going: false, dialog: null, ask: null, someStay: false, dms: false, dmsLost: 0, recovery: null, card: null });
// the account's settings came down: the page reloads once the account is idle (after its toast, which waits for the reload)
let reloading = false;
// back from Discord: the flow to finish once the account's launch is done (a launch that reloads carries it over)
let resume = null;
let acctVm = null;
/** The dialog's question was answered or its recovery code saved: a reload that waited for it may go now. */
export const settled = () => acctVm && onAccountVm(acctVm);
function onAccountVm(v) {
  acctVm = v;
  if (!v.ready) return;
  if (reloading && !v.busy) {
    if (signin.ask || signin.recovery) return; // the settings are in; the reload waits for the person
    if (!resume) return location.reload();
    sessionStorage.discordFlow = resume;
    return location.replace(`${location.pathname}?discord=1`);
  }
  if (resume) account('discordResume', resume);
  resume = null;
}

// read them again (today's reload), into the room the sign-in started from; a sign-in still to finish keeps it
function settingsCame() {
  reloading = true;
  if (signin.card) sessionStorage.card = JSON.stringify(signin.card);
  if (resume) return;
  if (sessionStorage.discordRejoin) sessionStorage.retry = sessionStorage.discordRejoin;
  delete sessionStorage.discordRejoin;
}

function onAccount({ t, c }) {
  if (t === 'openDiscord') {
    sessionStorage.discordFlow = c.flow; // only this tab picks the sign-in up when Discord sends it back
    return location.assign(c.url);
  }
  if (t === 'error' || t === 'notListed') {
    signin.going = false;
    delete sessionStorage.discordRejoin;
    signin[t === 'error' ? 'error' : 'notListed'] = c;
  } else if (t === 'toast') {
    if (reloading) sessionStorage.notice = c;
    else notice(c, c.startsWith('Signed in '));
  } else if (t === 'settingsChanged') settingsCame();
  else if (t === 'listsChanged') readScenes(), (saved.rooms = stored()); // a sync brought or removed some
  else if (t === 'roomsCut') reloading ? (sessionStorage.notice = c) : notice(c);
  else if (t === 'askAddRooms') signin.ask = 'addRooms';
  else if (t === 'askRemoveSecrets') (signin.ask = 'removeSecrets'), (signin.someStay = !!c?.someStay), (signin.dms = !!c?.dms), (signin.dmsLost = c?.dmsLost ?? 0);
  else if (t === 'askPasswordDms') signin.ask = 'passwordDms';
  else if (t === 'dmsUnreadable') notice("Some direct messages on your account can't be read by this app. They were left as they are. Updating the app may help.");
  else if (t === 'recovery') signin.recovery = c.code; // the reload waits for I saved it
  else if (t === 'invites') waited(c);
  else if (t === 'signedOut') (signin.dialog = null), (inviting.cards = []), unsent && emptyPage(unsent);
}

// "Remove them" was answered at this sign-out: the unsent takes the person agreed to delete
let unsent = null;
export function removeSecrets(yes, takes = []) {
  unsent = yes ? takes : null;
  account('removeSecrets', yes);
}

/** Nothing of the last person stays on a shared computer: what the core leaves on this device goes too (looks, drafts, the
 *  join card's fields, `takes`), and the reload drops all the page holds in memory. */
async function emptyPage(takes = []) {
  for (const k of ['roomLooks', 'drafts', 'name']) delete localStorage[k];
  // the history went with the core's answer; these are the inbox's marks of what it just sent
  for (const k of Object.keys(localStorage)) if (k.startsWith('inboxSent:')) delete localStorage[k];
  if (!stored().some((r) => r.address === localStorage.address)) delete localStorage.address; // a room kept on this device only
  delete sessionStorage.card;
  delete sessionStorage.retry;
  for (const id of takes) await dropTake(id).catch(() => {});
  location.reload();
}
// another tab's "Remove them": this one would otherwise write its copy back
addEventListener('storage', (e) => e.key === 'rooms' && e.newValue === null && emptyPage());

const deviceLabel = () => {
  const ua = navigator.userAgent;
  return `${/iPad/.test(ua) ? 'iPad' : /iPhone/.test(ua) ? 'iPhone' : /Android/.test(ua) ? 'Android' : /Mac/.test(ua) ? 'Mac' : /Win/.test(ua) ? 'Windows' : 'Linux'} browser`;
};

let deaf = false;
export async function start() {
  await init();
  readScenes();
  const pictures = pictureShelf();
  app = new App(
    (kind, json, added) => {
      const v = JSON.parse(json);
      if (added) pictures(kind, v, added); // chat, people and room come with keys for their pictures
      // what the calls know (up, speaking, cameras, shares, levels, delays) goes by the device in voice, not the row
      if (kind === 'people') for (const m of v.members) m.callId = v.calls[m.id] ?? m.id;
      if (kind === 'event') onEvent(v);
      else if (kind === 'notifyAlerts') showAlerts(v);
      else if (kind === 'accountEvent') onAccount(v);
      else core[kind] = v;
      if (kind === 'people' && !!v.members.find((m) => m.isMe)?.deafened !== deaf) chain.set({ deaf: !!v.members.find((m) => m.isMe)?.deafened }); // Deafen silences Hear and Solo too
      if (kind === 'people') deaf = !!v.members.find((m) => m.isMe)?.deafened;
      // a share we watch that ended is no longer watched (pf-wasm forgets it the same way)
      if (kind === 'room') watching.ids = watching.ids.filter((i) => v.call.shares.includes(i));
      if (kind === 'account') onAccountVm(v);
      else if (kind === 'notifyVm') applyVm(v);
    },
    location.origin,
    deviceLabel()
  );
  // back from Discord at /?discord=1 (the proof in a cookie only discord/finish gets): the tab that started it finishes it
  const back = new URLSearchParams(location.search).has('discord'),
    flow = sessionStorage.discordFlow;
  delete sessionStorage.discordFlow;
  if (back) history.replaceState(null, '', location.pathname + location.hash); // not left in the address bar or history
  if (back && flow) resume = flow;
  else delete sessionStorage.discordRejoin;
  if (sessionStorage.notice) notice(sessionStorage.notice, sessionStorage.notice.startsWith('Signed in ')); // "Signed in with Discord as …" from before a reload
  delete sessionStorage.notice;
  // Back from Discord's page can restore this one from the back/forward cache: the button works again, nothing waits
  addEventListener('pageshow', (e) => {
    if (!e.persisted) return;
    signin.going = false;
    delete sessionStorage.discordFlow;
    delete sessionStorage.discordRejoin;
  });
  chain.init(app, { gr: (db) => (mixer.reduction = db), errors: (e) => ((mixer.gateError = e.gate), (mixer.protectError = e.protect)) });
  chain.set({ trim: mixer.auto ? 0 : mixer.trim, pan: mixer.pan, gate: mixer.gate, threshold: mixer.threshold, protect: mixer.protect, send: mixer.send, sink: localStorage.outId ?? '' });
  app.setSpeaker(iphone && speaker.on);
  refreshLater();
  app.setNoise(mixer.noise);
  app.setInputDevice(localStorage.micId ?? '');
  // a mic unplugged (or plugged back in) mid-call: its track ends a moment after the event, or without one
  navigator.mediaDevices?.addEventListener('devicechange', () => setTimeout(checkMic, 300));
  app.setOutputDevice(localStorage.outId ?? '');
  // browsers keep sound started outside a tap silent: the speaker path starts in every tap (a touch's pointerdown isn't one)
  // the mixer's graph, suspended by the browser (a phone call), starts in that tap too, and when the tab comes back
  addEventListener('pointerup', () => (app.resumeAudio(), chain.wake()), { capture: true });
  document.addEventListener('visibilitychange', () => document.visibilityState === 'visible' && chain.wake());
  if (maxAll.on) send('setMaxEverything', true); // per device, kept by the core across rooms
  readInvite();
  addEventListener('storage', (e) => e.key?.startsWith('inbox:') && inbox('reload')); // another tab wrote the history
  core.ready = true;
}

/** One command in pf-core's serde form: send('sendChat', {channel, text}). */
export const send = (t, c = null) => app.send(JSON.stringify({ t, c }));
/** One ask of the direct message inbox (#625): inbox('send', {key, text}). Gives its answer, if it has one. */
export const inbox = (t, c = null) => app.inbox(JSON.stringify({ t, c }));
/** The sidebar's songs and what an arrow key does there (#631, pf-core's `jam::tree`, from the view models). */
export const songTree = (fold, muted) => JSON.parse(app.songTree(JSON.stringify(fold), JSON.stringify(muted)));
export const songKey = (fold, muted, at, key) => JSON.parse(app.songKey(JSON.stringify(fold), JSON.stringify(muted), at, key));
/** Shares a file in chat (pf-wasm's files): gives back its chat message; throws over 1 GB, saying so. */
export const shareFile = (file) => app.shareFile(file);
/** A friend's file straight from them, checked against the card's name: a Blob, or a rejection with the status words. */
export const downloadFile = (from, id, name, size, progress) => app.downloadFile(from, id, name, size, progress);
/** A friend's file to play as it comes: a DirectFile (byte ranges from the sender), or a Blob of the whole file from a sender
 * that can't serve ranges (rejected over `maxMb` then). Use direct.js's streamDirect, which wires it to the service worker. */
export const streamFile = (from, id, name, size, progress, maxMb) => app.streamFile(from, id, name, size, progress, maxMb);
/** One account command in pf-core's serde form: account('signOut', {everywhere: false}). */
export const account = (t, c = null) => app.account(JSON.stringify({ t, c }));

/** Sign in with Discord (`link`: confirm an older account's access). From the join card with a room filled in, that room
 * is joined once Discord confirms (a newcomer under the account's name). */
export function discordSignIn(link, address, password) {
  Object.assign(signin, { error: '', notListed: '', going: true });
  let rejoin = null;
  try {
    if (address.trim()) rejoin = roomUrl(location.origin, address) && { address, password }; // only a room this page can join
  } catch {}
  if (rejoin)
    sessionStorage.discordRejoin = JSON.stringify(rejoin); // the round trip through Discord is a new page
  else delete sessionStorage.discordRejoin;
  account('discordStart', { link, web: true });
}

// --- The call's media (pf-wasm's calls): the mic, and on an iPhone the loudspeaker or the earpiece (web.md) ---
// Max everything (per device, off by default): speech at the music rate too (pf-core's `SetMaxEverything`)
export const maxAll = $state({ on: localStorage.maxAll === 'on' });
export function setMaxAll(on) {
  maxAll.on = on;
  put('maxAll', on ? 'on' : 'off');
  send('setMaxEverything', on);
}
export const iphone = /iPhone|iPad|iPod/.test(navigator.userAgent) || (/Macintosh/.test(navigator.userAgent) && navigator.maxTouchPoints > 1);
// WebKit plays <audio> from the earpiece while the mic is open (bug 230902), Web Audio from the loudspeaker
export const speaker = $state({ on: localStorage.speaker !== 'off' });
export function setSpeaker(on) {
  speaker.on = on;
  put('speaker', on ? 'on' : 'off');
  app.setSpeaker(iphone && on);
}
/** Settings: the microphone the next join opens, and where friends are heard (a device id; '' is the default). */
export const setInputDevice = (id) => app.setInputDevice(id).then(() => (watchMic(), chain.sync(), true), (e) => (notice(`Microphone: ${e?.message || e}`), false)); // in a call it switches now
const watchMic = () => {
  const track = app.micStream()?.getAudioTracks()[0];
  if (track) track.onended = checkMic; // our own stop() doesn't fire it
};
let checkingMic = false;
/** A dead mic gives way to the one the browser falls back to; the chosen one takes over again once it's listed. */
async function checkMic() {
  if (checkingMic) return;
  checkingMic = true;
  try {
    const saved = localStorage.micId;
    if (app.micLost()) {
      if (await setInputDevice(saved ?? '')) notice("Your microphone isn't plugged in: using the default one.", true);
      return;
    }
    const using = app.micStream()?.getAudioTracks()[0]?.getSettings().deviceId;
    if (!saved || !using || using === saved) return;
    const listed = (await navigator.mediaDevices.enumerateDevices().catch(() => [])).some((d) => d.kind === 'audioinput' && d.deviceId === saved);
    if (listed) await setInputDevice(saved);
  } finally {
    checkingMic = false;
  }
}
/** The output devices the browser lists (named once the mic was allowed). */
export const outputDevices = async () => ((await navigator.mediaDevices?.enumerateDevices().catch(() => [])) ?? []).filter((d) => d.kind === 'audiooutput' && d.deviceId !== 'default');
export const setOutputDevice = (id) => (app.setOutputDevice(id), chain.setSink(id));
/** Opens the mic, in the tap that joins voice; rejects in the browser's words. */
export const openMic = async () => (await app.openMic(), watchMic(), applyTrim());
/** The To call strip's Trim in dB (±24, kept per device): the mixer's input gain; 0 sends the mic direct. With Auto level
 * on (kept per device) the gain is the rider's, -12 to +24, and Trim is left as it was for when Auto goes off. */
const num = (k, d, lo, hi) => Math.max(lo, Math.min(hi, Number(localStorage[k] ?? d) || (localStorage[k] === '0' ? 0 : d)));
export const mixer = $state({
  trim: num('trim', 0, -24, 24),
  auto: localStorage.autoLevel === 'on',
  rider: 0,
  /** Pan -1 (left) to 1 (right), the gate (off by default) and its threshold in dB, Protect (on unless turned off): kept per device */
  pan: num('pan', 0, -1, 1),
  gate: localStorage.gate === 'on',
  threshold: num('threshold', -50, -100, 0),
  protect: localStorage.protect !== 'off',
  noise: localStorage.noise !== 'off',
  /** Protect's gain reduction now (dB, 0 or less) and why a worklet didn't load ('' when it did); Hear and Solo are never kept (feedback) */
  reduction: 0,
  gateError: '',
  protectError: '',
  listen: false,
  solo: false,
  /** Send (To call): friends hear this input; off, only you do (Hear). Kept per device. */
  send: localStorage.send !== 'off'
});
// a gain of exactly 0 sends the mic direct, which swaps the sent track: the rider never rests on it
const applyTrim = () => chain.set({ trim: mixer.auto ? mixer.rider || 0.05 : mixer.trim, awake: meterOpen || mixer.auto });
export function setTrim(db) {
  mixer.trim = db;
  put('trim', db);
  applyTrim();
}
export function setAuto(on) {
  mixer.auto = on;
  mixer.rider = 0;
  put('autoLevel', on ? 'on' : 'off');
  applyTrim();
}
export function setRider(db) {
  mixer.rider = db;
  applyTrim();
}
/** The mixer's own settings, each kept and applied live (the graph in mic-chain.js; none of them rebuilds the sent track). */
export function setMix(patch) {
  Object.assign(mixer, patch);
  for (const [k, v] of Object.entries(patch)) if (['gate', 'protect', 'send', 'noise'].includes(k)) put(k, v ? 'on' : 'off'); else if (['pan', 'threshold'].includes(k)) put(k, v);
  chain.set({ pan: mixer.pan, gate: mixer.gate, threshold: mixer.threshold, protect: mixer.protect, listen: mixer.listen, solo: mixer.solo, send: mixer.send });
  if ('noise' in patch) app.setNoise(mixer.noise).then(() => (watchMic(), chain.sync()), (e) => notice(`Microphone: ${e?.message || e}`));
}
/** The mic's RMS now, 0 to 1, after the gain (what the auto level rides). */
export const micRms = () => chain.level().rms;
export const micPeak = () => chain.level().peak;
let meterOpen = false;
/** The mixer opened (or closed): the mic's level meter wakes (or sleeps; the auto level keeps it awake). */
export const meterWake = (on) => ((meterOpen = on), applyTrim());
/** Saved scenes (pf-core's shapes, `localStorage.scenes`: a scene is the inputs and Protect, as on the computer). The web has
 * one input, the To call mic: its Trim and Mute. Saving fails (false) at 12 scenes or when pf-core rejects the scene. */
export const scenes = $state({ list: [] }); // read in start(), once pf-wasm is up
const uuid = () => {
  const b = crypto.getRandomValues(new Uint8Array(16));
  b[6] = (b[6] & 15) | 64;
  b[8] = (b[8] & 63) | 128;
  const h = [...b].map((x) => x.toString(16).padStart(2, '0')).join('');
  return `${h.slice(0, 8)}-${h.slice(8, 12)}-${h.slice(12, 16)}-${h.slice(16, 20)}-${h.slice(20)}`;
};
const readScenes = () => (scenes.list = JSON.parse(scenesFrom(localStorage.scenes ?? null)));
const keepScenes = (list) => {
  const kept = JSON.parse(scenesFrom(JSON.stringify(list)));
  if (kept.length !== list.length) return false;
  scenes.list = kept;
  put('scenes', JSON.stringify(kept));
  return true;
};
const inputNow = () => ({ label: 'To call', trim: mixer.trim, muted: !!me()?.muted, send: mixer.send, ...(mixer.pan && { pan: mixer.pan }), ...(mixer.gate && { gate: true }), threshold: mixer.threshold });
const toCall = (scene) => scene?.inputs?.find((x) => x.label === 'To call') ?? scene?.inputs?.find((x) => x.send);
/** Whether loading a scene would lose something: the mix as it is now is in no saved scene. */
export const mixUnsaved = () => {
  const n = inputNow();
  const same = (s) => {
    const i = toCall(s);
    return !!i && (i.trim ?? 0) === n.trim && !!i.muted === n.muted && (i.send !== false) === n.send && (i.pan ?? 0) === (n.pan ?? 0) && !!i.gate === !!n.gate && (i.threshold ?? -50) === n.threshold && (s.protect ?? mixer.protect) === mixer.protect;
  };
  return !scenes.list.some(same);
};
export const saveScene = (name) => {
  const input = inputNow();
  return keepScenes([...scenes.list, { id: uuid(), name: name.trim() || `Scene ${scenes.list.length + 1}`, at: Date.now(), inputs: [input], protect: mixer.protect }]);
};
export const renameScene = (id, name) => !!name.trim() && keepScenes(scenes.list.map((s) => (s.id === id ? { ...s, name: name.trim() } : s)));
/** Its id is kept with the account's deleted ones (at most 100, as pf-core), so no device's sync brings it back. */
export function deleteScene(id) {
  let gone = [];
  try {
    gone = JSON.parse(localStorage.presetsGone);
  } catch {}
  put('presetsGone', JSON.stringify([id, ...(Array.isArray(gone) ? gone : [])].slice(0, 100)));
  return keepScenes(scenes.list.filter((s) => s.id !== id));
}
export function loadScene(id) {
  const scene = scenes.list.find((s) => s.id === id);
  const i = toCall(scene);
  if (!i) return;
  setTrim(i.trim ?? 0);
  setMix({ send: i.send !== false, pan: i.pan ?? 0, gate: !!i.gate, threshold: i.threshold ?? -50, ...(typeof scene.protect === 'boolean' && { protect: scene.protect }) });
  if (i.muted && !me()?.muted) send('setMic', { muted: !!i.muted, deafened: !!me()?.deafened });
}
// what was still opening is too late once the camera is turned off, or the call left (#1612)
let camTake = 0;
let callsLeft = 0;
export const closeMic = () => (camTake++, callsLeft++, chain.detach(), app?.closeMic(), stopSounds(), (camera.on = false), (share.on = false)); // the camera and a share close with the mic
/** The camera: its choices (kept per device) and whether it is on. `rev` counts swaps, so a tile plays the new stream. */
export const CAM_SIZES = { 360: [640, 360], 720: [1280, 720], 1080: [1920, 1080] };
export const camera = $state({
  on: false,
  rev: 0,
  facing: localStorage.camFacing === 'environment' ? 'environment' : 'user', // phones: Front or Back
  device: localStorage.camDevice ?? '', // computers: a device id ('' the browser's pick)
  res: localStorage.camRes in CAM_SIZES ? localStorage.camRes : '720'
});
/** Opens a camera stream for these choices, on its own (the dialog's preview is the one that is sent); rejects in the browser's words. */
export function openCameraStream({ facing, device, res }) {
  const [width, height] = CAM_SIZES[res];
  const video = { width: { ideal: width }, height: { ideal: height }, frameRate: { ideal: 30 } };
  if (device) video.deviceId = { exact: device };
  else if (coarse) video.facingMode = { ideal: facing };
  return navigator.mediaDevices.getUserMedia({ video });
}
const coarse = matchMedia('(pointer: coarse)').matches;
export const phoneCamera = coarse;
export function setCameraChoice(change) {
  Object.assign(camera, change);
  put('camFacing', camera.facing);
  put('camDevice', camera.device);
  put('camRes', camera.res);
}
/** Sends `stream` (the preview) to every friend; a switch while live swaps it in place. */
export function sendCamera(stream) {
  if (!myVoice()) return stream.getTracks().forEach((t) => t.stop()); // left the call while the browser asked
  app.setCamera(stream);
  camera.on = true;
  camera.rev++;
}
/** A live switch: the old camera stops first (phones open one at a time), the new one is swapped in; refused, the previous
 * choices come back and the friends keep the picture. Gives back whether it switched. */
let switching = false;
export async function switchCamera(change) {
  if (switching) return false; // a double tap on Flip
  switching = true;
  try {
    return await switchNow(change);
  } finally {
    switching = false;
  }
}
async function switchNow(change) {
  const was = { facing: camera.facing, device: camera.device, res: camera.res };
  app.myCamera()?.getTracks().forEach((t) => t.stop());
  const take = camTake;
  const reopen = async (choice) => {
    const stream = await openCameraStream(choice);
    if (take === camTake) return sendCamera(stream), true;
    stream.getTracks().forEach((t) => t.stop());
    return false;
  };
  try {
    if (!(await reopen({ ...was, ...change }))) return false;
    setCameraChoice(change);
    return true;
  } catch (e) {
    if (take !== camTake) return false;
    notice(`Camera: ${e?.message || e}`);
    try {
      await reopen(was);
    } catch {
      if (take !== camTake) return false;
      camera.on = false;
      app.closeCamera();
    }
    return false;
  }
}
export function stopCamera() {
  camTake++;
  app?.closeCamera();
  camera.on = false;
}
/** Each connected friend's round trip in ms by id (from pf-wasm's `getStats` reads). */
export const callDelays = () => Object.fromEntries(JSON.parse(app?.linkStats() || '[]').map(([id, rtt]) => [id, rtt]));
/** Screen share (#978): a browser with getDisplayMedia sends its screen (not an iPhone's, which has none) to the friends who
 * watch it; res and fps are the chips' choices, kept per device. */
export const canShare = !iphone && typeof navigator.mediaDevices?.getDisplayMedia === 'function';
export const SHARE_SIZES = { 720: [1280, 720], 1080: [1920, 1080], 1440: [2560, 1440], source: [0, 0] };
export const share = $state({
  on: false,
  /** the share has sound: the browser offered it (a tab or the whole screen on Chrome, not a window) */
  sound: false,
  include: localStorage.shareSound !== 'off',
  res: localStorage.shareRes in SHARE_SIZES ? localStorage.shareRes : '1080',
  fps: ['15', '30', '60'].includes(localStorage.shareFps) ? localStorage.shareFps : '60'
});
export function setShare(change) {
  Object.assign(share, change);
  put('shareRes', share.res);
  put('shareFps', share.fps);
  put('shareSound', share.include ? 'on' : 'off');
}
/** Opens the browser's screen picker (in a tap) and sends the pick to the friends who watch; a refusal says so. */
export async function startShare() {
  try {
    const [w, h] = SHARE_SIZES[share.res];
    const call = callsLeft;
    share.sound = await app.openShare(w, h, +share.fps, share.include, () => (share.on = share.sound = false));
    share.on = true;
    if (!myVoice() || call !== callsLeft) stopShare(); // left the call while the browser asked
  } catch (e) {
    if (e?.name !== 'NotAllowedError') notice(`Share: ${e?.message || e}`); // Cancel in the picker is no error
  }
}
export function stopShare() {
  app?.closeShare();
  share.on = share.sound = false;
}
/** The friends whose share we watch (they send it only to those who do). */
export const watching = $state({ ids: [] });
export function watch(id, on) {
  app.watch(id, on);
  watching.ids = on ? [...watching.ids, id] : watching.ids.filter((i) => i !== id);
}
export const myShare = () => app.myShare();
/** The friends (ids) watching our share now. */
export const shareWatchers = () => app?.watchers() ?? [];
export const shareOf = (id) => app.share(id);
/** The packet-loss hint ('' while none) and each friend's [id, round trip ms, loss] from getStats (pf-wasm polls every 2 s). */
export const lossHint = () => app?.lossHint() ?? '';
// { id: [voice, instrument] } levels now, 0 to 1 (the popover's meters)
export const friendLevels = () => Object.fromEntries(JSON.parse(app?.friendLevels() || '[]').map(([id, v, i]) => [id, [v, i]]));
export const linkStats = () => JSON.parse(app?.linkStats() || '[]');
export const myCamera = () => app.myCamera();
export const cameraOf = (id) => app.camera(id);

/** A saved room kept live in the background (pf-wasm's lite session): `onUpdate({unread, mentions, refused})` as it changes;
 * the handle's `leave()` ends it. */
export function openLite(address, name, password, onUpdate) {
  const url = roomUrl(location.origin, address);
  const body = { url, name, password, key: localStorage[`adminKey:${url}`] ?? null, retry: true };
  return app.openLite((_, json) => onUpdate(JSON.parse(json)), JSON.stringify({ t: 'join', c: body }));
}

/** The other saved rooms where this member of the open room is too (#550; pf-core decides): `[{room, voice}]`. */
export const alsoIn = (id) =>
  JSON.parse(app.alsoIn(JSON.stringify(id), location.origin)).flatMap(([url, voice]) => {
    const room = saved.rooms.find((r) => url.endsWith(`/room/${r.address}`));
    return room ? [{ room, voice }] : [];
  });

/** Joins `address` (a room name); throws the Room box's reason when it can't be joined from a browser. */
export function join(address, name, password, retry = false) {
  const url = roomUrl(location.origin, address);
  Object.assign(session, { address: address.trim().toLowerCase(), url, password });
  put('name', name);
  put('address', session.address);
  send('join', { url, name, password, key: localStorage[`adminKey:${url}`] ?? null, inv: codeFor(address), retry });
}

// Rooms joined on this device, newest first, with the password that worked (today's localStorage.rooms)
const stored = (key = 'rooms') => {
  try {
    const r = JSON.parse(localStorage[key] ?? '[]');
    return Array.isArray(r) ? r.filter((x) => typeof x?.address === 'string') : [];
  } catch {
    return [];
  }
};
export const saved = $state({ rooms: stored() });
const keep = (rooms) => {
  saved.rooms = rooms;
  put('rooms', JSON.stringify(rooms));
  for (const a of Object.keys(looks)) if (!rooms.some((r) => r.address === a)) delete looks[a];
  put('roomLooks', JSON.stringify(looks));
};

// What each saved room last said it looks like (#621, #622), for the rail and the join screen before connecting. Apart from
// `rooms`, which is synced and keeps today's shape (as the desktop app's room-looks.json). Only checked text and picture
// data is kept or read back.
const look = (name, pic) => ({
  ...(typeof name === 'string' && name && { name: [...name].slice(0, 40).join('') }),
  ...(typeof pic === 'string' && pic.length <= 65536 && /^data:image\/(png|gif);base64,[A-Za-z0-9+/]+={0,2}$/.test(pic) && { pic })
});
const storedLooks = () => {
  try {
    return Object.fromEntries(Object.entries(JSON.parse(localStorage.roomLooks ?? '{}')).map(([a, l]) => [a, look(l?.name, l?.pic)]));
  } catch {
    return {};
  }
};
export const looks = $state(storedLooks()); // address -> { name?, pic? }
export const titleOf = (address) => looks[address]?.name ?? address;
export function setLook(address, name, pic) {
  const next = look(name, pic),
    was = looks[address] ?? {};
  if (!saved.rooms.some((r) => r.address === address) || (next.name === was.name && next.pic === was.pic)) return;
  looks[address] = next;
  put('roomLooks', JSON.stringify(looks));
}
export function saveRoom(address, password) {
  const all = joined(saved.rooms, address, password, Date.now());
  const n = roomsMax();
  keep(all.slice(0, n));
  const said = roomsCut(all.slice(n).map((r) => r.address));
  if (said) notice(said);
}
/** `everywhere`: signed in, on the account's other devices too. */
export function forgetRoom(address, everywhere = true) {
  if (everywhere && localStorage.account) put('roomsGone', JSON.stringify(forgotten(stored('roomsGone'), address, Date.now())));
  keep(saved.rooms.filter((r) => r.address !== address));
}

export const me = () => core.people.members.find((m) => m.isMe);
/** Deafened, in a call or out of one: a Deafen outlasts the call, and the roster says it only of those in one. */
export const deafened = () => !!core.room.call.deafened;
/** The voice channel this device is in, or null: our one row is in voice when any device of our account is (#1545). */
export const myVoice = () => (core.people.elsewhere ? null : me()?.voice || null);

// --- Notifications and Saved (pf-wasm's notify host over pf-core's Notifier and Saved) ---
/** Where the user looks: `{url, away, channel, dm, dnd, deafened}`; the core decides what's worth a notification. */
export const notifyView = (v) => app?.notifyView(JSON.stringify(v));
/** A Notifications change: notifyChange('switch', {key, on}), 'level' {url, channel, level}, 'roomLevel', 'mute' {url, channel, ms}. */
export const notifyChange = (t, c) => app.notifyChange(JSON.stringify({ t, c }));
/** Saved for later: pf-core's list in `later.list`, one row per saved message. */
export const later = $state({ list: [] });
export function refreshLater() {
  later.list = JSON.parse(app.savedList());
}
export const isSaved = (channel, id) => later.list.some((s) => s.room === session.url && s.channel === channel && s.id === id);
/** Saves or unsaves a message; says why when Saved is full. */
export function toggleSaved(channel, m) {
  try {
    const snippet = m.text.replace(/\[file:[^\]]*\]\s*$/, '').trim().slice(0, 80);
    const on = app.savedToggle(JSON.stringify({ room: session.url, channel, id: m.id, ts: m.ts, name: m.name, snippet }));
    notice(on ? 'Saved for later. Find it under ⋯.' : 'Removed from Saved.', true);
  } catch (e) {
    notice(e?.message || String(e));
  }
  refreshLater();
}
export const removeSaved = (s) => (app.savedRemove(s.room, s.channel, s.id), refreshLater());
/** `when`: none, inAnHour, inThreeHours or tomorrow. */
export const remindSaved = (s, when) => (app.savedRemind(s.room, s.channel, s.id, when), refreshLater());
/** Reminders that came due (each once). */
export function dueSaved() {
  const due = JSON.parse(app.savedDue());
  if (due.length) refreshLater();
  return due;
}
