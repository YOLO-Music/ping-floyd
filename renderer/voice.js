// Voice: joining, voice channels, the voice bar, per-person volume, the call grid and stage, screen share, camera.
// A page module importing app.js's names (index.html's order; load-time code uses only earlier files).
// Who's in voice, two ways, both kept between renders (renderVoice runs on every roster, media change and 2 s latency poll):
// - a compact list in the sidebar (computers): name and delay; click a name for their volume;
// - a grid of tiles, like Discord: their camera when it's on, else a colored initial; a green ring while they talk;
//   tap one for their volume. Phones show it on the Voice tab (instead of the list); computers in the call view
//   (setView). Cameras live only here (screen shares are the big #stage tiles).
import './people.js';
import { qualityOf, qualityText, QUALITY, struggling, MAC } from './sdp.js';
import { rtc } from './rtc.js';
import {
  $,
  el,
  showTab,
  state,
  setIcon,
  trayState,
  send,
  sendMic,
  desktop,
  iconOf,
  storedJson,
  nameOf,
  toggleMute,
  setPressed,
  setToggle,
  iphone,
  applyMicState,
  mixWin,
  set$shareWin,
  popOut,
  shareWin,
  dock
} from './app.js';
import { drawMeter, saveInputs, renderMixer, routeOutput } from './mixer.js';
import { ask, notice, typeCommand } from './admin.js';
import { renderChannels } from './chat.js';
import { riffNow } from './riff.js';
import { mutedBadge, phoneLayout, styleName, paintAvatar, showPerson, statusLine, NAME_COLORS, profiles, colorOf, openPerson, LOG_MS, presenceOf, myStatus } from './people.js';
import { stateCue, stopSounds } from './soundboard.js';
import { feedOverlay, overlayOn } from './overlay-feed.js';
import { jam } from './jam.js';
import { recMute } from './jam-play.js';
import { voiceChanged, together, syncClock } from './together.js';
import { clipSync } from './clip.js';
import { uiRow, uiSegments } from './ui.js';
import { uiFader, fromDb, gainDb } from './fader.js';
const voiceRows = new Map();
const voiceTiles = new Map();
const callBtns = $('voice-bar').querySelector('.buttons'); // the call controls (placeVoice)

function voiceRow(m) {
  const latency = el('span', { className: 'latency', title: LATENCY_TIP });
  const muted = mutedBadge(),
    mic = micBadge();
  const av = el('span', { className: 'avatar mini', ariaHidden: 'true' }); // painted by renderVoice; a green ring while they talk; its letter isn't part of the name
  const clip = clipBadge('●');
  // sharing their screen: LIVE, which opens the call (a share started while you're in the chat view went unnoticed)
  const live = el('button', { type: 'button', className: 'live-pill', textContent: 'LIVE', title: `Watch ${m.name}'s screen`, hidden: true });
  live.onclick = (e) => {
    e.stopPropagation();
    if (phoneLayout.matches) showTab('voice');
    else setView('call');
  };
  const bars = qualityBars();
  const name = styleName(el('span', { textContent: m.name }), m.id, m.name);
  const li = el(
    'li',
    {},
    ...(m.id === state.me ? [av, name] : [el('button', { type: 'button', className: 'row-btn', onclick: () => openEars(m.id, li) }, av, name)]),
    mic,
    clip,
    muted,
    latency,
    bars,
    live
  );
  if (m.id !== state.me) {
    li.classList.add('tappable');
    li.title = `${m.name}: volume, mute`;
  }
  return { li, av, latency, muted, clip, mic, live, bars };
}
function voiceTile(m) {
  const me = m.id === state.me;
  const av = paintAvatar(el('div', { className: 'avatar' }), m.name, state.pics.get(m.id));
  const video = el('video', { autoplay: true, playsInline: true, muted: true }); // cameras have no sound
  const latency = el('span', { className: 'latency' });
  const muted = mutedBadge(),
    mic = micBadge(),
    bars = qualityBars();
  const clip = clipBadge('● clip buffer on');
  const tile = el(
    'figure',
    { className: 'ptile arrive' },
    av,
    video, // .arrive: only a new tile fades in (a re-insert would replay an animation of .ptile's own)
    el('figcaption', {}, styleName(el('span', { textContent: m.name }), m.id, m.name), ...(me ? [el('span', { className: 'you-tag', textContent: 'you' })] : []), mic, clip, muted, latency, bars)
  );
  tile.addEventListener('animationend', () => tile.classList.remove('arrive'), { once: true });
  let flip = null;
  if (me) {
    flip = setIcon(el('button', { type: 'button', className: 'flip' }), 'switch-camera', phoneCameras ? 'Flip camera' : 'Next camera');
    flip.onclick = () => flipCamera(flip);
    tile.append(flip);
  } else {
    tile.classList.add('tappable');
    tile.tabIndex = 0;
    tile.setAttribute('role', 'button');
    tile.setAttribute('aria-label', `${m.name}: volume, mute`);
    tile.onclick = () => openEars(m.id, tile);
    tile.onkeydown = (e) => {
      if (e.key === 'Enter' || e.key === ' ') {
        e.preventDefault();
        openEars(m.id, tile);
      }
    };
  }
  return { tile, av, video, latency, muted, flip, clip, mic, bars };
}
const LATENCY_TIP = 'Estimated one-way delay from them to you (network + buffer)';
// a friend's connection: 3 bars, green, amber or red (sdp.js qualityOf), the numbers in its tooltip
const qualityBars = () => el('span', { className: 'bars', role: 'img', hidden: true }, el('i'), el('i'), el('i'));
function paintBars(bars, q) {
  const text = q ? `Connection ${['', 'bad', 'so-so', 'good'][qualityOf(q)]}: ${qualityText(q)}` : '';
  if (bars.title === text) return; // changes only with the 2 s poll
  bars.hidden = !q;
  bars.dataset.q = q ? qualityOf(q) : '';
  bars.title = bars.ariaLabel = text;
}
// their own Mute or Deafen (the roster's; yours from your buttons, at once), apart from the muted-for-you badge
const micBadge = () => el('span', { className: 'mic-badge', role: 'img', hidden: true });
function paintMic(badge, mic) {
  if (badge.dataset.mic === mic) return; // renderVoice runs often (rosters, the 2 s latency poll)
  badge.dataset.mic = mic;
  badge.hidden = !mic;
  const deaf = mic === 'deaf'; // a name, not an icon: check-scripts reads setIcon's icon argument for icon names
  if (mic) setIcon(badge, deaf ? 'headphone-off' : 'mic-off', deaf ? 'Deafened' : 'Muted');
}
// The roster's clip: they keep the last minutes of the call to clip (clip.js), so nobody is recorded without knowing
const clipBadge = (text) => el('span', { className: 'clip-badge', textContent: text, title: 'Clip buffer on: they keep the last few minutes of the call and can save them', hidden: true });
// peerId -> camera stream (ours too)
function cameraStreams() {
  const cams = new Map();
  state.media.forEach((m) => {
    if (m.camera) cams.set(m.peerId, m.stream);
  });
  return cams;
}
const sameChildren = (box, kids) => kids.length === box.children.length && kids.every((k, i) => box.children[i] === k);

