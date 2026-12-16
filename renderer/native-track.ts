// The backing track (native guitar) and the Song strip, split from native-strip.ts (its importers still import these from
// there). A page module importing app.js's names; nothing here runs at load.
import './app.js';
import { rtc } from './rtc.js';
import { state, el } from './app.js';
import { renderMixer } from './mixer.js';
import { jam } from './jam.js';
import { setPlaysFor } from './together.js';
import { uiFader, fromDb, gainDb } from './fader.js';
import { nativeState } from './native-strip.js';
// ---------- backing track (native guitar)
// A song to play along to, picked in main's file dialog and played by pf-host after the rack: on your monitor outputs,
// and in the call delayed by your interface's round trip (a few ms), so friends hear it in time with your playing ("In sync").
let trackLines: (() => void)[] = []; // refresh the time, position and sync readout from pf-host's track events (4x a second)
const clock = (s: number) => `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, '0')}`;
async function trackDo(args: Record<string, unknown>, file = false) {
  try {
    nativeState.track = await window.pingFloyd.native.call(file ? 'trackFile' : 'track', args);
    nativeState.note = '';
  } catch (e) {
    nativeState.note = (e as Error).message;
  }
  renderMixer();
}
// The Song's Plays for (rtc.playsFor), the same picker in the Song strip and the jam bar (#jam-plays-for): Into the call
// needs pf-host (it delays the song by your interface's round trip, a few ms), Everyone needs a voice channel
// sel: a select, or a uiPicker (its options an array)
function playsForPick(sel: HTMLElement & { value: string; options: { value: string; desc?: string; disabled?: boolean }[] }) {
  const opts = [
    ['me', 'Just me', 'Only you hear the song'],
    ['call', 'Into the call', rtc.nativeUsers ? "Friends hear your copy through the call, delayed by your interface's round trip (a few ms), in line with your playing" : 'Needs a Low latency input'],
    ['all', 'Everyone', state.inVoice ? 'Each app in your voice channel plays its own copy, in sync: Play starts it for all' : 'Join a voice channel first']
  ];
  const off = (value: string) => (value === 'call' && !rtc.nativeUsers) || (value === 'all' && !state.inVoice);
  // the jam bar's is a uiPicker (#733): its options' descriptions say what enables each, read when it opens
  if (sel.matches('.ui-picker')) sel.options.forEach((o, i) => Object.assign(o, { desc: opts[i][2], disabled: off(o.value) }));
  // a select: rebuilt only when its options change (each title says what enables it): jams broadcasts repaint the open one
  else if (sel.dataset.opts !== JSON.stringify(opts)) {
    sel.dataset.opts = JSON.stringify(opts);
    sel.replaceChildren(...opts.map(([value, text, title]) => el('option', { value, textContent: text, title, disabled: off(value) })));
  }
  if (sel.value !== rtc.playsFor) sel.value = rtc.playsFor;
  sel.dataset.v = rtc.playsFor; // style.css: Everyone tints it
  sel.title = `The song plays for: ${opts.find(([v]) => v === rtc.playsFor)?.[2]}`;
  sel.onchange = () => {
    setPlaysFor(sel.value);
  };
  return sel;
}
// The Song strip: pf-host's track bus, the jam song (while one is open) or a backing track, and who it plays for
function songStrip() {
  const pick = playsForPick(el('select', { className: 'tape', ariaLabel: 'Song plays for' }));
  const low = rtc.inputs.some((x) => x.type === 'guitar'); // the backing track plays in pf-host
  const sync = el('span', {
    className: 'track-sync',
    title: 'Friends get the song this much later, the time your playing takes to come back through your interface and plug-ins, so it lines up with you'
  });
  const synced = rtc.playsFor === 'call' && nativeState.track?.syncMs != null; // pf-host delays it by your interface's round trip (a few ms)
  const line = () => {
    sync.textContent = `In sync (+${nativeState.track?.syncMs?.toFixed(1)} ms)`;
  };
  if (synced) {
    line();
    trackLines.push(line);
  } // at once: a paused track sends no events
  return el(
    'section',
    { className: 'strip song', ariaLabel: 'Song' },
    el('div', { className: 'strip-head' }, el('b', { textContent: 'Song' })),
    el(
      'div',
      { className: 'strip-top' },
      ...(jam.song ? [el('p', { className: 'hint', textContent: `Jam song: ${jam.song.name}` })] : []),
      low ? trackStrip() : el('p', { className: 'hint', textContent: 'A backing track plays with a Low latency input.' }),
      el('label', { className: 'strip-in' }, el('b', { className: 'ins-label', textContent: 'FOR' }), pick),
      ...(synced ? [sync] : []),
      ...(rtc.playsFor === 'all' && nativeState.track?.loaded
        ? [el('p', { className: 'hint', textContent: 'Everyone plays the jam song; your backing track stays yours (Into the call sends it).' })]
        : [])
    )
  );
}
function trackStrip() {
  const t = nativeState.track,
    button = (props: Record<string, unknown>, text: string) => el('button', { type: 'button', textContent: text, ...props });
  if (!t?.loaded) {
    return el(
      'div',
      { className: 'strip-track' },
      el(
        'div',
        { className: 'track-controls' },
        button(
          {
            className: 'slot-add',
            ariaLabel: 'Load a backing track',
            title: 'A song to play along to (WAV, AIFF, FLAC, Ogg or MP3): its Plays for says who hears it',
            onclick: () => trackDo({}, true)
          },
          '+ Backing track'
        )
      )
    );
  }
  const name = button({ className: 'track-name', ariaLabel: 'Change the backing track', title: `${t.name}: click to pick another song`, onclick: () => trackDo({}, true) }, t.name);
  const play = button({ className: 'track-btn', ariaLabel: 'Backing track play', title: t.playing ? 'Pause' : 'Play', onclick: () => trackDo({ play: !t.playing }) }, t.playing ? '❚❚' : '▶');
  play.setAttribute('aria-pressed', !!t.playing);
  const loop = button({ className: 'track-btn', ariaLabel: 'Backing track loop', title: 'Play it again from the start when it ends', onclick: () => trackDo({ loop: !t.loop }) }, '⟳');
  loop.setAttribute('aria-pressed', !!t.loop);
  const remove = button({ className: 'track-btn', ariaLabel: 'Remove the backing track', title: 'Remove', onclick: () => trackDo({ unload: true }) }, '×');
  const seek = el('input', { type: 'range', className: 'track-seek', min: 0, max: t.dur || 0, step: 0.1, value: t.pos, ariaLabel: 'Backing track position' });
  const time = el('span', { className: 'track-time', ariaHidden: 'true' });
  let dragging = false;
  seek.oninput = () => {
    dragging = true;
    time.textContent = `${clock(+seek.value)} / ${clock(t.dur)}`;
  };
  seek.onchange = () => {
    dragging = false;
    trackDo({ seek: +seek.value });
  };
  // its level for you and for friends
  const volume = uiFader({
    kind: 'compact',
    label: 'Backing track volume',
    value: gainDb(t.volume),
    oninput: (db: number) => window.pingFloyd.native.call('track', { volume: fromDb(db) }).catch(() => {})
  });
  trackLines.push(() => {
    const now = nativeState.track;
    if (!now?.loaded || dragging) return;
    seek.max = now.dur;
    seek.value = now.pos;
    time.textContent = `${clock(now.pos)} / ${clock(now.dur)}`;
    seek.setAttribute('aria-valuetext', `${clock(now.pos)} of ${clock(now.dur)}`);
  });
  return el(
    'div',
    { className: 'strip-track', role: 'group', ariaLabel: 'Backing track' },
    el('div', { className: 'strip-in' }, el('b', { className: 'ins-label', textContent: 'TRACK' }), name),
    el('div', { className: 'track-controls' }, play, loop, time, remove),
    seek,
    el('label', { className: 'track-vol', title: 'Volume' }, el('span', { ariaHidden: 'true', textContent: 'VOL' }), volume.node)
  );
}

function set$trackLines(v: (() => void)[]) {
  return (trackLines = v);
}

export { trackLines, set$trackLines, clock, songStrip, playsForPick };
