// Spike (not a test): can voice + instrument travel as ONE multichannel Opus stream ("multiopus"), sample-locked?
// Two muted app copies (fake devices, never the browser), our own RTCPeerConnections made over CDP (no host):
// A sends a looped buffer with a 20 ms burst on every channel at the same sample (a different pitch per channel),
// B finds each channel's onset (one AudioContext) and we compare them. Results: .claude/notes/locked-stream-plan.md.
//   two        = today: two stereo tracks (voice ch 1-2, instrument ch 3-4), mungeOpus on the remote side only, as
//                rtc.js does (so B decodes each track in MONO: see the plan)
//   two-stereo = the same with stereo=1 in B's own answer too (each track really stereo)
//   multiN     = one track, multiopus/48000/N (N/2 stereo pairs) added to both sides' descriptions, its own payload type
//   old        = A offers multiopus, B (an older app) never munges;  switch = the negotiation we'd ship (see switchCase)
//   app-stereo = today's app in a music-mode call: does B get L and R?  noise-* = bitrate with white noise;
//   fec-multi4 / nofec-multi4 / fec-two-stereo = 10% of A's encoded frames dropped
// Usage: node scripts/locked-spike.js [case ...]   (default: multi4 two-stereo)
// SECS=<s> per case (60); LOSS=<%> JITTER=<ms>: one shared queue for all of A's senders (one path); SERIES=1 prints every
// burst's offset; WORKLET=1 detects on the audio thread (renderer/locked-detect.js; ScriptProcessor otherwise: ±128-sample
// noise); WORKER=1 splits in a Worker (renderer/locked-split.js); STALL=1 adds 5 × 200 ms stalls on B's page (and WORKLET);
// NOMAX=1 / MAXBR=<bps> the senders' maxBitrate; ARGS=<switches> for app-stereo; PF_PORT_OFFSET (default 640).
const { launch, stop, page, sleep } = require('./e2e');
const { mungeOpus } = require('../renderer/sdp');

const OFF = Number(process.env.PF_PORT_OFFSET ?? 640);
const SECS = Number(process.env.SECS) || 60;

// multiopus for n channels in n/2 coupled (stereo) streams, on the first audio m-line, as payload type pt
function addMulti(sdp, n, pt, { fec = 1, bitrate = 510000 * (n / 2), last = false, mid } = {}) {
  const lines = sdp.split('\r\n');
  const m = mid === undefined ? lines.findIndex((l) => l.startsWith('m=audio')) // else the m-line whose section has a=mid:<mid>
    : lines.findLastIndex((l, i) => l.startsWith('m=') && i < lines.indexOf(`a=mid:${mid}`));
  let end = lines.findIndex((l, i) => i > m && l.startsWith('m='));
  if (end < 0) end = lines.length - 1; // the trailing ''
  const parts = lines[m].split(' ');
  parts.splice(last ? parts.length : 3, 0, String(pt)); // last: opus stays the default, multiopus only negotiated
  lines[m] = parts.join(' ');
  const map = [...Array(n).keys()].join(',');
  const add = [`a=rtpmap:${pt} multiopus/48000/${n}`,
    `a=fmtp:${pt} channel_mapping=${map};num_streams=${n / 2};coupled_streams=${n / 2};minptime=10;useinbandfec=${fec};maxaveragebitrate=${bitrate}`,
    `a=rtcp-fb:${pt} transport-cc`];
  const section = lines.slice(m + 1, end).filter((l) => !l.startsWith('a=ptime'));
  return [...lines.slice(0, m + 1), ...section, ...add, 'a=ptime:10', ...lines.slice(end)].join('\r\n');
}
const freePt = (sdp) => { const used = new Set([...sdp.matchAll(/a=rtpmap:(\d+)/g)].map((x) => +x[1])); for (let p = 96; p < 128; p++) if (!used.has(p)) return p; };

