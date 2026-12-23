// Every chat effect in Next and in today's app, held at the same moments with randomness seeded alike: one picture each
// and a sheet (today's left, Next right). Next draws them itself (`--smoke`'s fx step); today's are renderer/effects.ts and
// style.css on a bare page in headless Chrome, at Next's window size.
//   node tools/side-by-side/fx.mjs [name…] [--out dir] [--at 0.6,1.5,3] [--zoom 100]
// Next: a `--features pf-desktop/smoke` build in $CARGO_TARGET_DIR/debug (or APP=<exe>). Runs on a Mac and on Windows.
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
const out = path.resolve(opt('out', fs.mkdtempSync(path.join(os.tmpdir(), 'pf-fx-'))));
const at = opt('at', '0.6,1.5,3').split(',').map(Number);
const zoom = Number(opt('zoom', 100));
const only = argv;
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'pf-fx-run-'));
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
fs.mkdirSync(out, { recursive: true });

const ids = 'rain storm snow pizza sun rainbow fire love party birthday money ghost space bubbles earthquake disco rocket boom taco donut cookie icecream coffee cheers cat dog bees gg'.split(' ');
const styles = 'rain float burst sweep shake flash stamp walk'.split(' ');
const cases = [
  ...ids.map((id) => ({ name: id, words: [{ id }] })),
  ...styles.map((style) => ({ name: `c-${style}`, words: [{ style, emoji: ['🎸', '🔥'], sound: '' }] })),
  { name: 'beth', party: true },
  { name: 'beth-phrase', party: 'pizza time' },
  { name: 'choco', choco: true },
  { name: 'baby-on', baby: true },
  { name: 'baby-off', baby: false }
].filter((c) => !only.length || only.includes(c.name));
const shots = cases.flatMap((c) => at.map((t) => ({ ...c, file: `${c.name}-${t}`, at: t, still: false })));
// reduced motion, once each
shots.push(...cases.map((c) => ({ ...c, file: `${c.name}-still`, at: 1, still: true })));

const kids = [];
const kill = (k) => {
  try {
    if (win) execFileSync('taskkill', ['/T', '/F', '/PID', `${k.pid}`], { stdio: 'ignore' });
    else k.kill();
  } catch {}
};
process.on('exit', () => kids.forEach(kill));

// Next
const home = path.join(tmp, 'home');
const data = path.join(home, win ? 'Ping Floyd Next' : 'Library/Application Support/Ping Floyd Next');
fs.mkdirSync(data, { recursive: true });
fs.writeFileSync(path.join(data, 'settings.json'), JSON.stringify({ zoom }));
const each = shots.map((s) => ({ at_s: s.at, still: s.still, seed: 1, words: s.words, party: s.party, choco: s.choco, baby: s.baby, path: path.join(out, `next-${s.file}.png`) }));
// then a few played live, for the time between frames as the window shows them
const live = ['pizza', 'boom', 'love', 'storm'].filter((id) => !only.length || only.includes(id));
const frames = live.map((id) => ({ do: 'fx', each: [{ words: [{ id }], frames: 4 }] }));
fs.writeFileSync(path.join(tmp, 'steps.json'), JSON.stringify([{ do: 'wait', label: 'Settings', for: 60000 }, { do: 'fx', each }, ...frames, { do: 'quit' }]));
const app = process.env.APP ?? path.join(process.env.CARGO_TARGET_DIR ?? path.join(ROOT, 'target'), 'debug/pf-desktop');
const log = fs.openSync(path.join(out, 'fx.log'), 'w');
const next = spawn(app, ['--mute-audio', '--smoke', path.join(tmp, 'steps.json')], { env: { ...process.env, HOME: home, APPDATA: home }, stdio: ['ignore', log, log] });
kids.push(next);
const code = await Promise.race([new Promise((r) => next.once('exit', r)), sleep(900000).then(() => 'timeout')]);
if (code !== 0) throw new Error(`Next: exit ${code}\n${fs.readFileSync(path.join(out, 'fx.log'), 'utf8').slice(-3000)}`);
console.log(fs.readFileSync(path.join(out, 'fx.log'), 'utf8').split('\n').filter((l) => l.startsWith('fx frames')).map((l, i) => `${live[Math.floor(i / 3)]}: ${l}`).join('\n'));
const png = fs.readFileSync(each[0].path);
const [pw, ph] = [png.readUInt32BE(16), png.readUInt32BE(20)];
const scale = Number(process.env.SCALE ?? (win ? 1 : 2));
const [w, h] = [Math.round(pw / scale), Math.round(ph / scale)];

