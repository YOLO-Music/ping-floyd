// Electron drives pf-host and plays its feed through the app's own Add-app worklet (renderer/app-audio.js), as
// main.js does for loopback-capture: pf-host stdout (16-bit stereo 48 kHz) -> main -> webContents.send -> worklet.
//   npx electron native-monitor/electron-feed.js [pf-host args...]
// Muted window (--mute-audio) and pf-host's interface output is silent (OUT_GAIN 0): nothing is heard.
const { app, BrowserWindow, ipcMain } = require('electron');
const { spawn } = require('child_process');
const path = require('path');

const EXE = path.join(__dirname, 'engine/build/out/pf-host_artefacts/Release/pf-host.exe');
const ARGS = process.argv.slice(2).filter((a) => !a.startsWith('--inspect') && a !== '.' && !a.endsWith('electron-feed.js'));
const HOST_ARGS = ARGS.length ? ARGS : ['--device', 'Focusrite USB ASIO', '--buffer', '64', '--program', '3', '--tone', '--feed', '--secs', '10'];

app.commandLine.appendSwitch('mute-audio');
app.whenReady().then(async () => {
  const win = new BrowserWindow({ show: false, webPreferences: { nodeIntegration: true, contextIsolation: false } });
  const page = path.join(require('os').tmpdir(), 'pf-feed.html'); // a file: page is a secure context (AudioWorklet); data: is not
  require('fs').writeFileSync(page, '<title>feed</title>');
  await win.loadFile(page);
  await win.webContents.executeJavaScript(`(async () => {
    const { ipcRenderer } = require('electron');
    const fs = require('fs');
    const actx = new AudioContext({ sampleRate: 48000, latencyHint: 'interactive' });
    const url = URL.createObjectURL(new Blob([fs.readFileSync(${JSON.stringify(path.join(__dirname, '../renderer/app-audio.js'))})], { type: 'text/javascript' }));
    await actx.audioWorklet.addModule(url);
    const node = new AudioWorkletNode(actx, 'app-audio', { numberOfInputs: 0, outputChannelCount: [2] });
    const an = new AnalyserNode(actx, { fftSize: 2048 });
    node.connect(an).connect(actx.destination);
    await actx.resume();
    const gaps = []; let last = 0, chunks = 0, peak = 0;
    const buf = new Float32Array(2048);
    setInterval(() => { an.getFloatTimeDomainData(buf); for (const v of buf) peak = Math.max(peak, Math.abs(v)); }, 20);
    ipcRenderer.on('pcm', (_e, chunk) => {
      const now = performance.now(); if (last) gaps.push(now - last); last = now; chunks++;
      node.port.postMessage(chunk);
    });
    ipcRenderer.on('done', () => {
      const q = (p) => gaps.sort((a, b) => a - b)[Math.floor(gaps.length * p)]?.toFixed(2);
      ipcRenderer.send('result', { chunks, gapMs: { p50: q(0.5), p99: q(0.99), max: q(0.9999) }, workletPeak: +peak.toFixed(3) });
    });
  })()`);

  const host = spawn(EXE, HOST_ARGS, { stdio: ['ignore', 'pipe', 'pipe'] });
  let rest = Buffer.alloc(0), bytes = 0;
  host.stdout.on('data', (d) => {
    bytes += d.length;
    const all = Buffer.concat([rest, d]);
    const n = all.length - (all.length % 4); // whole stereo frames only
    rest = all.subarray(n);
    if (n) win.webContents.send('pcm', all.subarray(0, n));
  });
  host.stderr.on('data', (d) => process.stdout.write(d.toString().replace(/"programs": \[[^\]]*\], /, '').replace(/"bufferSizes": \[[^\]]*\], /, '')));
  host.on('exit', (code) => {
    console.log('pf-host exited', code, 'feed bytes', bytes, `(${(bytes / 4 / 48000).toFixed(2)} s of audio)`);
    ipcMain.once('result', (_e, r) => { console.log('renderer', JSON.stringify(r)); app.quit(); });
    win.webContents.send('done');
  });
  app.on('before-quit', () => host.kill());
});
