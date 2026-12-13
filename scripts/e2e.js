// End-to-end check: starts two muted copies of the app with fake mic/camera, drives them over the
// Chrome DevTools protocol, and checks host/join, chat, voice (stereo Opus), latency readout and screen share.
// Usage: npm run e2e        (works on macOS, Windows, Linux; needs screen-capture permission for the share step)
const { spawn } = require('child_process');
const fs = require('fs');
const os = require('os');
const path = require('path');
const WebSocket = require('ws');
const electron = require('electron'); // path to the Electron binary

const ROOT = path.join(__dirname, '..');
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let failed = 0;
const check = (name, ok, detail = '') => {
  if (!ok) failed++;
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${detail ? `  (${detail})` : ''}`);
};

function launch(port, extraArgs = []) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'pingfloyd-e2e-'));
  const proc = spawn(electron, [ROOT, `--remote-debugging-port=${port}`, `--user-data-dir=${dir}`,
    '--use-fake-ui-for-media-stream', '--use-fake-device-for-media-stream', '--mute-audio',
    '--disable-backgrounding-occluded-windows', ...extraArgs], { stdio: 'ignore' });
  proc.dir = dir;
  return proc;
}

// Quit a launched copy and delete its temporary profile (wait for exit: Windows won't delete files in use).
async function stop(proc) {
  if (proc.exitCode === null) await new Promise((r) => { proc.once('exit', r); proc.kill(); });
  fs.rmSync(proc.dir, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 });
}

async function page(port, tries = 60) {
  for (let i = 0; i < tries; i++) {
    try {
      const [t] = await (await fetch(`http://127.0.0.1:${port}/json`)).json();
      if (t?.webSocketDebuggerUrl) {
        // rewrite the host so this also works through a forwarded port (e.g. a Docker container)
        const ws = new WebSocket(t.webSocketDebuggerUrl.replace(/^ws:\/\/[^/]+/, `ws://127.0.0.1:${port}`));
        await new Promise((r, j) => { ws.once('open', r); ws.once('error', j); });
        let n = 0;
        const pending = new Map();
        ws.on('message', (raw) => { const m = JSON.parse(raw); pending.get(m.id)?.(m); });
        return async (expr) => {
          const id = ++n;
          ws.send(JSON.stringify({ id, method: 'Runtime.evaluate', params: { expression: `(async () => { ${expr} })()`, awaitPromise: true, returnByValue: true, userGesture: true } }));
          const m = await new Promise((r) => pending.set(id, r));
          if (m.result?.exceptionDetails) throw new Error(m.result.exceptionDetails.exception?.description);
          return m.result?.result?.value;
        };
      }
    } catch {} // not up yet
    await sleep(500);
  }
  throw new Error(`app on port ${port} did not start`);
}

// replaces the (silent) fake mic with a tone so the receiver can measure real audio
const TONE = `const c = new AudioContext(); const o = c.createOscillator(); const d = c.createMediaStreamDestination();
  o.connect(d); o.start(); for (const p of rtc.peers.values()) await p.micSender.replaceTrack(d.stream.getAudioTracks()[0]);`;
const INBOUND = (kind) => `const out = []; for (const p of rtc.peers.values()) (await p.pc.getStats()).forEach((r) => {
  if (r.type === 'inbound-rtp' && r.kind === '${kind}') out.push({ mid: r.mid, bytes: r.bytesReceived, energy: r.totalAudioEnergy, w: r.frameWidth, h: r.frameHeight, fps: r.framesPerSecond });
}); return out;`;
const STATE = `return [...rtc.peers.values()].map((p) => p.pc.connectionState).join()`;
const WAIT = 'const wait = (ms) => new Promise((r) => setTimeout(r, ms));';

// Guitar input on X (in voice, mixer closed). Its interface is a stereo tone on In 1 only, silence on In 2. The test amp
// is a valid one-tap Linear .nam model: ×0.1, so the amp's strip reads 20 dB under dry.
const TEST_AMP = JSON.stringify({ version: '0.5.4', architecture: 'Linear', config: { receptive_field: 1, bias: false }, weights: [0.1], sample_rate: 48000 });
// a mono 16-bit 48 kHz WAV of n samples, the first one full scale (an impulse), as JS that makes its ArrayBuffer
const WAV = (n) => `(() => { const v = new DataView(new ArrayBuffer(44 + ${n} * 2)), w = (o, t) => [...t].forEach((c, k) => v.setUint8(o + k, c.charCodeAt(0)));
  w(0, 'RIFF'); v.setUint32(4, 36 + ${n} * 2, true); w(8, 'WAVEfmt '); v.setUint32(16, 16, true); v.setUint16(20, 1, true); v.setUint16(22, 1, true);
  v.setUint32(24, 48000, true); v.setUint32(28, 96000, true); v.setUint16(32, 2, true); v.setUint16(34, 16, true); w(36, 'data'); v.setUint32(40, ${n} * 2, true); v.setInt16(44, 32767, true); return v.buffer; })()`;
