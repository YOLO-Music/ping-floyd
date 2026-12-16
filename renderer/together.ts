// ---------- playing together (rules.js togetherOf): the room clock, a click for everyone in your voice channel, and a jam
// song played for everyone. Every app makes its own sound at the same room time; none of it goes into the call.
import './jam.js';
import { rtc } from './rtc.js';
import { clockOf, beatFrom } from './clock.js';
import { send, state, nameOf, $, el } from './app.js';
import { uiPicker } from './ui.js';
import { playsForPick } from './native-strip.js';
import { renderMixer } from './mixer.js';
import { jamVoiceSong } from './voice.js';
import { jam, jamStatus, openSong, RATE, loopRange, room, loadRoom } from './jam.js';
// the room's click for everyone, and its play for everyone (id: its starter)
type Click = { id: number; bpm: number; beats: number; at: number };
type Play = { id: number; song: string; from: number; at: number; loop?: { from: number; to: number } };
const together = {
  clock: null as { offset: number; rtt: number } | null,
  round: [] as { c: number; s: number; r: number }[],
  synced: false,
  syncedAt: 0, // { offset (ms to add to localNow), rtt }: clock.js, the quickest of a round
  click: null as Click | null,
  beat: 0,
  timer: 0,
  ctx: undefined as AudioContext | undefined,
  heard: [] as { beat: number; room: number; local: number; ahead: number }[], // the channel's click { id, bpm, beats, at }, its next beat, what was scheduled (tests)
  play: null as Play | null, // the room's play for everyone ({ id: its starter, song, from, at, loop? }), or null
  joined: false,
  was: null as string | null // a song playing for everyone, ours playing it; the Song's Plays for before it (back when it ends)
};
const ROUNDS = 8;
const localNow = () => performance.timeOrigin + performance.now(); // never jumps, unlike Date.now()
const roomNow = () => localNow() + (together.clock?.offset ?? 0);
// On joining the room and voice (and every 2 min while something plays together: clocks drift ~a few ms a minute)
function syncClock() {
  together.round = [];
  together.syncedAt = Date.now();
  send({ t: 'time', c: localNow() });
}
setInterval(() => (together.click || together.play) && syncClock(), 120000);
function gotTime(msg: { c: number; s: number }) {
  together.round.push({ c: msg.c, s: msg.s, r: localNow() });
  // the first round improves with each answer; a later one replaces the clock only once complete (never with one sample)
  if (!together.synced || together.round.length === ROUNDS) together.clock = clockOf(together.round);
  if (together.round.length < ROUNDS) send({ t: 'time', c: localNow() });
  else together.synced = true;
  paintTogether();
}
// The context time at which room time t is heard: getOutputTimestamp ties the context's clock to performance.now() at the
// speaker (output latency included); before the context has run, its current time
function ctxAt(ctx: AudioContext, t: number) {
  const p = t - (together.clock?.offset ?? 0) - performance.timeOrigin,
    o = ctx.getOutputTimestamp?.();
  return o?.performanceTime ? o.contextTime! + (p - o.performanceTime) / 1000 : ctx.currentTime + (p - performance.now()) / 1000;
}
const whose = (id: number) => (id === state.me ? 'Your' : `${nameOf(id)}'s`); // app.js nameOf

