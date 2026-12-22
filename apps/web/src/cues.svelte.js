// The call's cues (today's cues.ts): mute, unmute, deafen, undeafen and leave blips, the knock when someone joins your
// voice channel, the door when someone leaves, and the ring's trill. Synthesized with Web Audio, no sound files. The
// context is made in a user's gesture and a cue plays only while it runs, so a page nobody touched stays silent.
// `cues.scheduled` counts the nodes handed to the audio clock: the tests count them and never listen.
export const cues = $state({ scheduled: 0, blips: localStorage.soundMute !== 'off' });
/** The Notifications switch "Mute, deafen and leave". */
export const setBlips = (on) => ((cues.blips = on), localStorage.setItem('soundMute', on ? 'on' : 'off'));
export const RING_MS = 20000;

let ctx;
const wake = () => {
  ctx ??= new AudioContext();
  if (ctx.state !== 'running') ctx.resume().catch(() => {});
};
for (const e of ['pointerup', 'touchend', 'click', 'keydown']) addEventListener(e, wake, { capture: true });
/** The cues' context while the browser allows sound (effects.svelte.js plays on it too). */
export const running = () => (ctx?.state === 'running' ? ctx : null);

const STATE = { mute: [660, 440], unmute: [440, 660], deafen: [440, 294, 220], undeafen: [220, 294, 440], disconnect: [494, 330, 247] };

function blip(t, freq, to = ctx.destination) {
  const g = new GainNode(ctx, { gain: 0 });
  g.gain.setValueAtTime(0, t);
  g.gain.linearRampToValueAtTime(0.12, t + 0.005);
  g.gain.exponentialRampToValueAtTime(0.0001, t + 0.25);
  const o = new OscillatorNode(ctx, { frequency: freq });
  o.connect(g).connect(to);
  o.start(t);
  o.stop(t + 0.3);
  cues.scheduled += 2;
}

// a knock or a door: a decaying sine plus band-passed noise
function thump(t, { freq, drop = 0.8, decay, band, q = 2, gain }) {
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
  const n = ctx.createBuffer(1, Math.ceil(ctx.sampleRate * decay), ctx.sampleRate);
  const d = n.getChannelData(0);
  for (let i = 0; i < d.length; i++) d[i] = Math.random() * 2 - 1;
  const noise = new AudioBufferSourceNode(ctx, { buffer: n });
  noise.connect(new BiquadFilterNode(ctx, { type: 'bandpass', frequency: band, Q: q })).connect(fade(1.2, decay * 0.4));
  noise.start(t);
  cues.scheduled += 2;
}

/** Plays `kind` (mute, unmute, deafen, undeafen, disconnect, join, leave, ring); gives back the ring's gain (to stop it). */
export function playCue(kind) {
  if (ctx?.state !== 'running') return null;
  const t = ctx.currentTime + 0.03;
  if (kind === 'ring') {
    const out = new GainNode(ctx);
    out.connect(ctx.destination);
    for (let at = 0; at < RING_MS / 1000; at += 3) for (let i = 0; i < 10; i++) blip(t + at + i * 0.1, i % 2 ? 831 : 659, out);
    return out;
  }
  if (STATE[kind]) STATE[kind].forEach((f, i) => blip(t + i * 0.09, f));
  else if (kind === 'join') [0, 0.16, 0.31].forEach((at, i) => thump(t + at, { freq: 170, decay: 0.09, band: 900, gain: [0.5, 0.42, 0.47][i] }));
  else if (kind === 'leave') {
    thump(t, { freq: 75, drop: 0.6, decay: 0.32, band: 260, gain: 0.7 }); // the door hits the frame
    thump(t + 0.075, { freq: 420, decay: 0.035, band: 3200, q: 6, gain: 0.18 }); // the latch
  }
  return null;
}
export { stateCue, blipAllowed, diffVoice } from './cue-rules.js';
