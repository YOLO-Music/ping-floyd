// Clip that's ring buffer (clip.js): an AudioWorklet module that keeps the last N minutes of one stream, and the page's
// (and the tests') pure helpers for it. Dual-format: in the worklet it registers 'clip-ring'; in the page (index.html)
// and in Node (host.test.js) it only defines the helpers. 16-bit mono at 48 kHz: 96 KB a second, 5.8 MB a minute.
// The ring answers a number n on its port with { end, pcm }: its last ≤ n samples (moved) and the context frame just
// after the newest, so clips from several rings line up on the context's clock (clipAlign). 'stop' ends it.

// One block of 1–2 channels into the ring as 16-bit mono ((L + R) / 2, clamped) from w; returns the next w.
// No input (its track went, or nothing connected): frames of silence, so the ring keeps time.
function ringPut(ring, w, input, frames = 128) {
  const l = input?.[0], r = input?.[1] ?? l;
  for (let i = 0; i < frames; i++) {
    const v = l ? (l[i] + r[i]) / 2 : 0;
    ring[w] = Math.round(Math.max(-1, Math.min(1, v)) * 32767);
    if (++w === ring.length) w = 0;
  }
  return w;
}
// The last n samples (at most what was written: `filled`) in time order, from a ring whose next write is at w
function ringLast(ring, w, filled, n) {
  n = Math.max(0, Math.min(n, filled, ring.length));
  const out = new Int16Array(n), from = (w - n + ring.length) % ring.length, first = Math.min(n, ring.length - from);
  out.set(ring.subarray(from, from + first));
  out.set(ring.subarray(0, n - first), first);
  return out;
}
// Rings' answers [{ end, pcm }] -> { length, pcm: [Int16Array(length)] }: one window ending at the earliest end (a ring
// asked a block later has a block more), at most `frames` long and as long as the longest; a shorter stream (a friend
// who joined later, a ring made later) is padded with silence at the start, so every track starts at the same instant.
function clipAlign(parts, frames) {
  const end = Math.min(...parts.map((p) => p.end));
  const upTo = parts.map((p) => p.pcm.subarray(0, Math.max(0, p.pcm.length - (p.end - end))));
  const length = Math.min(frames, Math.max(0, ...upTo.map((u) => u.length)));
  return { length, pcm: upTo.map((u) => { const out = new Int16Array(length), take = u.subarray(Math.max(0, u.length - length)); out.set(take, length - take.length); return out; }) };
}
// A 16-bit mono WAV of the samples (the platforms we ship are little-endian, as WAV is: the samples copy as they are)
function wav16(pcm, rate = 48000) {
  const out = new Uint8Array(44 + pcm.byteLength), d = new DataView(out.buffer);
  const text = (at, s) => [...s].forEach((c, i) => d.setUint8(at + i, c.charCodeAt(0)));
  text(0, 'RIFF'); d.setUint32(4, 36 + pcm.byteLength, true); text(8, 'WAVE');
  text(12, 'fmt '); d.setUint32(16, 16, true); d.setUint16(20, 1, true); d.setUint16(22, 1, true);
  d.setUint32(24, rate, true); d.setUint32(28, rate * 2, true); d.setUint16(32, 2, true); d.setUint16(34, 16, true);
  text(36, 'data'); d.setUint32(40, pcm.byteLength, true);
  out.set(new Uint8Array(pcm.buffer, pcm.byteOffset, pcm.byteLength), 44);
  return out;
}

if (typeof registerProcessor === 'function') {
  registerProcessor('clip-ring', class extends AudioWorkletProcessor {
    constructor({ processorOptions }) {
      super();
      this.ring = new Int16Array(processorOptions.frames);
      this.w = 0;
      this.filled = 0;
      this.end = currentFrame;
      this.port.onmessage = ({ data }) => {
        if (data === 'stop') { this.stop = true; return; }
        const pcm = ringLast(this.ring, this.w, this.filled, data);
        this.port.postMessage({ end: this.end, pcm }, [pcm.buffer]);
      };
    }
    process([input]) {
      if (this.stop) return false;
      const frames = input[0]?.length ?? 128;
      this.w = ringPut(this.ring, this.w, input, frames);
      this.filled = Math.min(this.ring.length, this.filled + frames);
      this.end = currentFrame + frames;
      return true;
    }
  });
}
if (typeof module === 'object') module.exports = { ringPut, ringLast, clipAlign, wav16 };
