// A jam take's recorder (#868), desktop's jam-rec.js for one mono mic: chunks of samples about every 0.25 s on the
// node's port, each with the context frame of its first sample. A message asks for what's left, then { end: true }.
class TakeRec extends AudioWorkletProcessor {
  constructor() {
    super();
    this.buf = new Float32Array(12288); // 96 blocks of 128
    this.n = 0;
    this.port.onmessage = () => {
      this.flush();
      this.done = true;
      this.port.postMessage({ end: true });
    };
  }
  flush() {
    if (!this.n) return;
    const pcm = this.buf.slice(0, this.n);
    this.port.postMessage({ frame: this.frame, pcm }, [pcm.buffer]);
    this.n = 0;
  }
  process([input]) {
    if (this.done) return false;
    if (!this.n) this.frame = currentFrame;
    const x = input[0];
    if (x) this.buf.set(x, this.n);
    else this.buf.fill(0, this.n, this.n + 128); // no input: silence, so the take keeps its time
    if ((this.n += 128) >= this.buf.length) this.flush();
    return true;
  }
}
registerProcessor('take-rec', TakeRec);
