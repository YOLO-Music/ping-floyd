// ---------- jam room: a shared, stripped-down DAW timeline per song (rules.js jamChange). Anyone adds tracks, imports
// files and records takes; everyone in the room sees each change live. Metadata goes over the socket (welcome.jams,
// {t:'jams'}, {t:'jamSong'}, {t:'jamTicket'}, the roster's `rec`: the record lock), audio over HTTP (an upload ticket,
// then POST …/jam/<ticket>; GET …/jam/blob/<id>?key=<welcome.jamKey>).
// Two players: pf-host (desktop, while a Guitar strip has the interface open: rtc.nativeUsers) plays the timeline on its
// track bus, so you hear it on your interface and the call carries it like the backing track (listen-along), and it
// records takes from the strip's rack; otherwise Web Audio plays it (the web app, or no Guitar strip). The open song holds
// the mix (rtc.hold('jam')) when you have a Guitar strip, so the interface opens without voice or the mixer.
// Positions are 48 kHz samples, as in pf-host. main.js keeps the files (jamFile: by blob or take id, never a path).
import './soundboard.js';
import './jam-pass.js';
import './smf.js';
import { rtc } from './rtc.js';
import { BLUETOOTH } from './native-pick.js';
import { jamAlertOf } from './alerts.js';
import { desktop, urlFor, state, $, roomId, el, iconOf, send, jamWin, openDrawer, set$jamWin, popOut, dock, nameOf, online } from './app.js';
import { micLabel, nativeState } from './native-strip.js';
import { nativeMeters } from './mixer.js';
import { notice, ask, amAdmin } from './admin.js';
import { unread, isMuted, paintSongChat, resetSongChat, songChatEscape, away, toast, forgetSongChat, songOpened, songChatOld, songChannel, myName, BELLS, levelOf, setLevel } from './chat.js';
import { uiCard, uiRow, uiSegments, uiSlider, uiPicker } from './ui.js';
import { audioOf } from './riff.js';
import { phoneLayout, paintAvatar } from './people.js';
import { jamVoiceSong, voiceMembers, leaveJamVoice, joinVoice } from './voice.js';
import { filesOf, bounceDue, setInput, punchEnds, pfOffset, fileRate, passesOf, takePlace, renderNotes, tickSamples, dropStart } from './jam-pass.js';
import { SMF_MAX, parseMid } from './smf.js';
import { renderSong, commitNudge, editFlush, set$editFlush, editPop, markPop, eqPop, rackPop, watchView, paintSel, editDone, inputItems, inMeter, headW, recOn } from './jam-timeline.js';
import {
  armedStrips,
  routeOf,
  engHas,
  eng,
  engineSync,
  engError,
  browserPlay,
  nowPos,
  stopPlayback,
  resetChains,
  paintTransport,
  dryOut,
  togglePlay,
  paintLoop,
  applyEngineMix,
  applyMix,
  syncTempo,
  syncLoop,
  seek,
  decodeJam,
  takeEnded,
  browserStop,
  engPlaying,
  engState,
  offsetMs
} from './jam-play.js';
import { together, followSong } from './together.js';
import { clipMade } from './clip.js';
import { menu, openMenu } from './menu.js';
import { notePop, notesArrived, pinsEscape } from './jam-notes.js';
const RATE = 48000;
const { TRACKS, CLIPS, LANES } = rules.JAM; // a song's tracks (pf-host's) and takes, a take folder's takes
const { NOTES, SONG_NOTES, PPQ } = rules.JAM; // a MIDI region's and a song's notes, ticks a beat
const SOUNDS = rules.JAM.SOUNDS; // pf-host's built-in instruments
const soundName = (s) => (s.kind === 'plugin' ? s.name : s.kind[0].toUpperCase() + s.kind.slice(1));
const JAM_FILE_MAX = rules.JAM.FILE_MAX;
const JAM_FULL = `The take reached the room's ${JAM_FILE_MAX / 2 ** 20} MB a file: it stopped there (a linked Google Drive allows far more).`;
const JAM_UNPLUGGED = 'Your interface stopped while you recorded (unplugged?): the take so far is kept.'; // pf-host's closed (jam-play.js gotJamEngine)
const JAM_MEMBER_MAX = rules.JAM.MEMBER_MAX; // per name; clip.js checks a clip song against it
// an import with a Drive (importFile decodes it whole): WAV/FLAC/AIFF up to 500 MB (~0.7 GB of float32 for a WAV 24,
// plus its bytes twice), MP3/Ogg (~10× smaller than their audio) up to 100 MB
const IMPORT_MAX = 500 * 2 ** 20,
  IMPORT_MAX_LOSSY = 100 * 2 ** 20;
const JAM_EXTS = rules.JAM.EXTS;
const HEAD_W = 248; // the track heads column (computers), as in style.css
const INS_W = 112; // Mix: the heads' insert column (#693), as style.css .jam.racks
// typed loosely (any): its fields fill in as a song opens, and other files read them (S6: TypeScript can't see those)
/** @type {any} */
const jam = {
  list: [],
  key: null,
  openId: null,
  song: null,
  ctx: null,
  master: null,
  clickGain: null,
  clicks: null,
  chains: new Map(),
  buffers: new Map(), // blob id -> Promise<AudioBuffer>, decoded once
  console: false, // Mix: the console view (#693), the tracks as channel strips side by side
  racks: {}, // desktop, mix mode (#479): pf-host's last jam.load's mix tracks' racks, by main's key jam-<song>-<track id>
  peaks: new Map(), // blob id -> loudest sample per 5 ms (the waveform)
  downloads: new Map(), // desktop: blob id -> Promise (the file is in the disk cache)
  known: new Map(), // song id -> its files and dry copies as last seen (a deleted song's leave the cache)
  pending: [],
  uploading: new Set(),
  landing: 0, // landTakes calls running
  said: '', // the line they say again once all are done (JAM_FULL, JAM_UNPLUGGED)
  queued: new Set(), // takes not uploaded yet (main's jamFile pending); takes uploading now; a multi-strip take's waiting their turn
  nudge: null, // a clip moved by the arrow keys: { c, t, from, timer }, sent once the keys rest
  fetches: 0, // downloads from the room server (tests: a reopened song comes from the local cache)
  pps: phoneLayout.matches ? 24 : 40,
  pos: 0,
  playing: null,
  starting: null, // a Web Audio play waiting on its context (jam-play.js browserPlay)
  want: null, // 'play' | 'stop': the last press while pf-host plays the song, until pf-host's state agrees (jam-play.js, #679)
  press: null, // that Play's own token: its command chain sends jam.play only while it's still the last press
  timer: 0,
  click: localStorage.jamClick === 'on',
  countIn: Number(localStorage.jamCountIn ?? 1),
  clickLevel: Number(localStorage.jamClickLevel ?? 0.5), // Song settings > Me (#629)
  snap: true,
  solo: new Set(),
  routes: new Map(), // each track's Input (strip -> track id; strips are their rtc.inputs objects: Low latency on/off edits one in place). Local, per open song
  armed: new Set(), // the tracks whose R is on (jam-pass.js setInput: only with an Input); none: Record takes the first strip onto a new track
  addArm: null, // + Track's input: armed on the track it makes (gotJamSong)
  loop: { on: false, from: 1, to: 5 },
  punch: { on: false, from: 4, to: 8 }, // auto punch: in and out in beats from 0 (yours, like the loop)
  eng: null, // pf-host's player: { key (the clips it has), pos, playing, recording, at (when pos was true) }
  queue: Promise.resolve(), // pf-host commands, one at a time
  rec: null, // { state: 'locking' | 'recording' | 'stopping', song, strips, tracks (each strip's track, or undefined: a new one), take, takes: [{ key, take }] }
  reqs: new Map(),
  nextReq: 1,
  rows: new Map(),
  sel: new Set(), // selected regions (clip ids): yours only (S splits them, Delete deletes them)
  folds: new Set(), // loop takes whose take folder is open (clip ids): yours only
  undo: [],
  redo: [], // your own edits in the open song (jam-timeline.js doEdit, jam-pass.js editStep)
  editWait: false,
  remap: null, // an edit sent, its answer not back yet; a part a split brings back, found by place (editDone)
  due: new Map(),
  bounceTimer: 0,
  bouncing: false,
  lastBounce: 0,
  renders: new Map(), // bounces: `${song} ${clip}` -> { song, clip, v } waiting; pf-host renders by id
  bounceState: new Map(), // `${song} ${track}` -> 'busy' (rendering or uploading), or why its last bounce failed
  staleBy: new Map(), // open song: clip id -> the name of whose change left it stale (their app bounces it)
  dryHere: new Set() // Mix: the open song's dry takes (rules.js dry.key) that are on this computer (findDry)
};
const ncall = (cmd, args) => window.pingFloyd.native.call(cmd, args);
const jamFile = (cmd, args) => window.pingFloyd.jamFile(cmd, args);
const engineOn = () => desktop && rtc.nativeOk && rtc.nativeUsers > 0; // a Guitar strip has the interface open
const beat = () => (RATE * 60) / (jam.song?.bpm ?? 120); // samples
const bar = () => beat() * (jam.song?.beats ?? 4);
const clips = () => jam.song?.tracks.flatMap((t) => t.clips) ?? [];
// every file the open song plays, once each (a take folder's retakes have their own: filesOf)
const songFiles = () => [
  ...new Map(
    clips()
      .flatMap(filesOf)
      .map((f) => [f.blob, f])
  ).values()
];
const songEnd = () => Math.max(0, ...clips().map((c) => c.start + c.length));
const barOf = (pos) => Math.floor(pos / bar()) + 1;
const loopRange = () => ({ start: Math.round((jam.loop.from - 1) * bar()), end: Math.round((jam.loop.to - 1) * bar()) });
const punchRange = () => ({ start: Math.round(jam.punch.from * beat()), end: Math.round(jam.punch.to * beat()) });
const httpBase = () => urlFor(state.address).replace(/^ws/, 'http'); // wss://…/room/x -> https://…/room/x; ws://ip:7777 -> http://ip:7777
const JAM_INFO = /…$|^(Saved “|Saved \d|Shared bar|Ready:|Bars |Importing |Exporting )|moved to place/; // progress and done: said in grey
const jamStatus = (text) => {
  $('jam-status').textContent = text;
  $('jam-status').classList.toggle('info', JAM_INFO.test(text));
};
// The record locks (rules.js jamChange): the roster's rec is the song a member records in, recTracks the tracks their
// take lands on (none: an older app, whose lock holds the whole song). Their tracks' takes, the song's tempo and meter
// and its deletion wait for the take; the rest stays open.
const recorders = () => state.members.filter((m) => m.rec);
const myLock = () => recorders().find((m) => m.id === state.me);
const othersIn = () => recorders().filter((m) => m.id !== state.me && m.rec === jam.openId); // others recording in the open song
const lockedOut = () => othersIn().some((m) => !m.recTracks); // an older app's lock: nothing in the song changes
const songBusy = () => othersIn().length > 0; // the tempo, meter and Delete song wait
const heldBy = (id) => othersIn().find((m) => !m.recTracks || m.recTracks.includes(id)); // who has this track locked
const canEdit = () => desktop && !lockedOut() && !songShut();
// Song settings' "who records and edits" (#629): its maker and admins only, and I'm neither (the room refuses the rest too)
const songShut = () => jam.song?.who === 'owner' && !mine(jam.song);
// someone else records on a track your next take lands on (or the whole song)
const recBlock = () => othersIn().find((m) => !m.recTracks || armedStrips().some((i) => m.recTracks.includes(routeOf(i))));
const px = (samples) => (samples / RATE) * jam.pps;
// Jam / Mix (#478, design #474): your own view of a song, kept on this computer and never sent (jamMix:<room>:<song>).
// Jam is the song as everyone hears it. Mix: [the clips you flipped to Dry], each playing its dry take (rules.js dry.key,
// #512: kept on its recorder's computer) for you alone (jam-play.js heard). Record goes back to Jam.
const mixKey = () => `jamMix:${roomId(state.address)}:${jam.openId}`;
function mixFlips() {
  try {
    const v = JSON.parse(localStorage[mixKey()] ?? 'null');
    return Array.isArray(v) ? v : null;
  } catch {
    return null;
  }
}
function setMix(flips) {
  if (flips) localStorage[mixKey()] = JSON.stringify(flips);
  else localStorage.removeItem(mixKey());
  renderSong();
  if (engHas()) eng(engineSync).catch(engError);
  else if (jam.playing) browserPlay(nowPos());
}
$('jam-mode-jam').onclick = () => mixFlips() && setMix(null);
$('jam-mode-mix').onclick = () => mixFlips() || setMix([]);
$('jam-console').onclick = () => {
  jam.console = !jam.console;
  renderSong();
};
// X toggles Jam / Mix (Logic's mixer key), outside text fields; the web app has no Mix (pf-host plays it)
$('jam-dialog').addEventListener('keydown', (e) => {
  if (e.key.toLowerCase() !== 'x' || e.ctrlKey || e.metaKey || e.altKey || e.repeat || e.target.closest('input, select, textarea, [contenteditable], #fx-dialog, .jam-rack-pop')) return; // not while picking an effect
  if (!jam.song || $('jam-mode-mix').disabled) return;
  e.preventDefault();
  (mixFlips() ? $('jam-mode-jam') : $('jam-mode-mix')).click();
});
if (!desktop) {
  $('jam-view').title = 'Mix needs the desktop app: it plays each track through its own effects';
  $('jam-mode-mix').disabled = true;
}
// a clip (or a take in its folder) of mine whose dry take is on this computer
const hasDry = (c) => [c, ...(c.lanes ?? [])].some((x) => jam.dryHere.has(x.dry?.key));
async function findDry() {
  const keys = [
    ...new Set(
      clips()
        .flatMap((c) => [c, ...(c.lanes ?? [])])
        .filter((x) => owns(x) && x.dry?.key)
        .map((x) => x.dry.key)
    )
  ];
  const here = keys.length ? await jamFile('dry', { keys }).catch(() => []) : []; // main's 'dry' (#512)
  if (String(here) === String([...jam.dryHere])) return;
  jam.dryHere = new Set(here);
  renderSong();
}
// the window the song is shown in (focus, frames, sizes, observers): the main one, or its own (⧉, popOut)
const jview = () => $('jam-dialog').ownerDocument.defaultView;

