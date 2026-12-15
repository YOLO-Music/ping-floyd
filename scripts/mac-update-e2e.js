// macOS (native-mac.yml): the in-app updater end to end. Installs the old dmg's app into a temporary Applications
// folder, serves a newer dmg and its latest-mac.yml from a local feed that redirects like the room server, and points the
// installed copy at it (PF_UPDATE_FEED; muted, PF_NATIVE_NULL; the relaunch keeps --mute-audio, which also means the
// null device). Checks: it downloads and stages, Restart to update swaps and relaunches into the new version, with no
// quarantine and a valid signature; a staged app corrupted before the swap is rolled back to the old one. The feed is
// signed with a throwaway key the copy is given (PF_FEED_KEY, honoured only with a local feed: feed-sig.js); a bad
// signature is refused first (the Download button and its reason, nothing downloaded).
// First, the certificate check (stage's -R=, `certs`): two throwaway certificates from scripts/mac-sign-cert.sh (a fake
// gh catches its output: never the real secret) in a temp keychain; a small app signed with the first takes an update
// signed with it and refuses an ad-hoc one and one signed with the second.
// Usage: node scripts/mac-update-e2e.js <old .dmg> <folder with latest-mac.yml and the new dmg>
//        node scripts/mac-update-e2e.js (the certificate check only: ~30 s, no build needed)
const { spawn, execFileSync } = require('child_process');
const fs = require('fs');
const os = require('os');
const path = require('path');
const http = require('http');
const WebSocket = require('ws');

const mac = require('../mac-update');
const feedSig = require('../feed-sig');

// a throwaway feed key (never the release's): the copy checks the local feed against it
const { privateKey, publicKey } = require('crypto').generateKeyPairSync('ed25519');
const FEED_PRIV = privateKey.export({ type: 'pkcs8', format: 'der' }).toString('base64');
const FEED_PUB = publicKey.export({ type: 'spki', format: 'der' }).toString('base64');
let badSig = false;

