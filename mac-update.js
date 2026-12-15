// macOS in-app updates (main.js checkForUpdates). The app isn't signed by Apple's Developer ID (ad-hoc, or the release's
// self-signed certificate: scripts/mac-sign.js), which Squirrel.Mac (electron-updater) refuses, and a dmg a browser
// downloads is quarantined, so Gatekeeper blocked every new version. Instead main downloads the dmg itself (no quarantine), checks its size and sha512 from latest-mac.yml, copies the app out of it into
// <folder>/.pf-update/ beside the running app (same volume: the swap is two renames) and checks the copy. On quit a
// detached shell waits for us to exit, swaps the bundles (rolling back on any failure) and relaunches. Every path and URL
// is main's own; commands get argument arrays, never a string with a path in it.
'use strict';
const fs = require('fs');
const path = require('path');
const crypto = require('crypto');
const { pipeline } = require('stream/promises');
const { execFile, spawn } = require('child_process');

// latest-mac.yml (electron-builder): version, then per dmg "- url", "sha512" (base64), "size". The dmg for this arch,
// by its exact name, or null. shortcut: reads electron-builder's layout, not any YAML; checked against v0.2.34's file.
function parseFeed(text, arch) {
  const version = String(text).match(/^version: *['"]?(\d+\.\d+\.\d+)['"]? *$/m)?.[1];
  const files = [...String(text).matchAll(/^ *- url: *(\S+)\r?\n *sha512: *(\S+)\r?\n *size: *(\d+) *$/gm)]
    .map(([, url, sha512, size]) => ({ url, sha512, size: Number(size) }));
  const file = version && files.find((f) => f.url === `PingFloyd-${version}-mac-${arch}.dmg`);
  return file ? { version, ...file } : null;
}

// a newer than b (x.y.z): never a downgrade, as electron-updater
const newer = (a, b) => {
  const x = a.split('.').map(Number), y = b.split('.').map(Number);
  for (let i = 0; i < 3; i++) if (x[i] !== y[i]) return x[i] > y[i];
  return false;
};

// Why this copy can't update itself (then the page offers the dmg), or null
function whyNot(app) {
  if (!app.endsWith('.app')) return 'Ping Floyd isn\'t running from its app.';
  if (app.includes('/AppTranslocation/')) return 'Move Ping Floyd to your Applications folder to update in the app.';
  try { // the swap renames the bundle (a new parent: it needs write access to itself too) inside its folder
    fs.accessSync(path.dirname(app), fs.constants.W_OK);
    fs.accessSync(app, fs.constants.W_OK);
  } catch { return 'Ping Floyd\'s folder isn\'t writable (or it runs from the disk image).'; }
  return null;
}

const paths = (app) => {
  const dir = path.join(path.dirname(app), '.pf-update');
  return { dir, next: path.join(dir, path.basename(app)), old: path.join(dir, 'old.app') };
};

const run = (cmd, args) => new Promise((resolve, reject) => execFile(cmd, args, { timeout: 300000 },
  (e, out, err) => (e ? reject(new Error(`${path.basename(cmd)}: ${(err || e.message).trim()}`)) : resolve(out))));

// To file, refused past size bytes; then the size and sha512 must match. progress(percent). A download with nothing
// new for idleMs is abandoned (else a stalled connection showed "Downloading…" until the next launch).
async function download(fetchFn, url, file, { size, sha512 }, progress = () => {}, idleMs = 60000) {
  const ctl = new AbortController();
  let timer;
  const idle = () => { clearTimeout(timer); timer = setTimeout(() => ctl.abort(), idleMs); };
  const hash = crypto.createHash('sha512');
  let got = 0, shown = -1, out;
  idle();
  try {
    const res = await fetchFn(url, { signal: ctl.signal });
    if (!res.ok) throw new Error(`download failed (HTTP ${res.status})`);
    await pipeline(res.body, async function* count(chunks) {
      for await (const c of chunks) {
        idle();
        if ((got += c.length) > size) throw new Error('the download is bigger than expected');
        hash.update(c);
        const pct = Math.floor((got / size) * 100);
        if (pct !== shown) progress(shown = pct);
        yield c;
      }
    }, out = fs.createWriteStream(file));
  } catch (e) {
    throw ctl.signal.aborted ? new Error('the download stalled') : e;
  } finally {
    clearTimeout(timer);
    if (out && !out.closed) await new Promise((r) => out.once('close', r)); // as fx-install.js: a late open would outlive the cleanup
  }
  if (got !== size) throw new Error('the download is smaller than expected');
  if (hash.digest('base64') !== sha512) throw new Error('the download doesn\'t match its checksum');
}

// app's designated requirement if it names a certificate (scripts/mac-sign.js), null if ad-hoc (its own cdhash, which no
// other build meets: an ad-hoc app still updates to the first certificate-signed one). Anything else throws, so an
// unreadable signature never skips the certificate check.
async function signer(app) {
  const out = await run('codesign', ['-d', '-r-', app]);
  const dr = out.match(/^designated => (.*\bcertificate leaf = H"[0-9a-f]{40}".*)$/m)?.[1];
  if (dr) return dr;
  if (/^(# )?designated => cdhash H"/m.test(out)) return null;
  throw new Error(`codesign: the running app has neither a certificate nor an ad-hoc requirement: ${out.trim()}`);
}

// The dmg's app copied (ditto) to .pf-update/<name>.app, then checked: signature, version, pf-host
async function stage(dmg, work, app, version) {
  const { dir, next } = paths(app), mnt = path.join(work, 'mnt');
  fs.mkdirSync(mnt, { recursive: true });
  fs.mkdirSync(dir, { recursive: true });
  await run('hdiutil', ['attach', '-nobrowse', '-readonly', '-noautoopen', '-mountpoint', mnt, dmg]);
  try {
    const name = fs.readdirSync(mnt).find((f) => f.endsWith('.app') && fs.lstatSync(path.join(mnt, f)).isDirectory());
    if (!name) throw new Error('no app in the disk image');
    await run('ditto', [path.join(mnt, name), next]);
  } finally { await run('hdiutil', ['detach', mnt, '-force']).catch(() => {}); }
  await run('xattr', ['-dr', 'com.apple.quarantine', next]).catch(() => {}); // a Node download isn't quarantined: be sure
  const dr = await signer(app); // a certificate-signed app takes only an update signed by the same certificate
  await run('codesign', ['--verify', '--deep', '--strict', ...(dr ? [`-R=${dr}`] : []), next]);
  const v = (await run('/usr/libexec/PlistBuddy', ['-c', 'Print :CFBundleShortVersionString', path.join(next, 'Contents', 'Info.plist')])).trim();
  if (v !== version) throw new Error(`the new app is ${v}, not ${version}`);
  fs.accessSync(path.join(next, 'Contents', 'Resources', 'pf-host'), fs.constants.X_OK);
}

// Detach first: a dmg left mounted (a quit mid-update) would make the folder undeletable (EROFS), as in fx-install.js
async function clean(work, app) {
  if (process.platform === 'darwin') await run('hdiutil', ['detach', path.join(work, 'mnt'), '-force']).catch(() => {});
  fs.rmSync(work, { recursive: true, force: true, maxRetries: 5 });
  if (app) fs.rmSync(paths(app).dir, { recursive: true, force: true });
}

// Download, verify and stage feed's dmg (from url) for app, in work (a folder of our own). Cleans up on any failure.
async function prepare({ fetch: fetchFn, url, feed, work, app, progress }) {
  await clean(work, app);
  try {
    fs.mkdirSync(work, { recursive: true });
    const dmg = path.join(work, 'update.dmg');
    await download(fetchFn, url, dmg, feed, progress);
    await stage(dmg, work, app, feed.version);
  } catch (e) {
    await clean(work, app).catch(() => {});
    throw e;
  }
  await clean(work); // the dmg and mount: only the staged app stays
}

// $1 our pid, $2 the app, $3 the staged app, $4 where the old one goes, $5 1 = relaunch, $6 the new version, $7 the file
// that records a failed version (main then offers the dmg instead of looping), then the relaunch's arguments.
// A folder in the way of a rename is never moved into ([ ! -e ]); any failure puts the old bundle back. Once it starts
// moving bundles, signals are ignored: killed between the renames would leave no app.
const SWAP = `pid=$1 app=$2 new=$3 old=$4 again=$5 version=$6 failed=$7; shift 7
while kill -0 "$pid" 2>/dev/null; do sleep 0.2; done
trap '' HUP INT TERM
echo "$(date) installing $new"
rm -rf "$old"
if [ ! -e "$old" ] && mv "$app" "$old"; then
  if [ ! -e "$app" ] && mv "$new" "$app" && codesign --verify --deep --strict "$app"; then
    rm -rf "$old"; rmdir "\${old%/*}" 2>/dev/null; echo "$(date) installed"
    [ "$again" = 0 ] || open "$app" --args "$@"
    exit 0
  fi
  echo "$(date) failed: rolling back"
  { rm -rf "$app" && mv "$old" "$app" && echo "$(date) rolled back"; } || echo "$(date) rollback failed: the old app is at $old"
fi
echo "$version" > "$failed"
[ "$again" = 0 ] || open "$app" --args "$@"
exit 1`;

// Called as we quit with an update staged. args: relaunch with these (Restart to update), or null (a plain quit).
function install(app, args, log, version, failed) {
  const { next, old } = paths(app);
  const out = fs.openSync(log, 'a');
  spawn('/bin/sh', ['-c', SWAP, 'pf-update', String(process.pid), app, next, old, args ? '1' : '0', version, failed, ...(args ?? [])],
    { detached: true, stdio: ['ignore', out, out] }).unref();
  fs.closeSync(out);
}

module.exports = { parseFeed, newer, whyNot, download, prepare, install, clean, paths, signer, SWAP };
