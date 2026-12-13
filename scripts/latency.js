// Measures one-way voice delay between two muted app copies on this machine. A's fake mic plays a file of 20 ms tone
// bursts (one every 500 ms); B hears them on A's remote stream. Both pages detect each burst's start the same way
// (a MediaStreamSource into an AnalyserNode, the sample's position in its window, mapped to wall time with
// getOutputTimestamp), so the detector's own delay cancels, and both share this machine's clock (performance.timeOrigin).
// It measures A's sent track to B's received track: encoding, packets, network, jitter buffer and playout, not the
// sound cards at either end. Each mode (a fresh call) is measured two ways: "mic" (a lone input, sent direct) and "mix"
// (bursts made in Web Audio, the path of the mixer's 2+ inputs). Mode "jam" (music mode with jam audio on both) is
// measured from A's mic to B's jam player ("mic") and from the mixer tap the jam sender reads to B's player ("tap").
// Each line also gives A's upload, the CPU of each copy's processes, and for jam the player's buffer and glitches.
// Usage: npm run latency [-- extra Chromium switches for both copies, e.g. --force-fieldtrials=...]
// PF_PORT_OFFSET=<n> shifts its ports (it hosts with host.js on its own port, not 7777, so it runs beside npm run e2e).
// LOSS=<percent> JITTER=<ms>: A drops/delays its encoded audio frames (insertable streams) and jam packets at random,
// like a bad network; delays keep the order, so jam's 375 packets/s queue more (~21 ms mean at 30 ms vs ~17 for RTP).
// MODES=voice,music (default) or jam; FRAMES=128 or 256 frames per jam packet; SETTLE=<ms> before each measurement;
// EXEC=<js> run in both pages once the call is up.
const fs = require('fs');
const os = require('os');
const path = require('path');
const WebSocket = require('ws');
const { startHost } = require('../host');
const { launch, stop, page, sleep, STATE } = require('./e2e');

const P = (port) => port + (Number(process.env.PF_PORT_OFFSET) || 0);
const WINDOW = 10000; // ms of bursts per measurement
const SETTLE = Number(process.env.SETTLE) || 10000; // ms for the jitter buffer to settle first
const NEW_CTX = `const ctx = new AudioContext({ latencyHint: 'interactive', sampleRate: 48000 }); await ctx.resume();`;

// Wall-clock times (ms) of each burst's start in `stream`, for WINDOW ms. Re-arms after a quiet window.
// node: detect on a Web Audio node in its own context instead (jam audio's player), on that context's clock.
const DETECT = (stream, node) => `${node ? `const ctx = ${node}.context;` : NEW_CTX}
  window.lat = ctx; const src = ${node ?? `ctx.createMediaStreamSource(${stream})`};
  window.got = new Promise((done) => {
    const N = 16384, an = new AnalyserNode(ctx, { fftSize: N }), buf = new Float32Array(N), hits = [], end = performance.now() + ${WINDOW};
    src.connect(an); let armed = false;
    const tick = () => {
      an.getFloatTimeDomainData(buf); const ct = ctx.currentTime, ts = ctx.getOutputTimestamp();
      const i = buf.findIndex((v) => Math.abs(v) > 0.1);
      if (i < 0) armed = true;
      else if (armed) { armed = false; hits.push(performance.timeOrigin + ts.performanceTime + (ct - (N - i) / ctx.sampleRate - ts.contextTime) * 1000); }
      if (performance.now() < end) setTimeout(tick, 5); else { ${node ? 'src.disconnect(an)' : 'ctx.close()'}; done(hits); }
    };
    tick();
  });`;

// "mix": a 1 kHz tone gated in Web Audio, sent instead of the mic (as the mixer sends 2+ inputs)
const MIX = `${NEW_CTX} const o = new OscillatorNode(ctx, { frequency: 1000 }), g = new GainNode(ctx, { gain: 0 }), d = ctx.createMediaStreamDestination();
  o.connect(g).connect(d); o.start(); window.mix = { ctx, g, stream: d.stream };
  for (const p of rtc.peers.values()) await p.micSender.replaceTrack(d.stream.getAudioTracks()[0]);`;
const BURSTS = `for (let t = mix.ctx.currentTime + 0.3; t < mix.ctx.currentTime + ${WINDOW / 1000 - 0.5}; t += 0.5) { mix.g.gain.setValueAtTime(0.8, t); mix.g.gain.setValueAtTime(0, t + 0.02); }`;

// B's receive stats for A's mic (mid 0), to average the jitter buffer over one measurement
const INBOUND = `let r; for (const p of rtc.peers.values()) (await p.pc.getStats()).forEach((s) => { if (s.type === 'inbound-rtp' && s.kind === 'audio' && s.mid === '0') r = s; });
  return { jb: r.jitterBufferDelay, target: r.jitterBufferTargetDelay, n: r.jitterBufferEmittedCount, concealed: r.concealedSamples, total: r.totalSamplesReceived };`;