// page side ---------------------------------------------------------------------------------------------------
const LIB = `window.spk = { hits: [] };
spk.detect = (ctx, node, nch, out) => {
  if (spk.worklet) { // STALL: the detector on the audio thread (renderer/locked-detect.js)
    const w = new AudioWorkletNode(ctx, 'locked-detect', { channelCount: nch, channelCountMode: 'explicit', channelInterpretation: 'discrete' });
    w.port.onmessage = ({ data: h }) => { const ts = ctx.getOutputTimestamp(); out.push({ ...h, wall: performance.timeOrigin + ts.performanceTime + (h.f / ctx.sampleRate - ts.contextTime) * 1000 }); };
    node.connect(w).connect(new GainNode(ctx, { gain: 0 })).connect(ctx.destination); return;
  } // per channel: an onset after >=100 ms quiet; its frame, wall time and pitch (zero crossings over 15 ms)
  const sp = ctx.createScriptProcessor(512, nch, 1), st = Array.from({ length: nch }, () => ({ quiet: 0, n: -1 }));
  sp.channelInterpretation = 'discrete';
  sp.onaudioprocess = (e) => {
    const ts = ctx.getOutputTimestamp(), sr = ctx.sampleRate, base = Math.round(e.playbackTime * sr);
    for (let c = 0; c < nch; c++) {
      const d = e.inputBuffer.getChannelData(c), s = st[c];
      for (let i = 0; i < d.length; i++) {
        const v = d[i];
        if (s.n >= 0) { if ((v >= 0) !== (s.prev >= 0)) s.zc++; s.prev = v; if (++s.n >= 720) { s.hit.hz = Math.round(s.zc / 2 / 0.015); s.n = -1; } }
        if (Math.abs(v) > 0.1) {
          if (s.quiet > 4800) { const f = base + i; s.hit = { ch: c, f, wall: performance.timeOrigin + ts.performanceTime + (f / sr - ts.contextTime) * 1000 }; out.push(s.hit); s.n = 0; s.zc = 0; s.prev = v; }
          s.quiet = 0;
        } else s.quiet++;
      }
    }
  };
  const g = new GainNode(ctx, { gain: 0 }); node.connect(sp).connect(g).connect(ctx.destination);
};
spk.ctx = new AudioContext({ latencyHint: 'interactive', sampleRate: 48000 });
if (${!!(process.env.STALL || process.env.WORKLET)}) { await spk.ctx.audioWorklet.addModule('locked-detect.js'); spk.worklet = true; }`;

// A: the source (bursts or noise), one N-channel track or two stereo tracks; optional loss/jitter on one shared queue
const SEND = (mode, n, noise, loss, jitter, only1 = false) => `${LIB}
  const ctx = spk.ctx; await ctx.resume();
  const len = 24000, buf = new AudioBuffer({ numberOfChannels: ${n}, length: len, sampleRate: 48000 });
  for (let c = 0; c < ${n}; c++) { const d = buf.getChannelData(c);
    if (${noise}) for (let i = 0; i < len; i++) d[i] = (Math.random() * 2 - 1) * 0.3;
    else for (let i = 0; i < 960; i++) d[i] = Math.sin(2 * Math.PI * 1000 * (c + 1) * i / 48000) * 0.5; }
  const src = new AudioBufferSourceNode(ctx, { buffer: buf, loop: true });
  const pc = spk.pc = new RTCPeerConnection({ encodedInsertableStreams: ${!!(loss || jitter)} });
  const tracks = [];
  if ('${mode}' === 'multi') {
    const d = new MediaStreamAudioDestinationNode(ctx, { channelCount: ${n}, channelCountMode: 'explicit', channelInterpretation: 'discrete' });
    src.connect(d); tracks.push(d.stream);
  } else {
    const sp = new ChannelSplitterNode(ctx, { numberOfOutputs: ${n} });
    src.connect(sp);
    for (let k = 0; k < ${n} / 2; k++) {
      const m = new ChannelMergerNode(ctx, { numberOfInputs: 2 }), d = new MediaStreamAudioDestinationNode(ctx, { channelCount: 2, channelCountMode: 'explicit', channelInterpretation: 'discrete' });
      sp.connect(m, 2 * k, 0); sp.connect(m, 2 * k + 1, 1); m.connect(d); tracks.push(d.stream);
    }
    const L = new MediaStreamAudioDestinationNode(ctx, { channelCount: ${n}, channelCountMode: 'explicit', channelInterpretation: 'discrete' }); src.connect(L); spk.locked = L.stream; // for 'switch'
  }
  spk.settings = tracks.map((s) => s.getAudioTracks()[0].getSettings().channelCount);
  let last = 0;
  for (const s of ${only1} ? tracks.slice(0, 1) : tracks) {
    const snd = pc.addTrack(s.getAudioTracks()[0], s);
    if (${!!(loss || jitter)}) { const { readable, writable } = snd.createEncodedStreams(); const w = writable.getWriter();
      readable.pipeTo(new WritableStream({ write(f) {
        if (Math.random() * 100 < ${loss}) return;
        const at = Math.max(last, performance.now() + Math.random() * ${jitter}); last = at; // one queue for both tracks: one path
        setTimeout(() => w.write(f), at - performance.now());
      } })); }
  }
  // what A sends, detected the same way B detects what it gets (the detector's own delay cancels)
  const mix = new ChannelMergerNode(ctx, { numberOfInputs: ${n} }); let ch = 0;
  for (const s of tracks) { const k = s.getAudioTracks()[0].getSettings().channelCount || 2, ms = ctx.createMediaStreamSource(s), sp = new ChannelSplitterNode(ctx, { numberOfOutputs: k });
    ms.connect(sp); for (let j = 0; j < k; j++) sp.connect(mix, j, ch++); }
  spk.detect(ctx, mix, ${n}, spk.hits);
  src.start();
  return spk.settings;`;