// ---------- the list (sidebar; phones: in the drawer), with a dot on songs changed since you last opened them
const jamSeenKey = () => `jamSeen:${roomId(state.address)}`;
function seenAll() {
  try {
    return JSON.parse(localStorage[jamSeenKey()] ?? '{}');
  } catch {
    return {};
  }
}
function markSeen(song) {
  const all = seenAll();
  if ((all[song.id] ?? 0) >= song.changed) return;
  for (const id of Object.keys(all)) if (!jam.list.some((s) => s.id === id)) delete all[id];
  all[song.id] = song.changed;
  localStorage[jamSeenKey()] = JSON.stringify(all);
  renderJams();
}
function gotJams(list, key) {
  jam.list = list;
  if (key !== undefined) jam.key = key;
  renderJams();
  if (jamVoiceSong(state.voice) === null) {
    $('leave-btn').click();
    notice('The song was deleted, so you left its jam voice.');
  } // the room has us out of voice too
  followSong?.(); // its jam voice's click follows a tempo change (together.js, loaded later)
}
function renderJams() {
  const seen = seenAll(),
    recs = recorders();
  $('jams').replaceChildren(
    ...jam.list.map((s) => {
      const b = el(
        'button',
        { type: 'button', className: 'channel jam-song', title: `${s.bpm} BPM · ${s.trackCount} track${s.trackCount === 1 ? '' : 's'} · by ${s.by}` },
        el('span', { className: 'jam-song-name', textContent: `♫ ${s.name}` })
      );
      const here = recs.filter((m) => m.rec === s.id).map((m) => (m.id === state.me ? 'You' : m.name));
      if (here.length) b.append(el('span', { className: 'jam-rec-dot', textContent: 'REC', title: `${here.join(' and ')} ${here.length > 1 || here[0] === 'You' ? 'are' : 'is'} recording` }));
      // its chat (chat.js song chat): a dot, and @mentions counted like a channel's; the list is rebuilt per mention, not per message (paintUnread)
      const u = !isMuted(`jam:${s.id}`) && unread.get(`jam:${s.id}`); // a muted one never looks unread (#744)
      if (u) b.append(el('span', { className: 'jam-chat-dot', title: 'New messages in its chat' }));
      if (u?.mentions) b.append(el('span', { className: 'badge', textContent: u.mentions, title: `${u.mentions} mentioning you` }));
      b.append(
        el('span', { className: 'jam-count', textContent: String(s.trackCount) }),
        el('span', { className: 'jam-count-long', textContent: `${s.trackCount} track${s.trackCount === 1 ? '' : 's'}` })
      );
      b.dataset.id = s.id;
      b.classList.toggle('unread', (seen[s.id] ?? 0) < s.changed);
      b.setAttribute('aria-current', s.id === jam.openId);
      b.onclick = () => openSong(s.id);
      return el('li', {}, b, ...jamVoiceItem(s));
    })
  );
  paintJamVoice();
  paintSongChat();
  if (!jam.list.length) {
    // a muted row; desktop: a ghost New song (the heading's + is easy to miss)
    const li = el('li', { className: 'jam-empty' }, 'No songs yet.');
    if (desktop) li.append(el('button', { type: 'button', className: 'btn-ghost jam-new', title: 'Start a new song', onclick: () => $('add-jam').click() }, iconOf('plus'), 'New song'));
    $('jams').append(li);
  }
}
$('add-jam').onclick = () => send({ t: 'jam', do: 'new', name: 'New song', bpm: 120 });
// A song's jam voice (voice.js jamVoiceSong) under it in the list while anyone is in it: who (ours: the call's own rows)
function jamVoiceItem(s) {
  const jv = `jam:${s.id}`,
    who = state.members.filter((m) => m.voice === jv);
  if (!who.length && state.voice !== jv) return [];
  const b = el(
    'button',
    { type: 'button', className: 'channel voice-channel jam-voice-item', title: `${s.name}'s jam voice: open the song`, onclick: () => openSong(s.id) },
    iconOf('volume-2'),
    'Jam voice'
  );
  b.classList.toggle('mine', state.voice === jv);
  return [
    b,
    state.voice === jv
      ? voiceMembers
      : el('ul', { className: 'voice-members' }, ...who.map((m) => el('li', {}, paintAvatar(el('span', { className: 'avatar mini' }), m.name, state.pics.get(m.id)), m.name)))
  ];
}
// The song header's Join / Leave jam voice, with how many are in it
function paintJamVoice() {
  if (!jam.openId) return;
  const jv = `jam:${jam.openId}`,
    n = state.members.filter((m) => m.voice === jv).length,
    mine = state.voice === jv;
  $('jam-voice').setAttribute('aria-pressed', mine);
  $('jam-voice-text').textContent = mine ? 'Leave jam voice' : `Join jam voice${n ? ` · ${n} here` : ''}`;
  $('jam-voice').title = mine
    ? 'Back to the voice channel you came from'
    : "A voice channel inside this song: Play is everyone's, a latecomer joins the song where it is, and friends hear your takes live";
}
$('jam-voice').onclick = () => (state.voice === `jam:${jam.openId}` ? leaveJamVoice() : joinVoice(`jam:${jam.openId}`));

