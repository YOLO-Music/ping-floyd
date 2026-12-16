// My ears: what you hear of each friend in your call (the mixer's My ears strips, the popover from a call tile or voice
// row), and their delay graph in it. Split from voice.ts by job; voice.ts re-exports its names. A page module.
import { rtc } from './rtc.js';
import { $, el, state, setToggle } from './app.js';
import { drawMeter } from './mixer.js';
import { paintAvatar, styleName, NAME_COLORS, profiles, colorOf, openPerson, phoneLayout } from './people.js';
import { uiFader, fromDb, gainDb } from './fader.js';
import { person, setPerson, sameVoice, voiceRows } from './voice.js';
import type { Member } from './app.js';
// ---------- my ears: what you hear of each friend in your call, their voice and their instrument apart (owner: "can someone
// click on me and independently adjust?"). One builder, two places: the mixer's My ears strip (a compact strip per friend)
// and a quick popover from their call tile or voice row. Saved by name (setPerson); applyVolume does the rest, so Deafen
// still wins and the iPhone's gain path and share sound stay as they were. In dB up to 0 (fader.js): no boost (see Your own mix in CLAUDE.md).
type Kind = 'voice' | 'instrument';
const EAR: Record<Kind, { label: string; vol: 'volume' | 'guitarVolume'; mute: 'muted' | 'guitarMuted'; is: (m: any) => boolean }> = {
  voice: { label: 'Voice', vol: 'volume', mute: 'muted', is: (m) => !m.guitar },
  instrument: { label: 'Instrument', vol: 'guitarVolume', mute: 'guitarMuted', is: (m) => m.guitar }
};
const SILENT = { peak: -100, rms: -100 };
// their received stream of that kind (state.media entries with a meter: a voice or their instrument track)
const earMedia = (id: number, kind: Kind) => [...state.media.values()].find((m) => m.peerId === id && m.meter && EAR[kind].is(m));
// one fader: the label, a mute lamp, the fader with its dB and under it the live level of what they send (before your fader).
// strip (the mixer's Friends view): a column like an input strip's, the label and dB over a meter and a strip fader, Mute under
function earChannel(id: number, name: string, kind: Kind, strip = false) {
  const k = EAR[kind],
    what = `${name}'s ${k.label.toLowerCase()}`;
  const f = uiFader({ kind: strip ? 'strip' : 'row', label: `${what} volume`, oninput: (db: number) => setPerson(name, { [k.vol]: fromDb(db), [k.mute]: false }) });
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
type Chan = ReturnType<typeof earChannel>;
const earChannels = (m: Member, strip = false) => (['voice', ...(earMedia(m.id, 'instrument') ? ['instrument'] : [])] as Kind[]).map((k) => earChannel(m.id, m.name, k, strip));
// what a rebuild depends on: who, their name and picture, and whether they send an instrument
const earKey = (list: Member[]) => list.map((m) => [m.id, m.name, state.pics.get(m.id)?.length, !!earMedia(m.id, 'instrument')].join(':')).join();
const bandOf = (m: Member) => NAME_COLORS[profiles.get(m.id)?.color ?? ''] ?? colorOf(m.name); // as the card's band
let ears: { key: string | null; chans: Chan[] } = { key: null, chans: [] },
  earPop: { id: number | null; key: string | null; chans: Chan[] } = { id: null, key: null, chans: [] };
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
function openEars(id: number, from: HTMLElement | null = null) {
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
function placeEars(from: HTMLElement | null) {
  const d = $('ears-pop'),
    on = !!from && !phoneLayout.matches;
  d.classList.toggle('anchored', on);
  if (!on) {
    d.style.left = d.style.top = '';
    return;
  } // the last anchored place must not stick
  const r = from!.getBoundingClientRect(),
    w = d.offsetWidth,
    h = d.offsetHeight,
    fit = (v: number, room: number) => Math.min(Math.max(8, v), room - 8);
  const top = r.bottom + 8 + h <= innerHeight - 8 ? r.bottom + 8 : r.top - 8 - h >= 8 ? r.top - 8 - h : r.top + r.height / 2 - h / 2;
  d.style.left = `${fit(r.left + r.width / 2 - w / 2, innerWidth - w)}px`;
  d.style.top = `${fit(top, innerHeight - h)}px`;
}
let earsAt = 0;
function drawEars(now: number) {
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
  openPerson(id!);
};

// their delay over the last 60 s in the popover (#747), so a spike lines up with what was happening; its tooltip the parts
function drawPing() {
  const log = (state.latencyLog.get(earPop.id!) ?? []).filter((s) => Date.now() - s.t <= 60000);
  $('ears-ping').hidden = !$('ears-pop').open || log.length < 2;
  if ($('ears-ping').hidden) return;
  const now = Date.now(),
    all = log.map((s) => s.ms),
    top = Math.max(50, ...all); // a 50 ms floor keeps small wobbles small
  $('ears-ping-line').setAttribute('points', log.map((s) => `${(120 - (now - s.t) / 500).toFixed(1)},${(19 - (s.ms / top) * 18).toFixed(1)}`).join(' '));
  $('ears-ping').querySelector('svg').ariaLabel = `Last 60 s: low ${Math.min(...all)}, high ${Math.max(...all)} ms`;
  $('ears-ping-ms').textContent = `${all.at(-1)} ms`;
  $('ears-ping-ms').title = voiceRows.get(earPop.id!)?.latency.title ?? '';
}

function set$ears(v: typeof ears) {
  return (ears = v);
}
export { renderEars, openEars, showEars, drawPing, ears, set$ears, earPop };
