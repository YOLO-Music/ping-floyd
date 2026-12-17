// The baseline for the rewrite's comparison (.claude/notes/rewrite.md section 6): today's app measured the way the
// rewrite will be (rewrite-adr.md ADR-004). Start to the join screen's first interactive frame (the first launch is "cold",
// the rest "warm"), joining and the call connecting, timed by what the app logs itself (--bench-log, desktop/main.ts);
// private memory of each copy's whole process tree, idle in a room and in a two-copy voice call; CPU in that call; input-to-paint (Chrome
// tracing's EventLatency for keys typed into the message box) and frame times (rAF intervals) while a fling scrolls a
// long chat; the built app's install size (dist/, from npm run dist); then npm run latency and npm run monitor-latency.
// Writes bench/results/<os>-<date>.json with the machine, OS and commit. Every copy is muted with fake devices: nothing
// is heard and no real mic is opened (monitor-latency gets INPUTS that match nothing).
// Usage: npm run bench   RUNS=<n> starts (default 20), IDLE_SECS (60), CALL_SECS (600), MESSAGES (5000), KEYS (50),
// SKIP=<list> of start,idle,call,chat,size,latency,monitor; PF_PORT_OFFSET shifts its ports (scripts/e2e-lib.js).
const fs = require('fs');
const os = require('os');
const path = require('path');
const { execFileSync, spawnSync } = require('child_process');

// ---------- pure parts (bench.test.js)

// {n, median, p95, min, max} of xs, rounded to 0.1
function stats(xs) {
  if (!xs.length) return null;
  const s = [...xs].sort((a, b) => a - b),
    r = (x) => Math.round(x * 10) / 10;
  return { n: s.length, median: r(s[(s.length - 1) >> 1]), p95: r(s[Math.min(s.length - 1, Math.ceil(0.95 * s.length) - 1)]), min: r(s[0]), max: r(s.at(-1)) };
}

// A trace's EventLatency spans of one type (KEY_PRESSED…) that reached a presented frame, in ms
function eventLatencies(events, type) {
  const open = new Map(),
    out = [];
  for (const e of events) {
    if (e.name !== 'EventLatency') continue;
    const k = `${e.pid}:${e.id2?.local ?? e.id}`;
    if (e.ph === 'b') open.set(k, e);
    else if (e.ph === 'e' && open.has(k)) {
      const b = open.get(k),
        l = b.args?.event_latency;
      open.delete(k);
      if (l?.event_type === type && l.display_trace_id !== undefined) out.push((e.ts - b.ts) / 1000);
    }
  }
  return out;
}

// npm run latency's lines → [{mode, via, oneWayMs, minMs, maxMs, bursts, sent, jitterBufferMs}]
const parseLatency = (text) =>
  [...text.matchAll(/^(\w+) (\w+): one-way ([\d.]+) ms \(min ([\d.]+), max ([\d.]+), (\d+)\/(\d+) bursts\).*?jitter buffer ([\d.]+) ms/gm)].map((m) => ({
    mode: m[1],
    via: m[2],
    oneWayMs: +m[3],
    minMs: +m[4],
    maxMs: +m[5],
    bursts: +m[6],
    sent: +m[7],
    jitterBufferMs: +m[8]
  }));

// npm run monitor-latency's output lines → [{output, hint, baseMs, outputMs, underruns}]
const parseMonitor = (text) =>
  [...text.matchAll(/^(.+?)\s+(interactive|0)\s+base ([\d.]+)\s+output \d+ -> (\d+) ms\s+underruns (\d+)/gm)].map((m) => ({
    output: m[1].trim(),
    hint: m[2],
    baseMs: +m[3],
    outputMs: +m[4],
    underruns: +m[5]
  }));

module.exports = { stats, eventLatencies, parseLatency, parseMonitor };
if (require.main !== module) return;

// ---------- the run
const { startHost } = require('../desktop/host.ts');
const { launch, stop, page, sleep, connected } = require('./e2e');
const { connect, ports } = require('./e2e-lib');
const { snapshot, sample, summarize, treeOf } = require('./resources');
const { BENCH_EVENTS } = require('../desktop/bench-log.ts');

const ROOT = path.join(__dirname, '..');
const TMP = fs.mkdtempSync(path.join(os.tmpdir(), 'pingfloyd-bench-')); // the copies' --bench-log files, the host's chat
const [HOST, PA, PB] = ports('bench');
const num = (k, d) => Number(process.env[k]) || d;
const RUNS = num('RUNS', 20),
  IDLE_SECS = num('IDLE_SECS', 60),
  CALL_SECS = num('CALL_SECS', 600),
  MESSAGES = num('MESSAGES', 5000),
  KEYS = num('KEYS', 50);
