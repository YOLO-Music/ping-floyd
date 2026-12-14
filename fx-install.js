// Install free effects: pinned open-source VST3 releases, downloaded from their makers' GitHub releases (URL, size and
// SHA-256 hard-coded here, never taken from the page), unpacked into the per-user VST3 folder (no admin), where
// pf-host --scan finds them. Bundles already in either VST3 folder are left alone. Windows: zips (the system's tar; an
// archive with an unsafe path or a link is refused whole). macOS: a zip, or a dmg holding a pkg (hdiutil attach,
// pkgutil --expand-full: no admin, nothing runs the maker's installer). Only the wanted .vst3 bundles are kept.
// Not here: BYOD and ChowTapeModel on Windows (admin-only Inno Setup installers) and Airwindows Consolidated (its
// release assets are rebuilt under new names every few days, so nothing to pin): the page links to their sites.
'use strict';
const fs = require('fs');
const os = require('os');
const path = require('path');
const crypto = require('crypto');
const { pipeline } = require('stream/promises');
const { execFile } = require('child_process');

const GH = 'https://github.com';
const DRAGONFLY = ['DragonflyHallReverb', 'DragonflyRoomReverb', 'DragonflyPlateReverb', 'DragonflyEarlyReflections'];
const FREE_FX = {
  win32: [
    { name: 'Dragonfly Reverb', bundles: DRAGONFLY, size: 22447365, url: `${GH}/michaelwillis/dragonfly-reverb/releases/download/3.2.10/dragonfly-reverb-3.2.10-win64.zip`,
      sha256: 'ca5f35f9dcd9a33f06490d3c92f04061a1a798cb81257d5ca5851bdda0824c66' },
    { name: 'Surge XT Effects', bundles: ['Surge XT Effects'], size: 49093875, url: `${GH}/surge-synthesizer/releases-xt/releases/download/1.3.4/surge-xt-win64-1.3.4-pluginsonly.zip`,
      sha256: '564e162c560af07ad4ed47fe1bfcd827cf97a575de30d06c48249aad2e7c35e6' },
  ],
  darwin: [
    { name: 'Dragonfly Reverb', bundles: DRAGONFLY, size: 24954281, url: `${GH}/michaelwillis/dragonfly-reverb/releases/download/3.2.10/dragonfly-reverb-3.2.10-macos-universal.dmg`,
      sha256: 'e0b854b92a4e51ce5851320fb1a9f91ab1a4309f997de070e175b3e5cab4adaf' },
    { name: 'BYOD', bundles: ['BYOD'], size: 89127908, url: `${GH}/Chowdhury-DSP/BYOD/releases/download/v1.3.0/BYOD-Mac-1.3.0.dmg`,
      sha256: '997a0508b00a583d8563eb0e330c7e318fe43e7f4f3b06ba3d389221aeb7254a' },
    { name: 'ChowTapeModel', bundles: ['CHOWTapeModel'], size: 28745196, url: `${GH}/jatinchowdhury18/AnalogTapeModel/releases/download/v2.11.4/ChowTapeModel-Mac-2.11.4.dmg`,
      sha256: '9b37e2b6cb6c0a839ee9c65e1a958834ca647b3edfc4bd144115c483b4d64f82' },
    { name: 'Surge XT Effects', bundles: ['Surge XT Effects'], size: 186958216, url: `${GH}/surge-synthesizer/releases-xt/releases/download/1.3.4/surge-xt-macos-1.3.4-pluginsonly.zip`,
      sha256: '37d8d809693adc86587b7bc75a2384fc4e905f259aa9b9a21777749d36fbf8aa' },
  ],
};

// JUCE's VST3 search path (pf-host --scan): the per-user folder we install into, and the system one we only look in
function vst3Dirs() {
  if (process.platform === 'win32') {
    return { target: path.join(process.env.LOCALAPPDATA, 'Programs', 'Common', 'VST3'),
      existing: [path.join(process.env.CommonProgramFiles || 'C:\\Program Files\\Common Files', 'VST3')] };
  }
  return { target: path.join(os.homedir(), 'Library', 'Audio', 'Plug-Ins', 'VST3'), existing: ['/Library/Audio/Plug-Ins/VST3'] };
}

const run = (cmd, args) => new Promise((resolve, reject) => execFile(cmd, args, { timeout: 300000, maxBuffer: 64 << 20 },
  (e, out, err) => (e ? reject(new Error(`${cmd}: ${(err || e.message).trim()}`)) : resolve(out))));

async function download(item, file, progress) {
  const res = await fetch(item.url);
  if (!res.ok) throw new Error(`download failed (HTTP ${res.status})`);
  const hash = crypto.createHash('sha256');
  let got = 0, shown = -1;
  const out = fs.createWriteStream(file);
  try {
    await pipeline(res.body, async function* count(chunks) {
      for await (const c of chunks) {
        if ((got += c.length) > item.size) throw new Error('the download is bigger than expected');
        hash.update(c);
        const pct = Math.floor((got / item.size) * 100);
        if (pct !== shown) progress(`Downloading ${item.name}… ${shown = pct}%`);
        yield c;
      }
    }, out);
  } finally {
    // a failed pipeline may reject before the file is even open: its late open would recreate it inside clean()'s rmSync,
    // leaving .pf-fx-tmp/download beside the user's VST3 folder (seen on CI)
    if (!out.closed) await new Promise((r) => out.once('close', r));
  }
  if (hash.digest('hex') !== item.sha256) throw new Error('the download doesn\'t match its checksum');
}