function renderVoice() {
  const inVoice = state.members.filter(sameVoice); // our channel only; renderVoiceChannels lists the others
  const here = new Set(inVoice.map((m) => m.id));
  for (const id of voiceRows.keys()) if (!here.has(id)) voiceRows.delete(id);
  for (const [id, t] of voiceTiles) {
    // a tile whose person left fades out (style.css .leaving), then goes; back meanwhile: it stays
    if (here.has(id) !== !!t.leaving) continue;
    t.leaving = !here.has(id);
    t.tile.classList.toggle('leaving', t.leaving);
    clearTimeout(t.gone); // left, back and left again: the fade starts over
    if (t.leaving)
      t.gone = setTimeout(() => {
        if (t.leaving && voiceTiles.get(id) === t) {
          voiceTiles.delete(id);
          renderVoice();
        }
      }, 150);
  }
  const cams = cameraStreams();
  const live = new Set([...state.media.values()].filter((x) => x.tile).map((x) => x.peerId)); // screen shares (ours too)
  let connecting = !here.has(state.me); // until the roster has us, then until every call is up
  const rows = [],
    tiles = [];
  for (const m of inVoice) {
    if (!voiceRows.has(m.id)) voiceRows.set(m.id, voiceRow(m));
    if (!voiceTiles.has(m.id)) voiceTiles.set(m.id, voiceTile(m));
    const row = voiceRows.get(m.id),
      t = voiceTiles.get(m.id);
    const ms = state.latency.get(m.id);
    const speaking = state.speaking.has(m.id);
    const mutedForMe = m.id !== state.me && person(m.name).muted;
    row.latency.textContent = t.latency.textContent = ms == null ? '' : `${ms} ms`;
    const q = m.id !== state.me && ms != null && rtc.peers.get(m.id)?.quality;
    for (const b of [row.bars, t.bars]) paintBars(b, q && { ms, ...q });
    row.latency.title = t.latency.title = row.bars.title || LATENCY_TIP; // the ms's tooltip: Direct or Relayed and its parts (#747)
    paintAvatar(t.av, m.name, state.pics.get(m.id));
    paintAvatar(row.av, m.name, state.pics.get(m.id));
    t.av.dataset.presence = row.av.dataset.presence = presenceOf(m); // the status dot (#743)
    if (t.color !== t.av.style.getPropertyValue('--color')) t.tile.style.setProperty('--tc', (t.color = t.av.style.getPropertyValue('--color'))); // a camera-less tile tinted by their color
    row.li.classList.toggle('speaking', speaking);
    t.tile.classList.toggle('speaking', speaking);
    row.muted.hidden = t.muted.hidden = !mutedForMe;
    row.clip.hidden = t.clip.hidden = !m.clip;
    row.live.hidden = !live.has(m.id);
    const notYet = m.id !== state.me && rtc.peers.get(m.id)?.pc.connectionState !== 'connected'; // dimmed, "Connecting…"
    row.li.classList.toggle('connecting', notYet);
    t.tile.classList.toggle('connecting', notYet);
    connecting ||= notYet;
    const mic = m.id === state.me ? { muted: state.muted, deafened: state.deafened } : m;
    for (const b of [row.mic, t.mic]) paintMic(b, mic.deafened ? 'deaf' : mic.muted ? 'muted' : '');
    const cam = cams.get(m.id) ?? null;
    if (t.video.srcObject !== cam) t.video.srcObject = cam;
    t.tile.classList.toggle('has-video', !!cam);
    t.tile.classList.toggle('mirror', !!cam && m.id === state.me && !isBack(cam.getVideoTracks()[0]));
    if (t.flip) t.flip.hidden = !cam || !state.canFlip;
    rows.push(row.li);
    tiles.push(t.tile);
  }
  feedOverlay(inVoice); // the in-game overlay's list (overlay-feed.ts)
  [...$('call-grid').children].forEach((tile, i) => {
    // a leaving tile keeps its place while it fades (in grid order, so two keep theirs)
    if ([...voiceTiles.values()].some((t) => t.leaving && t.tile === tile)) tiles.splice(i, 0, tile);
  });
  const status = connecting ? 'Connecting…' : 'Voice connected';
  if ($('voice-state').textContent !== status) {
    $('voice-state').textContent = status;
    $('voice-state').parentNode.dataset.state = connecting ? 'connecting' : '';
  }
  if (!sameChildren(voiceMembers, rows)) voiceMembers.replaceChildren(...rows);
  $('call-grid').hidden = !tiles.length || !(phoneLayout.matches || state.inVoice);
  if (!sameChildren($('call-grid'), tiles)) {
    $('call-grid').replaceChildren(...tiles);
    fitGrid();
  }
  showCall();
  if ($('person-dialog').open) showPerson();
  renderEars();
}

// The call area holds the screen shares and the grid; with a share up, the grid is a strip under it (style.css).
function showCall() {
  const sharing = !$('stage').hidden;
  $('call').hidden = !sharing && $('call-grid').hidden && !callBtns.classList.contains('call-dock'); // the dock shows before the roster has us
  $('call').classList.toggle('sharing', sharing);
}
// Like Discord: the column count that gives the biggest tiles with all of them in view (they scroll only past ~120 px).
function fitGrid() {
  const g = $('call-grid'),
    n = g.children.length,
    gap = 8;
  g.style.setProperty('--ar', phoneLayout.matches && n <= 2 ? 1.15 : ''); // a phone, two of you: wider than square, no side gutters
  const ar = parseFloat(getComputedStyle(g).getPropertyValue('--ar')) || 16 / 9;
  let best = 0,
    cols = 1;
  for (let c = 1; c <= n; c++) {
    const rows = Math.ceil(n / c);
    const w = Math.min((g.clientWidth - gap * (c - 1)) / c, ((g.clientHeight - gap * (rows - 1)) / rows) * ar);
    if (w > best) {
      best = w;
      cols = c;
    }
  }
  g.style.setProperty('--cols', cols);
  g.style.setProperty('--tile-w', `${Math.floor(Math.max(best, 120))}px`);
}
new ResizeObserver(fitGrid).observe($('call-grid'));
// Computers, like Discord: in voice, the main column shows the call (your voice channel) or a text channel's chat, not both stacked
// (style.css). Joining voice shows the call; a text channel shows its chat. Phones switch with their tabs instead.
function setView(view) {
  document.body.dataset.view = view;
  placeVoice();
  renderVoiceChannels();
  renderChannels();
}
// One set of call controls, moved (ids and labels kept, so nothing is found twice), like Discord desktop. Phones: one row at the
// bottom (index.html's order). Computers in the call view: that row is a dock at the bottom of the call. In the chat view: the
// sidebar's voice panel (status with Mixer and Leave, then Share, Camera…) and Mute and Deafen by your name.
function placeVoice() {
  const desk = !phoneLayout.matches && state.inVoice,
    dock = desk && document.body.dataset.view === 'call';
  const meRow = $('me-settings').parentNode;
  if (desk && !dock) {
    if ($('mute-btn').parentNode !== meRow) meRow.insertBefore($('mute-btn'), $('me-settings')).after($('deafen-btn'));
    if ($('leave-btn').parentNode !== $('voice-head')) $('voice-head').append($('mixer-btn'), $('leave-btn'));
  } else {
    if ($('mute-btn').parentNode !== callBtns) callBtns.prepend($('mute-btn'), $('deafen-btn'));
    if ($('leave-btn').parentNode !== callBtns) callBtns.append($('mixer-btn'), $('leave-btn'));
  }
  const home = dock ? $('call') : $('voice-bar');
  if (callBtns.parentNode !== home) home.append(callBtns);
  callBtns.classList.toggle('call-dock', dock);
  // the dock shows its own tooltips (style.css): no native title there, which came up a second later, unstyled; out of it the
  // title is back, wherever the button went (the me row, the status), index.html's longer ones kept (dataset.title, setIcon's too)
  for (const b of document.querySelectorAll('.call-btn[aria-label]')) {
    if (b.title) b.dataset.title = b.title;
    b.dataset.tip ||= b.ariaLabel; // the dock's tooltip (setIcon and setToggle keep it)
    if (b.closest('.call-dock')) b.removeAttribute('title');
    else b.title = b.dataset.title ?? b.ariaLabel;
  }
  showCall();
}
phoneLayout.addEventListener?.('change', placeVoice);
// iPhone Safari can put only a video itself in full screen (webkitEnterFullscreen), not an element
const fullScreen = (v) => (v.requestFullscreen ? v.requestFullscreen().catch(() => {}) : v.webkitEnterFullscreen?.());

