// Today's app and Next in the same local room, side by side (#1622): the same people and messages, one picture each and a
// sheet. Today's page runs in headless Chrome (its computer layout), Next as a muted copy with its own data folder.
//   node tools/side-by-side/side.mjs [case.mjs] [--out dir] [--theme dark] [--zoom 100] [--size 1280x800] [--port 9900]
// Next: a `--features pf-desktop/smoke` build in $CARGO_TARGET_DIR/debug (or ./target/debug). Today's page: `npm run build`.
// APP=<exe> for another build; CHROME=<exe> for another Chrome. Runs on a Mac and on Windows.
// Dependencies: node_modules here or in the main checkout (NODE_MODULES=<dir with node_modules and server/node_modules>).
// A case: export default { room?(bots, sleep), today?: async (page, sleep) => {}, next?: [smoke steps], shots?: ['a', 'b'] }.
// page.run(js) evaluates in today's page, page.shot(name) saves today-<name>.png; Next's steps use {"do":"shot","path":"SHOT/<name>.png"}.
// `saved: [{address, password, t}]`: rooms both apps already have (the rail). bots.join(name, msgs, room) joins another room.
// A case may give the server more vars: `vars: ['KLIPY_API_KEY:test', 'KLIPY_API:http://127.0.0.1:…/v2']` (a fake it starts itself).
// Every today-<name>.png has a today-<name>.json: where each text, icon and picture is, for measure.py.
// Motion: page.frames(name, [0, 80], act) and, after the step that starts it, {"do":"frames","path":"SHOT/<name>","at":[0,80]}.
// before: { today(page, sleep), next: [steps] } looks at the join screen first, before anyone types in it.
import { spawn, execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { createRequire } from 'node:module';
import { pathToFileURL } from 'node:url';

const ROOT = path.resolve(import.meta.dirname, '../..');
const win = process.platform === 'win32';
const argv = process.argv.slice(2);
const opt = (name, or) => (argv.includes(`--${name}`) ? argv.splice(argv.indexOf(`--${name}`), 2)[1] : or);
const [theme, zoom, size, port] = [opt('theme', 'dark'), Number(opt('zoom', 100)), opt('size', '1280x800'), Number(opt('port', 9900))];
const out = path.resolve(opt('out', fs.mkdtempSync(path.join(os.tmpdir(), 'pf-side-'))));
const [w, h] = size.split('x').map(Number);
const scene = argv[0] ? (await import(pathToFileURL(path.resolve(argv[0])))).default : {};
const deps = process.env.NODE_MODULES ?? ROOT;
const { client } = createRequire(path.join(deps, 'server/x.js'))('./test-client.js');
// a CI runner draws in software; a case with `frames` steps takes many pictures
const slow = win || scene.next?.some((s) => s.do === 'frames') ? 4 : 1;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let stage = 'the room server';
setTimeout(() => (console.error(`gave up after ${80 * slow} s, at: ${stage}`), process.exit(1)), 80000 * slow).unref();
fs.mkdirSync(out, { recursive: true });
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'pf-side-run-'));
const kids = [];
const run = (cmd, args, o = {}) => (kids.push(spawn(cmd, args, { detached: !win, stdio: 'ignore', ...o })), kids.at(-1));
process.on('exit', () => {
  for (const k of kids)
    try {
      if (win) execFileSync('taskkill', ['/T', '/F', '/PID', `${k.pid}`], { stdio: 'ignore' });
      else process.kill(-k.pid); // each its own group: wrangler's workerd, Chrome's helpers
    } catch {}
  try {
    fs.rmSync(tmp, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 }); // the killed ones may still be writing
  } catch {}
});
for (const s of ['SIGINT', 'SIGTERM']) process.on(s, () => process.exit(130));

// the room server with today's page on it
const site = `http://127.0.0.1:${port}`;
run(process.execPath, [path.join(deps, 'server/node_modules/wrangler/bin/wrangler.js'), 'dev', '--local', '--ip', '127.0.0.1', '--port', `${port}`, '--inspector-port', `${port + 1}`,
  '--persist-to', path.join(tmp, 'state'), '--assets', process.env.TODAY ?? path.join(deps, 'out/renderer'), '--var', 'JOIN_LIMIT:60', ...(scene.vars ?? []).flatMap((v) => ['--var', v])], { cwd: path.join(deps, 'server') }); // where its packages are
