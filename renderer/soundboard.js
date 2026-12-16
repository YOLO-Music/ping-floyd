// Sounds: join/leave cues, the Beth easter egg, the soundboard.
// A page module importing app.js's names (index.html's order; load-time code uses only earlier files).
// ---------- join / leave sounds ----------
// While you're in voice: a knock on a wooden door when someone joins, a door shutting when someone leaves. Made here
// with Web Audio (no sound files), in their own AudioContext so they go to your chosen output like friends' voices.
import './voice.js';
import './msg-sound.js';
import { magicLook } from './magic.js';
import { state, $, el, nameOf, send, searchBox } from './app.js';
import { jamTaking } from './native-strip.js';
import { routeOutput } from './mixer.js';
import { paintSwitches, reducedMotion } from './chat.js';
import { ringing, RING_MS, phoneLayout } from './people.js';
import { colorOf } from './profiles.js';
import { uiFader, fromDb, gainDb } from './fader.js';
import { person } from './voice.js';
import { msgSoundKind, uhoh } from './msg-sound.js';
let cueCtx = null,
  cueIdle = 0,
  cueUntil = 0, // the latest a playing cue still sounds
  fanfareEnd = 0; // cueCtx time the last chat effect's fanfare ends
function playCue(kind, ctx) {
  let t = 0;
  if (!ctx) {
    ctx = cueCtx ??= new AudioContext();
    if (state.outputId && ctx.sinkId !== state.outputId) ctx.setSinkId?.(state.outputId).catch(() => {});
    ctx.resume();
    // two chat effects at once (#735): the second's fanfare waits for the first's, else the two sound as one
    if (kind === 'beth' || kind === 'choco') fanfareEnd = (t = Math.max(ctx.currentTime + 0.03, fanfareEnd)) + 1.3;
    cueRest((kind === 'choco' || kind.startsWith('mw-') ? 4000 : kind.startsWith('baby') ? 3000 : 2000) + Math.max(0, t - ctx.currentTime) * 1000);
  }
  t ||= ctx.currentTime + 0.03;
  if (kind === 'ring') return ringtone(ctx, t);
  if (kind === 'beth') fanfare(ctx, t);
  else if (kind === 'choco') {
    fanfare(ctx, t);
    slurp(ctx, t + 1.2);
    splatSound(ctx, t + 2.6);
  } else if (kind === 'babyOn') {
    lullaby(ctx, t);
    giggle(ctx, t + 1.5);
  } else if (kind === 'babyOff') {
    waah(ctx, t);
    tada(ctx, t + 1);
  } else if (kind === 'message') msgCue(ctx, t);
  else if (kind.startsWith('mw-'))
    MW_SOUNDS[kind.slice(3)]?.(ctx, t); // magic words (#721)
  else if (STATE_CUES[kind]) STATE_CUES[kind].forEach((freq, i) => blip(ctx, t + i * 0.09, freq));
  else if (kind === 'join') [0, 0.16, 0.31].forEach((at, i) => thump(ctx, t + at, { freq: 170, decay: 0.09, band: 900, gain: [0.5, 0.42, 0.47][i] }));
  else {
    thump(ctx, t, { freq: 75, drop: 0.6, decay: 0.32, band: 260, gain: 0.7 }); // the door hits the frame
    thump(ctx, t + 0.075, { freq: 420, decay: 0.035, band: 3200, q: 6, gain: 0.18 }); // the latch
  }
}
// Mute, unmute, deafen, undeafen, disconnect: short soft blips (so a hotkey, pedal or the tray gives feedback with the window hidden).
// Push-to-talk makes none (it doesn't go through toggleMute): a blip on every press would nag, and Discord's is off by default too.
const STATE_CUES = { mute: [660, 440], unmute: [440, 660], deafen: [440, 294, 220], undeafen: [220, 294, 440], disconnect: [494, 330, 247] };
// Deafened hears only the deafen cue itself
function stateCue(kind) {
  if (localStorage.soundMute !== 'off' && (state.inVoice || kind === 'disconnect') && (!state.deafened || kind === 'deafen') && !jamTaking()) playCue(kind); // never into a take (a speaker blip reaches the mic)
}
// One idle timer for every cue: a later one must not cut an earlier one short (the fanfare is ~1.5 s, a ring 20 s). No
// audio clock left running for chat-only readers.
function cueRest(ms = 2000) {
  cueUntil = Math.max(cueUntil, Date.now() + ms); // a short cue after the long chocolate milk one doesn't cut its gurgle
  clearTimeout(cueIdle);
  cueIdle = setTimeout(() => {
    if (!state.inVoice && !ringing) cueCtx?.suspend();
  }, cueUntil - Date.now());
}
// A friend ringing you (people.ts ring): a soft two-note trill every 3 s for RING_MS, scheduled at once on one gain, which
// stopRing disconnects
function ringtone(ctx, t) {
  const out = new GainNode(ctx);
  out.connect(ctx.destination);
  for (let at = 0; at < RING_MS / 1000; at += 3) for (let i = 0; i < 10; i++) blip(ctx, t + at + i * 0.1, i % 2 ? 831 : 659, out);
  return out;
}
// The message sound by the saved choice (msg-sound.js): Uh-oh, Classic's soft two-note ping, or the person's own file
let customBuf = null,
  soundHas = false; // the decoded file; whether this device has one
