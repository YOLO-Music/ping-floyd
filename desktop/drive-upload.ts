// A jam take or file to the room's Google Drive (server/drive.ts startUpload): PUT to the resumable session URL the room
// handed out, 5 MiB at a time (a multiple of Google's 256 KiB) read from the file on disk, no Google token here. Each
// answer is 308 with how much Google has (Range: bytes=0-N) until the last, which is the file's metadata. Resolves to the
// Drive file id.
// shortcut: no retry of a failed piece (Google lets one resume from its Range); the take stays on disk to try again.
import fs from 'fs';
const PIECE = 5 * 2 ** 20;

async function driveUpload(url: string, file: string, { fetch: get = fetch }: { fetch?: (url: string, init: RequestInit) => Promise<Response> } = {}) {
  const handle = await fs.promises.open(file, 'r');
  try {
    const total = (await handle.stat()).size,
      buf = Buffer.alloc(Math.min(PIECE, total));
    for (let at = 0; ;) {
      const { bytesRead } = await handle.read(buf, 0, Math.min(PIECE, total - at), at);
      const res = await get(url, { method: 'PUT', body: buf.subarray(0, bytesRead), headers: { 'Content-Range': `bytes ${at}-${at + bytesRead - 1}/${total}` } });
      if (res.status === 308) {
        // more to send: Google says up to where it has it
        const has = res.headers.get('Range')?.match(/bytes=0-(\d+)/)?.[1];
        at = has === undefined ? 0 : Number(has) + 1;
        if (at >= total) throw new Error('Google Drive has the whole file but gave no id.');
        continue;
      }
      const body = await res.json().catch(() => ({}));
      if (!res.ok || typeof body.id !== 'string') throw new Error(`Google Drive refused the upload (${res.status}).`);
      return body.id;
    }
  } finally {
    await handle.close();
  }
}

export { driveUpload, PIECE };
