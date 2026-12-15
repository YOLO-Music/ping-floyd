// AudioWorklet: records a browser strip for a jam take (jam.js startWeb), from its first block on, as 24-bit PCM
// (little-endian, interleaved, channelCount channels): a chunk of bytes about every 0.25 s on the node's port, moved, not
// copied ({ bytes, dry }; jam.js passes them to main's take files). 'stop' (on the port: answered even when no block runs, e.g.
// its strip went) posts what's left and { end: true, from: the first block's frame, frames } and ends the processor.
// processorOptions.dry: a second input, the strip before Noise/Gate (#477), recorded in the same blocks as `dry` bytes,
// delayed by `lag` frames (what RNNoise and the live delay add to the first input), so the two files line up sample for
// sample and are the same length.
const CHUNK = 12288; // frames: 96 blocks of 128

class JamRec extends AudioWorkletProcessor {
  constructor(options) {
    super();
    const o = options.processorOptions ?? {};
    this.ch = o.channels ?? 2;
    this.buf = new Uint8Array(CHUNK * this.ch * 3);
    this.dry = o.dry ? new Uint8Array(this.buf.length) : null;
    this.lag = o.dry && o.lag > 0 ? new Float32Array(Math.round(o.lag) * this.ch) : null; // the dry side's delay line, zeros first
    this.at = 0; // in lag
    this.n = 0; // frames in buf
    this.frames = 0; // frames recorded
    this.from = null; // the first block's frame (currentFrame)
    this.port.onmessage = ({ data }) => {
      if (data !== 'stop' || this.done) return;
      this.flush();
      this.done = true;
      this.port.postMessage({ end: true, from: this.from ?? currentFrame, frames: this.frames });
    };
  }
  flush() {
    if (!this.n) return;
    const len = this.n * this.ch * 3,
      bytes = this.buf.slice(0, len),
      dry = this.dry?.slice(0, len);
    this.port.postMessage({ bytes, dry }, dry ? [bytes.buffer, dry.buffer] : [bytes.buffer]);
    this.n = 0;
  }
  put(buf, c, x) {
    const v = Math.round(Math.max(-1, Math.min(1, x || 0)) * 8388607),
      o = (this.n * this.ch + c) * 3;
    buf[o] = v & 255;
    buf[o + 1] = (v >> 8) & 255;
    buf[o + 2] = (v >> 16) & 255;
  }
  process([input, dry = []]) {
    if (this.done) return false;
    this.from ??= currentFrame;
    const n = input[0]?.length ?? 128; // no input (its strip went): silence, so the take keeps its time
    for (let i = 0; i < n; i++) {
      for (let c = 0; c < this.ch; c++) {
        this.put(this.buf, c, (input[c] ?? input[0])?.[i]);
        if (!this.dry) continue;
        let x = (dry[c] ?? dry[0])?.[i] || 0;
        if (this.lag) {
          const k = this.at * this.ch + c,
            y = this.lag[k];
          this.lag[k] = x;
          x = y;
        }
        this.put(this.dry, c, x);
      }
      if (this.lag) this.at = (this.at + 1) % (this.lag.length / this.ch);
      if (++this.n === CHUNK) this.flush();
    }
    this.frames += n;
    return true;
  }
}

registerProcessor('jam-rec', JamRec);