function msgCue(ctx, t) {
  const kind = msgSoundKind(localStorage.msgSoundKind, soundHas);
  if (kind === 'classic')
    [
      [0, 880],
      [0.08, 1320]
    ].forEach(([at, freq]) => blip(ctx, t + at, freq));
  else if (kind === 'custom') customCue(ctx, t);
  else uhoh(ctx, t);
}
function playBuf(ctx, t) {
  const g = new GainNode(ctx, { gain: 0.5 });
  g.connect(ctx.destination);
  const s = new AudioBufferSourceNode(ctx, { buffer: customBuf });
  s.connect(g);
  s.start(t);
}
async function customCue(ctx, t) {
  if (!customBuf) await loadCustom(ctx);
  if (customBuf) playBuf(ctx, Math.max(t, ctx.currentTime));
  else uhoh(ctx, ctx.currentTime + 0.03); // a file that won't decode: Uh-oh
}
// The custom sound lives in IndexedDB on this device only ({name, bytes}); never localStorage (size), never synced or sent
const soundDb = () =>
  new Promise((ok, no) => {
    const r = indexedDB.open('pf-sound', 1);
    r.onupgradeneeded = () => r.result.createObjectStore('kv');
    r.onsuccess = () => ok(r.result);
    r.onerror = () => no(r.error);
  });
async function soundGet() {
  try {
    const db = await soundDb();
    return await new Promise((ok) => {
      const q = db.transaction('kv').objectStore('kv').get('msg');
      q.onsuccess = () => ok(q.result);
      q.onerror = () => ok(undefined);
    }).finally(() => db.close());
  } catch {
    return undefined;
  }
}
async function soundPut(rec) {
  const db = await soundDb();
  await new Promise((ok, no) => {
    const tx = db.transaction('kv', 'readwrite');
    tx.objectStore('kv').put(rec, 'msg');
    tx.oncomplete = ok;
    tx.onerror = () => no(tx.error);
  }).finally(() => db.close());
}
async function loadCustom(ctx) {
  const rec = await soundGet();
  try {
    customBuf = rec ? await ctx.decodeAudioData(rec.bytes.slice(0)) : null;
  } catch {
    customBuf = null;
  }
  return rec;
}
soundGet().then((rec) => {
  soundHas = !!rec;
  if (rec?.name) $('us-snd-note').textContent = `Using ${String(rec.name).slice(0, 80)}. It stays on this device only.`;
  if (typeof paintSwitches === 'function') paintSwitches();
});

// A sine with a 5 ms attack and a quick decay (the message sound: chat.js raise)
function blip(ctx, t, freq, to = ctx.destination) {
  const g = new GainNode(ctx, { gain: 0 });
  g.gain.setValueAtTime(0, t);
  g.gain.linearRampToValueAtTime(0.12, t + 0.005);
  g.gain.exponentialRampToValueAtTime(0.0001, t + 0.25);
  const o = new OscillatorNode(ctx, { frequency: freq });
  o.connect(g).connect(to);
  o.start(t);
  o.stop(t + 0.3);
}
// Ta-ta-ta-taaa: a C major arpeggio on soft brass, quiet, ~1.5 s
function fanfare(ctx, t) {
  for (const [at, freq, len] of [
    [0, 523.25, 0.12],
    [0.13, 659.25, 0.12],
    [0.26, 783.99, 0.12],
    [0.39, 1046.5, 0.9]
  ])
    brass(ctx, t + at, freq, len);
}
// One soft brass note: two detuned saws through a low-pass
function brass(ctx, t, freq, len, gain = 0.08) {
  const g = new GainNode(ctx, { gain: 0 });
  g.gain.setValueAtTime(0, t);
  g.gain.linearRampToValueAtTime(gain, t + 0.02);
  g.gain.exponentialRampToValueAtTime(0.0001, t + len + 0.15);
  const lp = new BiquadFilterNode(ctx, { type: 'lowpass', frequency: 2400 });
  lp.connect(g).connect(ctx.destination);
  for (const detune of [-8, 8]) {
    const o = new OscillatorNode(ctx, { type: 'sawtooth', frequency: freq, detune });
    o.connect(lp);
    o.start(t);
    o.stop(t + len + 0.2);
  }
}

