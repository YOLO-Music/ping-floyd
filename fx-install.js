// Install free effects: pinned open-source VST3 releases, downloaded from their makers' GitHub releases (URL, size and
// SHA-256 hard-coded here, never taken from the page), unpacked into the per-user VST3 folder (no admin), where
// pf-host --scan finds them. Bundles already in either VST3 folder are left alone. Windows: zips, read here (only the
// wanted .vst3 bundles; an archive with an unsafe path or a link is refused whole). macOS: a zip, or a dmg holding a pkg
// (hdiutil attach, pkgutil --expand-full, ditto: no admin, nothing runs the maker's installer).
// Not here: BYOD and ChowTapeModel on Windows (admin-only Inno Setup installers) and Airwindows Consolidated (its
// release assets are rebuilt under new names every few days, so nothing to pin): the page links to their sites.
'use strict';
const fs = require('fs');
const os = require('os');
const path = require('path');
const crypto = require('crypto');
const zlib = require('zlib');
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

const run = (cmd, args) => new Promise((resolve, reject) => execFile(cmd, args, { timeout: 300000 },
  (e, out, err) => (e ? reject(new Error(`${cmd}: ${(err || e.message).trim()}`)) : resolve(out))));

async function download(item, file, progress) {
  const res = await fetch(item.url);
  if (!res.ok) throw new Error(`download failed (HTTP ${res.status})`);
  const hash = crypto.createHash('sha256');
  let got = 0, shown = -1;
  await pipeline(res.body, async function* count(chunks) {
    for await (const c of chunks) {
      if ((got += c.length) > item.size) throw new Error('the download is bigger than expected');
      hash.update(c);
      const pct = Math.floor((got / item.size) * 100);
      if (pct !== shown) progress(`Downloading ${item.name}… ${shown = pct}%`);
      yield c;
    }
  }, fs.createWriteStream(file));
  if (hash.digest('hex') !== item.sha256) throw new Error('the download doesn\'t match its checksum');
}

// The wanted bundles (<name>.vst3/…, wherever they sit in the archive) into dest. No zip64, encryption or links.
function unzip(file, wanted, dest) {
  const fd = fs.openSync(file, 'r');
  const read = (pos, len) => { const b = Buffer.alloc(len); fs.readSync(fd, b, 0, len, pos); return b; };
  try {
    const size = fs.fstatSync(fd).size, tailAt = Math.max(0, size - 65557), tail = read(tailAt, size - tailAt);
    const end = tail.lastIndexOf(Buffer.from([0x50, 0x4b, 5, 6]));
    if (end < 0) throw new Error('not a zip file');
    const count = tail.readUInt16LE(end + 10), cd = read(tail.readUInt32LE(end + 16), tail.readUInt32LE(end + 12));
    if (count === 0xffff) throw new Error('zip64 isn\'t supported');
    const entries = [];
    for (let p = 0, i = 0; i < count; i++) {
      if (cd.readUInt32LE(p) !== 0x02014b50) throw new Error('a damaged zip file');
      const n = cd.readUInt16LE(p + 28), name = cd.toString('utf8', p + 46, p + 46 + n);
      entries.push({ name, flags: cd.readUInt16LE(p + 8), method: cd.readUInt16LE(p + 10), csize: cd.readUInt32LE(p + 20),
        usize: cd.readUInt32LE(p + 24), mode: cd.readUInt32LE(p + 38) >>> 16, at: cd.readUInt32LE(p + 42) });
      p += 46 + n + cd.readUInt16LE(p + 30) + cd.readUInt16LE(p + 32);
    }
    for (const e of entries) { // the whole archive is refused, not just the bad entry
      if (/^[/\\]|[\\:]|\0/.test(e.name) || e.name.split('/').includes('..')) throw new Error(`an unsafe path in the archive: ${e.name}`);
      if ((e.mode & 0o170000) === 0o120000) throw new Error(`a link in the archive: ${e.name}`);
      if (e.flags & 1) throw new Error('an encrypted zip file');
    }
    for (const e of entries) {
      const parts = e.name.split('/').filter((s) => s && s !== '.'), at = parts.findIndex((s) => s.endsWith('.vst3'));
      if (at < 0 || !wanted.includes(parts[at].slice(0, -5))) continue;
      const out = path.join(dest, ...parts.slice(at));
      if (e.name.endsWith('/')) { fs.mkdirSync(out, { recursive: true }); continue; }
      const local = read(e.at, 30);
      if (local.readUInt32LE(0) !== 0x04034b50) throw new Error('a damaged zip file');
      const data = read(e.at + 30 + local.readUInt16LE(26) + local.readUInt16LE(28), e.csize);
      const body = e.method === 0 ? data : e.method === 8 ? zlib.inflateRawSync(data) : null;
      if (!body || body.length !== e.usize) throw new Error(`can't unpack ${e.name}`);
      fs.mkdirSync(path.dirname(out), { recursive: true });
      fs.writeFileSync(out, body, { mode: e.mode & 0o111 ? 0o755 : 0o644 });
    }
  } finally { fs.closeSync(fd); }
}

