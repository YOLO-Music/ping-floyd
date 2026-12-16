// Spike M0a harness: headless, muted Chrome (no extra npm deps) calls the Rust binary.
// Our own signalling: plain HTTP from the page to here, one JSON line each way over the binary's stdin/stdout.
// usage: node run.mjs [call options for m0a-calls, e.g. --secs 20 --echo --apm]
import http from 'node:http';
import { spawn } from 'node:child_process';
import readline from 'node:readline';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const CHROME = process.env.CHROME || 'C:/Program Files/Google/Chrome/Application/chrome.exe';
const BIN = process.env.BIN || path.join(here, 'target/release/m0a-calls.exe');
const noiseOnly = process.argv.includes('--noise-only'); // Chrome sends broadband noise only (AEC3 handles a steady tone as stationary)
const args = process.argv.slice(2).filter((a) => a !== '--noise-only');
const secs = Number(args[args.indexOf('--secs') + 1]) || 20;
if (!args.includes('--secs')) args.push('--secs', String(secs));

const rust = spawn(BIN, ['call', ...args], { stdio: ['pipe', 'pipe', 'inherit'] });
let gotAnswer;
const answer = new Promise((r) => (gotAnswer = r));
readline.createInterface({ input: rust.stdout }).on('line', (l) => {
  if (l.startsWith('{"answer"')) gotAnswer(JSON.parse(l).answer);
  else console.log(l);
});

const PAGE = `<!doctype html><script>
const munge = (sdp) => {
  const pt = sdp.match(/a=rtpmap:(\\d+) opus\\/48000\\/2/i)?.[1];
  if (!pt) return sdp;
  return sdp.replace(/a=ptime:\\d+\\r\\n/g, '').replace(new RegExp('(a=fmtp:' + pt + ' )([^\\\\r\\\\n]*)', 'g'), (_, head, params) => {
    const set = new Map(params.split(';').filter(Boolean).map((p) => p.split('=')));
    for (const [k, v] of [['useinbandfec','1'],['stereo','1'],['sprop-stereo','1'],['maxaveragebitrate','510000'],['cbr','1']]) set.set(k, v);
    return head + [...set].map(([k, v]) => k + '=' + v).join(';') + '\\r\\na=ptime:10';
  });
};
const post = (u, b) => fetch(u, { method: 'POST', body: JSON.stringify(b) }).then((r) => r.json());
(async () => {
  const ac = new AudioContext({ sampleRate: 48000 });
  await ac.resume();
  const dest = ac.createMediaStreamDestination();
  const osc = ac.createOscillator(); osc.frequency.value = 880;
  const g = ac.createGain(); g.gain.value = ${noiseOnly ? 0 : 0.3}; osc.connect(g).connect(dest); osc.start();
  const nb = ac.createBuffer(1, 48000, 48000); const d = nb.getChannelData(0);
  for (let i = 0; i < d.length; i++) d[i] = (Math.random() * 2 - 1) * ${noiseOnly ? 0.4 : 0.1};
  const ns = ac.createBufferSource(); ns.buffer = nb; ns.loop = true; ns.connect(dest); ns.start();
  const an = ac.createAnalyser(); an.fftSize = 8192;
  const pc = new RTCPeerConnection();
  pc.addTrack(dest.stream.getAudioTracks()[0], dest.stream);
  pc.ontrack = (e) => {
    const s = new MediaStream([e.track]);
    const el = new Audio(); el.muted = true; el.srcObject = s; el.play(); // Chrome only feeds Web Audio a remote track an element plays
    ac.createMediaStreamSource(s).connect(an);
  };
  const offer = await pc.createOffer();
  await pc.setLocalDescription({ type: 'offer', sdp: munge(offer.sdp) });
  if (pc.iceGatheringState !== 'complete') await new Promise((r) => pc.addEventListener('icegatheringstatechange', () => pc.iceGatheringState === 'complete' && r()));
  const { sdp } = await post('/offer', { sdp: pc.localDescription.sdp });
  await pc.setRemoteDescription({ type: 'answer', sdp: munge(sdp) });
  post('/log', { answer_fmtp: sdp.split('\\r\\n').filter((l) => l.startsWith('a=fmtp:111') || l.startsWith('a=ptime')) });
  const fd = new Float32Array(an.frequencyBinCount), td = new Float32Array(an.fftSize);
  const bin = (hz) => Math.round(hz / (48000 / an.fftSize));
  let last = {}, t = 0;
  setInterval(async () => {
    an.getFloatFrequencyData(fd); an.getFloatTimeDomainData(td);
    let peak = 0; for (let i = 1; i < fd.length; i++) if (fd[i] > fd[peak]) peak = i;
    const rms = Math.sqrt(td.reduce((a, x) => a + x * x, 0) / td.length);
    const out = { t: ++t, state: pc.connectionState, rms_db: 20 * Math.log10(rms || 1e-9), peak_hz: Math.round(peak * 48000 / an.fftSize),
      bin440_db: fd[bin(440)], bin880_db: fd[bin(880)] };
    (await pc.getStats()).forEach((s) => {
      if (s.type === 'inbound-rtp' && s.kind === 'audio') {
        out.rx_kbps = last.rx ? ((s.bytesReceived - last.rx) * 8) / 1000 : null; last.rx = s.bytesReceived;
        out.jb_ms = s.jitterBufferEmittedCount ? (s.jitterBufferDelay / s.jitterBufferEmittedCount) * 1000 : null;
        out.concealed_pct = s.totalSamplesReceived ? (100 * s.concealedSamples) / s.totalSamplesReceived : null;
      }
      if (s.type === 'outbound-rtp' && s.kind === 'audio') { out.tx_kbps = last.tx ? ((s.bytesSent - last.tx) * 8) / 1000 : null; last.tx = s.bytesSent; }
      if (s.type === 'candidate-pair' && s.nominated && s.currentRoundTripTime != null) out.rtt_ms = s.currentRoundTripTime * 1000;
    });
    post('/log', out);
  }, 1000);
})().catch((e) => post('/log', { error: String(e) }));
</script>`;

const body = (req) => new Promise((r) => { let b = ''; req.on('data', (c) => (b += c)).on('end', () => r(JSON.parse(b))); });
const server = http.createServer(async (req, res) => {
  if (req.method === 'GET') return res.end(PAGE);
  const b = await body(req);
  if (req.url === '/offer') {
    rust.stdin.write(JSON.stringify({ sdp: b.sdp }) + '\n');
    return res.end(JSON.stringify({ sdp: await answer }));
  }
  console.log(JSON.stringify({ chrome: b }));
  res.end('{}');
});
server.listen(0, '127.0.0.1', () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'm0a-chrome-'));
  const chrome = spawn(CHROME, ['--headless=new', '--mute-audio', '--autoplay-policy=no-user-gesture-required',
    '--disable-features=WebRtcHideLocalIpsWithMdns', '--no-first-run', '--no-default-browser-check', `--user-data-dir=${dir}`,
    `http://127.0.0.1:${server.address().port}/`], { stdio: 'ignore' });
  rust.on('exit', (c) => { spawn('taskkill', ['/T', '/F', '/PID', String(chrome.pid)], { stdio: 'ignore' }); server.close(); setTimeout(() => { try { fs.rmSync(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 300 }); } catch {} process.exit(c ?? 1); }, 2000); });
  setTimeout(() => { rust.kill(); }, (secs + 20) * 1000);
});