// B: two tracks go straight into Web Audio; one N-channel track also does (MediaStreamAudioSourceNode gives 2 channels,
// downmixed: kept as hits0 to show it) and through MediaStreamTrackProcessor, split into N/2 stereo
// MediaStreamTrackGenerators from the same AudioData, each into Web Audio (hits: what we measure).
const RECV = (n, mode) => `${LIB}
  const ctx = spk.ctx; await ctx.resume();
  const pc = spk.pc = new RTCPeerConnection(); spk.streams = []; spk.hits0 = []; spk.frames = { n: 0, ch: 0 };
  spk.mix = new ChannelMergerNode(ctx, { numberOfInputs: ${n} }); spk.ch = 0;
  const into = (s, k) => { const ms = ctx.createMediaStreamSource(s), sp = new ChannelSplitterNode(ctx, { numberOfOutputs: k }); ms.connect(sp); for (let j = 0; j < k; j++) sp.connect(spk.mix, j, spk.ch++); };
  spk.split = (track, n) => {
    const gens = [...Array(n / 2)].map(() => new MediaStreamTrackGenerator({ kind: 'audio' }));
    if (${!!process.env.WORKER}) { // the split in a Worker (renderer/locked-split.js), off the main thread
      const w = spk.worker = new Worker('locked-split.js'), readable = new MediaStreamTrackProcessor({ track }).readable, writables = gens.map((g) => g.writable);
      w.onmessage = ({ data }) => Object.assign(spk.frames, { n: data.frames, ch: data.ch });
      w.postMessage({ readable, writables }, [readable, ...writables]);
      return gens.map((g) => new MediaStream([g]));
    }
    const ws = gens.map((g) => g.writable.getWriter());
    const rd = new MediaStreamTrackProcessor({ track }).readable.getReader();
    (async () => { for (;;) {
      const { value: a, done } = await rd.read(); if (done) return;
      spk.frames.n++; spk.frames.ch = a.numberOfChannels; const F = a.numberOfFrames;
      for (let k = 0; k < n / 2; k++) {
        const buf = new Float32Array(2 * F);
        for (let j = 0; j < 2; j++) if (2 * k + j < a.numberOfChannels) a.copyTo(buf.subarray(j * F, (j + 1) * F), { planeIndex: 2 * k + j, format: 'f32-planar' });
        ws[k].write(new AudioData({ format: 'f32-planar', sampleRate: a.sampleRate, numberOfFrames: F, numberOfChannels: 2, timestamp: a.timestamp, data: buf }));
      }
      a.close();
    } })();
    return gens.map((g) => new MediaStream([g]));
  };
  pc.ontrack = ({ track, streams: [s] }) => {
    spk.streams.push(s);
    const a = new Audio(); a.srcObject = s; a.muted = true; a.play(); spk.els = [...(spk.els || []), a]; // Chromium feeds Web Audio a remote track only while an element plays it
    if ('${mode}' === 'multi') {
      if (spk.streams.length > 1) return; // 'switch': the first track (the voice's) carries all after the switch
      const m0 = new ChannelMergerNode(ctx, { numberOfInputs: ${n} }), ms = ctx.createMediaStreamSource(s), sp = new ChannelSplitterNode(ctx, { numberOfOutputs: ${n} });
      ms.connect(sp); for (let j = 0; j < ${n}; j++) sp.connect(m0, j, j); spk.detect(ctx, m0, ${n}, spk.hits0);
      for (const t of spk.split(track, ${n})) into(t, 2);
    } else into(s, 2);
  };
  spk.into = into;
  spk.detect(ctx, spk.mix, ${n}, spk.hits);`;

