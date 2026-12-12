// npm run e2e:web: the web app (phones). wrangler dev serves renderer/ and rooms; two headless Chrome tabs (fake mic,
// muted) at iPhone size open it, join, chat and talk. Tab A claims to be an iPhone (Speaker button, Web Audio path).
// Chrome: set CHROME if it isn't in the usual place. Screenshots: set SHOTS to a folder.
const path = require('path'), fs = require('fs'), os = require('os');
const { spawn } = require('child_process');
const ROOT = path.join(__dirname, '..');
const WebSocket = require(path.join(ROOT, 'node_modules', 'ws'));
const { TONE } = require('./e2e.js');
const CHROME = process.env.CHROME ?? { win32: 'C:/Program Files/Google/Chrome/Application/chrome.exe',
  darwin: '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome' }[process.platform] ?? 'google-chrome';
const SITE = 'http://127.0.0.1:8799';
const SHOTS = process.env.SHOTS;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const results = [];
const check = (name, ok, info = '') => { results.push(ok); console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}  ${info}`); };

async function tab(port) {
  for (let i = 0; i < 60; i++) {
    try {
      const t = (await (await fetch(`http://127.0.0.1:${port}/json`)).json()).find((x) => x.type === 'page');
      if (t) {
        const ws = new WebSocket(t.webSocketDebuggerUrl);
        await new Promise((r, j) => { ws.once('open', r); ws.once('error', j); });
        let n = 0; const pending = new Map(); const errors = [];
        ws.on('message', (raw) => {
          const m = JSON.parse(raw);
          if (m.method === 'Runtime.exceptionThrown') errors.push(m.params.exceptionDetails.exception?.description ?? m.params.exceptionDetails.text);
          pending.get(m.id)?.(m);
        });
        const cdp = (method, params = {}) => { const id = ++n; ws.send(JSON.stringify({ id, method, params })); return new Promise((r) => pending.set(id, r)); };
        const run = async (expr) => {
          const m = await cdp('Runtime.evaluate', { expression: `(async () => { ${expr} })()`, awaitPromise: true, returnByValue: true, userGesture: true });
          if (m.result?.exceptionDetails) throw new Error(m.result.exceptionDetails.exception?.description);
          return m.result?.result?.value;
        };
        await cdp('Runtime.enable');
        return { cdp, run, errors };
      }
    } catch {}
    await sleep(500);
  }
  throw new Error(`chrome on ${port} did not start`);
}
const shot = async (t, name) => SHOTS && fs.writeFileSync(path.join(SHOTS, name), Buffer.from((await t.cdp('Page.captureScreenshot', { format: 'png' })).result.data, 'base64'));