// ---------- the song view (a dialog filling the window)
function openSong(id, song = null) {
  if (jam.rec && id !== jam.openId) {
    jamStatus('Stop recording first.');
    if (jamWin) window.pingFloyd.focusPop('pf-jam');
    return;
  } // the sidebar stays live beside the song's own window
  // a nudge, Gain… or a menu left open (the song in its own window) lands on the song it was made in, never the next
  if (jam.openId !== id) {
    commitNudge();
    editFlush?.();
    set$editFlush(null);
    for (const p of [menu, editPop, markPop, eqPop, rackPop, notePop]) p?.hidePopover?.(); // menu: null until first used (menu.js)
    stopPlayback();
    resetChains();
    jam.solo.clear();
    jam.sel.clear();
    jam.folds.clear();
    jam.undo = [];
    jam.redo = [];
    jam.editWait = false;
    jam.remap = null;
    jam.routes.clear();
    jam.armed.clear();
    jam.pos = 0;
    jam.goBar = 0;
    jam.rows.clear();
    jam.downloads.clear();
    jam.staleBy.clear();
    $('jam-rows').replaceChildren();
    resetSongChat();
  }
  // decoded audio is ~23 MB a stereo minute: keep only the open song's (every song's could run a phone tab out of memory)
  if (jam.decodedFor !== id) {
    jam.buffers.clear();
    jam.decodedFor = id;
  }
  jam.openId = id;
  if (song) songCycle(song, jam.song);
  jam.song = song;
  openDrawer(false); // phones: the list was in the drawer
  if (!$('jam-dialog').open) {
    $('jam-dialog').showModal();
    $('jam-play').focus(); // not the name: it would stop updating
    if (desktop && rtc.nativeOk && rtc.inputs.some((i) => i.type === 'guitar')) {
      rtc.audio().resume(); // inside the tap
      rtc.hold('jam').then(paintTransport, (e) => jamStatus(`Your interface didn't open: ${e.message}`));
    }
  } else if (jamWin) window.pingFloyd.focusPop('pf-jam'); // in its own window: to the front
  jamStatus('');
  jam.seenFor = null; // renderSong takes the regions it opens with as seen (no landing motion)
  if (song) {
    markSeen(song);
    renderSong();
  } else {
    $('jam-name').value = jam.list.find((s) => s.id === id)?.name ?? '';
    send({ t: 'jam', do: 'open', song: id });
  }
  paintTransport();
  renderJams();
  checkPending();
}
function closeSong() {
  if (jam.rec)
    return ask('Stop recording? The take so far is kept.', 'Stop', () => {
      stopRecording();
      $('jam-dialog').close();
    });
  $('jam-dialog').close();
}
$('jam-close').onclick = closeSong;
// Desktop: ⧉ moves the song into its own window (a button each time); closing that window closes the song, as × does
$('jam-popout').onclick = () => {
  const d = $('jam-dialog');
  d.close(); // a modal dialog leaves the top layer when it moves: modal again over there (the close event then finds it open: the song stays)
  set$jamWin(
    popOut(d, 'jam', 'Jam room', () => {
      dockJam();
      d.close();
    })
  );
  d.showModal(); // back here if no window opened
  jamWin?.document.addEventListener('visibilitychange', nativeMeters);
  watchView();
  $('jam-play').focus();
};
function dockJam() {
  const j = $('jam-dialog'),
    w = jamWin;
  set$jamWin(null);
  dock(j, w);
  if (w) watchView();
} // $ finds the node in jamWin: look it up first
$('jam-dialog').addEventListener('cancel', (e) => {
  e.preventDefault();
  if (songChatEscape() || pinsEscape()) return;
  if (!jam.sel.size) return closeSong();
  jam.sel.clear();
  paintSel();
}); // Escape: deselect, then close
$('jam-dialog').addEventListener('close', () => {
  if ($('jam-dialog').open) return; // the close event comes later: the song was opened again meanwhile (or popped out)
  dockJam(); // its own window closes with it
  jam.raf = 0; // a frame asked of a closed window never comes
  if (jam.rec) stopRecording(); // closed by someone else (song deleted): the take ends, and its mute with it
  stopPlayback();
  // its mix tracks' racks (#479) stop running: pf-host's song is unloaded, and loaded again when it opens
  if (Object.keys(jam.racks).length) eng(() => ncall('jam.load', { tracks: [] }).then(() => (jam.eng = null))).catch(() => {});
  jam.racks = {};
  if (rtc.trackDry) {
    jam.eng.key = null; // its dry takes stay in pf-host, unheard: loaded again (out of the call first) on the next Play
    dryOut(false); // the track bus's Send back for a backing track
  }
  rtc.release('jam'); // the interface closes unless voice or the mixer still holds the mix
  if (!together.click && !jam.rec) jam.ctx?.suspend(); // its output stops: Play and the click resume it
  const id = jam.openId;
  jam.openId = jam.song = null;
  jam.buffers.clear();
  jam.decodedFor = null; // the song's decoded audio (~23 MB a stereo minute): decoded again when opened
  renderJams();
  $('jams')
    .querySelector(`[data-id="${CSS.escape(id ?? '')}"]`)
    ?.focus(); // back where the song was opened
});
// Space plays and stops (outside text fields)
$('jam-dialog').addEventListener('keydown', (e) => {
  if (e.key !== ' ' || e.target.closest('input, select, textarea, button, [role="button"]')) return;
  e.preventDefault();
  togglePlay();
});
// ---------- Song settings (#629): the song's ⚙ in its header, in the settings pages' rows. Song (everyone's, saved in the
// song; the room makes its changes wait for a take, as the tempo's): name, tempo, meter, key (shown only), count-in, the
// default cycle, who records and edits; and your notifications for its chat. Me (this device's): the click and its
// volume. Then Delete song. The header's and the transport ⚙'s controls stay as shortcuts to the same values.
const SONG_KEYS = ['C', 'C♯', 'D', 'E♭', 'E', 'F', 'F♯', 'G', 'A♭', 'A', 'B♭', 'B'];
function songSettings() {
  const s = jam.song,
    pop = $('jam-song-pop');
  if (!s) return;
  const ro = !canEdit(),
    edit = (change) => send({ t: 'jam', do: 'edit', song: s.id, ...change });
  const field = (props, on) => {
    const i = el('input', { readOnly: ro, autocomplete: 'off', ...props });
    i.onchange = () => on(i);
    return i;
  };
  const name = field({ value: s.name, maxLength: 40, ariaLabel: 'Song name' }, (i) => edit({ name: i.value }));
  const bpm = field({ type: 'number', min: 30, max: 300, step: 1, value: s.bpm, ariaLabel: 'Tempo in BPM' }, (i) => edit({ bpm: Number(i.value) }));
  const beats = field({ type: 'number', min: 1, max: 12, step: 1, value: s.beats, ariaLabel: 'Beats per bar' }, (i) => edit({ beats: Number(i.value) }));
  const key = uiPicker(
    { ariaLabel: 'Key', disabled: ro },
    [{ value: '', label: 'No key', icon: 'music' }, ...SONG_KEYS.flatMap((k) => ['major', 'minor'].map((m) => ({ value: `${k} ${m}`, label: `${k} ${m}`, group: m === 'major' ? 'Major' : 'Minor' })))],
    s.key ?? ''
  );
  key.onchange = () => edit({ key: key.value });
  const count = uiSegments(
    { ariaLabel: 'Count-in' },
    [
      ['0', 'Off'],
      ['1', '1 bar'],
      ['2', '2 bars']
    ],
    String(jam.countIn)
  );
  count.onchange = () => {
    $('jam-countin').value = count.value;
    $('jam-countin').onchange(); // yours at once, the song's when the room takes it
  };
  const from = field({ type: 'number', min: 1, max: 999, step: 1, value: s.loop?.from ?? '', placeholder: '1', ariaLabel: 'Cycle from bar' }, () => cycle()),
    to = field({ type: 'number', min: 1, max: 999, step: 1, value: s.loop?.to ?? '', placeholder: '4', ariaLabel: 'Cycle through bar' }, () => cycle());
  const cycle = () => (from.value && to.value ? edit({ loop: { from: Number(from.value), to: Number(to.value) } }) : !from.value && !to.value && edit({ loop: null }));
  const who = uiSegments(
    { ariaLabel: 'Who records and edits' },
    [
      ['all', 'Everyone'],
      ['owner', `${s.by} and admins`]
    ],
    s.who ?? 'all'
  );
  who.onchange = () => edit({ who: who.value });
  if (!mine(s)) who.querySelectorAll('input').forEach((r) => (r.disabled = true));
  const c = `jam:${s.id}`,
    bell = uiSegments(
      { ariaLabel: 'Notifications for this song' },
      Object.entries(BELLS).map(([v, [, text, short]]) => [v, short, text]),
      levelOf(c)
    );
  bell.onchange = () => setLevel(c, bell.value);
  const click = uiSegments(
    { ariaLabel: 'Click' },
    [
      ['count', 'Count-in only', 'The click only counts you in'],
      ['on', 'Always', 'The click plays throughout']
    ],
    jam.click ? 'on' : 'count'
  );
  click.onchange = () => (jam.click !== (click.value === 'on') ? $('jam-click').click() : null);
  const level = uiSlider(
    { ariaLabel: 'Click volume' },
    { min: 0, max: 100, step: 1, value: Math.round(jam.clickLevel * 100), text: (v) => `${v}%`, reset: 50, oninput: (v) => setClickLevel(v / 100) }
  );
  const del = el('button', { type: 'button', className: 'btn-danger', textContent: 'Delete song', disabled: !mine(s) || songBusy() });
  del.onclick = () => (pop.hidePopover(), askDeleteSong(s));
  pop.replaceChildren(
    el('h2', { className: 'jam-song-pop-title', textContent: 'Song settings' }),
    uiCard(
      'Song',
      uiRow('Name', '', name),
      uiRow('Tempo and meter', 'Beats per minute, beats per bar', el('span', { className: 'jam-song-pair' }, bpm, beats)),
      uiRow('Key', 'Shown to everyone', key),
      uiRow('Count-in', 'Before every take', count),
      uiRow('Cycle', 'The bars Loop plays when the song opens', el('span', { className: 'jam-song-pair' }, from, el('span', { textContent: 'to' }), to)),
      uiRow('Who records and edits', mine(s) ? 'Everyone can listen, copy and comment' : `Only ${s.by} or an admin changes this`, who),
      uiRow('Notifications', "This song's chat, for you", bell)
    ),
    ...(desktop ? [uiCard('Me', uiRow('Click', 'Off counts you in, then stops', click), uiRow('Click volume', '', level))] : []),
    ...(desktop ? [uiCard('Danger zone', uiRow('Delete song', 'For everyone, with its takes', del))] : [])
  );
}
$('jam-song-pop').addEventListener('beforetoggle', (e) => e.newState === 'open' && songSettings());
// a song's defaults (Song settings): its cycle (bars from–to, inclusive) and count-in, taken when it opens or they change;
// the transport's own edits of the cycle stay yours
function songCycle(song, was) {
  const same = was?.id === song.id;
  if (song.countIn !== undefined && !(same && was.countIn === song.countIn)) jam.countIn = song.countIn;
  if (song.loop && !(same && JSON.stringify(was.loop) === JSON.stringify(song.loop))) jam.loop = { ...jam.loop, from: song.loop.from, to: song.loop.to + 1 };
  if (jam.song) paintTransport();
}
function setClickLevel(v) {
  jam.clickLevel = v;
  localStorage.jamClickLevel = v;
  if (jam.clickGain) jam.clickGain.gain.value = v;
  if (engineOn()) ncall('jam.tempo', { level: v }).catch(() => {});
}
// Jam events as desktop notifications while the app is in the background (#630; alerts.js jamAlertOf decides): each
// has its User settings > Notifications switch; a song's own Notifications (Song settings, its chat's bell) at Nothing
// silences its events too (#629).
const jamShown = new Map(); // `${kind}-${song id}` -> when it last showed
function jamNotify(kind, on, from, song, title) {
  const tag = `jam-${kind}-${song.id}`;
  if (!jamAlertOf({ on: on && levelOf(`jam:${song.id}`) !== 'none', mine: from === state.me, away: away(), dnd: localStorage.dnd === '1', last: kind === 'voice' ? (jamShown.get(tag) ?? 0) : 0 }))
    return;
  jamShown.set(tag, Date.now());
  toast(title, '', tag, () => openSong(song.id));
}
// "Sam added a take to Riff 3" (off by default). jam.list still has the song as it was: the room's 'jams' comes after its jamSong.
function jamActivity(song, from) {
  const was = jam.list.find((s) => s.id === song.id);
  if (!was || song.changed <= was.changed) return; // an open's reply, or a move to the Drive (keeps the time)
  const take = song.tracks.flatMap((t) => t.clips).find((c) => c.ts === song.changed); // an upload's clip carries its time
  const what = take ? 'a take' : song.tracks.length > was.trackCount ? 'a track' : '';
  if (what) jamNotify('take', localStorage.jamTakes === 'on', from, song, `${take?.by ?? nameOf(from)} added ${what} to ${song.name}`);
}
// "Ann started jamming on Riff 3": someone came into a song's jam voice (app.js, each roster; before: the last one)
function jamVoiceJoined(before, now) {
  if (!before.length) return; // the first roster: they were already there
  for (const m of now) {
    const song = jamVoiceSong(m.voice);
    if (song && !before.some((b) => b.id === m.id && b.voice === m.voice)) jamNotify('voice', localStorage.jamVoice !== 'off', m.id, song, `${m.name} started jamming on ${song.name}`);
  }
}
// jam.known's entries: a file {blob, ext} or a take's dry copy {dry: key}
const sameFile = (a, b) => a.dry === b.dry && a.blob === b.blob;
function gotJamSong({ song, from, created }) {
  if (song.mine) song.mine = new Set(song.mine); // mine() asks it for every take and lane
  if (from && from !== state.me && !song.deleted) jamActivity(song, from);
  notesArrived(song, from); // a note that pings you (jam-notes.js)
  if (created && !song.deleted) jamNotify('song', localStorage.jamSongs !== 'off', from, song, `${song.by ?? nameOf(from)} made a new song: ${song.name}`);
  // a duplicated song plays the same files: one another known song still plays stays cached
  const own = (c) => ![...jam.known].some(([id, files]) => id !== song.id && files.some((x) => sameFile(x, c)));
  if (song.deleted) {
    const gone = (jam.known.get(song.id) ?? []).filter(own);
    if (desktop && gone.length) jamFile('forget', { clips: gone }).catch(() => {});
    jam.known.delete(song.id);
    forgetSongChat(song.id); // its chat went with it on the server
  } else {
    // files that left the song (a deleted take, a take moved to the Drive) leave the cache, and dry copies (#512) with them
    const clips = song.tracks.flatMap((t) => t.clips);
    // only my own takes' (mine: clips by id, lanes by blob): dry/ is one folder for every room, and a key in another
    // room's song is only checked against that room's songs
    const drys = [
      ...new Set(
        clips
          .flatMap((c) => [c, ...(c.lanes ?? [])])
          .filter((x) => song.mine?.has(x.id ?? x.blob))
          .map((x) => x.dry?.key)
      )
    ].filter(Boolean);
    const now = [...clips.flatMap(filesOf).map(({ blob, ext }) => ({ blob, ext })), ...drys.map((dry) => ({ dry }))];
    const gone = (jam.known.get(song.id) ?? []).filter((c) => !now.some((x) => sameFile(x, c))).filter(own);
    if (desktop && gone.length) jamFile('forget', { clips: gone }).catch(() => {});
    jam.known.set(song.id, now);
  }
  if (from === state.me && !song.deleted) markSeen(song);
  if (created && from === state.me) return clipMade?.(song) || openSong(song.id, song); // Clip that's song stays shut
  if (song.id !== jam.openId) return;
  if (song.deleted) return $('jam-dialog').close();
  const was = jam.song;
  jam.song = song;
  songCycle(song, was);
  if ($('jam-song-pop').matches(':popover-open') && !$('jam-song-pop').contains(document.activeElement)) songSettings(); // not under your typing
  // MIDI your change left stale: your app bounces it; someone else's: theirs, else (no pf-host there) ours 30–45 s on (bounceLate)
  const due = bounceDue(was, song);
  if (from === state.me) bounceSoon(song, due);
  else if (from) {
    due.forEach((id) => jam.staleBy.set(id, nameOf(from)));
    if (due.length && canBounce()) bounceLate(song, due);
  }
  if (from === state.me && was && jam.addArm) {
    // + Track with an input: its track arrives armed; an edit of mine with no new track means the add was refused: forget it
    const made = song.tracks.find((t) => !was.tracks.some((x) => x.id === t.id));
    if (made) Object.assign(jam, setInput(jam, jam.addArm, made.id, true));
    jam.addArm = null;
  }
  editDone(false);
  markSeen(song);
  renderSong();
  if (!was) {
    checkPending();
    songOpened(song.id);
  } // just opened: a take of yours not uploaded yet? its chat's history came?
  if (jam.goBar) goToBar(); // opened from a chat link
  const tempo = was && (was.bpm !== song.bpm || was.beats !== song.beats); // the loop's bars and the click move with it
  if (tempo) paintLoop();
  if (jam.rec?.started) {
    // your take: the players wait for its end (takeEnded), so nobody's change moves the song or mutes your reference (a click track) under you
    jam.stale = true;
    // shortcut: your own mix change applies the song's whole mix, others' changes so far too; keep a mix from the take's start if that bites
    if (from === state.me) {
      if (engHas()) eng(applyEngineMix).catch(engError);
      else applyMix();
    }
  } else if (engHas()) {
    if (tempo)
      eng(async () => {
        await syncTempo(true);
        await syncLoop();
      }).catch(engError);
    cacheAll()
      .then(() => eng(engineSync))
      .catch(engError); // downloads first, then pf-host: a moved or new clip reloads it
  } else if (jam.playing) {
    const placed = (s) => JSON.stringify(s?.tracks.map((t) => [t.id, t.clips.map((c) => [c.blob, c.start, c.in, c.length, c.comp])]).sort((a, b) => a[0] - b[0])); // by id: a reorder only remixes
    if (tempo || placed(was) !== placed(song)) browserPlay(nowPos());
    else applyMix();
  }
}
function gotJamNotice(text) {
  if (jam.rec?.asked && !myLock() && /record|track|take|piece|song|jam/i.test(text)) jam.rec.refused = text; // the room refused our lock
  if (!$('jam-dialog').open) return;
  const refused = jam.editWait && jam.song; // an edit of ours sent: this is its refusal (whatever its words, e.g. the edit ration)
  if (refused || /jam|record|take|track|song|tempo|bar|room is full|pass|gain|fade|piece|marker/i.test(text)) jamStatus(text);
  if (!refused) return;
  editDone(true); // a refused edit: the rows back to the song as it is (only then: a track name being typed stays)
  jam.rows.clear();
  renderSong();
}
function gotJamRoster() {
  renderJams();
  if (!$('jam-dialog').open) return;
  renderSong();
  paintTransport();
}
const editSong = (change) => send({ t: 'jam', do: 'edit', song: jam.song.id, ...change });
$('jam-name').onchange = () => canEdit() && jam.song && editSong({ name: $('jam-name').value });
$('jam-bpm').onchange = () => canEdit() && !songBusy() && jam.song && editSong({ bpm: Number($('jam-bpm').value) });
$('jam-beats').onchange = () => canEdit() && !songBusy() && jam.song && editSong({ beats: Number($('jam-beats').value) });
$('jam-notes').onchange = () => canEdit() && jam.song && editSong({ text: $('jam-notes').value });
$('jam-dup').onclick = () => jam.song && canEdit() && send({ t: 'jam', do: 'dupsong', song: jam.song.id }); // the copy opens (created)
$('jam-delete').onclick = () => jam.song && askDeleteSong(jam.song);
// the song's Delete, and its right-click in the Jams list (menu.js)
function askDeleteSong(s) {
  const shared = (jam.known.get(s.id) ?? []).some((c) => c.blob && [...jam.known].some(([id, files]) => id !== s.id && files.some((x) => x.blob === c.blob)));
  // shortcut: only songs this app has received in full (jam.known), so an unopened duplicate made before you joined isn't seen; ask the server if that bites
  ask(
    `Delete “${s.name}” and all its takes, for everyone?${shared ? ' Another song still plays some of them: those stay, and still count against the room, until removed there.' : ''}`,
    'Delete song',
    () => send({ t: 'jam', do: 'delsong', song: s.id })
  );
}
// + Track: an audio track (desktop: set up with an input and armed in one step), or an instrument track playing a
// built-in sound (its MIDI regions bounced by pf-host)
function addTrackMenu(anchor) {
  if (!jam.song || !canEdit()) return;
  const add = (sound, input = null) => {
    jam.addArm = input;
    send({ t: 'jam', do: 'addtrack', song: jam.song.id, ...(sound && { sound: { kind: sound } }) });
  };
  const inputs = desktop && !jam.rec ? inputItems(null, (i) => add(undefined, i), false) : [];
  if (inputs.length) jam.meter ||= setInterval(inMeter, 50); // the inputs' meters move while it's open
  openMenu(anchor, addTrackItems(add, inputs));
}
// + Track's rows, an icon on every one (#772 h): audio from an input (its dot, meter and ⚡ LL) or none, then the instruments
const addTrackItems = (add, inputs = []) => [
  ...(inputs.length ? [{ heading: 'Audio track' }, ...inputs, { text: 'No input', icon: 'mic-off', act: () => add() }] : [{ text: 'Audio track', icon: 'audio-lines', act: () => add() }]),
  '-',
  { heading: 'Instrument' },
  ...SOUNDS.map((k) => ({ text: soundName({ kind: k }), icon: k === 'drums' ? 'metronome' : 'music', act: () => add(k) }))
];
$('jam-add-track').onclick = () => addTrackMenu($('jam-add-track'));
// "Share this spot" (a marker's popover, ⚙): a chat link, jam:<song>@<bar> (chat.js shows it as jamLink), into the open
// chat (the song's own while its panel is open, else the channel or DM); the link opens the song at that bar
function shareSpot(n, name = '') {
  if (!jam.song) return;
  const text = `📍 ${name ? `${name} in ` : ''}“${jam.song.name}” jam:${jam.song.id}@${n}`;
  const song = !$('jam-chat').hidden && !songChatOld && songChannel(); // the song's own chat while it's open
  send(song ? { t: 'chat', channel: song, text } : state.dm ? { t: 'dm', to: state.dm, text } : { t: 'chat', channel: state.channel, text });
  jamStatus(`Shared bar ${n} in ${song ? "this song's chat" : 'chat'}.`);
}
$('jam-share').onclick = () => {
  $('jam-settings-pop').hidePopover?.();
  shareSpot(barOf(nowPos()));
};
function jamLink(id, n) {
  const b = el('button', { type: 'button', className: 'link jam-link', textContent: `♫ Open at bar ${n}`, title: 'Opens the song at this bar' });
  b.onclick = () => openSongAt(id, n);
  return b;
}
function openSongAt(id, n) {
  if (!jam.list.some((s) => s.id === id)) return notice('That song is gone.');
  openSong(id);
  if (jam.openId !== id) return; // refused: you're recording in another song
  jam.goBar = n;
  if (jam.song) goToBar(); // else once it arrives (gotJamSong): the bar's length needs its tempo
}
function goToBar() {
  const n = jam.goBar;
  jam.goBar = 0;
  if (jam.rec) return;
  seek(Math.max(0, n - 1) * bar());
  $('jam-tracks').scrollLeft = Math.max(0, px(jam.pos) - 24);
}
const editTrack = (t, change) => send({ t: 'jam', do: 'track', song: jam.song.id, track: t.id, ...change });
// a song, track or take I may delete (the servers' rule): in the song's mine (the room's list of what I made: its id, a
// take folder's take by its file); from an older server, its byKey is in state.byKeys (app.js roomKeys: my ownerKey's
// SHA-256 as this room knows it, or an older key's this install had), or older items by my name; or I'm an admin;
// a take folder: every take recorded over it too
const owns = (x) => (jam.song?.mine ? jam.song.mine.has(x.id ?? x.blob) : x.byKey ? !!state.byKeys?.includes(x.byKey) : x.by === myName());
const mine = (x) => desktop && (amAdmin() || (owns(x) && (x.lanes ?? []).every((l) => !l.by || mine(l))));