const GATHER = `await new Promise((r) => { if (spk.pc.iceGatheringState === 'complete') r(); else spk.pc.onicegatheringstatechange = () => spk.pc.iceGatheringState === 'complete' && r(); });`;

const STATS = `const out = { out: [], in: [], codecs: {} }; (await spk.pc.getStats()).forEach((s) => {
  if (s.type === 'codec') out.codecs[s.id] = s.mimeType + '/' + s.channels + ' ' + (s.sdpFmtpLine || '');
  if (s.type === 'outbound-rtp' && s.kind === 'audio') out.out.push({ mid: s.mid, codec: s.codecId, bytes: s.bytesSent, packets: s.packetsSent, target: s.targetBitrate, t: s.timestamp });
  if (s.type === 'inbound-rtp' && s.kind === 'audio') out.in.push({ mid: s.mid, codec: s.codecId, bytes: s.bytesReceived, packets: s.packetsReceived, lost: s.packetsLost, jb: s.jitterBufferDelay, emitted: s.jitterBufferEmittedCount,
    target: s.jitterBufferTargetDelay, concealed: s.concealedSamples, total: s.totalSamplesReceived, t: s.timestamp, acc: s.removedSamplesForAcceleration, dec: s.insertedSamplesForDeceleration });
}); out.codecs = Object.fromEntries(Object.entries(out.codecs)); return out;`;

const med = (a) => { const s = [...a].sort((x, y) => x - y); return s[s.length >> 1]; };
const r1 = (x) => Math.round(x * 10) / 10;