// ---------- voice ----------
function watchLevel(stream, id, analyser = null) {
  // a friend's stream brings its own (its meter: one source on it); yours is rtc.micMeter()
  const actx = rtc.audio();
  const src = analyser ? null : actx.createMediaStreamSource(stream);
  analyser ??= new AnalyserNode(actx, { fftSize: 512 });
  src?.connect(analyser);
  const w = { stream, id, analyser, buf: new Uint8Array(analyser.fftSize), hold: 0 };
  watched.add(w);
  watchTimer ||= setInterval(speakingTick, 100);
  return () => {
    watched.delete(w);
    if (!watched.size) {
      clearInterval(watchTimer);
      watchTimer = 0;
    }
    src?.disconnect();
    state.speaking.delete(id);
    renderVoice();
  };
}
// one timer for every speaking light; none read while the page is hidden (no ring to see: the tray). A light stays on 300 ms
// past the last loud read (no flicker between words) but goes off at once when the track is muted. A flip only toggles the
// row's and tile's class (style.css draws the ring on the compositor): never a renderVoice, several times a second per talker.
const watched = new Set();
let watchTimer = 0;
function speakingTick() {
  if (document.hidden && !overlayOn()) return; // the in-game overlay shows them over a game
  const now = performance.now();
  let flipped = false;
  for (const w of watched) {
    w.analyser.getByteTimeDomainData(w.buf);
    let peak = 0;
    for (const v of w.buf) peak = Math.max(peak, Math.abs(v - 128));
    const live = w.stream.getAudioTracks()[0]?.enabled !== false; // a muted mix's bus still has sound
    const loud = live && peak > 8; // about -24 dBFS
    if (loud) w.hold = now + 300;
    const on = live && now < w.hold;
    if (on === state.speaking.has(w.id)) continue;
    on ? state.speaking.add(w.id) : state.speaking.delete(w.id);
    voiceRows.get(w.id)?.li.classList.toggle('speaking', on);
    voiceTiles.get(w.id)?.tile.classList.toggle('speaking', on);
    flipped = true;
  }
  if (flipped) feedOverlay();
}

async function joinVoice(channel) {
  if (state.voice === channel) return setView('call');
  if (jamVoiceSong(channel) && jamVoiceSong(state.voice) === undefined) state.voiceBack = state.voice; // Leave jam voice goes back there
  if (state.inVoice) return switchVoice(channel);
  if (state.joiningVoice) return; // a double tap would open a second mic that is never stopped
  rtc.audio().resume(); // inside the tap, before the mic prompt: a browser keeps an engine started later silent
  state.joiningVoice = true;
  try {
    // macOS: with the app's mic access off (or stale after an update: it's ad-hoc signed), Electron records silence
    // ask(), not alert(): alert() stops the page (the room socket, a reconnect's rejoin, a test driving it) until clicked
    if ((await window.pingFloyd?.micAccess()) === false)
      ask('Ping Floyd may not use your microphone, so friends will hear silence. Allow it in System Settings › Privacy & Security › Microphone, then join again.', 'OK');
    const mic = await rtc.hold('voice'); // the mixer's running mix if it's open: no rebuild, the interface stays open
    state.stopMicLevel = watchLevel(mic, state.me, rtc.micMeter());
  } catch (e) {
    rtc.release('voice');
    return alert(`Could not use your microphone: ${e.message}`);
  } finally {
    state.joiningVoice = false;
  }
  if (!voiceThere(channel)) {
    // deleted while the mic was opening: the room ignores a join to it
    $('leave-btn').click();
    return notice('That voice channel was deleted.');
  }
  state.inVoice = true;
  latencyTimer ||= setInterval(pollLatency, 2000);
  trayState();
  state.voice = channel;
  document.body.classList.add('in-voice');
  $('voice-bar').hidden = false;
  send({ t: 'voice', joined: true, channel });
  sendMic(); // after the join: the room takes it only in voice
  voiceChanged(); // the Song plays for Just me again (an Into the call picked out of voice never leaks into the call); redraws its pickers
  jamVoiceTaken(channel);
  recMute?.(); // a take going on: muted unless this is its song's jam voice (jam-play.js)
  if (Date.now() - together.syncedAt > 60000) syncClock(); // the room clock again (together.js): playing together needs it fresh
  setView('call');
  keepAwake();
}

// Web app on a phone: keep the screen on during a call, since a phone browser may cut the mic when it sleeps.
// The lock ends when the page is hidden, so take it again when it comes back.
let wakeLock = null;
async function keepAwake() {
  if (desktop || !state.inVoice || document.visibilityState !== 'visible') return;
  wakeLock = await navigator.wakeLock?.request('screen').catch(() => null);
}
document.addEventListener('visibilitychange', keepAwake);

$('leave-btn').onclick = () => {
  stateCue('disconnect'); // while still in voice
  rtc.leave();
  state.stopMicLevel?.();
  state.inVoice = false;
  voiceCards.forEach((k) => k.li.classList.remove('picked')); // the Voice tab's last preview
  trayState();
  state.voice = false;
  document.body.classList.remove('in-voice');
  wakeLock?.release();
  wakeLock = null;
  $('voice-bar').hidden = true;
  send({ t: 'voice', joined: false });
  setView('chat');
};

// ---------- voice channels: a room has several (state.voiceChannels, default ['lounge']); calls only within one
const voiceTitle = (c) => (jamVoiceSong(c) !== undefined ? `♪ ${jamVoiceSong(c)?.name ?? 'Jam'}` : c[0].toUpperCase() + c.slice(1).replace(/[-_]/g, ' ')); // "movie-night" -> "Movie night"
// A song's jam voice (rules.js voiceOf): `jam:<song id>`, a voice sub-channel inside the song (owner: "like a sub channel
// inside the jam room"), joined from the song's header (jam.js paintJamVoice), shown under the song in the Jams list. There
// while its song is: the song (null when it's gone), or undefined for a plain channel. In it the song is shared: Play is
// everyone's (jam-play.js togglePlay), a latecomer joins the song playing (the room keeps its play), takes are heard live.
const jamVoiceSong = (c) => (typeof c === 'string' && c.startsWith('jam:') ? (jam.list.find((s) => s.id === c.slice(4)) ?? null) : undefined);
const voiceThere = (c) => state.voiceChannels.includes(c) || !!jamVoiceSong(c);
// An older room server ignores a jam voice (voiceOf): its roster never has us there, so we go back after 5 s
function jamVoiceTaken(channel) {
  if (jamVoiceSong(channel))
    setTimeout(() => {
      if (state.voice !== channel || state.reconnecting || state.rawMembers?.find((m) => m.id === state.me)?.voice === channel) return;
      leaveJamVoice();
      notice("This room's server doesn't have jam voice yet.");
    }, 5000);
}
// Leave jam voice: back to the voice channel you came from, if it's still there, else out of voice
function leaveJamVoice() {
  if (state.voiceBack && voiceThere(state.voiceBack)) joinVoice(state.voiceBack);
  else $('leave-btn').click();
}
const sameVoice = (m) => !!m && !!state.voice && m.voice === state.voice; // in our voice channel (us too)
const voiceMembers = $('voice-members'); // our channel's rows (renderVoice); moved under our channel's button
const voiceLis = new Map(); // channel -> { li, btn, names }, kept so a roster change doesn't steal focus
const voiceCards = new Map(); // channel -> { li, who, join }: the phone's Voice tab out of a call
// The sidebar list (the Voice tab on phones): each channel, and who's in it. Ours shows the rich rows (delay, muted).
function renderVoiceChannels() {
  for (const c of voiceLis.keys()) if (!state.voiceChannels.includes(c)) voiceLis.delete(c);
  const lis = state.voiceChannels.map((c, i) => {
    if (!voiceLis.has(c)) {
      const btn = el('button', { type: 'button', className: 'channel voice-channel' }, iconOf('volume-2'), voiceTitle(c)); // its text is the name
      btn.onclick = () => voiceTap(c);
      voiceLis.set(c, { li: el('li', {}, btn), btn, names: el('ul', { className: 'voice-members' }) });
    }
    const { li, btn, names } = voiceLis.get(c);
    if (i === 0) btn.id = 'voice-channel';
    else btn.removeAttribute('id'); // tests know the first one by this id
    btn.classList.toggle('mine', c === state.voice);
    btn.setAttribute('aria-current', c === state.voice && document.body.dataset.view === 'call');
    if (c !== state.voice)
      names.replaceChildren(...state.members.filter((m) => m.voice === c).map((m) => el('li', {}, paintAvatar(el('span', { className: 'avatar mini' }), m.name, state.pics.get(m.id)), m.name)));
    const list = c === state.voice ? voiceMembers : names;
    if (li.lastChild !== list) li.replaceChildren(btn, list);
    return li;
  });
  if (!sameChildren($('voice-channels'), lis)) $('voice-channels').replaceChildren(...lis);
  // the phone's Voice tab out of a call: a card per channel, up to 3 of who's in it, and Join
  for (const c of voiceCards.keys()) if (!state.voiceChannels.includes(c)) voiceCards.delete(c);
  const cards = state.voiceChannels.map((c) => {
    if (!voiceCards.has(c)) {
      const join = el('button', { type: 'button', className: 'join', textContent: 'Join', ariaLabel: `Join ${voiceTitle(c)}` });
      join.onclick = () => joinVoice(c);
      const who = el('span', { className: 'voice-card-who' });
      voiceCards.set(c, { li: el('li', { className: 'voice-card' }, iconOf('volume-2'), el('span', { className: 'voice-card-name', textContent: voiceTitle(c) }), who, join), who, join });
    }
    const { li, who } = voiceCards.get(c);
    who.replaceChildren(
      ...state.members
        .filter((m) => m.voice === c)
        .slice(0, 3)
        .map((m) => paintAvatar(el('span', { className: 'avatar mini', title: m.name }), m.name, state.pics.get(m.id)))
    );
    return li;
  });
  if (!sameChildren($('voice-cards'), cards)) $('voice-cards').replaceChildren(...cards);
  $('voice-hint-title').textContent = state.members.some((m) => state.voiceChannels.includes(m.voice)) ? 'Friends are talking' : "No one's talking yet";
  const title = state.voice ? voiceTitle(state.voice) : '';
  if ($('call-title').textContent !== title) $('call-title').replaceChildren(...(title ? [iconOf('volume-2'), title] : []));
  $('menu-btn').parentNode.style.setProperty('--voice', JSON.stringify(title)); // the phone's top bar on the Voice tab (style.css)
  const where = state.voice ? `${voiceTitle(state.voice)} / ${$('room-name').textContent}` : '';
  if ($('voice-where').textContent !== where) $('voice-where').textContent = where; // the voice bar's second line
  paintMe();
}
// A voice channel tapped in the sidebar or the drawer. A phone out of a call only previews it (its card on the Voice tab,
// Join focused): a mis-tap in the drawer opened the mic and knocked for everyone.
function voiceTap(c) {
  showTab('voice');
  if (!phoneLayout.matches || state.inVoice) return joinVoice(c);
  voiceCards.forEach((k, name) => k.li.classList.toggle('picked', name === c));
  voiceCards.get(c)?.join.focus();
}
// The status line under your name: your custom status (people.js myStatus, at once), then the voice channel you're in
function paintMe() {
  const st = myStatus();
  $('me-pic').dataset.presence = presenceOf(st); // your dot (#743): Invisible is grey for you too
  const text = [statusLine(st), state.voice && `In ${voiceTitle(state.voice)}`].filter(Boolean).join(' · ');
  if ($('me-status').textContent !== text) $('me-status').textContent = text;
}
$('dnd-btn').addEventListener('click', paintMe); // after chat.js's own handler: it set localStorage.dnd
paintMe();
// Another channel while in one: hang up these calls; the roster that has us in the new one starts its calls.
function switchVoice(channel) {
  voiceChanged(); // a song played for everyone in the old channel ends, and the Song plays for you again (together.js)
  rtc.syncPeers([]);
  state.voice = channel;
  send({ t: 'voice', joined: true, channel });
  jamVoiceTaken(channel);
  recMute?.(); // out of the song's jam voice mid-take: muted now (jam-play.js)
  renderVoice();
  setView('call');
}
$('add-voice').onclick = () => typeCommand('/newvoice ');

