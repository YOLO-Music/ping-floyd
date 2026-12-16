// ---------- the jam room's song view (state in jam.js): opening and closing a song, its own window, Jam / Mix, the
// header's fields, + Track, sharing a spot, and what a change to the open song does here (songChanged)
import './jam.js';
import { rtc } from './rtc.js';
import { desktop, state, $, roomId, send, jamWin, openDrawer, set$jamWin, popOut, dock, nameOf } from './app.js';
import { nativeMeters } from './mixer.js';
import { notice, ask } from './admin.js';
import { resetSongChat, songChatEscape, songOpened, songChatOld, songChannel } from './chat.js';
import { bounceDue, setInput } from './jam-pass.js';
import { renderSong, commitNudge, editFlush, set$editFlush, editPop, markPop, eqPop, rackPop, watchView, paintSel, editDone, inputItems, inMeter } from './jam-timeline.js';
import {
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
  seek
} from './jam-play.js';
import { together } from './together.js';
import { menu, openMenu } from './menu.js';
import { notePop, pinsEscape } from './jam-notes.js';
import { markSeen, renderJams, askDeleteSong, soundName, SOUNDS, jam, ncall, jamFile, bar, clips, barOf, jamStatus, songBusy, canEdit, px, editSong, owns } from './jam.js';
import { cacheAll } from './jam-audio.js';
import { stopRecording, checkPending } from './jam-take.js';
import { bounceSoon, bounceLate, canBounce } from './jam-bounce.js';
// Jam / Mix (#478, design #474): your own view of a song, kept on this computer and never sent (jamMix:<room>:<song>).
// Jam is the song as everyone hears it. Mix: [the clips you flipped to Dry], each playing its dry take (rules.js dry.key,
// #512: kept on its recorder's computer) for you alone (jam-play.js heard). Record goes back to Jam.
const mixKey = () => `jamMix:${roomId(state.address!)}:${jam.openId}`;
function mixFlips() {
  try {
    const v = JSON.parse(localStorage[mixKey()] ?? 'null');
    return Array.isArray(v) ? v : null;
  } catch {
    return null;
  }
}
function setMix(flips: number[] | null) {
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
$('jam-dialog').addEventListener('keydown', (e: KeyboardEvent) => {
  if (e.key.toLowerCase() !== 'x' || e.ctrlKey || e.metaKey || e.altKey || e.repeat || (e.target as Element).closest('input, select, textarea, [contenteditable], #fx-dialog, .jam-rack-pop')) return; // not while picking an effect
  if (!jam.song || $('jam-mode-mix').disabled) return;
  e.preventDefault();
  (mixFlips() ? $('jam-mode-jam') : $('jam-mode-mix')).click();
});
if (!desktop) {
  $('jam-view').title = 'Mix needs the desktop app: it plays each track through its own effects';
  $('jam-mode-mix').disabled = true;
}
// a clip (or a take in its folder) of mine whose dry take is on this computer
const hasDry = (c: any) => [c, ...(c.lanes ?? [])].some((x) => jam.dryHere.has(x.dry?.key));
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

// ---------- the song view (a dialog filling the window)
function showSong(id: string, song: any = null) {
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
    $('jam-name').value = jam.list.find((s: any) => s.id === id)?.name ?? '';
    send({ t: 'jam', do: 'open', song: id });
  }
  paintTransport();
  renderJams();
  checkPending();
}
function closeSongView() {
  if (jam.rec)
    return ask('Stop recording? The take so far is kept.', 'Stop', () => {
      stopRecording();
      $('jam-dialog').close();
    });
  $('jam-dialog').close();
}
$('jam-close').onclick = closeSongView;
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
$('jam-dialog').addEventListener('cancel', (e: Event) => {
  e.preventDefault();
  if (songChatEscape() || pinsEscape()) return;
  if (!jam.sel.size) return closeSongView();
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
$('jam-dialog').addEventListener('keydown', (e: KeyboardEvent) => {
  if (e.key !== ' ' || (e.target as Element).closest('input, select, textarea, button, [role="button"]')) return;
  e.preventDefault();
  togglePlay();
});

// gotJamSong (jam.js) for the open song: it is shown, played and bounced as it now is
function songChanged(song: any, from?: number) {
  if (song.deleted) return $('jam-dialog').close();
  const was = jam.song;
  jam.song = song;
  // MIDI your change left stale: your app bounces it; someone else's: theirs, else (no pf-host there) ours 30–45 s on (bounceLate)
  const due = bounceDue(was, song);
  if (from === state.me) bounceSoon(song, due);
  else if (from) {
    due.forEach((id) => jam.staleBy.set(id, nameOf(from)));
    if (due.length && canBounce()) bounceLate(song, due);
  }
  if (from === state.me && was && jam.addArm) {
    // + Track with an input: its track arrives armed; an edit of mine with no new track means the add was refused: forget it
    const made = song.tracks.find((t: any) => !was.tracks.some((x: any) => x.id === t.id));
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
    const placed = (s: any) => JSON.stringify(s?.tracks.map((t: any) => [t.id, t.clips.map((c: any) => [c.blob, c.start, c.in, c.length, c.comp])]).sort((a: any, b: any) => a[0] - b[0])); // by id: a reorder only remixes
    if (tempo || placed(was) !== placed(song)) browserPlay(nowPos());
    else applyMix();
  }
}
$('jam-name').onchange = () => canEdit() && jam.song && editSong({ name: $('jam-name').value });
$('jam-bpm').onchange = () => canEdit() && !songBusy() && jam.song && editSong({ bpm: Number($('jam-bpm').value) });
$('jam-beats').onchange = () => canEdit() && !songBusy() && jam.song && editSong({ beats: Number($('jam-beats').value) });
$('jam-notes').onchange = () => canEdit() && jam.song && editSong({ text: $('jam-notes').value });
$('jam-dup').onclick = () => jam.song && canEdit() && send({ t: 'jam', do: 'dupsong', song: jam.song.id }); // the copy opens (created)
$('jam-delete').onclick = () => jam.song && askDeleteSong(jam.song);
// + Track: an audio track (desktop: set up with an input and armed in one step), or an instrument track playing a
// built-in sound (its MIDI regions bounced by pf-host)
function addTrackMenu(anchor: HTMLElement) {
  if (!jam.song || !canEdit()) return;
  const add = (sound?: string, input: any = null) => {
    jam.addArm = input;
    send({ t: 'jam', do: 'addtrack', song: jam.song.id, ...(sound && { sound: { kind: sound } }) });
  };
  const inputs = desktop && !jam.rec ? inputItems(null, (i: any) => add(undefined, i), false) : [];
  if (inputs.length) jam.meter ||= setInterval(inMeter, 50); // the inputs' meters move while it's open
  openMenu(anchor, addTrackItems(add, inputs));
}
// + Track's rows, an icon on every one (#772 h): audio from an input (its dot, meter and ⚡ LL) or none, then the instruments
const addTrackItems = (add: (sound?: string) => void, inputs: any[] = []) => [
  ...(inputs.length ? [{ heading: 'Audio track' }, ...inputs, { text: 'No input', icon: 'mic-off', act: () => add() }] : [{ text: 'Audio track', icon: 'audio-lines', act: () => add() }]),
  '-',
  { heading: 'Instrument' },
  ...SOUNDS.map((k: string) => ({ text: soundName({ kind: k }), icon: k === 'drums' ? 'metronome' : 'music', act: () => add(k) }))
];
$('jam-add-track').onclick = () => addTrackMenu($('jam-add-track'));
// "Share this spot" (a marker's popover, ⚙): a chat link, jam:<song>@<bar> (chat.js shows it as jamLink), into the open
// chat (the song's own while its panel is open, else the channel or DM); the link opens the song at that bar
function shareSpot(n: number, name = '') {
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
function showSongAt(id: string, n: number) {
  if (!jam.list.some((s: any) => s.id === id)) return notice('That song is gone.');
  showSong(id);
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
const editTrack = (t: { id: number }, change: object) => send({ t: 'jam', do: 'track', song: jam.song.id, track: t.id, ...change });
export { addTrackItems, addTrackMenu, closeSongView, editTrack, findDry, hasDry, mixFlips, showSong, showSongAt, setMix, shareSpot, songChanged };
