// node scripts/mp3-check.js: encodes test signals with renderer/mp3.ts, decodes them with Chromium's own MP3 decoder in a
// hidden, muted Electron window and checks level, SNR, length and channel order; then times a 4-minute stereo encode.
// Not in npm test: it starts Electron (Linux needs a display: CI runs it under xvfb-run) and takes ~20 s.
const path = require('path');
const { encodeMp3 } = require('../renderer/mp3.ts');

if (!process.versions.electron) {
  // --no-sandbox on Linux: CI's chrome-sandbox isn't setuid root, and the page is only about:blank
  const r = require('child_process').spawnSync(require('electron'), [__filename, '--mute-audio', ...(process.platform === 'linux' ? ['--no-sandbox'] : [])], { stdio: 'inherit' });
  process.exit(r.status ?? 1);
}

const { app, BrowserWindow } = require('electron');
app.commandLine.appendSwitch('mute-audio');
app.disableHardwareAcceleration();

let seed = 1;
const rand = () => ((seed = (Math.imul(seed, 1103515245) + 12345) >>> 0) / 2 ** 32) * 2 - 1;
const tone = (n, sr, f, amp) => Float32Array.from({ length: n }, (_, i) => amp * Math.sin((2 * Math.PI * f * i) / sr));
const sum = (...xs) => xs[0].map((_, i) => xs.reduce((s, x) => s + x[i], 0));

// Best lag of `got` against `ref` (decoder delay), searched over 0..3000 samples on the first second.
function align(ref, got) {
  let best = 0,
    bestC = -Infinity;
  const m = Math.min(ref.length, 48000);
  for (let lag = 0; lag < 3000; lag++) {
    let c = 0;
    for (let i = 0; i < m; i++) c += ref[i] * (got[i + lag] || 0);
    if (c > bestC) {
      bestC = c;
      best = lag;
    }
  }
  return best;
}
const snr = (ref, got, lag) => {
  let s = 0,
    e = 0;
  for (let i = 0; i < ref.length; i++) {
    s += ref[i] ** 2;
    e += (got[i + lag] - ref[i]) ** 2;
  }
  return 10 * Math.log10(s / e);
};
const gain = (ref, got, lag) => {
  let a = 0,
    b = 0;
  for (let i = 0; i < ref.length; i++) {
    a += ref[i] * got[i + lag];
    b += ref[i] ** 2;
  }
  return a / b;
};
const energy = (x) => x.reduce((s, v) => s + v * v, 0);

app.whenReady().then(async () => {
  const win = new BrowserWindow({ show: false });
  await win.loadURL('about:blank');
  const decode = (mp3, sr) =>
    win.webContents.executeJavaScript(`(async () => {
    const bytes = Uint8Array.from(atob('${Buffer.from(mp3).toString('base64')}'), (c) => c.charCodeAt(0));
    const buf = await new OfflineAudioContext(2, ${sr}, ${sr}).decodeAudioData(bytes.buffer);
    return [...Array(buf.numberOfChannels)].map((_, i) => Array.from(buf.getChannelData(i)));
  })()`);

  let fail = 0;
  const check = (ok, msg) => {
    console.log(`${ok ? 'ok  ' : 'FAIL'} ${msg}`);
    if (!ok) fail++;
  };
  for (const [sr, kbps] of [
    [48000, 192],
    [44100, 192],
    [48000, 128],
    [48000, 320]
  ]) {
    const n = sr * 3;
    // noise first: its cross-correlation finds the decoder delay (tones repeat, so they can't); its SNR is capped by the
    // lowpass (CUTOFF), which drops all of white noise's treble. sine (L = R) runs M/S, leftOnly L/R.
    const cases = {
      noise: [Float32Array.from({ length: n }, () => 0.3 * rand()), Float32Array.from({ length: n }, () => 0.3 * rand())],
      sine: [tone(n, sr, 1000, 0.5), tone(n, sr, 1000, 0.5)],
      chord: [sum(...[220, 277.18, 329.63, 440].map((f) => tone(n, sr, f, 0.15))), sum(...[220, 277.18, 329.63, 554.37].map((f) => tone(n, sr, f, 0.15)))],
      leftOnly: [tone(n, sr, 440, 0.5), new Float32Array(n)],
      mono: [tone(n, sr, 1000, 0.5)]
    };
    let lag;
    for (const [name, chs] of Object.entries(cases)) {
      const mp3 = encodeMp3(chs, sr, kbps);
      const dec = await decode(mp3, sr);
      if (name === 'noise') {
        lag = align(chs[0], dec[0]);
        check(lag === 1057, `decoder delay ${lag} = 1057 (DELAY in mp3.ts)`);
      }
      const extra = dec[0].length - n - lag;
      const snrs = chs.map((c, i) => (energy(c) ? snr(c, dec[i], lag).toFixed(1) : '-')).join('/');
      console.log(`${sr} ${kbps}k ${name}: ${mp3.length} B, lag ${lag}, tail +${extra}, gain ${gain(chs[0], dec[0], lag).toFixed(3)}, SNR ${snrs} dB`);
      check(extra >= 0 && extra < 1152, `${name} length within a frame`);
      if (name === 'sine' || name === 'mono')
        check(
          chs.every((c, i) => snr(c, dec[i], lag) >= 20),
          `${name} SNR >= 20 dB`
        );
      if (name === 'leftOnly') {
        const db = 10 * Math.log10(energy(dec[1]) / energy(dec[0]));
        console.log(`  right/left ${db.toFixed(1)} dB`);
        check(db < -30, 'left tone stays left');
      }
    }
  }

  // speed: 4 minutes of stereo 48 kHz (a chord plus noise, so every band has something to code)
  const sr = 48000,
    n = sr * 240;
  const music = [0, 1].map((c) =>
    Float32Array.from({ length: n }, (_, i) => 0.2 * Math.sin((2 * Math.PI * (220 + c * 110) * i) / sr) + 0.15 * Math.sin((2 * Math.PI * 1318.5 * i) / sr) + 0.05 * rand())
  );
  const t0 = performance.now();
  const big = encodeMp3(music, sr, 192);
  const secs = (performance.now() - t0) / 1000;
  console.log(`4 min stereo 48 kHz @192k: ${secs.toFixed(1)} s, ${(big.length / 1e6).toFixed(2)} MB (expect ${((240 * 192) / 8 / 1000).toFixed(2)})`);
  check(secs < 20, 'encodes 4 minutes in < 20 s');
  console.log(fail ? `${fail} failed` : 'all ok');
  app.exit(fail ? 1 : 0);
});