// Their screen share's sound has its own (shareVolume, shareMuted), like Discord's stream volume; their guitar track too
// (guitarVolume, guitarMuted; also off with their Mute for me, and for everyone with Mute friends' instruments).
let people = {};
try {
  const saved = storedJson('people', {});
  for (const [name, p] of Object.entries(saved ?? {})) {
    const level = (v) => Math.min(1, Math.max(0, Number.isFinite(+v) ? +v : 1));
    people[name] = {
      volume: level(p?.volume),
      muted: !!p?.muted,
      shareVolume: level(p?.shareVolume),
      shareMuted: !!p?.shareMuted,
      guitarVolume: level(p?.guitarVolume),
      guitarMuted: !!p?.guitarMuted
    };
  }
} catch {
  people = {};
} // bad saved value: everyone at 100%
const person = (name) => ({ volume: 1, muted: false, shareVolume: 1, shareMuted: false, guitarVolume: 1, guitarMuted: false, ...people[name] });
function setPerson(name, change) {
  people[name] = { ...person(name), ...change };
  localStorage.people = JSON.stringify(people);
  state.media.forEach(applyVolume);
  showEars();
  renderVoice(); // the muted-for-you badges, the card
}
// What you hear of one stream: Deafen wins, then that person's mute and volume (for a screen share: the share's own; for
// their guitar track: its own volume, off with their mute, its own mute or Mute friends' instruments).
function applyVolume(m) {
  if (m.camera || m.el?.dataset.local) return; // cameras have no sound; never play our own shared audio back to us
  const p = person(nameOf(m.peerId));
  const [muted, volume] = m.tile ? [p.shareMuted, p.shareVolume] : m.guitar ? [p.muted || p.guitarMuted || state.guitarsOff, p.guitarVolume] : [p.muted, p.volume];
  const v = state.deafened || muted ? 0 : volume;
  if (m.gain) m.gain.gain.value = v;
  else {
    m.el.volume = v;
    m.el.muted = v === 0;
  }
}
$('mute-btn').onclick = toggleMute;

// Mute friends' instruments: every friend's instrument (guitar) track (their Low latency strips, backing track, jam song)
// off for you; their voices stay. One lamp, on the mixer's master strip.
state.guitarsOff = localStorage.guitarsOff === 'on';
const showGuitarsOff = () => setPressed($('mixer-guitars-off'), state.guitarsOff);
showGuitarsOff();
$('mixer-guitars-off').onclick = () => {
  state.guitarsOff = !state.guitarsOff;
  localStorage.guitarsOff = state.guitarsOff ? 'on' : 'off';
  showGuitarsOff();
  state.media.forEach(applyVolume);
  showEars(); // their Instrument faders show it's off
};
$('ears-deafen').onclick = () => $('deafen-btn').click();

// ---------- my ears: what you hear of each friend in your call, their voice and their instrument apart (owner: "can someone
// click on me and independently adjust?"). One builder, two places: the mixer's My ears strip (a compact strip per friend)
// and a quick popover from their call tile or voice row. Saved by name (setPerson); applyVolume does the rest, so Deafen
// still wins and the iPhone's gain path and share sound stay as they were. In dB up to 0 (fader.js): no boost (see Your own mix in CLAUDE.md).
const EAR = {
  voice: { label: 'Voice', vol: 'volume', mute: 'muted', is: (m) => !m.guitar },
  instrument: { label: 'Instrument', vol: 'guitarVolume', mute: 'guitarMuted', is: (m) => m.guitar }
};
const SILENT = { peak: -100, rms: -100 };
// their received stream of that kind (state.media entries with a meter: a voice or their instrument track)
const earMedia = (id, kind) => [...state.media.values()].find((m) => m.peerId === id && m.meter && EAR[kind].is(m));
// one fader: the label, a mute lamp, the fader with its dB and under it the live level of what they send (before your fader).
// strip (the mixer's Friends view): a column like an input strip's, the label and dB over a meter and a strip fader, Mute under
function earChannel(id, name, kind, strip = false) {
  const k = EAR[kind],
    what = `${name}'s ${k.label.toLowerCase()}`;
  const f = uiFader({ kind: strip ? 'strip' : 'row', label: `${what} volume`, oninput: (db) => setPerson(name, { [k.vol]: fromDb(db), [k.mute]: false }) });
  const mute = el('button', { type: 'button', className: 'lamp mute ear-mute' });
  const bar = strip ? el('div', { className: 'meter', ariaHidden: 'true' }, el('i')) : el('div', { className: 'ear-meter', ariaHidden: 'true' }, el('i'), el('b'));
  const label = el('span', { className: 'ear-label', textContent: k.label });
  const node = strip ? el('div', { className: 'ear-ch' }, label, f.pill, el('div', { className: 'strip-body' }, bar, f.node), mute) : el('div', { className: 'ear-ch' }, label, mute, f.node, bar);
  const show = () => {
    const p = person(name);
    if (f.input.ownerDocument.activeElement !== f.input) f.set(gainDb(p[k.vol]));
    setToggle(mute, p[k.mute], ['volume-x', `Unmute ${what}`], ['volume-2', `Mute ${what}`]);
    if (strip) mute.replaceChildren('Mute'); // an input strip's lamp: a word and its light (the label says what it does)
    // their instrument is also off with their voice's mute (Mute for me) and Mute instr.: said, not hidden
    node.classList.toggle('off', kind === 'instrument' && (p.muted || state.guitarsOff));
  };
  mute.onclick = () => setPerson(name, { [k.mute]: !person(name)[k.mute] });
  show();
  return {
    node,
    show,
    meter: {
      el: bar,
      h: !strip,
      level: () => {
        const m = earMedia(id, kind);
        return m ? rtc.levelOf(m.meter) : SILENT;
      }
    }
  };
}
// Voice, and Instrument while they send one
const earChannels = (m, strip) => ['voice', ...(earMedia(m.id, 'instrument') ? ['instrument'] : [])].map((k) => earChannel(m.id, m.name, k, strip));
// what a rebuild depends on: who, their name and picture, and whether they send an instrument
const earKey = (list) => list.map((m) => [m.id, m.name, state.pics.get(m.id)?.length, !!earMedia(m.id, 'instrument')].join(':')).join();
const bandOf = (m) => NAME_COLORS[profiles.get(m.id)?.color] ?? colorOf(m.name); // as the card's band
let ears = { key: null, chans: [] },
  earPop = { id: null, key: null, chans: [] };
