// AudioWorklet: plays another app's sound (16-bit stereo 48 kHz PCM chunks; float32 with processorOptions.float,
// pf-host's unclamped call bus) into the mixer. The chunks come on main's MessagePort ({ pcm: port } on this node's
// port, rtc.pcmInto), never through the page's main thread; 'close' closes it and ends the processor. Posts 'dry' when it runs dry.
// Keeps only a small buffer: starts once TARGET is queued, refills after running dry, and drops backlog past MAX.
// The sender's clock differs from ours by up to ~100 ppm, so the read rate is steered (cubic interpolation) to hold
// the buffer at TARGET: steady drift never runs it dry or into MAX.
const TARGET = 960; // frames, 20 ms: rides out IPC timing jitter
const MAX = 4800; // frames, 100 ms: a stall; jump back to TARGET instead of staying late
const STEER = 0.002; // max read-rate change, ±0.2% (~3 cents): covers 10× the drift we expect

// 4-point cubic Hermite between y0 and y1 (linear would dull and wobble the treble as f moves)
const hermite = (ym, y0, y1, y2, f) => {
  const c1 = 0.5 * (y1 - ym),
    c2 = ym - 2.5 * y0 + 2 * y1 - 0.5 * y2,
    c3 = 0.5 * (y2 - ym) + 1.5 * (y0 - y1);
  return ((c3 * f + c2) * f + c1) * f + y0;
};

class AppAudio extends AudioWorkletProcessor {
  constructor(options) {
    super();
    const float = options?.processorOptions?.float;
    this.ring = new Float32Array(48000 * 2); // 1 s stereo, interleaved
    this.read = 0;
    this.frac = 0; // position between frame `read` and the next, 0..1
    this.write = 0;
    this.queued = 0; // frames
    this.level = 0; // queued just after a chunk arrives, smoothed (~0.5 s)
    this.playing = false;
    const feed = ({ data }) => {
      // read in place (a DataView: the chunk may sit at any offset), no copy per chunk on the audio thread
      const pcm = new DataView(data.buffer, data.byteOffset, data.byteLength),
        n = data.byteLength >> (float ? 2 : 1);
      for (let i = 0; i < n; i++) {
        this.ring[this.write] = float ? pcm.getFloat32(i * 4, true) : pcm.getInt16(i * 2, true) / 32768;
        this.write = (this.write + 1) % this.ring.length;
      }
      this.queued += n / 2;
      if (this.queued > MAX) {
        const drop = this.queued - TARGET;
        this.read = (this.read + drop * 2) % this.ring.length;
        this.queued = TARGET;
        this.playing = false; // restart cleanly below (resets the drift estimate)
      }
      this.level += (this.queued - this.level) * 0.02;
    };
    this.port.onmessage = ({ data }) => {
      if (data === 'close') {
        this.pcm?.close();
        this.done = true;
      } else (this.pcm = data.pcm).onmessage = feed;
    };
  }

  process(_inputs, [[left, right]]) {
    if (this.done) return false; // its strip went: let the processor be collected
    const n = left.length;
    if (!this.playing && this.queued >= TARGET) {
      this.playing = true;
      this.level = this.queued;
    }
    // ran dry (app paused): wait for TARGET again. The last sample reads up to 2 frames past offset 128 (rate ≤ 1.002)
    if (this.playing && this.queued < n + 3) {
      this.playing = false;
      this.port.postMessage('dry');
    } // e2e: no gap in a UI stall
    if (!this.playing) return true; // outputs stay silent
    const ring = this.ring,
      len = ring.length;
    // fuller than TARGET: read a little faster; emptier: slower
    const rate = 1 + Math.max(-STEER, Math.min(STEER, (this.level - TARGET) / 120000));
    for (let i = 0; i < n; i++) {
      const a = this.read,
        z = (a + len - 2) % len,
        b = (a + 2) % len,
        c = (a + 4) % len,
        f = this.frac;
      left[i] = hermite(ring[z], ring[a], ring[b], ring[c], f);
      right[i] = hermite(ring[z + 1], ring[a + 1], ring[b + 1], ring[c + 1], f);
      const step = Math.floor(f + rate);
      this.frac = f + rate - step;
      this.read = (a + step * 2) % len;
      this.queued -= step;
    }
    return true;
  }
}

registerProcessor('app-audio', AppAudio);
