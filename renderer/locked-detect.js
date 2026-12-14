// Spike (locked-stream-spike): an AudioWorklet that finds each channel's burst onsets (|x| > 0.1 after >= 100 ms quiet)
// and posts {ch, f (context frame), hz (zero crossings over 15 ms)}; on the audio thread, so a page stall can't skew it.
registerProcessor('locked-detect', class extends AudioWorkletProcessor {
  constructor() { super(); this.st = []; }
  process([input]) {
    input.forEach((d, c) => {
      const s = (this.st[c] ??= { quiet: 0, n: -1 });
      for (let i = 0; i < d.length; i++) {
        const v = d[i];
        if (s.n >= 0) { if ((v >= 0) !== (s.prev >= 0)) s.zc++; s.prev = v; if (++s.n >= 720) { s.hit.hz = Math.round(s.zc / 2 / 0.015); this.port.postMessage(s.hit); s.n = -1; } }
        if (Math.abs(v) > 0.1) {
          if (s.quiet > 4800) { s.hit = { ch: c, f: currentFrame + i }; s.n = 0; s.zc = 0; s.prev = v; }
          s.quiet = 0;
        } else s.quiet++;
      }
    });
    return true;
  }
});