const up = async (url) => {
  for (let i = 0; i < 200; i++, await sleep(200)) if (await fetch(url, { signal: AbortSignal.timeout(2000) }).then((r) => r.ok, () => false)) return;
  throw new Error(`${url} did not start`);
};
await up(site);

// three friends: a picture, a colour and font, a status; Robin was first, so is the admin
const room = 'demo';
const join = async (name, more = [], at = room, ip) => { // ip: its own per-address limits
  const c = client(at, { port, ip });
  await c.join(name, 'pw-side');
  c.welcome = await c.next('welcome', 8000);
  if (!c.welcome) throw new Error(`${name} could not join`);
  for (const m of more) await c.send(m);
  return c;
};
const robin = await join('Robin', [{ t: 'profile', profile: { color: 'green', about: 'Bass and bad jokes' } }]);
const sam = await join('Sam Rivers', [{ t: 'profile', profile: { color: 'purple', font: 'hand' } }, { t: 'status', status: 'Restringing', emoji: '🎸', presence: 'dnd' }]);
const jo = await join('Jo', [{ t: 'status', presence: 'idle' }]);
const bots = { robin, sam, jo, join };
// waits for the room's own copy, so messages land in the order said
const say = async (c, text, more = {}) => {
  await c.send({ t: 'chat', channel: 'general', text, ...more });
  for (let m; (m = await c.next('chat', 4000)); ) if (more.poll ? m.msg.poll : m.msg.text === text) return m.msg; // a poll is stored as its own text
  throw new Error(`the room never took: ${text}`);
};
if (scene.room) await scene.room(bots, sleep, say);
else {
  await say(robin, 'Rehearsal moved to **8 pm**, bring the _new_ strings');
  await say(robin, 'and the `capo`'); // grouped under the first
  const link = await say(sam, 'On it! See https://example.com/setlist :guitar:');
  await say(jo, 'I can bring the small amp too, it fits in the car and is a lot easier to carry up those stairs than the big one was last time', {
    reply: { id: link.id, name: 'Sam Rivers', text: link.text }
  });
  await say(jo, 'Which song first?', { poll: { question: 'Which song first?', options: ['Harbour lights', 'Slow fade'] } });
  await sam.send({ t: 'react', channel: 'general', id: link.id, emoji: '👍' });
}
await sleep(400);

// today's page: the computer layout
stage = "today's page";
const chromePort = port + 2;
run(process.env.CHROME ?? (win ? 'C:/Program Files/Google/Chrome/Application/chrome.exe' : '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'), ['--headless=new', `--remote-debugging-port=${chromePort}`, `--user-data-dir=${tmp}/chrome`, '--mute-audio', '--no-first-run',
  '--no-default-browser-check', '--use-fake-ui-for-media-stream', '--use-fake-device-for-media-stream', '--blink-settings=primaryPointerType=4,availablePointerTypes=4,primaryHoverType=2,availableHoverTypes=2', 'about:blank']);
await up(`http://127.0.0.1:${chromePort}/json/version`);
const target = (await (await fetch(`http://127.0.0.1:${chromePort}/json`)).json()).find((t) => t.type === 'page');
const ws = new WebSocket(target.webSocketDebuggerUrl);
await new Promise((r) => (ws.onopen = r));
let n = 0;
const cdp = (method, params = {}) => new Promise((r, j) => {
  const k = ++n;
  const on = (e) => {
    const m = JSON.parse(e.data);
    if (m.id !== k) return;
    ws.removeEventListener('message', on);
    m.error ? j(new Error(`${method}: ${m.error.message}`)) : r(m.result);
  };
  ws.addEventListener('message', on);
  ws.send(JSON.stringify({ id: k, method, params }));
});
// Next draws at the screen's own density: 1 on a Windows runner, 2 on a Mac
const density = Number(process.env.SCALE ?? (win ? 1 : 2));
const scale = (density * zoom) / 100;
// what shows, and where: each line of text, icon, picture and emoji
const ITEMS = `const out = [], seen = (e, r) => { const x = r.x + r.width / 2, y = r.y + r.height / 2;
    if (r.width < 2 || r.height < 2 || x < 0 || y < 0 || x > innerWidth || y > innerHeight || !e.checkVisibility({ opacityProperty: true, visibilityProperty: true })) return false;
    const top = document.elementFromPoint(x, y); return !top || top.contains(e) || e.contains(top) || top.parentElement?.contains(e); };
  const path = (e) => { const p = []; for (; e && e !== document.body && p.length < 3; e = e.parentElement) p.unshift(e.id ? '#' + e.id : e.localName + [...e.classList].slice(0, 2).map((c) => '.' + c).join('')); return p.join(' '); };
  const add = (kind, e, r, text) => { if (!seen(e, r)) return; const c = getComputedStyle(e);
    out.push({ kind, text, at: path(e), x: r.x, y: r.y, w: r.width, h: r.height, size: c.fontSize, weight: c.fontWeight, spacing: c.letterSpacing, color: c.color, family: c.fontFamily.slice(0, 40) }); };
  const walk = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
  for (let n; (n = walk.nextNode()); ) { if (!n.data.trim() || /^(SCRIPT|STYLE|TEMPLATE)$/.test(n.parentElement.tagName)) continue;
    const g = document.createRange(); g.selectNodeContents(n); for (const r of g.getClientRects()) add('text', n.parentElement, r, n.data.trim().slice(0, 40)); }
  for (const e of $$('svg, img, .avatar, video')) add(e.localName === 'svg' ? 'icon' : 'picture', e, e.getBoundingClientRect(), e.getAttribute('alt') ?? '');
  return out;`;
