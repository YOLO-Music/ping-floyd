// How many processes the app runs and how much CPU and memory each takes, per state, for two muted copies (A hosts,
// B joins: B's numbers alone are what a friend sees). Every process of each copy is found by the process tree from its
// Electron main pid (renderers, GPU, the audio/network/storage services, pf-host, helpers) and sampled once a second.
// States, each SECS (default 30) s after 5 s to settle: 1 the join screen; 2 in a room (A hosts), never in voice; 3 both in
// voice (fake devices); 4 the mixer open (its own window); 5 a jam song open (a 60 s track played 5 s); 6a hidden to the
// tray with the song open; 6 hidden in the call; 7 a Low latency strip on pf-host's null device, mixer open, 7b closed,
// 7c Low latency off again (7* skipped when pf-host isn't built); 8 in the room after leaving voice (compare with 2). Each
// state also notes each page's AudioContexts and holds and, on macOS, the power assertions held for its processes
// (pmset). CPU is % of one core (from each process's CPU time); RSS
// counts shared pages once per process, so a sum overstates what the copy really holds.
// Usage: npm run resources [-- --json]   SECS=<n> per state; GROW_MIN=<n>: instead, n minutes in voice and the memory
// slope per process plus the page's heap, DOM nodes and listeners (after a GC) at start and end.
// PF_PORT_OFFSET (default 750 here) shifts its ports: debugging 9441/9442, main's inspector 9451/9452, the host 7777.
// Standalone on purpose (e2e.js's helpers are being refactored): launch/stop/page are minimal copies of e2e.js's.
const { spawn, execFileSync } = require('child_process');
const fs = require('fs');
const os = require('os');
const path = require('path');
const { PAGE_SCOPE } = require('./e2e-lib'); // the page's modules' names (S6), as the e2e's evaluate has them

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const until = async (f, ms = 15000) => {
  for (const t = Date.now(); ; await sleep(100)) {
    const v = await f().catch(() => null);
    if (v || Date.now() - t > ms) return v;
  }
};

// ---------- pure parts (resources.test.js)

// "[[dd-]hh:]mm:ss[.cc]" (ps's time column) in seconds
function cpuSecs(t) {
  const [d, rest] = t.includes('-') ? t.split('-') : [0, t];
  return Number(d) * 86400 + rest.split(':').reduce((a, x) => a * 60 + Number(x), 0);
}

// `ps -A -o pid=,ppid=,rss=,time=,command=` → [{pid, ppid, kb, cpu (s), cmd}]
function parsePs(text) {
  return text
    .split('\n')
    .map((l) => l.trim().match(/^(\d+)\s+(\d+)\s+(\d+)\s+(\S+)\s+(.*)$/))
    .filter(Boolean)
    .map(([, pid, ppid, kb, time, cmd]) => ({ pid: +pid, ppid: +ppid, kb: +kb, cpu: cpuSecs(time), cmd }));
}

// The rows of root's process tree (root included)
function treeOf(rows, root) {
  const tree = new Set([root]);
  for (let grew = true; grew;) {
    grew = false;
    for (const r of rows)
      if (!tree.has(r.pid) && tree.has(r.ppid)) {
        tree.add(r.pid);
        grew = true;
      }
  }
  return rows.filter((r) => tree.has(r.pid));
}

const SUB = { 'network.mojom.NetworkService': 'network', 'audio.mojom.AudioService': 'audio', 'storage.mojom.StorageService': 'storage', 'video_capture.mojom.VideoCaptureService': 'video-capture' };
function kindOf(row, root) {
  if (row.pid === root) return 'main';
  if (/[\\/]pf-host(\.exe)?(\s|$)/.test(row.cmd)) return 'pf-host';
  const type = row.cmd.match(/--type=(\S+)/)?.[1];
  if (!type) return row.cmd.match(/([^\\/\s]+)(\s|$)/)?.[1] ?? 'other'; // a helper the app ran (ps, powershell…)
  if (type === 'utility') return SUB[row.cmd.match(/--utility-sub-type=(\S+)/)?.[1]] ?? 'utility';
  return { 'gpu-process': 'gpu', crashpad_handler: 'crashpad' }[type] ?? type; // renderer, zygote…
}

