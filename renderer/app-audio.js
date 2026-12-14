// AudioWorklet: plays another app's sound (16-bit stereo 48 kHz PCM chunks posted to the port) into the mixer.
// Keeps only a small buffer: starts once TARGET is queued, refills after running dry, and drops backlog past MAX.
// The sender's clock differs from ours by up to ~100 ppm, so the read rate is steered (linear interpolation) to hold
// the buffer at TARGET: steady drift never runs it dry or into MAX.
const TARGET = 960; // frames, 20 ms: rides out IPC timing jitter
const MAX = 4800; // frames, 100 ms: a stall; jump back to TARGET instead of staying late
const STEER = 0.002; // max read-rate change, ±0.2% (~3 cents): covers 10× the drift we expect

class AppAudio extends AudioWorkletProcessor {
  constructor() {
    super();
    this.ring = new Float32Array(48000 * 2); // 1 s stereo, interleaved
    this.read = 0;
    this.frac = 0; // position between frame `read` and the next, 0..1
    this.write = 0;
    this.queued = 0; // frames
    this.level = 0; // queued just after a chunk arrives, smoothed (~0.5 s)
    this.playing = false;
    this.port.onmessage = ({ data }) => {
      const pcm = new Int16Array(data.buffer.slice(data.byteOffset, data.byteOffset + data.byteLength));
      for (let i = 0; i < pcm.length; i++) {
        this.ring[this.write] = pcm[i] / 32768;
        this.write = (this.write + 1) % this.ring.length;
      }
      this.queued += pcm.length / 2;
      if (this.queued > MAX) {
        const drop = this.queued - TARGET;
        this.read = (this.read + drop * 2) % this.ring.length;
        this.queued = TARGET;
        this.playing = false; // restart cleanly below (resets the drift estimate)
      }
      this.level += (this.queued - this.level) * 0.02;
    };
  }

  process(_inputs, [[left, right]]) {
    const n = left.length;
    if (!this.playing && this.queued >= TARGET) { this.playing = true; this.level = this.queued; }
    if (this.playing && this.queued < n + 2) this.playing = false; // ran dry (app paused): wait for TARGET again
    if (!this.playing) return true; // outputs stay silent
    const ring = this.ring, len = ring.length;
    // fuller than TARGET: read a little faster; emptier: slower
    const rate = 1 + Math.max(-STEER, Math.min(STEER, (this.level - TARGET) / 120000));
    for (let i = 0; i < n; i++) {
      const a = this.read, b = (a + 2) % len, f = this.frac;
      left[i] = ring[a] + (ring[b] - ring[a]) * f;
      right[i] = ring[a + 1] + (ring[b + 1] - ring[a + 1]) * f;
      const step = Math.floor(f + rate);
      this.frac = f + rate - step;
      this.read = (a + step * 2) % len;
      this.queued -= step;
    }
    return true;
  }
}

registerProcessor('app-audio', AppAudio);