// X: the page with the guitar (in voice, stereo on); Y (optional): a friend in the same call, to check what arrives.
async function guitarChecks(X, Y) {
  const RMS = `await rtc.rebuilding; await wait(400); const a = rtc.mixParts[0].meter, b = new Float32Array(512); let s = 0;
    for (let k = 0; k < 4; k++) { await wait(30); a.getFloatTimeDomainData(b); for (const v of b) s += v * v; } const rms = 20 * Math.log10(Math.sqrt(s / 2048) || 1e-9);`;
  const loaded = `for (let k = 0; k < 50 && !rtc.mixParts[0]?.nam; k++) await wait(100);`;
  // the sent mix's left and right RMS (dB) as lr
  const LR = `await rtc.rebuilding; await wait(400); const sp = new ChannelSplitterNode(rtc.actx, { numberOfOutputs: 2 }); const ms = rtc.actx.createMediaStreamSource(rtc.mic); ms.connect(sp);
    const an = [0, 1].map((c) => { const a = new AnalyserNode(rtc.actx, { fftSize: 2048 }); sp.connect(a, c); return a; }); await wait(150);
    const lr = an.map((a) => { const b = new Float32Array(2048); a.getFloatTimeDomainData(b); let s = 0; for (const v of b) s += v * v; return +(10 * Math.log10(s / 2048 || 1e-12)).toFixed(1); }); ms.disconnect();`;
  const input1 = (label, value, event = 'change') => `{ const c = $('noise').querySelector('[aria-label="Input 1 ${label}"]'); c.value = ${JSON.stringify(value)}; c.dispatchEvent(new Event('${event}')); }`;
  const tile = await X(`${WAIT} $('mixer').showModal(); await fillDevices(); const tiles = [...$('strips').querySelectorAll('.strip.add')];
    tiles.find((b) => /Add guitar/.test(b.textContent)).click(); await rtc.rebuilding; const g = rtc.inputs[1];
    const r = { tiles: tiles.map((b) => b.textContent).join('|'), n: rtc.inputs.length, type: g?.type, channel: g?.channel, key: !!g?.key,
      iface: !!$('noise').querySelector('[aria-label="Input 2 interface"]'), max: $('strips').querySelector('[aria-label="Input 2 level"]')?.max, inMeter: $('strips').children[1].querySelectorAll('.meter').length };
    $('strips').querySelector('[aria-label="Remove input 2"]').click(); await rtc.rebuilding; r.after = rtc.inputs.length; $('mixer').close(); return r`);
  check('the "Add guitar" tile adds a Guitar strip on In 1 with an Interface picker, an input meter and an +18 dB fader',
    tile.tiles === '+Add input|Add guitar|♪Add app' && tile.n === 2 && tile.type === 'guitar' && tile.channel === 0 && tile.key && tile.iface && tile.max === '18' && tile.inMeter === 2 && tile.after === 1, JSON.stringify(tile));
  const dry = await X(`${WAIT} window.realOpen = rtc.openInput; window.stereoBefore = rtc.stereo; const c = new AudioContext(); const o = new OscillatorNode(c, { frequency: 220 });
    const m = new ChannelMergerNode(c, { numberOfInputs: 2 }); o.connect(m, 0, 0); const d = new MediaStreamAudioDestinationNode(c, { channelCount: 2 });
    m.connect(d); o.start(); window.interfaceIn = d.stream;
    rtc.openInput = async () => new MediaStream([interfaceIn.getAudioTracks()[0].clone()]);
    $('mixer').showModal(); await fillDevices(); const type = $('noise').querySelector('[aria-label="Input 1 type"]');
    type.value = 'guitar'; type.dispatchEvent(new Event('change')); await wait(100);
    ${RMS} renderMixer(); const file = $('noise').querySelector('[aria-label="Input 1 Load amp (.nam)"]'); file.focus();
    return { rms, stereo: rtc.stereo, input: rtc.inputs[0], card: $('noise').querySelector('.tone-card')?.textContent, hint: $('noise').querySelector('.guitar-row').textContent, keys: document.activeElement === file && file.tabIndex === 0 }`);
  check('guitar strip: In 1 through Web Audio with no tone is the dry guitar; music mode on; latency yardstick and tip shown; Load amp takes keyboard focus',
    dry.rms > -20 && dry.stereo && dry.input.type === 'guitar' && dry.input.channel === 0 && /dry guitar/.test(dry.card)
      && /≈ \d+ ms late \(estimate\): (playable|OK|laggy)\. Playable < 15 ms/.test(dry.hint) && /(direct monitor|wired headphones)/.test(dry.hint) && dry.keys, JSON.stringify(dry));
  // In 1 + 2 sums both to mono (the guitar only on In 1 here): centred, at In 1's level (it was hard left)
  const both = await X(`${WAIT} $('noise').querySelector('[aria-label="Input 1 channel"]').focus(); ${input1('channel', 'both')} ${LR}
    const r = { lr, focus: document.activeElement.getAttribute('aria-label') }; ${input1('channel', '0')} await rtc.rebuilding; return r`);
  check('In 1 + 2 with no amp: the guitar is centred, at its own level; the keyboard stays on the re-made select',
    Math.abs(both.lr[0] - both.lr[1]) < 0.5 && Math.abs(both.lr[0] - dry.rms) < 1.5 && both.focus === 'Input 1 channel', `L/R ${both.lr} dB, dry ${dry.rms.toFixed(1)}, focus ${both.focus}`);
  const amp = await X(`${WAIT} const file = $('noise').querySelector('[aria-label="Input 1 Load amp (.nam)"]'); const dt = new DataTransfer();
    dt.items.add(new File([${JSON.stringify(TEST_AMP)}], 'Test Amp.nam')); file.files = dt.files; file.dispatchEvent(new Event('change'));
    ${loaded} ${RMS} const saved = await toneDb('readonly', (s) => s.get(rtc.inputs[0].key));
    return { rms, error: rtc.mixParts[0].error ?? rtc.namError, card: $('noise').querySelector('.tone-card b')?.textContent, saved: saved?.model?.length, ls: localStorage.inputs.includes('Linear') }`);
  check('a .nam amp from a file changes the signal (the test model is 20 dB down), saved in IndexedDB, not localStorage',
    Math.abs(dry.rms - amp.rms - 20) < 2 && !amp.error && amp.card === 'Test Amp' && amp.saved === TEST_AMP.length && !amp.ls, `${dry.rms.toFixed(1)} -> ${amp.rms.toFixed(1)} dB ${JSON.stringify(amp)}`);
  const knobs = await X(`${WAIT} const r = {}; ${input1('amp drive', 6, 'input')} { ${RMS} r.drive = rms; } ${input1('amp level', -12, 'input')} { ${RMS} r.level = rms; }
    r.saved = JSON.parse(localStorage.inputs)[0]; ${input1('amp drive', 0, 'input')} ${input1('amp level', 0, 'input')} return r`);
  check('Drive (the amp\'s input gain) +6 dB and Level (its output) −12 dB change the level; saved', Math.abs(knobs.drive - amp.rms - 6) < 1 && Math.abs(knobs.level - amp.rms + 6) < 1
    && knobs.saved.drive === 6 && knobs.saved.level === -12, `${amp.rms.toFixed(1)} -> ${knobs.drive.toFixed(1)} -> ${knobs.level.toFixed(1)} dB`);
  const gate = await X(`${WAIT} $('noise').querySelector('[aria-label="Input 1 noise gate"]').click(); ${loaded} await rtc.rebuilding; const p = rtc.mixParts[0];
    const r = { before: !!p.gate && p.feed === p.gate, error: rtc.noiseError }; ${input1('gate threshold', 0, 'input')} { ${RMS} r.closed = rms; } ${input1('gate threshold', -80, 'input')} { ${RMS} r.open = rms; }
    $('noise').querySelector('[aria-label="Input 1 noise gate"]').click(); ${loaded} await rtc.rebuilding; r.off = !rtc.mixParts[0].gate; return r`);
  check('a guitar\'s noise gate sits before the amp: at 0 dB it sends silence, at −80 the amp\'s level', gate.before && !gate.error && gate.closed < -80 && Math.abs(gate.open - amp.rms) < 1 && gate.off, JSON.stringify(gate));
  // a cab: a one-sample impulse WAV (IrNode levels it to unity, so the amp's level stays)
  const cabFile = (name, n) => `const file = $('noise').querySelector('[aria-label="Input 1 Load cab (.wav)"]'); const dt = new DataTransfer();
    dt.items.add(new File([${WAV(n)}], '${name}')); file.files = dt.files;`;
  const cab = await X(`${WAIT} const amp0 = rtc.mixParts[0].nam; ${cabFile('impulse.wav', 4)}
    file.dispatchEvent(new Event('change')); for (let k = 0; k < 50 && !rtc.inputs[0].tone?.ir; k++) await wait(100);
    ${RMS} return { rms, error: rtc.mixParts[0].error ?? null, kept: rtc.mixParts[0].nam === amp0 && amp0.users === 1, card: $('noise').querySelector('.tone-card').textContent }`);
  check('a .wav cab loads beside the amp (an impulse keeps its level); the rebuild keeps the loaded amp', cab.kept && Math.abs(cab.rms - amp.rms) < 2 && !cab.error && /Test Amp.*cab: impulse/.test(cab.card), JSON.stringify(cab));
  const song = await X(`${WAIT} ${cabFile('song.wav', 3 * 48000)} file.dispatchEvent(new Event('change'));
    for (let k = 0; k < 30 && !$('noise').querySelector('.guitar-row .strip-error'); k++) await wait(100);
    return { error: $('noise').querySelector('.guitar-row .strip-error')?.textContent, cab: rtc.inputs[0].tone.meta.cab }`);
  check('a 3 s WAV is refused as a cab, saying why; the loaded cab stays', /^song\.wav: .*under 2 s/.test(song.error) && song.cab === 'impulse', JSON.stringify(song));
  const notNam = await X(`${WAIT} const file = $('noise').querySelector('[aria-label="Input 1 Load amp (.nam)"]'); const dt = new DataTransfer();
    dt.items.add(new File(['RIFF,~[WAVEfmt '], 'di.wav')); file.files = dt.files; file.dispatchEvent(new Event('change'));
    for (let k = 0; k < 30 && !/^di/.test($('noise').querySelector('.guitar-row .strip-error')?.textContent); k++) await wait(100);
    return { error: $('noise').querySelector('.guitar-row .strip-error')?.textContent, title: rtc.inputs[0].tone.meta.title }`);
  check('a file that is not a NAM model is refused in plain words; the amp stays', notNam.error === 'di.wav: not a NAM amp model (.nam)' && notNam.title === 'Test Amp', JSON.stringify(notNam));
  // TONE3000 (stubbed): its amp and credits replace the amp; TONE3000 gives no IR, so your cab stays. A failed pick says why.
  const t3k = await X(`${WAIT} window.tone3000 = { pick: async () => ({ model: ${JSON.stringify(TEST_AMP)}, ir: null, meta: { title: 'T', creator: 'someone', license: 'CC BY', source: 'tone3000' } }) };
    renderMixer(); [...$('noise').querySelectorAll('button')].find((b) => b.textContent === 'Browse TONE3000').click();
    for (let k = 0; k < 50 && rtc.inputs[0].tone?.meta?.title !== 'T'; k++) await wait(100); await rtc.rebuilding;
    const r = { card: $('noise').querySelector('.tone-card').textContent, ir: !!rtc.inputs[0].tone.ir };
    tone3000.pick = async () => { throw new Error('TONE3000 sign-in failed'); };
    [...$('noise').querySelectorAll('button')].find((b) => b.textContent === 'Browse TONE3000').click(); await wait(100);
    r.error = $('noise').querySelector('.guitar-row .strip-error')?.textContent; delete window.tone3000; return r`);
  check('Browse TONE3000: title, creator, license, "Powered by TONE3000"; a loaded cab stays; a failed pick shows its error',
    /^T\s*by someone · CC BY · cab: impulse/.test(t3k.card) && /Powered by TONE3000/.test(t3k.card) && t3k.ir && t3k.error === 'TONE3000 sign-in failed', JSON.stringify(t3k));
  const clear = await X(`${WAIT} $('noise').querySelector('[aria-label="Input 1 clear tone"]').click(); for (let k = 0; k < 50 && rtc.mixParts[0]?.nam; k++) await wait(100);
    ${RMS} return { rms, tone: rtc.inputs[0].tone, saved: await toneDb('readonly', (s) => s.get(rtc.inputs[0].key)) ?? null }`);
  check('Clear restores the dry guitar and forgets the tone', Math.abs(clear.rms - dry.rms) < 1 && clear.tone === null && clear.saved === null, JSON.stringify(clear));
  // A hot guitar (0 dBFS peaks, fader +18 dB): the bus soft-clips, so what we send stays under full scale; the strip's clip LED lights
  const hot = await X(`${WAIT} const f = $('strips').querySelector('[aria-label="Input 1 level"]'); f.value = 18; f.dispatchEvent(new Event('input')); requestAnimationFrame(drawMeters); await wait(600);
    const a = new AnalyserNode(rtc.actx, { fftSize: 8192 }); const ms = rtc.actx.createMediaStreamSource(rtc.mic); ms.connect(a); await wait(200); const b = new Float32Array(8192); let peak = 0;
    for (let k = 0; k < 5; k++) { a.getFloatTimeDomainData(b); for (const v of b) peak = Math.max(peak, Math.abs(v)); await wait(150); } ms.disconnect();
    return { peak, lamp: $('strips').querySelector('.meter:not(.in)').classList.contains('clip'), master: $('master-meter').classList.contains('clip') }`);
  const RCV = `${WAIT} const p = [...rtc.peers.values()][0]; const tr = p.pc.getReceivers().find((r) => r.track.kind === 'audio').track; const a = rtc.audio();
    const an = new AnalyserNode(a, { fftSize: 32768 }); const src = a.createMediaStreamSource(new MediaStream([tr])); src.connect(an); await wait(1000);
    let pk = 0, full = 0, n = 0; const b = new Float32Array(32768); for (let k = 0; k < 4; k++) { an.getFloatTimeDomainData(b); for (const v of b) { const x = Math.abs(v); pk = Math.max(pk, x); full += x > 0.999; n++; } await wait(700); }
    src.disconnect(); return { peak: +(20 * Math.log10(pk)).toFixed(2), full, n }`;
  const got = Y ? await Y(RCV) : null;
  await X(`const f = $('strips').querySelector('[aria-label="Input 1 level"]'); f.value = 0; f.dispatchEvent(new Event('input'));`);
  check('a hot guitar (+18 dBFS into the bus) is soft-clipped: sent and received under full scale, the strip and master clip LEDs lit',
    hot.peak < 1 && hot.lamp && hot.master && (!Y || (got.full === 0 && got.peak > -3)), JSON.stringify({ hot, got }));
  // music mode: a Voice input picks its interface input too (a vocal mic on In 2 mustn't carry the guitar on In 1)
  const voice = await X(`${WAIT} ${input1('type', 'voice')} await rtc.rebuilding; const r = { stereo: rtc.stereo, select: !!$('noise').querySelector('[aria-label="Input 1 channel"]') };
    ${input1('channel', '1')} { ${LR} r.in2 = lr; } ${input1('channel', '0')} { ${LR} r.in1 = lr; } ${input1('channel', 'both')} { ${LR} r.both = lr; }
    ${input1('type', 'guitar')} await rtc.rebuilding; r.back = rtc.inputs[0].channel; return r`);
  check('music mode: a Voice input picks In 1 (centred) or In 2 (silent here); both stays stereo', voice.stereo && voice.select && voice.in2[0] < -80 && voice.in2[1] < -80
    && Math.abs(voice.in1[0] - voice.in1[1]) < 0.5 && voice.in1[0] > -10 && voice.both[1] < -80 && voice.both[0] > -10 && voice.back === 0, JSON.stringify(voice));
  // strips 1 Voice, 2 Guitar (B), 3 Guitar (C): B's TONE3000 pick arrives after strip 1 is removed. It must land on B, not C.
  const moved = await X(`${WAIT} const keep = rtc.inputs, guitar = (key) => ({ id: '', gain: 1, muted: false, type: 'guitar', channel: 0, key });
    rtc.inputs = [{ id: '', gain: 1, muted: false }, guitar('k-B'), guitar('k-C')]; const [, b, c] = rtc.inputs; await rtc.restartMic();
    window.tone3000 = { pick: () => new Promise((r) => setTimeout(() => r({ model: ${JSON.stringify(TEST_AMP)}, ir: null, meta: { title: 'for B' } }), 800)) };
    renderMixer(); [...$('noise').querySelectorAll('.guitar-row button')].find((x) => x.textContent === 'Browse TONE3000').click(); await wait(100); // B's
    document.querySelector('[aria-label="Remove input 1"]').click(); for (let k = 0; k < 30 && !b.tone; k++) await wait(100); await rtc.rebuilding;
    const r = { b: b.tone?.meta?.title ?? null, c: c.tone?.meta?.title ?? null, n: rtc.inputs.length };
    delete window.tone3000; await toneDb('readwrite', (s) => s.delete('k-B')); rtc.inputs = keep; saveInputs(); await rtc.restartMic(); renderMixer(); return r`);
  check('a tone picked while an earlier strip is removed lands on its own strip', moved.b === 'for B' && moved.c === null && moved.n === 2, JSON.stringify(moved));
  // the interface is unplugged: the strip sends nothing and says so, and keeps its device (a voice mic uses the default);
  // plugged back in (devicechange), or its track ended, the mix is rebuilt
  const missing = await X(`${WAIT} const fake = rtc.openInput, g = rtc.inputs[0], id0 = g.id; rtc.openInput = realOpen; g.id = 'unplugged-interface'; await rtc.restartMic(); renderMixer();
    const r = { error: $('noise').querySelector('.guitar-row .strip-error')?.textContent, sent: !!rtc.part(g).stream, id: g.id };
    rtc.inputs.push({ id: 'unplugged-mic', gain: 1, muted: false }); await rtc.restartMic(); const v = rtc.inputs[1];
    r.voice = [rtc.part(v).stream?.getAudioTracks()[0].readyState, v.id]; rtc.inputs.pop();
    const dev = (await navigator.mediaDevices.enumerateDevices()).find((d) => d.kind === 'audioinput' && !/^(default|communications)$/.test(d.deviceId));
    Object.assign(g, { id: 'moved-interface', label: dev.label }); await rtc.restartMic(); r.byName = !!rtc.part(g).stream && g.id === dev.deviceId;
    rtc.inputs.push({ id: dev.deviceId, gain: 1, muted: false }); g.id = 'gone-interface'; await rtc.restartMic(); r.nameTaken = !rtc.part(g).stream && g.id === 'gone-interface'; rtc.inputs.pop(); delete g.label;
    g.id = (await navigator.mediaDevices.enumerateDevices()).find((d) => d.kind === 'audioinput' && !/^(default|communications)$/.test(d.deviceId)).deviceId;
    rtc.openInput = fake; await navigator.mediaDevices.ondevicechange(); await rtc.rebuilding; r.back = !!rtc.part(g)?.stream;
    g.id = id0; rtc.part(g).stream.getAudioTracks()[0].stop(); await navigator.mediaDevices.ondevicechange(); await rtc.rebuilding;
    r.ended = rtc.part(g)?.stream?.getAudioTracks()[0].readyState; return r`);
  check('a missing interface: the strip sends nothing, says "Interface not connected", keeps its device; a missing voice mic uses the default; found by name on a new id (not on another strip\'s device of that name); replugged or ended, the mix rebuilds',
    missing.error === 'Interface not connected' && !missing.sent && missing.id === 'unplugged-interface' && missing.voice.join() === 'live,unplugged-mic' && missing.byName && missing.nameTaken && missing.back && missing.ended === 'live', JSON.stringify(missing));
  // the engine can't load (a missing file stands in): joining voice still works, the strip sends the dry guitar and says why
  const failed = await X(`${WAIT} await guitarTone(rtc.inputs[0], { model: ${JSON.stringify(TEST_AMP)}, ir: null, meta: {} }); $('mixer').close(); $('leave-btn').click();
    window.realLoadNam = rtc.loadNam; rtc.loadNam = async () => { rtc.namError = 'missing'; return null; }; $('voice-channel').click();
    for (let k = 0; k < 80 && !state.inVoice; k++) await wait(100);
    $('mixer').showModal(); await fillDevices(); ${RMS}
    const r = { inVoice: state.inVoice, sent: !!rtc.mic, rms, error: $('noise').querySelector('.guitar-row .strip-error')?.textContent };
    rtc.loadNam = realLoadNam; rtc.openInput = realOpen; await guitarTone(rtc.inputs[0], null);
    const type = $('noise').querySelector('[aria-label="Input 1 type"]'); type.value = 'voice'; type.dispatchEvent(new Event('change')); await rtc.rebuilding;
    r.stereoBack = rtc.stereo === stereoBefore; $('mixer').close(); return r`);
  check('with no amp engine, joining voice works and the strip sends the dry guitar, saying why; Voice again restores the mode',
    failed.inVoice && failed.sent && failed.stereoBack && Math.abs(failed.rms - dry.rms) < 1 && /dry guitar/.test(failed.error), JSON.stringify(failed));
}