const [oldDmg, feedDir] = process.argv.slice(2);
const next = feedDir && fs.readFileSync(path.join(feedDir, 'latest-mac.yml'), 'utf8').match(/^version: (\S+)/m)[1];
const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'pf-update-e2e-')));
const apps = path.join(tmp, 'Applications'), APP = path.join(apps, 'Ping Floyd.app');
const EXE = path.join(APP, 'Contents', 'MacOS', 'Ping Floyd'), STAGED = path.join(apps, '.pf-update', 'Ping Floyd.app');
const PORT = 9361;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const sh = (cmd, args, env) => execFileSync(cmd, args, { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'], timeout: 300000, env }); // as mac-update.js's run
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
    { env: { ...process.env, PF_NATIVE_NULL: '1', PF_UPDATE_FEED: feed, PF_FEED_KEY: FEED_PUB }, stdio: 'ignore' });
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

// A tiny app (stage checks the signature, the version and an executable pf-host) in a dmg, signed by identity ('-': ad-hoc)
function bundle(dir, version, identity, kc) {
  const app = path.join(dir, 'Ping Floyd.app'), c = path.join(app, 'Contents');
  fs.mkdirSync(path.join(c, 'MacOS'), { recursive: true });
  fs.mkdirSync(path.join(c, 'Resources'));
  fs.writeFileSync(path.join(c, 'Info.plist'), `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>CFBundleIdentifier</key><string>app.pingfloyd.desktop</string>
<key>CFBundleExecutable</key><string>x</string><key>CFBundleShortVersionString</key><string>${version}</string></dict></plist>`);
  fs.copyFileSync('/usr/bin/true', path.join(c, 'MacOS', 'x'));
  fs.copyFileSync('/usr/bin/true', path.join(c, 'Resources', 'pf-host'));
  sh('codesign', ['--force', '--deep', '-s', identity, ...(identity === '-' ? [] : ['--keychain', kc]), app]);
  return app;
}

async function certs() {
  const dir = path.join(tmp, 'certs'), kc = path.join(dir, 'e2e.keychain-db'), bin = path.join(dir, 'bin');
  fs.mkdirSync(bin, { recursive: true });
  // gh's stand-in: keeps what the script would upload, and checks it targets the mac-signing environment
  fs.writeFileSync(path.join(bin, 'gh'), '#!/bin/sh\n[ "$1 $2 $4 $5" = "secret set --env mac-signing" ] || exit 1\ncat > "$PF_GH_OUT/$3"\n', { mode: 0o755 });
  const list = () => [...sh('security', ['list-keychains', '-d', 'user']).matchAll(/"([^"]+)"/g)].map((m) => m[1]);
  const before = list();
  sh('security', ['create-keychain', '-p', 'e2e', kc]);
  try {
    sh('security', ['set-keychain-settings', kc]); // no auto-lock
    sh('security', ['unlock-keychain', '-p', 'e2e', kc]);
    sh('security', ['list-keychains', '-d', 'user', '-s', kc, ...before]); // codesign finds the key through the search list
    const ids = ['A', 'B'].map((n) => {
      const out = path.join(dir, n);
      fs.mkdirSync(out);
      const sha1 = sh('sh', [path.join(__dirname, 'mac-sign-cert.sh'), `PF e2e ${n}`], { ...process.env, PATH: `${bin}:${process.env.PATH}`, PF_GH_OUT: out })
        .match(/^Certificate SHA-1 \(the identity codesign uses\): ([0-9A-F]{40})\n$/)?.[1]; // and nothing else
      const p12 = path.join(out, 'sign.p12'); // security picks the format by extension
      fs.writeFileSync(p12, Buffer.from(fs.readFileSync(path.join(out, 'MAC_SIGN_P12'), 'utf8'), 'base64'));
      sh('security', ['import', p12, '-k', kc, '-P', fs.readFileSync(path.join(out, 'MAC_SIGN_PASSWORD'), 'utf8'), '-T', '/usr/bin/codesign']);
      return sha1;
    });
    check('mac-sign-cert.sh: two certificates, only SHA-1s on stdout', ids.every(Boolean) && ids[0] !== ids[1], ids.join(' '));
    sh('security', ['set-key-partition-list', '-S', 'apple-tool:,apple:,codesign:', '-s', '-k', 'e2e', kc]); // no prompt
    const installed = (identity, n) => bundle(path.join(dir, `installed-${n}`, 'Applications'), '1.0.0', identity, kc);
    const update = async (app, identity, n) => {
      const src = path.join(dir, `src-${n}`), dmg = path.join(dir, `${n}.dmg`);
      bundle(src, '2.0.0', identity, kc);
      sh('hdiutil', ['create', '-quiet', '-srcfolder', src, '-volname', 'PF', '-format', 'UDZO', dmg]);
      const bytes = fs.readFileSync(dmg);
      const feed = { version: '2.0.0', size: bytes.length, sha512: require('crypto').createHash('sha512').update(bytes).digest('base64') };
      return mac.prepare({ fetch: async () => new Response(bytes), url: 'x', feed, work: path.join(dir, `work-${n}`), app, progress: () => {} })
        .then(() => true, (e) => e.message);
    };
    const signed = installed(ids[0], 'A');
    check('the app signed with A has its certificate requirement', /certificate leaf = H"/.test(await mac.signer(signed)));
    check('A takes an update signed with A', (await update(signed, ids[0], 'sameA')) === true);
    check('the staged update is in place', fs.existsSync(mac.paths(signed).next));
    const adhoc = await update(signed, '-', 'adhoc');
    check('A refuses an ad-hoc update', adhoc !== true, adhoc);
    const other = await update(signed, ids[1], 'B');
    check('A refuses an update signed with B', other !== true, other);
    check('a refused update leaves no staging', !fs.existsSync(mac.paths(signed).dir));
    check('an ad-hoc app takes the first certificate-signed update', (await update(installed('-', 'adhoc'), ids[0], 'fromAdhoc')) === true);
  } finally {
    sh('security', ['list-keychains', '-d', 'user', '-s', ...before]);
    sh('security', ['delete-keychain', kc]);
  }
}

(async () => {
  if (!oldDmg) { // the certificate check alone
    try { await certs(); } catch (e) { check('no errors', false, e.stack); } finally { fs.rmSync(tmp, { recursive: true, force: true }); }
    console.log(failed ? `${failed} check(s) failed` : 'all checks passed');
    process.exit(failed ? 1 : 0);
  }
  const server = http.createServer((req, res) => {
    if (req.url.startsWith('/update/')) return res.writeHead(302, { location: `/files/${req.url.slice(8)}` }).end(); // like the room server
    if (req.url === '/files/latest-mac.yml.sig') { // signed as release.yml does; badSig: over other bytes
      return res.end(feedSig.sign(Buffer.concat([fs.readFileSync(path.join(feedDir, 'latest-mac.yml')), Buffer.from(badSig ? ' ' : '')]), FEED_PRIV));
    }
    const f = path.join(feedDir, path.basename(decodeURIComponent(req.url)));
    if (!req.url.startsWith('/files/') || !fs.existsSync(f)) return res.writeHead(404).end();
    res.writeHead(200, { 'content-length': fs.statSync(f).size });
    fs.createReadStream(f).pipe(res);
  });
  await new Promise((r) => server.listen(0, '127.0.0.1', r));
  const feed = `http://127.0.0.1:${server.address().port}/update`;
  try {
    await certs();
    install();
    const old = plistVersion();
    console.log(`old ${old}, new ${next}, feed ${feed}`);

    // 0. a feed whose signature doesn't check out: refused, offered as a download from GitHub, nothing staged
    badSig = true;
    const data0 = path.join(tmp, 'data0');
    launch(data0, feed);
    let run = await page();
    const refused = await until(() => run('return document.querySelector(".update")?.textContent ?? ""').then((t) => /signature/.test(t) && t), 60000);
    check('a bad feed signature is refused with the Download button', !!refused && refused.includes(`Download Ping Floyd ${next}`), refused || '');
    check('a bad feed signature downloads nothing', !fs.existsSync(STAGED) && !fs.existsSync(path.join(data0, 'update', 'update.dmg')));
    run.close();
    await quitAll();
    badSig = false;

    // 1. a good update
    const data1 = path.join(tmp, 'data1');
    run = await updateOnce(feed, data1);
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
