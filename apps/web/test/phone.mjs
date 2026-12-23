// node apps/web/test/phone.mjs: the web app on pf-wasm at phone size, in headless Chrome (muted, fake mic) against local
// wrangler dev (never a deploy). Tab A is a 390 px touch phone, tab B a computer. Ports: 8987, 8988, 8989 (a fake KLIPY
// for GIF search), 8992 (a fake Google for Drive), 8993 and 8994 (the Next test site's two Workers, for Sign in with Discord against a fake Discord), 9581
// and 9582 (two Chromes: the account checks run beside the rest), each plus PF_PORT_OFFSET. NO_BUILD=1 reuses apps/web/dist; CHROME: Chrome's path if it isn't in the usual place;
// SHOTS=<dir> saves phone-size screenshots of the sign-in screens there.
// Ported checks (parity.md "The web app" and "Phones"): the names are today's web-e2e ones where there is one.
import { spawn, spawnSync, execFileSync } from 'node:child_process';
import { createRequire } from 'node:module';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import { takeSeconds } from '../src/take-length.js';
import { rules } from './rules.mjs';

const ROOT = path.resolve(import.meta.dirname, '../../..');
const DIST = path.join(ROOT, 'apps/web/dist');
const OFF = Number(process.env.PF_PORT_OFFSET ?? 0);
const [WR, INSP, CDP, KLIPY, NWR, NINSP, GOOG, CDP2, CDP3, AWR, AINSP, IWR, IINSP] = [8987, 8988, 9581, 8989, 8993, 8994, 8992, 9582, 9583, 8995, 8996, 8997, 8998].map((p) => p + OFF);
const SITE = `http://127.0.0.1:${WR}`;
const CHROME = process.env.CHROME ?? { darwin: '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome', win32: 'C:/Program Files/Google/Chrome/Application/chrome.exe' }[process.platform] ?? 'google-chrome';
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let failed = 0;
let last = Date.now();
const errors = [];
const check = (name, ok, detail = '') => {
  if (!ok) failed++;
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${detail ? `  (${detail})` : ''}`);
  if (process.env.TIMES) console.log(`TIME ${((Date.now() - last) / 1000).toFixed(1)} ${name}`), (last = Date.now());
};

if (!process.env.NO_BUILD) execFileSync(process.execPath, [path.join(ROOT, 'apps/web/build.mjs')], { stdio: 'inherit', env: { ...process.env, PF_BUILD: 'one' } });

{
  // a take's length from its header, before it is decoded
  const flac = Buffer.alloc(42);
  flac.write('fLaC');
  flac.writeUInt32BE(48000 * 4096, 18); // the rate, above channels and bits
  flac.writeUInt32BE(48000 * 3600, 22);
  const wav = Buffer.alloc(44 + 192000);
  wav.write('RIFF');
  wav.write('WAVEfmt ', 8);
  wav.writeUInt32LE(16, 16);
  wav.writeUInt32LE(96000, 28);
  wav.write('data', 36);
  wav.writeUInt32LE(192000, 40);
  const secs = (b) => takeSeconds(Uint8Array.from(b).buffer);
  const got = [secs(flac), secs(wav), secs(Buffer.alloc(400000))];
  check("a take's length is read before decoding (FLAC, WAV, else by size)", got.join() === '3600,2,10', got.join());
}

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'pf-web-'));
const kids = [];
const start = (cmd, args, opts = {}) => {
  // Windows has no npx to spawn and no process groups: wrangler runs under node, and stop() takes its tree by PID
  if (cmd === 'npx') [cmd, args] = [process.execPath, [path.join(ROOT, 'server/node_modules/wrangler/bin/wrangler.js'), ...args.slice(1)]];
  const p = spawn(cmd, args, { detached: process.platform !== 'win32', stdio: 'ignore', ...opts });
  kids.push(p);
  return p;
};
const stop = (p) => {
  if (process.platform === 'win32') return void (p.exitCode === null && spawnSync('taskkill', ['/pid', `${p.pid}`, '/t', '/f'], { stdio: 'ignore' }));
  try {
    process.kill(-p.pid, 'SIGTERM'); // the whole group: npx, wrangler and workerd
  } catch {}
};
const cleanup = () => kids.forEach(stop);
process.on('exit', cleanup);
process.on('SIGINT', () => process.exit(130));
process.on('SIGTERM', () => process.exit(143));

const up = async (url, ms = 60000) => {
  for (const t = Date.now(); Date.now() - t < ms; await sleep(300)) if (await fetch(url).then((r) => r.ok, () => false)) return true;
  return false;
};
const wrangler = (port = WR, insp = INSP, state = 'state', more = []) =>
  start('npx', ['wrangler', 'dev', '--local', '--ip', '127.0.0.1', '--port', `${port}`, '--inspector-port', `${insp}`, '--persist-to', path.join(tmp, state), ...more, '--assets', DIST, '--var', 'KLIPY_API_KEY:test', '--var', `KLIPY_API:http://127.0.0.1:${KLIPY}/v2`, ...Object.entries({ GOOGLE_CLIENT_ID: 'cid', GOOGLE_CLIENT_SECRET: 'csecret', DRIVE_KEY: 'a test key, not a real one', GOOGLE_API: `http://127.0.0.1:${GOOG}`, GOOGLE_TOKEN: `http://127.0.0.1:${GOOG}/token`, DRIVE_REDIRECT: `${SITE}/oauth/google`, ACCOUNT_CALLS: 300 }).flatMap(([k, v]) => ['--var', `${k}:${v}`])], {
    cwd: path.join(ROOT, 'server')
  });
// a fake KLIPY (its Tenor-style v2 API) for the room server's GIF search: six GIFs per search
const TINY_GIF = 'data:image/gif;base64,R0lGODlhAQABAIAAAP///wAAACH5BAEAAAAALAAAAAABAAEAAAICRAEAOw==';
const TINY_JPEG = 'data:image/jpeg;base64,/9j/4AAQSkZJRgABAQAAAQABAAD/2Q==';
const klipy = http
  .createServer((req, res) => {
    const q = new URL(req.url, 'http://x').searchParams.get('q') ?? 'top';
    res.setHeader('Content-Type', 'application/json');
    res.end(JSON.stringify({ results: Array.from({ length: 6 }, (_, i) => ({ content_description: `${q} ${i}`, media_formats: { tinygif: { url: TINY_GIF }, mediumgif: { url: `https://static.klipy.com/ii/${q}${i}.gif`, dims: [200, 150] } } })) }));
  })
  .listen(KLIPY, '127.0.0.1');
process.on('exit', () => klipy.close());
// a fake Google (never the real one): the token endpoint, the account, a folder, and a resumable upload that keeps its bytes
const google = { kept: [], refuse: false };
const goog = http
  .createServer((req, res) => {
    const u = new URL(req.url, 'http://x');
    const parts = [];
    req.on('data', (c) => parts.push(c));
    req.on('end', () => {
      const json = (o, status = 200, h = {}) => (res.writeHead(status, { 'Content-Type': 'application/json', ...h }), res.end(JSON.stringify(o)));
      if (u.pathname === '/token') return json({ access_token: 'at', expires_in: 3599, refresh_token: 'rt', scope: 'https://www.googleapis.com/auth/drive.file', token_type: 'Bearer' });
      if (u.pathname === '/drive/v3/about') return json({ user: { emailAddress: 'fake@example.test' } });
      if (req.method === 'PUT' && u.pathname === '/put') {
        if (google.refuse) return json({ error: 'no' }, 500);
        google.kept.push(Buffer.concat(parts).length);
        return json({ id: `kept-${google.kept.length}` });
      }
      if (u.pathname === '/upload/drive/v3/files') return json({}, 200, { Location: `http://127.0.0.1:${GOOG}/put` });
      if (req.method === 'POST' && u.pathname === '/drive/v3/files') return json({ id: 'folder-1' });
      json({ error: { code: 404 } }, 404);
    });
  })
  .listen(GOOG, '127.0.0.1');
process.on('exit', () => goog.close());
let wr = wrangler();
if (!(await up(SITE))) throw new Error('wrangler dev did not start');
// A headless Chrome of its own (port, profile), over the DevTools protocol: `browser` opens its windows
async function chrome(port) {
  start(CHROME, [
    // a headless Chrome on Linux has no pointer at all; a computer has a mouse (touch pages override this)
    '--blink-settings=primaryPointerType=4,availablePointerTypes=4,primaryHoverType=2,availableHoverTypes=2',
    // a window behind newer ones counts as hidden on macOS: no frames, so no ResizeObserver
    '--disable-backgrounding-occluded-windows', '--disable-renderer-backgrounding',
    '--headless=new', `--remote-debugging-port=${port}`, `--user-data-dir=${path.join(tmp, `chrome-${port}`)}`, '--mute-audio',
    '--use-fake-ui-for-media-stream', '--use-fake-device-for-media-stream', '--no-first-run', '--no-default-browser-check', 'about:blank'
  ]);
  if (!(await up(`http://127.0.0.1:${port}/json/version`))) throw new Error('Chrome did not start');
  const bws = new WebSocket((await (await fetch(`http://127.0.0.1:${port}/json/version`)).json()).webSocketDebuggerUrl);
  await new Promise((r) => bws.addEventListener('open', r, { once: true }));
  let bn = 0;
  const browser = (method, params) =>
    new Promise((r) => {
      const k = ++bn;
      const on = (e) => JSON.parse(e.data).id === k && (bws.removeEventListener('message', on), r(JSON.parse(e.data)));
      bws.addEventListener('message', on);
      bws.send(JSON.stringify({ id: k, method, params }));
    });
  return { port, browser };
}
const chromes = [await chrome(CDP), await chrome(CDP2), await chrome(CDP3)]; // each its own profile: the account's stored settings stay the account's

// A page over the DevTools protocol: evaluate(expr) runs an async body in it and returns its value.
// phone: true (390 px touch), 'tablet' (834 px touch), false (a computer)
// ctx: a browser context, so a second device with its own storage
async function page(phone, { port, browser, ctx } = chromes[0]) {
  // each page in its own window: a background tab is hidden (no reads, no visibility checks) and gets no input
  const id = (await browser('Target.createTarget', { url: 'about:blank', newWindow: true, ...(ctx && { browserContextId: ctx }) })).result.targetId;
  const ws = new WebSocket(`ws://127.0.0.1:${port}/devtools/page/${id}`);
  await new Promise((r) => ws.addEventListener('open', r, { once: true }));
  let n = 0;
  const waiting = new Map();
  ws.addEventListener('message', (e) => {
    const m = JSON.parse(e.data);
    if (m.method === 'Runtime.exceptionThrown') errors.push(m.params.exceptionDetails.exception?.description ?? m.params.exceptionDetails.text);
    if (m.method === 'Runtime.consoleAPICalled' && m.params.type === 'error') errors.push(m.params.args.map((x) => x.value ?? x.description).join(' '));
    waiting.get(m.id)?.(m);
    waiting.delete(m.id);
  });
  const send = (method, params = {}) =>
    new Promise((r, j) => {
      const k = ++n;
      const t = setTimeout(() => (waiting.delete(k), j(new Error(`${method} got no answer`))), 20000);
      waiting.set(k, (m) => (clearTimeout(t), r(m)));
      ws.send(JSON.stringify({ id: k, method, params }));
    });
  const evaluate = async (body) => {
    const m = await send('Runtime.evaluate', { expression: `(async () => { const $ = (s) => document.querySelector(s), $$ = (s) => [...document.querySelectorAll(s)]; ${body} })()`, awaitPromise: true, returnByValue: true, userGesture: true });
    if (m.result?.exceptionDetails) throw new Error(m.result.exceptionDetails.exception?.description ?? m.result.exceptionDetails.text);
    return m.result?.result?.value;
  };
  const until = async (body, ms = 8000) => {
    for (const t = Date.now(); ; await sleep(100)) {
      const v = await evaluate(body).catch(() => null);
      if (v || Date.now() - t > ms) return v;
    }
  };
  await send('Runtime.enable');
  // the test reads each call's WebRTC stats (packets and levels), never its sound
  // a Notification stand-in: records what is shown and every ask for permission (headless has no real prompt)
  await send('Page.addScriptToEvaluateOnNewDocument', {
    source: `window.__notes = []; window.__asked = 0; window.Notification = class { static permission = 'default'; static requestPermission() { __asked++; Notification.permission = 'granted'; return Promise.resolve('granted'); } constructor(title, o) { __notes.push({ title, ...o }); } close() {} }; ServiceWorkerRegistration.prototype.showNotification = function (title, o) { __notes.push({ title, ...o, viaSW: true }); return Promise.resolve(); };`
  });
  // the message cue is two oscillators: the test counts what was scheduled, never hears it
  await send('Page.addScriptToEvaluateOnNewDocument', { source: `window.__osc = 0; const co = AudioContext.prototype.createOscillator; AudioContext.prototype.createOscillator = function () { __osc++; return co.call(this); };` });
  // the call's cues are built with `new OscillatorNode`: counted the same way, never heard. A refused camera, on request.
  await send('Page.addScriptToEvaluateOnNewDocument', {
    source: `window.__oscn = 0; const O = OscillatorNode; window.OscillatorNode = class extends O { constructor(...a) { super(...a); __oscn++; } }; window.__refuse = 0; const gum = navigator.mediaDevices.getUserMedia.bind(navigator.mediaDevices); navigator.mediaDevices.getUserMedia = (c) => (c?.video && __refuse > 0 && __refuse-- ? Promise.reject(new DOMException('Permission denied', 'NotAllowedError')) : gum(c)); window.__ctx = []; const AC = AudioContext; window.AudioContext = class extends AC { constructor(...a) { super(...a); __ctx.push(this); } }; window.__amber = false; new MutationObserver(() => { if (document.querySelector('.voice-bar.connecting')) __amber = true; }).observe(document, { subtree: true, attributes: true, childList: true });`
  });
  await send('Page.addScriptToEvaluateOnNewDocument', { source: `const sp = RTCRtpSender.prototype.setParameters; RTCRtpSender.prototype.setParameters = async function (p) { if (this.__busy) throw new DOMException('a setParameters is pending', 'InvalidStateError'); this.__busy = true; try { const r = await sp.call(this, p); if (window.__slow) await new Promise((f) => setTimeout(f, __slow)); return r; } finally { this.__busy = false; } }; window.__pcs = []; window.RTCPeerConnection = class extends RTCPeerConnection { constructor(...a) { super(...a); __pcs.push(this); } };` });
  if (process.env.PF_CPU) await send('Emulation.setCPUThrottlingRate', { rate: +process.env.PF_CPU });
  if (phone === 'tablet') {
    await send('Emulation.setDeviceMetricsOverride', { width: 834, height: 1112, deviceScaleFactor: 1, mobile: true });
    await send('Emulation.setTouchEmulationEnabled', { enabled: true, maxTouchPoints: 5 });
  } else if (phone) {
    // an iPhone: friends play through Web Audio (the loudspeaker), the Speaker button switches to the earpiece
    await send('Emulation.setUserAgentOverride', { userAgent: 'Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Mobile/15E148 Safari/604.1' });
    await send('Emulation.setDeviceMetricsOverride', { width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
    await send('Emulation.setTouchEmulationEnabled', { enabled: true, maxTouchPoints: 5 });
  } else await send('Emulation.setDeviceMetricsOverride', { width: 1280, height: 800, deviceScaleFactor: 1, mobile: false });
  const touch = (type, x, y) => send('Input.dispatchTouchEvent', { type, touchPoints: type === 'touchEnd' ? [] : [{ x, y }] });
  const key = async (k) => {
    const code = { Escape: 27 }[k];
    await send('Input.dispatchKeyEvent', { type: 'rawKeyDown', key: k, code: k, windowsVirtualKeyCode: code });
    await send('Input.dispatchKeyEvent', { type: 'keyUp', key: k, code: k, windowsVirtualKeyCode: code });
    // a sheet takes 140 ms to sink and holds the page until then: no person taps that fast
    for (let i = 0; i < 20 && k === 'Escape' && (await evaluate(`return !!$('.sheet.leaving')`)); i++) await sleep(50);
  };
  const tap = async (sel) => {
    // a sheet still sliding up moves its buttons away from under the tap (seen on a slow CI runner): wait until it rests
    const [x, y] = await evaluate(`const el = $(${JSON.stringify(sel)}); const at = () => { const r = el.getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]; };
      let p = at(); for (let i = 0; i < 40; i++) { await new Promise((r) => setTimeout(r, 30)); const q = at(); if (q[0] === p[0] && q[1] === p[1]) break; p = q; } return p`);
    await touch('touchStart', x, y);
    await touch('touchEnd', x, y);
  };
  const go = async (url) => {
    await send('Page.enable');
    await send('Page.navigate', { url });
    await until(`return document.readyState === 'complete'`);
  };
  const shot = async (name) => {
    if (!process.env.SHOTS) return;
    // a notice goes by itself after a few seconds: the picture is of the screen under it
    await send('Runtime.evaluate', { awaitPromise: true, expression: 'new Promise((r) => { const t = Date.now(); const w = () => (!document.querySelector(".toast, .toast-card") || Date.now() - t > 6000 ? r() : setTimeout(w, 200)); w(); })' });
    const { result } = await send('Page.captureScreenshot', { format: 'png' });
    fs.mkdirSync(process.env.SHOTS, { recursive: true });
    fs.writeFileSync(path.join(process.env.SHOTS, `${name}.png`), Buffer.from(result.data, 'base64'));
  };
  return { send, evaluate, until, touch, tap, key, go, shot, close: () => browser('Target.closeTarget', { targetId: id }) };
}
const join = (p, room, name) =>
  p.evaluate(`const set = (el, v) => { el.value = v; el.dispatchEvent(new Event('input', { bubbles: true })); };
    await (async () => { for (let i = 0; i < 100 && $('.join-card button.primary')?.disabled; i++) await new Promise((r) => setTimeout(r, 100)); })();
    const [room, name, pw] = ['[placeholder="a room name"]', '[autocomplete=nickname]', '[type=password]'].map((s) => $('.join-card input' + s)); set(room, ${JSON.stringify(room)}); set(name, ${JSON.stringify(name)}); set(pw, 'pf-web-test-pw');
    $('.join-card button.primary').click()`);

// each waits for its element: a slow runner draws it a moment after what the test waited for
const there = (find) => `let el; for (let i = 0; i < 80 && !(el = ${find}); i++) await new Promise((r) => setTimeout(r, 100));`;
const click = (p, sel) => p.evaluate(`${there(`$(${JSON.stringify(sel)})`)} el.click()`);
const clickText = (p, sel, text) => p.evaluate(`${there(`$$(${JSON.stringify(sel)}).find((e) => e.textContent.includes(${JSON.stringify(text)}))`)} if (!el) throw new Error('no ' + ${JSON.stringify(text)}); el.click()`);
const fill = (p, sel, v) => p.evaluate(`${there(`$(${JSON.stringify(sel)})`)} el.value = ${JSON.stringify(v)}; el.dispatchEvent(new Event('input', { bubbles: true }))`);
const { client } = createRequire(import.meta.url)('../../../server/test-client.js');
// --- A take recorded in the browser (#868). No mic and no sound: the "mic" is the page's own output, delayed by 80 ms
// inside its audio graph, so what the take must hold is known to the sample. (Through a MediaStream instead, Chrome
// buffers each open a little differently: 0 to 9 ms of error that is the loopback's, not the app's.) ---
// A size is measured once the entrance animations are over (a card still rising reads a hair under 44 px)
const SETTLED = `await Promise.allSettled(document.getAnimations().filter((a) => a.playState === 'running' && a.effect.getComputedTiming().endTime !== Infinity).map((a) => a.finished));`;
const LOOPBACK = `const connect = AudioNode.prototype.connect;
  AudioNode.prototype.connect = function (to, ...a) { if (this.context.__loop && to === this.context.destination) connect.call(this, this.context.__loop); return connect.call(this, to, ...a); };
  const on = Object.getOwnPropertyDescriptor(WebSocket.prototype, 'onmessage');
  Object.defineProperty(WebSocket.prototype, 'onmessage', { get: on.get, set(f) { on.set.call(this, f && ((e) => { const now = Date.now(), at = Math.max(window.__held || 0, now + (window.__lag && String(e.data).includes('"muted":true') ? __lag : 0));
    const q = (window.__queue ||= []); window.__held = at; if (at <= now && !q.length) return f.call(this, e);
    q.push(() => f.call(this, e)); setTimeout(() => q.shift()(), at - now); })); } }); // in the order they came, whichever timer fires first
  const realGum = navigator.mediaDevices.getUserMedia.bind(navigator.mediaDevices);
  navigator.mediaDevices.getUserMedia = async (k) => { if (window.__call || k?.audio?.channelCount !== 1 || k.audio.echoCancellation !== false) return realGum(k); window.__gum = k; const c = new AudioContext(); const out = c.createMediaStreamDestination().stream; c.close(); out.__loop = true; window.__take = out; return out; };
  const realSource = AudioContext.prototype.createMediaStreamSource;
  AudioContext.prototype.createMediaStreamSource = function (stream) { if (!stream.__loop) return realSource.call(this, stream); this.__loop ??= new DelayNode(this, { delayTime: 0.08 }); const g = new GainNode(this); connect.call(this.__loop, g); return g; };`;
// --- Invite links (#545): made, opened, pasted, refused; the code never stays in the address bar ---
async function invites() {
  const room = `inv${Date.now().toString(36)}`;
  const device = async (phone) => page(phone, { ...chromes[2], ctx: (await chromes[2].browser('Target.createBrowserContext', {})).result.browserContextId });
  const ann = await device(false);
  await ann.send('Page.addScriptToEvaluateOnNewDocument', {
    source: `window.__copied = ''; navigator.clipboard.write = async ([i]) => { __copied = await (await i.getType('text/plain')).text(); }; navigator.clipboard.writeText = async (t) => { __copied = t; };`
  });
  await ann.go(SITE);
  await join(ann, room, 'ann');
  await ann.until(`return !!$('.composer textarea')`, 15000);
  const copy = async () => {
    await ann.evaluate(`__copied = ''`);
    await click(ann, '.sidebar [aria-label="Copy invite link"]');
    return ann.until(`return __copied`);
  };
  const link = (await copy()) ?? '';
  check('invites: Copy invite link gives a one-time link without the password', link.startsWith(`${SITE}/#join=${room}&inv=`) && /&inv=[\w-]{22}$/.test(link), link.replace(/(inv|pw)=.*/, '$1=…'));
  check('invites: it says the link works once, for a week', await ann.until(`return document.body.textContent.includes('Invite link copied. It works once, for a week.')`));
  await ann.shot('web-invite-copied');
  await ann.evaluate(`__copied = ''; const b = $('.sidebar [aria-label="Copy invite link"]'); b.click(); b.click()`);
  check('invites: two quick taps copy one link', /&inv=/.test((await ann.until(`return __copied`)) ?? ''));
  // opened on a phone with no name yet: the card is filled and the link is out of the address at once
  const bea = await device(true);
  await bea.go(link);
  check('invites: opened, it fills the join card and leaves the address bar', await bea.until(`return $('[placeholder="a room name"]')?.value === '${room}' && /need a password/.test($('.join-card').textContent) && /not needed/.test($('.join-card [type=password]').placeholder) && location.hash === ''`, 15000));
  await bea.shot('web-invite-join-phone');
  await bea.evaluate(`localStorage.theme = 'light'; location.reload()`);
  check('invites: a reload before the join keeps it', await bea.until(`return $('[placeholder="a room name"]')?.value === '${room}' && /need a password/.test($('.join-card').textContent)`, 15000));
  await bea.shot('web-invite-join-phone-light');
  await fill(bea, '[autocomplete=nickname]', 'bea');
  await click(bea, '.join-card button.primary');
  check('invites: Join lets them in with no password', await bea.until(`return !!$('.composer textarea') && !sessionStorage.invite`, 15000));
  // with a name saved, a link opened joins at once
  const opened = async (url, name) => {
    const p = await device(false);
    await p.go(SITE);
    await p.evaluate(`localStorage.name = '${name}'`);
    await p.go(`${SITE}/?away`); // so the link is a new page, not only a new hash
    await p.go(url);
    return p;
  };
  const cal = await opened(link, 'cal');
  check('invites: a used link says so', await cal.until(`return /was used/.test($('.join-card')?.textContent ?? '') && !/Invite added/.test($('.join-card').textContent)`, 15000));
  await cal.shot('web-invite-used');
  await cal.send('Emulation.setDeviceMetricsOverride', { width: 940, height: 600, deviceScaleFactor: 1, mobile: false });
  await cal.shot('web-invite-used-940');
  await fill(cal, '[placeholder="a room name"]', `come in: ${await copy()} see you`);
  await cal.until(`return $('[placeholder="a room name"]').value === '${room}'`);
  await click(cal, '.join-card button.primary');
  check('invites: a fresh one pasted into the Room box lets them in', await cal.until(`return !!$('.composer textarea')`, 15000));
  const dee = await opened(await copy(), 'dee');
  check('invites: with a name saved, an opened link joins at once', await dee.until(`return !!$('.composer textarea')`, 15000));
  const eli = await opened(`${SITE}/#join=${room}&pw=pf-web-test-pw`, 'eli');
  check('invites: an old link with the password still joins', await eli.until(`return !!$('.composer textarea') && location.hash === ''`, 15000));
  await eli.evaluate(`location.hash = '#join=${room}b&pw=other-pw'`);
  check('invites: opened inside a room, a link switches to its room', await eli.until(`return $('.room-title')?.textContent === '${room}b' && !!$('.composer textarea')`, 15000));
  for (const p of [ann, bea, cal, dee, eli]) await p.close();
}
// --- Room settings > Access (#546): the password removed, one person's access taken away, both asked first ---
async function accessPage() {
  const room = `acc${Date.now().toString(36)}`;
  const device = async (phone) => page(phone, { ...chromes[2], ctx: (await chromes[2].browser('Target.createBrowserContext', {})).result.browserContextId });
  const [ann, bea, cal] = [await device(false), await device(true), await device(false)];
  for (const [p, name] of [[ann, 'ann'], [bea, 'bea']]) {
    await p.go(SITE);
    if (p === ann) await p.evaluate(`localStorage.theme = 'system'`), await p.go(`${SITE}/?system`);
    await join(p, room, name);
    await p.until(`return !!$('.composer textarea')`, 15000);
  }
  await click(ann, '[aria-label="More"]');
  await ann.until(`return $$('.sheet .rows button').some((b) => b.textContent.includes('Room settings'))`, 10000);
  await clickText(ann, '.sheet .rows button', 'Room settings');
  await ann.until(`return !!$('[data-section=access]')`);
  await click(ann, '[data-section=access]');
  const list = `($('.rs-list')?.textContent ?? '')`;
  check('Access: people are listed by name, a guest as one', await ann.until(`return ${list}.includes('bea (guest)')`, 10000), await ann.evaluate(`return ${list}`));
  const size = (w, h) => ann.send('Emulation.setDeviceMetricsOverride', { width: w, height: h, deviceScaleFactor: 1, mobile: false });
  for (const [theme, w, h] of [['dark', 1280, 800], ['light', 1280, 800], ['light', 940, 600], ['dark', 390, 844]]) {
    await size(w, h);
    await ann.send('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-color-scheme', value: theme }] });
    await ann.shot(`web-access-${theme}-${w}`);
  }
  await size(1280, 800);
  const question = `($('.question')?.textContent ?? '')`;
  await clickText(ann, '.rs-form button', 'Remove password');
  check('Access: removing the password asks first', await ann.until(`return ${question}.includes('People without access will need an invite.')`));
  await ann.shot('web-access-remove-password');
  await clickText(ann, '.question button', 'Remove password');
  await ann.until(`return !$('.question')`);
  await sleep(500); // the room's word on it
  await cal.go(SITE);
  await join(cal, room, 'cal');
  check('Access: without the password, a stranger needs an invite', await cal.until(`return $('.join-card')?.textContent.includes('invite-only')`, 15000));
  const back = async () => {
    await bea.go(SITE);
    await bea.until(`return !!$('.room-row')`, 15000);
    await click(bea, '.room-row');
  };
  await back();
  check('Access: …and someone with access still joins', await bea.until(`return !!$('.composer textarea')`, 15000));
  await click(ann, '[aria-label="Remove access for bea (guest)"]');
  check("Access: taking someone's access away asks first", await ann.until(`return ${question}.includes("Remove bea (guest)'s access?")`));
  await clickText(ann, '.question button', 'Remove access');
  check('Access: …and they leave the list', await ann.until(`return !${list}.includes('bea')`, 10000), await ann.evaluate(`return ${list}`));
  await back();
  check('Access: …and stay out', await bea.until(`return $('.join-card')?.textContent.includes('invite-only')`, 15000));
  for (const p of [ann, bea, cal]) await p.close();
}
async function inviteByWho() {
  const at = await accountsSite();
  const id = Date.now().toString(36);
  const [shared, den, attic] = [`shr${id}`, `den${id}`, `att${id}`];
  const fresh = async () => ({ ...chromes[2], ctx: (await chromes[2].browser('Target.createBrowserContext', {})).result.browserContextId });
  const beas = await fresh();
  const [ann, bea] = [await page(false, await fresh()), await page(true, beas)];
  const inRoom = (p, room) => p.until(`return !!$('.composer textarea') && localStorage.address === '${room}'`, 20000);
  const signUp = async (p, user) => {
    await p.go(at);
    await p.until(`return !!$('#account-open') && !$('.join-card button.primary')?.disabled`, 15000);
    await click(p, '#account-open');
    await p.until(`return $$('.acct-form').length === 1`);
    await clickText(p, '.sheet .segment button', 'Create account');
    await fill(p, '[aria-label=Username]', user);
    await fill(p, '[aria-label=Password]', 'a long enough pw 1');
    await p.evaluate(`$('.acct-form').requestSubmit()`);
    await p.until(`return !!$('[data-recovery]')`, 20000);
    await clickText(p, '.sheet button', 'I saved it');
    await p.until(`return /this one/.test($('.sheet')?.textContent ?? '')`, 10000);
    await p.key('Escape');
    await p.until(`return !$('.sheet')`);
  };
  await signUp(ann, `ann${id}`);
  for (const room of [den, attic, shared]) {
    await ann.go(`${at}/?${room}`);
    await ann.until(`return !!$('.join-card')`, 15000);
    await join(ann, room, 'ann');
    await inRoom(ann, room);
  }
  await bea.send('Page.addScriptToEvaluateOnNewDocument', { source: `Notification.permission = 'granted'` });
  await signUp(bea, `bea${id}`);
  await join(bea, shared, 'bea');
  await inRoom(bea, shared);
  const gus = client(shared, { port: AWR });
  await gus.join('gus', 'pf-web-test-pw');
  await gus.next('welcome');

  const type = (t) =>
    ann.evaluate(`const b = $('.composer textarea'); b.focus(); b.value = ${JSON.stringify(t)}; b.setSelectionRange(b.value.length, b.value.length); b.dispatchEvent(new Event('input', { bubbles: true })); b.dispatchEvent(new KeyboardEvent('keyup', { bubbles: true }))`);
  const go = () => ann.evaluate(`$('.composer textarea').closest('form').requestSubmit()`);
  const says = (t) => ann.until(`return ($('.toast')?.textContent ?? '').includes(${JSON.stringify(t)})`, 10000);
  const list = `($('#suggest')?.textContent ?? '')`;
  await type('/nope');
  await go();
  check('commands: an unknown one says so and stays in the box, never sent', (await says('Unknown command: /nope')) && (await ann.evaluate(`return $('.composer textarea').value === '/nope' && !$('.messages').textContent.includes('/nope')`)));
  await type('/invite b');
  check('commands: /invite suggests who is signed in', await ann.until(`return ${list}.trim() === 'bea'`, 10000), await ann.evaluate(`return ${list}`));
  await type('/invite bea ');
  check('commands: …then the rooms you may invite to', await ann.until(`return ${list}.includes('${den}') && ${list}.includes('${attic}')`, 10000), await ann.evaluate(`return ${list}`));
  await ann.shot('web-invite-command');
  await type('/invite zed');
  await go();
  check('invite: a name nobody here has says nothing about it', await says('Nobody by that name is in a room with you.'));
  await type(`/invite gus ${den}`);
  await go();
  check('invite: a guest gets a link instead, asked first', await ann.until(`return ($('.question')?.textContent ?? '').includes('gus is a guest')`));
  await clickText(ann, '.question button', 'Cancel');
  await type(`/invite bea ${den}`);
  await go();
  check('invite: it says they are invited', await says(`bea is invited to ${den}.`), await ann.evaluate(`return $('.toast')?.textContent`));
  check('invite: the invited person sees who and where, and nothing takes the focus', await bea.until(`const c = $('.invited'); return c?.textContent.includes('ann invites you to ${den}') && !c.contains(document.activeElement)`, 10000), await bea.evaluate(`return $('.invited')?.textContent`));
  check("invite: the command is in nobody's chat", await bea.evaluate(`return !$('.messages').textContent.includes('/invite')`));
  await bea.shot('web-invited-phone');
  const size = (w, h, mobile) => bea.send('Emulation.setDeviceMetricsOverride', { width: w, height: h, deviceScaleFactor: mobile ? 2 : 1, mobile });
  await size(940, 600, false);
  await bea.shot('web-invited-dark-940');
  const covers = `const c = $('.invited').getBoundingClientRect(), b = $('.composer').getBoundingClientRect(); return c.bottom <= b.top || c.top >= b.bottom`;
  check('invite: the card leaves the message box clear, wide and on a phone', (await bea.evaluate(covers)) && (await size(390, 844, true), await sleep(300), await bea.evaluate(covers)));
  await clickText(bea, '.invited button', 'Accept');
  check('invite: Accept joins with no password, on this same server', (await inRoom(bea, den)) && (await bea.evaluate(`return location.origin === '${at}' && !$('.invited') && !JSON.parse(localStorage.rooms).find((r) => r.address === '${den}').password`)));
  // the person card; bea's app only watches the shared room now (between leaving and watching it, they're off the list)
  const offered = `$$('[aria-label="Invite to"] button').map((b) => b.textContent.trim()).join()`;
  const openCard = `if (!$('[aria-label="Invite to"]')) $$('.people .person').find((x) => x.textContent.includes('bea'))?.click();`;
  check('invite: their card offers the rooms they are not in', await ann.until(`${openCard} return ${offered} === '${attic}'`, 20000), await ann.evaluate(`return ${offered}`));
  await ann.shot('web-invite-card');
  await bea.evaluate(`__notes.length = 0; document.hasFocus = () => false; dispatchEvent(new Event('blur'))`);
  await clickText(ann, '[aria-label="Invite to"] button', attic);
  check('invite: it reaches them in a room their app is only watching', await bea.until(`return $('.invited')?.textContent.includes('ann invites you to ${attic}')`, 15000));
  check('invite: with the tab in the background, a system notification too', await bea.until(`return __notes.some((n) => n.title === 'ann invites you to ${attic}') && !$('.toast-card')`), await bea.evaluate(`return JSON.stringify(__notes)`));
  await bea.evaluate(`document.hasFocus = () => true; dispatchEvent(new Event('focus'))`);
  await clickText(bea, '.invited button', 'Block invites from ann');
  await bea.until(`return !$('.invited')`);
  await type(`/invite bea ${attic}`);
  await go();
  await sleep(2500);
  check('invite: blocked, their invites show nothing', await bea.evaluate(`return !$('.invited')`));
  // one sent while they're away waits on the account server (#548)
  await bea.close();
  await ann.until(`return !$$('.people .person').some((x) => x.textContent.includes('bea')) && $('.people').textContent.includes('bea')`, 20000);
  await type(`/invite bea ${attic}`);
  await go();
  check('invite: someone away gets one that waits', await says(`bea is invited to ${attic}. They'll see it when they're back.`), await ann.evaluate(`return $('.toast')?.textContent`));
  const back = await page(true, beas);
  const settled = async () => {
    await back.go(at);
    await back.until(`return !!$('.join-card') && !$('.join-card button.primary')?.disabled`, 15000);
  };
  await settled();
  await sleep(2500);
  check('invite: it never shows from someone blocked', await back.evaluate(`return !$('.invited')`));
  await back.evaluate(`for (const k of Object.keys(localStorage).filter((k) => k.startsWith('inbox:'))) localStorage[k] = JSON.stringify({ ...JSON.parse(localStorage[k]), blocked: {} })`);
  await settled();
  check('invite: back again, it is there on the join screen', await back.until(`return $('.invited')?.textContent.includes('ann invites you to ${attic}')`, 10000));
  await back.shot('web-invite-waited-phone');
  await clickText(back, '.invited button', 'Accept');
  check('invite: accepting the one that waited joins with no password', await inRoom(back, attic));
  await sleep(1000);
  await settled();
  await sleep(2500);
  check('invite: answered, it is gone', await back.evaluate(`return !$('.invited')`));
  gus.ws.close();
  for (const p of [ann, back]) await p.close();
}
// Settings is a window of sections (today's): pick one by its button in the list
async function section(p, k) {
  await p.until(`return !!$('.set-items [data-section=${k}]')`);
  await p.evaluate(`$('.set-items [data-section=${k}]').click()`);
}

async function recording() {
  const room = `rec${Date.now().toString(36)}`;
  const r = await page(false, chromes[2]);
  await r.send('Page.addScriptToEvaluateOnNewDocument', { source: LOOPBACK });
  await r.go(SITE);
  await join(r, room, 'rio');
  await r.until(`return !!$('.composer textarea')`, 15000);
  const sam = client(room, { port: WR });
  await sam.join('sam', 'pf-web-test-pw');
  const { jamKey } = await sam.next('welcome');
  await sam.send({ t: 'jam', do: 'new', name: 'Demo tape', bpm: 120 });
  const id = (await sam.next('jamSong')).song.id;
  await sam.send({ t: 'jam', do: 'open', song: id });
  await sam.next('jamSong');
  await clickText(r, '.sidebar .chan', 'Jam room');
  await r.until(`return /Demo tape/.test($('.songs')?.textContent)`, 10000);
  await clickText(r, '.song-row', 'Demo tape');
  await r.until(`return !!$('.main .song .transport')`, 10000);
  const button = (name) => clickText(r, '.recorder .chip', name);
  const status = () => r.evaluate(`return $('.recorder')?.textContent`);
  await button('Record a new track');
  check('record: the first arm asks for headphones, once', await r.until(`return /Wear headphones/.test($('dialog')?.textContent ?? '')`), await status());
  await clickText(r, 'dialog button', 'Got it');
  await r.until(`return !$('dialog[open]')`);
  await button('Measure latency');
  const measured = await r.until(`return +localStorage.jamWebLatency || 0`, 10000);
  check('record: tap-to-measure hears its clicks back (80 ms of loop)', measured > 0.079 && measured < 0.082, `${measured} ${await status()}`);
  await click(r, '.transport [aria-label="Click"]');
  const take = async () => {
    await button('Record');
    check('record: recording after the count-in starts, on the record lock', await r.until(`return /Stop/.test($('.rec-button').textContent)`, 10000), await status());
    await sleep(5000); // a 2 s bar of count-in, then 3 s
    await button('Stop');
  };
  await take();
  const gum = await r.evaluate(`return JSON.stringify(__gum.audio)`);
  check('record: the mic is asked with echo cancellation, noise suppression and AGC off', /"echoCancellation":false,"noiseSuppression":false,"autoGainControl":false/.test(gum), gum);
  // the room's clip: what sam gets
  const clipsNow = async (test) => {
    for (;;) {
      const { song } = await sam.next('jamSong');
      const c = song.tracks.flatMap((t) => t.clips);
      if (test(c)) return { song, clip: c[0] };
    }
  };
  const first = await clipsNow((c) => c.length === 1);
  const { clip } = first;
  check('record: the take lands on a new track at bar 1 for everyone, about 3 s long', clip.start === 0 && clip.length > 96000 && clip.length < 240000, JSON.stringify(clip));
  // where each metronome click sits in the take against the beat it was played on (a beat is 24000 samples)
  const off = async (c) => {
    const wav = Buffer.from(await (await fetch(`${SITE}/room/${room}/jam/blob/${c.blob}?key=${jamKey}`)).arrayBuffer());
    const out = [];
    for (let i = c.in, last = -Infinity; i < Math.min(c.in + c.length, (wav.length - 44) / 3); i++) {
      if (Math.abs(wav.readIntLE(44 + i * 3, 3)) < 0.02 * 8388607) continue;
      const at = c.start + i - c.in;
      if (i - last > 12000 && i - c.in > 100) out.push((at - Math.round(at / 24000) * 24000) / 48);
      last = i;
    }
    return out;
  };
  const errors = await off(clip);
  const worst = Math.max(...errors.map(Math.abs));
  check('record: every click lands within 1 ms of its beat (measured latency)', errors.length >= 4 && worst < 1, `${errors.length} clicks, ms: ${errors.map((e) => e.toFixed(2)).join(' ')}`);
  console.log(`     placement error: ${errors.length} clicks, worst ${worst.toFixed(2)} ms, mean ${(errors.reduce((x, y) => x + y, 0) / errors.length).toFixed(2)} ms; measured round trip ${(measured * 1000).toFixed(1)} ms`);

  await r.shot('web-record-take');
  // letters on the accent (avatars, the room's tile), in every theme and with every accent
  await click(r, '.me-row [aria-label="Settings"]');
  await section(r, 'appearance');
  await r.until(`return !!$('dialog .theme-chip')`);
  const low = await r.evaluate(`const lum = (c) => { const [r, g, b] = c.match(/[0-9.]+/g).slice(0, 3).map((n) => n / 255).map((n) => (n <= 0.04045 ? n / 12.92 : ((n + 0.055) / 1.055) ** 2.4)); return 0.2126 * r + 0.7152 * g + 0.0722 * b; };
    const tick = () => new Promise((f) => setTimeout(f, 250)), out = [];
    const accents = () => $$('dialog [aria-label="Accent colour"] button');
    for (let t = 0; t < $$('dialog .theme-chip').length; t++) for (let a = 0; a < accents().length; a++) {
      $$('dialog .theme-chip')[t].click(); accents()[a].click(); await tick();
      for (const s of ['.avatar', '.room-icon.here']) { const e = getComputedStyle($(s)), x = lum(e.color), y = lum(e.backgroundColor), n = (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05); if (n < 4.5) out.push($$('dialog .theme-chip')[t].textContent.trim() + '/' + a + ' ' + s + ' ' + n.toFixed(2)); }
    }
    accents()[0].click(); $$('dialog .theme-chip').find((b) => b.textContent.trim() === 'Light').click(); await tick();
    return out.join(', ');`);
  check('letters on the accent read at 4.5:1 or more in every theme and with every accent', low === '', low);
  await r.key('Escape');
  await r.until(`return !$('dialog[open]')`);
  await r.shot('web-record-take-light');
  await click(r, '.me-row [aria-label="Settings"]');
  await section(r, 'appearance');
  await r.until(`return !!$('dialog .theme-chip')`);
  await r.evaluate(`$$('dialog .theme-chip')[0].click()`);
  await r.key('Escape');
  await r.until(`return !$('dialog[open]')`);
  // never lose a take: the upload fails, the page reloads, and it is still there to send
  const intoSong = async (p) => {
    await p.until(`return !!$('.composer textarea')`, 15000);
    await clickText(p, '.sidebar .chan', 'Jam room');
    await p.until(`return /Demo tape/.test($('.songs')?.textContent)`, 10000);
    await clickText(p, '.song-row', 'Demo tape');
    await p.until(`return !!$('.main .song .transport')`, 10000);
  };
  const arm = (p) => p.evaluate(`$('.track .lamp.arm').click()`);
  const pending = (p) => p.evaluate(`return [...$$('.recorder .pending')].map((e) => e.textContent).join()`);
  await arm(r);
  await r.evaluate(`const f = fetch; window.fetch = (u, o) => (o?.method === 'POST' && String(u).includes('/jam/') ? Promise.reject(new TypeError('offline')) : f(u, o))`);
  await take();
  check('record: a failed upload keeps the take, with Try again, Save and Discard', await r.until(`return /isn't in the room yet: Couldn't reach the room/.test($('.pending')?.textContent ?? '') && ['Try again', 'Save file', 'Discard'].every((w) => $$('.pending .chip').some((c) => c.textContent.trim() === w))`, 10000), await status());
  await r.shot('web-record-failed');
  await r.go(SITE);
  await join(r, room, 'rio');
  await intoSong(r);
  check('…and it is still there after a reload', /isn't in the room yet/.test((await r.until(`return $('.pending')?.textContent`, 10000)) ?? ''), await pending(r));
  await r.evaluate(`window.__dl = []; const c = HTMLAnchorElement.prototype.click; HTMLAnchorElement.prototype.click = function () { if (this.download) return void __dl.push(this.download); return c.call(this); }`);
  await clickText(r, '.pending .chip', 'Save file');
  const saved = await r.until(`return __dl[0]`);
  check('…Save file gives it as a WAV', /^Demo tape .*\.wav$/.test(saved), saved);
  await clickText(r, '.pending .chip', 'Try again');
  const second = await clipsNow((c) => c.some((x) => x.lanes?.length === 2));
  check('…Try again lands it over the first take, in its take folder, and the card goes', second.song.tracks[0].clips.length === 1 && (await r.until(`return !$('.pending')`, 10000)), JSON.stringify(second.clip));
  // the page closes in the middle of a take
  await arm(r);
  await button('Record');
  await r.until(`return /Stop/.test($('.rec-button')?.textContent)`, 10000);
  await sleep(4000);
  await r.close();
  const back = await page(false, chromes[2]);
  await back.go(SITE);
  await join(back, room, 'rio');
  await intoSong(back);
  check('record: a page closed mid-take still has what was recorded', await back.until(`return /isn't in the room yet/.test($('.pending')?.textContent ?? '')`, 10000), await pending(back));
  await clickText(back, '.pending .chip', 'Try again');
  const third = await clipsNow((c) => c.some((x) => x.lanes?.length === 3));
  check('…and it lands', third.clip.lanes[2].length > 24000, JSON.stringify(third.clip.lanes));
  await back.shot('web-record-takes');
  // leaving the song mid-take keeps it too
  await arm(back);
  await clickText(back, '.recorder .chip', 'Record');
  await back.until(`return /Stop/.test($('.rec-button')?.textContent)`, 10000);
  await sleep(3500);
  await click(back, '[aria-label="Back to songs"]');
  await clipsNow((c) => c.some((x) => x.lanes?.length === 4));
  check('record: leaving the song mid-take stops it and sends it', true);
  // starting and failing: in a call, with takes that can be made slow or not come at all
  const q = await page(false, chromes[2]);
  await q.send('Page.addScriptToEvaluateOnNewDocument', { source: LOOPBACK });
  const fresh = async (blobs) => {
    await q.go(SITE);
    await join(q, room, 'max');
    await q.until(`return !!$('.composer textarea')`, 15000);
    await q.evaluate(`const f = fetch; window.__post = 1; window.fetch = async (u, o) => {
      if (String(u).includes('/jam/blob/')) { if (${JSON.stringify(blobs)} === 'once' && !window.__once) return (window.__once = String(u)), new Response('', { status: 500 }); if (window.__once === String(u)) window.__again = 1; if (${JSON.stringify(blobs)} === 'fail') return new Response('', { status: 500 }); if (${JSON.stringify(blobs)} === 'slow') { window.__slow = (window.__slow || 0) + 1; await new Promise((r) => setTimeout(r, 4000)); window.__slow--; } }
      if (o?.method === 'POST' && String(u).includes('/jam/') && !window.__post) throw new TypeError('offline');
      return f(u, o); }`);
    await q.evaluate(`window.__call = 1`); // the call's mic is Chrome's fake device
    await clickText(q, '.sidebar .chan', 'Lounge');
    await q.until(`return $$('.main button').some((b) => b.textContent.includes('Join'))`, 5000);
    await clickText(q, '.main button', 'Join');
    check('record: (fixture) in the call', await q.until(`return !!$('.voice-bar')`, 10000), await q.evaluate(`return $('.sidebar').textContent`));
    await sleep(1500);
    await q.evaluate(`window.__call = 0`);
    await clickText(q, '.sidebar .chan', 'Jam room');
    await q.until(`return /Demo tape/.test($('.songs')?.textContent)`, 10000);
    await clickText(q, '.song-row', 'Demo tape');
    await q.until(`return !!$('.track .lamp.arm')`, 10000);
    await arm(q);
  };
  const muted = () => q.evaluate(`return !!$('.me-row [aria-label="Unmute"]')`);
  const recording_ = () => q.until(`return /Stop/.test($('.rec-button')?.textContent)`, 10000);
  await fresh('fail');
  await q.evaluate(`window.__lag = 1500`);
  await clickText(q, '.recorder .chip', 'Record');
  await q.until(`return !!window.__gum && !$('.rec-button')?.disabled && /didn't download/.test($('.recorder')?.textContent)`, 30000);
  await sleep(3000); // the mute's late echo arrives
  check('record: a start that fails leaves your mic in the call as it was', await q.until(`return !$('.me-row [aria-label="Unmute"]')`, 30000), await q.evaluate(`return document.visibilityState + ' ' + $('.rec-button')?.textContent + ' ' + $('.recorder')?.textContent`));
  await fresh('');
  await q.evaluate(`window.__lag = 1500`);
  await clickText(q, '.recorder .chip', 'Record');
  await recording_();
  check('record: a take mutes you in the call', await q.until(`return !!$('.me-row [aria-label="Unmute"]')`, 5000));
  await sleep(3500);
  await clickText(q, '.recorder .chip', 'Stop');
  check('…and its end unmutes you', await q.until(`return !!$('.me-row [aria-label="Mute"]')`, 30000), await q.evaluate(`return $('.rec-button')?.textContent + ' | ' + $('.recorder')?.textContent`)); // the take's last chunks are kept first
  await q.until(`return !$('.pending') && !$('.rec-button')?.disabled`, 10000);
  await clickText(q, '.recorder .chip', 'Record');
  await recording_();
  await q.until(`return !!$('.me-row [aria-label="Unmute"]')`, 5000);
  await q.evaluate(`$('.me-row [aria-label="Unmute"]').click()`);
  await q.until(`return !!$('.me-row [aria-label="Mute"]')`, 5000);
  await q.evaluate(`$('.me-row [aria-label="Mute"]').click()`);
  await sleep(3000);
  await clickText(q, '.recorder .chip', 'Stop');
  await sleep(1500);
  check('record: unmuted and muted again by hand mid-take, you stay muted after it', await muted());
  await q.evaluate(`$('.me-row [aria-label="Unmute"]').click()`);
  // one 500 for a take is tried again
  await q.until(`return !$('.pending') && !$('.rec-button')?.disabled`, 30000); // the last take is in the room before the reload
  await fresh('once');
  check('record: a take that answers 500 once still downloads', await q.until(`return window.__again === 1 && !!$('.lane .region svg path') && !/didn't download/.test($('.song')?.textContent)`, 30000), await q.evaluate(`return window.__again + ' ' + $('.song')?.textContent.slice(0, 200)`));
  // out of the call mid-take, and back in
  await q.until(`return !$('.pending') && !$('.rec-button')?.disabled`, 10000);
  await clickText(q, '.recorder .chip', 'Record');
  await recording_();
  await sleep(3000);
  await q.evaluate(`$('[aria-label="Leave voice"]').click()`);
  await sleep(1000);
  await clickText(q, '.recorder .chip', 'Stop');
  await sleep(1500);
  await q.evaluate(`window.__call = 1`);
  await clickText(q, '.sidebar .chan', 'Lounge');
  await q.until(`return $$('.main button').some((b) => b.textContent.includes('Join'))`, 5000);
  await clickText(q, '.main button', 'Join');
  await q.until(`return !!$('.voice-bar')`, 10000);
  await sleep(2500);
  check('record: leaving the call mid-take and joining again, you are not left muted', !(await muted()));
  // the mic goes away while the takes are still coming
  await fresh('slow');
  await clickText(q, '.recorder .chip', 'Record');
  await q.until(`return !!window.__take && $('.rec-button')?.disabled`, 5000);
  await sleep(1000);
  await q.evaluate(`__take.getAudioTracks()[0].dispatchEvent(new Event('ended'))`);
  await q.until(`return window.__slow === 0`, 30000);
  await sleep(3000);
  const loop = await q.evaluate(`const b = $('.transport [aria-label="Loop"]'), was = b.getAttribute('aria-pressed'); b.click(); await new Promise((r) => setTimeout(r, 200)); const now = b.getAttribute('aria-pressed'); b.click(); return was !== now`);
  check('record: a take stopped while it starts leaves the song stopped and the transport working', loop && (await q.evaluate(`return !!$('.transport [aria-label="Play"]') && /mic went away/.test($('.recorder').textContent)`)), `loop toggles: ${loop}, ${await q.evaluate(`return $('.recorder').textContent`)}, ${await q.evaluate(`return $('.transport .primary').getAttribute('aria-label') + ' at ' + $('.clock').textContent`)}`);
  // one chunk the browser won't keep: what is kept ends there, with no hole
  await fresh('');
  await q.evaluate(`window.__post = 0; window.__failed = 0; const put = IDBObjectStore.prototype.put; IDBObjectStore.prototype.put = function (v, ...a) { if (this.name === 'chunks' && window.__fail && !__failed++) { window.__id = v.id; window.__n = v.n; throw new DOMException('full', 'QuotaExceededError'); } return put.call(this, v, ...a); }`);
  await clickText(q, '.recorder .chip', 'Record');
  await recording_();
  await sleep(4000); // past the one-bar count-in: a take with nothing after it is dropped, rightly
  await q.evaluate(`window.__fail = 1`);
  const stored = `const db = await new Promise((r) => { const o = indexedDB.open('pf-takes'); o.onsuccess = () => r(o.result); });
    const all = (s) => new Promise((r) => { const q = db.transaction(s).objectStore(s).getAll(); q.onsuccess = () => r(q.result); });
    const take = (await all('takes')).find((t) => t.id === window.__id), c = (await all('chunks')).filter((x) => x.id === window.__id);`;
  await q.until(`${stored} return !!take?.why`, 30000);
  const kept = await q.evaluate(`${stored} return { failed: window.__n, why: take?.why, ns: c.map((x) => x.n).join(), stored: c.reduce((n, x) => n + x.pcm.length, 0), frames: take?.frames };`);
  check('record: after a chunk fails to be kept nothing more is stored, and the take counts only what is', kept.failed > 0 && kept.ns === [...Array(kept.failed).keys()].join() && kept.frames === kept.stored, JSON.stringify(kept));
  await clickText(q, '.pending .chip', 'Discard');
  await clickText(q, '.question button', 'Discard');
  await q.close();
  // a phone: the same R and Record, finger-sized
  const ph = await page(true, chromes[2]);
  await ph.go(SITE);
  await join(ph, room, 'pip');
  await ph.until(`return !!$('.tabs')`, 15000);
  await ph.tap('.tabs .tab:nth-child(3)');
  await ph.until(`return /Demo tape/.test($('.songs')?.textContent)`, 10000);
  await clickText(ph, '.song-row', 'Demo tape');
  await ph.until(`return !!$('.track .lamp.arm')`, 10000);
  await click(ph, '.track .lamp.arm');
  check('record: a phone has the R and the Record strip, finger-sized, without sideways scroll', await ph.until(`const b = (s) => $(s).getBoundingClientRect(); return b('.track .lamp.arm').height >= 44 && b('.track .lamp.arm').width >= 44 && b('.track .keys .solo').right <= b('.track .head').right && $$('.recorder .chip').every((x) => x.getBoundingClientRect().height >= 44) && document.documentElement.scrollWidth <= innerWidth`), await ph.evaluate(`return $('.recorder')?.textContent`));
  await ph.shot('web-record-phone');
  await ph.evaluate(`localStorage.theme = 'light'`);
  await ph.go(SITE);
  await ph.until(`return !!$('.tabs') || !!$('.join-card')`, 15000);
  if (await ph.evaluate(`return !!$('.join-card')`)) await join(ph, room, 'pip');
  await ph.until(`return !!$('.tabs')`, 15000);
  await ph.tap('.tabs .tab:nth-child(3)');
  await ph.until(`return /Demo tape/.test($('.songs')?.textContent)`, 10000);
  await clickText(ph, '.song-row', 'Demo tape');
  await ph.until(`return !!$('.track .lamp.arm')`, 10000);
  await click(ph, '.track .lamp.arm');
  await ph.shot('web-record-phone-light');
  await ph.close();
  await back.close();
}
// --- A song's chat and jam voice under it (#631), and notes pinned to a track (#836) ---
async function songsAndNotes() {
  const room = `tree${Date.now().toString(36)}`;
  const enter = async (p, name, theme) => {
    await p.go(SITE);
    await p.evaluate(theme ? `localStorage.theme = ${JSON.stringify(theme)}` : `delete localStorage.theme`);
    await p.go(SITE);
    await p.until(`return !!$('.join-card') || !!$('.composer textarea')`, 15000);
    if (await p.evaluate(`return !!$('.join-card')`)) await join(p, room, name);
    await p.until(`return !!$('.composer textarea')`, 15000);
  };
  const r = await page(false, chromes[2]);
  await enter(r, 'rio');
  const sam = client(room, { port: WR });
  await sam.join('sam', 'pf-web-test-pw');
  await sam.next('welcome');
  const made = async (name) => {
    await sam.send({ t: 'jam', do: 'new', name, bpm: 120 });
    return (await sam.next('jamSong')).song.id;
  };
  const demo = await made('Demo tape'),
    night = await made('Night drive'),
    sunday = await made('Sunday set');
  // a 2 s take that starts at 2 s on Demo tape
  await sam.send({ t: 'jam', do: 'open', song: demo });
  await sam.next('jamSong');
  const wav = Buffer.alloc(44 + 192000);
  wav.write('RIFF');
  wav.writeUInt32LE(wav.length - 8, 4);
  wav.write('WAVEfmt ', 8);
  wav.writeUInt32LE(16, 16);
  wav.writeUInt16LE(1, 20);
  wav.writeUInt16LE(1, 22);
  wav.writeUInt32LE(48000, 24);
  wav.writeUInt32LE(96000, 28);
  wav.writeUInt16LE(2, 32);
  wav.writeUInt16LE(16, 34);
  wav.write('data', 36);
  wav.writeUInt32LE(192000, 40);
  await sam.send({ t: 'jam', do: 'upload', song: demo, ext: 'wav', size: wav.length, name: 'Keys', start: 96000, in: 0, length: 96000, req: 1 });
  const { ticket } = await sam.next('jamTicket');
  await fetch(`${SITE}/room/${room}/jam/${ticket}`, { method: 'POST', body: wav });
  let song;
  do song = (await sam.next('jamSong')).song;
  while (!song.tracks[0]?.clips.length);
  const [track] = song.tracks,
    [clip] = track.clips;
  await sam.send({ t: 'voice', joined: true, channel: `jam:${night}` });
  await sam.send({ t: 'chat', channel: `jam:${sunday}`, text: 'set list is up @rio' });

  const row = (kind, id) => `$('[data-row="${kind}:${id}"]')`;
  const open = (p, id) => p.evaluate(`return ${row('song', id)}?.getAttribute('aria-expanded')`);
  const setOpen = async (p, id, want) => ((await open(p, id)) !== String(want) && (await click(p, `[data-node="${id}"] .fold`)), sleep(100));
  await r.until(`return ${row('voice', night)} && $('[data-node="${night}"] .in-voice-list li')`, 15000);
  check('song tree: the songs are under Jams, with a song somebody is jamming in open and the others closed', (await open(r, night)) === 'true' && (await open(r, demo)) === 'false' && (await open(r, sunday)) === 'false', await r.evaluate(`return $('.song-tree')?.textContent ?? 'no tree'`));
  check('song tree: who is in a song’s voice is listed under it', await r.evaluate(`return /sam/.test($('[data-node="${night}"] .song-people')?.textContent ?? '')`));
  check('song tree: a closed song with an unread chat shows your @-count', await r.until(`return ${row('song', sunday)}.querySelector('.badge')?.textContent === '1' && ${row('song', sunday)}.classList.contains('unread')`, 10000), await r.evaluate(`return ${row('song', sunday)}.outerHTML`));
  // the keyboard: one Tab stop, the arrows as a tree
  const press = (k) => r.evaluate(`document.activeElement.dispatchEvent(new KeyboardEvent('keydown', { key: '${k}', bubbles: true, cancelable: true }))`);
  const focused = () => r.evaluate(`return document.activeElement.dataset.row`);
  check('song tree: it is one Tab stop', (await r.evaluate(`return $$('.song-tree [role=treeitem][tabindex="0"]').length === 1 && $$('.song-tree .fold').every((b) => b.tabIndex === -1)`)) === true);
  const first = await r.evaluate(`return $('.song-tree [role=treeitem]').dataset.row.split(':')[1]`);
  await r.evaluate(`$('.song-tree [role=treeitem]').focus()`);
  const walked = [];
  const step = async (k) => (await press(k), await sleep(150), walked.push(`${k}:${await focused()}:${await open(r, first)}`));
  const before = await open(r, first);
  if (before === 'true') await step('ArrowLeft');
  walked.length = 0;
  for (const k of ['ArrowRight', 'ArrowRight', 'ArrowLeft', 'ArrowLeft', 'ArrowDown', 'ArrowUp']) await step(k);
  const [s0, c0] = [`song:${first}`, `chat:${first}`];
  check('song tree: Right opens a song then goes into it, Left goes back up then closes it, Up and Down move', walked[0] === `ArrowRight:${s0}:true` && walked[1] === `ArrowRight:${c0}:true` && walked[2] === `ArrowLeft:${s0}:true` && walked[3] === `ArrowLeft:${s0}:false` && !walked[4].includes(s0) && walked[5] === `ArrowUp:${s0}:false`, walked.join(' '));
  // closed by hand stays closed, on this device
  await click(r, `[data-node="${night}"] .fold`);
  await enter(r, 'rio');
  await r.until(`return !!${row('song', night)}`, 15000);
  await sleep(500);
  check('song tree: a song closed by hand stays closed after a reload, and says how many are in its voice', (await open(r, night)) === 'false' && (await r.evaluate(`return ${row('song', night)}.querySelector('.in-count')?.textContent.trim()`)) === '1', await r.evaluate(`return ${row('song', night)}.outerHTML`));
  await click(r, `[data-node="${night}"] .fold`);
  await click(r, `[data-node="${demo}"] .fold`);
  await r.until(`return !!${row('voice', demo)}`);
  await r.evaluate(`${row('voice', demo)}.click()`);
  check('song tree: Jam voice joins the song’s voice from the sidebar, without opening the song', await r.until(`return /rio/.test($('[data-node="${demo}"] .song-people')?.textContent ?? '') && ${row('voice', demo)}.getAttribute('aria-label') === 'Leave Demo tape jam voice' && !$('.main .song')`, 10000), await r.evaluate(`return $('[data-node="${demo}"]').textContent`));
  await r.evaluate(`${row('voice', demo)}.click()`);
  check('song tree: …and leaves it', await r.until(`return !/rio/.test($('[data-node="${demo}"] .song-people')?.textContent ?? '') && !$('.voice-bar')`, 10000));
  // notes: on the region, on the track, on the whole song, a range on the track, and two close together
  const note = (n) => sam.send({ t: 'jam', do: 'comment', song: demo, ...n });
  await note({ at: 144000, track: track.id, clip: clip.id, text: 'late on the two' });
  await note({ at: 24000, track: track.id, len: 24000, text: 'quiet here' });
  await note({ at: 288000, text: 'ending drags' });
  await note({ at: 240000, track: track.id, text: 'nice fill' });
  await note({ at: 240500, track: track.id, text: 'agreed @rio' });
  await setOpen(r, sunday, true);
  await r.until(`return !!${row('chat', sunday)}`);
  await r.evaluate(`${row('chat', sunday)}.click()`);
  // each part waited for on its own (a CI runner is slow: the song, its chat and the read receipt each cross the room), so a failure says which
  const chatParts = {
    'the song': `$('.main .song h2')?.textContent === 'Sunday set'`,
    'its chat': `/set list is up/.test($('.song-chat')?.textContent)`,
    'the box focused': `document.activeElement === $('.song-chat input')`,
    'read': `!${row('chat', sunday)}.querySelector('.badge, .song-dot')`
  };
  const missing = [];
  for (const [part, js] of Object.entries(chatParts)) if (!(await r.until(`return ${js}`, 30000))) missing.push(part);
  check('song tree: Chat opens the song at its chat, ready to type, and reads it', !missing.length, `missing: ${missing}`);
  await r.evaluate(`${row('song', demo)}.click()`);
  await r.until(`return $('.main .song h2')?.textContent === 'Demo tape' && $$('.lane .pin').length === 3`, 15000);
  await clickText(r, '.side-tabs button', 'Notes');
  await r.until(`return !!$('.notes .note')`);
  await click(r, '[aria-label="Zoom in"]'); // beside the panel, bar 1's two pins would be one
  await r.until(`return $$('.lane .pin').length === 3`);
  const marks = () =>
    r.evaluate(`const lane = $('.lane').getBoundingClientRect(), px = $('.region').getBoundingClientRect(), at = (e) => e.getBoundingClientRect();
      return { pins: $$('.lane .pin').map((p) => ({ x: at(p).x + at(p).width / 2 - lane.x, w: at(p).width, h: at(p).height, label: p.getAttribute('aria-label') })), per: (px.x - lane.x) / 2, flags: $$('.flag').map((f) => f.getAttribute('aria-label')), laneBands: $$('.lane-band').length, bands: $$('.band').length }`);
  const drawnAs = await marks();
  const late = drawnAs.pins.find((p) => /late on the two/.test(p.label));
  check('notes: a region’s and a track’s notes are pins in the lane at their time; one for the whole song stays a ruler flag', Math.abs(late.x - 3 * drawnAs.per) < 2 && /on Keys at bar 2/.test(late.label) && drawnAs.flags.length === 1 && /ending drags/.test(drawnAs.flags[0]), JSON.stringify(drawnAs));
  check('notes: a range note shades its own lane, and pins too close are one with a count, 44 px', drawnAs.laneBands === 1 && drawnAs.bands === 0 && drawnAs.pins.some((p) => p.label.startsWith('2 notes on Keys')) && drawnAs.pins.every((p) => p.w >= 44 && p.h >= 44), JSON.stringify(drawnAs));
  check('notes: the list names the track', await r.evaluate(`return $$('.note').some((n) => /late on the two/.test(n.textContent) && /· Keys/.test(n.textContent)) && $$('.note').some((n) => /ending drags/.test(n.textContent) && !/· Keys/.test(n.textContent))`));
  // the region moves: its note goes with it, the track's notes stay
  await sam.send({ t: 'jam', do: 'clip', song: demo, track: track.id, clip: clip.id, start: 48000 });
  const moved = await r.until(`const lane = $('.lane').getBoundingClientRect(), p = $('.pin[aria-label*="late on the two"]')?.getBoundingClientRect(), g = $('.region').getBoundingClientRect(); return !!p && Math.abs((p.x + p.width / 2 - lane.x) - (g.x - lane.x) * 2) < 2`, 10000);
  check('notes: a region’s note follows the region', moved, JSON.stringify(await marks()));
  await click(r, '.pin[aria-label*="late on the two"]');
  check('notes: a tap on a pin opens its note with its actions', await r.until(`const d = $('dialog'); return !!d && /late on the two/.test(d.textContent) && ['Jump', 'Reply', 'Resolve', 'Share', 'Edit', 'Delete'].every((w) => [...d.querySelectorAll('.chip')].some((b) => b.textContent.trim() === w))`), await r.evaluate(`return $('dialog')?.textContent ?? 'no sheet'`));
  check('with a mouse a note card\'s actions fit one row, its targets 32 px', await r.evaluate(`const b = [...$('dialog .chips-row').children].map((x) => x.getBoundingClientRect()); return new Set(b.map((q) => Math.round(q.top))).size === 1 && b.every((q) => q.height >= 31.5 && q.height < 44)`), await r.evaluate(`return [...$('dialog .chips-row').children].map((x) => Math.round(x.getBoundingClientRect().width) + 'x' + Math.round(x.getBoundingClientRect().height) + '@' + Math.round(x.getBoundingClientRect().top)).join()`));
  await r.shot('web-mouse-note');
  await r.send('Emulation.setDeviceMetricsOverride', { width: 1100, height: 800, deviceScaleFactor: 1, mobile: false });
  check('...and in a narrower window\'s side panel, all inside it', await r.until(`const d = $('dialog .chips-row'); const b = [...d.children].map((x) => x.getBoundingClientRect()); return new Set(b.map((q) => Math.round(q.top))).size === 1 && b.at(-1).right <= d.getBoundingClientRect().right + 0.5`));
  await r.send('Emulation.setDeviceMetricsOverride', { width: 1280, height: 800, deviceScaleFactor: 1, mobile: false });
  await clickText(r, 'dialog .chip', 'Reply');
  check('notes: Reply from a pin goes to the note box', await r.until(`return !$('dialog') && document.activeElement === $('.notes form input') && $('.notes form input').placeholder === 'Reply to the note'`), await r.evaluate(`return document.activeElement.outerHTML.slice(0, 120)`));
  await fill(r, '.notes form input', 'on it');
  await r.evaluate(`$('.notes form').requestSubmit()`);
  check('notes: …and the reply lands on that note', await r.until(`return $('.pin[aria-label*="late on the two"]').getAttribute('aria-label').includes('1 reply')`, 10000));
  await r.evaluate(`$$('.note button').find((b) => b.textContent.trim() === 'Reply').click()`);
  await r.until(`return $('.notes form input').placeholder === 'Reply to the note'`);
  await r.evaluate(`$('.notes form input').focus()`);
  await r.key('Escape');
  check('notes: Escape lets go of a reply', await r.until(`return $('.notes form input').placeholder !== 'Reply to the note'`));
  await r.evaluate(`$('.notes form input').blur()`);
  await setOpen(r, night, false);
  await setOpen(r, sunday, false);
  await sam.send({ t: 'chat', channel: `jam:${sunday}`, text: 'bring the capo @rio' });
  await r.until(`return !!${row('song', sunday)}.querySelector('.badge')`);
  await r.shot('web-631-desktop-dark');
  await setOpen(r, night, true);
  // Show notes off: nothing on the timeline but a note that names you; the count still says there are notes
  await click(r, '.show-notes');
  const hidden = await marks();
  check('show notes off: no pins, flags or shading but the note that names you, and the count stays', hidden.pins.length === 1 && /agreed @rio/.test(hidden.pins[0].label) && !hidden.flags.length && !hidden.laneBands && (await r.evaluate(`return $('.show-notes').textContent.trim() === 'Notes hidden · 5' && $('.show-notes').getAttribute('aria-pressed') === 'false'`)), JSON.stringify(hidden));
  await enter(r, 'rio');
  await r.until(`return !!${row('song', demo)}`, 15000);
  await r.evaluate(`${row('song', demo)}.click()`);
  await r.until(`return !!$('.main .show-notes') && !!$('.lane .pin')`, 15000);
  check('show notes off is remembered on this device', (await marks()).pins.length === 1);
  await sam.send({ t: 'chat', channel: 'general', text: `listen jam:${demo}@2` });
  await clickText(r, '.sidebar .chan', '# general');
  await r.until(`return $$('.msg .chip').some((c) => c.textContent.trim() === 'Open at bar 2')`, 10000);
  await r.evaluate(`$$('.msg .chip').find((c) => c.textContent.trim() === 'Open at bar 2').click()`);
  check('show notes off: a chat link to a bar still shows that bar’s notes', await r.until(`return $$('.lane .pin').some((p) => /late on the two/.test(p.getAttribute('aria-label')))`, 15000), JSON.stringify(await marks()));
  await click(r, '.show-notes');
  // pictures: the same, light
  await enter(r, 'rio', 'light');
  await r.until(`return !!${row('song', demo)}`, 15000);
  await r.evaluate(`${row('song', demo)}.click()`);
  await r.until(`return !!$('.main .lane .pin')`, 15000);
  await r.shot('web-631-desktop-light');
  await click(r, '.pin[aria-label^="2 notes"]');
  check('notes: a stack of pins opens them all', await r.until(`return $$('dialog .pin-note').length === 2`));
  await r.shot('web-836-desktop-light-stack');
  await r.close();
  // phones: the drawer and the pins, at 390 and 320 px, dark and light
  const ph = await page(true, chromes[2]);
  const fits = () => ph.evaluate(`${SETTLED}const small = [...$$('.song-tree button, .pin, .show-notes'), ...$$('dialog button')].filter((b) => { const q = b.getBoundingClientRect(); return q.width && (q.height < 44 || q.width < 44); }).map((b) => b.className + ' ' + Math.round(b.getBoundingClientRect().width) + 'x' + Math.round(b.getBoundingClientRect().height));
    const over = [...$$('.song-tree [role=treeitem]')].filter((e) => [...e.children].some((c) => c.getBoundingClientRect().right > e.getBoundingClientRect().right + 1)).length;
    return { small, over, wide: document.documentElement.scrollWidth - innerWidth }`);
  for (const [width, theme] of [[390, ''], [390, 'light'], [320, ''], [320, 'light']]) {
    const tag = `${width}-${theme || 'dark'}`;
    await ph.send('Emulation.setDeviceMetricsOverride', { width, height: width === 320 ? 640 : 844, deviceScaleFactor: 2, mobile: true });
    await enter(ph, 'pip', theme);
    await click(ph, '.menu-btn');
    await ph.until(`return !!${row('song', demo)}`, 15000);
    await setOpen(ph, demo, true);
    await setOpen(ph, night, false);
    await setOpen(ph, sunday, false);
    await sam.send({ t: 'chat', channel: `jam:${sunday}`, text: `bring the capo, ${tag} @pip` });
    await ph.until(`return !!${row('song', sunday)}.querySelector('.badge')`);
    await ph.evaluate(`$('.song-tree').scrollIntoView({ block: 'end' })`);
    const drawer = await fits();
    check(`phone ${tag}: the drawer nests chat and voice under each song, 44 px rows, nothing off the side`, !drawer.small.length && !drawer.over && drawer.wide <= 0 && (await ph.evaluate(`return !!${row('chat', demo)} && !!${row('voice', demo)}`)), JSON.stringify(drawer));
    await ph.shot(`web-631-phone-drawer-${tag}`);
    await ph.evaluate(`${row('song', demo)}.click()`);
    await ph.until(`return !!$('.song .lane .pin') && !$('.drawer.open')`, 15000);
    await ph.evaluate(`$('.timeline').scrollIntoView()`);
    await sleep(400);
    const lanes = await fits();
    check(`phone ${tag}: pins and Show notes are finger-sized and the page doesn't scroll sideways`, !lanes.small.length && lanes.wide <= 0, JSON.stringify(lanes));
    await ph.shot(`web-836-phone-pins-${tag}`);
    await ph.tap('.pin');
    await ph.until(`return !!$('dialog.sheet .pin-note')`);
    await sleep(400);
    const sheet = await fits();
    check(`phone ${tag}: a tap on a pin opens its note in a bottom sheet with 44 px actions`, !sheet.small.length && sheet.wide <= 0 && (await ph.evaluate(`return $('dialog.sheet').getBoundingClientRect().bottom >= innerHeight - 1`)), JSON.stringify(sheet));
    await ph.shot(`web-836-phone-note-${tag}`);
    await ph.key('Escape');
    await ph.until(`return !$('dialog')`);
  }
  await ph.close();
  await sam.send({ t: 'voice', joined: false });
}
// --- The open song on a computer: one header row, the timeline takes the height, notes and chat beside it (#1392) ---
// the read-only piano roll (#676): a MIDI region a friend made, opened by a tap, on a computer and a phone
async function pianoRoll() {
  for (const phone of [false, true]) {
    const room = `roll${Date.now().toString(36)}`;
    const p = await page(phone, chromes[2]);
    await p.go(SITE);
    await p.evaluate(`delete localStorage.rooms`);
    await p.go(SITE);
    await p.until(`return !!$('.join-card')`, 15000);
    await join(p, room, 'rio');
    await p.until(`return !!$('.composer textarea')`, 15000);
    const sam = client(room, { port: WR });
    await sam.join('sam', 'pf-web-test-pw');
    await sam.next('welcome');
    await sam.send({ t: 'jam', do: 'new', name: 'Grooves', bpm: 120 });
    const id = (await sam.next('jamSong')).song.id;
    // two bars of a rising line, the last note soft and far to the right
    const notes = [0, 480, 60, 127, 480, 480, 64, 90, 960, 480, 67, 90, 7200, 240, 72, 20];
    await sam.send({ t: 'jam', do: 'midi', song: id, name: 'Keys', sound: { kind: 'keys' }, start: 96000, length: 384000, notes });
    if (phone) {
      await p.until(`return $$('.tabs .tab').length === 4`);
      await p.tap('.tabs .tab:nth-child(3)');
      await p.until(`return $$('.songs button, [data-row]').length > 0`, 15000);
      await p.evaluate(`$$('button').find((b) => b.textContent.includes('Grooves')).click()`);
    } else {
      await p.until(`return !!$('[data-row="song:${id}"]')`, 15000);
      await p.evaluate(`$('[data-row="song:${id}"]').click()`);
    }
    const tag = phone ? 'phone' : 'computer';
    await p.until(`return !!$('.region .midi i')`, 15000);
    // the timeline is laid out for a guessed width until it is measured: tap once the region stays put
    await p.until(`const at = () => { const r = $('.region[role=button]').getBoundingClientRect(); return r.x + ',' + r.width; }, was = at(); await new Promise((r) => setTimeout(r, 200)); return at() === was`);
    // a failure says what the tap hit
    await p.evaluate(`window.__tap = []; for (const t of ['touchstart', 'touchend', 'touchcancel', 'click', 'contextmenu', 'scroll']) addEventListener(t, (e) => { const r = $('.region[role=button]')?.getBoundingClientRect(); __tap.push([Math.round(performance.now()), t, e.target.className ?? e.target.nodeName, r?.x | 0, r?.y | 0].join(' ')); }, true)`);
    await p.tap('.region[role=button]');
    const seen = `const r = $('.roll'); if (!r) return 'none'; const v = r.querySelector('.view').getBoundingClientRect(), n = [...r.querySelectorAll('.notes i')].map((i) => i.getBoundingClientRect()); return JSON.stringify([n.length, n.filter((q) => q.top >= v.top && q.bottom <= v.bottom && q.left < v.right).length, [...r.querySelectorAll('.ruler span')].map((s) => s.textContent).join(), [...r.querySelectorAll('.notes i')].map((i) => i.style.opacity.slice(0, 4)).join(), /Edit in the desktop app/.test(r.textContent), r.querySelectorAll('input, .notes button').length, document.documentElement.scrollWidth - innerWidth])`;
    check(`piano roll (${tag}): a tap on a MIDI region opens its notes in view, velocity as shade, the song's bar numbers, read only`, await p.until(`const got = (() => { ${seen} })(); if (got === 'none') return false; const [all, inView, bars, shade, says, controls, wide] = JSON.parse(got); return all === 4 && inView >= 3 && bars.startsWith('2,3') && shade.startsWith('1,0.81') && says && controls === 0 && wide <= 0`, 10000), await p.evaluate(seen));
    if (!(await p.evaluate(`return !!$('.roll')`))) {
      console.log(await p.evaluate(`return ['the tap', ...__tap, 'over it', $$('dialog, .toast, .toast-card').map((d) => d.textContent.slice(0, 80)).join()].join(' | ')`));
      await p.close();
      continue;
    }
    const width = `return $('.roll .notes i').getBoundingClientRect().width`;
    const before = await p.evaluate(width);
    if (phone) {
      const v = await p.evaluate(`const q = $('.roll .view').getBoundingClientRect(); return [q.x + q.width / 2, q.y + q.height / 2]`);
      const two = (type, d) => p.send('Input.dispatchTouchEvent', { type, touchPoints: type === 'touchEnd' ? [] : [{ x: v[0] - d, y: v[1], id: 1 }, { x: v[0] + d, y: v[1], id: 2 }] });
      await two('touchStart', 40);
      await two('touchMove', 80);
      await two('touchEnd', 80);
    } else await p.evaluate(`$('.roll .view').dispatchEvent(new WheelEvent('wheel', { ctrlKey: true, deltaY: -70, bubbles: true, cancelable: true }))`);
    check(`piano roll (${tag}): ${phone ? 'a pinch' : 'Ctrl + wheel'} zooms`, await p.until(`return $('.roll .notes i').getBoundingClientRect().width > ${before} * 1.7`, 3000), `${before} -> ${await p.evaluate(width)}`);
    // the playhead, seeked into the region
    await p.evaluate(`const h = $('.playhead'); for (let i = 0; i < 5; i++) h.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight', bubbles: true }))`);
    check(`piano roll (${tag}): the playhead shows in it`, await p.until(`return !!$('.roll .at') && parseFloat($('.roll .at').style.left) > 0`, 5000));
    await p.shot(`web-roll-${tag}`);
    await p.tap('.roll [aria-label="Close the piano roll"]');
    check(`piano roll (${tag}): × closes it`, await p.until(`return !$('.roll')`, 3000));
    await p.tap('.region[role=button]');
    await p.until(`return !!$('.roll')`, 3000);
    // a phone's track sheet, a computer's note field: their Escape, not the roll's
    if (phone) {
      await p.tap('.track-row');
      await p.until(`return !!$('dialog:modal')`, 3000);
    } else await p.evaluate(`$('.side .notes input').focus()`);
    await p.key('Escape');
    await sleep(300);
    check(`piano roll (${tag}): Escape in ${phone ? 'a sheet' : 'a text field'} leaves it open`, await p.evaluate(`return !!$('.roll') && !$('dialog:modal')`));
    await p.evaluate(`document.activeElement.blur()`);
    await p.key('Escape');
    check(`piano roll (${tag}): Escape closes it and the focus is back on the region`, await p.until(`return !$('.roll') && document.activeElement === $('.region[role=button]')`, 3000), await p.evaluate(`return document.activeElement.outerHTML.slice(0, 120)`));
    // nothing is bounced, so nothing can play: the length is the regions' all the same, and follows a new one
    const long = `return $$('.where').map((e) => e.textContent).join()`;
    const first = await p.until(`return $$('.where').some((e) => e.textContent.startsWith('0:10 long'))`, 3000);
    await sam.send({ t: 'jam', do: 'midi', song: id, name: 'Bass', sound: { kind: 'bass' }, start: 960000, length: 96000, notes: [] });
    check(`piano roll (${tag}): a song of unbounced MIDI says its real length`, first && (await p.until(`return $$('.where').some((e) => e.textContent.startsWith('0:22 long'))`, 5000)), await p.evaluate(long));
    await p.close();
  }
}

async function songWide() {
  const room = `wide${Date.now().toString(36)}`;
  const r = await page(false, chromes[2]);
  await r.go(SITE);
  await r.evaluate(`delete localStorage.theme; delete localStorage.jamSide; delete localStorage.jamHideNotes; delete localStorage.rooms`);
  await r.go(SITE);
  await r.until(`return !!$('.join-card')`, 15000);
  await join(r, room, 'rio');
  await r.until(`return !!$('.composer textarea')`, 15000);
  const sam = client(room, { port: WR });
  await sam.join('sam', 'pf-web-test-pw');
  await sam.next('welcome');
  await sam.send({ t: 'jam', do: 'new', name: 'Harbour lights', bpm: 120 });
  const id = (await sam.next('jamSong')).song.id;
  await sam.send({ t: 'jam', do: 'open', song: id });
  await sam.next('jamSong');
  const take = async (name, start, seconds, req) => {
    const size = seconds * 96000,
      wav = Buffer.alloc(44 + size);
    wav.write('RIFF');
    wav.writeUInt32LE(36 + size, 4);
    wav.write('WAVEfmt ', 8);
    [[16, 16, 4], [1, 20, 2], [1, 22, 2], [48000, 24, 4], [96000, 28, 4], [2, 32, 2], [16, 34, 2]].forEach(([v, at, n]) => wav.writeUIntLE(v, at, n));
    wav.write('data', 36);
    wav.writeUInt32LE(size, 40);
    for (let i = 0; i < size / 2; i++) wav.writeInt16LE(Math.round(Math.sin(i / 35) * 12000 * Math.abs(Math.sin(i / 9000))), 44 + 2 * i);
    await sam.send({ t: 'jam', do: 'upload', song: id, ext: 'wav', size: wav.length, name, start: start * 48000, in: 0, length: seconds * 48000, req });
    const { ticket } = await sam.next('jamTicket');
    await fetch(`${SITE}/room/${room}/jam/${ticket}`, { method: 'POST', body: wav });
    let song;
    do song = (await sam.next('jamSong')).song;
    while (song.tracks.length < req || !song.tracks.at(-1).clips.length);
    return song;
  };
  let song = await take('Drums', 0, 8, 1);
  await sam.send({ t: 'jam', do: 'comment', song: id, at: 96000, track: song.tracks[0].id, text: 'snare is late @rio' });
  await sam.send({ t: 'chat', channel: `jam:${id}`, text: 'take two tonight?' });
  const openSong = async (p) => {
    await p.until(`return !!$('[data-row="song:${id}"]')`, 15000);
    await p.evaluate(`$('[data-row="song:${id}"]').click()`);
    await p.until(`return !!$('.main .song .lane .region svg')`, 15000);
  };
  await openSong(r);
  // what the header and the page measure
  const read = (p) =>
    p.evaluate(`await new Promise((r) => setTimeout(r, 400));
      const box = (e) => e.getBoundingClientRect();
      const rows = []; for (const e of $$('.song .bar :is(button, h2, .lcd)')) { const q = box(e); if (!q.width || q.height < 2) continue; const mid = q.y + q.height / 2; if (!rows.some((y) => Math.abs(y - mid) < 22)) rows.push(mid); }
      const names = $$('.behind :is(h1, h2)').filter((e) => e.textContent.trim() === 'Harbour lights' && box(e).width).length;
      const jams = $('.main > .jams');
      const tl = box($('.timeline')), tracks = $$('.track').map(box);
      return { rows: rows.length, names, scrolls: document.scrollingElement.scrollHeight > innerHeight || (!!jams && jams.scrollHeight > jams.clientHeight + 1),
        seen: tracks.filter((t) => t.top >= tl.top && t.bottom <= tl.bottom + 1).length, tracks: tracks.length, ruler: box($('.ruler')).height, top: Math.round(box($('.ruler')).top), lanes: Math.round(tl.height),
        side: $('.side') ? [Math.round(box($('.side')).width), Math.round(box($('.side')).height), box($('.side')).left >= tl.right - 1 ? 'beside' : 'under', box($('.side')).bottom <= innerHeight + 1] : null,
        over: [$('.timeline'), $('.side .notes')].filter((e) => e && e.scrollWidth > e.clientWidth + 1).map((e) => e.className + ' ' + e.scrollWidth + '>' + e.clientWidth),
        wide: document.documentElement.scrollWidth - innerWidth }`);
  const size = (p, width, height, mobile = false) => p.send('Emulation.setDeviceMetricsOverride', { width, height, deviceScaleFactor: 1, mobile });
  const SIZES = [[1280, 800], [1440, 900], [1024, 768]];
  const pictures = async (p, tag, theme) => {
    for (const [w, h] of SIZES) {
      await size(p, w, h);
      await read(p);
      await p.shot(`web-wide-${w}x${h}-${tag}-${theme}`);
    }
  };
  await pictures(r, '1track', 'dark');
  const one = await read(r);
  await size(r, 1280, 800);
  check('wide: one track, the grid runs to the bottom under a thin ruler (no markers: no marker row)', one.ruler <= 40 && (await r.evaluate(`const g = $('.rest-lane').getBoundingClientRect(), t = $('.timeline').getBoundingClientRect(); return t.bottom - g.bottom < 20 && g.height > 200`)), JSON.stringify(await read(r)));
  song = await take('Bass', 0, 6, 2);
  song = await take('Rhythm guitar', 2, 6, 3);
  song = await take('Vocals', 4, 4, 4);
  await r.until(`return $$('.track .region svg').length === 4`, 15000);
  const at = await read(r);
  check('wide 1280×800: the name once, the header one row, and the page does not scroll', at.names === 1 && at.rows === 1 && !at.scrolls && !(await r.evaluate(`return !!$('.top .title')`)), JSON.stringify(at));
  check('wide 1280×800: all 4 tracks, the ruler, the transport and the notes panel are on screen', at.tracks === 4 && at.seen === 4 && at.top < 130 && at.side?.[0] === 320 && at.side[2] === 'beside' && at.side[3] === true && (await r.evaluate(`return !!$('.side .note') && !!$('.transport .lcd')`)), JSON.stringify(at));
  for (const [w, h, where] of [[1440, 900, 'beside'], [1024, 768, 'beside']]) {
    await size(r, w, h);
    await r.until(`const t = $('.timeline'); return t.scrollWidth <= t.clientWidth + 1`, 15000);
    const m = await read(r);
    const seen = await r.evaluate(`return document.visibilityState`);
    check(`wide ${w}×${h}: at most two header rows, the panel ${where} the timeline, no page scroll`, m.names === 1 && m.rows <= 2 && !m.scrolls && m.side?.[2] === where && m.side[3] === true && m.seen === 4 && m.side[0] === (w < 1200 ? 280 : 320) && !m.over.length && m.wide <= 0, `${seen} ${JSON.stringify(m)}`);
  }
  await pictures(r, '4tracks', 'dark');
  await size(r, 1280, 800);
  // the panel: chat with its box at the bottom, lyrics, closed, and remembered
  const tab = (name) => clickText(r, '.side-tabs button', name);
  await tab('Chat');
  check('wide: Song chat is in the panel, its box at the bottom', await r.until(`const i = $('.side .song-chat input'); return !!i && /take two tonight/.test($('.side').textContent) && $('.side').getBoundingClientRect().bottom - i.getBoundingClientRect().bottom < 24`), await r.evaluate(`return $('.side')?.textContent`));
  await r.shot('web-wide-1280x800-chat-dark');
  await tab('Lyrics');
  check('wide: Lyrics have their own tab, and the filter is as wide as its words', (await r.until(`return !!$('.side .lyrics-text') && !$('.side .note')`)) && (await tab('Notes'), await r.until(`const f = $('.side .notes .segment'); return !!f && f.getBoundingClientRect().width < 300 && [...f.children].every((b) => b.scrollWidth <= b.clientWidth)`)));
  await click(r, '[aria-label="Close the panel"]');
  check('wide: the panel closes, the timeline takes its width, and it stays closed after a reload', await r.until(`return !$('.side') && innerWidth - $('.timeline').getBoundingClientRect().right < 2`) && (await r.go(SITE), await r.until(`return !!$('.join-card') || !!$('.composer textarea')`, 15000), (await r.evaluate(`return !!$('.join-card')`)) && (await join(r, room, 'rio')), await openSong(r), !(await r.evaluate(`return !!$('.side')`))));
  await click(r, '.side-toggle');
  check('wide: and opens again', await r.until(`return !!$('.side .notes')`));
  // light
  await r.evaluate(`localStorage.theme = 'light'`);
  await r.go(SITE);
  await r.until(`return !!$('.join-card') || !!$('.composer textarea')`, 15000);
  if (await r.evaluate(`return !!$('.join-card')`)) await join(r, room, 'rio');
  await openSong(r);
  await pictures(r, '4tracks', 'light');
  await r.close();
  for (const [width, height, theme, tag] of [[820, 1180, '', 'tablet'], [820, 1180, 'light', 'tablet'], [390, 844, '', 'phone'], [390, 844, 'light', 'phone'], [320, 640, '', 'phone'], [320, 640, 'light', 'phone']]) {
    const phone = tag === 'phone';
    const p = await page(phone ? true : 'tablet', chromes[2]);
    await size(p, width, height, true);
    await p.go(SITE);
    await p.evaluate(`${theme ? `localStorage.theme = '${theme}'` : `delete localStorage.theme`}; delete localStorage.rooms; delete localStorage.jamSide`);
    await p.go(SITE);
    await p.until(`return !!$('.join-card')`, 15000);
    await join(p, room, `pip${width}${theme}`);
    await p.until(`return !!$('.composer textarea')`, 15000);
    if (phone) await click(p, '.menu-btn');
    await openSong(p);
    await p.until(`return $$('.track .region svg').length === 4`, 15000);
    const m = await read(p);
    const small = await p.evaluate(`${SETTLED}return $$('.song .bar button').map((b) => [b.getAttribute('aria-label') ?? b.textContent.trim(), b.getBoundingClientRect()]).filter(([, q]) => q.width < 43.5 || q.height < 43.5 || q.right > innerWidth).map(([n, q]) => n + ' ' + Math.round(q.width) + 'x' + Math.round(q.height))`);
    if (phone) check(`phone ${width} ${theme || 'dark'}: the name once, transport and display on one row, three rows at most, 44 px targets`, m.names === 1 && m.rows <= 3 && !small.length && m.wide <= 0 && (await p.evaluate(`const a = $('.transport .lcd').getBoundingClientRect(), b = $('.transport .primary').getBoundingClientRect(); return Math.abs(a.y + a.height / 2 - b.y - b.height / 2) < 8`)), JSON.stringify(m) + small);
    else check(`tablet ${width}×${height} ${theme || 'dark'}: two header rows at most, all 4 tracks, the panel under them`, m.names === 1 && m.rows <= 2 && !small.length && !m.scrolls && m.seen === 4 && m.side?.[2] === 'under' && m.wide <= 0, JSON.stringify(m) + small);
    await p.shot(`web-wide-${width}-4tracks-${theme || 'dark'}`);
    await p.close();
  }
}
// --- Each picture crosses from pf-wasm once (#1602) ---
async function pictureKeys() {
  const room = `pics${Date.now().toString(36)}`;
  const p = await page(false, chromes[2]);
  // every view model the page parses, checked for picture data; its sockets, to drop them
  await p.send('Page.addScriptToEvaluateOnNewDocument', {
    source: `window.__carried = 0; const parse = JSON.parse; JSON.parse = function (s, ...a) { if (typeof s === 'string' && s.includes('"revision"') && s.includes('data:image/')) __carried++; return parse.call(this, s, ...a); }; window.__socks = []; window.WebSocket = class extends WebSocket { constructor(...a) { super(...a); __socks.push(this); } };`
  });
  const enter = async (to) => {
    await p.until(`return !!$('.join-card')`, 15000);
    await join(p, to, 'pat');
    await p.until(`return !!$('.composer textarea') && $('.room-name .room-title')?.textContent === '${to}'`, 15000);
  };
  await p.go(SITE);
  await p.evaluate(`localStorage.clear()`);
  await p.go(SITE);
  await enter(room);
  const sam = client(room, { port: WR });
  await sam.join('sam', 'pf-web-test-pw');
  await sam.next('welcome');
  await sam.send({ t: 'avatar', pic: TINY_JPEG });
  await sam.send({ t: 'chat', channel: 'general', text: 'look', image: TINY_GIF, w: 1, h: 1 });
  const shown = `$('img.pic')?.getAttribute('src') === ${JSON.stringify(TINY_GIF)} && $$('.avatar img').some((i) => i.getAttribute('src') === ${JSON.stringify(TINY_JPEG)})`;
  check('pictures: a chat picture and an avatar show', await p.until(`return ${shown}`, 15000));
  await sam.send({ t: 'chat', channel: 'general', text: 'and again' });
  const changed = await p.until(`return $$('.msg').some((m) => m.textContent.includes('and again')) && ${shown}`, 15000);
  check('pictures: a chat change leaves them showing, and no view model carries them', changed && (await p.evaluate(`return __carried === 0`)), await p.evaluate(`return String(__carried)`));
  await p.evaluate(`__socks.forEach((s) => s.close())`);
  const dropped = await p.until(`return !!$('.pill')`, 10000);
  check('pictures: they still show after a reconnect', dropped && (await p.until(`return !$('.pill') && ${shown}`, 30000)));
  await click(p, '[aria-label="Join another room"]');
  await enter(`${room}b`);
  await p.evaluate(`$$('.room-icon').find((b) => !b.classList.contains('here') && b.getAttribute('aria-label')?.startsWith('${room}')).click()`);
  check('pictures: they still show after switching rooms and back', await p.until(`return $('.room-name .room-title')?.textContent === '${room}' && ${shown}`, 30000));
  sam.ws.close();
  await p.close();
}

// --- A room's display name and picture (#621, #622) ---
async function roomLooks() {
  const stamp = Date.now().toString(36);
  const room = `look${stamp}`,
    other = `side${stamp}`;
  const r = await page(false, chromes[2]);
  await r.go(SITE);
  await r.evaluate(`delete localStorage.theme; delete localStorage.rooms; delete localStorage.roomLooks`);
  const enter = async (p, to, name) => {
    await p.go(SITE);
    await p.until(`return !!$('.join-card') || !!$('.composer textarea')`, 15000);
    if (await p.evaluate(`return !!$('.join-card')`)) await join(p, to, name);
    await p.until(`return !!$('.composer textarea')`, 15000);
  };
  await enter(r, room, 'rio');
  const sam = client(room, { port: WR });
  await sam.join('sam', 'pf-web-test-pw');
  await sam.next('welcome');
  const settings = async (p) => {
    await p.until(`return !!$('[aria-label="More"]')`, 20000);
    await click(p, '[aria-label="More"]');
    await p.until(`return $$('.sheet .rows button').some((b) => b.textContent.includes('Room settings'))`, 10000);
    await clickText(p, '.sheet .rows button', 'Room settings');
    await p.until(`return !!$('[data-section=room]')`);
    await click(p, '[data-section=room]');
  };
  const head = `$('.room-name .room-title')?.textContent`;
  const rail = `$('.room-icon.here')`;
  await settings(r);
  check('room name: admins have "Name and picture", which says the address', await r.evaluate(`return $('.set-section > h3').textContent === 'Name and picture' && $('dialog').textContent.includes('Address: ${room}. Invite links and passwords keep using it.') && $('dialog [aria-label="Room name"]').maxLength === 40`), await r.evaluate(`return $('dialog').textContent`));
  await fill(r, 'dialog [aria-label="Room name"]', '  The <b>Band</b>  ');
  await clickText(r, 'dialog button', 'Save name');
  const got = await sam.next('roomLook', 10000);
  check('room name: saved for everyone, shown as text in the drawer, rail, tab title and as a line', got?.name === 'The <b>Band</b>' && (await r.until(`return ${head} === 'The <b>Band</b>' && ${rail}.getAttribute('aria-label') === 'The <b>Band</b>' && ${rail}.title === 'The <b>Band</b>' && ${rail}.textContent.trim() === 'TH' && document.title === 'The <b>Band</b> - Ping Floyd' && /rio renamed the room to The <b>Band<\\/b>/.test(document.body.textContent) && !$('.room-name b')`, 10000)), JSON.stringify(got) + (await r.evaluate(`return [${head}, document.title, ${rail}.outerHTML].join(' | ')`)));
  // a photo too big as it is: cut square and made small enough
  await r.evaluate(`const c = Object.assign(document.createElement('canvas'), { width: 900, height: 600 }); const g = c.getContext('2d'); const d = g.createImageData(900, 600); let n = 7; for (let i = 0; i < d.data.length; i++) d.data[i] = i % 4 === 3 ? 255 : (n = (n * 48271) % 2147483647) % 256; g.putImageData(d, 0, 0);
    const file = new File([await new Promise((res) => c.toBlob(res, 'image/png'))], 'noise.png', { type: 'image/png' }); const t = new DataTransfer(); t.items.add(file); const i = $('dialog input[type=file]'); i.files = t.files; i.dispatchEvent(new Event('change', { bubbles: true }))`);
  const pictured = await sam.next('roomLook', 15000);
  const sized = await r.until(`const i = ${rail}.querySelector('img'); return !!i && i.complete && i.naturalWidth > 0 && i.naturalWidth === i.naturalHeight && i.naturalWidth <= 256 && !!$('.room-name .room-pic') && !!$('dialog .room-now') && i.naturalWidth`, 10000);
  check('room picture: cut square, at most 64 KB, shown in the rail and drawer', !!sized && pictured?.pic?.startsWith('data:image/png;base64,') && pictured.pic.length <= 65536, `${sized} ${pictured?.pic?.length}`);
  // a picture that's easy to see, for the screenshots
  await r.evaluate(`const c = Object.assign(document.createElement('canvas'), { width: 300, height: 300 }); const g = c.getContext('2d'); g.fillStyle = '#e67e22'; g.fillRect(0, 0, 300, 300); g.fillStyle = '#fff'; g.beginPath(); g.arc(150, 150, 80, 0, 7); g.fill();
    const file = new File([await new Promise((res) => c.toBlob(res, 'image/png'))], 'sun.png', { type: 'image/png' }); const t = new DataTransfer(); t.items.add(file); const i = $('dialog input[type=file]'); i.files = t.files; i.dispatchEvent(new Event('change', { bubbles: true }))`);
  const sun = (await sam.next('roomLook', 15000))?.pic;
  await r.until(`return $('dialog .room-now')?.src === ${JSON.stringify(sun)}`, 10000);
  await r.shot('web-621-desktop-settings-dark');
  await r.key('Escape');
  await r.until(`return !$('dialog')`);
  await r.shot('web-621-desktop-room-dark');
  // the room's menu: the address, to share
  await r.evaluate(`${rail}.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true }))`);
  check('room name: the rail menu names the room and keeps the address in view', await r.until(`return $('dialog .sheet-title')?.textContent === 'The <b>Band</b>' && $('dialog .room-address')?.textContent === 'Address: ${room}'`), await r.evaluate(`return $('dialog')?.textContent`));
  await r.key('Escape');
  await r.until(`return !$('dialog')`);
  // the join screen remembers it, apart from the synced rooms
  await r.evaluate(`localStorage.theme = 'light'`);
  await r.go(SITE);
  await r.until(`return !!$('.join-card .rooms li') && !$('.join-card button.primary').disabled`, 15000); // a saved room tapped while still loading only fills the form
  check('room look: the join screen shows the saved room by name and picture, with its address; `rooms` keeps its shape', await r.evaluate(`const li = $('.rooms li'); return li.querySelector('.row-name').textContent === 'The <b>Band</b>${room}' && li.querySelector('img')?.src === ${JSON.stringify(sun)} && $('.join-pic')?.src === ${JSON.stringify(sun)} && Object.keys(JSON.parse(localStorage.rooms)[0]).sort().join() === 'address,password,t'`), await r.evaluate(`return $('.join-card').textContent + localStorage.rooms`));
  await r.shot('web-621-desktop-join-light');
  await click(r, '.rooms .room-row');
  await r.until(`return !!$('.composer textarea')`, 15000);
  await r.shot('web-621-desktop-room-light');
  // a second room: the first is live in the background, and a change there reaches the rail
  await settings(r);
  await r.key('Escape');
  await r.until(`return !$('dialog')`);
  await click(r, '[aria-label="More"]');
  await clickText(r, '.sheet .rows button', 'Room settings');
  await click(r, '[data-section=people]');
  await r.evaluate(`$$('.people-list li').find((l) => l.textContent.startsWith('sam')).querySelector('.chip').click()`);
  await r.until(`return $$('.people-list li').find((l) => l.textContent.startsWith('sam')).querySelector('.chip').getAttribute('aria-pressed') === 'true'`, 10000);
  await r.key('Escape');
  await r.until(`return !$('dialog')`);
  await click(r, '[aria-label="Join another room"]');
  await r.until(`return !!$('.join-card')`, 15000);
  await join(r, other, 'rio');
  await r.until(`return !!$('.composer textarea') && ${head} === '${other}'`, 15000);
  check('room look: a room with no name shows its address, and takes nothing from the last room', (await r.evaluate(`return !$('.room-name img') && document.title.endsWith('${other} - Ping Floyd') && !JSON.parse(localStorage.roomLooks)['${other}']?.name`)) === true, await r.evaluate(`return localStorage.roomLooks.slice(0, 300) + document.title`));
  await sleep(1500);
  await sam.send({ t: 'admin', do: 'roomname', name: 'Friday crew' });
  check('room look: a saved room kept live in the background updates its rail name', await r.until(`return $$('.room-icon').some((b) => b.getAttribute('aria-label').startsWith('Friday crew'))`, 20000), await r.evaluate(`return $$('.room-icon').map((b) => b.getAttribute('aria-label')).join()`));
  // only checked picture data is read back (on the join screen: no live room to overwrite it)
  await r.evaluate(`localStorage.roomLooks = JSON.stringify({ '${room}': { name: 'x'.repeat(60), pic: 'https://example.invalid/a.png' } })`);
  await r.go(SITE);
  await r.until(`return !!$('.join-card .rooms li') && !$('.join-card button.primary').disabled`, 15000); // a saved room tapped while still loading only fills the form
  check('room look: a stored look is checked when read (40 characters, image data only)', await r.evaluate(`const li = $$('.rooms li').find((l) => l.querySelector('.row-name').textContent.startsWith('xxx')); return !!li && li.querySelector('.row-name').firstChild.textContent.trim().length === 40 && !li.querySelector('img')`), await r.evaluate(`return $('.rooms')?.innerHTML.slice(0, 400)`));
  await r.close();
  // back to the named room on a phone, at 390 and 320 px
  const ph = await page(true, chromes[2]);
  for (const [width, theme] of [[390, ''], [320, 'light']]) {
    const tag = `${width}-${theme || 'dark'}`;
    await ph.send('Emulation.setDeviceMetricsOverride', { width, height: width === 320 ? 640 : 844, deviceScaleFactor: 2, mobile: true });
    await ph.go(SITE);
    await ph.evaluate(`${theme ? `localStorage.theme = '${theme}'` : `delete localStorage.theme`}; delete localStorage.rooms; delete localStorage.roomLooks`);
    await enter(ph, room, `pip${width}`);
    await ph.until(`return !!$('.top .room-pic') && $('.title-room')?.textContent === 'Friday crew'`, 15000);
    const fits = () => ph.evaluate(`return document.documentElement.scrollWidth <= innerWidth && $('.title').getBoundingClientRect().right <= innerWidth`);
    check(`phone ${tag}: the top bar has the room's picture and name, on screen`, await fits());
    await ph.shot(`web-621-phone-top-${tag}`);
    await click(ph, '.menu-btn');
    await sleep(400);
    check(`phone ${tag}: the drawer header has the name and picture, Settings still 44 px`, await ph.evaluate(`${SETTLED}const b = $('.room-name button').getBoundingClientRect(); return $('.room-name .room-title').textContent === 'Friday crew' && !!$('.room-name .room-pic') && b.width >= 44 && b.height >= 44 && b.right <= $('.sidebar').getBoundingClientRect().right`), await ph.evaluate(`return $('.room-name').outerHTML.slice(0, 200)`));
    await ph.shot(`web-621-phone-drawer-${tag}`);
    await ph.go(SITE);
    await ph.until(`return !!$('.join-card .rooms li')`, 15000);
    check(`phone ${tag}: the join screen's saved room is a finger-sized row`, await ph.evaluate(`return $('.rooms .room-row').getBoundingClientRect().height >= 44 && document.documentElement.scrollWidth <= innerWidth`));
    await ph.shot(`web-621-phone-join-${tag}`);
  }
  // the admin's page on a phone
  await ph.evaluate(`localStorage.theme = 'light'`);
  await enter(ph, room, 'pip320');
  await sleep(10000); // the room takes five name or picture changes from one address in 10 s
  await sam.send({ t: 'admin', do: 'roompic', pic: null });
  await sam.send({ t: 'admin', do: 'roomname', name: '' });
  check('room look: clearing the name and picture brings the address back', await ph.until(`return !$('.top .room-pic') && !$('.title-room') && !JSON.parse(localStorage.roomLooks)['${room}']?.name`, 10000), await ph.evaluate(`return localStorage.roomLooks`));
  await ph.close();
}
// --- An admin renames channels and disconnects from voice (#667): what we keep under a name follows it ---
async function channelAdmin() {
  const room = `admin${Date.now().toString(36)}`;
  const r = await page(false, chromes[2]);
  await r.go(SITE);
  await r.evaluate(`delete localStorage.theme; delete localStorage.rooms; delete localStorage.drafts`);
  await r.go(SITE);
  await r.until(`return !!$('.join-card')`, 15000);
  await join(r, room, 'rio');
  await r.until(`return !!$('.composer textarea')`, 15000);
  const sam = client(room, { port: WR });
  await sam.join('sam', 'pf-web-test-pw');
  await sam.next('welcome');
  const menu = (sel, text) => r.evaluate(`$$('${sel}').find((b) => b.textContent.includes(${JSON.stringify(text)})).dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true }))`);
  const field = (label) => `$('input.rename[aria-label="${label}"]')`;
  const type = (label, value, key) => r.evaluate(`const i = ${field(label)}; i.value = ${JSON.stringify(value)}; i.dispatchEvent(new KeyboardEvent('keydown', { key: '${key}', bubbles: true, cancelable: true }))`);
  const channels = () => r.evaluate(`return $$('.sidebar .chan').map((b) => b.textContent.trim()).filter((t) => t.startsWith('#')).join()`);
  await clickText(r, '.sidebar .chan', '# random');
  await r.until(`return /random/.test($('.top .title').textContent)`);
  await fill(r, '.composer textarea', 'half a thought');
  await sleep(300);
  await r.evaluate(`localStorage.setItem('mute:' + Object.keys(JSON.parse(localStorage.drafts))[0].split(' ')[0] + ':random', String(Date.now() + 3600e3))`);
  await menu('.sidebar .chan', '# random');
  await r.until(`return !!$('dialog .rows button')`);
  await clickText(r, 'dialog .rows button', 'Rename channel');
  check('rename: a field where the name was, focused', await r.until(`return document.activeElement === ${field('Channel name')} && !$('dialog')`), await r.evaluate(`return document.activeElement.outerHTML.slice(0, 120)`));
  await type('Channel name', 'other', 'Escape');
  check('rename: Escape cancels', (await r.until(`return !$('input.rename')`)) && /# random/.test(await channels()), await channels());
  await menu('.sidebar .chan', '# random');
  await r.until(`return !!$('dialog .rows button')`);
  await clickText(r, 'dialog .rows button', 'Rename channel');
  await r.until(`return !!${field('Channel name')}`);
  await type('Channel name', 'ideas', 'Enter');
  check('rename: the open channel, its draft and its mute follow the new name', await r.until(`return $('.top .title').textContent.includes('ideas') && $('.composer textarea').value === 'half a thought' && Object.keys(localStorage).some((k) => k.startsWith('mute:') && k.endsWith(':ideas')) && !Object.keys(localStorage).some((k) => k.startsWith('mute:') && k.endsWith(':random')) && !!$('.sidebar .chan.here.muted')`, 10000), await r.evaluate(`return $('.top .title').textContent + ' | ' + $('.composer textarea').value + ' | ' + localStorage.drafts + ' | ' + Object.keys(localStorage).join()`));
  // two renames in a row by another admin: the view, draft and mute still follow
  await click(r, '[aria-label="More"]');
  await clickText(r, '.sheet .rows button', 'Room settings');
  await click(r, '[data-section=people]');
  await r.evaluate(`$$('.people-list li').find((l) => l.textContent.startsWith('sam')).querySelector('.chip').click()`);
  await r.until(`return $$('.people-list li').find((l) => l.textContent.startsWith('sam')).querySelector('.chip').getAttribute('aria-pressed') === 'true'`, 10000);
  await r.key('Escape');
  await r.until(`return !$('dialog')`);
  await sam.send({ t: 'admin', do: 'renamechannel', name: 'ideas', to: 'plans' });
  await sam.send({ t: 'admin', do: 'renamechannel', name: 'plans', to: 'riffs' });
  check('rename: two in a row by someone else: the view, draft and mute follow', await r.until(`return $('.top .title').textContent.includes('riffs') && $('.composer textarea').value === 'half a thought' && Object.keys(localStorage).some((k) => k.startsWith('mute:') && k.endsWith(':riffs')) && !!$('.sidebar .chan.here.muted')`, 10000), await r.evaluate(`return $('.top .title').textContent + ' | ' + $('.composer textarea').value + ' | ' + Object.keys(localStorage).filter((k) => k.startsWith('mute:'))`));
  await r.evaluate(`document.activeElement.blur()`);
  await menu('.sidebar .chan', 'Lounge');
  await r.until(`return !!$('dialog .rows button')`);
  await clickText(r, 'dialog .rows button', 'Rename channel');
  await r.until(`return !!${field('Voice channel name')}`);
  await type('Voice channel name', 'studio', 'Enter');
  check('rename: a voice channel too', await r.until(`return $$('.sidebar .voice-chan').some((b) => b.textContent.trim() === 'Studio')`, 10000), await r.evaluate(`return $('.sidebar').textContent`));
  await sam.send({ t: 'voice', joined: true, channel: 'studio' });
  await r.until(`return $$('.voice-person, .sidebar li').some((e) => /sam/.test(e.textContent))`, 10000);
  await clickText(r, '.members button', 'sam');
  check('disconnect: an admin has "Disconnect from voice" on someone in voice', await r.until(`return $$('dialog button').some((b) => b.textContent.trim() === 'Disconnect from voice')`), await r.evaluate(`return $('dialog')?.textContent`));
  await clickText(r, 'dialog button', 'Disconnect from voice');
  const moved = await sam.next('moved', 10000).catch(() => null);
  check('disconnect: they are out of voice, told by whom', moved?.by === 'rio', JSON.stringify(moved));
  await r.close();
}
// Accounts and Sign in with Discord: they need the room server up and nothing from the two main pages
async function accountAndDiscord(room) {
  // --- The account on the web (accounts.md): username and password, the recovery code, Manage, sign out, sign in again.
  // The main test server is open (no private list), so a password account can be made. Secrets stay encrypted on the device. ---
  const e = await page(false, chromes[1]);
  const user = `web${Date.now().toString(36)}`;
  const PW = 'a long enough pw 1';
  await e.go(SITE);
  await e.until(`return !!$('#account-open') && !$('.join-card button.primary')?.disabled`, 15000);
  await e.shot('web-account-join');
  await click(e, '#account-open');
  check('the join card offers Sign in or create an account to a guest; the dialog has Sign in / Create account and Forgot your password?', await e.until(`return $$('.acct-form').length === 1 && $$('.sheet .segment button').map((x) => x.textContent).join() === 'Sign in,Create account' && /Forgot your password\\?/.test($('.acct-form').textContent)`));
  await e.shot('web-account-in');
  await clickText(e, '.sheet .segment button', 'Create account');
  await fill(e, '[aria-label=Username]', user);
  await fill(e, '[aria-label=Password]', 'short');
  check('Create account waits for a password of 10 or more', await e.evaluate(`return $('.acct-form button.primary').disabled`));
  await e.evaluate(`window.__clip = null; navigator.clipboard.writeText = async (t) => void (__clip = t)`);
  await fill(e, '[aria-label=Password]', PW);
  await e.evaluate(`$('.acct-form').requestSubmit()`);
  check('sign-up: the recovery code is shown once (monospace) with Copy and I saved it', await e.until(`return /^\\S{20,}$/.test($('[data-recovery]')?.textContent.trim() ?? '')`, 20000), await e.evaluate(`return $('.sheet')?.textContent.slice(0, 120)`));
  await e.shot('web-account-recovery');
  await e.key('Escape');
  await e.key('Escape');
  await sleep(500);
  check('the recovery code has nothing over it and Escape does not close it', await e.evaluate(`const open = $$('dialog[open]'); return open.length === 1 && !!open[0].querySelector('[data-recovery]')`), await e.evaluate(`return $$('dialog[open]').map((d) => d.getAttribute('aria-label')).join()`));
  const code = await e.evaluate(`return $('[data-recovery]').textContent.trim()`);
  await e.evaluate(`Object.defineProperty(document, 'visibilityState', { configurable: true, get: () => 'visible' })`); // only a seen tab checks; headless on a Mac keeps this window hidden
  await e.evaluate(`window.__mark = 1; window.__f = window.fetch; window.fetch = (u, ...x) => (u === '/' ? Promise.resolve(new Response('<meta name="build" content="newer">')) : __f.call(window, u, ...x)); document.dispatchEvent(new Event('visibilitychange'))`);
  check('a new deploy while the recovery code shows offers the button, not a reload', await e.until(`return !!$('.web-update') && window.__mark === 1 && !!$('[data-recovery]')`, 10000), await e.evaluate(`return JSON.stringify([document.visibilityState, $('meta[name=build]')?.content, window.__mark, !!$('[data-recovery]'), $('.web-update')?.textContent])`));
  await e.evaluate(`window.fetch = __f`);
  await e.evaluate(`window.__mark = 2; history.back()`);
  await sleep(500);
  await e.evaluate(`history.back()`);
  await sleep(800);
  check('Back twice on the recovery code stays on it, and a pull down does not reload', await e.evaluate(`return window.__mark === 2 && !!$('dialog[open] [data-recovery]') && getComputedStyle(document.documentElement).overscrollBehaviorY === 'none'`));
  await clickText(e, '.sheet .chip', 'Copy');
  check('Copy puts the code on the clipboard', await e.until(`return __clip === ${JSON.stringify(code)} && $('.toast')?.textContent === 'Recovery code copied.'`));
  await clickText(e, '.sheet button', 'I saved it');
  check('Manage opens signed in: the name, this device in the devices list, what syncs', await e.until(`const t = $('.sheet')?.textContent ?? ''; return t.includes(${JSON.stringify(user)}) && /\\(this one\\)/.test(t) && /encrypted on this device first/.test(t)`, 15000), await e.evaluate(`return $('.sheet')?.textContent.slice(0, 200)`));
  await e.shot('web-account-manage');
  await e.key('Escape');
  await e.until(`return !$('.sheet')`);
  check('the join card: its status line is there before it has words, for a screen reader', await e.evaluate(`const x = $('.join-status'); return !!x && x.getAttribute('role') === 'status' && getComputedStyle(x).display !== 'none'`));
  await e.shot('web-account-signed-in');
  check('the join card says Signed in as the account, with Manage and Sign out', await e.evaluate(`return $('.acct-line strong')?.textContent === ${JSON.stringify(user)} && $$('.acct-line .text-link').map((x) => x.textContent).join() === 'Manage,Sign out' && !!localStorage.account`));
  await e.evaluate(`window.__acct = 0; const f = window.fetch; window.fetch = (u, ...x) => (String(u.url ?? u).includes('/account/') && __acct++, f.call(window, u, ...x))`);
  await clickText(e, '.acct-line .text-link', 'Manage');
  await sleep(3000);
  check('Manage asks for the device list once, not over and over', await e.evaluate(`return __acct >= 1 && __acct <= 2`), await e.evaluate(`return String(__acct)`));
  await e.key('Escape');
  await e.until(`return !$('.sheet')`);
  await join(e, `${room}acct`, user);
  check('the signed-in guest joins a room', await e.until(`return !!$('.sidebar')`, 20000));
  await sleep(6000); // a scan every 2 s, the send 1.5 s later
  const token = await e.evaluate(`return localStorage.account`);
  const synced = await (await fetch(`${SITE}/account/settings`, { method: 'POST', headers: { 'content-type': 'text/plain' }, body: JSON.stringify({ token, enc: 'v1' }) })).text();
  const key = await e.evaluate(`return localStorage.accountKey`);
  check('secrets rule: the account holds the rooms only as ciphertext (enc v1), never the password or the key', /\\"enc\\":\\"v1\\"/.test(synced) && /"rooms":\{"v":"\{\\"enc/.test(synced) && !synced.includes('pf-web-test-pw') && !!key && !synced.includes(key), synced.slice(0, 300));
  // the scenes follow the account (#1465): a second device signs in with a scene of its own, then one is deleted
  const ctx = (await chromes[1].browser('Target.createBrowserContext')).result.browserContextId;
  const e2 = await page(false, { ...chromes[1], ctx });
  const openScenes = async (p) => {
    await p.evaluate(`$('.sidebar .voice-chan').click()`);
    await p.until(`return !!$('.voice-card .join-voice')`);
    await p.evaluate(`$('.voice-card .join-voice').click()`);
    await p.until(`return !!$('.mixer-btn')`, 15000);
    await p.evaluate(`$('.mixer-btn').click()`);
    await p.until(`return !!$('.mixer .scenes')`);
    await p.evaluate(`$('.mixer .scenes').click()`); // a computer's Scenes is a button in the head
    await p.until(`return !!$('.mixer .chips')`);
  };
  const names = `$$('.mixer .chip.play').map((x) => x.textContent).join()`;
  const shows = async (name, p, want) => check(name, await p.until(`return ${names} === '${want}'`), await p.evaluate(`return ${names}`));
  const restart = async (p) => {
    await p.go(SITE);
    await p.until(`return !!$('.join-card button.primary')`, 15000);
    await join(p, `${room}acct`, user);
    await p.until(`return !!$('.sidebar')`, 20000);
    await openScenes(p);
  };
  await openScenes(e);
  await e.evaluate(`const i = $('.mixer input[aria-label="Scene name"]'); i.value = 'One'; i.dispatchEvent(new Event('input', { bubbles: true })); $('.mixer form').requestSubmit()`);
  await sleep(6000);
  await e2.go(SITE);
  await e2.evaluate(`localStorage.scenes = JSON.stringify([{ id: '00000000-0000-4000-8000-000000000002', name: 'Two', at: 1, inputs: [{ label: 'To call', trim: 3 }] }])`);
  await e2.go(SITE);
  await e2.until(`return !!$('#account-open') && !$('.join-card button.primary')?.disabled`, 15000);
  await click(e2, '#account-open');
  await fill(e2, '[aria-label=Username]', user);
  await fill(e2, '[aria-label=Password]', PW);
  await e2.evaluate(`$('.acct-form').requestSubmit()`);
  await e2.until(`return !!$('.acct-line strong') && !!localStorage.account`, 30000);
  await sleep(6000);
  await join(e2, `${room}acct`, user);
  await e2.until(`return !!$('.sidebar')`, 20000);
  await openScenes(e2);
  await shows("scenes: a device that signs in has the account's and its own", e2, 'One,Two');
  await restart(e);
  await shows('scenes: the first device has both after its next start', e, 'One,Two');
  await e.evaluate(`$('.mixer [aria-label="Delete One"]').click()`);
  await clickText(e, '.question button', 'Delete');
  await sleep(6000);
  await shows('scenes: a deleted one stays deleted', e, 'Two');
  await restart(e2);
  await shows('scenes: ...is gone on the other device after its next start', e2, 'Two');
  await sleep(6000);
  await restart(e);
  await shows('scenes: ...and no device brings it back', e, 'Two');
  // Your rooms (#1457): 50 are kept, the oldest one past that is named, and a forgotten one stays forgotten
  await e2.evaluate(`localStorage.rooms = JSON.stringify(Array.from({ length: 50 }, (_, i) => ({ address: 'made-up-' + (50 - i), password: 'pw', t: 50 - i })))`);
  await e2.go(SITE);
  check('your rooms: with 50 here and one more on the account, the oldest goes and is named', await e2.until(`return /made-up-1 was dropped/.test(document.body.textContent) && $$('.join-card .rooms li').length === 50`, 20000), await e2.evaluate(`return $$('.join-card .rooms li').length + ' ' + ($('.toast')?.textContent ?? '')`));
  await sleep(6000);
  await click(e2, '[aria-label="Forget made-up-30"]'); await clickText(e2, '.question button', 'Forget room');
  await sleep(8000);
  const kept = `return $$('.join-card .rooms li').length === 49 && !localStorage.rooms.includes('made-up-30"') && localStorage.rooms.includes('made-up-31"')`;
  check('your rooms: one forgotten while signed in is not brought back by the account', await e2.evaluate(kept), await e2.evaluate(`return $$('.join-card .rooms li').length + ' ' + (localStorage.roomsGone ?? '')`));
  await e2.go(SITE);
  await e2.until(`return !!$('.join-card button.primary') && !$('.join-card button.primary').disabled`, 15000);
  await sleep(4000);
  check('your rooms: ...nor at the next start', await e2.evaluate(kept), await e2.evaluate(`return $$('.join-card .rooms li').length + ''`));
  await e2.close();
  await e.key('Escape');
  await e.until(`return !$('.sheet')`);
  await click(e, '[aria-label="Settings"]');
  await section(e, 'account');
  await e.until(`return !!$('[data-account]')`);
  check('Settings has an Account row saying who is signed in', await e.evaluate(`return $('[data-account]').textContent.includes('Signed in as ${user}')`));
  await click(e, '[data-account]');
  await e.until(`return /\\(this one\\)/.test(document.body.textContent)`);
  await clickText(e, '.rows button', 'Sign out');
  check('Sign out asks about the rooms, admin keys and jam key on this device', await e.until(`return /Also remove your rooms, admin keys and jam key from this device\\?/.test(document.body.textContent)`, 15000), await e.evaluate(`return document.body.textContent.slice(-200)`));
  await clickText(e, '.sheet button', 'Keep them');
  check('...Keep them: signed out, the session gone, this device\'s rooms kept', await e.until(`return !localStorage.account && !!localStorage.rooms`, 15000), await e.evaluate(`return Object.keys(localStorage).join()`));
  await e.go(SITE);
  await e.until(`return !!$('#account-open')`, 15000);
  await click(e, '#account-open');
  await fill(e, '[aria-label=Username]', user);
  await fill(e, '[aria-label=Password]', 'wrong password!!');
  await e.evaluate(`$('.acct-form').requestSubmit()`);
  check('a wrong password says so, in the account\'s words', await e.until(`return /Wrong username or password/.test($('.acct-form [role=alert]')?.textContent ?? '')`, 15000), await e.evaluate(`return $('.sheet')?.textContent.slice(0, 200)`));
  await fill(e, '[aria-label=Password]', PW);
  await e.evaluate(`$('.acct-form').requestSubmit()`);
  check('signing in again: signed in (the account\'s settings come down and the page reloads), the key derived on this device', await e.until(`return $('.acct-line strong')?.textContent === ${JSON.stringify(user)} && !!localStorage.account && !!localStorage.accountKey`, 30000), await e.evaluate(`return document.body.textContent.slice(0, 200)`));

  // Forgot your password? on a fresh device: the account's settings come down, and the page reloads once the code is saved
  await e.evaluate(`localStorage.clear(); sessionStorage.clear()`);
  await e.go(SITE);
  await e.until(`return !!$('#account-open')`, 15000);
  await click(e, '#account-open');
  await clickText(e, '.sheet .text-link', 'Forgot your password?');
  await fill(e, '[aria-label=Username]', user);
  await fill(e, '[aria-label="Recovery code"]', code);
  await fill(e, '[aria-label="New password"]', `${PW} again`);
  await e.evaluate(`$('.acct-form').requestSubmit()`);
  await e.until(`return !!$('[data-recovery]')`, 30000);
  await sleep(2000);
  await e.evaluate(`window.__mark = 3`);
  check('the new recovery code stays up while the settings come down', await e.evaluate(`return window.__mark === 3 && !!$('[data-recovery]')`), await e.evaluate(`return document.body.textContent.slice(-200)`));
  await clickText(e, '.sheet button', 'I saved it');
  check('...and after I saved it the page reloads with the account settings', await e.until(`return window.__mark !== 3 && !!localStorage.account`, 20000), await e.evaluate(`return JSON.stringify([window.__mark, Object.keys(localStorage), $('.sheet')?.textContent.slice(0, 120)])`));

  // --- Sign in with Discord (#1094): the Next test site's Worker (wrangler.next.toml: private, the accounts in another
  // Worker) beside a stand-in for the real one, as server/next-test.test.js, with a fake Discord; only dev.one is listed ---
  const dc = await createRequire(import.meta.url)(path.join(ROOT, 'scripts/fake-discord.js'))();
  process.on('exit', () => dc.server.close());
  const NSITE = `http://127.0.0.1:${NWR}`;
  const srv = path.join(ROOT, 'server'),
    slash = (p) => p.replace(/\\/g, '/'),
    main = `main = "${slash(path.join(srv, 'worker.ts'))}"`;
  const nextToml = fs
    .readFileSync(path.join(srv, 'wrangler.next.toml'), 'utf8')
    .replace('main = "worker.ts"', main)
    .replace('directory = "../apps/web/dist"', `directory = "${slash(DIST)}"`)
    .replace(/^routes = .*$/m, '') // the page's own origin, which signed identities name
    .replace('https://next.shittydev.com/auth/discord', `${NSITE}/auth/discord`)
    .replaceAll('"ping-floyd"', '"pf-next-accounts"');
  const vars = { DISCORD_CLIENT_ID: 'dcid', DISCORD_CLIENT_SECRET: 'dsecret', DISCORD_AUTH: `${dc.url}/oauth2/authorize`, DISCORD_API: `${dc.url}/api`, ALLOWED_DISCORD: 'dev.one' };
  const realToml = `${fs
    .readFileSync(path.join(srv, 'wrangler.toml'), 'utf8')
    .replace('name = "ping-floyd"', 'name = "pf-next-accounts"')
    .replace('main = "worker.ts"', main)
    .replace(/^directory = .*$/m, `directory = "${slash(path.join(ROOT, 'out/renderer'))}"`)
    .replace(/^routes = .*$/m, '')}\n[vars]\n${Object.entries(vars)
    .map(([k, v]) => `${k} = ${JSON.stringify(v)}`)
    .join('\n')}\n`;
  fs.writeFileSync(path.join(tmp, 'next.toml'), nextToml);
  fs.writeFileSync(path.join(tmp, 'real.toml'), realToml);
  start('npx', ['wrangler', 'dev', '-c', path.join(tmp, 'next.toml'), '-c', path.join(tmp, 'real.toml'), '--ip', '127.0.0.1', '--port', `${NWR}`, '--inspector-port', `${NINSP}`, '--persist-to', path.join(tmp, 'next-state')], { cwd: srv });
  if (!(await up(`${NSITE}/account/discord`))) throw new Error('the test site did not start');
  const nroom = `next${Date.now().toString(36)}`;
  const d = await page(true, chromes[1]);
  await d.go(NSITE);
  check(
    'a private server, signed out: Sign in with Discord (blurple) leads, the room fields folded under "Join a room another way"',
    await d.until(`const b = $('.discord-btn'); return b && getComputedStyle(b).backgroundColor === 'rgb(88, 101, 242)' && !$('.join-card input') && $$('.join-card button').map((x) => x.textContent.trim()).join() === 'Sign in with Discord,Join a room another way,Sign in with a username'`, 15000)
  );
  await d.shot('web-signin');
  await d.tap('.who .text-link');
  await d.until(`return $$('.join-card input').length === 3`);
  await d.evaluate(`const [room, pw] = ['[placeholder="a room name"]', '[type=password]'].map((s) => $('.join-card input' + s)); for (const [el, v] of [[room, ${JSON.stringify(nroom)}], [pw, 'pf-web-test-pw']]) { el.value = v; el.dispatchEvent(new Event('input', { bubbles: true })); }`);
  dc.user = { id: '7000000000000001', username: 'Dev.One' };
  await d.tap('.discord-btn');
  check(
    "Sign in with Discord from the join card with a room filled in lands in that room (a newcomer under the account's name): the signed identity lets a listed name in",
    await d.until(`return !!$('.tabs')`, 20000),
    await d.evaluate(`return $('.join-status')?.textContent ?? ''`)
  );
  check(
    'back from Discord: the session kept (localStorage.account, as today\'s web app), the address bar clean, the toast says who',
    await d.evaluate(`return !!localStorage.account && location.search === '' && !sessionStorage.discordFlow && localStorage.name === 'dev.one' && $('.toast')?.textContent === 'Signed in with Discord as dev.one'`)
  );
  // GIFs on a server without a KLIPY key (the test site): the picker says so, and a search ends with it too
  await d.evaluate(`$('.gif-btn').click()`);
  check('GIFs without a key: the picker says GIF search isn\'t set up', await d.until(`return /isn't set up/.test($('dialog.sheet')?.textContent ?? '') && !/Searching/.test($('dialog.sheet').textContent)`, 10000));
  await d.evaluate(`const i = $('.sheet input'); i.value = 'Test'; i.dispatchEvent(new Event('input', { bubbles: true }))`);
  await sleep(1500);
  check(
    'GIFs without a key: a search ("Test") ends with the same message, never "Searching…" for ever (#1124)',
    await d.until(`return /isn't set up/.test($('dialog.sheet').textContent) && !/Searching/.test($('dialog.sheet').textContent)`, 5000),
    await d.evaluate(`return $('dialog.sheet').textContent.trim().slice(0, 120)`)
  );
  await d.shot('web-gifs-off');
  await d.key('Escape');
  await d.until(`return !$('dialog.sheet')`);
  await d.go(NSITE);
  check(
    'signed in: the join card says "Signed in as" the account with Sign out; no Discord choice',
    await d.until(`return $('.acct-line strong')?.textContent === 'dev.one' && $$('.acct-line .text-link').map((x) => x.textContent).join() === 'Manage,Sign out' && !$('.discord-btn')`, 15000)
  );
  await sleep(5000); // the account's sync sends the name the join saved (a scan every 2 s, sent at the next)
  await d.evaluate(`$$('.acct-line .text-link').at(-1).click()`);
  check('Sign out: the join card again, the session gone, nothing joined', await d.until(`return !!$('.discord-btn') && !localStorage.account && !$('.tabs')`, 10000));
  await d.evaluate(`$('.join-card button.primary').click()`);
  check("a guest is refused on a private server, in the server's words (Host is in the desktop app)", await d.until(`return /^This server is private.*desktop app.$/.test($('.join-status').textContent)`, 10000), await d.evaluate(`return $('.join-status').textContent`));
  dc.user = { id: '7000000000000002', username: 'Out.Sider' };
  await d.evaluate(`$('.discord-btn').click()`); // a click: after a while idle, headless Chrome stops acking this window's touches
  check(
    'a private server: a Discord user not on the list gets the "not on this server\'s list" card naming them; no session kept',
    await d.until(`return $('.not-listed strong')?.textContent === 'Out.Sider' && /^You're not on this server's list\. Ask an admin to add Out.Sider, or host your own room\.$/.test($('.not-listed').textContent.trim())`, 20000),
    await d.evaluate(`return ($('.not-listed')?.textContent ?? '') + ' | ' + $('.join-status').textContent`)
  );
  check('…nothing stored for them', await d.evaluate(`return !localStorage.account && !$('.tabs')`));
  await d.shot('web-not-listed');
  const small2 = await d.evaluate(`${SETTLED}return $$('button').filter((b) => { const r = b.getBoundingClientRect(); return r.width && (r.width < 44 || r.height < 44); }).map((b) => b.className + ' ' + b.textContent.trim().slice(0, 10) + ' ' + (r => r.width.toFixed(3) + 'x' + r.height.toFixed(3))(b.getBoundingClientRect()))`);
  check('the sign-in card: every tap target 44 px or more', small2.length === 0, small2.join('; '));
  // a returning account on a device with another name: the account's settings win, the page reloads and joins the room
  await d.evaluate(`const [room, name] = ['[placeholder="a room name"]', '[autocomplete=nickname]'].map((s) => $('.join-card input' + s)); for (const [el, v] of [[room, ${JSON.stringify(nroom)}], [name, 'other']]) { el.value = v; el.dispatchEvent(new Event('input', { bubbles: true })); } localStorage.name = 'other';`);
  dc.user = { id: '7000000000000001', username: 'Dev.One' };
  await d.evaluate(`$('.discord-btn').click()`);
  check(
    "Discord sign-in, an existing account: its settings come down (a reload), then it lands in the room under the account's name, the toast kept across the reload",
    await d.until(`return !!$('.tabs') && localStorage.name === 'dev.one' && $('.toast')?.textContent === 'Signed in with Discord as dev.one'`, 25000),
    await d.evaluate(`return [localStorage.name, $('.join-status')?.textContent, $('.toast')?.textContent].join(' | ')`)
  );
}

// A server of its own: a room believes a signed-in account only when it sees the address the app dialled, and wrangler dev
// hands it wrangler.toml's route unless told otherwise (the other checks here expect that, so guests)
let accountsUp;
const accountsSite = () =>
  (accountsUp ??= (async () => {
    const at = `http://127.0.0.1:${AWR}`;
    wrangler(AWR, AINSP, 'accounts', ['--local-upstream', `127.0.0.1:${AWR}`]);
    if (!(await up(at))) throw new Error('the second wrangler dev did not start');
    return at;
  })());

// --- "Also in" on the person card, and someone only there in the background listed as Offline (#550) ---
async function alsoIn() {
  const { browser } = chromes[2];
  const fresh = async () => ({ ...chromes[2], ctx: (await browser('Target.createBrowserContext')).result.browserContextId });
  const inRoom = (p, room) => p.until(`return $('.room-name .room-title')?.textContent === '${room}'`, 15000);
  const enter = async (p, room, name) => {
    await p.until(`return !!$('.join-card')`, 15000);
    await join(p, room, name);
    await inRoom(p, room);
  };
  const at = await accountsSite();
  // juno: signed in, one tab in each of two rooms (the attic's tab also watches the garage in the background)
  const theirs = await fresh();
  const j1 = await page(false, theirs);
  await j1.go(at);
  await j1.until(`return !!$('#account-open') && !$('.join-card button.primary')?.disabled`, 15000);
  await click(j1, '#account-open');
  await j1.until(`return !!$('.acct-form')`);
  await clickText(j1, '.sheet .segment button', 'Create account');
  await fill(j1, '[aria-label=Username]', 'juno_w');
  await fill(j1, '[aria-label=Password]', 'a long enough pw 1');
  await j1.evaluate(`$('.acct-form').requestSubmit()`);
  await j1.until(`return !!$('[data-recovery]')`, 30000);
  await clickText(j1, '.sheet button', 'I saved it');
  await j1.key('Escape');
  await j1.until(`return !$('.sheet')`);
  await enter(j1, 'garage', 'juno');
  const j2 = await page(false, theirs);
  await j2.go(at);
  await j2.until(`return !!$('.join-card') || !!$('.room-icon.add')`, 15000);
  if (await j2.evaluate(`return !$('.join-card')`)) await click(j2, '.room-icon.add');
  await enter(j2, 'attic', 'juno');
  // remy, a guest on a phone, saves both rooms and ends up in the attic
  const a = await page(true, await fresh());
  await a.go(at);
  await enter(a, 'garage', 'remy');
  await click(a, '.room-icon.add');
  await enter(a, 'attic', 'remy');
  // juno joins voice in the garage (the issue's case)
  await j1.evaluate(`$('.sidebar .voice-chan').click()`);
  await j1.until(`return !!$('.voice-card .join-voice')`);
  await click(j1, '.voice-card .join-voice');
  await j1.until(`return !!$('.voice-bar')`, 15000);
  const people = () => a.evaluate(`$('.tabs .tab:nth-child(4)').click()`);
  const openCard = async () => {
    await people();
    await a.until(`return $$('.people .person').some((p) => p.textContent.includes('juno'))`, 15000);
    await clickText(a, '.people .person', 'juno');
    await a.until(`return !!$('.sheet .person-card')`);
  };
  const rail = async (room) => {
    await click(a, `.room-icon[aria-label^=${room}]`);
    await inRoom(a, room);
  };
  // "Follow system" lets the emulated scheme repaint the page, for a picture in each
  const shots = async (name) => {
    await a.evaluate(`localStorage.theme = 'system'`);
    for (const value of ['dark', 'light', 'dark']) {
      await a.send('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-color-scheme', value }] });
      await sleep(300);
      await a.shot(`${name}-${value}`);
    }
    await a.evaluate(`delete localStorage.theme`);
  };
  const line = `return $('.sheet .also-in')?.textContent.replace(/\\s+/g, ' ').trim()`;
  await openCard();
  await a.until(line, 20000);
  check('also in (#550): the card names the other saved room where a signed-in friend is', (await a.evaluate(line)) === 'Also in: garage (in voice)', `${await a.evaluate(line)}`);
  await shots('also-in-card');
  await a.evaluate(`$('.sheet .also-in button')?.click()`);
  check('also in: a tap on the room goes there', await inRoom(a, 'garage'), await a.evaluate(`return $('.room-name .room-title')?.textContent`));
  await a.key('Escape');
  await rail('attic');
  await openCard();
  await a.until(line, 20000);
  const had = await a.until(line, 1000);
  await j1.close();
  check('also in: the line leaves the open card once they only watch that room in the background', had && await a.until(`return !!$('.sheet .person-card') && !$('.sheet .also-in')`, 20000), `${await a.evaluate(line)}`);
  await a.key('Escape');
  await a.until(`return !$('.sheet')`);
  await rail('garage');
  await people();
  const who = `return JSON.stringify(['.people li:not(.offline) .who', '.people li.offline .who'].map((s) => $$(s).map((x) => x.textContent).filter((t) => t.startsWith('juno'))))`;
  await a.until(`return (() => { ${who} })() === '[[],["juno"]]'`, 20000);
  check('lite only: listed under Offline, not Here', (await a.evaluate(who)) === '[[],["juno"]]', await a.evaluate(who));
  await shots('also-in-offline');
}

// --- Two computers in a call of their own room, `first` in it first (the lower id), with cameras (#1589) ---
async function cameraPair(room, first = 'ann', second = 'bob', onFirst = async () => {}) {
  const { browser } = chromes[2];
  const fresh = async () => ({ ...chromes[2], ctx: (await browser('Target.createBrowserContext')).result.browserContextId });
  const enter = async (name, ready = async () => {}) => {
    const p = await page(false, await fresh());
    await ready(p);
    await p.go(SITE);
    await p.until(`return !!$('.join-card')`, 15000);
    await join(p, room, name);
    await p.until(`return !!$('.sidebar .voice-chan')`, 15000);
    await p.evaluate(`$('.sidebar .voice-chan').click()`);
    await p.until(`return !!$('.voice-bar .cam') || !!$('.voice-card.picked .join-voice')`);
    await p.evaluate(`$('.voice-card.picked .join-voice')?.click()`);
    await p.until(`return !!$('.voice-bar .cam')`, 15000);
    return p;
  };
  const a = await enter(first, onFirst);
  const b = await enter(second);
  const camera = async (button, a) => {
    await a.evaluate(`$('.voice-bar .cam').click()`);
    await a.until(`return $('dialog.sheet[aria-label=Camera] video')?.videoWidth > 0 || !!$('dialog.sheet[aria-label=Camera] .stop')`, 15000);
    await a.evaluate(`$('dialog.sheet[aria-label=Camera] ${button}').click()`);
  };
  // frames still arriving, not a last picture left standing
  const live = `const v = $('.tile video:not(.mine)'); if (!v?.videoWidth) return false; const t = v.currentTime; await new Promise((r) => setTimeout(r, 1000)); return v.isConnected && v.currentTime > t`;
  return { a, b, camera, live };
}

// --- Both cameras on at the same moment, so the offers cross: both still hear each other (the one that takes its offer
// back went silent for the rest of the call, #1622) ---
async function crossedOffers() {
  const { a, b, camera, live } = await cameraPair('crossed');
  const hears = `const e = async () => { let n = 0; (await __pcs.at(-1).getStats()).forEach((r) => { if (r.type === 'inbound-rtp' && r.kind === 'audio') n += r.totalAudioEnergy; }); return n; };
    const was = await e(); await new Promise((r) => setTimeout(r, 2500)); return (await e()) > was`; // the fake mic beeps once a second
  const before = [await a.until(hears, 20000), await b.until(hears, 20000)];
  for (const p of [a, b])
    await p.evaluate(`window.__send = WebSocket.prototype.send; window.__held = []; WebSocket.prototype.send = function (d) { if (/"t":"signal"/.test(d)) __held.push([this, d]); else __send.call(this, d); }`);
  for (const p of [a, b]) await camera('.primary', p);
  let crossed = true;
  for (const p of [a, b]) crossed = (await p.until(`return __held.some(([, d]) => /"type":"offer"/.test(d))`, 10000)) && crossed;
  for (const p of [a, b]) await p.evaluate(`WebSocket.prototype.send = __send; for (const [ws, d] of __held) __send.call(ws, d)`);
  check('crossed offers: both cameras arrive', crossed && (await a.until(live, 20000)) && (await b.until(live, 20000)));
  const after = [await a.evaluate(hears), await b.evaluate(hears)];
  check('crossed offers: both still hear each other', [...before, ...after].every(Boolean), JSON.stringify({ before, after }));
  await a.close();
  await b.close();
}

// --- A camera off and on again while the friend's answers are very late (#1589): the offer goes again after 10 s, so
// two answers come for it, and the second must not be taken for the next offer's ---
async function lateAnswer() {
  const { a, b, camera, live } = await cameraPair('lateanswer');
  // bob's camera on and off twice leaves ann two video slots she never sent on: her camera takes one each time it
  // comes on, so the offer for "on again" looks like the one before it
  for (const n of [1, 2]) {
    await camera('.primary', b);
    check(`late answer: A sees bob's camera (${n})`, await a.until(live, 20000));
    await camera('.stop', b);
    await a.until(`return !$('.tile video:not(.mine)')`, 10000);
    await sleep(1000);
  }
  await camera('.primary', a);
  check('late answer: B sees the camera to begin with', await b.until(live, 20000));
  await b.evaluate(`window.__send = WebSocket.prototype.send; window.__held = 0; WebSocket.prototype.send = function (d) { if (/"kind":"answer"|"type":"answer"/.test(d)) { __held++; setTimeout(() => __send.call(this, d), 12000); } else __send.call(this, d); }`);
  await camera('.stop', a);
  await sleep(1000);
  await camera('.primary', a);
  await sleep(27000); // both late answers, and the next offer's own
  const held = await b.evaluate(`return __held`);
  await b.evaluate(`WebSocket.prototype.send = __send`);
  check('late answer: the camera turned off and on again reaches B', held >= 2 && (await b.until(live, 15000)), `${held} answers held`);
  await a.close();
  await b.close();
}

// --- Today's app and a desktop can stop the whole slot a camera of theirs sat in (#1589), the friend's camera in it too:
// that one sends again. A page is bent to turn its camera off that way; `race`: the other's camera goes on meanwhile ---
async function stoppedSlot() {
  for (const stopper of ['first', 'second']) {
    for (const race of [false, true]) {
      const pair = await cameraPair(`stopped${stopper}${race}`);
      const [a, b] = stopper === 'first' ? [pair.a, pair.b] : [pair.b, pair.a];
      const { camera, live } = pair;
      // as they do, it offers the stop again if the other's offer got in its way
      await a.evaluate(`const send = WebSocket.prototype.send; let room, to; WebSocket.prototype.send = function (d) { if (/"t":"signal"/.test(d)) (room = this), (to = JSON.parse(d).to); send.call(this, d); };
        RTCPeerConnection.prototype.removeTrack = function (s) {
          this.getTransceivers().find((t) => t.sender === s)?.stop();
          this.onnegotiationneeded = () => setTimeout(async () => {
            if (this.signalingState !== 'stable') return;
            await this.setLocalDescription();
            send.call(room, JSON.stringify({ t: 'signal', to, data: { description: this.localDescription } }));
          }, 500); // after the app's own offer, when it makes one
        };`);
      await camera('.primary', a);
      await b.until(live, 20000);
      // b's camera takes the slot a's made; in the race, its offer is still on its way when a's goes off
      if (race) await b.evaluate(`window.__send = WebSocket.prototype.send; window.__held = []; WebSocket.prototype.send = function (d) { if (/"t":"signal"/.test(d)) __held.push([this, d]); else __send.call(this, d); }`);
      await camera('.primary', b);
      if (race) await b.until(`return __held.some(([, d]) => /"type":"offer"/.test(d))`, 10000);
      else await a.until(live, 20000);
      const shared = await b.evaluate(`return __pcs.at(-1).getTransceivers().filter((t) => t.receiver.track.kind === 'video').length === 1`);
      await camera('.stop', a);
      if (race) {
        await sleep(1000);
        await b.evaluate(`WebSocket.prototype.send = __send; for (const [ws, d] of __held) __send.call(ws, d)`);
      }
      await sleep(3000);
      check(`stopped slot (${stopper} stops${race ? ', as the other goes on' : ''}): the camera that stays is still received`, shared && (await a.until(live, 15000)), JSON.stringify({ shared }));
      await pair.a.close();
      await pair.b.close();
    }
  }
}

// --- Today's app never sends a lost offer again and takes none while it waits for the answer (#1589). ann is bent into
// it: her camera's offer is dropped however often it goes, and she takes `rollback` as `renderer/rtc.ts` does ---
async function lostOffer() {
  const { a, b, camera, live } = await cameraPair('lostoffer');
  await a.evaluate(`const send = WebSocket.prototype.send; window.__lost = []; WebSocket.prototype.send = function (d) {
    const offer = /"type":"offer"/.test(d) && d.match(/o=- [0-9]+ [0-9]+/)?.[0];
    if (offer && (!__lost.length || __lost.includes(offer))) return void __lost.push(offer);
    if (!this.__heard) (this.__heard = true), this.addEventListener('message', (e) => /"type":"rollback"/.test(e.data) && __pcs.at(-1).setRemoteDescription({ type: 'rollback', sdp: '' }).catch(() => {}));
    send.call(this, d);
  }`);
  await camera('.primary', a);
  const lost = await a.until(`return __lost.length > 0`, 10000);
  await sleep(1500);
  const none = await b.evaluate(`return !$('.tile video')`);
  // bob's room connection drops and comes back
  await b.evaluate(`const send = WebSocket.prototype.send; WebSocket.prototype.send = function (d) { WebSocket.prototype.send = send; this.close(); }`);
  await b.evaluate(`$('.voice-bar button:nth-child(1)').click()`); // Mute: something to send, so the socket is found
  check("lost offer of today's app: made again after the other's reconnect, on the same call", lost && none && (await b.until(live, 45000)) && (await b.evaluate(`return __pcs.length === 1`)), JSON.stringify([lost, none, await b.evaluate(`return __pcs.length`)]));
  await a.close();
  await b.close();
}

// --- One inbox across rooms (#625). ivy is a guest on a phone with both rooms
// saved; otto is signed in, so ivy has one conversation with him whichever room he is in ---
async function inboxAcross() {
  const { browser } = chromes[2];
  const fresh = async () => ({ ...chromes[2], ctx: (await browser('Target.createBrowserContext')).result.browserContextId });
  // a server of its own: a room believes a signed-in account only when it sees the address the app dialled
  const at = `http://127.0.0.1:${IWR}`;
  wrangler(IWR, IINSP, 'inbox', ['--local-upstream', `127.0.0.1:${IWR}`]); // its own state: an address makes only so many accounts a day
  if (!(await up(at))) throw new Error('the second wrangler dev did not start');
  const inRoom = (p, room) => p.until(`return $('.room-name .room-title')?.textContent === '${room}'`, 15000);
  const enter = async (p, room, name) => {
    await p.until(`return !!$('.join-card')`, 15000);
    await join(p, room, name);
    await inRoom(p, room);
  };
  const theirs = await fresh();
  let o = await page(false, theirs);
  await o.go(at);
  await o.until(`return !!$('#account-open') && !$('.join-card button.primary')?.disabled`, 15000);
  await click(o, '#account-open');
  await o.until(`return !!$('.acct-form')`);
  await clickText(o, '.sheet .segment button', 'Create account');
  await fill(o, '[aria-label=Username]', 'otto_w');
  await fill(o, '[aria-label=Password]', 'a long enough pw 1');
  await o.evaluate(`$('.acct-form').requestSubmit()`);
  await o.until(`return !!$('[data-recovery]')`, 30000);
  await clickText(o, '.sheet button', 'I saved it');
  await o.key('Escape');
  await o.until(`return !$('.sheet')`);
  await enter(o, 'depot', 'otto');
  const phone = await fresh();
  let ivy = await page(true, phone);
  await ivy.go(at);
  await enter(ivy, 'depot', 'ivy');
  await click(ivy, '.room-icon.add');
  await enter(ivy, 'annex', 'ivy');
  const say = (p, text) => p.evaluate(`${there(`$(".composer textarea")`)} const i = el; i.value = ${JSON.stringify(text)}; i.dispatchEvent(new Event('input', { bubbles: true })); $('.composer button[type=submit]').click()`);
  const lines = (p) => p.evaluate(`return $$('.inbox .msg .text').map((t) => t.textContent.trim()).join('|')`);
  const has = (p, words) => p.until(`return $$('.inbox .msg .text').some((t) => t.textContent.includes(${JSON.stringify(words)}))`, 20000);
  const badge = `$('.room-icon.dms .badge')?.textContent`;

  // otto writes from the depot while ivy sits in the annex: it arrives through her background room
  await o.until(`return $$('.members .person').some((p) => p.textContent.includes('ivy'))`, 20000);
  await o.evaluate(`$$('.members .person').find((p) => p.textContent.includes('ivy')).click()`);
  await o.until(`return !!$('.person-card')`);
  await clickText(o, '.person-card button', 'Message');
  await o.until(`return !!$('.inbox .composer textarea')`);
  await say(o, 'from the depot');
  check('inbox (#625): a DM from a background room counts on the button and in the tab title', await ivy.until(`return ${badge} === '1' && /^\\(1\\) /.test(document.title) && !$('.room-unread')`, 20000), await ivy.evaluate(`return document.title + ' ' + ${badge}`));
  // the other room: the same conversation
  await click(o, '.room-icon.add');
  await enter(o, 'annex', 'otto');
  await o.until(`return $$('.members .person').some((p) => p.textContent.includes('ivy'))`, 20000);
  await click(o, '.room-icon.dms');
  await o.until(`return !!$('.inbox .chan')`);
  await clickText(o, '.inbox .chan', 'ivy');
  await o.until(`return !!$('.inbox .composer textarea')`);
  await say(o, 'from the annex');
  await ivy.until(`return ${badge} === '2'`, 20000);
  await click(ivy, '.room-icon.dms');
  check('inbox: two rooms, one person, one conversation', await ivy.until(`return $$('.inbox .chan').length === 1 && $('.inbox .chan').getAttribute('aria-label') === 'otto, 2 unread'`), await ivy.evaluate(`return $('.inbox')?.textContent`));
  await click(ivy, '.inbox .chan');
  check('inbox: it holds both, oldest first, and opening it reads it', (await has(ivy, 'from the annex')) && (await lines(ivy)) === 'from the depot|from the annex' && (await ivy.until(`return !${badge} && !/^\\(/.test(document.title)`)), await lines(ivy));

  // otto goes: what ivy writes waits, survives a reload, and goes when they next share a room
  await o.close();
  await sleep(1500);
  // what another tab saved since (written here without its `storage` event, so only the re-read before a write sees it)
  await ivy.evaluate(`const d = JSON.parse(localStorage['inbox:']); d.blocked['another tab'] = 'zed'; localStorage['inbox:'] = JSON.stringify(d)`);
  await say(ivy, 'see you <b id=y>later</b>');
  check("inbox: a write keeps what another tab saved", await ivy.until(`return JSON.parse(localStorage['inbox:']).blocked['another tab'] === 'zed' && localStorage['inbox:'].includes('see you')`));
  await ivy.evaluate(`const d = JSON.parse(localStorage['inbox:']); delete d.blocked['another tab']; localStorage['inbox:'] = JSON.stringify(d)`);
  const waiting = `return $$('.inbox .msg').at(-1)?.textContent.includes('Waiting to send')`;
  check('inbox: nobody to send it to, so it says Waiting to send', await ivy.until(waiting), await ivy.evaluate(`return $('.inbox')?.textContent.slice(-200)`));
  const shots = async (p, name) => {
    if (!process.env.SHOTS) return;
    await p.evaluate(`localStorage.theme = 'system'`);
    for (const [w, h] of [[390, 844], [768, 1024], [1280, 800]]) {
      await p.send('Emulation.setDeviceMetricsOverride', { width: w, height: h, deviceScaleFactor: 1, mobile: w < 700 });
      for (const value of ['dark', 'light']) {
        await p.send('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-color-scheme', value }] });
        await sleep(500);
        await p.shot(`${name}-${w}-${value}`);
      }
    }
    await p.send('Emulation.setEmulatedMedia', { features: [] });
    await p.send('Emulation.setDeviceMetricsOverride', { width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
    await p.evaluate(`delete localStorage.theme`);
    await sleep(500);
  };
  await shots(ivy, 'inbox-conversation');
  await ivy.close();
  ivy = await page(true, phone);
  await ivy.go(at);
  await enter(ivy, 'annex', 'ivy');
  await click(ivy, '.room-icon.dms');
  await ivy.until(`return !!$('.inbox .chan')`);
  await shots(ivy, 'inbox-list');
  await click(ivy, '.inbox .chan');
  check('inbox: the conversation and the waiting message are there after a reload, as text', (await has(ivy, 'see you <b id=y>later</b>')) && (await ivy.until(waiting)) && (await ivy.evaluate(`return !document.getElementById('y')`)), await lines(ivy));
  o = await page(false, theirs);
  await o.go(at);
  await o.until(`return !!$('.join-card') || !!$('.room-icon.add')`, 15000);
  if (await o.evaluate(`return !$('.join-card')`)) await click(o, '.room-icon.add');
  await enter(o, 'depot', 'otto');
  check('inbox: it goes when they next share a room (a background one), once', (await ivy.until(`return !$('.inbox').textContent.includes('Waiting to send')`, 30000)) && (await o.until(`return ${badge} === '1'`, 20000)), await ivy.evaluate(`return $('.inbox')?.textContent.slice(-200)`));
  await click(o, '.room-icon.dms');
  await clickText(o, '.inbox .chan', 'ivy');
  await has(o, 'see you');
  await sleep(1000);
  check('inbox: …and he has one copy', (await o.evaluate(`return $$('.inbox .msg .text').filter((t) => t.textContent.includes('see you')).length`)) === 1, await lines(o));
  await shots(o, 'inbox-computer');

  // Block: hidden everywhere, listed under Blocked; what came while blocked stays out
  await ivy.evaluate(`$('.inbox [aria-label="Back"]').click()`);
  await ivy.until(`return !!$('.inbox .chan')`);
  await ivy.evaluate(`$('.inbox .chan').dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true }))`);
  await ivy.until(`return !!$('.sheet .rows button')`);
  await clickText(ivy, '.sheet .rows button', 'Block');
  check('inbox: Block takes the conversation off the list and lists them under Blocked', await ivy.until(`return !$('.sheet') && !$('.inbox .chan') && !!$('.inbox [aria-label="Unblock otto"]')`), await ivy.evaluate(`return $('.inbox')?.textContent`));
  await shots(ivy, 'inbox-blocked');
  await say(o, 'while blocked');
  await sleep(2000);
  check('inbox: nothing of theirs arrives while blocked', await ivy.evaluate(`return !${badge} && !$('.inbox .chan')`));
  await click(ivy, '.inbox [aria-label="Unblock otto"]');
  check('inbox: Unblock brings the history back, without what came meanwhile', (await ivy.until(`return !!$('.inbox .chan')`)) && (await click(ivy, '.inbox .chan'), await has(ivy, 'see you')) && !(await lines(ivy)).includes('while blocked'), await lines(ivy));

  // the off switch (Notifications)
  const dmSwitch = async () => {
    await ivy.evaluate(`$('.inbox [aria-label="Back"]')?.click()`);
    await ivy.evaluate(`$('.inbox [aria-label="Back"]')?.click()`);
    await ivy.until(`return !$('.inbox')`);
    await click(ivy, '.top [aria-label="More"]');
    await clickText(ivy, '.sheet .rows button', 'Notifications');
    await ivy.until(`return !!$('.sheet .switch-row')`);
    await clickText(ivy, '.sheet .switch-row', 'Direct messages');
    await ivy.key('Escape');
    await ivy.until(`return !$('.sheet')`);
    await click(ivy, '.room-icon.dms');
  };
  await dmSwitch();
  check('inbox: switched off, the list says so', await ivy.until(`return !$('.inbox .chan') && $('.inbox').textContent.includes('Direct messages are off (Settings, Notifications).')`), await ivy.evaluate(`return $('.inbox')?.textContent`));
  await shots(ivy, 'inbox-off');
  await say(o, 'while off');
  await sleep(2000);
  check('inbox: …and nothing is taken', await ivy.evaluate(`return !${badge}`));
  await dmSwitch();
  await ivy.until(`return !!$('.inbox .chan')`);
  await click(ivy, '.inbox [aria-label="Delete the conversation with otto"]');
  check('inbox: deleting a conversation asks first', await ivy.until(`return $('.question')?.textContent.includes('Delete the conversation with otto? Its history on this device goes.')`));
  await clickText(ivy, '.question button', 'Delete');
  check('inbox: …and it goes', await ivy.until(`return !$('.inbox .chan') && $('.inbox').textContent.includes('No conversations yet.')`));

  // a message waiting for a guest who left is theirs only: not a new guest's by the same name, nor one named as their id
  const guest = async (name) => {
    const p = await page(false, await fresh());
    await p.go(at);
    await enter(p, 'depot', name);
    return p;
  };
  await o.send('Emulation.setDeviceMetricsOverride', { width: 1280, height: 800, deviceScaleFactor: 1, mobile: false }); // the screenshots left it a phone
  const gusHere = `return $$('.members .person').some((p) => p.textContent.includes('gus'))`;
  const gus = await guest('gus');
  await o.evaluate(`$$('.sidebar .chan')[0].click()`);
  await o.until(gusHere, 20000);
  await o.evaluate(`$$('.members .person').find((p) => p.textContent.includes('gus')).click()`);
  await o.until(`return !!$('.person-card')`);
  await clickText(o, '.person-card button', 'Message');
  await o.until(`return $('.composer textarea')?.placeholder === 'Message @gus'`);
  await gus.close();
  await sleep(2000);
  await say(o, 'for the first gus only');
  await o.until(waiting);
  const id = await o.evaluate(`return Object.keys(localStorage).filter((k) => k.startsWith('inbox:')).flatMap((k) => Object.entries(JSON.parse(localStorage[k]).convs)).find(([, c]) => c.name === 'gus')[0].split(' ').pop()`);
  const others = [await guest('gus'), await guest(id.slice(0, 24))];
  await sleep(7000); // past a retry
  check('inbox: a waiting message for a guest who left goes to no new guest with their name or id', (await o.evaluate(waiting)) && (await Promise.all(others.map((p) => p.evaluate(`return !$('.room-icon.dms .badge') && !localStorage['inbox:']?.includes('first gus')`)))).every(Boolean), id + ' ' + (await lines(o)));
  for (const p of others) await p.close();
  // half-typed in a conversation: still there after a change of room
  const box = `$('.inbox .composer textarea')`;
  await o.evaluate(`const i = ${box}; i.value = 'half a thought'; i.dispatchEvent(new Event('input', { bubbles: true }))`);
  await click(o, '.room-icon[title="annex"]');
  await inRoom(o, 'annex');
  await click(o, '.room-icon.dms');
  check('inbox: a half-typed message is still there after switching rooms', await o.until(`return ${box}?.value === 'half a thought'`), await o.evaluate(`return ${box}?.value`));
  await o.evaluate(`const i = ${box}; i.value = ''; i.dispatchEvent(new Event('input', { bubbles: true }))`);

  // Ann's rooms are open (one of them behind) and Zoe signs in: nothing crosses, either way
  const signUp = async (p, name) => {
    await p.until(`return !!$('.acct-form')`);
    await clickText(p, '.sheet .segment button', 'Create account');
    await fill(p, '[aria-label=Username]', name);
    await fill(p, '[aria-label=Password]', 'a long enough pw 1');
    await p.evaluate(`$('.acct-form').requestSubmit()`);
    // rooms kept on this device are asked about too
    const keep = `$$('.sheet button').find((b) => b.textContent.trim() === 'Keep them here')`;
    await p.until(`return !!$('[data-recovery]') || !!${keep}`, 30000);
    await p.evaluate(`${keep}?.click()`);
    if (!(await p.until(`return !!$('[data-recovery]')`, 30000))) console.log('no recovery code', name, await p.evaluate(`return JSON.stringify([$$('.sheet').map((x) => x.textContent.slice(0, 200)), $('.toast')?.textContent, localStorage.accountUser])`));
    await clickText(p, '.sheet button', 'I saved it');
    await p.key('Escape');
  };
  const account = async (p) => {
    await click(p, '[aria-label="Settings"]');
    await section(p, 'account');
    await p.until(`return !!$('[data-account]')`);
    await click(p, '[data-account]');
  };
  const z = await page(false, await fresh());
  await z.go(at);
  await z.until(`return !!$('#account-open') && !$('.join-card button.primary')?.disabled`, 15000);
  await click(z, '#account-open');
  await signUp(z, 'ann_w');
  await enter(z, 'depot', 'ann');
  await click(z, '.room-icon.add');
  await enter(z, 'annex', 'ann');
  await click(o, '.room-icon[title="depot"]');
  await inRoom(o, 'depot');
  await o.evaluate(`$$('.sidebar .chan')[0].click()`); // the inbox hides the members
  await o.until(`return $$('.members .person').some((p) => p.textContent.includes('ann'))`, 20000);
  await o.evaluate(`$$('.members .person').find((p) => p.textContent.includes('ann')).click()`);
  await o.until(`return !!$('.person-card')`);
  await clickText(o, '.person-card button', 'Message');
  await o.until(`return $('.composer textarea')?.placeholder === 'Message @ann'`);
  await say(o, 'for ann');
  await z.until(`return !!localStorage['inbox:ann_w']?.includes('for ann')`, 20000);
  const otto = await z.evaluate(`return Object.keys(JSON.parse(localStorage['inbox:ann_w']).convs)[0]`);
  check('inbox: a send leaves no words behind outside the history', await o.evaluate(`return Object.entries(localStorage).every(([k, v]) => !k.startsWith('inboxSent:') || !v.includes('for ann'))`));
  await account(z);
  await z.until(`return !!$('.sheet')`);
  await clickText(z, '.sheet .rows button', 'Sign out');
  await z.until(`return $$('.sheet button').some((b) => b.textContent.trim() === 'Remove them')`, 20000);
  await clickText(z, '.sheet button', 'Keep them');
  await z.until(`return !$('.sheet')`);
  await account(z);
  await signUp(z, 'zoe_w');
  await z.until(`return !$('.sheet') && localStorage.accountUser === 'zoe_w'`);
  // as if Zoe had written to otto before, and it still waits
  await z.evaluate(`localStorage['inbox:zoe_w'] = JSON.stringify({ convs: { [${JSON.stringify(otto)}]: { name: 'otto', unread: 0, lines: [{ id: 1, mine: true, text: 'from zoe', ts: Date.now(), waiting: true }] } }, next: 2 }); dispatchEvent(new StorageEvent('storage', { key: 'inbox:zoe_w' }))`);
  await say(o, 'still for ann');
  await sleep(7000); // past a retry
  check("inbox: after a change of account, a room that still knows the last one brings nothing in", await z.evaluate(`return !localStorage['inbox:zoe_w'].includes('still for ann') && !$('.room-icon.dms .badge')`), await z.evaluate(`return localStorage['inbox:zoe_w']`));
  check('inbox: …and sends nothing of the new one out', (await z.evaluate(`return localStorage['inbox:zoe_w'].includes('"waiting":true')`)) && !(await lines(o)).includes('from zoe'), await lines(o));
  await account(z);
  await z.until(`return !!$('.sheet')`);
  await clickText(z, '.sheet .rows button', 'Sign out');
  await z.until(`return $$('.sheet button').some((b) => b.textContent.trim() === 'Remove them')`, 20000);
  check('inbox: signing out says the direct messages would go', await z.evaluate(`return $('.sheet .confirm').textContent.includes('direct messages and jam key') && $('.sheet .confirm').textContent.includes('will be gone for good')`), await z.evaluate(`return $('.sheet .confirm').textContent`));
  await clickText(z, '.sheet button', 'Remove them');
  await sleep(2000); // the page reloads
  check('inbox: "Remove them" takes the history with it, and nothing writes it back', await z.until(`return !!$('.join-card') && !localStorage['inbox:zoe_w'] && !Object.keys(localStorage).some((k) => k.startsWith('inboxSent:'))`, 15000), await z.evaluate(`return Object.keys(localStorage).join() + ' ' + localStorage['inbox:zoe_w']`));
  await z.close();
  await ivy.close();

  // otto's other computer: his conversation with another account comes through his own (#625, #1589). One with a
  // guest, as ivy's, stays on its device
  await o.go(at); // a reload: its account sends what it has at once, not at the next five minutes
  await o.until(`return !!$('.room-icon.dms')`, 20000);
  const second = await page(false, await fresh());
  await second.go(at);
  await second.until(`return !!$('#account-open') && !$('.join-card button.primary')?.disabled`, 15000);
  await click(second, '#account-open');
  await second.until(`return !!$('.acct-form')`);
  await fill(second, '[aria-label=Username]', 'otto_w');
  await fill(second, '[aria-label=Password]', 'a long enough pw 1');
  await second.evaluate(`$('.acct-form').requestSubmit()`);
  await second.until(`return !$('.acct-form')`, 30000);
  await sleep(3000); // the account's settings came: the page reloads
  if (!(await second.until(`return !!$('.room-icon.dms')`, 5000))) await enter(second, 'depot', 'otto');
  await second.until(`return !!$('.room-icon.dms')`, 20000);
  await click(second, '.room-icon.dms');
  const came = await second.until(`const b = $$('.inbox .chan').find((x) => x.textContent.includes('ann')); b?.click(); return !!b`, 30000);
  check('inbox: the history follows you to your other devices', !!came && (await has(second, 'still for ann')) && (await lines(second)).includes('for ann|still for ann'), await second.evaluate(`return $('.inbox')?.textContent ?? $('body').textContent.slice(0, 200)`));
  check('inbox: …and says where it is kept', await second.until(`return $('.inbox .kept')?.textContent === "Kept on your devices, encrypted on your account. Pictures aren't kept."`, 10000), await second.evaluate(`return $('.inbox .kept')?.textContent`));
  await second.close();
  await o.close();
}

// --- #1448: every way out of a room lets the mic go; a shared computer's sign-out; the board's sounds under the CSP; the
// screen while recording; a mixer the browser suspended; a take whose sound went away while it started; a crashed core ---
const SPY = `{ window.__streams = []; const gum = navigator.mediaDevices.getUserMedia.bind(navigator.mediaDevices); navigator.mediaDevices.getUserMedia = async (c) => { const s = await gum(c); __streams.push(s); return s; };
  window.__csp = []; document.addEventListener('securitypolicyviolation', (e) => __csp.push(e.effectiveDirective + ' ' + e.blockedURI));
  window.__played = []; const A = Audio; window.Audio = function (src) { const a = new A(src); __played.push(a); return a; };
  const AC = AudioContext; window.AudioContext = class extends AC { constructor(...a) { super(...a); if (a[0]?.latencyHint === 'interactive') window.__mix = this; } };
  window.__wake = 0; if (navigator.wakeLock) navigator.wakeLock.request = async () => { __wake++; const l = new EventTarget(); l.release = async () => { __wake--; }; return l; };
  Object.defineProperty(document, 'visibilityState', { configurable: true, get: () => 'visible' }); // headless on a Mac may call the window hidden
  const lock = navigator.locks.request.bind(navigator.locks); navigator.locks.request = (...a) => (window.__gate ? __gate.then(() => lock(...a)) : lock(...a));
  window.__locks = []; const say = WebSocket.prototype.send; WebSocket.prototype.send = function (d) { const m = typeof d === 'string' && d.match(/"do":"((un)?lock)"/); if (m) __locks.push(m[1]); return say.call(this, d); }; }`;
const live = `__streams.flatMap((s) => s.getTracks()).filter((t) => t.readyState === 'live').map((t) => t.kind)`;
async function waysOut() {
  const room = `out${Date.now().toString(36)}`;
  const device = async (gate) => {
    const o = { ...chromes[2], ctx: (await chromes[2].browser('Target.createBrowserContext', {})).result.browserContextId };
    const p = await page(false, o);
    await p.send('Page.addScriptToEvaluateOnNewDocument', { source: SPY + (gate ? `localStorage.gate = 'on';` : '') });
    await p.send('Network.enable');
    await p.send('Network.setBlockedURLs', { urls: ['*myinstants.com*'] }); // the policy is checked first; nothing leaves this PC
    await p.go(SITE);
    return { ...p, again: async () => { const q = await page(false, o); await q.send('Page.addScriptToEvaluateOnNewDocument', { source: SPY }); await q.go(SITE); return q; } };
  };
  const enter = async (p, name, r = room) => {
    await join(p, r, name);
    await p.until(`return !!$('.composer textarea')`, 15000);
  };
  const voice = async (p) => {
    await p.evaluate(`$('.voice-chan').click()`);
    await p.until(`return !!$('.voice-card .join-voice')`);
    await p.evaluate(`$('.voice-card .join-voice').click()`);
    await p.until(`return !!$('.voice-bar') && ${live}.includes('audio')`, 15000);
  };
  const ann = await device();
  await enter(ann, 'ann');

  // the soundboard: a friend's sound reaches ann and the page's policy lets its address through
  await voice(ann);
  const sam = client(room, { port: WR });
  await sam.join('sam', 'pf-web-test-pw');
  await sam.next('welcome');
  const url = 'https://www.myinstants.com/media/sounds/pf-test.mp3';
  await sam.send({ t: 'voice', joined: true, channel: 'lounge' });
  await sam.send({ t: 'board', do: 'add', name: 'bruh', url });
  await sleep(500);
  await sam.send({ t: 'sound', url });
  await ann.until(`return __played.some((a) => a.src === ${JSON.stringify(url)})`, 10000);
  await sleep(500);
  check("soundboard: a friend's sound plays; the CSP lets myinstants.com's media through", await ann.evaluate(`return __played.length > 0 && __csp.length === 0`), await ann.evaluate(`return JSON.stringify([__played.map((a) => a.src), __csp])`));

  // a mixer graph the browser suspended (a phone call): it starts again by itself, on tab return and on a tap
  const bob = await device(true);
  await enter(bob, 'bob');
  await voice(bob);
  await bob.until(`return window.__mix?.state === 'running'`);
  const woke = async (how) => bob.evaluate(`const c = __mix, f = c.onstatechange; if (${how !== 'statechange'}) c.onstatechange = null; await c.suspend(); ${how === 'tab' ? "document.dispatchEvent(new Event('visibilitychange'));" : how === 'tap' ? "dispatchEvent(new PointerEvent('pointerup'));" : ''} await new Promise((r) => setTimeout(r, 700)); const s = c.state; c.onstatechange = f; if (s !== 'running') await c.resume(); return s`);
  for (const [how, words] of [['statechange', 'by itself'], ['tab', 'on tab return'], ['tap', 'on the next tap']]) {
    const s = await woke(how);
    check(`mixer: a suspended graph resumes ${words}`, s === 'running', s);
  }

  // kicked, with the camera on (a ban is the same way out to the page; the room won't ban an address the admin shares)
  await bob.evaluate(`$('.voice-bar .cam').click()`);
  await bob.until(`return !!$('.sheet .dialog-buttons button.primary:not(:disabled)')`, 10000);
  await bob.evaluate(`$('.sheet .dialog-buttons button.primary').click()`);
  await bob.until(`return ${live}.includes('video')`, 10000);
  const people = async () => {
    await ann.evaluate(`$('.top [aria-label="More"]').click()`);
    await ann.until(`return !!$('.sheet .rows')`);
    await clickText(ann, '.sheet .rows button', 'Room settings');
    await ann.until(`return !!$('[data-section=people]')`);
    await click(ann, '[data-section=people]');
  };
  const out = async (who, chip) => {
    await ann.until(`return $$('.people-list li').some((l) => l.textContent.includes(${JSON.stringify(who)}))`, 10000);
    await ann.evaluate(`[...$$('.people-list li').find((l) => l.textContent.includes(${JSON.stringify(who)})).querySelectorAll('.chip')].find((c) => c.textContent.includes(${JSON.stringify(chip)})).click()`);
    await ann.until(`return !!$('.question')`);
    await ann.evaluate(`$$('.question button').at(-1).click()`);
  };
  const gone = async (p, way) => {
    await p.until(`return !!$('.join-card')`, 10000);
    check(`${way}: the mic and camera close`, await p.until(`return ${live}.length === 0`, 5000), await p.evaluate(`return JSON.stringify([${live}, $('.join-status')?.textContent])`));
  };
  await people();
  await out('bob', 'Kick');
  await gone(bob, 'kicked');
  // a crash in the core (a wasm trap): the page says so, with Reload, and the mic is closed
  const dee = await device();
  await enter(dee, 'dee');
  await voice(dee);
  const before = errors.length;
  await dee.evaluate(`setTimeout(() => { throw new WebAssembly.RuntimeError('unreachable: secret words') }); await new Promise((r) => setTimeout(r, 300))`);
  errors.splice(before); // thrown by this check
  const said = await dee.evaluate(`return JSON.stringify([$('dialog.crashed')?.textContent ?? '', ${live}])`);
  check('a crash in the core: "Something broke. Reload the page." with Reload, no detail, and the mic closed', said === JSON.stringify(['Something broke. Reload the page.Reload', []]), said);

  // the room deleted under someone in voice
  const eve = await device();
  await enter(eve, 'eve');
  await voice(eve);
  await click(ann, '[aria-label="Back to all settings"]');
  await click(ann, '[data-section=danger]');
  await clickText(ann, '.sheet .rows button', 'Delete room');
  await ann.until(`return !!$('.question')`);
  await ann.evaluate(`$$('.question button').at(-1).click()`);
  await gone(eve, 'room deleted');
  check('room deleted: the admin who deleted it too', await ann.until(`return ${live}.length === 0`, 5000), await ann.evaluate(`return JSON.stringify(${live})`));

  // recording (not in voice): the screen stays on; a take whose audio context went away while it started lets the lock go
  const rec = await device();
  await rec.send('Page.addScriptToEvaluateOnNewDocument', { source: LOOPBACK });
  await rec.go(`${SITE}/?rec`);
  await enter(rec, 'rio', `${room}r`);
  const pal = client(`${room}r`, { port: WR });
  await pal.join('pal', 'pf-web-test-pw');
  await pal.next('welcome');
  await pal.send({ t: 'jam', do: 'new', name: 'Take out', bpm: 120 });
  await pal.next('jamSong');
  const song = async () => {
    await clickText(rec, '.sidebar .chan', 'Jam room'); // shows the list, or the song already open
    await rec.until(`return !!$('.main .song') || /Take out/.test($('.songs')?.textContent ?? '')`, 10000);
    if (!(await rec.evaluate(`return !!$('.main .song')`))) await clickText(rec, '.song-row', 'Take out');
    await rec.until(`return !!$('.main .song .transport')`, 10000);
  };
  await song();
  await clickText(rec, '.recorder .chip', 'Record a new track');
  await rec.until(`return /Wear headphones/.test($('dialog')?.textContent ?? '')`);
  await clickText(rec, 'dialog button', 'Got it');
  await rec.until(`return !$('dialog[open]')`);
  await clickText(rec, '.recorder .chip', 'Record');
  await rec.until(`return /Stop/.test($('.rec-button').textContent)`, 10000);
  check('record: the screen is kept awake while recording, out of voice', await rec.until(`return __wake === 1`, 3000), await rec.evaluate(`return String(__wake)`));
  await sleep(1000);
  await clickText(rec, '.recorder .chip', 'Stop');
  check('record: …and let go after it', await rec.until(`return __wake === 0 && !$('.rec-button')?.disabled`, 20000), await rec.evaluate(`return String(__wake)`));
  await rec.evaluate(`window.__gate = new Promise((r) => (window.__open = r))`);
  await clickText(rec, '.recorder .chip', 'Record');
  await sleep(1500); // the room's lock is ours; the take waits
  await clickText(rec, '.sidebar .chan', 'general'); // leaving the song closes its audio context
  await rec.evaluate(`__open(); window.__gate = null`);
  await sleep(2500);
  await song();
  const state = await rec.evaluate(`const db = await new Promise((r) => { const o = indexedDB.open('pf-takes'); o.onsuccess = () => r(o.result); });
    const kept = await new Promise((r) => { const q = db.transaction('takes').objectStore('takes').count(); q.onsuccess = () => r(q.result); });
    return JSON.stringify([$('.rec-button')?.textContent.trim(), /song was closed/.test($('.recorder')?.textContent), kept, __locks.slice(-2), ${live}])`);
  check("record: the song left while Record starts: no take runs, none is kept, the mic is closed, the room's lock let go", state === JSON.stringify(['Record', true, 0, ['lock', 'unlock'], []]), state);
  await sharedComputer();
}

// --- "Remove them" on a shared computer: nothing of the last person stays, in this tab, another one, or storage ---
async function sharedComputer() {
  const user = `gone${Date.now().toString(36)}`;
  const room = `shared${Date.now().toString(36)}`;
  const o = { ...chromes[2], ctx: (await chromes[2].browser('Target.createBrowserContext', {})).result.browserContextId };
  const p = await page(false, o);
  await p.go(SITE);
  await p.until(`return !!$('#account-open') && !$('.join-card button.primary')?.disabled`, 15000);
  await click(p, '#account-open');
  await clickText(p, '.sheet .segment button', 'Create account');
  await fill(p, '[aria-label=Username]', user);
  await fill(p, '[aria-label=Password]', 'a long enough pw 1');
  await p.evaluate(`$('.acct-form').requestSubmit()`);
  await p.until(`return !!$('[data-recovery]')`, 20000);
  await clickText(p, '.sheet button', 'I saved it');
  await p.until(`return /this one/.test($('.sheet')?.textContent ?? '')`, 15000);
  await p.key('Escape');
  await p.until(`return !$('.sheet')`);
  await join(p, room, 'gia');
  await p.until(`return !!$('.composer textarea')`, 20000);
  await sleep(6000); // a scan every 2 s, the send 1.5 s later: the account has the room
  await fill(p, '.composer textarea', 'half typed, not for others');
  // a take that never reached the room
  await p.evaluate(`const db = await new Promise((r) => { const o = indexedDB.open('pf-takes', 1); o.onupgradeneeded = () => { o.result.createObjectStore('takes', { keyPath: 'id' }); o.result.createObjectStore('chunks', { keyPath: ['id', 'n'] }); }; o.onsuccess = () => r(o.result); });
    const t = db.transaction(['takes', 'chunks'], 'readwrite'); t.objectStore('takes').put({ id: 'left', room: 'x', song: 'x', songName: 'x', ts: 0 }); t.objectStore('chunks').put({ id: 'left', n: 0, pcm: new Float32Array(8) }); await new Promise((r) => (t.oncomplete = r))`);
  const other = await page(false, o); // a second tab, on the join card with the room's password filled in
  await other.go(SITE);
  await other.until(`return !!$('.room-row') && !!$('.join-card [type=password]').value`, 15000);
  await click(p, '.me-row [aria-label="Settings"]');
  await section(p, 'account');
  await p.until(`return !!$('[data-account]')`);
  await click(p, '[data-account]');
  await p.until(`return !!$$('.sheet .rows button').find((x) => x.textContent.trim() === 'Sign out')`);
  await clickText(p, '.sheet .rows button', 'Sign out');
  await p.until(`return /Remove them/.test(document.body.textContent)`, 15000);
  const count = `const db = await new Promise((r) => { const o = indexedDB.open('pf-takes'); o.onsuccess = () => r(o.result); }); return new Promise((r) => { const q = db.transaction('takes').objectStore('takes').count(); q.onsuccess = () => r(q.result); })`;
  await clickText(p, '.sheet button', 'Remove them');
  const asked = await p.until(`return /1 take on this device was never sent/.test($('.question')?.textContent ?? '')`, 5000);
  if (asked) await clickText(p, '.question button', 'Cancel');
  check('sign out, Remove them: unsent takes are asked about with their number; Cancel keeps everything', asked && (await p.evaluate(count)) === 1 && !!(await p.until(`return !!localStorage.rooms && !$('.question') && /Remove them/.test(document.body.textContent)`)));
  if (asked) {
    await clickText(p, '.sheet button', 'Remove them');
    await p.until(`return !!$('.question')`);
    await clickText(p, '.question button', 'Delete');
  }
  await sleep(4000);
  const left = (t) => t.evaluate(`return JSON.stringify({ card: !!$('.join-card'), rows: $$('.room-row, .rail .room-icon:not(.add)').length, filled: $$('.join-card input').map((i) => i.value).join(''), stored: ['rooms', 'roomLooks', 'drafts', 'address', 'name'].filter((k) => !['', '[]', '{}'].includes(localStorage[k] ?? '')) })`);
  const empty = JSON.stringify({ card: true, rows: 0, filled: '', stored: [] });
  const mine = await left(p);
  check('…Delete: the join card, no rooms, no name or password filled in, no looks or drafts kept, the take gone', mine === empty && (await p.evaluate(count)) === 0, mine);
  const theirs = await left(other);
  check('…a second open tab is emptied too', theirs === empty, theirs);
  await join(other, `${room}next`, 'next');
  await other.until(`return !!$('.composer textarea')`, 20000);
  check('…and the next person joining there writes none of it back', await other.until(`return JSON.parse(localStorage.rooms ?? '[]').map((r) => r.address).join() === ${JSON.stringify(`${room}next`)}`, 5000), await other.evaluate(`return localStorage.rooms`));
}

try {
  rules(check);
  const room = `web${Date.now().toString(36)}`;
  const a = await page(true);
  const b = await page(false);

  // --- The web app ---
  const h = await fetch(SITE);
  check('the web app can\'t be shown inside another site', h.headers.get('x-frame-options') === 'DENY' && /frame-ancestors 'none'/.test(h.headers.get('content-security-policy') ?? ''), `${h.headers.get('x-frame-options')}`);
  await a.go(SITE);
  const card = await a.until(`return $('.join-card button.primary')?.textContent === 'Join' && $('.join-card').getBoundingClientRect().width <= 390`);
  check('connect card fits a 390 px phone (Loading… until the core is up, then Join)', card);
  // the licence notices (#1602): written and linked together, or (no cargo-about on this computer) neither
  const notices = await fetch(`${SITE}/licenses.txt`).then((r) => r.text(), () => '');
  const written = fs.existsSync(path.join(DIST, 'licenses.txt'));
  check('licences: the join card links to the notices when the build has them', (await a.evaluate(`return !!$('.join-card a[href="/licenses.txt"]')`)) === written && (!written || ['\nsvelte ', 'Lucide icons', 'used by:', ' wasm-bindgen '].every((s) => notices.includes(s))), written ? `${notices.length} chars` : 'no cargo-about: not built');
  await join(a, '192.168.1.20', 'ann');
  check('an IP address is refused with a clear message', await a.until(`return /desktop app/.test($('.join-status').textContent)`));
  check('browser mode: no Host, zoom or Add app', await a.evaluate(`return !/Host|Zoom|Add app/.test(document.body.textContent)`));

  await join(a, room, 'ann');
  check('a phone joins a room by name', await a.until(`return !!$('.tabs')`, 15000), await a.evaluate(`return $('.join-status')?.textContent ?? ''`));
  check(
    "phone layout (#1124): the top bar on top, the messages, the message box right above the tabs, the tabs at the bottom",
    await a.until(`const t = $('.top').getBoundingClientRect(), m = $('.messages').getBoundingClientRect(), c = $('.composer').getBoundingClientRect(), b = $('.tabs').getBoundingClientRect();
      return t.top === 0 && m.top >= t.bottom && m.height > 300 && b.top - c.bottom >= 0 && b.top - c.bottom < 10 && Math.abs(b.bottom - innerHeight) < 1`),
    await a.evaluate(`return ['.top', '.messages', '.composer', '.tabs'].map((s) => { const r = $(s)?.getBoundingClientRect(); return r ? s + ' ' + (r.top | 0) + '-' + (r.bottom | 0) : s + ' none'; }).join(', ')`)
  );
  check('phone: Send is an icon (send-horizontal), GIF the word as today', await a.evaluate(`const s = $('.composer button[type=submit]'); return !!s.querySelector('svg') && s.textContent.trim() === '' && $('.gif-btn').textContent === 'GIF'`));
  await a.shot('web-phone-chat');
  await b.go(SITE);
  await join(b, room, 'bob');
  await b.until(`return !!$('.top')`, 15000);
  const aside = accountAndDiscord(room);
  const takesDone = recording().then(songsAndNotes).then(songWide).then(pictureKeys).then(roomLooks).then(channelAdmin).then(invites).then(accessPage).then(pianoRoll).then(alsoIn).then(inviteByWho).then(waysOut).then(inboxAcross).then(crossedOffers).then(lateAnswer).then(stoppedSlot).then(lostOffer); // their own rooms, in the third Chrome
  takesDone.catch(() => {});
  aside.catch(() => {}); // awaited below: a failure shows there

  // --- Phones ---
  check('#649 phone shell: four tabs, a computer has none', (await a.evaluate(`return $$('.tabs .tab').map((t) => t.textContent).join()`)) === 'Chat,Voice,Jams,People' && !(await b.evaluate(`return !!$('.tabs') || !!$('.menu-btn')`)));
  check('Chat tab: ☰, the channel and ⋯ on top, both icons', await a.evaluate(`return /^# /.test($('.top .title').textContent) && ['.menu-btn', '.top [aria-label="More"]'].every((s) => !!$(s + ' svg') && !$(s).textContent.trim())`));
  check('phone: joining leaves the message box unfocused', await a.evaluate(`return document.activeElement?.tagName !== 'INPUT'`));

  // untrusted text is text
  await b.until(`return !!$('.composer textarea')`);
  await b.evaluate(`const i = $('.composer textarea'); i.value = '<b id=x>hi</b>'; i.dispatchEvent(new Event('input', { bubbles: true })); $('.composer button[type=submit]').click()`);
  check('a message from a friend shows as text, never markup', await a.until(`return $$('.msg .text').some((t) => t.textContent.includes('<b id=x>hi</b>')) && !document.getElementById('x')`));

  // the dot on ☰ and the Chat tab while away
  await a.tap('.tab:nth-child(4)');
  await b.evaluate(`const i = $('.composer textarea'); i.value = 'news'; i.dispatchEvent(new Event('input', { bubbles: true })); $('.composer button[type=submit]').click()`);
  check('phone: a dot on the Chat tab and on ☰ while away', await a.until(`return $('.tab.dot') && $('.menu-btn.dot')`));
  check('People tab: ☰ and People on top', await a.evaluate(`return $('.top .title').textContent === 'People' && !!$('.menu-btn')`));
  await a.tap('.tab:nth-child(1)');
  check('phone: the dot clears on return', await a.until(`return !$('.tab.dot') && !$('.menu-btn.dot')`));

  // the drawer
  await a.tap('.menu-btn');
  check('phone: ☰ opens the drawer', await a.until(`return $('.drawer.open') && $('.drawer').contains(document.activeElement)`));
  check('phone: the drawer takes the focus (what\'s behind it inert)', await a.evaluate(`return $('.behind').inert`));
  await a.evaluate(`document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))`);
  check('phone: Escape closes the drawer, the focus back on ☰', await a.until(`return !$('.drawer.open') && document.activeElement === $('.menu-btn')`));
  for (const [x, step] of [[4, 0], [30, 1], [70, 2], [120, 3]]) await a.touch(step ? 'touchMove' : 'touchStart', x, 400);
  await a.touch('touchEnd', 120, 400);
  check('phone: a swipe right from the left edge opens the drawer', await a.until(`return !!$('.drawer.open')`));
  await a.evaluate(`$('.drawer-scrim').click()`);
  check('phone: the scrim closes the drawer', await a.until(`return !$('.drawer.open')`));

  // the Voice tab
  const vc = await a.evaluate(`return $$('.drawer .chan').filter((c) => c.matches('.voice-chan')).length`);
  await a.tap('.tab:nth-child(2)');
  check('Voice tab before joining: a card per voice channel with Join', vc > 0 && (await a.until(`return $$('.voice-card .join-voice').length === ${vc}`)), `${vc} channels`);
  await a.tap('.menu-btn');
  await a.until(`return !!$('.drawer.open')`);
  await a.evaluate(`$$('.drawer .chan').find((c) => c.matches('.voice-chan')).click()`);
  check('phone: a voice channel tapped in the drawer only previews it', await a.until(`return $('.voice-card.picked') && document.activeElement === $('.voice-card.picked .join-voice') && !$('.voice-bar')`));
  await a.evaluate(`$('.voice-card.picked .join-voice').click()`);
  check('phone: Join on the card joins it', await a.until(`return !!$('.voice-bar')`));
  check('Voice tab: ☰ and the voice channel on top, a green dot on the tab', await a.until(`return $('.top .title').textContent !== 'Voice' && !!$('.menu-btn') && !!$('.tab.live')`));
  check('the voice bar: Lucide icons in round buttons (Mute, Deafen, Leave), none a text glyph', await a.evaluate(`const b = $$('.voice-bar button'); return b.length >= 3 && b.every((x) => x.querySelector('svg') && !x.textContent.trim() && getComputedStyle(x).borderRadius === '50%' && x.getBoundingClientRect().width >= 44)`));

  // --- Web voice audio (pf-wasm's calls): B joins A's call; WebRTC stats, never sound ---
  await b.evaluate(`$$('.sidebar .chan').find((c) => c.matches('.voice-chan')).click()`);
  await b.until(`return !!$('.voice-card.picked .join-voice')`);
  await b.evaluate(`$('.voice-card.picked .join-voice').click()`);
  // packets sent and received, and the loudest received level, over every live call on the page
  const STATS = `let s = { sent: 0, recv: 0, level: 0 };
    for (const pc of __pcs.filter((p) => p.connectionState === 'connected'))
      (await pc.getStats()).forEach((r) => {
        if (r.kind !== 'audio') return;
        if (r.type === 'outbound-rtp') s.sent += r.packetsSent;
        if (r.type === 'inbound-rtp') (s.recv += r.packetsReceived), (s.level = Math.max(s.level, r.audioLevel ?? 0));
      });
    return s;`;
  // what a watcher of a share has, printed when a share check fails: never offered, never sent, stalled or not watched
  const WATCHER = `return (async () => {
    const w = $('.stage-card .primary')?.getBoundingClientRect();
    const o = { card: !!w, over: w && document.elementFromPoint(w.x + w.width / 2, w.y + w.height / 2)?.outerHTML.slice(0, 80), videos: $$('.share-video, .share video').map((v) => v.videoWidth + 'x' + v.videoHeight), peers: [] };
    for (const pc of __pcs.filter((p) => p.connectionState !== 'closed')) {
      const stats = [...(await pc.getStats()).values()].filter((r) => r.type === 'inbound-rtp' && r.kind === 'video');
      o.peers.push({ pc: pc.connectionState, video: pc.getTransceivers().filter((t) => t.receiver.track.kind === 'video').map((t) => t.currentDirection + ' ' + t.receiver.track.readyState), in: stats.map((r) => ({ frames: r.framesDecoded, bytes: r.bytesReceived })) });
    }
    return JSON.stringify(o);
  })()`;
  const flow = async (p) => {
    const s0 = await p.evaluate(STATS);
    await sleep(1500);
    const s1 = await p.evaluate(STATS);
    return { sent: s1.sent - s0.sent, recv: s1.recv - s0.recv, level: s1.level };
  };
  check('web call: the two pages connect', (await a.until(`return __pcs.some((p) => p.connectionState === 'connected')`, 20000)) && (await b.until(`return __pcs.some((p) => p.connectionState === 'connected')`, 5000)));
  await sleep(1000);
  const [fa, fb] = [await flow(a), await flow(b)];
  // the computer's level: desktop Chrome pulls a received track into Web Audio (the iPhone's path) only for a media element
  check('web call: audio packets and levels flow both ways', fa.sent > 50 && fa.recv > 50 && fb.sent > 50 && fb.recv > 50 && fb.level > 0, JSON.stringify({ fa, fb }));
  check(
    "web call: both descriptions carry desktop's Opus munge (stereo, cbr, 10 ms)",
    await a.evaluate(`const pc = __pcs.find((p) => p.connectionState === 'connected'); return [pc.localDescription.sdp, pc.remoteDescription.sdp].every((d) => ['stereo=1', 'sprop-stereo=1', 'maxaveragebitrate=510000', 'cbr=1', 'a=ptime:10'].every((p) => d.includes(p)))`),
    await a.evaluate(`const pc = __pcs.find((p) => p.connectionState === 'connected'); return pc.localDescription.sdp.split('\\r\\n').filter((l) => /fmtp|ptime/.test(l)).join(' | ')`)
  );
  check('web call: one call each (no glare)', (await a.evaluate(`return __pcs.length`)) === 1 && (await b.evaluate(`return __pcs.length`)) === 1);
  // printed when the ring check fails: what the meter reads (the newest packet's level, polled), what the stats say
  const HEARD = `return (async () => {
    const o = { tiles: $$('.tile .avatar').map((x) => x.className), contexts: (globalThis.__ctx ?? []).map((c) => c.state), audio: $$('audio').map((x) => (x.paused ? 'paused' : 'playing') + ' ' + x.volume), receivers: [] };
    for (const pc of __pcs.filter((p) => p.connectionState === 'connected')) for (const r of pc.getReceivers().filter((x) => x.track.kind === 'audio')) {
      const seen = [];
      for (let n = 0; n < 60; n++) {
        const s = r.getSynchronizationSources()[0];
        seen.push(s ? Math.round((s.audioLevel ?? -1) * 1000) / 1000 : null);
        await new Promise((f) => setTimeout(f, 50));
      }
      const s = r.getSynchronizationSources()[0];
      const stats = [...(await r.getStats()).values()].find((x) => x.type === 'inbound-rtp');
      o.receivers.push({ track: r.track.readyState + (r.track.muted ? ' muted' : ''), over: seen.filter((x) => x > 0.02).length + '/' + seen.length, max: Math.max(...seen), levels: seen.slice(0, 30).join(' '), age: s && [Math.round(performance.now() - s.timestamp), Math.round(Date.now() - s.timestamp)], packets: stats?.packetsReceived, energy: stats?.totalAudioEnergy, seconds: stats?.totalSamplesDuration });
    }
    return JSON.stringify(o);
  })()`;
  // the fake mic beeps, so the friend's ring lights (CallVm.speaking) and no tile still says Connecting…
  check("a friend's tile lights the speaking ring (the fake mic's beep)", await b.until(`return $$('.tile .avatar.speaking').length === 1`, 8000), await b.evaluate(HEARD));
  check('a connected friend no longer says Connecting…', await b.evaluate(`return !$$('.tile').some((t) => t.textContent.includes('Connecting'))`));
  // a short sound (a clap, the fake mic's 100 ms beep every 600) must not slip between two looks at the level
  await b.evaluate(`window.__sources = RTCRtpReceiver.prototype.getSynchronizationSources; window.__burst = 0; RTCRtpReceiver.prototype.getSynchronizationSources = () => [{ timestamp: performance.timeOrigin + performance.now(), audioLevel: performance.now() >= __burst && performance.now() < __burst + 90 ? 0.5 : 0 }]`);
  const ring = `$$('.tile').some((t) => !t.querySelector('.you') && !!t.querySelector('.avatar.speaking'))`;
  let lit = 0;
  for (let n = 0; n < 6; n++) {
    await b.until(`return !(${ring})`, 5000);
    await b.evaluate(`window.__burst = performance.now() + ${100 + n * 37}`);
    if (await b.until(`return ${ring}`, 1500)) lit++;
  }
  await b.evaluate(`RTCRtpReceiver.prototype.getSynchronizationSources = window.__sources`);
  check('web call: a 90 ms sound lights the speaking ring every time', lit === 6, `${lit} of 6`);
  // the packet-loss hint (pf-core's rule on pf-wasm's getStats feed): a fake report says every friend's receiver lost 20%
  // of our audio; five polls (10 s) later the quiet chip suggests High, and one good poll clears it
  check('web call: getStats is polled calmly and no hint shows on a clean call', await b.evaluate(`let n = 0; const o = RTCPeerConnection.prototype.getStats; RTCPeerConnection.prototype.getStats = function (...x) { n++; return o.apply(this, x); }; await new Promise((r) => setTimeout(r, 4500)); RTCPeerConnection.prototype.getStats = o; return n >= 1 && n <= 4 && !$('.loss-hint')`));
  await b.evaluate(`window.__realStats = RTCPeerConnection.prototype.getStats; RTCPeerConnection.prototype.getStats = async () => new Map([['r', { type: 'remote-inbound-rtp', kind: 'audio', fractionLost: 0.2, roundTripTime: 0.05 }]])`);
  check('web call: five lossy polls show the chip "losing packets: try High." (round trip in its tooltip)', await b.until(`return $('.loss-hint')?.textContent.trim() === 'Audio to friends is losing packets: try High.' && $('.loss-hint').title === 'Round trip to friends: 50 ms'`, 25000), await b.evaluate(`return $('.loss-hint')?.outerHTML ?? 'none'`));
  await b.evaluate(`RTCPeerConnection.prototype.getStats = window.__realStats`);
  check('web call: a good poll clears the chip', await b.until(`return !$('.loss-hint')`, 15000));
  // --- Calls (#1125): the cues, Audio quality, delays, call states ---
  check('cues: B joining plays the knock on A (three thumps scheduled on Web Audio), never a sound', await a.until(`return __oscn === 3`), await a.evaluate(`return __oscn`));
  check('call states: the voice bar went amber while B was connecting, and clears once it is up', (await a.evaluate(`return __amber`)) && (await a.until(`return !$('.voice-bar.connecting')`)));
  check('call grid: a tile per person tinted in their colour, "you" on yours', await a.evaluate(`return $$('.tile').length === 2 && $$('.tile').every((t) => /^#/.test(t.style.getPropertyValue('--tc'))) && $('.tile .you')?.textContent.trim() === 'you'`), await a.evaluate(`return $$('.tile').map((t) => t.style.cssText + '|' + (t.querySelector('.you')?.textContent ?? '')).join(' ; ')`));
  check('call states: with a friend here there is no "Waiting for friends"', await a.evaluate(`return !$('.waiting')`));
  const oscMute = await a.evaluate(`return __oscn`);
  await a.tap('.voice-bar button:nth-child(1)'); // Mute
  check('cues: Mute blips (two notes)', await a.until(`return __oscn === ${oscMute} + 2`), await a.evaluate(`return __oscn`));
  await a.tap('.voice-bar button:nth-child(1)'); // Unmute
  check('cues: Unmute blips (two notes)', await a.until(`return __oscn === ${oscMute} + 4`), await a.evaluate(`return __oscn`));
  await a.tap('.voice-bar button:nth-child(2)'); // Deafen
  check('cues: Deafen blips (three notes)', await a.until(`return __oscn === ${oscMute} + 7`), await a.evaluate(`return __oscn`));
  await a.tap('.voice-bar button:nth-child(1)'); // Mute while deafened
  await sleep(600);
  check('cues: none while deafened (Mute makes no blip)', (await a.evaluate(`return __oscn`)) === oscMute + 7);
  await a.tap('.voice-bar button:nth-child(1)'); // Unmute while deafened
  await a.tap('.voice-bar button:nth-child(2)'); // Undeafen
  check('cues: Undeafen blips again (three notes)', await a.until(`return __oscn === ${oscMute} + 10`), await a.evaluate(`return __oscn`));
  // Audio quality on B (a computer): Max is the default; High and Data saver set each sender's bitrate
  const bitrate = `const pc = __pcs.find((p) => p.connectionState === 'connected'); return pc.getSenders().find((x) => x.track?.kind === 'audio').getParameters().encodings[0].maxBitrate`;
  await b.evaluate(`$('.top [aria-label="More"]').click()`);
  await b.until(`return !!$('.sheet')`);
  await b.evaluate(`$$('.sheet .rows button').find((x) => x.textContent.trim().startsWith('Settings')).click()`);
  await section(b, 'voice');
  check('Audio quality: Max, High and Data saver are a segment (no dropdown), Max pressed', await b.until(`const g = $('[aria-label="Audio quality"]'); return !!g && [...g.querySelectorAll('button')].map((x) => x.textContent).join() === 'Max,High,Data saver' && g.querySelector('[aria-pressed=true]').textContent === 'Max'`));
  check('Audio quality Max: speech goes out at 128 kbps', await b.until(`${bitrate} === 128000`), String(await b.evaluate(bitrate)));
  await b.evaluate(`$$('[aria-label="Audio quality"] button').find((x) => x.textContent === 'High').click()`);
  check('Audio quality High: 96 kbps, kept per device', (await b.until(`${bitrate} === 96000`)) && (await b.evaluate(`return localStorage.audioQuality === 'High'`)));
  await b.evaluate(`$$('[aria-label="Audio quality"] button').find((x) => x.textContent === 'Data saver').click()`);
  check('Audio quality Data saver: 64 kbps', await b.until(`${bitrate} === 64000`));
  await b.evaluate(`$$('[aria-label="Audio quality"] button').find((x) => x.textContent === 'Max').click()`);
  check('Audio quality Max again: 128 kbps', await b.until(`${bitrate} === 128000`));
  await b.key('Escape');
  await b.until(`return !$('.sheet')`);
  // delays: pf-wasm reads the selected pair every 2 s
  check("the voice list and the call tile show a friend's delay with bars", await b.until(`return /^\\d+ ms$/.test($('.in-voice-list .delay')?.textContent.trim() ?? '') && !!$('.tile .delay .bars')`, 15000), await b.evaluate(`return $('.in-voice-list')?.textContent ?? ''`));
  check("the delay's tooltip splits it into RTT/2, buffer and packet", await b.evaluate(`return /^\\d+ ms \\(RTT\\/2 \\d+ \\+ buffer 0 \\+ packet 10\\)$/.test($('.tile .delay').title)`), await b.evaluate(`return $('.tile .delay')?.title`));
  await sleep(5000);
  // a computer in a call: the call view (no chat, no member list), the controls docked under 16:9 tiles that all fit
  check('computer in a call: the call view has no chat and no member list, the dock under the tiles', await b.evaluate(`return !$('.composer') && !$('.members') && !!$('.voice-bar.dock') && $('.voice-bar').getBoundingClientRect().top >= $('.call .grid').getBoundingClientRect().bottom - 1`));
  check('call grid: 16:9 tiles, all in view, as big as fit', await b.until(`const g = $('.call .grid').getBoundingClientRect(); const t = $$('.tile').map((x) => x.getBoundingClientRect()); return t.every((r) => Math.abs(r.width / r.height - 16 / 9) < 0.05 && r.width > 200 && r.right <= g.right + 1 && r.bottom <= g.bottom + 1)`), await b.evaluate(`return $$('.tile').map((x) => x.getBoundingClientRect().width + 'x' + x.getBoundingClientRect().height).join()`));
  check('computer: the call view is titled with the voice channel and Voice connected; Voice channels sit above Jams; your row has your name and Settings', await b.evaluate(`const h = $$('.sidebar h3').map((x) => x.textContent); return $('.top .title').textContent.trim() === 'Lounge' && $('.top .connected')?.textContent === 'Voice connected' && h.indexOf('Voice channels') < h.indexOf('Jams') && !!$('.me-row [aria-label=Settings]') && $('.me-row .me-name').textContent === 'bob'`), await b.evaluate(`return $('.top').textContent + ' | ' + $('.sidebar').textContent`));
  await b.shot('look-computer-call');
  const chatView = () => b.evaluate(`$('.sidebar .chan').click()`).then(() => b.until(`return !!$('.members')`));
  const callView = () => b.evaluate(`$$('.sidebar .chan').find((c) => c.matches('.voice-chan')).click()`).then(() => b.until(`return !!$('.call')`));
  await chatView();
  check('computer chat view: chat and members, the controls in the sidebar with your name, no dock', await b.until(`return !!$('.composer') && !!$('.sidebar .voice-bar.side') && !!$('.sidebar .me-row .me-name') && !$('.voice-bar.dock') && !$('.call')`));
  const draft = (v) => b.evaluate(`const t = $('.composer textarea'); t.value = ${JSON.stringify(v)}; t.dispatchEvent(new Event('input', { bubbles: true }))`);
  await draft('half a thought');
  await callView();
  await chatView();
  check('drafts: a half-typed message survives the call view (saved on this device, its channel marked)', await b.until(`return $('.composer textarea').value === 'half a thought' && /half a thought/.test(localStorage.drafts) && !!$('.sidebar .chan .draft-mark')`));
  await draft('');
  check('drafts: emptied, it is forgotten', await b.until(`return localStorage.drafts === '{}' && !$('.draft-mark')`));
  await b.shot('look-computer-chat');
  await b.evaluate(`$('.in-voice-list .voice-row').click()`);
  check('quick popover from a voice row: beside the click, the Voice fader and a live meter of what they send', (await b.until(`const d = $('dialog.sheet'); return d?.getAttribute('aria-label') === "ann's volume" && d.getBoundingClientRect().left < 500`)) && (await b.until(`return parseFloat($('.ear-meter i').style.width) > 0`, 8000)), await b.evaluate(`return $('dialog.sheet')?.getBoundingClientRect().left + ' ' + $('.ear-meter i')?.style.width`));
  await b.evaluate(`$('.ears button').click()`);
  await b.key('Escape');
  check('the voice list shows a muted-for-you badge', await b.until(`return !$('.sheet') && !!$('.in-voice-list .ears-muted')`));
  await b.evaluate(`$('.in-voice-list .voice-row').click()`);
  await b.until(`return !!$('.sheet .profile')`);
  await b.evaluate(`$('.ears button').click()`);
  await b.evaluate(`$('.sheet .profile').click()`);
  check("the popover's Profile opens the card, with Volume and Mute for me while they're in voice", await b.until(`return $('dialog.sheet')?.getAttribute('aria-label') === 'ann' && !!$('.person-card .ears input') && !!$('.person-card .ears button') && !$('.in-voice-list .ears-muted')`));
  await b.key('Escape');
  await b.until(`return !$('.sheet')`);
  await callView();
  check('the voice channel shows the call again', await b.evaluate(`return !$('.composer')`));
  await chatView();
  await b.evaluate(`$$('.members .person').find((p) => p.textContent.includes('ann')).click()`);
  check("the person card graphs a friend's delay over the last 2 minutes (low, avg, high); a local line has no jam tip", await b.until(`return !!$('.sheet .delay-graph svg polyline') && /^Last 2 min: low \\d+, avg \\d+, high \\d+ ms$/.test($('.delay-graph .hint').textContent) && !$('.jam-tip')`, 15000), await b.evaluate(`return $('.sheet')?.textContent ?? ''`));
  check('the card has no Ring for someone already in your channel', await b.evaluate(`return !$('.sheet .ring-btn')`));
  await b.key('Escape');
  await b.until(`return !$('.sheet')`);
  await callView();
  // the camera (a fake device only): the dialog previews it, Turn on sends it; off, it goes
  const camDialog = async () => {
    await a.tap('.voice-bar .cam');
    return a.until(`return !!$('dialog.sheet[aria-label=Camera]')`);
  };
  await camDialog();
  check('Camera: a dialog with a live preview, Front / Back as a segment, Quality a list (720p picked)', await a.until(`const d = $('dialog.sheet[aria-label=Camera]'); const v = d.querySelector('video'); const g = (sel) => [...d.querySelectorAll(sel + ' button')].map((x) => x.textContent + (x.ariaPressed === 'true' ? '*' : '')).join(); return !!v && v.videoWidth > 0 && g('[role=group][aria-label=Camera]') === 'Front*,Back' && [...d.querySelector('select[aria-label=Quality]').options].map((o) => o.text + (o.selected ? '*' : '')).join() === '360p,720p*,1080p'`, 15000), await a.evaluate(`return $('dialog.sheet[aria-label=Camera]')?.textContent ?? ''`));
  await a.evaluate(`const s = $('dialog.sheet[aria-label=Camera] select[aria-label=Quality]'); s.value = '360'; s.dispatchEvent(new Event('change', { bubbles: true }))`);
  check('Camera: a picked quality opens the preview again at that size (kept per device)', await a.until(`const v = $('dialog.sheet[aria-label=Camera] video'); return localStorage.camRes === '360' && !!v && v.videoWidth === 640 && v.videoHeight === 360`, 15000), await a.evaluate(`const v = $('dialog.sheet[aria-label=Camera] video'); return v ? v.videoWidth + 'x' + v.videoHeight : 'none'`));
  await a.tap('dialog.sheet[aria-label=Camera] .primary');
  check('Camera on: A shows its own preview, B receives the camera', (await a.until(`return !!$('.tile video.mine')`)) && (await b.until(`const v = $('.tile video:not(.mine)'); return !!v && v.videoWidth > 0`, 15000)));
  check('call grid: a camera fills its tile', await b.evaluate(`const v = $('.tile video:not(.mine)'), r = v.getBoundingClientRect(), t = v.closest('.tile').getBoundingClientRect(); return Math.abs(r.width - t.width) < 2 && Math.abs(r.height - t.height) < 2`));
  await chatView();
  await b.evaluate(`$$('.members .person').find((p) => p.textContent.includes('ann')).click()`);
  check('the person card shows their camera, with Full screen', await b.until(`return !!$('.person-card .full') && $('.person-card video')?.videoWidth > 0`, 10000));
  await b.key('Escape');
  await b.until(`return !$('.sheet')`);
  await callView();
  await b.until(`return $('.tile video:not(.mine)')?.videoWidth > 0`, 10000);
  check('the camera button is a Lucide icon, pressed while on',await a.evaluate(`const c = $('.voice-bar .cam'); return c.getAttribute('aria-pressed') === 'true' && !!c.querySelector('svg')`));
  // a live switch (Flip): the same tile and the same call, no renegotiation; a refusal puts the camera back
  await b.evaluate(`window.__tile = $('.tile video:not(.mine)'); window.__tile.dataset.kept = '1'; window.__t0 = window.__tile.currentTime`);
  const sdp0 = await a.evaluate(`return __pcs.find((p) => p.connectionState === 'connected').localDescription.sdp`);
  check('Flip: a button on your own tile on a phone', await a.evaluate(`return !!$('.tile .flip')`));
  await a.tap('.tile .flip');
  check('Flip: the camera swaps (Back), friends keep the tile and keep getting frames, the call is not renegotiated', (await a.until(`return localStorage.camFacing === 'environment' && !!$('.tile video.mine')?.srcObject?.active`, 10000)) && (await b.until(`return window.__tile.isConnected && window.__tile.dataset.kept === '1' && window.__tile.currentTime > window.__t0`, 10000)) && (await a.evaluate(`return __pcs.find((p) => p.connectionState === 'connected').localDescription.sdp`)) === sdp0);
  await a.evaluate(`window.__refuse = 1`);
  await a.tap('.tile .flip');
  check('Flip refused: a notice says so, the previous camera comes back and keeps going, the choice is not changed', (await a.until(`return /Camera: .*denied/i.test($('.toast')?.textContent ?? '') && localStorage.camFacing === 'environment'`, 10000)) && (await a.until(`const v = $('.tile video.mine'); return !!v?.srcObject?.getVideoTracks().some((t) => t.readyState === 'live')`, 10000)) && (await b.until(`return window.__tile.isConnected && window.__tile.videoWidth > 0`)), await a.evaluate(`return $('.toast')?.textContent ?? ''`));
  await a.tap('.tile .flip'); // back to Front
  await a.until(`return localStorage.camFacing === 'user'`);
  await camDialog();
  check('Camera dialog while live: the choices switch in place and Turn off is there', await a.until(`const d = $('dialog.sheet[aria-label=Camera]'); return !!d.querySelector('.stop') && !!d.querySelector('video')?.srcObject`));
  await a.tap('dialog.sheet[aria-label=Camera] .stop');
  check('Camera off: the friend goes back to the avatar, the light goes out', (await b.until(`return !$('.tile video')`, 10000)) && (await a.evaluate(`return !$('.tile video')`)));
  await camDialog();
  await a.until(`return $('dialog.sheet[aria-label=Camera] video')?.videoWidth > 0`, 15000);
  await a.tap('dialog.sheet[aria-label=Camera] .primary');
  check('Camera on a second time: B receives it again', await b.until(`const v = $('.tile video:not(.mine)'); return !!v && v.videoWidth > 0`, 15000));
  await camDialog();
  await a.tap('dialog.sheet[aria-label=Camera] .stop');
  await b.until(`return !$('.tile video')`, 10000);
  // the room's socket goes just as A's camera is offered (#1448): the offer is lost, and goes again once everyone is back
  const pcs = async () => JSON.stringify([await a.evaluate(`return __pcs.length`), await b.evaluate(`return __pcs.length`)]);
  const calls = await pcs();
  // and a friend's own dead connection, which nobody hears of: it goes again by itself
  for (const [what, end] of [['An offer lost with the room connection goes again after the reconnect', '__room.close()'], ['An offer lost in a friend\'s dead connection goes again by itself', '']]) {
    await a.evaluate(`window.__send = WebSocket.prototype.send; window.__lost = 0; WebSocket.prototype.send = function (d) { if (/"t":"signal"/.test(d)) { __lost++; window.__room = this; } else __send.call(this, d); }`);
    await camDialog();
    await a.until(`return $('dialog.sheet[aria-label=Camera] video')?.videoWidth > 0`, 15000);
    await a.tap('dialog.sheet[aria-label=Camera] .primary');
    const lost = await a.until(`return __lost > 1`, 10000);
    await sleep(1500);
    const none = await b.evaluate(`return !$('.tile video')`);
    await a.evaluate(`WebSocket.prototype.send = __send; ${end}`);
    check(`${what}: B receives the camera, on the same calls`, lost && none && (await b.until(`const v = $('.tile video:not(.mine)'); return !!v && v.videoWidth > 0`, 30000)) && (await pcs()) === calls, JSON.stringify([lost, none, calls, await pcs()]));
    await camDialog();
    await a.tap('dialog.sheet[aria-label=Camera] .stop');
    await b.until(`return !$('.tile video')`, 10000);
  }
  // the screen share (#978; a fake screen only, never kept): the iPhone has none to send, B shares, A watches it
  await a.tap('.voice-bar .share-btn');
  check("Screen share: an iPhone can't send one (no Share screen), and says nobody is sharing", (await a.until(`return !!$('dialog.sheet[aria-label="Screen share"]')`)) && (await a.evaluate(`return !$('.share .primary') && $('.share .card .empty')?.textContent.includes('Nobody')`)));
  await a.key('Escape');
  await b.tap('.voice-bar .share-btn');
  check('Screen share: resolution and frame rate are lists (1080p and 60 picked), sound is a checkbox', await b.until(`const p = (l) => $('.share select[aria-label="' + l + '"]')?.value; return p('Resolution') === '1080' && p('Frame rate') === '60' && $('.share input[type=checkbox]').checked`));
  await b.evaluate(`for (const [l, v] of [['Resolution', '720'], ['Frame rate', '30']]) { const s = $('.share select[aria-label="' + l + '"]'); s.value = v; s.dispatchEvent(new Event('change', { bubbles: true })); }`);
  check('Screen share: the choices are kept', await b.until(`return localStorage.shareRes === '720' && localStorage.shareFps === '30'`));
  await b.tap('.share .primary');
  check('Screen share: B shares (its preview plays, the bar button is pressed, Stop share shows)', (await b.until(`const v = $('.share video.mine'); return !!v && v.videoWidth > 0 && !!$('.share .stop')`, 15000)) && (await b.evaluate(`return $('.voice-bar .share-btn').getAttribute('aria-pressed') === 'true'`)));
  check('Screen share: A is told who shares (a dot on its bar button)', await a.until(`return $('.voice-bar .share-btn').classList.contains('dot')`, 10000));
  check('LIVE: a red tag on the sharer (voice list), and a card on the call with Watch', (await b.until(`return !!$('.in-voice-list .live-tag')`)) && (await a.until(`return !!$('.tile .live-tag') && !!$('.stage-card .live-tag') && !!$('.stage-card .primary')`)));
  // a staying error (the Flip check's) is up: it must not cover Watch, long and in wide fonts too (#1464: it did)
  await a.evaluate(`const s = document.createElement('style'); s.id = 'wide-font'; s.textContent = '* { letter-spacing: 0.08em }'; document.head.append(s); $('.toast.bad span').textContent = 'Camera: the browser would not let this page use it. Allow it in the site settings.'`);
  const covered = `const b = $('.stage-card .primary')?.getBoundingClientRect(), t = $('.toast.bad')?.getBoundingClientRect(); if (!b || !t) return 'missing'; const hit = [0.05, 0.5, 0.95].flatMap((x) => [0.1, 0.5, 0.9].map((y) => document.elementFromPoint(b.x + b.width * x, b.y + b.height * y))).every((e) => e?.closest('.stage-card .primary')); return (hit ? 'clear ' : 'COVERED ') + [t.top, t.bottom, b.top, b.bottom].map(Math.round)`;
  const at = (width, height) => a.send('Emulation.setDeviceMetricsOverride', { width, height, deviceScaleFactor: 2, mobile: true });
  for (const [w, h] of [[390, 844], [768, 1024], [1280, 800]]) {
    await at(w, h);
    await a.until(w < 700 ? `return !!$('.tabs')` : `return !!$('.sidebar')`);
    await a.evaluate(w < 700 ? `$$('.tabs .tab')[1].click()` : `$$('.sidebar .chan').find((c) => c.matches('.voice-chan')).click()`);
    await a.until(`return !!$('.stage-card .primary')`);
    await sleep(300);
    const got = await a.evaluate(covered);
    check(`a staying error leaves Watch clear at ${w} px`, got.startsWith('clear'), got);
    await a.shot(`web-notice-watch-${w}`);
  }
  await at(390, 844);
  await a.until(`return !!$('.tabs')`);
  await a.tap('.tabs .tab:nth-child(2)');
  await a.evaluate(`$('#wide-font').remove()`);
  const received = `return (async () => { let n = 0; for (const pc of __pcs.filter((p) => p.connectionState === 'connected')) (await pc.getStats()).forEach((r) => { if (r.type === 'inbound-rtp' && r.kind === 'video') n += r.framesDecoded; }); return n; })()`;
  await sleep(3000);
  const sent0 = await a.evaluate(received);
  await sleep(2000);
  const sent1 = await a.evaluate(received);
  check('Screen share: nothing is sent to a friend who has not pressed Watch', sent1 === sent0, `${sent0} then ${sent1} frames`);
  // Watch, then Stop watching while the sharer is still setting the first: the second must not be lost (#1464: the
  // browser refused it, nothing asked again, and the share kept coming)
  await b.evaluate(`window.__slow = 500`);
  await a.evaluate(`$('.stage-card .primary').click()`);
  await sleep(150);
  await a.evaluate(`$$('.stage-share button').find((x) => x.textContent === 'Stop watching').click()`);
  await sleep(2500);
  await b.evaluate(`window.__slow = 0`);
  const stopped0 = await a.evaluate(received);
  await sleep(1500);
  const stopped1 = await a.evaluate(received);
  check('Screen share: Stop watching lands even while the sharer is still busy with Watch', stopped1 === stopped0, `${stopped0} then ${stopped1} frames`);
  await a.tap('.stage-card .primary');
  check('Share fills the call area: the share (frames, contained, never cropped) above, the tiles a strip under it', await a.until(`const v = $('.stage-share video'); const g = $('.call .grid'); return !!v && v.videoWidth > 0 && getComputedStyle(v).objectFit === 'contain' && $('.call').classList.contains('sharing') && getComputedStyle(g).display === 'flex' && v.getBoundingClientRect().bottom <= g.getBoundingClientRect().top + 1`, 15000), await a.evaluate(WATCHER));
  // a moment of lost connection (a busy machine, a bad network) must not throw away what you watch
  await a.evaluate(`for (const pc of __pcs.filter((p) => p.connectionState === 'connected')) Object.defineProperty(pc, 'connectionState', { configurable: true, get: () => 'disconnected' })`);
  await sleep(3000);
  await a.evaluate(`for (const pc of __pcs) delete pc.connectionState`);
  await sleep(1500);
  check('a watched share is still watched after a moment of lost connection', await a.until(`return $('.stage-share video')?.videoWidth > 0 && !$('.stage-card')`), await a.evaluate(WATCHER));
  // a tablet upright and a short window (the computer's layout, with a finger)
  const size = (width, height) => a.send('Emulation.setDeviceMetricsOverride', { width, height, deviceScaleFactor: 2, mobile: true });
  for (const [w, h] of [[744, 1133], [1280, 650]]) {
    await size(w, h);
    await a.until(`return !!$('.sidebar')`);
    await a.evaluate(`$$('.sidebar .chan').find((c) => c.matches('.voice-chan')).click()`);
    check(`${w}x${h} watching a share: the share, the tile strip and the whole dock are on screen`, await a.until(`const [v, g, d] = ['.stage-share video', '.call .grid', '.voice-bar.dock'].map((x) => $(x)?.getBoundingClientRect()); return !!v && !!g && !!d && v.height > 100 && g.bottom <= d.top + 1 && $$('.voice-bar.dock button').every((x) => { const r = x.getBoundingClientRect(); return r.left >= 0 && r.right <= innerWidth && r.bottom <= innerHeight; })`), await a.evaluate(`return JSON.stringify(['.stage-share video', '.call .grid', '.voice-bar.dock'].map((x) => { const r = $(x)?.getBoundingClientRect(); return r && [r.left, r.top, r.right, r.bottom].map(Math.round); }))`));
    await a.shot(`call-share-${w}x${h}`);
  }
  await size(390, 844);
  await a.until(`return !!$('.tabs')`);
  await a.tap('.tabs .tab:nth-child(2)');
  check('Picture-in-picture: its button is there where the browser has it', await a.evaluate(`return !!$('.stage-share .pip') === (document.pictureInPictureEnabled === true) && !!$('.stage-share [aria-label="Full screen"]')`));
  await a.tap('.stage-share figcaption > .stage-tools button:last-child');
  check('Stop watching on the stage: the card is back', await a.until(`return !$('.stage-share') && !!$('.stage-card .primary')`));
  await a.tap('.tab:nth-child(1)');
  check('phone: on the Chat tab the share is one line over the chat until Watch', await a.until(`const c = $('.stage.compact .stage-card'); return !!c && !!$('.messages') && c.getBoundingClientRect().bottom <= $('.messages').getBoundingClientRect().top + 1`));
  await a.tap('.stage.compact .stage-card .primary');
  check('phone: after Watch the share plays above the chat, under 34% of the screen', await a.until(`const v = $('.stage.compact video'); return !!v && v.videoWidth > 0 && v.getBoundingClientRect().height <= innerHeight * 0.34 + 1 && v.getBoundingClientRect().bottom <= $('.messages').getBoundingClientRect().top + 1`, 15000), await a.evaluate(WATCHER));
  await a.tap('.stage.compact figcaption > .stage-tools button:last-child');
  await a.until(`return !$('.stage.compact video')`);
  await a.tap('.tab:nth-child(2)');
  await a.tap('.voice-bar .share-btn');
  check("Screen share: A's sheet has a chip for B, not watched yet", await a.until(`const c = $('.share ul[aria-label=Sharing] .chip'); return !!c && c.getAttribute('aria-pressed') === 'false' && !$('.share video')`));
  await a.tap('.share ul[aria-label=Sharing] .chip');
  check('Screen share: a tap on the chip watches it (frames arrive), with Full screen, a dB share-sound fader and Mute', await a.until(`const v = $('.share video'); return !!v && v.videoWidth > 0 && !!$('.share [aria-label="Full screen"]') && !!$('.share input[type=range]') && !!$('.share [aria-label="Mute the share sound"]')`, 15000), await a.evaluate(WATCHER));
  check("Screen share: the sharer's sheet lists who watches (A's chip)", await b.until(`return $$('.share ul[aria-label="Watching you"] .chip').some((x) => x.textContent.includes('ann'))`, 10000));
  await a.evaluate(`const r = $('.share input[type=range]'); r.value = -12; r.dispatchEvent(new Event('input', { bubbles: true }))`);
  check("Screen share: the fader sets the share sound's volume in dB", await a.until(`return $('.share output').textContent === '-12.0 dB'`));
  check('Screen share: the sharer sends with maintain-resolution', await b.evaluate(`const pc = __pcs.find((p) => p.connectionState === 'connected'); return pc.getSenders().some((x) => x.getParameters().degradationPreference === 'maintain-resolution')`));
  await a.evaluate(`$$('.share button').find((x) => x.textContent.trim() === 'Stop watching').click()`);
  check('Screen share: Stop watching ends the video', await a.until(`return !$('.share video') && $('.share ul[aria-label=Sharing] .chip').getAttribute('aria-pressed') === 'false'`));
  check("Screen share: the sharer's list empties when A stops watching", await b.until(`return !$('.share ul[aria-label="Watching you"] .chip') && !!$('.share ul[aria-label="Watching you"] .empty')`, 10000));
  await a.key('Escape');
  await b.tap('.share .stop');
  check('Screen share: Stop share ends it for the friend too', (await b.until(`return !!$('.share .primary') && $('.voice-bar .share-btn').getAttribute('aria-pressed') === 'false'`)) && (await a.until(`return !$('.voice-bar .share-btn').classList.contains('dot')`, 10000)));
  await b.key('Escape');
  // the mixer card (phone): A's own mic meter moves with the fake beep; Friends has B's dB fader and Mute for me
  const mxMore = async (name) => {
    await a.evaluate(`$('.mixer .more').click()`);
    await a.until(`return !!$('.mixer [role=menuitem]')`);
    await a.evaluate(`$$('.mixer [role=menuitem]').find((x) => x.textContent.trim() === '${name}').click()`);
  };
  const live = `return __ctx.filter((c) => c.state !== 'closed').length`;
  const idle = await a.evaluate(live);
  await a.tap('.voice-bar .mixer-btn');
  check("Mixer: opening it wakes the mic's meter (one more audio context)", await a.until(`${live.replace('return ', 'return (')}) === ${idle + 1}`), `${idle} -> ${await a.evaluate(live)}`);
  await a.key('Escape');
  check('Mixer: closed, the meter sleeps (its audio context is closed)', await a.until(`${live.replace('return ', 'return (')}) === ${idle}`), `${idle} -> ${await a.evaluate(live)}`);
  await a.tap('.voice-bar .mixer-btn');
  check('Mixer: a sheet with Inputs and Friends segments, the ⋯, and the input card (To call is under the ⋯)', await a.until(`return !!$('dialog.sheet[aria-label=Mixer] .seg') && !!$('.mixer .more') && !!$('.mixer .card[aria-label=Voice]') && !$('.mixer .card[aria-label="To call"]')`));
  await a.evaluate(`window.__ramps = 0; const o = AudioParam.prototype.setTargetAtTime; AudioParam.prototype.setTargetAtTime = function (...x) { __ramps++; return o.apply(this, x); }`);
  await mxMore('To call');
  check("Mixer: To call's peak readout shows the fake mic's level", await a.until(`const t = $('.mixer .peak')?.textContent ?? ''; return t.startsWith('Peak') && !t.includes('inf')`, 8000));
  await a.evaluate(`$$('.mixer .seg button').find((x) => x.textContent === 'Inputs').click()`);
  await a.evaluate(`const r = $('.mixer #trim'); r.value = 12; r.dispatchEvent(new Event('input', { bubbles: true }))`);
  check('Mixer: Trim is a dB fader on To call (+12.0 dB), kept per device', await a.until(`return $('.mixer .card output').textContent === '+12.0 dB' && localStorage.trim === '12'`));
  await a.evaluate(`const r = $('.mixer #trim'); r.value = 9; r.dispatchEvent(new Event('input', { bubbles: true }))`);
  check('Mixer: moving Trim while it is on ramps the gain (no click)', await a.until(`return __ramps > 0 && $('.mixer .card output').textContent === '+9.0 dB'`));
  await a.evaluate(`const r = $('.mixer #trim'); r.value = 12; r.dispatchEvent(new Event('input', { bubbles: true }))`);
  check('Mixer: with Trim on, the voice still flows to the friend', (await flow(b)).recv > 50);
  await a.evaluate(`const r = $('.mixer #trim'); r.value = 24; r.dispatchEvent(new Event('input', { bubbles: true }))`);
  check("Mixer: a clip warning when the mic's peak hits full scale (the fake beep at +24 dB), and the meter turns red", await a.until(`return /^Clipping/.test($('.mixer .clip-warning')?.textContent.trim() ?? '') && !!$('.mixer .meter.clip')`, 10000));
  await a.evaluate(`const r = $('.mixer #trim'); r.value = 12; r.dispatchEvent(new Event('input', { bubbles: true }))`);
  await a.evaluate(`$$('.mixer .chip').find((x) => x.textContent.trim() === 'Adjust').click()`);
  await a.until(`return !!$('.mixer .toggle')`);
  await a.evaluate(`$('.mixer .toggle').click()`);
  check('Mixer: Auto level is a toggle; the Trim fader follows the rider (-12 to +24 dB) and is off, the manual Trim is kept', await a.until(`const o = $('.mixer .card output'); const v = parseFloat(o.textContent); return $('.mixer .toggle').getAttribute('aria-pressed') === 'true' && $('.mixer #trim').disabled && v !== 12 && v >= -12 && v <= 24 && localStorage.trim === '12' && localStorage.autoLevel === 'on'`, 15000), await a.evaluate(`return $('.mixer .card output').textContent`));
  check('Mixer: with Auto level on, the voice still flows to the friend', (await flow(b)).recv > 50);
  await a.evaluate(`$('.mixer .toggle').click()`);
  check('Mixer: Auto level off brings the manual Trim back (+12.0 dB)', await a.until(`return $('.mixer .card output').textContent === '+12.0 dB' && !$('.mixer #trim').disabled && localStorage.autoLevel === 'off'`));
  await a.evaluate(`$('.mixer #trim').dispatchEvent(new MouseEvent('dblclick', { bubbles: true }))`);
  check('Mixer: a double-click puts Trim back to 0 dB', await a.until(`return $('.mixer #trim').value === '0' && $('.mixer .card output').textContent === '0.0 dB'`), await a.evaluate(`return $('.mixer .card output').textContent`));
  await a.evaluate(`const r = $('.mixer #trim'); r.value = 12; r.dispatchEvent(new Event('input', { bubbles: true }))`);
  await a.shot('web-phone-mixer');
  check('Mixer: a title and a close button', await a.evaluate(`return $('.mixer .sheet-title')?.textContent === 'Mixer' && !!$('.mixer [aria-label=Close]')`));
  await mxMore('Scenes');
  check('Mixer: Scenes starts empty, with a name box and Save current', await a.until(`return $('.mixer .chips .empty')?.textContent.includes('No scenes') && !!$('.mixer input[aria-label="Scene name"]')`));
  await a.evaluate(`const i = $('.mixer input[aria-label="Scene name"]'); i.value = 'Loud'; i.dispatchEvent(new Event('input', { bubbles: true })); $('.mixer form').requestSubmit()`);
  check("Mixer: a saved scene is a chip, kept in pf-core's shape (a uuid, its name, the To call input with its trim)", await a.until(`const s = JSON.parse(localStorage.scenes ?? '[]')[0]; return $$('.mixer .chip.play').some((x) => x.textContent === 'Loud') && s?.name === 'Loud' && s.inputs[0].trim === 12 && /^[0-9a-f-]{36}$/.test(s.id)`));
  await a.evaluate(`$('.mixer [aria-label="Rename Loud"]').click()`);
  await a.shot('web-rename-scene');
  await a.evaluate(`const i = $('.mixer input[aria-label="New name for Loud"]'); i.value = 'Louder'; i.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }))`);
  check('Mixer: a scene can be renamed (the chip and the stored scene), keeping its trim', await a.until(`const s = JSON.parse(localStorage.scenes)[0]; return $$('.mixer .chip.play').some((x) => x.textContent === 'Louder') && s.name === 'Louder' && s.inputs[0].trim === 12`));
  await a.evaluate(`$$('.mixer .seg button').find((x) => x.textContent === 'Inputs').click()`);
  await a.evaluate(`$('.mixer [aria-label="Reset trim"]').click()`);
  check('Mixer: Reset trim goes back to 0.0 dB', await a.until(`return $('.mixer .card output').textContent === '0.0 dB' && localStorage.trim === '0'`));
  // the mixer's strip (#1125 rows: Protect, pan, Hear, Solo, the output picker, the gate, the phone's input card)
  await a.evaluate(`window.__t = []; const st = AudioParam.prototype.setTargetAtTime; AudioParam.prototype.setTargetAtTime = function (v, ...x) { __t.push(+v.toFixed(4)); return st.call(this, v, ...x); }; window.__swaps = 0; const rt = RTCRtpSender.prototype.replaceTrack; RTCRtpSender.prototype.replaceTrack = function (...x) { __swaps++; return rt.apply(this, x); }`);
  const ramps = () => a.evaluate(`return __t.slice(-5)`); // the graph's ramps in order: trim, left, right, Hear, Solo
  const mxSlide = (id, v) => a.evaluate(`const r = $('.mixer #${id}'); r.value = ${v}; r.dispatchEvent(new Event('input', { bubbles: true }))`);
  const mxPress = (label) => a.evaluate(`$$('.mixer .toggle, .mixer .actions .chip').find((x) => x.textContent.trim() === '${label}').click()`);
  const mxPressed = (label) => a.evaluate(`return $$('.mixer .toggle, .mixer .actions .chip').find((x) => x.textContent.trim() === '${label}').getAttribute('aria-pressed')`);
  const mxOut = (id) => `$('.mixer #${id}').closest('.row').querySelector('output').textContent`;
  check('Mixer (phone): an input card for the mic holds Trim, Pan, Gate and Solo under Adjust, with Adjust, Send, Hear and Mute on it (44 px tall), all inside the 390 px screen', await a.until(`const c = $('.mixer .card[aria-label=Voice]'); const m = $('.mixer'); return !!c && ['#trim', '#pan'].every((s) => c.querySelector(s)) && ['Auto level', 'Gate', 'Solo'].every((l) => [...c.querySelectorAll('.toggle')].some((x) => x.textContent.trim() === l)) && ['Adjust', 'Send', 'Hear', 'Mute'].every((l) => [...c.querySelectorAll('.actions .chip')].some((x) => x.textContent.trim() === l && x.getBoundingClientRect().height >= 44 && !!x.querySelector('svg'))) && m.scrollWidth <= m.clientWidth + 1`));
  const mxChip = (l) => `$$('.mixer .actions .chip').find((x) => x.textContent.trim() === '${l}')`;
  await a.evaluate(`${mxChip('Adjust')}.click()`);
  check('Adjust: a chip that closes and opens the settings (Auto level, Pan, Gate, Solo) under Trim', await a.until(`return $('.mixer .chip[aria-controls=adjust]').getAttribute('aria-expanded') === 'false' && !$('.mixer #pan')`));
  await a.evaluate(`${mxChip('Adjust')}.click()`);
  check('Adjust: opens them again', await a.until(`return !!$('.mixer #pan') && !!$('.mixer #adjust')`));
  const swapsNoise = await a.evaluate(`return __swaps`);
  await mxPress('Noise suppression');
  check('Noise suppression: off for an instrument, kept; the mic is opened again and the voice keeps flowing', (await a.until(`return localStorage.noise === 'off'`)) && (await mxPressed('Noise suppression')) === 'false' && (await flow(b)).recv > 50, String(swapsNoise));
  await a.evaluate(`window.__mx = []; window.__gum0 = navigator.mediaDevices.getUserMedia; navigator.mediaDevices.getUserMedia = async (c) => { const s = await __gum0.call(navigator.mediaDevices, c); __mx.push(s); return s; }`);
  await mxPress('Noise suppression');
  await a.until(`return localStorage.noise === 'on'`);
  check('Noise suppression: the mic it opens is watched for unplugging', await a.until(`return !!__mx.at(-1)?.getAudioTracks()[0].onended`, 8000));
  await a.evaluate(`navigator.mediaDevices.getUserMedia = __gum0`);
  const swapsSend = await a.evaluate(`return __swaps`);
  await mxPress('Send');
  check('Send: off keeps the mic from friends (the sent track swaps to the silent graph), kept, and says Hear still plays it', (await a.until(`return localStorage.send === 'off' && __swaps > ${swapsSend} && $('.mixer .card[aria-label=Voice] .hint:last-child')?.textContent.startsWith('Send is off')`)) && (await mxPressed('Send')) === 'false');
  await a.evaluate(`window.__out = []; const rt2 = RTCRtpSender.prototype.replaceTrack; window.__rt2 = rt2; RTCRtpSender.prototype.replaceTrack = function (t) { __out.push(t ? t.label : null); return rt2.call(this, t); }`);
  await mxPress('Noise suppression');
  await mxPress('Noise suppression');
  await sleep(2500);
  check('Send off: changing the mic (twice, fast) never puts the mic itself on the call', await a.evaluate(`const bare = (l) => !l || /MediaStreamAudioDestinationNode/.test(l); const s = __pcs.find((p) => p.connectionState === 'connected').getSenders()[0]; return __out.length > 0 && __out.every(bare) && bare(s.track?.label)`), await a.evaluate(`return JSON.stringify([__out, __pcs.find((p) => p.connectionState === 'connected').getSenders()[0].track?.label])`));
  await a.evaluate(`RTCRtpSender.prototype.replaceTrack = __rt2`);
  await mxPress('Send');
  check('Send: on again sends the mic direct (one more swap), kept', (await a.until(`return localStorage.send === 'on' && __swaps > ${swapsSend + 1}`)) && (await mxPressed('Send')) === 'true' && (await flow(b)).recv > 50);
  await mxPress('Mute');
  const muteOn = await a.until(`return $$('.mixer .actions .chip').find((x) => x.textContent.trim() === 'Mute').getAttribute('aria-pressed') === 'true' && !!$('.voice-bar [aria-label^=Unmute]')`);
  await mxPress('Mute');
  check('Mute: a chip on the card that mutes the call (the voice bar agrees), and unmutes', muteOn && (await a.until(`return !$('.voice-bar [aria-label^=Unmute]')`)));
  await a.evaluate(`$('.mixer .more').click()`);
  check('The ⋯ holds To call and Scenes, each 44 px tall', await a.until(`const m = $$('.mixer [role=menuitem]'); return m.map((x) => x.textContent.trim()).join() === 'To call,Scenes' && m.every((x) => x.getBoundingClientRect().height >= 44) && $('.mixer .more').getAttribute('aria-expanded') === 'true'`));
  await a.evaluate(`$('.mixer .more').click()`);
  await mxMore('To call');
  check('Protect: a lamp on To call, on by default, enabled (it loaded)', await a.evaluate(`const p = $$('.mixer .card[aria-label="To call"] .toggle').find((x) => x.textContent.trim() === 'Protect'); return p.textContent.trim() === 'Protect' && p.getAttribute('aria-pressed') === 'true' && !p.disabled && !!p.querySelector('svg')`));
  await mxPress('Protect');
  check('Protect: the lamp turns it off, saved', await a.until(`return localStorage.protect === 'off' && $('.mixer .card[aria-label="To call"] .toggle').getAttribute('aria-pressed') === 'false'`));
  await mxPress('Protect');
  check('Protect: on again, saved, and said under the lamp', await a.until(`return localStorage.protect === 'on' && $('.mixer .card[aria-label="To call"] .hint').textContent.startsWith('Peaks past full scale')`));
  const wk = await a.evaluate(`
    const run = async (name, opts, amp) => {
      const ctx = new OfflineAudioContext(1, 48000, 48000);
      await ctx.audioWorklet.addModule('worklets.js');
      const buf = ctx.createBuffer(1, 48000, 48000);
      buf.getChannelData(0).forEach((_, i, d) => (d[i] = amp * Math.sin(i / 20)));
      const src = ctx.createBufferSource(); src.buffer = buf;
      src.connect(new AudioWorkletNode(ctx, name, opts)).connect(ctx.destination); src.start();
      return (await ctx.startRendering()).getChannelData(0);
    };
    const peak = (d) => d.reduce((p, v) => Math.max(p, Math.abs(v)), 0);
    const o = { processorOptions: { ceiling: 10 ** (-1 / 20) } };
    const hot = await run('protect', o, 4);
    const quiet = await run('protect', o, 0.5);
    const shut = await run('noise-gate', {}, 0.001); // -63 dB, under the default -50
    const open = await run('noise-gate', {}, 0.1); // -23 dB
    return { hot: peak(hot), quiet: quiet.every((v, i) => v === Math.fround(0.5 * Math.sin(i / 20))), shut: peak(shut.slice(24000)), open: peak(open.slice(24000)) }`);
  check('Protect: an offline render of +12 dBFS holds at -1 dBFS, the quiet part bit-exact', wk.hot <= 0.8914 && wk.hot > 0.88 && wk.quiet, JSON.stringify(wk));
  check("the gate's worklet keeps today's -50 dB threshold: -63 dB is closed (silence), -23 dB passes", wk.shut < 1e-4 && wk.open > 0.09, JSON.stringify(wk));
  await a.evaluate(`$$('.mixer .seg button').find((x) => x.textContent === 'Inputs').click()`);
  const swapsBefore = await a.evaluate(`return __swaps`);
  await mxPress('Gate');
  check('Gate: a toggle (off by default, kept) that opens its threshold slider (-50 dB) with a line on the live meter', await a.until(`return localStorage.gate === 'on' && $('.mixer #gate')?.value === '-50' && !!$('.mixer .meter .tick')`));
  check('Gate on: the mic goes through the gate (one swap), and the friend still hears it', (await a.until(`return __swaps > ${swapsBefore}`)) && (await flow(b)).recv > 50);
  const swapsMid = await a.evaluate(`return __swaps`);
  await mxSlide('gate', -30);
  check('Gate: the threshold is live and kept, and swaps nothing in the sent track', (await a.until(`return localStorage.threshold === '-30' && ${mxOut('gate')} === '-30 dB'`)) && (await a.evaluate(`return __swaps`)) === swapsMid);
  await mxSlide('pan', -100);
  check('Pan: hard left says L 100, keeps the left as loud and silences the right; kept', (await a.until(`return ${mxOut('pan')} === 'L 100' && localStorage.pan === '-1'`)) && JSON.stringify((await ramps()).slice(1, 3)) === '[1,0]', JSON.stringify(await ramps()));
  await mxSlide('pan', 40);
  const panRight = JSON.stringify((await ramps()).slice(1, 3));
  await a.evaluate(`$('.mixer [aria-label="Centre pan"]').click()`);
  check('Pan: R 40 is a balance (left 0.6, right 1); Centre is C with both sides at 1', panRight === '[0.6,1]' && (await a.until(`return ${mxOut('pan')} === 'C'`)) && JSON.stringify((await ramps()).slice(1, 3)) === '[1,1]', panRight);
  await mxPress('Hear');
  check('Hear: a toggle, never kept (feedback), saying to use headphones; the mic plays on your output', (await a.until(`return localStorage.listen === undefined && $('.mixer .card[aria-label=Voice] .hint:last-child')?.textContent.includes('headphones')`)) && (await mxPressed('Hear')) === 'true' && (await ramps())[3] === 1 && (await ramps())[4] === 0, JSON.stringify(await ramps()));
  await mxPress('Solo');
  check('Solo: taps before the fader and overrides Hear while on', (await ramps())[3] === 0 && (await ramps())[4] === 1 && (await mxPressed('Solo')) === 'true', JSON.stringify(await ramps()));
  await a.evaluate(`$$('.voice-bar button').find((x) => /^Deafen/.test(x.getAttribute('aria-label') ?? '')).click()`);
  check('Deafen silences Hear and Solo too', await a.until(`const t = __t.slice(-5); return t[3] === 0 && t[4] === 0`), JSON.stringify(await ramps()));
  await a.evaluate(`$$('.voice-bar button').find((x) => /^Undeafen/.test(x.getAttribute('aria-label') ?? '')).click()`);
  await mxPress('Solo');
  await mxPress('Hear');
  await mxPress('Gate');
  await mxSlide('pan', 0);
  check('Gate off and centred: the mic is sent direct again (one more swap), both kept', (await a.until(`return localStorage.gate === 'off' && localStorage.pan === '0'`)) && (await a.until(`return __swaps > ${swapsMid}`)) && (await flow(b)).recv > 50);
  await a.evaluate(`$$('.mixer .seg button').find((x) => x.textContent === 'Friends').click()`);
  await a.shot('web-phone-mixer-friends');
  check('Output: where you hear friends is a row of chips (Default pressed) on Friends', await a.until(`const g = $('.mixer [role=group][aria-label="Output: where you hear friends"]'); return !!g && g.querySelector('.chip[aria-pressed=true]')?.textContent.trim() === 'Default'`));
  await a.key('Escape');
  await a.evaluate(`window.__sink = HTMLMediaElement.prototype.setSinkId; HTMLMediaElement.prototype.setSinkId = undefined`);
  await a.tap('.voice-bar .mixer-btn');
  await a.evaluate(`$$('.mixer .seg button').find((x) => x.textContent === 'Friends').click()`);
  check("Output: a browser that can't move its output (no setSinkId) shows no picker", await a.until(`return !!$('.mixer .card') && !$('.mixer [role=group][aria-label^=Output]')`));
  await a.evaluate(`HTMLMediaElement.prototype.setSinkId = __sink; $$('.mixer .seg button').find((x) => x.textContent === 'Inputs').click()`);
  await mxMore('Scenes');
  await a.evaluate(`$$('.mixer .chip.play').find((x) => x.textContent === 'Louder').click()`);
  check('Mixer: a scene load asks first while the mix is in no scene, naming it', await a.until(`return /Load Louder\\?/.test($('.mixer [role=alertdialog]')?.textContent ?? '')`), await a.evaluate(`return $('.mixer')?.textContent.slice(0, 200)`));
  await a.evaluate(`$$('.mixer [role=alertdialog] button').find((x) => x.textContent.trim() === 'Load').click(); $$('.mixer .seg button').find((x) => x.textContent === 'Inputs').click()`);
  check('Mixer: loading the scene brings the trim back', await a.until(`return $('.mixer .card output').textContent === '+12.0 dB'`));
  await a.evaluate(`$('.mixer [aria-label="Reset trim"]').click()`);
  await mxMore('Scenes');
  await a.evaluate(`$('.mixer [aria-label="Delete Louder"]').click()`);
  await clickText(a, '.question button', 'Delete');
  check('Mixer: a deleted scene is gone', await a.until(`return !!$('.mixer .chips .empty') && JSON.parse(localStorage.scenes).length === 0`));
  // a blocked or full storage: the write throws, the page says so once and keeps working
  await a.evaluate(`window.__setItem = Storage.prototype.setItem; Storage.prototype.setItem = () => { throw new DOMException('full', 'QuotaExceededError'); }`);
  await a.evaluate(`$$('.mixer .seg button').find((x) => x.textContent === 'Inputs').click()`);
  await a.evaluate(`const r = $('.mixer #trim'); r.value = 3; r.dispatchEvent(new Event('input', { bubbles: true }))`);
  check('Mixer: a full or blocked storage does not throw; a quiet note says settings are not kept, and Trim still works', await a.until(`return $('.toast')?.textContent.includes("won't keep") && $('.mixer .card output').textContent === '+3.0 dB'`));
  check('an error notice stays past 5 s, over the sheet, until its × is tapped', await a.evaluate(`await new Promise((r) => setTimeout(r, 6000)); const b = [...$$('dialog.sheet .toast button[aria-label=Dismiss]')].at(-1); if (!b) return false; b.click(); await new Promise((r) => setTimeout(r, 200)); return !$('.toast')`));
  await a.evaluate(`Storage.prototype.setItem = __setItem; const r = $('.mixer #trim'); r.value = 0; r.dispatchEvent(new Event('input', { bubbles: true }))`);
  await a.evaluate(`$$('.mixer .seg button').find((x) => x.textContent === 'Friends').click()`);
  check('Mixer: Friends has a card for B with a dB readout', await a.until(`return /dB/.test($('.mixer .card output')?.textContent ?? '')`));
  await a.evaluate(`const r = $('.mixer .card input[type=range]'); r.value = -20; r.dispatchEvent(new Event('input', { bubbles: true }))`);
  check("Mixer: a friend's fader sets their volume in dB", await a.until(`return $('.mixer .card output').textContent === '-20.0 dB'`));
  await a.key('Escape');
  // the soundboard picker: a sound added to the board shows as a chip; a tap plays it (the core relays it; the player is muted)
  await a.tap('.voice-bar .board-btn');
  check('Soundboard: a sheet with Board and Add sounds, an empty board says so', await a.until(`return !!$('dialog.sheet[aria-label=Soundboard] .seg') && $('.board .empty')?.textContent.includes('No sounds')`));
  check("Soundboard: today's foot, a volume fader for you (Friends' sounds is under Settings → Sounds)", await a.evaluate(`return $('.board .foot input[type=range]').value === '1'`));
  await a.evaluate(`$$('.board .seg button').find((x) => x.textContent === 'Add sounds').click()`);
  check('Soundboard: Add sounds has a search box', await a.until(`return !!$('.board input[type=search]')`));
  await a.key('Escape');
  check('iPhone: a friend plays through Web Audio (no <audio>), the Speaker button shows', await a.evaluate(`return $$('audio').length === 0 && $('.voice-bar .speaker')?.getAttribute('aria-pressed') === 'true'`));
  check('a computer: a friend plays on an <audio>, no Speaker button', await b.until(`return $$('audio').length === 1 && $('audio').volume === 1 && !$('.voice-bar .speaker')`));
  await a.tap('.voice-bar .speaker');
  check('iPhone Speaker off: the earpiece path (an <audio>), saved', await a.until(`return $$('audio').length === 1 && localStorage.speaker === 'off'`));
  await a.evaluate(`$('button.tile-body').click()`);
  check("iPhone Speaker off: a friend's fader is disabled with a line saying why", await a.until(`return $('.ears input[type=range]')?.disabled === true && /Turn Speaker on/.test($('.ears-hint')?.textContent ?? '')`));
  await a.key('Escape');
  await a.until(`return !$('.sheet')`);
  await a.tap('.voice-bar .speaker');
  check('iPhone Speaker on again: back to Web Audio', await a.until(`return $$('audio').length === 0 && localStorage.speaker === 'on'`));
  await a.tap('.voice-bar button'); // Mute
  await sleep(500);
  const [ma, mb] = [await flow(a), await flow(b)];
  check('Mute: nothing is sent at all (the friend receives nothing)', ma.sent === 0 && mb.recv === 0 && mb.sent > 50, JSON.stringify({ ma, mb }));
  check("a muted friend's speaking ring goes out at once", await b.until(`return !$('button.tile-body .avatar.speaking')`, 3000));
  await a.tap('.voice-bar button');
  await sleep(500);
  check('Unmute: the friend hears us again', (await flow(b)).recv > 50);
  // the volume sheet (My ears) on the computer: ann's tile
  await b.evaluate(`$$('.tile-body').find((t) => t.textContent.includes('ann')).click()`);
  check("a friend's tile opens their volume sheet", await b.until(`return $('dialog.sheet')?.getAttribute('aria-label') === "ann's volume"`));
  await b.evaluate(`const r = $('.ears input[type=range]'); r.value = -8; r.dispatchEvent(new Event('input', { bubbles: true }))`);
  check('the volume sheet sets their playback volume', await b.until(`return Math.abs($('audio').volume - 10 ** (-8 / 20)) < 1e-6 && $('.ears output').textContent === '-8.0 dB'`));
  await b.evaluate(`$('.ears button').click()`);
  check('Mute for me silences them, for me only', await b.until(`return $('audio').muted && $$('.tile-body').some((t) => t.textContent.includes('muted for you'))`));
  check("…and leaves the friend's own call alone", (await flow(a)).sent > 50);
  await b.evaluate(`$('.ears button').click()`);
  await b.until(`return !$('audio').muted`);
  await b.key('Escape');
  await b.until(`return !$('dialog.sheet')`);
  await b.evaluate(`$$('.voice-bar button')[1].click()`); // Deafen
  check('Deafen silences every friend', await b.until(`return $('audio').muted && $('audio').volume === 0 && $$('.voice-bar button')[1].ariaPressed === 'true'`));
  await b.evaluate(`$$('.voice-bar button')[1].click()`);
  check('Undeafen brings them back at your volume', await b.until(`return !$('audio').muted && Math.abs($('audio').volume - 10 ** (-8 / 20)) < 1e-6`));
  // Settings > Microphone while in the call: the sent track is swapped live (replaceTrack), the voice keeps flowing
  const senderId = `const pc = __pcs.find((p) => p.connectionState === 'connected'); return pc.getSenders().find((x) => x.track?.kind === 'audio').track.id`;
  const wasTrack = await a.evaluate(senderId);
  await a.tap('.tab:nth-child(1)');
  await a.tap('.top [aria-label="More"]');
  await a.until(`return !!$('.sheet')`);
  await a.evaluate(`$$('.sheet .rows button').find((x) => x.textContent.trim().startsWith('Settings')).click()`);
  await section(a, 'voice');
  await a.until(`return !!$('[aria-label="Microphone"] .chip:nth-child(2)')`);
  await a.evaluate(`$('[aria-label="Microphone"] .chip:nth-child(2)').click()`);
  check('picking a mic in a call swaps the sent track (replaceTrack) and the voice still flows', (await a.until(`${senderId} !== ${JSON.stringify(wasTrack)}`)) && (await flow(b)).recv > 50 && (await flow(a)).sent > 50);
  await a.evaluate(`$('[aria-label="Microphone"] .chip:nth-child(1)').click()`);
  await a.evaluate(`$$('.sheet .switch-row').find((x) => /Max everything/.test(x.textContent)).click()`);
  check('Max everything: a switch in Settings (off by default), kept per device, the voice sender goes to the music rate', await a.until(`const on = $$('.sheet .switch-row').find((x) => /Max everything/.test(x.textContent)).getAttribute('aria-checked') === 'true'; return on && localStorage.maxAll === 'on' && __pcs.some((p) => p.getSenders().some((s) => s.track?.kind === 'audio' && s.getParameters().encodings?.[0]?.maxBitrate === 510000))`, 10000), await a.evaluate(`return JSON.stringify(__pcs.map((p) => p.getSenders().map((s) => s.getParameters().encodings?.[0]?.maxBitrate)))`));
  await a.evaluate(`$$('.sheet .switch-row').find((x) => /Max everything/.test(x.textContent)).click()`);
  check('...and off again: back to the Audio quality rate', await a.until(`return localStorage.maxAll === 'off' && __pcs.some((p) => p.getSenders().some((s) => s.track?.kind === 'audio' && s.getParameters().encodings?.[0]?.maxBitrate === 128000))`, 10000));
  await a.key('Escape');
  await a.until(`return !$('.sheet')`);
  await b.evaluate(`$('.voice-bar .leave').click()`);
  check('Leave voice hangs up on both ends', (await b.until(`return __pcs.every((p) => p.connectionState === 'closed') && $$('audio').length === 0`)) && (await a.until(`return __pcs.every((p) => p.connectionState === 'closed')`)));
  // a camera, screen or mic that opens too late (#1612): turned off, the call left or a newer pick meanwhile, it's stopped
  const holdMedia = (p, name = 'getUserMedia', skip = 0) => p.evaluate(`window.__release = window.__late = null; const md = navigator.mediaDevices, real = md.${name}; let skip = ${skip}; md.${name} = async (c) => { if (skip-- > 0) return real.call(md, c); md.${name} = real; await new Promise((r) => { window.__release = r; }); return (window.__late = await real.call(md, c)); };`);
  const opening = (p) => p.until(`return !!window.__release`, 10000);
  const stopped = async (p) => (await p.evaluate(`__release()`), await p.until(`return !!window.__late`, 15000), await sleep(500), p.until(`return __late.getTracks().every((t) => t.readyState === 'ended')`, 3000));
  const rejoin = async (p) => {
    await p.evaluate(`$('.voice-bar .leave').click()`);
    await p.until(`return !$('.voice-bar')`);
    await p.evaluate(`$$('.sidebar .chan').find((c) => c.matches('.voice-chan'))?.click()`); // a computer: the channel first
    await p.until(`return !!$('.voice-card .join-voice')`);
    await p.evaluate(`($('.voice-card.picked .join-voice') ?? $('.voice-card .join-voice')).click()`);
    await p.until(`return !!$('.voice-bar .leave')`, 10000);
  };
  const dialog = 'dialog.sheet[aria-label=Camera]';
  const camOn = async () => {
    await camDialog();
    await a.until(`return $('${dialog} video')?.videoWidth > 0`, 15000);
    await a.tap(`${dialog} .primary`);
    await a.until(`return !!$('.tile video.mine')`);
  };
  await a.tap('.tabs .tab:nth-child(2)');
  for (const [what, then] of [
    ['turned off while the switch opens', null],
    ['turned off and on again while the switch opens', camOn],
    ['turned off while the previous camera reopens after a refusal', 'refused'],
    ['the call left and joined again while the switch opens', 'rejoin']
  ]) {
    await camOn();
    await camDialog();
    if (then === 'refused') await a.evaluate(`window.__refuse = 1`);
    await holdMedia(a, 'getUserMedia', then === 'refused' ? 1 : 0);
    await a.evaluate(`const s = $('${dialog} select[aria-label=Quality]'); s.value = '360'; s.dispatchEvent(new Event('change', { bubbles: true }))`);
    await opening(a);
    if (then === 'rejoin') {
      await a.key('Escape');
      await rejoin(a);
    } else await a.tap(`${dialog} .stop`);
    if (typeof then === 'function') await then();
    const late = await stopped(a);
    const tile = typeof then === 'function' ? `$('.tile video.mine')?.srcObject?.getVideoTracks()[0]?.readyState === 'live'` : `!$('.tile video')`;
    check(`late camera: ${what}, it is stopped and not shown`, late && (await a.until(`return ${tile}`)));
    if (await a.evaluate(`return !!$('.tile video.mine')`)) {
      await camDialog();
      await a.tap(`${dialog} .stop`);
      await a.until(`return !$('.tile video')`);
    }
  }
  const micSheet = async () => {
    await a.tap('.tab:nth-child(1)');
    await a.tap('.top [aria-label="More"]');
    await a.until(`return !!$('.sheet')`);
    await a.evaluate(`$$('.sheet .rows button').find((x) => x.textContent.trim().startsWith('Settings')).click()`);
    await section(a, 'voice');
    await a.until(`return !!$('[aria-label="Microphone"] .chip:nth-child(2)')`);
  };
  const pickMic = (n) => a.evaluate(`$('[aria-label="Microphone"] .chip:nth-child(${n})').click()`);
  for (const [what, leave] of [['a second pick while the first opens', false], ['the call left and joined again while it opens', true]]) {
    await micSheet();
    await holdMedia(a);
    await pickMic(leave ? 2 : 1);
    await opening(a);
    if (!leave) await pickMic(2);
    await a.key('Escape');
    await a.until(`return !$('.sheet')`);
    await a.tap('.tab:nth-child(2)');
    if (leave) await rejoin(a);
    check(`late mic: ${what}, it is stopped`, await stopped(a));
  }
  await micSheet();
  await pickMic(1); // back to Default, which a later check expects
  await a.key('Escape');
  await a.until(`return !$('.sheet')`);
  await a.tap('.tab:nth-child(2)');
  await b.evaluate(`$$('.sidebar .chan').find((c) => c.matches('.voice-chan')).click()`);
  await b.until(`return !!$('.voice-card.picked .join-voice')`);
  await b.evaluate(`$('.voice-card.picked .join-voice').click()`);
  await b.until(`return !!$('.voice-bar .share-btn')`, 10000);
  await b.tap('.voice-bar .share-btn');
  await b.until(`return !!$('.share .primary')`);
  await holdMedia(b, 'getDisplayMedia');
  await b.tap('.share .primary');
  await opening(b);
  await b.key('Escape');
  await b.until(`return !$('dialog.sheet')`);
  await rejoin(b);
  check('late share: the call left and joined again while the picker is open, it is stopped', (await stopped(b)) && (await b.until(`return $('.voice-bar .share-btn').getAttribute('aria-pressed') === 'false'`)));
  await b.evaluate(`$('.voice-bar .leave').click()`);
  await b.until(`return !$('.voice-bar')`);

  // the message action sheet
  await a.tap('.tab:nth-child(1)');
  await a.until(`return !!$('.msg')`);
  const [mx, my] = await a.evaluate(`const r = $$('.msg').at(-1).getBoundingClientRect(); return [r.x + 40, r.y + 10]`);
  await a.touch('touchStart', mx, my);
  await sleep(600);
  await a.touch('touchEnd', mx, my);
  check('phone: a long press on a message opens its action sheet (six reactions and ＋, then rows)', await a.until(`return $$('.sheet .msg-reacts .react').length === 7 && !!$('.sheet .msg-reacts .react:last-child svg') && $$('.sheet .rows button').length >= 3`));
  check('phone: the lifting finger picks nothing', await a.evaluate(`return !!$('.sheet') && !$$('.msg').at(-1).querySelector('.chip')`));
  await a.tap('.sheet .msg-reacts .react');
  check('phone message actions (#648): 👍 in the sheet reacts', await a.until(`return !$('.sheet') && $$('.msg').at(-1).querySelector('.chip.on')?.textContent.includes('👍')`));
  await a.touch('touchStart', mx, my);
  await sleep(600);
  await a.touch('touchEnd', mx, my);
  await a.until(`return !!$('.sheet')`);
  await a.key('Escape');
  check('the action sheet closes on Escape, the focus back on the message', await a.until(`return !$('.sheet') && document.activeElement === $$('.msg').at(-1)`));
  await a.touch('touchStart', mx, my);
  await sleep(600);
  await a.touch('touchEnd', mx, my);
  await a.until(`return !!$('.sheet')`);
  await a.evaluate(`history.back()`);
  check('the action sheet closes on Back', await a.until(`return !$('.sheet')`));
  const longPress = async () => {
    await a.touch('touchStart', mx, my);
    await sleep(600);
    await a.touch('touchEnd', mx, my);
    return a.until(`return !!$('.sheet')`);
  };
  await longPress();
  const [sx, sy] = await a.evaluate(`const r = $('.sheet-body').getBoundingClientRect(); return [r.x + r.width / 2, r.y + 10]`);
  for (const [dy, step] of [[0, 0], [40, 1], [90, 2], [140, 3]]) await a.touch(step ? 'touchMove' : 'touchStart', sx, sy + dy);
  await a.touch('touchEnd', sx, sy + 140);
  check('the action sheet closes on a swipe down', await a.until(`return !$('.sheet')`));
  await longPress();
  await a.tap('.sheet .rows button'); // Reply
  check('Reply leaves the focus in the message box', await a.until(`return !$('.sheet') && !!$('.replying') && document.activeElement === $('.composer textarea')`));
  await a.evaluate(`$('.replying button').click(); document.activeElement.blur()`);
  await a.tap('.top [aria-label="More"]');
  await a.until(`return !!$('.sheet')`);
  await a.tap('.sheet .rows button:nth-child(2)'); // Mentions
  await sleep(500);
  check('⋯ → Mentions: a sheet opened from a sheet stays open', await a.until(`return $('.sheet .sheet-title')?.textContent === 'Mentions'`));
  await a.key('Escape');
  await a.until(`return !$('.sheet')`);
  check('the rail shows the room just joined', await a.evaluate(`return !!$('.room-icon.here')`));

  // --- Saved, Notifications (#1003) ---
  const row = (p, text, sel = '.sheet .rows button') => p.evaluate(`const b = $$(${JSON.stringify(sel)}).find((x) => x.textContent.trim().startsWith(${JSON.stringify(text)})); if (!b) return false; b.click(); return true`);
  const more = async (text) => {
    await a.tap('.top [aria-label="More"]');
    await a.until(`return !!$('.sheet')`);
    await row(a, text);
  };
  const say = (text) => b.evaluate(`const i = $('.composer textarea'); i.value = ${JSON.stringify(text)}; i.dispatchEvent(new Event('input', { bubbles: true })); $('.composer button[type=submit]').click()`);
  check('the browser never asked for notification permission on load', (await a.evaluate(`return __asked`)) === 0);
  await a.evaluate(`$$('[aria-label="Message actions"]')[0].click()`);
  await a.until(`return !!$('.sheet')`);
  await row(a, 'Save for later');
  check("Save for later: the message is in localStorage.saved (today's key and form)", await a.until(`const l = JSON.parse(localStorage.saved ?? '[]'); return l.length === 1 && l[0].channel === 'general' && !!l[0].snippet && l[0].room.startsWith('ws')`));
  await more('Saved messages');
  check('⋯ → Saved messages lists it with reminder chips (no dropdown)', await a.until(`return $('.sheet .sheet-title')?.textContent === 'Saved for later' && $$('.saved .chip').length === 5 && !$('.sheet select')`));
  await a.evaluate(`$$('.saved .chip').find((c) => c.textContent === 'In 1 hour').click()`);
  check('a reminder chip sets it (shown, saved with remindAt)', await a.until(`return /^Reminder /.test($('.saved .hint')?.textContent ?? '') && !!JSON.parse(localStorage.saved)[0].remindAt`));
  // a due reminder fires: its toast names the message (the page checks every 30 s), and the list says it was sent
  await a.evaluate(`const l = JSON.parse(localStorage.saved); l[0].remindAt = Date.now() - 1000; localStorage.saved = JSON.stringify(l)`);
  check('a due reminder fires as a toast "Reminder: <name>" and the list says Reminder sent', (await a.until(`return /^Reminder: /.test($('.toast-card')?.textContent ?? '')`, 40000)) && (await a.until(`return $('.saved .hint')?.textContent === 'Reminder sent'`, 10000)), await a.evaluate(`return document.visibilityState + ' ' + JSON.stringify(__notes.map((n) => n.title)) + ' ' + $('.toasts')?.textContent + ' | ' + $('.saved .hint')?.textContent + ' | ' + (Date.now() - JSON.parse(localStorage.saved)[0].remindAt) + ' ' + localStorage.saved.slice(0, 600) + ' ' + performance.now()`));
  await a.evaluate(`$('.saved .chip.icon').click()`);
  check('the x chip empties the list', await a.until(`return /Nothing saved/.test($('.saved').textContent) && localStorage.saved === '[]'`));
  await a.key('Escape');
  await a.until(`return !$('.sheet')`);

  await more('Notifications');
  check('⋯ → Notifications: bell as segments, mutes as chips, switches (no dropdown)', await a.until(`return $('.sheet .sheet-title')?.textContent === 'Notifications' && $$('.segment').length === 3 && $$('.segment button').length === 9 && $$('.chips-row .chip').length >= 5 && !!$('.switch-row[role=switch]') && !$('.sheet select')`));
  check('permission is asked only on its own tap: not yet', (await a.evaluate(`return __asked`)) === 0 && /Allow in this browser/.test(await a.evaluate(`return $('.sheet').textContent`)));
  await a.evaluate(`$$('.switch-row').find((x) => /Do Not Disturb/.test(x.textContent)).click()`);
  check('Do Not Disturb is a switch in the sheet (presence dnd, kept)', await a.until(`return localStorage.presence === 'dnd' && $$('.switch-row').find((x) => /Do Not Disturb/.test(x.textContent)).getAttribute('aria-checked') === 'true'`));
  await a.evaluate(`$$('.switch-row').find((x) => /Do Not Disturb/.test(x.textContent)).click()`);
  check('...and off again', await a.until(`return localStorage.presence !== 'dnd'`));
  await a.evaluate(`$$('.segment')[1].querySelectorAll('button')[0].click()`);
  await a.evaluate(`[...$$('.segment')[2].querySelectorAll('button')].find((x) => x.textContent.trim() === 'Nothing').click()`);
  check('Song chats has its own default (songLevel), kept', await a.until(`return localStorage.songLevel === 'none' && $$('.segment')[2].querySelector('button[aria-pressed=true]').textContent.trim() === 'Nothing'`), await a.evaluate(`return localStorage.songLevel + ' ' + $$('.segment').length`));
  await a.evaluate(`[...$$('.segment')[2].querySelectorAll('button')][0].click()`);
  check('the room level All is kept (notifyRoom:<url>)', await a.until(`return Object.keys(localStorage).some((k) => k.startsWith('notifyRoom:') && localStorage[k] === 'all')`));
  await a.key('Escape');
  await a.until(`return !$('.sheet')`);

  // away (unfocused): a friend's message is an in-app toast until permission is given, then a browser notification
  await a.evaluate(`document.hasFocus = () => false; dispatchEvent(new Event('blur'))`);
  await a.tap('.tab:nth-child(4)'); // People: the chat isn't on screen
  await sleep(3200);
  const osc0 = await a.evaluate(`return __osc`);
  await say('toast me');
  check('away, no permission yet: an in-app toast names who and where', await a.until(`return /bob in #general/.test($('.toast-card')?.textContent ?? '') && /toast me/.test($('.toast-card').textContent)`), await a.evaluate(`return $('.toasts').textContent`));
  check('the message sound: scheduled once on Web Audio (two soft blips), after a tap had started the context', await a.until(`return __osc === ${osc0} + 2`), await a.evaluate(`return __osc`));
  check('the tab title carries the unread count', await a.until(`return /^\\(\\d+\\) \\S+ - Ping Floyd$/.test(document.title)`), await a.evaluate(`return document.title`));
  await a.evaluate(`$('.toast-card').click()`);
  check('a toast opens its channel', await a.until(`return !$('.toast-card') && $('.tab[aria-current]').textContent === 'Chat'`));
  await more('Notifications');
  await a.until(`return !!$('.sheet .sheet-title')`);
  await a.evaluate(`$$('.chip').find((c) => /Allow in this browser/.test(c.textContent)).click()`);
  check('Allow in this browser (a tap) asks once', await a.until(`return __asked === 1`));
  await a.evaluate(`$$('.sheet .chip').find((c) => /Send a test notification/.test(c.textContent)).click()`);
  check('Send a test notification shows one', await a.until(`return __notes.some((n) => n.body === 'Notifications work.')`), await a.evaluate(`return JSON.stringify(__notes)`));
  await a.key('Escape');
  await a.until(`return !$('.sheet')`);
  await a.tap('.tab:nth-child(4)');
  await sleep(3200);
  await say('again');
  check('the service worker is registered at / and shows it through registration.showNotification', await a.until(`return (await navigator.serviceWorker.getRegistration('/'))?.active?.scriptURL.endsWith('/sw.js') && __notes.some((n) => n.viaSW && n.data?.kind === 'channel' && n.tag === 'channel-general')`), await a.evaluate(`return JSON.stringify(__notes)`));
  const swh = await a.evaluate(`const r = await fetch('/sw.js'); return r.headers.get('cache-control') + ' ' + (r.headers.get('content-type') ?? '')`);
  check('/sw.js is served no-cache as JavaScript', /no-cache.*javascript/.test(swh), swh);
  check('away with permission: a browser notification (no toast)', await a.until(`return __notes.some((n) => /bob in #general/.test(n.title) && n.body === 'again') && !$('.toast-card')`), await a.evaluate(`return JSON.stringify(__notes)`));
  await a.evaluate(`navigator.serviceWorker.dispatchEvent(new MessageEvent('message', { data: { type: 'open', target: { kind: 'channel', to: 'general' } } }))`);
  check('a click on a system notification (the worker message) opens its channel', await a.until(`return $('.tab[aria-current]').textContent === 'Chat'`));
  // mute the room for an hour: no more alerts, the title goes amber, Unmute puts it back
  await a.tap('.tab:nth-child(1)');
  await more('Notifications');
  await a.until(`return !!$('.sheet .sheet-title')`);
  await a.evaluate(`$$('.chips-row')[1].querySelectorAll('.chip')[1].click()`); // This room: 1 hour
  check('Mute room 1 hour: muted until a time, the title amber', await a.until(`return $$('.chips-row .chip').some((c) => c.textContent.includes('Unmute')) && Object.keys(localStorage).some((k) => k.startsWith('mute:')) && $('.top .title.muted')`));
  await a.key('Escape');
  await a.until(`return !$('.sheet')`);
  await a.tap('.tab:nth-child(4)');
  await sleep(3200);
  const shown = await a.evaluate(`return __notes.length`);
  await say('quiet');
  await sleep(1500);
  check('a muted room raises no notification or toast', (await a.evaluate(`return __notes.length`)) === shown && (await a.evaluate(`return !$('.toast-card')`)));
  await a.evaluate(`document.hasFocus = () => true; dispatchEvent(new Event('focus'))`);
  await a.tap('.tab:nth-child(1)');
  await more('Notifications');
  await a.until(`return !!$('.sheet .sheet-title')`);
  await a.evaluate(`$$('.chip').find((c) => c.textContent.includes('Unmute')).click()`);
  check('Unmute lifts the mute', await a.until(`return !Object.keys(localStorage).some((k) => k.startsWith('mute:'))`));

  // --- Ring a friend (#1125): A is alone in voice and waits; A leaves, B joins and rings A (away, with permission) ---
  await a.key('Escape');
  await a.until(`return !$('.sheet')`);
  await a.evaluate(`document.hasFocus = () => false; dispatchEvent(new Event('blur'))`); // away again
  await a.tap('.tab:nth-child(2)');
  check('call states: alone, the call says "Waiting for friends to join…"', await a.until(`return $('.waiting')?.textContent === 'Waiting for friends to join…'`));
  const oscA = await a.evaluate(`return __oscn`);
  await a.evaluate(`$('.voice-bar .leave').click()`);
  check('cues: leaving voice blips (three notes), and nobody else is announced', await a.until(`return __oscn === ${oscA} + 3 && !$('.voice-bar')`), await a.evaluate(`return __oscn`));
  await b.evaluate(`$$('.sidebar .chan').find((c) => c.matches('.voice-chan')).click()`);
  await b.until(`return !!$('.voice-card.picked .join-voice')`);
  await b.evaluate(`$('.voice-card.picked .join-voice').click()`);
  await b.until(`return !!$('.voice-bar')`);
  await chatView();
  await b.evaluate(`$$('.members .person').find((p) => p.textContent.includes('ann')).click()`);
  check('Ring: the card offers Ring while you are in voice and they are not in your channel', await b.until(`return !!$('.sheet .ring-btn') && !$('.sheet .ring-btn').disabled`));
  const oscRing = await a.evaluate(`return __oscn`);
  await b.evaluate(`$('.sheet .ring-btn').click()`);
  check('Ring: the friend gets a dialog (Join, Decline) and the ringtone is scheduled (a trill every 3 s for 20 s)', (await a.until(`const d = $('dialog.sheet[aria-label=Ring]'); return !!d && /bob is ringing you/.test(d.textContent) && [...d.querySelectorAll('button')].map((x) => x.textContent).join() === 'Join,Decline'`)) && (await a.until(`return __oscn === ${oscRing} + 70`)), await a.evaluate(`return __oscn - ${oscRing}`));
  check('Ring while away: a silent system notification through the service worker', await a.until(`return __notes.some((n) => /bob is ringing you/.test(n.title) && n.silent === true && n.viaSW === true && /Join them in/.test(n.body))`), await a.evaluate(`return JSON.stringify(__notes.slice(-2))`));
  check('Ring limits: the Ring button waits (Ringing…) so one friend is not rung twice in 30 s', await b.until(`return $('.sheet .ring-btn').disabled && /Ringing/.test($('.sheet .ring-btn').textContent)`));
  await a.tap('dialog.sheet[aria-label=Ring] .primary');
  check("Ring: Join puts her in the caller's voice channel and stops the ring", (await a.until(`return !$('dialog.sheet[aria-label=Ring]') && !!$('.voice-bar')`, 15000)) && (await b.until(`return $$('.in-voice-list li').length === 2`, 15000)));
  await b.key('Escape');
  await b.evaluate(`$('.voice-bar .leave').click()`);
  await a.until(`return !!$('.waiting')`, 15000);
  await a.evaluate(`document.hasFocus = () => true; dispatchEvent(new Event('focus'))`);

  await a.key('Escape');
  await a.until(`return !$('.sheet')`);
  await a.evaluate(`$('[aria-label="Join another room"]').click()`);
  check('leaving a room mid-call asks first', await a.until(`return /^You're in a call\\. Leave it and /.test($('.question .confirm')?.textContent ?? '')`), await a.evaluate(`return $('dialog.sheet')?.textContent ?? 'no sheet'`));
  await a.evaluate(`$$('.question button').find((x) => x.textContent.trim() === 'Cancel').click()`);
  check('…and Cancel keeps you in the room and the call', await a.until(`return !$('.sheet') && !!$('.voice-bar') && !$('.join-card')`));

  // the mic is unplugged mid-call (CDP has no unplugging: its track is stopped, then the devices "change")
  await a.evaluate(`const gum = navigator.mediaDevices.getUserMedia.bind(navigator.mediaDevices); window.__mics = []; navigator.mediaDevices.getUserMedia = async (c) => { const s = await gum(c); window.__mics.push(s); return s; }; const sel = window.__mics`);
  await a.evaluate(`$('.voice-bar .leave').click()`);
  await a.until(`return !$('.voice-bar .leave')`);
  await a.evaluate(`$('.voice-card .join-voice').click()`);
  await a.until(`return __mics.length === 1 && !!$('.voice-bar .leave')`, 15000);
  await a.evaluate(`__mics[0].getTracks().forEach((t) => t.stop()); navigator.mediaDevices.dispatchEvent(new Event('devicechange'))`);
  check('an unplugged mic mid-call: another one is opened and it says so', await a.until(`return __mics.length === 2 && __mics[1].getTracks()[0].readyState === 'live' && /isn't plugged in/.test(document.body.textContent)`, 10000), await a.evaluate(`return __mics.length + ' ' + ($('.toast')?.textContent ?? '')`));

  // --- Jams (#1125): songs, scheduled jams, a song's mix; Room settings for an admin ---
  await a.evaluate(`window.__toasts = []; new MutationObserver(() => { const t = $('.toast')?.textContent; if (t && window.__toasts.at(-1) !== t) window.__toasts.push(t); }).observe(document.body, { childList: true, subtree: true, characterData: true })`);
  await a.tap('.tabs .tab:nth-child(3)');
  check('Jams tab (phone): Scheduled jams, Songs; an empty room says so', await a.until(`return !!$('.jams .schedule') && /No songs yet/.test($('.jams').textContent) && /No jams scheduled/.test($('.jams').textContent)`));
  await a.shot('web-phone-jams');
  await fill(a, '.new-song input', 'Tune');
  await click(a, '.new-song button');
  check('New song: the song opens (name, transport, no tracks yet)', await a.until(`return $('.song h2')?.textContent === 'Tune' && !!$('.transport') && /No tracks yet/.test($('.song').textContent)`, 10000));
  await click(a, '.song-head button');
  check('Back: the song is in the list with its track count', await a.until(`return /Tune/.test($('.songs').textContent) && /0 tracks/.test($('.songs').textContent)`));
  const holdOn = async (pick) => {
    const [x, y] = await a.evaluate(`const r = (${pick}).getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]`);
    await a.touch('touchStart', x, y);
    await sleep(600);
    await a.touch('touchEnd', x, y);
    await sleep(400); // the finger is up: the menu must still be there
  };
  const hold = (sel) => holdOn(`$(${JSON.stringify(sel)})`);
  const rowsTall = `$$('.sheet .rows button').every((x) => x.getBoundingClientRect().height >= 44)`;
  // a friend makes a song with a take (3 s of a sine), the way the room's ticketed upload takes it
  const kim = client(room, { port: WR });
  await kim.join('kim', 'pf-web-test-pw');
  await kim.next('welcome');
  const wav = Buffer.alloc(44 + 144000 * 2);
  wav.write('RIFF');
  wav.writeUInt32LE(wav.length - 8, 4);
  wav.write('WAVEfmt ', 8);
  [[16, 16], [1, 20], [1, 22], [48000, 24], [96000, 28], [2, 32], [16, 34]].forEach(([v, at]) => (at === 20 || at === 22 || at === 32 || at === 34 ? wav.writeUInt16LE(v, at) : wav.writeUInt32LE(v, at)));
  wav.write('data', 36);
  wav.writeUInt32LE(144000 * 2, 40);
  for (let i = 0; i < 144000; i++) wav.writeInt16LE(Math.round(Math.sin((i / 48000) * 2 * Math.PI * 220) * 8000), 44 + 2 * i);
  await kim.send({ t: 'jam', do: 'new', name: 'Fixture', bpm: 100 });
  const fixture = (await kim.next('jamSong')).song;
  await kim.send({ t: 'jam', do: 'upload', song: fixture.id, ext: 'wav', size: wav.length, name: 'Bass', start: 0, in: 0, length: 144000, req: 1 });
  const { ticket } = await kim.next('jamTicket');
  const uploaded = await fetch(`${SITE}/room/${room}/jam/${ticket}`, { method: 'POST', body: wav });
  check('(fixture) a take uploaded to the room', uploaded.ok, String(uploaded.status));
  check('a song someone else made shows in the list with its track', await a.until(`return /Fixture/.test($('.songs').textContent) && /1 track ·/.test($('.songs').textContent)`, 10000), await a.evaluate(`return $('.songs')?.textContent`));
  check('phone: a song row has a more button and a finger-sized row (tablet touch targets)', await a.evaluate(`const r = $$('.song-li').find((l) => l.textContent.includes('Fixture')); const b = r.querySelector('.more'); return !!b?.querySelector('svg') && !b.textContent.trim() && b.getBoundingClientRect().width >= 44 && r.querySelector('.song-row').getBoundingClientRect().height >= 56`));
  await holdOn(`$$('.song-li').find((l) => l.textContent.includes('Fixture')).querySelector('.song-row')`);
  check('phone: a long press on a song opens its menu (44 px rows), and it stays when the finger lifts', await a.evaluate(`return /Fixture/.test($('dialog.sheet')?.textContent ?? '') && !!$('.sheet .rows button') && ${rowsTall}`), await a.evaluate(`return $('.sheet')?.textContent ?? ''`));
  await a.key('Escape');
  await a.until(`return !$('.sheet')`);
  await a.evaluate(`$$('.song-li').find((l) => l.textContent.includes('Fixture')).querySelector('.more').click()`);
  check('phone: the more button opens the song in a bottom sheet (its facts and Open)', await a.until(`const d = $('dialog.sheet'); return !!d && /Fixture/.test(d.textContent) && /1 track/.test(d.textContent) && !!$$('.sheet .rows button').find((x) => x.textContent.trim() === 'Open') && d.getBoundingClientRect().bottom >= innerHeight - 1`), await a.evaluate(`return $('.sheet')?.textContent ?? ''`));
  await a.evaluate(`$$('.sheet .rows button').find((x) => x.textContent.trim() === 'Open').click()`);
  check('the song view lists the track; its takes open under it', await a.until(`return $('.song h2')?.textContent === 'Fixture' && /Bass/.test($('.tracks').textContent)`, 10000));
  await hold('.track-row');
  check('phone: a long press on a track opens its takes, and they stay when the finger lifts', await a.evaluate(`return !!$('dialog.sheet .takes')`));
  await a.key('Escape');
  await a.until(`return !$('.sheet')`);
  await click(a, '.track-row');
  check('a track lists its takes (who, when, how long), on a phone in a bottom sheet', await a.until(`return !!$('dialog.sheet .takes') && /kim/.test($('.takes').textContent) && /0:03/.test($('.takes').textContent) && $('dialog.sheet').getBoundingClientRect().bottom >= innerHeight - 1`));
  await a.key('Escape');
  await a.until(`return !$('.sheet')`);
  await a.tap('.transport button.primary');
  check('Play: the mix plays and the playhead moves', await a.until(`return $('.transport button.primary').getAttribute('aria-label') === 'Pause' && parseFloat($('.playhead').ariaValueNow) > 0.3`, 12000), await a.evaluate(`return [$('.transport button.primary').getAttribute('aria-label'), $('.playhead').value, $('.lcd').textContent, $('.song .warn')?.textContent].join(' | ')`));
  await a.tap('.transport button.primary');
  const held = await a.evaluate(`const v = $('.playhead').ariaValueNow; await new Promise((r) => setTimeout(r, 600)); return [$('.transport button.primary').getAttribute('aria-label'), v === $('.playhead').ariaValueNow]`);
  check('Pause: the playhead stays where it was', held[0] === 'Play' && held[1], held.join());
  // the sound output fails (the context says so): it stops and says so, and the next Play works on a new one
  const playLabel = `$('.transport button.primary').getAttribute('aria-label')`;
  const failOutput = `__ctx.at(-1).dispatchEvent(new Event('error'))`;
  await a.tap('.transport button.primary');
  await a.until(`return ${playLabel} === 'Pause' && !/Loading/.test($('.song').textContent)`, 10000);
  const contexts = await a.evaluate(`${failOutput}; return __ctx.length`);
  check('a failed sound output stops the song and says so', await a.until(`return ${playLabel} === 'Play' && /sound output stopped/.test($('.song .warn')?.textContent ?? '')`), await a.evaluate(`return $('.song .warn')?.textContent ?? ${playLabel}`));
  const was = await a.evaluate(`return parseFloat($('.playhead').ariaValueNow)`);
  await a.tap('.transport button.primary');
  check('…and the next Play works, on a new output', await a.until(`return ${playLabel} === 'Pause' && __ctx.length === ${contexts} + 1 && __ctx.at(-1).state === 'running' && parseFloat($('.playhead').ariaValueNow) > ${was} + 0.2 && !$('.song .warn')`, 10000), await a.evaluate(`return JSON.stringify([__ctx.length, __ctx.at(-1).state, ${playLabel}])`));
  await a.tap('.transport button.primary');
  await a.evaluate(`$('.transport button.primary').click(); ${failOutput}`); // failing while Play is still starting
  await sleep(500);
  check('…also when it fails while Play is starting: stopped, and said', await a.evaluate(`return ${playLabel} === 'Play' && /sound output stopped/.test($('.song .warn')?.textContent ?? '')`), await a.evaluate(`return $('.song .warn')?.textContent ?? ${playLabel}`));
  // the timeline, to look and listen: a lane per track, its takes with waveforms, solo, loop, click, the bar and beat
  const home = "$('.playhead').dispatchEvent(new KeyboardEvent('keydown', { key: 'Home', bubbles: true }))";
  check('timeline: the take is a region on its lane with a waveform; the ruler numbers the bars', await a.until(`const p = $('.lane .region svg path'); return !!p && p.getAttribute('d').length > 50 && $$('.ruler .num').length >= 4 && !!$('.region-name')`, 15000), await a.evaluate(`return $('.lane')?.innerHTML.slice(0, 200)`));
  await click(a, '[aria-label="Solo Bass"]');
  await a.evaluate(`${home}; for (const shiftKey of [true, false]) $('.playhead').dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight', shiftKey, bubbles: true }))`);
  check('timeline: Solo presses; Shift + → is a bar and → a beat, the display says 2.2', await a.until(`return $('[aria-label="Solo Bass"]').ariaPressed === 'true' && $('.barbeat').textContent === '2.2' && $('.playhead').ariaValueText === 'bar 2 beat 2'`), await a.evaluate(`return $('.barbeat').textContent`));
  await click(a, '[aria-label="Solo Bass"]');
  await click(a, '[aria-label=Loop]');
  check('timeline: Loop turns on, its brace on the ruler, kept for this song', await a.until(`return !!$('.brace.on') && Object.keys(localStorage).some((k) => k.startsWith('jamLoop:'))`));
  // a hidden tab has no frames; a frozen one has nothing at all
  await a.evaluate(`window.__starts = []; const st = AudioBufferSourceNode.prototype.start; AudioBufferSourceNode.prototype.start = function (w, ...x) { __starts.push([w, this.context.currentTime]); return st.call(this, w, ...x); }; window.__raf = requestAnimationFrame`);
  await a.tap('.transport button.primary');
  await a.until(`return __starts.length > 0`, 15000);
  await a.evaluate(`window.requestAnimationFrame = () => 0`);
  const laid = await a.evaluate(`return __starts.length`);
  check('timeline: the loop goes on while the tab draws no frames', await a.until(`return __starts.length > ${laid} + 1`, 30000), await a.evaluate(`return JSON.stringify([__starts.length, localStorage[Object.keys(localStorage).find((k) => k.startsWith('jamLoop:'))]])`));
  await a.evaluate(`__starts = []; const until = performance.now() + 12000; while (performance.now() < until); window.requestAnimationFrame = __raf`);
  await sleep(1500);
  check('timeline: after a freeze the loop starts over, not every missed pass at once', await a.evaluate(`return __starts.every(([w, now]) => w >= now - 0.3) && __starts.length <= 3`), await a.evaluate(`return JSON.stringify(__starts.slice(0, 8))`));
  await a.tap('.transport button.primary');
  await click(a, '[aria-label=Click]');
  await a.evaluate(home);
  const beeps = await a.evaluate(`return __oscn`);
  await a.tap('.transport button.primary');
  check('timeline: with Click on, Play schedules the metronome', await a.until(`return __oscn >= ${beeps} + 4`, 12000), String(beeps));
  await a.tap('.transport button.primary');
  await click(a, '[aria-label=Click]');
  await click(a, '[aria-label=Loop]');
  await a.evaluate(home);
  await a.shot('web-phone-song');
  await a.evaluate(`$('.playhead').dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight', bubbles: true }))`); // a beat in, for the marker below
  await kim.send({ t: 'jam', do: 'lock', song: fixture.id });
  check('the song says who is recording', await a.until(`return /kim is recording/.test($('.song .chip.rec')?.textContent ?? '')`, 10000));
  await kim.send({ t: 'jam', do: 'unlock' });
  check('…and stops saying it', await a.until(`return !$('.song .chip.rec')`, 10000));
  check('timeline: an R to record a track, nothing to import or export with, and no wider than the phone', await a.evaluate(`return !!$('.track .lamp.arm') && !$$('.song button').some((x) => /^(Import|Export|Punch)/.test(x.getAttribute('aria-label') ?? x.textContent.trim())) && document.documentElement.scrollWidth <= innerWidth`));
  // you were in a voice channel: Leave song voice goes back there; so does a room that never puts you in the song's voice
  const voiceTitle = async () => (await a.tap('.tabs .tab:nth-child(2)'), await sleep(200), await a.evaluate(`return $('.top .title').textContent.trim()`));
  const toSong = async () => (await a.tap('.tabs .tab:nth-child(3)'), await a.until(`return !!$('.jam-voice')`));
  const lounge = await voiceTitle();
  await a.tap('.tabs .tab:nth-child(3)');
  await a.until(`return !!$('.jam-voice')`);
  await click(a, '.jam-voice button');
  check("the song's own voice: Join puts you in it, named after the song, and says who's there", await a.until(`return /In it: ann/.test($('.jam-voice').textContent) && $('.jam-voice button').getAttribute('aria-pressed') === 'true' && !!$('.voice-bar .leave') && !!$('.song')`, 15000), await a.evaluate(`return $('.jam-voice')?.textContent`));
  await a.shot('web-phone-song-voice');
  const inSong = await voiceTitle();
  check("the song's voice is titled with the song's name and a music icon, no text glyph", inSong === 'Fixture' && (await a.evaluate(`return !!$('.top .title svg')`)), inSong);
  await toSong();
  await click(a, '.jam-voice button');
  await a.until(`return /Talk while you listen/.test($('.jam-voice').textContent)`, 10000);
  const returned = await voiceTitle();
  check('Leave song voice goes back to the channel you came from', returned === lounge && (await a.evaluate(`return !!$('.voice-bar .leave')`)), `${lounge} -> ${returned}`);
  await toSong();
  await a.evaluate(`window.__send = WebSocket.prototype.send; WebSocket.prototype.send = function (d) { if (!String(d).includes('"channel":"jam:')) __send.call(this, d); }; __toasts.length = 0`);
  await click(a, '.jam-voice button');
  check('an older room that ignores jam voice: after 5 s it says so', await a.until(`return __toasts.some((t) => /doesn't have jam voice yet/.test(t))`, 12000), await a.evaluate(`return __toasts.join(' / ')`));
  await a.evaluate(`WebSocket.prototype.send = __send`);
  const older = await voiceTitle();
  check('…and you are back in the channel you came from', older === lounge && (await a.evaluate(`return !!$('.voice-bar .leave')`)), older);
  await toSong();
  // the song is deleted while you're in its voice
  await kim.send({ t: 'jam', do: 'new', name: 'Doomed', bpm: 100 });
  let doomed;
  do doomed = (await kim.next('jamSong')).song;
  while (doomed.name !== 'Doomed');
  await click(a, '.song-head button');
  await a.until(`return /Doomed/.test($('.songs')?.textContent ?? '')`, 10000);
  await clickText(a, '.song-row', 'Doomed');
  await a.until(`return $('.song h2')?.textContent === 'Doomed'`, 10000);
  await click(a, '.jam-voice button');
  await a.until(`return /In it: ann/.test($('.jam-voice')?.textContent ?? '')`, 15000);
  await a.evaluate(`__toasts.length = 0`);
  await kim.send({ t: 'jam', do: 'delsong', song: doomed.id });
  check('deleting a song drops you out of its voice, saying why', await a.until(`return !$('.voice-bar') && __toasts.some((t) => /song was deleted, so you left its jam voice/.test(t))`, 10000), await a.evaluate(`return __toasts.join(' / ')`));
  await a.evaluate(`$('.song-head button')?.click()`); // the deleted song may have closed by itself
  await a.until(`return !!$('.songs')`);
  await clickText(a, '.song-row', 'Fixture');
  await a.until(`return !!$('.song .transport')`, 10000);
  await a.evaluate(`$('.playhead').dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight', bubbles: true }))`); // a beat in again, for the marker below
  check('the transport and the playhead are finger-sized', await a.evaluate(`return $$('.transport button, .playhead').every((e) => e.getBoundingClientRect().height >= 44)`));
  await fill(a, '.song-chat input', 'nice bass');
  await a.evaluate(`$('.song-chat button[type=submit]').click()`);
  check('song chat: a message about the song shows in the song', await a.until(`return /nice bass/.test($('.song-chat').textContent)`, 10000));
  // #1603: the typing line, polls and Mark unread, as in a channel's chat
  const songChat = `jam:${fixture.id}`;
  let typed;
  do typed = await kim.next('typing', 5000);
  while (typed && typed.channel !== songChat);
  check('song chat: typing in it tells the room', !!typed);
  await kim.send({ t: 'typing', channel: songChat });
  check('song chat: who is typing', await a.until(`return /kim is typing…/.test($('.song-chat .typing')?.textContent)`, 5000));
  // past the numbers of the messages deleted above: the room reuses them, and the app still counts those as ann's
  for (const n of [1, 2, 3]) await kim.send({ t: 'chat', channel: songChat, text: `take ${n}` });
  await kim.send({ t: 'chat', channel: songChat, text: 'Which ending?', poll: { question: 'Which ending?', options: ['Big', 'Fade'] } });
  await a.until(`return !!$('.song-chat .poll')`, 10000);
  await a.evaluate(`$$('.song-chat .poll button')[1]?.click()`);
  check('song chat: a poll is a card and takes your vote', await a.until(`return /1 vote/.test($('.song-chat .poll')?.textContent) && $$('.song-chat .poll button')[1].getAttribute('aria-pressed') === 'true'`, 10000), await a.evaluate(`return $('.song-chat')?.textContent`));
  const unread = `$('[data-row="song:${fixture.id}"]')?.classList.contains('unread')`;
  await a.evaluate(`$$('.song-chat [aria-label="Message actions"]').at(-1)?.click()`);
  await a.until(`return !!$('dialog .rows button')`, 5000);
  await clickText(a, 'dialog .rows button', 'Mark unread');
  await sleep(1000); // long enough for the open chat to read itself again, which it must not
  check('song chat: Mark unread stays unread while you look', await a.evaluate(`return !!${unread}`), await a.evaluate(`return $('[data-row="song:${fixture.id}"]')?.outerHTML ?? 'no row'`));
  // a tablet (the computer's layout, under a finger): everything in the open song is 44 px, its fields 16 px
  const songOnTablet = async () => {
    const t = await page('tablet');
    await t.go(SITE);
    await join(t, room, 'tess');
    await t.until(`return !!$('.top')`, 15000);
    // messages: no column of ⋯; a long press opens the sheet; the button is still there for keys and screen readers.
    // First, while the window is fresh: headless Chrome stops answering a long-idle window's touches.
    await t.until(`return !!$('.msg')`, 10000);
    check('tablet: no ⋯ row under the messages; each button is still there for a keyboard and a screen reader', await t.evaluate(`const b = $$('.tools-toggle'); return b.length > 0 && b.every((x) => x.getBoundingClientRect().height <= 1 && getComputedStyle(x).display !== 'none' && getComputedStyle(x).visibility === 'visible' && x.tabIndex === 0 && x.ariaLabel === 'Message actions')`));
    const [x, y] = await t.evaluate(`const m = $$('.msg').at(-1); m.scrollIntoView(); const r = m.querySelector('.msg-head').getBoundingClientRect(); return [r.x + 8, r.y + r.height / 2]`);
    await t.touch('touchStart', x, y);
    await sleep(600);
    await t.touch('touchEnd', x, y);
    await sleep(400);
    check('tablet: a long press on a message opens its actions, 44 px rows', await t.evaluate(`${SETTLED}const r = $$('dialog .rows button'); return r.length >= 3 && r.every((b) => b.getBoundingClientRect().height >= 44)`), await t.evaluate(`return $('dialog')?.textContent ?? 'no sheet'`));
    await t.key('Escape');
    await t.until(`return !$('dialog[open]')`);
    await t.evaluate(`$$('.tools-toggle').at(-1).focus({ focusVisible: true })`);
    check('tablet: focused from a keyboard the ⋯ shows, finger-sized, and opens the actions', await t.evaluate(`const b = $$('.tools-toggle').at(-1), r = b.getBoundingClientRect(); b.click(); await new Promise((r) => setTimeout(r, 300)); return r.width >= 44 && r.height >= 44 && !!$('dialog .rows button')`));
    await t.key('Escape');
    await t.until(`return !$('dialog[open]')`);
    await clickText(t, '.sidebar .chan', 'Jam room');
    await t.until(`return !!$('dialog .song-row')`, 10000);
    await t.shot('web-tablet-jams');
    await clickText(t, 'dialog .song-row', 'Fixture');
    await t.until(`return !!$('.song .marker') && !!$('.song .note') && !!$('.lane .region svg')`, 15000);
    const sideTab = (name) => clickText(t, '.side-tabs button', name);
    await t.shot('web-tablet-song');
    check('tablet: an open song takes the main column (no sheet, no member list), wider than a sheet', await t.evaluate(`return !$('dialog[open]') && !$('.members') && !!$('.sidebar') && $('.main .song').getBoundingClientRect().width > 450 && $('.main .song').getBoundingClientRect().right <= innerWidth && !$('.top .title') && $('.main .song h2').textContent === 'Fixture'`), await t.evaluate(`return String($('.main .song')?.getBoundingClientRect().width)`));
    const small = `${SETTLED}const seen = $$('.main .song :is(button, input, textarea, select, [role=slider], a[href])').filter((e) => e.getClientRects().length && !e.matches('.tools-toggle:not(:focus-visible)')); // hidden under a finger, as the channel's
      return seen.map((e) => { const r = e.getBoundingClientRect(), f = parseFloat(getComputedStyle(e).fontSize), field = e.matches('input, textarea, select');
        return r.width < 43.5 || r.height < 43.5 || (field && f < 16) ? (e.getAttribute('aria-label') ?? e.textContent.trim().slice(0, 20)) + ' ' + Math.round(r.width) + 'x' + Math.round(r.height) + (field ? ' ' + f + 'px' : '') : ''; }).filter(Boolean)`;
    const read = await t.evaluate(small);
    await sideTab('Lyrics');
    await t.until(`return !!$('[aria-label="Edit the lyrics"]')`);
    await click(t, '[aria-label="Edit the lyrics"]');
    await t.until(`return !!$('[aria-label="Song lyrics"]')`);
    const editing = await t.evaluate(small);
    await t.evaluate(`$('.notes').scrollIntoView()`);
    await t.shot('web-tablet-song-notes');
    await click(t, '.lyrics-text, .notes .chips-row button:last-child');
    await sideTab('Chat');
    await t.until(`return !!$('.song-chat input')`);
    const chatting = await t.evaluate(small);
    await sideTab('Notes');
    await t.until(`return !!$('.notes form input')`);
    check('tablet (834×1112): with a song open every target is at least 44 px and every text field 16 px', read.length + editing.length + chatting.length === 0, [...new Set([...read, ...editing, ...chatting])].join(', '));
    // light, for the pictures
    const look = async (name) => (await click(t, '.me-row [aria-label="Settings"]'), await t.until(`return !!$('dialog .sheet-body')`), await section(t, 'appearance'), await clickText(t, 'dialog button', name), await t.key('Escape'), await t.until(`return !$('dialog[open]')`));
    await look('Light');
    await t.shot('web-tablet-song-light');
    await clickText(t, '.sidebar .chan', 'Back to chat');
    await t.until(`return !!$('.composer textarea')`);
    await t.shot('web-tablet-chat-light');
    await look('Ping Floyd Dark');
    await t.shot('web-tablet-chat');
    await t.close();
  };
  // song notes and markers (#1168): added at the playhead, replied to, resolved, shared; markers jump, rename, delete
  const noteSend = async (text) => (await fill(a, '.notes form input', text), a.evaluate(`$('.notes form').requestSubmit()`));
  await noteSend('check the @ann intro');
  check('Notes: a note added at the playhead shows with its bar, under Open', await a.until(`return /check the @ann intro/.test($('.note-list').textContent) && /bar 1, 0:/.test($('.note').textContent) && /1 open/.test($$('.notes h3')[1].textContent)`, 10000), await a.evaluate(`return $('.notes')?.textContent.slice(0, 160)`));
  // Reply, Edit, Rename and Delete wait for the room to answer the last edit
  const answered = () => a.until(`return !$('.note-list button:disabled')`, 10000);
  await answered();
  await clickText(a, '.notes .chip', 'Reply');
  await noteSend('on it');
  check('Notes: a reply shows under the note', await a.until(`return /on it/.test($('.note .reply')?.textContent ?? '')`, 10000));
  await clickText(a, '.notes .segment button', '@me');
  check('Notes: @me lists the note that names you', await a.until(`return /check the @ann intro/.test($('.note-list').textContent)`));
  await clickText(a, '.notes .segment button', 'Mine');
  check('Notes: Mine lists your own, and Edit changes it', await a.until(`return !!$('.note')`) && (await answered()) && (await clickText(a, '.notes .chip', 'Edit'), await noteSend('check the @ann intro, again'), await a.until(`return /again/.test($('.note-text')?.textContent ?? '') && /edited/.test($('.note')?.textContent ?? '')`, 10000)));
  await clickText(a, '.note .chip', 'Resolve');
  check('Notes: Resolve takes it off Open (0 open) and onto Resolved', await a.until(`return /0 open/.test($$('.notes h3')[1].textContent)`, 10000) && (await clickText(a, '.notes .segment button', 'Resolved'), await a.until(`return /again/.test($('.note.done')?.textContent ?? '') && /resolved by ann/.test($('.note.done').textContent)`)));
  await clickText(a, '.note .chip', 'Reopen');
  await clickText(a, '.notes .segment button', 'Open');
  await a.until(`return !!$('.note')`);
  await click(a, '.note [aria-label="Share this spot in the song\'s chat"]');
  check('Share this spot: a 📍 jam:<song>@<bar> line (shown as an Open at bar chip) goes to the song chat', await a.until(`return /📍.*Open at bar 1/.test($('.song-chat').textContent)`, 10000), await a.evaluate(`return $('.song-chat').textContent.slice(-120)`));
  // the song's lyrics: plain text with its line breaks, never markup
  await click(a, '[aria-label="Edit the lyrics"]');
  await a.evaluate(`const t = $('[aria-label="Song lyrics"]'); t.value = 'Verse <b id=lyr>one</b>\\nC  G  Am'; t.dispatchEvent(new Event('input', { bubbles: true }))`);
  await clickText(a, '.lyrics .chip', 'Save');
  check('Lyrics: saved to the song, line breaks kept, tags shown as text', await a.until(`const p = $('.lyrics-text'); return !!p && p.textContent === 'Verse <b id=lyr>one</b>\\nC  G  Am' && !$('#lyr')`, 10000), await a.evaluate(`return $('.lyrics-text')?.textContent ?? 'none'`));
  await click(a, '[aria-label="Add a marker at the playhead"]');
  check('Markers: one at the playhead, named Marker 1, on a bar', await a.until(`return /Marker 1/.test($('.marker')?.textContent ?? '') && /bar 1/.test($('.marker').textContent)`, 10000));
  const edges = await a.evaluate(`const x = (s) => Math.round($(s).getBoundingClientRect().x); return ['.jam-voice button', '.notes h3 svg', '.notes h3:nth-of-type(2) svg', '.notes h3:nth-of-type(3) svg', '.notes .segment', '.note', '.marker', '.notes form input', '.song-chat h3 svg'].map((s) => s + ' ' + x(s))`);
  check('phone: the song has one left edge (Lyrics, Notes, Markers and chat line up with what is above)', new Set(edges.map((e) => e.split(' ').pop())).size === 1, edges.join(', '));
  await a.evaluate(`$('.notes h3').scrollIntoView()`);
  await a.shot('web-phone-song-notes');
  await songOnTablet();
  await answered();
  await click(a, '[aria-label="Rename Marker 1"]');
  await a.shot('web-rename-marker');
  await a.evaluate(`$('input[aria-label="Marker name"]').value = ''`);
  await a.key('Enter');
  check('Markers: an empty name keeps the old one', await a.until(`return !$('input[aria-label="Marker name"]') && /Marker 1/.test($('.marker').textContent)`));
  await click(a, '[aria-label="Rename Marker 1"]');
  await a.shot('web-rename-marker');
  await a.evaluate(`$('input[aria-label="Marker name"]').value = 'Chorus'`);
  await a.key('Enter');
  check('Markers: rename', await a.until(`return /Chorus/.test($('.marker')?.textContent ?? '')`, 10000));
  await a.evaluate(`$('.playhead').dispatchEvent(new KeyboardEvent('keydown', { key: 'Home', bubbles: true }))`);
  await click(a, '.marker .chip');
  check('Markers: tapping one moves the playhead to it', await a.until(`return parseFloat($('.playhead').ariaValueNow) > 0`));
  await answered();
  await click(a, '[aria-label="Delete Chorus"]');
  check('Markers: delete asks first', await a.evaluate(`return /Delete Chorus\?/.test($('.question')?.textContent ?? '')`));
  await clickText(a, '.question button', 'Delete');
  check('Markers: …and it goes', await a.until(`return !$('.marker') && /No markers/.test($('.notes').textContent)`, 10000));
  await answered();
  await click(a, '.note .chips-row button:nth-last-child(1)');
  await clickText(a, '.question button', 'Delete');
  check('Notes: delete asks first, then it goes', await a.until(`return !$('.note') && /No open notes/.test($('.notes').textContent)`, 10000));
  await kim.send({ t: 'jam', do: 'comment', song: fixture.id, at: 0, text: 'kim says louder' });
  check("Notes: an admin can edit and delete someone else's note", await a.until(`return /kim says louder/.test($('.note')?.textContent ?? '') && ['Edit', 'Delete'].every((w) => $$('.note .chips-row button').some((x) => x.textContent.trim() === w))`, 10000), await a.evaluate(`return $('.note')?.textContent ?? 'no note'`));
  await click(a, '.note .chips-row button:nth-last-child(1)');
  await clickText(a, '.question button', 'Delete');
  await a.until(`return !$('.note')`, 10000);
  await click(a, '.song-head button');
  check('Back again: Close, the list is back', await a.until(`return !!$('.songs') && !$('.song')`));
  await kim.send({ t: 'chat', channel: `jam:${fixture.id}`, text: 'listen to this @ann' });
  const fixtureRow = "$$('.song-li').find((l) => l.textContent.includes('Fixture'))";
  check("a song's unread chat shows in the list, with the count of your mentions", await a.until(`const r = ${fixtureRow}; return r.querySelector('.badge')?.textContent === '1' && !!r.querySelector('[aria-label="Unread messages"], [aria-label="Changed since you looked"]')`, 10000), await a.evaluate(`return ${fixtureRow}.textContent`));
  await a.evaluate(`${fixtureRow}.querySelector('.more').click()`);
  await a.until(`return !!$('.sheet .rows button')`);
  await a.evaluate(`$$('.sheet .rows button').find((x) => x.textContent.trim() === 'Open').click()`);
  await a.until(`return !!$('.song')`, 10000);
  await a.evaluate(`$('.song-head button').click()`);
  check('…and opening the song reads it', await a.until(`const r = ${fixtureRow}; return !!r && !r.querySelector('.badge')`, 10000), await a.evaluate(`return ${fixtureRow}?.textContent`));
  // a `jam:<song>@<bar>` link in a text channel opens that song with the playhead at the bar
  await a.evaluate(`$$('.tabs .tab')[0].click()`);
  await a.until(`return !!$('.composer textarea')`);
  await a.evaluate(`const i = $('.composer textarea'); i.value = 'listen jam:${fixture.id}@2 please'; i.dispatchEvent(new Event('input', { bubbles: true })); $('.composer button[type=submit]').click()`);
  check('jam link: the message shows an "Open at bar 2" chip', await a.until(`return $$('.msg .chip').some((c) => c.textContent.trim() === 'Open at bar 2')`, 10000));
  await a.evaluate(`$$('.msg .chip').find((c) => c.textContent.trim() === 'Open at bar 2').click()`);
  check('jam link: tapping it opens the song on the Jams tab with the playhead at bar 2 (100 bpm: 2.4 s)', await a.until(`return !!$('.song') && Math.abs(parseFloat($('.playhead').ariaValueNow) - 2.4) < 0.1`, 15000), await a.evaluate(`return $('.playhead')?.value ?? 'no song'`));
  await click(a, '.song-head button');
  // scheduled jams: a phone schedules, a computer answers
  await click(a, '.schedule h3 button');
  await a.until(`return !!$('.event-form')`);
  await fill(a, '.event-form input[aria-label=Title]', 'Friday jam');
  await a.evaluate(`$('.event-form .chips-row button:nth-child(2)').click(); $('.event-form button[type=submit]').click()`);
  check('Schedule a jam: it shows with its time, place and who made it', await a.until(`const e = $('.event'); return e && /Friday jam/.test(e.textContent) && /by ann/.test(e.textContent)`, 10000), await a.evaluate(`return $('.schedule')?.textContent ?? ''`));
  await clickText(b, '.sidebar .chan', 'Jam room');
  check('a computer opens Jams in a sheet and sees the jam; answering Going lists them', await b.until(`return /Friday jam/.test($('dialog .event')?.textContent ?? '')`, 10000));
  await clickText(b, 'dialog .event .segment button', 'Going');
  check('RSVP: Going shows for everyone', await a.until(`return /Going: ann, bob/.test($('.event').textContent)`, 10000), await a.evaluate(`return $('.event')?.textContent`));
  await clickText(b, 'dialog .event .segment button', 'Maybe');
  check('RSVP: Maybe is the answer shown on this device', await b.until(`return $('dialog .event .segment [aria-pressed=true]')?.textContent === 'Maybe'`, 10000));
  await b.evaluate(`$$('dialog .song-li').find((l) => l.textContent.includes('Fixture')).querySelector('.song-row').click()`);
  check('jam (web): a browser on a computer records with R, and has no import, Export, pop-out, Punch or Mix', await b.until(`return !!$('.song .track .lamp.arm') && !$$('.song button, .song input[type=file]').some((x) => x.type === 'file' || /^(Import|Export|Punch|Pop|Mix)/.test(x.getAttribute('aria-label') ?? x.textContent.trim()))`, 10000), await b.evaluate(`return $$('.song button').map((x) => x.getAttribute('aria-label') ?? x.textContent.trim()).join()`));
  await b.shot('web-computer-song');
  await clickText(b, '.sidebar .chan', 'Back to chat');
  await b.send('Emulation.setDeviceMetricsOverride', { width: 701, height: 800, deviceScaleFactor: 1, mobile: false });
  await sleep(300);
  check('computer: at 701 px, the narrowest, the message box keeps 160 px or more to type in (#587)', await b.evaluate(`return $('.composer textarea').getBoundingClientRect().width >= 160`), await b.evaluate(`return String($('.composer textarea').getBoundingClientRect().width)`));
  await b.send('Emulation.setDeviceMetricsOverride', { width: 1280, height: 800, deviceScaleFactor: 1, mobile: false });
  await clickText(b, '.sidebar .chan', 'Jam room');
  await b.until(`return !!$('.main .song .transport')`);
  check('computer: a song opened from the sheet takes the main column, the sheet gone, the member list hidden', await b.evaluate(`return !$('dialog[open]') && !!$('.main .song') && !$('.members') && !$('.composer') && $('.main .song').getBoundingClientRect().right <= innerWidth && !$('.top .title') && $('.main .song h2').textContent === 'Fixture'`));
  await clickText(b, '.sidebar .chan', 'Back to chat');
  check('computer: Back to chat brings the conversation and the member list back', await b.until(`return !!$('.composer') && !!$('.members') && !$('.song')`));
  await clickText(b, '.sidebar .chan', 'Jam room');
  check('computer: Jam room goes straight back to the open song', await b.until(`return !!$('.main .song .transport') && !$('dialog[open]')`));
  await b.evaluate(`$('.sidebar .chan').click()`);
  check('computer: picking a channel leaves the song', await b.until(`return !!$('.composer') && !$('.song')`));
  await b.until(`return $$('.msg .chip').some((c) => c.textContent.trim() === 'Open at bar 2')`, 10000);
  await clickText(b, '.msg .chip', 'Open at bar 2');
  check('computer: a jam link opens the song in the main column at its bar', await b.until(`return !!$('.main .song') && Math.abs(parseFloat($('.playhead').ariaValueNow) - 2.4) < 0.1`, 15000), await b.evaluate(`return $('.playhead')?.ariaValueNow ?? 'no song'`));
  await b.evaluate(`$('.song-head button').click()`);
  check("computer: the song's Back closes it and shows the list again", await b.until(`return !!$('dialog .song-row') && !$('.song') && !!$('.composer')`, 10000));
  await b.key('Escape');
  await b.until(`return !$('dialog[open]')`);
  await a.evaluate(`const mk = URL.createObjectURL; URL.createObjectURL = (b) => ((window.__blob = b), mk.call(URL, b))`);
  await a.evaluate(`window.__dl = []; const c = HTMLAnchorElement.prototype.click; HTMLAnchorElement.prototype.click = function () { if (this.download) return void __dl.push({ name: this.download, href: this.href }); return c.call(this); }`);
  await clickText(a, '.event .chip', 'Add to calendar');
  const ics = await a.until(`const d = __dl[0]; return d && { name: d.name, blob: d.href.startsWith('blob:'), text: await __blob.text() }`);
  check('Add to calendar: pf-core\'s .ics downloads as "<title>.ics" (UTC times, the room and place, CRLF)', ics?.name === 'Friday jam.ics' && ics.blob && ics.text.startsWith('BEGIN:VCALENDAR\r\nVERSION:2.0\r\n') && /SUMMARY:Friday jam\r\n/.test(ics.text) && ics.text.includes(`LOCATION:Ping Floyd: ${room}`) && /DTSTART:\d{8}T\d{6}Z\r\n/.test(ics.text) && ics.text.endsWith('END:VCALENDAR\r\n'), JSON.stringify(ics));
  await clickText(a, '.event .chip', 'Delete');
  await clickText(a, '.question button', 'Delete');
  check('Delete a jam: it goes from the list', await a.until(`return /No jams scheduled/.test($('.schedule').textContent)`, 10000));
  check('the Jams tab shows its dot while a song is new to you', await a.evaluate(`return $$('.tabs .tab')[2].classList.contains('dot') === ($$('.songs .new-dot').length > 0)`));

  // Room settings (an admin: ann made the room)
  await a.tap('.tabs .tab:nth-child(1)');
  await a.tap('.top [aria-label="More"]');
  check('⋯ has Room settings for an admin', await a.until(`return $$('.rows button').some((x) => /Room settings/.test(x.textContent))`));
  await clickText(a, '.rows button', 'Room settings');
  check('Room settings: the window lists its sections', await a.until(`return $$('.set-items button').slice(-8).map((x) => x.textContent.trim()).join('|') === 'Name and picture|Channels|Emoji and stickers|Magic words|Jam storage|Admins and bans|Access|Danger zone'`));
  await a.shot('web-phone-room-settings');
  await click(a, '[data-section=channels]');
  await fill(a, '[aria-label="New text channel"]', 'jamchan');
  await a.evaluate(`$('[aria-label="New text channel"]').form.requestSubmit()`);
  check('Channels: add a text channel; it shows in the room', await a.until(`return /# jamchan/.test($('.rs-list').textContent)`, 10000));
  await click(a, '[aria-label="Edit the topic of jamchan"]');
  await fill(a, '[aria-label="Topic of jamchan"]', 'Riffs only');
  await a.evaluate(`$('[aria-label="Topic of jamchan"]').form.requestSubmit()`);
  check('Topic editor: an admin sets a channel\'s topic; it shows under the channel once the room says it', await a.until(`return /Riffs only/.test($('.rs-list').textContent)`, 10000));
  await click(a, '[aria-label="Edit the topic of jamchan"]');
  check('Topic editor: the field starts with the current topic, Save becomes Clear when emptied', await a.evaluate(`const i = $('[aria-label="Topic of jamchan"]'); const was = i.value; i.value = ''; i.dispatchEvent(new Event('input', { bubbles: true })); await new Promise((r) => setTimeout(r, 100)); return was === 'Riffs only' && $('.search button.primary').textContent.trim() === 'Clear'`));
  await a.evaluate(`$('[aria-label="Topic of jamchan"]').form.requestSubmit()`);
  check('Topic editor: Clear removes it', await a.until(`return !/Riffs only/.test($('.rs-list').textContent)`, 10000));
  await fill(a, '[aria-label="New voice channel"]', 'booth');
  await a.evaluate(`$('[aria-label="New voice channel"]').form.requestSubmit()`);
  check('Channels: add a voice channel', await a.until(`return $$('.rs-list')[1]?.textContent.includes('booth')`, 10000));
  await click(a, '[aria-label="Delete jamchan"]');
  check('Delete a channel asks first (Cancel keeps it)', await a.until(`return /Delete # jamchan/.test($('.question').textContent)`));
  await clickText(a, '.question button', 'Cancel');
  check('…Cancel keeps it', await a.evaluate(`return !$('.question') && /jamchan/.test($('.rs-list').textContent)`));
  await click(a, '[aria-label="Delete jamchan"]');
  await a.until(`return !!$('.question')`);
  check('a question stays on a tap outside it, and Back cancels only it', await a.evaluate(`const d = $('.question').closest('dialog'); for (const t of ['pointerdown', 'click']) d.dispatchEvent(new MouseEvent(t, { bubbles: true, detail: 1 })); await new Promise((r) => setTimeout(r, 200)); const stayed = !!$('.question'); history.back(); await new Promise((r) => setTimeout(r, 500)); return stayed && !$('.question') && !!$('.rs-list')`));
  await click(a, '[aria-label="Delete jamchan"]');
  await clickText(a, '.question button', 'Delete');
  check('…Delete removes it', await a.until(`return !/jamchan/.test($('.rs-list').textContent)`, 10000));
  await click(a, '[aria-label="Delete booth"]');
  await clickText(a, '.question button', 'Delete');
  check('…and the voice channel', await a.until(`return !/booth/.test(document.body.textContent)`, 10000));
  await click(a, '[aria-label="Back to all settings"]');
  await click(a, '[data-section=people]');
  check('People: everyone here with Admin, Kick and Ban', await a.until(`return $$('.people-list li').length >= 3 && /kim/.test($('.people-list').textContent)`), await a.evaluate(`return $$('.people-list li').map((l) => l.textContent.trim().slice(0, 12) + ':' + l.querySelector('.chip').getAttribute('aria-pressed')).join(' ')`));
  await a.evaluate(`const li = $$('.people-list li').find((l) => /kim/.test(l.textContent)); li.querySelector('.chip').click()`);
  check('Make admin: kim is an admin (the chip is pressed), and Remove admin undoes it', await a.until(`const li = $$('.people-list li').find((l) => /kim/.test(l.textContent)); return li.querySelector('.chip').getAttribute('aria-pressed') === 'true'`, 10000));
  await a.evaluate(`const li = $$('.people-list li').find((l) => /kim/.test(l.textContent)); li.querySelector('.chip').click()`);
  check('…off again', await a.until(`const li = $$('.people-list li').find((l) => /kim/.test(l.textContent)); return li.querySelector('.chip').getAttribute('aria-pressed') === 'false'`, 10000));
  await a.evaluate(`const li = $$('.people-list li').find((l) => /bob/.test(l.textContent)); [...li.querySelectorAll('.chip')].find((c) => /Ban/.test(c.textContent)).click()`);
  check('Ban asks first, in words (Cancel keeps bob)', await a.until(`return /Ban bob\?/.test($('.question')?.textContent ?? '')`));
  await clickText(a, '.question button', 'Cancel');
  await a.evaluate(`const li = $$('.people-list li').find((l) => /kim/.test(l.textContent)); [...li.querySelectorAll('.chip')].find((c) => /Kick/.test(c.textContent)).click()`);
  await clickText(a, '.question button', 'Kick');
  check('Kick: kim leaves the room', await a.until(`return !/kim/.test($('.people-list').textContent)`, 10000), await a.evaluate(`return JSON.stringify(window.__toasts)`));
  await click(a, '[aria-label="Back to all settings"]');
  await click(a, '[data-section=access]');
  check('Access: nobody is listed by a raw id', await a.until(`return !!$('.rs-form') && !/\bg:[0-9a-f]{8}/.test($('.sheet').textContent)`));
  await clickText(a, '.segment button', 'Only admins');
  check('Access: who can invite is a segment (Admins pressed)', await a.until(`return $$('[aria-label="Who can invite"] button').find((x) => x.textContent === 'Only admins').getAttribute('aria-pressed') === 'true'`, 10000), await a.evaluate(`return JSON.stringify(window.__toasts)`));
  await clickText(a, '.segment button', 'Members');
  await click(a, '[aria-label="Back to all settings"]');
  await click(a, '[data-section=emoji]');
  const png = path.join(tmp, 'jamup.png');
  fs.writeFileSync(png, Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==', 'base64'));
  const doc = (await a.send('DOM.getDocument', { depth: 0 })).result.root.nodeId;
  const input = (await a.send('DOM.querySelector', { nodeId: doc, selector: '.file-chip input[type=file]' })).result.nodeId;
  await a.send('DOM.setFileInputFiles', { nodeId: input, files: [png] });
  check('Emoji: a picture is chosen, drawn small, and named from its file', await a.until(`return !!$('.emoji-preview') && $('[aria-label="Emoji name"]').value === 'jamup'`, 10000), await a.evaluate(`return [!!$('.emoji-preview'), $('[aria-label="Emoji name"]')?.value].join()`));
  await a.evaluate(`$('.rs-form button[type=submit]').click()`);
  check('Emoji: added to the room (its :name: and picture), and removable', await a.until(`return /:jamup:/.test($('.emoji-list').textContent) && !!$('.emoji-list img')`, 10000), await a.evaluate(`return JSON.stringify(window.__toasts)`));
  await click(a, '[aria-label="Remove :jamup:"]');
  await clickText(a, '.question button', 'Remove');
  check('…Remove takes it out', await a.until(`return !/:jamup:/.test($('.emoji-list').textContent)`, 10000));
  await click(a, '[aria-label="Back to all settings"]');
  await click(a, '[data-section=effects]');
  check('Room effects: the built-in ones are chips', await a.until(`return $$('[aria-label="Built-in room effects"] .chip').length === 28`, 10000));
  await clickText(a, '[aria-label="Built-in room effects"] .chip', 'rain');
  check('Turn a built-in room effect off: its chip is no longer pressed', await a.until(`return $$('[aria-label="Built-in room effects"] .chip').find((c) => /rain/.test(c.textContent)).getAttribute('aria-pressed') === 'false'`, 10000));
  await clickText(a, '[aria-label="Built-in room effects"] .chip', 'rain');
  await fill(a, '[aria-label="Word"]', 'jamword');
  await fill(a, '[aria-label="One to three emoji"]', '🎸🥁');
  await clickText(a, '[aria-label="Look"] .mw-style', 'Burst');
  await a.evaluate(`$('.rs-form button[type=submit]').click()`);
  check('Room effects: add a word of your own (look, emoji, sound); it lists with its look', await a.until(`return /🎸🥁 jamword/.test($('.rs-list').textContent) && /Burst/.test($('.rs-list').textContent)`, 10000));
  await a.evaluate(`$('[aria-label="jamword on"]').click()`);
  check('…switched off', await a.until(`return $('[aria-label="jamword on"]').getAttribute('aria-pressed') === 'false'`, 10000));
  await click(a, '[aria-label="Delete jamword"]');
  await clickText(a, '.question button', 'Delete');
  check('…and deleted', await a.until(`return !/jamword/.test($('.rs-list').textContent)`, 10000));
  await click(a, '[aria-label="Back to all settings"]');
  await click(a, '[data-section=danger]');
  await click(a, '.rows button.danger');
  check('Delete room asks first, naming the room (and Cancel keeps it)', await a.until(`return new RegExp('Delete ' + ${JSON.stringify(room)}).test($('.question')?.textContent ?? '')`));
  await clickText(a, '.question button', 'Cancel');
  await a.key('Escape');
  await a.key('Escape');
  kim.ws.close();

  // --- Settings (#1003) ---
  await more('Settings');
  check('⋯ → Settings: one window with the sections listed, profile first, no dropdown', await a.until(`const t = $('.set-items')?.textContent ?? ''; return /Account/.test(t) && /Appearance/.test(t) && /Notifications/.test(t) && /App/.test(t) && /Profile/.test($('.set-section').textContent) && !$('.sheet select')`));
  await a.evaluate(`$('.set-nav-foot .link').click()`);
  check("Settings: What's new opens the release notes any time", await a.until(`return $$('dialog.sheet .whats-new-rel .notes li').length > 0`, 10000), await a.evaluate(`return $('dialog.sheet')?.textContent.slice(0, 200)`));
  await a.key('Escape');
  await a.until(`return !$('.sheet')`);
  await more('Settings');
  await section(a, 'appearance');
  await a.until(`return !!$('.theme-chip') && $$('.sheet .theme-chip').length === 8`);
  check('no Check for updates, Host or zoom in the browser', await a.evaluate(`return !/Check for updates|Host|Zoom/.test($('.sheet').textContent)`));
  await a.evaluate(`$$('.theme-chip').find((c) => c.textContent.includes('Light')).click()`);
  check('Light theme: the page repaints and the choice is kept (localStorage.theme)', await a.until(`return localStorage.theme === 'light' && document.documentElement.dataset.scheme === 'light' && getComputedStyle(document.body).backgroundColor === 'rgb(255, 255, 255)'`));
  await a.evaluate(`$('[aria-label="Accent Green"]').click()`);
  check('an accent swatch recolours buttons and is kept', await a.until(`return localStorage.accent === '#22c55e' && /^#[0-9a-f]{6}$/.test(document.documentElement.style.getPropertyValue('--accent'))`));
  await a.evaluate(`$$('.theme-chip').find((c) => c.textContent.includes('Dark')).click(); $('[aria-label="Accent Theme default"]').click()`);
  check('Dark again and the theme\'s own accent: the stylesheet\'s colours are back', await a.until(`return localStorage.theme === 'dark' && !localStorage.accent && document.documentElement.style.getPropertyValue('--accent') === ''`));
  await section(a, 'profile');
  await a.evaluate(`const i = $('[aria-label="About me"]'); i.value = 'plays bass'; i.dispatchEvent(new Event('input', { bubbles: true })); i.form.requestSubmit()`);
  await a.evaluate(`$('[aria-label="Name colour green"]').click()`);
  await a.evaluate(`$$('[aria-label="Name font"] .chip').find((x) => x.textContent === 'Mono').click()`);
  check('a name font is a chip (Mono), kept and sent in the profile', await a.until(`return JSON.parse(localStorage.profile ?? '{}').font === 'mono' && $$('[aria-label="Name font"] .chip').length === 6 && !$('.sheet select')`));
  await a.evaluate(`const c = document.createElement('canvas'); c.width = 300; c.height = 200; const g = c.getContext('2d'); g.fillStyle = '#c33'; g.fillRect(0, 0, 300, 200); const blob = await new Promise((r) => c.toBlob(r, 'image/png')); const dt = new DataTransfer(); dt.items.add(new File([blob], 'me.png', { type: 'image/png' })); const i = $('.pic-row input[type=file]'); i.files = dt.files; i.dispatchEvent(new Event('change', { bubbles: true }))`);
  check('a picture is cropped square, scaled to 128 px, a JPEG data URL kept (localStorage.pic)', await a.until(`if (!localStorage.pic?.startsWith('data:image/jpeg;base64,')) return false; const im = new Image(); im.src = localStorage.pic; await im.decode(); return im.naturalWidth === 128 && im.naturalHeight === 128 && localStorage.pic.length < 100000`));
  check('About me and a name colour are kept (localStorage.profile) and sent', await a.until(`const p = JSON.parse(localStorage.profile ?? '{}'); return p.about === 'plays bass' && p.color === 'green'`));
  await sleep(1500); // the card is a snapshot: the profile must have arrived
  await b.evaluate(`$$('.members .person').find((p) => p.textContent.includes('ann')).click()`);
  check("a friend's people list shows your picture", await b.until(`return $$('.members .person').some((p) => p.textContent.includes('ann') && p.querySelector('img')?.src.startsWith('data:image/jpeg'))`));
  check("a friend's card for you shows About me", await b.until(`return /plays bass/.test($('.person-card .about')?.textContent ?? '')`));
  await b.evaluate(`$('.person-card [aria-label="Close"]').click()`);
  // the audio pickers
  await section(a, 'voice');
  check('Audio: Default is pressed; the microphones are chips', await a.until(`const g = $('[aria-label="Microphone"]'); return !!g && g.querySelector('.chip[aria-pressed="true"]').textContent === 'Default'`));
  const mics = await a.evaluate(`return $$('[aria-label="Microphone"] .chip').length`);
  if (mics > 1) {
    await a.evaluate(`$$('[aria-label="Microphone"] .chip')[1].click()`);
    check('a microphone chip is kept (localStorage.micId)', await a.until(`return !!localStorage.micId`));
  }
  const sinks = await a.evaluate(`return 'setSinkId' in HTMLMediaElement.prototype`);
  check('speakers can be picked where setSinkId exists', !sinks || (await a.evaluate(`return !!$('[aria-label="Speakers"]')`)));
  // Do Not Disturb: the core holds back the notification
  await section(a, 'profile');
  await a.evaluate(`$$('.pres button').find((x) => x.textContent === 'Do Not Disturb').click()`);
  check('Do Not Disturb is kept and friends see it (people list)', await a.until(`return localStorage.presence === 'dnd'`));
  await a.key('Escape');
  await a.until(`return !$('.sheet')`);
  await a.tap('.tab:nth-child(4)');
  await sleep(3200);
  const before = await a.evaluate(`return __notes.length`);
  const oscDnd = await a.evaluate(`return __osc`);
  await say('dnd quiet');
  await sleep(1500);
  check('Do Not Disturb: no message sound scheduled', (await a.evaluate(`return __osc`)) === oscDnd);
  check('Do Not Disturb: no notification or toast while away', (await a.evaluate(`return __notes.length`)) === before && (await a.evaluate(`return !$('.toast-card')`)));
  await a.evaluate(`document.hasFocus = () => true; dispatchEvent(new Event('focus'))`);
  await a.tap('.tab:nth-child(1)');
  await more('Settings');
  await a.until(`return !!$('.sheet .sheet-title')`);
  await a.evaluate(`$$('.pres button').find((x) => x.textContent === 'Online').click()`);
  check('Online again', await a.until(`return !localStorage.presence`));
  await a.key('Escape');
  await a.until(`return !$('.sheet')`);
  // a first DM (on the computer): its conversation opens and stays
  await b.evaluate(`$$('.members .person').find((p) => p.textContent.includes('ann')).click()`);
  await b.until(`return !!$('.person-card')`);
  await b.evaluate(`$$('.person-card button').find((x) => x.textContent === 'Message').click()`);
  await sleep(800);
  check('Message on a person card opens a DM with them', await b.until(`return $('.top .title').textContent === 'Direct messages' && $('.inbox h2')?.textContent === '@ann' && $('.composer textarea').placeholder === 'Message @ann'`));
  await b.evaluate(`$$('.sidebar .chan')[0].click()`);

  // GIFs: a bottom sheet; a pick is sent and drawn as the GIF
  await a.tap('.gif-btn');
  check('GIFs slide up from the bottom (trending first)', await a.until(`const s = $('dialog.sheet'); return s && $$('.gif-pick').length === 6 && Math.abs(s.getBoundingClientRect().bottom - innerHeight) < 2`));
  await a.evaluate(`const i = $('.sheet input'); i.value = 'cats'; i.dispatchEvent(new Event('input', { bubbles: true }))`);
  await a.until(`return $('.gif-pick')?.title === 'cats 0'`);
  await a.tap('.gif-pick');
  check('a picked GIF is sent and shows as the GIF', (await a.until(`return !$('.sheet')`)) && (await b.until(`return $$('img.gif').some((g) => g.alt === 'GIF: cats' && g.getAttribute('width') === '200')`)));
  const evil = 'https://static.klipy.com.evil.example/ii/x.gif';
  await b.evaluate(`const i = $('.composer textarea'); i.value = ${JSON.stringify(evil)}; i.dispatchEvent(new Event('input', { bubbles: true })); $('.composer button[type=submit]').click()`);
  check("a look-alike of KLIPY's host stays text", await b.until(`return $$('.msg .text').some((p) => p.textContent === ${JSON.stringify(evil)}) && !$$('img.gif').some((g) => g.src.includes('evil'))`));

  // files in chat (#998): the paperclip sends a card, a friend downloads it straight from the sender, byte for byte
  const pattern = '(i * 7 + Math.floor(i / 512)) % 256';
  await b.evaluate(`const bytes = Uint8Array.from({ length: 300000 }, (_, i) => ${pattern});
    const dt = new DataTransfer(); dt.items.add(new File([bytes], 'take one.bin', { type: 'application/octet-stream' }));
    const f = $('.composer input[type=file]'); f.files = dt.files; f.dispatchEvent(new Event('change', { bubbles: true }))`);
  check(
    "web files: the paperclip's file is a card (name, size; yours says it stays available, a friend's has Download)",
    (await b.until(`return $$('.file-card').some((c) => c.textContent.includes('take one.bin') && /Stays available/.test(c.textContent))`)) &&
      (await a.until(`return $$('.file-card').some((c) => c.querySelector('.file-name').textContent === 'take one.bin' && c.querySelector('.file-size').textContent === '300 KB' && !!c.querySelector('.file-get'))`))
  );
  // the page saves through a link to a Blob: the test reads that Blob instead of saving it (the page's CSP has no blob: fetch)
  await a.evaluate(`window.__saved = null; const click = HTMLAnchorElement.prototype.click;
    const blobs = new Map(), url = URL.createObjectURL; URL.createObjectURL = (o) => { const u = url(o); blobs.set(u, o); return u; };
    HTMLAnchorElement.prototype.click = function () { if (!this.download) return click.call(this); blobs.get(this.href).arrayBuffer().then((b) => (window.__saved = { name: this.download, bytes: new Uint8Array(b) })); };
    $$('.file-card').find((c) => c.textContent.includes('take one.bin')).querySelector('.file-get').click()`);
  const saved = await a.until(`const s = window.__saved; return s && { name: s.name, n: s.bytes.length, ok: s.bytes.every((x, i) => x === ${pattern}) }`, 20000);
  check('web files: the download arrives byte for byte under the name shown', saved?.name === 'take one.bin' && saved.n === 300000 && saved.ok, JSON.stringify(saved));
  check('web files: its status says Downloaded', await a.until(`return $$('.file-card .file-status').some((s) => s.textContent === 'Downloaded')`));
  await b.evaluate(`const c = Object.assign(document.createElement('canvas'), { width: 2000, height: 1000 }); const g = c.getContext('2d');
    g.fillStyle = '#c83'; g.fillRect(0, 0, 2000, 1000); g.fillStyle = '#38c'; g.fillRect(500, 200, 900, 500);
    const blob = await new Promise((r) => c.toBlob(r, 'image/png')); const dt = new DataTransfer(); dt.items.add(new File([blob], 'shot.png', { type: 'image/png' }));
    $('.composer textarea').dispatchEvent(new ClipboardEvent('paste', { clipboardData: dt, bubbles: true, cancelable: true }))`);
  check(
    'web files: a pasted picture goes with its preview (a JPEG of 800 px under 100 KB), the card its caption',
    await a.until(`return $$('.msg').some((m) => m.querySelector('.file-name')?.textContent === 'shot.png' && /^data:image\\/jpeg;/.test(m.querySelector('img.pic')?.src) && m.querySelector('img.pic').getAttribute('width') === '800' && m.querySelector('img.pic').src.length <= 100000)`, 15000)
  );

  check(
    'web files: the room stores a file up to its limit (the card says In the room; the friend downloads it from the room)',
    await a.until(`return $$('.file-card').some((c) => c.textContent.includes('take one.bin') && c.querySelector('.chip-note')?.textContent === 'In the room')`)
  );
  await b.evaluate(`const dt = new DataTransfer(); dt.items.add(new File([new Uint8Array(27e6)], 'big one.bin', { type: 'application/octet-stream' }));
    const f = $('.composer input[type=file]'); f.files = dt.files; f.dispatchEvent(new Event('change', { bubbles: true }))`);
  check(
    'web files: a file over the 25 MB limit says so and goes peer to peer (Direct)',
    (await b.until(`return /over 25 MB/.test($('.toast')?.textContent ?? '')`)) && (await b.until(`return $$('.file-card').some((c) => c.textContent.includes('big one.bin') && c.querySelector('.chip-note')?.textContent === 'Direct')`))
  );
  // audio and video files play in their card (a Blob URL, after a tap); sound starts only from a tap
  await b.evaluate(`const wav = new Uint8Array(44 + 8000); const v = new DataView(wav.buffer);
    [...'RIFF'].forEach((c, i) => (wav[i] = c.charCodeAt(0))); v.setUint32(4, 36 + 8000, true); [...'WAVEfmt '].forEach((c, i) => (wav[8 + i] = c.charCodeAt(0)));
    v.setUint32(16, 16, true); v.setUint16(20, 1, true); v.setUint16(22, 1, true); v.setUint32(24, 8000, true); v.setUint32(28, 8000, true); v.setUint16(32, 1, true); v.setUint16(34, 8, true);
    [...'data'].forEach((c, i) => (wav[36 + i] = c.charCodeAt(0))); v.setUint32(40, 8000, true); wav.fill(128, 44);
    const dt = new DataTransfer(); dt.items.add(new File([wav], 'idea.wav', { type: 'audio/wav' }));
    const f = $('.composer input[type=file]'); f.files = dt.files; f.dispatchEvent(new Event('change', { bubbles: true }))`);
  check(
    'web player: an audio file shows a player in its card, Play makes an <audio> from the file (yours at once)',
    (await b.until(`return !!$$('.file-card').find((c) => c.textContent.includes('idea.wav'))?.querySelector('.player button[aria-label^="Play"]')`)) &&
      (await b.evaluate(`$$('.file-card').find((c) => c.textContent.includes('idea.wav')).querySelector('.player button').click()`), await b.until(`const au = $$('.file-card').find((c) => c.textContent.includes('idea.wav')).querySelector('audio'); return au && au.src.startsWith('blob:') && !au.loop`))
  );
  // Safari plays only what starts inside the tap: the page records each play() and the test reads the record in the click's own tick
  const tap = (p, text, name) => p.evaluate(`window.__plays = []; if (!HTMLMediaElement.prototype.__real) { const real = (HTMLMediaElement.prototype.__real = HTMLMediaElement.prototype.play); HTMLMediaElement.prototype.play = function () { window.__plays.push({ src: this.src, loop: this.loop }); return real.apply(this, arguments); }; }
    const c = $$('.file-card').find((c) => c.textContent.includes(${JSON.stringify(text)})); c.querySelector(${JSON.stringify(name)}).click(); return window.__plays.length`);
  check(
    "web player: a friend's room file streams from its room URL (no download); play() is called in the tap itself",
    (await a.until(`const au = $$('.file-card').find((c) => c.textContent.includes('idea.wav'))?.querySelector('audio'); return au && /\\/jam\\/blob\\//.test(au.src)`, 20000)) &&
      (await tap(a, 'idea.wav', '.player button')) >= 1 &&
      (await a.evaluate(`return /\\/jam\\/blob\\//.test(window.__plays[0].src) && !window.__plays[0].loop && !$$('.file-card .file-status').some((s) => /Downloading/.test(s.textContent))`))
  );
  check('web player: the room serves a file in ranges (206 with Content-Range, Accept-Ranges)', await a.evaluate(`const au = $$('.file-card').find((c) => c.textContent.includes('idea.wav')).querySelector('audio'); const r = await fetch(au.src, { headers: { Range: 'bytes=10-19' } }); return r.status === 206 && /^bytes 10-19\\/8044$/.test(r.headers.get('Content-Range')) && r.headers.get('Accept-Ranges') === 'bytes' && (await r.arrayBuffer()).byteLength === 10`));
  // a direct file (over the room's limit) plays as it comes (#1125): the sender serves byte ranges over its data channel and the page's
  // service worker hands them to <audio>; a sender from before ranges, or a page the worker doesn't control, downloads it whole first
  const wavIn = `window.__wav = (n) => { const w = new Uint8Array(44 + n); const v = new DataView(w.buffer);
    [...'RIFF'].forEach((c, i) => (w[i] = c.charCodeAt(0))); v.setUint32(4, 36 + n, true); [...'WAVEfmt '].forEach((c, i) => (w[8 + i] = c.charCodeAt(0)));
    v.setUint32(16, 16, true); v.setUint16(20, 1, true); v.setUint16(22, 1, true); v.setUint32(24, 8000, true); v.setUint32(28, 8000, true); v.setUint16(32, 1, true); v.setUint16(34, 8, true);
    [...'data'].forEach((c, i) => (w[36 + i] = c.charCodeAt(0))); v.setUint32(40, n, true);
    for (let i = 0; i < n; i++) w[44 + i] = 128 + ((i * 7 + Math.floor(i / 512)) % 41) - 20; return w; }`;
  const sampleAt = (p) => 128 + (((p - 44) * 7 + Math.floor((p - 44) / 512)) % 41) - 20;
  const sendWav = (name, n) => b.evaluate(`${wavIn}; const dt = new DataTransfer(); dt.items.add(new File([window.__wav(${n})], ${JSON.stringify(name)}, { type: 'audio/wav' }));
    const f = $('.composer input[type=file]'); f.files = dt.files; f.dispatchEvent(new Event('change', { bubbles: true }))`);
  const audioOf = (name) => `$$('.file-card').find((c) => c.textContent.includes(${JSON.stringify(name)}))?.querySelector('audio')`;
  const statusOf = (name) => `$$('.file-card').find((c) => c.textContent.includes(${JSON.stringify(name)}))?.querySelector('.file-status')?.textContent ?? ''`;
  await sendWav('long take.wav', 40e6);
  check(
    "web player: a direct file (over the room's limit) streams: Play calls play() in the tap on a silent loop, then the element plays it through the service worker",
    (await a.until(`return !!$$('.file-card').find((c) => c.textContent.includes('long take.wav'))?.querySelector('.player button')`, 20000)) &&
      (await tap(a, 'long take.wav', '.player button')) >= 1 &&
      (await a.evaluate(`const p = window.__plays[0]; return p.src.startsWith('blob:') && p.loop`)) &&
      (await a.until(`const au = ${audioOf('long take.wav')}; return !au.loop && /\\/__pf\\/direct\\//.test(au.src) && window.__plays.length >= 2`, 30000))
  );
  check(
    'web player: it plays before it is all there (the clock moves while the card says it has loaded only part)',
    await a.until(`const au = ${audioOf('long take.wav')}; return au.currentTime > 0.5 && /^Streaming, \\d+% loaded$/.test(${statusOf('long take.wav')})`, 20000),
    await a.evaluate(`return ${statusOf('long take.wav')}`)
  );
  check(
    'web player: the worker serves any range of it, byte for byte (206, Content-Range, the sender\'s bytes; past the end is 416)',
    await a.evaluate(`const au = ${audioOf('long take.wav')}; const r = await fetch(au.src, { headers: { Range: 'bytes=27000000-27000015' } }); const got = new Uint8Array(await r.arrayBuffer());
      const past = await fetch(au.src, { headers: { Range: 'bytes=40000044-' } });
      return r.status === 206 && r.headers.get('Content-Range') === 'bytes 27000000-27000015/40000044' && got.length === 16 && got.every((x, i) => x === (${sampleAt.toString()})(27000000 + i)) && past.status === 416`)
  );
  check(
    'web player: seek works: a jump near the end plays from there',
    (await a.evaluate(`const au = ${audioOf('long take.wav')}; au.currentTime = 4900; return true`)) &&
      (await a.until(`const au = ${audioOf('long take.wav')}; return !au.seeking && au.currentTime > 4900.5 && !au.paused`, 30000))
  );
  await a.evaluate(`${audioOf('long take.wav')}.pause()`);
  await sleep(1500);
  const loaded = await a.evaluate(`return ${statusOf('long take.wav')}`);
  await sleep(2500);
  check('web player: pause stops pulling (the card\'s loaded share holds still)', loaded === (await a.evaluate(`return ${statusOf('long take.wav')}`)) && /^Streaming/.test(loaded), loaded);
  await a.evaluate(`${audioOf('long take.wav')}.play()`);
  check('web player: play after a pause carries on from the same place', await a.until(`const au = ${audioOf('long take.wav')}; return !au.paused && au.currentTime > 4901`, 15000));
  // a sender from before ranges (here: the friend's page hides the ask for them, so it sends the whole file) downloads first, as it did
  await b.evaluate(`const d = Object.getOwnPropertyDescriptor(MessageEvent.prototype, 'data'); window.__oldData = d;
    Object.defineProperty(MessageEvent.prototype, 'data', { ...d, get() { const v = d.get.call(this); return typeof v === 'string' ? v.replace(/"ranged":true/g, '"ranged":false') : v; } })`);
  await sendWav('older sender.wav', 27e6);
  check(
    'web player: a sender without ranges falls back to the whole download: the element plays a Blob after it',
    (await a.until(`return !!$$('.file-card').find((c) => c.textContent.includes('older sender.wav'))?.querySelector('.player button')`, 20000)) &&
      (await tap(a, 'older sender.wav', '.player button')) >= 1 &&
      (await a.until(`const au = ${audioOf('older sender.wav')}; return !au.loop && au.src.startsWith('blob:') && au.currentTime > 0.3`, 60000))
  );
  await b.evaluate(`Object.defineProperty(MessageEvent.prototype, 'data', window.__oldData)`);
  // a page the worker doesn't control can't stream: the whole download as well
  await a.evaluate(`Object.defineProperty(navigator.serviceWorker, 'controller', { get: () => null, configurable: true })`);
  await sendWav('no worker.wav', 27e6);
  check(
    'web player: a page the service worker does not control falls back to the whole download too',
    (await a.until(`return !!$$('.file-card').find((c) => c.textContent.includes('no worker.wav'))?.querySelector('.player button')`, 20000)) &&
      (await tap(a, 'no worker.wav', '.player button')) >= 1 &&
      (await a.until(`const au = ${audioOf('no worker.wav')}; return !au.loop && au.src.startsWith('blob:') && au.currentTime > 0.3`, 60000))
  );
  await a.evaluate(`delete navigator.serviceWorker.controller`);
  await b.evaluate(`const bytes = new Uint8Array(2000); const dt = new DataTransfer(); dt.items.add(new File([bytes], 'clip.mp4', { type: 'video/mp4' }));
    const f = $('.composer input[type=file]'); f.files = dt.files; f.dispatchEvent(new Event('change', { bubbles: true }))`);
  check(
    'web video: an mp4 card has Play beside it; Play puts a <video controls> with the first frame in the message',
    (await b.until(`return !!$$('.file-card').find((c) => c.textContent.includes('clip.mp4'))?.querySelector('.file-play')`)) &&
      (await b.evaluate(`$$('.file-card').find((c) => c.textContent.includes('clip.mp4')).querySelector('.file-play').click()`), await b.until(`const v = $('video.pic'); return v && v.controls && /^blob:.*#t=0.001$/.test(v.src)`))
  );
  check("web video: the friend's Play streams the room's file (the <video> src is its room URL, no download)", (await a.until(`const c = $$('.file-card').find((c) => c.textContent.includes('clip.mp4')); if (!c) return false; if (!$$('video.pic').some((v) => /\\/jam\\/blob\\//.test(v.src))) c.querySelector('.file-play')?.click(); return $$('video.pic').some((v) => /\\/jam\\/blob\\/.*#t=0.001$/.test(v.src))`, 20000)));
  // a riff (the room posts it after the upload; a friend's page plays it from the room)
  const rif = client(room, { port: WR });
  await rif.join('rif', 'pf-web-test-pw');
  await rif.next('welcome');
  rif.send({ t: 'jam', do: 'riff', req: 7, channel: 'general', size: 3000, length: 5, peaks: Array.from({ length: 100 }, (_, i) => (i % 10) / 10) });
  const riffTicket = (await rif.next('jamTicket', 10000))?.ticket;
  const mp3 = new Uint8Array(3000); mp3.set([0xff, 0xfb, 0x90, 0x64]);
  await fetch(`${SITE}/room/${room}/jam/${riffTicket}`, { method: 'POST', body: mp3 });
  check(
    'web riff: a 🎸 Riff message is a player with its waveform and length (the text hidden), Play loads the room\'s audio',
    (await a.until(`return $$('.msg .player').some((p) => p.querySelectorAll('.wave i').length === 100 && p.querySelector('.time').textContent === '0:05')`, 15000)) &&
      !(await a.evaluate(`return $$('.msg .text').some((t) => t.textContent.includes('Riff'))`)) &&
      (await a.evaluate(`const p = $$('.msg .player').find((p) => p.querySelectorAll('.wave i').length === 100); p.querySelector('button').click()`), await a.until(`const au = $$('.msg .player').find((p) => p.querySelectorAll('.wave i').length === 100).querySelector('audio'); return au && /\\/jam\\/blob\\//.test(au.src)`))
  );
  check('web riff: its player is a slider with a time (keyboard seekable)', await a.evaluate(`const w = $('.msg .player .wave'); return w.getAttribute('role') === 'slider' && w.tabIndex === 0 && !!w.getAttribute('aria-valuetext')`));
  rif.ws.close();

  // Google Drive (an admin: ann): Link opens only Google's sign-in page, the callback links it, Keep sends a file there. Only the fake Google is ever reached.
  const roomSettings = async () => {
    await a.tap('.tabs .tab:nth-child(1)');
    await a.tap('.top [aria-label="More"]');
    await clickText(a, '.rows button', 'Room settings');
    await click(a, '[data-section=drive]');
  };
  await roomSettings();
  check('Drive: an unlinked room offers Link Google Drive', await a.until(`return $$('.sheet button.primary').some((x) => x.textContent.trim() === 'Link Google Drive')`));
  await clickText(a, '.sheet button.primary', 'Link Google Drive');
  check(
    "Drive: Link shows Continue to Google, a link to Google's own sign-in page only (new tab, no opener)",
    await a.until(`const l = $('.sheet a.btn'); return l && l.href.startsWith('https://accounts.google.com/') && l.target === '_blank' && l.rel.includes('noopener')`, 15000)
  );
  const gstate = new URL(await a.evaluate(`return $('.sheet a.btn').href`)).searchParams.get('state');
  const back = await fetch(`${SITE}/oauth/google?state=${encodeURIComponent(gstate)}&code=good`);
  check('Drive: coming back from Google links the room', back.ok && /is linked/.test(await back.text()));
  check('Drive: the page says Linked to the account', await a.until(`return /Linked to fake@example.test/.test($('.drive-state')?.textContent ?? '')`, 10000), await a.evaluate(`return $('.sheet')?.textContent.slice(0, 200)`));
  await a.key('Escape');
  await a.until(`return !$('dialog.sheet')`);
  await a.evaluate(`const dt = new DataTransfer(); dt.items.add(new File([new Uint8Array(5000)], 'keep me.bin', { type: 'application/octet-stream' }));
    const f = $('.composer input[type=file]'); f.files = dt.files; f.dispatchEvent(new Event('change', { bubbles: true }))`);
  check('Drive: a linked room shows Keep on your own file', await a.until(`return !!$$('.file-card').find((c) => c.textContent.includes('keep me.bin'))?.querySelector('.file-keep')`, 15000));
  google.refuse = true;
  await a.evaluate(`$$('.file-card').find((c) => c.textContent.includes('keep me.bin')).querySelector('.file-keep').click()`);
  check('Drive: Google refusing the file says so with Try again, and Keep stays', await a.until(`const c = $$('.file-card').find((c) => c.textContent.includes('keep me.bin')); return /refused the file.*Try again/.test(c.querySelector('.file-status').textContent) && !!c.querySelector('.file-keep')`, 15000));
  google.refuse = false;
  await a.evaluate(`$$('.file-card').find((c) => c.textContent.includes('keep me.bin')).querySelector('.file-keep').click()`);
  check(
    'Drive: Keep sends the file to the room\'s Drive: the status says so, the card says In the Drive, Keep goes',
    (await a.until(`const c = $$('.file-card').find((c) => c.textContent.includes('keep me.bin')); return c.querySelector('.file-status').textContent === "Kept in the room's Drive" && !c.querySelector('.file-keep') && c.querySelector('.chip-note')?.textContent === 'In the Drive'`, 20000)) && google.kept.join() === '5000',
    google.kept.join()
  );
  await roomSettings();
  await clickText(a, '.sheet button.danger', 'Unlink');
  await clickText(a, '.question button', 'Unlink');
  check('Drive: Unlink asks first, then the room is unlinked for everyone', await a.until(`return $$('.sheet button.primary').some((x) => x.textContent.trim() === 'Link Google Drive')`, 10000));
  await a.key('Escape');
  await a.until(`return !$('dialog.sheet')`);

  // the rich message box: formatting from pf-core's compose and format, mentions, emoji, paste as text
  const typeIn = (p, value, from = value.length, to = from) =>
    p.evaluate(`const i = $('.composer textarea'); i.focus(); i.value = ${JSON.stringify(value)}; i.dispatchEvent(new Event('input', { bubbles: true })); i.setSelectionRange(${from}, ${to}); i.dispatchEvent(new Event('click', { bubbles: true }))`);
  await b.evaluate(`$('.composer [aria-label="Formatting"]').click()`);
  await typeIn(b, 'hello', 0, 5);
  await b.evaluate(`$('.aa [aria-label="Bold"]').click()`);
  check(
    'rich box: Aa opens the formatting bar; Bold wraps the selection in pf-core\'s marks and shows pressed',
    (await b.until(`return $('.composer textarea').value === '**hello**'`)) && (await b.until(`return $('.aa [aria-label="Bold"]').getAttribute('aria-pressed') === 'true' && $('.aa [aria-label="Italic"]').getAttribute('aria-pressed') === 'false'`))
  );
  await typeIn(b, 'a😀 hi', 4, 6); // an emoji is two UTF-16 units: pf-core's byte offsets must be mapped back
  await b.evaluate(`$('.aa [aria-label="Italic"]').click()`);
  check('rich box: marks land right after an emoji (UTF-16 offsets mapped to pf-core\'s bytes)', await b.until(`const i = $('.composer textarea'); return i.value === 'a😀 *hi*' && i.selectionStart === 5 && i.selectionEnd === 7`));
  await typeIn(b, '- one');
  await b.evaluate(`$('.composer textarea').dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }))`);
  check('rich box: Enter in a list item starts the next item (not a send)', await b.until(`return $('.composer textarea').value === '- one\\n- '`));
  await typeIn(b, '**bold** *it* `code` [site](https://example.com/a) <b id=x>t</b>\n- a\n- b\n> quoted\n||secret||');
  check(
    'live preview: bold, italic, code and a link are drawn under the box as elements (inert, no markup parsed) while the draft stays as typed',
    await b.until(`const l = $('.composer .live'); return l && l.inert && l.querySelector('strong')?.textContent === 'bold' && l.querySelector('em')?.textContent === 'it' && l.querySelector('code')?.textContent === 'code' && l.querySelector('a')?.href === 'https://example.com/a' && !l.querySelector('#x') && l.textContent.includes('<b id=x>t</b>') && $('.composer textarea').value.startsWith('**bold**')`)
  );
  await typeIn(b, 'plain words only');
  check('live preview: plain text shows none', await b.until(`return !$('.composer .live')`));
  await typeIn(b, 'caret **mid** point', 8);
  check(
    'live preview: typing keeps the caret and an IME composition where they are (the preview never touches the box)',
    await b.evaluate(`const i = $('.composer textarea'); i.focus(); i.setSelectionRange(8, 8); i.dispatchEvent(new CompositionEvent('compositionstart')); i.dispatchEvent(new Event('input', { bubbles: true })); await new Promise((r) => setTimeout(r, 100)); const ok = !!$('.composer .live strong') && i.selectionStart === 8 && document.activeElement === i; i.dispatchEvent(new CompositionEvent('compositionend')); return ok`)
  );
  await typeIn(b, '**bold** *it* `code` [site](https://example.com/a) <b id=x>t</b>\n- a\n- b\n> quoted\n||secret||');
  await b.evaluate(`$('.composer button[type=submit]').click()`);
  check(
    'rich message: bold, italic, code, a safe link, a list, a quote and a spoiler are drawn as elements; HTML in text stays text',
    await b.until(`const m = $$('.msg').find((x) => x.querySelector('strong')?.textContent === 'bold'); if (!m) return false; const a = m.querySelector('a');
      return m.querySelector('em')?.textContent === 'it' && m.querySelector('code')?.textContent === 'code' && a?.href === 'https://example.com/a' && a.rel.includes('noopener') && a.target === '_blank'
        && m.querySelectorAll('ul li').length === 2 && !!m.querySelector('blockquote') && m.textContent.includes('<b id=x>t</b>') && !m.querySelector('#x') && !!m.querySelector('.spoiler')`)
  );
  check(
    'rich message: a spoiler stays hidden until tapped',
    await b.evaluate(`const s = $('.msg .spoiler'); const hidden = getComputedStyle(s).color === 'rgba(0, 0, 0, 0)'; s.click(); return hidden && s.classList.contains('open')`)
  );
  await typeIn(b, 'hi @');
  check('mentions: @ lists everyone and the room\'s people; a pick writes @name', (await b.until(`return $$('#suggest li').length >= 2`)) && (await b.evaluate(`$$('#suggest button').find((x) => /everyone/.test(x.textContent)).click(); return true`)) && (await b.until(`return $('.composer textarea').value === 'hi @everyone '`)));
  await b.evaluate(`const i = $('.composer textarea'); i.value = ''; i.dispatchEvent(new Event('input', { bubbles: true })); $('.composer [aria-label="Emoji"]').click()`);
  await b.until(`return $$('.sheet .emoji-group').length > 3`); // the first group draws first, the rest a frame later
  check('emoji picker: one list with group headings, a search and ×; a pick inserts the emoji', (await b.evaluate(`return $$('.sheet .emoji-group').length > 3 && !!$('[aria-label="Close emoji"]')`)) && (await b.evaluate(`$('.emoji-grid button').click(); return true`)) && (await b.until(`return !$('.sheet') && $('.composer textarea').value.length > 0 && !/^[\\x00-\\x7f]/.test($('.composer textarea').value)`)));
  await b.evaluate(`const i = $('.composer textarea'); i.value = ''; i.dispatchEvent(new Event('input', { bubbles: true })); const dt = new DataTransfer(); dt.setData('text/html', '<p>one <b>two</b></p><script>evil()</script><p>three</p>');
    i.focus(); i.dispatchEvent(new ClipboardEvent('paste', { clipboardData: dt, bubbles: true, cancelable: true }))`);
  check('paste: HTML alone becomes its text (no markup, no script text, paragraphs kept)', await b.until(`return $('.composer textarea').value === 'one two\\nthree'`));
  await b.evaluate(`const i = $('.composer textarea'); i.value = ''; i.dispatchEvent(new Event('input', { bubbles: true }))`);

  // chat effects (#1617): today's looks and sounds, on a live message only. a (the phone, an admin) watches what b says.
  // Sounds are counted (__oscn: oscillators made), never heard.
  const tell = (p, text) => p.evaluate(`const i = $('.composer textarea'); i.value = ${JSON.stringify(text)}; i.dispatchEvent(new Event('input', { bubbles: true })); $('.composer button[type=submit]').click()`);
  const heard = (p) => p.evaluate(`return __oscn`);
  const arrived = (p, text) => p.until(`return $$('.msg').some((m) => m.textContent.includes(${JSON.stringify(text)}))`);
  const later = (p) => p.evaluate(`const now = Date.now; Date.now = () => now() + 11000`); // past every effect's 10 s
  let osc = await heard(a);
  await tell(b, 'it will snow');
  check(
    'effects: a built-in word has its own look (snow settles, 70 flakes), over the page, decorative, never taking a tap',
    await a.until(`const l = $('.mw-settle'); return !!l && l.querySelectorAll('i').length === 70 && l.getAttribute('aria-hidden') === 'true' && getComputedStyle(l).pointerEvents === 'none' && getComputedStyle($('.mw-settle i')).animationName === 'mw-settle'`)
  );
  check('effects: …and its own sound (a chime, four notes)', (await heard(a)) === osc + 4, `${(await heard(a)) - osc}`);
  await tell(b, 'snow once more');
  await arrived(a, 'once more');
  check('effects: each at most every 10 s (the same word again draws nothing more)', (await a.evaluate(`return $$('.mw-settle').length`)) === 1);
  await tell(b, 'a storm');
  check(
    'effects: layered looks (storm: a dark wash, 110 drops, a flash, the page shakes)',
    await a.until(`return $('.mw-wash')?.dataset.tone === 'dark' && $$('.mw-rain i.drop').length === 110 && !!$('.mw-flash') && document.body.getAnimations().length > 0`)
  );

  // Room settings: a preview per word and per style, then a word of the room's own
  await a.tap('.tabs .tab:nth-child(1)');
  await a.tap('.top [aria-label="More"]');
  await clickText(a, '.rows button', 'Room settings');
  await click(a, '[data-section=effects]');
  await a.until(`return !!$('[aria-label="Preview rocket"]')`, 10000);
  await click(a, '[aria-label="Preview rocket"]');
  check('effects: a built-in word previews over the open sheet (only you)', await a.until(`return !!$('dialog[open] .mw-rocket i')`));
  check('effects: each custom look is a tile that plays itself', await a.evaluate(`return $$('.mw-style .mw-mini').length === 8 && $$('.mw-style .mw-mini i').length > 20`));
  await fill(a, '[aria-label="Word"]', 'zorpword');
  await fill(a, '[aria-label="One to three emoji"]', '🎸');
  await clickText(a, '[aria-label="Look"] .mw-style', 'Walk');
  await a.evaluate(`$('.rs-form button[type=submit]').click()`);
  await a.until(`return /zorpword/.test($('.rs-list').textContent)`, 10000);
  await a.key('Escape');
  await a.key('Escape');
  await a.until(`return !$('dialog[open]')`);
  await tell(b, 'a zorpword here');
  check("effects: the room's own word walks its emoji along the bottom", await a.until(`const l = $$('.mw-walk i'); return l.length === 3 && l.every((i) => i.textContent === '🎸')`));

  // the party: the banner, confetti, the fanfare, and a rainbow on the message
  osc = await heard(a);
  await tell(b, 'beth is gay');
  check(
    'party: banner, 90 bits of confetti, the fanfare, a rainbow on the message',
    (await a.until(`return $('.beth-banner')?.textContent.includes('BETH IS GAY') && $$('.beth-party i').length === 90 && !!$$('.msg.beth').find((m) => m.textContent.includes('beth is gay'))`)) && (await heard(a)) === osc + 8,
    `${(await heard(a)) - osc}`
  );
  await tell(a, '/ee add purple <b>monkey');
  await sleep(500);
  await later(a);
  await tell(b, 'PURPLE <b>monkey!');
  check(
    "party: the room's own phrase is the banner, as text (never markup), and its message gets the rainbow",
    await a.until(`return $('.beth-banner')?.textContent.includes('PURPLE B MONKEY') && !$('.beth-banner b') && $$('.msg.beth').length === 2`)
  );
  await tell(a, '/ee remove purple <b>monkey');
  // the event names the message: one with an older time than another saying the same still gets the rainbow (#1617)
  await a.evaluate(`const send = WebSocket.prototype.send; WebSocket.prototype.send = function (d) { window.__room = this; WebSocket.prototype.send = send; return send.call(this, d); }`);
  await tell(a, 'hello room');
  await a.until(`return !!window.__room`);
  await a.evaluate(`__room.dispatchEvent(new MessageEvent('message', { data: JSON.stringify({ t: 'chat', msg: { id: 999999, channel: 'general', from: 999, name: 'Zed', text: 'beth is gay, said the older clock', ts: 1 } }) }))`);
  check('party: the rainbow is on the message the room event names, whatever its time', await a.until(`return $$('.msg.beth').some((m) => m.textContent.includes('older clock'))`));
  check(
    "party: the rainbow paints in a song's chat too (not the message list)",
    await a.evaluate(`const s = document.createElement('section'); s.className = 'song-chat'; s.innerHTML = '<ul class="found"><li class="msg beth">x</li></ul>'; document.body.append(s); const on = getComputedStyle(s.querySelector('li')).backgroundImage.startsWith('linear-gradient'); s.remove(); return on`)
  );

  osc = await heard(a);
  await tell(b, 'chocolate milk');
  check('chocolate milk: the glass with its straw, and its sounds', (await a.until(`return !!$('.choco .choco-milk') && !!$('.choco .choco-straw') && getComputedStyle($('.choco')).animationName === 'choco-rise'`)) && (await heard(a)) > osc + 8, `${(await heard(a)) - osc}`);
  check('chocolate milk: then it splatters (28 splats, some drip)', await a.until(`return $$('.choco-splat i').length === 28 && $$('.choco-splat i.drip').length === 7`, 4000));

  // Deafen and Do Not Disturb. As today: no Mute or Deafen by your name outside a call, and a Deafen outlasts the call
  const mine = () => b.evaluate(`return $$('.me-row [aria-label="Mute"], .me-row [aria-label="Deafen"], .me-row [aria-label="Undeafen"]').length`);
  check('deafen: outside a call there is none by your name, nor Mute', (await mine()) === 0, `${await mine()}`);
  await b.evaluate(`$('.sidebar .voice-chan').click()`);
  await b.until(`return !!$('.voice-card.picked .join-voice') || !!$('.voice-bar')`);
  await b.evaluate(`$('.voice-card.picked .join-voice')?.click()`);
  await b.until(`return !!$('.voice-bar [aria-label="Deafen"]')`, 15000);
  await click(b, '.voice-bar [aria-label="Deafen"]');
  await b.until(`return !!$('.voice-bar [aria-label="Undeafen"]')`);
  await sleep(1000); // its own blips
  osc = await heard(b);
  await tell(a, 'pizza night');
  check('effects: deafened: the look, no sound', (await b.until(`return $$('.mw-rain i').some((i) => i.textContent === '🍕')`)) && (await heard(b)) === osc, `${(await heard(b)) - osc}`);
  const leaveVoice = async () => {
    await click(b, '.voice-bar [aria-label="Leave voice"]');
    await b.until(`return !$('.voice-bar')`, 10000);
    await b.evaluate(`$$('.sidebar .chan').find((c) => !c.matches('.voice-chan')).click()`);
    await b.until(`return !!$('.composer textarea')`);
    await sleep(1000);
  };
  await leaveVoice();
  await later(b);
  osc = await heard(b);
  await tell(a, 'so very, beth is gay');
  const looked = await b.until(`return !!$('.beth-party')`);
  await sleep(500);
  check('deafen: after leaving the call you are still deafened: the party without its fanfare', looked && (await heard(b)) === osc, `${(await heard(b)) - osc}`);
  // back in to undeafen
  await b.evaluate(`$('.sidebar .voice-chan').click()`);
  await b.until(`return !!$('.voice-card.picked .join-voice') || !!$('.voice-bar')`);
  await b.evaluate(`$('.voice-card.picked .join-voice')?.click()`);
  await b.until(`return !!$('.voice-bar [aria-label="Undeafen"]')`, 15000);
  await click(b, '.voice-bar [aria-label="Undeafen"]');
  await b.until(`return !!$('.voice-bar [aria-label="Deafen"]')`);
  await leaveVoice();
  await b.evaluate(`localStorage.presence = 'dnd'`);
  osc = await heard(b);
  await tell(a, 'taco night');
  check('effects: Do Not Disturb: the look, no sound', (await b.until(`return $$('.mw-rain i').some((i) => i.textContent === '🌮')`)) && (await heard(b)) === osc, `${(await heard(b)) - osc}`);
  await b.until(`return !$('.beth-party')`); // the one before stays 3 s
  await later(b);
  await tell(a, 'so, beth is gay');
  check('party: its fanfare plays under Do Not Disturb (only Deafen stops it)', (await b.until(`return !!$('.beth-party')`)) && (await heard(b)) === osc + 8, `${(await heard(b)) - osc}`);
  await b.evaluate(`delete localStorage.presence`);

  await a.send('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-reduced-motion', value: 'reduce' }] });
  await later(a);
  await tell(b, 'disco time');
  check(
    'reduced motion: still bits, no moving lights',
    await a.until(`return !!$('.mw-ball.still i') && !$('.mw-lights') && getComputedStyle($('.mw-ball.still i')).animationName === 'mw-still' && getComputedStyle($('.mw-wash')).animationName === 'none'`)
  );
  await tell(b, 'beth is so gay');
  check('reduced motion: a still banner and no confetti', await a.until(`return !!$('.beth-banner') && !$('.beth-party i') && getComputedStyle($('.beth-banner')).animationName === 'none'`));
  await a.send('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-reduced-motion', value: 'no-preference' }] });

  // baby talk, turned on and off by the admin
  osc = await heard(a);
  await tell(a, '/babytalk on');
  check(
    'baby talk on: the banner with rattles, 45 raining bits, its cue',
    (await a.until(`return $('.baby-banner')?.textContent.includes('BABY TAWK ACTIVATED') && $$('.baby-rattle').length === 2 && $$('.baby-party i').length === 45`)) && (await heard(a)) > osc,
    `${(await heard(a)) - osc}`
  );
  check(
    "baby talk on: everyone's picture ripples into their baby, and the header says so",
    await b.until(`const avs = $$('.members .avatar'); return document.body.classList.contains('babytalk') && avs.length > 1 && avs.every((v) => !v.classList.contains('baby-flip') && getComputedStyle(v).backgroundImage.startsWith('url("data:image/svg+xml')) && !!$('.baby-chip')`)
  );
  await tell(a, '/babytalk off');
  check(
    'baby talk off: the pacifier pops off and the pictures come back',
    await b.until(`return !!$('.baby-paci') && !document.body.classList.contains('babytalk') && !$('.baby-chip') && $$('.members .avatar').every((v) => !v.classList.contains('baby-flip') && getComputedStyle(v).backgroundImage === 'none')`)
  );

  // the release status page (status.html + status.js, today's renderer/status.ts): served by the Worker's assets
  const st = await page(false);
  await st.go(`${SITE}/status.html`);
  check(
    'release page: /status.html loads its script and styles; Live now says this is a dev build; the sections are there',
    await st.until(`return $('h1')?.textContent === 'Ping Floyd releases' && $('#live .pill')?.textContent === 'Dev build' && ['live', 'runs', 'next', 'open'].every((i) => !!$('#' + i)) && getComputedStyle($('.set-section')).borderRadius !== '0px'`, 15000)
  );
  check('release page: its CSP lets only GitHub\'s API and raw text out', await st.evaluate(`return /connect-src 'self' https:\\/\\/api.github.com https:\\/\\/raw.githubusercontent.com/.test($('meta[http-equiv]').content) && !/unsafe-inline/.test($('meta[http-equiv]').content)`));

  // a room's menu in the rail and a voice channel's in the drawer: a long press, a bottom sheet
  // the song's voice was left: back in the Lounge for the menus below
  await a.evaluate(`$$('.tabs .tab')[1].click()`);
  await a.until(`return !!$('.voice-card .join-voice')`);
  await a.evaluate(`$('.voice-card .join-voice').click()`);
  await a.until(`return !!$('.voice-bar .leave')`, 15000);
  await a.evaluate(`$$('.tabs .tab')[0].click()`);
  await a.tap('.menu-btn');
  await a.until(`return !!$('.drawer.open')`);
  // a DM waiting for A counts on the Direct messages button (#625), not on the room
  const dmUnread = `return $('.drawer .room-icon.dms .badge')?.textContent === '1'`;
  // from a third person on a device of their own (`b` shares A's storage, so to the inbox it is A's other tab)
  const cat = await page(false, { ...chromes[0], ctx: (await chromes[0].browser('Target.createBrowserContext')).result.browserContextId });
  await cat.go(SITE);
  await join(cat, room, 'cat');
  await cat.until(`return $$('.members .person').some((p) => p.textContent.includes('ann'))`, 15000);
  await cat.evaluate(`$$('.members .person').find((p) => p.textContent.includes('ann')).click()`);
  await cat.until(`return !!$('.person-card')`);
  await clickText(cat, '.person-card button', 'Message');
  await cat.until(`return !!$('.inbox .composer textarea')`);
  await cat.evaluate(`const i = $('.composer textarea'); i.value = 'a DM to mark read'; i.dispatchEvent(new Event('input', { bubbles: true })); $('.composer button[type=submit]').click()`);
  await sleep(400); // the drawer slides in (0.2 s)
  check('a DM to A counts on the Direct messages button and in the tab title', await a.until(dmUnread, 10000) && /^\(\d+\) /.test(await a.evaluate(`return document.title`)));
  await hold('.room-icon.here');
  check('phone: every row of a long-press menu is 44 px or more', await a.until(`return !!$('.sheet .rows button') && ${rowsTall}`));
  check('phone: a long press on a room opens its menu (Mark as read, Copy invite link, Leave, Forget)', await a.until(`return $$('.sheet .rows button').map((b) => b.textContent).join() === 'Mark as read,Copy invite link,Leave room,Forget room'`));
  await a.evaluate(`$$('.sheet .rows button').at(-1).click()`);
  check('Forget room asks first', await a.until(`return /^Forget web/.test($('.sheet .confirm')?.textContent ?? '')`));
  await clickText(a, '.question button', 'Cancel');
  await a.until(`return !$('.sheet')`);
  await hold('.room-icon.here');
  await a.until(`return !!$('.sheet .rows button')`);
  await clickText(a, '.sheet .rows button', 'Mark as read');
  await a.until(`return !$('.sheet')`);
  await click(a, '.room-icon.dms');
  await a.evaluate(`$('.toast button')?.click()`); // a staying error notice has its own strip above everything
  await clickText(a, '.inbox .chan', 'cat');
  check('phone: opening the conversation is a full screen with Back, and reads it', await a.until(`const r = $('.inbox').getBoundingClientRect(); return r.top === 0 && r.height === innerHeight && $('.inbox .title').textContent === '@cat' && !$('.drawer .room-icon.dms .badge')`, 10000), await a.evaluate(`const r = $('.inbox')?.getBoundingClientRect(); return JSON.stringify([r?.top, r?.height, innerHeight, $('.inbox .title')?.textContent, $('.toast')?.textContent, $('.drawer .room-icon.dms .badge')?.textContent])`));
  await click(a, '.inbox [aria-label="Back"]');
  check('phone: Back goes to the conversations, and Back again to the channel', (await a.until(`return $('.inbox .title')?.textContent === 'Direct messages' && !!$('.inbox .chan')`)) && (await click(a, '.inbox [aria-label="Back"]'), await a.until(`return !$('.inbox') && /^# /.test($('.top .title').textContent)`)));
  await a.tap('.menu-btn');
  await a.until(`return !!$('.drawer.open')`);
  await hold('.room-icon.here');
  await a.touch('touchStart', 200, 20); // above the sheet
  await a.touch('touchEnd', 200, 20);
  check('phone: a tap outside a menu only closes it (the drawer stays)', await a.until(`return !$('.sheet') && !!$('.drawer.open')`));
  await hold('.voice-chan');
  check('phone: a long press on a voice channel opens its menu (Leave voice, Copy link, Rename channel for admins)', await a.until(`return $('.sheet .rows button')?.textContent === 'Leave voice' && /Copy link/.test($('.sheet .rows').textContent)`));
  const chan = (await a.evaluate(`return $('.voice-chan').textContent.trim()`)).toLowerCase(); // shown as "Lounge", linked as it is
  await a.evaluate(`window.__clip = null; navigator.clipboard.writeText = async (t) => void (__clip = t)`);
  await clickText(a, '.sheet .rows button', 'Copy link');
  check('Copy link: the Clipboard API gets pf:voice:<channel> and a toast says so', await a.until(`return __clip === ${JSON.stringify(`pf:voice:${chan}`)} && $('.toast')?.textContent === 'Link copied.'`), await a.evaluate(`return __clip + ' | ' + $('.toast')?.textContent`));
  await a.evaluate(`document.execCommand = () => { window.__fb = document.querySelector('textarea[readonly]')?.value; return true; }; navigator.clipboard.writeText = async () => { throw new Error('no'); }`);
  await a.key('Escape');
  await a.until(`return !$('.sheet')`);
  await hold('.voice-chan');
  await a.until(`return !!$('.sheet')`);
  await clickText(a, '.sheet .rows button', 'Copy link');
  check('Copy link: without the Clipboard API a hidden field and execCommand copy it', await a.until(`return __fb === ${JSON.stringify(`pf:voice:${chan}`)}`), await a.evaluate(`return String(window.__fb)`));
  await a.key('Escape');
  await a.until(`return !$('.sheet')`);
  check("Escape closes a drawer menu's sheet, not the drawer", await a.evaluate(`return !!$('.drawer.open')`));
  await a.key('Escape');
  await a.until(`return !$('.drawer.open')`);
  await a.evaluate(`$$('.tabs .tab')[3].click()`);
  await a.until(`return !!$('.person')`);
  await holdOn(`$$('.person').find((x) => !x.querySelector('.you-tag'))`);
  check('phone: a long press on a person opens their menu (Profile, Message), 44 px rows', await a.evaluate(`${SETTLED}const t = $$('.sheet .rows button').map((x) => x.textContent); return t[0] === 'Profile' && t[1] === 'Message' && ${rowsTall}`), await a.evaluate(`return $('.sheet')?.textContent ?? ''`));
  await a.key('Escape');
  await a.until(`return !$('.sheet')`);
  // the card's ⋯ (today's): Mention closes the menu and the card at once, which once went back two history entries, off the app
  const here = await a.evaluate(`window.__stay = 1; return $$('.people .person').find((p) => !p.querySelector('.you-tag'))?.querySelector('.who').textContent`);
  await a.evaluate(`$$('.people .person').find((p) => !p.querySelector('.you-tag')).click()`);
  await a.until(`return !!$('.person-card .more')`);
  await a.evaluate(`$('.person-card .more').click()`);
  check("phone: a card's ⋯ has Mention and Copy name", await a.until(`const t = $$('.sheet .rows button').map((x) => x.textContent); return t.includes('Mention') && t.includes('Copy name')`));
  await clickText(a, '.sheet .rows button', 'Mention');
  check('Mention: @name in the message box, both sheets gone, still on the page', (await a.until(`return !$('.sheet') && $('.composer textarea')?.value === '@${here} '`)) && (await sleep(500), await a.evaluate(`return window.__stay === 1`)), await a.evaluate(`return [location.href, $('.composer textarea')?.value]`));
  await a.evaluate(`const i = $('.composer textarea'); i.value = ''; i.dispatchEvent(new Event('input', { bubbles: true })); i.blur()`);
  await a.evaluate(`$$('.tabs .tab')[0].click()`);
  await a.tap('.menu-btn');
  await a.until(`return !!$('.drawer.open')`);
  await a.key('Escape');
  await a.until(`return !$('.drawer.open')`);

  // finger-sized controls
  const small = await a.evaluate(`${SETTLED}return $$('button').filter((b) => { const r = b.getBoundingClientRect(); return r.width && !b.matches('.tools-toggle:not(:focus-visible)') && getComputedStyle(b).visibility !== 'hidden' && !b.closest('[inert]') && (r.width < 44 || r.height < 44); }).map((b) => b.className + ' ' + b.textContent.trim().slice(0, 10))`);
  check('phone targets (#633): every tap target 44 px or more', small.length === 0, small.join('; '));
  const tiny = await a.evaluate(`return [...new Set($$('body *').filter((e) => e.childNodes.length && [...e.childNodes].some((n) => n.nodeType === 3 && n.textContent.trim()) && parseFloat(getComputedStyle(e).fontSize) < 12).map((e) => e.tagName + '.' + e.className + ' ' + e.textContent.trim().slice(0, 16) + ' ' + getComputedStyle(e).fontSize))]`);
  check('the smallest text is 12 px', tiny.length === 0, tiny.join('; '));

  // safe areas and sizes (CDP stands in for the notch and the home bar): on every screen each control that shows is
  // inside them; SHOTS keeps a picture of each
  const screen = async (width, height, [top, right, bottom, left]) => {
    await a.send('Emulation.setDeviceMetricsOverride', { width, height, deviceScaleFactor: 2, mobile: true });
    await a.send('Emulation.setSafeAreaInsetsOverride', { insets: { top, right, bottom, left } });
    await sleep(400);
  };
  // controls that show and are under a bar or a notch
  const under = ([top, right, bottom, left]) => a.evaluate(`return $$('button, textarea, input, h1, h2').filter((e) => { const r = e.getBoundingClientRect(); if (!r.width || !r.height) return false; const x = r.x + r.width / 2, y = r.y + r.height / 2; const at = document.elementFromPoint(x, y); if (!at || !(e === at || e.contains(at))) return false; return x < ${left} || x > innerWidth - ${right} || y < ${top} || y > innerHeight - ${bottom}; }).map((e) => (e.getAttribute('aria-label') || e.textContent || e.className).trim().slice(0, 24))`);
  const look = async (name, ins) => {
    const bad = await under(ins);
    check(`${name}: every control clears the notch and the home bar`, bad.length === 0, bad.join('; '));
    await a.shot(`look-${name}`);
  };
  const press = (sel, text = '') => a.evaluate(`const e = $$(${JSON.stringify(sel)}).find((x) => x.textContent.includes(${JSON.stringify(text)})); e?.click(); return !!e`);
  for (const [size, w, h, ins] of [['phone', 390, 844, [47, 0, 34, 0]], ['side', 844, 390, [0, 47, 21, 47]]]) {
    await screen(w, h, ins);
    for (const [i, tab] of ['chat', 'voice', 'jams', 'people'].entries()) {
      await press(`.tabs .tab:nth-child(${i + 1})`);
      await sleep(300);
      await look(`${size}-${tab}`, ins);
    }
    await press('.tabs .tab:nth-child(1)');
    await sleep(300);
    const box = await a.evaluate(`const t = $('.composer textarea').getBoundingClientRect(); return [t.width, t.height, $('.composer textarea').scrollHeight - $('.composer textarea').clientHeight]`);
    check(`${size}: the message box is wide, one line, no scrollbar`, box[0] >= 170 && box[1] <= 48 && box[2] <= 0, JSON.stringify(box));
    if (size === 'side') {
      const n = await a.evaluate(`document.body.classList.add('typing-open'); const t = document.createElement('p'); t.className = 'toast'; t.textContent = 'A notice'; $('.toasts').append(t); const got = [t.getBoundingClientRect().height, $('.top .title').getBoundingClientRect().height]; t.remove(); document.body.classList.remove('typing-open'); return got`);
      check('a phone on its side has no column of ⋯ under the messages (a long press opens them)', await a.evaluate(`return $$('.tools-toggle').length > 0 && $$('.tools-toggle').every((b) => b.getBoundingClientRect().height <= 1)`));
      check('a notice still shows while you type on a phone on its side; the rest of the top bar goes', n[0] > 0 && n[1] === 0, JSON.stringify(n));
    }
    for (const [name, open] of [['drawer', '.menu-btn'], ['more', '.top [aria-label="More"]'], ['search', '.top [aria-label="Search"]']]) {
      await press(open);
      await sleep(400);
      await look(`${size}-${name}`, ins);
      await a.key('Escape');
      await sleep(400);
    }
    await press('.tabs .tab:nth-child(2)');
    await press('button.tile-body');
    await sleep(400);
    await look(`${size}-ears`, ins);
    await press('.sheet .profile');
    await sleep(400);
    await look(`${size}-card`, ins);
    await a.key('Escape');
    await sleep(400);
    await press('.tabs .tab:nth-child(1)');
  }
  for (const [size, w, h] of [['tablet', 834, 1112], ['tablet-side', 1112, 834]]) {
    const ins = [24, 0, 20, 0];
    await screen(w, h, ins);
    await press('.sidebar .chan');
    await sleep(400);
    await look(`${size}-chat`, ins);
    // the side columns leave a tablet little width: the box keeps a usable one (audit 7)
    const wide = await a.evaluate(`const t = $('.composer textarea').getBoundingClientRect(); return [t.width, t.height, $('.composer').clientWidth]`);
    check(`${size}: the message box is wide, one line`, wide[0] >= 180 && wide[1] <= 48, JSON.stringify(wide));
    const side = await a.evaluate(`return [$('.voice-bar.side')?.getBoundingClientRect().height ?? 0, $$('.wave').filter((w) => w.scrollWidth > w.clientWidth + 1).length]`);
    check(`${size}: the sidebar's voice panel stays compact and no waveform spills out`, side[0] > 0 && side[0] <= 200 && side[1] === 0, JSON.stringify(side));
    await press('.top [aria-label="More"]');
    await sleep(400);
    await look(`${size}-more`, ins);
    await a.key('Escape');
    await sleep(400);
    await press('.sidebar .voice-chan');
    await sleep(600);
    await look(`${size}-call`, ins);
    check(`${size}: only the call looks picked in the sidebar, and your row ends where the call bar does`, await a.until(`const p = $$('.sidebar .chan.here'); const r = $('.me-row')?.getBoundingClientRect(), v = $('.voice-bar:not(.side)')?.getBoundingClientRect(); return !!r && !!v && p.length === 1 && p[0].matches('.voice-chan') && Math.abs(r.bottom - v.bottom) <= 1 && Math.abs(r.top - v.top) <= 1`, 8000), await a.evaluate(`return JSON.stringify([$$('.sidebar .chan.here').map((x) => x.textContent), $('.me-row')?.getBoundingClientRect(), $('.voice-bar:not(.side)')?.getBoundingClientRect(), !!$('.call')])`));
    check(`${size}: every button is 44 px or more`, (await a.evaluate(`${SETTLED}return $$('button').filter((b) => { const r = b.getBoundingClientRect(); return r.width && !b.closest('[inert]') && (r.width < 44 || r.height < 44); }).map((b) => b.className + ' ' + b.textContent.trim().slice(0, 10)).join('; ')`)) === '', await a.evaluate(`return $$('button').filter((b) => { const r = b.getBoundingClientRect(); return r.width && (r.width < 44 || r.height < 44); }).map((b) => b.className + ' ' + b.textContent.trim().slice(0, 10)).join('; ')`));
    await press('.sidebar .chan');
    await sleep(400);
  }
  check('16 px or more in every text field (Safari zooms into less)', await a.evaluate(`return $$('textarea, input:not([type=range]):not([type=file]), select').every((e) => parseFloat(getComputedStyle(e).fontSize) >= 16)`));
  await screen(390, 844, [0, 0, 0, 0]);
  await press('.tabs .tab:nth-child(1)');
  await sleep(300);

  // the keyboard: the tabs and voice bar hide
  await a.evaluate(`$('.composer textarea').focus()`);
  check('phone: typing hides the tabs and the voice bar', await a.until(`return document.body.classList.contains('typing-open') && getComputedStyle($('.tabs')).display === 'none' && getComputedStyle($('.voice-bar')).display === 'none'`));
  check(
    'phone: typing keeps the top bar on top and the message box at the bottom of what shows (headless has no keyboard: on an iPhone it is a hands-on check)',
    await a.until(`const c = $('.composer').getBoundingClientRect(); return scrollY === 0 && $('.top').getBoundingClientRect().top === 0 && visualViewport.height - c.bottom >= 0 && visualViewport.height - c.bottom < 10`)
  );
  await a.evaluate(`document.activeElement.blur()`);

  // a channel with history opens at its newest message (a third phone joins after 30 more)
  await b.evaluate(`const i = $('.composer textarea'), f = $('.composer');
    for (let n = 1; n <= 6; n++) { i.value = 'line ' + n + ' ' + 'long words '.repeat(30); i.dispatchEvent(new Event('input', { bubbles: true })); f.requestSubmit(); await new Promise((r) => setTimeout(r, 700)); }`);
  await b.until(`return $$('.msg .text').some((t) => t.textContent.startsWith('line 6 '))`, 15000);
  const c = await page(true);
  await c.go(SITE);
  await join(c, room, 'cy');
  check('a channel with history opens at its newest message', await c.until(`const l = $('.messages'); return l && l.scrollHeight > l.clientHeight && l.scrollHeight - l.scrollTop - l.clientHeight < 4 && $$('.msg .text').some((t) => t.textContent.startsWith('line 6 '))`, 15000), await c.evaluate(`const l = $('.messages'); return l ? [l.scrollHeight, l.clientHeight, l.scrollTop, $$('.msg').length].join() : 'no list'`));

  // Rename (Settings): the third phone; friends see it. The room limits renames, so this is the only one
  await c.tap('.top [aria-label="More"]');
  await c.until(`return !!$('.sheet')`);
  await row(c, 'Settings');
  await c.until(`return !!$('[aria-label="Your name"]')`);
  check('Rename stays off until the name changes', await c.evaluate(`return $$('.sheet form button').find((x) => x.textContent === 'Rename').disabled`));
  await c.evaluate(`const i = $('[aria-label="Your name"]'); i.value = 'cy2'; i.dispatchEvent(new Event('input', { bubbles: true }))`);
  await c.evaluate(`$$('.sheet form button').find((x) => x.textContent === 'Rename').click()`);
  check('Rename: friends see the new name', await b.until(`return $$('.members .person').some((p) => p.textContent.includes('cy2'))`));
  await c.key('Escape');

  // other rooms stay live (#1125): C leaves for a second room; B's message in the first lights its pill, an @mention counts
  const room2 = `${room}b`;
  await c.evaluate(`$('.room-icon.add').click()`);
  await c.until(`return !!$('.join-card input')`);
  await join(c, room2, 'cy');
  const pill = (sel) => `const r = $$('.room-icon').find((x) => (x.getAttribute('aria-label') ?? '').startsWith(${JSON.stringify(room)}) && !x.classList.contains('here')); return !!r && ${sel}`;
  check('other rooms: C is in the second room, the first stays on the rail with no pill yet', (await c.until(`return !!$('.tabs') && $$('.room-icon.here').length === 1`, 15000)) && (await c.evaluate(pill(`!r.querySelector('.room-unread')`))));
  await c.evaluate(`document.hasFocus = () => false; dispatchEvent(new Event('blur'))`); // away: alerts are in-app toasts (no permission)
  await sleep(4500);
  check("other rooms: the room's history is no toast", await c.evaluate(`return !$('.toast-card')`), await c.evaluate(`return $('.toasts')?.textContent`));
  await say('lite ping');
  check('other rooms: a message in the first room lights its unread pill on the rail (the room stays live)', await c.until(pill(`!!r.querySelector('.room-unread') && /unread/.test(r.getAttribute('aria-label'))`), 20000));
  // that room's own level is All (set in its Notifications above; this room's is the default, Only @mentions)
  check("other rooms: a plain message is a toast at that room's own level (All), naming the room, who and where", await c.until(`return $$('.toast-card').some((t) => t.textContent.startsWith(${JSON.stringify(`${room}: bob in #general`)}) && /lite ping/.test(t.textContent))`, 10000), await c.evaluate(`return $('.toasts')?.textContent`));
  await sleep(3100); // one toast per channel per 3 s (a burst is one)
  await say('@cy hello');
  check('other rooms: an @mention shows its count', await c.until(pill(`r.querySelector('.room-mentions')?.textContent === '1'`), 20000), await c.evaluate(pill(`r.textContent`)));
  check('other rooms: an @mention is a toast too', await c.until(`return $$('.toast-card').some((t) => t.textContent.startsWith(${JSON.stringify(`${room}: `)}) && /@cy hello/.test(t.textContent))`, 10000), await c.evaluate(`return $('.toasts').textContent`));
  // that room muted (its own mute: mute:<its url>): a mention is no toast and the pill goes
  await c.evaluate(`$$('.toast-card').forEach((t) => t.click()); localStorage['mute:' + location.origin.replace(/^http/, 'ws') + '/room/' + ${JSON.stringify(room)}] = '0'`);
  await c.until(`return !$('.toast-card')`, 10000);
  await say('@cy muted');
  check("other rooms: muting that room silences its toasts and hides its pill", (await c.until(pill(`!r.querySelector('.room-unread') && !r.querySelector('.room-mentions')`), 20000)) && (await sleep(1500), await c.evaluate(`return !$('.toast-card')`)), await c.evaluate(`return $('.toasts')?.textContent + ' | ' + Object.keys(localStorage).filter((k) => k.startsWith('mute:'))`));
  await c.evaluate(`Object.keys(localStorage).filter((k) => k.startsWith('mute:')).forEach((k) => localStorage.removeItem(k)); document.hasFocus = () => true; dispatchEvent(new Event('focus'))`);
  await say('@cy unmuted');
  await c.until(pill(`!!r.querySelector('.room-unread')`), 20000);
  await c.evaluate(`$$('.room-icon').find((x) => !x.classList.contains('here') && (x.getAttribute('aria-label') ?? '').startsWith(${JSON.stringify(room)})).dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true }))`);
  await c.evaluate(`$$('.sheet .rows button').find((x) => x.textContent === 'Mark as read').click()`);
  check("other rooms: Mark as read in the room's menu clears its pill without opening it", await c.until(pill(`!r.querySelector('.room-unread') && !r.querySelector('.room-mentions')`), 15000), await c.evaluate(pill(`r.textContent`)));
  await say('after read');
  await c.until(pill(`!!r.querySelector('.room-unread')`), 20000);
  await c.evaluate(`$$('.room-icon').find((x) => !x.classList.contains('here') && (x.getAttribute('aria-label') ?? '').startsWith(${JSON.stringify(room)})).click()`);
  check('other rooms: opening it joins it (the pill is gone, the second room is now the live one)', await c.until(`return $('.room-icon.here')?.getAttribute('aria-label') === ${JSON.stringify(room)} && !$('.room-unread')`, 20000), await c.evaluate(`return $$('.room-icon').map((x) => x.getAttribute('aria-label') + (x.classList.contains('here') ? '*' : '') + '|' + x.textContent).join(' ; ') + ' || ' + ($('.toast')?.textContent ?? '') + ' || ' + ($('.pill')?.textContent ?? '')`));
  await c.key('Escape');

  await takesDone;
  await aside; // before anything below rewrites the built page or restarts the room server
  // staying on the deployed version: A is in a call (the green button), B isn't (reloads and rejoins)
  fs.writeFileSync(path.join(DIST, 'index.html'), fs.readFileSync(path.join(DIST, 'index.html'), 'utf8').replace('content="one"', 'content="two"'));
  await a.evaluate(`document.dispatchEvent(new Event('visibilitychange'))`);
  check('web app: a new deploy during a call shows "New version. Tap to reload"', await a.until(`return $('.web-update')?.textContent === 'New version. Tap to reload'`));
  await b.send('Page.bringToFront'); // a hidden tab checks only once it is seen again
  // wrangler dev can keep a rewritten asset's old ETag: the reload would get the cached page (Network.clearBrowserCache never answers on a Mac)
  await b.send('Network.enable');
  await b.send('Network.setCacheDisabled', { cacheDisabled: true });
  await b.evaluate(`document.dispatchEvent(new Event('visibilitychange'))`);
  check('web app: a new deploy out of a call reloads and rejoins', await b.until(`return $('meta[name=build]').content === 'two' && !!$('.top')`, 20000), await b.evaluate(`return JSON.stringify({ seen: document.visibilityState, build: $('meta[name=build]')?.content, button: $('.web-update')?.textContent, voice: !!$('.voice-bar'), top: !!$('.top'), join: $('.join-status')?.textContent, live: (await (await fetch('/', { cache: 'no-store' })).text()).match(/name="build" content="([^"]+)"/)?.[1] })`));
  check("What's new: the update shows a quiet pill by the room's name (a first visit showed none); it opens the release notes and goes once seen", (await b.until(`return !!$('.whats-new .chip')`, 15000)) && (await a.evaluate(`return !$('.whats-new')`)));
  await b.evaluate(`$('.whats-new .chip').click()`);
  check("What's new: the notes are the newest release as a list", await b.until(`return $$('dialog.sheet .notes li').length > 0 && /^\\d+\\.\\d+\\.\\d+/.test($('.whats-new-rel h3').textContent) && !$('.whats-new')`, 10000), await b.evaluate(`return $('.sheet')?.textContent.slice(0, 120) ?? ''`));
  await b.key('Escape');

  // reconnect: the room server restarts mid-session; an open mixer stays open
  await a.tap('.voice-bar .mixer-btn');
  await a.until(`return !!$('dialog.sheet[aria-label=Mixer]')`);
  stop(wr);
  check('a dropped room server shows Reconnecting…', await a.until(`return !!$('.pill')`, 20000));
  await b.until(`return !!$('.pill')`, 20000);
  await b.evaluate(`$$('.sidebar .chan').find((c) => c.matches('.voice-chan')).click()`);
  await b.until(`return !!$('.voice-card.picked .join-voice')`);
  await b.evaluate(`$('.voice-card.picked .join-voice').click()`);
  wr = wrangler();
  await up(SITE);
  check('…and the page rejoins by itself, still in voice', await a.until(`return !$('.pill') && !!$('.voice-bar')`, 70000));
  check('Join while reconnecting: you are in voice once the room is back', await b.until(`return !$('.pill') && !!$('.voice-bar .leave')`, 70000), await b.evaluate(`return JSON.stringify([!!$('.pill'), !!$('.voice-bar'), $('.toast')?.textContent])`));
  await b.evaluate(`$('.voice-bar .leave')?.click()`);
  await sleep(4000);
  check('…and the mixer is still open (a reconnect is not a leave)', await a.evaluate(`return !!$('dialog.sheet[aria-label=Mixer]') && !!$('.voice-bar')`));

  check('no page errors', errors.length === 0, errors.join(' | '));
} catch (e) {
  failed++;
  console.log(`FAIL  ${e.stack}`, errors.join(' | '));
} finally {
  // Windows: Chrome's launcher hands over to another process, so only Chrome itself can take its tree down
  await Promise.race([Promise.all(chromes.map((c) => c.browser('Browser.close'))), sleep(5000)]);
  cleanup();
  await sleep(1000);
  fs.rmSync(tmp, { recursive: true, force: true });
}
console.log(failed ? `${failed} failed` : 'all passed');
process.exit(failed ? 1 : 0);