// The native guitar engine (main.js runs pf-host) on X, in voice: test copies (--mute-audio) get only pf-host's null
// device (internal clock, a 110 Hz test tone, no audio I/O). The strip offers it, streams it into the mix and to Y,
// saves the plug-in state, survives pf-host being killed, and closes the device when it goes. xPid: X's Electron.
async function nativeChecks(X, Y, xPid) {
  const ok = await X('return rtc.nativeOk');
  if (!ok) return console.log('SKIP  native guitar engine (pf-host not built: npm run native:build)');
  const METER = `await rtc.rebuilding; await wait(600); const a = rtc.part(rtc.inputs[0])?.meter, b = new Float32Array(512); let s = 0;
    for (let k = 0; k < 4; k++) { await wait(30); a.getFloatTimeDomainData(b); for (const v of b) s += v * v; } const rms = 20 * Math.log10(Math.sqrt(s / 2048) || 1e-9);`;
  const energy = async () => (await Y(INBOUND('audio'))).find((a) => a.mid === '0')?.energy ?? 0;
  const on = await X(`${WAIT} $('mixer').showModal(); await fillDevices(); const q = (l) => $('noise').querySelector(\`[aria-label="Input 1 \${l}"]\`);
    rtc.inputs[0].muted = true; q('type').value = 'guitar'; q('type').dispatchEvent(new Event('change')); await rtc.rebuilding;
    const r = { driver: DRIVER, engines: [...q('engine').options].map((o) => o.textContent).join('|'), defaultEngine: rtc.inputs[0].engine, guitarMuted: rtc.inputs[0].muted, tip: !!q('switch to Native') };
    rtc.setInputMuted(0, true); renderMixer(); r.mutedLine = $('noise').querySelector('.muted-line')?.textContent;
    q('engine').value = 'native'; q('engine').dispatchEvent(new Event('change')); await rtc.rebuilding; r.nativeMuted = rtc.inputs[0].muted;
    const f = $('strips').querySelector('[aria-label="Input 1 level"]'); f.value = 18; f.dispatchEvent(new Event('input'));
    ${METER} renderMixer(); const part = rtc.part(rtc.inputs[0]);
    Object.assign(r, { rms, device: q(DRIVER + ' device')?.value, buffer: q('buffer')?.value, latency: $('noise').querySelector('.guitar-row .late')?.textContent,
      open: !!q('open TONE3000'), get: !!$('noise').querySelector('a[href*="tone3000.com/plugin"]'), error: part?.error, native: part?.native,
      inApp: ['Load amp (.nam)', 'Load cab (.wav)', 'Browse TONE3000', 'amp drive', 'amp level', 'noise gate', 'switch to Native'].filter((l) => q(l))
        .concat(['.tone-card', '.meter.in', '.muted-line'].filter((c) => $('mixer').querySelector(c)), /≈|Too late/.test($('noise').textContent) ? ['in-app latency'] : []),
      hear: $('noise').querySelector('.guitar-row .hear')?.textContent,
      asio: [asioFor('Analogue 1 + 2 (Focusrite USB Audio)', [{ name: 'ASIO Stadium' }, { name: 'Focusrite USB ASIO' }]), asioFor('Microphone (Logitech BRIO)', [{ name: 'ASIO Stadium' }, { name: 'Focusrite USB ASIO' }], ['Analogue 1 + 2 (Focusrite USB Audio)']),
        asioFor('Microphone (Logitech BRIO)', [{ name: 'ASIO Stadium' }, { name: 'Focusrite USB ASIO' }])].map((d) => d.name).join('|') });
    q('engine').focus(); return r`);
  check('native engine: offered beside In-app (not picked: In-app until a real interface is listed, with a Switch to Native line); a strip made Guitar or Native is unmuted; a muted guitar says so',
    on.engines === `Native: lowest latency (${on.driver})|In-app (no plug-in)` && on.defaultEngine === 'auto' && on.tip && on.guitarMuted === false && /^Muted: friends can't hear your guitar/.test(on.mutedLine) && on.nativeMuted === false, JSON.stringify(on));
  check('native engine: the null device streams its tone through pf-host into the mix; latency readout; Open TONE3000 or the install link; Hear yourself says where; none of the in-app amp controls',
    on.device === 'Null (test tone)' && on.buffer === '64' && on.rms > -40 && !on.error && /^You hear yourself \d+\.\d ms late: (feels instant|playable|OK|laggy)$/.test(on.latency)
      && (on.open || on.get) && /headphone output/.test(on.hear) && !on.inApp.length, JSON.stringify(on));
  check('native engine: the ASIO driver matching the interface\'s Windows name, else one matching another input, else the first', on.asio === 'Focusrite USB ASIO|Focusrite USB ASIO|ASIO Stadium', on.asio);
  const e0 = await energy(); await sleep(1500); const sent = (await energy()) - e0;
  check('native engine: friends receive it', sent > 0.005, `energy +${sent.toFixed(4)}`);
  const hear = await X(`${WAIT} $('noise').querySelector('.guitar-row .hear').click(); await wait(200); const r = { listen: rtc.inputs[0].listen, pressed: $('noise').querySelector('.guitar-row .hear').getAttribute('aria-pressed') };
    $('noise').querySelector('.guitar-row .hear').click(); return r`);
  check('native engine: Hear yourself toggles (monitoring on the interface)', hear.listen === true && hear.pressed === 'true', JSON.stringify(hear));
  if (on.open) {
    const saved = await X(`${WAIT} for (let k = 0; k < 80 && !(await toneDb('readonly', (s) => s.get('native:' + rtc.inputs[0].key))); k++) await wait(100);
      return !!(await toneDb('readonly', (s) => s.get('native:' + rtc.inputs[0].key)))`);
    check('native engine: the plug-in state is saved for the strip', saved);
  }
  // pf-host dies: main.js restarts it with the same device, and the mix plays again (the call never dropped)
  if (process.platform === 'win32') require('child_process').execFileSync('powershell.exe', ['-NoProfile', '-Command',
    `Get-CimInstance Win32_Process -Filter "Name='pf-host.exe' AND ParentProcessId=${xPid}" | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }`]);
  else require('child_process').execFileSync('pkill', ['-KILL', '-P', String(xPid), '-x', 'pf-host']);
  const back = await X(`${WAIT} await wait(2500); ${METER} return { rms, peers: [...rtc.peers.values()].map((p) => p.pc.connectionState).join(), note: $('noise').querySelector('.guitar-row .strip-error')?.textContent ?? '' }`);
  check('native engine: pf-host killed, restarted with its device, the tone plays again, the call stays up', back.rms > -40 && back.peers === 'connected', JSON.stringify(back));
  const off = await X(`${WAIT} const q = (l) => $('noise').querySelector(\`[aria-label="Input 1 \${l}"]\`);
    const f = $('strips').querySelector('[aria-label="Input 1 level"]'); f.value = 0; f.dispatchEvent(new Event('input'));
    q('type').value = 'voice'; q('type').dispatchEvent(new Event('change')); await rtc.rebuilding; await wait(300);
    const r = { users: rtc.nativeUsers, stats: await window.pingFloyd.native.call('stats') }; $('mixer').close(); return r`);
  check('native engine: Voice again closes the device', off.users === 0 && off.stats.open === false, JSON.stringify({ users: off.users, open: off.stats.open }));
}

module.exports = { launch, stop, page, check, sleep, TONE, INBOUND, STATE, failures: () => failed };
if (require.main !== module) return;

(async () => {
  const procs = [launch(9401), launch(9402)];
  try {
    const A = await page(9401);
    let B = await page(9402);
    await sleep(1000);

    await A(`$('name').value = 'alice'; $('password').value = 'pw'; $('host-btn').click();`);
    await sleep(800);
    await B(`$('name').value = 'bob'; $('password').value = 'pw'; $('address').value = '127.0.0.1'; $('connect-form').requestSubmit();`);
    await sleep(800);
    check('join with password', (await B(`return state.members.map((m) => m.name).join()`)) === 'alice,bob', await A(`return $('connect-error').textContent`)); // e.g. port 7777 busy: another copy is hosting

    await A(`$('chat-input').value = 'hi bob'; $('chat-form').requestSubmit();`);
    await sleep(400);
    check('chat delivered', (await B(`return [...document.querySelectorAll('#messages li p')].at(-1)?.textContent`)) === 'hi bob');
    await B(`const li = document.querySelector('#messages li[data-id]:last-of-type'); li.dispatchEvent(new PointerEvent('pointerenter')); li.querySelector('[aria-label="React ❤️"]').click()`);
    await sleep(400);
    const chip = await A(`const c = document.querySelector('#messages li[data-id]:last-of-type .reaction'); return c && [c.textContent, c.title]`);
    check('a reaction through the hosted relay shows for the sender', chip?.[0] === '❤️ 1' && chip[1] === 'bob', JSON.stringify(chip));

    // Room settings: alice hosts, so she's the admin. Add and delete a text channel, make bob admin from the members list.
    const set = await A(`${WAIT} const r = { gear: !$('settings-btn').hidden };
      $('settings-btn').click(); r.open = $('settings-dialog').open;
      $('set-channel-name').value = 'Jam Night'; $('set-channel-form').requestSubmit(); await wait(500);
      r.added = state.channels.includes('jam-night') && !!document.querySelector('[aria-label="Delete #jam-night"]');
      document.querySelector('[aria-label="Delete #jam-night"]').click(); r.asked = $('confirm-dialog').open && /messages/.test($('confirm-text').textContent);
      $('confirm-yes').click();
      for (let i = 0; i < 30 && state.channels.includes('jam-night'); i++) await wait(100);
      r.deleted = !state.channels.includes('jam-night') && !document.querySelector('[aria-label="Delete #jam-night"]'); r.ch = state.channels.join(); r.btn = !!document.querySelector('[aria-label="Delete #jam-night"]'); r.cd = $('confirm-dialog').open; r.st1 = $('settings-status').textContent; r.rv = $('confirm-dialog').returnValue;
      r.self = [...document.querySelectorAll('#set-members button')].filter((b) => /alice/.test(b.getAttribute('aria-label'))).map((b) => b.getAttribute('aria-label')).join();
      document.querySelector('[aria-label="Remove admin from bob"]')?.click(); await wait(500); // both copies connect from this computer, and the host makes local sockets admin
      document.querySelector('[aria-label="Make bob admin"]').click(); await wait(500);
      r.op = state.members.find((m) => m.name === 'bob').admin && !document.querySelector('[aria-label="Kick bob"]');
      r.status = $('settings-status').textContent; return r`);
    check('room settings: add and delete a text channel (asks first), make someone admin, status line',
      set.gear && set.open && set.added && set.asked && set.deleted && set.self === 'Remove admin from alice' && set.op && /bob is now an admin/.test(set.status), JSON.stringify(set));
    const bobSet = await B(`return { gear: !$('settings-btn').hidden, cmds: !$('cmd-btn').hidden }`);
    await A(`${WAIT} document.querySelector('[aria-label="Remove admin from bob"]').click(); await wait(500); $('settings-dialog').close();`);
    const bobAfter = await B(`return { gear: !$('settings-btn').hidden, cmds: !$('cmd-btn').hidden }`);
    check('a new admin gets the gear and the / button; removed, they go', bobSet.gear && bobSet.cmds && !bobAfter.gear && !bobAfter.cmds, JSON.stringify([bobSet, bobAfter]));
    const cmds = await A(`$('cmd-btn').click(); const items = [...$('suggest').children].map((li) => li.textContent);
      $('suggest').children[0].dispatchEvent(new MouseEvent('mousedown', { bubbles: true })); const filled = $('chat-input').value;
      $('chat-input').value = ''; $('suggest').hidden = true; return { items, filled }`);
    check('the / button lists your commands with their help; picking one fills the message box',
      cmds.items.length >= 8 && cmds.items.some((t) => t.startsWith('/newchannel <name>Add a text channel')) && cmds.filled === '/kick ', JSON.stringify(cmds));

    // chat extras through host.js: typing, formatting, an @mention counted unread while bob looks at the call, search
    await A(`$('chat-input').value = 'hey'; $('chat-input').dispatchEvent(new Event('input'));`);
    await sleep(400);
    const typed = await B(`setView('call'); return $('typing').textContent`);
    await A("$('chat-input').value = '**hey** @Bob see https://example.com/x or http://example.org/y. `code`'; $('chat-form').requestSubmit();");
    await sleep(400);
    const fmt = await B(`const li = [...$('messages').children].at(-1); const p = li.querySelector('p');
      return { bold: p.querySelector('b')?.textContent, link: p.querySelector('a')?.target, links: [...p.querySelectorAll('a')].map((a) => a.href).join(), code: p.querySelector('code')?.textContent, chip: p.querySelector('.mention.me')?.textContent,
        mentioned: li.classList.contains('mentioned'), badge: document.querySelector('#channels .unread .badge')?.textContent, title: document.title, typing: $('typing').textContent }`);
    const read = await B(`document.querySelector('#channels .channel').click(); return { title: document.title, unread: !!document.querySelector('#channels .unread'), vis: document.visibilityState }`);
    check('typing shown; bold, link (new window), code, @mention chip; unread badge and title until the channel is opened',
      typed === 'alice is typing…' && fmt.bold === 'hey' && fmt.link === '_blank' && fmt.links === 'https://example.com/x,http://example.org/y' && fmt.code === 'code' && fmt.chip === '@Bob' && fmt.mentioned
        && fmt.badge === '1' && fmt.title === '(1) Your hosted room · Ping Floyd' && !fmt.typing && read.title === 'Your hosted room · Ping Floyd' && !read.unread, JSON.stringify({ typed, fmt, read }));
    await B(`$('search-btn').click(); $('search-input').value = 'HEY'; $('search-input').dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter' }))`);
    await sleep(400);
    const found = await B(`const hits = [...$('search-results').children]; const r = { open: $('search-dialog').open, hits: hits.length, first: hits[0]?.querySelector('p').textContent };
      hits[0]?.querySelector('.search-go').click(); r.closed = !$('search-dialog').open; r.flash = !!$('messages').querySelector('.flash'); return r`);
    check('search finds the message; a result opens it highlighted', found.open && found.hits === 1 && found.first?.startsWith('hey @Bob') && found.closed && found.flash, JSON.stringify(found));

    const dpr = await A(`return devicePixelRatio`);
    await A(`$('zoom').value = '1.25'; $('zoom').dispatchEvent(new Event('change'));`);
    await sleep(300);
    const zoomed = (await A(`return devicePixelRatio`)) / dpr;
    check('zoom scales the UI', Math.abs(zoomed - 1.25) < 0.01, `x${zoomed.toFixed(2)}`);
    // the footer at 150%: the version and Zoom go on a second line, so the name keeps the row's width (it was squeezed to "Mr A…")
    await A(`setZoom(1.5)`);
    await sleep(300);
    const meRow = await A(`const n = $('me-name').getBoundingClientRect(), v = document.querySelector('.me-row .version').getBoundingClientRect(), z = document.querySelector('.me-row .zoom').getBoundingClientRect();
      return { below: v.top >= n.bottom - 1 && z.top >= n.bottom - 4, name: Math.round(n.width), row: Math.round(document.querySelector('.me-row').getBoundingClientRect().width) }`);
    check('the footer at 150%: version and Zoom under your name, which gets the row', meRow.below && meRow.name >= meRow.row - 40, JSON.stringify(meRow));
    await A(`setZoom(1)`);

    // A remote page in the app window would get window.pingFloyd: navigation and popups must be refused (issue #5).
    await A(`setTimeout(() => { location.href = 'https://example.com/'; }, 0); window.open('http://example.com/?popup');`); // (an https popup would open in the browser: that's how chat links open)
    await sleep(1500);
    const where = await A(`return location.protocol`);
    const pages = (await (await fetch('http://127.0.0.1:9401/json')).json()).filter((t) => t.type === 'page').length;
    check('app window can\'t leave the app or open popups', where === 'file:' && pages === 1, `${where} ${pages} page(s)`);

    const { version } = require('../package.json');
    const shown = await A(`return [...document.querySelectorAll('.version')].map((e) => e.textContent)`);
    check('version shown on the connect card and in the footer', shown.length === 2 && shown.every((v) => v === `v${version}`), shown.join());
    const [ready, joined, hidden] = await A(`renderUpdate({ current: '${version}', state: 'ready', next: '9.9.9' });
      const t = [...document.querySelectorAll('.update')].map((e) => e.textContent);
      let submitted = false; $('connect-form').addEventListener('submit', (e) => { submitted = true; e.preventDefault(); e.stopImmediatePropagation(); }, { capture: true, once: true });
      document.querySelector('.card .update button').click(); // the card is a form: the button must not submit it (join)
      renderUpdate({ current: '${version}' }); return [t, !submitted, [...document.querySelectorAll('.update')].every((e) => e.hidden)];`);
    check('a downloaded update shows restart buttons, gone when none', ready.every((t) => t === 'Restart to update to 9.9.9') && joined && hidden, ready.join());

    // Windows lists one mic as default, communications and its own name (same groupId): "Add input" must skip all three
    const picked = await A(`$('mixer').showModal(); await fillDevices();
      state.devices = [['default', 'hw1'], ['communications', 'hw1'], ['mic-a', 'hw1'], ['mic-b', 'hw2']]
        .map(([deviceId, groupId]) => ({ kind: 'audioinput', deviceId, groupId, label: deviceId }));
      renderMixer(); document.querySelector('.strip.add').click();
      const id = rtc.inputs[1]?.id; rtc.inputs.splice(1); saveInputs(); $('mixer').close(); return id;`);
    check('add input skips a mic already in the mix', picked === 'mic-b', picked);
    const lone = await A(`const keep = rtc.inputs; rtc.inputs = [{ id: '', gain: 1, muted: false }, { id: '', app: 'Nope', gain: 0.5, muted: true }];
      changeInputs(() => rtc.inputs.splice(0, 1)); const r = { ...rtc.inputs[0] }; rtc.inputs = keep; saveInputs(); return r`);
    check('a lone app strip keeps its fader and Mute when the other strip goes', lone.app === 'Nope' && lone.muted && lone.gain === 0.5, JSON.stringify(lone));

    A(`$('voice-channel').click()`);
    B(`$('voice-channel').click()`); // both at once: the case that used to hang
    const t0 = Date.now();
    while ((await A(STATE)) !== 'connected' && Date.now() - t0 < 15000) await sleep(100);
    const ms = Date.now() - t0;
    check('voice connects fast', ms < 3000, `${ms} ms`);

    await A(`$('stereo').click();`);
    await sleep(1000);
    await A(TONE);
    await sleep(2500);
    const [audio] = await B(INBOUND('audio'));
    check('voice audio arrives', audio?.energy > 0.5, `energy ${audio?.energy?.toFixed(2)}`);
    // Noise processing on A's mic, through the mixer's controls. A speech-like signal (140 Hz sawtooth, 4 Hz syllables)
    // stands in for the nearly silent fake mic; RNNoise lets it through. Stereo is on here, so Strong is picked explicitly.
    const energy = async () => (await B(INBOUND('audio'))).find((a) => a.mid === '0')?.energy ?? 0;
    const gained = async () => { const e0 = await energy(); await sleep(1500); return (await energy()) - e0; };
    const noisePick = (value) => `const pick = $('noise').querySelector('[aria-label="Input 1 noise suppression"]');
      pick.value = '${value}'; pick.dispatchEvent(new Event('change')); await rtc.rebuilding; await new Promise((r) => setTimeout(r, 100));`;
    const sentIsMic = `[...rtc.peers.values()][0].micSender.track === rtc.mic.getAudioTracks()[0]`;
    const strong = await A(`window.realOpen = rtc.openInput; const c = new AudioContext(); const o = new OscillatorNode(c, { type: 'sawtooth', frequency: 140 });
      const am = new GainNode(c, { gain: 0 }); const lfo = new OscillatorNode(c, { frequency: 4 }); lfo.connect(am.gain); const d = c.createMediaStreamDestination();
      o.connect(am).connect(new GainNode(c, { gain: 0.5 })).connect(d); o.start(); lfo.start(); window.speech = d.stream;
      rtc.openInput = async () => new MediaStream([speech.getAudioTracks()[0].clone()]);
      $('mixer').showModal(); await fillDevices(); ${noisePick('strong')}
      return { error: rtc.noiseError, rnnoise: rtc.mixParts[0]?.rnnoise instanceof AudioWorkletNode, sent: ${sentIsMic} }`);
    const strongEnergy = await gained();
    check('Strong noise suppression: the mic goes through RNNoise and audio still arrives', !strong.error && strong.rnnoise && strong.sent && strongEnergy > 0.005,
      `${JSON.stringify(strong)} energy +${strongEnergy.toFixed(4)}`);
    const gated = await A(`$('noise').querySelector('[aria-label="Input 1 noise gate"]').click(); await rtc.rebuilding; await new Promise((r) => setTimeout(r, 100));
      const slider = $('noise').querySelector('[aria-label="Input 1 gate threshold"]'); slider.value = 0; slider.dispatchEvent(new Event('input'));
      return { gate: rtc.mixParts[0]?.gate?.parameters.get('threshold').value, sent: ${sentIsMic} }`);
    await sleep(500);
    const gatedEnergy = await gained(); // speech is ~0.5; the receiver's packet-loss filler alone reads ~0.001-0.004
    check('noise gate with the threshold at the top: silence arrives', gated.gate === 0 && gated.sent && gatedEnergy < 0.01, `${JSON.stringify(gated)} energy +${gatedEnergy.toFixed(5)}`);
    const direct = await A(`rtc.openInput = realOpen; $('noise').querySelector('[aria-label="Input 1 noise gate"]').click(); await rtc.rebuilding; ${noisePick('off')}
      const t = rtc.mic.getAudioTracks()[0]; $('mixer').close();
      return { sent: ${sentIsMic}, label: t.label, webAudio: !!rtc.mixParts[0].meter, ns: t.getSettings().noiseSuppression, saved: JSON.parse(localStorage.inputs)[0] }`);
    check('both off: the mic track itself is sent (direct, no Web Audio)', direct.sent && direct.label !== 'MediaStreamAudioDestinationNode' && !direct.webAudio && direct.ns === false
      && direct.saved.nsMusic === 'off' && direct.saved.gate === false, JSON.stringify(direct));

    await guitarChecks(A, B); // ends back on a lone voice input, A rejoined
    for (const t2 = Date.now(); (await A(STATE)) !== 'connected' && Date.now() - t2 < 15000;) await sleep(100);
    await nativeChecks(A, B, procs[0].pid); // ends back on a lone voice input
    for (const t2 = Date.now(); (await A(STATE)) !== 'connected' && Date.now() - t2 < 15000;) await sleep(100);

    // your own mix: B turns A down and mutes A, only on B's side; Deafen still wins; saved by name
    const mix = await B(`const row = [...$('voice-members').children].find((li) => li.children[1].textContent === 'alice');
      const own = [...$('voice-members').children].find((li) => li.children[1].textContent === 'bob');
      const el = [...state.media.values()].find((m) => nameOf(m.peerId) === 'alice' && m.el).el;
      const slider = $('person-volume');
      const r = { ownHidden: !own.classList.contains('tappable'), sliders: $('voice-members').querySelectorAll('input').length };
      row.click(); r.shown = $('person-dialog').open && $('person-name').textContent === 'alice';
      slider.value = 50; slider.dispatchEvent(new Event('input'));
      renderVoice(); r.sameSlider = $('voice-members').contains(row) && $('person-dialog').open;
      r.half = el.volume; r.saved = JSON.parse(localStorage.people).alice;
      $('person-mute').click(); r.muted = el.muted && !row.querySelector('.muted-badge').hidden; $('person-mute').click(); r.unmuted = !el.muted && el.volume === 0.5;
      $('person-dialog').close();
      $('deafen-btn').click(); r.deaf = el.muted; $('deafen-btn').click(); r.back = !el.muted && el.volume === 0.5;
      row.click(); slider.value = 100; slider.dispatchEvent(new Event('input')); r.full = el.volume; $('person-dialog').close(); return r`);
    check('per-person volume and mute, only for you, saved; Deafen still wins',
      mix.shown && mix.ownHidden && !mix.sliders && mix.sameSlider && mix.half === 0.5 && mix.saved?.volume === 0.5 && mix.muted && mix.unmuted && mix.deaf && mix.back && mix.full === 1, JSON.stringify(mix));
    const fmtp = await A(`let f = ''; for (const p of rtc.peers.values()) (await p.pc.getStats()).forEach((r) => { if (r.type === 'codec' && r.sdpFmtpLine?.includes('stereo=1')) f = r.sdpFmtpLine; }); return f;`);
    check('stereo Opus at 510 kbps', /stereo=1/.test(fmtp) && /maxaveragebitrate=510000/.test(fmtp), fmtp);
    await sleep(2500);
    check('latency readout shown', /\d+ ms/.test(await B(`return $('voice-members').textContent`)));
    await sleep(2500);
    const graph = await B(`openPerson([...state.latencyLog.keys()][0]); const svg = $('person-graph').querySelector('svg'), r = svg.getBoundingClientRect();
      const g = { shown: !$('person-graph').hidden, points: $('person-line').getAttribute('points').split(' ').length, summary: $('person-graph-text').textContent };
      svg.dispatchEvent(new PointerEvent('pointermove', { clientX: r.right - 1, clientY: r.top + 10 })); g.hover = $('person-graph-text').textContent;
      svg.dispatchEvent(new PointerEvent('pointerleave')); g.back = $('person-graph-text').textContent === g.summary;
      const real = state.latencyLog.get(personId), fake = (...ms) => { state.latencyLog.set(personId, ms.map((v) => ({ t: Date.now(), ms: v }))); showPerson(); };
      fake(80); g.tip = !$('person-tip').hidden; fake(40, 40, 56); g.noTip = $('person-tip').hidden; state.latencyLog.set(personId, real);
      $('person-dialog').close(); return g`);
    check('latency graph in the person dialog, value under the pointer; the jam tip past 50 ms', graph.shown && graph.points >= 2 && /^Last 2 min: low \d+/.test(graph.summary) && /^\d+ ms, \d+ s ago$/.test(graph.hover) && graph.back && graph.tip && graph.noTip, JSON.stringify(graph));

    // Listen / Solo route the strip to your own output. A tone into the strip, since the fake mic only beeps now and then.
    const heard = `const a = new AnalyserNode(rtc.actx, { fftSize: 2048 }); rtc.monitor.connect(a); const b = new Float32Array(2048); let peak = 0;
      for (let i = 0; i < 6; i++) { await new Promise((r) => setTimeout(r, 50)); a.getFloatTimeDomainData(b); for (const v of b) peak = Math.max(peak, Math.abs(v)); }
      rtc.monitor.disconnect(a); return peak;`;
    await A(`window.probe = new OscillatorNode(rtc.actx); probe.connect(rtc.mixParts[0].gain); probe.start(); rtc.applyMonitor();`);
    const off = await A(heard);
    await A(`rtc.setListen(0, true)`);
    const on = await A(heard);
    await A(`rtc.setListen(0, false); rtc.setSolo(0, true)`);
    const solo = await A(heard);
    await A(`rtc.setSolo(0, false); probe.stop(); probe.disconnect();`);
    check('listen / solo monitor yourself, silent when off', off === 0 && on > 0 && solo > 0, `off ${off} listen ${on.toFixed(4)} solo ${solo.toFixed(4)}`);

    try {
      const src = await A(`return (await window.pingFloyd.listSources()).find((s) => s.id.startsWith('screen'))`);
      if (!src) throw new Error('no screen sources (screen-capture permission?)');
      await A(`await rtc.startShare(${JSON.stringify({ id: src.id, name: src.name })}, { height: 1080, fps: 30, motion: true });`);
      await sleep(5000);
      const [video] = await B(INBOUND('video'));
      check('screen share arrives', video?.w >= 640 && video?.fps > 5, `${video?.w}x${video?.h} @ ${video?.fps} fps`);
      if (process.platform !== 'linux') { // Linux shares video only
        const shareAudio = (await B(INBOUND('audio'))).filter((a) => a.mid !== '0'); // mid 0 is the mic
        const via = (await A(`return rtc.share.stopSound ? 'all sound except Ping Floyd' : 'browser loopback'`));
        check('share sound is sent', shareAudio.some((a) => a.bytes > 0), via);
      }
      await A(`rtc.stopShare()`);
      await sleep(2500);
      check('share tile removed after stop', (await B(`return document.querySelectorAll('.tile').length`)) === 0);
    } catch (e) {
      check('screen share', false, e.message);
    }

    // camera: the dialog (preview, device list) through main's camera-access, then B sees it labelled as a camera
    const cam = await A(`const r = { access: await window.pingFloyd.cameraAccess() }; $('camera-btn').click();
      for (let i = 0; i < 40 && $('camera-start').disabled; i++) await new Promise((res) => setTimeout(res, 100));
      r.devices = $('camera-device').options.length; r.error = $('camera-error').textContent; $('camera-start').click(); r.on = !!rtc.camera; return r`);
    check('camera: allowed, dialog lists devices, goes live', cam.access === true && cam.devices >= 1 && !cam.error && cam.on, JSON.stringify(cam));
    let camTile = null;
    for (let i = 0; i < 20 && !(camTile?.frames > 0); i++) {
      await sleep(500);
      camTile = await B(`const t = voiceTiles.get(state.members.find((x) => x.name === 'alice').id);
        return t?.tile.classList.contains('has-video') && { frames: t.video.getVideoPlaybackQuality().totalVideoFrames, grid: !$('call-grid').hidden }`);
    }
    check("camera arrives in alice's tile; the grid shows above the chat", camTile?.frames > 0 && camTile.grid, JSON.stringify(camTile));
    await A(`$('camera-btn').click()`);
    await sleep(1500);
    check('stop camera: back to her initial; the grid stays while in voice, like Discord', await B(`return !$('call-grid').querySelector('.has-video') && !$('call-grid').hidden && !$('call').hidden`));

    // A dropped connection reloads and rejoins: Mute, Deafen and Listen stay as they were (friends must not suddenly hear
    // you). Deafen silences Listen too.
    const deaf = await B(`$('mute-btn').click(); $('deafen-btn').click(); rtc.setListen(0, true); return rtc.monitor.gain.value`);
    await B(`state.ws.close()`);
    await sleep(2000);
    B = await page(9402);
    let back = null;
    for (let i = 0; i < 40 && !back; i++, await sleep(250)) {
      back = await B(`return state.inVoice && rtc.mixParts.length > 0 && { muted: state.muted, deafened: state.deafened, sending: rtc.mic.getAudioTracks()[0].enabled,
        listen: !!rtc.inputs[0].listen, monitor: rtc.monitor.gain.value, muteBtn: $('mute-btn').getAttribute('aria-pressed') }`).catch(() => null);
    }
    if (back) back.undeafened = await B(`$('deafen-btn').click(); const m = rtc.monitor.gain.value; $('mute-btn').click(); rtc.setListen(0, false); return [m, rtc.mic.getAudioTracks()[0].enabled]`);
    check('a reconnect keeps Mute, Deafen and Listen; Deafen silences Listen', deaf === 0 && back?.muted && back.deafened && back.sending === false && back.listen
      && back.monitor === 0 && back.muteBtn === 'true' && back.undeafened.join() === '1,true', JSON.stringify({ deaf, back }));

    await B(`$('leave-btn').click()`);
    await sleep(800);
    check('leave closes the call', (await A(`return rtc.peers.size`)) === 0);

    // voice channels: no call between two channels (nor a forged offer); switching hangs up and calls the new one's people
    const tap = (name) => `[...document.querySelectorAll('.voice-channel')].find((b) => b.textContent === '🔊 ${name}').click()`;
    await A(`admin('newvoice', { name: 'Jam' })`); // alice hosts: she's the admin
    await sleep(500);
    await B(tap('Jam'));
    await sleep(2000);
    const apart = await B(`return { peers: rtc.peers.size, list: $('voice-channels').textContent, title: $('call-title').textContent, mine: $('voice-members').textContent }`);
    apart.alicePeers = await A(`const bob = state.members.find((m) => m.name === 'bob').id;
      handle({ t: 'signal', from: bob, data: { description: { type: 'offer', sdp: 'v=0' } } }); await new Promise((r) => setTimeout(r, 300)); return rtc.peers.size`);
    check('different voice channels: no call, a forged offer is ignored; the sidebar shows who is where', apart.peers === 0 && apart.alicePeers === 0
      && /Lounge.*alice.*Jam.*bob/s.test(apart.list) && apart.title === '🔊 Jam' && /bob/.test(apart.mine) && !/alice/.test(apart.mine), JSON.stringify(apart));
    const t1 = Date.now();
    await A(tap('Jam'));
    while ((await A(STATE)) !== 'connected' && Date.now() - t1 < 15000) await sleep(100);
    check('switching into the same channel connects', (await A(STATE)) === 'connected', `${Date.now() - t1} ms`);
    await A(tap('Lounge'));
    await sleep(1500);
    check('switching away hangs up', (await A(`return rtc.peers.size + ':' + state.voice`)) === '0:lounge' && (await B(`return rtc.peers.size`)) === 0);
    await A(`admin('deletevoice', { name: 'jam' })`);
    await sleep(800);
    check('deleting a voice channel takes its people out of voice', !(await B(`return state.inVoice || !$('voice-bar').hidden`)) && (await A(`return state.inVoice`)));
  } catch (e) {
    check('run', false, e.message);
  } finally {
    await Promise.all(procs.map(stop));
  }
  console.log(failed ? `\n${failed} check(s) failed` : '\nall checks passed');
  process.exit(failed ? 1 : 0);
})();