// ---------- chat effects (beth.js chatEffects: a message setting off several plays them all, layered) ----------
// over everything, a modal (top layer) included
const overTop = (layer) => ([...document.querySelectorAll('dialog[open]')].pop() ?? document.body).append(layer);
// n bits flying out, each on its own CSS animation from a random place, delay, drift (--dx) and spin (--r); paint gives
// each its look: the rainbow party's confetti, chocolate milk's splats
function burst(layer, n, paint) {
  for (let i = 0; i < n; i++) {
    const bit = el('i');
    bit.style.left = `${Math.random() * 100}%`;
    bit.style.animationDelay = `${Math.random() * 0.4}s`;
    bit.style.setProperty('--dx', `${(Math.random() - 0.5) * 200}px`);
    bit.style.setProperty('--r', `${(Math.random() - 0.5) * 1440}deg`);
    paint(bit, i);
    layer.append(bit);
  }
}
// ---------- Beth is gay ----------
// A running joke Beth loves (BETH in beth.js): a live message saying so gets a rainbow, and everyone looking gets
// confetti, a banner and a fanfare (not while deafened), at most every 10 s. All of it is removed after 3 s. text: the
// room's /ee phrase that set it off, for the banner (admin-typed: textContent only).
let bethAt = 0;
function bethParty(li, text) {
  if (li) li.classList.add('beth'); // false: it arrived in another channel
  if (document.hidden || Date.now() - bethAt < 10000) return;
  bethAt = Date.now();
  const party = el('div', { className: 'beth-party' }, el('div', { className: 'beth-banner', textContent: `🏳️‍🌈 ${text ? text.toUpperCase() : 'BETH IS GAY'} 🏳️‍🌈` }));
  party.setAttribute('aria-hidden', 'true'); // the message itself is already in the chat
  const colors = ['#e40303', '#ff8c00', '#ffed00', '#008026', '#004dff', '#750787'];
  if (!reducedMotion.matches) burst(party, 90, (bit, i) => (bit.style.background = colors[i % colors.length]));
  overTop(party);
  setTimeout(() => party.remove(), 3000);
  if (!state.deafened && !jamTaking()) playCue('beth'); // never into a take
}
// ---------- chocolate milk (#684) ----------
// A live message saying so (CHOCO in beth.js) brings a big glass up from the bottom: it wobbles, drains through the
// straw, a ✨, gone after 3 s (style.css .choco), then splatters the window; reduced motion: a still glass and a few still splats for 2 s. A fanfare, then the slurp,
// obeying the message sound, Deafen and Do Not Disturb, never into a take. At most every 10 s, not in a hidden tab.
let chocoAt = 0;
function chocoParty() {
  if (document.hidden || Date.now() - chocoAt < 10000) return;
  chocoAt = Date.now();
  const glass = /** @type {Element} */ (/** @type {HTMLTemplateElement} */ ($('choco-tpl')).content.firstElementChild.cloneNode(true));
  overTop(glass);
  setTimeout(() => glass.remove(), reducedMotion.matches ? 2000 : 3000);
  // then it splatters (#718): brown splats burst across the window, a few drip, all fade; reduced motion: a few still ones for 2 s
  const still = reducedMotion.matches;
  setTimeout(
    () => {
      const splat = el('div', { className: 'choco-splat' });
      splat.setAttribute('aria-hidden', 'true');
      burst(splat, still ? 6 : 28, (bit, i) => {
        const size = 14 + Math.random() * 50;
        Object.assign(bit.style, { top: `${5 + Math.random() * 80}%`, width: `${size}px`, height: `${size * (0.7 + Math.random() * 0.5)}px` });
        bit.style.background = ['#7b4a2d', '#5a3320', '#a8714f'][i % 3];
        const r = () => `${35 + Math.random() * 30}%`; // a lumpy blob
        bit.style.borderRadius = `${r()} ${r()} ${r()} ${r()} / ${r()} ${r()} ${r()} ${r()}`;
        if (i % 4 === 0) {
          bit.className = 'drip'; // it runs down: upright
          bit.style.setProperty('--r', `${(Math.random() - 0.5) * 30}deg`);
        }
      });
      overTop(splat);
      setTimeout(() => splat.remove(), still ? 2000 : 3000);
    },
    still ? 0 : 2400
  );
  if (localStorage.msgSound !== 'off' && localStorage.dnd !== '1' && !state.deafened && !jamTaking()) playCue('choco');
}
// ---------- baby talk's fanfare (#726) ----------
// An admin turning /babytalk on or off live (app.js: the room's broadcast, never a join) gets everyone a banner over the
// chat for 3 s: on, rattles shaking and 🍼👶🧸 raining (the confetti's burst); off, a pacifier popping off. Everyone's
// picture ripples into a baby or back (style.css .baby-flip keeps the old look until its turn). Reduced motion: a still
// banner for 2 s, the pictures swap at once. Not in a hidden tab. The cue obeys the message sound, Deafen and Do Not
// Disturb, never into a take. Called before paintBaby flips body.babytalk.
function babyFanfare(on) {
  if (document.hidden) return;
  document.querySelector('.baby-party')?.remove(); // turned again quickly: the newest only
  const still = reducedMotion.matches;
  const rattle = () => el('span', { className: 'baby-rattle', textContent: '🪇' });
  const party = el(
    'div',
    { className: 'baby-party' },
    el('div', { className: 'beth-banner baby-banner' }, ...(on ? [rattle(), ' 🍼 BABY TAWK ACTIVATED 🍼 ', rattle()] : ['🎓 Baby talk is over. Everyone has grown up.']))
  );
  party.setAttribute('aria-hidden', 'true'); // the room's notice says it in the chat
  if (!on && !still) party.append(el('span', { className: 'baby-paci' }));
  if (on && !still) burst(party, 45, (bit, i) => (bit.textContent = ['🍼', '👶', '🧸'][i % 3]));
  overTop(party);
  setTimeout(() => party.remove(), still ? 2000 : 3000);
  if (!still) {
    const avs = [...document.querySelectorAll('.avatar[data-baby]')];
    const step = Math.min(80, 1500 / avs.length); // the whole ripple within 1.5 s, however many
    avs.forEach((av, i) => {
      av.classList.add('baby-flip');
      setTimeout(() => av.classList.replace('baby-flip', 'baby-pop'), 300 + i * step);
    });
    setTimeout(() => avs.forEach((av) => av.classList.remove('baby-flip', 'baby-pop')), 3000);
  }
  if (localStorage.msgSound !== 'off' && localStorage.dnd !== '1' && !state.deafened && !jamTaking()) playCue(on ? 'babyOn' : 'babyOff');
}
// A music box: Brahms' lullaby's opening, plinked high (a sine and a quick 4th partial, ringing)
function lullaby(ctx, t) {
  [1318.5, 1318.5, 1568, 1318.5, 1318.5, 1568, 1318.5, 1568, 2093].forEach((freq, i) => {
    const at = t + [0, 0.14, 0.28, 0.56, 0.7, 0.84, 1.12, 1.26, 1.4][i];
    for (const [mult, peak, len] of [
      [1, 0.09, 0.8],
      [4, 0.02, 0.2]
    ]) {
      const g = new GainNode(ctx, { gain: 0 });
      g.gain.setValueAtTime(0, at);
      g.gain.linearRampToValueAtTime(peak, at + 0.004);
      g.gain.exponentialRampToValueAtTime(0.0001, at + len);
      const o = new OscillatorNode(ctx, { frequency: freq * mult });
      o.connect(g).connect(ctx.destination);
      o.start(at);
      o.stop(at + len + 0.05);
    }
  });
}
// A baby's giggle: five quick "he"s, each sliding down, the run falling
function giggle(ctx, t) {
  [950, 900, 870, 820, 760].forEach((freq, i) => {
    const at = t + i * 0.11;
    const o = new OscillatorNode(ctx, { type: 'triangle', frequency: freq });
    o.frequency.setValueAtTime(freq, at);
    o.frequency.exponentialRampToValueAtTime(freq * 0.75, at + 0.08);
    const g = new GainNode(ctx, { gain: 0 });
    g.gain.setValueAtTime(0, at);
    g.gain.linearRampToValueAtTime(0.12, at + 0.01);
    g.gain.exponentialRampToValueAtTime(0.0001, at + 0.09);
    o.connect(g).connect(ctx.destination);
    o.start(at);
    o.stop(at + 0.1);
  });
}
// "Waaah": a wobbly saw through an "ah" band-pass, up a little then sinking as it fades
function waah(ctx, t) {
  const o = new OscillatorNode(ctx, { type: 'sawtooth', frequency: 480 });
  o.frequency.setValueAtTime(480, t);
  o.frequency.linearRampToValueAtTime(560, t + 0.25);
  o.frequency.exponentialRampToValueAtTime(330, t + 1.1);
  const vib = new OscillatorNode(ctx, { frequency: 6 });
  vib.connect(new GainNode(ctx, { gain: 18 })).connect(o.frequency);
  const g = new GainNode(ctx, { gain: 0 });
  g.gain.setValueAtTime(0, t);
  g.gain.linearRampToValueAtTime(0.2, t + 0.12);
  g.gain.exponentialRampToValueAtTime(0.0001, t + 1.2);
  o.connect(new BiquadFilterNode(ctx, { type: 'bandpass', frequency: 1100, Q: 3 }))
    .connect(g)
    .connect(ctx.destination);
  for (const n of [o, vib]) {
    n.start(t);
    n.stop(t + 1.25);
  }
}
// A graduation ta-da: a short G chord, then a long C one, on the fanfare's brass
function tada(ctx, t) {
  for (const freq of [392, 493.88, 587.33]) brass(ctx, t, freq, 0.12, 0.05);
  for (const freq of [523.25, 659.25, 783.99, 1046.5]) brass(ctx, t + 0.16, freq, 1, 0.05);
}
// Through a straw: noise in a band-pass that wobbles (the sips) and sinks as the glass empties, then the last gurgle
function slurp(ctx, t) {
  const sip = new AudioBufferSourceNode(ctx, { buffer: noiseOf(ctx), loop: true });
  const band = new BiquadFilterNode(ctx, { type: 'bandpass', frequency: 1300, Q: 4 });
  band.frequency.setValueAtTime(1300, t);
  band.frequency.linearRampToValueAtTime(700, t + 1.1);
  const wobble = new OscillatorNode(ctx, { frequency: 9 });
  wobble.connect(new GainNode(ctx, { gain: 400 })).connect(band.frequency);
  const g = new GainNode(ctx, { gain: 0 });
  g.gain.setValueAtTime(0, t);
  g.gain.linearRampToValueAtTime(0.25, t + 0.08);
  g.gain.setValueAtTime(0.25, t + 0.9);
  g.gain.exponentialRampToValueAtTime(0.0001, t + 1.1);
  sip.connect(band).connect(g).connect(ctx.destination);
  for (const n of [sip, wobble]) {
    n.start(t);
    n.stop(t + 1.15);
  }
  // the empty glass: a few quick rising bloops
  for (const [at, freq] of [
    [1.15, 420],
    [1.27, 330],
    [1.36, 500],
    [1.5, 280]
  ])
    thump(ctx, t + at, { freq, drop: 1.6, decay: 0.06, band: freq * 2, q: 5, gain: 0.25 });
}
// The splatter (#718): a few wet low thumps with a burst of noise
function splatSound(ctx, t) {
  for (const [at, freq] of [
    [0, 140],
    [0.05, 110],
    [0.11, 170]
  ])
    thump(ctx, t + at, { freq, drop: 0.5, decay: 0.12, band: 700, q: 1.2, gain: 0.35 });
}
// One hit: a low sine that dies away (the wood's body) plus a band of noise (the contact)
function thump(ctx, t, { freq, drop = 0.8, decay, band, q = 2, gain }) {
  const out = new GainNode(ctx, { gain });
  out.connect(ctx.destination);
  const fade = (peak, len) => {
    const g = new GainNode(ctx, { gain: 0 });
    g.gain.setValueAtTime(peak, t);
    g.gain.exponentialRampToValueAtTime(0.0001, t + len);
    g.connect(out);
    return g;
  };
  const body = new OscillatorNode(ctx, { frequency: freq });
  body.frequency.exponentialRampToValueAtTime(freq * drop, t + decay);
  body.connect(fade(0.9, decay));
  body.start(t);
  body.stop(t + decay + 0.05);
  const noise = new AudioBufferSourceNode(ctx, { buffer: noiseOf(ctx) });
  noise.connect(new BiquadFilterNode(ctx, { type: 'bandpass', frequency: band, Q: q })).connect(fade(1.2, decay * 0.4));
  noise.start(t);
  noise.stop(t + decay);
}
const noises = new WeakMap();
function noiseOf(ctx) {
  if (!noises.has(ctx)) {
    const buf = new AudioBuffer({ length: ctx.sampleRate / 2, sampleRate: ctx.sampleRate });
    const data = buf.getChannelData(0);
    for (let i = 0; i < data.length; i++) data[i] = Math.random() * 2 - 1;
    noises.set(ctx, buf);
  }
  return noises.get(ctx);
}

