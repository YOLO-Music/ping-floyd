// End-to-end check: starts two muted copies of the app with fake mic/camera, drives them over the
// Chrome DevTools protocol, and checks host/join, chat, voice (stereo Opus), latency readout and screen share.
// Usage: npm run e2e        (works on macOS, Windows, Linux; needs screen-capture permission for the share step)
const { spawn } = require('child_process');
const fs = require('fs');
const http = require('http');
const os = require('os');
const path = require('path');
const electron = require('electron'); // path to the Electron binary
const { sleep, until, check, failures, connect, TONE, LR_TONE, LR_HEARD, lrOk, PORTS, ports, runShards } = require('./e2e-lib');
require('../build/renderer').once(); // the copies load out/renderer: built from this checkout first

const ROOT = path.join(__dirname, '..');
// Where native-host.ts looks for pf-host when unpackaged. A build left in the folder's old name by the repo layout move
// (#231: a pull keeps the ignored build there) isn't found: say so instead of a bare skip.
const OLD_BUILD = path.join(ROOT, 'native-monitor', 'engine', 'build');
const notBuilt = (what) =>
  `SKIP  ${what} (pf-host isn't built at native/engine/build: npm run native:build${
    fs.existsSync(path.join(ROOT, 'native', 'engine')) && fs.existsSync(OLD_BUILD) ? `; the build in ${path.relative(ROOT, OLD_BUILD)} is the old place: delete it first` : ''
  })`;
// PF_PORT_OFFSET=<n> shifts every port (unset: a free offset, e2e-lib.js; the copies read it too: a test copy hosts on 7777 + n)
const [, PA, PB] = ports('e2e');

function launch(port, extraArgs = []) {
  require('../build/desktop').once(); // package.json's main is the bundle
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'pingfloyd-e2e-'));
  const proc = spawn(
    electron,
    [
      ROOT,
      `--remote-debugging-port=${port}`,
      `--user-data-dir=${dir}`,
      '--use-fake-ui-for-media-stream',
      '--use-fake-device-for-media-stream',
      '--mute-audio',
      '--disable-backgrounding-occluded-windows',
      ...extraArgs
    ],
    { stdio: 'ignore' }
  );
  proc.dir = dir;
  return proc;
}

// Deletes a temporary folder and never fails the run: Windows holds a profile a while after Electron's main process
// exits (its GPU and renderer children), and that EPERM once failed shards whose checks had all passed
function cleanup(dir) {
  try {
    fs.rmSync(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
  } catch (e) {
    console.log(`info  left ${dir} (${e.code ?? e.message})`);
  }
}
// Quit a launched copy and delete its temporary profile (wait for exit: Windows won't delete files in use).
async function stop(proc) {
  if (proc.exitCode === null && proc.signalCode === null)
    await new Promise((r) => {
      proc.once('exit', r);
      proc.kill();
    }); // a copy killed by a signal already exited
  cleanup(proc.dir);
}

async function page(port, tries = 60) {
  for (let i = 0; i < tries; i++) {
    try {
      const t = (await (await fetch(`http://127.0.0.1:${port}/json`)).json()).find((x) => x.type === 'page' && x.url.startsWith('file:') && !x.url.endsWith('overlay.html')); // not the mixer's window or the in-game overlay
      if (t?.webSocketDebuggerUrl) {
        // rewrite the host so this also works through a forwarded port (e.g. a Docker container)
        const c = await connect(t.webSocketDebuggerUrl.replace(/^ws:\/\/[^/]+/, `ws://127.0.0.1:${port}`), true);
        const run = c.evaluate;
        run.shot = async (file) => {
          // SHOTS=<folder> saves screenshots
          if (!process.env.SHOTS) return;
          fs.writeFileSync(path.join(process.env.SHOTS, file), Buffer.from((await c.send('Page.captureScreenshot', { format: 'png' })).result.data, 'base64'));
        };
        run.cdp = async (method, params = {}) => (await c.send(method, params)).result;
        run.key = async (key, code = key, keyCode = 0, modifiers = 0) => {
          // a real key press (Enter, Escape: untrusted events don't close dialogs); modifiers: CDP's (Shift 8)
          await c.send('Page.bringToFront');
          await c.send('Emulation.setFocusEmulationEnabled', { enabled: true }); // keys and focus without the OS focus
          for (const type of ['keyDown', 'keyUp']) {
            // keyDown with Enter's text: a button activates on it
            await c.send('Input.dispatchKeyEvent', { type, key, code, windowsVirtualKeyCode: keyCode, modifiers, ...(type === 'keyDown' && key === 'Enter' && { text: '\r' }) });
          }
        };
        return run;
      }
    } catch {} // not up yet
    await sleep(500);
  }
  throw new Error(`app on port ${port} did not start`);
}

const INBOUND = (kind) => `const out = []; for (const p of rtc.peers.values()) (await p.pc.getStats()).forEach((r) => {
  if (r.type === 'inbound-rtp' && r.kind === '${kind}') out.push({ mid: r.mid, bytes: r.bytesReceived, energy: r.totalAudioEnergy, w: r.frameWidth, h: r.frameHeight, fps: r.framesPerSecond,
    guitar: [...state.media.values()].some((m) => m.guitar && m.stream?.getAudioTracks()[0]?.id === r.trackIdentifier) }); // a friend's guitar track
}); return out;`;
const shot = (run, file) => run.shot(file);
const STATE = `return [...rtc.peers.values()].map((p) => p.pc.connectionState).join()`;
// the energy X has received on every audio track (the voice and the guitar's own); gainedOn(X)(ms): how much it grows in ms
const energyOf = async (X) => (await X(INBOUND('audio'))).reduce((s, a) => s + (a.energy ?? 0), 0);
const gainedOn =
  (X) =>
  async (ms = 1500) => {
    const e0 = await energyOf(X);
    await sleep(ms);
    return (await energyOf(X)) - e0;
  };
// after a sender goes quiet, what was already on its way (the PCM port, the encoder, the receiver's jitter buffer: long on a
// loaded Mac runner) still arrives: wait until a 500 ms window of read() (an energy) gains under 0.0001, at most ms; the ms waited
const settled = async (read, ms = 8000) => {
  const t = Date.now();
  for (let e = await read(); Date.now() - t < ms;) {
    await sleep(500);
    const n = await read();
    if (n - e < 0.0001) break;
    e = n;
  }
  return Date.now() - t;
};
// X's calls connected (polled, at most ms): the last STATE read
const connected = async (X, ms = 15000) => {
  let st;
  for (const t = Date.now(); (st = await X(STATE)) !== 'connected' && Date.now() - t < ms;) await sleep(100);
  return st;
};
// A rebuild keeps the devices it has open (getMic): ended, they are opened again, through a patched rtc.openInput
const REOPEN = 'rtc.mixParts.forEach((p) => p.stream?.getTracks().forEach((t) => t.stop()));';

// Voice inputs in music mode (X in voice, stereo on, mixer closed). X's interface is a stereo tone on In 1 only,
// silence on In 2: a Voice input picks its interface input, so a vocal mic on In 2 doesn't carry the guitar on In 1.
async function voiceChecks(X) {
  // the sent mix's left and right RMS (dB) as lr
  const LR = `await rtc.rebuilding; await wait(400); const sp = new ChannelSplitterNode(rtc.actx, { numberOfOutputs: 2 }); const ms = rtc.actx.createMediaStreamSource(rtc.mic); ms.connect(sp);
    const an = [0, 1].map((c) => { const a = new AnalyserNode(rtc.actx, { fftSize: 2048 }); sp.connect(a, c); return a; }); await wait(150);
    const lr = an.map((a) => { const b = new Float32Array(2048); a.getFloatTimeDomainData(b); let s = 0; for (const v of b) s += v * v; return +(10 * Math.log10(s / 2048 || 1e-12)).toFixed(1); }); ms.disconnect();`;
  const input1 = (label, value) => `{ const c = $('strips').querySelector('[aria-label="Input 1 ${label}"]'); c.value = ${JSON.stringify(value)}; c.dispatchEvent(new Event('change')); }`;
  const voice = await X(`const realOpen = rtc.openInput; const c = new AudioContext(); const o = new OscillatorNode(c, { frequency: 220 });
    const m = new ChannelMergerNode(c, { numberOfInputs: 2 }); o.connect(m, 0, 0); const d = new MediaStreamAudioDestinationNode(c, { channelCount: 2 });
    m.connect(d); o.start(); rtc.openInput = async () => new MediaStream([d.stream.getAudioTracks()[0].clone()]);
    $('mixer').showModal(); await fillDevices(); ${REOPEN} await rtc.restartMic(); renderMixer(); const r = { stereo: rtc.stereo, select: !!$('strips').querySelector('[aria-label="Input 1 channel"]') };
    ${input1('channel', '1')} { ${LR} r.in2 = lr; } ${input1('channel', '0')} { ${LR} r.in1 = lr; } ${input1('channel', 'both')} { ${LR} r.both = lr; }
    rtc.openInput = realOpen; ${REOPEN} await rtc.restartMic(); c.close(); return r`);
  check(
    'music mode: a Voice input picks In 1 (centred) or In 2 (silent here); both stays stereo',
    voice.stereo && voice.select && voice.in2[0] < -80 && voice.in2[1] < -80 && Math.abs(voice.in1[0] - voice.in1[1]) < 0.5 && voice.in1[0] > -10 && voice.both[1] < -80 && voice.both[0] > -10,
    JSON.stringify(voice)
  );
  // an unplugged mic beside a strip on the default mic doesn't become a second copy of it: its strip says so, keeps its id
  // and the rest of the mix builds (#579; a lone voice mic falls back to the default: test/rtc-queue.test.js); on another
  // port it's found by its saved name
  const missing = await X(`rtc.inputs.push({ id: 'unplugged-mic', label: 'USB headset', gain: 1, muted: false }); await rtc.restartMic(); const v = rtc.inputs[1];
    const r = { voice: [rtc.part(v).stream ? 'opened' : rtc.part(v).error, v.id, rtc.part(rtc.inputs[0]).stream?.getAudioTracks()[0].readyState] };
    const dev = (await navigator.mediaDevices.enumerateDevices()).find((d) => d.kind === 'audioinput' && !/^(default|communications)$/.test(d.deviceId));
    Object.assign(v, { id: 'moved-mic', label: dev.label }); await rtc.restartMic(); r.byName = v.id === dev.deviceId;
    rtc.inputs.pop(); await rtc.restartMic(); $('mixer').close(); return r`);
  check(
    "a missing mic beside a strip on the default mic: its strip says it isn't plugged in and keeps its id, the other plays on; found by its name on a new id",
    missing.voice.join() === "USB headset isn't plugged in.,unplugged-mic,live" && missing.byName,
    JSON.stringify(missing)
  );
}

// Keybinds (shortcuts.js, main.js) on X, in voice: a global hotkey's press through main's own handler (test copies register
// no OS keys; keys(…, fire) runs what a press runs), Ctrl/⌘ + K with real keys, push-to-talk in the page and the mixer's
// window, and a MIDI pedal through a fake MIDIAccess (learn, toggle, hold).
async function keyChecks(X) {
  const hot = await X(`const pf = window.pingFloyd, r = { start: await pf.keys() }; const m = state.muted, d = state.deafened;
    r.none = await pf.keys(undefined, 'mute').then(() => state.muted === m); // opt-in: nothing registered, a press does nothing
    r.on = await pf.keys({ mute: 'CommandOrControl+Shift+M', deafen: 'CommandOrControl+Shift+D' });
    await pf.keys(undefined, 'mute'); await wait(300); r.muted = state.muted !== m; await pf.keys(undefined, 'mute'); await wait(300); r.back = state.muted === m;
    await pf.keys(undefined, 'deafen'); await wait(300); r.deaf = state.deafened !== d; await pf.keys(undefined, 'deafen'); await wait(300); r.undeaf = state.deafened === d;
    r.set = await pf.keys({ mute: 'Alt+F13', deafen: null }); await pf.keys(undefined, 'deafen'); await wait(300); r.noDeafen = state.deafened === d;
    r.refused = await pf.keys({ mute: 'Shift+M', deafen: null }).then(() => 'taken', (e) => e.message);
    r.reset = await pf.keys({ mute: null, deafen: null }); return r`);
  check(
    "global hotkeys: none by default (opt-in); Ctrl/⌘ + Shift + M and D set and registered, a press (main's handler) toggles Mute and Deafen through the tray's path; rebinding and None work, Shift + M alone is refused",
    hot.start.keys.mute === null &&
      hot.start.keys.deafen === null &&
      hot.none &&
      hot.on.status.mute === '' &&
      hot.on.status.deafen === '' &&
      hot.muted &&
      hot.back &&
      hot.deaf &&
      hot.undeaf &&
      hot.set.keys.mute === 'Alt+F13' &&
      hot.set.keys.deafen === null &&
      hot.noDeafen &&
      /Ctrl, Alt or ⌘/.test(hot.refused) &&
      hot.reset.keys.mute === null,
    JSON.stringify(hot)
  );

  const view = await X(`return document.body.dataset.view`);
  await X.key('k', 'KeyK', 75, process.platform === 'darwin' ? 4 : 2);
  await sleep(300); // ⌘ : Ctrl
  const sw = await X(`const r = { open: $('switcher').open, focus: document.activeElement?.id }; $('switcher-input').value = 'rand'; $('switcher-input').dispatchEvent(new Event('input'));
    r.first = $('switcher-list').firstElementChild?.querySelector('strong').textContent; return r`);
  await X.key('Enter', 'Enter', 13);
  await sleep(400);
  Object.assign(
    sw,
    await X(`const r = { closed: !$('switcher').open, title: $('channel-title').textContent, view: document.body.dataset.view };
    $('channels').querySelector('.channel').click(); setView(${JSON.stringify(view)}); return r`)
  );
  check(
    'Ctrl/⌘ + K opens the quick switcher; "rand" + Enter shows #random',
    sw.open && sw.focus === 'switcher-input' && sw.first === 'random' && sw.closed && sw.title === '# random' && sw.view === 'chat',
    JSON.stringify(sw)
  );

  const ptt = await X(`const key = (d, type) => d.dispatchEvent(new KeyboardEvent(type, { key: 'F9', code: 'F9', bubbles: true }));
    const was = state.muted; localStorage.pttKey = 'F9'; if (!state.muted) $('mute-btn').click(); const r = {};
    key(document, 'keydown'); r.down = !state.muted; key(document, 'keyup'); r.up = state.muted;
    $('mixer-btn').click(); await until(() => mixWin && $('mixer').open);
    key(mixWin.document, 'keydown'); r.mixDown = !state.muted; key(mixWin.document, 'keyup'); r.mixUp = state.muted; $('mixer-btn').click(); r.toggled = !mixWin && !$('mixer').open;
    delete localStorage.pttKey; key(document, 'keydown'); r.off = state.muted; if (state.muted !== was) $('mute-btn').click(); return r`);
  check(
    "push-to-talk: muted, holding the key unmutes until it is let go, in the page and in the mixer's window; no key, nothing; the mixer button closes its open window",
    ptt.down && ptt.up && ptt.mixDown && ptt.mixUp && ptt.off && ptt.toggled,
    JSON.stringify(ptt)
  );

  const pedalR = await X(`const input = { name: 'Test pedal', onmidimessage: null }, fake = { inputs: new Map([['p1', input]]), onstatechange: null };
    const real = navigator.requestMIDIAccess, was = state.muted; midi = null; navigator.requestMIDIAccess = async () => fake;
    const send = (...data) => input.onmidimessage({ data: new Uint8Array(data) }); const r = {};
    openKeys(); await until(() => midi === fake); r.devices = [...$('midi-device').options].map((o) => o.value).join();
    $('midi-device').value = 'Test pedal'; $('midi-device').dispatchEvent(new Event('change')); r.listening = input.onmidimessage === gotMidi;
    document.querySelector('[data-k="midi-mute"]').click(); send(0xb0, 64, 127); send(0xb0, 64, 0); r.learned = JSON.parse(localStorage.midi).binds['Test pedal'].mute;
    send(0xb0, 64, 127); r.toggled = state.muted !== was; send(0xb0, 64, 0); r.upStays = state.muted !== was; send(0xb0, 64, 127); r.back = state.muted === was;
    document.querySelector('[data-k="midi-ptt"]').click(); send(0x90, 60, 100); send(0x80, 60, 0); r.ptt = JSON.parse(localStorage.midi).binds['Test pedal'].ptt;
    if (!state.muted) $('mute-btn').click(); send(0x90, 60, 100); r.held = !state.muted;
    document.dispatchEvent(new KeyboardEvent('keyup', { key: 'a', code: 'KeyA', bubbles: true })); r.keyupKeeps = !state.muted; send(0x80, 60, 0); r.released = state.muted;
    if (state.muted !== was) $('mute-btn').click(); $('keys-dialog').close(); navigator.requestMIDIAccess = real; midi = null; delete localStorage.midi; pedal = { binds: {} }; return r`);
  check(
    "MIDI pedal (a fake MIDIAccess): its device listed and opened; Learn takes CC 64 for Mute and a note for push-to-talk; the CC toggles Mute on press only, the note holds talk until note off (a key-up elsewhere doesn't end it)",
    pedalR.devices === ',Test pedal' &&
      pedalR.listening &&
      pedalR.learned === 'c0:64' &&
      pedalR.toggled &&
      pedalR.upStays &&
      pedalR.back &&
      pedalR.ptt === 'n0:60' &&
      pedalR.held &&
      pedalR.keyupKeeps &&
      pedalR.released,
    JSON.stringify(pedalR)
  );
}

// The native guitar engine (native-host.ts runs pf-host) on X, in voice: test copies (--mute-audio) get only pf-host's null
// device (internal clock, 4 test-tone inputs, 4 outputs, no audio I/O). Guitar is offered only with it; the strip streams
// it into the mix and to Y, picks its channels, its amp (or none) and effects (the built-in Reverb, first in the + list),
// plays a backing track (PF_TEST_TRACK: main's file dialog can't be clicked), saves its rack (in X's userData, dir),
// survives pf-host being killed, and closes the device when it goes. xPid: X's Electron.
async function nativeChecks(X, Y, xPid, dir) {
  const ok = await X('return rtc.nativeOk');
  if (!ok) return console.log(notBuilt('native guitar engine'));
  // the mixer lists the interfaces in pf-host; with only browser strips that pf-host quits at once (5 s), not 30 s later (#394)
  const quiet = await until(() => !pfRunning(xPid), 40000, 500); // an earlier group's pf-host has had its 30 s
  const listed = await X(`$('mixer').showModal(); await fillDevices(); return nativeState.devices?.length`);
  const up = pfRunning(xPid),
    t0 = Date.now(),
    quit = await until(() => !pfRunning(xPid), 15000, 250),
    secs = (Date.now() - t0) / 1000;
  check(
    'the mixer with only browser strips: pf-host lists the devices, then quits within 5 s (the mixer still open)',
    quiet && listed > 0 && up && quit, // 30 s before #394
    JSON.stringify({ quiet, listed, up, quit, secs })
  );
  const without = await X(`$('mixer').showModal(); await fillDevices(); rtc.nativeOk = false; renderMixer();
    const r = { tiles: [...$('strips').querySelectorAll('.strip.add')].map((b) => b.textContent).join('|'), low: !!$('mixer').querySelector('[aria-label="Input 1 low latency"]') };
    rtc.nativeOk = true; renderMixer(); r.withTiles = [...$('strips').querySelectorAll('.strip.add')].map((b) => b.textContent).join('|');
    r.withLow = $('mixer').querySelector('[aria-label="Input 1 low latency"]')?.getAttribute('aria-pressed');
    r.voiceFirst = [lowLatencyFirst('Microphone (Realtek(R) Audio)'), lowLatencyFirst('MacBook Pro Microphone'), lowLatencyFirst('Headset Microphone (Jabra)'), lowLatencyFirst('Analogue 1 + 2 (Focusrite USB Audio)'), lowLatencyFirst('Quad Cortex (1+2) (Quad Cortex)')].join(); return r`);
  check(
    "one kind of strip: Add input and Add app only; the Low latency switch shows only with the native engine (pf-host); an interface's input starts On, a mic you talk into Off",
    without.tiles === '+Add input|♪Add app' && !without.low && without.withTiles === '+Add input|♪Add app' && without.withLow === 'false' && without.voiceFirst === 'false,false,false,true,true',
    JSON.stringify(without)
  );
  // the ? beside it explains it in plain words, by keyboard: Enter opens it with the focus inside, Escape closes it back onto the ?
  await X.key('Shift', 'ShiftLeft', 16); // focus emulation on before focus()
  const reach = await X(`const b = document.querySelector('#mixer [aria-label="Input 1: what is Low latency?"]'); b.focus(); return document.activeElement === b`);
  await X.key('Enter', 'Enter', 13);
  await sleep(300);
  const help = await X(
    `const d = $('ll-help'); return { open: d.open, focus: d.contains(document.activeElement), text: d.textContent.replace(/\\s+/g, ' ').trim(), wide: d.getBoundingClientRect().width }`
  );
  if (help.open) await X.key('Escape', 'Escape', 27);
  else await X(`$('ll-help').close()`); // never Escape the mixer itself
  await sleep(300);
  const closed = await X(`return { open: $('ll-help').open, back: document.activeElement?.getAttribute('aria-label'), mixer: $('mixer').open }`);
  check(
    'Low latency: "What is Low latency?" opens a dialog by keyboard (On, Off, the tip), Escape closes it back on the button',
    reach &&
      help.open &&
      help.focus &&
      closed.mixer &&
      /On: you hear yourself almost instantly.*Off: best for talking.*Tip: use On for instruments/.test(help.text) &&
      help.wide <= 440 &&
      !closed.open &&
      closed.back === 'Input 1: what is Low latency?',
    JSON.stringify({ reach, help, closed })
  );
  const named = await X(`const q = (l) => $('mixer').querySelector(\`[aria-label="Input 1 \${l}"]\`), r = { placeholder: q('name').placeholder };
    q('name').value = ' Vocals '; q('name').dispatchEvent(new Event('input')); q('color').value = 'teal'; q('color').dispatchEvent(new Event('change'));
    Object.assign(r, { saved: JSON.parse(localStorage.inputs)[0], color: $('strips').querySelector('section[aria-label="Input 1"]').style.getPropertyValue('--strip-color'), row: $('strips').querySelector('.strip-pop .pop-title').textContent });
    q('name').value = ''; q('name').dispatchEvent(new Event('input')); q('color').value = ''; q('color').dispatchEvent(new Event('change'));
    r.cleared = JSON.parse(localStorage.inputs)[0]; return r`);
  check(
    "each strip has a name (its source's until typed) and a color, saved with the input",
    named.placeholder &&
      named.saved.name === 'Vocals' &&
      named.saved.color === 'teal' &&
      named.color === '#2dbdb6' &&
      named.row === 'Input 1: Vocals' &&
      !('name' in named.cleared) &&
      !('color' in named.cleared),
    JSON.stringify(named)
  );
  // what pf-host sends into the mix: its PCM worklet node, straight onto the bus (rtc.nat; guitar parts have no nodes)
  const METER = `await rtc.rebuilding; await wait(600); const a = new AnalyserNode(rtc.actx, { fftSize: 512 }), b = new Float32Array(512); let s = 0; rtc.nat.node.connect(a);
    for (let k = 0; k < 4; k++) { await wait(30); a.getFloatTimeDomainData(b); for (const v of b) s += v * v; } rtc.nat.node.disconnect(a); const rms = 20 * Math.log10(Math.sqrt(s / 2048) || 1e-9);`;
  const energy = () => energyOf(Y);
  const on = await X(`const q = (l) => $('mixer').querySelector(\`[aria-label="Input 1 \${l}"]\`);
    rtc.inputs[0].muted = true; renderMixer(); q('low latency').click(); await rtc.rebuilding;
    const r = { guitarMuted: rtc.inputs[0].muted, engine: !!q('engine'), second: !!$('strips').querySelector('[aria-label="Add guitar to the mix"]'), pressed: q('low latency').getAttribute('aria-pressed') };
    rtc.setInputMuted(0, true); renderMixer(); r.mutedLine = $('strips').querySelector('.muted-line')?.textContent; rtc.setInputMuted(0, false);
    const f = $('strips').querySelector('[aria-label="Input 1 level"]'); f.value = 18; f.dispatchEvent(new Event('input'));
    ${METER} renderMixer(); const part = rtc.part(rtc.inputs[0]);
    Object.assign(r, { rms, device: q('device')?.value, buffer: q('buffer')?.value, latency: $('strips').querySelector('.guitar-row .late')?.textContent, path: $('strips').querySelector('.guitar-row .path')?.textContent,
      open: !!q('open TONE3000'), get: !!$('strips').querySelector('a[href*="tone3000.com/plugin"]'), error: part?.error, native: part?.native,
      inApp: ['Load amp (.nam)', 'Load cab (.wav)', 'Browse TONE3000', 'amp drive', 'amp level', 'noise gate', 'switch to Native', 'interface'].filter((l) => q(l))
        .concat(['.tone-card', '.meter.in'].filter((c) => $('mixer').querySelector(c)), /≈|Too late/.test($('strips').textContent) ? ['in-app latency'] : []),
      hear: $('strips').querySelector('section[aria-label="Input 1"] .lamp.listen')?.title,
      asio: [asioFor('Analogue 1 + 2 (Focusrite USB Audio)', [{ name: 'ASIO Stadium' }, { name: 'Focusrite USB ASIO' }]), asioFor('Microphone (Logitech BRIO)', [{ name: 'ASIO Stadium' }, { name: 'Focusrite USB ASIO' }], ['Analogue 1 + 2 (Focusrite USB Audio)']),
        asioFor('Microphone (Logitech BRIO)', [{ name: 'ASIO Stadium' }, { name: 'Focusrite USB ASIO' }]),
        ...['Quad Cortex (1+2) (Quad Cortex)', 'Analogue 1 + 2 (Focusrite USB Audio)'].map((l) => asioFor(l, ['ASIO Stadium', 'Focusrite Thunderbolt ASIO', 'Focusrite USB ASIO', 'Voicemeeter Virtual ASIO', 'NeuralDSP Quad Cortex'].map((name) => ({ name }))))].map((d) => d.name).join('|') });
    const devices = nativeState.devices; nativeState.devices = []; renderMixer(); $('strips').querySelector('.guitar-row .ui-info')?.click(); r.noAsio = $('strips').querySelector('.guitar-row').textContent; nativeState.devices = devices; renderMixer();
    return r`);
  check(
    'native guitar: Low latency on runs the strip native at once (no engine choice), unmuted; no separate Add guitar; a muted one says so',
    on.guitarMuted === false && !on.engine && !on.second && on.pressed === 'true' && /^Muted: friends can't hear this input/.test(on.mutedLine),
    JSON.stringify(on)
  );
  check(
    'native guitar: the null device streams its tone through pf-host into the mix; latency readout and the engine it runs on; Open TONE3000 or the install link; Listen says where; none of the in-app amp controls',
    on.device === 'Null (test tone)' &&
      on.buffer === '64' &&
      on.rms > -40 &&
      !on.error &&
      /^\d+\.\d ms, (feels instant|playable|OK|laggy)$/.test(on.latency) && // the status line
      on.path === 'Null (test)' && // the status line's driver
      (on.open || on.get) &&
      /on your interface's outputs/.test(on.hear) &&
      !on.inApp.length,
    JSON.stringify(on)
  );
  check(
    "native guitar: no device listed says what's needed (Windows: no special driver, ASIO is best)",
    process.platform === 'win32'
      ? /Low latency needs an audio device: none is listed\..*ASIO driver is best/.test(on.noAsio)
      : /Low latency needs an audio device: none is listed\..*Audio MIDI Setup/.test(on.noAsio),
    on.noAsio
  );
  check(
    "native guitar: the ASIO driver matching the interface's Windows name (most brand words, USB breaks a tie), else one matching another input, else the first",
    on.asio === 'Focusrite USB ASIO|Focusrite USB ASIO|ASIO Stadium|NeuralDSP Quad Cortex|Focusrite USB ASIO',
    on.asio
  );
  // DAW / Music with the interface open in pf-host: a Low latency strip on its loopback pair (the null device's "Loopback 1" + "Loopback 2"), Hear off
  const loop = await X(`const d = $('add-dialog'); $('strips').querySelector('[aria-label="Add input to the mix"]').click();
    const b = d.querySelector('[data-preset="daw"]'), r = { uses: b?.querySelector('small')?.textContent }; b?.click();
    await until(() => $('daw-help').open, 10000);
    const x = rtc.inputs.at(-1), rack = rtc.part(x)?.native?.rack;
    Object.assign(r, { help: $('daw-help').open, type: x.type, listen: !!x.listen, names: rack ? rack.inputs.map((c) => rack.inputNames[c]).join('|') : null, hear: $('daw-hear').textContent });
    $('daw-help').close(); $('strips').querySelector(\`[aria-label="Remove input \${rtc.inputs.length}"]\`).click(); await wait(100); await rtc.rebuilding; r.left = rtc.inputs.length; return r`);
  check(
    'DAW / Music with the interface open in pf-host: a Low latency strip on its loopback pair, Hear off (the interface plays it), the help says why',
    loop.uses === "Uses Null (test tone)'s loopback" &&
      loop.help &&
      loop.type === 'guitar' &&
      !loop.listen &&
      loop.names === 'Loopback 1|Loopback 2' &&
      /^Hear is off: your interface already plays your DAW/.test(loop.hear) &&
      loop.left === 1,
    JSON.stringify(loop)
  );
  const e0 = await energy();
  await sleep(1500);
  const sent = (await energy()) - e0;
  check('native guitar: friends receive it', sent > 0.005, `energy +${sent.toFixed(4)}`);
  // the guitar's own track: pf-host's PCM on rtc.gbus, its own sender per peer (labelled 'guitar' first), added once:
  // rebuilds don't renegotiate. Y plays it apart from X's voice, with its own volume and mute, and Mute friends' instruments.
  const sending = await X(`const live = () => [...rtc.peers.values()].map((p) => p.guitarSender?.track?.readyState).join();
    await until(() => /^live(,live)*$/.test(live()), 5000);
    const senders = [...rtc.peers.values()].map((p) => p.guitarSender), send = rtc.sendSignal; let offers = 0;
    rtc.sendSignal = (to, d) => { if (d.description?.type === 'offer') offers++; return send(to, d); };
    await rtc.restartMic(); await rtc.restartMic(); await wait(1000); rtc.sendSignal = send;
    return { guitar: !!rtc.guitar, live: live(), offers, same: [...rtc.peers.values()].every((p, k) => p.guitarSender === senders[k] && p.guitarSender.track === rtc.guitar.getAudioTracks()[0]), ownBus: !!rtc.gbus && rtc.gbus !== rtc.bus }`);
  check(
    "guitar track: X sends pf-host's PCM on its own sender, live to every peer; two rebuilds keep it with no new offer (renegotiated once)",
    sending.guitar && /^live(,live)*$/.test(sending.live) && sending.offers === 0 && sending.same && sending.ownBus,
    JSON.stringify(sending)
  );
  const STREAMS = `const all = [...state.media.values()], g = all.filter((m) => m.guitar), x = g[0]?.peerId, v = all.filter((m) => m.peerId === x && !m.guitar && !m.camera && !m.tile);
    const e = {}; for (const p of rtc.peers.values()) (await p.pc.getStats()).forEach((r) => { if (r.type === 'inbound-rtp' && r.kind === 'audio') e[r.trackIdentifier] = r.totalAudioEnergy; });
    const en = (m) => e[m?.stream.getAudioTracks()[0]?.id] ?? 0, silent = (m) => m.el.muted || m.el.volume === 0;`;
  const heard = () =>
    Y(`await until(() => [...state.media.values()].some((m) => m.guitar), 5000); ${STREAMS}
    return { guitars: g.length, kind: rtc.remoteKinds.get(g[0]?.stream.id), el: g[0]?.el?.tagName, tile: !!g[0]?.tile || [...document.querySelectorAll('#stage video, #call-grid video')].some((el) => el.srcObject === g[0]?.stream),
      voices: v.length, guitar: en(g[0]), voice: en(v[0]) }`);
  const h0 = await heard();
  await sleep(1500);
  const h1 = await heard();
  const gotG = h1.guitar - h0.guitar,
    gotV = h1.voice - h0.voice;
  check(
    "guitar track: Y gets one guitar stream from X (labelled guitar, an <audio>, never a tile), X's voice a separate stream",
    h1.guitars === 1 && h1.kind === 'guitar' && h1.el === 'AUDIO' && !h1.tile && h1.voices === 1,
    JSON.stringify(h1)
  );
  check('guitar track: the guitar arrives on it, none in the voice stream', gotG > 0.005 && gotV < 0.005, `guitar +${gotG.toFixed(4)}, voice +${gotV.toFixed(4)}`);
  const mute = await Y(`${STREAMS} const el = g[0], vel = v[0], vol = vel.el.volume, b = $('mixer-guitars-off'), same = () => !vel.el.muted && vel.el.volume === vol, r = {};
    b.click(); r.off = [state.guitarsOff, b.getAttribute('aria-pressed'), silent(el), same(), localStorage.guitarsOff].join();
    b.click(); r.on = [state.guitarsOff, b.getAttribute('aria-pressed'), !silent(el), same()].join();
    openEars(x); const n = nameOf(x), q = (l) => $('ears-chans').querySelector(\`[aria-label="\${l}"]\`), t = q(\`Mute \${n}'s instrument\`), s = q(\`\${n}'s instrument volume\`); r.row = !!s;
    t.click(); r.pm = [person(n).guitarMuted, t.getAttribute('aria-label') === \`Mute \${n}'s instrument\` && t.getAttribute('aria-pressed') === 'true', silent(el), same()].join();
    t.click(); s.value = -8; s.dispatchEvent(new Event('input')); r.pv = [+el.el.volume.toFixed(3), same()].join(); // −8 dB
    s.value = 0; s.dispatchEvent(new Event('input')); r.pu = [person(n).guitarMuted, !silent(el), el.el.volume].join(); $('ears-pop').close();
    $('mixer-btn').click(); await new Promise((ok) => setTimeout(ok, 500)); $('mixer-tab-friends').click(); // My ears (the Friends view) in the mixer's own window: X's strip, both faders, the meters moving
    const list = $('ears-list'), mv = await until(() => list.querySelector(\`[aria-label="\${n}'s instrument volume"]\`), 10000); // drawn once the mixer is open and their guitar is in state.media: late on a loaded runner
    r.ears = [list.ownerDocument !== document, [...list.querySelectorAll('.ear-strip')].map((x) => x.getAttribute('aria-label')).join(), !!list.querySelector(\`[aria-label="\${n}'s voice volume"]\`), !!mv].join();
    for (let i = 0; i < 30 && !r.drawn; i++) { r.drawn = [...list.querySelectorAll('.ear-strip .meter b')].some((b) => b.style.transform); if (!r.drawn) await new Promise((ok) => setTimeout(ok, 100)); } // the mixer window's first frames can be late under load
    if (mv) { mv.value = -8; mv.dispatchEvent(new Event('input')); r.mixerVol = [+el.el.volume.toFixed(3), same()].join(); mv.value = 0; mv.dispatchEvent(new Event('input')); } // none: the check fails, not the run
    $('mixer-tab-inputs').click(); $('mixer').close(); return r`);
  check(
    "guitar track: Y's Mute friends' instruments (the mixer's Mute instr.) silences X's guitar at its output and leaves the voice; off again restores it",
    mute.off === 'true,true,true,true,on' && mute.on === 'false,false,true,true',
    JSON.stringify(mute)
  );
  check(
    "guitar track: the quick popover's Instrument fader and mute change only their guitar",
    mute.row && mute.pm === 'true,true,true,true' && mute.pv === '0.398,true' && mute.pu === 'false,true,1',
    JSON.stringify(mute)
  );
  check(
    "My ears in the mixer's own window: X's strip with Voice and Instrument, meters drawn, its Instrument fader only their guitar",
    /^true,[^,]+,true,true$/.test(mute.ears) && mute.drawn && mute.mixerVol === '0.398,true',
    JSON.stringify(mute)
  );
  const gOff = await X(`const b = $('strips').querySelector('[aria-label="Input 1 to call"]'); b.click(); await rtc.rebuilding; return { send: rtc.inputs[0].send }`);
  const gTail = await settled(async () => (await heard()).guitar);
  const q0 = await heard();
  await sleep(1500);
  const q1 = await heard();
  await X(`$('strips').querySelector('[aria-label="Input 1 to call"]').click(); await rtc.rebuilding; await wait(500);`);
  check(
    "guitar track: the guitar strip's Send off puts nothing on it (pf-host sends nothing)",
    gOff.send === false && q1.guitar - q0.guitar < 0.0005,
    `guitar +${(q1.guitar - q0.guitar).toFixed(4)} (after its tail: ${gTail} ms)`
  );
  await vocalChecks(X, heard);
  // pf-host's PCM goes main → MessagePort → worklet, not through the page's main thread: X's UI stalls leave no gap at Y
  // zeroed after the handler has drained any 'dry' queued before (the strip's start)
  // then 1.5 s idle (how often a loaded machine alone starves it: its ~10 ms of slack after a 10 ms chunk) and 1.5 s of stalls
  const idle = await X(`window.dry = 0; rtc.part(rtc.inputs[0]).node.port.onmessage = (e) => { if (e.data === 'dry') window.dry++; }; await wait(100); window.dry = 0;
    await wait(1500); const n = window.dry; window.dry = 0; return n`);
  const s0 = await energy();
  await X(`for (let k = 0; k < 5; k++) { const end = performance.now() + 200; while (performance.now() < end); await wait(100); }`); // 5 × 200 ms busy
  const stalled = (await energy()) - s0,
    dry = await X('return window.dry');
  // A path through the page's thread runs dry once per stall (200 ms ≫ its 20 ms buffer: 5+, energy ~⅓), as a test harness
  // that forwards the chunks there showed; the port into the worklet showed as many dries with and without stalls (0–2 per
  // 1.5 s on a loaded machine). So fewer dries than stalls, with the energy held, passes.
  check(
    "native guitar: 200 ms stalls of the page's main thread leave no gap for friends (fewer worklet dries than stalls; energy at Y holds)",
    dry < 5 && stalled > sent * 0.8,
    `dry ${dry} in the stalls, ${idle} in 1.5 s idle; energy +${stalled.toFixed(4)} in ≥1.5 s of stalls vs +${sent.toFixed(4)} in 1.5 s`
  );
  const LISTEN = `$('strips').querySelector('section[aria-label="Input 1"] .lamp.listen')`;
  const hear = await X(`${LISTEN}.click(); await wait(200); const r = { listen: rtc.inputs[0].listen, pressed: ${LISTEN}.getAttribute('aria-pressed') };
    ${LISTEN}.click(); return r`);
  check("native guitar: the strip's Listen toggles Hear yourself (monitoring on the interface)", hear.listen === true && hear.pressed === 'true', JSON.stringify(hear));
  const rack = await X(`const q = (l) => $('mixer').querySelector(\`[aria-label="\${l}"]\`); const part = rtc.part(rtc.inputs[0]);
    const set = async (l, v, done) => { q(l).value = v; q(l).dispatchEvent(new Event('change')); await until(done, 10000); };
    const r = { strip: [...$('strips').querySelectorAll('.rack .ins-label')].map((b) => b.textContent).join(), empty: $('fx-dialog').querySelector('.fx-intro')?.textContent,
      ins: [...q('Input 1 input channels').options].map((o) => o.value).join('|'), outs: [...q('Input 1 monitor outputs').options].map((o) => o.value).join('|') };
    await set('Input 1 input channels', '2,3', () => part.native.rack.inputs.join() === '2,3');
    await set('Input 1 monitor outputs', '2,3', () => part.native.rack.outputs.join() === '2,3');
    r.route = [part.native.rack.inputs, part.native.rack.outputs].join('/');
    await set('Input 1 input channels', '0', () => part.native.rack.inputs.join() === '0');
    await set('Input 1 monitor outputs', '0,1', () => part.native.rack.outputs.join() === '0,1');
    await set('Input 1 amp', 'off', () => part.native.rack.ampOn === false);
    r.none = { on: part.native.rack.ampOn, open: !!q('Input 1 open TONE3000'), install: !!$('strips').querySelector('a[href*="tone3000.com/plugin"]'), powered: !!$('strips').querySelector('.amp-slot')?.textContent.includes('Powered by') };
    // Record a dry copy: off at first; on with amp None warns that a dry copy can't undo a modeler; an amp clears it (left on)
    const warn = () => [...$('strips').querySelectorAll('.rack .dry-same')].map((p) => p.textContent).join();
    r.dry = { off: [q('Input 1 record a dry copy')?.checked, part.native.rack.dry, warn()].join() };
    q('Input 1 record a dry copy').click(); await until(() => part.native.rack.dry === true && warn(), 10000); r.dry.none = warn();
    await set('Input 1 amp', 'on', () => part.native.rack.ampOn === true);
    r.dry.amp = [q('Input 1 record a dry copy').checked, warn()].join();
    // the strip face's DRY chip (#639) shows it and turns it off and on again
    const chip = () => q('Input 1 dry copy')?.getAttribute('aria-pressed');
    r.dry.chip = [chip()]; q('Input 1 dry copy').click(); await until(() => part.native.rack.dry === false && chip() === 'false', 10000);
    q('Input 1 dry copy').click(); await until(() => part.native.rack.dry === true && chip() === 'true', 10000); r.dry.chip = r.dry.chip.concat(q('Input 1 record a dry copy').checked).join();
    q('Add an effect after the amp').click(); r.dialog = $('fx-dialog').open;
    await until(() => fx.list || $('fx-error').textContent, 10000); await until(() => fx.list || $('fx-error').textContent, 10000);
    r.groups = [...$('fx-list').querySelectorAll('h3')].map((h) => h.textContent).join(); r.count = fx.list?.length ?? $('fx-error').textContent;
    r.free = [...$('fx-list').querySelectorAll('.free-fx a')].map((a) => new URL(a.href).host).join(); // Get free effects: at the bottom of the effect picker
    r.builtins = fx.list?.filter((p) => p.category === 'Built-in').map((p) => p.name + '/' + p.vendor).join();
    if (!fx.list?.length) { $('fx-dialog').close(); return r; }
    const name = r.name = fx.list[0].name;
    $('fx-search').value = 'zzz-none'; $('fx-search').dispatchEvent(new Event('input')); r.nothing = $('fx-list').textContent;
    $('fx-search').value = name.toLowerCase(); $('fx-search').dispatchEvent(new Event('input'));
    $('fx-list').querySelector(\`[aria-label="Add \${name}"]\`).click(); r.closed = !$('fx-dialog').open;
    await until(() => part.native.rack.post.length, 10000);
    r.post = part.native.rack.post.map((x) => x.name).join(); 
    r.chip = [...$('strips').querySelectorAll('.slot button')].map((b) => b.getAttribute('aria-label') + (b.disabled ? ' (off)' : '')).join('|');
    r.slot = $('strips').querySelector('[aria-label^="Input 1 rack"]').getAttribute('aria-label'); $('strips').querySelector('[aria-label^="Input 1 rack"]').click(); await wait(100); // the chain is in the strip's settings
    q(\`\${name} on\`).click(); await until(() => part.native.rack.post[0]?.bypass, 10000);
    r.bypass = [part.native.rack.post[0]?.bypass, !!$('strips').querySelector('.slot.off'), q(\`\${name} on\`).getAttribute('aria-pressed')].join();
    q(\`\${name} options\`).click(); await wait(100); r.menu =[!!document.querySelector('.slot-pop:popover-open'), document.activeElement?.getAttribute('aria-label')].join();
    q(\`Move \${name} up\`).click(); await until(() => part.native.rack.pre.length, 10000);
    r.moved = [part.native.rack.pre.length, part.native.rack.post.length].join();
    const dragTo = async (label, done) => { const dt = new DataTransfer(), to = q(label); $('strips').querySelector('.slot').dispatchEvent(new DragEvent('dragstart', { dataTransfer: dt, bubbles: true }));
      for (const t of ['dragover', 'drop']) to.dispatchEvent(new DragEvent(t, { dataTransfer: dt, bubbles: true, cancelable: true })); await until(done, 10000); };
    await dragTo('Add an effect after the amp', () => part.native.rack.post.length); r.dragged = [part.native.rack.pre.length, part.native.rack.post.length].join();
    await dragTo('Add an effect before the amp', () => part.native.rack.pre.length); r.dragged += '/' + [part.native.rack.pre.length, part.native.rack.post.length].join();
    // the Rack slot opened it: closed, so the next render doesn't take focus into it. Once its toggle has run (.open): a render
    // re-shows it on a new node whose toggle comes a task later, and would set popOpen again after this
    await until(() => $('strips').querySelector('.strip-pop.open')); popOpen = null; $('strips').querySelector('.strip-pop.open')?.hidePopover();
    return r`);
  check(
    "native rack: IN → AMP → OUT, the effect picker's intro and its free effects list, input channels (one or a stereo pair) and the monitor pair by the driver's names",
    rack.strip === 'IN,AMP,OUT' &&
      rack.empty === "The built-in reverb, delay, EQ and compressor, or any VST3 you've installed." &&
      rack.free === 'github.com,github.com,www.airwindows.com,surge-synth-team.org,tal-software.com,valhalladsp.com,kilohearts.com' &&
      rack.ins === '0|1|2|3|0,1|2,3' &&
      rack.outs === '0,1|2,3' &&
      rack.route === '2,3/2,3',
    JSON.stringify(rack)
  );
  check("native rack: amp None (hardware amp) leaves out TONE3000's steps", rack.none.on === false && !rack.none.open && !rack.none.install && !rack.none.powered, JSON.stringify(rack.none));
  check(
    'native rack: Record a dry copy is off at first; on with amp None it warns (a modeler stays as it sounds), not with the amp',
    rack.dry.off === 'false,false,' && /^No amp in this rack: .*a dry copy can't change it later/.test(rack.dry.none) && rack.dry.amp === 'true,' && rack.dry.chip === 'true,true',
    JSON.stringify(rack.dry)
  );
  check(
    'native rack: + opens the effects list (scanned in its own process), grouped by category, the Built-in group first (Reverb, Delay, EQ, Compressor: no VST3 needed)',
    rack.dialog && rack.groups.split(',')[0] === 'Built-in' && rack.builtins === 'Reverb/Ping Floyd,Delay/Ping Floyd,EQ/Ping Floyd,Compressor/Ping Floyd' && rack.name === 'Reverb',
    JSON.stringify(rack)
  );
  if (rack.name) {
    check(
      "native rack: search, add after the amp, insert slot by keyboard (its LED, its name opens it, its menu: replace, up, to PRE, remove: a move it can't make isn't offered), bypass, move across the amp by menu and by dragging; the strip's Rack slot counts it and opens the chain",
      /No effect matches/.test(rack.nothing) &&
        rack.closed &&
        rack.post === rack.name &&
        rack.slot === 'Input 1 rack: TONE3000, 1 effect' &&
        rack.chip === `${rack.name} on|Insert 1: ${rack.name}, on|${rack.name} options|Replace ${rack.name}|Move ${rack.name} up|Move ${rack.name} to PRE|Remove ${rack.name}` &&
        rack.bypass === 'true,true,false' &&
        rack.menu === `true,Replace ${rack.name}` &&
        rack.moved === '1,0' &&
        rack.dragged === '0,1/1,0',
      JSON.stringify(rack)
    );
  } else console.log('SKIP  native rack effects (no effects list)');
  const track = await X(`const q = (l) => $('mixer').querySelector(\`[aria-label="\${l}"]\`); const part = rtc.part(rtc.inputs[0]);
    const set = async (l, v, done) => { q(l).value = v; q(l).dispatchEvent(new Event('change')); await until(done, 10000); };
    const r = { hearSelect: !!q('Input 1 hear mix') }; // the HEAR select is gone: Hear off is the old "track only"
    await set('Input 1 amp', 'off', () => part.native.rack.ampOn === false);
    await set('Input 1 amp', 'on', () => part.native.rack.ampOn === true);
    r.empty = $('strips').querySelector('.strip-track')?.textContent; r.emptyFor = q('Song plays for')?.value;
    q('Load a backing track').click(); await until(() => nativeState.track?.loaded && q('Backing track play'), 10000);
    r.row = ['Backing track play', 'Backing track position', 'Backing track loop', 'Backing track volume', 'Remove the backing track', 'Change the backing track'].filter((l) => q(l)).length;
    r.name = $('strips').querySelector('.track-name')?.textContent; r.listenHint = $('strips').textContent.includes('Turn on Hear to hear yourself too (the track plays either way).'); // includes, not a regex: this template literal drops a regex's backslashes
    q('Backing track play').focus(); q('Backing track play').click(); await until(() => nativeState.track.playing && nativeState.track.pos > 0.5, 10000);
    await until(() => nativeState.bus?.monitor.peak > -60, 10000); r.monitorHearOff = [!!rtc.inputs[0].listen, nativeState.bus?.monitor.peak > -60].join(); // pf-host's monitor plays the track with Hear off
    r.playing = [q('Backing track play').getAttribute('aria-pressed'), document.activeElement?.getAttribute('aria-label')].join();
    r.time = $('strips').querySelector('.track-time')?.textContent;
    q('Backing track loop').click(); await until(() => nativeState.track.loop, 10000); r.loop = q('Backing track loop').getAttribute('aria-pressed');
    const seek = q('Backing track position'); seek.value = 3; seek.dispatchEvent(new Event('change')); await until(() => nativeState.track.pos >= 3 || nativeState.track.pos < 1, 10000); r.seeked = nativeState.track.pos >= 3 || nativeState.track.pos < 1;
    const vol = q('Backing track volume'); vol.value = -6; vol.dispatchEvent(new Event('input')); await until(() => Math.abs(nativeState.track.volume - 0.5) < 0.01, 10000); r.volume = +nativeState.track.volume.toFixed(2); // −6 dB
    q('Backing track play').click(); await until(() => !nativeState.track.playing, 10000);
    // the Song's Plays for: Into the call turns pf-host's track Send on (the "In sync" readout shows), Just me off; never saved
    const pick = q('Song plays for');
    r.options = [...pick.options].map((o) => o.value + (o.disabled ? '-' : '')).join();
    await set('Song plays for', 'call', () => rtc.trackSend === true && $('strips').querySelector('.track-sync')?.textContent);
    r.sync = $('strips').querySelector('.track-sync').textContent;
    await set('Song plays for', 'me', () => rtc.trackSend === false && !$('strips').querySelector('.track-sync'));
    r.saved = 'trackSend' in localStorage || Object.keys(localStorage).some((k) => /plays/i.test(k));
    rtc.inputs.push({ app: 'notepad', gain: 1 }); renderMixer(); r.appHint = $('strips').textContent.includes('Jamming to a track? Load it as a Backing track in the Song strip; Into the call keeps it in sync for friends.'); rtc.inputs.pop(); renderMixer();
    return r`);
  check(
    'backing track: no HEAR select; the track plays on your monitor with Hear off; the empty row',
    !track.hearSelect && track.monitorHearOff === 'false,true' && track.empty === '+ Backing track' && track.emptyFor === 'me',
    JSON.stringify(track)
  );
  check(
    'Song strip: Plays for Just me by default; Into the call (a Low latency input is on) sends the track, Just me stops it; nothing saved',
    track.options === 'me,call,all' && !track.saved,
    JSON.stringify(track)
  );
  check(
    'backing track: loaded by main (never a path from the page), play/pause, position, loop, volume, remove; Into the call shows "In sync (+N ms)"; the Hear yourself hint; the App strip hint',
    track.row === 6 &&
      track.name === path.basename(process.env.PF_TEST_TRACK) &&
      track.listenHint &&
      track.playing === 'true,Backing track play' &&
      /^In sync \(\+2\.7 ms\)$/.test(track.sync) &&
      /^0:0\d \/ 0:06$/.test(track.time) &&
      track.loop === 'true' &&
      track.seeked &&
      track.volume === 0.5 &&
      track.appHint,
    JSON.stringify(track)
  );
  const key = await X('return rtc.inputs[0].key');
  if (on.open) {
    const file = path.join(dir, 'racks', `${key}.json`);
    for (let k = 0; k < 80 && !fs.existsSync(file); k++) await sleep(100);
    const saved = fs.existsSync(file) && JSON.parse(fs.readFileSync(file, 'utf8'));
    check('native guitar: the plug-in state is saved for the strip (userData/racks)', typeof saved?.amp === 'string' && saved.amp.length > 10, file);
  }
  // pf-host dies: native-host.ts restarts it with the same device, and the mix plays again (the call never dropped)
  killPf(xPid);
  const back = await X(`await wait(2500); ${METER} const rack = rtc.part(rtc.inputs[0]).native.rack;
    return { rms, peers: [...rtc.peers.values()].map((p) => p.pc.connectionState).join(), note: $('strips').querySelector('.guitar-row .strip-error')?.textContent ?? '',
      pre: rack.pre.map((x) => \`\${x.name}:\${x.bypass}\`).join(), dry: rack.dry, chip: !!$('strips').querySelector('.slot'), track: [nativeState.track?.loaded, nativeState.track?.loop, +nativeState.track?.volume?.toFixed(2)].join() }`);
  check('backing track: back after the restart, paused, with its loop and volume', back.track === 'true,true,0.5', back.track);
  const gone = await X(`$('mixer').querySelector('[aria-label="Remove the backing track"]').click(); await until(() => !nativeState.track?.loaded, 3000);
    return { loaded: nativeState.track?.loaded, load: !!$('mixer').querySelector('[aria-label="Load a backing track"]') }`);
  check('backing track: Remove', gone.loaded === false && gone.load, JSON.stringify(gone));
  check('native guitar: pf-host killed, restarted with its device, the tone plays again, the call stays up', back.rms > -40 && back.peers === 'connected', JSON.stringify(back));
  const savedDry = JSON.parse(fs.readFileSync(path.join(dir, 'racks', `${key}.json`), 'utf8')).dry;
  check('native rack: Record a dry copy is saved with the strip (userData/racks) and on after the restart', back.dry === true && savedDry === true, JSON.stringify({ back: back.dry, savedDry }));
  if (rack.name) {
    const saved = JSON.parse(fs.readFileSync(path.join(dir, 'racks', `${key}.json`), 'utf8'));
    check(
      'native rack: the effect (the built-in Reverb) comes back after the restart (bypassed, before the amp) and is saved for the strip',
      back.pre === `${rack.name}:true` && back.chip && saved.pre?.length === 1 && saved.pre[0].bypass === true && saved.pre[0].uid === 'builtin:reverb' && !('slot' in saved.pre[0]),
      JSON.stringify({ back, saved: saved.pre })
    );
    // a scene with this Low latency strip (scenes.js): its rack (the effect, bypassed, with its state, and the amp's) copied
    // into userData/presets/<id>.json; the effect removed, then the scene loaded: a new strip key whose rack has the
    // effect back from that copy, the old key's rack file gone; the load asks first (a Low latency strip: its plug-in
    // tweaks can't be compared); main refuses a bad id, a bad strip key and a map onto a live strip (written, not run in
    // the session that made it)
    const scene = await X(`localStorage.scenes = '[]'; const key0 = rtc.inputs[0].key;
      $('scenes-open').click(); $('scene-name').value = 'Rig'; $('scene-save').click(); await until(() => /Saved/.test($('scenes-status').textContent), 10000);
      const id = savedScenes()[0]?.id; $('scenes-dialog').close();
      await rackDo(rtc.inputs[0], 'remove', { slot: rtc.part(rtc.inputs[0]).native.rack.pre[0]?.slot }); renderMixer();
      const removed = rtc.part(rtc.inputs[0]).native.rack.pre.length;
      const refuse = (args) => window.pingFloyd.native.call('preset', args).then(() => 'taken', (e) => 'refused');
      const refused = [await refuse({ do: 'save', id: '../x', keys: [key0] }), await refuse({ do: 'load', id, map: [[key0, '../b']] }), await refuse({ do: 'load', id, map: [[key0, key0]] })].join();
      $('scenes-open').click(); $('scene-list').querySelector('button.preset').click(); await wait(200);
      const asked = $('confirm-dialog').open && $('confirm-text').textContent; if (asked) $('confirm-yes').click();
      await until(() => /Loaded/.test($('scenes-status').textContent), 10000); await rtc.rebuilding; await until(() => rtc.part(rtc.inputs[0])?.native?.rack?.pre.length, 10000);
      const r = { id, key0, key: rtc.inputs[0].key, removed, refused, asked, pre: rtc.part(rtc.inputs[0])?.native?.rack?.pre.map((x) => \`\${x.name}:\${x.bypass}\`).join(), status: $('scenes-status').textContent };
      $('scenes-dialog').close(); localStorage.scenes = '[]'; return r`);
    const blob = (() => {
      try {
        return JSON.parse(fs.readFileSync(path.join(dir, 'presets', `${scene.id}.json`), 'utf8')).racks[scene.key0];
      } catch {
        return null;
      }
    })();
    check(
      "scene: a Low latency strip's rack and plug-in states saved in userData/presets, and loaded back onto a new strip key (the effect, bypassed, again), asked first; main refuses a bad id, key or a live strip",
      scene.refused === 'refused,refused,refused' &&
        /effects/.test(scene.asked) &&
        blob?.pre?.[0]?.uid === saved.pre[0].uid &&
        typeof blob.pre[0].state === 'string' &&
        typeof blob.amp === 'string' &&
        scene.removed === 0 &&
        scene.key &&
        scene.key !== scene.key0 &&
        scene.pre === `${rack.name}:true` &&
        fs.existsSync(path.join(dir, 'racks', `${scene.key}.json`)) &&
        !fs.existsSync(path.join(dir, 'racks', `${scene.key0}.json`)),
      JSON.stringify({ scene, blob: !!blob })
    );
  }
  await multiChecks(X, Y, xPid);
  const off = await X(`const q = (l) => $('strips').querySelector(\`[aria-label="Input 1 \${l}"]\`);
    const f = $('strips').querySelector('[aria-label="Input 1 level"]'); f.value = 0; f.dispatchEvent(new Event('input'));
    $('strips').querySelector('[aria-label="Input 1 low latency"]').click(); await rtc.rebuilding; await wait(300);
    const r = { users: rtc.nativeUsers, stats: await window.pingFloyd.native.call('stats') };
    r.guitar = [...rtc.peers.values()].map((p) => [!!p.guitarSender, p.guitarSender?.track?.enabled, p.guitarSender?.getParameters().encodings[0]?.active].join()); $('mixer').close(); return r`);
  check('native guitar: Voice again closes the device', off.users === 0 && off.stats.open === false, JSON.stringify({ users: off.users, open: off.stats.open }));
  check(
    'native guitar: with no Low latency strip left the guitar track stays (no renegotiation) but sends nothing (disabled, its encoding inactive)',
    off.guitar.length > 0 && off.guitar.every((g) => g === 'true,false,false'),
    JSON.stringify(off.guitar)
  );
}

// Several guitar strips on X's one interface (the null device: In 1-2 test tones of 110 and 220 Hz, In 3-4 outputs 1-2
// coming back): two strips on In 1 and In 2 both reach Y, each strip's Send gates it out of the call, the meters come from
// pf-host's levels; a third strip on the loopback (Send on, the others off) carries exactly what the monitor plays, so
// Listen on one strip is heard and Listen off is silence. Ends with X back on one guitar strip, Send on.
// A Vocal strip (idea and pf-host code from the haxnz-commits fork's vocal-strip) beside X's guitar: Add input's Vocal is
// Low latency with amp None, on the voice bus; its device picked as "Other input: Null aux (test tones)" opens pf-host's
// null aux device (its own clock, 0.05% fast) beside the interface. Y hears it on X's voice stream, not the guitar's (so
// with the guitar's Send off the guitar track is quiet and the voice still sings); an amp moves it to the guitar track;
// removing it closes the aux device. Ends with X on its one guitar strip, Send on.
async function vocalChecks(X, heard) {
  const PRE = `
    const q = (l) => $('mixer').querySelector(\`[aria-label="\${l}"]\`);
    const set = async (l, v, done) => { q(l).value = v; q(l).dispatchEvent(new Event('change')); await until(done, 10000); };`;
  const h0 = await heard();
  const v = await X(`${PRE} q('Add input to the mix').click(); $('add-dialog').querySelector('[data-preset="vocal"]').click(); await rtc.rebuilding;
    const input = rtc.inputs[1], rack = () => rtc.part(input)?.native?.rack;
    await until(() => rack(), 10000); const r = { type: input.type, vocal: input.vocal, amp: rack()?.ampOn, voice: rack()?.voice, saved: JSON.parse(localStorage.inputs)[1]?.vocal };
    r.options = [...q('Input 2 device').options].map((o) => o.text).join('|');
    await set('Input 2 device', 'Null aux (test tones)', () => rack()?.aux === 'Null aux (test tones)'); await rtc.rebuilding;
    Object.assign(r, { aux: rack()?.aux, names: rack()?.inputNames.join('|'), ins: rack()?.inputs.join(), error: rtc.part(input)?.error ?? '' });
    rtc.setGain(1, fromDb(18)); renderMixer(); await wait(1500); // the null aux's tones are quiet (−26 dBFS)
    for (let k = 0; k < 75; k++, await wait(200)) { r.stats = (await window.pingFloyd.native.call('stats')).aux; if (Math.abs(r.stats?.steer - 1.0005) < 3e-4) break; } // the steer's slow part settling (not one ratio reading: its fast part swings with the fill)
    return r`);
  check(
    "vocal strip: Add input's Vocal is Low latency with amp None, saved as a vocal, on the voice bus; its device list offers Other inputs beside the interface",
    v.type === 'guitar' && v.vocal === true && v.saved === true && v.amp === false && v.voice === true && v.options.includes('Other input: Null aux (test tones)'),
    JSON.stringify(v)
  );
  check(
    "vocal strip: an Other input opens pf-host's aux device beside the interface (its own channels from 0), drift-corrected with (almost) no underruns",
    v.aux === 'Null aux (test tones)' && v.names === '330 Hz|440 Hz + Out 1' && v.ins === '0' && !v.error && v.stats?.underruns <= 2 && Math.abs(v.stats?.steer - 1.0005) < 3e-4,
    JSON.stringify(v)
  );
  const h1 = await heard();
  const SEND1 = `$('strips').querySelector('[aria-label="Input 1 to call"]').click(); await rtc.rebuilding; await wait(500);`;
  await X(SEND1);
  const tail = await settled(async () => (await heard()).guitar);
  const h2 = await heard();
  await sleep(1500);
  const h3 = await heard();
  await X(SEND1);
  const got = { voice: h1.voice - h0.voice, offGuitar: h3.guitar - h2.guitar, offVoice: h3.voice - h2.voice, voices: h3.voices, guitars: h3.guitars, tail };
  check(
    "vocal strip: Y hears it on X's voice stream; with the guitar's Send off the guitar track is quiet and the voice still carries the vocal",
    got.voice > 0.001 && got.offGuitar < 0.0005 && got.offVoice > 0.001 && got.voices === 1 && got.guitars === 1,
    JSON.stringify(got)
  );
  const amp = await X(`${PRE} const rack = () => rtc.part(rtc.inputs[1])?.native?.rack;
    const hint = () => /On your voice track, not the guitar track/.test(q('Input 2 settings')?.textContent ?? ''); // the strip's popover (rebuilt on render)
    await set('Input 2 amp', 'on', () => rack()?.voice === false && !hint()); const r = { on: rack()?.voice, hint: hint() };
    await set('Input 2 amp', 'off', () => rack()?.voice === true && hint()); r.off = rack()?.voice; r.hintOff = hint(); return r`);
  check('vocal strip: an amp moves it to the guitar track and None back (its popover says which)', amp.on === false && !amp.hint && amp.off === true && amp.hintOff, JSON.stringify(amp));
  const gone = await X(`${PRE} q('Remove input 2').click(); await rtc.rebuilding; await until(() => rtc.inputs.length === 1, 10000);
    return { stats: (await window.pingFloyd.native.call('stats')).aux, natives: rtc.mixParts.filter((p) => p.native).length }`);
  check('vocal strip: removing it closes the aux device; the guitar stays', gone.stats === null && gone.natives === 1, JSON.stringify(gone));
}

// whether X's Electron has a pf-host child
function pfRunning(xPid) {
  const { execFileSync } = require('child_process');
  if (process.platform === 'win32')
    return !!execFileSync('powershell.exe', [
      '-NoProfile',
      '-Command',
      `Get-CimInstance Win32_Process -Filter "Name='pf-host.exe' AND ParentProcessId=${xPid}" | Select-Object -ExpandProperty ProcessId`
    ])
      .toString()
      .trim();
  try {
    return !!execFileSync('pgrep', ['-P', String(xPid), '-x', 'pf-host'])
      .toString()
      .trim();
  } catch {
    return false; // pgrep exits 1 when none matches
  }
}
// X's pf-host, killed (native-host.ts restarts it)
function killPf(xPid) {
  if (process.platform === 'win32')
    require('child_process').execFileSync('powershell.exe', [
      '-NoProfile',
      '-Command',
      `Get-CimInstance Win32_Process -Filter "Name='pf-host.exe' AND ParentProcessId=${xPid}" | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }`
    ]);
  else require('child_process').execFileSync('pkill', ['-KILL', '-P', String(xPid), '-x', 'pf-host']);
}
async function multiChecks(X, Y, xPid) {
  const mac = await X(`const err = await window.pingFloyd.native.call('open', { type: 'null', device: 'Null (test tone)', output: 'Nope' }).then(() => '', (e) => e.message);
    const outs = ['MacBook Pro Speakers', 'External Headphones', 'BlackHole 2ch'];
    return { err, users: rtc.nativeUsers, speakers: outputMatch('Default - MacBook Pro Speakers (Built-in)', outs), phones: outputMatch('Default - External Headphones (Built-in)', outs), none: outputMatch('', outs) }`);
  check(
    "an input-only device (a Mac mic) plays back on another: main checks the output against the engine's list; the default is the system output",
    /No output device Nope/.test(mac.err) && mac.speakers === 'MacBook Pro Speakers' && mac.phones === 'External Headphones' && mac.none === 'MacBook Pro Speakers',
    JSON.stringify(mac)
  );
  const energy = () => energyOf(Y),
    gained = gainedOn(Y);
  const PRE = `
    const q = (l) => $('mixer').querySelector(\`[aria-label="\${l}"]\`);
    const set = async (l, v, done) => { q(l).value = v; q(l).dispatchEvent(new Event('change')); await until(done, 10000); };`;
  // Send per strip, as the lamps set it: [strip 1, strip 2, ...]
  const sends = (on) =>
    X(`${PRE} for (const [k, v] of ${JSON.stringify(on)}.entries()) { const b = q(\`Input \${k + 1} to call\`);
    if ((b.getAttribute('aria-pressed') === 'true') !== v) { b.click(); await rtc.rebuilding; } } await wait(400);`);
  // no unused mic left but the interface: Add input is another Low latency input of it, on the next free input (In 2)
  const two = await X(`${PRE} const devices = state.devices; state.devices = devices.filter((d) => d.kind !== 'audioinput' || d.deviceId === 'default'); renderMixer();
    q('Add input to the mix').click(); $('add-dialog').querySelector('[autofocus]').click(); state.devices = devices; const added = { type: rtc.inputs[1].type, channel: rtc.inputs[1].channel };
    await until(() => rtc.part(rtc.inputs[1])?.native?.rack, 10000); await rtc.rebuilding;
    const [a, b] = rtc.inputs;
    await set('Input 1 input channels', '0', () => rtc.part(a).native.rack.inputs.join() === '0');
    await set('Input 2 input channels', '1', () => rtc.part(b).native.rack.inputs.join() === '1');
    for (const k of [0, 1]) rtc.setGain(k, fromDb(18)); await until(() => nativeState.stats?.strips?.length === 2, 10000);
    // levels are each strip's peak since pf-host's last read (20/s): read once both strips have sound, not at a fixed time
    // (a loaded runner read -100 on both 300 ms on, then -8 a moment later)
    await until(() => [a, b].every((x) => nativeState.levels?.[x.key]?.peak > -60), 5000); renderMixer();
    return { added, types: rtc.inputs.map((x) => x.type).join(), same: a.native.device === b.native.device, pcm: rtc.mixParts.filter((p) => p.node).length,
      natives: rtc.mixParts.filter((p) => p.native).length, outs: [a, b].map((x) => rtc.part(x).native.rack.outputs?.join()), levels: [a, b].map((x) => nativeState.levels?.[x.key]?.peak), meters: [a, b].map((x) => meters.find((m) => m.level === rtc.part(x).level)?.level().peak).filter((p) => p !== undefined),
      glimit: rtc.gbus?.limit instanceof AudioWorkletNode, tracks: $('strips').querySelectorAll('.strip-track').length, counts: [...$('strips').querySelectorAll('.plugin-count')].map((p) => p.textContent).join('|') }`);
  check(
    'guitar strips: with no unused mic but the interface, Add input is Low latency on In 2, on the same interface, one PCM part, the backing track only on the first, a plug-in count per strip',
    two.added.type === 'guitar' &&
      two.added.channel === 1 &&
      two.types === 'guitar,guitar' &&
      two.same &&
      two.pcm === 1 &&
      two.natives === 2 &&
      two.tracks === 1 &&
      /^\d+ plug-ins?\|\d+ plug-ins?$/.test(two.counts),
    JSON.stringify(two)
  );
  check(
    "guitar strips: each strip's meter is pf-host's levels (post-fader peak)",
    two.levels.every((p) => p > -60) && two.meters.length === 2 && two.meters.every((p) => p > -60),
    JSON.stringify(two)
  );
  check('guitar strips: a new strip takes the running monitor outputs (adding one never moves Hear on)', two.outs[0] === two.outs[1], JSON.stringify(two.outs));
  check('Protect from clipping is on the guitar bus too', two.glimit, JSON.stringify(two));
  // the trim on a Low latency strip: pf-host's input gain before the rack (its post-fader peak up 6 dB, its raw input peak
  // as it was); its slot in the strip's rack
  const trimmed = await X(`${PRE} const [a] = rtc.inputs, peak = async () => { await wait(400); return { ...nativeState.levels?.[a.key] }; }; const before = await peak();
    rtc.setTrim(0, 6); const after = await peak(); rtc.setTrim(0, 0); renderMixer(); return { before, after, slot: !!q('Input 1 trim: 0 dB') }`);
  check(
    "guitar strips: Trim is pf-host's input gain (post-fader +6 dB, the input's own peak unchanged), its slot on the strip",
    Math.abs(trimmed.after.peak - trimmed.before.peak - 6) < 1 && Math.abs(trimmed.after.in - trimmed.before.in) < 1 && trimmed.slot,
    JSON.stringify(trimmed)
  );
  // reordered (moveInput: the grip's and the keys' path): the two Low latency strips swap places with no rebuild; each keeps
  // its pf-host strip (rack, input channel, monitor pair: by its key), and so after a rebuild, and the interface's settings
  // stay on the strip that opened it (firstGuitar = rtc.mainNative); then back
  const order = await X(`${PRE} const [a, b] = rtc.inputs, rm = rtc.restartMic, parts = rtc.mixParts, rack = (x) => [rtc.part(x).native.rack.inputs, rtc.part(x).native.rack.outputs].join('/');
    const racks = [rack(a), rack(b)].join(); let builds = 0; rtc.restartMic = (...x) => { builds++; return rm.apply(rtc, x); };
    moveInput(b, 0); await wait(300); rtc.restartMic = rm;
    const r = { order: rtc.inputs[0] === b && rtc.inputs[1] === a, builds, parts: rtc.mixParts === parts, ch: [q('Input 1 input channels')?.value, q('Input 2 input channels')?.value].join(), first: firstGuitar(a) && !firstGuitar(b) };
    await swapMic(() => rtc.restartMic()); renderMixer(); r.after = [rack(a), rack(b)].join() === racks && firstGuitar(a) && rtc.mainNative(rtc.inputs) === a.native;
    moveInput(a, 0); await swapMic(() => rtc.restartMic()); renderMixer(); r.back = rtc.inputs[0] === a && [rack(a), rack(b)].join() === racks; return r`);
  check(
    "guitar strips reordered: no rebuild, the parts stay; each keeps its rack, input channel and monitor pair, after a rebuild too, the interface's settings stay on the first, and back",
    order.order && order.builds === 0 && order.parts && order.ch === '1,0' && order.first && order.after && order.back,
    JSON.stringify(order)
  );
  // privacy through a crash: strip 1 sent but at -100 dB (the PCM part stays open), strip 2 at +18 with Send off; pf-host
  // restarts and re-makes both strips: strip 2 never reaches Y, not even before its mix is re-sent
  await X(`${PRE} rtc.setGain(0, 0); rtc.setTrim(1, 6); renderMixer(); await wait(300);`); // strip 2 also trimmed +6 dB: its trim must come back after the restart
  await sends([true, false]);
  const tail = await settled(energy); // strip 2's sound from before its Send off still on its way to Y
  // what X sends, at the source: every sample pf-host's PCM puts on the guitar bus (rtc.nat.node) through the restart
  await X(`const sp = rtc.actx.createScriptProcessor(1024, 2, 1); window.pcmPeak = { max: 0, blocks: 0, sp };
    sp.onaudioprocess = (e) => { pcmPeak.blocks++; for (let c = 0; c < 2; c++) for (const v of e.inputBuffer.getChannelData(c)) pcmPeak.max = Math.max(pcmPeak.max, Math.abs(v)); };
    rtc.nat.node.connect(sp); sp.connect(rtc.actx.destination); await wait(300);`);
  const quiet0 = await energy(),
    before = await X(`const r = { ...pcmPeak, sp: undefined }; pcmPeak.max = 0; pcmPeak.blocks = 0; return r`);
  killPf(xPid);
  await sleep(4000);
  const crash = {
    tail,
    leak: (await energy()) - quiet0,
    ...(await X(`await wait(400); const l = nativeState.levels?.[rtc.inputs[1].key];
    const sent = { max: +pcmPeak.max.toExponential(2), blocks: pcmPeak.blocks }; pcmPeak.sp.disconnect(); rtc.nat.node.disconnect(pcmPeak.sp);
    return { sent, natives: rtc.mixParts.filter((p) => p.native).length, note: nativeState.note, gainIn: l && +(l.peak - l.in).toFixed(1) }`)),
    before: +before.max.toExponential(2)
  };
  // strip 1 is at −100 dB: anything over −60 dBFS on the bus is a strip that should be silent or out of the call
  check(
    'guitar strips: through a pf-host restart a strip with Send off stays out of the call (new strips are private until their mix sends them)',
    crash.sent.max < 0.001 && crash.sent.blocks > 50 && crash.leak < 0.0005 && crash.natives === 2,
    JSON.stringify(crash)
  );
  check("guitar strips: a strip's trim comes back after a pf-host restart (post-fader minus its input = fader + trim, 18 + 6 dB)", Math.abs(crash.gainIn - 24) <= 1, JSON.stringify(crash));
  await X(`${PRE} rtc.setTrim(1, 0); renderMixer();`);
  await X(`${PRE} rtc.setGain(0, fromDb(18)); renderMixer(); await wait(300);`);
  await sends([true, true]);
  await sleep(1000);
  const both = await gained();
  await sends([false, true]);
  const only2 = await gained();
  await sends([true, false]);
  const only1 = await gained();
  await sends([false, false]);
  const noneTail = await settled(energy);
  const none = await gained();
  check(
    "guitar strips: both reach the other copy, and each strip's Send takes exactly it out (energy adds up; all off is silence)",
    only1 > 0.002 && only2 > 0.002 && only1 < both * 0.8 && only2 < both * 0.8 && none < 0.0005,
    JSON.stringify({ both, only1, only2, none, noneTail })
  );
  // the pan (pf-host's mix {pan}): strip 1 alone, hard left, reaches Y on the left of its guitar track only; centre, both
  // sides alike. Y's left and right RMS (dB) of the received guitar stream, through a splitter
  await sends([true, false]);
  const sides = () =>
    Y(`const g = [...state.media.values()].find((m) => m.guitar), c = new AudioContext(), sp = new ChannelSplitterNode(c, { numberOfOutputs: 2 });
    const ms = c.createMediaStreamSource(g.stream); ms.connect(sp); const an = [0, 1].map((k) => { const a = new AnalyserNode(c, { fftSize: 2048 }); sp.connect(a, k); return a; });
    const sum = [0, 0]; for (let n = 0; n < 20; n++) { await wait(50); an.forEach((a, k) => { const b = new Float32Array(2048); a.getFloatTimeDomainData(b); for (const v of b) sum[k] += v * v; }); }
    c.close(); return sum.map((s) => +(10 * Math.log10(s / 40960 || 1e-12)).toFixed(1))`);
  await X(`${PRE} rtc.setPan(0, -1); renderMixer();`);
  await sleep(1000);
  const left = await sides();
  await X(`${PRE} rtc.setPan(0, 0); renderMixer();`);
  await sleep(1000);
  const centre = await sides();
  await sends([false, false]); // as the loopback strip below expects
  check(
    "guitar strips: a Low latency strip panned hard left reaches the other copy on the left only (pf-host's pan); centre, on both sides",
    left[0] > -60 && left[1] < left[0] - 30 && Math.abs(centre[0] - centre[1]) < 1 && centre[0] > -60,
    JSON.stringify({ left, centre })
  );
  // the loopback strip: what the monitor outputs play, sent to Y
  const loop =
    await X(`${PRE} q('Add input to the mix').click(); $('add-dialog').querySelector('[autofocus]').click(); await rtc.rebuilding; q('Input 3 low latency').click(); await until(() => rtc.part(rtc.inputs[2])?.native?.rack, 10000); await rtc.rebuilding;
    const c = rtc.inputs[2]; await set('Input 3 input channels', '2', () => rtc.part(c).native.rack.inputs.join() === '2'); rtc.setGain(2, fromDb(18));
    const b = q('Input 3 to call'); if (b.getAttribute('aria-pressed') !== 'true') { b.click(); await rtc.rebuilding; } await wait(400);
    return { sends: rtc.inputs.map((x) => x.send !== false).join() }`);
  const quiet = await gained();
  const listen = await X(`${PRE} $('strips').querySelector('section[aria-label="Input 2"] .lamp.listen').click(); await wait(500);
    const mix = async (x) => (await window.pingFloyd.native.call('mix', { key: x.key })).monitor;
    return { listen: rtc.inputs.map((x) => !!x.listen).join(), monitor: [await mix(rtc.inputs[0]), await mix(rtc.inputs[1]), await mix(rtc.inputs[2])].join() }`);
  const heard = await gained();
  await X(`$('strips').querySelector('section[aria-label="Input 2"] .lamp.listen').click();`);
  const afterTail = await settled(energy); // the monitor's sound through the loopback, still on its way
  const after = await gained();
  check(
    "guitar strips: Listen is per strip (pf-host's monitor: only that strip, heard through the loopback), and none listening is silence",
    loop.sends === 'false,false,true' && listen.listen === 'false,true,false' && listen.monitor === 'false,true,false' && quiet < 0.0005 && heard > 0.002 && after < 0.0005,
    JSON.stringify({ loop, quiet, listen, heard, after, afterTail })
  );
  const back = await X(`${PRE} for (const n of [3, 2]) { q(\`Remove input \${n}\`).click(); await rtc.rebuilding; }
    const b = q('Input 1 to call'); if (b.getAttribute('aria-pressed') !== 'true') { b.click(); await rtc.rebuilding; } await wait(300);
    return { inputs: rtc.inputs.length, natives: rtc.mixParts.filter((p) => p.native).length }`);
  check('guitar strips: removing strips leaves one', back.inputs === 1 && back.natives === 1, JSON.stringify(back));
}

// The jam room: alice (the host, in voice) makes a song and imports a file as a track; bob opens it. alice makes her strip a
// Guitar (pf-host's null device: test tones, no audio I/O) and records a loop over a bar with a count-in; bob sees the lock
// banner (and can't change anything) while she records, then her take with a lane per pass; he picks another pass. The
// audio sits in the host's jam folder, alice's take in her cache. hostDir: alice's userData.
// Export (PF_EXPORT_DIR: main skips its dialogs and writes there, never over a file): the song (one 4 s mono sine track)
// as WAV 24 (its length, a signal), as MP3 192 (Chromium decodes it: its length past the 1057-sample decoder delay within
// a frame, SNR > 30 dB against the WAV), stems with an empty track added (one file: the empty one is skipped); main
// refuses channels of two lengths.
async function exportChecks(A) {
  const dir = process.env.PF_EXPORT_DIR,
    n = 48000 * 4;
  const ex = (what, format, norm = false) =>
    A(`
    $('jam-export').click(); const pop = $('jam-export-pop').matches(':popover-open');
    $('jam-export-what').value = '${what}'; $('jam-export-range').value = 'song'; $('jam-export-format').value = '${format}'; $('jam-export-norm').checked = ${norm}; $('jam-export-go').click();
    await until(() => /Saved|failed|Nothing/.test($('jam-status').textContent), 20000); const r = { pop, status: $('jam-status').textContent, closed: !$('jam-export-pop').matches(':popover-open') }; jamStatus(''); return r`);
  const wavOf = (file) => {
    // 24-bit PCM: header fields and the left channel
    const b = fs.readFileSync(path.join(dir, file)),
      ch = b.readUInt16LE(22),
      frames = b.readUInt32LE(40) / (ch * 3);
    return { ch, rate: b.readUInt32LE(24), bits: b.readUInt16LE(34), frames, left: Float32Array.from({ length: frames }, (_, i) => b.readIntLE(44 + i * ch * 3, 3) / (2 ** 23 - 1)) };
  };
  const wav = await ex('mix', 'wav24'),
    w = fs.existsSync(path.join(dir, 'E2E song.wav')) && wavOf('E2E song.wav');
  const peak = w ? w.left.reduce((m, v) => Math.max(m, Math.abs(v)), 0) : 0;
  check(
    'jam export: the mixdown as WAV 24 (the popover, then "Saved"): 2 channels at 48 kHz, the song\'s length ±1 frame, a signal',
    wav.pop && wav.closed && /^Saved “E2E song\.wav”/.test(wav.status) && w.ch === 2 && w.rate === 48000 && w.bits === 24 && Math.abs(w.frames - n) <= 1 && peak > 0.2 && peak < 1,
    JSON.stringify({ wav, frames: w.frames, peak })
  );
  const mp3 = await ex('mix', 'mp3-192'),
    file = path.join(dir, 'E2E song.mp3');
  const dec =
    fs.existsSync(file) &&
    (await A(`const bytes = Uint8Array.from(atob('${fs.readFileSync(file).toString('base64')}'), (c) => c.charCodeAt(0));
    const buf = await new OfflineAudioContext(2, 48000, 48000).decodeAudioData(bytes.buffer); return { rate: buf.sampleRate, left: Array.from(buf.getChannelData(0)) }`));
  let snr = 0;
  if (dec && w) {
    let s = 0,
      e = 0;
    for (let i = 0; i < n; i++) {
      s += w.left[i] ** 2;
      e += (dec.left[i + 1057] - w.left[i]) ** 2;
    }
    snr = 10 * Math.log10(s / e);
  }
  const tail = dec ? dec.left.length - 1057 - n : -1;
  check(
    "jam export: MP3 192 decodes in Chromium, the song's length within a frame (past the decoder delay), SNR > 30 dB against the WAV",
    /^Saved “E2E song\.mp3”/.test(mp3.status) && dec.rate === 48000 && tail >= 0 && tail < 1152 && snr > 30,
    JSON.stringify({ mp3, tail, snr: snr.toFixed(1) })
  );
  const stems = await A(`
    $('jam-add-track').click(); [...menu.querySelectorAll('button')].find((b) => b.textContent === 'No input').click(); await until(() => jam.song.tracks.length === 2); return jam.song.tracks.length`);
  const st = await ex('stems', 'wav16');
  await A(`send({ t: 'jam', do: 'deltrack', song: jam.song.id, track: jam.song.tracks[1].id }); await until(() => jam.song.tracks.length <= 1)`);
  const files = fs.readdirSync(dir).sort(),
    stem = files.includes('E2E song - Backing.wav') && fs.readFileSync(path.join(dir, 'E2E song - Backing.wav'));
  check(
    'jam export: stems, a file per track with audio (the empty track has none), 16-bit',
    stems === 2 &&
      /^Saved “E2E song - Backing\.wav”/.test(st.status) &&
      JSON.stringify(files) === JSON.stringify(['E2E song - Backing.wav', 'E2E song.mp3', 'E2E song.wav']) &&
      stem.readUInt16LE(34) === 16 &&
      Math.abs(stem.readUInt32LE(40) / 4 - n) <= 1,
    JSON.stringify({ stems, st, files })
  );
  const norm = await ex('mix', 'wav24', true),
    nw = fs.existsSync(path.join(dir, 'E2E song (2).wav')) && wavOf('E2E song (2).wav');
  const npeak = nw ? nw.left.reduce((m, v) => Math.max(m, Math.abs(v)), 0) : 0;
  check(
    'jam export: Normalize to −1 dBFS (a new file beside the first): its peak at −1 dBFS within 0.01 dB',
    /^Saved “E2E song \(2\)\.wav”/.test(norm.status) && Math.abs(20 * Math.log10(npeak) + 1) < 0.01,
    JSON.stringify({ norm, npeak })
  );
}

// A riff (riff.js): A (in voice) records 2 s of its mix from the fake mic, Stop makes the MP3 in main (the preview),
// Send posts it through the host; B sees the player (not the text), plays it, and its audio decodes to the riff's length.
async function riffChecks(A, B) {
  const rec = await A(`
    const was = [state.muted, state.deafened]; [state.muted, state.deafened] = [false, false]; applyMicState(); // a riff records what friends hear
    $('riff-btn').click(); const started = await until(() => riff.rec?.node, 5000, 50); await wait(2000);
    const r = { started: !!started, pressed: $('riff-btn').getAttribute('aria-pressed'), state: $('riff-state').textContent };
    $('riff-stop').click(); await until(() => riff.take?.bytes, 15000, 50);
    Object.assign(r, { bytes: riff.take?.bytes?.length, length: riff.take?.length, peaks: riff.take?.peaks?.length, preview: !!$('riff-preview').querySelector('.riff-play'), held: rtc.holds.has('riff') });
    $('riff-send').click(); r.sent = await until(() => !riff.take, 15000, 50); r.hidden = $('riff-bar').hidden;
    [state.muted, state.deafened] = was; applyMicState(); return r`);
  const seen = await B(`
    const m = await until(() => Object.values(state.history).flat().findLast((x) => x.riff && x.name === 'alice'), 10000, 50);
    if (!m) return null;
    state.channel = m.channel; renderMessages();
    const li = [...document.querySelectorAll('#messages li')].findLast((x) => x.querySelector('.riff-play'));
    const play = li.querySelector('.riff-play'); play.click();
    const playing = await until(() => play.getAttribute('aria-label').startsWith('Pause') && riffNow.currentTime > 0, 10000, 50);
    riffNow.pause();
    const buf = await new OfflineAudioContext(1, 1, 48000).decodeAudioData((await fetchBlob(m.riff)).buffer);
    return { text: m.text, shown: li.querySelector('p')?.textContent ?? null, playing, duration: riffNow.duration, decoded: buf.length / 48000, channels: buf.numberOfChannels, riff: { ...m.riff, peaks: m.riff.peaks.length } }`);
  check(
    'riff: 2 s recorded from the mix (the bar says so), Stop makes an MP3 preview in main, the mix hold is released, Send posts it',
    rec.started &&
      rec.pressed === 'true' &&
      /^Recording for #/.test(rec.state) &&
      rec.bytes > 1000 &&
      rec.length > 1.8 &&
      rec.length < 2.6 &&
      rec.peaks === 100 &&
      rec.preview &&
      !rec.held &&
      rec.sent &&
      rec.hidden,
    JSON.stringify(rec)
  );
  check(
    'riff: B sees its player (the text "🎸 Riff (0:02)" is for older apps), plays it, and its audio decodes to the riff\'s length',
    seen &&
      /^🎸 Riff \(0:0[23]\)$/.test(seen.text) &&
      seen.shown === null &&
      seen.playing &&
      seen.riff.ext === 'mp3' &&
      seen.riff.peaks === 100 &&
      Math.abs(seen.decoded - rec.length) < 0.1 &&
      Math.abs(seen.duration - rec.length) < 0.1,
    JSON.stringify(seen)
  );
}

// Drag and drop (synthetic events: a real drag from Explorer/Finder or out to them is by hand). A WAV dropped on the
// track's lane at beat 2.3 lands on that track at beat 2 (Snap); one dropped below the tracks makes a new track; a text
// file and a picture only say so in the status line (nothing goes to chat). Dragging a region out: main's dragFile makes
// the file under userData/jam-drag (a copy of the cached file for the untouched drop, through its grip; a WAV 24 of the
// edited import's window), that file let go over the song isn't imported again, and drag refuses an unknown id. Everything added is deleted again.
async function dropChecks(A, hostDir) {
  const r = await A(`
    const n = 48000, w = wav16(Int16Array.from({ length: n }, (_, i) => Math.sin(i / 9) * 9000), n); // a 1 s 16-bit mono WAV (clip-ring.js)
    const drop = (target, x, y, ...files) => { const dt = new DataTransfer(); files.forEach((f) => dt.items.add(f));
      target.dispatchEvent(new DragEvent('dragover', { dataTransfer: dt, clientX: x, clientY: y, bubbles: true, cancelable: true }));
      const ghost = !!document.querySelector('.jam-drop-ghost');
      const ev = new DragEvent('drop', { dataTransfer: dt, clientX: x, clientY: y, bubbles: true, cancelable: true }); target.dispatchEvent(ev); return { ghost, cancelled: ev.defaultPrevented }; };
    const laneNow = () => document.querySelector('#jam-rows .jam-row .jam-lane'); // a row is made again when its track changes: a detached lane's events reach nothing
    const t0 = jam.song.tracks[0], lane = laneNow(), q = lane.getBoundingClientRect(), b = beat();
    const r = { chat: document.querySelectorAll('#messages li').length, shared: sharedFiles.size };
    r.lane = drop(lane, q.left + px(2.3 * b), q.top + 40, new File([w.buffer], 'Dropped.wav'));
    await until(() => jam.song.tracks[0].clips.length === 2); const c = jam.song.tracks[0].clips[1]; r.onTrack = c && [c.start / b, c.length];
    const box = $('jam-tracks'), bq = box.getBoundingClientRect(), last = [...document.querySelectorAll('#jam-rows .jam-row')].at(-1).getBoundingClientRect();
    r.below = drop($('jam-fill').querySelector('.jam-lane'), q.left + px(4 * b), Math.min(bq.bottom - 4, last.bottom + 20), new File([w.buffer], 'Below.wav'));
    await until(() => jam.song.tracks.length === 2); const t1 = jam.song.tracks[1]; r.newTrack = t1 && [t1.name, t1.clips[0]?.start / b];
    drop(laneNow(), q.left + 10, q.top + 40, new File(['hello'], 'notes.txt', { type: 'text/plain' })); r.text = $('jam-status').textContent;
    drop(laneNow(), q.left + 10, q.top + 40, new File([new Uint8Array(8)], 'pic.png', { type: 'image/png' })); r.pic = $('jam-status').textContent; jamStatus('');
    await wait(300); r.chatAfter = document.querySelectorAll('#messages li').length; r.sharedAfter = sharedFiles.size; r.ghostGone = !document.querySelector('.jam-drop-ghost, .jam-drop-new');
    // dragging out: the untouched drop's grip (clicked: it makes the file) copies the cached file; let go over the song it
    // isn't imported again. The edited import (trimmed and split before): a WAV 24 of its window.
    const imp = jam.song.tracks[0].clips[0];
    document.querySelector('[data-f="clip-' + c.id + '"]').parentElement.querySelector('.jam-grip').click(); await until(() => /^Ready/.test($('jam-status').textContent));
    r.plain = [...jam.drags.values()].find((v) => v?.id); jamStatus('');
    drop(laneNow(), q.left + 10, q.top + 40, new File([new Uint8Array(r.plain?.size ?? 0)], r.plain?.name ?? 'x.wav')); r.own = $('jam-status').textContent; jamStatus('');
    await wait(500); r.clipsAfterOwn = jam.song.tracks[0].clips.length;
    const ch = await mixdown({ from: imp.start, to: imp.start + imp.length, only: t0.id }, { tracks: [{ ...t0, gain: 1, pan: 0, stereo: true, mute: false, clips: [imp] }] });
    r.wav = await window.pingFloyd.jamFile('dragFile', { name: 'E2E song - Backing - bar 1', channels: ch }); r.impLength = imp.length; r.plainClip = [plainClip(c)];
    r.refused = await window.pingFloyd.jamFile('drag', { id: 'nope' }).then(() => 'accepted', (e) => e.message);
    send({ t: 'jam', do: 'delclip', song: jam.song.id, track: t0.id, clip: c.id }); send({ t: 'jam', do: 'deltrack', song: jam.song.id, track: t1.id });
    await until(() => jam.song.tracks.length === 1 && jam.song.tracks[0].clips.length === 1); r.cleaned = jam.song.tracks.length === 1; return r`);
  const dir = path.join(hostDir, 'jam-drag'),
    at = (id, name) => path.join(dir, String(id), name);
  const plainFile = at(r.plain?.id, r.plain?.name),
    wavFile = at(r.wav?.id, 'E2E song - Backing - bar 1.wav');
  const plainOk = r.plain?.name === 'E2E song - Backing - bar 1.wav' && r.plain.size === 44 + 48000 * 2 && fs.existsSync(plainFile) && fs.statSync(plainFile).size === r.plain.size;
  const w = fs.existsSync(wavFile) && fs.readFileSync(wavFile),
    wavOk = !!w && w.readUInt16LE(22) === 2 && w.readUInt16LE(34) === 24 && w.readUInt32LE(40) === r.impLength * 6;
  check(
    'jam drop: a WAV dropped on a lane lands on that track at the nearest beat (2.3 → 2, Snap) with a ghost while dragging; below the tracks a new track; a text file and a picture only say so (nothing in chat)',
    r.lane.ghost &&
      r.lane.cancelled &&
      r.onTrack?.join() === '2,48000' &&
      r.below.ghost &&
      r.newTrack?.join() === 'Below,4' &&
      /WAV, AIFF, FLAC, Ogg, MP3 or MIDI only/.test(r.text) &&
      /Pictures go in chat/.test(r.pic) &&
      r.chatAfter === r.chat &&
      r.sharedAfter === r.shared &&
      r.ghostGone &&
      r.cleaned,
    JSON.stringify(r)
  );
  check(
    "jam drag out: main makes the file first (the untouched drop's grip: a copy of its cached file, not imported again when let go over the song; the edited import: a WAV 24 of its window), and refuses an unknown id",
    plainOk && wavOk && r.plainClip[0] === true && /own region/.test(r.own) && r.clipsAfterOwn === 2 && /gone/.test(r.refused),
    JSON.stringify({ plain: r.plain, wav: r.wav, plainOk, wavOk, plainClip: r.plainClip, own: r.own, clipsAfterOwn: r.clipsAfterOwn, refused: r.refused })
  );
}

// MIDI files (synthetic DragEvents, as dropChecks): a .mid below the tracks makes an instrument track per part (channel
// 10: Drums), its region at the drop point and a bar long; one on an instrument track's lane lands on it at the beat; the
// grip of a MIDI region makes a .mid of it (main's dragFile {mid}) that reads back as its notes. + Track's menu.
async function midiChecks(A, hostDir) {
  const r = await A(`
    const drop = (target, x, y, f) => { const dt = new DataTransfer(); dt.items.add(f);
      for (const type of ['dragover', 'drop']) target.dispatchEvent(new DragEvent(type, { dataTransfer: dt, clientX: x, clientY: y, bubbles: true, cancelable: true })); };
    const groove = [0, 240, 36, 100, 480, 240, 38, 100, 960, 240, 36, 100, 1440, 240, 38, 100];
    const file = (name, parts) => new File([writeMid(parts, jam.song.bpm, jam.song.beats)], name);
    const r = {}, n0 = jam.song.tracks.length, b = beat(), q = document.querySelector('#jam-rows .jam-lane').getBoundingClientRect();
    $('jam-add-track').click(); r.menu = [...menu.querySelectorAll('button')].map((x) => x.getAttribute('aria-label') ?? x.textContent).join(); menu.hidePopover();
    const last = [...document.querySelectorAll('#jam-rows .jam-row')].at(-1).getBoundingClientRect();
    drop($('jam-fill').querySelector('.jam-lane'), q.left + px(4 * b), Math.min($('jam-tracks').getBoundingClientRect().bottom - 4, last.bottom + 20),
      file('Groove.mid', [{ name: 'Kit', channel: 9, notes: groove }, { name: '', channel: 0, notes: [0, 1920, 60, 90] }]));
    await until(() => jam.song.tracks.length === n0 + 2);
    const [kit, keys] = jam.song.tracks.slice(n0), k0 = kit?.clips[0];
    r.made = [kit?.name, kit?.sound?.kind, keys?.name, keys?.sound?.kind, k0?.start / b, k0?.length / b, JSON.stringify(k0?.notes) === JSON.stringify(groove), k0?.stale].join();
    r.status = $('jam-status').textContent;
    const lane = document.querySelector('#jam-rows .jam-row[data-id="' + kit.id + '"] .jam-lane'), lq = lane.getBoundingClientRect();
    drop(lane, lq.left + px(6.3 * b), lq.top + 20, file('Fill.mid', [{ name: 'Fill', channel: 9, notes: groove }]));
    await until(() => jam.song.tracks.find((t) => t.id === kit.id).clips.length === 2);
    const fill = jam.song.tracks.find((t) => t.id === kit.id).clips[1], box = () => document.querySelector('[data-f="clip-' + fill.id + '"]');
    r.onLane = [fill?.start / b, jam.song.tracks.length - n0].join();
    r.drawn = await until(() => !!box()?.drawn?.notes && /^MIDI region by .*, 4 notes/.test(box()?.getAttribute('aria-label')), 3000); // drawn on a frame: later on a loaded machine
    box().parentElement.querySelector('.jam-grip').click(); await until(() => /^Ready/.test($('jam-status').textContent));
    r.mid = [...jam.drags.values()].find((v) => v?.name?.endsWith('.mid')); jamStatus('');
    r.refused = await window.pingFloyd.jamFile('dragFile', { name: 'x', mid: new Uint8Array([1, 2, 3, 4]) }).then(() => 'accepted', (e) => e.message);
    // this app made them, so it bounces them (pf-host's render: its own thread, no device) once the edits rest, each
    // uploaded as its region's audio: the kit's track then sounds where its regions are, and only there
    if (rtc.nativeOk) {
      const midis = () => jam.song.tracks.filter((t) => t.sound).flatMap((t) => t.clips);
      r.bounced = await until(() => midis().length === 3 && midis().every((c) => c.blob && !c.stale), 30000);
      const k1 = jam.song.tracks.find((t) => t.id === kit.id).clips[0];
      r.energy = peakOf(await mixdown({ from: k1.start, to: k1.start + k1.length, only: kit.id }));
      r.before = peakOf(await mixdown({ from: 0, to: k1.start, only: kit.id }));
      // the room marks a region bounced when its upload lands; the app clears its Bouncing… once its cached file is moved, a moment later
      r.idle = await until(() => !jam.bouncing && !document.querySelector('#jam-rows .jam-bounce') && !/bounce/i.test($('jam-status').textContent), 10000);
    }
    for (const t of [kit, keys]) send({ t: 'jam', do: 'deltrack', song: jam.song.id, track: t.id });
    await until(() => jam.song.tracks.length === n0); r.cleaned = jam.song.tracks.length === n0; return r`);
  const file = r.mid && path.join(hostDir, 'jam-drag', String(r.mid.id), r.mid.name);
  const back = file && fs.existsSync(file) && require('../renderer/smf.ts').parseMid(fs.readFileSync(file));
  check(
    "jam MIDI: + Track offers audio or an instrument; a .mid below the tracks makes an instrument track per part (channel 10: Drums; unnamed: the file's name) at the drop point, a bar long, not bounced yet; one on its lane lands there at the beat (6.3 → 6)",
    /^(.+, Audio track,)+No input, Audio track,Keys, Instrument,Bass, Instrument,Pad, Instrument,Drums, Instrument$/.test(r.menu) && // + Track: an audio track with an input (#719) or none, then the instruments
      r.made === 'Kit,drums,Groove,keys,4,4,true,true' &&
      /2 new instrument tracks/.test(r.status) &&
      r.onLane === '6,2' &&
      r.drawn &&
      r.cleaned,
    JSON.stringify(r)
  );
  check(
    "jam MIDI drag out: a region's grip makes a .mid (main checks it is one) that reads back as its notes on channel 10",
    /\.mid$/.test(r.mid?.name ?? '') &&
      back &&
      JSON.stringify(back.parts.map((p) => [p.channel, p.notes])) === JSON.stringify([[9, [0, 240, 36, 100, 480, 240, 38, 100, 960, 240, 36, 100, 1440, 240, 38, 100]]]) &&
      /isn't a MIDI file/.test(r.refused),
    JSON.stringify({ mid: r.mid, back: back && back.parts, refused: r.refused })
  );
  if (r.bounced !== undefined) {
    check(
      "jam MIDI bounce: the dropped parts render in pf-host (null device) and upload as their regions' audio, so the drums sound where their region is (energy) and not before it; no bounce left running or failed",
      r.bounced && r.energy > 0.05 && r.before === 0 && r.idle,
      JSON.stringify({ bounced: r.bounced, energy: r.energy, before: r.before, idle: r.idle })
    );
  }
}

async function jamChecks(A, B, hostDir) {
  // SHOTS: each view dark, then light (the PR's screenshots)
  const shots = async (name) => {
    if (!process.env.SHOTS) return;
    await A.shot(`${name}-dark.png`);
    await A(`window.e2eTheme = document.documentElement.dataset.scheme; document.documentElement.dataset.scheme = 'light'; await wait(600)`); // past the theme's colour transitions
    await A.shot(`${name}-light.png`);
    await A(`document.documentElement.dataset.scheme = window.e2eTheme`);
  };
  const kept = fs.existsSync(path.join(hostDir, 'jam')) ? fs.readdirSync(path.join(hostDir, 'jam')).length : 0; // riffChecks' riff: chat keeps it
  const made = await A(`$('add-jam').click(); await until(() => jam.song);
    $('jam-name').value = 'E2E song'; $('jam-name').dispatchEvent(new Event('change')); $('jam-bpm').value = 100; $('jam-bpm').dispatchEvent(new Event('change'));
    const rate = 48000, n = rate * 4, w = wav16(Int16Array.from({ length: n }, (_, i) => Math.sin(i / 15) * 9000), rate); // a 4 s 16-bit mono WAV (clip-ring.js)
    const dt = new DataTransfer(); dt.items.add(new File([w.buffer], 'Backing.wav')); $('jam-import').files = dt.files; $('jam-import').dispatchEvent(new Event('change'));
    await until(() => jam.song.tracks.length && jam.song.bpm === 100 && jam.song.name === 'E2E song');
    // the room shows the clip before the upload's reply (host.ts: jamDone, then the reply), and importFile moves the cached
    // file to its blob id only after that reply, then draws its waveform: wait for that, not just for the track
    await until(() => jam.peaks.has(jam.song.tracks[0]?.clips[0]?.blob));
    const c = jam.song.tracks[0]?.clips[0];
    return { open: $('jam-dialog').open, track: jam.song.tracks[0]?.name, clip: c && [c.ext, c.start, c.in, c.length], cached: !!c && (await window.pingFloyd.jamFile('has', { clips: [c] })).length, rec: $('jam-rec').disabled, how: $('jam-how').textContent }`);
  check(
    'jam: + makes a song and opens it; rename, BPM 100, a WAV imported as a track (and kept in the local cache); Record takes any input (the voice mic, from the browser)',
    made.open && made.track === 'Backing' && made.clip?.join() === `wav,0,0,${48000 * 4}` && made.cached === 1 && !made.rec && /your input onto a new track/.test(made.how),
    JSON.stringify(made)
  );
  // the timeline's mouse: dragging the take a beat right moves it a beat for everyone (Snap) and selects it; ⋯'s "Move to the
  // playhead" (at 0) puts it back; the chip's swatches set the track's color for everyone
  const edited = await A(`const c0 = () => jam.song.tracks[0].clips[0], old = c0().start, box = document.querySelector('#jam-rows .jam-clip'), q = box.getBoundingClientRect();
    const ev = (type, x) => box.dispatchEvent(new PointerEvent(type, { clientX: x, clientY: q.top + 30, button: 0, pointerId: 1, bubbles: true }));
    const x0 = q.left + 20, dx = px(beat()); ev('pointerdown', x0); ev('pointermove', x0 + dx); ev('pointerup', x0 + dx);
    await until(() => c0().start !== old); const r = { old, moved: c0().start, beat: beat(), sel: [...jam.sel].join() === String(c0().id) };
    seek(0); document.querySelector('#jam-rows .jam-clip').dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true }));
    [...document.querySelectorAll('.jam-menu button')].find((b) => b.textContent === 'Move to the playhead')?.click();
    await until(() => c0().start === 0); r.back = c0().start;
    document.querySelector('#jam-rows .jam-chip').click(); r.swatches = document.querySelectorAll('.jam-menu .jam-swatch').length; document.querySelectorAll('.jam-menu .jam-swatch')[3].click();
    await until(() => jam.song.tracks[0].color === 3); r.color = jam.song.tracks[0].color; r.painted = document.querySelector('#jam-rows .jam-row').style.getPropertyValue('--c') === JAM_COLORS[3]; return r`);
  check(
    'jam: dragging a take a beat right moves it a beat for everyone and selects it; "Move to the playhead" puts it back; the chip sets the track color (12 swatches)',
    edited.moved === edited.old + Math.round(edited.beat) && edited.sel && edited.back === 0 && edited.swatches === 12 && edited.color === 3 && edited.painted,
    JSON.stringify(edited)
  );
  // markers (through host.ts): M adds one at the playhead's beat, a drag moves it a beat, a click jumps there and its
  // popover renames it; Delete on it deletes it (not the selected take)
  const marked = await A(`seek(2 * beat()); $('jam-dialog').dispatchEvent(new KeyboardEvent('keydown', { key: 'm', bubbles: true, cancelable: true }));
    await until(() => jam.song.markers?.length); const r = { added: JSON.stringify(jam.song.markers.map(({ at, name }) => [at, name])) };
    const b = document.querySelector('#jam-markers .jam-marker'), q = b.getBoundingClientRect(), ev = (type, x) => b.dispatchEvent(new PointerEvent(type, { clientX: x, clientY: q.top + 5, button: 0, pointerId: 1, bubbles: true }));
    ev('pointerdown', q.left + 5); ev('pointermove', q.left + 5 + px(beat())); ev('pointerup', q.left + 5 + px(beat()));
    await until(() => jam.song.markers[0].at === 3); r.moved = jam.song.markers[0].at;
    seek(0); document.querySelector('#jam-markers .jam-marker').click(); r.pos = jam.pos === 3 * beat();
    const name = document.querySelector('.jam-mark-pop input'); name.value = 'Solo'; name.dispatchEvent(new Event('change')); document.querySelector('.jam-mark-pop').hidePopover();
    await until(() => jam.song.markers[0].name === 'Solo'); r.named = jam.song.markers[0].name; r.label = document.querySelector('#jam-markers .jam-marker').textContent;
    const takes = jam.song.tracks[0].clips.length; document.querySelector('#jam-markers .jam-marker').dispatchEvent(new KeyboardEvent('keydown', { key: 'Delete', bubbles: true, cancelable: true }));
    await until(() => !jam.song.markers.length); Object.assign(r, { gone: !jam.song.markers.length, takes: jam.song.tracks[0].clips.length === takes, asked: $('confirm-dialog').open }); return r`);
  check(
    'jam markers: M adds one at the playhead (bar 1 beat 3), a drag moves it a beat, a click jumps there, its popover renames it; Delete on it deletes only it',
    marked.added === '[[2,"Marker 1"]]' && marked.moved === 3 && marked.pos && marked.named === 'Solo' && marked.label === 'Solo' && marked.gone && marked.takes && !marked.asked,
    JSON.stringify(marked)
  );
  // editing, one edit per drag (on release): the end trimmed a beat, the fade-in handle, Gain… at −6 dB, S splits at the
  // playhead, Ctrl/⌘ + Z joins it back, Ctrl/⌘ + Shift + Z splits again; four more undos put the take back as imported
  const edits = await A(`const all = () => jam.song.tracks[0].clips, c0 = () => all()[0], b = beat(), mod = /Mac/.test(navigator.platform) ? { metaKey: true } : { ctrlKey: true };
    const drag = (sel, dx) => { const h = document.querySelector('#jam-rows .jam-clip ' + sel), q = h.getBoundingClientRect(), x = q.left + q.width / 2;
      const ev = (type, x) => h.dispatchEvent(new PointerEvent(type, { clientX: x, clientY: q.top + q.height / 2, button: 0, pointerId: 1, bubbles: true })); ev('pointerdown', x); ev('pointermove', x + dx); ev('pointerup', x + dx); };
    const key = (k, more = {}) => document.querySelector('#jam-rows .jam-clip').dispatchEvent(new KeyboardEvent('keydown', { key: k, bubbles: true, cancelable: true, ...more }));
    const r = { length0: c0().length, beat: Math.round(b) };
    drag('.jam-trim.r', -px(b)); await until(() => c0().length !== r.length0); r.trimmed = c0().length;
    drag('.jam-fh.in', 40); await until(() => c0().fadeIn > 0); r.fadeIn = c0().fadeIn;
    document.querySelector('#jam-rows .jam-clip').dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true }));
    [...document.querySelectorAll('.jam-menu button')].find((x) => x.textContent === 'Gain…').click();
    const g = document.querySelector('.jam-edit [data-k="gain"]'); g.value = -6; g.dispatchEvent(new Event('input')); g.dispatchEvent(new Event('change'));
    await until(() => c0().gain < 1); r.gain = c0().gain; r.label = document.querySelector('#jam-rows .jam-clip-name').textContent; document.querySelector('.jam-edit').hidePopover();
    seek(2 * b); key('s'); await until(() => all().length === 2); r.split = all().map((c) => [c.start, c.length]).join(';');
    key('z', mod); await until(() => all().length === 1); r.joined = c0().length;
    key('z', { ...mod, shiftKey: true }); await until(() => all().length === 2); r.redone = all().length;
    for (let n = 0; n < 4; n++) { const was = JSON.stringify(all()); key('z', mod); await until(() => JSON.stringify(all()) !== was); }
    const c = c0(); r.back = [all().length, c.start, c.length, c.gain ?? 1, c.fadeIn ?? 0].join(); seek(0); return r`);
  check(
    'jam editing: the end trimmed a beat, a fade-in dragged, gain −6 dB (shown on the region), S splits at the playhead, undo joins, redo splits, undo all the way back',
    edits.trimmed === edits.length0 - edits.beat &&
      edits.fadeIn > 0 &&
      Math.abs(edits.gain - 0.5) < 0.01 &&
      /−6\.0 dB/.test(edits.label) &&
      edits.split === `0,${2 * edits.beat};${2 * edits.beat},${edits.trimmed - 2 * edits.beat}` &&
      edits.joined === edits.trimmed &&
      edits.redone === 2 &&
      edits.back === `1,0,${edits.length0},1,0`,
    JSON.stringify(edits)
  );
  const seen = await B(`await until(() => jam.list.some((s) => s.name === 'E2E song' && s.trackCount === 1)); const b = document.querySelector('#jams .jam-song');
    const r = { dot: b.classList.contains('unread') }; b.click(); await until(() => jam.song?.tracks.length && jam.peaks.size);
    r.dotAfter = document.querySelector('#jams .jam-song').classList.contains('unread'); r.rows = document.querySelectorAll('#jam-rows .jam-row').length; return r`);
  check('jam: bob sees the song with a dot (gone once open), its track and waveform', seen.dot && !seen.dotAfter && seen.rows === 1, JSON.stringify(seen));
  // a track's place by its grip (#634, real mouse and keys): alice adds Keys and drags it by its grip; Esc mid-drag puts it
  // back (no menu); dragged above Backing, mid-drag a lifted copy of its head, Keys a faint outline and Backing slid aside;
  // dropped, Keys is first for bob too. ↓ and ↑ on the grip move it (said, the focus kept), bob seeing each. Keys deleted after
  const grab = await A(`send({ t: 'jam', do: 'addtrack', song: jam.song.id, name: 'Keys' }); await until(() => document.querySelectorAll('#jam-rows > [data-id]').length === 2);
    window.keysId = jam.song.tracks[1].id; const g = document.querySelector('[data-f="grip-' + keysId + '"]').getBoundingClientRect(), d = document.querySelector('#jam-rows > [data-id]').getBoundingClientRect();
    return { x: g.x + g.width / 2, y: g.y + g.height / 2, to: d.y + 8 }`);
  const mouse = (type, y) => A.cdp('Input.dispatchMouseEvent', { type, x: grab.x, y, button: 'left', buttons: type === 'mouseReleased' ? 0 : 1, clickCount: type === 'mouseMoved' ? 0 : 1 });
  const ORDER = `return { order: jam.song.tracks.map((t) => t.name).join(), ghost: !!document.querySelector('.drag-ghost'), menu: !!document.querySelector('.jam-menu:popover-open'), said: $('jam-status').textContent, focus: document.activeElement?.dataset.f === 'grip-' + keysId }`;
  const trackDrag = async (esc) => {
    await A(`jamStatus('')`);
    await mouse('mousePressed', grab.y);
    for (let i = 1; i <= 5; i++) await mouse('mouseMoved', grab.y + ((grab.to - grab.y) * i) / 5);
    const mid = await A(`await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))); const rows = [...document.querySelectorAll('#jam-rows > [data-id]')];
      return { ghost: !!document.querySelector('.drag-ghost.jam-head-cell:popover-open'), outline: rows[1].classList.contains('dragging'), slid: rows[0].style.translate }`);
    if (!esc) await shot(A, 'jam-drag-track-gap.png');
    if (esc) await A.key('Escape', 'Escape', 27);
    await mouse('mouseReleased', grab.to);
    await sleep(esc ? 300 : 0);
    if (!esc) await A(`await until(() => jam.song.tracks[0].name === 'Keys'); await wait(300)`);
    return { ...mid, after: await A(ORDER) };
  };
  const escaped = await trackDrag(true);
  const dragged = await trackDrag(false);
  const bobOrder = () =>
    B(
      `await until(() => [...document.querySelectorAll('#jam-rows .jam-label')].length === 2); await wait(300); return [...document.querySelectorAll('#jam-rows .jam-label')].map((x) => x.value).join()`
    );
  const bobDragged = await bobOrder();
  const byKey = async (key, code) => {
    await A(`jamStatus(''); document.querySelector('[data-f="grip-' + keysId + '"]').focus()`);
    await A.key(key, key, code);
    return { ...(await A(`await until(() => /moved to/.test($('jam-status').textContent)); await wait(300); ${ORDER}`)), bob: await bobOrder() };
  };
  const down = await byKey('ArrowDown', 40);
  const up = await byKey('ArrowUp', 38);
  await A(`send({ t: 'jam', do: 'deltrack', song: jam.song.id, track: keysId }); await until(() => jam.song.tracks.length === 1)`);
  await B(`await until(() => jam.song.tracks.length === 1)`);
  check(
    'jam track order by the grip: a drag lifts a copy of the head, leaves an outline and slides the other track aside; Esc puts it back (no menu); a drop moves it for bob too (said); ↓ and ↑ on the grip move it (said, focus kept), bob seeing each',
    escaped.ghost &&
      escaped.after.order === 'Backing,Keys' &&
      !escaped.after.ghost &&
      !escaped.after.menu &&
      dragged.ghost &&
      dragged.outline &&
      /px/.test(dragged.slid) &&
      dragged.after.order === 'Keys,Backing' &&
      !dragged.after.ghost &&
      !dragged.after.menu &&
      /moved to place 1 of 2/.test(dragged.after.said) &&
      bobDragged === 'Keys,Backing' &&
      down.order === 'Backing,Keys' &&
      /moved to place 2 of 2/.test(down.said) &&
      down.focus &&
      down.bob === 'Backing,Keys' &&
      up.order === 'Keys,Backing' &&
      /moved to place 1 of 2/.test(up.said) &&
      up.focus &&
      up.bob === 'Keys,Backing',
    JSON.stringify({ escaped, dragged, bobDragged, down, up })
  );
  // #722: a track dragged by its grip (real mouse) to just inside the window's bottom edge scrolls the list down and lands on
  // a row that was off screen; popped out, past its window's edge too (the pointer leaves it: the list keeps scrolling).
  // Up, speeds and the zone: drag.js edgeScroll's unit test (test/drag.test.js). 11 more tracks to scroll, deleted after; Backing, made alone (no grip then), has its grip now (#729)
  const grip729 =
    await A(`for (let i = 1; i <= 11; i++) send({ t: 'jam', do: 'addtrack', song: jam.song.id, name: 'T' + i }); await until(() => document.querySelectorAll('#jam-rows > [data-id]').length === 12);
    return !!$('jam-rows').querySelector('[data-f="grip-' + jam.song.tracks[0].id + '"]')`);
  // a drag's frames from a 16 ms timer, then the real ones back: CI's docked window got almost no animation frames (a
  // track's drag scrolled 44 px in 5 s)
  const TIMER_FRAMES = `const w = jview(); window.rafWas = [w.requestAnimationFrame, w.cancelAnimationFrame];
    w.requestAnimationFrame = (f) => w.setTimeout(() => f(w.performance.now()), 16); w.cancelAnimationFrame = (id) => w.clearTimeout(id);`;
  const REAL_FRAMES = `[jview().requestAnimationFrame, jview().cancelAnimationFrame] = rafWas;`;
  const edgeDrag = async (cdp, to) => {
    const g = await A(`$('jam-tracks').scrollTop = 0; await wait(100); const t = jam.song.tracks[1], r = $('jam-rows').querySelector('[data-f="grip-' + t.id + '"]').getBoundingClientRect();
      return { x: r.x + r.width / 2, y: r.y + r.height / 2, top: $('jam-tracks').scrollTop, name: t.name, h: jview().innerHeight }`);
    const m = (type, y) => cdp('Input.dispatchMouseEvent', { type, x: g.x, y, button: 'left', buttons: type === 'mouseReleased' ? 0 : 1, clickCount: type === 'mouseMoved' ? 0 : 1 });
    await A(TIMER_FRAMES);
    await m('mousePressed', g.y);
    for (let i = 1; i <= 5; i++) await m('mouseMoved', g.y + ((to(g.h) - g.y) * i) / 5);
    // held at the edge, the move sent again every 200 ms as a hand's would be (on Linux CI the edge scroll sometimes
    // stopped partway, #748: the other shard's windows on a shared Xvfb display cancelled the capture, #773), until the list's end (10 s at most);
    // docked, end: false fails it (a hold that never gets there fails loudly); popped out, where its window's own scroll
    // can settle a few px short, landing last is what counts (#775)
    let mid = -1;
    const end = !!(await until(
      async () => {
        await m('mouseMoved', to(g.h));
        const [top, done] = await A(`const v = $('jam-tracks'); return [v.scrollTop, v.scrollTop >= v.scrollHeight - v.clientHeight - 1]`);
        mid = top;
        return done;
      },
      10000,
      200
    ));
    await m('mouseReleased', to(g.h));
    const at = await A(`await wait(600); ${REAL_FRAMES} return jam.song.tracks.findIndex((t) => t.name === '${g.name}')`);
    return { ...g, mid, end, at };
  };
  const edge = { down: await edgeDrag(A.cdp, (h) => h - 4) };
  await A(`$('jam-popout').click(); await until(() => jamWin?.outerWidth > 0); await until(() => jamWin.getComputedStyle($('jam-popout')).display === 'none'); await wait(300)`);
  const popT = (await (await fetch(`http://127.0.0.1:${PA}/json`)).json()).find((t) => t.type === 'page' && t.title.startsWith('Jam room'));
  const popC = await connect(popT.webSocketDebuggerUrl.replace(/^ws:\/\/[^/]+/, `ws://127.0.0.1:${PA}`));
  edge.past = await edgeDrag(
    async (method, params) => (await popC.send(method, params)).result,
    (h) => h + 40
  );
  popC.close();
  await A(`const id = jam.song.id; jamWin.close(); await until(() => !jamWin && !$('jam-dialog').open); await openSong(id); await until(() => document.querySelectorAll('#jam-rows > [data-id]').length === 12);
    for (const t of jam.song.tracks.filter((t) => /^T\\d+$/.test(t.name))) send({ t: 'jam', do: 'deltrack', song: jam.song.id, track: t.id }); await until(() => jam.song.tracks.length === 1)`);
  await B(`await until(() => jam.song.tracks.length === 1)`);
  check(
    "jam track dragged to the window's edge (#722): the list scrolls down and it lands last; popped out, past its window's edge too; a song's first track has its grip once a second is added (#729)",
    grip729 && edge.down.end && edge.down.top === 0 && edge.down.mid > 0 && edge.down.at === 11 && edge.past.mid > 0 && edge.past.at === 11,
    JSON.stringify({ grip729, ...edge })
  );
  // #722 (the owner's case: a recorded region): one dragged (real mouse) to just inside the view's right edge scrolls the
  // timeline sideways, follows the view and lands past the old visible end, where the pointer is on the timeline (snapped
  // to a beat); dragged to the left edge (by the track heads) it scrolls back and lands at the start. Zoomed in 3 steps:
  // the song longer than the view; zoomed back after
  const clipAt = await A(`for (let i = 0; i < 3; i++) $('jam-zoom-in').click(); $('jam-tracks').scrollLeft = 0; await wait(200);
    const v = $('jam-tracks').getBoundingClientRect();
    return { right: v.right, left: v.left + headW(), pps: jam.pps, beat: beat(), start: jam.song.tracks[0].clips[0].start, wide: $('jam-tracks').scrollWidth > $('jam-tracks').clientWidth }`);
  const regionDrag = async (to, hold) => {
    const at = await A(
      `await wait(300); const r = $('jam-rows').querySelector('.jam-clip').getBoundingClientRect(); return { x: r.left + 40, y: r.top + r.height / 2, s0: $('jam-tracks').scrollLeft, start: jam.song.tracks[0].clips[0].start }`
    );
    const m = (type, x) => A.cdp('Input.dispatchMouseEvent', { type, x, y: at.y, button: 'left', buttons: type === 'mouseReleased' ? 0 : 1, clickCount: type === 'mouseMoved' ? 0 : 1 });
    await A(TIMER_FRAMES);
    await m('mousePressed', at.x);
    for (let i = 1; i <= 5; i++) await m('mouseMoved', at.x + ((to - at.x) * i) / 5);
    await A(hold); // held there: for a while (the view grows as the region goes), or until the view is back at its start
    await m('mouseReleased', to);
    const end = await A(
      `const s = jam.song.tracks[0].clips[0].start, view = $('jam-tracks').scrollLeft; await until(() => jam.song.tracks[0].clips[0].start !== s, 3000); ${REAL_FRAMES} return { view, start: jam.song.tracks[0].clips[0].start }`
    );
    const dx = ((to - at.x + end.view - at.s0) / clipAt.pps) * 48000; // where the pointer is on the timeline, from where it took the region
    return { ...at, ...end, want: Math.max(0, at.start + Math.round(dx / clipAt.beat) * clipAt.beat) };
  };
  const right = await regionDrag(clipAt.right - 4, 'await wait(800)');
  await A(`$('jam-tracks').scrollLeft = ${right.start} / 48000 * jam.pps - 400`); // the region in view again, mid-window
  const left = await regionDrag(clipAt.left + 4, `await until(() => $('jam-tracks').scrollLeft === 0)`);
  await A(`for (let i = 0; i < 3; i++) $('jam-zoom-out').click(); jam.sel.clear(); paintSel()`);
  check(
    "jam region (a recorded take) dragged to the view's right edge scrolls the timeline sideways and lands past the old visible end, under the pointer on the timeline; to the left edge it scrolls back and lands at the start (#722)",
    clipAt.wide && clipAt.start === 0 && right.view > 0 && right.start === right.want && right.start > ((clipAt.right - clipAt.left) / clipAt.pps) * 48000 && left.view === 0 && left.start === 0,
    JSON.stringify({ clipAt, right, left })
  );
  // Jam / Mix (#478, #693): alice's own view. Mix tints the song and works without dry takes; a dry take kept on her
  // computer (userData/dry/, the clip's dry field set here only) gets a Dry/Wet flip, and Dry plays that file (0.5 s, the
  // take 4 s); bob still hears the take; Jam puts everything back; X toggles them
  const dryWav = await A(`const w = wav16(Int16Array.from({ length: 24000 }, (_, i) => Math.sin(i / 7) * 9000), 48000); return btoa(String.fromCharCode(...new Uint8Array(w.buffer)))`);
  fs.mkdirSync(path.join(hostDir, 'dry'), { recursive: true });
  fs.writeFileSync(path.join(hostDir, 'dry', 'e2e-dry.wav'), Buffer.from(dryWav, 'base64'));
  const mixView = await A(`const c = jam.song.tracks[0].clips[0], on = (id) => $(id).getAttribute('aria-pressed'), r = {};
    const tint = () => $('jam-dialog').classList.contains('mixing'), x = () => $('jam-dialog').dispatchEvent(new KeyboardEvent('keydown', { key: 'x', bubbles: true }));
    r.jam = [on('jam-mode-jam'), on('jam-mode-mix'), tint()];
    $('jam-mode-mix').click(); r.mix = [on('jam-mode-jam'), on('jam-mode-mix'), tint(), !!document.querySelector('#jam-rows .jam-dry')];
    c.dry = { key: 'e2e-dry' }; jam.rows.clear(); renderSong(); // findDry asks main ('dry'), which finds the file
    const flip = () => document.querySelector('#jam-rows .jam-dry'); await until(flip); r.wet = [flip()?.textContent, flip()?.getAttribute('aria-pressed')];
    flip().click(); await until(() => flip()?.getAttribute('aria-pressed') === 'true'); r.dry = flip().textContent;
    const piece = heard(jam.song)[0][0]; r.plays = [piece.dryTake, (await bufferOf(piece)).length, (await bufferOf(c)).length];
    $('jam-mode-jam').click(); r.back = [on('jam-mode-jam'), !!flip(), heard(jam.song)[0][0].dryTake ?? null, mixFlips(), tint()];
    x(); r.x = [on('jam-mode-mix'), tint()]; x(); r.x.push(on('jam-mode-mix'), tint());
    delete c.dry; jam.dryHere.clear(); jam.rows.clear(); renderSong(); return r`);
  const bobMix = await B(`return [$('jam-mode-mix').getAttribute('aria-pressed'), !!document.querySelector('#jam-rows .jam-dry'), heard(jam.song)[0][0].dryTake ?? null]`);
  check(
    'jam Mix: the Jam / Mix switch is your own (bob stays in Jam); Mix tints the song, with no dry takes too; a take with its dry take here flips Wet/Dry and Dry plays that file; Jam puts it back; X toggles them',
    mixView.jam.join() === 'true,false,false' &&
      mixView.mix.join() === 'false,true,true,false' &&
      mixView.wet.join() === 'Wet,false' &&
      mixView.dry === 'Dry' &&
      mixView.plays.join() === `e2e-dry,24000,${48000 * 4}` &&
      mixView.back.join() === 'true,false,,,false' &&
      mixView.x.join() === 'true,true,false,false' &&
      bobMix.join() === 'false,false,',
    JSON.stringify({ mixView, bobMix })
  );
  // a take that won't download says so on the clip (not just the status line), and Retry loads it
  const failed = await B(`const c = jam.song.tracks[0].clips[0], key = jam.key;
    await window.pingFloyd.jamFile('forget', { clips: [c] }); jam.downloads.clear(); jam.buffers.clear(); jam.peaks.clear(); jam.key = 'wrong';
    jam.rows.clear(); renderSong(); await until(() => document.querySelector('.jam-clip-err'));
    const r = { text: document.querySelector('.jam-clip-err')?.textContent, label: document.querySelector('.jam-clip').getAttribute('aria-label'), retry: !!document.querySelector('.jam-retry') };
    jam.key = key; document.querySelector('.jam-retry')?.click(); await until(() => jam.peaks.has(c.blob) && !document.querySelector('.jam-clip-err, .jam-retry'));
    r.back = jam.peaks.has(c.blob) && !document.querySelector('.jam-clip-err, .jam-retry'); return r`);
  check(
    'jam: a take that fails to download says "Couldn\'t load: <why>" on the clip (and its label), and Retry loads it',
    /^Couldn't load: Join the room first/.test(failed.text) && /Couldn't load: Join the room first/.test(failed.label) && failed.retry && failed.back,
    JSON.stringify(failed)
  );
  // Move to Google Drive: only with a linked Drive (the app's own hosting has none: it refuses)
  const move = await A(`const r = { before: $('jam-move').hidden }; handle({ t: 'drive', linked: true }); // the room's status repaints the button
    r.shown = !$('jam-move').hidden; r.label = $('jam-move-go').textContent; $('jam-move-go').click();
    await until(() => !jam.moving && /Link a Google Drive/.test($('jam-status').textContent)); r.status = $('jam-status').textContent; r.after = $('jam-move-go').textContent;
    handle({ t: 'drive', linked: false }); r.hidden = $('jam-move').hidden; jamStatus(''); return r`);
  check(
    'jam: "Move 1 take to Google Drive" shows only with a linked Drive; the app\'s own hosting (no Drive) refuses the move',
    move.before && move.shown && move.label === 'Move 1 take to Google Drive' && /Link a Google Drive first/.test(move.status) && move.after === 'Move 1 take to Google Drive' && move.hidden,
    JSON.stringify(move)
  );
  await exportChecks(A);
  await dropChecks(A, hostDir);
  await midiChecks(A, hostDir);
  // any input records (no Low latency strip: the song plays in Web Audio on its own context, mapped to the mixer's by
  // output timestamps): a second strip whose
  // "mic" is a click the context makes (rtc.openInput patched for it), on a track + Track makes with it (armed in one step,
  // #719) alone, Record from bar 2 with a bar of count-in for ~2 s: the take lands there (bob sees it), starting its latency before the record point, the
  // click where it was played. The click's MediaStream round trip (out of the context and back in) adds its own few ms:
  // the check allows −10…+40 ms.
  // + Track with an input (#719): a new track, its Input that strip, armed; a track's Input chip, then an input in its menu
  await A(`window.armNew = async (i) => { const n = jam.song.tracks.length; $('jam-add-track').click();
      [...menu.querySelectorAll('button')].find((b) => b.getAttribute('aria-label') === stripName(i) + ', Audio track').click();
      await until(() => jam.song.tracks.length === n + 1 && jam.armed.has(jam.song.tracks[n].id)); return jam.song.tracks[n].id; };
    window.pickInput = (id, i) => { $('jam-rows').querySelector('.jam-row[data-id="' + id + '"] button.jam-route').click();
      [...menu.querySelectorAll('button')].find((b) => (b.getAttribute('aria-label') ?? b.textContent) === (i ? stripName(i) : 'No input')).click(); };
    window.armR = (id) => $('jam-rows').querySelector('.jam-row[data-id="' + id + '"] .jam-tog.r');
    window.bang = (id) => $('jam-rows').querySelector('.jam-row[data-id="' + id + '"] .jam-late')`);
  await A(`const n = jam.song.tracks.length, ctx = rtc.audio(), dest = ctx.createMediaStreamDestination(), real = rtc.openInput;
    dest.channelCount = 1; rtc.openInput = async (i) => (i.label === 'Click' ? dest.stream : real.call(rtc, i));
    rtc.inputs.push({ id: '', label: 'Click', name: 'Click', gain: 1, muted: false, send: true, channel: null }); await rtc.restartMic(); paintTransport();
    await until(() => recStrips().length === 2); const onto = await armNew(rtc.inputs[1]); paintTransport();
    const plus = [jam.routes.get(rtc.inputs[1]) === onto, armR(onto).getAttribute('aria-pressed'), !document.querySelector('#jam-arms, .jam-transport .jam-tog.r')]; // no R1 R2 in the transport
    if (jam.loop.on) $('jam-loop').click(); if (jam.punch.on) $('jam-punch').click(); jam.snap = true; seek(bar());
    $('jam-countin').value = '1'; $('jam-countin').dispatchEvent(new Event('change'));
    const r = { plus, armed: armedStrips().map((i) => i.name).join(), how: $('jam-how').textContent,
      warn: [$('jam-rec-why').textContent, bang(onto)?.title] };
    window.W = { n, ctx, dest, real, onto, r }`);
  if (process.env.SHOTS) {
    // SHOTS: the armed browser strip's amber ! on its R, and its popover (#645)
    await shots('e2e-jam-late');
    await A(`bang(W.onto).click(); await until(() => menu.matches(':popover-open')); await wait(300)`);
    await shots('e2e-jam-late-pop');
    await A(`menu.hidePopover()`);
  }
  const web = await A(`const { n, ctx, dest, real, onto, r } = W;
    bang(onto).click(); const fix = [...menu.querySelectorAll('button')].find((b) => b.textContent.includes('Set recording offset')); r.warn.push(menu.querySelector('.jam-late-why')?.textContent === r.warn[1], !!fix);
    fix?.click(); r.warn.push($('jam-settings-pop').matches(':popover-open') && $('jam-offset').matches(':focus')); $('jam-settings-pop').hidePopover();
    setMix([]); r.mix = [!!mixFlips()]; // Record goes back to Jam (#478)
    $('jam-rec').click(); await until(() => jam.rec?.state === 'recording', 15000); r.take = jam.rec.web?.[0]?.take; r.dry = jam.rec.web?.[0]?.dry; // Record a dry copy off (the default): no dry file (#477)
    r.mix.push(mixFlips(), $('jam-mode-jam').getAttribute('aria-pressed'), $('jam-mode-mix').disabled);
    // a 20 ms burst of 1 kHz at 0.5 (a lone sample may be smoothed on the MediaStream hop), timed as placeWeb maps the
    // contexts: stampOf, the app's, which falls back to currentTime when a (muted, fake) output reports no timestamp
    const at = jam.rec.at, buf = new AudioBuffer({ length: 960, sampleRate: 48000 }); buf.getChannelData(0).forEach((_, i, d) => { d[i] = 0.5 * Math.sin(2 * Math.PI * 1000 * i / 48000); });
    await wait(300); const click = new AudioBufferSourceNode(ctx, { buffer: buf }); click.connect(dest); const s = stampOf(jam.ctx), m = stampOf(ctx); // the mixer's time heard with the song's record point
    const when = m.contextTime + (s.performanceTime + (jam.rec.t0 - s.contextTime) * 1000 - m.performanceTime) / 1000 + 0.5; click.start(when); // 0.5 s past it
    r.ahead = Math.round((when - ctx.currentTime) * 1000); r.stamps = [s, m].map((x) => [Math.round(x.contextTime * 1000), Math.round(x.performanceTime)]);
    const probe = new AnalyserNode(ctx, { fftSize: 256 }), pb = new Float32Array(256); rtc.part(rtc.inputs[1]).pre.connect(probe); // did it reach the strip?
    const heard = setInterval(() => { probe.getFloatTimeDomainData(pb); if (r.strip === undefined && pb.some((x) => Math.abs(x) > 0.1)) r.strip = Math.round(ctx.currentTime * 1000 - when * 1000); }, 5);
    await until(() => $('jam-bar').textContent === 'count-in', 1000); r.counting = $('jam-bar').textContent; r.held = rtc.holds.has('rec'); // the bar's text follows on a frame
    // a room switch mid-take only asks to stop the take (no reload): the take records on and lands below
    switchRoom('elsewhere', ''); r.switchAsk = $('confirm-dialog').open ? $('confirm-text').textContent : ''; $('confirm-dialog').close(); r.stillRec = jam.rec?.state === 'recording';
    // pf-host's idle quit (its 'stopped') mid-take: this take has no pf-host part, so it records on (#465)
    gotJamEngine({ event: 'stopped' }); r.idleQuit = [jam.rec?.state, $('jam-status').textContent];
    await until(() => nowPos() > at + 2 * 48000, 8000); r.lat = Math.round(selfOf(rtc.part(rtc.inputs[1])) * 48000);
    jam.ctx.dispatchEvent(new Event('error')); r.failed = $('jam-status').textContent; // mid-take: the same context until the take ends (ctxOf's !jam.rec)
    const seen = new MutationObserver(() => (r.flew ||= document.querySelector('#jam-rows .jam-fly')?.getAttribute('aria-label'))); seen.observe($('jam-rows'), { childList: true, subtree: true }); // its ghost on the way up (#643)
    $('jam-rec').click(); clearInterval(heard); await until(() => jam.song.tracks[n]?.clips.length && !jam.uploading.size, 20000); seen.disconnect(); r.flown = !document.querySelector('#jam-rows .jam-fly');
    const c = jam.song.tracks[n]?.clips[0], d = c && (await bufferOf(c)).getChannelData(0), k = d ? d.findIndex((x) => Math.abs(x) > 0.1) : -1;
    r.peak = d ? [Math.round(100 * d.reduce((p, x) => Math.max(p, Math.abs(x)), 0)) / 100, k, c.in] : null; // [peak, its first index over 0.1, the pass's in]
    Object.assign(r, { at, ext: c?.ext, start: c?.start, length: c?.length, by: c?.by, clickAt: c && c.start + k - c.in, tracks: jam.song.tracks.length, status: $('jam-status').textContent, lock: $('jam-lock').textContent, rec: !!jam.rec, after: rtc.holds.has('rec') });
    // a take with a pf-host part (pf-host on as it began, or pf-host's clock for a browser strip) still ends on it, saying so
    r.pfEnds = [{ host: true }, { clock: [] }].map((part) => { jam.rec = { state: 'recording', started: true, ...part }; gotJamEngine({ event: 'stopped' }); const out = [!!jam.rec, $('jam-status').textContent]; jamStatus(''); return out; });
    // the interface unplugged (pf-host's closed: it punched the take out, take.done follows): says so, and again once the take is saved (#595)
    jam.rec = { state: 'recording', started: true, host: true }; gotJamEngine({ event: 'closed' }); r.unplugged = [!!jam.rec, $('jam-status').textContent];
    // a mixed take: the browser strips' takes land at closed, pf-host's at take.done while the first still upload (saveTake's lines)
    let go1, go2; const web1 = { webDone: new Promise((y) => (go1 = y)) }, pf1 = { webDone: new Promise((y) => (go2 = y)) };
    const a = landTakes(web1, []); jamStatus('Uploading your take…'); const b = landTakes(pf1, []); go1([]); await a; jamStatus(''); go2([]); await b;
    r.unplugged.push($('jam-status').textContent, jam.landing, jam.said); jamStatus('');
    // then Play plays (a friend: nothing played after a take until a restart): the playhead moves and the song's output
    // has sound; again after its context's output failed (Chromium's error; closed here: a context that never plays again)
    const plays = async () => { seek(0); $('jam-play').click(); await wait(300); const a = new AnalyserNode(jam.ctx, { fftSize: 2048 }), d = new Float32Array(2048); jam.master.connect(a);
      let peak = 0; const p0 = nowPos(); for (let k = 0; k < 8; k++) { await wait(100); a.getFloatTimeDomainData(d); d.forEach((x) => { peak = Math.max(peak, Math.abs(x)); }); }
      const out = [Math.round(nowPos() - p0), Math.round(peak * 100) / 100, $('jam-play').getAttribute('aria-label')]; if (jamPlaying()) $('jam-play').click(); jam.master.disconnect(a); return out; };
    r.plays = await plays(); const dead = jam.ctx; dead.dispatchEvent(new Event('error')); await dead.close(); r.replays = [...await plays(), jam.ctx !== dead && jam.ctx.state];
    armR(onto).click(); r.unwarn = [$('jam-rec-why').textContent, !!bang(onto)]; // its R off: its warning goes (the default, the fake mic, may have its own)
    rtc.inputs.pop(); rtc.openInput = real; await rtc.restartMic(); jam.armed.clear(); seek(0); paintTransport(); return r`);
  const webSeen = await B(`return { tracks: await until(() => jam.song?.tracks.length === ${web.tracks} && jam.song.tracks.at(-1).clips.length) }`);
  const want = web.at + 24000 - web.lat;
  check(
    'jam: a browser strip (no Low latency) records: + Track with it makes a track armed with it as its Input (no R1 R2 in the transport), alone, a bar of count-in, a room switch mid-take only asks to stop it, its output failing mid-take says so (press Stop, then Play) and the take still lands, ~2 s land as a WAV on that track for bob, the click 0.5 s past the record point placed there less its latency',
    web.plus?.join() === 'true,true,true' &&
      web.armed === 'Click' &&
      /^Stop recording\?/.test(web.switchAsk) &&
      web.stillRec &&
      /placed from what the browser reports/.test(web.how) &&
      web.counting === 'count-in' &&
      web.held &&
      web.ext === 'wav' &&
      web.by === 'alice' &&
      Math.abs(web.start - (web.at - web.lat)) <= 48 &&
      web.length > 1.9 * 48000 &&
      web.length < 2.6 * 48000 &&
      web.peak?.[1] >= 0 &&
      web.clickAt - want >= -480 &&
      web.clickAt - want <= 1920 &&
      web.failed === "The song's output stopped: press Stop, then Play." &&
      web.status === '' &&
      web.lock === '' &&
      !web.rec &&
      !web.after &&
      webSeen.tracks,
    JSON.stringify({ ...web, want })
  );
  check(
    'jam: a browser strip with Record a dry copy off (the default) records no dry file',
    !!web.take && web.dry === false && ![path.join('takes', `${web.take}-dry.wav`), path.join('dry', `${web.take}.wav`)].some((f) => fs.existsSync(path.join(hostDir, f))),
    JSON.stringify({ take: web.take, dry: web.dry })
  );
  check(
    "jam: pf-host's idle quit ('stopped') mid browser-only take leaves it recording and it lands whole; a take with a pf-host part (pf-host on as it began, or its clock) still ends, saying the engine stopped; an unplugged interface (closed) is named, and still after the take is saved",
    web.idleQuit?.[0] === 'recording' &&
      !/engine stopped/.test(web.idleQuit[1]) &&
      web.length > 1.9 * 48000 &&
      web.pfEnds?.every(([rec, said]) => !rec && /^The low latency engine stopped while you recorded/.test(said)) &&
      web.unplugged?.[0] === false &&
      /^Your interface stopped while you recorded/.test(web.unplugged[1]) &&
      web.unplugged[2] === web.unplugged[1] &&
      web.unplugged[3] === 0 &&
      web.unplugged[4] === '',
    JSON.stringify({ idleQuit: web.idleQuit, length: web.length, pfEnds: web.pfEnds, unplugged: web.unplugged })
  );
  check(
    'jam: the browser take showed as a ghost on its track while it uploaded (#643), gone once it landed',
    /^Your take, (uploading|waiting)/.test(web.flew ?? '') && web.flown,
    JSON.stringify({ flew: web.flew, flown: web.flown })
  );
  check('jam Mix: Record goes back to Jam, and Mix waits for the take (a take is recorded against the song as everyone hears it)', web.mix?.join() === 'true,,true,true', JSON.stringify(web.mix));
  const played = ([moved, peak, label, fresh = 'running']) => moved > 0.5 * 48000 && peak > 0.05 && label === 'Stop' && fresh === 'running';
  check(
    "jam: after the browser take, Play plays (the playhead moves, the song has sound); after the song's output fails (its context's error), Play plays on a new one",
    played(web.plays ?? []) && played(web.replays ?? []),
    JSON.stringify({ plays: web.plays, replays: web.replays })
  );
  check(
    "jam: an armed strip without Low latency gets an amber ! on its track's R (never blocking, no words in the toolbar); its popover says why and Set recording offset opens ⚙ on it; disarmed, the ! goes",
    web.warn[0] === '' &&
      /^Recording from Click through the browser: timing is about ±10 ms; set the Recording offset in ⚙ if takes sound early or late\.$/.test(web.warn[1]) &&
      web.warn.slice(2).every(Boolean) &&
      !/Click/.test(web.unwarn[0]) &&
      !web.unwarn[1],
    JSON.stringify({ warn: web.warn, unwarn: web.unwarn })
  );
  await A(`send({ t: 'jam', do: 'deltrack', song: jam.song.id, track: jam.song.tracks.at(-1).id }); await until(() => jam.song.tracks.length === ${web.tracks} - 1)`); // the later checks count tracks
  // a gated strip with Record a dry copy on records a dry take too (#477): its "mic" a quiet hum (−40 dBFS, under the gate's −30 dB: it stays shut)
  // and 0.2 s of a loud tone that opens it. The dry file (takes/<take>-dry.wav, moved to dry/<take>.wav as the take is kept, #512; the clip names it by dry.key) has the hum; the
  // take (in the cache once uploaded) is silent before the tone; both are the same length and rate, and mid-tone (the gate
  // open at unity, the flat EQ's rounding aside) they're the same samples (a frame off would differ by ~0.06): one worklet, the same blocks
  const gated = await A(`const n = jam.song.tracks.length, ctx = rtc.audio(), dest = ctx.createMediaStreamDestination(), real = rtc.openInput;
    dest.channelCount = 1; rtc.openInput = async (i) => (i.label === 'Gated' ? dest.stream : real.call(rtc, i));
    const hum = new OscillatorNode(ctx, { frequency: 440 }); hum.connect(new GainNode(ctx, { gain: 0.01 })).connect(dest); hum.start();
    rtc.inputs.push({ id: '', label: 'Gated', name: 'Gated', gain: 1, muted: false, send: true, channel: null, gate: true, threshold: -30, recordDry: true }); await rtc.restartMic(); paintTransport();
    await until(() => recStrips().length === 2); await armNew(rtc.inputs[1]);
    seek(bar()); $('jam-rec').click(); await until(() => jam.rec?.state === 'recording', 15000);
    const w = jam.rec.web?.[0], r = { processed: rtc.processed(rtc.inputs[1]), dry: w?.dry, take: w?.take };
    const tone = new OscillatorNode(ctx, { frequency: 1000 }); tone.connect(new GainNode(ctx, { gain: 0.5 })).connect(dest); tone.start(ctx.currentTime + 0.3); tone.stop(ctx.currentTime + 0.5);
    await until(() => nowPos() > jam.rec.at + 0.3 * 48000, 8000);
    $('jam-rec').click(); await until(() => jam.song.tracks[n]?.clips.length && !jam.uploading.size, 20000);
    const c = jam.song.tracks[n]?.clips[0]; Object.assign(r, { blob: c?.blob, ext: c?.ext, key: c?.dry?.key, status: $('jam-status').textContent });
    // the switch in each strip's settings, off by default, saved with the input; on with nothing processed (Input 1), a line says the copy sounds the same
    $('mixer').showModal(); await fillDevices(); const box = (k) => $('mixer').querySelector('[aria-label="Input ' + k + ' record a dry copy"]'), same = (k) => !box(k)?.closest('.pop-body').querySelector('.dry-same').hidden;
    r.toggle = [box(1)?.checked, same(1), box(2)?.checked, same(2)]; box(1).click(); r.on1 = [same(1), JSON.parse(localStorage.inputs)[0]?.recordDry]; box(1).click(); r.off1 = [same(1), rtc.inputs[0].recordDry]; $('mixer').close();
    r.tracks = jam.song.tracks.length; hum.stop(); rtc.inputs.pop(); rtc.openInput = real; await rtc.restartMic(); jam.armed.clear(); seek(0); paintTransport(); return r`);
  const wav = (f) => {
    if (!fs.existsSync(f)) return null;
    const b = fs.readFileSync(f),
      ch = b.readUInt16LE(22);
    return { ch, rate: b.readUInt32LE(24), n: (b.length - 44) / (3 * ch), x: (i) => b.readIntLE(44 + i * ch * 3, 3) / 8388607 };
  };
  const W = wav(path.join(hostDir, 'jam-cache', `${gated.blob}.wav`)),
    D = gated.take && wav(path.join(hostDir, 'dry', `${gated.take}.wav`));
  if (D) {
    const k = Array.from({ length: D.n }, (_, i) => i).find((i) => Math.abs(D.x(i)) > 0.3) ?? -1,
      span = (a, b) => Array.from({ length: Math.max(0, b - a) }, (_, i) => a + i),
      peak = (f, a, b) => Math.round(1000 * span(a, b).reduce((p, i) => Math.max(p, Math.abs(f.x(i))), 0)) / 1000;
    Object.assign(gated, {
      k,
      lengths: [W?.n, D.n],
      rates: [W?.rate, D.rate],
      hum: [peak(D, k - 4800, k - 480), W && peak(W, 0, k - 480)],
      same: !!W && k > 0 && span(k + 2400, k + 2880).every((i) => Math.abs(W.x(i) - D.x(i)) < 1e-4)
    });
  }
  check(
    "jam: a gated browser strip's take keeps a dry file beside it, before the gate: the hum the gate shut out is in it, and it's the take's length and rate, sample for sample where the gate is open",
    gated.processed &&
      gated.dry &&
      gated.key === gated.take &&
      gated.ext === 'wav' &&
      gated.status === '' &&
      gated.lengths?.[0] === gated.lengths[1] &&
      gated.lengths[1] > 48000 &&
      gated.rates?.[0] === gated.rates[1] &&
      gated.k > 4800 &&
      gated.hum[0] > 0.005 &&
      gated.hum[0] < 0.02 &&
      gated.hum[1] === 0 &&
      gated.same,
    JSON.stringify(gated)
  );
  check(
    "jam: Record a dry copy is in each strip's settings, off by default, saved with the input; on with neither Strong nor the gate, one line says the copy sounds the same as the take",
    JSON.stringify(gated.toggle) === '[false,false,true,false]' && JSON.stringify(gated.on1) === '[true,true]' && gated.off1?.[0] === false && gated.off1[1] == null, // undefined comes back null
    JSON.stringify({ toggle: gated.toggle, on1: gated.on1, off1: gated.off1 })
  );
  await A(`send({ t: 'jam', do: 'deltrack', song: jam.song.id, track: jam.song.tracks.at(-1).id }); await until(() => jam.song.tracks.length === ${gated.tracks} - 1)`); // the later checks count tracks
  // a lone fake mic (sent direct: the take records a clone of its track, enabled while the take mutes it in voice) records
  // ~3 s; halfway its gate goes on (threshold −100 dB: always open), so the mix is rebuilt and the take follows the new part
  // (retapRec): both halves of the take have the mic's beeps (RMS over −60 dBFS)
  const lone = await A(`const n = jam.song.tracks.length; jam.armed.clear(); paintTransport(); seek(bar()); // nothing armed: onto a new track
    const r = { inputs: rtc.inputs.length, direct: rtc.micDirect };
    $('jam-rec').click(); await until(() => jam.rec?.state === 'recording', 15000); const rec = jam.rec, at = rec?.at;
    await until(() => nowPos() > at + 1.5 * 48000, 8000); const was = rtc.part(rtc.inputs[0]);
    Object.assign(rtc.inputs[0], { gate: true, threshold: -100 }); await rtc.restartMic(); r.rebuilt = rtc.part(rtc.inputs[0]) !== was;
    await until(() => nowPos() > at + 3 * 48000, 8000);
    // Stop only our own take: one already ended (pf-host's idle 'stopped' ends it, #437) must not have Record start another
    r.own = !!rec && jam.rec === rec; if (r.own) $('jam-rec').click(); await until(() => !jam.rec && jam.song.tracks.length === n + 1 && !jam.uploading.size, 20000);
    const c = jam.song.tracks[n]?.clips[0], d = c && (await bufferOf(c)).getChannelData(0).subarray(c.in, c.in + c.length);
    const rms = (x) => Math.round(10 * Math.log10(x.reduce((s, v) => s + v * v, 0) / x.length + 1e-12));
    Object.assign(r, { length: c?.length, halves: d ? [rms(d.subarray(0, d.length >> 1)), rms(d.subarray(d.length >> 1))] : null, status: $('jam-status').textContent, tracks: jam.song.tracks.length });
    rtc.inputs[0].gate = false; delete rtc.inputs[0].threshold; await rtc.restartMic(); seek(0); paintTransport(); return r`);
  check(
    'jam: with nothing armed a lone mic (sent direct) records from the browser onto a new track, and a rebuild mid-take (its gate on) keeps recording: both halves have sound',
    lone.inputs === 1 && lone.direct && lone.own && lone.rebuilt && lone.length > 2.5 * 48000 && lone.halves?.every((db) => db > -60) && lone.status === '',
    JSON.stringify(lone)
  );
  await A(`send({ t: 'jam', do: 'deltrack', song: jam.song.id, track: jam.song.tracks.at(-1).id }); await until(() => jam.song.tracks.length === ${lone.tracks} - 1)`); // the later checks count tracks
  // Bluetooth (#534): a mic labelled as AirPods shows the hint on Record once (saved), never on the next take; each take cancelled while it starts
  const bt = await A(`const keep = state.devices, said = () => $('jam-status').textContent, r = {}; delete localStorage.jamBtHint;
    const id = rtc.inputs[0].id || 'default'; // only its listed name changes: the mic itself stays, for the mix record() rebuilds
    state.devices = [...keep.filter((d) => d.kind !== 'audioinput' || d.deviceId !== id), { kind: 'audioinput', deviceId: id, label: 'AirPods Pro (Bluetooth)' }];
    const take = async () => { $('jam-rec').click(); const s = said(); if (jam.rec) $('jam-rec').click(); await until(() => !jam.rec, 10000); return s; }; // the hint comes before record()'s first await: Cancel follows at once
    r.first = await take(); r.link = $('jam-status').querySelector('a')?.href; r.saved = localStorage.jamBtHint; r.second = await take();
    state.devices = keep; delete localStorage.jamBtHint; jamStatus(''); paintTransport(); return r`);
  check(
    'jam: a Bluetooth-looking mic shows the Bluetooth hint on Record once, with the README link',
    /^Bluetooth adds delay: use wired headphones or Low latency for recording/.test(bt.first) && /#how-to-record$/.test(bt.link ?? '') && bt.saved === '1' && !/Bluetooth/.test(bt.second),
    JSON.stringify(bt)
  );
  // Measure (⚙): an input whose other end isn't listed says to set the offset by hand; a made-up cable (its other end a real
  // output, renamed) plays its clicks, and with its input silent (a test copy is muted anyway) says none came back, keeping the offset
  const measure = await A(`const keep = { devices: state.devices, open: rtc.openInput, label: rtc.inputs[0].label, id: rtc.inputs[0].id }, said = () => $('jam-measure-said').textContent;
    jam.armed.clear(); const key = 'jamOffset:CABLE Output (VB-Audio Virtual Cable) (browser)'; localStorage[key] = 7;
    Object.assign(rtc.inputs[0], { id: 'made-up-cable', label: 'CABLE Output (VB-Audio Virtual Cable)' });
    const outs = (await navigator.mediaDevices.enumerateDevices()).filter((d) => d.kind === 'audiooutput' && !['default', 'communications'].includes(d.deviceId));
    state.devices = [{ kind: 'audioinput', deviceId: 'made-up-cable', label: 'CABLE Output (VB-Audio Virtual Cable)' }];
    await $('jam-measure').onclick(); const r = { none: said(), outs: outs.length };
    if (outs[0]) {
      state.devices.push({ kind: 'audiooutput', deviceId: outs[0].deviceId, label: 'CABLE Input (VB-Audio Virtual Cable)' });
      const quiet = new AudioContext(); rtc.openInput = async () => quiet.createMediaStreamDestination().stream; // silence: nothing comes back
      const run = $('jam-measure').onclick(); r.busy = $('jam-measure').disabled; await run; quiet.close();
      Object.assign(r, { back: said(), kept: localStorage[key], free: !$('jam-measure').disabled });
    }
    rtc.openInput = keep.open; state.devices = keep.devices; Object.assign(rtc.inputs[0], { id: keep.id, label: keep.label }); delete localStorage[key]; return r`);
  check(
    "jam: Measure says to set the offset by hand when the input's other end isn't listed; listed, it plays its clicks and, none coming back, says so and keeps the offset",
    /has no other end listed as an output, so it can't be measured: set the offset by hand/.test(measure.none) &&
      (!measure.outs || (measure.busy && /^No click came back on CABLE Output/.test(measure.back) && measure.kept === '7' && measure.free)),
    JSON.stringify(measure)
  );
  if (!(await A('return rtc.nativeOk'))) return console.log(notBuilt('jam recording'));

  // alice's strip becomes a Guitar (the null device): the song now plays through pf-host
  const guitar = await A(`$('mixer').showModal(); $('mixer').querySelector('[aria-label="Input 1 low latency"]').click();
    await rtc.rebuilding; $('mixer').close(); await until(() => !$('jam-rec').disabled);
    $('jam-play').click(); await until(() => jam.eng?.playing && nowPos() > 48000 * 0.5); const r = { users: rtc.nativeUsers, loaded: jam.eng?.loaded === jam.song.id, pos: Math.round(nowPos()), label: $('jam-play').getAttribute('aria-label') };
    $('jam-play').click(); await until(() => !jam.eng?.playing); r.stopped = !jam.eng?.playing; r.how = $('jam-how').textContent; return r`);
  check(
    'jam: with a Guitar strip the song plays through pf-host (its track bus: the interface and the call), and Record is on',
    guitar.users > 0 && guitar.loaded && guitar.pos > 24000 && guitar.label === 'Stop' && guitar.stopped && /onto a new track/.test(guitar.how),
    JSON.stringify(guitar)
  );
  // Mix (#479, #693), with no dry takes: every track gets its own pf-host strip (input 128 + the track) and an insert column
  // in its header; a new rack is empty (no amp) and plays the track as recorded, its level moving on Play; an insert added
  // shows in the column and its dot bypasses it in pf-host; ⋯ opens the whole rack; the console view shows the mixer's
  // .strip per track (#738), one height, no controls overlapping; back in Jam they go
  // #733: the song header lays out so nothing overlaps: no two of its controls' boxes cross and none runs out of it, at
  // these window widths, with a long song name (the input's own text clips)
  const headFit = async () => {
    const bad = [];
    await A(`$('jam-name').value = 'W'.repeat(40)`);
    for (const width of [1780, 1440, 1200, 900]) {
      await A.cdp('Emulation.setDeviceMetricsOverride', { width, height: 900, deviceScaleFactor: 1, mobile: false });
      bad.push(
        ...(await A(`await wait(100); const h = document.querySelector('.jam-head').getBoundingClientRect(), cross = (a, b) => a.left < b.right - 0.5 && b.left < a.right - 0.5 && a.top < b.bottom - 0.5 && b.top < a.bottom - 0.5;
        const r = [...document.querySelectorAll('.jam-head :is(input, button, .jam-note)')].filter((x) => x.checkVisibility()).map((x) => [x.id || x.className, x.getBoundingClientRect()]);
        return r.flatMap(([n, a], i) => [...(a.left < h.left - 0.5 || a.right > h.right + 0.5 ? [n + ' out'] : []), ...r.slice(i + 1).filter(([, b]) => cross(a, b)).map(([m]) => n + '/' + m)]).map((x) => '${width}: ' + x)`))
      );
    }
    await A.cdp('Emulation.clearDeviceMetricsOverride');
    await A(`renderSong()`);
    return bad;
  };
  // #745: at each track height (S M L XL) no two of a track head's controls cross and none leaves it (Mix: its inserts, a
  // count chip at S); the PR's screenshots of each
  const trackFit = async (view) => {
    const bad = {};
    for (const k of ['S', 'M', 'L', 'XL']) {
      bad[k] =
        await A(`document.querySelector('.jam-heights input[value="${k}"]').click(); await wait(150); const cross = (a, b) => a.left < b.right - 0.5 && b.left < a.right - 0.5 && a.top < b.bottom - 0.5 && b.top < a.bottom - 0.5;
        return [...$('jam-rows').querySelectorAll('.jam-head-cell')].flatMap((cell) => { const h = cell.getBoundingClientRect(), r = [...cell.querySelectorAll('input, button, [role="slider"], .jam-in')].filter((x) => x.checkVisibility() && !x.parentElement.closest('button')).map((x) => [x.getAttribute('aria-label') || x.className, x.getBoundingClientRect()]);
          return [...(h.height === { S: 56, M: 96, L: 150, XL: 215 }['${k}'] ? [] : ['height ' + h.height]), ...r.flatMap(([n, a], i) => [...(a.left < h.left - 0.5 || a.right > h.right + 0.5 || a.top < h.top - 0.5 || a.bottom > h.bottom + 0.5 ? [n + ' out'] : []), ...r.slice(i + 1).filter(([, b]) => cross(a, b)).map(([m]) => n + '/' + m)])]; })
          .concat('${k}' === 'S' && jam.song.tracks.some((t) => jam.racks['jam-' + jam.song.id + '-' + t.id]?.rack) && !$('jam-rows').querySelector('.jam-ins-n') ? ['no count chip'] : [])`);
      await shots(`e2e-jam-${view}-height-${k}`);
    }
    await A(`document.querySelector('.jam-heights input[value="M"]').click()`);
    return Object.fromEntries(Object.entries(bad).filter(([, v]) => v.length));
  };
  await A(`renderSong()`);
  const fitJam = await headFit();
  const tallJam = await trackFit('jam');
  check('jam track heights (#745), Jam: at S, M, L and XL every track head is that tall and no two of its controls overlap or leave it', !Object.keys(tallJam).length, JSON.stringify(tallJam));
  await shots('e2e-jam-view'); // Jam: the switch
  // #772 (h): the jam menus (a take's, a track's ⋯ with Height ▸, + Track) have an icon on every row (a choice's: its ✓
  // slot), their keys on the right, and Delete in red; Height ▸ sets S, M, L and XL (at S the head's hidden controls join)
  const MENU = `const open = () => menu.matches(':popover-open') && menu, rows = (m) => [...m.querySelectorAll('button')].filter((b) => b.closest('[role="menu"]') === m);
    const say = (m) => rows(m).map((b) => (b.querySelector(':scope > .jam-menu-ic .icon') || b.role === 'menuitemradio' ? '' : '?') + (b.classList.contains('danger') && getComputedStyle(b).color !== getComputedStyle(rows(m)[0]).color ? '!' : '') + b.querySelector('.jam-menu-txt').textContent + (b.dataset.hint ? '[' + b.dataset.hint + ']' : '')).join('|');
    const dots = () => [...$('jam-rows').querySelectorAll('.jam-row')].find((r) => r.dataset.id === String(jam.song.tracks.find((t) => t.clips.some(mine)).id)).querySelector('.jam-dots');
    const height = async () => { dots().click(); await until(open); const h = rows(menu).find((b) => b.querySelector('.jam-menu-txt').textContent === 'Height'); h.click(); await until(() => menu.sub?.matches(':popover-open')); return h; };`;
  const jamMenus = await A(`${MENU} const t = jam.song.tracks.find((x) => x.clips.some(mine)), c = t.clips.find(mine), r = {};
    seek(c.start + Math.round(beat())); [...$('jam-rows').querySelectorAll('.jam-clip')].find((b) => b.dataset.f === 'clip-' + c.id).dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true }));
    await until(open); r.clip = say(menu); menu.hidePopover();
    r.sizes = {}; for (const k of ['S', 'M', 'L', 'XL']) { await height(); const tick = rows(menu.sub).find((b) => b.textContent === k); r.sub = say(menu.sub); tick.click(); await wait(150);
      dots().click(); await until(open); r.sizes[k] = [dots().closest('.jam-row').dataset.h, rows(menu).find((b) => b.dataset.hint && b.textContent === 'Height')?.dataset.hint, say(menu)].join(' '); menu.hidePopover(); }
    await height(); rows(menu.sub).find((b) => b.textContent === "All tracks' height").click(); await wait(150);
    $('jam-add-track').click(); await until(open); r.add = say(menu); menu.hidePopover(); seek(0);
    r.ll = [recStrips().filter((i) => rtc.part(i)?.native).length, r.add.split('[⚡ LL]').length - 1].join(); return r`);
  check(
    "jam menus (#772 h): a take's, a track's ⋯ and + Track's rows each have an icon (a choice its ✓ slot) and their keys on the right; Delete is red; ⋯ > Height ▸ sets S, M, L and XL, its size the row's hint; ⚡ LL on Low latency inputs",
    /^Move to the playhead\|Split at the playhead\[S\]\|.*Gain…\|Fades…\|Add note\[N\]\|!Delete take\[Del\]$/.test(jamMenus.clip) &&
      !/\?/.test(jamMenus.clip + jamMenus.sub + JSON.stringify(jamMenus.sizes) + jamMenus.add) &&
      jamMenus.sub.startsWith('S|M|L|XL|') &&
      /Fit all tracks\[Shift\+Z\]$/.test(jamMenus.sub) &&
      ['S', 'M', 'L', 'XL'].every((k) => jamMenus.sizes[k].startsWith(`${k} ${k} `) && /!Delete track/.test(jamMenus.sizes[k])) &&
      /EQ…\|Mono/.test(jamMenus.sizes.S) &&
      !/EQ…/.test(jamMenus.sizes.M) &&
      /Keys\|Bass\|Pad\|Drums$/.test(jamMenus.add) &&
      !/\(instrument\)/.test(jamMenus.add) &&
      jamMenus.ll.split(',')[0] === jamMenus.ll.split(',')[1], // ⚡ LL on each Low latency input (#645)
    JSON.stringify(jamMenus)
  );
  if (process.env.SHOTS) {
    await A.cdp('Input.dispatchMouseEvent', { type: 'mouseMoved', x: 1, y: 1 }); // off the menus: a row under the pointer is lit, and closes a submenu
    const at = (sel) =>
      `const b = ${sel}, q = b.getBoundingClientRect(); b.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: q.left + 40, clientY: q.top + 20 })); await until(open); await wait(300)`;
    await A(
      `${MENU} const c = jam.song.tracks.find((x) => x.clips.some(mine)).clips.find(mine); seek(c.start + Math.round(beat())); ${at(`[...$('jam-rows').querySelectorAll('.jam-clip')].find((b) => b.dataset.f === 'clip-' + c.id)`)}`
    );
    await shots('e2e-jam-clip-menu');
    await A(`${MENU} menu.hidePopover(); await height(); await wait(300)`);
    await shots('e2e-jam-track-menu');
    await A(`${MENU} menu.hidePopover(); $('jam-add-track').click(); await until(open); await wait(300)`);
    await shots('e2e-jam-add-menu');
    await A(`menu.hidePopover(); seek(0)`);
  }
  const mix = await A(`$('jam-mode-mix').click(); await jam.queue; await until(() => Object.keys(jam.racks).length, 8000);
    const t = jam.song.tracks.find((x) => x.clips.length), key = 'jam-' + jam.song.id + '-' + t.id, row = () => $('jam-rows').children[jam.song.tracks.indexOf(t)];
    const r = { tracks: jam.song.tracks.length, racks: Object.keys(jam.racks).length, cols: $('jam-rows').querySelectorAll('.jam-ins').length, wide: $('jam-dialog').classList.contains('racks') };
    const rk = jam.racks[key]?.rack; r.empty = [rk?.ampOn, rk?.pre.length, rk?.post.length, row().querySelectorAll('.jam-ins .slot').length].join();
    $('jam-play').click(); r.level = await until(() => (nativeState.levels?.[key]?.peak ?? -100) > -80, 8000); $('jam-play').click(); await until(() => !jam.eng?.playing);
    await rackDo(trackRack(t), 'add', { side: 'post', index: 0, uid: 'builtin:compressor' }); await until(() => row().querySelector('.jam-ins .slot'));
    r.slot = row().querySelector('.jam-ins .slot-name').textContent; row().querySelector('.jam-ins .slot-led').click(); r.bypass = await until(() => jam.racks[key].rack.post[0]?.bypass === true, 8000);
    row().querySelector('.jam-ins-rack').click(); r.pop = rackPop.matches(':popover-open') && /Compressor/.test(rackPop.textContent); rackPop.hidePopover(); return r`);
  // SHOTS: the track's whole rack, and the effect picker its + opens (#772 g)
  if (process.env.SHOTS) {
    await A(`$('jam-rows').querySelector('.jam-ins-rack').click(); await until(() => rackPop.matches(':popover-open'), 3000); await wait(400)`);
    await shots('e2e-jam-rack');
    await A(`rackPop.querySelector('[aria-label="Add an effect after the amp"]').click(); await until(() => fx.list, 10000); await wait(400)`);
    await shots('e2e-jam-fx');
    await A(`$('fx-dialog').close(); await wait(200); rackPop.matches(':popover-open') && rackPop.hidePopover()`);
  }
  // #772 (g): no <select> in a track's rack: the amp is a picker row; an insert is added, swapped (its ⋯ Replace…) and
  // bypassed (its lamp) through the effect picker, whose rows have an icon and a second line; an insert's row says where it's from
  const rackPick = await A(`const t = jam.song.tracks.find((x) => x.clips.length), key = 'jam-' + jam.song.id + '-' + t.id, rk = () => jam.racks[key].rack, n = rk().post.length, r = { rows: [] };
    const open = async () => { if (!rackPop.matches(':popover-open')) $('jam-rows').children[jam.song.tracks.indexOf(t)].querySelector('.jam-ins-rack').click(); await until(() => rackPop.matches(':popover-open'), 3000); };
    const choose = async (name) => { await until(() => fx.list && $('fx-dialog').open, 10000); const b = $('fx-list').querySelector(\`[aria-label="Add \${name}"]\`); r.rows.push(!!b?.querySelector('.ui-ic .icon') && b.querySelector('small')?.textContent); b.click(); };
    await open(); r.selects = rackPop.querySelectorAll('select').length; r.amp = rackPop.querySelector('.amp-slot .ui-picker')?.getAttribute('role');
    rackPop.querySelector('[aria-label="Add an effect after the amp"]').click(); await choose('EQ'); await until(() => rk().post.length === n + 1, 10000);
    await open(); r.added = rk().post.map((s) => s.name).join(); r.from = rackPop.querySelectorAll('.rack .slot')[n]?.querySelector('.slot-name small')?.textContent;
    rackPop.querySelector('[aria-label="EQ options"]').click(); await until(() => rackPop.querySelector('.slot-pop:popover-open'), 3000);
    r.menu = [...rackPop.querySelectorAll('.slot-pop:popover-open [role="menuitem"]')].map((b) => b.textContent + (b.querySelector('.icon') ? '' : ' (no icon)')).join('|');
    rackPop.querySelector('[aria-label="Replace EQ"]').click(); await choose('Reverb'); await until(() => rk().post.length === n + 1 && rk().post[n].name === 'Reverb', 10000);
    await open(); r.swapped = rk().post.map((s) => s.name).join();
    rackPop.querySelector('[aria-label="Reverb on"]').click(); r.bypass = await until(() => rk().post[n].bypass === true, 8000);
    await until(() => rackPop.querySelector('[aria-label="Reverb on"]')?.getAttribute('aria-pressed') === 'false', 3000);
    r.off = !!rackPop.querySelectorAll('.rack .slot')[n]?.classList.contains('off'); r.selects += rackPop.querySelectorAll('select').length;
    await rackDo(trackRack(t), 'remove', { slot: rk().post[n].slot }); rackPop.matches(':popover-open') && rackPop.hidePopover(); return r`);
  check(
    "jam Mix rack (#772 g): no <select> in it, the amp a picker row; add, swap (⋯ Replace…) and bypass an insert through the effect picker (rows with an icon and a second line); the ⋯ is the one menu's look",
    rackPick.selects === 0 &&
      rackPick.amp === 'combobox' &&
      rackPick.added === 'Compressor,EQ' &&
      rackPick.from === 'Built in' &&
      rackPick.menu === 'Replace…|Move up|Move to PRE|Remove' &&
      rackPick.rows.join() === 'Low, mid, high,Puts it in a room' &&
      rackPick.swapped === 'Compressor,Reverb' &&
      rackPick.bypass &&
      rackPick.off,
    JSON.stringify(rackPick)
  );
  // Rebounce (#480, #514): a clip flipped to Dry, through its track's rack, from its ⋯ into a new take in its folder; the new
  // lane names the same dry take (the old sound one click away). Offline (pf-host's render) when the clip plays its dry take
  // as is; with the track's EQ on, as a take of the track's strip (realtime). Each new lane is deleted again (the checks
  // after see the song as before)
  const rebounce = {};
  for (const how of ['offline', 'take'])
    rebounce[how] = await A(`const t = jam.song.tracks.find((x) => x.clips.length), c = t.clips[0], id = c.id, n = c.lanes?.length ?? 1, r = {};
    const now = () => jam.song.tracks.find((x) => x.id === t.id)?.clips.find((x) => x.id === id), clip = () => document.querySelector('[data-f="clip-' + id + '"]');
    c.dry = { key: 'e2e-dry' }; t.eq = ${how === 'take' ? '{ high: 3 }' : 'undefined'}; t.stereo = true; setMix([...mixFlips(), id]); await jam.queue; await until(clip);
    clip().parentElement.querySelector('.jam-clip-tools [aria-haspopup="menu"]').click();
    const item = [...menu.querySelectorAll('button')].find((b) => b.textContent === 'Rebounce through the rack'); r.item = !!item; item?.click();
    r.path = await until(() => (jam.rebouncing ? 'offline' : jam.rec?.state === 'recording' ? 'take' : ''), 15000);
    if (r.path === 'take') r.armed = jam.rec?.takes?.map((x) => x.key).join() === 'jam-' + jam.song.id + '-' + t.id;
    r.landed = await until(() => (now()?.lanes?.length ?? 1) === n + 1 && !jam.rec && !jam.rebouncing && !jam.uploading.size, 40000);
    const top = now()?.lanes?.at(-1); r.lane = [now()?.lane === n || !!now()?.comp?.some((s) => s.lane === n), top?.dry?.key, top?.start === c.start, top?.length >= Math.min(c.length, 24000)];
    setMix(mixFlips().filter((x) => x !== id)); send({ t: 'jam', do: 'dellane', song: jam.song.id, track: t.id, clip: id, lane: n }); r.back = await until(() => (now()?.lanes?.length ?? 1) === n, 8000);
    return r`);
  check(
    'jam Rebounce (#480, #514): a clip flipped to Dry has "Rebounce through the rack" in its ⋯; offline (its dry take as is) or as a take of the track\'s strip (its EQ on), it lands as a new take of its folder from the clip\'s start, which plays (comped in where shorter) and names the same dry take',
    ['offline', 'take'].every((h) => rebounce[h].item && rebounce[h].path === h && rebounce[h].landed && rebounce[h].lane.join() === 'true,e2e-dry,true,true' && rebounce[h].back) &&
      rebounce.take.armed,
    JSON.stringify(rebounce)
  );
  const fitMix = await headFit();
  const tallMix = await trackFit('mix');
  check('jam track heights (#745), Mix: the same, with the insert column (S: a count chip)', !Object.keys(tallMix).length, JSON.stringify(tallMix));
  check(
    "jam header: in Jam and Mix (with Console) at 1780, 1440, 1200 and 900 px and a long song name no two of the header's controls overlap",
    !fitJam.length && !fitMix.length && (await A(`return !$('jam-console').hidden`)),
    JSON.stringify({ fitJam, fitMix })
  );
  await shots('e2e-jam-mix'); // Mix: the heads' insert columns
  Object.assign(
    mix,
    await A(`$('jam-console').click(); const ss = [...$('jam-rows').children], r = (x) => x.getBoundingClientRect();
    const parts = ['.strip-head .strip-name', '.strip-top .jam-ins', '.strip-body .meter', '.strip-body .fader-strip', '.fader-scale', '.pan-zone .knob', '.readouts .db', '.lamps .jam-tog.m'];
    const hit = (a, b) => { const p = r(a), q = r(b); return p.width > 0 && q.width > 0 && p.left < q.right - 1 && q.left < p.right - 1 && p.top < q.bottom - 1 && q.top < p.bottom - 1; };
    const overlaps = ss.flatMap((x) => { const cs = [...x.querySelectorAll('button, input, .knob, .meter, output')]; return cs.flatMap((a, i) => cs.slice(i + 1).filter((b) => !a.contains(b) && !b.contains(a) && hit(a, b)).map((b) => (a.ariaLabel || a.className) + ' / ' + (b.ariaLabel || b.className))); });
    return { console: $('jam-dialog').classList.contains('console'), strips: ss.filter((x) => x.matches('section.strip.jam-strip') && parts.every((q) => x.querySelector(q))).length,
      heights: [...new Set(ss.map((x) => Math.round(r(x).height)))].length, overlaps, widths: [...new Set(ss.map((x) => Math.round(r(x).width)))].join(),
      over: ss.flatMap((x) => [...x.querySelectorAll('*')].filter((c) => c.checkVisibility() && r(c).width > 0 && r(c).right > r(x).right + 0.5).map((c) => x.ariaLabel + ': ' + (c.ariaLabel || c.className))), faders: [...new Set([...$('jam-rows').querySelectorAll('.fader-strip')].map((f) => r(f).width + 'x' + r(f).height))].join() }`)
  );
  await shots('e2e-jam-console'); // the console view
  if (process.env.SHOTS) {
    await A(`$('mixer').showModal(); renderMixer(); await wait(400)`); // beside it, the mixer it copies (#738), in this window
    await shots('e2e-mixer');
    await A(`$('mixer').close()`);
  }
  Object.assign(
    mix,
    await A(`$('jam-console').click(); const t = jam.song.tracks.find((x) => x.clips.length), rk = jam.racks['jam-' + jam.song.id + '-' + t.id].rack;
    await rackDo(trackRack(t), 'remove', { slot: rk.post[0].slot }); $('jam-mode-jam').click(); await jam.queue; await until(() => !Object.keys(jam.racks).length, 8000);
    const c = $('jam-dialog').classList; return { jam: !$('jam-rows').querySelector('.jam-ins') && !c.contains('mixing') && !c.contains('console') && !c.contains('racks') }`)
  );
  check(
    "jam Mix: with no dry takes every track gets its own strip and insert column; an empty rack plays the track (its level moving); an added insert shows there and its dot bypasses it; the console shows a mixer strip per track (cap, inserts, meter, fader, dB), all one height and the mixer's 84 px (#891) with nothing running out of a strip, every fader 30 × 240, as in the mixer (#772), no two controls overlapping; Jam takes them away",
    mix.racks === mix.tracks &&
      mix.cols === mix.tracks &&
      mix.wide &&
      mix.empty === 'false,0,0,0' &&
      mix.level &&
      mix.slot === 'Compressor' &&
      mix.bypass &&
      mix.pop &&
      mix.console &&
      mix.strips === mix.tracks &&
      mix.heights === 1 &&
      mix.widths === '84' &&
      !mix.over.length &&
      mix.faders === '30x240' &&
      !mix.overlaps.length &&
      mix.jam,
    JSON.stringify(mix)
  );
  // a song pf-host never loaded, sought to bar 2: Record starts there, not at pf-host's last song's playhead (deleted after: the file count below)
  const fresh = await A(`const back = jam.song.id, had = new Set(jam.list.map((s) => s.id)); send({ t: 'jam', do: 'new', name: 'Fresh song' });
    await until(() => jam.list.some((s) => !had.has(s.id))); const id = jam.list.find((s) => !had.has(s.id)).id; await openSong(id); await until(() => jam.song?.id === id && !$('jam-rec').disabled);
    seek(bar()); const r = { bar: bar(), loaded: jam.eng?.loaded === id, lcd: $('jam-bar').textContent };
    $('jam-rec').click(); await until(() => jam.rec?.state === 'recording', 15000); r.at = jam.rec?.at;
    $('jam-rec').click(); await until(() => !jam.rec && !jam.uploading.size, 20000);
    await openSong(back); await until(() => jam.song?.id === back && !$('jam-rec').disabled); r.back = jam.song?.id === back; // back before the delete: deleting the open song closes it, and reopening it adds a jam hold the out-of-voice checks below don't expect
    send({ t: 'jam', do: 'delsong', song: id }); r.gone = await until(() => !jam.list.some((s) => s.id === id)); r.open = $('jam-dialog').open; return r`);
  check(
    "jam: a never-played song sought to bar 2 records from bar 2 (not from pf-host's last song's playhead)",
    !fresh.loaded && fresh.lcd === '2.1' && fresh.at === fresh.bar && fresh.back && fresh.gone && fresh.open,
    JSON.stringify(fresh)
  );
  // pf-host stops while the take still arms (no clock or takes yet): it ends there and nothing records after (#471)
  const prearm = await A(`$('jam-rec').click(); const r = { state: jam.rec?.state }; gotJamEngine({ event: 'stopped' }); r.said = $('jam-status').textContent;
    r.after = (await until(() => jam.rec, 3000)) ? jam.rec.state : null; await jam.queue; await wait(300); r.lock = !!myLock(); jamStatus(''); return r`);
  check(
    "jam: pf-host stopping while a Low latency take arms ends it there, saying recording didn't start; nothing records after and the lock is let go",
    prearm.state === 'locking' && /^The low latency engine stopped: recording didn't start/.test(prearm.said) && prearm.after === null && !prearm.lock,
    JSON.stringify(prearm)
  );
  // main's trust boundary: the page names files only by blob or take id and a known extension, uploads only to Google's
  // upload API, and pf-host loads only files that are in the cache
  const trust = await A(`const no = async (f) => { try { await f(); return 'accepted'; } catch (e) { return e.message; } }, up = '..' + String.fromCharCode(92) + '..' + String.fromCharCode(92) + 'x';
    return { up: await no(() => window.pingFloyd.jamFile('get', { blob: up, ext: 'flac' })), ext: await no(() => window.pingFloyd.jamFile('get', { blob: 'a', ext: 'exe' })),
      drive: await no(() => window.pingFloyd.jamFile('drive', { url: 'https://evil/x', blob: 'a', ext: 'flac' })),
      load: await no(() => window.pingFloyd.native.call('jam.load', { tracks: [{ clips: [{ blob: 'nope', ext: 'flac' }] }] })) }`);
  check(
    "jam: main refuses a path out of the cache, an unknown extension, an upload anywhere but Google's, and a clip that isn't cached",
    /No such clip/.test(trust.up) && /No such clip/.test(trust.ext) && /Not a Google Drive/.test(trust.drive) && /downloaded/.test(trust.load),
    JSON.stringify(trust)
  );

  // bob joins alice's voice channel: the take mutes her there (he hears her guitar before, nothing during, her again after)
  const gained = gainedOn(B);
  await A('rtc.setGain(0, fromDb(18))'); // the null device's tone is quiet: as loud as a guitar sits with voices
  await B(`$('voice-channel').click()`);
  await connected(A);
  await sleep(1000);
  const before = { heard: await gained(), muted: await A('return state.muted') };
  // a loop over bar 1 (2.4 s at 100 BPM), a bar of count-in, about two and a half passes
  const started = await A(`$('jam-countin').value = '1'; $('jam-countin').dispatchEvent(new Event('change'));
    $('jam-loop-from').value = 1; $('jam-loop-to').value = 1; $('jam-loop-to').dispatchEvent(new Event('change')); $('jam-loop').click();
    $('jam-rec').click(); await until(() => jam.rec?.state === 'recording'); await wait(500); await until(() => $('jam-bar').textContent === 'count-in', 2000); // the bar's text follows on a frame
    const r = { state: jam.rec?.state, mine: myLock()?.recTracks?.length === 0, counting: $('jam-bar').textContent, banner: $('jam-lock').textContent, label: $('jam-rec').textContent,
      muted: state.muted, button: ['aria-label', 'aria-pressed'].map((a) => $('mute-btn').getAttribute(a)).join() };
    const old = sessionStorage.retry; saveRetry(state.address); r.saved = JSON.parse(sessionStorage.retry).muted; // a reconnect now: not saved as her own mute
    if (old === undefined) sessionStorage.removeItem('retry'); else sessionStorage.retry = old;
    return r`);
  // her take lands on a new track (none armed): the tempo, meter and Delete song wait; the tracks there stay open (track locks)
  const locked = await B(`await until(() => $('jam-lock').textContent); const r = { banner: $('jam-lock').textContent, rec: document.querySelector('#jams .jam-rec-dot')?.textContent,
      ro: $('jam-bpm').readOnly && $('jam-beats').readOnly && $('jam-delete').disabled, open: !$('jam-name').readOnly && !$('jam-add-track').disabled
        && [...document.querySelectorAll('#jam-rows .jam-vol, #jam-rows .jam-tog.m')].every((e) => !e.disabled) && !document.querySelector('#jam-rows .held, #jam-rows .jam-title .jam-rec-dot') };
    send({ t: 'jam', do: 'edit', song: jam.song.id, bpm: 90 }); await until(() => /is recording/.test($('jam-status').textContent), 3000); r.refused = $('jam-status').textContent; return r`);
  check(
    'jam: alice records (the lock is hers, on a new track, a bar of count-in first); bob sees "alice is recording" and REC, the tempo, meter and Delete song wait (the server refuses too), the tracks stay open',
    started.state === 'recording' &&
      started.mine &&
      started.counting === 'count-in' &&
      /You are recording/.test(started.banner) &&
      started.label === 'Stop' &&
      /^alice is recording: the tempo and the meter wait/.test(locked.banner) &&
      locked.rec === 'REC' &&
      locked.ro &&
      locked.open &&
      /alice is recording: the tempo and meter wait/.test(locked.refused),
    JSON.stringify({ started, locked })
  );
  const during = await gained(2400 + 2400 * 2.5 - 500); // the rest of the take: the song and her guitar both play
  const take = await A(`$('jam-rec').click(); await until(() => jam.song.tracks.length === 2 && !jam.uploading.size, 20000); const t = jam.song.tracks[1], c = t?.clips[0];
    const r = { by: c?.by, ext: c?.ext, lanes: c?.lanes?.length, lane: c?.lane, start: c?.start, length: c?.length, status: $('jam-status').textContent, banner: $('jam-lock').textContent, rec: !!jam.rec };
    r.cached = !!c && (await window.pingFloyd.jamFile('has', { clips: [c] })).length; r.muted = state.muted; r.button = ['aria-label', 'aria-pressed'].map((a) => $('mute-btn').getAttribute(a)).join(); return r`);
  check(
    'jam: Stop ends the take; it uploads as a FLAC clip on a new track with a lane per loop pass (the last full pass playing), placed in the loop; the lock goes',
    take.by === 'alice' &&
      take.ext === 'flac' &&
      take.lanes >= 2 &&
      take.lane >= take.lanes - 2 &&
      take.start >= 0 &&
      take.start < 4800 &&
      Math.abs(take.length - 115200) < 4800 &&
      !take.rec &&
      take.banner === '' &&
      take.cached === 1 &&
      take.status === '',
    JSON.stringify(take)
  );
  const after = await gained();
  await B(`$('leave-btn').click()`);
  await A('rtc.setGain(0, 1)');
  check(
    "jam: a take mutes alice in voice from Record (count-in too): bob hears nothing of her guitar or the song, her Mute shows it, a reconnect wouldn't keep it; the take unmutes her and bob hears her again",
    !before.muted &&
      before.heard > 0.005 &&
      started.muted &&
      started.button === 'Mute,true' &&
      /muted in voice while recording/.test(started.banner) &&
      started.saved === false &&
      during < 0.001 &&
      !take.muted &&
      take.button === 'Mute,false' &&
      after > 0.005,
    JSON.stringify({ before, started, during, take, after })
  );
  const lanes = await B(`await until(() => jam.song.tracks[1]?.clips.length && !$('jam-lock').textContent && document.querySelector('#jam-rows .jam-fold'), 10000);
    const row = () => document.querySelectorAll('#jam-rows .jam-row')[1];
    const r = { fold: row().querySelector('.jam-fold').textContent, banner: $('jam-lock').textContent, status: $('jam-status').textContent, rec: !!document.querySelector('#jams .jam-rec-dot') };
    row().querySelector('.jam-fold').click(); await until(() => row().querySelector('.jam-take'));
    const takes = [...row().querySelectorAll('.jam-take')];
    Object.assign(r, { passes: takes.length, top: Number(takes[0].dataset.lane), lit: Number(takes.find((b) => b.getAttribute('aria-pressed') === 'true')?.dataset.lane) });
    row().querySelector('.jam-take[data-lane="0"] .jam-take-head').click(); await until(() => jam.song.tracks[1].clips[0].lane === 0); r.picked = jam.song.tracks[1].clips[0].lane; r.in = jam.song.tracks[1].clips[0].in; return r`);
  const picked = await A(`await until(() => jam.song.tracks[1].clips[0].lane === 0); return jam.song.tracks[1].clips[0].lane`);
  check(
    'jam: bob sees the take with its take folder ("N takes"), the lock gone; open, a lane per pass (newest on top, the last full one lit); Take 1\'s header picks it and alice gets it',
    lanes.fold === `▸ ${take.lanes} takes` &&
      lanes.passes === take.lanes &&
      lanes.top === take.lanes - 1 &&
      lanes.lit === take.lane &&
      lanes.banner === '' &&
      lanes.status === '' &&
      !lanes.rec &&
      lanes.picked === 0 &&
      picked === 0,
    JSON.stringify({ lanes, picked })
  );
  // Quick Swipe Comping: alice swipes Take 2 across beat 2 (snapped from inside it): the comp reaches bob and pf-host plays
  // its pieces; Take 2's header plays it whole (no comp); Ctrl/⌘ + Z brings the comp back
  const comp = await A(`const row = () => document.querySelectorAll('#jam-rows .jam-row')[1], clip = () => jam.song.tracks[1].clips[0], c = clip(), b = beat(), r = {};
    jam.snap = true; row().querySelector('.jam-fold').click(); await until(() => row().querySelector('.jam-take[data-lane="1"]'));
    const lane = row().querySelector('.jam-take[data-lane="1"]'), q = lane.getBoundingClientRect();
    const ev = (type, s) => lane.dispatchEvent(new PointerEvent(type, { clientX: q.left + px(s - c.start), clientY: q.top + 12, button: 0, pointerId: 1, bubbles: true }));
    ev('pointerdown', 1.2 * b); ev('pointermove', 1.6 * b); ev('pointermove', 1.9 * b); ev('pointerup', 1.9 * b);
    r.want = JSON.stringify([{ lane: 0, from: 0 }, { lane: 1, from: Math.round(b) - c.start }, { lane: 0, from: Math.round(2 * b) - c.start }]);
    await until(() => JSON.stringify(clip().comp) === r.want); r.comp = JSON.stringify(clip().comp);
    r.lit = row().querySelectorAll('.jam-take[data-lane="1"] .jam-comp').length + ',' + row().querySelectorAll('.jam-take[data-lane="0"] .jam-comp').length;
    const key = () => engKey(jam.song);
    await until(() => jam.eng?.key === key()); r.engine = jam.eng?.key === key() && playable(jam.song)[1].length === 3;
    await until(() => !jam.editWait); row().querySelector('.jam-take[data-lane="1"] .jam-take-head').click();
    await until(() => clip().lane === 1 && !clip().comp); r.whole = [clip().lane, clip().comp ?? null, row().querySelector('.jam-take[data-lane="1"]').getAttribute('aria-pressed')].join();
    await until(() => !jam.editWait); $('jam-dialog').dispatchEvent(new KeyboardEvent('keydown', { key: 'z', ctrlKey: !MAC, metaKey: MAC, bubbles: true }));
    await until(() => clip().lane === 0 && JSON.stringify(clip().comp) === r.want); r.undone = clip().lane === 0 && JSON.stringify(clip().comp) === r.want; return r`);
  const compB = await B(`await until(() => JSON.stringify(jam.song.tracks[1].clips[0].comp) === ${JSON.stringify(comp.want)}); return JSON.stringify(jam.song.tracks[1].clips[0].comp)`);
  check(
    "jam: a swipe across Take 2 over beat 2 makes the comp (snapped to the beats) for everyone and pf-host reloads its pieces; Take 2's header plays it whole (no comp); undo brings the comp back",
    comp.comp === comp.want && comp.lit === '1,2' && comp.engine && comp.whole === '1,,true' && comp.undone && compB === comp.want,
    JSON.stringify({ comp, compB })
  );
  // the keyboard (real keys): on Take 2 from the playhead at beat 2, Shift + → twice marks two beats (said in the status
  // line), Enter plays Take 2 there; another mark, then Escape drops it and leaves the song open and the comp as it was
  const lane2 = `document.querySelectorAll('#jam-rows .jam-row')[1].querySelector('.jam-take[data-lane="1"]')`;
  const keys = await A(`const c = jam.song.tracks[1].clips[0], b = beat(); seek(Math.round(b)); await wait(300); ${lane2}.focus();
    return { want: JSON.stringify([{ lane: 0, from: 0 }, { lane: 1, from: Math.round(b) - c.start }, { lane: 0, from: Math.round(3 * b) - c.start }]) }`);
  for (let i = 0; i < 2; i++) await A.key('ArrowRight', 'ArrowRight', 39, 8);
  keys.said = await A('return $("jam-status").textContent');
  await A.key('Enter', 'Enter', 13);
  Object.assign(
    keys,
    await A(`await until(() => JSON.stringify(jam.song.tracks[1].clips[0].comp) === ${JSON.stringify(keys.want)} && !jam.editWait);
    ${lane2}.focus(); return { comp: JSON.stringify(jam.song.tracks[1].clips[0].comp) }`)
  );
  await A.key('ArrowRight', 'ArrowRight', 39, 8);
  keys.marked = await A(`return !!takeMark && $('jam-status').textContent`);
  await A.key('Escape', 'Escape', 27);
  Object.assign(
    keys,
    await A(`await wait(300); return { open: $('jam-dialog').open, mark: takeMark, after: JSON.stringify(jam.song.tracks[1].clips[0].comp), lit: ${lane2}.querySelectorAll('.jam-comp').length }`)
  );
  check(
    'jam: on a take lane Shift + → twice marks two beats from the playhead (said in the status line) and Enter plays that take there; Escape drops a mark, the song stays open and the comp as it was',
    /^Bars \d+\.2 to \d+\.4: Enter plays Take 2 there\.$/.test(keys.said) &&
      keys.comp === keys.want &&
      /Enter plays Take 2/.test(keys.marked) &&
      keys.open &&
      keys.mark === null &&
      keys.after === keys.want &&
      keys.lit === 1,
    JSON.stringify(keys)
  );
  // Logic's take folder: alice arms the loop take's track and records over it: the new passes go into its folder as new
  // takes with a file of their own (the newest playing, no clip or track of their own), a comp across both files loads
  // both into pf-host, bob sees them; deleting those takes frees the file on the host
  const retakeRun = A(`const clip = () => jam.song.tracks[1].clips[0], n = clip().lanes.length, first = clip().blob, tracks = jam.song.tracks.length;
    const R = () => $('jam-rows').querySelector(\`.jam-row[data-id="\${jam.song.tracks[1].id}"] .jam-tog.r\`); R().click(); // one strip: R with no Input takes it and arms
    const armedBy = { pressed: R().getAttribute('aria-pressed'), menu: R().getAttribute('aria-haspopup'), chip: R().closest('.jam-head-cell').querySelector('button.jam-route .jam-route-name')?.textContent };
    $('jam-rec').click(); await until(() => jam.rec?.state === 'recording'); await wait(2400 * 3.3);
    $('jam-rec').click(); await until(() => clip().lanes.length > n && !jam.uploading.size, 20000); R().click(); armedBy.after = R().getAttribute('aria-pressed') + (jam.armed.size ? ' routed' : '');
    const c = clip(), blobs = [...new Set(c.lanes.map((l) => l.blob))];
    const r = { armedBy, tracks: jam.song.tracks.length - tracks, clips: jam.song.tracks[1].clips.length, n, lanes: c.lanes.length, blobs: blobs.length, first: blobs[0] === first,
      newest: c.lane >= n && c.blob === c.lanes[c.lane].blob && c.blob !== first && c.ext === 'flac', comp: c.comp ?? null, status: $('jam-status').textContent, blob: c.blob };
    r.cached = (await window.pingFloyd.jamFile('has', { clips: filesOf(c).map(({ blob, ext }) => ({ blob, ext })) })).length;
    send({ t: 'jam', do: 'clip', song: jam.song.id, track: jam.song.tracks[1].id, clip: c.id, comp: [{ lane: 0, from: 0 }, { lane: c.lane, from: Math.round(beat()) }] });
    const loaded = () => [...new Set((JSON.parse(jam.eng?.key ?? 'null')?.[1]?.find(([id]) => id === jam.song.tracks[1].id)?.[1] ?? []).map((p) => p.blob))].sort().join();
    await until(() => clip().comp && loaded() === blobs.slice().sort().join(), 10000); r.engine = loaded() === blobs.slice().sort().join(); return r`);
  // meanwhile (track locks) bob is refused on her armed track (its takes, its R) and moves the Backing take there and back:
  // alice sees it at once, her pf-host waits for the end of the take (a reload mid-take would fail: her status stays empty)
  const duringTake = await B(`await until(() => recorders().some((m) => m.recTracks?.[0] === jam.song.tracks[1].id), 15000);
    const row = (i) => document.querySelectorAll('#jam-rows .jam-row')[i], b = jam.song.tracks[0], bc = b.clips[0], at = bc.start, take = jam.song.tracks[1];
    const r = { badge: row(1).querySelector('.jam-title .jam-rec-dot')?.textContent, held: row(1).classList.contains('held'), r: row(1).querySelector('.jam-tog.r').disabled,
      open: !row(0).classList.contains('held') && !row(0).querySelector('.jam-title .jam-rec-dot'), banner: $('jam-lock').textContent };
    send({ t: 'jam', do: 'clip', song: jam.song.id, track: take.id, clip: take.clips[0].id, start: take.clips[0].start + 4800 });
    await until(() => /is recording on/.test($('jam-status').textContent), 3000); r.refused = $('jam-status').textContent;
    send({ t: 'jam', do: 'clip', song: jam.song.id, track: b.id, clip: bc.id, start: at + 4800 }); r.moved = await until(() => jam.song.tracks[0].clips[0].start === at + 4800, 3000);
    send({ t: 'jam', do: 'clip', song: jam.song.id, track: b.id, clip: bc.id, start: at }); r.back = await until(() => jam.song.tracks[0].clips[0].start === at, 3000);
    r.still = recorders().length === 1; return r`);
  const retake = await retakeRun;
  check(
    "jam track locks: during alice's take on her armed track bob sees REC on it (its takes and R held, the other track open), is refused there, and moves a take on the other track (alice's pf-host reloads after the take)",
    duringTake.badge === 'REC' &&
      duringTake.held &&
      duringTake.r &&
      duringTake.open &&
      /^alice is recording on “/.test(duringTake.banner) &&
      /alice is recording on “/.test(duringTake.refused) &&
      duringTake.moved &&
      duringTake.back &&
      duringTake.still,
    JSON.stringify(duringTake)
  );
  retake.onHost = fs.existsSync(path.join(hostDir, 'jam', retake.blob));
  const bobSees = await B(`await until(() => jam.song.tracks[1]?.clips[0]?.lanes?.length === ${retake.lanes} && jam.song.tracks[1].clips[0].comp, 10000);
    const c = jam.song.tracks[1].clips[0], row = () => document.querySelectorAll('#jam-rows .jam-row')[1];
    if (row().querySelector('.jam-fold').getAttribute('aria-expanded') !== 'true') row().querySelector('.jam-fold').click();
    await until(() => row().querySelectorAll('.jam-take').length === c.lanes.length && filesOf(c).every((f) => jam.peaks.has(f.blob)), 10000);
    return { clips: jam.song.tracks[1].clips.length, files: filesOf(c).length, takes: row().querySelectorAll('.jam-take').length, del: row().querySelectorAll('.jam-take-del').length, admin: amAdmin() }`);
  check(
    'jam take folder: the track\'s R (one strip: a toggle, no menu, "← Input 1" under it) routes the take there; a loop recorded over the take goes into its folder (new takes from their own file, the newest playing, no new clip or track); a comp across both files loads both into pf-host; bob sees the folder',
    retake.armedBy.pressed === 'true' &&
      retake.armedBy.menu === null &&
      !!retake.armedBy.chip &&
      retake.armedBy.chip !== 'No input' &&
      retake.armedBy.after === 'false' &&
      retake.tracks === 0 &&
      retake.clips === 1 &&
      retake.lanes > retake.n &&
      retake.blobs === 2 &&
      retake.first &&
      retake.newest &&
      retake.comp === null &&
      retake.status === '' &&
      retake.cached === 2 &&
      retake.engine &&
      retake.onHost &&
      bobSees.clips === 1 &&
      bobSees.files === 2 &&
      bobSees.takes === retake.lanes &&
      bobSees.del === (bobSees.admin ? bobSees.takes : 0) /* host.ts: every loopback socket is an admin */,
    JSON.stringify({ retake, bobSees })
  );
  const dropped = await A(`const clip = () => jam.song.tracks[1].clips[0], blob = ${JSON.stringify(retake.blob)}, row = () => document.querySelectorAll('#jam-rows .jam-row')[1];
    if (row().querySelector('.jam-fold').getAttribute('aria-expanded') !== 'true') { row().querySelector('.jam-fold').click(); await until(() => row().querySelector('.jam-take')); }
    const r = { own: row().querySelectorAll('.jam-take-del').length };
    while (clip().lanes.some((l) => l.blob === blob)) {
      const k = clip().lanes.findLastIndex((l) => l.blob === blob), n = clip().lanes.length;
      row().querySelector('.jam-take[data-lane="' + k + '"] .jam-take-del').click(); $('confirm-yes').click();
      await until(() => clip().lanes.length === n - 1, 5000);
    }
    return Object.assign(r, { lanes: clip().lanes.length, playing: clip().blob, files: filesOf(clip()).length })`);
  await sleep(500);
  dropped.onHost = fs.existsSync(path.join(hostDir, 'jam', retake.blob));
  check(
    'jam take folder: alice deletes the takes she recorded over it (× on each lane, asked first): the folder is as before and the host deletes their file',
    dropped.own === retake.lanes && dropped.lanes === retake.n && dropped.files === 1 && dropped.playing !== retake.blob && !dropped.onHost,
    JSON.stringify(dropped)
  );
  // a plain take (no loop) recorded from the folder's middle past its end joins it as the top take, the folder spanning both
  // (Logic's): the old take plays up to where the new one starts, the new one from there; deleting it puts the folder back.
  // Snap off: with it a take starts on the playhead's bar line, and this take (under a bar, from 0) would start at its start
  const over =
    await A(`const clip = () => jam.song.tracks[1].clips[0], was = clip(), n = was.lanes.length, tracks = jam.song.tracks.length, row = () => document.querySelectorAll('#jam-rows .jam-row')[1];
    const R = () => $('jam-rows').querySelector(\`.jam-row[data-id="\${jam.song.tracks[1].id}"] .jam-tog.r\`);
    if (jam.loop.on) $('jam-loop').click(); $('jam-countin').value = '0'; $('jam-countin').dispatchEvent(new Event('change')); jam.snap = false;
    seek(was.start + Math.round(was.length / 2)); R().click(); $('jam-rec').click(); await until(() => jam.rec?.state === 'recording'); await wait(2400);
    $('jam-rec').click(); await until(() => clip().lanes.length > n && !jam.uploading.size, 20000); R().click();
    const c = clip(), l = c.lanes.at(-1), blobs = [...new Set(c.lanes.map((x) => x.blob))];
    const r = { tracks: jam.song.tracks.length - tracks, clips: jam.song.tracks[1].clips.length, lanes: c.lanes.length - n, own: l.blob !== was.blob, start: c.start === was.start,
      union: c.start + c.length === l.start + l.length && l.start + l.length > was.start + was.length, inside: l.start > was.start,
      comp: JSON.stringify(c.comp) === JSON.stringify([{ lane: was.lane, from: 0 }, { lane: n, from: l.start - c.start }]) };
    const loaded = () => [...new Set((JSON.parse(jam.eng?.key ?? 'null')?.[1]?.find(([id]) => id === jam.song.tracks[1].id)?.[1] ?? []).map((p) => p.blob))].sort().join();
    r.engine = await until(() => loaded() === blobs.slice().sort().join(), 10000);
    if (row().querySelector('.jam-fold').getAttribute('aria-expanded') !== 'true') { row().querySelector('.jam-fold').click(); await until(() => row().querySelector('.jam-take')); }
    r.top = row().querySelector('.jam-take')?.dataset.lane === String(n); // newest on top
    row().querySelector('.jam-take[data-lane="' + n + '"] .jam-take-del').click(); $('confirm-yes').click(); await until(() => clip().lanes.length === n, 5000);
    r.back = [clip().start, clip().length, clip().blob, clip().comp ?? null].join() === [was.start, was.length, was.blob, was.comp ?? null].join();
    $('jam-loop').click(); $('jam-countin').value = '1'; $('jam-countin').dispatchEvent(new Event('change')); jam.snap = true; seek(0); return r`);
  check(
    'jam take folder: a plain take recorded from its middle past its end joins it as the top take (no new clip or track), the folder spanning both, the old take playing up to the new one; deleting it puts the folder back',
    over.tracks === 0 && over.clips === 1 && over.lanes === 1 && over.own && over.start && over.union && over.inside && over.comp && over.engine && over.top && over.back,
    JSON.stringify(over)
  );
  // a tempo change moves the loop's bars in pf-host (and the click with them)
  const tempo = await A(`$('jam-bpm').value = 120; $('jam-bpm').dispatchEvent(new Event('change'));
    await until(() => jam.song.bpm === 120 && JSON.stringify(jam.eng?.loop) === JSON.stringify(loopRange()));
    return { bpm: jam.song.bpm, loop: jam.eng?.loop, want: loopRange() }`);
  check(
    "jam: a BPM edit with Loop on moves pf-host's loop to the new bar (bar 1 at 120 BPM: 96000 samples)",
    tempo.bpm === 120 && tempo.loop?.start === 0 && tempo.loop?.end === 96000 && JSON.stringify(tempo.loop) === JSON.stringify(tempo.want),
    JSON.stringify(tempo)
  );
  // a track's Input and Rack (Logic's track inspector): the Input, a chip, opens the mixer's inputs (each with its meter)
  // and routes the picked one onto the track, then its R arms it; the Rack opens that strip's rack in the song (its effects dialog there too); mid-take the Input is off
  // ("Stop the take first") while the Rack still bypasses an effect in pf-host; the take lands on the track; "No input" un-routes it
  const io = await A(`const n = jam.song.tracks.length, input = rtc.inputs[0], part = rtc.part(input);
    $('jam-add-track').click(); [...menu.querySelectorAll('button')].find((b) => b.textContent === 'No input').click(); await until(() => jam.song.tracks.length === n + 1);
    const id = jam.song.tracks.at(-1).id, row = () => $('jam-rows').querySelector(\`.jam-row[data-id="\${id}"]\`), pick = () => row()?.querySelector('button.jam-route'), rack = () => row()?.querySelector('.jam-rack');
    await until(pick); const r = { label: pick().getAttribute('aria-label'), noRack: !rack(), unarmed: !jam.armed.has(id) };
    pick().click(); await until(() => menu.matches(':popover-open')); const items = [...menu.querySelectorAll('button')];
    Object.assign(r, { options: items.map((b) => b.getAttribute('aria-label') ?? b.textContent).join('|'), meters: menu.querySelectorAll('.jam-in').length, roles: items.every((b) => b.role === 'menuitemradio') });
    items[0].click(); await until(rack, 3000);
    r.routed = jam.routes.get(input) === id; r.r = row().querySelector('.jam-tog.r').getAttribute('aria-pressed'); r.shown = pick().querySelector('.jam-route-name').textContent;
    row().querySelector('.jam-tog.r').click(); r.r2 = row().querySelector('.jam-tog.r').getAttribute('aria-pressed'); r.chipMeter = !!pick().querySelector('.jam-in');
    rack().click(); await until(() => rackPop.contains(rackPop.ownerDocument.activeElement), 3000); // the focus moves in (its toggle event)
    r.pop = [$('jam-dialog').contains(rackPop), rack().popoverTargetElement === rackPop, !!rackPop.querySelector('[aria-label="Input 1 effects"]'), !!rackPop.querySelector('[aria-label="Input 1 amp"]'), rackPop.contains(rackPop.ownerDocument.activeElement)].join();
    rackPop.querySelector('[aria-label="Add an effect after the amp"]').click(); r.fx = $('jam-dialog').contains($('fx-dialog')) && $('fx-dialog').matches(':modal');
    await until(() => fx.list, 10000); const name = fx.list[0].name, post = part.native.rack.post.length;
    $('fx-list').querySelector(\`[aria-label="Add \${name}"]\`).click(); await until(() => part.native.rack.post.length === post + 1, 10000); await wait(100);
    r.home = $('mixer').contains($('fx-dialog')); if (!rackPop.matches(':popover-open')) rack().click(); await until(() => rackPop.matches(':popover-open'), 3000); // it opens again by itself when the focus was lost
    const led = () => rackPop.querySelectorAll('.slot .slot-led')[part.native.rack.pre.length + post];
    if (jam.loop.on) $('jam-loop').click(); $('jam-countin').value = '0'; $('jam-countin').dispatchEvent(new Event('change'));
    $('jam-rec').click(); await until(() => jam.rec?.state === 'recording');
    r.take = [pick().disabled, pick().title, rack().disabled].join(); if (!rackPop.matches(':popover-open')) rack().click(); await until(() => rackPop.matches(':popover-open'), 3000);
    led().click(); r.bypassed = await until(() => part.native.rack.post[post]?.bypass, 5000); r.recording = jam.rec?.state; r.led = led()?.getAttribute('aria-pressed'); await wait(1000);
    $('jam-rec').click(); await until(() => jam.song.tracks.find((t) => t.id === id)?.clips.length === 1 && !jam.uploading.size, 80000); // the upload ration (10 a minute)
    r.landed = jam.song.tracks.find((t) => t.id === id)?.clips.length; r.after = pick().disabled;
    pickInput(id, null); await until(() => !rack(), 3000);
    r.unrouted = !jam.routes.has(input) && !jam.armed.has(id) && row().querySelector('.jam-tog.r').getAttribute('aria-pressed') === 'false'; if (rackPop.matches(':popover-open')) rackPop.hidePopover();
    await rackDo(input, 'remove', { slot: part.native.rack.post[post].slot }); $('jam-countin').value = '1'; $('jam-countin').dispatchEvent(new Event('change')); return r`);
  check(
    "jam: a track's Input is a chip opening the mixer's inputs (each with its meter) and No input; the picked one is routed onto the track, unarmed until its R (then the chip shows its meter); its Rack opens that input's rack in the song (effects dialog there, then home); mid-take the Input says Stop the take first while the Rack bypasses an effect in pf-host; the take lands there; No input un-routes it",
    /^.+\|No input$/.test(io.options) &&
      io.meters === 1 &&
      io.roles &&
      io.unarmed &&
      io.label?.startsWith('Input of ') &&
      io.noRack &&
      io.routed &&
      io.r === 'false' &&
      io.r2 === 'true' &&
      io.chipMeter &&
      io.shown !== 'No input' &&
      io.pop === 'true,true,true,true,true' &&
      io.fx &&
      io.home &&
      io.take === 'true,Stop the take first,false' &&
      io.bypassed &&
      io.recording === 'recording' &&
      io.led === 'false' &&
      io.landed === 1 &&
      io.after === false &&
      io.unrouted,
    JSON.stringify(io)
  );
  // SHOTS: a track's Input chip armed, and its menu open (#719)
  if (process.env.SHOTS) {
    await A(`const id = jam.song.tracks.at(-1).id; pickInput(id, rtc.inputs[0]); armR(id).click(); await wait(300); renderSong()`);
    await shots('e2e-jam-input');
    await A(`$('jam-rows').querySelector('.jam-row[data-id="' + jam.song.tracks.at(-1).id + '"] button.jam-route').click(); await until(() => menu.matches(':popover-open')); await wait(300)`);
    await shots('e2e-jam-input-menu');
    await A(`menu.hidePopover(); const id = jam.song.tracks.at(-1).id; armR(id).click(); pickInput(id, null)`);
  }
  // two tracks, each with its Input picked (two guitar strips) and then its R: one take records both, each onto its track,
  // from the same sample; the lock holds just those tracks
  const multi =
    await A(`$('mixer').showModal(); $('mixer').querySelector('[aria-label="Add input to the mix"]').click(); $('add-dialog').querySelector('[autofocus]').click(); await rtc.rebuilding; $('mixer').querySelector('[aria-label="Input 2 low latency"]').click();
    await until(() => rtc.part(rtc.inputs[1])?.native); await rtc.rebuilding; $('mixer').close(); await until(() => recStrips().length === 2);
    const add = async () => { const n = jam.song.tracks.length; $('jam-add-track').click(); [...menu.querySelectorAll('button')].find((b) => b.textContent === 'No input').click(); await until(() => jam.song.tracks.length === n + 1); return jam.song.tracks[n].id; };
    const n = jam.song.tracks.length, ids = [await add(), await add()], r = {};
    for (const [k, id] of ids.entries()) { pickInput(id, rtc.inputs[k]); armR(id).click(); }
    r.armed = ids.map((id) => armR(id).getAttribute('aria-pressed')).join(); r.how = $('jam-how').textContent;
    if (jam.loop.on) $('jam-loop').click();
    const real = gotJamEngine; gotJamEngine = (ev) => { if (ev.event === 'take.done') window.lastTake = ev; return real(ev); };
    $('jam-countin').value = '0'; $('jam-countin').dispatchEvent(new Event('change'));
    $('jam-rec').click(); await until(() => jam.rec?.state === 'recording'); r.takes = jam.rec?.takes?.length; r.recTracks = JSON.stringify(myLock()?.recTracks); r.routes = JSON.stringify(jam.rec.tracks) === JSON.stringify(ids); await wait(1500);
    const on = () => ids.map((id) => jam.song.tracks.find((t) => t.id === id)?.clips[0]);
    $('jam-rec').click(); await until(() => on().every(Boolean) && !jam.uploading.size, 80000); gotJamEngine = real; // the upload ration may make it wait (10 tickets a minute)
    const clips = on();
    // each take's file starts on the same sample: its first pass's start − in + its latency is the playhead at record
    Object.assign(r, { tracks: jam.song.tracks.length - n, wantLock: JSON.stringify(ids), keys: lastTake.takes.map((t) => t.key === rtc.inputs[0].key || t.key === rtc.inputs[1].key).join(),
      at: lastTake.takes.map((t) => t.passes[0].start - t.passes[0].in + t.latencySamples), lengths: clips.map((c) => c?.length), by: clips.map((c) => c?.by).join(), lock: $('jam-lock').textContent, status: $('jam-status').textContent });
    $('mixer').showModal(); $('mixer').querySelector('[aria-label="Remove input 2"]').click(); await rtc.rebuilding; $('mixer').close(); jam.routes.clear(); jam.armed.clear();
    $('jam-countin').value = '1'; $('jam-countin').dispatchEvent(new Event('change')); r.after = (await until(() => recStrips().length === 1, 3000)) ? 0 : 1; return r`);
  check(
    'jam: two tracks, each its Input picked (two guitar strips) then its R: one take records both, each onto its own track, from the same sample; the lock holds just those tracks',
    multi.armed === 'true,true' &&
      /your 2 armed inputs: .+ onto “.+”, .+ onto “/.test(multi.how) &&
      multi.takes === 2 &&
      multi.tracks === 2 &&
      multi.recTracks === multi.wantLock &&
      multi.routes &&
      multi.keys === 'true,true' &&
      multi.at[0] === multi.at[1] &&
      multi.lengths.every((l) => l > 48000) &&
      multi.by === 'alice,alice' &&
      multi.lock === '' &&
      multi.status === '' &&
      multi.after === 0,
    JSON.stringify(multi)
  );
  // the guitar and a Vocal strip on another input device (pf-host's null aux, beside the interface), each on a track + Track
  // made with it: one take, each onto its track from the same record point, the vocal placed by its own path (the aux device's latency, longer)
  const aux =
    await A(`$('mixer').showModal(); $('mixer').querySelector('[aria-label="Add input to the mix"]').click(); $('add-dialog').querySelector('[data-preset="vocal"]').click(); await rtc.rebuilding;
    const tape = $('mixer').querySelector('[aria-label="Input 2 device"]'); tape.value = 'Null aux (test tones)'; tape.dispatchEvent(new Event('change'));
    await until(() => rtc.part(rtc.inputs[1])?.native?.rack?.aux); await rtc.rebuilding; $('mixer').close(); await until(() => recStrips().length === 2);
    const n = jam.song.tracks.length; await armNew(rtc.inputs[0]); await armNew(rtc.inputs[1]); if (jam.loop.on) $('jam-loop').click();
    const real = gotJamEngine; gotJamEngine = (ev) => { if (ev.event === 'take.done') window.lastTake = ev; return real(ev); };
    $('jam-countin').value = '0'; $('jam-countin').dispatchEvent(new Event('change'));
    $('jam-rec').click(); await until(() => jam.rec?.state === 'recording'); const r = { takes: jam.rec?.takes?.length }; await wait(1500);
    $('jam-rec').click(); await until(() => jam.song.tracks.slice(n).every((t) => t.clips.length) && !jam.uploading.size, 20000); gotJamEngine = real;
    const clips = jam.song.tracks.slice(n).map((t) => t.clips[0]), [g, v] = rtc.inputs.map((x) => lastTake.takes.find((t) => t.key === x.key));
    Object.assign(r, { tracks: jam.song.tracks.length - n, at: [g, v].map((t) => t && t.passes[0].start - t.passes[0].in + t.latencySamples), lat: [g, v].map((t) => t?.latencySamples),
      lengths: clips.map((c) => c?.length), exts: clips.map((c) => c?.ext).join(), status: $('jam-status').textContent });
    $('mixer').showModal(); $('mixer').querySelector('[aria-label="Remove input 2"]').click(); await rtc.rebuilding; $('mixer').close(); jam.routes.clear(); jam.armed.clear();
    $('jam-countin').value = '1'; $('jam-countin').dispatchEvent(new Event('change')); r.aux = (await window.pingFloyd.native.call('stats')).aux; r.after = (await until(() => recStrips().length === 1, 3000)) ? 0 : 1; return r`);
  check(
    "jam: a guitar and a Vocal strip on another input device (pf-host's aux), each + Track's with it, in one take: two tracks from the same record point, the vocal placed by its own (longer) path; removed, the aux device closes",
    aux.takes === 2 &&
      aux.tracks === 2 &&
      aux.at[0] === aux.at[1] &&
      aux.lat[1] > aux.lat[0] &&
      aux.lengths.every((l) => l > 48000) &&
      aux.exts === 'flac,flac' &&
      aux.status === '' &&
      aux.aux === null &&
      aux.after === 0,
    JSON.stringify(aux)
  );
  // a guitar and a browser strip (the fake mic), each on a track + Track made with it, in one take, pf-host playing the song: two tracks, the guitar's (FLAC)
  // then the mic's (WAV, placed on pf-host's clock as seen from its jam events), both from the record point (bar 2): each
  // clip's start plus its latency (pf-host's round trip; the mic's: pf-host's output latency)
  const mixed = await A(`const n = jam.song.tracks.length; rtc.inputs.push({ id: '', name: 'Mic', gain: 1, muted: false, send: true, channel: null }); await rtc.restartMic(); paintTransport();
    await until(() => recStrips().length === 2); await armNew(rtc.inputs[0]); await armNew(rtc.inputs[1]);
    const r = { armed: armedStrips().map((i) => i.type ?? 'mic').join() }; if (jam.loop.on) $('jam-loop').click(); seek(bar());
    const real = gotJamEngine; gotJamEngine = (ev) => { if (ev.event === 'take.done') window.lastTake = ev; return real(ev); };
    $('jam-countin').value = '0'; $('jam-countin').dispatchEvent(new Event('change'));
    $('jam-rec').click(); await until(() => jam.rec?.state === 'recording'); Object.assign(r, { at: jam.rec.at, outLat: jam.rec.outLat, web: jam.rec.web?.length }); await wait(1500);
    $('jam-rec').click(); await until(() => jam.song.tracks.slice(n).every((t) => t.clips.length) && !jam.uploading.size, 80000); gotJamEngine = real; // the ration, as above
    const [g, m] = jam.song.tracks.slice(n).map((t) => t.clips[0]), lat = lastTake.takes[0].latencySamples;
    Object.assign(r, { tracks: jam.song.tracks.length - n, exts: [g?.ext, m?.ext].join(), starts: [g?.start + lat, m?.start + r.outLat], lengths: [g?.length, m?.length], status: $('jam-status').textContent, lock: $('jam-lock').textContent });
    rtc.inputs.pop(); await rtc.restartMic(); jam.routes.clear(); jam.armed.clear(); $('jam-countin').value = '1'; $('jam-countin').dispatchEvent(new Event('change')); paintTransport(); return r`);
  check(
    'jam: a guitar strip and a browser strip in one take (pf-host plays), each on its own track: both from the record point',
    mixed.armed === 'guitar,mic' &&
      mixed.web === 1 &&
      mixed.tracks === 2 &&
      mixed.exts === 'flac,wav' &&
      mixed.starts.every((s) => s === mixed.at) &&
      mixed.lengths.every((l) => l > 48000) &&
      mixed.status === '' &&
      mixed.lock === '',
    JSON.stringify(mixed)
  );
  // auto punch 3–4 (120 BPM: a bar is 96000 samples) past a loop of bar 1, with the count-in's bar of pre-roll: pf-host plays on
  // past the loop (nowPos too), the take ends by itself past the punch-out and is cut to exactly bar 3 (takePlace: the round
  // trip before the punch-in stays in the file, unplayed)
  const punched =
    await A(`const n = jam.song.tracks.length; $('jam-loop-from').value = 1; $('jam-loop-to').value = 1; $('jam-loop-to').dispatchEvent(new Event('change')); if (!jam.loop.on) $('jam-loop').click();
    $('jam-punch-from').value = 3; $('jam-punch-to').value = 4; $('jam-punch-to').dispatchEvent(new Event('change')); $('jam-punch').click();
    const r = { band: !$('jam-punch-band').hidden, range: punchRange() };
    $('jam-rec').click(); await until(() => jam.rec?.state === 'recording'); r.counting = jam.eng.counting;
    r.landed = await until(() => jam.song.tracks.length === n + 1 && !jam.uploading.size, 80000); // the upload ration may make it wait (10 tickets a minute)
    const c = jam.song.tracks[n]?.clips[0];
    Object.assign(r, { start: c?.start, length: c?.length, lanes: c?.lanes, bar: bar(), status: $('jam-status').textContent, lock: $('jam-lock').textContent, rec: !!jam.rec });
    $('jam-punch').click(); $('jam-loop').click(); if (jamPlaying()) stopPlayback(); await until(() => !jamPlaying()); return r`);
  check(
    'jam punch: Punch 3–4 past a loop of bar 1 records from a bar of pre-roll, stops itself past the punch-out, and the take is exactly bar 3',
    punched.landed &&
      punched.band &&
      punched.counting &&
      punched.range.start === 2 * punched.bar &&
      punched.start === 2 * punched.bar &&
      punched.length === punched.bar &&
      !punched.lanes &&
      !punched.rec &&
      punched.status === '' &&
      punched.lock === '',
    JSON.stringify(punched)
  );
  // a take whose track was deleted before its upload (it failed, or pf-host stopped mid-take) goes onto a new track, not
  // "That track is gone." on every retry; that track deleted after (the host's file count below)
  const orphan = await A(`const n = jam.song.tracks.length; send({ t: 'jam', do: 'addtrack', song: jam.song.id }); await until(() => jam.song.tracks.length === n + 1);
    const track = jam.song.tracks[n].id, { take } = await jamFile('rec', { open: true, channels: 1 }); await jamFile('rec', { take, bytes: new Uint8Array(3 * 48000) });
    const p = await jamFile('rec', { take, end: true, rate: 48000, passes: [{ start: 0, in: 0, length: 48000 }] });
    send({ t: 'jam', do: 'deltrack', song: jam.song.id, track }); await until(() => jam.song.tracks.length === n);
    await saveTake(p, { song: jam.song.id, track, start: 0 }); const r = { landed: await until(() => jam.song.tracks.length === n + 1), status: $('jam-status').textContent };
    r.fresh = jam.song.tracks[n]?.id !== track && jam.song.tracks[n]?.clips.length === 1;
    if (r.landed) { send({ t: 'jam', do: 'deltrack', song: jam.song.id, track: jam.song.tracks[n].id }); r.gone = await until(() => jam.song.tracks.length === n); } return r`);
  check(
    'jam: a take whose track was deleted before its upload lands on a new track (no "That track is gone." on every retry)',
    orphan.landed && orphan.fresh && orphan.status === '' && orphan.gone,
    JSON.stringify(orphan)
  );
  // the song's jam voice hears a take live (no take mute); switching to Lounge mid-take mutes it there (voice.js recMute)
  const settle = async () => {
    await connected(A);
    await sleep(1000);
  };
  await A('rtc.setGain(0, fromDb(18))');
  const jvSong = await A(`$('jam-voice').click(); await until(() => state.voice === 'jam:' + jam.song.id); return jam.song.id`);
  await B(`await openSong('${jvSong}'); await until(() => jam.song?.id === '${jvSong}'); $('jam-voice').click(); await until(() => state.voice === 'jam:${jvSong}')`);
  await settle();
  const jvTracks = await A(`const n = jam.song.tracks.length; $('jam-rec').click(); await until(() => jam.rec?.state === 'recording'); return n`);
  const live = { heard: await gained(), muted: await A('return state.muted'), banner: await A(`return $('jam-lock').textContent`) };
  for (const X of [B, A]) await X(`joinVoice('lounge'); await until(() => state.voice === 'lounge')`);
  await settle();
  const moved = { heard: await gained(), muted: await A('return state.muted'), rec: await A('return jam.rec?.state') };
  const ended = await A(`$('jam-rec').click(); const r = { landed: await until(() => jam.song.tracks.length === ${jvTracks} + 1 && !jam.uploading.size, 80000) };
    send({ t: 'jam', do: 'deltrack', song: jam.song.id, track: jam.song.tracks[${jvTracks}].id }); r.gone = await until(() => jam.song.tracks.length === ${jvTracks}); r.muted = state.muted; return r`);
  await B(`$('leave-btn').click()`);
  await A('rtc.setGain(0, 1)');
  check(
    "jam voice: a take there is heard live (bob hears alice, no take mute); switching to Lounge mid-take mutes her there (bob hears nothing), the take's end unmutes her",
    live.heard > 0.005 &&
      !live.muted &&
      /the jam voice hears it live/.test(live.banner) &&
      moved.rec === 'recording' &&
      moved.muted &&
      moved.heard < 0.001 &&
      ended.landed &&
      ended.gone &&
      !ended.muted,
    JSON.stringify({ live, moved, ended })
  );
  // out of voice, an open song holds the mix itself (rtc.hold('jam')): with a Guitar strip it still plays through pf-host
  const alone = await A(`rtc.grace = 1500; $('leave-btn').click(); $('jam-close').click(); await until(() => !$('jam-dialog').open && !rtc.nativeUsers);
    const r = { closed: rtc.nativeUsers }; rtc.inputs.push({ id: '', gain: 1, muted: false }); // a voice mic too: the song mustn't open it
    document.querySelector('#jams .jam-song').click(); await until(() => jam.song && rtc.nativeUsers && !$('jam-rec').disabled);
    Object.assign(r, { inVoice: state.inVoice, holds: [...rtc.holds].join(), users: rtc.nativeUsers, rec: !$('jam-rec').disabled, parts: rtc.mixParts.map((p) => (p.native ? 'guitar' : 'mic')).join() });
    $('mixer-open').click(); await until(() => rtc.mixParts.length === 2); r.whole = rtc.mixParts.length; $('mixer').close(); await until(() => rtc.mixParts.length === 1); r.back = rtc.mixParts.length;
    seek(songEnd() + RATE); await until(() => nowPos() > songEnd()); // past the last clip (as a take there, deleted, leaves it): Play starts at the top
    $('jam-play').click(); await until(() => jam.eng?.playing); r.playing = !!jam.eng?.playing && nowPos() < songEnd(); $('jam-play').click(); await until(() => !jam.eng?.playing);
    $('jam-popout').click(); await until(() => jamWin?.outerWidth > 0); r.popped = !!jamWin; jamWin.close(); await until(() => !jamWin); await until(() => !rtc.holds.has('jam')); r.grace = rtc.nativeUsers; await until(() => !rtc.nativeUsers); r.after = rtc.nativeUsers; rtc.grace = 30000; r.jamHold = rtc.holds.has('jam'); rtc.inputs.pop(); // the song closed from outside its own window
    $('voice-channel').click(); await until(() => state.inVoice); document.querySelector('#jams .jam-song').click(); await until(() => jam.song); return r`);
  check(
    "jam out of voice: the open song holds the mix, so the Guitar strip's interface opens and the song plays through pf-host (Play from past its end starts at the top); closing the song closes it after the grace (only the guitar: no mic light)",
    alone.grace === 1 && alone.closed === 0 && !alone.inVoice && alone.holds === 'jam' && alone.users === 1 && alone.rec && alone.playing && alone.popped && alone.after === 0 && !alone.jamHold,
    JSON.stringify(alone)
  );
  check(
    'jam out of voice opens only the guitar (no voice mic: no OS mic light); the mixer makes the mix whole, closing it goes back',
    alone.parts === 'guitar' && alone.whole === 2 && alone.back === 1,
    JSON.stringify(alone)
  );
  await shot(A, 'e2e-jam-alice.png');
  await shot(B, 'e2e-jam-bob.png');

  const jamDir = path.join(hostDir, 'jam');
  const files = fs.readdirSync(jamDir).length - kept;
  const cached = await B(`const f = jam.fetches; $('jam-close').click(); jam.buffers.clear(); jam.peaks.clear(); jam.downloads.clear(); document.querySelector('#jams .jam-song').click();
    await until(() => jam.song && jam.peaks.size === 2); return { again: jam.fetches - f }`);
  check('jam: a reopened song comes from the local disk cache (no downloads)', cached.again === 0, JSON.stringify(cached));
  const gone = await A(`$('jam-delete').click(); $('confirm-yes').click(); await until(() => !$('jam-dialog').open && !jam.list.length);
    $('mixer').showModal(); $('mixer').querySelector('[aria-label="Input 1 low latency"]').click(); await rtc.rebuilding; $('mixer').close();
    return { open: $('jam-dialog').open, list: jam.list.length, users: rtc.nativeUsers }`);
  await sleep(500);
  check(
    'jam: alice deletes the song; the host deletes its files; nothing about it went to chat',
    files ===
      10 /* the import, the loop take, the take on a track's picked Input, two strips' takes (two tracks' Inputs, #719), the guitar's and the aux vocal's take, a guitar's and a mic's take, the punch take */ &&
      !gone.open &&
      gone.list === 0 &&
      fs.readdirSync(jamDir).length === kept &&
      gone.users === 0 &&
      !(await A(`return [...document.querySelectorAll('#messages li')].some((li) => /E2E song|take/i.test(li.textContent))`)) &&
      !(await B(`return $('jam-dialog').open || jam.list.length`)),
    JSON.stringify({ files, kept, gone, after: fs.readdirSync(jamDir).length })
  );
}

// Playing together (together.js), A and B in one voice channel: A starts the click from the voice bar's popover; B's app
// schedules each beat at the same room time (on this one computer: the same moment, within a few ms); the click plays on
// the jam room's own context (never rtc.actx, which feeds the call): with A's input silent, B receives silence with the
// click running (the fake mic's beeps made a with/without energy comparison flaky)
async function togetherChecks(A, B) {
  const gained = gainedOn(B);
  await A(`window.realOpenT = rtc.openInput; rtc.openInput = async () => rtc.actx.createMediaStreamDestination().stream; ${REOPEN} await rtc.restartMic(); await wait(500)`);
  const before = await gained(); // the receiver's packet-loss filler alone reads ~0.001-0.004
  const a =
    await A(`await until(() => together.synced, 5000, 50); $('more-btn').click(); const r = { menu: $('call-more').matches(':popover-open') }; $('together-btn').click(); r.open = $('together-pop').matches(':popover-open') && !$('call-more').matches(':popover-open');
    $('together-bpm').value = 140; $('together-beats').value = 4; $('together-go').click();
    await until(() => together.heard.length >= 2, 5000, 50); $('together-pop').hidePopover();
    return { ...r, click: together.click, heard: together.heard.slice(0, 2), rtt: together.clock.rtt, ownCtx: !!together.ctx && together.ctx !== rtc.actx, chip: $('together-chip').checkVisibility() && $('together-chip').textContent }`);
  const b = await B(`await until(() => together.heard.length >= 2, 5000, 50); return { click: together.click, heard: together.heard.slice(0, 2), status: $('together-status').textContent }`);
  const during = await gained();
  const inTime = b.heard.every((h) => {
    const o = a.heard.find((x) => x.beat === h.beat);
    return o && o.room === h.room && Math.abs(o.local - h.local) < 5 && h.ahead > 0;
  });
  check(
    'click for everyone: A starts it from the voice bar; B schedules its first beats at the same room time (± a few ms), ahead of time',
    a.menu && a.open && a.chip === '140' && a.click?.bpm === 140 && b.click?.at === a.click.at && b.heard[0].room === b.click.at && inTime && /alice's click: 140 BPM/.test(b.status),
    JSON.stringify({ a, b })
  );
  check(
    'click for everyone: never in the call (made on its own context, not rtc.actx; A silent: B hears silence with it running)',
    a.ownCtx && before < 0.01 && during < 0.01,
    `energy +${before.toFixed(4)} without, +${during.toFixed(4)} with`
  );
  await B(`await until(() => $('together-chip').checkVisibility(), 5000, 50); $('together-chip').click()`); // anyone stops it, from the bar's chip
  check('click for everyone: anyone stops it for all', !!(await A(`return until(() => !together.click, 5000, 50)`)));
  await A(`rtc.openInput = window.realOpenT; ${REOPEN} await rtc.restartMic(); await wait(300)`);
  // a song's jam voice (voice.js): both join it from the song's header (their call moves there); there the transport's Play
  // is Play for everyone (B joins A's play) and Stop stops it for both; Leave jam voice takes each back to Lounge
  const jv = await A(`const had = new Set(jam.list.map((s) => s.id)); send({ t: 'jam', do: 'new', name: 'Jam voice' });
    await until(() => jam.list.some((s) => !had.has(s.id)), 5000, 50); const id = jam.list.find((s) => !had.has(s.id)).id; await openSong(id);
    await until(() => jam.song?.id === id, 5000, 50); $('jam-voice').click(); await until(() => state.rawMembers.find((m) => m.id === state.me)?.voice === 'jam:' + id, 5000, 50); return id`);
  const met = await B(`await openSong('${jv}'); await until(() => jam.song?.id === '${jv}', 5000, 50); $('jam-voice').click();
    return until(() => state.voice === 'jam:${jv}' && [...rtc.peers.values()].some((p) => p.pc.connectionState === 'connected'), 15000, 50)`);
  const shared = await A(
    `$('jam-play').click(); return await until(() => together.joined && $('jam-play').getAttribute('aria-label') === 'Stop', 5000, 50) && { song: together.play?.song, label: $('jam-play').getAttribute('aria-label') }`
  );
  const bJoined = await B(`return until(() => together.joined && together.play?.song === '${jv}', 5000, 50)`);
  // one metronome: while the song plays for everyone, Click for everyone is refused (the jam room's Click is the one)
  const refused = await B(`$('together-btn').click(); const r = { go: $('together-go').disabled }; sendClick(); await wait(500);
    Object.assign(r, { click: together.click, status: $('together-status').textContent }); $('together-pop').hidePopover(); return r`);
  await A(`$('jam-play').click()`); // Stop: for everyone
  const stopped = await B(`return until(() => !together.play, 5000, 50)`);
  // in the jam voice the click is the song's tempo and meter (its fields locked), and follows a change to the song
  const songClick = await A(`$('together-btn').click(); $('together-bpm').value = 140; const r = { locked: $('together-bpm').disabled && $('together-beats').disabled };
    $('together-go').click(); await until(() => together.click, 5000, 50); $('together-pop').hidePopover(); return { ...r, bpm: together.click?.bpm, beats: together.click?.beats, song: jam.song.bpm }`);
  const followed = await B(`await until(() => together.click, 5000, 50); editSong({ bpm: 90 }); return until(() => together.click?.bpm === 90, 5000, 50)`);
  await A(`send({ t: 'click' }); await until(() => !together.click, 5000, 50)`);
  check(
    "one metronome: Click for everyone is refused while a song plays for everyone; in a jam voice it is the song's tempo (fields locked) and follows a change to it",
    refused.go && !refused.click && /playing for everyone/.test(refused.status) && songClick.locked && songClick.bpm === songClick.song && songClick.beats === 4 && followed,
    JSON.stringify({ refused, songClick, followed })
  );
  check(
    "jam voice: both join the song's jam voice from its header and talk there; its Play is Play for everyone (B joins), Stop stops it for both",
    met && shared?.song === jv && shared.label === 'Stop' && bJoined && stopped,
    JSON.stringify({ met, shared, bJoined, stopped })
  );
  for (const X of [B, A]) await X(`$('jam-voice').click(); await until(() => state.voice === 'lounge', 5000, 50); $('jam-dialog').close()`);
  await A(`send({ t: 'jam', do: 'delsong', song: '${jv}' }); await until(() => [...rtc.peers.values()].some((p) => p.pc.connectionState === 'connected'), 15000, 50)`);
}

// Clip that (clip.js), both in voice: alice turns the clip buffer on from ✂ (bob sees "● clip buffer on" on her tile),
// they talk 3 s (the fake mics' beeps), the Clip that hotkey (main's handler, the tray's path: #clip-btn) keeps ~3 s of
// her mix and bob's voice, lined up; Save as a jam song makes a song (not opened) with a track per person (alice, bob),
// each a WAV clip of the clip's length from 0, uploaded through the host (saved, the clip is gone); clipped again, Make it
// a riff puts the sum in the riff bar (an MP3 from main), discarded. Off: the badge goes. The song is deleted again.
async function clipChecks(A, B) {
  const badge = (on) =>
    B(`const b = () => [...document.querySelectorAll('#call-grid .ptile')].find((x) => /alice/.test(x.textContent))?.querySelector('.clip-badge');
    return await until(() => b() && b().hidden === ${!on}) && (b().hidden || b().textContent)`);
  const a = await A(`window.clipWas = [state.muted, state.deafened]; [state.muted, state.deafened] = [false, false]; applyMicState();
    $('clipbuf-btn').click(); const r = { open: $('clip-pop').matches(':popover-open') }; $('clip-on').click();
    r.on = await until(() => clip.on && clip.rings.size === 2); r.chip = $('clip-chip').checkVisibility();
    r.mine = [...(clip.rings.get(state.me)?.srcs.keys() ?? [])].map((t) => t.id).join(); r.guitar = rtc.guitar?.getAudioTracks()[0].id; return r`); // nativeChecks left a (silent) guitar track when pf-host is built
  const shown = await badge(true);
  await sleep(3000);
  const got = await A(`$('clip-len').value = '30'; const pf = window.pingFloyd, songs = new Set(jam.list.map((s) => s.id));
    await pf.keys({ clip: 'CommandOrControl+Shift+F12' }); await pf.keys(undefined, 'clip'); const g = await until(() => clip.grab); await pf.keys({ clip: null });
    const r = { length: g?.length, names: g?.parts.map((p) => p.name).sort().join(), what: $('clip-what').textContent };
    $('clip-song').click(); r.saved = await until(() => /^Saved as|^Couldn't/.test($('clip-status').textContent), 30000) && $('clip-status').textContent;
    r.opened = !!jam.song; const id = jam.list.find((s) => !songs.has(s.id))?.id;
    if (id) { await openSong(id); await until(() => jam.song?.id === id && jam.song.tracks.length === 2 && jam.song.tracks.every((t) => t.clips.length));
      r.tracks = jam.song.tracks.map((t) => ({ name: t.name, ext: t.clips[0]?.ext, start: t.clips[0]?.start, length: t.clips[0]?.length })).sort((x, y) => x.name.localeCompare(y.name));
      $('jam-dialog').close(); send({ t: 'jam', do: 'delsong', song: id }); r.deleted = await until(() => !jam.list.some((s) => s.id === id)); }
    r.cleared = !clip.grab; // saved: the clip is gone, so clip again for the riff
    $('clip-btn').click(); const g2 = await until(() => clip.grab);
    $('clip-riff').click(); await until(() => riff.take?.bytes, 15000);
    r.riff = { want: g2 && Math.min(g2.length, RIFF_SECONDS * 48000) / 48000, length: riff.take?.length, bytes: riff.take?.bytes?.length, bar: !$('riff-bar').hidden, status: $('clip-status').textContent };
    $('riff-discard').click(); setView('call');
    $('clip-on').click(); r.off = !clip.on && !clip.rings.size && $('clip-chip').hidden; $('clip-pop').hidePopover();
    [state.muted, state.deafened] = window.clipWas; applyMicState(); return r`);
  const gone = await badge(false);
  const len = got.length / 48000;
  check(
    'clip that: ✂ opens the popover and turns the buffer on (a ring for alice\'s mix, one for bob); bob sees "● clip buffer on" on her tile, gone when she turns it off',
    a.open && a.on && a.chip && shown === '● clip buffer on' && gone === true && got.off,
    JSON.stringify({ a, shown, gone, off: got.off })
  );
  check(
    "clip that: alice's ring takes her mix and, when she has one, her guitar track",
    a.mine.split(',').length === (a.guitar ? 2 : 1) && (!a.guitar || a.mine.includes(a.guitar)),
    JSON.stringify(a)
  );
  check(
    "clip that: the hotkey keeps ~3 s of both, lined up; Save as a jam song makes a song (not opened) with a WAV track per person from 0, each the clip's length",
    len > 2.5 &&
      len < 6 &&
      got.cleared &&
      got.names === 'alice,bob' &&
      /^Saved as “Clip /.test(got.saved) &&
      !got.opened &&
      got.deleted &&
      got.tracks?.map((t) => t.name).join() === 'alice,bob' &&
      got.tracks.every((t) => t.ext === 'wav' && t.start === 0 && t.length === got.length),
    JSON.stringify(got)
  );
  check(
    'clip that: Make it a riff puts everyone summed (≤ 60 s) in the riff bar as an MP3 from main',
    got.riff.bar && got.riff.bytes > 1000 && Math.abs(got.riff.length - got.riff.want) < 0.01,
    JSON.stringify(got.riff)
  );
}

// The mixer without voice (desktop): A opens it from the footer while out of voice and its mix runs: Listen is heard, and
// a Guitar strip opens pf-host's null device and hears itself. Joining voice uses that mix (no rebuild, the interface
// stays open); Send off or a strip's Mute keeps a strip out of what B hears (a lone input leaves the direct path for Send
// off) while Listen still hears it; leaving voice keeps the mix (and the interface) while the mixer is open; closing the
// mixer stops it. Starts and ends with A in voice and B out.
async function anytimeChecks(A, B) {
  const PRE = `
    const q = (l) => $('mixer').querySelector(\`[aria-label="Input 1 \${l}"]\`);
    const heard = async () => { const a = new AnalyserNode(rtc.actx, { fftSize: 2048 }); rtc.monitor.connect(a); const b = new Float32Array(2048); let peak = 0;
      for (let i = 0; i < 6; i++) { await wait(50); a.getFloatTimeDomainData(b); for (const v of b) peak = Math.max(peak, Math.abs(v)); } rtc.monitor.disconnect(a); return peak; };
    const level = async () => { await wait(600); if (rtc.part(rtc.inputs[0])?.native) return nativeState.levels?.[rtc.inputs[0].key]?.rms ?? -100; // pf-host's meter: the PCM here is only what's sent
      const a = rtc.part(rtc.inputs[0])?.meter, b = new Float32Array(512); let s = 0;
      for (let k = 0; k < 4; k++) { await wait(30); a.getFloatTimeDomainData(b); for (const v of b) s += v * v; } return 20 * Math.log10(Math.sqrt(s / 2048) || 1e-9); };
    const opened = async () => (await window.pingFloyd.native.call('stats')).open;`;
  const energy = () => energyOf(B),
    gained = gainedOn(B);
  // B's energy once a toggle's tail has drained (packets in flight and B's jitter buffer, deeper on a loaded machine: one
  // run read 0.0061 where passing runs read 0.0004-0.003): 250 ms slices until one is quiet, at most 2 s, then gained().
  // A leak never goes quiet, so it is still measured in full. k: the loud slices before the quiet one; the checks take
  // k ≤ 3 (quiet within 1 s), so a mute or Send off that acts late (a slow ramp, the next rebuild) still fails.
  const silence = async () => {
    let k = 0;
    for (; k < 8; k++) {
      const e0 = await energy();
      await sleep(250);
      if ((await energy()) - e0 < 0.0003) break;
    }
    return { e: await gained(), k };
  };
  const native = await A('return rtc.nativeOk');
  await A(`$('leave-btn').click()`);
  const early = await A(`${PRE} const g = rtc.inputs[0]; if (${native}) asGuitar(g);
    const h = rtc.hold; rtc.hold = function (why) { rtc.hold = h; const p = h.call(this, why); $('mixer').close(); return p; }; // closed as its first build starts
    $('mixer-open').click(); await until(() => rtc.hold === h && !rtc.starting); await rtc.rebuilding; await wait(300);
    const r = { mic: !!rtc.mic, parts: rtc.mixParts.length, users: rtc.nativeUsers, device: ${native} ? await opened() : false, holds: [...rtc.holds].join() };
    if (${native}) { delete g.type; g.channel = null; } return r`);
  check(
    'the mixer closed while its first build runs: nothing keeps running (no mix, the interface closed)',
    !early.mic && early.parts === 0 && early.users === 0 && !early.device && early.holds === '',
    JSON.stringify(early)
  );
  const out = await A(`${PRE} const real = window.realGetMic = rtc.getMic; window.builds = 0; rtc.getMic = function () { builds++; return real.call(this); };
    $('mixer-open').click(); await until(() => rtc.mic && rtc.mixParts.length);
    const r = { shown: getComputedStyle($('mixer-open')).display !== 'none', open: $('mixer').open, inVoice: state.inVoice, holds: [...rtc.holds].join(),
      send: q('to call')?.getAttribute('aria-pressed') };
    const probe = new OscillatorNode(rtc.actx); probe.connect(rtc.mixParts[0].gain); probe.start();
    rtc.setListen(0, true); r.listen = await heard(); rtc.setListen(0, false); r.quiet = await heard(); probe.stop(); probe.disconnect();
    if (${native}) {
      q('low latency').click(); await rtc.rebuilding; await until(() => rtc.part(rtc.inputs[0])?.native);
      rtc.setGain(0, fromDb(18)); // the null device's tone is quiet: as loud as a guitar sits with voices
      r.rms = await level(); r.users = rtc.nativeUsers; r.device = await opened();
      $('strips').querySelector('section[aria-label="Input 1"] .lamp.listen').click(); r.hear = rtc.inputs[0].listen;
    }
    window.mic0 = rtc.mic; window.builds0 = builds; return r`);
  check(
    'mixer outside voice: the footer button opens it, its mix runs (Send on by default) and Listen is heard',
    out.shown && out.open && !out.inVoice && out.holds === 'mixer' && out.send === 'true' && out.listen > 0 && out.quiet === 0,
    JSON.stringify(out)
  );
  if (native)
    check(
      'mixer outside voice: a Guitar strip opens the interface (null device), streams into the mix and hears itself',
      out.users === 1 && out.device && out.rms > -40 && out.hear,
      JSON.stringify(out)
    );
  A(`$('voice-channel').click()`);
  B(`$('voice-channel').click()`);
  const joined = { state: await connected(A), ...(await A(`return { same: rtc.mic === mic0, builds: builds - builds0, users: rtc.nativeUsers, holds: [...rtc.holds].sort().join() }`)) };
  check(
    'joining voice uses the running mix: no rebuild, the interface stays open',
    joined.state === 'connected' && joined.same && joined.builds === 0 && joined.users === (native ? 1 : 0) && joined.holds === 'mixer,voice',
    JSON.stringify(joined)
  );
  const SEND = `$('strips').querySelector('[aria-label="Input 1 to call"]').click(); await rtc.rebuilding; await wait(300);`;
  if (native) {
    const on = await gained();
    const hush = await A(
      `${PRE} ${SEND} return { send: rtc.inputs[0].send, pressed: q('to call').getAttribute('aria-pressed'), saved: JSON.parse(localStorage.inputs)[0].send, rms: await level(), listen: rtc.inputs[0].listen }`
    );
    const off = await silence();
    await A(`${PRE} ${SEND}`);
    check(
      'guitar Send off: B stops hearing it (its PCM is muted in the voice bus); the strip still plays and hears itself',
      on > 0.005 && off.e < 0.005 && off.k <= 3 && hush.send === false && hush.pressed === 'false' && hush.saved === false && hush.rms > -40 && hush.listen,
      JSON.stringify({ on, off, hush })
    );
    await A(`$('leave-btn').click()`);
    const left = await A(`${PRE} return { inVoice: state.inVoice, same: rtc.mic === mic0, users: rtc.nativeUsers, device: await opened(), rms: await level(), listen: rtc.inputs[0].listen }`);
    A(`$('voice-channel').click()`);
    const back = { state: await connected(A), ...(await A(`return { same: rtc.mic === mic0, builds: builds - builds0 }`)) };
    check(
      "leaving voice with the mixer open keeps the guitar's interface and monitoring; rejoining reuses the mix",
      !left.inVoice && left.same && left.users === 1 && left.device && left.rms > -40 && left.listen && back.state === 'connected' && back.same && back.builds === 0,
      JSON.stringify({ left, back })
    );
    await A(
      `${PRE} $('strips').querySelector('section[aria-label="Input 1"] .lamp.listen').click(); rtc.setGain(0, 1); $('strips').querySelector('[aria-label="Input 1 low latency"]').click(); await rtc.rebuilding;`
    );
  }
  // a lone voice input with a steady tone: Send on is sent direct; Send off takes it into Web Audio with its send at 0
  const sentIsMic = `[...rtc.peers.values()][0].micSender.track === rtc.mic.getAudioTracks()[0]`;
  const direct =
    await A(`${PRE} window.realOpen = rtc.openInput; const c = window.toneCtx = new AudioContext(); const o = new OscillatorNode(c, { frequency: 330 }); const d = c.createMediaStreamDestination();
    o.connect(d); o.start(); rtc.openInput = async () => new MediaStream([d.stream.getAudioTracks()[0].clone()]); ${REOPEN} await rtc.restartMic(); await wait(300);
    return { direct: rtc.direct(), sent: ${sentIsMic}, users: rtc.nativeUsers }`);
  const voiceOn = await gained();
  const hushed = await A(`${PRE} const t = rtc.mic.getAudioTracks()[0]; $('strips').querySelector('[aria-label="Input 1 to call"]').click();
    const now = { enabled: t.enabled, onAir: rtc.mic.getAudioTracks()[0] === t }; await rtc.rebuilding; await wait(300);
    rtc.setListen(0, true); return { now, direct: rtc.direct(), send: rtc.inputs[0].send, listen: await heard() }`);
  const voiceOff = await silence();
  check(
    'Send off: a lone voice input leaves the direct path, B hears nothing of it, Listen still hears it',
    direct.direct &&
      direct.sent &&
      direct.users === 0 &&
      voiceOn > 0.005 &&
      hushed.now.onAir &&
      hushed.now.enabled === false &&
      !hushed.direct &&
      hushed.send === false &&
      hushed.listen > 0 &&
      voiceOff.e < 0.005 &&
      voiceOff.k <= 3,
    JSON.stringify({ direct, voiceOn, hushed, voiceOff })
  );
  // (b) Send toggled while a mix is being built: the new mix gets it (two strips, the second muted: a Web Audio mix)
  const race = await A(`${PRE} ${SEND} rtc.inputs.push({ id: '', gain: 1, muted: true }); await rtc.restartMic();
    const real = rtc.getMic; rtc.getMic = async function () { const r = await real.call(this); rtc.getMic = real; $('strips').querySelector('[aria-label="Input 1 to call"]').click(); return r; };
    await rtc.restartMic(); await rtc.rebuilding; await wait(300);
    return { send: rtc.inputs[0].send, gain: rtc.part(rtc.inputs[0])?.send?.gain.value, direct: rtc.direct() }`);
  const raceOff = await silence();
  // (c) a browser strip's Mute in that 2-input mix: only friends stop hearing it (like Send off); its meter and Listen go on
  await A(`${PRE} ${SEND}`);
  const muteOn = await gained();
  const mute = await A(`${PRE} $('strips').querySelector('section[aria-label="Input 1"] .lamp.mute').click(); await wait(300); rtc.setListen(0, true);
    return { muted: rtc.inputs[0].muted, send: rtc.inputs[0].send, pressed: $('strips').querySelector('section[aria-label="Input 1"] .lamp.mute').getAttribute('aria-pressed'),
      direct: rtc.direct(), rms: await level(), listen: await heard() }`);
  const muteOff = await silence();
  await A(`${PRE} rtc.inputs.pop(); rtc.inputs[0].send = true; rtc.inputs[0].muted = false; await rtc.restartMic(); renderMixer();`);
  check(
    'Send toggled during a rebuild: the new mix has it off and B hears nothing',
    race.send === false && race.gain === 0 && !race.direct && raceOff.e < 0.005 && raceOff.k <= 3,
    JSON.stringify({ race, raceOff })
  );
  check(
    "a browser strip's Mute: B hears nothing of it, its meter and Listen still get it",
    muteOn > 0.005 && muteOff.e < 0.005 && muteOff.k <= 3 && mute.muted && mute.send === true && mute.pressed === 'true' && !mute.direct && mute.rms > -40 && mute.listen > 0,
    JSON.stringify({ muteOn, mute, muteOff })
  );
  // (d) a strip added or removed in place (the persistent bus): the first input a 330 Hz tone (sent direct, then taken into
  // the mix as a clone of its track), the added ones silent and muted, opens counted. Only the new device opens, the first
  // strip's part, the bus and the sent track stay, the bus never drops (sampled every 10 ms), and B's energy holds across
  // the add and the removal: removing one keeps the other on air
  const BUS = `${PRE} const sent = () => [...rtc.peers.values()][0].micSender.track;
    const watch = () => { const bus = rtc.bus?.gain, a = new AnalyserNode(rtc.actx, { fftSize: 1024 }), b = new Float32Array(1024); bus?.connect(a);
      let min = 1, on = true; const t0 = performance.now(); // a new analyser reads zeros at first
        (async () => { while (on) { a.getFloatTimeDomainData(b); let p = 0; for (const v of b) p = Math.max(p, Math.abs(v)); if (performance.now() - t0 > 100) min = Math.min(min, p); await wait(10); } })();
      return () => { on = false; bus?.disconnect(a); return bus ? +min.toFixed(3) : null; }; };
    const step = async (edit) => { const mic = rtc.mic, first = rtc.part(rtc.inputs[0]), stop = watch(); await wait(200); window.opens = 0; const t = performance.now(); edit(); await rtc.restartMic(); renderMixer();
      const r = { ms: Math.round(performance.now() - t), opens, same: rtc.mic === mic && sent() === mic.getAudioTracks()[0], kept: rtc.part(rtc.inputs[0]) === first,
        order: rtc.mixParts.every((p, k) => p.input === rtc.inputs[k]) }; await wait(300); r.min = stop(); return r; };`;
  const across = async (code) => {
    const e0 = await energy();
    const [r] = await Promise.all([A(`${BUS} ${code}`), sleep(1500)]);
    return { ...r, energy: (await energy()) - e0 };
  };
  const second =
    await A(`${BUS} window.toneOpen = rtc.openInput; window.opens = 0; window.busTone = new OscillatorNode(rtc.actx, { frequency: 330 }); const td = rtc.actx.createMediaStreamDestination(); busTone.connect(td); busTone.start();
    rtc.openInput = async (x) => { opens++; return x === rtc.inputs[0] ? new MediaStream([td.stream.getAudioTracks()[0].clone()]) : rtc.actx.createMediaStreamDestination().stream; };
    rtc.part(rtc.inputs[0]).stream.getTracks().forEach((t) => t.stop()); await rtc.restartMic(); /* an ended track is reopened: the tone now */ await wait(300); const r = await step(() => rtc.inputs.push({ id: '', gain: 1, muted: true })); return r`);
  const base = await gained();
  const third = await across(`return step(() => rtc.inputs.push({ id: '', gain: 1, muted: true }))`);
  const removed = await across(`return step(() => rtc.inputs.splice(1, 1))`);
  // an app joining a lone mic takes it into the mix with a send, on its kept device (a direct part has none: it was once
  // reused and its track stopped); here an app that isn't open, a silent strip in error. Removed: direct again. Then a Low
  // latency strip in error (no interface: no Web Audio nodes) beside the mic: the mix still builds and the mic reaches B
  const withApp = await A(`${PRE} rtc.inputs.splice(1); await rtc.restartMic(); window.opens = 0; rtc.inputs.push({ app: 'Nope', gain: 1 }); await rtc.restartMic(); renderMixer();
    const p = rtc.part(rtc.inputs[0]); return { opens, send: !!p.send, live: p.stream?.getAudioTracks()[0]?.readyState, app: rtc.part(rtc.inputs[1])?.error ?? null }`);
  const appOn = await gained();
  const noApp = await A(`${PRE} rtc.inputs.pop(); await rtc.restartMic(); renderMixer(); return { direct: rtc.micDirect, live: rtc.mic.getAudioTracks()[0].readyState }`);
  const appOff = await gained();
  const broken = await A(`${PRE} rtc.inputs.push({ type: 'guitar', key: 'e2e-broken', native: {}, gain: 1 });
    const built = await Promise.race([rtc.restartMic().then(() => true, (e) => e.message), wait(8000).then(() => 'timeout')]); renderMixer();
    const g = rtc.part(rtc.inputs[1]); return { built, error: g?.error ?? null, level: g?.level().rms, send: !!rtc.part(rtc.inputs[0])?.send }`);
  const brokenOn = await gained();
  await A(`${PRE} busTone.stop(); rtc.inputs.splice(1); rtc.openInput = toneOpen; ${REOPEN} await rtc.restartMic(); renderMixer();`);
  console.log(`      add a second input (direct → mix): ${second.ms} ms; a third: ${third.ms} ms; remove one: ${removed.ms} ms`);
  check(
    "a strip added or removed in place: only its device opens, the first strip, the bus and the sent track stay (no gap), B's energy holds across it; removing one keeps the other on air",
    second.opens === 1 && second.order && third.opens === 1 && removed.opens === 0 && [third, removed].every((s) => s.same && s.kept && s.order && s.min > 0.1 && s.energy > base * 0.8),
    JSON.stringify({ second, base, third, removed })
  );
  check(
    'an app joining a lone mic: the mic goes into the mix with a send on its kept device, B hears it; the app gone, direct and heard; a Low latency strip in error beside it: the mix builds, the mic heard',
    withApp.opens === 0 &&
      withApp.send &&
      withApp.live === 'live' &&
      !!withApp.app &&
      appOn > base * 0.8 &&
      noApp.direct &&
      noApp.live === 'live' &&
      appOff > base * 0.8 &&
      broken.built === true &&
      !!broken.error &&
      broken.level === -100 &&
      broken.send &&
      brokenOn > base * 0.8,
    JSON.stringify({ withApp, appOn, noApp, appOff, broken, brokenOn, base })
  );
  const after = await A(`${PRE} const mic = rtc.mic; $('leave-btn').click(); await wait(300);
    const r = { inVoice: state.inVoice, peers: rtc.peers.size, same: rtc.mic === mic, holds: [...rtc.holds].join(), listen: await heard() };
    $('mixer').close(); await wait(200); Object.assign(r, { closed: [rtc.mic, [...rtc.holds].join(), rtc.mixParts.length].join() });
    rtc.setListen(0, false); rtc.inputs[0].send = true; saveInputs(); rtc.openInput = realOpen; toneCtx.close(); rtc.getMic = realGetMic; return r`);
  check(
    'leaving voice with the mixer open: the mix and Listen go on; closing the mixer stops the mix',
    !after.inVoice && after.peers === 0 && after.same && after.holds === 'mixer' && after.listen > 0 && after.closed === ',,0',
    JSON.stringify(after)
  );
  await B(`$('leave-btn').click()`);
  A(`$('voice-channel').click()`);
  for (const t = Date.now(); !(await A('return state.inVoice')) && Date.now() - t < 5000;) await sleep(100);
}

// The in-game overlay (#710; desktop/overlay.ts, renderer/overlay-feed.ts, overlay.ts), A and B in voice: its switch in User
// settings opens its own window (no window.pingFloyd), which shows the call with a ring on whoever talks (the fake mics
// beep) and takes no clicks; its hotkey (main's handler: test copies register no OS keys) makes it live, and its Mute
// mutes A through the tray's path; Back to game and the switch off close it again.
async function overlayChecks(X, port) {
  const target = async () => (await (await fetch(`http://127.0.0.1:${port}/json`)).json()).find((t) => t.type === 'page' && t.url.endsWith('overlay.html'));
  const SWITCH = `$('us-overlay').querySelector('[role="switch"]')`;
  const set = await X(`const pf = window.pingFloyd; await pf.keys({ ...(await pf.keys()).keys, overlay: 'CommandOrControl+Shift+O' });
    const r = { hidden: (await pf.keys()).status.overlay === undefined, muted: state.muted }; ${SWITCH}.click(); r.on = localStorage.overlay; return r`);
  const t = await until(target, 5000);
  check('in-game overlay: its switch opens its window (and only then registers its hotkey)', !!t && set.hidden && set.on === 'on', JSON.stringify({ set, url: t?.url }));
  if (!t) return;
  const ov = await connect(t.webSocketDebuggerUrl.replace(/^ws:\/\/[^/]+/, `ws://127.0.0.1:${port}`));
  const O = ov.evaluate;
  // A's mic a steady tone: the fake mic's 20 ms beeps (every 500 ms) can fall between the speaking light's 10 ms reads (every
  // 100 ms) for good, as both keep step on an idle runner
  await X(`window.realOpen = rtc.openInput; const o = (window.ovTone = new OscillatorNode(rtc.audio(), { frequency: 440 })), d = rtc.audio().createMediaStreamDestination();
    o.connect(d); o.start(); rtc.openInput = async () => new MediaStream([d.stream.getAudioTracks()[0].clone()]); ${REOPEN} await changeInputs(() => {})`);
  try {
    const seen = await until(
      () =>
        O(`const rows = [...document.querySelectorAll('.ov-person')]; const talk = rows.filter((li) => li.classList.contains('speaking')).map((li) => li.querySelector('.ov-name').textContent);
        return talk.length && { names: rows.map((li) => li.querySelector('.ov-name').textContent).sort().join(), talk, live: document.body.classList.contains('live'), off: document.getElementById('ov-mute').disabled, preload: typeof window.pingFloyd }`),
      10000
    );
    if (process.env.SHOTS) fs.writeFileSync(path.join(process.env.SHOTS, 'overlay-1-call.png'), Buffer.from((await ov.send('Page.captureScreenshot', { format: 'png' })).result.data, 'base64'));
    check(
      'in-game overlay: shows alice and bob with a ring on whoever talks, takes no clicks, has no window.pingFloyd',
      seen?.names === 'alice,bob' && seen.talk.length > 0 && !seen.live && seen.off && seen.preload === 'undefined',
      JSON.stringify(seen)
    );
    const was = await X(`await window.pingFloyd.keys(undefined, 'overlay'); return { muted: state.muted, status: (await window.pingFloyd.keys()).status.overlay }`);
    const live = await until(() => O(`return document.body.classList.contains('live') && !document.getElementById('ov-mute').disabled`), 3000);
    if (process.env.SHOTS) fs.writeFileSync(path.join(process.env.SHOTS, 'overlay-2-live.png'), Buffer.from((await ov.send('Page.captureScreenshot', { format: 'png' })).result.data, 'base64'));
    await O(`document.getElementById('ov-mute').click()`);
    const muted = await until(() => X(`return state.muted !== ${was.muted}`), 3000);
    const shown = await until(() => O(`return document.getElementById('ov-mute').getAttribute('aria-pressed') === String(${!was.muted})`), 3000);
    await O(`document.getElementById('ov-mute').click(); document.getElementById('ov-done').click()`);
    const back = await until(() => X(`return state.muted === ${was.muted}`), 3000);
    const done = await until(() => O(`return !document.body.classList.contains('live')`), 3000);
    check(
      "in-game overlay: its hotkey makes it live, its Mute toggles A's mute (and shows it), Back to game gives the clicks back",
      was.status === '' && live && muted && shown && back && done,
      JSON.stringify({ was, live, muted, shown, back, done })
    );
  } finally {
    ov.close();
    await X(`rtc.openInput = realOpen; ovTone.stop(); ${REOPEN} await changeInputs(() => {})`);
  }
  await X(`${SWITCH}.click()`);
  const gone = await until(async () => !(await target()), 5000);
  const after = await X(`return { on: localStorage.overlay ?? null, status: (await window.pingFloyd.keys()).status.overlay }`);
  check('in-game overlay: switched off, its window closes and its hotkey is let go', gone && after.on === null && after.status === undefined, JSON.stringify(after));
}

// Desktop: the mixer opens in its own window (popMixer): the #mixer node moves into an about:blank window of the page's
// realm. Its document is its own (stylesheet, icons), it gets no window.pingFloyd and can't navigate or open windows,
// its meters run on its own frames, its dialogs open in it, and closing it (its × or the mixer's Close) brings the node
// back and releases the mix. X has the mixer closed; port is X's debugging port. Icons: any shown one draws (the first
// can be #833's phones-only ⋯, display: none here).
async function popoutChecks(X, port) {
  const pages = async () => (await (await fetch(`http://127.0.0.1:${port}/json`)).json()).filter((t) => t.type === 'page').length;
  const OPEN = `$('mixer-open').click(); await until(() => rtc.holds.has('mixer') && $('mixer').querySelector('.strip'), 5000);`;
  const out = await X(`${OPEN} const m = $('mixer'), d = m.ownerDocument, w = d.defaultView;
    let frames = 0; const raf = w.requestAnimationFrame; w.requestAnimationFrame = function (f) { frames++; return raf.call(this, f); };
    const moves = new Set(); for (let i = 0; i < 20; i++, await wait(100)) moves.add([...m.querySelectorAll('.meter b')].map((b) => b.style.transform).join());
    w.requestAnimationFrame = raf;
    const r = { own: d !== document && w === mixWin && d.body.classList.contains('mixer-window'), open: m.open, title: d.title, frames, moves: moves.size,
      css: w.getComputedStyle(m).position === 'static' && w.getComputedStyle(d.querySelector('.icons')).display === 'none',
      icon: [...m.querySelectorAll('use')].some((u) => u.getBBox().width > 0), preload: typeof w.pingFloyd };
    localStorage.theme = 'light'; applyTheme(); r.light = d.documentElement.dataset.theme; delete localStorage.theme; applyTheme(); r.dark = d.documentElement.dataset.theme; // theme.js
    for (const id of ['ll-help', 'fx-dialog', 'add-dialog', 'daw-help']) { $(id).showModal(); r[id] = $(id).ownerDocument === d && $(id).matches(':modal') && w.getComputedStyle($(id)).display !== 'none'; $(id).close(); }
    m.querySelector('[aria-label="Add input to the mix"]').click(); r.guessFocused = d.activeElement === $('add-dialog').querySelector('[autofocus]') && !!d.activeElement; $('add-dialog').close();
    // a strip's settings open there, inside its window, focused; a render keeps them open
    const slot = m.querySelector('.set-slot'); slot.click(); await wait(150); const pop = () => m.querySelector('.strip-pop'), b = pop().getBoundingClientRect();
    r.settings = pop().matches(':popover-open') && pop().contains(d.activeElement) && b.left >= 0 && b.right <= w.innerWidth && b.bottom <= w.innerHeight && slot.ariaExpanded === 'true';
    const focused = d.activeElement; renderMixer(); r.settingsKept = pop().matches(':popover-open') && d.activeElement?.getAttribute('aria-label') === focused.getAttribute('aria-label') && d.activeElement !== focused;
    pop().hidePopover(); r.stillOpen = m.open;
    // To call is a Svelte component (S7): its delegated click still works once the node moved into this window
    const was = rtc.protect; $('protect').click(); r.protect = rtc.protect !== was && $('protect').ariaPressed === String(rtc.protect); $('protect').click(); r.protect &&= rtc.protect === was; return r`);
  check(
    "desktop mixer: its own window (own document, stylesheet, icons), meters on its frames, its dialogs and a strip's settings open in it, Add input's guess focused there",
    out.own &&
      out.open &&
      out.title === 'Mixer · Ping Floyd' &&
      out.css &&
      out.icon &&
      out.frames > 0 &&
      out.moves > 1 &&
      out['ll-help'] &&
      out['fx-dialog'] &&
      out['add-dialog'] &&
      out['daw-help'] &&
      out.guessFocused &&
      out.settings &&
      out.settingsKept &&
      out.stillOpen &&
      out.protect,
    JSON.stringify(out)
  );
  check("the mixer's window has no window.pingFloyd", out.preload === 'undefined', out.preload);
  check("the mixer's window follows the theme while open (Light, then Dark again)", out.light === 'light' && out.dark === 'dark', JSON.stringify({ light: out.light, dark: out.dark }));
  const n = await pages();
  // a page there would get the mixer's controls (and its links open in the browser): no navigation, no popups (not even about:blank)
  await X(`const w = mixWin; setTimeout(() => { w.location.href = 'https://example.com/'; }, 0); w.open('about:blank', '_blank');
    const a = Object.assign(w.document.createElement('a'), { href: 'about:blank', target: '_blank' }); w.document.body.append(a); a.click(); a.remove();`);
  await sleep(1500);
  const locked = await X(`return { url: mixWin?.location.href, there: $('mixer').ownerDocument === mixWin?.document, open: $('mixer').open }`);
  check("the mixer's window can't navigate or open windows", n === 2 && (await pages()) === 2 && locked.url === 'about:blank' && locked.there && locked.open, JSON.stringify({ n, locked }));
  // closed from outside (its ×, Alt+F4) with the effects dialog open: the node comes back, the mix is released, its size and place are kept (main.js)
  const shut =
    await X(`const size = [mixWin.outerWidth, mixWin.outerHeight, mixWin.screenX, mixWin.screenY].join(); $('fx-dialog').showModal(); mixWin.close(); await until(() => !($('mixer').open || mixWin), 3000);
    return { open: $('mixer').open, back: $('mixer').ownerDocument === document && document.body.contains($('mixer')), win: mixWin, hold: rtc.holds.has('mixer'), fx: $('fx-dialog').open, size }`);
  check(
    "closing the mixer's window closes the mixer: the node back in the page, no mixer hold, its effects dialog closed",
    !shut.open && shut.back && shut.win === null && !shut.hold && !shut.fx && (await pages()) === 1,
    JSON.stringify(shut)
  );
  // reopened there (its effects dialog opens again) and closed by its window again (its header and Close are hidden there)
  const again = await X(`${OPEN} const r = { own: $('mixer').ownerDocument !== document, size: [mixWin.outerWidth, mixWin.outerHeight, mixWin.screenX, mixWin.screenY].join() };
    $('fx-dialog').showModal(); r.fx = $('fx-dialog').matches(':modal'); $('fx-dialog').close(); mixWin.close();
    await until(() => !($('mixer').open || mixWin), 3000); return { ...r, open: $('mixer').open, back: $('mixer').ownerDocument === document, win: mixWin, hold: rtc.holds.has('mixer') }`);
  const near = (a, b) => a.split(',').every((v, i) => Math.abs(v - b.split(',')[i]) <= 2); // ±2 px: rounding at a scaled display
  check(
    'reopened at its size and place, its dialogs work; closed by its window again',
    again.own && again.fx && near(again.size, shut.size) && !again.open && again.back && again.win === null && !again.hold && (await pages()) === 1,
    JSON.stringify(again)
  );
}

// Desktop: ⧉ moves the song into its own window (popOut, like the mixer's): its own document, no window.pingFloyd, Import
// and play/stop there (frames from its window, waveforms from its observers), ask() opens over it, the mixer can be out
// at the same time, and closing it from outside (an ask() still open) closes the song with the node and the confirm
// back in the page. Its own song, deleted at the end. port is X's debugging port.
async function jamPopChecks(X, port) {
  const pages = async () => (await (await fetch(`http://127.0.0.1:${port}/json`)).json()).filter((t) => t.type === 'page').length;
  const out = await X(`$('add-jam').click(); await until(() => jam.song); const id = jam.song.id; $('jam-popout').click(); await until(() => jamWin);
    const w = jamWin, d = $('jam-dialog').ownerDocument; await until(() => w.getComputedStyle($('jam-popout')).display === 'none'); // its stylesheet loads after the move
    const r = { id, own: d === w?.document && d.body.classList.contains('jam-window'), title: d.title, modal: $('jam-dialog').matches(':modal'), preload: typeof w?.pingFloyd,
      button: w?.getComputedStyle($('jam-popout')).display, focus: d.activeElement === $('jam-play'), input: $('jam-import').ownerDocument === d,
      bar: ['jam-play', 'jam-plays-for', 'jam-rec'].map((x) => { const b = $(x).getBoundingClientRect(); return [x, Math.round(b.width), Math.round(b.top)]; }), recLeftOfLcd: $('jam-rec').getBoundingClientRect().right <= d.querySelector('.jam-lcd').getBoundingClientRect().left }; // Record beside Plays for, not pushed out by it (select's global width: 100%)
    const rate = 48000, n = rate * 4, v = wav16(Int16Array.from({ length: n }, (_, i) => Math.sin(i / 15) * 9000), rate); // a 4 s 16-bit mono WAV (clip-ring.js)
    const dt = new DataTransfer(); dt.items.add(new File([v.buffer], 'Popped.wav')); $('jam-import').files = dt.files; $('jam-import').dispatchEvent(new Event('change'));
    await until(() => jam.song?.tracks.length && jam.peaks.size); await wait(300);
    r.track = jam.song.tracks[0]?.name; r.seen = [...d.querySelectorAll('#jam-rows .jam-clip')].some((b) => b.seen);
    const pdt = new w.DataTransfer(); pdt.items.add(new w.File([v.buffer], 'Dropped there.wav')); const pq = $('jam-tracks').getBoundingClientRect(); // a drop in its window: a new track
    const pev = new w.DragEvent('drop', { dataTransfer: pdt, clientX: pq.left + 400, clientY: pq.bottom - 4, bubbles: true, cancelable: true }); $('jam-tracks').dispatchEvent(pev);
    await until(() => jam.song.tracks.length === 2); r.dropped = [pev.defaultPrevented, jam.song.tracks[1]?.name].join();
    let frames = 0; const raf = w.requestAnimationFrame; w.requestAnimationFrame = function (f) { frames++; return raf.call(this, f); };
    $('jam-play').click(); await until(() => jamPlaying() && nowPos() > 48000 * 0.3); r.label = $('jam-play').getAttribute('aria-label'); r.pos = nowPos();
    $('jam-play').click(); await until(() => !jamPlaying()); w.requestAnimationFrame = raf; r.frames = frames; r.stopped = !jamPlaying();
    $('jam-delete').click(); r.ask = $('confirm-dialog').ownerDocument === d && $('confirm-dialog').matches(':modal'); $('confirm-dialog').querySelector('[value="cancel"]').click();
    r.kept = !$('confirm-dialog').open && jam.song?.id === id; return r`);
  check(
    'jam pop-out: ⧉ moves the song into its own window (own document, modal there, no window.pingFloyd, no ⧉ there; Play, Plays for and Record on one row, Plays for not stretched); Import there; its waveforms seen; a WAV dropped there makes a track',
    out.own &&
      out.title === 'Jam room · Ping Floyd' &&
      out.modal &&
      out.preload === 'undefined' &&
      out.button === 'none' &&
      out.focus &&
      out.input &&
      out.bar.every(([, w, top]) => w > 30 && Math.abs(top - out.bar[0][2]) < 8) &&
      out.bar[1][1] < 260 &&
      out.recLeftOfLcd &&
      out.track === 'Popped' &&
      out.seen &&
      out.dropped === 'true,Dropped there',
    JSON.stringify(out)
  );
  check(
    'jam pop-out: play and stop through $ with frames from its window; ask() opens over it (Cancel keeps the song)',
    out.label === 'Stop' && out.pos > 48000 * 0.3 && out.frames > 0 && out.stopped && out.ask && out.kept && (await pages()) === 2,
    JSON.stringify(out)
  );
  // Gain… left open in its window while another song opens there (the sidebar, a follow): it closes, and its change goes to the song it was made in
  const left = await X(`$('add-jam').click(); await until(() => jam.song && jam.song.id !== '${out.id}'); const b = jam.song.id;
    document.querySelector('#jams [data-id="${out.id}"]').click(); await until(() => jam.song?.id === '${out.id}' && $('jam-rows').querySelector('.jam-clip'));
    const t = jam.song.tracks[0]; openEdit($('jam-rows').querySelector('.jam-clip'), t, t.clips[0], 'gain');
    const g = editPop.querySelector('[data-k="gain"]'); g.value = -6; g.dispatchEvent(new jamWin.Event('input')); g.dispatchEvent(new jamWin.Event('change'));
    document.querySelector(\`#jams [data-id="\${b}"]\`).click(); const r = { open: editPop.matches(':popover-open') }; await wait(500);
    document.querySelector('#jams [data-id="${out.id}"]').click(); await until(() => jam.song?.id === '${out.id}'); r.gain = Math.round(toDb(jam.song.tracks[0].clips[0].gain ?? 1));
    send({ t: 'jam', do: 'delsong', song: b }); r.gone = await until(() => !jam.list.some((s) => s.id === b)); return r`);
  check(
    'jam pop-out: Gain… left open while another song opens in its window closes, and its change lands on the song it was made in',
    !left.open && left.gain === -6 && left.gone,
    JSON.stringify(left)
  );
  // the mixer out at the same time: both windows, each node in its own; closing the mixer's window leaves the song where it is
  const both = await X(`$('mixer-open').click(); await until(() => rtc.holds.has('mixer') && $('mixer').querySelector('.strip'));
    const r = { mixer: $('mixer').ownerDocument === mixWin?.document, jam: $('jam-dialog').ownerDocument === jamWin?.document, apart: mixWin !== jamWin };
    mixWin.close(); await until(() => !mixWin); r.mixerBack = $('mixer').ownerDocument === document && !$('mixer').open;
    r.jamStays = $('jam-dialog').ownerDocument === jamWin?.document && $('jam-dialog').open; return r`);
  check(
    'jam pop-out: the mixer and the song in their own windows at once; closing the mixer leaves the song out',
    both.mixer && both.jam && both.apart && both.mixerBack && both.jamStays && (await pages()) === 2,
    JSON.stringify(both)
  );
  // the song's chat in its own window (chat.js song chat): Chat opens the panel there, Enter in its box sends, the message is drawn there; Escape closes the panel, not the song
  const talk = await X(`const d = jamWin.document; $('jam-chat-btn').click(); await wait(200);
    const r = { panel: $('jam-chat').ownerDocument === d && !$('jam-chat').hidden, focus: d.activeElement === $('jam-chat-input') };
    $('jam-chat-input').value = 'popped hello'; $('jam-chat-input').dispatchEvent(new jamWin.KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }));
    await until(() => $('jam-chat-list').textContent.includes('popped hello')); r.drawn = $('jam-chat-list').textContent.includes('popped hello');
    $('jam-dialog').dispatchEvent(new jamWin.Event('cancel', { cancelable: true })); r.closedPanel = $('jam-chat').hidden && $('jam-dialog').open; return r`);
  check(
    "jam pop-out: the song's Chat works in its own window (Enter sends, drawn there; Escape closes the panel, the song stays)",
    talk.panel && talk.focus && talk.drawn && talk.closedPanel,
    JSON.stringify(talk)
  );
  // closed from outside (its ×, Alt+F4) with an ask() open: the song closes, the node and the confirm come back, nothing holds the mix
  const shut = await X(`const size = [jamWin.outerWidth, jamWin.outerHeight, jamWin.screenX, jamWin.screenY].join(); $('jam-delete').click(); jamWin.close();
    await until(() => !jamWin && !$('jam-dialog').open);
    return { size, open: $('jam-dialog').open, back: $('jam-dialog').ownerDocument === document, win: jamWin, song: jam.openId, hold: rtc.holds.has('jam'), raf: jam.raf,
      confirm: $('confirm-dialog').ownerDocument === document && !$('confirm-dialog').open, playing: jamPlaying() }`);
  check(
    'jam pop-out: closing its window closes the song: the node and an open ask() back in the page (closed), no jam hold, nothing playing',
    !shut.open && shut.back && shut.win === null && shut.song === null && !shut.hold && shut.raf === 0 && shut.confirm && !shut.playing && (await pages()) === 1,
    JSON.stringify(shut)
  );
  // opens in the page again (a button each time); out again at its last size and place; × closes the window too; deleted from the page
  const again = await X(`document.querySelector('#jams [data-id="${out.id}"]').click(); await until(() => jam.song);
    const r = { docked: $('jam-dialog').ownerDocument === document && $('jam-dialog').matches(':modal') }; $('jam-popout').click(); await until(() => jamWin?.outerWidth > 0); // laid out after window.open returns
    r.size = [jamWin.outerWidth, jamWin.outerHeight, jamWin.screenX, jamWin.screenY].join(); $('jam-close').click(); await until(() => !jamWin && !$('jam-dialog').open);
    r.closed = !$('jam-dialog').open && $('jam-dialog').ownerDocument === document && jam.openId === null;
    document.querySelector('#jams [data-id="${out.id}"]').click(); await until(() => jam.song); $('jam-delete').click();
    r.askHere = $('confirm-dialog').ownerDocument === document && $('confirm-dialog').open; $('confirm-yes').click();
    await until(() => !jam.list.some((s) => s.id === '${out.id}') && !$('jam-dialog').open); r.gone = !jam.list.some((s) => s.id === '${out.id}') && !$('jam-dialog').open; return r`);
  const near = (a, b) => a.split(',').every((v, i) => Math.abs(v - b.split(',')[i]) <= 2);
  check(
    'jam pop-out: reopened in the page, out again at its size and place, × closes window and song; ask() in the page there',
    again.docked && near(again.size, shut.size) && again.closed && again.askHere && again.gone && (await pages()) === 1,
    JSON.stringify(again)
  );
}

// Check for updates by hand (main.ts checkByHand) against the shard's local feed (PF_UPDATE_FEED, feed.version): the same
// version says Checking…, then You're up to date for a few seconds; a newer one starts the update (its download 404s:
// Linux and Windows drop it, a mac keeps a Download button, so this group runs last)
async function updateChecks(A, feed) {
  const { version } = require('../package.json');
  const btn = `document.querySelector('#user-settings .check-update')`;
  await A(
    `window.seen = []; window.pingFloyd.onUpdate((u) => { seen.push((u.state ?? '') + (u.state === 'failed' ? ' (' + u.reason + ')' : '')); if (u.next) window.seenNext = u.next; }); $('me-settings').click()`
  );
  feed.version = version;
  await A(`${btn}.click()`);
  const same = await until(() => A(`return ${btn}.textContent === "You're up to date" && seen.join()`), 10000);
  const cleared = await until(() => A(`return ${btn}.textContent === 'Check for updates'`), 8000);
  check("Check for updates, same version: Checking…, then You're up to date for a few seconds", /checking,latest/.test(same) && cleared, `${same} ${cleared}`);
  feed.version = '99.0.0';
  await A(`seen = []; ${btn}.click()`);
  const newer = await until(() => A(`return seen.includes('downloading') && seenNext + ' ' + seen.join()`), 15000);
  check('Check for updates, newer version: Checking…, then it downloads 99.0.0', /^99\.0\.0 checking,downloading/.test(newer), String(newer));
  // settings shows the download (and then Restart) itself: before #960 its button just vanished there
  const inSettings = await A(`const u = document.querySelector('#user-settings .update'); return u && !u.hidden && u.textContent`);
  check('Check for updates in User settings: the download shows right there, not only at the bottom of the app', /99\.0\.0/.test(inSettings), String(inSettings));
  await A(`$('user-settings').close(); renderUpdate({ current: '${version}' })`);
}

module.exports = { launch, stop, page, sleep, connected };
if (require.main !== module) return;

// ---------- shards. The checks run in groups, each from a known start (`need`: who is in voice, A and/or B). A shard runs
// its groups in this order on its own pair of copies with its own PF_PORT_OFFSET (its Host and debugging ports, userData,
// backing track and export folder), so shards run at once. `cost`: seconds alone on a Windows PC, to balance them.
// npm run e2e runs E2E_SHARDS (default 3) shards at once; E2E_SHARD=k/n runs only shard k of n (E2E_SHARDS=1: one run, as before).
async function runShard(k, n) {
  // a 6 s 220 Hz backing track for nativeChecks (main reads PF_TEST_TRACK instead of its file dialog in test copies)
  const wav = path.join(fs.mkdtempSync(path.join(os.tmpdir(), 'pingfloyd-e2e-track-')), 'pingfloyd-e2e-track.wav'),
    n6 = 48000 * 6,
    b = Buffer.alloc(44 + n6 * 2);
  require('../desktop/export-file.ts')
    .wavHeader(n6 * 2, 1, 16, 48000)
    .copy(b);
  for (let i = 0; i < n6; i++) b.writeInt16LE(Math.round(3000 * Math.sin((2 * Math.PI * 220 * i) / 48000)), 44 + i * 2);
  fs.writeFileSync(wav, b);
  process.env.PF_TEST_TRACK = wav;
  process.env.PF_EXPORT_DIR = fs.mkdtempSync(path.join(os.tmpdir(), 'pingfloyd-e2e-export-')); // jam Export writes here (no dialogs)
  // the copies' update feed (main reads PF_UPDATE_FEED, unpackaged too): every latest*.yml at feed.version, no installers
  const feed = { version: require('../package.json').version };
  const feedServer = http.createServer((req, res) => {
    if (!/\/latest(-mac|-linux(-arm64)?)?\.yml(\?|$)/.test(req.url)) return res.writeHead(404).end();
    const v = feed.version,
      files = ['mac-arm64.dmg', 'mac-x64.dmg', 'win-x64.exe', 'linux-x86_64.AppImage', 'linux-arm64.AppImage'];
    res.end(
      `version: ${v}\nfiles:\n${files.map((f) => `  - url: PingFloyd-${v}-${f}\n    sha512: AAAA\n    size: 1\n`).join('')}path: PingFloyd-${v}-win-x64.exe\nsha512: AAAA\nreleaseDate: '2026-01-01T00:00:00.000Z'\n`
    );
  });
  await new Promise((r) => feedServer.listen(0, '127.0.0.1', r));
  process.env.PF_UPDATE_FEED = `http://127.0.0.1:${feedServer.address().port}/`;
  const procs = [launch(PA), launch(PB)];
  try {
    const A = await page(PA);
    let B = await page(PB);
    for (const X of [A, B]) await until(() => X(`return document.readyState === 'complete' && !!$('host-btn')`), 10000);
    for (const X of [A, B]) await X(`localStorage.signinHinted = '1'`); // the one-time sign-in hint (account.js) stays out of these checks

    await A(`$('name').value = 'alice'; $('password').value = 'pw'; $('host-btn').click();`);
    await until(() => A('return !!state.joined'), 5000);
    await B(`$('name').value = 'bob'; $('password').value = 'pw'; $('address').value = '127.0.0.1'; $('connect-form').requestSubmit();`);
    const members = await until(async () => {
      const m = await B(`return state.members.map((m) => m.name).join()`);
      return m === 'alice,bob' && m;
    }, 5000);
    if (k === 1 || !members) check(`join with password${k === 1 ? '' : ` (shard ${k}/${n})`}`, members === 'alice,bob', await A(`return $('connect-error').textContent`)); // e.g. the Host port busy: another copy is hosting (PF_PORT_OFFSET)
    // #418: a friend's hosted room gets an ownerKey derived for it (sync.js roomOwnerKey), never this install's own
    if (k === 1) {
      const ok = await B(`const [a] = await roomKeys(state.address), [b] = await roomKeys(state.address), [c] = await roomKeys('10.0.0.9');
        return { raw: a === ownerKey(), stable: a === b, other: a !== c, shape: /^[\\w-]{43}$/.test(a), ours: (await roomOwnerKey(ownerKey(), SERVER + '/room/x', SERVER)) === ownerKey() }`);
      check(
        'a hosted room is sent its own ownerKey: not the raw one, the same each join, another for another host (#418)',
        !ok.raw && ok.stable && ok.other && ok.shape && ok.ours,
        JSON.stringify(ok)
      );
      // every saved room live (#543), a hosted one too: alice's room saved again under its port (another address to the
      // app, so a background room) gets a lite socket; her @mention raises its rail pill and red count live, then a forget closes it.
      // B's window kept unfocused: it is the same room (its seen: key and who), so B reading the @mention there would clear the pill
      const bg = await B(`document.hasFocus = () => false; const a = '127.0.0.1:' + PORT, u = urlFor(a); localStorage['seen:' + u] = JSON.stringify({ general: 1 });
        localStorage.rooms = JSON.stringify([{ address: a, password: 'pw' }]); renderRail(); await until(() => peeked.get(a)?.latest, 5000); return a`);
      await A(`$('chat-input').value = '@bob from the background'; $('chat-form').requestSubmit()`);
      const lit = await until(
        () =>
          B(
            `const b = document.querySelector('#rail-rooms [aria-label="${bg}"]'); return b?.classList.contains('unread') && b.querySelector('.rail-count')?.textContent === '1' && b.getAttribute('aria-description')`
          ),
        5000
      );
      const shut = await B(`localStorage.rooms = '[]'; renderRail(); return !live.size`);
      const back = await until(async () => (await A(`return state.members.map((m) => m.name).join()`)) === 'alice,bob', 5000);
      check(
        'a hosted room live in the background (#543): an @mention there raises its rail pill and red count; a forget closes its socket',
        lit === 'unread, 1 mention' && shut && back,
        JSON.stringify({ lit, shut, back })
      );
    }

    // two copies can't both have the focus, and chat counts as read only in a focused window (chatInView)
    for (const X of [A, B]) await X(`document.hasFocus = () => true`);
    // who is in voice at a group's start; a shard that joins for a group sets A's Stereo on as the voice group leaves it
    const voiceAs = async (need) => {
      let joined = false;
      for (const [X, who] of [
        [A, 'A'],
        [B, 'B']
      ]) {
        const want = need.includes(who);
        if ((await X('return !!state.inVoice')) === want) continue;
        await X(want ? `$('voice-channel').click()` : `$('leave-btn').click()`);
        await until(async () => (await X('return !!state.inVoice')) === want, 5000);
        joined ||= want;
      }
      if (need === 'AB') await connected(A);
      if (joined && !(await A('return rtc.stereo'))) await A(`$('stereo').click(); await until(() => rtc.stereo, 5000); await rtc.rebuilding;`);
    };
    const groups = [
      {
        name: 'chat',
        cost: 22,
        need: '',
        run: async () => {
          await A(`$('chat-input').value = 'hi bob'; $('chat-form').requestSubmit();`);
          check('chat delivered', await until(async () => (await B(`return [...document.querySelectorAll('#messages li p')].at(-1)?.textContent`)) === 'hi bob'));
          await B(`const li = document.querySelector('#messages li[data-id]:last-of-type'); li.dispatchEvent(new PointerEvent('pointerenter')); li.querySelector('[aria-label="React ❤️"]').click()`);
          const chip =
            (await until(() => A(`const c = document.querySelector('#messages li[data-id]:last-of-type .reaction'); return c?.textContent === '❤️ 1' && [c.textContent, c.title]`))) ||
            (await A(`const c = document.querySelector('#messages li[data-id]:last-of-type .reaction'); return c && [c.textContent, c.title]`));
          check('a reaction through the hosted relay shows for the sender', chip?.[0] === '❤️ 1' && chip[1] === 'bob', JSON.stringify(chip));
          // status (people.js): main answers the computer's idle time; Show the DAW you're in asks main's `daws` (a DAWS name or none)
          const dawSt = await A(`$('me-settings').click(); $('us-activity').click(); const r = { idle: await window.pingFloyd.idleTime(), on: $('us-activity').getAttribute('aria-pressed') };
        await statusTick(); r.daw = daw ?? null; r.known = !daw || DAWS.some(([n]) => n === daw); $('us-activity').click(); $('user-settings').close(); return r`);
          check(
            "status: main gives the idle time; Show the DAW you're in asks main for the open DAW (only a DAWS name)",
            typeof dawSt.idle === 'number' && dawSt.idle >= 0 && dawSt.on === 'true' && dawSt.known,
            JSON.stringify(dawSt)
          );
          if (process.platform === 'darwin') {
            // #628: Show Dock icon turned off says when macOS's recent apps can still show it (read here as main reads it)
            const recents = await require('../desktop/dock-recents.ts').readShowRecents();
            const dock = await A(`$('us-dock').click(); await until(() => $('us-dock').getAttribute('aria-pressed') === 'false', 3000);
        const r = { shown: !$('us-dock-open').hidden, text: $('us-dock-note').textContent }; $('us-dock-open').click(); await wait(300);
        r.opened = (await window.pingFloyd.alertTest()).dockSettings ?? 0; $('us-dock').click();
        await until(() => $('us-dock').getAttribute('aria-pressed') === 'true', 3000); r.back = $('us-dock-open').hidden && !$('us-dock-note').firstElementChild.textContent; return r`);
            check(
              "Show Dock icon off: a note when macOS's recent apps are on (none when off), its link opens Desktop & Dock, gone when back on",
              dock.shown === (recents !== 'off') && (!dock.shown || /Open Dock settings$/.test(dock.text)) && dock.opened === 1 && dock.back,
              JSON.stringify({ recents, ...dock })
            );
          }

          // Room settings: alice hosts, so she's the admin. Add and delete a text channel, make bob admin from the members list.
          const set = await A(`const r = { gear: !$('settings-btn').hidden };
        $('settings-btn').click(); r.open = $('settings-dialog').open;
        $('set-channel-name').value = 'Jam Night'; $('set-channel-form').requestSubmit(); await wait(500);
        r.added = state.channels.includes('jam-night') && !!document.querySelector('[aria-label="Delete #jam-night"]');
        document.querySelector('[aria-label="Delete #jam-night"]').click(); r.asked = $('confirm-dialog').open && /messages/.test($('confirm-text').textContent);
        $('confirm-yes').click();
        await until(() => !state.channels.includes('jam-night'), 3000);
        r.deleted = !state.channels.includes('jam-night') && !document.querySelector('[aria-label="Delete #jam-night"]'); r.ch = state.channels.join(); r.btn = !!document.querySelector('[aria-label="Delete #jam-night"]'); r.cd = $('confirm-dialog').open; r.st1 = $('settings-status').textContent; r.rv = $('confirm-dialog').returnValue;
        r.self = [...document.querySelectorAll('#set-members button')].filter((b) => /alice/.test(b.getAttribute('aria-label'))).map((b) => b.getAttribute('aria-label')).join();
        document.querySelector('[aria-label="Remove admin from bob"]')?.click(); await wait(500); // both copies connect from this computer, and the host makes local sockets admin
        document.querySelector('[aria-label="Make bob admin"]').click(); await wait(500);
        r.op = state.members.find((m) => m.name === 'bob').admin && !document.querySelector('[aria-label="Kick bob"]');
        r.status = $('settings-status').textContent; return r`);
          check(
            'room settings: add and delete a text channel (asks first), make someone admin, status line',
            set.gear && set.open && set.added && set.asked && set.deleted && set.self === 'Remove admin from alice' && set.op && /bob is now an admin/.test(set.status),
            JSON.stringify(set)
          );
          const bobSet = await B(`return { gear: !$('settings-btn').hidden, cmds: !$('cmd-btn').hidden }`);
          await A(`document.querySelector('[aria-label="Remove admin from bob"]').click(); await wait(500); $('settings-dialog').close();`);
          const bobAfter = await B(`return { gear: !$('settings-btn').hidden, cmds: !$('cmd-btn').hidden }`);
          check('a new admin gets the gear and the / button; removed, they go', bobSet.gear && bobSet.cmds && !bobAfter.gear && !bobAfter.cmds, JSON.stringify([bobSet, bobAfter]));
          const cmds = await A(`$('cmd-btn').click(); const items = [...$('suggest').children].map((li) => li.textContent);
        $('suggest').children[0].dispatchEvent(new MouseEvent('mousedown', { bubbles: true })); const filled = $('chat-input').value;
        $('chat-input').value = ''; $('suggest').hidden = true; return { items, filled }`);
          check(
            'the / button lists your commands with their help; picking one fills the message box',
            cmds.items.length >= 8 && cmds.items.some((t) => t.startsWith('/newchannel <name>Add a text channel')) && cmds.filled === '/kick ',
            JSON.stringify(cmds)
          );

          // Sign in with Discord: main opens only Discord's authorize page in the browser (a test copy notes it instead)
          const dcUrl = 'https://discord.com/oauth2/authorize?client_id=1&response_type=code&state=x';
          const dcIpc =
            await A(`for (const u of ['https://evil.example/oauth2/authorize?x', 'https://discord.com.evil.example/oauth2/authorize?x', 'file:///etc/passwd', 42]) window.pingFloyd.openDiscord(u);
        await wait(300); const before = (await window.pingFloyd.alertTest()).discord ?? null;
        window.pingFloyd.openDiscord('${dcUrl}'); await wait(300); return { before, after: (await window.pingFloyd.alertTest()).discord }`);
          check('Discord sign-in: main takes only https://discord.com/oauth2/authorize?…', dcIpc.before === null && dcIpc.after === dcUrl, JSON.stringify(dcIpc));
          // #529: no 127.0.0.1 listener any more (Chrome flagged the redirect to it): the wait asks for the code the browser shows
          const dcCode = await A(
            `return { ipc: ['discordPort', 'discordProof'].filter((k) => k in window.pingFloyd), form: getComputedStyle($('acct-wait-form')).display, input: $('acct-wait-code').inputMode }`
          );
          check(
            'Discord sign-in: no 127.0.0.1 listener; the wait asks for the code from the browser',
            !dcCode.ipc.length && dcCode.form === 'grid' && dcCode.input === 'numeric',
            JSON.stringify(dcCode)
          );
          // the right-click menu (main's textMenu): a test copy keeps what it would show instead of opening it (CDP can't click it)
          // macOS: Electron asks the OS's spell checker (NSSpellChecker). Where it flags nothing itself (no dictionary loaded:
          // the CI runner's menu never had a fix), there is none to offer. Linux: Hunspell's dictionary may not have downloaded.
          const osFlags =
            process.platform !== 'darwin' ||
            (() => {
              try {
                return (
                  require('child_process')
                    .execFileSync('osascript', ['-l', 'JavaScript', '-e', "ObjC.import('AppKit'); String($.NSSpellChecker.sharedSpellChecker.checkSpellingOfStringStartingAt('wrld', 0).length)"], {
                      encoding: 'utf8',
                      timeout: 10000
                    })
                    .trim() !== '0'
                );
              } catch {
                return false;
              }
            })();
          const noFix = process.platform === 'linux' || !osFlags;
          const { x, y } = await A(`$('chat-input').value = ''; $('chat-input').focus(); const r = $('chat-input').getBoundingClientRect(); return { x: r.x + 10, y: r.y + r.height / 2 }`);
          await A.cdp('Input.insertText', { text: 'wrld ' });
          await sleep(1500); // spellcheck runs on typed text. Not "helo": mac's multilingual checker accepts it
          // polled: macOS CI's VM answered later than 300 ms
          let menu = [];
          for (let k = 0; k < 10 && !menu.includes('Add to dictionary') && !(noFix && menu.length); k++) {
            for (const type of ['mousePressed', 'mouseReleased']) await A.cdp('Input.dispatchMouseEvent', { type, x, y, button: 'right', clickCount: 1 });
            await sleep(500);
            menu = (await A(`return window.pingFloyd.alertTest()`)).menu ?? [];
          }
          await A(`$('chat-input').value = ''`);
          check(
            'right-click in the message box: Cut, Copy, Paste, Select all, and spelling fixes (Linux: if a dictionary loaded; macOS: if its own checker flags the word)',
            ['cut', 'copy', 'paste', 'selectAll'].every((r) => menu.includes(r)) && (menu.includes('Add to dictionary') || noFix),
            JSON.stringify({ menu, osFlags })
          );

          // chat extras through host.ts: typing, formatting, an @mention counted unread while bob looks at the call, search
          await A(`$('chat-input').value = 'hey'; $('chat-input').dispatchEvent(new Event('input'));`);
          await sleep(400);
          const typed = await B(`setView('call'); return $('typing').textContent`);
          await A("$('chat-input').value = '**hey** @Bob see https://example.com/x or http://example.org/y. `code`'; $('chat-form').requestSubmit();");
          await sleep(400);
          const fmt = await B(`const li = [...$('messages').children].at(-1); const p = li.querySelector('p');
        return { bold: p.querySelector('b')?.textContent, link: p.querySelector('a')?.target, links: [...p.querySelectorAll('a')].map((a) => a.href).join(), code: p.querySelector('code')?.textContent, chip: p.querySelector('.mention.me')?.textContent,
          mentioned: li.classList.contains('mentioned'), badge: document.querySelector('#channels .unread .badge')?.textContent, title: document.title, typing: $('typing').textContent }`);
          const read = await B(
            `document.querySelector('#channels .channel').click(); return { title: document.title, unread: !!document.querySelector('#channels .unread'), vis: document.visibilityState }`
          );
          check(
            'typing shown; bold, link (new window), code, @mention chip; unread badge and title until the channel is opened',
            typed === 'alice is typing…' &&
              fmt.bold === 'hey' &&
              fmt.link === '_blank' &&
              fmt.links === 'https://example.com/x,http://example.org/y' &&
              fmt.code === 'code' &&
              fmt.chip === '@Bob' &&
              fmt.mentioned &&
              fmt.badge === '1' &&
              fmt.title === '(1) Your hosted room · Ping Floyd' &&
              !fmt.typing &&
              read.title === 'Your hosted room · Ping Floyd' &&
              !read.unread,
            JSON.stringify({ typed, fmt, read })
          );
          await B(`$('search-btn').click(); $('search-input').value = 'HEY'; $('search-input').dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter' }))`);
          await sleep(400);
          const found = await B(`const hits = [...$('search-results').children]; const r = { open: $('search-dialog').open, hits: hits.length, first: hits[0]?.querySelector('p').textContent };
        hits[0]?.querySelector('.search-go').click(); r.closed = !$('search-dialog').open; r.flash = !!$('messages').querySelector('.flash'); return r`);
          check('search finds the message; a result opens it highlighted', found.open && found.hits === 1 && found.first?.startsWith('hey @Bob') && found.closed && found.flash, JSON.stringify(found));

          // Notifications: bob's window "in the background" (hasFocus false) on the call view; Notification is a recorder, so no
          // real toast. A mention badges, flashes and notifies; the channel set to Nothing doesn't; Do Not Disturb keeps only the badge.
          await B(`window.toasts = []; window.Notification = class { constructor(t) { toasts.push(t); } static permission = 'granted'; };
        document.hasFocus = () => false; setView('call');`);
          const alertStep = async (text, setup) => {
            const before = await B(`${setup ?? ''}; return window.pingFloyd.alertTest()`);
            await A(`$('chat-input').value = ${JSON.stringify(text)}; $('chat-form').requestSubmit();`);
            await sleep(500);
            return B(
              `const t = await window.pingFloyd.alertTest(); return { count: t.count, flashed: t.flashes - ${before.flashes}, toasts: toasts.splice(0).length, unread: !!document.querySelector('#channels .unread') }`
            );
          };
          const mention = await alertStep('@bob ping');
          const nothing = await alertStep('@bob again', `levels.general = 'none'; paintUnread()`);
          const dnd = await alertStep('@bob third', `levels.general = 'mentions'; $('dnd-btn').click()`);
          const cleared = await B(`$('dnd-btn').click(); document.hasFocus = () => true; setView('chat'); document.querySelector('#channels .channel').click(); await wait(300);
        return { count: (await window.pingFloyd.alertTest()).count, dnd: localStorage.dnd ?? null, bell: $('notify-btn').getAttribute('aria-label') }`);
          check(
            'notifications: a mention in the background badges (1), flashes and notifies; Nothing: no badge, flash or toast; Do Not Disturb: the badge (3) only; reading clears it',
            mention.count === 1 &&
              mention.flashed === 1 &&
              mention.toasts === 1 &&
              nothing.count === 0 &&
              nothing.flashed === 0 &&
              nothing.toasts === 0 &&
              nothing.unread &&
              dnd.count === 3 &&
              dnd.flashed === 0 &&
              dnd.toasts === 0 &&
              cleared.count === 0 &&
              cleared.dnd === null &&
              /#general: Only @mentions/.test(cleared.bell),
            JSON.stringify({ mention, nothing, dnd, cleared })
          );

          const dpr = await A(`return devicePixelRatio`);
          await A(`$('zoom').value = '1.25'; $('zoom').dispatchEvent(new Event('change'));`);
          const zoomed =
            ((await until(async () => {
              const z = await A(`return devicePixelRatio`);
              return z !== dpr && z;
            }, 3000)) || dpr) / dpr;
          check('zoom scales the UI', Math.abs(zoomed - 1.25) < 0.01, `x${zoomed.toFixed(2)}`);
          // the footer at 150%: one line (picture, name and status, buttons) where the name still gets the room (it was squeezed to "Mr A…");
          // the version and Zoom live in User settings (the gear)
          await A(`setZoom(1.5)`);
          await sleep(300);
          // a window under 1050 px (macOS CI's 1024 × 768 screen) is the phone layout at 150%: your row is on the People tab there
          const meRow = await A(`const phone = phoneLayout.matches; if (phone) showTab('people');
        const n = $('me-name').getBoundingClientRect(), g = $('me-settings').getBoundingClientRect(); if (phone) showTab('chat');
        return { line: Math.abs(n.top + n.height / 2 - (g.top + g.height / 2)) < 12, name: Math.round(n.width), zoom: !!$('zoom').closest('#user-settings'), version: !!document.querySelector('#user-settings .version')?.textContent, ...(phone && { phone: innerWidth }) }`);
          check(
            'the footer at 150%: your name and the gear on one line, the name still readable; Zoom and the version in User settings',
            meRow.line && meRow.name >= 80 && meRow.zoom && meRow.version,
            JSON.stringify(meRow)
          );
          await A(`setZoom(1)`);

          // A remote page in the app window would get window.pingFloyd: navigation and popups must be refused (issue #5).
          await A(`setTimeout(() => { location.href = 'https://example.com/'; }, 0); window.open('http://example.com/?popup');`); // (an https popup would open in the browser: that's how chat links open)
          await sleep(1500);
          const where = await A(`return location.protocol`);
          const pages = (await (await fetch(`http://127.0.0.1:${PA}/json`)).json()).filter((t) => t.type === 'page').length;
          check("app window can't leave the app or open popups", where === 'file:' && pages === 1, `${where} ${pages} page(s)`);
          await popoutChecks(A, PA);

          const { version } = require('../package.json');
          const shown = await A(`return [...document.querySelectorAll('.version')].map((e) => e.textContent)`);
          check('version shown on the connect card and in the footer', shown.length === 2 && shown.every((v) => v === `v${version}`), shown.join());
          const [ready, joined, hidden] = await A(`renderUpdate({ current: '${version}', state: 'ready', next: '9.9.9' });
        const t = [...document.querySelectorAll('.update')].map((e) => e.textContent);
        let submitted = false; $('connect-form').addEventListener('submit', (e) => { submitted = true; e.preventDefault(); e.stopImmediatePropagation(); }, { capture: true, once: true });
        document.querySelector('.card .update button').click(); // the card is a form: the button must not submit it (join)
        renderUpdate({ current: '${version}' }); return [t, !submitted, [...document.querySelectorAll('.update')].every((e) => e.hidden)];`);
          check('a downloaded update shows restart buttons, gone when none', ready.every((t) => t === 'Restart to update to 9.9.9') && joined && hidden, ready.join());
          // What's new (app.js noteVersion): an unpackaged run is a dev build, so no pill and nothing stored; the notes load from the app's own files (file:)
          const wn = await A(`return { pill: !$('whats-new-pill').hidden, last: localStorage.lastVersion ?? null, notes: (await (await fetch('whats-new.json')).json()).length }`);
          check("what's new: no pill in a dev build; the notes load from the app's files", !wn.pill && wn.last === null && wn.notes > 0, JSON.stringify(wn));

          // Windows lists one mic as default, communications and its own name (same groupId): "Add input" must skip all three
          const picked = await A(`$('mixer').showModal(); await fillDevices();
        state.devices = [['default', 'hw1'], ['communications', 'hw1'], ['mic-a', 'hw1'], ['mic-b', 'hw2']]
          .map(([deviceId, groupId]) => ({ kind: 'audioinput', deviceId, groupId, label: deviceId }));
        renderMixer(); document.querySelector('.strip.add').click(); $('add-dialog').querySelector('[autofocus]').click();
        const id = rtc.inputs[1]?.id; rtc.inputs.splice(1); saveInputs(); $('mixer').close(); return id;`);
          check('add input skips a mic already in the mix', picked === 'mic-b', picked);
          // Add input's presets: the guess from the next unused device is focused (Enter or one click adds it); each sets the input's
          // usual fields. A virtual cable guesses DAW / Music (stereo, no voice processing, music mode), a mic Voice; no cable: DAW
          // opens the help with the download links instead of adding a strip. An interface guesses Instrument (only with pf-host). Ends in voice mode with the mixer re-rendered: the later $('stereo').click() toggles that box.
          const presets =
            await A(`$('mixer').showModal(); await fillDevices(); await swapMic(() => rtc.hold('mixer')); const was = { devices: state.devices, ok: rtc.nativeOk, inputs: rtc.inputs, native: nativeState.devices };
        const realOpen = rtc.openInput; rtc.openInput = (i) => realOpen.call(rtc, { ...i, id: '' }); // the devices here are made up: each strip opens the default mic
        const mic = (deviceId, label) => ({ kind: 'audioinput', deviceId, groupId: deviceId, label }), d = $('add-dialog');
        const open = () => { $('strips').querySelector('[aria-label="Add input to the mix"]').click();
          return { open: d.open, keys: [...d.querySelectorAll('[data-preset]')].map((b) => b.dataset.preset).join(), guess: d.querySelector('[autofocus]')?.dataset.preset, focused: d.ownerDocument.activeElement?.dataset.preset,
            uses: Object.fromEntries([...d.querySelectorAll('[data-preset]')].map((b) => [b.dataset.preset, b.querySelector('small').textContent])), about: d.querySelector('[data-preset="daw"] span')?.textContent }; };
        const add = (key) => { const r = open(); d.querySelector(key ? \`[data-preset="\${key}"]\` : '[autofocus]').click(); r.closed = !d.open;
          const x = rtc.inputs.at(-1); r.input = { id: x.id, type: x.type, channel: x.channel, ns: x.ns, nsMusic: x.nsMusic, gate: x.gate, name: x.name, color: x.color, music: x.music }; return r; };
        rtc.nativeOk = false; rtc.inputs = [{ id: '', gain: 1, muted: false }];
        state.devices = [mic('cable', 'CABLE Output (VB-Audio Virtual Cable)'), mic('realtek', 'Microphone (Realtek(R) Audio)')]; renderMixer();
        const r = { daw: add() }; await rtc.rebuilding; r.stereo = rtc.stereo; r.saved = JSON.parse(localStorage.inputs).at(-1).music;
        // the DAW help opens on the new strip: its signal check waits for sound, then a tone into the strip turns it ✓
        r.check = { open: await until(() => $('daw-help').open, 3000, 50), shown: !$('daw-check').hidden, text: $('daw-check-text').textContent, links: !$('daw-get').hidden, hear: $('daw-hear').textContent, listen: rtc.inputs.at(-1).listen };
        const tone = new OscillatorNode(rtc.actx, { frequency: 440 }); tone.connect(rtc.part(rtc.inputs.at(-1)).gain); tone.start();
        r.check.ok = await until(() => /^✓ Got it: your DAW is coming through/.test($('daw-check-text').textContent), 3000, 50); r.check.meter = $('daw-meter').value; tone.stop(); tone.disconnect(); $('daw-help').close();
        r.voice = add(); r.vocal = add('vocal'); await rtc.rebuilding;
        open(); d.querySelector('[aria-label="How to send your DAW here"]').click(); r.help = { open: $('daw-help').open, links: !$('daw-get').hidden }; $('daw-help').close(); d.close();
        rtc.inputs = [{ id: '', gain: 1, muted: false }]; state.devices = [mic('realtek', 'Microphone (Realtek(R) Audio)')]; renderMixer();
        const none = open(); d.querySelector('[data-preset="daw"]').click(); r.none = { ...none, added: rtc.inputs.length, help: $('daw-help').open, links: !$('daw-get').hidden, still: d.open }; $('daw-help').close(); d.close();
        // a Focusrite's loopback (no cable): guessed as DAW, never a mic's source; Hear off (the interface plays it), and turned on the strip warns
        rtc.inputs = [{ id: '', gain: 1, muted: false }]; state.devices = [mic('loop', 'Loopback 1 + 2 (Focusrite USB Audio)'), mic('analogue', 'Analogue 1 + 2 (Focusrite USB Audio)')]; renderMixer();
        r.loop = add(); await rtc.rebuilding; r.loop.help = await until(() => $('daw-help').open, 3000, 50); r.loop.hear = $('daw-hear').textContent; r.loop.listen = rtc.inputs.at(-1).listen; $('daw-help').close();
        rtc.setListen(1, true); renderMixer(); r.loop.twice = $('strips').querySelector('section[aria-label="Input 2"] .strip-alert')?.textContent; rtc.setListen(1, false); rtc.inputs = [{ id: '', gain: 1, muted: false }];
        rtc.nativeOk = true; nativeState.devices = [{ type: 'null', name: 'Null' }]; state.devices = [mic('focusrite', 'Analogue 1 + 2 (Focusrite USB Audio)')]; renderMixer();
        r.iface = open(); d.close(); // Cancel: nothing added
        r.cancelled = rtc.inputs.length;
        rtc.openInput = realOpen; rtc.nativeOk = was.ok; nativeState.devices = was.native; state.devices = was.devices; rtc.inputs = was.inputs; saveInputs(); await rtc.restartMic(); r.after = rtc.stereo; renderMixer(); r.box = $('stereo').checked; $('mixer').close(); return r`);
          check(
            'add input: a DAW strip opens its help with a signal check ("Press play…", ✓ once a tone plays) and Hear on for a cable; an interface\'s loopback guesses DAW, never a mic\'s source, Hear off and a warning when turned on',
            presets.check.open &&
              presets.check.shown &&
              presets.check.text === 'Press play in your DAW…' &&
              !presets.check.links &&
              presets.check.listen === true &&
              /^Hear is on: you hear your DAW through Ping Floyd/.test(presets.check.hear) &&
              presets.check.ok &&
              presets.check.meter > -50 &&
              presets.loop.guess === 'daw' &&
              presets.loop.input.id === 'loop' &&
              /^Your interface's loopback: no virtual cable needed/.test(presets.loop.about) &&
              presets.loop.uses.vocal === 'Uses Analogue 1 + 2 (Focusrite USB Audio)' &&
              presets.loop.uses.voice === 'Uses Analogue 1 + 2 (Focusrite USB Audio)' &&
              presets.loop.help &&
              presets.loop.listen === false &&
              /^Hear is off: your interface already plays your DAW/.test(presets.loop.hear) &&
              presets.loop.twice === 'Heard twice? Turn Hear off',
            JSON.stringify({ check: presets.check, loop: presets.loop })
          );
          check(
            'add input presets: a virtual cable guesses DAW / Music (stereo, no processing, music mode on and saved), a mic Voice (Standard), Vocal no suppression; the DAW help, with download links only when no cable is found; an interface guesses Instrument',
            presets.daw.open &&
              presets.daw.closed &&
              presets.daw.guess === 'daw' &&
              presets.daw.focused === 'daw' &&
              presets.daw.keys === 'voice,vocal,daw' &&
              JSON.stringify(presets.daw.input) === JSON.stringify({ id: 'cable', channel: null, ns: 'off', nsMusic: 'off', gate: false, name: 'DAW', color: 'purple', music: true }) &&
              presets.stereo &&
              presets.saved === true &&
              presets.voice.guess === 'voice' &&
              presets.voice.input.id === 'realtek' &&
              presets.voice.input.ns === 'standard' &&
              !presets.voice.input.type &&
              presets.vocal.input.ns === 'off' &&
              presets.vocal.input.nsMusic === 'off' &&
              presets.vocal.input.gate === false &&
              !presets.vocal.input.type &&
              presets.help.open &&
              !presets.help.links &&
              presets.none.guess === 'voice' &&
              presets.none.added === 1 &&
              presets.none.help &&
              presets.none.links &&
              presets.none.still &&
              presets.iface.guess === 'instrument' &&
              presets.iface.keys === 'voice,instrument,vocal,daw' &&
              presets.cancelled === 1 &&
              !presets.after &&
              !presets.box,
            JSON.stringify(presets)
          );
          const lone = await A(`const keep = rtc.inputs; rtc.inputs = [{ id: '', gain: 1, muted: false }, { id: '', app: 'Nope', gain: 0.5, muted: true }];
        changeInputs(() => rtc.inputs.splice(0, 1)); const r = { ...rtc.inputs[0] }; rtc.inputs = keep; saveInputs(); return r`);
          check('a lone app strip keeps its fader and Mute when the other strip goes', lone.app === 'Nope' && lone.muted && lone.gain === 0.5, JSON.stringify(lone));
        }
      },
      {
        name: 'voice',
        cost: 14,
        need: '',
        run: async () => {
          // not awaited (both at once: the case that used to hang), so a missing button is a FAIL with the page's state, not a crash
          // that ends the run (macOS CI once found no #voice-channel here)
          // Chromium's WebRTC start-up, paid once per page by its first RTCPeerConnection, before the clock: on Linux CI that
          // constructor alone has blocked the page 3-8 s (traced: syncPeers at 80 ms, the peer made at 7 s, connected 60 ms on)
          const warm = [];
          for (const X of [A, B]) warm.push(await X(`const t = performance.now(); new RTCPeerConnection().close(); return Math.round(performance.now() - t)`));
          const VOICE = `if (!$('voice-channel')) return JSON.stringify({ ready: document.readyState, joined: state.joined, vcs: state.voiceChannels, reconnecting: state.reconnecting, err: $('connect-error')?.textContent }); $('voice-channel').click();`;
          for (const [X, who] of [
            [A, 'alice'],
            [B, 'bob']
          ])
            X(VOICE).then(
              (d) => d && check(`${who} finds the voice channel to join`, false, d),
              (e) => check(`${who} joins voice`, false, e.message)
            );
          const t0 = Date.now();
          await connected(A);
          const ms = Date.now() - t0;
          check('voice connects fast', ms < 5000, `${ms} ms; first RTCPeerConnection ${warm.join(', ')} ms`); // the hang this guards against waits out the 10 s watchdog; ~0.3 s on CI once warm

          await A(`$('stereo').click();`);
          await sleep(1000);
          await A(TONE);
          await sleep(2500);
          const audio = (await B(INBOUND('audio'))).find((a) => !a.guitar);
          check('voice audio arrives', audio?.energy > 0.5, `energy ${audio?.energy?.toFixed(2)}`);
          // Noise processing on A's mic, through the mixer's controls. A speech-like signal (140 Hz sawtooth, 4 Hz syllables)
          // stands in for the nearly silent fake mic; RNNoise lets it through. Stereo is on here, so Strong is picked explicitly.
          const gained = gainedOn(B);
          const noisePick = (value) => `const pick = $('strips').querySelector('[aria-label="Input 1 noise suppression"]');
        pick.value = '${value}'; pick.dispatchEvent(new Event('change')); await rtc.rebuilding; await wait(100);`;
          const sentIsMic = `[...rtc.peers.values()][0].micSender.track === rtc.mic.getAudioTracks()[0]`;
          const strong = await A(`window.realOpen = rtc.openInput; const c = new AudioContext(); const o = new OscillatorNode(c, { type: 'sawtooth', frequency: 140 });
        const am = new GainNode(c, { gain: 0 }); const lfo = new OscillatorNode(c, { frequency: 4 }); lfo.connect(am.gain); const d = c.createMediaStreamDestination();
        o.connect(am).connect(new GainNode(c, { gain: 0.5 })).connect(d); o.start(); lfo.start(); window.speech = d.stream;
        rtc.openInput = async () => new MediaStream([speech.getAudioTracks()[0].clone()]);
        $('mixer').showModal(); await fillDevices(); ${REOPEN} ${noisePick('strong')}
        return { error: rtc.noiseError, rnnoise: rtc.mixParts[0]?.rnnoise instanceof AudioWorkletNode, sent: ${sentIsMic} }`);
          const strongEnergy = await gained();
          check(
            'Strong noise suppression: the mic goes through RNNoise and audio still arrives',
            !strong.error && strong.rnnoise && strong.sent && strongEnergy > 0.005,
            `${JSON.stringify(strong)} energy +${strongEnergy.toFixed(4)}`
          );
          const gated = await A(`$('strips').querySelector('[aria-label="Input 1 noise gate"]').click(); await rtc.rebuilding; await wait(100);
        const slider = $('strips').querySelector('[aria-label="Input 1 gate threshold"]'); slider.value = 0; slider.dispatchEvent(new Event('input'));
        return { gate: rtc.mixParts[0]?.gate?.parameters.get('threshold').value, sent: ${sentIsMic} }`);
          await sleep(1500); // the gate's HOLD (250 ms) and RELEASE (80 ms) plus B's jitter buffer: 500 ms let a loaded Mac runner count the tail (+0.03)
          const gatedEnergy = await gained(); // speech is ~0.5; the receiver's packet-loss filler alone reads ~0.001-0.004
          check('noise gate with the threshold at the top: silence arrives', gated.gate === 0 && gated.sent && gatedEnergy < 0.01, `${JSON.stringify(gated)} energy +${gatedEnergy.toFixed(5)}`);
          const direct = await A(`rtc.openInput = realOpen; ${REOPEN} $('strips').querySelector('[aria-label="Input 1 noise gate"]').click(); await rtc.rebuilding; ${noisePick('off')}
        const t = rtc.mic.getAudioTracks()[0]; $('mixer').close();
        return { sent: ${sentIsMic}, label: t.label, webAudio: !!rtc.mixParts[0].meter, ns: t.getSettings().noiseSuppression, saved: JSON.parse(localStorage.inputs)[0] }`);
          check(
            'both off: the mic track itself is sent (direct, no Web Audio)',
            direct.sent && direct.label !== 'MediaStreamAudioDestinationNode' && !direct.webAudio && direct.ns === false && direct.saved.nsMusic === 'off' && direct.saved.gate === false,
            JSON.stringify(direct)
          );

          await voiceChecks(A); // ends back on a lone voice input
          await keyChecks(A); // leaves Mute, Deafen, the view and the hotkeys (none) as they were
        }
      },
      {
        name: 'native',
        cost: 86,
        need: 'AB',
        run: async () => {
          await nativeChecks(A, B, procs[0].pid, procs[0].dir); // ends back on a lone voice input
          await connected(A);
          await togetherChecks(A, B);
          await clipChecks(A, B);
        }
      },
      {
        name: 'overlay',
        cost: 8,
        need: 'AB',
        run: async () => {
          await connected(A);
          await overlayChecks(A, PA);
        }
      },
      {
        name: 'call',
        cost: 25,
        need: 'AB',
        run: async () => {
          // your own mix: B turns A down and mutes A, only on B's side; Deafen still wins; saved by name
          const mix = await B(`const row = [...$('voice-members').children].find((li) => li.querySelector('.avatar + span').textContent === 'alice');
        const own = [...$('voice-members').children].find((li) => li.querySelector('.avatar + span').textContent === 'bob');
        const el = [...state.media.values()].find((m) => nameOf(m.peerId) === 'alice' && m.el).el;
        const slider = () => $('ears-chans').querySelector('[aria-label="alice\\'s voice volume"]');
        const r = { ownHidden: !own.classList.contains('tappable'), sliders: $('voice-members').querySelectorAll('input').length };
        r.ownHidden &&= !own.querySelector('.row-btn'); /* its LIVE pill is a button, hidden */ row.querySelector('button').click(); r.shown = $('ears-pop').open && $('ears-name').textContent === 'alice' && $('ears-pop').classList.contains('anchored');
        slider().value = -6; slider().dispatchEvent(new Event('input')); // −6 dB: half
        renderVoice(); r.sameSlider = $('voice-members').contains(row) && $('ears-pop').open;
        r.half = el.volume; r.saved = JSON.parse(localStorage.people).alice;
        $('ears-pop').close(); openPerson(el.peerId ?? [...state.media.values()].find((m) => m.el === el).peerId);
        const mute = () => ($('person-more').click(), [...document.querySelectorAll('.jam-menu[role="menu"]:popover-open button')].find((b) => b.textContent === 'Mute for me').click());
        mute(); r.muted = el.muted && !row.querySelector('.muted-badge').hidden; mute(); r.unmuted = !el.muted && el.volume === r.half;
        $('person-dialog').close();
        $('deafen-btn').click(); r.deaf = el.muted; $('deafen-btn').click(); r.back = !el.muted && el.volume === r.half;
        row.click(); slider().value = 0; slider().dispatchEvent(new Event('input')); r.full = el.volume; $('ears-pop').close(); return r`);
          check(
            'per-person volume and mute, only for you, saved; Deafen still wins',
            mix.shown &&
              mix.ownHidden &&
              !mix.sliders &&
              mix.sameSlider &&
              Math.abs(mix.half - 0.5) < 0.01 &&
              mix.saved?.volume === mix.half &&
              mix.muted &&
              mix.unmuted &&
              mix.deaf &&
              mix.back &&
              mix.full === 1,
            JSON.stringify(mix)
          );
          const fmtp = await A(
            `let f = ''; for (const p of rtc.peers.values()) (await p.pc.getStats()).forEach((r) => { if (r.type === 'codec' && r.sdpFmtpLine?.includes('stereo=1')) f = r.sdpFmtpLine; }); return f;`
          );
          check('stereo Opus at 510 kbps', /stereo=1/.test(fmtp) && /maxaveragebitrate=510000/.test(fmtp), fmtp);
          await A(LR_TONE);
          let lr; // listened for until both sides carry their tone: on a loaded Mac A's new tone took longer than one fixed 2.5 s wait (#333)
          await until(async () => lrOk((lr = await B(LR_HEARD('alice')))), 15000);
          // B heard pure silence once on a CI Mac (0 / 0 Hz): what A sends, to tell an inactive sender from a silent receiver
          const lrSent = lrOk(lr)
            ? ''
            : ` ${JSON.stringify(
                await A(`const r = { muted: state.muted, peers: [] }; for (const p of rtc.peers.values()) { let bytes = 0;
        (await p.pc.getStats()).forEach((x) => { if (x.type === 'outbound-rtp' && x.kind === 'audio') bytes += x.bytesSent; });
        r.peers.push({ state: p.pc.connectionState, enabled: p.micSender.track?.enabled, live: p.micSender.track?.readyState, active: p.micSender.getParameters().encodings?.[0]?.active, bytes }); } return r`)
              )}`;
          check('stereo arrives as stereo: B hears 1 kHz left and 2 kHz right', lrOk(lr), `${lr?.join(' / ')} Hz${lrSent}`);
          await A(TONE);
          check('latency readout shown', await until(async () => /\d+ ms/.test(await B(`return $('voice-members').textContent`)), 8000));
          await until(() => B(`return [...state.latencyLog.values()][0]?.length >= 2`), 8000); // the graph needs two samples (one per 2 s)
          const graph = await B(`openPerson([...state.latencyLog.keys()][0]); const svg = $('person-graph').querySelector('svg'), r = svg.getBoundingClientRect();
        const g = { shown: !$('person-graph').hidden, points: $('person-line').getAttribute('points').split(' ').length, summary: $('person-graph-text').textContent };
        svg.dispatchEvent(new PointerEvent('pointermove', { clientX: r.right - 1, clientY: r.top + 10 })); g.hover = $('person-graph-text').textContent;
        svg.dispatchEvent(new PointerEvent('pointerleave')); g.back = $('person-graph-text').textContent === g.summary;
        const real = state.latencyLog.get(personId), fake = (...ms) => { state.latencyLog.set(personId, ms.map((v) => ({ t: Date.now(), ms: v }))); showPerson(); };
        fake(80); g.tip = !$('person-tip').hidden; fake(40, 40, 56); g.noTip = $('person-tip').hidden; state.latencyLog.set(personId, real);
        $('person-dialog').close(); return g`);
          check(
            'latency graph in the person dialog, value under the pointer; the jam tip past 50 ms',
            graph.shown && graph.points >= 2 && /^Last 2 min: low \d+/.test(graph.summary) && /^\d+ ms, \d+ s ago$/.test(graph.hover) && graph.back && graph.tip && graph.noTip,
            JSON.stringify(graph)
          );

          // Listen / Solo route the strip to your own output. A tone into the strip, since the fake mic only beeps now and then.
          const heard = `const a = new AnalyserNode(rtc.actx, { fftSize: 2048 }); rtc.monitor.connect(a); const b = new Float32Array(2048); let peak = 0;
        for (let i = 0; i < 6; i++) { await wait(50); a.getFloatTimeDomainData(b); for (const v of b) peak = Math.max(peak, Math.abs(v)); }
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
            check(
              'a share comes as a Watch card; Watch shows it',
              await until(() => B(`const b = document.querySelector('#stage .tile.unwatched [aria-label="Watch stream"]'); b?.click(); return !!b`), 10000)
            );
            const [video] =
              (await until(async () => {
                const v = await B(INBOUND('video'));
                return v[0]?.w >= 640 && v[0]?.fps > 5 && v;
              }, 10000)) || (await B(INBOUND('video')));
            check('screen share arrives', video?.w >= 640 && video?.fps > 5, `${video?.w}x${video?.h} @ ${video?.fps} fps`);
            // pop out: the tile in its own window (own document, no window.pingFloyd), still playing; its × puts it back
            const pop = await B(`const t = document.querySelector('#stage .tile'); t.querySelector('[aria-label="Pop out"]').click();
          const w = shareWin, d = w?.document, v = t.querySelector('video'), f0 = v.getVideoPlaybackQuality().totalVideoFrames;
          await until(() => v.getVideoPlaybackQuality().totalVideoFrames - f0 > 5, 10000); // still playing: a CI runner's capture runs at 6–19 fps and stalls, so wait for the frames, not a fixed 1.5 s
          const r = { own: !!d && d !== document && t.ownerDocument === d && d.body.classList.contains('share-window'), title: d?.title, preload: typeof w?.pingFloyd,
            frames: v.getVideoPlaybackQuality().totalVideoFrames - f0, stage: $('stage').hidden, label: t.querySelector('.share-pop').getAttribute('aria-label') };
          w?.close(); for (let i = 0; i < 30 && shareWin; i++) await wait(100);
          r.back = t.ownerDocument === document && t.parentNode === $('stage') && !$('stage').hidden && !shareWin && !v.paused; return r`);
            check(
              'a share pops out into its own window (own document, no window.pingFloyd, still playing) and its × puts it back',
              pop.own && pop.title === "alice's screen · Ping Floyd" && pop.preload === 'undefined' && pop.frames > 5 && pop.stage && pop.label === 'Put back in the call' && pop.back,
              JSON.stringify(pop)
            );
            if (process.platform !== 'linux') {
              // Linux shares video only
              const shareAudio = (await B(INBOUND('audio'))).filter((a) => a.mid !== '0' && !a.guitar); // mid 0 is the mic; the guitar track (nativeChecks) stays
              const via = await A(`return rtc.share.stopSound ? 'all sound except Ping Floyd' : 'browser loopback'`);
              check(
                'share sound is sent',
                shareAudio.some((a) => a.bytes > 0),
                via
              );
            }
            await A(`rtc.stopShare()`);
            check('share tile removed after stop', await until(async () => (await B(`return document.querySelectorAll('.tile').length`)) === 0, 5000));
          } catch (e) {
            check('screen share', false, e.message);
          }

          // camera: the dialog (preview, device list) through main's camera-access, then B sees it labelled as a camera
          if (process.env.CI && process.platform === 'darwin') console.log("SKIP  camera (nobody answers macOS's camera prompt on a CI runner)");
          else {
            const cam = await A(`const r = { access: await window.pingFloyd.cameraAccess() }; $('camera-btn').click();
          await until(() => !$('camera-start').disabled, 4000);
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
            check(
              'stop camera: back to her initial; the grid stays while in voice, like Discord',
              await until(() => B(`return !$('call-grid').querySelector('.has-video') && !$('call-grid').hidden && !$('call').hidden`))
            );
          }
        }
      },
      {
        name: 'reconnect',
        cost: 11,
        need: 'AB',
        run: async () => {
          // The fallback (an older room server, whose welcome has no resume, or a refused resume): a dropped connection reloads
          // and rejoins under a new id. Mute, Deafen and Listen stay as they were (friends must not suddenly hear you) and the
          // mixer opens again in its own window (the old one closed).
          const deaf0 = await B(`$('mute-btn').click(); $('deafen-btn').click(); rtc.setListen(0, true); $('mixer-open').click();
        await wait(500); window.idOld = state.me; return rtc.monitor.gain.value`);
          await B(`state.resume = null; state.ws.close()`);
          await sleep(2000);
          B = await page(PB);
          let old = null;
          for (let i = 0; i < 80 && !old; i++, await sleep(250)) {
            old = await B(`return state.inVoice && rtc.mixParts.length > 0 && rtc.holds.has('mixer') && [...rtc.peers.values()][0]?.pc.connectionState === 'connected' && {
          reloaded: window.idOld === undefined, mixer: $('mixer').open, popped: $('mixer').ownerDocument !== document, audio: rtc.actx.state, muted: state.muted, deafened: state.deafened,
          sending: rtc.mic.getAudioTracks()[0].enabled, listen: !!rtc.inputs[0].listen, monitor: rtc.monitor.gain.value, muteBtn: $('mute-btn').getAttribute('aria-pressed') }`).catch(() => null);
          }
          if (old) old.pages = (await (await fetch(`http://127.0.0.1:${PB}/json`)).json()).filter((t) => t.type === 'page').length; // the old page's mixer window closed
          if (old)
            old.undeafened = await B(
              `$('mixer').close(); $('deafen-btn').click(); const m = rtc.monitor.gain.value; $('mute-btn').click(); rtc.setListen(0, false); return [m, rtc.mic.getAudioTracks()[0].enabled]`
            );
          check(
            'the reconnect fallback (no resume: reload and rejoin) keeps Mute, Deafen, Listen and the open mixer (in its own window, the old one closed); Deafen silences Listen',
            deaf0 === 0 &&
              old?.reloaded &&
              old.mixer &&
              old.popped &&
              old.pages === 2 &&
              old.audio === 'running' &&
              old.muted &&
              old.deafened &&
              old.sending === false &&
              old.listen &&
              old.monitor === 0 &&
              old.muteBtn === 'true' &&
              old.undeafened.join() === '1,true',
            JSON.stringify({ deaf0, old })
          );

          // A dropped connection comes back in the same page (seamless reconnect): no reload, the same id, the call's same peer
          // connection still connected, Mute, Deafen and Listen as they were (friends must not suddenly hear you) and the mixer's
          // own window simply staying open. Deafen silences Listen too.
          // (the fallback's check just closed the mixer: its close event docks it from the mixer's window a moment later)
          const deaf = await B(`await until(() => !mixWin, 5000);
        $('mute-btn').click(); $('deafen-btn').click(); rtc.setListen(0, true); $('mixer-open').click();
        await until(() => rtc.holds.has('mixer'), 5000); window.pageMark = 1; window.mixWas = mixWin; window.pcWas = [...rtc.peers.values()][0]?.pc; window.idWas = state.me; return [rtc.monitor.gain.value, mixWin ? (mixWin.closed ? 'closed' : 'open') : null]`);
          // A's rosters from here to the Leave (time, id:voice, A's ghosts after it), printed with the Leave check
          await A(
            `window.rlog = []; const h = handle; handle = (msg) => { const r = h(msg); if (msg.t === 'members') rlog.push([Math.round(performance.now()), msg.members.map((m) => m.id + ':' + m.voice).join(' '), [...state.ghosts.keys()].join()]); return r; }`
          );
          // until its onclose has run, the page still reads as before the close and the check below passed at once (about half
          // the Linux CI runs): its Leave then went on the dead socket, so A kept B's ghost and the call (the Leave check failed)
          const closing = await B(`state.ws.close(); await until(() => state.reconnecting, 2000, 20); return state.reconnecting`);
          let back = null;
          for (let i = 0; i < 60 && !back; i++, await sleep(250)) {
            back =
              await B(`const pc = [...rtc.peers.values()][0]?.pc; return !state.reconnecting && state.rawMembers?.filter((m) => m.voice).length === 2 && state.ghosts?.size === 0 && rtc.holds.has('mixer') && {
          mark: window.pageMark, sameId: state.me === window.idWas, samePc: !!pc && pc === window.pcWas, pc: pc?.connectionState, mixer: $('mixer').open, sameWin: !!mixWin && mixWin === window.mixWas && !mixWin.closed,
          audio: rtc.actx.state, muted: state.muted, deafened: state.deafened, sending: rtc.mic.getAudioTracks()[0].enabled,
          listen: !!rtc.inputs[0].listen, monitor: rtc.monitor.gain.value, muteBtn: $('mute-btn').getAttribute('aria-pressed') }`).catch(() => null);
          }
          if (!back)
            back = {
              why: await B(`return { mark: window.pageMark, reconnecting: state.reconnecting, me: state.me, idWas: window.idWas, resume: !!state.resume, joined: state.joined,
        raw: state.rawMembers?.map((m) => [m.id, m.voice]), ghosts: [...(state.ghosts ?? new Map()).keys()], holds: [...rtc.holds], mixer: $('mixer').open, mixWin: mixWin ? (mixWin.closed ? 'closed' : 'open') : null,
        peers: [...rtc.peers.values()].map((p) => [p.id, p.pc.connectionState]), error: $('connect-error').textContent }`).catch((e) => 'threw: ' + e.message)
            };
          if (back) back.pages = (await (await fetch(`http://127.0.0.1:${PB}/json`)).json()).filter((t) => t.type === 'page').length; // the page and the mixer's window, no more
          if (back)
            back.undeafened = await B(
              `$('mixer').close(); $('deafen-btn').click(); const m = rtc.monitor.gain.value; $('mute-btn').click(); rtc.setListen(0, false); return [m, rtc.mic.getAudioTracks()[0].enabled]`
            );
          check(
            "a reconnect in the same page (no reload, same id, the call's peer connection kept and connected) keeps Mute, Deafen, Listen and the mixer's own window open; Deafen silences Listen",
            closing >= 1 &&
              deaf.join() === '0,open' &&
              back?.mark === 1 &&
              back.sameId &&
              back.samePc &&
              back.pc === 'connected' &&
              back.mixer &&
              back.sameWin &&
              back.pages === 2 &&
              back.audio === 'running' &&
              back.muted &&
              back.deafened &&
              back.sending === false &&
              back.listen &&
              back.monitor === 0 &&
              back.muteBtn === 'true' &&
              back.undeafened.join() === '1,true',
            JSON.stringify({ closing, deaf, back })
          );

          // right after that reconnect, a deliberate Leave hangs up at once for the others (never kept as reconnecting)
          await B(`$('leave-btn').click()`);
          await until(() => A(`return rtc.peers.size === 0`), 3000);
          const hung = await A(`return { peers: [...rtc.peers.values()].map((p) => [p.id, p.pc.connectionState, p.pc.signalingState]), ghosts: [...(state.ghosts ?? new Map()).keys()],
        bob: state.members.find((m) => m.name === 'bob')?.voice, raw: state.rawMembers?.find((m) => m.name === 'bob')?.voice, rosters: window.rlog }`);
          check('leave closes the call (also right after a reconnect)', hung.peers.length === 0, JSON.stringify(hung));
          const slept = await until(() => B(`return rtc.actx?.state === 'suspended'`), 3000); // nothing holds bob's mix: the engine stops (rtc.stopMic)

          // a Leave while still reconnecting (the room away) reaches it once back: friends hang up at once, never kept as reconnecting
          await voiceAs('AB');
          const away = await B(`state.ws.close(); for (let i = 0; i < 100 && !state.reconnecting; i++) await wait(20); const r = state.reconnecting; $('leave-btn').click(); return r`);
          const backOut = await until(() => B(`return !state.reconnecting && !state.inVoice`), 8000);
          const awayHung = await until(() => A(`return rtc.peers.size === 0 && !state.ghosts?.size`), 1500);
          check(
            'a Leave while reconnecting hangs up for the others as soon as it is back',
            away >= 1 && backOut && awayHung,
            JSON.stringify({ away, backOut, a: await A(`return { peers: rtc.peers.size, ghosts: [...(state.ghosts ?? new Map()).keys()], bob: state.members.find((m) => m.name === 'bob')?.voice }`) })
          );

          // voice channels: no call between two channels (nor a forged offer); switching hangs up and calls the new one's people
          const tap = (name) => `[...document.querySelectorAll('.voice-channel')].find((b) => b.textContent === '${name}').click()`;
          await A(`admin('newvoice', { name: 'Jam' })`); // alice hosts: she's the admin
          await until(() => B(`return [...document.querySelectorAll('.voice-channel')].some((b) => b.textContent === 'Jam')`), 3000);
          await B(tap('Jam'));
          await sleep(2000);
          const apart = await B(`return { peers: rtc.peers.size, list: $('voice-channels').textContent, title: $('call-title').textContent, mine: $('voice-members').textContent }`);
          const woke = await B(`return rtc.actx?.state`);
          check('the audio engine sleeps after Leave (nothing holds the mix) and runs again on joining voice', !!slept && woke === 'running', JSON.stringify({ slept, woke }));
          apart.alicePeers = await A(`const bob = state.members.find((m) => m.name === 'bob').id;
        handle({ t: 'signal', from: bob, data: { description: { type: 'offer', sdp: 'v=0' } } }); await wait(300); return rtc.peers.size`);
          check(
            'different voice channels: no call, a forged offer is ignored; the sidebar shows who is where',
            apart.peers === 0 && apart.alicePeers === 0 && /Lounge.*alice.*Jam.*bob/s.test(apart.list) && apart.title === 'Jam' && /bob/.test(apart.mine) && !/alice/.test(apart.mine),
            JSON.stringify(apart)
          );
          const t1 = Date.now();
          await A(tap('Jam'));
          await connected(A);
          check('switching into the same channel connects', (await A(STATE)) === 'connected', `${Date.now() - t1} ms`);
          await A(tap('Lounge'));
          check('switching away hangs up', await until(async () => (await A(`return rtc.peers.size + ':' + state.voice`)) === '0:lounge' && (await B(`return rtc.peers.size`)) === 0, 3000));
          await A(`admin('deletevoice', { name: 'jam' })`);
          check(
            'deleting a voice channel takes its people out of voice',
            await until(async () => !(await B(`return state.inVoice || !$('voice-bar').hidden`)) && (await A(`return state.inVoice`)), 3000)
          );
        }
      },
      {
        name: 'riff',
        cost: 3,
        need: 'A',
        run: async () => {
          await riffChecks(A, B);
        }
      },
      {
        name: 'anytime',
        cost: 33,
        need: 'A',
        run: async () => {
          await anytimeChecks(A, B);
        }
      },
      {
        name: 'jampop',
        cost: 3,
        need: 'A',
        run: async () => {
          await jamPopChecks(A, PA);
        }
      },
      {
        name: 'jam',
        cost: 136,
        need: 'A',
        run: async () => {
          await A(`$('mixer').showModal(); await fillDevices(); $('mixer').close()`); // its strips drawn once, as the groups before it leave them
          await jamChecks(A, B, procs[0].dir);
        }
      },
      {
        name: 'update',
        cost: 8,
        need: '',
        run: async () => {
          await updateChecks(A, feed); // last: a mac copy keeps the newer version's Download button
        }
      }
    ];
    for (const [i, g] of groups.entries())
      if (
        shardOf(
          groups.map((x) => x.cost),
          n
        )[i] ===
        k - 1
      ) {
        await voiceAs(g.need);
        await g.run();
      }
  } catch (e) {
    check('run', false, e.message);
  } finally {
    await Promise.all(procs.map(stop));
    feedServer.close();
    cleanup(path.dirname(wav));
    cleanup(process.env.PF_EXPORT_DIR);
  }
  console.log(failures() ? `\n${failures()} check(s) failed` : '\nall checks passed');
  process.exit(failures() ? 1 : 0);
}

// Each group's shard (0-based): the costliest first onto the least loaded shard
function shardOf(costs, n) {
  const load = Array(n).fill(0),
    out = [];
  for (const i of costs.map((_, i) => i).sort((a, b) => costs[b] - costs[a])) {
    const s = load.indexOf(Math.min(...load));
    out[i] = s;
    load[s] += costs[i];
  }
  return out;
}

require('../build/desktop').once(); // before the shards start: they skip it
const [shardK, shardN] = (process.env.E2E_SHARD ?? '').split('/').map(Number);
if (shardK >= 1 && shardK <= shardN) runShard(shardK, shardN);
else if (!runShards(__filename, PORTS.e2e.step, 3)) runShard(1, 1); // npm run e2e: every shard at once (PF_PORT_OFFSETs 2 apart), one summary
