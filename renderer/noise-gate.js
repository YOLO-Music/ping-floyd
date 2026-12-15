// @ts-check
// AudioWorklet: a noise gate for one mic input, like Discord's input sensitivity. Opens at once when a block's level
// (RMS over all channels, dB) passes `threshold`, stays open while it's above threshold - 6 dB and for HOLD after it
// drops, then fades out over RELEASE. No look-ahead, so no added delay. Own code, not the library's gate: that one cuts
// in and out without fades (clicks) and takes its threshold only when built, and a slider must not rebuild the mic.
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
    this.done = false;
    this.port.onmessage = () => { this.done = true; }; // 'destroy' from a strip's close(): let it be collected
  }

  process([input], [output], { threshold }) {
    if (this.done) return false;
    if (!input.length) return true;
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