// B's jam player counters (cumulative), and A's bytes sent: all of it, and jam audio's
const JAM = `return [...rtc.peers.values()][0]?.jamStats ?? null`;
const SENT = `let all = 0, jam = 0; for (const p of rtc.peers.values()) (await p.pc.getStats()).forEach((s) => {
  if (s.type === 'transport') all += s.bytesSent; if (s.type === 'data-channel' && s.label === 'jam') jam += s.bytesSent; }); return { all, jam };`;

// CPU seconds used so far by all of one copy's processes (browser, renderer, GPU, audio, network), over CDP
async function cpu(port) {
  const ws = new WebSocket((await (await fetch(`http://127.0.0.1:${port}/json/version`)).json()).webSocketDebuggerUrl);
  await new Promise((r, j) => { ws.once('open', r); ws.once('error', j); });
  ws.send(JSON.stringify({ id: 1, method: 'SystemInfo.getProcessInfo' }));
  const { result } = JSON.parse(await new Promise((r) => ws.once('message', r)));
  ws.close();
  return result.processInfo.reduce((s, p) => s + p.cpuTime, 0);
}

// 0.5 s of 48 kHz mono 16-bit: a 20 ms 1 kHz burst, then silence. Chromium's fake mic loops it.
function burstsWav(file) {
  const rate = 48000, n = rate / 2, data = Buffer.alloc(n * 2);
  for (let i = 0; i < rate * 0.02; i++) data.writeInt16LE(Math.round(Math.sin((2 * Math.PI * 1000 * i) / rate) * 0.8 * 32767), i * 2);
  const h = Buffer.alloc(44);
  h.write('RIFF', 0); h.writeUInt32LE(36 + data.length, 4); h.write('WAVEfmt ', 8); h.writeUInt32LE(16, 16); h.writeUInt16LE(1, 20);
  h.writeUInt16LE(1, 22); h.writeUInt32LE(rate, 24); h.writeUInt32LE(rate * 2, 28); h.writeUInt16LE(2, 32); h.writeUInt16LE(16, 34);
  h.write('data', 36); h.writeUInt32LE(data.length, 40);
  fs.writeFileSync(file, Buffer.concat([h, data]));
}

