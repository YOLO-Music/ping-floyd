// One download to a file, for main's installers (mac-update.js, fx-install.js). fetch: Electron's net.fetch in the app
// (it honours the system proxy; Node's fetch doesn't), Node's in tests. Refused past size bytes, then a size, sha512
// (base64, electron-builder's) or sha256 (hex) mismatch. onProgress(percent) when the size is known. A download with no
// new bytes for idleMs is abandoned (else a stalled connection showed "Downloading…" for ever).
'use strict';
const fs = require('fs');
const crypto = require('crypto');
const { pipeline } = require('stream/promises');

async function download(url, file, { size, sha512, sha256, onProgress = () => {}, fetch: get = fetch, idleMs = 60000 } = {}) {
  const ctl = new AbortController();
  let timer;
  const idle = () => { clearTimeout(timer); timer = setTimeout(() => ctl.abort(), idleMs); };
  const hash = sha512 ? crypto.createHash('sha512') : sha256 ? crypto.createHash('sha256') : null;
  let got = 0, shown = -1, out;
  idle();
  try {
    const res = await get(url, { signal: ctl.signal });
    if (!res.ok) throw new Error(`download failed (HTTP ${res.status})`);
    await pipeline(res.body, async function* count(chunks) {
      for await (const c of chunks) {
        idle();
        got += c.length;
        if (size && got > size) throw new Error('the download is bigger than expected');
        hash?.update(c);
        const pct = size ? Math.floor((got / size) * 100) : -1;
        if (pct !== shown) onProgress(shown = pct);
        yield c;
      }
    }, out = fs.createWriteStream(file));
  } catch (e) {
    throw ctl.signal.aborted ? new Error('the download stalled') : e;
  } finally {
    clearTimeout(timer);
    // a failed pipeline may reject before the file is even open: its late open would recreate it inside the caller's
    // cleanup (seen on CI: .pf-fx-tmp/download left beside the user's VST3 folder)
    if (out && !out.closed) await new Promise((r) => out.once('close', r));
  }
  if (size && got !== size) throw new Error('the download is smaller than expected');
  if (hash && hash.digest(sha512 ? 'base64' : 'hex') !== (sha512 ?? sha256)) throw new Error('the download doesn\'t match its checksum');
}

module.exports = { download };