// macOS: the dmg's pkg expanded (its payload as files, no scripts run), the wanted bundles copied out with ditto
async function fromDmg(dmg, wanted, dest, work) {
  const mnt = path.join(work, 'mnt'), x = path.join(work, 'pkg');
  fs.mkdirSync(mnt);
  await run('hdiutil', ['attach', '-nobrowse', '-readonly', '-noautoopen', '-mountpoint', mnt, dmg]);
  try {
    const pkg = fs.readdirSync(mnt).find((f) => f.endsWith('.pkg'));
    if (!pkg) throw new Error('no installer package in the disk image');
    await run('pkgutil', ['--expand-full', path.join(mnt, pkg), x]);
  } finally { await run('hdiutil', ['detach', mnt, '-force']).catch(() => {}); }
  const names = wanted.map((w) => `${w}.vst3`);
  for (const rel of fs.readdirSync(x, { recursive: true })) {
    if (!names.includes(path.basename(rel)) || path.dirname(rel).includes('.vst3')) continue; // not inside another bundle
    if (fs.lstatSync(path.join(x, rel)).isDirectory()) await run('ditto', [path.join(x, rel), path.join(dest, path.basename(rel))]);
  }
}

// Installs what's missing; returns { installed, skipped, failed } (names; failed: "name: why"). progress(text) as it goes.
// Tests pass their own items, target and existing folders.
async function install({ items = FREE_FX[process.platform] ?? [], target, existing, progress = () => {} } = {}) {
  if (!target) ({ target, existing } = vst3Dirs());
  const installed = [], skipped = [], failed = [];
  const work = path.join(path.dirname(target), '.pf-fx-tmp'); // beside the VST3 folder: not scanned, and a rename away
  fs.rmSync(work, { recursive: true, force: true });
  for (const item of items) {
    const missing = item.bundles.filter((b) => ![target, ...existing].some((d) => fs.existsSync(path.join(d, `${b}.vst3`))));
    if (!missing.length) { skipped.push(item.name); continue; }
    const out = path.join(work, 'out');
    try {
      fs.mkdirSync(out, { recursive: true });
      const file = path.join(work, 'download');
      await download(item, file, progress);
      progress(`Installing ${item.name}…`);
      if (item.url.endsWith('.dmg')) await fromDmg(file, missing, out, work);
      else unzip(file, missing, out);
      for (const b of missing) if (!fs.existsSync(path.join(out, `${b}.vst3`))) throw new Error(`${b} wasn't in the download`);
      // macOS checks quarantined code when it's loaded; a plain download isn't quarantined, but be sure
      if (process.platform === 'darwin') await run('xattr', ['-dr', 'com.apple.quarantine', out]).catch(() => {});
      fs.mkdirSync(target, { recursive: true });
      for (const b of missing) fs.renameSync(path.join(out, `${b}.vst3`), path.join(target, `${b}.vst3`));
      installed.push(item.name);
    } catch (e) {
      failed.push(`${item.name}: ${e.message}`);
    } finally {
      fs.rmSync(work, { recursive: true, force: true });
    }
  }
  return { installed, skipped, failed };
}

module.exports = { install, FREE_FX, unzip };