async function run(name) {
  const mode = /multi/.test(name) ? 'multi' : name.includes('old') ? 'multi' : 'two';
  const n = Number(name.match(/multi(\d)/)?.[1] || 4);
  const noise = name.startsWith('noise'), fecTest = /fec/.test(name);
  const loss = fecTest ? 10 : Number(process.env.LOSS) || 0, jitter = fecTest ? 0 : Number(process.env.JITTER) || 0;
  const secs = noise || fecTest ? 15 : SECS;
  const procs = [launch(9421 + OFF), launch(9422 + OFF)];
  try {
    const A = await page(9421 + OFF), B = await page(9422 + OFF);
    await sleep(1500); // the page may still reload once at start (latency.js waits too)
    const sendCh = await A(SEND(mode, n, noise, loss, jitter));
    await B(RECV(n, mode));
    // offer/answer, no trickle (each side gathers first)
    const munge = mode === 'multi' && name !== 'old', opts = { fec: name.startsWith('nofec') ? 0 : 1 };
    let offer = await A('return (await spk.pc.createOffer()).sdp');
    const pt = freePt(offer);
    if (mode === 'multi') offer = addMulti(offer, n, pt, opts); // 'old': A offers multiopus, B (an older app) never munges
    offer = await A(`await spk.pc.setLocalDescription({ type: 'offer', sdp: ${JSON.stringify(offer)} }); ${GATHER} return spk.pc.localDescription.sdp`);
    let answer = await B(`await spk.pc.setRemoteDescription({ type: 'offer', sdp: ${JSON.stringify(munge ? offer : mungeOpus(offer))} }); return (await spk.pc.createAnswer()).sdp`);
    if (munge) answer = addMulti(answer, n, pt, opts);
    else if (name.includes('stereo')) answer = mungeOpus(answer); // B's own answer says stereo=1 too (its decoder's channels)
    answer = await B(`await spk.pc.setLocalDescription({ type: 'answer', sdp: ${JSON.stringify(answer)} }); ${GATHER} return spk.pc.localDescription.sdp`);
    await A(`await spk.pc.setRemoteDescription({ type: 'answer', sdp: ${JSON.stringify(munge ? answer : mungeOpus(answer))} })`);
    const want = noise && mode === 'multi' ? 510000 * (n / 2) : 510000; // rtc.js tune: 510 kbps per track
    if (!process.env.NOMAX) await A(`for (const s of spk.pc.getSenders()) { const p = s.getParameters(); if (p.encodings?.[0]) { p.encodings[0].maxBitrate = ${Number(process.env.MAXBR) || want}; await s.setParameters(p); } }`);
    for (let i = 0; i < 100 && (await A(`return spk.pc.connectionState`)) !== 'connected'; i++) await sleep(100);
    console.log(`\n== ${name}: ${mode}, ${n} ch, ${secs}s${loss || jitter ? `, loss ${loss}% jitter ${jitter} ms` : ''}; A's sent tracks report channelCount ${JSON.stringify(sendCh)}; state ${await A('return spk.pc.connectionState')}`);
    console.log('   answer codec line:', (answer.match(/a=rtpmap:\d+ (multi)?opus[^\r]*/g) || []).join(' | '));
    await sleep(5000); // settle
    await A('spk.hits.length = 0'); await B('spk.hits.length = 0');
    if (process.env.STALL) B('for (let k = 0; k < 5; k++) { await new Promise((r) => setTimeout(r, 2000)); const t = performance.now(); while (performance.now() - t < 200); }'); // 5 UI stalls of 200 ms on B's page
    const s0 = { a: await A(STATS), b: await B(STATS) };
    await sleep(secs * 1000);
    const s1 = { a: await A(STATS), b: await B(STATS) };
    const sent = await A('return spk.hits'), got = await B('return spk.hits');
    const info = await B('return { tracks: spk.streams.map((s) => s.getAudioTracks()[0].getSettings().channelCount), frames: spk.frames, hits0: spk.hits0 }');
    console.log('   codecs A:', [...new Set(s1.a.out.map((o) => s1.a.codecs[o.codec]))].join(', '), ' B:', [...new Set(s1.b.in.map((o) => s1.b.codecs[o.codec]))].join(', '));
    console.log('   B received tracks channelCount', JSON.stringify(info.tracks), 'TrackProcessor frames', JSON.stringify(info.frames));
    if (info.hits0.length) {
      console.log('   B straight MediaStreamSource pitch per channel:', [...Array(n).keys()].map((c) => med(info.hits0.filter((h) => h.ch === c && h.hz).map((h) => h.hz))).join('/'));
      const hop = got.filter((h) => h.ch === 0).map((h) => h.f - info.hits0.find((x) => x.ch === 0 && Math.abs(x.f - h.f) < 4800)?.f).filter((x) => !Number.isNaN(x));
      console.log(`   the split (TrackProcessor -> 2 generators) arrives ${r1(med(hop) / 48)} ms after the straight MediaStreamSource (min ${r1(Math.min(...hop) / 48)}, max ${r1(Math.max(...hop) / 48)})`);
    }
    let kbps = 0;
    for (const o of s1.a.out) { const p = s0.a.out.find((x) => x.mid === o.mid); const dt = (o.t - p.t) / 1000; kbps += (o.bytes - p.bytes) * 8 / dt / 1000;
      console.log(`   A sends mid ${o.mid}: ${r1((o.bytes - p.bytes) * 8 / dt / 1000)} kbps payload, ${r1((o.packets - p.packets) / dt)} packets/s, targetBitrate ${o.target}`); }
    console.log(`   A total payload ${r1(kbps)} kbps`);
    for (const o of s1.b.in) { const p = s0.b.in.find((x) => x.mid === o.mid); const e = o.emitted - p.emitted;
      console.log(`   B gets mid ${o.mid}: jitter buffer ${r1((o.jb - p.jb) / e * 1000)} ms (target ${r1((o.target - p.target) / e * 1000)}), concealed ${r1((o.concealed - p.concealed) / (o.total - p.total) * 100)}%, lost ${o.lost - p.lost}, accel ${o.acc - p.acc} decel ${o.dec - p.dec} samples`); }
    if (noise) return;
    // pitch per channel (is each channel still itself?) and per-burst offsets of every channel against channel 0
    const hz = [...Array(n).keys()].map((c) => med(got.filter((h) => h.ch === c && h.hz).map((h) => h.hz)));
    console.log('   B pitch per channel (Hz, sent', [...Array(n).keys()].map((c) => 1000 * (c + 1)).join('/') + '):', hz.join('/'));
    const bursts = got.filter((h) => h.ch === 0).map((h0) => ({ h0, o: [...Array(n).keys()].map((c) => got.find((h) => h.ch === c && Math.abs(h.f - h0.f) < 4800)?.f - h0.f) }));
    for (let c = 2; c < n; c += 2) {
      const d = bursts.map((b) => b.o[c]).filter((x) => !Number.isNaN(x));
      if (!d.length) { console.log(`   ch ${c + 1} vs ch 1: no bursts matched`); continue; }
      const third = Math.max(1, Math.floor(d.length / 3)), ms = (x) => r1(x / 48);
      console.log(`   ch ${c + 1} vs ch 1 offset over ${d.length} bursts: median ${ms(med(d))} ms (${med(d)} samples), min ${ms(Math.min(...d))}, max ${ms(Math.max(...d))} ms;`
        + ` first third median ${ms(med(d.slice(0, third)))}, last third ${ms(med(d.slice(-third)))} ms; distinct values ${new Set(d).size}`);
      if (process.env.SERIES) console.log('   series (samples):', d.join(' '));
    }
    const s1c = bursts.map((b) => b.o[1]).filter((x) => !Number.isNaN(x));
    console.log(`   ch 2 vs ch 1 (same pair) median ${med(s1c)} samples, range ${Math.min(...s1c)}..${Math.max(...s1c)}`);
    // one-way: A's sent onset (ch 1) to B's
    const a0 = sent.filter((h) => h.ch === 0), b0 = got.filter((h) => h.ch === 0);
    const oneway = a0.map((s) => b0.find((h) => h.wall - s.wall > 0 && h.wall - s.wall < 400)?.wall - s.wall).filter((x) => !Number.isNaN(x));
    console.log(`   one-way ch 1 (A's sent track to B's received, Web Audio both ends): median ${r1(med(oneway))} ms, min ${r1(Math.min(...oneway))}, max ${r1(Math.max(...oneway))} (${oneway.length} bursts)`);
  } catch (e) {
    console.log(`== ${name}: FAIL ${e.message}`, e.stack.split('\n').slice(-3).join(' | '));
  } finally {
    await Promise.all(procs.map(stop));
  }
}

