// A running joke in the group (Beth loves it): "beth is gay", "beths gay", "beth's so gay", "beth = gay", "gay beth"…
// in a live chat message sets off a little party (bethParty in soundboard.js). Loaded by index.html, required by host.test.js.
const BETH = /\bbeth(?:['’]?s|\s+i[sz]|\s*=)?(?:\s+(?:so+|very|totally|super|really|hella|mega|extremely))*\s*(?<=[\s=])ga+y+\b|\bga+y+\s+beth\b/i;
// Extra phrases room admins add with /ee (rules.js eeChange; .claude/notes/chat.md), stored as eeNorm gives them: lower
// case, no apostrophes, anything but letters and digits a single space. eeHit matches them as whole words, letters run
// together too ("sooo  Cool!!" says "so cool"). Gives the first phrase it finds, in stored order, or null.
const eeNorm = (s) =>
  s
    .normalize('NFKC')
    .toLowerCase()
    .replace(/['’]/g, '')
    .replace(/[^\p{L}\p{N}]+/gu, ' ')
    .trim();
const squeeze = (s) => s.replace(/(.)\1+/gu, '$1');
const eeHit = (text, phrases) => {
  if (!phrases.length) return null; // most rooms: no work per message
  const t = ` ${squeeze(eeNorm(text))} `;
  return phrases.find((p) => typeof p === 'string' && t.includes(` ${squeeze(p)} `)) ?? null;
};
// "chocolate milk" (#684), any case and spacing, "choco milk", "chocolate-milk", "chocomilk"; never inside another word.
// Baby talk (shared/rules.ts babyTalk) writes it "choccy miwkies" (#718): that sets it off too. Its other phrases and the
// room's /ee ones stay as typed under baby talk, so the effects still fire.
const CHOCO = /\bchoco(?:late)?[\s-]*milk\b|\bchoccy[\s-]*miwkies\b/i;
// Every chat effect a live message sets off (#718), so they play together, layered: 'beth' (the rainbow party, and the
// room's /ee phrases, with the phrase as text for its banner; the original keeps its own), 'choco', and the magic words'
// markers the room sent with it (fx; magic.js, #721) as { kind: 'magic', fx }. At most 3.
/** @returns {{ kind: string, text?: string, fx?: string }[]} */
const chatEffects = (text, ee = [], fx = []) => {
  const phrase = BETH.test(text) ? undefined : eeHit(text, ee);
  return [...(phrase !== null ? [{ kind: 'beth', text: phrase }] : []), ...(CHOCO.test(text) ? [{ kind: 'choco' }] : []), ...fx.map((f) => ({ kind: 'magic', fx: f }))].slice(0, 3);
};
// /babytalk's babies (#683, #718): while it's on, everyone's picture is a baby built from parts, picked by the room's seed
// (new each time baby talk is turned on, so it reshuffles) and the name: every app draws the same one. An SVG without a
// background: style.css puts the theme's behind it.
const BABY_PARTS = (() => {
  const hats = ['#a7d8ff', '#ffb3c7', '#c3f0ca', '#ffe08a', '#d7c4ff'];
  return {
    skin: ['#ffdbac', '#f9d7c0', '#f1c27d', '#e0ac69', '#c68642', '#a0522d', '#8d5524', '#5c3a21'],
    hairColor: ['#e8c07d', '#3b2314', '#1a1a1a', '#b5562b', '#d9a441', '#6b4226'],
    hair: [
      () => '', // bald
      (c) => `<path d="M32 17c-2-6 3-9 6-7-4 0-5 3-3 7" fill="none" stroke="${c}" stroke-width="2.5" stroke-linecap="round"/>`, // a tuft
      (c) => [22, 27, 32, 37, 42].map((x, i) => `<circle cx="${x}" cy="${18 + (i % 2) * 2}" r="4" fill="${c}"/>`).join(''), // curls
      (c) => `<path d="M15 30a18 15 0 0 1 34 0c-6-8-28-8-34 0z" fill="${c}"/><circle cx="12" cy="24" r="5" fill="${c}"/><circle cx="52" cy="24" r="5" fill="${c}"/>`, // pigtails
      (c) => `<path d="M27 20l1-10 2 5 2-9 2 9 2-5 1 10z" fill="${c}"/>` // a mohawk
    ],
    hat: [
      () => '',
      (i) => `<path d="M10 40a22 22 0 0 1 44 0c-4-14-36-14-44 0z" fill="${hats[i]}"/>`, // a bonnet
      (i) => `<path d="M13 29a19 18 0 0 1 38 0z" fill="${hats[i]}"/><rect x="12" y="26" width="40" height="6" rx="3" fill="#fff" opacity=".75"/><circle cx="32" cy="10" r="4" fill="#fff"/>`, // a beanie
      (i) => `<path d="M32 19l-9-6v12zM32 19l9-6v12z" fill="${hats[(i + 1) % hats.length]}"/><circle cx="32" cy="19" r="3" fill="${hats[i]}"/>`, // a bow
      (i) => `<path d="M14 29a18 16 0 0 1 36 0z" fill="${hats[i]}"/><path d="M32 13V8" stroke="#555" stroke-width="2"/><path d="M21 7h22" stroke="#e74c3c" stroke-width="3" stroke-linecap="round"/>`, // a propeller cap
      () => '<path d="M20 23 21 10l6 6 5-9 5 9 6-6 1 13z" fill="#f5c518" stroke="#c99a06"/>' // a crown
    ],
    eyes: [
      '<circle cx="25" cy="35" r="2.5"/><circle cx="39" cy="35" r="2.5"/>',
      '<path d="M22 36q3-4 6 0M36 36q3-4 6 0" fill="none" stroke="#222" stroke-width="2" stroke-linecap="round"/>',
      '<path d="M22 35q3 3 6 0M36 35q3 3 6 0" fill="none" stroke="#222" stroke-width="2" stroke-linecap="round"/>',
      '<circle cx="25" cy="35" r="3.5"/><circle cx="39" cy="35" r="3.5"/><circle cx="26" cy="34" r="1.2" fill="#fff"/><circle cx="40" cy="34" r="1.2" fill="#fff"/>'
    ],
    mouth: [
      '<ellipse cx="32" cy="47" rx="7" ry="3.5" fill="#7ec8e3"/><circle cx="32" cy="47" r="3" fill="none" stroke="#f6a8c0" stroke-width="2"/>', // a pacifier
      '<path d="M27 45q5 4 10 0" fill="none" stroke="#8a3b2b" stroke-width="2" stroke-linecap="round"/><ellipse cx="36" cy="51" rx="1.6" ry="2.6" fill="#9ad7ff"/>', // drool
      '<ellipse cx="32" cy="47" rx="5" ry="4" fill="#7a1f1f"/>', // crying
      '<path d="M25 44q7 8 14 0z" fill="#c0392b"/>', // a big grin
      '<path d="M26 45h12" stroke="#8a3b2b" stroke-width="2" stroke-linecap="round"/><path d="M29 45q3 8 6 0z" fill="#ff6f91"/>' // a raspberry
    ],
    extra: [
      '',
      '<path d="M20 57h24l-2 7H22z" fill="#fff" stroke="#f6a8c0" stroke-width="1.5"/>', // a bib
      '<ellipse cx="23" cy="41" rx="1.6" ry="2.6" fill="#9ad7ff"/>', // a tear
      '<circle cx="21" cy="42" r="4.5" fill="#ff5c7a" opacity=".55"/><circle cx="43" cy="42" r="4.5" fill="#ff5c7a" opacity=".55"/>', // rosy cheeks
      '<path d="M25 42q3.5-3 7 0q3.5-3 7 0q-3.5 2.5-7 0q-3.5 2.5-7 0z" fill="#fff"/>', // a milk moustache
      '<g transform="rotate(-30 52 54)"><rect x="48" y="47" width="8" height="14" rx="3" fill="#fff" stroke="#9ad7ff" stroke-width="1.5"/><path d="M50 47l1-4h2l1 4z" fill="#f6a8c0"/></g>' // a bottle
    ]
  };
})();
// the baby for this name under this seed: an SVG (cached: avatars repaint often)
const babyFaces = new Map();
function babyFace(seed, name) {
  const key = `${seed}\n${name}`;
  if (babyFaces.has(key)) return babyFaces.get(key);
  let h = [...name].reduce((h, c) => Math.imul(h ^ c.codePointAt(0), 16777619), (2166136261 ^ seed) >>> 0);
  const pick = (list) => {
    h = Math.imul(h ^ (h >>> 15), 0x2c1b3c6d);
    h = Math.imul(h ^ (h >>> 12), 0x297a2d39);
    return list[((h ^ (h >>> 15)) >>> 0) % list.length];
  };
  const P = BABY_PARTS;
  const [skin, hc, hair, hat, eyes, mouth, extra] = [pick(P.skin), pick(P.hairColor), pick(P.hair), pick(P.hat), pick(P.eyes), pick(P.mouth), pick(P.extra)];
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><circle cx="13" cy="37" r="4" fill="${skin}"/><circle cx="51" cy="37" r="4" fill="${skin}"/><circle cx="32" cy="36" r="19" fill="${skin}"/>${hair(hc)}${hat((h >>> 0) % 5)}<g fill="#222">${eyes}</g><circle cx="21" cy="42" r="3.5" fill="#ff8fa3" opacity=".5"/><circle cx="43" cy="42" r="3.5" fill="#ff8fa3" opacity=".5"/>${mouth}${extra}</svg>`;
  if (babyFaces.size > 500) babyFaces.clear();
  babyFaces.set(key, svg);
  return svg;
}
// S4's global bridge: the e2e scripts' page.evaluate and theme.js (a classic script) reach these as globals (shrink it)
Object.entries({ BETH: { get: () => BETH } }).forEach(([k, d]) => Object.hasOwn(globalThis, k) || Object.defineProperty(globalThis, k, { ...d, configurable: true }));
export { chatEffects, eeNorm, squeeze, babyFace, BETH, CHOCO, eeHit, BABY_PARTS };
