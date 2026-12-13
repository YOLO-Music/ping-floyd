// AudioWorklets for jam audio (rtc.js, jam section). A packet is a 4-byte sequence number, then `frames` frames of
// 16-bit stereo PCM at 48 kHz. 'jam-send' turns the mix into packets; 'jam-play' plays one friend's packets through
// a small jitter buffer of its own: it starts at TARGET, grows on an underrun, sheds a packet when the buffer stays
// deeper than it needs (a burst, or clock drift between two computers) and shrinks after a calm while.
const QUANTUM = 128; // frames per process() call
const SLOTS = 256; // packets kept: 680 ms at 128 frames
const MAX = 4800; // frames, 100 ms: the most the buffer may grow to
const s16 = (v) => Math.max(-32768, Math.min(32767, Math.round(v * 32767)));

class JamSend extends AudioWorkletProcessor {
  constructor({ processorOptions }) {
    super();
    this.frames = processorOptions.frames;
    this.seq = 0;
    this.n = 0; // frames in the packet being filled
    this.on = false;
    this.port.onmessage = ({ data }) => { this.on = data; };
  }

  process([[l, r = l]]) { // nothing connected: no channels, silence
    if (!this.on) return true;
    const pcm = new Int16Array(this.buf ??= new ArrayBuffer(4 + this.frames * 4), 4);
    for (let i = 0; i < QUANTUM; i++, this.n++) {
      pcm[2 * this.n] = l ? s16(l[i]) : 0;
      pcm[2 * this.n + 1] = r ? s16(r[i]) : 0;
    }
    if (this.n === this.frames) {
      new Uint32Array(this.buf, 0, 1)[0] = this.seq++;
      this.port.postMessage(this.buf, [this.buf]);
      this.buf = null;
      this.n = 0;
    }
    return true;
  }
}

class JamPlay extends AudioWorkletProcessor {
  constructor() {
    super();
    this.slots = new Array(SLOTS).fill(null); // { seq, pcm }
    this.next = -1; // the packet to play next
    this.newest = -1;
    this.frames = QUANTUM;
    this.pos = 0; // frames of `next` already played
    this.cur = null;
    this.gain = 1; // concealment fades: each lost packet in a row plays the last one at half the level
    this.target = 2 * QUANTUM; // frames buffered before playing (again)
    this.waiting = true;
    this.window = { low: Infinity, n: 0, calm: 0, longLow: Infinity };
    this.stats = { underruns: 0, lost: 0, dropped: 0, late: 0, played: 0, target: 0, depthSum: 0, quanta: 0 }; // depthSum / quanta: mean frames buffered
    this.port.onmessage = ({ data }) => {
      if (data === 'stop') return (this.stopped = true);
      const seq = new Uint32Array(data, 0, 1)[0];
      if (this.next < 0 || seq - this.next >= SLOTS / 2) { this.next = seq; this.pos = 0; this.waiting = true; } // first, or after a long gap
      if (seq < this.next) return this.stats.late++; // its turn has passed
      this.frames = (data.byteLength - 4) / 4;
      this.slots[seq % SLOTS] = { seq, pcm: new Int16Array(data, 4) };
      this.newest = Math.max(this.newest, seq);
    };
  }

  depth() { return (this.newest + 1 - this.next) * this.frames - this.pos; } // frames buffered, if none are missing

  process(_inputs, [[l, r]]) {
    if (this.stopped) return false;
    if (this.next < 0) return true;
    const d = this.depth(), w = this.window;
    if (this.waiting && d < this.target) return true; // outputs stay silent
    this.waiting = false;
    w.low = Math.min(w.low, d); w.n++; this.stats.depthSum += d; this.stats.quanta++;
    for (let i = 0; i < l.length; i++) {
      if (this.pos === 0) {
        const slot = this.slots[this.next % SLOTS];
        if (slot?.seq === this.next) { this.cur = slot.pcm; this.gain = 1; this.stats.played++; }
        else if (this.newest > this.next) { this.gain /= 2; this.stats.lost++; } // lost: repeat the last packet, fading
        else { // ran dry: silence until the buffer is deeper than before
          this.stats.underruns++; w.calm = 0;
          this.target = Math.min(MAX, this.target + QUANTUM);
          this.waiting = true;
          l.fill(0, i); r.fill(0, i);
          break;
        }
      }
      const k = 2 * this.pos, g = this.cur ? this.gain / 32768 : 0;
      l[i] = this.cur?.[k] * g || 0;
      r[i] = this.cur?.[k + 1] * g || 0;
      if (++this.pos === this.frames) { this.pos = 0; this.next++; }
    }
    if (w.n === 188) { // every ~0.5 s
      // deeper than needed the whole time: play one packet less (skipped, unheard: shortcut, a click; crossfade if it's audible)
      if (w.low >= this.target + this.frames) { this.next++; this.stats.dropped++; }
      w.longLow = Math.min(w.longLow, w.low);
      // 10 s without an underrun, and always a quantum to spare: try a smaller buffer
      if (++w.calm === 20) {
        if (w.longLow >= 2 * QUANTUM && this.target > QUANTUM) this.target -= QUANTUM;
        w.calm = 0; w.longLow = Infinity;
      }
      this.stats.target = this.target;
      this.port.postMessage(this.stats);
      w.low = Infinity; w.n = 0;
    }
    return true;
  }
}

registerProcessor('jam-send', JamSend);
registerProcessor('jam-play', JamPlay);