// The system's bsdtar (Windows 10 1803+ and macOS ship it) unpacks the zip. Refused whole: a name with .., an absolute
// path or a drive (bsdtar would refuse .. but only strip the others), anything bsdtar itself refuses (exit code), a link.
const TAR = process.platform === 'win32' ? path.join(process.env.SystemRoot || 'C:\\Windows', 'System32', 'tar.exe') : '/usr/bin/tar';
async function untar(file, x) {
  for (const name of (await run(TAR, ['-tf', file])).split(/\r?\n/).filter(Boolean)) {
    if (/^[/\\]|^[a-z]:|[\\:]/i.test(name) || name.split('/').includes('..')) throw new Error(`an unsafe path in the archive: ${name}`);
  }
  fs.mkdirSync(x);
  await run(TAR, ['-xf', file, '-C', x]);
  noLinks(x);
}
function noLinks(dir) {
  for (const rel of fs.readdirSync(dir, { recursive: true })) {
    if (fs.lstatSync(path.join(dir, rel)).isSymbolicLink()) throw new Error(`a link in the archive: ${rel}`);
  }
}

// macOS: the dmg's pkg expanded into x (its payload as files, no scripts run)
async function fromDmg(dmg, x, work) {
  const mnt = path.join(work, 'mnt');
  fs.mkdirSync(mnt);
  await run('hdiutil', ['attach', '-nobrowse', '-readonly', '-noautoopen', '-mountpoint', mnt, dmg]);
  try {
    const pkg = fs.readdirSync(mnt).find((f) => f.endsWith('.pkg'));
    if (!pkg) throw new Error('no installer package in the disk image');
    await run('pkgutil', ['--expand-full', path.join(mnt, pkg), x]);
  } finally { await run('hdiutil', ['detach', mnt, '-force']).catch(() => {}); }
}

// The wanted bundles (<name>.vst3, wherever they sit in x, not inside another bundle), link-free, moved into dest. The
// first copy wins (BYOD's pkg holds BYOD.vst3 twice).
function pick(x, wanted, dest) {
  const names = wanted.map((w) => `${w}.vst3`);
  for (const rel of fs.readdirSync(x, { recursive: true })) {
    if (!names.includes(path.basename(rel)) || path.dirname(rel).includes('.vst3') || fs.existsSync(path.join(dest, path.basename(rel)))
      || !fs.lstatSync(path.join(x, rel)).isDirectory()) continue;
    noLinks(path.join(x, rel));
    fs.renameSync(path.join(x, rel), path.join(dest, path.basename(rel)));
  }
}

// a dmg left mounted (a quit or crash mid-install) would make the folder undeletable (EROFS)
async function clean(work) {
  if (process.platform === 'darwin') await run('hdiutil', ['detach', path.join(work, 'mnt'), '-force']).catch(() => {});
  fs.rmSync(work, { recursive: true, force: true, maxRetries: 5 }); // Windows: a file a moment from closed (a cut download), antivirus
}

// Installs what's missing; returns { installed, skipped, failed } (names; failed: "name: why"). progress(text) as it goes.
// Tests pass their own items, target and existing folders.
async function install({ items = FREE_FX[process.platform] ?? [], target, existing, progress = () => {} } = {}) {
  if (!target) ({ target, existing } = vst3Dirs());
  const installed = [], skipped = [], failed = [];
  let work;
  for (const item of items) {
    const missing = item.bundles.filter((b) => ![target, ...existing].some((d) => fs.existsSync(path.join(d, `${b}.vst3`))));
    if (!missing.length) { skipped.push(item.name); continue; }
    try {
      // beside the real VST3 folder (a junction may put it on another drive): not scanned, and a rename away
      fs.mkdirSync(target, { recursive: true });
      work ??= path.join(path.dirname(fs.realpathSync(target)), '.pf-fx-tmp');
      await clean(work);
      const out = path.join(work, 'out'), x = path.join(work, 'x'), file = path.join(work, 'download');
      fs.mkdirSync(out, { recursive: true });
      await download(item, file, progress);
      progress(`Installing ${item.name}…`);
      if (item.url.endsWith('.dmg')) await fromDmg(file, x, work);
      else await untar(file, x);
      pick(x, missing, out);
      for (const b of missing) if (!fs.existsSync(path.join(out, `${b}.vst3`))) throw new Error(`${b} wasn't in the download`);
      // macOS checks quarantined code when it's loaded; a plain download isn't quarantined, but be sure
      if (process.platform === 'darwin') await run('xattr', ['-dr', 'com.apple.quarantine', out]).catch(() => {});
      for (const b of missing) fs.renameSync(path.join(out, `${b}.vst3`), path.join(target, `${b}.vst3`));
      installed.push(item.name);
    } catch (e) {
      failed.push(`${item.name}: ${e.message}`);
    } finally {
      if (work) await clean(work).catch(() => {}); // the next item's clean says why, if it fails again
    }
  }
  return { installed, skipped, failed };
}

module.exports = { install, FREE_FX };