const SKIP = new Set((process.env.SKIP || '').split(','));
const git = (...a) => spawnSync('git', a, { cwd: ROOT }).stdout?.toString().trim() || null;

// Private memory (MB) of these pids together: macOS footprint, Windows private bytes; elsewhere RSS (not private).
// null when it fails (a helper exited since the listing): one lost sample, not the run
function privateMB(pids, rows) {
  try {
    return readPrivateMB(pids, rows);
  } catch {
    return null;
  }
}
function readPrivateMB(pids, rows) {
  if (process.platform === 'darwin') {
    const out = execFileSync('footprint', ['--noCategories', '-f', 'bytes', ...pids.map(String)], { stdio: ['ignore', 'pipe', 'ignore'] }).toString();
    return +(out.match(/Summary Footprint: (\d+) B/) ?? out.match(/Footprint: (\d+) B/))[1] / 2 ** 20;
  }
  if (process.platform === 'win32')
    return (
      +execFileSync('powershell.exe', ['-NoProfile', '-Command', `(Get-Process -Id ${pids.join(',')} -ErrorAction SilentlyContinue | Measure-Object PrivateMemorySize64 -Sum).Sum`], {
        windowsHide: true
      }) /
      2 ** 20
    );
  return rows.filter((r) => pids.includes(r.pid)).reduce((a, r) => a + r.kb, 0) / 1024;
}

// secs of each copy's whole tree: CPU (% of one core) and RSS once a second, private memory every 10 s
async function phase(roots, secs) {
  const ticks = {},
    priv = {};
  for (let left = secs; left > 0; left -= 10) {
    const t = await sample(roots, Math.min(10, left) * 1000);
    const rows = snapshot();
    for (const c of Object.keys(roots)) {
      (ticks[c] ??= []).push(...t[c]);
      (priv[c] ??= []).push(
        privateMB(
          treeOf(rows, roots[c]).map((r) => r.pid),
          rows
        )
      );
    }
  }
  return Object.fromEntries(
    Object.keys(roots).map((c) => {
      const s = summarize(ticks[c]).total;
      return [c, { processes: s.n, cpuPct: s.cpu, rssMB: s.rss, privateMB: stats(priv[c].filter((x) => x !== null)) }];
    })
  );
}

// Runs during() with Chrome tracing on (the browser target: every process); the trace's events
async function trace(port, categories, during) {
  const { webSocketDebuggerUrl } = await (await fetch(`http://127.0.0.1:${port}/json/version`)).json();
  const c = await connect(webSocketDebuggerUrl),
    events = [];
  let done;
  const complete = new Promise((r) => (done = r));
  c.on((m) => {
    if (m.method === 'Tracing.dataCollected') events.push(...m.params.value);
    else if (m.method === 'Tracing.tracingComplete') done();
  });
  await c.send('Tracing.start', { traceConfig: { includedCategories: categories }, transferMode: 'ReportEvents' });
  try {
    await during();
  } finally {
    await c.send('Tracing.end');
    await complete;
    c.close();
  }
  return events;
}

// A copy's --bench-log line for this event (desktop/bench-log.ts): its Unix epoch ms
async function logged(file, event, ms = 30000) {
  const head = `${BENCH_EVENTS[event]} unix_ms=`;
  for (const t0 = Date.now(); Date.now() - t0 < ms; await sleep(20)) {
    const line =
      fs.existsSync(file) &&
      fs
        .readFileSync(file, 'utf8')
        .split('\n')
        .find((l) => l.startsWith(head));
    if (line) return Number(line.slice(head.length));
  }
  throw new Error(`no ${event} in ${file}`);
}

// Spawn to the join screen's first interactive frame, as the app logs it (a fresh profile each launch)
async function starts(out) {
  const ms = [];
  for (let i = 0; i < RUNS; i++) {
    const log = path.join(TMP, `start-${i}.log`),
      t0 = Date.now(),
      proc = launch(PA, [`--bench-log=${log}`]);
    try {
      ms.push((await logged(log, 'interactive')) - t0);
    } finally {
      await stop(proc);
    }
  }
  out.start = { what: "spawn to the join screen's first interactive frame (--bench-log), a fresh profile each launch", coldMs: ms[0], warmMs: stats(ms.slice(1)) };
  console.log('start', JSON.stringify(out.start));
}

