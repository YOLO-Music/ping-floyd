// Take sync (#534's design): where the song you played along to sits in what your mic recorded, and how fast the two
// clocks ran apart. GCC-PHAT (Knapp & Carter 1976: the cross-spectrum divided by its magnitude, inverse FFT, parabolic
// peak interpolation) on 2 s windows at 16 kHz, one every 10 s of the take, each against the song's mix (click and
// count-in included) over that window's range plus the search range on each side; a Theil-Sen line through the
// windows' offsets gives the offset and the rate. Pure, for jam-sync-worker.js (off the page's thread) and Node's tests
// (test/host.test.js). The FFT is the textbook radix-2 one, written here.
const SYNC_DOWN = 3; // 48 kHz -> 16 kHz: keeps a Bluetooth headset's band, a third of the memory, plenty for timing
const SYNC_WINDOW = 2 * 48000; // take frames
const SYNC_EVERY = 10 * 48000;
const SYNC_CONF = 1.5; // a window counts when its peak is this much over the next one outside ±1 ms
const SYNC_AGREE = 24; // 0.5 ms (48 kHz samples): the windows within this of the line
// the decimator's low-pass: a Blackman-windowed sinc, 6 kHz (its stopband starts below 16 kHz's Nyquist)
const SYNC_FIR = Array.from({ length: 63 }, (_, i) => {
  const t = i - 31,
    w = 0.42 - 0.5 * Math.cos((2 * Math.PI * i) / 62) + 0.08 * Math.cos((4 * Math.PI * i) / 62);
  return (t ? Math.sin((2 * Math.PI * 6000 * t) / 48000) / (Math.PI * t) : (2 * 6000) / 48000) * w;
});

// The forward DFT, in place; re.length a power of 2
function fft(re, im) {
  const n = re.length;
  for (let i = 1, j = 0; i < n; i++) {
    let bit = n >> 1;
    for (; j & bit; bit >>= 1) j ^= bit;
    j ^= bit;
    if (i < j) {
      let t = re[i];
      re[i] = re[j];
      re[j] = t;
      t = im[i];
      im[i] = im[j];
      im[j] = t;
    }
  }
  for (let len = 2; len <= n; len *= 2) {
    const a = (-2 * Math.PI) / len,
      wr = Math.cos(a),
      wi = Math.sin(a),
      half = len / 2;
    for (let i = 0; i < n; i += len) {
      let cr = 1,
        ci = 0;
      for (let k = i; k < i + half; k++) {
        const q = k + half,
          tr = re[q] * cr - im[q] * ci,
          ti = re[q] * ci + im[q] * cr;
        re[q] = re[k] - tr;
        im[q] = im[k] - ti;
        re[k] += tr;
        im[k] += ti;
        const c = cr * wr - ci * wi;
        ci = cr * wi + ci * wr;
        cr = c;
      }
    }
  }
}

// 48 kHz mono -> 16 kHz, low-passed: y[j] is x[3j] (zero phase, so the take's and the song's windows line up)
function decimate(x) {
  const y = new Float32Array(Math.floor(x.length / SYNC_DOWN)),
    half = (SYNC_FIR.length - 1) / 2;
  for (let j = 0; j < y.length; j++) {
    let s = 0;
    for (let k = Math.max(0, half - SYNC_DOWN * j), e = Math.min(SYNC_FIR.length, x.length + half - SYNC_DOWN * j); k < e; k++) s += SYNC_FIR[k] * x[SYNC_DOWN * j + k - half];
    y[j] = s;
  }
  return y;
}

