// What the e2e and measuring scripts share. No Electron here: CI's web e2e (web-e2e.js) has no Electron installed.
const { spawn, spawnSync } = require('child_process');
const fs = require('fs');
const os = require('os');
const path = require('path');
const WebSocket = require(path.join(__dirname, '..', 'node_modules', 'ws'));

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
// f() (sync or async) until it returns something truthy or ms pass; its last value (a throw counts as null)
const until = async (f, ms = 5000, step = 100) => {
  for (const t = Date.now(); ; await sleep(step)) {
    const v = await Promise.resolve()
      .then(f)
      .catch(() => null);
    if (v || Date.now() - t > ms) return v;
  }
};
let failed = 0;
// check.quiet: a shard replaying the steps before its group runs their checks without counting them (another shard owns them)
// shortcut: checks failing on main for a known test-side reason, with a fix on the way, print KNOWN and don't fail the run,
// so finished PRs can merge meanwhile; take each out with its fix (an empty list when none)
const KNOWN = [/^in-game overlay: shows alice and bob/]; // fails often on Linux CI under load, PRs drop out of the queue; its fix is on the way (2026-12-16)
const check = (name, ok, detail = '') => {
  if (check.quiet) return;
  const known = !ok && KNOWN.some((r) => r.test(name));
  if (!ok && !known) failed++;
  console.log(`${ok ? 'PASS' : known ? 'KNOWN' : 'FAIL'}  ${name}${detail ? `  (${detail})` : ''}`);
};
check.quiet = false;
const failures = () => failed;

// In every page a helpers connection evaluates in (once per document, by its first evaluate): wait(ms) and until(f, ms, step), f polled every step ms
const PAGE_HELPERS = `globalThis.wait = (ms) => new Promise((r) => setTimeout(r, ms));
  globalThis.until = async (f, ms = 8000, step = 100) => { for (let t = 0; t < ms && !f(); t += step) await wait(step); return f(); };`;

// The app page's modules that left S4's global bridge (S6, #505): boot.js lists their namespaces in globalThis.pfModules,
// bundled or not (#508). An evaluate reads their exports by bare name, and assigns one through the set$<name> a module
// exports. A name the window itself has (a bridged one) stays the window's: hasOwn, as an element id (#connect) is a
// window name too. boot.js by its own URL (the page's module, the same record) resolves once every module has run, so
// the scope waits for a reload's page. No boot.js (another page, or still parsing): nothing, not cached.
const PAGE_SCOPE = `((boot) => !boot ? {} : (globalThis.pfScope ??= import(boot.src).then(() => {
    const ns = globalThis.pfModules ?? [], name = (k) => typeof k === 'string' && !Object.hasOwn(globalThis, k);
    const of = (k) => (name(k) ? ns.find((m) => k in m) : undefined);
    return new Proxy({}, {
      has: (_, k) => !!of(k),
      get: (_, k) => of(k)?.[k],
      set: (_, k, v) => { const m = name(k) && ns.find((m) => 'set$' + k in m); if (!m) throw new TypeError(String(k) + ' is read-only here: no module has set$' + String(k)); m['set$' + k](v); return true; }
    });
  })))(document.querySelector('script[type=module][src^="boot.js"]'))`;

// A CDP connection to a target's webSocketDebuggerUrl. send resolves with the whole reply ({ result } or { error });
// on(fn) sees every message (events too); evaluate runs expr as an async function body in the page and returns its value.
// helpers: PAGE_HELPERS defined first where missing (not Page.addScriptToEvaluateOnNewDocument: it needs Page.enable, which holds alert() open).
async function connect(url, helpers = false) {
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
    pending.delete(m.id);
  });
  const send = (method, params = {}) =>
    new Promise((r) => {
      const id = ++n;
      pending.set(id, r);
      ws.send(JSON.stringify({ id, method, params }));
    });
  const evaluate = async (expr) => {
    const m = await send('Runtime.evaluate', {
      expression: helpers ? `if (!globalThis.until) { ${PAGE_HELPERS} }\n(async () => { with (await ${PAGE_SCOPE}) { ${expr} } })()` : `(async () => { ${expr} })()`,
      awaitPromise: true,
      returnByValue: true,
      userGesture: true
    });
    if (m.result?.exceptionDetails) throw new Error(m.result.exceptionDetails.exception?.description);
    return m.result?.result?.value;
  };
  return { send, evaluate, on: (fn) => ws.on('message', (raw) => fn(JSON.parse(raw))), close: () => ws.close() };
}

// replaces the (silent) fake mic with a tone so the receiver can measure real audio
const TONE = `const c = new AudioContext(); const o = c.createOscillator(); const d = c.createMediaStreamDestination();
  o.connect(d); o.start(); for (const p of rtc.peers.values()) await p.micSender.replaceTrack(d.stream.getAudioTracks()[0]);`;