// ---------- magic words (#721; magic.js) ----------
// A marker the room sent with a live message (or an admin's Preview) plays its look: each layer an overlay over
// everything, its bits on CSS animations (style.css .mw) from a random place, size, delay, length and drift magicLayer
// gives them; gone after 5 s (snow 7.6 s). Each effect at most every 10 s, not in a hidden tab. Reduced motion: still
// bits for 2.5 s, and no shakes, flashes or moving lights. Its sound obeys the message sound, Deafen, Do Not Disturb,
// never into a take.
const magicAt = new Map();
// a kind's length (s) and its spread; those not here have one fixed in style.css
const MW_TIME = { rain: [1.6, 1], float: [2.6, 1.2], burst: [1.5, 0.7], sweep: [3, 1], walk: [3.6, 0.4], settle: [5, 1.4], twinkle: [1.6, 1.2], flames: [2.4, 1], zig: [2.6, 0.9], steam: [2.4, 0.8] };
const MW_SCATTER = new Set(['rain', 'float', 'burst', 'sweep', 'walk', 'settle', 'twinkle', 'flames', 'zig', 'steam']); // bits all over: still, they sit where they are
const MW_MOVING = new Set(['shake', 'flash', 'lights', 'confetti']); // nothing still for these
// One layer: kind, its bits (emoji, '.class' for a drawn one, or a wash's tone), how many; mini: a style tile's preview
function magicLayer(kind, bits, n = 0, still = false, mini = false) {
  const layer = el('div', { className: `mw mw-${kind}${still ? ' still' : ''}${still && MW_SCATTER.has(kind) ? ' scatter' : ''}` });
  layer.setAttribute('aria-hidden', 'true');
  if (typeof bits === 'string' && !n) layer.dataset.tone = bits; // a wash's colour, a shake's size
  const list = [bits ?? ''].flat(),
    [t0, spread] = MW_TIME[kind] ?? [2, 0],
    r = Math.random;
  if (kind === 'confetti') {
    const party = el('div', { className: 'beth-party mw-confetti' }); // the confetti we already have, in every colour
    party.setAttribute('aria-hidden', 'true');
    burst(party, mini ? 24 : n, (bit) => bit.style.setProperty('--h', String((r() * 360) | 0)));
    return party;
  }
  for (let i = 0; i < (still ? Math.min(n, 12) : mini ? Math.min(n, 8) : n); i++) {
    const bit = el('i'),
      p = list[i % list.length],
      a = r() * Math.PI * 2,
      far = 0.5 + r() * 0.6;
    if (p.startsWith('.')) bit.className = p.slice(1);
    else bit.textContent = p;
    const vars = { x: `${r() * 100}%`, y: `${5 + r() * 85}%`, f: r().toFixed(2), d: `${(r() * (kind === 'walk' ? 2 : 1.2)).toFixed(2)}s`, t: `${(t0 + r() * spread).toFixed(2)}s` };
    Object.assign(vars, {
      s: (0.6 + r() * 0.9).toFixed(2),
      dx: `${((r() - 0.5) * 180) | 0}px`,
      r: `${((r() - 0.5) * 900) | 0}deg`,
      bx: (Math.cos(a) * far).toFixed(2),
      by: (Math.sin(a) * far).toFixed(2),
      h: String((r() * 360) | 0)
    });
    for (const [k, v] of Object.entries(vars)) bit.style.setProperty(`--${k}`, v);
    layer.append(bit);
  }
  return layer;
}
// The screen shakes (a short one, or 'big'): the page, by the Web Animations API
function magicShake(big) {
  const k = big ? 14 : 7;
  const at = () => `${((Math.random() - 0.5) * 2 * k) | 0}px`;
  document.body.animate([...Array.from({ length: 14 }, () => ({ transform: `translate(${at()}, ${at()})` })), { transform: 'none' }], { duration: big ? 1600 : 800, easing: 'linear' });
}
// play a marker ({ id } or { style, emoji, sound }); preview: an admin's Preview, only here, never rationed
function magicParty(marker, preview = false) {
  const look = magicLook(marker);
  if (!look || (!preview && (document.hidden || Date.now() - (magicAt.get(look.key) ?? 0) < 10000))) return;
  if (!preview) magicAt.set(look.key, Date.now()); // a Preview doesn't use up the next real one
  const still = reducedMotion.matches;
  for (const [kind, bits, n] of look.fx) {
    if (still && MW_MOVING.has(kind)) continue;
    if (kind === 'shake') {
      magicShake(bits === 'big');
      continue;
    }
    const layer = magicLayer(kind, bits, n, still);
    overTop(layer);
    setTimeout(() => layer.remove(), still ? 2600 : kind === 'settle' ? 7600 : 5000);
  }
  if (look.sound && localStorage.msgSound !== 'off' && localStorage.dnd !== '1' && !state.deafened && !jamTaking()) playCue(`mw-${look.sound}`);
}
// A style tile's live preview (admin.js): its layers looping inside the tile
function magicMini(style, emoji) {
  const tile = el('span', { className: `mw-mini mw-mini-${style}` });
  const still = reducedMotion.matches;
  for (const [kind, bits, n] of magicLook({ style, emoji })?.fx ?? []) if (kind !== 'shake' && !(still && MW_MOVING.has(kind))) tile.append(magicLayer(kind, bits, n, still, true));
  return tile;
}
// The sounds, made here like the other cues: a tone (a glide from freq to `to`) and a band of noise (a sweep)
/** @param {AudioContext} ctx @param {number} t @param {{ freq: number, to?: number, type?: OscillatorType, gain?: number, len?: number, rise?: number }} o */
function tone(ctx, t, { freq, to = freq, type = 'sine', gain = 0.1, len = 0.3, rise = 0.005 }) {
  const g = new GainNode(ctx, { gain: 0 });
  g.gain.setValueAtTime(0, t);
  g.gain.linearRampToValueAtTime(gain, t + rise);
  g.gain.exponentialRampToValueAtTime(0.0001, t + len);
  const o = new OscillatorNode(ctx, { type, frequency: freq });
  if (to !== freq) o.frequency.exponentialRampToValueAtTime(to, t + len);
  o.connect(g).connect(ctx.destination);
  o.start(t);
  o.stop(t + len + 0.05);
}
function hiss(ctx, t, { freq, to = freq, q = 1, gain = 0.2, len = 1, rise = 0.05 }) {
  const n = new AudioBufferSourceNode(ctx, { buffer: noiseOf(ctx), loop: true });
  const f = new BiquadFilterNode(ctx, { type: 'bandpass', frequency: freq, Q: q });
  if (to !== freq) f.frequency.exponentialRampToValueAtTime(to, t + len);
  const g = new GainNode(ctx, { gain: 0 });
  g.gain.setValueAtTime(0, t);
  g.gain.linearRampToValueAtTime(gain, t + rise);
  g.gain.exponentialRampToValueAtTime(0.0001, t + len);
  n.connect(f).connect(g).connect(ctx.destination);
  n.start(t);
  n.stop(t + len + 0.05);
}
const MW_SOUNDS = {
  whoosh: (ctx, t) => hiss(ctx, t, { freq: 300, to: 3200, q: 1.5, gain: 0.35, len: 1, rise: 0.5 }),
  pop: (ctx, t) => [0, 0.11, 0.19, 0.32, 0.4].forEach((d, i) => tone(ctx, t + d, { freq: 500 + i * 80, to: 1300 + i * 120, gain: 0.14, len: 0.07 })),
  chime: (ctx, t) => [1568, 2093, 2637, 3136].forEach((freq, i) => tone(ctx, t + i * 0.09, { freq, type: 'triangle', gain: 0.06, len: 1.3 })),
  drumroll: (ctx, t) => {
    for (let i = 0; i < 18; i++) thump(ctx, t + i * 0.045, { freq: 190, decay: 0.05, band: 2500, gain: 0.1 + i * 0.012 });
    thump(ctx, t + 0.85, { freq: 90, drop: 0.5, decay: 0.35, band: 4000, gain: 0.6 });
    hiss(ctx, t + 0.85, { freq: 7000, q: 0.7, gain: 0.12, len: 0.9, rise: 0.005 }); // the cymbal
  },
  rain: (ctx, t) => {
    hiss(ctx, t, { freq: 5000, q: 0.4, gain: 0.1, len: 3, rise: 0.6 });
    for (let i = 0; i < 12; i++) tone(ctx, t + Math.random() * 2.4, { freq: 1200 + Math.random() * 1600, gain: 0.03, len: 0.04 });
  },
  rumble: (ctx, t) => {
    thump(ctx, t + 0.45, { freq: 55, drop: 0.7, decay: 1.2, band: 200, q: 0.7, gain: 0.8 });
    hiss(ctx, t + 0.4, { freq: 140, to: 50, q: 0.8, gain: 0.9, len: 2.6, rise: 0.1 });
  },
  boom: (ctx, t) => {
    thump(ctx, t, { freq: 70, drop: 0.4, decay: 0.9, band: 300, q: 0.7, gain: 1 });
    hiss(ctx, t, { freq: 1500, to: 150, q: 0.6, gain: 0.5, len: 1.3, rise: 0.01 });
  },
  clink: (ctx, t) => [2900, 4300, 6100].forEach((freq, i) => tone(ctx, t + 1.15, { freq, type: 'triangle', gain: 0.08 / (i + 1), len: 0.6 - i * 0.12 })),
  meow: (ctx, t) => {
    tone(ctx, t + 0.4, { freq: 480, to: 900, type: 'triangle', gain: 0.1, len: 0.25, rise: 0.05 });
    tone(ctx, t + 0.62, { freq: 900, to: 420, type: 'triangle', gain: 0.1, len: 0.45 });
  },
  woof: (ctx, t) =>
    [0.5, 0.78].forEach((d) => {
      thump(ctx, t + d, { freq: 260, drop: 0.5, decay: 0.14, band: 800, q: 1, gain: 0.6 });
      tone(ctx, t + d, { freq: 420, to: 200, type: 'sawtooth', gain: 0.04, len: 0.12 });
    }),
  buzz: (ctx, t) => {
    const o = new OscillatorNode(ctx, { type: 'sawtooth', frequency: 210 });
    const lfo = new OscillatorNode(ctx, { frequency: 23 });
    lfo.connect(new GainNode(ctx, { gain: 18 })).connect(o.frequency);
    const g = new GainNode(ctx, { gain: 0 });
    g.gain.setValueAtTime(0, t);
    g.gain.linearRampToValueAtTime(0.035, t + 0.4);
    g.gain.setValueAtTime(0.035, t + 2);
    g.gain.exponentialRampToValueAtTime(0.0001, t + 2.6);
    o.connect(new BiquadFilterNode(ctx, { type: 'lowpass', frequency: 1400 }))
      .connect(g)
      .connect(ctx.destination);
    for (const x of [o, lfo]) {
      x.start(t);
      x.stop(t + 2.65);
    }
  },
  kaching: (ctx, t) => {
    thump(ctx, t, { freq: 300, decay: 0.05, band: 3000, gain: 0.3 });
    [2637, 3520].forEach((freq, i) => tone(ctx, t + 0.08 + i * 0.05, { freq, type: 'triangle', gain: 0.08, len: 0.7 }));
  },
  ghost: (ctx, t) => tone(ctx, t, { freq: 330, to: 520, gain: 0.08, len: 1.8, rise: 0.6 }),
  disco: (ctx, t) =>
    [0, 0.5, 1, 1.5].forEach((d) => {
      thump(ctx, t + d, { freq: 95, drop: 0.5, decay: 0.2, band: 150, gain: 0.7 });
      hiss(ctx, t + d + 0.25, { freq: 8000, q: 1, gain: 0.08, len: 0.06, rise: 0.003 });
    }),
  // the opening line of "Happy Birthday" (traditional, public domain)
  birthday: (ctx, t) =>
    [
      [0, 392],
      [0.27, 392],
      [0.36, 440],
      [0.72, 392],
      [1.08, 523.25],
      [1.44, 493.88]
    ].forEach(([at, freq], i) => tone(ctx, t + 0.3 + at, { freq, type: 'triangle', gain: 0.1, len: i === 5 ? 0.8 : 0.34 }))
};
// ---------- soundboard: the room's shared board of MyInstants sounds (rules.js) ----------
// A tap sends {t:'sound'}; the room server relays it to everyone in your voice channel (you too), and each app plays
// the MP3 straight from myinstants.com in an <audio> (the site sends no CORS headers, so Web Audio would hear silence),
// routed to your chosen output like friends' voices. Search results can be previewed (only you hear them) and added.
const SOUND_MAX = 3; // playing at once; the oldest stops for a new one
const SOUND_MS = 15000; // longer sounds are cut
const playing = new Set();
let soundVolume = Number.isFinite(+localStorage.soundVolume) ? Math.min(1, Math.max(0, +localStorage.soundVolume)) : 0.5;
function playSound(url, name) {
  if (playing.size >= SOUND_MAX) stopSound(playing.values().next().value);
  /** @type {HTMLAudioElement & { url?: string, timer?: any }} */
  const audio = new Audio(url);
  audio.url = url; // .src may be normalized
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
function stopSound(audio) {
  playing.delete(audio);
  clearTimeout(audio.timer);
  audio.pause();
  paintPlaying();
}
const stopSounds = () => playing.forEach(stopSound);
const isPlaying = (url) => [...playing].some((a) => a.url === url);
// Tiles and previews show what's playing; Stop shows only then
function paintPlaying() {
  $('sound-stop').hidden = !playing.size;
  document.querySelectorAll('#sound-dialog [data-url]').forEach((b) => b.classList.toggle('playing', isPlaying(b.dataset.url)));
  document.querySelectorAll('#sound-results .sb-preview').forEach((b) => {
    b.textContent = isPlaying(b.dataset.url) ? '■' : '▶';
  });
}
function gotSound(msg) {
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
function soundTab(tab) {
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

const soundCache = new Map(); // search -> results, for this session
let soundQuery = null;
let shownSounds = null; // the results on screen
function findSounds(q) {
  soundQuery = q;
  $('sound-error').textContent = '';
  if (soundCache.has(q)) return showSounds(soundCache.get(q));
  shownSounds = null;
  $('sound-results').replaceChildren(el('li', { className: 'hint', textContent: 'Searching…' }));
  send({ t: 'sounds', q });
}
function gotSounds(msg) {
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
function showSounds(results) {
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
document.querySelector('.sound-volume').append(soundFader.node);
$('sound-stop').onclick = stopSounds;
searchBox(
  $('sound-search'),
  () => {
    const q = $('sound-search').value.trim().toLowerCase();
    findSounds(q.length >= 2 ? q : '');
  },
  600
);

function set$cueCtx(v) {
  return (cueCtx = v);
}
function set$customBuf(v) {
  return (customBuf = v);
}
function set$soundHas(v) {
  return (soundHas = v);
}
// S4's global bridge: the e2e scripts' page.evaluate and theme.js (a classic script) reach these as globals (shrink it)
Object.entries({
  tone: {
    get: () => tone,
    // @ts-expect-error: the e2e stubs this function
    set: (v) => (tone = v)
  },
  playing: { get: () => playing },
  burst: { get: () => burst },
  stopSound: { get: () => stopSound },
  bethAt: { get: () => bethAt, set: (v) => (bethAt = v) },
  fanfare: {
    get: () => fanfare,
    // @ts-expect-error: the e2e stubs this function
    set: (v) => (fanfare = v)
  },
  playCue: {
    get: () => playCue,
    // @ts-expect-error: the e2e stubs this function
    set: (v) => (playCue = v)
  },
  chocoAt: { get: () => chocoAt, set: (v) => (chocoAt = v) },
  magicAt: { get: () => magicAt },
  blip: { get: () => blip },
  stateCue: { get: () => stateCue },
  soundGet: { get: () => soundGet },
  ringtone: { get: () => ringtone },
  soundHas: { get: () => soundHas, set: (v) => (soundHas = v) },
  customBuf: { get: () => customBuf, set: (v) => (customBuf = v) }
}).forEach(([k, d]) => Object.hasOwn(globalThis, k) || Object.defineProperty(globalThis, k, { ...d, configurable: true }));
export {
  babyFanfare,
  playCue,
  bethParty,
  chocoParty,
  magicParty,
  gotSounds,
  renderBoard,
  gotSound,
  stateCue,
  magicMini,
  soundHas,
  set$cueCtx,
  cueCtx,
  soundPut,
  set$customBuf,
  set$soundHas,
  cueRest,
  stopSounds
};