(async () => {
  const wrangler = spawn('npx', ['wrangler', 'dev', '--port', '8799', '--ip', '127.0.0.1', '--persist-to', fs.mkdtempSync(path.join(os.tmpdir(), 'pf-wd-'))],
    { cwd: path.join(ROOT, 'server'), shell: true, stdio: 'ignore' });
  const procs = [];
  try {
    for (let i = 0; i < 120; i++) { try { if ((await fetch(SITE)).ok) break; } catch {} await sleep(500); }
    for (const port of [9511, 9512]) {
      procs.push(spawn(CHROME, ['--headless=new', `--remote-debugging-port=${port}`, `--user-data-dir=${fs.mkdtempSync(path.join(os.tmpdir(), 'pf-chrome-'))}`,
        '--use-fake-ui-for-media-stream', '--use-fake-device-for-media-stream', '--auto-select-desktop-capture-source=Entire screen', '--mute-audio', '--autoplay-policy=no-user-gesture-required',
        '--no-first-run', '--no-default-browser-check', 'about:blank'], { stdio: 'ignore' }));
    }
    const [A, B] = [await tab(9511), await tab(9512)];
    for (const t of [A, B]) {
      // A: an iPhone 15-sized screen. B: a browser on a computer (can share a screen).
      if (t === A) {
        await t.cdp('Emulation.setDeviceMetricsOverride', { width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
        await t.cdp('Emulation.setTouchEmulationEnabled', { enabled: true });
      } else await t.cdp('Emulation.setDeviceMetricsOverride', { width: 1280, height: 800, deviceScaleFactor: 1, mobile: false });
      if (t === A) await t.cdp('Emulation.setUserAgentOverride', { userAgent: 'Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Mobile/15E148 Safari/604.1' });
      await t.cdp('Page.navigate', { url: SITE });
    }
    await sleep(2000);
    await shot(A, 'web-1-connect-phone.png');
    const ui = await A.run(`return { web: document.body.classList.contains('web'), host: getComputedStyle($('host-btn')).display,
      share: getComputedStyle($('share-btn')).display, placeholder: $('address').placeholder, overflow: document.documentElement.scrollWidth }`);
    check('browser mode: web class, Host and Share hidden', ui.web && ui.host === 'none' && ui.share === 'none', JSON.stringify(ui));
    check('connect card fits a 390 px phone', ui.overflow <= 390, `page width ${ui.overflow}`);

    const ipError = await A.run(`$('name').value='ann'; $('password').value='pw'; $('address').value='100.64.0.5'; $('connect-form').requestSubmit(); return $('connect-error').textContent`);
    check('an IP address is refused with a clear message', /join by room name/.test(ipError), ipError);

    for (const [t, n] of [[A, 'ann'], [B, 'bob']]) {
      await t.run(`$('name').value='${n}'; $('password').value='pw'; $('address').value='webtest'; $('connect-form').requestSubmit();`);
      await sleep(1000);
    }
    check('both joined the room through the same server', (await A.run(`return !$('app').hidden`)) && (await B.run(`return !$('app').hidden`)));
    await A.run(`$('chat-input').value = 'hello from a phone'; $('chat-form').requestSubmit();`);
    await sleep(700);
    const got = await B.run(`return [...document.querySelectorAll('#messages p')].map((p) => p.textContent).join('|')`);
    check('chat delivered', got.includes('hello from a phone'), got);

    const join = await A.run(`document.querySelector('.tabs [data-tab="voice"]').click(); const b = $('voice-channel');
      return { shown: getComputedStyle(b).display !== 'none', text: getComputedStyle(b, '::after').content, bg: getComputedStyle(b).backgroundColor }`);
    await shot(A, 'web-2a-voice-tab-before-joining.png');
    check('Voice tab before joining: a green Lounge button says "tap to join"', join.shown && /tap to join/.test(join.text), JSON.stringify(join));
    await A.run(`$('voice-channel').click()`); await B.run(`$('voice-channel').click()`);
    const t0 = Date.now(); let st = '';
    while (Date.now() - t0 < 15000 && st !== 'connected') { st = await A.run(`return [...rtc.peers.values()].map((p) => p.pc.connectionState).join()`); await sleep(200); }
    check('voice connects', st === 'connected', `${Date.now() - t0} ms`);
    await A.run(TONE);
    await sleep(3000);
    const energy = await B.run(`let e = 0; for (const p of rtc.peers.values()) (await p.pc.getStats()).forEach((r) => { if (r.type === 'inbound-rtp' && r.kind === 'audio') e += r.totalAudioEnergy; }); return e`);
    check('voice audio arrives', energy > 0.1, `energy ${energy.toFixed(2)}`);
    // A is the "iPhone" (user agent only: desktop Chrome can't play a WebRTC stream through Web Audio alone, so the
    // sound itself is checked on B's normal path and must be heard on a real iPhone)
    const ios = await A.run(`const remote = () => [...state.media.values()].find((x) => x.peerId !== state.me);
      const m = remote(); const r = { iphone, button: !$('speaker-btn').hidden, webAudio: !!m.gain, audioElements: $('audio-sink').children.length, ctx: rtc.actx.state };
      $('deafen-btn').click(); r.deaf = m.gain.gain.value; $('deafen-btn').click(); r.undeaf = m.gain.gain.value;
      $('speaker-btn').click(); r.earpiece = { el: !!remote().el, gain: !!remote().gain, audioElements: $('audio-sink').children.length, saved: localStorage.speaker };
      $('speaker-btn').click(); r.back = { gain: !!remote().gain, audioElements: $('audio-sink').children.length, pressed: $('speaker-btn').getAttribute('aria-pressed') };
      return r`);
    console.log('info  iPhone', JSON.stringify(ios));
    check('iPhone: Speaker button shown, friends play through Web Audio (loudspeaker)', ios.iphone && ios.button && ios.webAudio && ios.audioElements === 0 && ios.ctx === 'running');
    check('iPhone: Deafen silences it, and undeafen restores it', ios.deaf === 0 && ios.undeaf === 1);
    check('iPhone: Speaker off switches to <audio> (earpiece) and is saved', ios.earpiece.el && !ios.earpiece.gain && ios.earpiece.audioElements === 1 && ios.earpiece.saved === 'off');
    check('iPhone: Speaker on again goes back to Web Audio', ios.back.gain && ios.back.audioElements === 0 && ios.back.pressed === 'true');
    check('other phones: no Speaker button, <audio> as before', await B.run(`return $('speaker-btn').hidden && $('audio-sink').children.length >= 1`));
    const wake = await A.run(`return { api: 'wakeLock' in navigator, held: !!wakeLock && !wakeLock.released }`);
    console.log('info  wake lock', JSON.stringify(wake), '(headless Chrome may refuse it; a phone is the real test)');
    // phone tabs: each shows its own parts, all inside the 844 px screen; the call controls stay on every tab
    const TAB = (tab) => `document.querySelector('.tabs [data-tab="${tab}"]').click();
      const seen = (id) => { const e = document.querySelector(id); const r = e.getBoundingClientRect(); return getComputedStyle(e).display !== 'none' && r.height > 0 && r.bottom <= innerHeight + 1; };
      return Object.fromEntries(['.tabs', '#channels', '#messages', '#chat-form', '#voice-channel', '#voice-members', '#voice-bar', '#mixer-btn', '.members'].map((id) => [id, seen(id)]));`;
    const chat = await A.run(TAB('chat'));
    await shot(A, 'web-2-chat-tab.png');
    check('Chat tab: channels, messages, message box and call controls; no voice list', chat['.tabs'] && chat['#channels'] && chat['#messages'] && chat['#chat-form'] && chat['#voice-bar'] && !chat['#voice-members'] && !chat['.members'], JSON.stringify(chat));
    const voice = await A.run(TAB('voice'));
    await shot(A, 'web-3-voice-tab.png');
    check('Voice tab: Lounge, who is in voice, controls and Mixer; no chat', voice['#voice-channel'] && voice['#voice-members'] && voice['#voice-bar'] && voice['#mixer-btn'] && !voice['#messages'] && !voice['#chat-form'], JSON.stringify(voice));
    const people = await A.run(TAB('people'));
    await shot(A, 'web-4-people-tab.png');
    check('People tab: the member list', people['.members'] && !people['#messages'] && !people['#voice-members'], JSON.stringify(people));
    await A.run(TAB('voice'));
    await A.run(`$('mixer-btn').click()`); await sleep(500);
    const addApp = await A.run(`return [...document.querySelectorAll('#strips .strip.add')].map((b) => b.textContent).join('|')`);
    check('mixer has no Add app in the browser', !addApp.includes('Add app'), addApp);
    await shot(A, 'web-5-mixer.png');
    // a browser on a computer shares a screen through the browser's own picker (auto-accepted by the test flags)
    const share = await B.run(`const r = { button: !$('share-btn').hidden };
      $('share-btn').click(); r.dialog = $('share-dialog').open;
      r.thumbnails = getComputedStyle($('sources')).display !== 'none'; r.goLive = !$('share-start').disabled;
      return r`);
    await shot(B, 'web-6-share-dialog-computer.png');
    await B.run(`$('share-start').click()`); await sleep(3000);
    Object.assign(share, await B.run(`return { sharing: !!rtc.share, error: $('share-error').textContent, label: $('share-btn').textContent }`));
    check('browser on a computer: Share → browser picker → live', share.button && share.dialog && !share.thumbnails && share.goLive && share.sharing && share.label === 'Stop sharing', JSON.stringify(share));
    let frames = 0;
    for (let i = 0; i < 20 && !frames; i++) { await sleep(500); frames = await A.run(`const v = document.querySelector('#stage video'); return v ? v.getVideoPlaybackQuality().totalVideoFrames : 0`); }
    check('the phone sees the shared screen', frames > 0, `${frames} frames`);
    await B.run(`$('share-btn').click()`); await sleep(1000);
    check('stop sharing removes the tile on the phone', await A.run(`return !document.querySelector('#stage video')`));
    await A.run(`$('mixer').close(); $('leave-btn').click()`); await sleep(1500);
    check('iPhone: leaving cleans up', await A.run(`return state.media.size === 0`));
    check('leave works', await A.run(`return $('voice-bar').hidden && !state.inVoice`));
    const errs = [...A.errors, ...B.errors];
    check('no page errors', !errs.length, errs.join(' / '));
  } catch (e) {
    check('run', false, e.message);
  } finally {
    procs.forEach((p) => p.kill());
    spawn('taskkill', ['/pid', String(wrangler.pid), '/t', '/f'], { stdio: 'ignore' });
    await sleep(1500);
  }
  console.log(results.every(Boolean) ? 'all checks passed' : `${results.filter((r) => !r).length} check(s) failed`);
  process.exit(results.every(Boolean) ? 0 : 1);
})();
