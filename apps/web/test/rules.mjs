// The web app's pure rules (no browser): which cue a change asks for, a friend's delay and bars, the jam tip's average.
// phone.mjs runs them first (`rules(check)`); `node apps/web/test/rules.mjs` runs them alone.
import { readdirSync, readFileSync } from 'node:fs';
import { stateCue, blipAllowed, diffVoice } from '../src/cue-rules.js';
import { delayOf, bars, average } from '../src/delay-math.js';
import { ride, AUTO } from '../src/autolevel.js';
import { wanted } from '../src/lite-rules.js';
import { launchNote } from '../src/whats-new.js';
import { joined, forgotten } from '../src/room-rules.js';
import { pictureShelf } from '../src/pictures.js';

// ADR-027: a screen arranges the controls in src/ui/, it doesn't build its own. Buttons, chips and text fields are the
// browser's own elements, styled by class in ui/controls.css and style.css.
const OWN = [/type="range"/, /class="segment/, /class="switch-row/, /<dialog/];
const SRC = new URL('../src/', import.meta.url);

export function rules(check) {
  const built = readdirSync(SRC).filter((f) => f.endsWith('.svelte')).flatMap((f) => OWN.filter((r) => r.test(readFileSync(new URL(f, SRC), 'utf8'))).map((r) => `${f}: ${r.source}`));
  check('no screen builds its own slider, segments, switch or dialog (ui/ has them)', built.length === 0, built.join(', '));
  const off = { muted: false, deafened: false };
  check('cues: Mute, Unmute, Deafen and Undeafen each ask for their own blip; Deafen wins when both change', stateCue(off, { ...off, muted: true }) === 'mute' && stateCue({ ...off, muted: true }, off) === 'unmute' && stateCue(off, { muted: true, deafened: true }) === 'deafen' && stateCue({ muted: true, deafened: true }, { muted: true, deafened: false }) === 'undeafen' && stateCue(off, off) === null);
  check('cues: none while deafened (Deafen itself excepted) and none with the switch off', !blipAllowed('mute', true, true) && blipAllowed('deafen', true, true) && blipAllowed('undeafen', false, true) && !blipAllowed('mute', false, false));
  const d = diffVoice([1, 2], [2, 3]);
  check('cues: who joined and who left the channel', d.joined.join() === '3' && d.left.join() === '1');
  check("a friend's delay: RTT/2 + the buffer + one 10 ms packet", delayOf(20, false) === 20 && delayOf(21, false) === 21 && delayOf(20, true) === 80);
  check('delay bars: 3 up to 80 ms, 2 up to 150, then 1', bars(80) === 3 && bars(81) === 2 && bars(150) === 2 && bars(151) === 1);
  check("the jam tip's average passes 50 ms only on the 2-minute average", average([{ ms: 40 }, { ms: 60 }]) === 50 && average([]) === 0 && average([{ ms: 40 }, { ms: 70 }]) > 50);
  const many = Array.from({ length: 12 }, (_, i) => `r${i}`);
  check('other rooms: every saved room but the one on screen, at most 9, never one that refused, none out of a room', wanted(many, 'r1', new Set(['r0'])).join() === many.slice(2, 11).join() && wanted(many, null, new Set()).length === 0 && wanted(['a', 'b'], 'a', new Set()).join() === 'b');
  check("What's new: a pill after an update, quiet on a first visit, nothing for a dev build or the same build", launchNote('b2', 'b1') === 'pill' && launchNote('b2', undefined) === 'store' && launchNote('dev', 'b1') === '' && launchNote('b2', 'b2') === '' && launchNote(undefined, 'b1') === '');
  const old = joined([], 'jam', 'old', 1);
  const again = joined(old, 'jam', 'old', 5);
  check("your rooms: joining again never makes the saved password newer; another one is", again[0].t === 5 && again[0].p === 1 && joined(again, 'jam', '', 6)[0].password === 'old' && joined(again, 'jam', '', 6)[0].p === 1 && joined(again, 'jam', 'new', 7)[0].p === undefined && joined(again, 'jam', 'new', 7).length === 1);
  check('your rooms: more than 10 are kept (how many is pf-core\'s), and a forget is noted once, the newest first', joined(many.map((address, t) => ({ address, password: '', t })), 'new', '', 99).length === 13 && JSON.stringify(forgotten([{ address: 'a', t: 1 }, { address: 'b', t: 2 }], 'a', 3)) === '[{"address":"a","t":3},{"address":"b","t":2}]');
  const shelf = pictureShelf();
  const chat = (...keys) => ({ channels: [{ messages: keys.map((src) => ({ image: { src } })), pins: [] }], songs: [], dms: [], emoji: [], stickers: null });
  const srcs = (v) => v.channels[0].messages.map((m) => m.image.src).join();
  const [seen, later] = [chat('1', '2'), chat('1', '2')];
  shelf('chat', seen, [['1', 'data:a'], ['2', 'data:b']]);
  shelf('chat', later, []);
  check('pictures: a change brings none, and the keys are still their pictures', srcs(seen) === 'data:a,data:b' && srcs(later) === 'data:a,data:b');
  check('pictures: one no view model uses any more is let go, each view model holding its own', shelf('chat', chat('2'), []) === 1 && shelf('people', { members: [{ pic: '1' }], offline: [{ pic: null }] }, [['1', 'data:p']]) === 1 && srcs(chat('2')) === '2' && shelf('chat', chat('2'), []) === 1);
  // auto level (#1244): target -20 dBFS, -12 to +24 dB, 3 dB/s up, 12 dB/s down, hold below -45 dBFS
  check('auto level: too quiet rises at 3 dB a second, never past the gap to the target', ride(0, -30, 1) === 3 && ride(0, -21, 1) === 1 && ride(0, -20, 1) === 0);
  check('auto level: too loud falls at 12 dB a second, never past the target', ride(0, -10, 1) === -10 && ride(0, -10, 0.5) === -6 && ride(0, -18, 1) === -2);
  check('auto level: holds below -45 dBFS, and with no level at all', ride(5, -46, 1) === 5 && ride(5, -Infinity, 1) === 5 && ride(5, NaN, 1) === 5);
  check('auto level: stays inside -12 to +24 dB', ride(23.5, -44, 1) === AUTO.max && ride(-11.5, -2, 1) === AUTO.min && ride(24, -44, 1) === 24);
}

if (import.meta.url === `file://${process.argv[1]}`) {
  let failed = 0;
  rules((name, ok) => (console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}`), ok || failed++));
  process.exit(failed ? 1 : 0);
}