const page = {
  cdp,
  async run(js) {
    const r = await cdp('Runtime.evaluate', { expression: `(async () => { const $ = (s) => document.querySelector(s), $$ = (s) => [...document.querySelectorAll(s)]; ${js} })()`, awaitPromise: true, returnByValue: true, userGesture: true });
    if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description ?? r.exceptionDetails.text);
    return r.result.value;
  },
  async until(js, ms = 8000) {
    for (const t = Date.now(); Date.now() - t < ms; await sleep(100)) if (await page.run(js).catch(() => 0)) return;
    throw new Error(`today's page never had: ${js}`);
  },
  // the pointer over what `selector` names, so :hover rules apply
  async hover(selector) {
    const at = await page.run(`const r = $(${JSON.stringify(selector)}).getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 };`);
    await cdp('Input.dispatchMouseEvent', { type: 'mouseMoved', ...at });
    await sleep(400);
  },
  async shot(name) {
    fs.writeFileSync(path.join(out, `today-${name}.png`), Buffer.from((await cdp('Page.captureScreenshot', { format: 'png' })).data, 'base64'));
    fs.writeFileSync(path.join(out, `today-${name}.json`), JSON.stringify({ scale, items: await page.run(ITEMS) }));
  },
  // Next's `frames` step: `act` starts the motion with every animation held, then one picture per ms (today-<name>-<ms>.png).
  // What script timers drive isn't held.
  async frames(name, at, act) {
    await cdp('Animation.enable');
    await cdp('Animation.setPlaybackRate', { playbackRate: 0 });
    if (act) await act();
    await sleep(100);
    for (const t of at) {
      await page.run(`for (const a of document.getAnimations().filter((a) => a.timeline === document.timeline)) { a.pause(); a.currentTime = ${t}; }`);
      await page.shot(`${name}-${t}`);
    }
    await cdp('Animation.setPlaybackRate', { playbackRate: 1 });
    await page.run(`for (const a of document.getAnimations()) a.play()`);
  },
  // a real pointer: hover states and presses (CSS px)
  move: (x, y) => cdp('Input.dispatchMouseEvent', { type: 'mouseMoved', x, y }),
  async click(x, y, button = 'left') {
    for (const type of ['mouseMoved', 'mousePressed', 'mouseReleased']) await cdp('Input.dispatchMouseEvent', { type, x, y, button, clickCount: 1 });
  }
};
// Robin's picture: a head and shoulders, a JPEG as the app sends (the room drops anything else), drawn by Chrome
await robin.send({ t: 'avatar', pic: await page.run(`const c = Object.assign(document.createElement('canvas'), { width: 128, height: 128 }), g = c.getContext('2d');
  g.fillStyle = '#7c3aed'; g.fillRect(0, 0, 128, 128); g.fillStyle = '#fde68a';
  g.beginPath(); g.arc(64, 52, 26, 0, 7); g.fill(); g.beginPath(); g.ellipse(64, 122, 44, 36, 0, 0, 7); g.fill();
  return c.toDataURL('image/jpeg');`) });