// Where `x` (a take window) sits in `ref` (longer, the search range): { lag, conf } at 16 kHz, x[0] heard ref[lag]
// (fractional); conf: the peak over the highest value outside ±1 ms of it (and of the highest, a reflection; 0 when the
// range has none: nothing to compare). null with nothing heard.
function syncLag(x, ref) {
  let n = 1;
  while (n < ref.length) n *= 2; // ≥ ref: the lags 0..ref.length - x.length don't wrap
  const ar = new Float64Array(n),
    ai = new Float64Array(n),
    br = new Float64Array(n),
    bi = new Float64Array(n);
  ar.set(x);
  br.set(ref);
  fft(ar, ai);
  fft(br, bi);
  const band = Math.floor((n * 6000) / 16000); // the decimator's: whitening the bins above would only weigh edge leakage
  for (let k = 0; k < n; k++) {
    if (k > band && k < n - band) {
      ar[k] = ai[k] = 0;
      continue;
    }
    const re = ar[k] * br[k] + ai[k] * bi[k],
      im = ar[k] * bi[k] - ai[k] * br[k],
      m = Math.hypot(re, im) || 1; // conj(X)·R, whitened (PHAT)
    ar[k] = re / m;
    ai[k] = -im / m; // conjugated: its forward FFT's real part is the inverse FFT's (unscaled: only peaks are compared)
  }
  fft(ar, ai);
  const c = ar.subarray(0, ref.length - x.length + 1);
  let top = 0;
  for (let k = 1; k < c.length; k++) if (c[k] > c[top]) top = k;
  if (!(c[top] > 0)) return null;
  // the earliest arrival within 6 dB of the highest peak, up to 10 ms before it: the latest song position (a desk or
  // wall reflection is heard later, and may be the louder). 6 dB here, after whitening, is about 2 dB in the air.
  let at = top;
  for (let k = Math.min(c.length - 2, top + 160); k > top; k--)
    if (c[k] >= c[top] / 2 && c[k] >= c[k - 1] && c[k] >= c[k + 1]) {
      at = k;
      break;
    }
  let next = 0;
  for (let k = 0; k < c.length; k++) if (Math.abs(k - at) > 16 && Math.abs(k - top) > 16 && c[k] > next) next = c[k];
  const l = c[at - 1],
    m = c[at],
    r = c[at + 1],
    d = l - 2 * m + r;
  return { lag: at + (at > 0 && at < c.length - 1 && d < 0 ? (l - r) / (2 * d) : 0), conf: next > 0 ? m / next : 0 };
}

const median = (v) => {
  const s = [...v].sort((a, b) => a - b),
    h = s.length >> 1;
  return s.length % 2 ? s[h] : (s[h - 1] + s[h]) / 2;
};
// The song in the take: windows [{at: its take frame, x: 16 kHz}] (SyncTake's), refs[i] window i's reference {at: the
// song sample of its x[0] (48 kHz), x: 16 kHz, longer than the window by the search range on each side}.
// { at: the song sample heard at take frame 0, rate: song samples per take frame (ppm = (rate - 1) * 1e6), windows: how
// many agree }: song sample heard at take frame f = at + rate * f. null: fewer than 3 confident windows agree within
// 0.5 ms around the line (the mic didn't hear the song).
function findSong(windows, refs) {
  const pts = [];
  windows.forEach((w, i) => {
    const r = refs[i],
      l = r && r.x.length > w.x.length ? syncLag(w.x, r.x) : null;
    if (l && l.conf >= SYNC_CONF) pts.push([w.at, r.at + l.lag * SYNC_DOWN]);
  });
  if (pts.length < 3) return null;
  const slopes = [];
  for (let i = 0; i < pts.length; i++) for (let j = i + 1; j < pts.length; j++) slopes.push((pts[j][1] - pts[i][1]) / (pts[j][0] - pts[i][0]));
  const rate = median(slopes),
    at = median(pts.map(([f, s]) => s - rate * f)),
    agree = pts.filter(([f, s]) => Math.abs(s - at - rate * f) <= SYNC_AGREE).length;
  return agree >= 3 && Math.abs(rate - 1) <= 1e-3 ? { at, rate, windows: agree } : null; // real clocks: ~±100 ppm
}

// A take's sync windows as it's recorded: add() its 24-bit chunks (jam-rec.js's: little-endian, interleaved), mixed
// to mono; keeps a 2 s window every 10 s, at 16 kHz ({at: take frame, x}), the rest dropped.
class SyncTake {
  frames = 0;
  windows = [];
  buf = new Float32Array(SYNC_WINDOW);
  add(bytes, channels) {
    const n = bytes.length / (3 * channels);
    for (let i = 0; i < n; i++, this.frames++) {
      const k = this.frames % SYNC_EVERY;
      if (k >= SYNC_WINDOW) continue;
      let s = 0;
      for (let c = 0, b = 3 * i * channels; c < channels; c++, b += 3) s += ((bytes[b] | (bytes[b + 1] << 8) | (bytes[b + 2] << 16)) << 8) >> 8;
      this.buf[k] = s / channels / 8388608;
      if (k === SYNC_WINDOW - 1) this.windows.push({ at: this.frames - k, x: decimate(this.buf) });
    }
  }
}

if (typeof module !== 'undefined') module.exports = { decimate, syncLag, findSong, SyncTake, SYNC_WINDOW, SYNC_EVERY };