const showEars = () => [...ears.chans, ...earPop.chans].forEach((c) => c.show());
// the mixer's My ears list (force: the mixer re-rendered or just opened) and the open popover, again when who or what changed
function renderEars(force = false) {
  const friends = state.members.filter((m) => sameVoice(m) && m.id !== state.me),
    key = earKey(friends);
  if ($('mixer').open && (force || key !== ears.key)) {
    const strips = friends.map((m) => {
      const chans = earChannels(m, !$('mixer').classList.contains('cards')); // phones (#650): a row per friend, the quick popover's fader and Mute
      const head = el(
        'div',
        { className: 'strip-head ear-head' },
        paintAvatar(el('span', { className: 'avatar mini' }), m.name, state.pics.get(m.id)),
        styleName(el('span', { className: 'ear-name', textContent: m.name, title: m.name }), m.id, m.name)
      );
      const strip = el('div', { className: 'strip ear-strip', role: 'group', ariaLabel: m.name }, head, el('div', { className: 'ear-cols' }, ...chans.map((c) => c.node)));
      strip.style.setProperty('--strip-color', bandOf(m));
      return { strip, chans };
    });
    ears = { key, chans: strips.flatMap((x) => x.chans) };
    $('ears-list').replaceChildren(
      ...(strips.length ? strips.map((x) => x.strip) : [el('p', { className: 'hint', textContent: "Friends in your call show here: set how loud you hear each one's voice and instrument." })])
    );
  }
  if ($('ears-pop').open) showEarPop();
}
function openEars(id, from = null) {
  if (id === state.me || !state.members.find((m) => m.id === id)?.voice) return; // in any voice channel: set them before you join
  earPop = { id, key: null, chans: [] };
  showEarPop();
  if (!$('ears-pop').open) {
    $('ears-pop').showModal();
    requestAnimationFrame(drawEars);
  } // one meter loop
  drawPing();
  placeEars(from);
}
function showEarPop() {
  const m = state.members.find((x) => x.id === earPop.id);
  if (!m?.voice) return $('ears-pop').close(); // they left voice
  const key = earKey([m]);
  if (key === earPop.key) return;
  earPop.key = key;
  paintAvatar($('ears-avatar'), m.name, state.pics.get(m.id));
  $('ears-name').textContent = m.name;
  styleName($('ears-name'), m.id, m.name);
  $('ears-pop').style.setProperty('--strip-color', bandOf(m));
  earPop.chans = earChannels(m);
  $('ears-chans').replaceChildren(...earPop.chans.map((c) => c.node));
}
// computers: beside what was clicked (below it, else above, else over its middle), kept on screen; phones: the dialog's own place
function placeEars(from) {
  const d = $('ears-pop'),
    on = !!from && !phoneLayout.matches;
  d.classList.toggle('anchored', on);
  if (!on) {
    d.style.left = d.style.top = '';
    return;
  } // the last anchored place must not stick
  const r = from.getBoundingClientRect(),
    w = d.offsetWidth,
    h = d.offsetHeight,
    fit = (v, room) => Math.min(Math.max(8, v), room - 8);
  const top = r.bottom + 8 + h <= innerHeight - 8 ? r.bottom + 8 : r.top - 8 - h >= 8 ? r.top - 8 - h : r.top + r.height / 2 - h / 2;
  d.style.left = `${fit(r.left + r.width / 2 - w / 2, innerWidth - w)}px`;
  d.style.top = `${fit(top, innerHeight - h)}px`;
}
let earsAt = 0;
function drawEars(now) {
  if (!$('ears-pop').open) return;
  const dt = Math.min(100, now - earsAt);
  earsAt = now;
  earPop.chans.forEach((c) => drawMeter(c.meter, now, dt));
  requestAnimationFrame(drawEars);
}
$('ears-pop').addEventListener('close', () => {
  earPop = { id: null, key: null, chans: [] };
});
$('ears-profile').onclick = () => {
  const id = earPop.id;
  $('ears-pop').close();
  openPerson(id);
};

// iPhone: loudspeaker (on, the default) or earpiece. Replays friends' voices through the other path (see onRemoteStream).
state.speaker = localStorage.speaker !== 'off';
$('speaker-btn').hidden = !iphone;
function showSpeaker() {
  // ⋯ More's item: checked is the loudspeaker
  $('speaker-btn').setAttribute('aria-checked', state.speaker);
  $('speaker-btn')
    .querySelector('use')
    .setAttribute('href', state.speaker ? '#i-volume-2' : '#i-ear');
  $('speaker-btn').querySelector('small').textContent = state.speaker ? 'Sound from the speaker, not the earpiece.' : 'Earpiece: hold the phone to your ear.';
}
showSpeaker();
$('speaker-btn').onclick = () => {
  state.speaker = !state.speaker;
  localStorage.speaker = state.speaker ? 'on' : 'off';
  showSpeaker();
  [...state.media].forEach(([id, m]) => {
    if (!m.tile && !m.camera) {
      removeMedia(id);
      rtc.onRemoteStream(m.peerId, m.stream);
    }
  });
};
// ⋯ More (#658): Click for everyone and Clip that (desktop), the loudspeaker (iPhone); the web app on a computer has none.
// Their popovers open from ⋯, which closes the menu. ↑ ↓ move; Escape closes it (the popover's own).
$('more-btn').hidden = !desktop && !iphone;
const moreItems = () => [...$('call-more').querySelectorAll('button')].filter((b) => b.checkVisibility());
for (const [b, pop] of [
  ['together-btn', 'together-pop'],
  ['clipbuf-btn', 'clip-pop']
])
  $(b).onclick = () => $(pop).matches(':popover-open') || $(pop).showPopover({ source: $('more-btn') });
// as openMenu: opened by a key, its first item has the focus; by a pointer nothing is lit (the menu holds the focus, for ↑ ↓)
let moreByKey = false;
$('more-btn').addEventListener('click', (e) => (moreByKey = e.detail === 0));
$('call-more').tabIndex = -1;
$('call-more').addEventListener('toggle', (e) => e.newState === 'open' && (moreByKey ? moreItems()[0] : $('call-more'))?.focus());
$('call-more').onkeydown = (e) => {
  if (e.key !== 'ArrowDown' && e.key !== 'ArrowUp') return;
  e.preventDefault();
  const all = moreItems(),
    i = all.indexOf(document.activeElement);
  all[e.key === 'ArrowDown' ? (i + 1) % all.length : i < 1 ? all.length - 1 : i - 1]?.focus();
};
// Deafen pauses a riff and the soundboard here, not in applyMicState: Mute, push-to-talk or a take never pause one played while deafened
// (the tray's, the hotkey's and My ears' Deafen click this button)
$('deafen-btn').onclick = () => {
  state.deafened = !state.deafened;
  if (state.deafened) {
    riffNow?.pause();
    stopSounds();
  }
  applyMicState();
  stateCue(state.deafened ? 'deafen' : 'undeafen');
};