async function room(out) {
  const host = startHost({ host: '127.0.0.1', port: HOST, password: 'pw', dataFile: path.join(TMP, 'chat.json') });
  await host.ready;
  const logs = { A: path.join(TMP, 'A.log'), B: path.join(TMP, 'B.log') };
  const procs = [launch(PA, [`--bench-log=${logs.A}`]), launch(PB, [`--bench-log=${logs.B}`])],
    roots = { A: procs[0].pid, B: procs[1].pid };
  try {
    let A = await page(PA),
      B = await page(PB);
    const again = async () => ([A, B] = [await page(PA), await page(PB)]); // after a long phase: its CDP sockets can drop (seen after a 10 min call), and an evaluate on one would wait for ever
    out.joinMs = {}; // the form sent to the room's view (--bench-log's joined)
    for (const [X, name, c] of [
      [A, 'alice', 'A'],
      [B, 'bob', 'B']
    ]) {
      const t0 = Date.now();
      await X(`$('name').value = '${name}'; $('password').value = 'pw'; $('address').value = 'ws://127.0.0.1:${HOST}'; $('connect-form').requestSubmit();`);
      const ok = await X(`await until(() => $('voice-channel'), 15000); return !!$('voice-channel') || $('connect-error').textContent`);
      if (ok !== true) throw new Error(`${name} could not join: ${ok}`);
      out.joinMs[c] = (await logged(logs[c], 'joined')) - t0;
    }
    await sleep(5000); // startup work settles
    if (!SKIP.has('idle')) {
      out.idle = { what: `both copies in a room, not in voice, ${IDLE_SECS} s`, ...(await phase(roots, IDLE_SECS)) };
      console.log('idle', JSON.stringify(out.idle));
      await again();
    }
    if (!SKIP.has('call')) {
      const t0 = Date.now();
      A(`$('voice-channel').click()`);
      B(`$('voice-channel').click()`);
      if ((await connected(A)) !== 'connected') throw new Error('voice did not connect');
      out.callMs = (await logged(logs.A, 'in-call')) - t0; // both clicked to A's call connected (--bench-log's in-call)
      await sleep(5000);
      out.call = { what: `a two-copy voice call (fake mic), ${CALL_SECS} s`, ...(await phase(roots, CALL_SECS)) };
      console.log('call', JSON.stringify(out.call));
      await again();
      await Promise.all([A, B].map((X) => X(`$('leave-btn').click(); await until(() => !state.inVoice)`)));
    }
    if (!SKIP.has('chat')) await chat(A, out);
  } finally {
    await Promise.all(procs.map(stop));
    await host.close();
  }
}

// A sends MESSAGES lines (no links: no previews) and is measured with all of them in its list (a copy redraws a channel
// from its last 1000, so only the sender's live list holds 5000): KEYS keys typed into its message box (never sent),
// then flings up and down its history
async function chat(A, out) {
  await A(
    `for (let i = 0; i < ${MESSAGES}; i++) { send({ t: 'chat', channel: state.channel, text: 'message ' + i + ' ' + 'lorem ipsum dolor '.repeat(i % 7) }); if (i % 50 === 49) await wait(100); }`
  );
  const shown = await A(`const n = () => $('messages').querySelectorAll('li[data-id]').length; await until(() => n() >= ${MESSAGES}, 60000); return n()`);
  await A.cdp('Page.bringToFront');
  await A.cdp('Emulation.setFocusEmulationEnabled', { enabled: true });
  await A(`$('chat-input').focus()`);
  const keys = await trace(PA, ['cc', 'benchmark', 'input'], async () => {
    for (let i = 0; i < KEYS; i++) {
      for (const type of ['keyDown', 'keyUp']) await A.cdp('Input.dispatchKeyEvent', { type, key: 'a', code: 'KeyA', windowsVirtualKeyCode: 65, ...(type === 'keyDown' && { text: 'a' }) });
      await sleep(100);
    }
  });
  const typed = await A(`const n = $('chat-input').value.length; $('chat-input').value = ''; return n`);
  // the scrolling element around the list; rAF intervals while flings scroll it to the top and back
  const box = await A(`let el = $('messages'); while (el && !(el.scrollHeight > el.clientHeight && /auto|scroll/.test(getComputedStyle(el).overflowY))) el = el.parentElement;
    el.scrollTop = el.scrollHeight; const r = el.getBoundingClientRect();
    window.benchFrames = []; const f = (t) => { benchFrames.push(t); if (window.benchFrames) requestAnimationFrame(f); }; requestAnimationFrame(f);
    return { x: Math.round(r.x + r.width / 2), y: Math.round(r.y + r.height / 2) }`);
  for (const dir of [1, -1, 1, -1]) await A.cdp('Input.synthesizeScrollGesture', { x: box.x, y: box.y, yDistance: dir * 4000, speed: 4000, repeatCount: 1 });
  const frames = await A(`const t = benchFrames; window.benchFrames = null; return t.slice(1).map((x, i) => x - t[i])`);
  const ink = eventLatencies(keys, 'KEY_PRESSED');
  out.chat = {
    what: `${MESSAGES} messages sent live, ${shown} list items shown; ${KEYS} keys typed (${typed} landed, ${ink.length} reached a frame); 4 flings of 4000 px at 4000 px/s`,
    inputToPaintMs: stats(ink),
    scrollFrameMs: {
      ...stats(frames),
      over16_7: frames.filter((x) => x > 16.7).length,
      p99: stats(frames) && +[...frames].sort((a, b) => a - b)[Math.min(frames.length - 1, Math.ceil(0.99 * frames.length) - 1)].toFixed(1)
    }
  };
  console.log('chat', JSON.stringify(out.chat));
}

