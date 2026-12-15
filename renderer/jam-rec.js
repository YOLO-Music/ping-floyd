// AudioWorklet: records a browser strip for a jam take (jam.js startWeb), from its first block on, as 24-bit PCM
// (little-endian, interleaved, channelCount channels): a chunk of bytes about every 0.25 s on the node's port, moved, not
// copied ({ bytes }; jam.js passes them to main's take file). 'stop' (on the port: answered even when no block runs, e.g.
// its strip went) posts what's left and { end: true, from: the first block's frame, frames } and ends the processor.
const CHUNK = 12288; // frames: 96 blocks of 128

class JamRec extends AudioWorkletProcessor {
  constructor(options) {
    super();
    this.ch = options.processorOptions?.channels ?? 2;
    this.buf = new Uint8Array(CHUNK * this.ch * 3);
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
    const bytes = this.buf.slice(0, this.n * this.ch * 3);
    this.port.postMessage({ bytes }, [bytes.buffer]);
    this.n = 0;
  }
  process([input]) {
    if (this.done) return false;
    this.from ??= currentFrame;
    const n = input[0]?.length ?? 128; // no input (its strip went): silence, so the take keeps its time
    for (let i = 0; i < n; i++) {
      for (let c = 0; c < this.ch; c++) {
        const x = input[c] ?? input[0],
          v = Math.round(Math.max(-1, Math.min(1, x?.[i] || 0)) * 8388607),
          o = (this.n * this.ch + c) * 3;
        this.buf[o] = v & 255;
        this.buf[o + 1] = (v >> 8) & 255;
        this.buf[o + 2] = (v >> 16) & 255;
      }
      if (++this.n === CHUNK) this.flush();
    }
    this.frames += n;
    return true;
  }
}

registerProcessor('jam-rec', JamRec);