async function swapMic(change) {
  try {
    const mic = await change();
    clipSync?.(); // the clip buffer follows a swapped sent track now, not on its next tick
    if (mic && state.inVoice) {
      state.stopMicLevel?.();
      state.stopMicLevel = watchLevel(mic, state.me, rtc.micMeter());
    } // your speaking light
  } catch (err) {
    (mixWin ?? window).alert(`Could not update your inputs: ${err.message}`); // over the mixer when it has its own window
  }
}
// Audio quality (QUALITY in sdp.js): User settings' Voice and audio, one choice per device (uplinks differ); its hint also
// shows on the mixer's To call strip
const QUALITY_PICKS = ['us-quality'];
if (Object.hasOwn(QUALITY, localStorage.audioQuality ?? '')) rtc.quality = localStorage.audioQuality;
rtc.maxAll = localStorage.audioMaxAll === 'on';
setPressed($('us-max-all'), rtc.maxAll);
$('us-max-all').onclick = () => {
  rtc.setQuality(rtc.quality, !rtc.maxAll);
  setPressed($('us-max-all'), rtc.maxAll);
};
for (const id of QUALITY_PICKS) {
  $(id).replaceChildren(...Object.entries(QUALITY).map(([value, q]) => el('option', { value, textContent: q.label })));
  $(id).value = rtc.quality;
  $(id).onchange = (e) => {
    rtc.setQuality(e.target.value);
    QUALITY_PICKS.forEach((p) => {
      $(p).value = rtc.quality;
    });
    showUpload();
  };
}
// Voice buffer (rtc.bufferMode, #747): Lowest latency (the default) or Smoothest, saved per device
{
  const seg = uiSegments(
    { ariaLabel: 'Voice buffer' },
    [
      ['low', 'Lowest latency'],
      ['smooth', 'Smoothest']
    ],
    rtc.bufferMode()
  );
  seg.onchange = () => (localStorage.voiceBuffer = seg.value); // the 2 s latency poll applies it (rtc.holdFor)
  $('us-max-all')
    .closest('.us-row')
    .after(
      uiRow(
        'Voice buffer',
        'How long friends’ audio waits to smooth out a bumpy line',
        seg,
        'Lowest latency holds nothing extra: best with an interface and wired headphones. Smoothest holds at least 60 ms, so a busy line crackles less but you hear friends later.'
      )
    );
}
// "Audio to friends is losing packets" (struggling() in sdp.js): a hint only, never a switch by itself
const NEXT = { max: QUALITY.high.name, high: QUALITY.saver.name };
function showUpload() {
  const bad = NEXT[rtc.quality] && state.inVoice && [...rtc.peers.values()].some((p) => struggling(p.up ?? []));
  for (const id of ['quality-hint', 'us-quality-hint']) {
    $(id).hidden = !bad;
    if (bad) $(id).textContent = `Audio to friends is losing packets: try ${NEXT[rtc.quality]}.`;
  }
}

$('stereo').onchange = (e) => {
  if (!e.target.checked) {
    rtc.inputs.forEach((x) => delete x.music);
    saveInputs();
  } // a DAW strip's music mode turned off by hand
  swapMic(() => rtc.setStereo(e.target.checked)).then(renderMixer);
};

// ---------- remote media ----------
rtc.onRemoteStream = (peerId, stream) => {
  const existing = state.media.get(stream.id);
  const hasVideo = stream.getVideoTracks().length > 0;
  if (existing && (existing.camera || existing.el?.tagName === 'VIDEO' || !hasVideo)) return; // (iPhone audio has no element)
  if (existing) removeMedia(stream.id); // an audio-only stream gained video: show it as a tile
  // their guitar track (labelled before it was offered): played like a voice, but no speaking ring (that's their voice).
  // Older apps don't label it: they play it as another voice stream.
  const guitar = !hasVideo && rtc.remoteKinds.get(stream.id) === 'guitar';
  const meter = hasVideo ? null : new AnalyserNode(rtc.audio(), { fftSize: 512 }); // My ears' meter; the speaking light reads it too
  const level = () => (guitar ? undefined : watchLevel(stream, peerId, meter));

  if (hasVideo && rtc.remoteKinds.get(stream.id) === 'camera') {
    state.media.set(stream.id, { camera: true, stream, peerId }); // shown in their tile in the call grid
    return renderVoice();
  } else if (hasVideo) {
    addTile(stream.id, stream, `${nameOf(peerId)}'s screen`, peerId);
  } else if (iphone && state.speaker) {
    // iPhone/iPad: an <audio> element plays from the earpiece during a call (WebKit bug 230902); Web Audio plays
    // from the loudspeaker. So the Speaker button picks the path. Android has no choice: it uses the loudspeaker.
    const gain = new GainNode(rtc.audio());
    const src = rtc.actx.createMediaStreamSource(stream);
    src.connect(gain).connect(rtc.actx.destination);
    src.connect(meter);
    const stop = () => {
      src.disconnect();
      gain.disconnect();
    };
    state.media.set(stream.id, { gain, stop, stream, peerId, guitar, meter, stopLevel: level() });
  } else {
    const audio = el('audio', { autoplay: true, srcObject: stream });
    routeOutput(audio);
    $('audio-sink').append(audio);
    const src = rtc.actx.createMediaStreamSource(stream);
    src.connect(meter);
    state.media.set(stream.id, { el: audio, stream, peerId, guitar, meter, stop: () => src.disconnect(), stopLevel: level() });
  }
  applyVolume(state.media.get(stream.id));
  if (guitar) renderEars(); // their Instrument fader
};
rtc.onRemoteStreamEnded = (_peerId, stream) => removeMedia(stream.id);
rtc.onPeerState = () => renderVoice(); // Connecting… on their tile and the status line
rtc.onPeerClosed = (peerId) => {
  state.media.forEach((m, id) => {
    if (m.peerId === peerId) removeMedia(id);
  });
  showWatchers();
};

function addTile(key, stream, label, peerId, { local = false } = {}) {
  // muted: never play our own shared audio back to us; others: applyVolume
  const video = el('video', { autoplay: true, playsInline: true, srcObject: stream, muted: local, title: 'Click for full screen', onclick: () => fullScreen(video) });
  if (local) video.dataset.local = '1';
  else routeOutput(video);
  const cap = el('figcaption', { textContent: label });
  const tile = el('figure', { className: 'tile' }, video, cap);
  if (desktop || document.pictureInPictureEnabled) {
    const pop = el('button', { type: 'button', className: 'share-pop', onclick: () => popShare(tile, label, pop) });
    setIcon(pop, 'external-link', 'Pop out');
    tile.append(pop);
  }
  if (!local) {
    tile.append(shareSound(peerId));
    tile.append(watchCard(tile, peerId));
  } // in turn: the card puts Stop watching in the sound
  else cap.append(el('span', { className: 'watchers' }));
  $('stage').append(tile);
  $('stage').hidden = false;
  showCall();
  state.media.set(key, { el: video, tile, peerId });
  if (local) showWatchers();
  renderVoice(); // their LIVE
  return tile;
}

// Watch, like Discord's Go Live: the call is a mesh, so the sharer uploads the screen once per friend; a friend's share
// comes only while you watch it (rtc.js tune pauses their sender for you; its sound follows). Not watching: a card.
function watchCard(tile, peerId) {
  const watch = (on) => {
    tile.classList.toggle('unwatched', !on);
    rtc.sendSignal(peerId, { watch: on });
    const video = tile.querySelector('video');
    if (on) video.play().catch(() => {});
    else video.pause(); // an older sharer ignores {watch}: its sound mustn't play under the card
    if (tile.ownerDocument.activeElement === (on ? go : stop)) (on ? stop : go).focus(); // the focused one is hidden now
  };
  const go = el('button', { type: 'button', textContent: 'Watch', onclick: () => watch(true) });
  go.setAttribute('aria-label', 'Watch stream');
  const stop = el('button', { type: 'button', className: 'secondary', textContent: 'Stop watching', onclick: () => watch(false) });
  tile.querySelector('.share-sound').prepend(stop);
  watch(false);
  return el('div', { className: 'watch-card' }, el('p', { textContent: `${nameOf(peerId)} is sharing their screen` }), go);
}
// on your own share: who watches it (their {watch} signals; an older app never says, so it isn't listed)
function showWatchers() {
  const w = state.media.get('local-share')?.tile.querySelector('.watchers');
  if (!w) return;
  const names = [...rtc.peers.values()].filter((p) => p.watching).map((p) => nameOf(p.id));
  w.textContent = names.length ? ` · Watching: ${names.join(', ')}` : ' · Nobody watching';
}
rtc.onWatchers = showWatchers;

