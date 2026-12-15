// One download to a file, and the shell helpers, for main's installers (mac-update.js, fx-install.js). fetch: Electron's net.fetch in the app
// (it honours the system proxy; Node's fetch doesn't), Node's in tests. Refused past size bytes, then a size, sha512
// (base64, electron-builder's) or sha256 (hex) mismatch; both are required. onProgress(percent). A download with no
// new bytes for idleMs is abandoned (else a stalled connection showed "Downloading…" for ever).
'use strict';
const fs = require('fs');
const path = require('path');
const crypto = require('crypto');
const { execFile } = require('child_process');
const { pipeline } = require('stream/promises');

// A command (an argument array, never a string with a path in it) -> its stdout; a failure says the command and its stderr
const run = (cmd, args) =>
  new Promise((resolve, reject) =>
    execFile(cmd, args, { timeout: 300000, maxBuffer: 64 << 20 }, (e, out, err) => (e ? reject(new Error(`${path.basename(cmd)}: ${(err || e.message).trim()}`)) : resolve(out)))
  );

// macOS: dmg attached read-only at <work>/mnt for fn(mnt), detached after whatever happens
async function withDmg(dmg, work, fn) {
  const mnt = path.join(work, 'mnt');
  fs.mkdirSync(mnt, { recursive: true });
  await run('hdiutil', ['attach', '-nobrowse', '-readonly', '-noautoopen', '-mountpoint', mnt, dmg]);
  try {
    return await fn(mnt);
  } finally {
    await run('hdiutil', ['detach', mnt, '-force']).catch(() => {});
  }
}

// A work folder gone. Detach first: a dmg left mounted there (a quit or crash mid-install) would make it undeletable (EROFS).
// Windows: a file a moment from closed (a cut download), antivirus: retried.
async function cleanWork(work) {
  if (process.platform === 'darwin') await run('hdiutil', ['detach', path.join(work, 'mnt'), '-force']).catch(() => {});
  fs.rmSync(work, { recursive: true, force: true, maxRetries: 5 });
}

/** @param {string} url @param {string} file @param {{ size?: number, sha512?: string, sha256?: string, onProgress?: (pct: number) => void, fetch?: typeof fetch, idleMs?: number }} [opts] */
async function download(url, file, { size, sha512, sha256, onProgress = () => {}, fetch: get = fetch, idleMs = 60000 } = {}) {
  if (!size || !(sha512 || sha256)) throw new Error('download: size and hash required'); // never fail open
  const ctl = new AbortController();
  let timer;
  const idle = () => {
    clearTimeout(timer);
    timer = setTimeout(() => ctl.abort(), idleMs);
  };
  const hash = crypto.createHash(sha512 ? 'sha512' : 'sha256');
  let got = 0,
    shown = -1,
    out;
  idle();
  try {
    const res = await get(url, { signal: ctl.signal });
    if (!res.ok) throw new Error(`download failed (HTTP ${res.status})`);
    await pipeline(
      res.body,
      async function* count(chunks) {
        for await (const c of chunks) {
          idle();
          got += c.length;
          if (got > size) throw new Error('the download is bigger than expected');
          hash.update(c);
          const pct = Math.floor((got / size) * 100);
          if (pct !== shown) onProgress((shown = pct));
          yield c;
        }
      },
      (out = fs.createWriteStream(file))
    );
  } catch (e) {
    throw ctl.signal.aborted ? new Error('the download stalled') : e;
  } finally {
    clearTimeout(timer);
    // a failed pipeline may reject before the file is even open: its late open would recreate it inside the caller's
    // cleanup (seen on CI: .pf-fx-tmp/download left beside the user's VST3 folder)
    if (out && !out.closed) await new Promise((r) => out.once('close', r));
  }
  if (got !== size) throw new Error('the download is smaller than expected');
  if (hash.digest(sha512 ? 'base64' : 'hex') !== (sha512 ?? sha256)) throw new Error("the download doesn't match its checksum");
}

module.exports = { download, run, withDmg, cleanWork };