(async () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'pingfloyd-lat-'));
  const port = P(7790);
  const host = startHost({ host: '127.0.0.1', port, password: 'pw', dataFile: path.join(dir, 'chat.json') });
  await host.ready;
  burstsWav(path.join(dir, 'bursts.wav'));
  const args = [`--use-file-for-fake-audio-capture=${path.join(dir, 'bursts.wav')}`, ...process.argv.slice(2)];
  const loss = Number(process.env.LOSS) || 0, jitter = Number(process.env.JITTER) || 0;
  if (loss || jitter) console.log(`A sends with ${loss}% loss, up to ${jitter} ms jitter`);
  try {
    // each mode in a fresh call, so one mode's history (the jitter buffer adapts slowly) doesn't color the next
    for (const mode of (process.env.MODES || 'voice,music').split(',')) await call(mode);
  } catch (e) {
    console.log('FAIL', e.message);
    process.exitCode = 1;
  } finally {
    await host.close();
    fs.rmSync(dir, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 });
  }

  async function call(mode) {
    const procs = [launch(P(9421), args), launch(P(9422), args)];
    try {
      const A = await page(P(9421)), B = await page(P(9422));
      await sleep(1000);
      if (loss || jitter) { // before the call starts: only A's connection, its audio senders pipe their frames through here
        await A(`const RTC = RTCPeerConnection; window.RTCPeerConnection = function (c) {
          const pc = new RTC({ ...c, encodedInsertableStreams: true }), add = pc.addTrack.bind(pc);
          pc.addTrack = (...a) => { const s = add(...a); const { readable, writable } = s.createEncodedStreams(); const w = writable.getWriter(); let last = 0;
            readable.pipeTo(new WritableStream({ write(f) {
              if (Math.random() * 100 < ${loss}) return; // lost
              const at = Math.max(last, performance.now() + Math.random() * ${jitter}); last = at; // in order, like one path
              setTimeout(() => w.write(f), at - performance.now());
            } }));
            return s; };
          return pc; };
          const send = RTCDataChannel.prototype.send; let lastJam = 0; // jam audio's packets, the same way
          RTCDataChannel.prototype.send = function (d) {
            if (this.label !== 'jam') return send.call(this, d);
            if (Math.random() * 100 < ${loss}) return;
            const at = Math.max(lastJam, performance.now() + Math.random() * ${jitter}); lastJam = at;
            setTimeout(() => this.readyState === 'open' && send.call(this, d), at - performance.now());
          };`);
      }
      for (const [X, name] of [[A, 'alice'], [B, 'bob']]) {
        await X(`$('name').value = '${name}'; $('password').value = 'pw'; $('address').value = 'ws://127.0.0.1:${port}'; $('connect-form').requestSubmit();`);
        const ok = await X(`for (let i = 0; i < 50 && !$('voice-channel'); i++) await new Promise((r) => setTimeout(r, 100)); return !!$('voice-channel') || $('connect-error').textContent`);
        if (ok !== true) throw new Error(`${name} could not join: ${ok}`);
        if (mode !== 'voice') await X(`$('stereo').click()`);
        if (mode === 'jam') await X(`rtc.jamFrames = ${Number(process.env.FRAMES) || 128}; $('jam').click()`);
      }
      A(`$('voice-channel').click()`); B(`$('voice-channel').click()`);
      const t0 = Date.now();
      while ((await A(STATE)) !== 'connected' && Date.now() - t0 < 15000) await sleep(100);
      if ((await A(STATE)) !== 'connected') throw new Error('voice did not connect');
      // Same clock? Each page's timeOrigin + now against Date.now(); the two offsets should match.
      const skew = `let s = 0; for (let i = 0; i < 200; i++) { const d = Date.now(); s += d - (performance.timeOrigin + performance.now()); await new Promise((r) => setTimeout(r, 1)); } return s / 200;`;
      const clock = (await A(skew)) - (await B(skew));
      if (process.env.EXEC) for (const X of [A, B]) await X(process.env.EXEC);
      // jam audio taps the mixer, not the sent track. "tap": A detects on that tap, in the same AudioContext as the jam
      // sender (no MediaStreamSource hop at either end, so no phase between two contexts' callbacks): the jam path alone.
      for (const via of mode === 'jam' ? ['mic', 'tap'] : ['mic', 'mix']) {
        if (via === 'mix') await A(MIX);
        await sleep(SETTLE); // the jitter buffer adapts to a new stream
        const before = await B(INBOUND), jam0 = await B(JAM), sent0 = await A(SENT), cpu0 = [await cpu(P(9421)), await cpu(P(9422))], t1 = Date.now();
        await B(mode === 'jam' ? DETECT(null, '[...rtc.peers.values()][0].jamPlay')
          : DETECT(`[...state.media.values()].find((x) => x.el && nameOf(x.peerId) === 'alice').stream`));
        await A(via === 'mix' ? `${DETECT('mix.stream')} ${BURSTS}` : via === 'tap' ? DETECT(null, 'rtc.mixParts[0].gain') : DETECT('rtc.mic'));
        await sleep(WINDOW + 300);
        const sent = await A(`return got`), heard = await B(`return got`), after = await B(INBOUND), jam1 = await B(JAM), sent1 = await A(SENT);
        const secs = (Date.now() - t1) / 1000, cpu1 = [await cpu(P(9421)), await cpu(P(9422))];
        const est = await B(`return state.latency.get(state.members.find((m) => m.name === 'alice').id)`);
        const d = sent.map((s) => heard.find((h) => h - s > 0 && h - s < 400) - s).filter((x) => !Number.isNaN(x)).sort((a, b) => a - b);
        const n = after.n - before.n, avg = (k) => ((after[k] - before[k]) / n) * 1000;
        console.log(`${mode} ${via}: one-way ${d[d.length >> 1]?.toFixed(1)} ms (min ${d[0]?.toFixed(1)}, max ${d.at(-1)?.toFixed(1)}, ${d.length}/${sent.length} bursts);`
          + ` app estimate ${est} ms; jitter buffer ${avg('jb').toFixed(1)} ms (target ${avg('target').toFixed(1)});`
          + ` concealed ${((after.concealed - before.concealed) / (after.total - before.total) * 100).toFixed(2)}%; clock skew ${clock.toFixed(2)} ms`);
        console.log(`  A sends ${((sent1.all - sent0.all) * 8 / secs / 1000).toFixed(0)} kbps (jam ${((sent1.jam - sent0.jam) * 8 / secs / 1000).toFixed(0)});`
          + ` CPU (all processes, % of one core) A ${((cpu1[0] - cpu0[0]) / secs * 100).toFixed(1)}, B ${((cpu1[1] - cpu0[1]) / secs * 100).toFixed(1)}`);
        if (jam1) {
          const dj = (k) => jam1[k] - (jam0?.[k] ?? 0);
          console.log(`  jam buffer ${(dj('depthSum') / dj('quanta') / 48).toFixed(1)} ms (target now ${(jam1.target / 48).toFixed(1)});`
            + ` underruns ${dj('underruns')}, lost ${dj('lost')}, dropped ${dj('dropped')}, late ${dj('late')} of ${dj('played')} played`);
        }
      }
    } finally {
      await Promise.all(procs.map(stop));
    }
  }
})();
