// AudioWorklet: plays another app's sound (16-bit stereo 48 kHz PCM chunks posted to the port; float32 with
// processorOptions.float, pf-host's unclamped call bus) into the mixer.
// Keeps only a small buffer: starts once TARGET is queued, refills after running dry, and drops backlog past MAX.
const TARGET = 960; // frames, 20 ms: rides out IPC timing jitter
const MAX = 4800; // frames, 100 ms: clock drift or a stall; jump back to TARGET instead of drifting late

class AppAudio extends AudioWorkletProcessor {
  constructor(options) {
    super();
    const float = options?.processorOptions?.float;
    this.ring = new Float32Array(48000 * 2); // 1 s stereo, interleaved
    this.read = 0;
    this.write = 0;
    this.queued = 0; // frames
    this.playing = false;
    this.port.onmessage = ({ data }) => {
      const bytes = data.buffer.slice(data.byteOffset, data.byteOffset + data.byteLength);
      const pcm = float ? new Float32Array(bytes) : new Int16Array(bytes), scale = float ? 1 : 1 / 32768;
      for (let i = 0; i < pcm.length; i++) {
        this.ring[this.write] = pcm[i] * scale;
        this.write = (this.write + 1) % this.ring.length;
      }
      this.queued += pcm.length / 2;
      if (this.queued > MAX) {
        const drop = this.queued - TARGET;
        this.read = (this.read + drop * 2) % this.ring.length;
        this.queued = TARGET;
      }
    };
  }

  process(_inputs, [[left, right]]) {
    const n = left.length;
    if (!this.playing && this.queued >= TARGET) this.playing = true;
    if (this.playing && this.queued < n) this.playing = false; // ran dry (app paused): wait for TARGET again
    if (!this.playing) return true; // outputs stay silent
    for (let i = 0; i < n; i++) {
      left[i] = this.ring[this.read];
      right[i] = this.ring[this.read + 1];
      this.read = (this.read + 2) % this.ring.length;
    }
    this.queued -= n;
    return true;
  }
}

registerProcessor('app-audio', AppAudio);
