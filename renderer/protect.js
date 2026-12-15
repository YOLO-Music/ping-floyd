// Protect from clipping: a peak limiter on each call bus (rtc.makeBus), an AudioWorklet with zero look-ahead, so it adds
// no delay (it works inside the render quantum; a DynamicsCompressorNode has 6 ms of look-ahead). Per sample the gain
// drops at once to what puts the louder side on the ceiling (stereo linked: the image doesn't move) and recovers over
// ~80 ms; at rest it passes the samples as they are (bit-exact below the ceiling). The cost of no look-ahead: a sharp
// transient's first sample is turned down without a fade-in, a tiny distortion.
// processorOptions.ceiling: linear, in the bus's own scale. port: {on} (off: the samples as they are), 'close'. It posts {gr}
// (dB, ≤ 0: the most gain reduction since the last) every 50 ms at 48 kHz while it reduces, and one 0 when it stops, for
// the master strip's meter (at rest it posts nothing: no message to the page's thread 20 times a second for nothing).
const RELEASE_S = 0.08,
  GR_EVERY = 2400;

class Protect extends AudioWorkletProcessor {
  constructor({ processorOptions: { ceiling = 0.5 } = {} } = {}) {
    super();
    Object.assign(this, { ceiling, g: 1, min: 1, left: GR_EVERY, on: true, sent: 0, k: Math.exp(-1 / (RELEASE_S * sampleRate)) }); // k: 1 − g shrinks by it each sample
    this.port.onmessage = (e) => {
      if (e.data === 'close') this.done = true;
      else if (typeof e.data?.on === 'boolean') this.on = e.data.on;
    }; // close: its bus is gone
  }

  process([input], [output]) {
    const n = output[0]?.length ?? 128,
      ch = Math.min(input.length, output.length),
      c = this.ceiling;
    let { g, min } = this;
    for (let i = 0; i < n && ch; i++) {
      let x = 0;
      for (let k = 0; k < ch; k++) x = Math.max(x, Math.abs(input[k][i]));
      if (g < 1) g = Math.min(1, 1 - (1 - g) * this.k + 1e-7); // recovering, exactly 1 once there
      if (!this.on) g = 1;
      else if (x * g > c) g = c / x; // instant attack: this sample lands on the ceiling
      if (g < min) min = g;
      for (let k = 0; k < ch; k++) output[k][i] = g === 1 ? input[k][i] : input[k][i] * g;
    }
    this.g = ch ? g : 1; // nothing connected: silence, at rest
    if ((this.left -= n) <= 0) {
      const gr = 20 * Math.log10(min);
      if (gr < 0 || this.sent < 0) this.port.postMessage({ gr }); // reducing, or back to 0
      this.sent = gr;
      min = 1;
      this.left += GR_EVERY;
    }
    this.min = min;
    return !this.done; // a worklet runs until told to stop
  }
}
registerProcessor('protect', Protect);