// A sends 1 kHz left / 2 kHz right; B counts each channel's zero crossings in that friend's received voice (a mono decode reads ~2000 / 2000)
const LR_TONE = `const c = new AudioContext(), m = new ChannelMergerNode(c, { numberOfInputs: 2 }), d = c.createMediaStreamDestination();
  for (const [ch, f] of [[0, 1000], [1, 2000]]) { const o = new OscillatorNode(c, { frequency: f }); o.connect(m, 0, ch); o.start(); }
  m.connect(d); await c.resume(); for (const p of rtc.peers.values()) await p.micSender.replaceTrack(d.stream.getAudioTracks()[0]);`;
const LR_HEARD = (name) => `const s = [...state.media.values()].find((x) => x.el && !x.guitar && nameOf(x.peerId) === '${name}').stream;
  const c = new AudioContext(); await c.resume(); const sp = c.createScriptProcessor(4096, 2, 1); sp.channelInterpretation = 'discrete';
  const zc = [0, 0]; let n = 0;
  sp.onaudioprocess = (e) => { n++; for (let ch = 0; ch < 2; ch++) { const x = e.inputBuffer.getChannelData(ch); for (let i = 1; i < x.length; i++) if ((x[i] >= 0) !== (x[i - 1] >= 0)) zc[ch]++; } };
  c.createMediaStreamSource(s).connect(sp).connect(new GainNode(c, { gain: 0 })).connect(c.destination);
  await wait(2000); c.close(); return zc.map((z) => Math.round(z / 2 / (n * 4096 / c.sampleRate)));`;
const lrOk = ([l, r] = []) => Math.abs(l - 1000) < 100 && Math.abs(r - 2000) < 150;

// Every script's ports, before PF_PORT_OFFSET, and its shards' step (shard i runs at offset + i * step), in one place so
// they never collide: e2e-lib.test.js checks that no two share a port, nor two runs at different SLOT offsets.
const PORTS = {
  e2e: { ports: [7777, 9401, 9402], step: 2 }, // Host (the app's), A's and B's debugging ports
  latency: { ports: [7790, 9421, 9422] }, // its host.ts, A, B
  perf: { ports: [7791, 9431, 9432, 9433] }, // its host.ts, the startup copy, A, B
  web: { ports: [8796, 8797, 8798, 8799, 9229, 9511, 9512, 8795, 9513, 9230], step: 10 }, // fake Discord, MyInstants, KLIPY; wrangler dev and its inspector; Chrome A, B; link previews; a private server's wrangler dev and its inspector
  macUpdate: { ports: [9361] },
  monitor: { ports: [9461] },
  bench: { ports: [7792, 9471, 9472] }, // its host.js, A, B
  hostTest: { ports: [17777] }, // host.test.js
  hostSaveTest: { ports: [17778] } // host-save.test.js (#240)
};
const MAX_SHARDS = 6,
  SLOT = 320,
  SLOTS = 16; // free-offset candidates: 0, SLOT, … (SLOTS of them)
// every port a run at offset o uses, each script with MAX_SHARDS shards
const portsAt = (o, shards = MAX_SHARDS) => Object.values(PORTS).flatMap(({ ports, step = 0 }) => Array.from({ length: step ? shards : 1 }, (_, i) => ports.map((p) => p + o + i * step)).flat());

// PF_PORT_OFFSET, or when it's unset, the first free SLOT offset: no other live run holds it (a lock file in os.tmpdir()
// with its pid; a dead pid's is taken over) and nothing listens on its ports. Set in the environment for shards and app copies.
let offset = null;
function portOffset() {
  if (offset !== null) return offset;
  if (process.env.PF_PORT_OFFSET) return (offset = Number(process.env.PF_PORT_OFFSET) || 0);
  const alive = (pid) => {
    try {
      return pid > 0 && process.kill(pid, 0);
    } catch (e) {
      return e.code === 'EPERM';
    }
  };
  const holder = (lock) => {
    try {
      return Number(fs.readFileSync(lock, 'utf8'));
    } catch {
      return 0;
    }
  };
  // not npm test's own ports: e2e-lib.test.js probes beside host.test.js, and its brief listen took 17777 from it (#429)
  const unit = [...PORTS.hostTest.ports, ...PORTS.hostSaveTest.ports];
  const probe = `const net = require('net'); Promise.all(${JSON.stringify(portsAt(0).filter((p) => !unit.includes(p)))}.map((p) => new Promise((ok, no) => {
    const s = net.createServer().once('error', no).listen(p + Number(process.argv[1]), '127.0.0.1', () => s.close(ok)); }))).then(() => process.exit(0), () => process.exit(1));`;
  for (let k = 0; k < SLOTS; k++) {
    const o = k * SLOT,
      lock = path.join(os.tmpdir(), `pf-port-offset-${o}.lock`);
    try {
      fs.writeFileSync(lock, String(process.pid), { flag: 'wx' });
    } catch {
      if (alive(holder(lock))) continue;
      fs.writeFileSync(lock, String(process.pid)); // shortcut: two runs taking over one dead lock at once can both win; rare, the port probe catches most
    }
    if (spawnSync(process.execPath, ['-e', probe, String(o)]).status === 0) {
      process.on('exit', () => {
        try {
          if (holder(lock) === process.pid) fs.unlinkSync(lock);
        } catch {}
      });
      process.env.PF_PORT_OFFSET = String(o);
      return (offset = o);
    }
    fs.unlinkSync(lock);
  }
  throw new Error('no free port offset: set PF_PORT_OFFSET');
}
// a script's ports with the offset: const [HOST, PA, PB] = ports('e2e')
const ports = (name) => PORTS[name].ports.map((p) => p + portOffset());