// ---------- audio files: from the local disk cache (desktop) or the room server, decoded once
async function fetchBlob(c, asBlob) {
  // asBlob: a Blob (one copy in memory), else the bytes
  jam.fetches++;
  const res = await fetch(`${httpBase()}/jam/blob/${encodeURIComponent(c.blob)}?key=${encodeURIComponent(jam.key ?? '')}`);
  if (!res.ok) throw new Error((await res.json().catch(() => ({}))).error ?? `download failed (${res.status})`);
  return asBlob ? res.blob() : new Uint8Array(await res.arrayBuffer());
}
// desktop: the clip's file in the disk cache (pf-host plays it from there), downloaded once
function cacheOf(c) {
  if (!jam.downloads.has(c.blob)) {
    const p = (async () => {
      if ((await jamFile('has', { clips: [{ blob: c.blob, ext: c.ext }] })).length) return;
      await jamFile('put', { blob: c.blob, ext: c.ext, bytes: await fetchBlob(c), old: true }); // a room's file: 0.3.0 stored any bytes
    })();
    p.catch(() => jam.downloads.delete(c.blob)); // tried again next time
    jam.downloads.set(c.blob, p);
  }
  return jam.downloads.get(c.blob);
}
const cacheAll = () => Promise.allSettled(songFiles().map(cacheOf));
async function bytesOf(c) {
  if (!desktop) return fetchBlob(c);
  try {
    await cacheOf(c);
    return await jamFile('get', { blob: c.blob, ext: c.ext, dryTake: c.dryTake }); // a piece flipped to Dry: its dry take (main: else the file)
  } catch {
    return fetchBlob(c);
  } // e.g. a full disk
}
function bufferOf(c) {
  const id = c.dryTake ?? c.blob;
  if (!jam.buffers.has(id)) {
    const p = bytesOf(c)
      .then(decodeJam)
      .then((buf) => {
        jam.peaks.set(id, peaksOf(buf));
        if (engineOn()) jam.buffers.delete(id); // pf-host plays it: only the waveform stays (decoded on demand for Web Audio)
        return buf;
      });
    p.catch(() => jam.buffers.delete(id)); // a later render tries again
    jam.buffers.set(id, p);
  }
  return jam.buffers.get(id);
}
// the loudest sample per 240 (5 ms at 48 kHz) over every channel
function peaksOf(buf) {
  const chans = audioOf(buf);
  const out = new Float32Array(Math.ceil(buf.length / 240));
  for (const d of chans)
    for (let i = 0; i < d.length; i++) {
      const v = Math.abs(d[i]);
      if (v > out[(i / 240) | 0]) out[(i / 240) | 0] = v;
    }
  return out;
}

// ---------- recording (desktop): take the room's record lock, then record from a bar line, counting in and looping. A
// Low latency strip records in pf-host (jam.arm: a take file each, back as take.done); any other strip in the browser
// (startWeb: renderer/jam-rec.js on its part's tap before the fader, into main's take file). The song plays in pf-host
// while a Low latency strip has the interface open (a browser take is then placed on pf-host's clock: pfOffset), else in
// Web Audio on its own context (mapped to the mixer's by output timestamps: placeWeb). The end unlocks and uploads every take,
// each onto its armed track (a track's Input and R: jam.routes, jam.armed), else a new track.
function unlock() {
  send({ t: 'jam', do: 'unlock' });
}
const waitFor = (ok, ms) =>
  new Promise((res) => {
    const end = Date.now() + ms;
    const check = () => (ok() ? res(true) : Date.now() > end ? res(false) : setTimeout(check, 50));
    check();
  });
