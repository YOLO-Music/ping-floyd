// The soundboard: the room's shared board of sounds. A page module, loaded after effects.ts (split from soundboard.js
// by job, S6 #505: cues.ts, effects.ts, this file); it re-exports their names for the files that import them from here.
import './effects.js';
import { state, $, el, nameOf, send, searchBox } from './app.js';
import type { State } from './app.js';
import { routeOutput } from './mixer.js';
import { ringing, phoneLayout } from './people.js';
import { colorOf } from './profiles.js';
import { uiFader, fromDb, gainDb } from './fader.js';
import { person } from './voice.js';
// ---------- soundboard: the room's shared board of MyInstants sounds (rules.js) ----------
// A tap sends {t:'sound'}; the room server relays it to everyone in your voice channel (you too), and each app plays
// the MP3 straight from myinstants.com in an <audio> (the site sends no CORS headers, so Web Audio would hear silence),
// routed to your chosen output like friends' voices. Search results can be previewed (only you hear them) and added.
const SOUND_MAX = 3; // playing at once; the oldest stops for a new one
const SOUND_MS = 15000; // longer sounds are cut
type Playing = HTMLAudioElement & { url: string; timer?: ReturnType<typeof setTimeout> };
type Sound = State['board'][number];
const playing = new Set<Playing>();
let soundVolume = Number.isFinite(+localStorage.soundVolume) ? Math.min(1, Math.max(0, +localStorage.soundVolume)) : 0.5;
function playSound(url: string, name: string) {
  if (playing.size >= SOUND_MAX) stopSound(playing.values().next().value!);
  const audio = Object.assign(new Audio(url), { url }) as Playing; // its own url: .src may be normalized
  audio.volume = soundVolume;
  routeOutput(audio);
  audio.onended = () => stopSound(audio);
  // shown in the soundboard only: nothing about sounds goes to chat
  audio.onerror = () => {
    if (playing.has(audio) && $('sound-dialog').open) $('sound-error').textContent = `Couldn't play ${name}.`;
    stopSound(audio);
  };
  audio.timer = setTimeout(() => stopSound(audio), SOUND_MS);
  playing.add(audio);
  audio.play().catch(() => {}); // a failed load also fires onerror
  paintPlaying();
}
function stopSound(audio: Playing) {
  playing.delete(audio);
  clearTimeout(audio.timer);
  audio.pause();
  paintPlaying();
}
const stopSounds = () => playing.forEach(stopSound);
const isPlaying = (url: string) => [...playing].some((a) => a.url === url);
// Tiles and previews show what's playing; Stop shows only then
function paintPlaying() {
  $('sound-stop').hidden = !playing.size;
  document.querySelectorAll('#sound-dialog [data-url]').forEach((b) => b.classList.toggle('playing', isPlaying(b.dataset.url!)));
  document.querySelectorAll('#sound-results .sb-preview').forEach((b) => {
    b.textContent = isPlaying(b.dataset.url!) ? '■' : '▶';
  });
}
function gotSound(msg: { from: number; url: string; name: string }) {
  if (!state.inVoice || state.deafened || person(nameOf(msg.from)).muted) return; // Mute for me covers their sounds too
  if (msg.from !== state.me && localStorage.soundBoard === 'off') return; // User settings: friends' sounds off (your own still play)
  playSound(msg.url, msg.name);
}
$('leave-btn').addEventListener('click', stopSounds);
$('deafen-btn').addEventListener('click', () => state.deafened && ringing?.tone?.disconnect()); // after its own handler flipped it (voice.js stops the sounds); a ring rings on, silent

let soundEditing = false;
function renderBoard() {
  $('sound-board').classList.toggle('editing', soundEditing);
  $('sound-edit').setAttribute('aria-pressed', soundEditing);
  $('sound-edit').textContent = soundEditing ? 'Done' : 'Edit';
  $('sound-edit').hidden = !state.board.length;
  $('sound-board').replaceChildren(
    ...state.board.map((s) => {
      const play = el('button', { type: 'button', className: 'sound-play', textContent: s.name, title: `Play ${s.name} for your voice channel` });
      play.dataset.url = s.url;
      play.onclick = () => (soundEditing ? null : send({ t: 'sound', url: s.url, name: s.name }));
      const remove = el('button', { type: 'button', className: 'sound-remove', textContent: '×', title: `Remove ${s.name} from the board` });
      remove.setAttribute('aria-label', remove.title);
      remove.onclick = () => send({ t: 'board', do: 'remove', ...s });
      const tile = el('div', { className: 'sound' }, play, remove);
      tile.style.setProperty('--c', colorOf(s.name)); // the tile's and its playing ring's color
      return tile;
    })
  );
  if (!state.board.length) {
    soundEditing = false;
    const find = el('button', { type: 'button', textContent: 'Find sounds' });
    find.onclick = () => soundTab('add');
    $('sound-board').append(el('div', { className: 'sb-empty' }, el('p', { textContent: 'No sounds yet.' }), find));
  }
  paintPlaying();
  if (shownSounds) showSounds(shownSounds); // Add / Added
}
function soundTab(tab: 'board' | 'add') {
  const add = tab === 'add';
  $('sound-tab-board').setAttribute('aria-selected', !add);
  $('sound-tab-add').setAttribute('aria-selected', add);
  $('sound-board-view').hidden = add;
  $('sound-add-view').hidden = !add;
  $('sound-error').textContent = '';
  if (add) {
    if (soundQuery === null) findSounds(''); // MyInstants' top list
    if (!phoneLayout.matches) $('sound-search').focus(); // a phone keyboard would cover the results
  }
}
$('sound-tab-board').onclick = () => soundTab('board');
$('sound-tab-add').onclick = () => soundTab('add');
$('sound-edit').onclick = () => {
  soundEditing = !soundEditing;
  renderBoard();
};