// Pop out (desktop): a share's tile in its own window (popOut in app.js, like the mixer's), one at a time, to watch it
// beside chat, the mixer or another app; its button again or the window's × puts it back. The web app: picture-in-picture.
let shareTile = null; // the tile in shareWin
function popShare(tile, label, btn) {
  const video = tile.querySelector('video');
  if (!desktop) return video.requestPictureInPicture().catch(() => {});
  const was = shareTile;
  dockShare();
  if (was === tile) return;
  set$shareWin(popOut(tile, 'share', label, dockShare));
  if (!shareWin) return;
  shareTile = tile;
  setIcon(btn, 'external-link', 'Put back in the call');
  video.play().catch(() => {}); // moved to another document: keep it playing
  $('stage').hidden = !$('stage').children.length;
  showCall();
}
function dockShare() {
  const t = shareTile,
    w = shareWin;
  shareTile = set$shareWin(null);
  if (!w) return;
  dock(t, w);
  $('stage').append(t);
  setIcon(t.querySelector('.share-pop'), 'external-link', 'Pop out');
  if (!t.classList.contains('unwatched'))
    t.querySelector('video')
      .play()
      .catch(() => {}); // Stop watching out there stays stopped
  $('stage').hidden = false;
  showCall();
}

// The volume and mute on a share's tile: only what you hear of that share, not their voice.
function shareSound(peerId) {
  const name = () => nameOf(peerId);
  const mute = el('button', { type: 'button', className: 'share-mute' });
  const volume = uiFader({
    kind: 'compact',
    label: 'Stream volume',
    oninput: (db) => {
      setPerson(name(), { shareVolume: fromDb(db), shareMuted: false });
      show();
    }
  });
  const show = () => {
    const p = person(name());
    volume.set(gainDb(p.shareVolume));
    setIcon(mute, p.shareMuted ? 'volume-x' : 'volume-2', p.shareMuted ? 'Unmute stream' : 'Mute stream');
    setPressed(mute, p.shareMuted);
  };
  mute.onclick = () => {
    setPerson(name(), { shareMuted: !person(name()).shareMuted });
    show();
  };
  show();
  return el('div', { className: 'share-sound' }, mute, volume.node);
}

function removeMedia(key) {
  const m = state.media.get(key);
  if (!m) return;
  m.stopLevel?.();
  m.stop?.();
  if (m.guitar) queueMicrotask(renderEars); // after the delete: their Instrument fader goes
  if (m.camera) {
    state.media.delete(key);
    return renderVoice();
  }
  if (!m.el) return state.media.delete(key);
  m.el.srcObject = null;
  if (m.tile && m.tile === shareTile) dockShare(); // its window closes with the share
  (m.tile ?? m.el).remove();
  state.media.delete(key);
  if (m.tile) renderVoice(); // their LIVE goes
  $('stage').hidden = !$('stage').children.length;
  showCall();
}

// ---------- screen share ----------
let selectedSource = null;

$('share-btn').onclick = async () => {
  if (rtc.share) return rtc.stopShare();
  selectedSource = null;
  $('share-start').disabled = true;
  $('share-error').textContent = '';
  $('sources').replaceChildren();
  $('share-dialog').showModal();
  if (!desktop) {
    $('share-start').disabled = false;
    return;
  } // Go live opens the browser's own picker
  try {
    const sources = await window.pingFloyd.listSources();
    if (!sources.length) {
      $('share-error').textContent = 'No screens or windows to share. If a system picker opened, choose a screen there. On macOS, allow Screen Recording for Ping Floyd in System Settings.';
    }
    $('sources').replaceChildren(
      ...sources.map((s) => {
        const b = el('button', { type: 'button', className: 'source' }, el('img', { src: s.thumb, alt: '' }), el('span', { textContent: s.name }));
        b.setAttribute('role', 'option');
        b.setAttribute('aria-selected', 'false');
        b.onclick = () => {
          selectedSource = { id: s.id, name: s.name };
          $('sources')
            .querySelectorAll('.source')
            .forEach((x) => x.setAttribute('aria-selected', x === b));
          $('share-start').disabled = false;
        };
        return b;
      })
    );
  } catch (e) {
    $('share-error').textContent = `Could not list screens: ${e.message}. On macOS, allow Screen Recording in System Settings.`;
  }
};

$('share-start').onclick = async () => {
  $('share-start').disabled = true; // a second click would start a second share that Stop never ends
  try {
    const stream = await rtc.startShare(selectedSource, {
      height: Number($('res').value) || null,
      fps: Number($('fps').value),
      motion: $('optimize').value === 'motion',
      sound: $('share-sound').checked
    });
    addTile('local-share', stream, 'Your screen', state.me, { local: true });
    setToggle($('share-btn'), true, ['screen-share', 'Stop sharing'], ['screen-share', 'Share screen']); // the icon stays the screen (live: the accent)
    $('share-dialog').close();
    // macOS refuses computer sound without permission and says nothing: it arrives ended (dropped in startShare) or ends at once
    if ($('share-sound').checked && desktop && MAC)
      setTimeout(() => {
        if (rtc.share?.stream === stream && !stream.getAudioTracks().some((t) => t.readyState === 'live')) {
          notice("macOS didn't let Ping Floyd record your computer's sound. Allow it in System Settings → Privacy & Security → Screen & System Audio Recording, then share again.");
        }
      }, 1000);
  } catch (e) {
    $('share-error').textContent = `Could not start sharing: ${e.message}`;
    $('share-start').disabled = false;
  }
};

rtc.onShareEnded = () => {
  removeMedia('local-share');
  setToggle($('share-btn'), false, ['screen-share', 'Stop sharing'], ['screen-share', 'Share screen']);
};

// ---------- camera ----------
// Computers pick a camera by device (a Mac also lists a nearby iPhone: Continuity Camera). Phones pick front or back,
// since they list several back lenses by name. The dialog's preview stream is the one sent, so the camera opens once.
const phoneCameras = !desktop && matchMedia('(pointer: coarse)').matches;
let cameraPrefs = storedJson('camera', {});
if (![480, 720, 1080].includes(cameraPrefs.height)) cameraPrefs.height = 720;
$('camera-res').value = cameraPrefs.height;
let preview = null; // the dialog's camera, until Turn on hands it to rtc
let previewTurn = 0; // only the newest open wins when the choice changes quickly

const stopPreview = () => {
  preview?.getTracks().forEach((t) => t.stop());
  preview = null;
  $('camera-preview').srcObject = null;
};
const isBack = (track) => track?.getSettings().facingMode === 'environment';
function cameraError(e) {
  if (e.name === 'NotAllowedError')
    return desktop && MAC
      ? 'Camera access is off. Allow Ping Floyd in System Settings → Privacy & Security → Camera.'
      : "Camera access was blocked. Allow the camera for this site in your browser's settings.";
  if (e.name === 'NotFoundError' || e.name === 'OverconstrainedError') return 'No camera found.';
  if (e.name === 'NotReadableError') return 'The camera is busy in another app, or turned off.';
  if (e.name === 'AbortError') return "The camera didn't start in time. Close other apps that use it, then pick it again.";
  return `Could not open the camera: ${e.message}`;
}
function cameraChoice() {
  const v = $('camera-device').value;
  const height = Number($('camera-res').value);
  if (phoneCameras) return { facing: v || cameraPrefs.facing || 'user', height };
  return { deviceId: v || cameraPrefs.deviceId || '', height };
}

async function fillCameras() {
  if (phoneCameras) {
    const facing = isBack(preview?.getVideoTracks()[0]) ? 'environment' : (cameraPrefs.facing ?? 'user');
    return $('camera-device').replaceChildren(new Option('Front', 'user', false, facing === 'user'), new Option('Back', 'environment', false, facing === 'environment'));
  }
  const current = preview?.getVideoTracks()[0]?.getSettings().deviceId;
  const cams = (await navigator.mediaDevices.enumerateDevices()).filter((d) => d.kind === 'videoinput');
  $('camera-device').replaceChildren(...cams.map((d, i) => new Option(d.label || `Camera ${i + 1}`, d.deviceId, false, d.deviceId === current)));
}