const mean = (xs) => (xs.length ? xs.reduce((a, b) => a + b, 0) / xs.length : 0);
const p95 = (xs) => {
  if (!xs.length) return 0;
  const s = [...xs].sort((a, b) => a - b);
  return s[Math.min(s.length - 1, Math.ceil(0.95 * s.length) - 1)];
};
// Least squares slope of ys over xs
function slope(xs, ys) {
  const mx = mean(xs),
    my = mean(ys);
  const d = xs.reduce((a, x) => a + (x - mx) ** 2, 0);
  return d ? xs.reduce((a, x, i) => a + (x - mx) * (ys[i] - my), 0) / d : 0;
}

// ticks: [{ <kind>: {n, mb, cpu} }] (one per second) → { kinds: {<kind>: {n, rss: {mean, p95}, cpu: {mean, p95}}}, total }
function summarize(ticks) {
  const kinds = [...new Set(ticks.flatMap((t) => Object.keys(t)))];
  const of = (get) => {
    const xs = ticks.map(get);
    return { mean: +mean(xs).toFixed(1), p95: +p95(xs).toFixed(1) };
  };
  const n = (get) => {
    const xs = ticks.map(get);
    const lo = Math.min(...xs),
      hi = Math.max(...xs);
    return lo === hi ? hi : `${lo}–${hi}`;
  };
  const sum = (t, k) => Object.values(t).reduce((a, x) => a + x[k], 0);
  return {
    kinds: Object.fromEntries(kinds.map((k) => [k, { n: n((t) => t[k]?.n ?? 0), rss: of((t) => t[k]?.mb ?? 0), cpu: of((t) => t[k]?.cpu ?? 0) }])),
    total: { n: n((t) => sum(t, 'n')), rss: of((t) => sum(t, 'mb')), cpu: of((t) => sum(t, 'cpu')) }
  };
}

const ORDER = ['main', 'renderer', 'gpu', 'audio', 'network', 'storage', 'video-capture', 'utility', 'pf-host'];
const byOrder = (a, b) => (ORDER.indexOf(a) + 1 || 99) - (ORDER.indexOf(b) + 1 || 99) || a.localeCompare(b);
function table(copies) {
  const rows = ['| copy | process | n | RSS MB mean | RSS MB p95 | CPU % mean | CPU % p95 |', '|---|---|--:|--:|--:|--:|--:|'];
  for (const [copy, s] of Object.entries(copies)) {
    for (const k of Object.keys(s.kinds).sort(byOrder)) {
      const x = s.kinds[k];
      rows.push(`| ${copy} | ${k} | ${x.n} | ${x.rss.mean} | ${x.rss.p95} | ${x.cpu.mean} | ${x.cpu.p95} |`);
    }
    const t = s.total;
    rows.push(`| **${copy}** | **total** | **${t.n}** | **${t.rss.mean}** | **${t.rss.p95}** | **${t.cpu.mean}** | **${t.cpu.p95}** |`);
  }
  return rows.join('\n');
}

// macOS `pmset -g assertions`: the ones owned by or created for a pid in pids (Map pid → kind), e.g. coreaudiod keeping
// the Mac awake for our audio service. → ['PreventUserIdleSystemSleep "…" (coreaudiod for audio)']
function assertionsOf(text, pids) {
  const all = [];
  for (const l of text.split('\n')) {
    const m = l.match(/^\s*pid (\d+)\((.*?)\): \[[^\]]*\]\s+\S+\s+(\S+) named: "(.*)"/);
    if (m) all.push({ owner: +m[1], by: m[2], type: m[3], name: m[4] });
    const f = l.match(/Created for PID: (\d+)/);
    if (f && all.length) all.at(-1).for = +f[1];
  }
  return all.filter((a) => pids.has(a.owner) || pids.has(a.for)).map((a) => `${a.type} "${a.name}" (${pids.has(a.owner) ? pids.get(a.owner) : `${a.by} for ${pids.get(a.for)}`})`);
}

module.exports = { cpuSecs, parsePs, treeOf, kindOf, mean, p95, slope, summarize, table, assertionsOf, snapshot, sample }; // snapshot, sample: hoisted from below, for bench.js
if (require.main !== module) return;

// ---------- sampling