// what the room would refuse anyway, said before taking the lock (rules.js's words)
function recordRefusal() {
  const strips = armedStrips(),
    takes = strips.length,
    tracks = strips.filter((i) => routeOf(i) === undefined).length; // a new track per take not routed onto one
  if (jam.song.tracks.length + tracks > TRACKS) return `A song holds ${TRACKS} tracks. Delete one first.`;
  if (clips().length + takes > CLIPS) return `A song holds ${CLIPS} takes. Delete some first.`;
  return '';
}
// Bluetooth adds 100–300 ms the system often doesn't report (#534): said once, on a take whose song plays in the browser
// through a Bluetooth-looking output, or that records a Bluetooth-looking mic. Not awaited: the take doesn't wait on it.
async function btHint(web) {
  if (localStorage.jamBtHint) return;
  const devices = state.devices.length ? state.devices : await navigator.mediaDevices.enumerateDevices(); // the mixer not opened yet
  const out = !engineOn() && devices.find((d) => d.kind === 'audiooutput' && d.deviceId === (state.outputId || 'default'))?.label; // with Low latency the song plays through the interface
  const mics = web.filter((i) => !i.type && !i.app).map((i) => micLabel(i, devices));
  if (localStorage.jamBtHint || ![out, ...mics].some((l) => BLUETOOTH.test(l || ''))) return;
  localStorage.jamBtHint = '1';
  jamStatus('Bluetooth adds delay: use wired headphones or Low latency for recording. ');
  $('jam-status').append(el('a', { href: 'https://github.com/YOLO-Music/ping-floyd#how-to-record', target: '_blank', rel: 'noopener noreferrer', textContent: 'How to record' }));
}
// rb (Rebounce, #480; Mix): {t, c}: track t's rack records its clip c (flipped to Dry) from c's start to its end and a
// tail, into c's take folder; the new lane names c's dry take, so the old sound stays one click away
async function record(rb) {
  if (jam.rec) return stopRecording();
  const song = jam.song,
    strips = rb ? [{ key: `jam-${song.id}-${rb.t.id}`, type: 'guitar' }] : armedStrips();
  if (!song || !strips.length || (rb ? heldBy(rb.t.id) : recBlock())) return paintTransport();
  const no = rb ? '' : recordRefusal();
  jamStatus(no);
  if (no) return;
  if (!rb && mixFlips()) setMix(null); // a take is recorded against the song as everyone hears it: back to Jam
  const nat = strips.filter((i) => i.type === 'guitar'),
    web = strips.filter((i) => i.type !== 'guitar');
  btHint(web).catch(() => {}); // a hint, never in the way of the take
  /** @type {{ state: string, song: string, tracks: any[], strips: any[], [more: string]: any }} */
  const rec = (jam.rec = { state: 'locking', song: song.id, tracks: rb ? [rb.t.id] : strips.map(routeOf), strips, host: engineOn() }); // host: pf-host stopping ends it, even before it arms (gotJamEngine)
  paintTransport();
  const giveUp = (text, locked = true) => {
    // Cancel, a failure, or no lock
    if (jam.rec === rec) jam.rec = null;
    dropWeb(rec);
    if (locked) unlock(); // also a lock that comes after we stopped waiting
    if (text) jamStatus(text);
    paintTransport();
    takeEnded();
  };
  try {
    // the song into pf-host and the browser strips' mix built first, so nobody waits on the lock for downloads or mics
    if (web.length) {
      rec.held = true;
      await rtc.hold('rec');
      await rtc.rebuilding;
    } // the whole mix (an open song alone holds only the Low latency strips)
    if (engineOn()) {
      await cacheAll();
      await eng(engineSync);
    }
  } catch (e) {
    return giveUp(`Couldn't record: ${e.message}`, false);
  }
  if (rec.cancel) return giveUp('', false);
  // the lock: the tracks strips are routed onto, and a take per strip (the others: a new track each)
  rec.asked = true;
  send((rec.lockMsg = { t: 'jam', do: 'lock', song: song.id, tracks: rec.tracks.filter((id) => id !== undefined), takes: strips.length })); // again after a reconnect (app.js resumed)
  if (!(await waitFor(() => myLock() || rec.refused || rec.cancel, 5000)) || !myLock() || rec.cancel) {
    return giveUp(rec.cancel || $('jam-status').textContent ? '' : "Couldn't start recording: the room server didn't answer.");
  }
  browserStop();
  // takes start on a bar line (the metronome's grid starts at 0): the loop's start, else the playhead's bar (with Snap);
  // with Punch at the punch-in, after a pre-roll (the count-in, at least a bar), and the take is cut to the punch (takePlace)
  const punch = (rec.punch = jam.punch.on && !rb ? punchRange() : undefined),
    countIn = rb ? 0 : punch ? jam.countIn || 1 : jam.countIn;
  const from = Math.round(rb ? rb.c.start : punch ? punch.start : jam.loop.on ? loopRange().start : jam.snap ? Math.floor(Math.max(0, nowPos()) / bar()) * bar() : nowPos());
  rec.loop = jam.loop.on && !rb ? loopRange() : null;
  // for a take never finished (pf-host or the app stopped): which song and track (its strip's, or a new one), and where
  const saveMeta = () =>
    strips.forEach((i, k) => {
      const pf = rec.takes?.find((t) => t.key === i.key)?.take,
        take = pf ?? rec.web?.find((w) => w.input === i)?.take;
      const start = pf ? rec.at : Math.max(0, rec.at - (rec.lead ?? 0)); // a browser take's file starts with the count-in
      if (take) localStorage[`jamTake:${take}`] = JSON.stringify({ room: roomId(state.address), song: rec.song, name: jam.song?.name, track: rec.tracks[k], start, punch, dry: rb?.c.dry });
    });
  try {
    if (engineOn()) {
      await eng(async () => {
        if (rec.cancel) return; // pf-host stopped meanwhile: not started again for nothing
        if ((punch || rb) && engPlaying()) engState(await ncall('jam.stop')); // playing: from the pre-roll, as from a stop
        if (rb && jam.loop.on) {
          engState(await ncall('jam.loop', {})); // the clip straight through; its loop again after (takeEnded)
          jam.stale = true;
        }
        // for the browser takes: pf-host's playhead as seen here (engState), from the last one seen
        rec.clock = engPlaying() && jam.eng ? [{ t: jam.eng.at, pos: jam.eng.pos }] : [];
        rec.lead = engPlaying() ? 0 : countIn * bar();
        rec.at = Math.round(engPlaying() ? nowPos() : from); // where the take starts (a punch-in: where it is)
        if (!engPlaying()) engState(await ncall('jam.seek', { pos: from }));
        if (rec.cancel) return;
        await syncTempo(true, countIn);
        if (nat.length) {
          const armed = await ncall('jam.arm', { keys: nat.map((i) => i.key), adjust: Math.round((offsetMs(nat[0]) * RATE) / 1000) });
          Object.assign(rec, { take: armed.take, takes: armed.takes });
          if (rec.cancel) return void (await ncall('jam.arm', { off: true }));
        }
        await startWeb(rec, web);
        if (rec.cancel) return void (nat.length && (await ncall('jam.arm', { off: true })));
        saveMeta();
        // for the browser takes: pf-host's output latency (how late you hear it)
        rec.outLat = rtc.part(nat[0] ?? rtc.inputs.find((i) => i.type === 'guitar' && rtc.part(i)?.native))?.native?.outLatency ?? 0;
        if (nat.length) engState(await ncall('jam.record', { on: true }));
        else if (!engPlaying()) engState(await ncall('jam.play')); // counts in from a stop, as a take does
        rec.stamp = stampOf();
        rec.started = true;
      });
    } else {
      // Web Audio: the record point's time on the song's context is known before it plays (placeWeb maps it to the mixer's)
      rec.at = from;
      rec.lead = countIn * bar();
      await startWeb(rec, web);
      if (!rec.cancel) {
        saveMeta();
        await browserPlay(from - countIn * bar());
        const p = jam.playing;
        if (p) {
          rec.t0 = p.t0 + (from / RATE - p.from);
          rec.started = true;
        } // else stopped as it started: given up below
      }
    }
  } catch (e) {
    if (nat.length) ncall('jam.arm', { off: true }).catch(() => {});
    if (!engineOn()) browserStop();
    return giveUp(`Couldn't record: ${e.message}`);
  }
  if (!rec.started) return giveUp('');
  rec.state = 'recording';
  paintTransport();
  // the auto punch-out: half a second, a positive Recording offset and the armed strips' slowest plug-ins past the punch-out
  if (rb) {
    rec.punchAt = rb.c.start + rb.c.length + RATE; // shortcut: a fixed 1 s tail, not until -90 dBFS; longer if reverbs get cut
    rec.timer = setInterval(() => (jam.rec !== rec || rec.state !== 'recording' ? clearInterval(rec.timer) : nowPos() > rec.punchAt && stopRecording()), 100);
  } else if (punch && punchEnds(punch, rec.loop)) {
    const lat = (nativeState.stats?.strips ?? []).filter((s) => rec.takes?.some((t) => t.key === s.key)).map((s) => s.latencySamples || 0);
    rec.punchAt = punch.end + RATE / 2 + Math.max(0, ...strips.map((i) => (offsetMs(i) * RATE) / 1000)) + Math.max(0, ...lat);
    // checked on a timer, not frames: a minimized window gets none
    rec.timer = setInterval(() => (jam.rec !== rec || rec.state !== 'recording' ? clearInterval(rec.timer) : nowPos() > rec.punchAt && punchOut()), 100);
  }
  if (rec.cancel) stopRecording(); // Cancel came as it started
}
async function stopRecording() {
  const rec = jam.rec;
  if (rec?.state === 'locking') {
    rec.cancel = true;
    return;
  } // record() stops at its next step
  if (rec?.state === 'stopping') return engHas() ? eng(async () => engState(await ncall('jam.stop'))).catch(engError) : browserStop(); // punched out: playing stops
  if (!rec || rec.state !== 'recording') return;
  rec.state = 'stopping';
  paintTransport();
  endWeb(rec);
  if (engHas())
    await eng(async () => engState(await ncall('jam.stop'))).catch(engError); // take.done follows (pf-host's takes)
  else browserStop();
  if (!rec.takes?.length) gotTake({}, rec); // browser takes only: no take.done
}
// The auto punch-out (rec.punchAt): the take ends, playing goes on. shortcut: past the punch-out by a margin, as the playhead
// is seen here; takePlace cuts it exactly. A pf-host command if it must be sooner.
async function punchOut() {
  const rec = jam.rec;
  rec.state = 'stopping';
  paintTransport();
  endWeb(rec);
  if (rec.takes?.length)
    await eng(async () => engState(await ncall('jam.record', { on: false }))).catch(engError); // take.done follows
  else gotTake({}, rec);
}
$('jam-rec').onclick = () => record();
const takeMeta = (take) => {
  try {
    return JSON.parse(localStorage[`jamTake:${take}`]);
  } catch {
    return null;
  }
};
// take.done (or the end of a take of browser strips only): unlock, then every take onto its strip's track (rec.tracks,
// else a new track), one upload at a time
function gotTake(ev, rec = jam.rec) {
  if (jam.rec === rec) jam.rec = null;
  unlock();
  paintTransport();
  takeEnded();
  return landTakes(
    rec,
    (ev.takes ?? [ev]).filter((t) => t.take)
  );
}
async function landTakes(rec, pf) {
  // said again once every landing take is saved (saveTake clears the line): a mixed take lands its browser strips' takes,
  // then pf-host's (take.done) while the first still uploads
  if ([JAM_FULL, JAM_UNPLUGGED].includes($('jam-status').textContent)) jam.said = $('jam-status').textContent;
  jam.landing++;
  try {
    await landAll(rec, pf);
  } finally {
    if (!--jam.landing) {
      if (jam.said && !$('jam-status').textContent) jamStatus(jam.said);
      jam.said = '';
    }
  }
}
async function landAll(rec, pf) {
  pf.forEach((t) => jam.queued.add(t.take)); // not offered as pending meanwhile
  endWeb(rec);
  const web = (await rec?.webDone) ?? [];
  web.forEach((t) => jam.queued.add(t.take));
  if (rec?.held) {
    rec.held = false;
    rtc.release('rec');
  }
  const takes = [...pf.map((t) => ({ ...t, at: rec?.strips.findIndex((i) => i.key === t.key) ?? 0 })), ...web].sort((a, b) => a.at - b.at);
  for (const t of takes) {
    jam.queued.delete(t.take);
    await saveTake(t, takeMeta(t.take) ?? { song: rec?.song ?? jam.openId, track: rec?.tracks?.[t.at] });
  }
}

