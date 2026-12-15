// The chat riff recorder's capture (riff.js): an AudioWorklet module (its own scope, not in index.html). It posts the
// mix's two channels to the page in 4096-frame batches (~12 a second); 'stop' posts what's left, then 'done'.
const BATCH = 4096;
registerProcessor(
  'riff-rec',
  class extends AudioWorkletProcessor {
    constructor() {
      super();
      this.buf = [new Float32Array(BATCH), new Float32Array(BATCH)];
      this.n = 0;
      this.port.onmessage = () => {
        this.stop = true;
      };
    }
    flush() {
      if (this.n) this.port.postMessage(this.buf.map((c) => c.slice(0, this.n)));
      this.n = 0;
    }
    process([input]) {
      if (this.stop) {
        this.flush();
        this.port.postMessage('done');
        return false;
      }
      const frames = input[0]?.length ?? 128; // nothing connected: silence
      for (let k = 0; k < 2; k++) {
        const src = input[k] ?? input[0];
        if (src) this.buf[k].set(src, this.n);
        else this.buf[k].fill(0, this.n, this.n + frames);
      }
      this.n += frames;
      if (this.n >= BATCH) this.flush();
      return true;
    }
  }
);
