// Packaged-app smoke test (release.yml, after `electron-builder`): the app CI normally runs is the
// unpackaged one, which hides bugs that exist only in the package (electron-builder strips `build` from package.json,
// files left out of the asar). Checks the asar holds what main and the page need, launches the unpacked app muted with
// a temp profile, and passes once the page reaches the join screen with its preload's window.pingFloyd. `node scripts/smoke-packaged.js [unpacked-dir]`
const { spawn, execSync } = require('child_process');
const fs = require('fs');
const os = require('os');
const path = require('path');
const WebSocket = require('ws');

const DIST = path.join(__dirname, '..', 'dist');
const PORT = 9701 + (Number(process.env.PF_PORT_OFFSET) || 0);
const NEED = [
  'out/desktop/main.js',
  'out/desktop/preload.js',
  'desktop/trayTemplate.png',
  'package.json',
  'out/renderer/index.html',
  'out/renderer/boot.js', // the page's modules, bundled (vite.config.mjs)
  'out/renderer/rules.js', // shared/rules.ts for the page (build/rules.js)
  'renderer/mp3.js',
  'renderer/icon-512.png'
];

// The paths inside an asar, with forward slashes (electron-builder's own lib, a transitive dependency)
const asarList = (file) =>
  require('@electron/asar')
    .listPackage(file)
    .map((p) => p.replace(/\\/g, '/').replace(/^\//, ''));

// The unpacked app's executable and its resources folder
function find(dir = DIST) {
  const mac = fs.existsSync(dir) && fs.readdirSync(dir).find((d) => /^mac/.test(d));
  const c = process.platform === 'win32' ? [['win-unpacked', 'Ping Floyd.exe', 'resources']] : [[mac, 'Ping Floyd.app/Contents/MacOS/Ping Floyd', 'Ping Floyd.app/Contents/Resources']];
  for (const [d, exe, res] of c) if (d && fs.existsSync(path.join(dir, d, exe))) return { exe: path.join(dir, d, exe), res: path.join(dir, d, res) };
  throw new Error(`no unpacked app in ${dir} (run: npx electron-builder --dir --publish never)`);
}

async function main() {
  const { exe, res } = find(process.argv[2]);
  const have = new Set(asarList(path.join(res, 'app.asar')));
  const need = [...NEED];
  const hostBuilt = fs.existsSync(path.join(__dirname, '../native/engine/build/out/pf-host_artefacts/Release/pf-host.exe'));
  if (process.platform === 'win32' && hostBuilt) need.push('!pf-host.exe'); // "!" = beside the asar, in resources
  const missing = need.filter((f) => (f[0] === '!' ? !fs.existsSync(path.join(res, f.slice(1))) : !have.has(f)));
  if (missing.length) throw new Error(`missing from the package: ${missing.join(', ')}`);
  console.log(`ok: app.asar holds ${NEED.length} entry files`);

  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'pingfloyd-smoke-'));
  let err = '',
    exited = null;
  const proc = spawn(
    exe,
    [`--remote-debugging-port=${PORT}`, `--user-data-dir=${dir}`, '--use-fake-ui-for-media-stream', '--use-fake-device-for-media-stream', '--mute-audio', '--disable-backgrounding-occluded-windows'],
    { stdio: ['ignore', 'ignore', 'pipe'], detached: process.platform !== 'win32' }
  );
  proc.stderr.on('data', (d) => {
    err += d;
  });
  proc.on('exit', (code) => {
    exited = code ?? 'signal';
  });
  try {
    let page;
    for (const t = Date.now(); ; await new Promise((r) => setTimeout(r, 500))) {
      if (exited !== null) throw new Error(`the app exited (${exited}) before the join screen\n${err.slice(-1500)}`);
      if (/Uncaught|Cannot find module|TypeError|ReferenceError/.test(err)) throw new Error(`error on stderr:\n${err.slice(-1500)}`);
      if (Date.now() - t > 45000) throw new Error(`no join screen within 45 s\n${err.slice(-1500)}`);
      try {
        const pg = (await (await fetch(`http://127.0.0.1:${PORT}/json`)).json()).find((x) => x.type === 'page' && x.url.startsWith('file:'));
        if (pg && (await evalIn(pg.webSocketDebuggerUrl, "!!document.getElementById('connect') && !!window.pingFloyd"))) {
          page = pg.webSocketDebuggerUrl;
          break;
        }
      } catch {} // not up yet
    }
    // Windows: the bundled main still require()s loopback-capture (native, external to esbuild) from the asar's node_modules
    if (process.platform === 'win32') {
      const r = await evalIn(page, "window.pingFloyd.listApps().then(() => 'ok', (e) => e.message)", true);
      if (/loopback-capture/.test(r)) throw new Error(`app sound: ${r}`);
      console.log(`ok: loopback-capture loads (listApps: ${r})`);
    }
    console.log('PASS  packaged app reached the join screen');
  } finally {
    if (proc.pid && exited === null) {
      try {
        if (process.platform === 'win32') execSync(`taskkill /pid ${proc.pid} /t /f`, { stdio: 'ignore' });
        else process.kill(-proc.pid, 'SIGKILL');
      } catch {}
      await new Promise((r) => (exited === null ? proc.once('exit', r) : r()));
    }
    try {
      fs.rmSync(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 300 });
    } catch (e) {
      console.log(`warning: ${e.message}`);
    } // a temp dir left behind is no failure
  }
}

function evalIn(url, expression, awaitPromise = false) {
  return new Promise((res, rej) => {
    const ws = new WebSocket(url.replace(/^ws:\/\/[^/]+/, `ws://127.0.0.1:${PORT}`));
    ws.once('error', rej);
    setTimeout(() => {
      ws.terminate();
      rej(new Error('no answer'));
    }, 5000).unref(); // a silent page must not stall the 45 s limit
    ws.once('open', () => ws.send(JSON.stringify({ id: 1, method: 'Runtime.evaluate', params: { expression, awaitPromise } })));
    ws.once('message', (m) => {
      ws.close();
      res(JSON.parse(m).result?.result?.value);
    });
  });
}

module.exports = { asarList, find };
if (require.main === module)
  main().catch((e) => {
    console.log(`FAIL  ${e.message}`);
    process.exit(1);
  });
