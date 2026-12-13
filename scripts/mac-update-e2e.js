// macOS (native-mac.yml): the in-app updater end to end. Installs the old dmg's app into a temporary Applications
// folder, serves a newer dmg and its latest-mac.yml from a local feed that redirects like the room server, and points the
// installed copy at it (PF_UPDATE_FEED; muted, PF_NATIVE_NULL; the relaunch keeps --mute-audio, which also means the
// null device). Checks: it downloads and stages, Restart to update swaps and relaunches into the new version, with no
// quarantine and a valid signature; a staged app corrupted before the swap is rolled back to the old one.
// Usage: node scripts/mac-update-e2e.js <old .dmg> <folder with latest-mac.yml and the new dmg>
const { spawn, execFileSync } = require('child_process');
const fs = require('fs');
const os = require('os');
const path = require('path');
const http = require('http');
const WebSocket = require('ws');

const [oldDmg, feedDir] = process.argv.slice(2);
const next = fs.readFileSync(path.join(feedDir, 'latest-mac.yml'), 'utf8').match(/^version: (\S+)/m)[1];
const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'pf-update-e2e-')));
const apps = path.join(tmp, 'Applications'), APP = path.join(apps, 'Ping Floyd.app');
const EXE = path.join(APP, 'Contents', 'MacOS', 'Ping Floyd'), STAGED = path.join(apps, '.pf-update', 'Ping Floyd.app');
const PORT = 9361;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const sh = (cmd, args) => execFileSync(cmd, args, { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] });
const ok = (cmd, args) => { try { sh(cmd, args); return true; } catch { return false; } };
const plistVersion = () => sh('/usr/libexec/PlistBuddy', ['-c', 'Print :CFBundleShortVersionString', path.join(APP, 'Contents', 'Info.plist')]).trim();
const quarantined = (p) => /com\.apple\.quarantine/.test(sh('xattr', ['-lr', p]));
let failed = 0;
const check = (name, pass, detail = '') => {
  if (!pass) failed++;
  console.log(`${pass ? 'PASS' : 'FAIL'}  ${name}${detail ? `  (${detail})` : ''}`);
};

function install() { // the old app, as a user would have it (no quarantine: that's the browser's, not ours)
  fs.rmSync(apps, { recursive: true, force: true });
  fs.mkdirSync(apps);
  const mnt = path.join(tmp, 'mnt');
  fs.mkdirSync(mnt, { recursive: true });
  sh('hdiutil', ['attach', '-nobrowse', '-readonly', '-mountpoint', mnt, oldDmg]);
  try { sh('ditto', [path.join(mnt, 'Ping Floyd.app'), APP]); } finally { sh('hdiutil', ['detach', mnt, '-force']); }
}

function launch(data, feed) {
  return spawn(EXE, ['--mute-audio', `--remote-debugging-port=${PORT}`, `--user-data-dir=${data}`, '--disable-backgrounding-occluded-windows'],
    { env: { ...process.env, PF_NATIVE_NULL: '1', PF_UPDATE_FEED: feed }, stdio: 'ignore' });
}

async function page(tries = 120) { // evaluate in the app's page over CDP
  for (let i = 0; i < tries; i++) {
    try {
      const t = (await (await fetch(`http://127.0.0.1:${PORT}/json`)).json()).find((x) => x.type === 'page');
      if (t?.webSocketDebuggerUrl) {
        const ws = new WebSocket(t.webSocketDebuggerUrl);
        await new Promise((r, j) => { ws.once('open', r); ws.once('error', j); });
        let n = 0;
        const pending = new Map();
        ws.on('message', (raw) => { const m = JSON.parse(raw); pending.get(m.id)?.(m); });
        const run = async (expr) => {
          const id = ++n;
          ws.send(JSON.stringify({ id, method: 'Runtime.evaluate', params: { expression: `(() => { ${expr} })()`, returnByValue: true, userGesture: true } }));
          const m = await new Promise((r) => pending.set(id, r));
          return m.result?.result?.value;
        };
        run.close = () => ws.close();
        return run;
      }
    } catch {} // not up yet
    await sleep(500);
  }
  throw new Error('the app did not start');
}

async function until(fn, ms) {
  for (const end = Date.now() + ms; Date.now() < end; await sleep(250)) { const v = await fn(); if (v) return v; }
  return null;
}

const running = () => ok('pgrep', ['-f', EXE]);
async function quitAll() {
  if (running()) ok('pkill', ['-f', EXE]);
  await until(() => !running(), 20000);
}