// ---------- the click for everyone: {t:'click', id, bpm, beats, at} from the room (also on joining a channel where one
// runs; without bpm: none). Played on jam-play.js's context (your output, as the song's own click): monitor only.
function gotClick(msg: Partial<Click>) {
  const k = together.click,
    bar = k ? (k.beats * 60000) / k.bpm : 0,
    d = k ? (msg.at! - k.at) / bar : 0;
  if (k && msg.bpm === k.bpm && msg.beats === k.beats && Math.abs(d - Math.round(d)) * bar < 1) return; // ours again on its own grid (a reconnect): its scheduled beats stand
  together.click = msg.bpm ? (msg as Click) : null;
  clearInterval(together.timer);
  if (together.click) {
    together.beat = beatFrom(together.click.at, together.click.bpm, roomNow()).n;
    together.timer = window.setInterval(clickTick, 50); // the 200 ms lookahead stays over 2 periods: a late tick misses no beat
    clickTick();
  } else if (!room?.jamPlaying() && !jam.rec) jam.ctx?.suspend(); // the song's context sleeps once the click stops (Play and the click resume it)
  paintTogether();
}
// every 50 ms: the beats of the next 200 ms
function clickTick() {
  const k = together.click;
  if (!k || !state.inVoice) return gotClick({});
  if (!room) return void loadRoom().catch(() => {}); // the song's context (jam-play.js ctxOf): the click starts once the jam room is in
  const ctx = (together.ctx = room.ctxOf()),
    period = 60000 / k.bpm,
    now = roomNow(); // together.ctx: the e2e checks it isn't rtc.actx (the call's)
  if (ctx.state !== 'running') {
    ctx.resume().catch(() => {});
    return;
  } // beats piled on a stopped clock would all play at once
  for (let t: number; (t = k.at + together.beat * period) < now + 200; together.beat++) {
    // missed (a busy page), deafened, or a song playing for everyone (its own Click is the one metronome): the grid goes on
    if (t < now - 5 || state.deafened || together.joined) continue;
    const at = ctxAt(ctx, t),
      src = new AudioBufferSourceNode(ctx, { buffer: jam.clicks[together.beat % k.beats ? 1 : 0] });
    src.connect(jam.clickGain);
    src.start(Math.max(ctx.currentTime, at));
    together.heard = [...together.heard.slice(-15), { beat: together.beat, room: t, local: t - (together.clock?.offset ?? 0), ahead: at - ctx.currentTime }];
  }
}
// One metronome (mixer-daw-model.md rule 6): no Click for everyone while a song plays for everyone (the jam room's Click
// follows its grid), and in a song's jam voice the click is the song's tempo and meter, sent again when they change
const PLAYING = "A song is playing for everyone: its own Click (the jam room's) is the metronome until it stops.";
function sendClick() {
  if (together.play && !together.click) return paintTogether(PLAYING); // a running one still follows the song's tempo (followSong)
  const s = jamVoiceSong(state.voice);
  const bpm = s?.bpm ?? Math.round(Number($('together-bpm').value)),
    beats = s?.beats ?? Math.round(Number($('together-beats').value));
  if (!(bpm >= 20 && bpm <= 300 && beats >= 1 && beats <= 12)) return paintTogether('Tempo 20 to 300, 1 to 12 beats a bar.');
  send({ t: 'click', bpm, beats, at: Math.round(roomNow() + 400) }); // 400 ms ahead: the room relays it to everyone first
}
$('together-go').onclick = () => (together.click ? send({ t: 'click' }) : sendClick());
$('together-chip').onclick = () => send({ t: 'click' }); // anyone stops it
// the song's tempo or meter changed (jam.js gotJams): its jam voice's click follows. shortcut: only the click's starter
// sends it again; if they left the channel it keeps the old tempo until someone restarts it
function followSong() {
  const s = jamVoiceSong(state.voice),
    k = together.click;
  if (s && k?.id === state.me && (k.bpm !== s.bpm || k.beats !== s.beats)) sendClick();
  paintTogether();
}
['together-bpm', 'together-beats'].forEach((id) => $(id).addEventListener('change', () => together.click && sendClick())); // a change is everyone's
$('together-pop').addEventListener('toggle', (e: ToggleEvent) => {
  const s = jamVoiceSong(state.voice) ?? jam.song; // the jam voice's song, else the open one
  if (e.newState === 'open' && !together.click && s) {
    $('together-bpm').value = s.bpm;
    $('together-beats').value = s.beats;
  }
  paintTogether();
});

