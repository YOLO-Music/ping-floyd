// ---------- jam room: a shared, stripped-down DAW timeline per song (rules.js jamChange). Anyone adds tracks, imports
// files and records takes; everyone in the room sees each change live. Metadata goes over the socket (welcome.jams,
// {t:'jams'}, {t:'jamSong'}, {t:'jamTicket'}, the roster's `rec`: the record lock), audio over HTTP (an upload ticket,
// then POST …/jam/<ticket>; GET …/jam/blob/<id>?key=<welcome.jamKey>).
// Two players: pf-host (desktop, while a Guitar strip has the interface open: rtc.nativeUsers) plays the timeline on its
// track bus, so you hear it on your interface and the call carries it like the backing track (listen-along), and it
// records takes from the strip's rack; otherwise Web Audio plays it (the web app, or no Guitar strip). The open song holds
// the mix (rtc.hold('jam')) when you have a Guitar strip, so the interface opens without voice or the mixer.
// Positions are 48 kHz samples, as in pf-host. main.js keeps the files (jamFile: by blob or take id, never a path).
// This file (S6, #505): the jam state, the song list, the room's jam messages, its downloads and uploads. The rest by
// job: jam-song.js (the song view), jam-audio.js (files: cache, decode, import), jam-take.js (recording), jam-bounce.js,
// jam-timeline.js (drawing and editing), jam-play.js (the transport), jam-export.js, jam-notes.js.
import './soundboard.js';
import './jam-pass.js';
import './smf.js';
import { rtc } from './rtc.js';
import { jamAlertOf } from './alerts.js';
import type { Member } from './app.js';
import { desktop, urlFor, state, $, roomId, el, iconOf, send, nameOf, online } from './app.js';
import { notice, ask, amAdmin } from './admin.js';
import { unread, isMuted, paintSongChat, away, toast, forgetSongChat, myName } from './chat.js';
import { phoneLayout, paintAvatar } from './people.js';
import { jamVoiceSong, voiceMembers, leaveJamVoice, joinVoice } from './voice.js';
import { filesOf, HEIGHTS, SIZES } from './jam-pass.js';
import { followSong } from './together.js';
import { clipMade } from './clip.js';
import { uiRow, uiSegments } from './ui.js';
const RATE = 48000;
const { TRACKS, CLIPS, LANES } = rules.JAM; // a song's tracks (pf-host's) and takes, a take folder's takes
const { NOTES, SONG_NOTES, PPQ } = rules.JAM; // a MIDI region's and a song's notes, ticks a beat
const SOUNDS = rules.JAM.SOUNDS; // pf-host's built-in instruments
const soundName = (s: { kind: string; name?: string }) => (s.kind === 'plugin' ? s.name : s.kind[0].toUpperCase() + s.kind.slice(1));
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
const jam: any = {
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
  loading: new Map(), // blob id -> how much has downloaded (0–1): its region shimmers with a bar (#643)
  sending: new Map(), // your takes on their way up: take -> { song, track, start, length, p (0–1, or null: unknown), wait }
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
  rebouncing: false, // an offline rebounce under way (#514)
  renders: new Map(), // bounces: `${song} ${clip}` -> { song, clip, v } waiting; pf-host renders by id
  bounceState: new Map(), // `${song} ${track}` -> 'busy' (rendering or uploading), or why its last bounce failed
  staleBy: new Map(), // open song: clip id -> the name of whose change left it stale (their app bounces it)
  dryHere: new Set() // Mix: the open song's dry takes (rules.js dry.key) that are on this computer (findDry)
};
const ncall = (cmd: string, args?: object): Promise<any> => window.pingFloyd.native.call(cmd, args);
const jamFile = (cmd: string, args?: object): Promise<any> => window.pingFloyd.jamFile(cmd, args);
const engineOn = () => desktop && rtc.nativeOk && rtc.nativeUsers > 0; // a Guitar strip has the interface open
const beat = () => (RATE * 60) / (jam.song?.bpm ?? 120); // samples
const bar = () => beat() * (jam.song?.beats ?? 4);
const clips = (): any[] => jam.song?.tracks.flatMap((t: any) => t.clips) ?? [];
// every file the open song plays, once each (a take folder's retakes have their own: filesOf)
const songFiles = () => [
  ...new Map(
    clips()
      .flatMap(filesOf)
      .map((f) => [f.blob, f] as const)
  ).values()
];
const songEnd = () => Math.max(0, ...clips().map((c) => c.start + c.length));
const barOf = (pos: number) => Math.floor(pos / bar()) + 1;
const loopRange = () => ({ start: Math.round((jam.loop.from - 1) * bar()), end: Math.round((jam.loop.to - 1) * bar()) });
const punchRange = () => ({ start: Math.round(jam.punch.from * beat()), end: Math.round(jam.punch.to * beat()) });
const httpBase = () => urlFor(state.address!).replace(/^ws/, 'http'); // wss://…/room/x -> https://…/room/x; ws://ip:7777 -> http://ip:7777
const JAM_INFO = /…$|^(Saved “|Saved \d|Shared bar|Ready:|Bars |Importing |Exporting )|moved to place/; // progress and done: said in grey
const jamStatus = (text: string) => {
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
const heldBy = (id: number) => othersIn().find((m) => !m.recTracks || m.recTracks.includes(id)); // who has this track locked
const canEdit = () => desktop && !lockedOut();
const px = (samples: number) => (samples / RATE) * jam.pps;

// The jam room's lazy part (jam-room.js: the song view, timeline, transport, takes, bounces …, #505): loaded the first
// time a song opens, so the page's first load doesn't carry it. room: its exports once loaded (else null: no song was
// ever open, so nothing of it is on screen).
let room: typeof import('./jam-room.js') | null = null,
  roomLoad: Promise<typeof import('./jam-room.js')> | null = null;
function loadRoom() {
  return (roomLoad ??= import('./jam-room.js').then(
    (m) => (room = m),
    (e) => {
      roomLoad = null; // tried again on the next open
      notice(`The jam room didn't load (${e.message}). Reload the page to try again.`);
      throw e;
    }
  ));
}
// the first one waits for the room to load; after that it opens at once, as before (jam-song.js showSong)
async function openSong(id: string, song: any = null) {
  (room ?? (await loadRoom())).showSong(id, song);
}
const closeSong = () => room?.closeSongView();
// the window the song is shown in (focus, frames, sizes, observers): the main one, or its own (⧉, popOut)
const jview = () => $('jam-dialog').ownerDocument.defaultView;

// ---------- the list (sidebar; phones: in the drawer), with a dot on songs changed since you last opened them
const jamSeenKey = () => `jamSeen:${roomId(state.address!)}`;
function seenAll() {
  try {
    return JSON.parse(localStorage[jamSeenKey()] ?? '{}');
  } catch {
    return {};
  }
}
function markSeen(song: any) {
  const all = seenAll();
  if ((all[song.id] ?? 0) >= song.changed) return;
  for (const id of Object.keys(all)) if (!jam.list.some((s: any) => s.id === id)) delete all[id];
  all[song.id] = song.changed;
  localStorage[jamSeenKey()] = JSON.stringify(all);
  renderJams();
}
function gotJams(list: any[], key?: string) {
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
    ...jam.list.map((s: any) => {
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
      if (u && u.mentions) b.append(el('span', { className: 'badge', textContent: u.mentions, title: `${u.mentions} mentioning you` }));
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
function jamVoiceItem(s: any) {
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

// Jam events as desktop notifications while the app is in the background (#630; alerts.js jamAlertOf decides): each
// has its User settings > Notifications switch. shortcut: global switches only, a per-song one waits for Song settings (#629).
const jamShown = new Map(); // `${kind}-${song id}` -> when it last showed
function jamNotify(kind: string, on: boolean, from: number | undefined, song: { id: string; name: string }, title: string) {
  const tag = `jam-${kind}-${song.id}`;
  if (!jamAlertOf({ on, mine: from === state.me, away: away(), dnd: localStorage.dnd === '1', last: kind === 'voice' ? (jamShown.get(tag) ?? 0) : 0 })) return;
  jamShown.set(tag, Date.now());
  toast(title, '', tag, () => openSong(song.id));
}
// "Sam added a take to Riff 3" (off by default). jam.list still has the song as it was: the room's 'jams' comes after its jamSong.
function jamActivity(song: any, from: number) {
  const was = jam.list.find((s: any) => s.id === song.id);
  if (!was || song.changed <= was.changed) return; // an open's reply, or a move to the Drive (keeps the time)
  const take = song.tracks.flatMap((t: any) => t.clips).find((c: any) => c.ts === song.changed); // an upload's clip carries its time
  const what = take ? 'a take' : song.tracks.length > was.trackCount ? 'a track' : '';
  if (what) jamNotify('take', localStorage.jamTakes === 'on', from, song, `${take?.by ?? nameOf(from)} added ${what} to ${song.name}`);
}
// "Ann started jamming on Riff 3": someone came into a song's jam voice (app.js, each roster; before: the last one)
function jamVoiceJoined(before: Member[], now: Member[]) {
  if (!before.length) return; // the first roster: they were already there
  for (const m of now) {
    const song = jamVoiceSong(m.voice);
    if (song && !before.some((b) => b.id === m.id && b.voice === m.voice)) jamNotify('voice', localStorage.jamVoice !== 'off', m.id, song, `${m.name} started jamming on ${song.name}`);
  }
}
// A note that pings you (jam-notes.js; here, as it comes with any song): song is the room's (loose), from who changed it
const pingsMe = (text: string) => rules.mentionOf(['everyone', myName()]).test(text);
function notesArrived(song: any, from: number | undefined) {
  const was = jam.list.find((s: any) => s.id === song.id); // as it was (the room's 'jams' comes after its jamSong)
  if (!from || from === state.me || song.deleted || !was || song.changed <= was.changed) return; // an open's reply, a move to the Drive (keeps the time)
  for (const n of (song.comments ?? []) as { id: number; by: string; ts: number; text: string; replies?: { by: string; ts: number; text: string }[] }[]) {
    const r = n.replies?.at(-1);
    const title =
      n.ts === song.changed
        ? pingsMe(n.text) && `${n.by} mentioned you in a note on ${song.name}`
        : r?.ts === song.changed && (song.mine?.has(n.id) || pingsMe(r!.text)) && `${r!.by} replied to a note on ${song.name}`;
    if (title) jamNotify('note', true, from, song, title);
  }
}
// jam.known's entries: a file {blob, ext} or a take's dry copy {dry: key}
type Known = { blob?: string; ext?: string; dry?: string };
const sameFile = (a: Known, b: Known) => a.dry === b.dry && a.blob === b.blob;
function gotJamSong({ song, from, created }: { song: any; from?: number; created?: boolean }) {
  if (song.mine) song.mine = new Set(song.mine); // mine() asks it for every take and lane
  if (from && from !== state.me && !song.deleted) jamActivity(song, from);
  notesArrived(song, from); // a note that pings you (jam-notes.js)
  if (created && !song.deleted) jamNotify('song', localStorage.jamSongs !== 'off', from, song, `${song.by ?? nameOf(from!)} made a new song: ${song.name}`);

  // a duplicated song plays the same files: one another known song still plays stays cached
  const own = (c: Known) => ![...(jam.known as Map<string, Known[]>)].some(([id, files]) => id !== song.id && files.some((x) => sameFile(x, c)));
  if (song.deleted) {
    const gone: Known[] = (jam.known.get(song.id) ?? []).filter(own);
    if (desktop && gone.length) jamFile('forget', { clips: gone }).catch(() => {});
    jam.known.delete(song.id);
    forgetSongChat(song.id); // its chat went with it on the server
  } else {
    // files that left the song (a deleted take, a take moved to the Drive) leave the cache, and dry copies (#512) with them
    const clips: any[] = song.tracks.flatMap((t: any) => t.clips);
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
    const now: Known[] = [...clips.flatMap(filesOf).map(({ blob, ext }) => ({ blob, ext })), ...drys.map((dry) => ({ dry }))];
    const gone = (jam.known.get(song.id) ?? []).filter((c: Known) => !now.some((x) => sameFile(x, c))).filter(own);
    if (desktop && gone.length) jamFile('forget', { clips: gone }).catch(() => {});
    jam.known.set(song.id, now);
  }
  if (from === state.me && !song.deleted) markSeen(song);
  if (created && from === state.me) return clipMade?.(song) || openSong(song.id, song); // Clip that's song stays shut
  if (song.id !== jam.openId) return;
  room?.songChanged(song, from); // the open song (jam-song.js)
}
function gotJamNotice(text: string) {
  if (jam.rec?.asked && !myLock() && /record|track|take|piece|song|jam/i.test(text)) jam.rec.refused = text; // the room refused our lock
  if (!$('jam-dialog').open) return;
  const refused = jam.editWait && jam.song; // an edit of ours sent: this is its refusal (whatever its words, e.g. the edit ration)
  if (refused || /jam|record|take|track|song|tempo|bar|room is full|pass|gain|fade|piece|marker/i.test(text)) jamStatus(text);
  if (!refused) return;
  room?.editDone(true); // a refused edit: the rows back to the song as it is (only then: a track name being typed stays)
  jam.rows.clear();
  room?.renderSong();
}
function gotJamRoster() {
  renderJams();
  if (!$('jam-dialog').open) return;
  room?.renderSong();
  room?.paintTransport();
}
const editSong = (change: object) => send({ t: 'jam', do: 'edit', song: jam.song.id, ...change });
// the song's Delete, and its right-click in the Jams list (menu.js)
function askDeleteSong(s: { id: string; name: string }) {
  const shared = (jam.known.get(s.id) ?? []).some((c: Known) => c.blob && [...(jam.known as Map<string, Known[]>)].some(([id, files]) => id !== s.id && files.some((x) => x.blob === c.blob)));
  // shortcut: only songs this app has received in full (jam.known), so an unopened duplicate made before you joined isn't seen; ask the server if that bites
  ask(
    `Delete “${s.name}” and all its takes, for everyone?${shared ? ' Another song still plays some of them: those stay, and still count against the room, until removed there.' : ''}`,
    'Delete song',
    () => send({ t: 'jam', do: 'delsong', song: s.id })
  );
}
function jamLink(id: string, n: number) {
  const b = el('button', { type: 'button', className: 'link jam-link', textContent: `♫ Open at bar ${n}`, title: 'Opens the song at this bar' });
  b.onclick = async () => (room ?? (await loadRoom())).showSongAt(id, n);
  return b;
}
// a song, track or take I may delete (the servers' rule): in the song's mine (the room's list of what I made: its id, a
// take folder's take by its file); from an older server, its byKey is in state.byKeys (app.js roomKeys: my ownerKey's
// SHA-256 as this room knows it, or an older key's this install had), or older items by my name; or I'm an admin;
// a take folder: every take recorded over it too
const owns = (x: any): boolean => (jam.song?.mine ? jam.song.mine.has(x.id ?? x.blob) : x.byKey ? !!state.byKeys?.includes(x.byKey) : x.by === myName());
const mine = (x: any): boolean => desktop && (amAdmin() || (owns(x) && (x.lanes ?? []).every((l: any) => !l.by || mine(l))));

// ---------- audio files: from the local disk cache (desktop) or the room server, decoded once
// c: a file of a song ({ blob, size? })
async function fetchBlob(c: { blob?: string; size?: number }, asBlob?: boolean): Promise<any> {
  // asBlob: a Blob (one copy in memory), else the bytes
  jam.fetches++;
  const res = await fetch(`${httpBase()}/jam/blob/${encodeURIComponent(c.blob!)}?key=${encodeURIComponent(jam.key ?? '')}`);
  if (!res.ok) throw new Error((await res.json().catch(() => ({}))).error ?? `download failed (${res.status})`);
  // how far, for its region's bar (#643): by its length, else the size the song gives it
  const total = Number(res.headers.get('Content-Length')) || c.size || 0,
    parts: Uint8Array[] = [];
  let got = 0;
  jam.loading.set(c.blob, 0);
  try {
    for (const r = res.body!.getReader(); ;) {
      const { done, value } = await r.read();
      if (done) break;
      parts.push(value);
      got += value.length;
      if (total) jam.loading.set(c.blob, Math.min(1, got / total));
      transfersSoon();
    }
  } finally {
    jam.loading.delete(c.blob);
    transfersSoon();
  }
  const all = new Blob(parts as BlobPart[]);
  return asBlob ? all : new Uint8Array(await all.arrayBuffer());
}
// the e2e stubs this (scripts/e2e-lib.js assigns through set$<name>)
function set$fetchBlob(v: typeof fetchBlob) {
  // @ts-expect-error: a function declaration, replaced only by an e2e stub
  fetchBlob = v;
}
// the regions' and headers' transfer marks, at most every 100 ms
let paintAt: ReturnType<typeof setTimeout> | 0 = 0;
function transfersSoon() {
  if (paintAt) return;
  paintAt = setTimeout(() => {
    paintAt = 0;
    room?.paintTransfers();
  }, 100);
}

const waitFor = (ok: () => unknown, ms: number) =>
  new Promise<boolean>((res) => {
    const end = Date.now() + ms;
    const check = () => (ok() ? res(true) : Date.now() > end ? res(false) : setTimeout(check, 50));
    check();
  });
// A ticket over the socket (the server checks the lock, size, room and member budgets, the ration), then the bytes over HTTP
// a jam message the room answers with a jamTicket of the same req
async function roomAsk(msg: object, ms = 15000): Promise<any> {
  await waitFor(online, 60000); // reconnecting: asked once the room is back (a take's upload waits rather than fails)
  const req = jam.nextReq++;
  const answer = new Promise<any>((res, rej) => {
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
async function ticketFor(msg: object, cancelled?: () => boolean): Promise<any> {
  for (let tries = 0; ; tries++) {
    try {
      return await roomAsk({ do: 'upload', ...msg });
    } catch (e: any) {
      if (!/Slow down|uploads going/.test(e.message) || (cancelled ? cancelled() : tries >= 6)) throw e;
      jamStatus("Waiting for the room's upload limit…");
      await sleep(10000);
    }
  }
}
// file: the file main has ({ take, ext } or { blob, ext }); bytes: its bytes when read already
async function upload(song: string, meta: object, { file, bytes }: { file?: any; bytes?: Uint8Array }, progress: ((p: number) => void) | null = null): Promise<string> {
  const ticket = await ticketFor({ song, ...meta });
  if (ticket.drive) {
    // the room's Google Drive: main PUTs it there from disk (no CORS in main), then the room checks the file
    const id = await drivePut(ticket, file);
    return (await roomAsk({ do: 'uploaded', ticket: ticket.ticket, file: id }, 30000)).blob;
  }
  // a bare byte body has no Content-Type, so the desktop app's file: page needs no CORS preflight
  const body = bytes ?? (await jamFile(file.take ? 'take' : 'get', file)),
    url = `${httpBase()}/jam/${encodeURIComponent(ticket.ticket)}`;
  // how far (#643): an XHR's upload listener, which makes the browser ask first (OPTIONS): only the room server answers
  // that (state.fileMax: a room server's), so a hosted room's goes as before, its ring without a figure
  if (progress && state.fileMax)
    return new Promise<string>((ok, no) => {
      const x = new XMLHttpRequest();
      x.open('POST', url);
      x.upload.onprogress = (e) => e.total && progress(e.loaded / e.total);
      x.onload = () => {
        let out: { blob?: string; error?: string } = {};
        try {
          out = JSON.parse(x.responseText);
        } catch {}
        x.status === 200 ? ok(out.blob!) : no(new Error(out.error ?? `The upload failed (${x.status}).`));
      };
      x.onerror = () => no(new Error("Couldn't reach the room."));
      x.send(body as XMLHttpRequestBodyInit);
    });
  const res = await fetch(url, { method: 'POST', body });
  const out = await res.json().catch(() => ({}));
  if (!res.ok) throw new Error(out.error ?? `The upload failed (${res.status}).`);
  return out.blob;
}
function gotJamTicket(msg: { req: number }) {
  jam.reqs.get(msg.req)?.(msg);
}
// main PUTs a file to the ticket's Drive session; a failed PUT gives the ticket back (an empty file: no Google call)
const drivePut = (ticket: { drive: string; ticket: string }, file: object) =>
  jamFile('drive', { url: ticket.drive, ...file }).catch((e) => {
    roomAsk({ do: 'uploaded', ticket: ticket.ticket, file: '' }).catch(() => {});
    throw e;
  });
// never negative: setTimeout wraps its delay to 32 bits, so the first bounce's wait (lastBounce 0: about -Date.now()) could be weeks
const sleep = (ms: number) => new Promise((r) => setTimeout(r, Math.max(0, ms)));
if (state.jamStart) gotJams(...(state.jamStart as [any[], string])); // the welcome came while this file was loading
// User settings > Jam room: the track height a song you haven't sized starts at (jam-timeline.js heights, #745)
const hDefault = uiSegments(
  {},
  SIZES.map((k: string) => [k, k]),
  HEIGHTS[localStorage.jamTrackH] ? localStorage.jamTrackH : 'M'
);
hDefault.onchange = () => {
  localStorage.jamTrackH = hDefault.value;
  jam.hFor = null; // an open song never sized takes it now
  if (jam.song) room?.renderSong();
};
$('us-jam').append(uiRow('Default track height', "For songs you haven't sized on this device", hDefault));
// S4's global bridge, what's left of it (S6): theme.js (a classic script) reads the open song
Object.entries({
  jam: { get: () => jam }
}).forEach(([k, d]) => Object.hasOwn(globalThis, k) || Object.defineProperty(globalThis, k, { ...d, configurable: true }));

export {
  room,
  loadRoom,
  pingsMe,
  openSong,
  closeSong,
  set$fetchBlob,
  waitFor,
  SOUNDS,
  CLIPS,
  HEAD_W,
  IMPORT_MAX,
  IMPORT_MAX_LOSSY,
  INS_W,
  JAM_EXTS,
  JAM_FILE_MAX,
  JAM_FULL,
  JAM_MEMBER_MAX,
  JAM_UNPLUGGED,
  LANES,
  NOTES,
  PPQ,
  RATE,
  SONG_NOTES,
  TRACKS,
  askDeleteSong,
  bar,
  barOf,
  beat,
  canEdit,
  clips,
  drivePut,
  editSong,
  engineOn,
  fetchBlob,
  gotJamNotice,
  gotJamRoster,
  gotJamSong,
  gotJamTicket,
  gotJams,
  heldBy,
  httpBase,
  jam,
  jamFile,
  jamLink,
  jamNotify,
  jamStatus,
  jamVoiceJoined,
  jview,
  loopRange,
  markSeen,
  mine,
  myLock,
  ncall,
  othersIn,
  owns,
  punchRange,
  px,
  recorders,
  renderJams,
  roomAsk,
  sleep,
  songBusy,
  songEnd,
  songFiles,
  soundName,
  ticketFor,
  transfersSoon,
  upload
};
