// Clip that's ring buffer (clip.js): an AudioWorklet module that keeps the last N minutes of one stream, and the page's
// (and the tests') pure helpers for it. Dual-format: in the worklet it registers 'clip-ring'; in the page (index.html)
// and in Node (host.test.js) it only defines the helpers. 16-bit mono at 48 kHz: 96 KB a second, 5.8 MB a minute.
// The ring answers a number n on its port with its last ≤ n samples, oldest first, in pieces of PIECE samples, one per
// render quantum ({ end, total, at, pcm }: end is the context frame just after the newest sample asked for, so clips from
// several rings line up on the context's clock (clipAlign); at is the piece's place in the total), never a whole 5-min
// copy in one quantum of the thread that renders the call. 'stop' ends it.
const PIECE = 24000; // samples (48 KB) a quantum: 5 min of one stream in 600 quanta (~1.6 s)

// One block of 1–2 channels into the ring as 16-bit mono ((L + R) / 2, clamped) from w; returns the next w.
// No input (its track went, or nothing connected): frames of silence, so the ring keeps time.
function ringPut(ring: Int16Array, w: number, input: Float32Array[] | undefined, frames = 128) {
  const l = input?.[0],
    r = input?.[1] ?? l;
  for (let i = 0; i < frames; i++) {
    const v = l && r ? (l[i] + r[i]) / 2 : 0;

    ring[w] = Math.round(Math.max(-1, Math.min(1, v)) * 32767);
    if (++w === ring.length) w = 0;
  }
  return w;
}
// n samples of the ring from index `at` on, wrapping, as a copy
function ringRead(ring: Int16Array, at: number, n: number) {
  const out = new Int16Array(n),
    from = at % ring.length,
    first = Math.min(n, ring.length - from);
  out.set(ring.subarray(from, from + first));
  out.set(ring.subarray(0, n - first), first);
  return out;
}
// Rings' answers [{ end, pcm }] -> { length, pcm: [Int16Array(length)] }: one window ending at the earliest end (a ring
// asked a block later has a block more), at most `frames` long and as long as the longest; a shorter stream (a friend
// who joined later, a ring made later) is padded with silence at the start, so every track starts at the same instant.
function clipAlign(parts: { end: number; pcm: Int16Array }[], frames: number) {
  const end = Math.min(...parts.map((p) => p.end));
  const upTo = parts.map((p) => p.pcm.subarray(0, Math.max(0, p.pcm.length - (p.end - end))));
  const length = Math.min(frames, Math.max(0, ...upTo.map((u) => u.length)));
  return {
    length,
    pcm: upTo.map((u) => {
      const take = u.subarray(Math.max(0, u.length - length));
      if (take.length === length) return take; // no copy: a view of the answer
      const out = new Int16Array(length);
      out.set(take, length - take.length);
      return out;
    })
  };
}
// A 16-bit mono WAV of the samples (the platforms we ship are little-endian, as WAV is: the samples copy as they are)
function wav16(pcm: Int16Array, rate = 48000) {
  const out = new Uint8Array(44 + pcm.byteLength),
    d = new DataView(out.buffer);
  const text = (at: number, s: string) => [...s].forEach((c, i) => d.setUint8(at + i, c.charCodeAt(0)));
  text(0, 'RIFF');
  d.setUint32(4, 36 + pcm.byteLength, true);
  text(8, 'WAVE');
  text(12, 'fmt ');
  d.setUint32(16, 16, true);
  d.setUint16(20, 1, true);
  d.setUint16(22, 1, true);
  d.setUint32(24, rate, true);
  d.setUint32(28, rate * 2, true);
  d.setUint16(32, 2, true);
  d.setUint16(34, 16, true);
  text(36, 'data');
  d.setUint32(40, pcm.byteLength, true);
  out.set(new Uint8Array(pcm.buffer, pcm.byteOffset, pcm.byteLength), 44);
  return out;
}

if (typeof registerProcessor === 'function') {
  registerProcessor(
    'clip-ring',
    class extends AudioWorkletProcessor {
      ring: Int16Array;
      w = 0;
      filled = 0;
      end = currentFrame;
      stop = false;
      out: { from: number; total: number; at: number; end: number } | null = null; // the answer being sent, a piece a quantum
      constructor({ processorOptions }: { processorOptions: { frames: number } }) {
        super();
        this.ring = new Int16Array(processorOptions.frames);
        this.port.onmessage = ({ data }) => {
          if (data === 'stop') {
            this.stop = true;
            return;
          }
          const total = Math.max(0, Math.min(data, this.filled)); // sent from process(), oldest first
          this.out = { from: this.w - total + this.ring.length, total, at: 0, end: this.end };
        };
      }
      process([input]: Float32Array[][]) {
        if (this.stop) return false;
        const o = this.out;
        if (o) {
          // read before this quantum writes: a whole-ring answer starts where the next write lands
          const n = Math.min(PIECE, o.total - o.at),
            pcm = ringRead(this.ring, o.from + o.at, n);
          this.port.postMessage({ end: o.end, total: o.total, at: o.at, pcm }, [pcm.buffer]); // transferred: pcm is empty after
          o.at += n;
          if (o.at >= o.total) this.out = null;
        }
        const frames = input[0]?.length ?? 128;
        this.w = ringPut(this.ring, this.w, input, frames);
        this.filled = Math.min(this.ring.length, this.filled + frames);
        this.end = currentFrame + frames;
        return true;
      }
    }
  );
}

export { clipAlign, wav16, ringPut, ringRead };