// today's: the page's effects on a bare page
const deps = process.env.NODE_MODULES ?? ROOT;
const esbuild = createRequire(path.join(deps, 'x.js'))('esbuild');
const stubs = `export const playCue = () => {}; export const state = { deafened: false }; export const $ = (id) => document.getElementById(id);
export const el = (t, p = {}, ...k) => { const n = Object.assign(document.createElement(t), p); n.append(...k); return n; };
export const jamTaking = () => false; export const reducedMotion = matchMedia('(prefers-reduced-motion: reduce)');`;
await esbuild.build({
  stdin: { contents: `export { magicParty, bethParty, chocoParty, babyFanfare } from './renderer/effects.ts';`, resolveDir: ROOT, loader: 'ts' },
  bundle: true, format: 'iife', globalName: 'fx', outfile: path.join(tmp, 'fx.js'),
  plugins: [{ name: 'stubs', setup(b) {
    b.onResolve({ filter: /(cues|app|native-strip|chat)\.js$/ }, () => ({ path: 'stubs', namespace: 'stub' }));
    b.onLoad({ filter: /.*/, namespace: 'stub' }, () => ({ contents: stubs, loader: 'js' }));
  } }]
});
const css = ['tokens.css', 'style.css'].map((f) => `<link rel="stylesheet" href="${pathToFileURL(path.join(ROOT, 'renderer', f))}">`).join('');
const choco = fs.readFileSync(path.join(ROOT, 'renderer/index.html'), 'utf8').match(/<template id="choco-tpl">[\s\S]*?<\/template>/)[0];
fs.writeFileSync(path.join(tmp, 'harness.html'), `<!doctype html><html data-theme="dark" data-scheme="dark"><head><meta charset="utf-8">${css}
<style>body{margin:0;width:100vw;height:100vh;background:#313338;overflow:hidden}</style></head><body>${choco}
<script>
let a = 1;
Math.random = () => { a = (a + 0x6d2b79f5) >>> 0; let t = a; t = Math.imul(t ^ (t >>> 15), t | 1); t ^= t + Math.imul(t ^ (t >>> 7), t | 61); return ((t ^ (t >>> 14)) >>> 0) / 4294967296; };
const timers = []; let now = 0;
window.setTimeout = (fn, ms = 0) => timers.push({ at: now + ms, fn });
window.advance = (t) => {
  const born = new Map();
  const tag = (at) => { document.body.offsetWidth; document.getAnimations().forEach((x) => { if (!born.has(x)) { x.pause(); born.set(x, at); } }); };
  tag(0);
  for (;;) {
    timers.sort((p, q) => p.at - q.at);
    if (!timers.length || timers[0].at > t * 1000) break;
    const tm = timers.shift(); now = tm.at; tm.fn(); tag(now);
  }
  born.forEach((at, x) => (x.currentTime = t * 1000 - at));
};
</script><script src="fx.js"></script></body></html>`);

const chromePort = Number(process.env.CDP_PORT ?? 9929);
kids.push(spawn(process.env.CHROME ?? (win ? 'C:/Program Files/Google/Chrome/Application/chrome.exe' : '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'),
  ['--headless=new', '--mute-audio', `--remote-debugging-port=${chromePort}`, `--user-data-dir=${path.join(tmp, 'chrome')}`, '--no-first-run', '--allow-file-access-from-files', '--hide-scrollbars', 'about:blank'], { stdio: 'ignore' }));
let target;
for (let i = 0; i < 200 && !target; i++, await sleep(200)) target = await fetch(`http://127.0.0.1:${chromePort}/json`).then((r) => r.json()).then((l) => l.find((t) => t.type === 'page'), () => null);
const ws = new WebSocket(target.webSocketDebuggerUrl);
await new Promise((r) => (ws.onopen = r));
let n = 0;
const wait = new Map();
let loaded = () => {};
ws.onmessage = (e) => {
  const m = JSON.parse(e.data);
  if (m.id) wait.get(m.id)(m);
  else if (m.method === 'Page.loadEventFired') loaded();
};
const send = (method, params = {}) => new Promise((ok, no) => {
  wait.set(++n, (m) => (m.error ? no(new Error(`${method}: ${m.error.message}`)) : ok(m.result)));
  ws.send(JSON.stringify({ id: n, method, params }));
});
const evaluate = async (expression) => {
  const r = await send('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true });
  if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description ?? r.exceptionDetails.text);
};
await send('Page.enable');
await send('Emulation.setDeviceMetricsOverride', { width: Math.round((w * 100) / zoom), height: Math.round((h * 100) / zoom), deviceScaleFactor: (scale * zoom) / 100, mobile: false });
for (const s of shots) {
  await send('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-reduced-motion', value: s.still ? 'reduce' : 'no-preference' }] });
  const load = new Promise((r) => (loaded = r));
  await send('Page.navigate', { url: `${pathToFileURL(path.join(tmp, 'harness.html'))}` });
  await load;
  const call = s.words ? s.words.map((word) => `fx.magicParty(${JSON.stringify(word)});`).join('')
    : s.choco ? 'fx.chocoParty();'
    : s.baby !== undefined ? `fx.babyFanfare(${s.baby});`
    : `fx.bethParty(null${typeof s.party === 'string' ? `, ${JSON.stringify(s.party)}` : ''});`;
  await evaluate(`${call} advance(${s.at}); document.fonts.ready.then(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))))`);
  fs.writeFileSync(path.join(out, `today-${s.file}.png`), Buffer.from((await send('Page.captureScreenshot', { format: 'png' })).data, 'base64'));
}

// sheets of 8 rows each: today's left, Next right
for (let i = 0, page = 1; i < shots.length; i += 8, page++) {
  const rows = shots.slice(i, i + 8).map((s) => `<tr><td>${s.file}</td><td><img src="today-${s.file}.png"></td><td><img src="next-${s.file}.png"></td></tr>`).join('');
  const html = path.join(out, `sheet-${page}.html`);
  fs.writeFileSync(html, `<meta charset="utf-8"><body style="margin:0;background:#888;font:13px sans-serif"><table><tr><th></th><th>today (Chrome)</th><th>Next</th></tr>${rows}</table><style>img{width:600px;display:block}</style>`);
  const load = new Promise((r) => (loaded = r));
  await send('Emulation.setDeviceMetricsOverride', { width: 1300, height: 8 * Math.ceil((600 * h) / w + 6) + 24, deviceScaleFactor: 1, mobile: false });
  await send('Page.navigate', { url: `${pathToFileURL(html)}` });
  await load;
  fs.writeFileSync(path.join(out, `sheet-${page}.png`), Buffer.from((await send('Page.captureScreenshot', { format: 'png' })).data, 'base64'));
}
console.log(`${out}: ${shots.length} pairs, ${w}x${h} at ${scale}x`);
process.exit(0);