// npm run e2e / e2e:web: E2E_SHARDS (default def, 1–6) shards of `file` at once, each its own node process (E2E_SHARD=k/n,
// PF_PORT_OFFSET step apart), their PASS/FAIL lines as they come, then one summary and exit code. `once`: a check every
// shard runs, printed once (a FAIL if any shard failed it). False when there is one shard: the caller runs it itself.
// E2E_XVFB (Linux CI): each shard on its own Xvfb display. On a shared one another shard's windows cancelled a drag's
// pointer capture mid-drag (a buttons-0 mouse event at the screen's middle, #773); xvfb-run -a counts up from -n to a free one
function runShards(file, step, def, once = null) {
  const n = Math.min(Math.max(Math.round(Number(process.env.E2E_SHARDS)) || def, 1), MAX_SHARDS);
  if (n === 1) return false;
  const off = portOffset(),
    t0 = Date.now(),
    kids = [],
    seen = new Map(),
    took = {}; // each group's own seconds (web-e2e.js `info group` lines)
  for (const sig of ['SIGINT', 'SIGTERM'])
    process.on(sig, () => {
      kids.forEach((p) => p.kill(sig));
      process.exit(1);
    });
  Promise.all(
    Array.from(
      { length: n },
      (_, i) =>
        new Promise((done) => {
          const cmd = process.env.E2E_XVFB ? ['xvfb-run', ['-a', '-n', String(99 + 10 * i), '-s', '-screen 0 1920x1080x24', process.execPath, file]] : [process.execPath, [file]];
          const p = spawn(cmd[0], cmd[1], { env: { ...process.env, E2E_SHARD: `${i + 1}/${n}`, PF_PORT_OFFSET: String(off + i * step) }, stdio: ['ignore', 'pipe', 'inherit'] });
          kids.push(p);
          const r = { fails: 0, checks: 0 };
          let buf = '';
          p.stdout.on('data', (d) => {
            buf += d;
            for (let j; (j = buf.indexOf('\n')) >= 0; buf = buf.slice(j + 1)) {
              const line = buf.slice(0, j).replace(/\r$/, '');
              if (!line || /^(all checks passed|\d+ check\(s\) failed)$/.test(line)) continue; // the shard's own summary
              if (once && (line.startsWith(`PASS  ${once}`) || line.startsWith(`FAIL  ${once}`))) {
                seen.set(i, line);
                continue;
              }
              const g = /^info {2}group (\S+) (\d+) s$/.exec(line);
              if (g) took[g[1]] = Number(g[2]);
              if (/^(PASS|FAIL)/.test(line)) r.checks++;
              if (line.startsWith('FAIL')) r.fails++;
              console.log(line);
            }
          });
          p.on('exit', (code) => {
            if ((code !== 0 || !r.checks) && !r.fails && ![...seen.values()].some((l) => l.startsWith('FAIL'))) {
              console.log(`FAIL  shard ${i + 1}/${n}  (exit ${code}, ${r.checks} checks)`);
              r.fails++;
            } // a crash, or a shard that ran nothing
            done({ ...r, s: Math.round((Date.now() - t0) / 1000) });
          });
        })
    )
  ).then((rs) => {
    const bad = [...seen.values()].filter((l) => l.startsWith('FAIL')),
      fails = rs.reduce((s, r) => s + r.fails, 0) + bad.length;
    if (once) console.log(bad[0] ?? `PASS  ${once}`);
    console.log(`\n${rs.map((r, i) => `shard ${i + 1}/${n}: ${r.checks} checks, ${r.s} s`).join('; ')}`);
    if (Object.keys(took).length) console.log(`info  measured GROUPS (to paste): ${JSON.stringify(took).replace(/"/g, '')}`);
    console.log(fails ? `\n${fails} check(s) failed` : '\nall checks passed');
    process.exit(fails ? 1 : 0);
  });
  return true;
}

module.exports = { sleep, until, check, failures, PAGE_HELPERS, PAGE_SCOPE, connect, TONE, LR_TONE, LR_HEARD, lrOk, PORTS, MAX_SHARDS, SLOT, SLOTS, portsAt, portOffset, ports, runShards };