// Every process: [{pid, ppid, kb, cpu (s, cumulative), cmd}]
function snapshot() {
  if (process.platform === 'win32') {
    const out = execFileSync(
      'powershell.exe',
      ['-NoProfile', '-Command', 'Get-CimInstance Win32_Process | Select-Object ProcessId,ParentProcessId,WorkingSetSize,KernelModeTime,UserModeTime,CommandLine | ConvertTo-Json -Compress'],
      { windowsHide: true, maxBuffer: 1 << 27 }
    );
    return JSON.parse(out).map((p) => ({ pid: p.ProcessId, ppid: p.ParentProcessId, kb: p.WorkingSetSize / 1024, cpu: (p.KernelModeTime + p.UserModeTime) / 1e7, cmd: p.CommandLine ?? '' }));
  }
  return parsePs(execFileSync('ps', ['-A', '-o', 'pid=,ppid=,rss=,time=,command='], { maxBuffer: 1 << 26 }).toString());
}

// One tick per second for ms: per copy, its processes by kind {n, mb, cpu %}; raw per pid too (for growth)
async function sample(roots, ms, onTick = () => {}) {
  const ticks = Object.fromEntries(Object.keys(roots).map((c) => [c, []]));
  let prev = new Map(snapshot().map((r) => [r.pid, r])),
    t0 = Date.now(),
    last = t0;
  for (let i = 1; Date.now() - t0 < ms; i++) {
    await sleep(t0 + i * 1000 - Date.now());
    const now = Date.now(),
      rows = snapshot(),
      dt = (now - last) / 1000;
    for (const [c, root] of Object.entries(roots)) {
      if (!rows.some((r) => r.pid === root)) throw new Error(`copy ${c} exited`);
      const tick = {};
      for (const r of treeOf(rows, root)) {
        const k = kindOf(r, root),
          p = prev.get(r.pid),
          cpu = p && p.cmd === r.cmd ? Math.max(0, ((r.cpu - p.cpu) / dt) * 100) : 0;
        const x = (tick[k] ??= { n: 0, mb: 0, cpu: 0 });
        x.n++;
        x.mb += r.kb / 1024;
        x.cpu += cpu;
        onTick(c, k, r, (now - t0) / 1000);
      }
      ticks[c].push(tick);
    }
    prev = new Map(rows.map((r) => [r.pid, r]));
    last = now;
  }
  return ticks;
}

// ---------- copies (minimal copies of e2e.js's launch/stop/page; the extra --inspect is main's, for the tray's hide)
const ROOT = path.join(__dirname, '..');
process.env.PF_PORT_OFFSET ??= '750'; // the copies read it too: a test copy hosts on 7777 + it
process.env.PF_NATIVE_NULL = '1'; // pf-host only ever opens its null device (a test copy already does)
const OFF = Number(process.env.PF_PORT_OFFSET) || 0;
const SECS = Number(process.env.SECS) || 30,
  GROW_MIN = Number(process.env.GROW_MIN) || 0,
  JSON_OUT = process.argv.includes('--json');
const log = (...a) => (JSON_OUT ? console.error : console.log)(...a);

function launch(port, inspect) {
  require('../build/desktop').once(); // package.json's main is the bundle
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'pingfloyd-res-'));
  const proc = spawn(
    require('electron'),
    [
      ROOT,
      `--inspect=${inspect}`,
      `--remote-debugging-port=${port}`,
      `--user-data-dir=${dir}`,
      '--use-fake-ui-for-media-stream',
      '--use-fake-device-for-media-stream',
      '--mute-audio',
      '--disable-backgrounding-occluded-windows'
    ],
    { stdio: 'ignore' }
  );
  proc.dir = dir;
  return proc;
}

async function stop(proc) {
  const ours = new Map(treeOf(snapshot(), proc.pid).map((r) => [r.pid, r.cmd]));
  if (proc.exitCode === null)
    await new Promise((r) => {
      proc.once('exit', r);
      proc.kill();
    });
  await sleep(1000);
  for (const r of snapshot())
    if (ours.get(r.pid) === r.cmd) {
      log(`left behind: ${r.pid} ${r.cmd.slice(0, 80)}`);
      try {
        process.kill(r.pid);
      } catch {}
    }
  fs.rmSync(proc.dir, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 });
}