// ---------- play for everyone: {t:'play', id, song, from, at, loop?} starts the song on every app in the voice channel at
// room time `at` (each from its own cache: pf-host or Web Audio, jam-play.js play); without song: stopped. The Song's
// Plays for is Everyone meanwhile (rtc.playsFor 'all': no track Send): through the call too would be twice and late.
function setPlaysFor(v: string) {
  if (together.joined && v !== 'all') endTogether(); // for you only: the others play on
  rtc.setPlaysFor(v);
  paintTogether();
  renderMixer();
}
function voiceChanged() {
  endTogether();
  rtc.setPlaysFor('me');
  paintTogether();
  renderMixer();
} // a pick lasts while you stay in that channel
function playForEveryone() {
  // the transport's Play while the Song plays for Everyone
  if (!state.inVoice) return jamStatus('Join a voice channel first: the song plays for everyone in it.');
  if (jam.rec || !jam.song) return;
  send({ t: 'play', song: jam.openId, from: Math.round(room?.playFrom() ?? 0), at: Math.round(roomNow() + 500), ...(jam.loop.on && { loop: { from: jam.loop.from, to: jam.loop.to } }) });
}
async function gotPlay(msg: Play) {
  if (!msg.song) return endTogether();
  const was = together.play;
  if (was && (['song', 'from', 'at', 'id'] as const).every((k) => was[k] === msg[k])) return; // the same one again (a jam voice's kept play, after a reconnect): it plays on
  const song = jam.list.find((s: { id: string }) => s.id === msg.song);
  if (!song || jam.rec || !state.inVoice) return; // a song this room doesn't have: ignored
  if (together.joined) endTogether(); // another one replaces it
  together.play = msg;
  paintTogether();
  // in the middle of editing another song (its undo history, an edit on its way, a selection): never switched under you
  const busy = $('jam-dialog').open && jam.openId && jam.openId !== msg.song && (jam.undo.length || jam.editWait || jam.sel.size);
  if (!busy) return joinPlay(msg);
  jamStatus(`${msg.id === state.me ? 'You are' : `${nameOf(msg.id)} is`} playing ${song.name} for everyone. `);
  $('jam-status').append(el('button', { type: 'button', className: 'link', textContent: 'Join', onclick: () => joinPlay(msg) }));
}
async function joinPlay(msg: Play) {
  if (together.play !== msg) return jamStatus('That song stopped playing for everyone.');
  // closed but its close event still to come (it clears openId): open it again, or that event ends this play
  if (jam.openId !== msg.song || !$('jam-dialog').open) await openSong(msg.song).catch(() => {});
  for (let i = 0; i < 100 && jam.song?.id !== msg.song; i++) await new Promise((r) => setTimeout(r, 100)); // its doc comes from the room
  if (together.play !== msg || jam.song?.id !== msg.song) return;
  together.joined = true;
  together.was ??= rtc.playsFor; // back to it when it ends (the starter's own pick is already Everyone)
  setPlaysFor('all');
  jam.loop.on = !!msg.loop; // the starter's loop: everyone wraps at the same bar
  if (msg.loop) Object.assign(jam.loop, msg.loop);
  room?.paintLoop();
  // a late join (Join pressed later, or a latecomer to a jam voice, whose room kept the play): where everyone is 300 ms from
  // now, wrapped into the loop as everyone's was
  const late = roomNow() + 300 - msg.at;
  let from = msg.from;
  if (late > 0) {
    from += (late * RATE) / 1000;
    const l = loopRange();
    if (jam.loop.on && msg.from < l.end && from >= l.end) from = l.start + ((from - l.start) % (l.end - l.start));
  }
  room?.play(Math.round(from), late > 0 ? Math.round(msg.at + late) : msg.at);
  jamStatus(`${msg.id === state.me ? 'You' : nameOf(msg.id)} started this for everyone in your voice channel: each of you plays your own copy. Stop stops it for all.`);
}
function endTogether() {
  if (!together.play) return;
  together.play = null;
  if (together.joined) room?.stopPlayback(); // not joined: what you play yourself goes on
  together.joined = false;
  if (together.was && rtc.playsFor === 'all') rtc.setPlaysFor(together.was); // unless you picked another meanwhile
  together.was = null;
  paintTogether();
  renderMixer();
}
$('leave-btn').addEventListener('click', voiceChanged);
$('jam-dialog').addEventListener('close', () => !$('jam-dialog').open && endTogether()); // open again: it moved windows

function paintTogether(error?: string) {
  const k = together.click,
    c = together.clock;
  $('together-chip').hidden = !k; // on the call bar while it runs, pulsing on the beat
  if (k) {
    $('together-chip-bpm').textContent = String(k.bpm);
    $('together-chip').ariaLabel = `Click for everyone, ${k.bpm} BPM: stop it`; // its visible number in its name
    $('together-chip').style.setProperty('--beat', `${60 / k.bpm}s`);
  }
  $('together-go').textContent = k ? 'Stop for everyone' : 'Start for everyone';
  if (k)
    (
      [
        ['together-bpm', k.bpm],
        ['together-beats', k.beats]
      ] as const
    ).forEach(([id, v]) => {
      if ($(id) !== document.activeElement) $(id).value = v;
    });
  const s = jamVoiceSong(state.voice);
  $('together-bpm').disabled = $('together-beats').disabled = !!s; // the song's grid
  $('together-go').disabled = !k && !!together.play;
  $('together-status').textContent =
    error ??
    [
      c ? `Clock in sync ±${Math.max(1, Math.ceil(c.rtt / 2))} ms.` : 'Syncing the clock…',
      k && `${whose(k.id)} click: ${k.bpm} BPM, ${k.beats}/4.`,
      s && `In this jam voice it follows ${s.name}'s tempo.`,
      together.play && PLAYING,
      'Each of you hears it on your own output, never in the call.'
    ]
      .filter(Boolean)
      .join(' ');
  playsForPick($('jam-plays-for'));
}
// the jam bar's Plays for: a picker (#733), each choice with its icon; playsForPick fills in which can be picked
$('jam-plays-for').replaceWith(
  uiPicker(
    { id: 'jam-plays-for', className: 'jam-plays-for desktop-only', ariaLabel: 'Song plays for' },
    [
      { value: 'me', label: 'Just me', icon: 'headphones' },
      { value: 'call', label: 'Into the call', icon: 'audio-lines' },
      { value: 'all', label: 'Everyone', icon: 'users' }
    ],
    rtc.playsFor
  )
);
playsForPick($('jam-plays-for'));
$('jam-plays-for').addEventListener('focus', () => playsForPick($('jam-plays-for'))); // a Low latency input added or gone since

export { whose, sendClick, syncClock, gotTime, gotClick, gotPlay, together, roomNow, setPlaysFor, voiceChanged, playForEveryone, endTogether, ctxAt, followSong };
