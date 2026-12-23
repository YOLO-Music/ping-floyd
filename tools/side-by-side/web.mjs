// Today's page and Next's web app in the same Chrome, each in a local room with the same people and messages (#1622):
// today-X.png and next-X.png per shot, their JSON (measure.py reads today's), and a printed list of what differs in where
// each text, icon and picture is and in its computed style.
//   node tools/side-by-side/web.mjs <case.mjs> [--out dir] [--theme dark] [--size 1280x800] [--port 10500] [--quiet]
// A size under 600 wide is a phone (touch, 2x). Builds: `npx vite build` and `node apps/web/build.mjs`.
// A case: export default { room?(bots, sleep, say), today?(page, sleep, bots, say), next?(page, sleep, bots, say) }.
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { createRequire } from 'node:module';
import { pathToFileURL } from 'node:url';

const ROOT = path.resolve(import.meta.dirname, '../..');
const argv = process.argv.slice(2);
const opt = (name, or) => (argv.includes(`--${name}`) ? argv.splice(argv.indexOf(`--${name}`), 2)[1] : or);
const flag = (name) => argv.includes(`--${name}`) && !!argv.splice(argv.indexOf(`--${name}`), 1);
const quiet = flag('quiet');
const [theme, size, port] = [opt('theme', 'dark'), opt('size', '1280x800'), Number(opt('port', 10500))];
const out = path.resolve(opt('out', fs.mkdtempSync(path.join(os.tmpdir(), 'pf-web-side-'))));
process.env.OUT = out; // a case may write beside the pictures
const [w, h] = size.split('x').map(Number);
const phone = w < 600;
const scene = argv[0] ? (await import(pathToFileURL(path.resolve(argv[0])))).default : {};
const deps = process.env.NODE_MODULES ?? ROOT;
const { client } = createRequire(path.join(deps, 'server/x.js'))('./test-client.js');
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let stage = 'the room servers';
setTimeout(() => (console.error(`gave up after 120 s, at: ${stage}`), process.exit(1)), 120000).unref();
fs.mkdirSync(out, { recursive: true });
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'pf-web-side-run-'));
const kids = [];
const run = (cmd, args, o = {}) => (kids.push(spawn(cmd, args, { detached: true, stdio: 'ignore', ...o })), kids.at(-1));
process.on('exit', () => {
  for (const k of kids)
    try {
      process.kill(-k.pid);
    } catch {}
  try {
    fs.rmSync(tmp, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 });
  } catch {}
});
for (const s of ['SIGINT', 'SIGTERM']) process.on(s, () => process.exit(130));
const up = async (url) => {
  for (let i = 0; i < 200; i++, await sleep(200)) if (await fetch(url, { signal: AbortSignal.timeout(2000) }).then((r) => r.ok, () => false)) return;
  throw new Error(`${url} did not start`);
};

