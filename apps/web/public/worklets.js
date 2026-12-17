// The mixer's two AudioWorklets (mic-chain.js loads this file once per context): today's noise-gate.js and protect.js, the
// same thresholds and timings (renderer/ on main). Both add no delay (no look-ahead). port: {on} switches one to a plain
// pass-through, 'close' lets it be collected.

// A noise gate like Discord's input sensitivity: opens at once when a block's RMS passes `threshold` (dB), stays open while
// above threshold - 6 dB and for HOLD after it drops, then fades out over RELEASE.
const HOLD = 0.25; // s: the gaps between words don't close it
const ATTACK = 0.002; // s: fast enough to keep the start of a word, slow enough not to click
const RELEASE = 0.08; // s

class NoiseGate extends AudioWorkletProcessor {
  static get parameterDescriptors() {
    return [{ name: 'threshold', defaultValue: -50, minValue: -100, maxValue: 0, automationRate: 'k-rate' }];
  }

  constructor() {
    super();
    this.gain = 0;
    this.hold = 0; // frames left before it starts to close
    this.on = true;
    this.done = false;
    this.port.onmessage = (e) => {
      if (e.data === 'close') this.done = true;
      else if (typeof e.data?.on === 'boolean') this.on = e.data.on;
    };
  }

  process([input], [output], { threshold }) {
    if (this.done) return false;
    if (!input.length) return true;
    if (!this.on) {
      this.gain = 1; // the next time it is on, it starts open: no fade-in over the first word
      this.hold = HOLD * sampleRate;
      for (let c = 0; c < output.length; c++) output[c].set(input[c] ?? input[0]);
      return true;
    }
    let sum = 0;
    for (const ch of input) for (const v of ch) sum += v * v;
    const db = 10 * Math.log10(sum / (input.length * input[0].length) || 1e-12);
    if (db > threshold[0] - (this.hold > 0 ? 6 : 0)) this.hold = HOLD * sampleRate;
    else this.hold -= input[0].length;
    const open = this.hold > 0;
    const step = 1 / ((open ? ATTACK : RELEASE) * sampleRate);
    for (let i = 0; i < input[0].length; i++) {
      this.gain = open ? Math.min(1, this.gain + step) : Math.max(0, this.gain - step);
      for (let c = 0; c < output.length; c++) output[c][i] = (input[c] ?? input[0])[i] * this.gain;
    }
    return true;
  }
}
registerProcessor('noise-gate', NoiseGate);

// Protect from clipping: a peak limiter with zero look-ahead. Per sample the gain drops at once to what puts the louder
// side on the ceiling (stereo linked) and recovers over ~80 ms; at rest it passes the samples as they are. It posts {gr}
// (dB, <= 0: the most gain reduction since the last) every 50 ms while it reduces, then one 0, for the amber bar.
const RELEASE_S = 0.08;
const GR_EVERY = 2400;

class Protect extends AudioWorkletProcessor {
  constructor({ processorOptions: { ceiling = 1 } = {} } = {}) {
    super();
    Object.assign(this, { ceiling, g: 1, min: 1, left: GR_EVERY, on: true, sent: 0, done: false, k: Math.exp(-1 / (RELEASE_S * sampleRate)) });
    this.port.onmessage = (e) => {
      if (e.data === 'close') this.done = true;
      else if (typeof e.data?.on === 'boolean') this.on = e.data.on;
    };
  }

  process([input], [output]) {
    const n = output[0]?.length ?? 128;
    const ch = Math.min(input.length, output.length);
    let { g, min } = this;
    for (let i = 0; i < n && ch; i++) {
      let x = 0;
      for (let k = 0; k < ch; k++) x = Math.max(x, Math.abs(input[k][i]));
      if (g < 1) g = Math.min(1, 1 - (1 - g) * this.k + 1e-7); // recovering, exactly 1 once there
      if (!this.on) g = 1;
      else if (x * g > this.ceiling) g = this.ceiling / x; // instant attack: this sample lands on the ceiling
      if (g < min) min = g;
      for (let k = 0; k < ch; k++) output[k][i] = g === 1 ? input[k][i] : input[k][i] * g;
    }
    this.g = ch ? g : 1;
    if ((this.left -= n) <= 0) {
      const gr = 20 * Math.log10(min);
      if (gr < 0 || this.sent < 0) this.port.postMessage({ gr });
      this.sent = gr;
      min = 1;
      this.left += GR_EVERY;
    }
    this.min = min;
    return !this.done;
  }
}
registerProcessor('protect', Protect);
