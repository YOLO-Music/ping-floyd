// Room effects: a live chat message that matches one (pf-core's matching sends the `effects` event, never for history)
// draws a short overlay and plays a short cue. Motion is off under reduced motion (a still emoji fades instead); the cue
// plays only after the person has touched the page and never while deafened. Everything drawn is text.
import { me } from './core.svelte.js';
import { STYLES, SOUNDS, BUILTIN } from './room-effects.js';

export const fx = $state({ shown: [] }); // { id, emoji: string[], style, text }
const reduced = matchMedia('(prefers-reduced-motion: reduce)');
const builtin = new Map(BUILTIN);
const styles = STYLES.map(([k]) => k);
const sounds = SOUNDS.map(([k]) => k).filter(Boolean);
let n = 0;
let actx;
for (const e of ['pointerup', 'touchend', 'click', 'keydown'])
  addEventListener(e, () => ((actx ??= new AudioContext()), actx.state !== 'running' && actx.resume().catch(() => {})), { capture: true });
export const played = { count: 0 }; // cues handed to the audio clock (the page test counts them)

// what an effect looks like: a room's marker ({id} of a built-in, or a custom word's style, emoji and sound), or a banner
function look(e) {
  if (e.kind !== 'magic') return { emoji: ['✨', '🎉'], style: 'burst', sound: '', text: typeof e.text === 'string' ? e.text.slice(0, 80) : '' };
  let o;
  try {
    o = JSON.parse(e.fx);
  } catch {
    return null;
  }
  if (typeof o?.id === 'string') {
    const emoji = builtin.get(o.id);
    return emoji ? { emoji: [emoji], style: styles[[...builtin.keys()].indexOf(o.id) % styles.length], sound: '', text: '' } : null;
  }
  const emoji = (Array.isArray(o?.emoji) ? o.emoji : []).filter((x) => typeof x === 'string' && x.length <= 16).slice(0, 3);
  if (!emoji.length || !styles.includes(o.style)) return null;
  return { emoji, style: o.style, sound: sounds.includes(o.sound) ? o.sound : '', text: '' };
}

function cue(kind) {
  if (!kind || me()?.deafened || actx?.state !== 'running') return;
  const t = actx.currentTime;
  const hz = { whoosh: [300, 120], pop: [520, 260], chime: [988, 1319], drumroll: [110, 80] }[kind];
  hz.forEach((f, i) => {
    const o = actx.createOscillator(),
      g = actx.createGain(),
      at = t + i * 0.12;
    o.type = kind === 'drumroll' ? 'triangle' : 'sine';
    o.frequency.value = f;
    g.gain.setValueAtTime(0.0001, at);
    g.gain.exponentialRampToValueAtTime(0.05, at + 0.02);
    g.gain.exponentialRampToValueAtTime(0.0001, at + 0.3);
    o.connect(g).connect(actx.destination);
    o.start(at);
    o.stop(at + 0.32);
  });
  played.count++;
}

/** pf-core's `effects` event: at most 3, layered. */
export function onEffects(list) {
  for (const e of list.slice(0, 3)) {
    const l = look(e);
    if (!l) continue;
    const id = ++n;
    fx.shown.push({ id, ...l, still: reduced.matches });
    cue(l.sound);
    setTimeout(() => (fx.shown = fx.shown.filter((s) => s.id !== id)), 4500);
  }
}