// each app its own room server with the same friends and messages
async function server(at, assets) {
  run(process.execPath, [path.join(deps, 'server/node_modules/wrangler/bin/wrangler.js'), 'dev', '--local', '--ip', '127.0.0.1', '--port', `${at}`, '--inspector-port', `${at + 1}`,
    '--persist-to', path.join(tmp, `state-${at}`), '--assets', assets, '--var', 'JOIN_LIMIT:60', ...(scene.vars ?? []).flatMap((v) => ['--var', v])], { cwd: path.join(deps, 'server') });
  await up(`http://127.0.0.1:${at}`);
  const join = async (name, more = [], room = 'demo', ip) => {
    const c = client(room, { port: at, ip });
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
  const say = async (c, text, more = {}) => {
    await c.send({ t: 'chat', channel: 'general', text, ...more });
    for (let m; (m = await c.next('chat', 4000)); ) if (more.poll ? m.msg.poll : m.msg.text === text) return m.msg;
    throw new Error(`the room never took: ${text}`);
  };
  if (scene.room) await scene.room(bots, sleep, say);
  else {
    await say(robin, 'Rehearsal moved to **8 pm**, bring the _new_ strings');
    await say(robin, 'and the `capo`');
    const link = await say(sam, 'On it! See https://example.com/setlist :guitar:');
    await say(jo, 'I can bring the small amp too, it fits in the car and is a lot easier to carry up those stairs than the big one was last time', { reply: { id: link.id, name: 'Sam Rivers', text: link.text } });
    await say(jo, 'Which song first?', { poll: { question: 'Which song first?', options: ['Harbour lights', 'Slow fade'] } });
    await sam.send({ t: 'react', channel: 'general', id: link.id, emoji: '👍' });
  }
  return { bots, say, site: `http://127.0.0.1:${at}` };
}

stage = 'Chrome';
const chromePort = port + 4;
run(process.env.CHROME ?? '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome', ['--headless=new', `--remote-debugging-port=${chromePort}`, `--user-data-dir=${tmp}/chrome`, '--mute-audio', '--no-first-run', '--hide-scrollbars=false',
  '--no-default-browser-check', '--use-fake-ui-for-media-stream', '--use-fake-device-for-media-stream', '--disable-backgrounding-occluded-windows', '--disable-renderer-backgrounding',
  '--blink-settings=primaryPointerType=4,availablePointerTypes=4,primaryHoverType=2,availableHoverTypes=2', 'about:blank']);
await up(`http://127.0.0.1:${chromePort}/json/version`);
const socket = async (url) => {
  const ws = new WebSocket(url);
  await new Promise((r) => (ws.onopen = r));
  let n = 0;
  const waiting = new Map();
  ws.onmessage = (e) => {
    const m = JSON.parse(e.data);
    waiting.get(m.id)?.(m);
    waiting.delete(m.id);
    if (m.method === 'Runtime.exceptionThrown') console.log('page error:', m.params.exceptionDetails.exception?.description?.split('\n')[0]);
  };
  return (method, params = {}) => new Promise((r, j) => {
    waiting.set(++n, (m) => (m.error ? j(new Error(`${method}: ${m.error.message}`)) : r(m.result)));
    ws.send(JSON.stringify({ id: n, method, params }));
  });
};
const browser = await socket((await (await fetch(`http://127.0.0.1:${chromePort}/json/version`)).json()).webSocketDebuggerUrl);

// what shows: each line of text, icon and picture, its box, and the styles of it and of the boxed element around it
const ITEMS = `const out = [], seen = (e, r) => { const x = r.x + r.width / 2, y = r.y + r.height / 2;
    if (e.closest('.sr-only') || r.width < 2 || r.height < 2 || x < 0 || y < 0 || x > innerWidth || y > innerHeight || !e.checkVisibility({ opacityProperty: true, visibilityProperty: true })) return false;
    const top = document.elementFromPoint(x, y); return !top || top.contains(e) || e.contains(top) || top.parentElement?.contains(e); };
  const path = (e) => { const p = []; for (; e && e !== document.body && p.length < 3; e = e.parentElement) p.unshift(e.id ? '#' + e.id : e.localName + [...e.classList].filter((c) => !c.startsWith('svelte-')).slice(0, 2).map((c) => '.' + c).join('')); return p.join(' '); };
  const px = (...v) => v.map((x) => x.replace(/(\\.\\d\\d)\\d+/g, '$1')).join(' ');
  const look = (c) => ({ font: c.fontFamily.split(',')[0].replace(/"/g, ''), size: px(c.fontSize), weight: c.fontWeight, style: c.fontStyle, spacing: px(c.letterSpacing), line: px(c.lineHeight), color: c.color, transform: c.textTransform,
    decoration: c.textDecorationLine, shadowT: c.textShadow, numeric: c.fontVariantNumeric, adjust: c.fontSizeAdjust, opacity: c.opacity, filter: c.filter });
  const boxed = (c) => c.backgroundColor !== 'rgba(0, 0, 0, 0)' || c.backgroundImage !== 'none' || c.borderTopStyle !== 'none' || c.borderLeftStyle !== 'none' || c.boxShadow !== 'none';
  const box = (e) => { for (let i = 0; e && e !== document.body && i < 4; e = e.parentElement, i++) { const c = getComputedStyle(e); if (!boxed(c)) continue; const r = e.getBoundingClientRect();
      return { at: path(e), x: r.x, y: r.y, w: r.width, h: r.height, bg: c.backgroundColor, image: c.backgroundImage.slice(0, 80), radius: px(c.borderRadius), shadow: c.boxShadow, padding: px(c.padding), border: c.borderTopStyle === 'none' ? px('L', c.borderLeftWidth, c.borderLeftStyle, c.borderLeftColor) : px(c.borderTopWidth, c.borderTopStyle, c.borderTopColor) }; } return null; };
  const add = (kind, e, r, text) => { if (!seen(e, r)) return; const c = getComputedStyle(e);
    out.push({ kind, text, at: path(e), x: r.x, y: r.y, w: r.width, h: r.height, ...look(c), ...(kind === 'picture' ? { radius: px(c.borderRadius), fit: c.objectFit, shadow: c.boxShadow, outline: px(c.outlineStyle, c.outlineWidth, c.outlineColor) } : {}), box: box(e) }); };
  const walk = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
  for (let n; (n = walk.nextNode()); ) { if (!n.data.trim() || /^(SCRIPT|STYLE|TEMPLATE|OPTION)$/.test(n.parentElement.tagName)) continue;
    const g = document.createRange(); g.selectNodeContents(n); for (const r of g.getClientRects()) add('text', n.parentElement, r, n.data.trim().replace(/\\s+/g, ' ').slice(0, 40)); }
  for (const e of $$('input:not([type=hidden]), textarea')) if (e.type !== 'checkbox' && e.type !== 'radio' && e.type !== 'range' && (e.value || e.placeholder)) add('field', e, e.getBoundingClientRect(), (e.value || e.placeholder).slice(0, 40));
  for (const e of $$('svg, img, .avatar, video, input[type=checkbox], input[type=range]')) if (!e.parentElement.closest('svg')) add(e.localName === 'svg' ? 'icon' : e.localName === 'input' ? 'control' : 'picture', e, e.getBoundingClientRect(), e.getAttribute('alt') || e.closest('[aria-label],[title]')?.getAttribute('aria-label') || e.closest('[title]')?.title || '');
  return out;`;

async function open(app, url) {
  const ctx = (await browser('Target.createBrowserContext')).browserContextId;
  const id = (await browser('Target.createTarget', { url: 'about:blank', browserContextId: ctx, newWindow: true })).targetId;
  const cdp = await socket(`ws://127.0.0.1:${chromePort}/devtools/page/${id}`);
  await cdp('Runtime.enable');
  await cdp('Page.enable');
  const page = {
    cdp,
    app,
    async run(js) {
      const r = await cdp('Runtime.evaluate', { expression: `(async () => { const $ = (s) => document.querySelector(s), $$ = (s) => [...document.querySelectorAll(s)]; ${js} })()`, awaitPromise: true, returnByValue: true, userGesture: true });
      if (r.exceptionDetails) throw new Error(`${app}: ${r.exceptionDetails.exception?.description ?? r.exceptionDetails.text}\n${js.slice(0, 200)}`);
      return r.result.value;
    },
    async until(js, ms = 8000) {
      for (const t = Date.now(); Date.now() - t < ms; await sleep(100)) if (await page.run(js).catch(() => 0)) return;
      throw new Error(`${app} never had: ${js}`);
    },
    // the middle of the first element matching `selector` (that holds `text`)
    async at(selector, text = '') {
      return page.run(`let e; for (let i = 0; i < 40 && !(e = $$(${JSON.stringify(selector)}).find((x) => x.textContent.includes(${JSON.stringify(text)}) && x.getClientRects().length)); i++) await new Promise((r) => setTimeout(r, 100));
        if (!e) throw new Error('no ' + ${JSON.stringify(selector + ' ' + text)}); const r = e.getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]`);
    },
    move: (x, y) => cdp('Input.dispatchMouseEvent', { type: 'mouseMoved', x, y }),
    async hover(selector, text) {
      await page.move(...(await page.at(selector, text)));
      await sleep(500);
    },
    // a mouse click or, on the phone, a finger's tap
    async tap(selector, text, button = 'left') {
      const [x, y] = await page.at(selector, text);
      if (phone && button === 'left') for (const type of ['touchStart', 'touchEnd']) await cdp('Input.dispatchTouchEvent', { type, touchPoints: type === 'touchEnd' ? [] : [{ x, y }] });
      else for (const type of ['mouseMoved', 'mousePressed', 'mouseReleased']) await cdp('Input.dispatchMouseEvent', { type, x, y, button, clickCount: 1 });
      await sleep(400);
    },
    async key(k, code = { Escape: 27, Enter: 13, Tab: 9 }[k]) {
      for (const type of ['rawKeyDown', 'keyUp']) await cdp('Input.dispatchKeyEvent', { type, key: k, code: k, windowsVirtualKeyCode: code });
      await sleep(300);
    },
    // hold every animation that is running at `ms` from its start
    hold: (ms) => page.run(`for (const a of document.getAnimations()) { a.pause(); a.currentTime = ${ms}; }`),
    // what animates now: who, how long, how late, the easing and the keyframes
    anims: () => page.run(`return document.getAnimations().map((a) => { const t = a.effect.getTiming(), e = a.effect.target;
      return { on: e?.localName + [...(e?.classList ?? [])].filter((c) => !c.startsWith('svelte-')).map((c) => '.' + c).join('') + (a.effect.pseudoElement ?? ''), name: a.animationName ?? (a.transitionProperty && 'transition ' + a.transitionProperty) ?? 'script', ms: t.duration, delay: Math.round(t.delay), times: t.iterations, fill: t.fill, easing: t.easing,
        frames: a.effect.getKeyframes().map((k) => Object.entries(k).filter(([p]) => !['computedOffset', 'composite'].includes(p)).map(([p, v]) => p + ':' + v).join(';')).join(' | ') }; });`),
    async shot(name) {
      fs.writeFileSync(path.join(out, `${app}-${name}.png`), Buffer.from((await cdp('Page.captureScreenshot', { format: 'png' })).data, 'base64'));
      fs.writeFileSync(path.join(out, `${app}-${name}.json`), JSON.stringify({ scale: phone ? 2 : 1, items: await page.run(ITEMS) }));
      names.add(name);
    }
  };
  if (phone) {
    await cdp('Emulation.setUserAgentOverride', { userAgent: 'Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Mobile/15E148 Safari/604.1' });
    await cdp('Emulation.setTouchEmulationEnabled', { enabled: true, maxTouchPoints: 5 });
  }
  await cdp('Emulation.setDeviceMetricsOverride', { width: w, height: h, deviceScaleFactor: phone ? 2 : 1, mobile: phone });
  await cdp('Page.navigate', { url });
  await sleep(300);
  await page.until(`return document.readyState === 'complete' && !!$('#connect-form, .join-card')`);
  await page.run(`localStorage.signinHinted = '1'; localStorage.name = 'Alex'; ${theme === 'dark' ? '' : `localStorage.theme = '${theme}';`} ${scene.saved ? `localStorage.rooms = ${JSON.stringify(JSON.stringify(scene.saved))};` : ''} ${scene.font ? `localStorage.chatFont = '${scene.font}';` : ''}`);
  await cdp('Page.reload');
  await sleep(600);
  await page.until(`return document.readyState === 'complete' && !!$('#connect-form, .join-card')`);
  return page;
}
const names = new Set();
// Robin's picture: a head and shoulders, a JPEG as the apps send
const PIC = `const c = Object.assign(document.createElement('canvas'), { width: 128, height: 128 }), g = c.getContext('2d');
  g.fillStyle = '#7c3aed'; g.fillRect(0, 0, 128, 128); g.fillStyle = '#fde68a';
  g.beginPath(); g.arc(64, 52, 26, 0, 7); g.fill(); g.beginPath(); g.ellipse(64, 122, 44, 36, 0, 0, 7); g.fill();
  return c.toDataURL('image/jpeg');`;
const JOIN = {
  today: `$('#name').value = 'Alex'; $('#address').value = 'demo'; $('#password').value = 'pw-side'; $('#connect-form').requestSubmit();`,
  next: `for (let i = 0; i < 100 && $('.join-card button.primary')?.disabled; i++) await new Promise((r) => setTimeout(r, 100));
    for (const [s, v] of [['[placeholder="a room name"]', 'demo'], ['[autocomplete=nickname]', 'Alex'], ['[type=password]', 'pw-side']]) { const e = $('.join-card input' + s); e.value = v; e.dispatchEvent(new Event('input', { bubbles: true })); }
    $('.join-card button.primary').click()`
};
const IN = { today: `return $$('#messages li[data-id]').length > 0`, next: `return $$('.messages li.msg').length > 0` };
for (const [i, app, assets] of [[0, 'today', path.join(ROOT, 'out/renderer')], [1, 'next', path.join(ROOT, 'apps/web/dist')]]) {
  stage = app;
  const room = await server(port + i * 2, assets);
  const page = await open(app, room.site);
  await room.bots.robin.send({ t: 'avatar', pic: await page.run(PIC) });
  if (scene.before?.[app]) await scene.before[app](page, sleep);
  if (!scene.outside) {
    await page.run(JOIN[app]);
    await page.until(IN[app]);
    await sleep(700);
  }
  if (scene[app]) await scene[app](page, sleep, room.bots, room.say);
  else if (!scene.outside) await page.shot('room');
  await page.cdp('Page.navigate', { url: 'about:blank' });
}

// what differs: items are matched by kind and text (the nth of each), then place, size and style compared
const key = (items) => {
  const seen = {};
  return new Map(items.map((i) => {
    const k = `${i.kind}|${i.kind === 'picture' ? '' : i.text.replace(/\d{1,2}:\d\d( [AP]M)?/g, '0:00')}`;
    seen[k] = (seen[k] ?? 0) + 1;
    return [`${k}|${seen[k]}`, i];
  }));
};
const diff = (a, b, skip) => Object.keys(a).filter((k) => !skip.includes(k) && typeof a[k] !== 'object' && a[k] !== b[k]).map((k) => `${k}: ${a[k]} -> ${b[k]}`);
let report = '';
for (const name of names) {
  const read = (app) => JSON.parse(fs.readFileSync(path.join(out, `${app}-${name}.json`), 'utf8')).items;
  if (!fs.existsSync(path.join(out, `next-${name}.json`)) || !fs.existsSync(path.join(out, `today-${name}.json`))) continue;
  const [t, n] = [key(read('today')), key(read('next'))];
  const lines = [];
  for (const [k, a] of t) {
    const b = n.get(k);
    if (!b) {
      lines.push(`  only today  ${k} at ${a.at} (${a.x.toFixed(0)},${a.y.toFixed(0)})`);
      continue;
    }
    const geo = ['x', 'y', 'w', 'h'].filter((p) => Math.abs(a[p] - b[p]) >= 1).map((p) => `${p} ${a[p].toFixed(1)}->${b[p].toFixed(1)}`);
    const own = diff(a, b, ['x', 'y', 'w', 'h', 'at', 'kind', 'text']);
    const box = a.box && b.box ? [...diff(a.box, b.box, ['x', 'y', 'w', 'h', 'at']), ...['x', 'y', 'w', 'h'].filter((p) => Math.abs(a.box[p] - b.box[p]) >= 1).map((p) => `${p} ${a.box[p].toFixed(1)}->${b.box[p].toFixed(1)}`)] : a.box || b.box ? [`${a.box ? 'today' : 'next'} only: ${(a.box || b.box).at}`] : [];
    if (geo.length || own.length || box.length) lines.push(`  ${k} [${a.at} | ${b.at}]\n     ${[...geo, ...own, ...(box.length ? [`BOX(${a.box?.at} | ${b.box?.at}) ${box.join(', ')}`] : [])].join('; ')}`);
  }
  for (const [k, b] of n) if (!t.has(k)) lines.push(`  only next   ${k} at ${b.at} (${b.x.toFixed(0)},${b.y.toFixed(0)})`);
  report += `== ${name}: ${t.size} items, ${lines.length} differ\n${lines.join('\n')}\n`;
}
fs.writeFileSync(path.join(out, 'diff.txt'), report);
console.log(quiet ? report.split('\n').filter((l) => l.startsWith('==')).join('\n') : report);
console.log(`${out}: ${[...names].join(', ')}`);
process.exit(0);