// One open at a time: opening a webcam again before the last open finished timed out ("Timeout starting video source",
// Logitech BRIO on Windows); queued opens that a newer choice replaced are skipped.
let cameraQueue = Promise.resolve();
function showPreview() {
  const turn = ++previewTurn;
  return (cameraQueue = cameraQueue.then(() => openPreview(turn)));
}
async function openPreview(turn) {
  if (turn !== previewTurn || !$('camera-dialog').open) return;
  stopPreview(); // phones can't open a second camera while one is open
  $('camera-preview').classList.add('starting'); // "Starting camera…" until its first frame (a BRIO takes seconds)
  $('camera-start').disabled = true;
  $('camera-error').textContent = '';
  try {
    const stream = await rtc.openCamera(cameraChoice());
    if (turn !== previewTurn || !$('camera-dialog').open) return stream.getTracks().forEach((t) => t.stop());
    preview = stream;
    $('camera-preview').srcObject = stream;
    $('camera-preview').classList.toggle('back', isBack(stream.getVideoTracks()[0]));
    $('camera-start').disabled = false;
    await fillCameras(); // device names show only once the camera is allowed
  } catch (e) {
    if (turn === previewTurn) {
      $('camera-error').textContent = cameraError(e);
      $('camera-preview').classList.remove('starting');
    }
  }
}

$('camera-btn').onclick = async () => {
  if (rtc.camera) return rtc.stopCamera();
  $('camera-device').replaceChildren();
  $('camera-dialog').showModal();
  await fillCameras();
  showPreview();
};
$('camera-preview').onplaying = () => $('camera-preview').classList.remove('starting');
$('camera-device').onchange = showPreview;
$('camera-res').onchange = showPreview;
$('camera-dialog').onclose = () => {
  previewTurn++;
  stopPreview();
};

$('camera-start').onclick = () => {
  if (!preview) return;
  const track = preview.getVideoTracks()[0];
  cameraPrefs = phoneCameras
    ? { facing: isBack(track) ? 'environment' : 'user', height: Number($('camera-res').value) }
    : { deviceId: track.getSettings().deviceId ?? '', height: Number($('camera-res').value) };
  localStorage.camera = JSON.stringify(cameraPrefs);
  const stream = rtc.startCamera(preview);
  preview = null; // rtc owns it now
  showLocalCamera(stream);
  setToggle($('camera-btn'), true, ['video', 'Stop camera'], ['video', 'Camera']);
  $('camera-dialog').close();
};

function showLocalCamera(stream) {
  state.media.set('local-camera', { camera: true, local: true, stream, peerId: state.me }); // your own tile shows it
  state.canFlip = phoneCameras;
  if (!phoneCameras)
    navigator.mediaDevices.enumerateDevices().then((ds) => {
      state.canFlip = ds.filter((d) => d.kind === 'videoinput').length > 1;
      renderVoice();
    });
  renderVoice();
}

// Phones: front <-> back. Computers: the next camera in the list.
async function flipCamera(btn) {
  const height = cameraPrefs.height;
  const track = rtc.camera?.stream.getVideoTracks()[0];
  const now = phoneCameras ? { facing: isBack(track) ? 'environment' : 'user', height } : { deviceId: track?.getSettings().deviceId, height };
  let next;
  if (phoneCameras) next = { facing: now.facing === 'user' ? 'environment' : 'user', height };
  else {
    const cams = (await navigator.mediaDevices.enumerateDevices()).filter((d) => d.kind === 'videoinput');
    const i = cams.findIndex((d) => d.deviceId === now.deviceId);
    next = { deviceId: cams[(i + 1) % cams.length]?.deviceId ?? '', height };
  }
  btn.disabled = true;
  try {
    const stream = await rtc.switchCamera(next, now);
    if (stream) {
      cameraPrefs = { ...next };
      localStorage.camera = JSON.stringify(cameraPrefs);
    }
  } catch (e) {
    alert(cameraError(e));
  } finally {
    btn.disabled = false;
  }
  const own = voiceTiles.get(state.me);
  if (own) own.video.srcObject = null; // same stream, new track: renderVoice sets it again so every browser picks it up
  renderVoice();
}

rtc.onCameraEnded = () => {
  removeMedia('local-camera');
  setToggle($('camera-btn'), false, ['video', 'Stop camera'], ['video', 'Camera']);
};

// every 2 s from joinVoice until the first tick after Leave, which clears a stale hint and stops
let latencyTimer = 0;
async function pollLatency() {
  if (!state.inVoice) {
    clearInterval(latencyTimer);
    latencyTimer = 0;
    showUpload();
    state.latencyLog.clear();
    return state.latency.clear();
  } // a stale hint clears
  for (const [id, peer] of rtc.peers) {
    const ms = await rtc.latency(peer).catch(() => null);
    if (ms == null) continue;
    state.latency.set(id, ms);
    const log = state.latencyLog.get(id) ?? [];
    log.push({ t: Date.now(), ms });
    while (Date.now() - log[0].t > LOG_MS) log.shift();
    state.latencyLog.set(id, log);
  }
  for (const map of [state.latency, state.latencyLog]) for (const id of map.keys()) if (!rtc.peers.has(id)) map.delete(id);
  showUpload();
  renderVoice();
  drawPing();
}
// their delay over the last 60 s in the popover (#747), so a spike lines up with what was happening; its tooltip the parts
function drawPing() {
  const log = (state.latencyLog.get(earPop.id) ?? []).filter((s) => Date.now() - s.t <= 60000);
  $('ears-ping').hidden = !$('ears-pop').open || log.length < 2;
  if ($('ears-ping').hidden) return;
  const now = Date.now(),
    all = log.map((s) => s.ms),
    top = Math.max(50, ...all); // a 50 ms floor keeps small wobbles small
  $('ears-ping-line').setAttribute('points', log.map((s) => `${(120 - (now - s.t) / 500).toFixed(1)},${(19 - (s.ms / top) * 18).toFixed(1)}`).join(' '));
  $('ears-ping').querySelector('svg').ariaLabel = `Last 60 s: low ${Math.min(...all)}, high ${Math.max(...all)} ms`;
  $('ears-ping-ms').textContent = `${all.at(-1)} ms`;
  $('ears-ping-ms').title = voiceRows.get(earPop.id)?.latency.title ?? '';
}

function set$ears(v) {
  return (ears = v);
}
// S4's global bridge: the e2e scripts' page.evaluate and theme.js (a classic script) reach these as globals (shrink it)
Object.entries({
  setView: { get: () => setView },
  openEars: { get: () => openEars },
  ears: { get: () => ears, set: (v) => (ears = v) },
  person: { get: () => person },
  swapMic: { get: () => swapMic },
  preview: { get: () => preview, set: (v) => (preview = v) },
  joinVoice: { get: () => joinVoice },
  people: { get: () => people, set: (v) => (people = v) },
  renderVoice: { get: () => renderVoice },
  voiceTiles: { get: () => voiceTiles },
  voiceRows: { get: () => voiceRows },
  clipBadge: { get: () => clipBadge },
  jamVoiceSong: { get: () => jamVoiceSong },
  wakeLock: { get: () => wakeLock, set: (v) => (wakeLock = v) },
  showUpload: { get: () => showUpload },
  watchLevel: { get: () => watchLevel },
  earPop: { get: () => earPop, set: (v) => (earPop = v) },
  setPerson: { get: () => setPerson },
  showCall: { get: () => showCall },
  watched: { get: () => watched },
  flipCamera: { get: () => flipCamera }
}).forEach(([k, d]) => Object.hasOwn(globalThis, k) || Object.defineProperty(globalThis, k, { ...d, configurable: true }));
export {
  renderVoiceChannels,
  paintMe,
  joinVoice,
  voiceThere,
  sameVoice,
  renderVoice,
  applyVolume,
  swapMic,
  renderEars,
  ears,
  set$ears,
  setView,
  voiceTitle,
  voiceTap,
  person,
  voiceTiles,
  setPerson,
  openEars,
  fullScreen,
  voiceRows,
  people,
  jamVoiceSong,
  voiceMembers,
  leaveJamVoice,
  voiceLis
};
