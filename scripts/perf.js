// Measures how lean the app is: startup time, memory, CPU and renderer main-thread time, for one muted copy (A) at rest,
// in a room, in a voice call with a second copy, and with the mixer open (its meters). Compare runs before and after a change.
// Usage: npm run perf     RUNS=<n> startups to time (default 5), SECS=<n> per phase (default 15), JSON=<file> saves the numbers.
const fs = require('fs');
const os = require('os');
const path = require('path');
const { execFileSync } = require('child_process');
const WebSocket = require('ws');
const { startHost } = require('../desktop/host');
const { launch, stop, page, sleep, STATE } = require('./e2e');

const P = (port) => port + (Number(process.env.PF_PORT_OFFSET) || 0);
const RUNS = Number(process.env.RUNS) || 5, SECS = Number(process.env.SECS) || 15;

// A raw CDP connection (page or browser target) for the methods page() doesn't wrap
async function cdp(url) {
  const ws = new WebSocket(url);
  await new Promise((r, j) => { ws.once('open', r); ws.once('error', j); });
  let n = 0;
  const pending = new Map();
  ws.on('message', (raw) => { const m = JSON.parse(raw); pending.get(m.id)?.(m); });
  const send = (method, params = {}) => new Promise((r) => { const id = ++n; pending.set(id, (m) => r(m.result)); ws.send(JSON.stringify({ id, method, params })); });
  send.close = () => ws.close();
  return send;
}
const target = async (port) => {
  const [t] = (await (await fetch(`http://127.0.0.1:${port}/json`)).json()).filter((x) => x.type === 'page');
  const { webSocketDebuggerUrl: browser } = await (await fetch(`http://127.0.0.1:${port}/json/version`)).json();
  return { page: await cdp(t.webSocketDebuggerUrl), browser: await cdp(browser) };
};

// Resident memory (MB) of the copy's whole process tree (browser, renderer, GPU, utility, pf-host)
function memoryMB(rootPid) {
  let rows;
  if (process.platform === 'win32') {
    const out = execFileSync('powershell.exe', ['-NoProfile', '-Command',
      'Get-CimInstance Win32_Process | Select-Object ProcessId,ParentProcessId,WorkingSetSize | ConvertTo-Json -Compress'], { windowsHide: true, maxBuffer: 1 << 26 });
    rows = JSON.parse(out).map((p) => ({ pid: p.ProcessId, ppid: p.ParentProcessId, kb: p.WorkingSetSize / 1024 }));
  } else {
    rows = execFileSync('ps', ['-A', '-o', 'pid=,ppid=,rss=']).toString().trim().split('\n').map((l) => { const [pid, ppid, kb] = l.trim().split(/\s+/).map(Number); return { pid, ppid, kb }; });
  }
  const tree = new Set([rootPid]);
  for (let grew = true; grew;) { grew = false; for (const r of rows) if (!tree.has(r.pid) && tree.has(r.ppid)) { tree.add(r.pid); grew = true; } }
  return rows.filter((r) => tree.has(r.pid)).reduce((a, r) => a + r.kb, 0) / 1024;
}

// CPU (% of one core, all of the copy's processes) and the renderer's main-thread time over SECS
async function phase(name, t, pid) {
  const cpu = async () => (await t.browser('SystemInfo.getProcessInfo')).processInfo.reduce((a, p) => a + p.cpuTime, 0);
  const metrics = async () => Object.fromEntries((await t.page('Performance.getMetrics')).metrics.map((m) => [m.name, m.value]));
  const c0 = await cpu(), m0 = await metrics(), w0 = Date.now();
  await sleep(SECS * 1000);
  const c1 = await cpu(), m1 = await metrics(), secs = (Date.now() - w0) / 1000;
  const per = (k) => +(((m1[k] - m0[k]) / secs) * 1000).toFixed(1); // ms of main thread per second
  const r = { phase: name, cpuPct: +(((c1 - c0) / secs) * 100).toFixed(1), memMB: Math.round(memoryMB(pid)), heapMB: +(m1.JSHeapUsedSize / 1048576).toFixed(1),
    taskMsPerSec: per('TaskDuration'), scriptMsPerSec: per('ScriptDuration'), layoutMsPerSec: per('LayoutDuration'), styleMsPerSec: per('RecalcStyleDuration'), nodes: m1.Nodes };
  console.log(JSON.stringify(r));
  return r;
}