// dist/'s installers for this version and its unpacked app (npm run dist first)
function size(out) {
  const dist = path.join(ROOT, 'dist'),
    v = require('../package.json').version;
  const du = (p) => {
    const s = fs.lstatSync(p);
    return s.isDirectory() ? fs.readdirSync(p).reduce((a, f) => a + du(path.join(p, f)), 0) : s.size;
  };
  const installers = fs.existsSync(dist) ? fs.readdirSync(dist).filter((f) => f.includes(v) && /\.(dmg|exe)$/.test(f)) : [];
  const unpacked = [`mac-${process.arch}/Ping Floyd.app`, 'mac/Ping Floyd.app', 'win-unpacked'].map((p) => path.join(dist, p)).find((p) => fs.existsSync(p));
  out.size = {
    installers: Object.fromEntries(installers.map((f) => [f, fs.statSync(path.join(dist, f)).size])),
    installed: unpacked ? { [path.relative(dist, unpacked)]: du(unpacked) } : null,
    ...(!installers.length && { note: `no installer for ${v} in dist/: run npm run dist first` })
  };
  console.log('size', JSON.stringify(out.size));
}

// The existing latency scripts as they are, each in its own node process
function script(file, args = [], env = {}) {
  const r = spawnSync(process.execPath, [path.join(__dirname, file), ...args], { cwd: ROOT, env: { ...process.env, ...env }, encoding: 'utf8', timeout: 15 * 60000 });
  const text = `${r.stdout}${r.stderr}`;
  console.log(text.trim());
  return { exit: r.status, text };
}

(async () => {
  const out = {
    date: new Date().toISOString(),
    commit: git('rev-parse', 'HEAD'),
    dirty: !!git('status', '--porcelain'),
    version: require('../package.json').version,
    electron: require('electron/package.json').version,
    machine: {
      platform: process.platform,
      release: os.release(),
      arch: os.arch(),
      cpu: os.cpus()[0]?.model,
      cores: os.cpus().length,
      memGB: Math.round(os.totalmem() / 2 ** 30),
      loadAvg: os.loadavg().map((x) => +x.toFixed(2))
    },
    settings: { RUNS, IDLE_SECS, CALL_SECS, MESSAGES, KEYS, SKIP: [...SKIP].filter(Boolean) }
  };
  try {
    if (!SKIP.has('start')) await starts(out);
    if (!['idle', 'call', 'chat'].every((k) => SKIP.has(k))) await room(out);
    if (!SKIP.has('size')) size(out);
    if (!SKIP.has('latency')) {
      const r = script('latency.js');
      out.latency = { what: 'npm run latency: one-way, A sent to B received', exit: r.exit, runs: parseLatency(r.text) };
    }
    if (!SKIP.has('monitor')) {
      // INPUTS matches no device, and fake devices: the real mics are never opened
      const r = script('monitor-latency.js', ['--use-fake-device-for-media-stream'], { INPUTS: '(?!)' });
      out.monitor = { what: 'npm run monitor-latency: reported Listen latency, outputs only', exit: r.exit, outputs: parseMonitor(r.text) };
    }
  } catch (e) {
    console.log('FAIL', e.message);
    out.error = e.message;
    process.exitCode = 1;
  }
  const file = path.join(ROOT, 'bench', 'results', `${{ darwin: 'mac', win32: 'windows' }[process.platform] ?? process.platform}-${out.date.slice(0, 10)}.json`);
  fs.rmSync(TMP, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 });
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(file, `${JSON.stringify(out, null, 2)}\n`);
  console.log('wrote', path.relative(ROOT, file));
  process.exit(process.exitCode ?? 0);
})();