// zoom is the page zoom: fewer CSS px at a higher density
await cdp('Emulation.setDeviceMetricsOverride', { width: Math.round((w * 100) / zoom), height: Math.round((h * 100) / zoom), deviceScaleFactor: scale, mobile: false });
await cdp('Page.navigate', { url: site });
await page.until(`return document.readyState === 'complete' && !!$('#connect-form')`);
await page.run(`localStorage.signinHinted = '1'; localStorage.name = 'Alex'; ${theme === 'dark' ? '' : `localStorage.theme = '${theme}';`} ${scene.saved ? `localStorage.rooms = ${JSON.stringify(JSON.stringify(scene.saved))};` : ''} ${scene.font ? `localStorage.chatFont = '${scene.font}';` : ''}`);
await cdp('Page.reload');
await sleep(500);
await page.until(`return document.readyState === 'complete' && !!$('#connect-form')`);
if (scene.before?.today) await scene.before.today(page, sleep);
await page.run(`$('#name').value = 'Alex'; $('#address').value = '${room}'; $('#password').value = 'pw-side'; $('#connect-form').requestSubmit();`);
await page.until(`return $$('#messages li[data-id]').length > 0`);
await sleep(700);
if (scene.today) await scene.today(page, sleep, bots);
else await page.shot('room');
await cdp('Page.navigate', { url: 'about:blank' }); // out of the room: Next joins under the same name
await sleep(500);

// Next
stage = 'Next';
const home = path.join(tmp, 'home');
const data = path.join(home, win ? 'Ping Floyd Next' : 'Library/Application Support/Ping Floyd Next');
fs.mkdirSync(data, { recursive: true });
fs.writeFileSync(path.join(data, 'settings.json'), JSON.stringify({ theme, zoom, signin_hint_off: true }));
if (scene.saved) fs.writeFileSync(path.join(data, 'rooms.json'), JSON.stringify(scene.saved));
// a case's chat font (today's localStorage.chatFont)
if (scene.font) fs.writeFileSync(path.join(data, 'me.json'), JSON.stringify({ chat_font: scene.font }));
const steps = JSON.stringify([
  { do: 'wait', label: 'Your name', for: 15000 },
  // Next always opens at 1280x800: --size is for both
  ...(size === '1280x800' ? [] : [{ do: 'resize', to: [w, h] }]),
  ...(scene.before?.next ?? []),
  { do: 'tap', label: 'Your name' }, { do: 'type', text: 'Alex' },
  { do: 'tap', label: 'Room' }, { do: 'key', key: win ? 'ctrl-a' : 'cmd-a' }, { do: 'type', text: room },
  { do: 'tap', label: 'Room password' }, { do: 'key', key: win ? 'ctrl-a' : 'cmd-a' }, { do: 'type', text: 'pw-side' }, { do: 'key', key: 'enter' },
  { do: 'wait', label: 'Messages', for: 15000 }, { do: 'wait', label: 'Messages', at: 4500 },
  ...(scene.next ?? [{ do: 'shot', path: 'SHOT/room.png' }]), { do: 'quit' }
]).replaceAll('SHOT/', `${out.replaceAll('\\', '/')}/next-`);
fs.writeFileSync(path.join(tmp, 'steps.json'), steps);
const app = process.env.APP ?? path.join(process.env.CARGO_TARGET_DIR ?? path.join(ROOT, 'target'), 'debug/pf-desktop');
const log = fs.openSync(path.join(out, 'next.log'), 'w');
const next = run(app, ['--mute-audio', '--server', `ws://127.0.0.1:${port}`, '--smoke', path.join(tmp, 'steps.json')], { env: { ...process.env, HOME: home, APPDATA: home }, stdio: ['ignore', log, log] });
const code = await Promise.race([new Promise((r) => next.once('exit', r)), sleep(45000 * slow).then(() => 'timeout')]);
console.log(fs.readFileSync(path.join(out, 'next.log'), 'utf8').split('\n').filter((l) => l.startsWith('smoke:')).join('\n') || `Next: exit ${code}, see ${out}/next.log`);

// the sheet: each name's two pictures, today's on the left
const names = [...new Set(fs.readdirSync(out).map((f) => f.match(/^(?:today|next)-(.+)\.png$/)?.[1]).filter(Boolean))];
fs.writeFileSync(path.join(out, 'sheet.html'), `<meta charset="utf-8"><style>body{background:#888;margin:8px;font:14px sans-serif}img{width:49.5%;vertical-align:top}</style>${names.map((x) => `<h3>${x}: today, Next</h3><img src="today-${x}.png"> <img src="next-${x}.png">`).join('')}`);
console.log(`${out}: ${names.join(', ')}`);
process.exit(code === 0 ? 0 : 1);