const soundCache = new Map<string, Sound[]>(); // search -> results, for this session
let soundQuery: string | null = null;
let shownSounds: Sound[] | null = null; // the results on screen
function findSounds(q: string) {
  soundQuery = q;
  $('sound-error').textContent = '';
  if (soundCache.has(q)) return showSounds(soundCache.get(q)!);
  shownSounds = null;
  $('sound-results').replaceChildren(el('li', { className: 'hint', textContent: 'Searching…' }));
  send({ t: 'sounds', q });
}
function gotSounds(msg: { q: string; results?: Sound[]; error?: string }) {
  if (msg.results) soundCache.set(msg.q, msg.results);
  if (msg.q !== soundQuery || !$('sound-dialog').open) return;
  if (!msg.results) {
    shownSounds = null;
    $('sound-results').replaceChildren();
    $('sound-error').textContent = msg.error;
    return;
  }
  showSounds(msg.results);
}
function showSounds(results: Sound[]) {
  shownSounds = results;
  if (!results.length) return $('sound-results').replaceChildren(el('li', { className: 'hint', textContent: 'No sounds found.' }));
  $('sound-results').replaceChildren(
    ...results.map((s) => {
      const added = state.board.some((b) => b.url === s.url);
      const preview = el('button', { type: 'button', className: 'sb-preview', textContent: '▶', title: `Preview ${s.name} (only you hear it)` });
      preview.dataset.url = s.url;
      preview.setAttribute('aria-label', preview.title);
      preview.onclick = () => (isPlaying(s.url) ? [...playing].filter((a) => a.url === s.url).forEach(stopSound) : playSound(s.url, s.name));
      const add = el('button', { type: 'button', className: added ? 'sb-add added' : 'sb-add', textContent: added ? '✓ Added' : '+ Add', disabled: added, title: `Add ${s.name} to the board` });
      add.setAttribute('aria-label', add.title);
      add.onclick = () => {
        add.disabled = true;
        send({ t: 'board', do: 'add', ...s });
      };
      return el('li', {}, preview, el('span', { textContent: s.name, title: s.name }), add);
    })
  );
  paintPlaying();
}
$('sound-btn').onclick = () => {
  $('sound-search').value = '';
  soundFader.set(gainDb(soundVolume));
  soundEditing = false;
  soundQuery = null;
  shownSounds = null;
  renderBoard();
  $('sound-dialog').showModal(); // first: a closed dialog's search box can't take focus
  soundTab(state.board.length ? 'board' : 'add'); // an empty board: straight to finding some
};
$('sound-dialog').addEventListener('close', () => {
  soundEditing = false;
});
// the soundboard's volume, only for you (its label in index.html)
const soundFader = uiFader({
  label: 'Soundboard volume',
  value: gainDb(soundVolume),
  oninput: (db) => {
    soundVolume = fromDb(db);
    localStorage.soundVolume = soundVolume;
    playing.forEach((a) => {
      a.volume = soundVolume;
    });
  }
});
document.querySelector('.sound-volume')!.append(soundFader.node);
$('sound-stop').onclick = stopSounds;
searchBox(
  $('sound-search'),
  () => {
    const q = $('sound-search').value.trim().toLowerCase();
    findSounds(q.length >= 2 ? q : '');
  },
  600
);

export { gotSound, gotSounds, renderBoard, stopSounds, playing };
export { playCue, stateCue, cueRest, cueCtx, soundHas, soundPut, set$cueCtx, set$customBuf, set$soundHas } from './cues.js';
export { bethParty, chocoParty, babyFanfare, magicParty, magicMini } from './effects.js';