// Launch the installed copy against the feed, wait for Restart to update, optionally spoil the staged app, click it.
// Returns the relaunched page.
async function updateOnce(feed, data, spoil) {
  const proc = launch(data, feed);
  const run = await page();
  let saw = '';
  const ready = await until(async () => {
    const text = await run('return document.querySelector(".update")?.textContent ?? ""');
    if (/Downloading/.test(text)) saw = text;
    return text.includes(`Restart to update to ${next}`) && text;
  }, 300000);
  check('the update downloads and is ready', !!ready, ready || await run('return document.querySelector(".update")?.textContent'));
  if (saw) console.log(`      (progress shown: ${saw})`);
  check('staged beside the app, no quarantine', fs.existsSync(STAGED) && !quarantined(STAGED));
  check('the dmg and its mount are cleaned up', !fs.existsSync(path.join(data, 'update')));
  spoil?.();
  const exited = new Promise((r) => proc.once('exit', r));
  await run('setTimeout(() => document.querySelector(".update button").click(), 100); return true');
  run.close();
  check('Restart to update quits the app', await Promise.race([exited.then(() => true), sleep(30000).then(() => false)]));
  return page(240);
}

(async () => {
  const server = http.createServer((req, res) => {
    if (req.url.startsWith('/update/')) return res.writeHead(302, { location: `/files/${req.url.slice(8)}` }).end(); // like the room server
    const f = path.join(feedDir, path.basename(decodeURIComponent(req.url)));
    if (!req.url.startsWith('/files/') || !fs.existsSync(f)) return res.writeHead(404).end();
    res.writeHead(200, { 'content-length': fs.statSync(f).size });
    fs.createReadStream(f).pipe(res);
  });
  await new Promise((r) => server.listen(0, '127.0.0.1', r));
  const feed = `http://127.0.0.1:${server.address().port}/update`;
  try {
    install();
    const old = plistVersion();
    console.log(`old ${old}, new ${next}, feed ${feed}`);

    // 1. a good update
    const data1 = path.join(tmp, 'data1');
    let run = await updateOnce(feed, data1);
    check('the relaunched app is the new version', await until(() => run('return document.querySelector(".version")?.textContent').then((v) => v === `v${next}`), 30000));
    run.close();
    check('the installed bundle is the new version', plistVersion() === next, plistVersion());
    check('no quarantine on the installed app', !quarantined(APP));
    check('codesign --verify --deep --strict', ok('codesign', ['--verify', '--deep', '--strict', APP]));
    check('the staging folder is gone', !fs.existsSync(path.join(apps, '.pf-update')));
    check('the relaunch kept --mute-audio', /--mute-audio/.test(sh('ps', ['-ax', '-o', 'args']).split('\n').find((l) => l.trim().startsWith(EXE)) ?? ''));
    await quitAll();
    console.log(fs.readFileSync(path.join(data1, 'pf-update.log'), 'utf8'));

    // 2. the staged app spoiled after staging: the swap's signature check fails and the old app comes back
    install();
    const data2 = path.join(tmp, 'data2');
    run = await updateOnce(feed, data2, () => fs.appendFileSync(path.join(STAGED, 'Contents', 'MacOS', 'Ping Floyd'), 'corrupted'));
    check('rolled back: the relaunched app is the old version', await until(() => run('return document.querySelector(".version")?.textContent').then((v) => v === `v${old}`), 30000));
    run.close();
    const log = fs.readFileSync(path.join(data2, 'pf-update.log'), 'utf8');
    console.log(log);
    check('rolled back: the bundle is the old one, signature intact', plistVersion() === old && ok('codesign', ['--verify', '--deep', '--strict', APP]));
    check('rolled back: the log says so', /rolled back/.test(log));
    check('rolled back: the version is recorded (no retry loop)', fs.readFileSync(path.join(data2, 'pf-update.failed'), 'utf8').trim() === next);
    check('rolled back: the bad copy is gone', !fs.existsSync(STAGED) && !fs.existsSync(path.join(apps, '.pf-update', 'old.app')));
  } catch (e) {
    check('no errors', false, e.stack);
  } finally {
    await quitAll();
    server.close();
    fs.rmSync(tmp, { recursive: true, force: true });
  }
  console.log(failed ? `${failed} check(s) failed` : 'all checks passed');
  process.exit(failed ? 1 : 0);
})();
