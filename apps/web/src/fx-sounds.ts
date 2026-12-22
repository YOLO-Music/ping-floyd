// The chat effects' and magic words' sounds, synthesized with Web Audio: today's renderer/cues.ts, the same functions line
// for line (that file is a page module of the old app, so they can't be imported). No sound files.
// Ta-ta-ta-taaa: a C major arpeggio on soft brass, quiet, ~1.5 s
function fanfare(ctx: BaseAudioContext, t: number) {
  for (const [at, freq, len] of [
    [0, 523.25, 0.12],
    [0.13, 659.25, 0.12],
    [0.26, 783.99, 0.12],
    [0.39, 1046.5, 0.9]
  ])
    brass(ctx, t + at, freq, len);
}
// One soft brass note: two detuned saws through a low-pass
function brass(ctx: BaseAudioContext, t: number, freq: number, len: number, gain = 0.08) {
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

// A music box: Brahms' lullaby's opening, plinked high (a sine and a quick 4th partial, ringing)
function lullaby(ctx: BaseAudioContext, t: number) {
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
function giggle(ctx: BaseAudioContext, t: number) {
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
function waah(ctx: BaseAudioContext, t: number) {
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
function tada(ctx: BaseAudioContext, t: number) {
  for (const freq of [392, 493.88, 587.33]) brass(ctx, t, freq, 0.12, 0.05);
  for (const freq of [523.25, 659.25, 783.99, 1046.5]) brass(ctx, t + 0.16, freq, 1, 0.05);
}
// Through a straw: noise in a band-pass that wobbles (the sips) and sinks as the glass empties, then the last gurgle
function slurp(ctx: BaseAudioContext, t: number) {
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
function splatSound(ctx: BaseAudioContext, t: number) {
  for (const [at, freq] of [
    [0, 140],
    [0.05, 110],
    [0.11, 170]
  ])
    thump(ctx, t + at, { freq, drop: 0.5, decay: 0.12, band: 700, q: 1.2, gain: 0.35 });
}
// One hit: a low sine that dies away (the wood's body) plus a band of noise (the contact)
function thump(ctx: BaseAudioContext, t: number, { freq, drop = 0.8, decay, band, q = 2, gain }: { freq: number; drop?: number; decay: number; band: number; q?: number; gain: number }) {
  const out = new GainNode(ctx, { gain });
  out.connect(ctx.destination);
  const fade = (peak: number, len: number) => {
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
const noises = new WeakMap<BaseAudioContext, AudioBuffer>();
function noiseOf(ctx: BaseAudioContext) {
  if (!noises.has(ctx)) {
    const buf = new AudioBuffer({ length: ctx.sampleRate / 2, sampleRate: ctx.sampleRate });
    const data = buf.getChannelData(0);
    for (let i = 0; i < data.length; i++) data[i] = Math.random() * 2 - 1;
    noises.set(ctx, buf);
  }
  return noises.get(ctx)!;
}

// The sounds, made here like the other cues: a tone (a glide from freq to `to`) and a band of noise (a sweep)
function tone(
  ctx: BaseAudioContext,
  t: number,
  { freq, to = freq, type = 'sine', gain = 0.1, len = 0.3, rise = 0.005 }: { freq: number; to?: number; type?: OscillatorType; gain?: number; len?: number; rise?: number }
) {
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
function hiss(ctx: BaseAudioContext, t: number, { freq, to = freq, q = 1, gain = 0.2, len = 1, rise = 0.05 }: { freq: number; to?: number; q?: number; gain?: number; len?: number; rise?: number }) {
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
type Sound = (ctx: BaseAudioContext, t: number) => void;
const MW_SOUNDS: Record<string, Sound> = {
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

/** The sound of `kind` (beth, choco, babyOn, babyOff, mw-<sound>) from `t` on `ctx`. */
export function renderFx(kind: string, ctx: BaseAudioContext, t: number) {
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
  } else if (kind.startsWith('mw-')) MW_SOUNDS[kind.slice(3)]?.(ctx, t); // magic words (#721)
}

let fanfareEnd = 0; // ctx time the last chat effect's fanfare ends
/** Plays `kind` on a running context. Two chat effects at once (#735): the second's fanfare waits for the first's. */
export function playFx(kind: string, ctx: AudioContext) {
  let t = ctx.currentTime + 0.03;
  if (kind === 'beth' || kind === 'choco') fanfareEnd = (t = Math.max(t, fanfareEnd)) + 1.3;
  renderFx(kind, ctx, t);
}