(async () => {
  for (const c of process.argv.slice(2).length ? process.argv.slice(2) : ['multi4', 'two-stereo']) await (c === 'app-stereo' ? appStereo() : c === 'switch' ? switchCase() : run(c));
})();

// 'app-stereo': today's app, two copies in a music-mode call through host.js (own port): does B get A's voice in stereo?
// A's mic is swapped for L = 1 kHz, R = 2 kHz; B reads each received channel's pitch (MediaStreamSource, 2 channels).
async function appStereo() {
  const fs = require('fs'), os = require('os'), path = require('path');
  const { startHost } = require('../host');
  const { STATE } = require('./e2e');
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'pingfloyd-spike-')), port = 7790 + OFF;
  const host = startHost({ host: '127.0.0.1', port, password: 'pw', dataFile: path.join(dir, 'chat.json') });
  await host.ready;
  const extra = process.env.ARGS ? process.env.ARGS.split(' ') : [], procs = [launch(9421 + OFF, extra), launch(9422 + OFF, extra)];
  try {
    const A = await page(9421 + OFF), B = await page(9422 + OFF);
    await sleep(1500); // the page may still reload once at start (latency.js waits too)
    for (const [X, name] of [[A, 'alice'], [B, 'bob']]) {
      await X(`$('name').value = '${name}'; $('password').value = 'pw'; $('address').value = 'ws://127.0.0.1:${port}'; $('connect-form').requestSubmit();`);
      await X(`for (let i = 0; i < 50 && !$('voice-channel'); i++) await new Promise((r) => setTimeout(r, 100));`);
      await X(`$('stereo').click()`);
    }
    A(`$('voice-channel').click()`); B(`$('voice-channel').click()`);
    for (let i = 0; i < 150 && (await A(STATE)) !== 'connected'; i++) await sleep(100);
    await A(`const c = new AudioContext({ sampleRate: 48000 }), m = new ChannelMergerNode(c, { numberOfInputs: 2 }), d = c.createMediaStreamDestination();
      for (const [ch, f] of [[0, 1000], [1, 2000]]) { const o = new OscillatorNode(c, { frequency: f }); o.connect(m, 0, ch); o.start(); }
      m.connect(d); await c.resume();
      for (const p of rtc.peers.values()) await p.micSender.replaceTrack(d.stream.getAudioTracks()[0]);`);
    await sleep(3000);
    const r = await B(`const s = [...state.media.values()].find((x) => x.el && nameOf(x.peerId) === 'alice').stream;
      const c = new AudioContext({ sampleRate: 48000 }); await c.resume(); const ms = c.createMediaStreamSource(s), sp = c.createScriptProcessor(4096, 2, 1);
      sp.channelInterpretation = 'discrete'; const zc = [0, 0]; let n = 0;
      sp.onaudioprocess = (e) => { n++; for (let ch = 0; ch < 2; ch++) { const x = e.inputBuffer.getChannelData(ch); for (let i = 1; i < x.length; i++) if ((x[i] >= 0) !== (x[i - 1] >= 0)) zc[ch]++; } };
      ms.connect(sp).connect(new GainNode(c, { gain: 0 })).connect(c.destination); await new Promise((r) => setTimeout(r, 2000));
      const ids = [], codecs = {}; for (const p of rtc.peers.values()) (await p.pc.getStats()).forEach((x) => { if (x.type === 'inbound-rtp' && x.kind === 'audio') ids.push(x.codecId); if (x.type === 'codec') codecs[x.id] = x.sdpFmtpLine; });
      return { hz: zc.map((z) => Math.round(z / 2 / (n * 4096 / 48000))), inbound: ids.map((id) => codecs[id]) };`);
    console.log(`\n== app-stereo (today's app, music mode): B hears alice's L/R at ${r.hz.join(' / ')} Hz (sent 1000 / 2000); B's receive codec: ${r.inbound.join(' | ')}`);
  } catch (e) {
    console.log('== app-stereo: FAIL', e.message);
  } finally {
    await Promise.all(procs.map(stop));
    await host.close();
    fs.rmSync(dir, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 });
  }
}

