// Chat effects: what a live message or an admin sets off over the whole window: the Beth party, chocolate milk, baby
// talk's fanfare and the magic words (their sounds: cues.ts). A page module, loaded after cues.ts (split from
// soundboard.js by job, S6 #505).
import './cues.js';
import { playCue } from './cues.js';
import { magicLook } from './magic.js';
import { state, $, el } from './app.js';
import { jamTaking } from './native-strip.js';
import { reducedMotion } from './chat.js';
// ---------- chat effects (beth.js chatEffects: a message setting off several plays them all, layered) ----------
// over everything, a modal (top layer) included
const overTop = (layer: Element) => ([...document.querySelectorAll('dialog[open]')].pop() ?? document.body).append(layer);
// n bits flying out, each on its own CSS animation from a random place, delay, drift (--dx) and spin (--r); paint gives
// each its look: the rainbow party's confetti, chocolate milk's splats
function burst(layer: Element, n: number, paint: (bit: HTMLElement, i: number) => void) {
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
function bethParty(li: Element | null | false | undefined, text?: string) {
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
  const glass: Element = $('choco-tpl').content.firstElementChild.cloneNode(true);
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
function babyFanfare(on: boolean) {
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

// ---------- magic words (#721; magic.js) ----------
// A marker the room sent with a live message (or an admin's Preview) plays its look: each layer an overlay over
// everything, its bits on CSS animations (style.css .mw) from a random place, size, delay, length and drift magicLayer
// gives them; gone after 5 s (snow 7.6 s). Each effect at most every 10 s, not in a hidden tab. Reduced motion: still
// bits for 2.5 s, and no shakes, flashes or moving lights. Its sound obeys the message sound, Deafen, Do Not Disturb,
// never into a take.
const magicAt = new Map<string, number>();
// a kind's length (s) and its spread; those not here have one fixed in style.css
const MW_TIME: Record<string, [number, number]> = {
  rain: [1.6, 1],
  float: [2.6, 1.2],
  burst: [1.5, 0.7],
  sweep: [3, 1],
  walk: [3.6, 0.4],
  settle: [5, 1.4],
  twinkle: [1.6, 1.2],
  flames: [2.4, 1],
  zig: [2.6, 0.9],
  steam: [2.4, 0.8]
};
const MW_SCATTER = new Set(['rain', 'float', 'burst', 'sweep', 'walk', 'settle', 'twinkle', 'flames', 'zig', 'steam']); // bits all over: still, they sit where they are
const MW_MOVING = new Set(['shake', 'flash', 'lights', 'confetti']); // nothing still for these
// One layer: kind, its bits (emoji, '.class' for a drawn one, or a wash's tone), how many; mini: a style tile's preview
function magicLayer(kind: string, bits?: string | string[], n = 0, still = false, mini = false) {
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
    const vars: Record<string, string> = {
      x: `${r() * 100}%`,
      y: `${5 + r() * 85}%`,
      f: r().toFixed(2),
      d: `${(r() * (kind === 'walk' ? 2 : 1.2)).toFixed(2)}s`,
      t: `${(t0 + r() * spread).toFixed(2)}s`
    };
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
function magicShake(big: boolean) {
  const k = big ? 14 : 7;
  const at = () => `${((Math.random() - 0.5) * 2 * k) | 0}px`;
  document.body.animate([...Array.from({ length: 14 }, () => ({ transform: `translate(${at()}, ${at()})` })), { transform: 'none' }], { duration: big ? 1600 : 800, easing: 'linear' });
}
// play a marker ({ id } or { style, emoji, sound }); preview: an admin's Preview, only here, never rationed
function magicParty(marker: unknown, preview = false) {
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
function magicMini(style: string, emoji: string[]) {
  const tile = el('span', { className: `mw-mini mw-mini-${style}` });
  const still = reducedMotion.matches;
  for (const [kind, bits, n] of magicLook({ style, emoji })?.fx ?? []) if (kind !== 'shake' && !(still && MW_MOVING.has(kind))) tile.append(magicLayer(kind, bits, n, still, true));
  return tile;
}

const set$bethAt = (v: number) => (bethAt = v); // the e2e skips the 10 s waits
const set$chocoAt = (v: number) => (chocoAt = v);
export { bethParty, chocoParty, babyFanfare, magicParty, magicMini, magicAt, bethAt, chocoAt, set$bethAt, set$chocoAt };
