// The jam room's recorder (an AudioWorklet): passes on what the input gives, sample for sample, with the frame
// (the AudioContext's clock) of each chunk, so jam.js knows exactly where a take starts. 'stop' sends the rest and ends.
const CHUNK = 4096; // frames per message (~85 ms at 48 kHz)
class JamRecorder extends AudioWorkletProcessor {
  constructor() {
    super();
    this.port.onmessage = (e) => { if (e.data === 'stop') this.stopping = true; };
  }
  flush(n) {
    if (this.buf) this.port.postMessage({ frame: this.frame, data: this.buf.map((b) => b.slice(0, n)) });
    this.buf = null;
  }
  process([input]) {
    if (this.stopping) {
      this.flush(this.n);
      this.port.postMessage({ done: true });
      return false;
    }
    if (!input?.length) return true;
    if (!this.buf) { this.buf = input.map(() => new Float32Array(CHUNK)); this.frame = currentFrame; this.n = 0; }
    input.forEach((ch, k) => this.buf[k]?.set(ch, this.n));
    this.n += input[0].length;
    if (this.n + input[0].length > CHUNK) this.flush(this.n);
    return true;
  }
}
registerProcessor('jam-recorder', JamRecorder);