(async () => {
  const results = { platform: `${process.platform} ${os.release()}`, startup: [], phases: [] };
  // Startup: launch to the connect screen drawn (wall clock), and the page's own load time
  for (let i = 0; i < RUNS; i++) {
    const t0 = Date.now(), proc = launch(P(9431));
    try {
      const X = await page(P(9431), 200);
      while (!(await X(`return document.readyState === 'complete' && !!$('connect-form')`))) await sleep(20);
      const nav = await X(`const n = performance.getEntriesByType('navigation')[0]; return { dcl: n.domContentLoadedEventEnd, load: n.loadEventEnd }`);
      results.startup.push({ wallMs: Date.now() - t0, dclMs: Math.round(nav.dcl), loadMs: Math.round(nav.load) });
      console.log(JSON.stringify(results.startup.at(-1)));
    } finally { await stop(proc); }
  }
  const med = (k) => results.startup.map((s) => s[k]).sort((a, b) => a - b)[results.startup.length >> 1];
  results.startupMedian = { wallMs: med('wallMs'), dclMs: med('dclMs'), loadMs: med('loadMs') };
  console.log('startup median', JSON.stringify(results.startupMedian));

  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'pingfloyd-perf-'));
  const port = P(7791);
  const host = startHost({ host: '127.0.0.1', port, password: 'pw', dataFile: path.join(dir, 'chat.json') });
  await host.ready;
  const procs = [launch(P(9432)), launch(P(9433))];
  try {
    const A = await page(P(9432)), B = await page(P(9433));
    const t = await target(P(9432));
    await t.page('Performance.enable');
    await sleep(3000); // let startup work finish
    results.phases.push(await phase('connect screen', t, procs[0].pid));
    for (const [X, name] of [[A, 'alice'], [B, 'bob']]) {
      await X(`$('name').value = '${name}'; $('password').value = 'pw'; $('address').value = 'ws://127.0.0.1:${port}'; $('connect-form').requestSubmit();`);
      const ok = await X(`for (let i = 0; i < 50 && !$('voice-channel'); i++) await new Promise((r) => setTimeout(r, 100)); return !!$('voice-channel') || $('connect-error').textContent`);
      if (ok !== true) throw new Error(`${name} could not join: ${ok}`);
    }
    // some chat history to render, as a real room has
    await A(`for (let i = 0; i < 200; i++) { send({ t: 'chat', channel: state.channel, text: 'message ' + i + ' https://example.com/x' }); await new Promise((r) => setTimeout(r, 5)); }`).catch(() => {});
    await sleep(2000);
    results.phases.push(await phase('in room', t, procs[0].pid));
    A(`$('voice-channel').click()`); B(`$('voice-channel').click()`);
    const t0 = Date.now();
    while ((await A(STATE)) !== 'connected' && Date.now() - t0 < 15000) await sleep(100);
    if ((await A(STATE)) !== 'connected') throw new Error('voice did not connect');
    results.voiceConnectMs = Date.now() - t0;
    await sleep(3000);
    results.phases.push(await phase('voice call', t, procs[0].pid));
    await A(`$('mixer-btn').click(); for (let i = 0; i < 50 && !rtc.mic; i++) await new Promise((r) => setTimeout(r, 100));`);
    await sleep(2000);
    results.phases.push(await phase('voice + mixer open', t, procs[0].pid));
    t.page.close(); t.browser.close();
  } catch (e) {
    console.log('FAIL', e.message);
    process.exitCode = 1;
  } finally {
    await Promise.all(procs.map(stop));
    await host.close();
    fs.rmSync(dir, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 });
  }
  if (process.env.JSON) fs.writeFileSync(process.env.JSON, JSON.stringify(results, null, 2));
  process.exit(process.exitCode ?? 0);
})();