// ---------- a browser strip's take: renderer/jam-rec.js on its part's tap before the fader (`pre`; a lone direct mic: a clone
// of its track, which the take's mute in voice disables), 24-bit PCM into main's takes/<take>.wav (jamFile rec: the header rewritten as it grows, so a crash keeps
// it, offered as pending). It records from when it starts; the record point's frame (from the song's context, rec.t0, or pf-host's clock)
// and the latency then place it as pf-host places its own (passesOf).
// How late this strip's sound is in the mix after you play along to what you hear, in s: its capture latency, the
// context's base and output latency (rtc.selfLatency; 30 ms until the output reports one), an app's ~30 ms capture
// (Add app: grabbed before your speakers, then buffered) and the delay live inputs get beside an app
const selfOf = (p) => (rtc.selfLatency(p.stream?.getAudioTracks()[0]) ?? 0.01 + rtc.actx.baseLatency + 0.02) + (p.input.app ? 0.02 : 0) + (p.delay?.delayTime.value ?? 0);
// when the context's frames are heard: { contextTime (s), performanceTime (ms) }
const stampOf = (ctx = rtc.actx) => {
  const s = ctx.getOutputTimestamp?.();
  return s?.performanceTime ? s : { contextTime: ctx.currentTime, performanceTime: performance.now() };
};
async function startWeb(rec, inputs) {
  if (!inputs.length) return;
  const ctx = rtc.audio();
  await rtc.module('jam-rec.js');
  rec.web = [];
  for (const input of inputs) {
    const part = rtc.part(input),
      n = rtc.inputs.indexOf(input) + 1;
    if (!part?.pre) throw new Error(`${input.name || `Input ${n}`} isn't open${part?.error ? `: ${part.error}` : ''}.`);
    const mono = part.stream?.getAudioTracks()[0]?.getSettings().channelCount === 1 || (part.pre.channelCountMode === 'explicit' && part.pre.channelCount === 1);
    // Record a dry copy on (the strip's setting): a dry take too (#477), the strip after its trim (before Noise/Gate and the EQ), late by what RNNoise (992 frames: rtc.js) and the
    // live delay add, so it lines up with the take. shortcut: that lag is the take's start's; Strong changed mid-take
    // moves the dry file by up to 21 ms
    const dry = input.recordDry === true,
      lag = dry ? (part.rnnoise ? 992 : 0) + Math.round((part.delay?.delayTime.value ?? 0) * RATE) : 0;
    const channels = mono ? 1 : 2,
      w = { input, channels, dry, bytes: 0, writes: [], adjust: Math.round((offsetMs(input) * RATE) / 1000) };
    rec.web.push(w); // before the await: a failure drops what's made (dropWeb)
    w.take = (await jamFile('rec', { open: true, channels, dry })).take;
    w.node = new AudioWorkletNode(ctx, 'jam-rec', { numberOfInputs: dry ? 2 : 1, numberOfOutputs: 0, channelCount: channels, channelCountMode: 'explicit', processorOptions: { channels, dry, lag } });
    w.ended = new Promise((res) => {
      w.node.port.onmessage = ({ data }) => (data.end ? res(data) : gotBytes(w, data.bytes, data.dry));
    });
    tapWeb(w, part);
  }
}
// A chunk into the take's file (and its dry file's, which stays here: not in the cap); the room's file cap (no Drive) or a
// failed write ends the take there, keeping what was written
function gotBytes(w, bytes, dry) {
  const stop = (text) => {
    if (w.stopped) return;
    w.stopped = true;
    jamStatus(text);
    stopRecording();
  };
  if (w.stopped) return;
  if (!state.drive?.linked && 44 + w.bytes + bytes.length > JAM_FILE_MAX) return stop(JAM_FULL);
  w.bytes += bytes.length;
  const fail = (e) => {
    w.failed = e;
    stop(`Your take couldn't be written: ${e.message}`);
  };
  w.writes.push(jamFile('rec', { take: w.take, bytes }).catch(fail));
  if (dry) w.writes.push(jamFile('rec', { take: w.take, bytes: dry, dry: true }).catch(fail));
}
// Its part's tap before the fader into the recorder; again after a rebuild made the strip anew (retapRec, from rtc.use)
function tapWeb(w, part) {
  untap(w);
  w.part = part ?? w.part; // a gone strip keeps its last part (its latency places the take)
  if (!part?.pre) return; // gone: it records silence, keeping time
  // a direct part has no send: a clone of its track, enabled (the take's mute in voice disables the track itself)
  w.tap = part.send ? part.pre : rtc.actx.createMediaStreamSource(new MediaStream(part.stream.getAudioTracks().map((t) => (w.clone = Object.assign(t.clone(), { enabled: true })))));
  w.tap.connect(w.node);
  if (w.dry) (w.dryTap = part.trim ?? w.tap).connect(w.node, 0, 1); // a direct mic or an app (no trim): the take's own signal
}
function retapRec() {
  for (const w of jam.rec?.web ?? []) if (w.node && !w.ended.done && rtc.part(w.input) !== w.part) tapWeb(w, rtc.part(w.input));
}
// Stops the browser takes (once): rec.webDone, the pending takes they became
function endWeb(rec) {
  if (!rec?.web?.length || rec.webDone) return;
  rec.end = { stamp: stampOf(), song: !rec.clock && jam.ctx && stampOf(jam.ctx), t: performance.now() };
  rec.webDone = Promise.all(
    rec.web.map((w) =>
      finishWeb(rec, w).catch((e) => {
        jamStatus(`Your take wasn't saved: ${e.message}`);
        return null;
      })
    )
  ).then((l) => l.filter(Boolean));
}
async function finishWeb(rec, w) {
  w.node.port.postMessage('stop');
  const { from, frames: made } = await w.ended,
    frames = Math.min(made, w.bytes / (3 * w.channels)); // past the cap: not in the file
  w.ended.done = true;
  untap(w);
  await Promise.all(w.writes);
  let placed = {};
  if (!w.failed)
    try {
      placed = placeWeb(rec, w, from, frames);
    } catch {} // else placed where it started (main: crashed)
  return { ...(await jamFile('rec', { take: w.take, end: true, rate: placed.rate, passes: placed.passes })), at: rec.strips.indexOf(w.input) };
}
// The take's passes (and its WAV rate): `from` is its first frame on the mixer's context, `frames` long
function placeWeb(rec, w, from, frames) {
  const self = selfOf(w.part);
  // a context's frame <-> when it is heard (performance.now() ms), from its output timestamp
  const frameAt = (s, ms) => Math.round((s.contextTime + (ms - s.performanceTime) / 1000) * RATE);
  const msAt = (s, f) => s.performanceTime + (f / RATE - s.contextTime) * 1000;
  // Web Audio played the song (its own context, together.js's click's, on the same output): the mixer's frame heard
  // when the record point is heard. shortcut: stamps from the end, so two outputs' clock drift over the take isn't
  // followed; pick the same output for the mixer and the song if takes drift
  let g0 = rec.end.song && frameAt(rec.end.stamp, msAt(rec.end.song, rec.t0 * RATE)),
    latency = Math.round(self * RATE) + w.adjust,
    rate = RATE;
  if (rec.clock) {
    // pf-host played: the frame you played its record point at, from its clock and when the context is heard
    const c0 = pfOffset(rec.clock, rec.loop, -Infinity, rec.stamp.performanceTime + 3000),
      c1 = pfOffset(rec.clock, rec.loop, rec.end.t - 3000);
    if (c0 === null) throw new Error('No clock.');
    g0 = frameAt(rec.stamp, c0 + rec.at / 48 + self * 1000);
    latency = rec.outLat + w.adjust;
    if (c1 !== null) rate = fileRate(from + frames - g0, (msAt(rec.end.stamp, from + frames) - self * 1000 - c1) * 48 - rec.at); // pf-host's clock ran apart
  }
  if (!Number.isFinite(g0)) throw new Error('No record point.'); // placed where it started (main: crashed)
  const k = RATE / rate,
    head = Math.round((g0 - from) * k);
  return { rate, passes: passesOf({ at: rec.at, recorded: Math.round(frames * k) - head, latency, loop: rec.loop, head }) };
}
function untap(w) {
  for (const t of [w.tap, w.dryTap])
    try {
      t?.disconnect(w.node);
    } catch {}
  w.clone?.stop();
  w.tap = w.dryTap = w.clone = null;
} // its strip may have gone
// A take that didn't start (Cancel, a failure): its files go, and the mix it held
function dropWeb(rec) {
  for (const w of rec?.web ?? []) {
    w.node?.port.postMessage('stop');
    untap(w);
    if (w.take) jamFile('drop', { take: w.take }).catch(() => {});
  }
  if (rec?.web) rec.web = [];
  if (rec?.held) {
    rec.held = false;
    rtc.release('rec');
  }
}
// A take to the room: from take.done (its passes) or one pf-host never finished (crashed: placed where it started).
// m: {song, track, start, punch?}
async function saveTake(p, m) {
  if (jam.uploading.has(p.take)) return;
  jam.uploading.add(p.take);
  paintPending();
  const ext = p.ext === 'wav' ? 'wav' : 'flac'; // wav: pf-host couldn't convert it, or it stopped mid-take
  try {
    let { place, lanes, lane } = takePlace(p.passes, m?.punch),
      bytes;
    if (p.crashed) {
      // no passes: its length from the file
      bytes = await jamFile('take', { take: p.take, ext });
      ({ place } = takePlace([{ start: m?.start ?? 0, in: 0, length: (await decodeJam(bytes)).length }], m?.punch));
    }
    if (!(place?.length >= RATE / 10)) {
      // stopped during the count-in
      await jamFile('drop', { take: p.take });
      localStorage.removeItem(`jamTake:${p.take}`);
      return jamStatus('Stopped before the take began.');
    }
    jamStatus('Uploading your take…');
    let blob = m?.blob; // in the room already (its keep failed): only the keep again, never a second copy
    if (!blob) {
      const song = m?.song ?? jam.openId,
        track = jam.song?.id === song && !jam.song.tracks.some((t) => t.id === m?.track) ? undefined : m?.track; // its track deleted meanwhile: a new one
      const into = track === undefined ? undefined : overTake(song, track, lanes ?? [place]);
      // a dry copy beside it (#512) stays on this computer: the song only names it, by the take id
      // a rebounce's lane names its source's dry take (record's rb)
      const dry = m?.dry ?? ((await jamFile('dry', { keys: [p.take] }).catch(() => [])).length > 0 ? { key: p.take } : undefined);
      blob = await upload(
        song,
        { track, ext, size: p.size, ...place, ...(lanes && { lanes, lane }), ...(into !== undefined && { into }), ...(dry && { dry }) },
        { file: { take: p.take, ext }, bytes }
      );
      localStorage[`jamTake:${p.take}`] = JSON.stringify({ ...m, blob });
    }
    await jamFile('keep', { take: p.take, blob, ext });
    localStorage.removeItem(`jamTake:${p.take}`);
    jamStatus(
      p.dropped > 0
        ? 'Saved, but your disk fell behind: the take has gaps, and what came after a gap is out of time.'
        : p.crashed
          ? 'Saved what was recorded. It starts where you pressed Record: nudge it if it sounds late.'
          : ''
    );
  } catch (e) {
    jamStatus(`Your take wasn't saved: ${e.message} It's kept on this computer for now.`);
  } finally {
    jam.uploading.delete(p.take);
    checkPending();
  }
}
// Recording over a take (Logic's take folder): the clip on the armed track the new take's passes overlap most (in the
// open song as it is now), whose folder it joins as new takes (rules.js intoFolder), or undefined (a clip of its own;
// also when the folder is full)
function overTake(song, track, passes) {
  const t = jam.song?.id === song ? jam.song.tracks.find((x) => x.id === track) : undefined;
  const over = (c) => passes.reduce((n, p) => n + Math.max(0, Math.min(p.start + p.length, c.start + c.length) - Math.max(p.start, c.start)), 0);
  const best = t?.clips.reduce((b, c) => (over(c) > (b ? over(b) : 0) ? c : b), undefined);
  return best && (best.lanes?.length ?? 1) + passes.length <= LANES ? best.id : undefined;
}
// Takes main still has (an upload failed, or pf-host stopped mid-take) for the open song: offered to upload or discard.
// One whose song is gone (deleted meanwhile; only takes that name their room: older ones as before) shows in any open song, to save to a file.
const songGone = (m) => !!m?.song && m.room === roomId(state.address) && !jam.list.some((s) => s.id === m.song);
async function checkPending() {
  if (!desktop || !jam.song) return paintPending();
  const all = await jamFile('pending').catch(() => []);
  jam.pending = all.filter((p) => (takeMeta(p.take)?.song ?? jam.openId) === jam.openId || songGone(takeMeta(p.take)));
  paintPending();
}
function paintPending() {
  const p = jam.pending.find((x) => !jam.uploading.has(x.take) && !jam.queued.has(x.take) && !jam.rec?.takes?.some((t) => t.take === x.take));
  const gone = songGone(takeMeta(p?.take));
  // over the room's cap with no Drive (a pf-host take isn't stopped at it, as gotBytes stops a browser take): the room
  // refuses it every time, so it is saved to a file instead
  const big = !gone && p?.size > JAM_FILE_MAX && !state.drive?.linked;
  $('jam-pending').hidden = !p || !jam.song;
  $('jam-pending-text').textContent = !p
    ? ''
    : `${gone ? "A take of a song that isn't in this room any more" : 'Your last take'} wasn't uploaded${big ? `: it is over the room's ${JAM_FILE_MAX / 2 ** 20} MB a file (a linked Google Drive allows far more)` : ''}${jam.pending.length > 1 ? ` (and ${jam.pending.length - 1} more)` : ''}.`;
  $('jam-pending-up').textContent = gone || big ? 'Save to a file' : 'Upload your last take';
  $('jam-pending-up').onclick = () => p && (gone || big ? takeToFile(p) : saveTake(p, takeMeta(p.take) ?? { song: jam.openId }));
  $('jam-pending-drop').onclick = () =>
    p &&
    ask('Discard your last take? It is deleted from this computer.', 'Discard', async () => {
      await jamFile('drop', { take: p.take }).catch(() => {});
      localStorage.removeItem(`jamTake:${p.take}`);
      checkPending();
    });
}
// A take whose song is gone: a copy of its file where you choose (main's save dialog), then off this computer's list;
// canceled or failed, it stays
async function takeToFile(p) {
  if (jam.uploading.has(p.take)) return;
  jam.uploading.add(p.take);
  paintPending();
  try {
    jamStatus('Saving your take…');
    const r = await jamFile('saveTake', { take: p.take, ext: p.ext === 'wav' ? 'wav' : 'flac', name: `${takeMeta(p.take)?.name ?? 'Song'} take` });
    if (r.canceled) return jamStatus('');
    await jamFile('drop', { take: p.take });
    localStorage.removeItem(`jamTake:${p.take}`);
    jamStatus(`Saved “${r.saved}”. `);
    $('jam-status').append(el('button', { type: 'button', className: 'link', textContent: 'Show in folder', onclick: () => jamFile('reveal') }));
  } catch (e) {
    jamStatus(`Your take wasn't saved to a file: ${e.message}`);
  } finally {
    jam.uploading.delete(p.take);
    checkPending();
  }
}
// A ticket over the socket (the server checks the lock, size, room and member budgets, the ration), then the bytes over HTTP
// a jam message the room answers with a jamTicket of the same req
async function roomAsk(msg, ms = 15000) {
  await waitFor(online, 60000); // reconnecting: asked once the room is back (a take's upload waits rather than fails)
  const req = jam.nextReq++;
  const answer = new Promise((res, rej) => {
    jam.reqs.set(req, res);
    setTimeout(() => rej(new Error('The room server did not answer. Try again.')), ms);
  });
  send({ t: 'jam', req, ...msg });
  const out = await answer.finally(() => jam.reqs.delete(req));
  if (out.error) throw new Error(out.error);
  return out;
}
// src: the file main has ({ take, ext } or { blob, ext }), and its bytes when read already
// An upload ticket, waiting out the room's upload ration (10 tickets a minute per address) or uploads still going (yours,
// or your connection's across rooms: the server's ledger): up to 6 tries, or (a move to Drive) until cancelled() says stop
async function ticketFor(msg, cancelled) {
  for (let tries = 0; ; tries++) {
    try {
      return await roomAsk({ do: 'upload', ...msg });
    } catch (e) {
      if (!/Slow down|uploads going/.test(e.message) || (cancelled ? cancelled() : tries >= 6)) throw e;
      jamStatus("Waiting for the room's upload limit…");
      await sleep(10000);
    }
  }
}
/** @param {string} song @param {any} meta @param {{ file?: any, bytes?: any }} what */
async function upload(song, meta, { file, bytes }) {
  const ticket = await ticketFor({ song, ...meta });
  if (ticket.drive) {
    // the room's Google Drive: main PUTs it there from disk (no CORS in main), then the room checks the file
    const id = await drivePut(ticket, file);
    return (await roomAsk({ do: 'uploaded', ticket: ticket.ticket, file: id }, 30000)).blob;
  }
  // a bare byte body has no Content-Type, so the desktop app's file: page needs no CORS preflight
  const body = bytes ?? (await jamFile(file.take ? 'take' : 'get', file));
  const res = await fetch(`${httpBase()}/jam/${encodeURIComponent(ticket.ticket)}`, { method: 'POST', body });
  const out = await res.json().catch(() => ({}));
  if (!res.ok) throw new Error(out.error ?? `The upload failed (${res.status}).`);
  return out.blob;
}
function gotJamTicket(msg) {
  jam.reqs.get(msg.req)?.(msg);
}
// main PUTs a file to the ticket's Drive session; a failed PUT gives the ticket back (an empty file: no Google call)
const drivePut = (ticket, file) =>
  jamFile('drive', { url: ticket.drive, ...file }).catch((e) => {
    roomAsk({ do: 'uploaded', ticket: ticket.ticket, file: '' }).catch(() => {});
    throw e;
  });

