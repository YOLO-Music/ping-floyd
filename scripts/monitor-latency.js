// What Chromium reports for hearing yourself (the mixer's Listen): per output, the AudioContext's baseLatency and
// outputLatency over time, underruns and clock speed, with latencyHint 'interactive' (the app's) and 0 (the smallest
// buffer the driver offers); per input, the capture latency of each frame (track.stats.latency; getSettings().latency
// is a constant). One muted app copy: nothing is heard, so this is the reported part of the round trip, not a cable
// measurement (no ADC/DAC, nor whatever a virtual device like Voicemeeter or Sonar adds after its endpoint).
// Usage: npm run monitor-latency   SINKS=<regex> outputs (default: the system default), INPUTS=<regex> (default: all),
// SECS=<s> per output and hint (default 10), PORT=<cdp port> (default 9461 + PF_PORT_OFFSET). Opens the real mics (reads stats only).
const { spawn } = require('child_process');
const fs = require('fs');
const os = require('os');
const path = require('path');
const electron = require('electron');
const { page } = require('./e2e');
const { ports } = require('./e2e-lib');

const SECS = Number(process.env.SECS) || 10;
const PORT = Number(process.env.PORT) || ports('monitor')[0];

const PROBE = `const ms = (s) => Math.round(s * 1000), lines = [];
  const devices = await navigator.mediaDevices.enumerateDevices();
  const sinkRe = ${JSON.stringify(process.env.SINKS || '')};
  const sinks = sinkRe ? devices.filter((d) => d.kind === 'audiooutput' && new RegExp(sinkRe, 'i').test(d.label)) : [{ deviceId: '', label: 'system default' }];
  for (const sink of sinks) for (const latencyHint of ['interactive', 0]) {
    const c = new AudioContext({ latencyHint, sampleRate: 48000, sinkId: sink.deviceId });
    const o = new OscillatorNode(c); o.connect(new GainNode(c, { gain: 0 })).connect(c.destination); o.start(); // silent, but rendering
    await c.resume(); await wait(300); // the first callbacks underrun everywhere
    const t0 = c.currentTime, w0 = performance.now(), u0 = c.playbackStats?.underrunEvents ?? 0, first = ms(c.outputLatency);
    await wait(${SECS * 1000});
    const speed = (c.currentTime - t0) / ((performance.now() - w0) / 1000);
    lines.push(sink.label.slice(0, 44).padEnd(45) + String(latencyHint).padEnd(12) + 'base ' + (c.baseLatency * 1000).toFixed(2).padEnd(6)
      + ' output ' + first + ' -> ' + ms(c.outputLatency) + ' ms  underruns ' + ((c.playbackStats?.underrunEvents ?? 0) - u0) + '  speed ' + speed.toFixed(4));
    await c.close();
  }
  const inRe = ${JSON.stringify(process.env.INPUTS || '')}, groups = new Set();
  for (const d of devices) {
    if (d.kind !== 'audioinput' || groups.has(d.groupId) || (inRe && !new RegExp(inRe, 'i').test(d.label))) continue;
    groups.add(d.groupId);
    const s = await navigator.mediaDevices.getUserMedia({ audio: { deviceId: { exact: d.deviceId }, echoCancellation: false, noiseSuppression: false, autoGainControl: false, channelCount: 2 } });
    const t = s.getAudioTracks()[0]; await wait(1000);
    const st = t.stats; // ms; Chromium 125+
    lines.push('in  ' + d.label.slice(0, 40).padEnd(41) + (st ? 'capture ' + st.averageLatency.toFixed(1) + ' avg, ' + st.maximumLatency.toFixed(1) + ' max ms' : 'no track.stats'));
    s.getTracks().forEach((x) => x.stop());
  }
  return lines.join('\\n');`;

(async () => {
  require('../build/desktop').once(); // package.json's main is the bundle
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'pingfloyd-monlat-'));
  // --mute-audio: never heard (project rule); Chromium still opens the real output, so its reports are the real ones
  const proc = spawn(
    electron,
    [
      path.join(__dirname, '..'),
      `--remote-debugging-port=${PORT}`,
      `--user-data-dir=${dir}`,
      '--use-fake-ui-for-media-stream',
      '--mute-audio',
      '--disable-backgrounding-occluded-windows',
      ...process.argv.slice(2)
    ],
    { stdio: 'ignore' }
  );
  try {
    const X = await page(PORT);
    console.log(`${process.platform} ${await X('return navigator.userAgent.match(/Chrome\\/[\\d.]+/)[0]')} ${process.argv.slice(2).join(' ')}`);
    console.log(await X(PROBE));
  } catch (e) {
    console.log('FAIL', e.message);
    process.exitCode = 1;
  }
  await new Promise((r) => {
    proc.once('exit', r);
    proc.kill();
  });
  fs.rmSync(dir, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 });
})();
