// One download to a file, and the shell helpers, for main's installers (mac-update.js, fx-install.js). fetch: Electron's net.fetch in the app
// (it honours the system proxy; Node's fetch doesn't), Node's in tests. Refused past size bytes, then a size, sha512
// (base64, electron-builder's) or sha256 (hex) mismatch; both are required. onProgress(percent). A download with no
// new bytes for idleMs is abandoned (else a stalled connection showed "Downloading…" for ever).
import fs from 'fs';
import path from 'path';
import crypto from 'crypto';
import { execFile } from 'child_process';
import { pipeline } from 'stream/promises';

// A command (an argument array, never a string with a path in it) -> its stdout; a failure says the command and its stderr
const run = (cmd: string, args: string[]) =>
  new Promise<string>((resolve, reject) =>
    execFile(cmd, args, { timeout: 300000, maxBuffer: 64 << 20 }, (e, out, err) => (e ? reject(new Error(`${path.basename(cmd)}: ${(err || e.message).trim()}`)) : resolve(out)))
  );

// macOS: dmg attached read-only at <work>/mnt for fn(mnt), detached after whatever happens
async function withDmg<T>(dmg: string, work: string, fn: (mnt: string) => Promise<T>) {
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
async function cleanWork(work: string) {
  if (process.platform === 'darwin') await run('hdiutil', ['detach', path.join(work, 'mnt'), '-force']).catch(() => {});
  fs.rmSync(work, { recursive: true, force: true, maxRetries: 5 });
}

// fetch: main's net.fetch (the system proxy); tests Node's
type Fetch = (url: string, init: RequestInit) => Promise<Response>;
type Opts = { size?: number; sha512?: string; sha256?: string; onProgress?: (pct: number) => void; fetch?: Fetch; idleMs?: number };
async function download(url: string, file: string, { size, sha512, sha256, onProgress = () => {}, fetch: get = fetch, idleMs = 60000 }: Opts = {}) {
  if (!size || !(sha512 || sha256)) throw new Error('download: size and hash required'); // never fail open
  const ctl = new AbortController();
  let timer: NodeJS.Timeout | undefined;
  const idle = () => {
    clearTimeout(timer);
    timer = setTimeout(() => ctl.abort(), idleMs);
  };
  const hash = crypto.createHash(sha512 ? 'sha512' : 'sha256');
  let got = 0,
    shown = -1,
    out: fs.WriteStream | undefined;
  idle();
  try {
    const res = await get(url, { signal: ctl.signal });
    if (!res.ok) throw new Error(`download failed (HTTP ${res.status})`);
    await pipeline(
      res.body!, // none (a 204): pipeline throws
      async function* count(chunks: AsyncIterable<Uint8Array>) {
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
    if (out && !out.closed) await new Promise<void>((r) => out!.once('close', r));
  }
  if (got !== size) throw new Error('the download is smaller than expected');
  if (hash.digest(sha512 ? 'base64' : 'hex') !== (sha512 ?? sha256)) throw new Error("the download doesn't match its checksum");
}

export { download, run, withDmg, cleanWork };
export type { Fetch };