// ---------- bounces (desktop with pf-host): MIDI regions your own change left stale (jam-pass.js bounceDue) render in
// pf-host (render: its own process and thread, never main's or the audio thread) once your edits rest BOUNCE_REST ms, one
// at a time and never during a take (takeEnded runs them after), then upload like an import (the caps, the ration, a
// linked Drive, the record lock) as the region's bounce; the room marks it fresh if its v still matches (rules.js
// jamAdd), so everyone's playable has it. The track's header says Bouncing…, or why it failed with Retry.
const BOUNCE_REST = 1500,
  BOUNCE_GAP = 12000,
  RENDER_MAX = 120000,
  BOUNCE_LATE = 30000;
const canBounce = () => !!window.pingFloyd?.native && rtc.nativeOk; // desktop (the web e2e stubs it)
const needsBounce = (c) => !!c.notes && (c.stale || !c.blob);
const clipIn = (song, id) => {
  for (const t of song.tracks) for (const c of t.clips) if (c.id === id) return { t, c };
  return {};
};
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
function bounceSoon(song, ids, wait = BOUNCE_REST) {
  if (!canBounce()) return;
  for (const clip of ids) {
    const { c } = clipIn(song, clip);
    if (!c) continue;
    jam.due.set(`${song.id} ${clip}`, { song, clip, v: c.v });
    jam.staleBy.delete(clip);
  }
  if (!jam.due.size) return;
  clearTimeout(jam.bounceTimer);
  jam.bounceTimer = setTimeout(runBounces, wait);
}
// Bounce now (a region's menu) and Retry: every region on the track that needs it, at once
const bounceTrack = (t) =>
  jam.song &&
  bounceSoon(
    jam.song,
    t.clips.filter(needsBounce).map((c) => c.id),
    0
  );
// a friend's change: their app bounces it; if it's still stale at that v 30–45 s on (their app closed, the web app), ours does
function bounceLate(song, ids) {
  const vs = new Map(ids.map((id) => [id, clipIn(song, id).c?.v]));
  setTimeout(
    () => {
      if (jam.song?.id !== song.id) return; // closed: the next opener's change (or its Bounce now) does it
      bounceSoon(
        jam.song,
        ids.filter((id) => {
          const { c } = clipIn(jam.song, id);
          return c && needsBounce(c) && c.v === vs.get(id);
        })
      );
    },
    BOUNCE_LATE + Math.random() * 15000
  ); // spread: not every friend's app at once
}
function paintBounce(at, how) {
  if (how) jam.bounceState.set(at, how);
  else jam.bounceState.delete(at);
  if (jam.song) renderSong();
}
async function runBounces() {
  if (jam.bouncing || jam.rec) return;
  jam.bouncing = true;
  try {
    for (const k of [...jam.due.keys()]) {
      // what's due now; edits meanwhile wait for their own rest (below)
      if (jam.rec) break; // the rest after the take
      const due = jam.due.get(k);
      if (!due) continue;
      jam.due.delete(k);
      const song = jam.song?.id === due.song.id ? jam.song : due.song; // as it is now, if it's open
      const { t, c } = clipIn(song, due.clip);
      if (!c || !t.sound || !needsBounce(c) || c.v !== due.v) continue; // gone, bounced or changed meanwhile (a change queues its own)
      const at = `${song.id} ${t.id}`;
      paintBounce(at, 'busy');
      try {
        await bounce(song, t, c);
        paintBounce(at, null);
      } catch (e) {
        if (jam.rec) {
          jam.due.set(k, due);
          paintBounce(at, null);
          break;
        } // a take stopped the render: again after it
        paintBounce(at, e.message);
        if (jam.openId === song.id) jamStatus(`Couldn't bounce “${t.name}”: ${e.message}`);
      }
    }
  } finally {
    jam.bouncing = false;
  }
  if (jam.due.size && !jam.rec) {
    clearTimeout(jam.bounceTimer);
    jam.bounceTimer = setTimeout(runBounces, BOUNCE_REST);
  } // its timer fired while this ran
}
async function bounce(song, t, c) {
  const render = `${song.id}-${c.id}-${c.v}`.replace(/[^\w-]/g, '_'); // what it renders: its notes' version (sound, tempo and trims bump it)
  let timer;
  const done = new Promise((res, rej) => {
    jam.renders.set(render, { res, rej });
    timer = setTimeout(() => {
      // a hung render would hold every later bounce
      jam.renders.delete(render);
      ncall('jam.render.stop', { render }).catch(() => {});
      rej(new Error('The bounce took too long.'));
    }, RENDER_MAX);
  });
  await ncall('jam.render', { render, notes: renderNotes(c, song.bpm), length: c.length, sound: t.sound, rt: t.sound.rt === true }).catch((e) => {
    jam.renders.delete(render);
    clearTimeout(timer);
    throw e;
  });
  const r = await done.finally(() => clearTimeout(timer)),
    file = { blob: `r-${render}`, ext: r.ext };
  try {
    const still = () => {
      // not changed or bounced meanwhile (else a newer bounce is queued, or none is needed)
      const cur = clipIn(jam.song?.id === song.id ? jam.song : song, c.id).c;
      if (!cur || cur.v !== c.v || !needsBounce(cur)) throw null;
    };
    still();
    await sleep(jam.lastBounce + BOUNCE_GAP - Date.now()); // leave the upload ration (10 a minute) to takes and imports
    still();
    jam.lastBounce = Date.now();
    const blob = await upload(song.id, { track: t.id, bounce: c.id, name: t.name, ext: r.ext, size: r.size, pre: r.pre, tail: r.tail, end: r.end, v: c.v }, { file });
    await jamFile('move', { ...file, to: blob }).catch(() => {}); // else downloaded again
  } catch (e) {
    jamFile('forget', { clips: [file] }).catch(() => {});
    if (e) throw e;
  }
}
// pf-host's render events (jam-play.js gotJamEngine): a render's end; a crash or a take starting ends it with render.error
function gotRender(ev) {
  const p = jam.renders.get(ev.render);
  if (!p || ev.event === 'render') return; // its progress
  jam.renders.delete(ev.render);
  if (ev.event === 'render.done') p.res(ev);
  else p.rej(new Error(ev.error === 'stopped' ? 'The bounce was stopped.' : ev.error));
}