// 'switch': the negotiation we'd ship. The call starts as today (voice only, opus). When the guitar appears (today
// addGuitar renegotiates once), A adds the 4-channel locked track on a NEW m-line whose codec list starts with multiopus
// (both sides' descriptions, local and remote, its own payload type) and nulls the voice sender. Then A adds a video
// track and renegotiates (multiopus re-added on that m-line with the same payload type): any BUNDLE collision?
// (encodings[0].codec can't pick multiopus: Chrome refuses a codec missing from getCapabilities.)
async function switchCase() {
  const procs = [launch(9421 + OFF), launch(9422 + OFF)];
  try {
    const A = await page(9421 + OFF), B = await page(9422 + OFF);
    await sleep(1500);
    await A(SEND('two', 4, false, 0, 0, true));
    await B(RECV(4, 'two'));
    const nego = async (pt) => {
      const loc = await A('return spk.pc.getTransceivers().find((t) => t.sender.track?.id === spk.locked.getAudioTracks()[0].id)?.mid ?? null');
      let offer = await A('return (await spk.pc.createOffer()).sdp');
      const mid = loc ?? offer.match(/a=mid:\S+/g).filter((x) => !/a=mid:0$/.test(x)).at(-1)?.slice(6); // a new m-line's mid shows first in the offer
      if (pt) offer = addMulti(offer, 4, pt, { mid });
      offer = await A(`await spk.pc.setLocalDescription({ type: 'offer', sdp: ${JSON.stringify(offer)} }); ${GATHER} return spk.pc.localDescription.sdp`);
      let answer = await B(`await spk.pc.setRemoteDescription({ type: 'offer', sdp: ${JSON.stringify(mungeOpus(offer))} }); return (await spk.pc.createAnswer()).sdp`);
      if (pt) answer = addMulti(answer, 4, pt, { mid });
      answer = await B(`await spk.pc.setLocalDescription({ type: 'answer', sdp: ${JSON.stringify(mungeOpus(answer))} }); ${GATHER} return spk.pc.localDescription.sdp`);
      await A(`await spk.pc.setRemoteDescription({ type: 'answer', sdp: ${JSON.stringify(mungeOpus(answer))} })`);
      return { offer, answer, mid };
    };
    await nego();
    for (let i = 0; i < 100 && (await A('return spk.pc.connectionState')) !== 'connected'; i++) await sleep(100);
    await sleep(2000);
    const codecOf = async (X, kind) => X(`const o = {}, c = {}; (await spk.pc.getStats()).forEach((s) => { if (s.type === 'codec') c[s.id] = s.mimeType + '/' + s.channels;
      if (s.type === '${kind}' && s.kind === 'audio') o[s.mid] = [c[s.codecId] ?? s.codecId, s.bytesSent ?? s.bytesReceived]; });
      for (const k in o) o[k][0] = c[o[k][0]] ?? o[k][0]; return Object.entries(o).map(([m, [codec, b]]) => 'mid ' + m + ' ' + codec + ' (' + b + ' B)').join(', ');`);
    console.log(`\n== switch: voice only: A sends ${await codecOf(A, 'outbound-rtp')}; B gets ${await codecOf(B, 'inbound-rtp')}`);
    // the guitar appears: B splits the new 4-channel track; A adds it and stops the voice sender
    await B(`spk.pc.ontrack = ({ track, streams: [s] }) => { const a = new Audio(); a.srcObject = s; a.muted = true; a.play(); spk.els = [...(spk.els || []), a];
      if (track.kind === 'audio') { spk.mix.disconnect(); spk.mix = new ChannelMergerNode(spk.ctx, { numberOfInputs: 4 }); spk.ch = 0; spk.detect(spk.ctx, spk.mix, 4, spk.hits); for (const t of spk.split(track, 4)) spk.into(t, 2); } };`);
    await A('spk.pc.addTrack(spk.locked.getAudioTracks()[0], spk.locked)');
    const pt = freePt(await A('return spk.pc.localDescription.sdp'));
    const { mid } = await nego(pt);
    await A('await spk.pc.getSenders()[0].replaceTrack(null)');
    await sleep(4000);
    const before = await codecOf(B, 'inbound-rtp');
    await B('spk.hits.length = 0');
    await sleep(15000);
    const got = await B('return spk.hits');
    console.log(`   guitar on (locked track on mid ${mid}, multiopus pt ${pt}): A sends ${await codecOf(A, 'outbound-rtp')}; B gets ${await codecOf(B, 'inbound-rtp')} (15 s before: ${before}); B frames ${JSON.stringify(await B('return spk.frames'))}`);
    const hz = [0, 1, 2, 3].map((c) => med(got.filter((h) => h.ch === c && h.hz).map((h) => h.hz)));
    const d = got.filter((h) => h.ch === 0).map((h0) => got.find((h) => h.ch === 2 && Math.abs(h.f - h0.f) < 4800)?.f - h0.f).filter((x) => !Number.isNaN(x));
    console.log(`   B pitch per channel ${hz.join('/')} (sent 1000/2000/3000/4000); ch 3 vs ch 1 over ${d.length} bursts: ${Math.min(...d)}..${Math.max(...d)} samples`);
    // renegotiate with a video track added (a screen share's m-line): the same multiopus payload type must not collide
    await A(`const cv = document.createElement('canvas'); cv.width = 320; cv.height = 240; const g = cv.getContext('2d'); setInterval(() => { g.fillStyle = '#' + Math.floor(Math.random() * 4096).toString(16).padStart(3, '0'); g.fillRect(0, 0, 320, 240); }, 33);
      const s = cv.captureStream(30); spk.pc.addTrack(s.getVideoTracks()[0], s);`);
    try {
      const r = await nego(pt);
      console.log(`   renegotiated with video: OK; video m-line: ${(r.offer.match(/m=video[^\r]*/) || [''])[0]}`);
    } catch (e) { console.log('   renegotiation with video FAILED:', e.message); }
    await sleep(3000);
    console.log(`   after: A sends ${await codecOf(A, 'outbound-rtp')}; B gets ${await codecOf(B, 'inbound-rtp')}; state ${await A('return spk.pc.connectionState')}`);
  } catch (e) {
    console.log('== switch: FAIL', e.message);
  } finally {
    await Promise.all(procs.map(stop));
  }
}
