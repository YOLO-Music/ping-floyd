// node apps/web/test/load3g.mjs [slow|fast] [runs]: a cold load of apps/web/dist (build it first) on Chrome's "Slow 3G"
// (500 kbit/s, 400 ms) or "Fast 3G" (1.6 Mbit/s, 150 ms) throttling, served by a local `wrangler dev` (never a deploy).
// Prints the bytes on the wire (what the Worker's assets sent, compressed) and the time from navigation to an
// interactive join screen (the join card's room box is there and the core is up: pf-wasm loaded and started).
// Ports: 9487, 9488 and 9681 plus PF_PORT_OFFSET. CHROME: Chrome's path if it isn't in the usual place.
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

const ROOT = path.resolve(import.meta.dirname, '../../..');
const OFF = Number(process.env.PF_PORT_OFFSET ?? 0);
const [WR, INSP, CDP] = [9487, 9488, 9681].map((p) => p + OFF);
const CHROME = process.env.CHROME ?? { darwin: '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome', win32: 'C:/Program Files/Google/Chrome/Application/chrome.exe' }[process.platform] ?? 'google-chrome';
const NET = { slow: [500, 400], fast: [1600, 150] }; // kbit/s down, ms round trip (DevTools' presets)
const [mode = 'slow', runs = '3'] = process.argv.slice(2);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'pf-load-'));
const kids = [];
const start = (cmd, args, opts = {}) => (kids.push(spawn(cmd, args, { detached: true, stdio: 'ignore', ...opts })), kids.at(-1));
const cleanup = () => kids.forEach((p) => { try { process.kill(-p.pid, 'SIGTERM'); } catch {} });
process.on('exit', cleanup);
const up = async (url, ms = 60000) => {
  for (const t = Date.now(); Date.now() - t < ms; await sleep(300)) if (await fetch(url).then((r) => r.ok, () => false)) return true;
  return false;
};
start('npx', ['wrangler', 'dev', '--local', '--ip', '127.0.0.1', '--port', `${WR}`, '--inspector-port', `${INSP}`, '--persist-to', path.join(tmp, 'state'), '--assets', path.join(ROOT, 'apps/web/dist')], { cwd: path.join(ROOT, 'server') });
if (!(await up(`http://127.0.0.1:${WR}/`))) throw new Error('wrangler dev did not start');
start(CHROME, ['--headless=new', `--remote-debugging-port=${CDP}`, `--user-data-dir=${path.join(tmp, 'chrome')}`, '--mute-audio', '--no-first-run', 'about:blank']);
if (!(await up(`http://127.0.0.1:${CDP}/json/version`))) throw new Error('Chrome did not start');

const results = [];
for (let i = 0; i < Number(runs); i++) {
  const { webSocketDebuggerUrl } = await (await fetch(`http://127.0.0.1:${CDP}/json/version`)).json();
  const bws = new WebSocket(webSocketDebuggerUrl);
  await new Promise((r) => bws.addEventListener('open', r, { once: true }));
  const targetId = await new Promise((r) => {
    bws.addEventListener('message', (e) => JSON.parse(e.data).id === 1 && r(JSON.parse(e.data).result.targetId));
    bws.send(JSON.stringify({ id: 1, method: 'Target.createTarget', params: { url: 'about:blank', newWindow: true } })); // a fresh profile page: nothing cached
  });
  const ws = new WebSocket(`ws://127.0.0.1:${CDP}/devtools/page/${targetId}`);
  await new Promise((r) => ws.addEventListener('open', r, { once: true }));
  let n = 0;
  const waiting = new Map();
  let bytes = 0;
  const files = {};
  ws.addEventListener('message', (e) => {
    const m = JSON.parse(e.data);
    if (m.method === 'Network.responseReceived') files[m.params.requestId] = m.params.response.url.replace(/^.*\//, '');
    if (m.method === 'Network.loadingFinished') {
      bytes += m.params.encodedDataLength;
      files[m.params.requestId] = [files[m.params.requestId], m.params.encodedDataLength];
    }
    waiting.get(m.id)?.(m);
    waiting.delete(m.id);
  });
  const send = (method, params = {}) => new Promise((r) => { const k = ++n; waiting.set(k, r); ws.send(JSON.stringify({ id: k, method, params })); });
  await send('Network.enable');
  await send('Network.setCacheDisabled', { cacheDisabled: true });
  await send('Network.clearBrowserCache');
  const [kbit, rtt] = NET[mode];
  await send('Network.emulateNetworkConditions', { offline: false, latency: rtt, downloadThroughput: (kbit * 1000) / 8, uploadThroughput: (kbit * 1000) / 8 });
  await send('Runtime.enable');
  const t0 = Date.now();
  await send('Page.navigate', { url: `http://127.0.0.1:${WR}/` });
  let ms = null;
  while (Date.now() - t0 < 180000) {
    const v = (await send('Runtime.evaluate', { expression: `!!document.querySelector('.join-card input') && !!document.querySelector('.join-card button:not([disabled])')`, returnByValue: true })).result?.result?.value;
    if (v) { ms = Date.now() - t0; break; }
    await sleep(100);
  }
  results.push({ ms, kb: Math.round(bytes / 1024), files: Object.values(files).filter(Array.isArray).map(([f, b]) => `${f} ${Math.round(b / 1024)} KB`) });
  await send('Target.closeTarget', { targetId }).catch(() => {});
  ws.close();
  bws.close();
}
console.log(mode, JSON.stringify(results, null, 1));
const med = (a) => a.sort((x, y) => x - y)[Math.floor(a.length / 2)];
console.log(`${mode} 3G: ${med(results.map((r) => r.kb))} KB on the wire, join screen interactive in ${(med(results.map((r) => r.ms)) / 1000).toFixed(1)} s (median of ${runs})`);
process.exit(0);