// ---------- takes in the room's own storage (recorded before a Google Drive was linked) to the Drive, one at a time:
// main PUTs each from the disk cache, the room swaps the clip to the Drive file and frees its rows (rules.js jamMove).
// Others' apps download it again once (their cache is by blob id); ours renames its cached file.
const stored = () => songFiles().filter((f) => !f.drive); // a take folder's retakes are files of their own
function paintMove() {
  const n = stored().length,
    m = jam.moving;
  $('jam-move').hidden = !m && !(desktop && state.drive?.linked && n);
  $('jam-move-text').textContent = m ? `Moving ${m.at} of ${m.total}…` : '';
  $('jam-move-go').textContent = m ? (m.cancel ? 'Stopping after this take…' : 'Cancel') : `Move ${n} take${n === 1 ? '' : 's'} to Google Drive`;
  $('jam-move-go').disabled = !!m?.cancel || (!m && !canEdit());
}
$('jam-move-go').onclick = async () => {
  if (jam.moving) {
    jam.moving.cancel = true;
    return paintMove();
  }
  const song = jam.song?.id,
    todo = stored().map((f) => f.blob);
  if (!song || !todo.length || !canEdit()) return;
  const m = (jam.moving = { at: 0, total: todo.length, cancel: false });
  jamStatus('');
  try {
    for (const blob of todo) {
      if (m.cancel || jam.openId !== song) break;
      m.at++;
      paintMove();
      const t = jam.song.tracks.find((x) => x.clips.some((c) => filesOf(c).some((f) => f.blob === blob)));
      const c = t?.clips.find((x) => filesOf(x).some((f) => f.blob === blob)),
        f = c && filesOf(c).find((x) => x.blob === blob);
      try {
        if (f && !f.drive) await moveTake(song, t, c, f, m); // else deleted, or moved by someone else meanwhile
      } catch (e) {
        if (!/moved already|is gone|on the Drive already|is recording/.test(e.message)) throw e;
      } // the same, meanwhile; or on a track someone records on (moved next time)
    }
    jamStatus(m.cancel ? 'Stopped: the other takes stay in the room.' : '');
  } catch (e) {
    jamStatus(`Moving takes to Google Drive stopped: ${e.message}`);
  }
  jam.moving = null;
  paintMove();
};
async function moveTake(song, t, c, f, m) {
  // f: one of c's files (filesOf)
  await cacheOf(f); // downloaded first if this computer doesn't have it
  const ticket = await ticketFor({ song, track: t.id, clip: c.id, blob: f.blob, name: t.name }, () => m.cancel);
  const file = { blob: f.blob, ext: f.ext },
    id = await drivePut(ticket, file);
  // the cached file and the waveform under the new id before the room answers: its jamSong comes first
  const renamed = await jamFile('move', { ...file, to: id }).then(
    () => true,
    () => false
  ); // in use (pf-host): downloaded again
  if (jam.peaks.has(f.blob)) jam.peaks.set(id, jam.peaks.get(f.blob));
  try {
    await roomAsk({ do: 'uploaded', ticket: ticket.ticket, file: id }, 30000);
  } catch (e) {
    if (renamed) await jamFile('move', { blob: id, ext: f.ext, to: f.blob }).catch(() => {});
    throw e;
  }
  jamStatus('');
}
// Import a file onto a track (none, or an instrument track: a new track named after the file) at timeline sample `start`,
// after checking that it decodes here; a .mid: importMid
async function importFile(file, track, start = 0) {
  const song = jam.song.id; // the song it was dropped on, whatever is open when the decode ends
  const ext = file.name.split('.').pop().toLowerCase();
  if (MID_EXTS.includes(ext)) return importMid(file, track, start);
  if (!JAM_EXTS.includes(ext)) throw new Error('WAV, AIFF, FLAC, Ogg, MP3 or MIDI only.');
  if (jam.song.tracks.find((t) => t.id === track)?.sound) track = undefined; // audio goes on an audio track
  // shortcut: the file is decoded whole in the page (a 1 GB WAV is ~2.5 GB of float32 and kills it, dropping the call), so
  // with a Drive's 1 GB imports still stop at IMPORT_MAX (MP3/Ogg IMPORT_MAX_LOSSY); decode in pieces (or in main) to
  // import bigger files
  const max = !state.drive?.linked ? JAM_FILE_MAX : ['mp3', 'ogg'].includes(ext) ? IMPORT_MAX_LOSSY : IMPORT_MAX;
  if (file.size > max) throw new Error(`${file.name} is over ${max / 2 ** 20} MB, too big to import here.`);
  jamStatus('Checking the file…');
  const bytes = new Uint8Array(await file.arrayBuffer());
  const buf = await decodeJam(bytes).catch(() => {
    throw new Error(`${file.name} doesn't play here.`);
  });
  const check = () => {
    if (jam.song?.id !== song) throw new Error(`The song changed while ${file.name} was loading, so it wasn't imported.`);
  }; // also stops a multi-file drop
  check();
  jamStatus('Uploading…');
  const tmp = `import-${crypto.randomUUID()}`; // in the cache under a local name until the room names it
  await jamFile('put', { blob: tmp, ext, bytes });
  try {
    check();
  } catch (e) {
    jamFile('forget', { clips: [{ blob: tmp, ext }] }).catch(() => {});
    throw e;
  }
  const blob = await upload(song, { track, name: file.name.replace(/\.[^.]+$/, ''), ext, size: bytes.byteLength, start, in: 0, length: buf.length }, { file: { blob: tmp, ext }, bytes }).catch((e) => {
    jamFile('forget', { clips: [{ blob: tmp, ext }] }).catch(() => {});
    throw e;
  });
  await jamFile('move', { blob: tmp, ext, to: blob });
  jam.peaks.set(blob, peaksOf(buf));
  if (!engineOn()) jam.buffers.set(blob, Promise.resolve(buf));
  jamStatus('');
  renderSong();
}
// A .mid onto the timeline at `start`: onto an instrument track, one region of all its notes; anywhere else, a new
// instrument track per part (channel 10: Drums, else Keys; named by its track's name, else the file's), each in one
// `midi` change. An empty song takes the file's tempo and meter first. A region ends on the bar after its last note.
const MID_EXTS = ['mid', 'midi'];
async function importMid(file, track, start = 0) {
  if (file.size > SMF_MAX) throw new Error(`${file.name} is over 1 MB.`);
  const mid = parseMid(new Uint8Array(await file.arrayBuffer())),
    parts = mid.parts.filter((p) => p.notes.length);
  if (!parts.length) throw new Error(`${file.name} has no notes.`);
  const s = jam.song,
    onto = s.tracks.find((t) => t.id === track && t.sound),
    base = file.name.replace(/\.[^.]+$/, '');
  let { bpm, beats } = s;
  if (!s.tracks.some((t) => t.clips.length) && (mid.bpm || mid.beats) && !songBusy()) {
    // nothing placed yet: the groove's own tempo
    bpm = Math.min(300, Math.max(30, Math.round(mid.bpm ?? bpm)));
    beats = Math.min(12, Math.max(1, mid.beats ?? beats));
  }
  const region = (notes) => {
    const per = PPQ * beats;
    let end = 0;
    for (let i = 0; i < notes.length; i += 4) end = Math.max(end, notes[i] + notes[i + 1]);
    return { start, length: tickSamples(bpm, Math.max(1, Math.ceil(end / per)) * per) };
  };
  const msgs = onto
    ? [
        {
          track: onto.id,
          notes: parts
            .flatMap((p) => Array.from({ length: p.notes.length / 4 }, (_, i) => p.notes.slice(i * 4, i * 4 + 4)))
            .sort((a, b) => a[0] - b[0] || a[2] - b[2])
            .flat()
        }
      ]
    : parts.map((p) => ({ name: p.name || base, sound: { kind: p.channel === 9 ? 'drums' : 'keys' }, notes: p.notes }));
  for (const m of msgs) Object.assign(m, region(m.notes));
  // the room's limits, checked before anything is sent: all of it lands, or nothing
  const clips = s.tracks.reduce((n, t) => n + t.clips.length, 0),
    notes = s.tracks.reduce((n, t) => n + t.clips.reduce((k, c) => k + (c.notes?.length ?? 0) / 4, 0), 0);
  const adding = msgs.reduce((n, m) => n + m.notes.length / 4, 0);
  if (msgs.some((m) => m.notes.length > NOTES * 4)) throw new Error(`${file.name} has a part of over ${NOTES} notes: a region holds ${NOTES}.`);
  if (!onto && s.tracks.length + msgs.length > TRACKS) throw new Error(`${file.name} has ${msgs.length} parts: this song has room for ${TRACKS - s.tracks.length} more tracks.`);
  if (clips + msgs.length > CLIPS) throw new Error(`A song holds ${CLIPS} regions: delete some first.`);
  if (notes + adding > SONG_NOTES) throw new Error(`${file.name} has ${adding} notes: this song has room for ${Math.max(0, SONG_NOTES - notes)} more.`);
  if (msgs.some((m) => m.start + m.length > RATE * 3600)) throw new Error(`${file.name} runs past the song's hour.`);
  if (bpm !== s.bpm || beats !== s.beats) editSong({ bpm, beats });
  for (const [i, m] of msgs.entries()) {
    // the room takes 20 changes per 10 s: one per half second never meets "Slow down"
    if (i || bpm !== s.bpm || beats !== s.beats) await sleep(500);
    if (jam.song?.id !== s.id) {
      jamStatus(`Import stopped: ${i} of ${msgs.length} parts arrived.`);
      return;
    } // closed or switched meanwhile
    if (msgs.length > 1) jamStatus(`Importing ${file.name}: part ${i + 1} of ${msgs.length}…`);
    send({ t: 'jam', do: 'midi', song: s.id, ...m });
  }
  const left = [...(mid.dropped ?? [])];
  jamStatus(`${onto ? `Onto ${onto.name}` : `${parts.length} new instrument track${parts.length === 1 ? '' : 's'}`}${left.length ? `; left out: ${left.join(', ')}` : ''}.`);
}
$('jam-import').onchange = (e) => {
  const file = e.target.files[0];
  e.target.value = '';
  if (file && jam.song && canEdit()) importFile(file).catch((err) => jamStatus(err.message));
};
// ---------- audio files dropped on the timeline (desktop; also in the song's own window): onto a track's lane at the drop
// point (snapped like a move: Snap, Alt or Shift free), or below the tracks onto a new one; more files stack onto new
// tracks at the same point. A ghost region shows where while dragging. Never sent to chat (files.js skips #jam-dialog).
function dropPlace(e) {
  const row = e.target.closest?.('#jam-rows .jam-row'),
    lane = (row ?? $('jam-rows').querySelector('.jam-row'))?.querySelector('.jam-lane'),
    box = $('jam-tracks');
  const left = lane ? lane.getBoundingClientRect().left : box.getBoundingClientRect().left + headW() - box.scrollLeft;
  const track = jam.song?.tracks.find((t) => row && String(t.id) === row.dataset.id)?.id; // the new track's ghost row has none
  return { track, row: track === undefined ? null : row, start: dropStart(e.clientX - left, jam.pps, beat(), jam.snap && !e.altKey && !e.shiftKey) };
}
function dropGhost(e) {
  clearTimeout(jam.ghostTimer);
  const g = (jam.ghost ??= el('div', { className: 'jam-drop-ghost' }));
  if (!e) {
    g.remove();
    jam.ghostRow?.remove();
    return;
  }
  const { row, start } = dropPlace(e);
  jam.ghostRow ??= el('div', { className: 'jam-row jam-drop-new' }, el('div', { className: 'jam-head-cell', textContent: 'New track' }), el('div', { className: 'jam-lane' }));
  if (row) jam.ghostRow.remove();
  else $('jam-rows').append(jam.ghostRow);
  g.style.setProperty('--x', start / RATE);
  (row ?? jam.ghostRow).querySelector('.jam-lane').append(g);
  jam.ghostTimer = setTimeout(dropGhost, 200); // dragover comes every ~50 ms while a file is over the song: gone once it leaves
}
const draggingFiles = (e) => e.dataTransfer?.types.includes('Files');
$('jam-dialog').addEventListener('dragover', (e) => {
  if (!draggingFiles(e)) return;
  e.preventDefault();
  if (canEdit() && jam.song) dropGhost(e);
});
$('jam-dialog').addEventListener('drop', async (e) => {
  if (!draggingFiles(e)) return;
  e.preventDefault();
  e.stopPropagation();
  const place = jam.song && dropPlace(e),
    all = [...e.dataTransfer.files];
  const files = all.filter((f) => !jam.out.has(`${f.name}|${f.size}`)); // not a region dragged out of here and let go over it
  dropGhost();
  if (!place || !all.length) return;
  if (!files.length) return jamStatus("That's this song's own region.");
  if (!canEdit()) return jamStatus(desktop ? 'Wait for the take: nothing in this song can change while they record.' : 'Import files in the desktop app.');
  const rec = recOn(place.track); // said before decoding the file
  if (rec) return jamStatus(`${rec === 'You' ? 'You are' : `${rec} is`} recording on that track: drop it on another track, or below them for a new one.`);
  const audio = files.filter((f) => [...JAM_EXTS, ...MID_EXTS].includes(f.name.split('.').pop().toLowerCase()));
  if (!audio.length) return jamStatus(files.every((f) => f.type.startsWith('image/')) ? 'Pictures go in chat: drop them there.' : 'WAV, AIFF, FLAC, Ogg, MP3 or MIDI only.');
  try {
    for (const [k, f] of audio.entries()) await importFile(f, k ? undefined : place.track, place.start); // one at a time: the room's tickets
    if (audio.length < files.length) jamStatus(`Only audio goes on the timeline: ${files.length - audio.length} other file${files.length - audio.length === 1 ? '' : 's'} left out.`);
  } catch (err) {
    jamStatus(err.message);
  }
});
if (state.jamStart) gotJams(...state.jamStart); // the welcome came while this file was loading

// S4's global bridge: the e2e scripts' page.evaluate and theme.js (a classic script) reach these as globals (shrink it)
Object.entries({
  sleep: { get: () => sleep },
  record: { get: () => record },
  jam: { get: () => jam },
  bar: { get: () => bar },
  jamStatus: { get: () => jamStatus },
  jamFile: { get: () => jamFile },
  fetchBlob: {
    get: () => fetchBlob,
    // @ts-expect-error: the e2e stubs this function
    set: (v) => (fetchBlob = v)
  },
  beat: { get: () => beat },
  px: { get: () => px },
  clips: { get: () => clips },
  upload: { get: () => upload },
  bounce: { get: () => bounce },
  importFile: { get: () => importFile },
  jview: { get: () => jview },
  openSong: { get: () => openSong },
  findDry: { get: () => findDry },
  bufferOf: { get: () => bufferOf },
  mixFlips: { get: () => mixFlips },
  setMix: { get: () => setMix },
  placeWeb: { get: () => placeWeb },
  stampOf: { get: () => stampOf },
  selfOf: { get: () => selfOf },
  saveTake: { get: () => saveTake },
  landTakes: { get: () => landTakes },
  retapRec: { get: () => retapRec },
  myLock: { get: () => myLock },
  mine: { get: () => mine },
  recorders: { get: () => recorders },
  loopRange: { get: () => loopRange },
  punchRange: { get: () => punchRange },
  songEnd: { get: () => songEnd },
  RATE: { get: () => RATE },
  editSong: { get: () => editSong },
  stored: { get: () => stored },
  owns: { get: () => owns },
  waitFor: { get: () => waitFor },
  JAM_FILE_MAX: { get: () => JAM_FILE_MAX },
  paintPending: { get: () => paintPending },
  unlock: { get: () => unlock },
  shareSpot: { get: () => shareSpot },
  HEAD_W: { get: () => HEAD_W },
  dropGhost: { get: () => dropGhost },
  dropPlace: { get: () => dropPlace },
  importMid: { get: () => importMid },
  closeSong: { get: () => closeSong },
  addTrackItems: { get: () => addTrackItems }
}).forEach(([k, d]) => Object.hasOwn(globalThis, k) || Object.defineProperty(globalThis, k, { ...d, configurable: true }));
export {
  jam,
  songSettings,
  openSong,
  closeSong,
  jamStatus,
  jamLink,
  jview,
  roomAsk,
  httpBase,
  fetchBlob,
  HEAD_W,
  INS_W,
  canEdit,
  songBusy,
  mine,
  mixFlips,
  findDry,
  canBounce,
  paintMove,
  RATE,
  songEnd,
  bar,
  loopRange,
  px,
  beat,
  shareSpot,
  myLock,
  heldBy,
  recorders,
  addTrackMenu,
  editTrack,
  soundName,
  needsBounce,
  bounceTrack,
  barOf,
  hasDry,
  setMix,
  record,
  engineOn,
  bufferOf,
  jamFile,
  cacheAll,
  stopRecording,
  ncall,
  punchRange,
  recBlock,
  JAM_FILE_MAX,
  JAM_FULL,
  songFiles,
  cacheOf,
  runBounces,
  gotTake,
  gotRender,
  unlock,
  JAM_UNPLUGGED,
  landTakes,
  checkPending,
  JAM_MEMBER_MAX,
  upload,
  askDeleteSong,
  retapRec,
  paintPending,
  gotJamNotice,
  gotJams,
  jamVoiceJoined,
  gotJamRoster,
  gotJamSong,
  gotJamTicket,
  renderJams,
  clips,
  owns,
  jamNotify
};