// A CDP connection: run(js) evaluates in an async function (a page's: with its modules' names, e2e-lib's PAGE_SCOPE),
// run.cdp(method, params) sends a raw command
async function connect(url, scoped = false) {
  const WebSocket = require('ws');
  const ws = new WebSocket(url);
  await new Promise((r, j) => {
    ws.once('open', r);
    ws.once('error', j);
  });
  let n = 0;
  const pending = new Map();
  ws.on('message', (raw) => {
    const m = JSON.parse(raw);
    pending.get(m.id)?.(m);
  });
  ws.on('close', () => {
    for (const f of pending.values()) f({ error: 'closed' });
  }); // a copy that died fails the run, never hangs it
  const cdp = (method, params = {}) =>
    new Promise((r, j) => {
      const id = ++n;
      pending.set(id, (m) => (m.error === 'closed' ? j(new Error(`${method}: the copy went away`)) : r(m)));
      ws.send(JSON.stringify({ id, method, params }));
    });
  const run = async (expr) => {
    const body = scoped ? `with (await ${PAGE_SCOPE}) { ${expr} }` : expr;
    const m = await cdp('Runtime.evaluate', { expression: `(async () => { ${body} })()`, awaitPromise: true, returnByValue: true, userGesture: true });
    if (m.result?.exceptionDetails) throw new Error(m.result.exceptionDetails.exception?.description);
    return m.result?.result?.value;
  };
  run.cdp = async (method, params) => (await cdp(method, params)).result;
  run.close = () => ws.close();
  return run;
}
const targets = async (port) => (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
const page = async (port) => connect(await until(async () => (await targets(port)).find((x) => x.type === 'page' && x.url.startsWith('file:'))?.webSocketDebuggerUrl, 30000), true);
const main = async (port) => connect(await until(async () => (await targets(port))[0]?.webSocketDebuggerUrl, 30000));

// ---------- the run
const UNTIL = 'const wait = (ms) => new Promise((r) => setTimeout(r, ms)); const until = async (f, ms = 15000) => { for (let t = 0; t < ms && !f(); t += 100) await wait(100); return f(); };';
const CONNECTED = 'return [...rtc.peers.values()].map((p) => p.pc.connectionState).join()';
const PROBE = `return { actx: rtc.actx?.state ?? 'none', jamCtx: jam.ctx?.state ?? 'none', mic: !!rtc.mic, holds: [...rtc.holds].join() || 'none',
  pfListed: nativeState.devices !== null, visibility: document.visibilityState }`;
// a 60 s 48 kHz mono 16-bit WAV as dt (a DataTransfer), for the song's import
const WAV60 = `const rate = 48000, n = rate * 60, w = new DataView(new ArrayBuffer(44 + n * 2));
  [[0, 'RIFF'], [8, 'WAVE'], [12, 'fmt '], [36, 'data']].forEach(([o, t]) => [...t].forEach((ch, k) => w.setUint8(o + k, ch.charCodeAt(0))));
  [[4, 36 + n * 2, 4], [16, 16, 4], [20, 1, 2], [22, 1, 2], [24, rate, 4], [28, rate * 2, 4], [32, 2, 2], [34, 16, 2], [40, n * 2, 4]].forEach(([o, v, k]) => (k === 4 ? w.setUint32(o, v, true) : w.setUint16(o, v, true)));
  for (let i = 0; i < n; i++) w.setInt16(44 + i * 2, Math.sin(i / 15) * 9000, true);
  const dt = new DataTransfer(); dt.items.add(new File([w.buffer], 'Track.wav'));`;
// the page's JS heap (after a GC), DOM nodes and listeners: what the renderer's RSS holds that is JavaScript's
async function heap(X) {
  await X.cdp('HeapProfiler.collectGarbage');
  await X.cdp('Performance.enable');
  const m = Object.fromEntries((await X.cdp('Performance.getMetrics')).metrics.map((x) => [x.name, x.value]));
  const u = await X.cdp('Runtime.getHeapUsage');
  return {
    heapUsedMB: +(u.usedSize / 2 ** 20).toFixed(1),
    heapTotalMB: +(u.totalSize / 2 ** 20).toFixed(1),
    JSHeapUsedMB: +(m.JSHeapUsedSize / 2 ** 20).toFixed(1),
    Nodes: m.Nodes,
    JSEventListeners: m.JSEventListeners,
    Documents: m.Documents
  };
}
const HIDE = `const { BrowserWindow } = process.mainModule.require('electron');
  const w = BrowserWindow.getAllWindows().find((x) => x.webContents.getURL().includes('index.html')); w.close(); return w.isVisible()`; // X's path: hides to the tray

(async () => {
  const PA = 9441 + OFF,
    PB = 9442 + OFF,
    procs = [launch(PA, 9451 + OFF), launch(PB, 9452 + OFF)];
  const roots = { A: procs[0].pid, B: procs[1].pid };
  const out = { platform: `${process.platform} ${os.release()} ${os.arch()}`, cpu: os.cpus()[0]?.model, cores: os.cpus().length, memGB: Math.round(os.totalmem() / 2 ** 30), secs: SECS, states: [] };
  const conns = [];
  for (const sig of ['SIGINT', 'SIGTERM']) process.once(sig, () => Promise.all(procs.map(stop)).finally(() => process.exit(130)));
  try {
    const A = await page(PA),
      B = await page(PB),
      both = (js) => Promise.all([A(js), B(js)]);
    conns.push(A, B);
    await both(`${UNTIL} await until(() => document.readyState === 'complete' && typeof $ === 'function' && !!$('host-btn')); localStorage.signinHinted = '1'`);
    const mains = []; // main's inspectors, for the tray's hide
    const hide = async () => {
      if (!mains.length)
        for (const port of [9451 + OFF, 9452 + OFF]) {
          const M = await main(port);
          mains.push(M);
          conns.push(M);
        }
      for (const M of mains) if (await M(HIDE)) throw new Error('the window did not hide');
    };
    // after SECS of samples: what each page's audio engines are doing, and (macOS) the power assertions held for our processes
    const state = async (name, note = '') => {
      await sleep(5000);
      log(`${name}: sampling ${SECS} s`);
      const ticks = await sample(roots, SECS * 1000);
      const s = { name, ...(note && { note }), copies: { A: summarize(ticks.A), B: summarize(ticks.B) }, page: {}, power: {} };
      const rows = snapshot();
      for (const [c, X] of [
        ['A', A],
        ['B', B]
      ]) {
        s.page[c] = { ...(await X(PROBE)), heap: await heap(X) };
        if (process.platform === 'darwin') s.power[c] = assertionsOf(execFileSync('pmset', ['-g', 'assertions']).toString(), new Map(treeOf(rows, roots[c]).map((r) => [r.pid, kindOf(r, roots[c])])));
      }
      out.states.push(s);
      if (!JSON_OUT) {
        console.log(`\n### ${name}${note ? ` (${note})` : ''}\n\n${table(s.copies)}\n`);
        for (const c of ['A', 'B']) console.log(`- ${c}: page ${JSON.stringify(s.page[c])}${s.power[c] ? `; power: ${s.power[c].join('; ') || 'none'}` : ''}`);
      }
    };

    if (!GROW_MIN) await state('1. launched, join screen');
    await A(`${UNTIL} $('name').value = 'alice'; $('password').value = 'pw'; $('host-btn').click(); await until(() => state.joined)`);
    await B(`${UNTIL} $('name').value = 'bob'; $('password').value = 'pw'; $('address').value = '127.0.0.1'; $('connect-form').requestSubmit(); await until(() => state.members.length === 2)`);
    if ((await B('return state.members.map((m) => m.name).join()')) !== 'alice,bob') throw new Error(`bob could not join: ${await B(`return $('connect-error').textContent`)}`);
    await A(`for (let i = 0; i < 20; i++) send({ t: 'chat', channel: state.channel, text: 'message ' + i })`); // a little history, as a real room has
    if (!GROW_MIN) await state('2. in a room (A hosts), idle, never in voice');
    await both(`$('voice-channel').click()`);
    if (!(await until(async () => (await A(CONNECTED)) === 'connected'))) throw new Error('voice did not connect');

    if (GROW_MIN) await grow(A, B);
    else {
      await state('3. both in voice');
      await both(`${UNTIL} $('mixer-btn').click(); await until(() => mixWin && $('mixer').open)`);
      await state('4. in voice, mixer open (own window)');
      await both(`${UNTIL} $('mixer').close(); await until(() => !$('mixer').open)`);
      const song = await A(`${UNTIL} const had = new Set(jam.list.map((s) => s.id)); send({ t: 'jam', do: 'new', name: 'Resources' });
        await until(() => jam.list.some((s) => !had.has(s.id))); const id = jam.list.find((s) => !had.has(s.id)).id; openSong(id); await until(() => jam.song?.id === id);
        ${WAV60} $('jam-import').files = dt.files; $('jam-import').dispatchEvent(new Event('change')); await until(() => jam.song.tracks[0]?.clips.length, 30000); return id`);
      await B(`${UNTIL} openSong('${song}'); await until(() => jam.song?.id === '${song}' && jam.song.tracks[0]?.clips.length, 30000)`);
      await both(`${UNTIL} $('jam-play').click(); await wait(5000); $('jam-play').click()`); // played (its 60 s decoded), then stopped
      await state('5. in voice, a jam song open', 'a 60 s track, played 5 s, stopped');
      await hide();
      await state('6a. in voice, window hidden to the tray, the song still open');
      await both('closeSong()');
      await state('6. in voice, window hidden to the tray');
      await both('window.pingFloyd.showWindow()');
      if (!(await A('return rtc.nativeOk'))) (out.states.push({ name: '7. Low latency strip', note: 'skipped: pf-host not built (npm run native:build)' }), log('7: skipped, pf-host not built'));
      else {
        const LOW = `${UNTIL} $('mixer-btn').click(); await until(() => mixWin && $('mixer').open);
          $('mixer').querySelector('[aria-label="Input 1 low latency"]').click(); await rtc.rebuilding; await wait(500); await rtc.rebuilding;`;
        const on = await both(`${LOW} await until(() => rtc.part(rtc.inputs[0])?.native); return (await window.pingFloyd.native.call('stats')).open`);
        if (!on.every(Boolean)) throw new Error(`Low latency strip did not open the null device: ${on}`);
        await state('7. in voice, mixer open, Low latency strip on the null device');
        await both(`${UNTIL} $('mixer').close(); await until(() => !$('mixer').open)`);
        await state('7b. in voice, Low latency strip, mixer closed');
        await both(`${LOW} await until(() => !rtc.part(rtc.inputs[0])?.native); $('mixer').close()`);
        await state('7c. in voice, Low latency turned off again, mixer closed');
      }
      await both(`${UNTIL} $('leave-btn').click(); await until(() => !state.inVoice)`);
      await state('8. in a room after leaving voice', 'compare with 2: same place, after a call, a song and a guitar strip');
    }
  } catch (e) {
    log('FAIL', e.message);
    process.exitCode = 1;
  } finally {
    conns.forEach((c) => c.close());
    await Promise.all(procs.map(stop));
  }
  if (JSON_OUT) console.log(JSON.stringify(out, null, 2));
  process.exit(process.exitCode ?? 0);

  // GROW_MIN minutes in voice: each process's RSS at start and end (first and last minute's mean) and its slope, the page's heap after a GC
  async function grow(A, B) {
    await sleep(5000);
    const start = { A: await heap(A), B: await heap(B) };
    log(`growth: ${GROW_MIN} min in voice`);
    const per = {}; // copy/pid → {kind, t: [], mb: []}
    const ticks = await sample(roots, GROW_MIN * 60000, (c, k, r, t) => {
      const p = (per[`${c}/${r.pid}`] ??= { copy: c, kind: k, pid: r.pid, t: [], mb: [] });
      p.t.push(t);
      p.mb.push(r.kb / 1024);
    });
    const end = { A: await heap(A), B: await heap(B) };
    const w = Math.min(60, Math.floor((GROW_MIN * 60) / 4)); // seconds averaged at each end
    const procsOut = Object.values(per)
      .filter((p) => p.t.length > 2 * w)
      .sort((a, b) => a.copy.localeCompare(b.copy) || byOrder(a.kind, b.kind))
      .map((p) => ({ copy: p.copy, kind: p.kind, pid: p.pid, startMB: +mean(p.mb.slice(0, w)).toFixed(1), endMB: +mean(p.mb.slice(-w)).toFixed(1), mbPerHour: +(slope(p.t, p.mb) * 3600).toFixed(1) }));
    out.growth = { minutes: GROW_MIN, processes: procsOut, heap: { start, end }, summary: { A: summarize(ticks.A), B: summarize(ticks.B) } };
    if (!JSON_OUT) {
      console.log(`\n### growth: ${GROW_MIN} min in voice\n\n| copy | process | pid | start MB | end MB | slope MB/h |\n|---|---|--:|--:|--:|--:|`);
      for (const p of procsOut) console.log(`| ${p.copy} | ${p.kind} | ${p.pid} | ${p.startMB} | ${p.endMB} | ${p.mbPerHour} |`);
      console.log('\n| copy | page (after a GC) | start | end |\n|---|---|--:|--:|');
      for (const c of ['A', 'B']) for (const k of Object.keys(start[c])) console.log(`| ${c} | ${k} | ${start[c][k]} | ${end[c][k]} |`);
      console.log(`\n#### whole run\n\n${table(out.growth.summary)}\n`);
    }
  }
})();
