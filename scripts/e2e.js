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
        const run = async (expr) => {
          const id = ++n;
          ws.send(JSON.stringify({ id, method: 'Runtime.evaluate', params: { expression: `(async () => { ${expr} })()`, awaitPromise: true, returnByValue: true, userGesture: true } }));
          const m = await new Promise((r) => pending.set(id, r));
          if (m.result?.exceptionDetails) throw new Error(m.result.exceptionDetails.exception?.description);
          return m.result?.result?.value;
        };
        run.shot = async (file) => { // SHOTS=<folder> saves screenshots
          if (!process.env.SHOTS) return;
          const id = ++n;
          ws.send(JSON.stringify({ id, method: 'Page.captureScreenshot', params: { format: 'png' } }));
          const m = await new Promise((r) => pending.set(id, r));
          fs.writeFileSync(path.join(process.env.SHOTS, file), Buffer.from(m.result.data, 'base64'));
        };
        return run;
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
const shot = (run, file) => run.shot(file);
const STATE = `return [...rtc.peers.values()].map((p) => p.pc.connectionState).join()`;

module.exports = { launch, stop, page, check, sleep, TONE, INBOUND, STATE, failures: () => failed };
if (require.main !== module) return;

(async () => {
  const procs = [launch(9401), launch(9402)];
  try {
    const A = await page(9401);
    const B = await page(9402);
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
    const WAIT = 'const wait = (ms) => new Promise((r) => setTimeout(r, ms));';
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
      svg.dispatchEvent(new PointerEvent('pointerleave')); g.back = $('person-graph-text').textContent === g.summary; $('person-dialog').close(); return g`);
    check('latency graph in the person dialog, value under the pointer', graph.shown && graph.points >= 2 && /^Last 2 min: low \d+/.test(graph.summary) && /^\d+ ms, \d+ s ago$/.test(graph.hover) && graph.back, JSON.stringify(graph));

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
    // jam room (experimental): alice makes a song and uploads a backing track, bob records a take over it with the fake mic,
    // keeps it (Opus), alice hears both and moves it a beat, bob deletes it; the audio sits in the host's jam folder
    const WAITJ = `const wait = (ms) => new Promise((r) => setTimeout(r, ms)); const until = async (f, ms = 8000) => { for (let t = 0; t < ms && !f(); t += 100) await wait(100); return f(); };`;
    const jamDir = path.join(procs[0].dir, 'jam');
    const made = await A(`${WAITJ} $('add-jam').click(); await until(() => jam.song);
      $('jam-name').value = 'E2E song'; $('jam-name').dispatchEvent(new Event('change')); $('jam-bpm').value = 100; $('jam-bpm').dispatchEvent(new Event('change'));
      const tone = new Float32Array(48000 * 8).map((_, i) => Math.sin(i / 15) * 0.3), dt = new DataTransfer();
      dt.items.add(new File([JamAudio.wav([tone, tone], 48000)], 'Backing.wav')); $('jam-backing-file').files = dt.files; $('jam-backing-file').dispatchEvent(new Event('change'));
      await until(() => jam.song.backing && jam.song.bpm === 100 && jam.song.name === 'E2E song');
      return { open: $('jam-dialog').open, backing: jam.song.backing?.label, dur: jam.song.backing?.dur, status: $('jam-status').textContent }`);
    check('jam: + makes a song and opens it; rename, BPM 100 and a backing track (a wav file) upload through the host', made.open && made.backing === 'Backing' && Math.abs(made.dur - 8) < 0.01, JSON.stringify(made));
    const rec = await B(`${WAITJ} await until(() => jam.list.some((s) => s.name === 'E2E song' && s.trackCount === 1)); const b = document.querySelector('#jams .jam-song');
      const r = { dot: b.classList.contains('unread') }; b.click(); await until(() => jam.song?.backing && jam.peaks.size);
      r.dotAfter = document.querySelector('#jams .jam-song').classList.contains('unread'); r.rows = document.querySelectorAll('#jam-rows .jam-row').length;
      $('jam-rec').click(); await wait(1000); r.counting = $('jam-bar').textContent; await wait(3500);
      r.recording = !!jam.rec && jam.playing?.sources.length >= 2; r.label = $('jam-rec').textContent; $('jam-rec').click();
      await until(() => jam.take); r.take = jam.take && { dur: jam.take.buffer.duration, offset: jam.take.offset, latency: jam.take.latency };
      r.takeRow = !!document.querySelector('#jam-rows .jam-take'); document.querySelector('.jam-keep').click();
      await until(() => jam.song.tracks.length === 1 && !jam.take, 15000); r.encoded = jam.encoded; r.track = jam.song.tracks[0]; r.status = $('jam-status').textContent; return r`);
    check('jam: bob sees the song with a dot (gone once open); Record counts in a bar, then plays the backing while recording; Stop gives a take to Keep (Opus)',
      rec.dot && !rec.dotAfter && rec.rows === 1 && rec.counting === 'count-in' && rec.recording && rec.label === 'Stop' && rec.take?.dur > 1 && rec.takeRow
        && rec.encoded === 'opus' && rec.track?.by === 'bob' && Math.abs(rec.track.dur - rec.take.dur) < 0.01, JSON.stringify(rec));
    const jamHeard = await A(`${WAITJ} await until(() => jam.song.tracks.length === 1 && jam.peaks.has(jam.song.tracks[0].blob)); const t = jam.song.tracks[0];
      const buf = await bufferOf(t.blob); const r = { rows: document.querySelectorAll('#jam-rows .jam-row').length, dur: buf.duration, peaks: jam.peaks.get(t.blob).some((v) => v > 0) };
      $('jam-play').click(); await wait(600); r.sources = jam.playing?.sources.length; $('jam-play').click();
      const clip = document.querySelector('#jam-rows .jam-row:last-child .jam-clip'), x = clip.getBoundingClientRect().left + 5, y = clip.getBoundingClientRect().top + 5, step = beatLen() * jam.pps;
      r.offset = t.offset; const ev = (type, dx) => clip.dispatchEvent(new PointerEvent(type, { bubbles: true, pointerId: 1, button: 0, clientX: x + dx, clientY: y }));
      ev('pointerdown', 0); ev('pointermove', step * 0.4); ev('pointermove', step * 1.1); ev('pointerup', step * 1.1); return r`);
    const moved = await B(`${WAITJ} const o = ${rec.track?.offset ?? 0}; await until(() => Math.abs(jam.song.tracks[0].offset - o - 0.6) < 0.002); return jam.song.tracks[0].offset - o`);
    check("jam: alice gets bob's take (decoded, waveform), plays both, and drags it one beat later (snapped): bob sees +0.6 s",
      jamHeard.rows === 2 && Math.abs(jamHeard.dur - rec.take?.dur) < 0.05 && jamHeard.peaks && jamHeard.sources >= 2 && Math.abs(moved - 0.6) < 0.002, JSON.stringify({ jamHeard, moved }));
    await shot(A, 'e2e-jam-alice.png');
    const files = fs.readdirSync(jamDir).length;
    const cached = await B(`${WAITJ} const f = jam.fetches; $('jam-close').click(); jam.buffers.clear(); jam.peaks.clear(); document.querySelector('#jams .jam-song').click();
      await until(() => jam.song && jam.peaks.size === 2); const r = { again: jam.fetches - f };
      $('jam-calibrate').click(); await until(() => !jam.calibrating, 10000); r.calibrate = $('jam-status').textContent;
      document.querySelector('#jam-rows .jam-row:last-child .jam-del').click(); $('confirm-yes').click(); await until(() => !jam.song.tracks.length); r.left = jam.song.tracks.length; return r`);
    await sleep(500);
    check('jam: a reopened song comes from the local cache (no downloads); Calibrate reports; bob deletes his take and the host deletes its file',
      cached.again === 0 && /Calibrated|Couldn't hear/.test(cached.calibrate) && cached.left === 0 && files === 2 && fs.readdirSync(jamDir).length === 1, JSON.stringify({ cached, files, after: fs.readdirSync(jamDir).length }));
    check('jam: nothing about it went to chat', !(await A(`return [...document.querySelectorAll('#messages li')].some((li) => /E2E song|take/i.test(li.textContent))`)));
    await A(`$('jam-close').click()`);
    await B(`$('jam-close').click()`);
  } catch (e) {
    check('run', false, e.message);
  } finally {
    await Promise.all(procs.map(stop));
  }
  console.log(failed ? `\n${failed} check(s) failed` : '\nall checks passed');
  process.exit(failed ? 1 : 0);
})();
