// A jam take or file to the room's Google Drive (server/drive.js startUpload): PUT to the resumable session URL the room
// handed out, 5 MiB at a time (a multiple of Google's 256 KiB), no Google token here. Each answer is 308 with how much
// Google has (Range: bytes=0-N) until the last, which is the file's metadata. Resolves to the Drive file id.
// shortcut: no retry of a failed piece (Google lets one resume from its Range); the take stays on disk to try again.
const PIECE = 5 * 2 ** 20;

async function driveUpload(url, bytes, { fetch: get = fetch } = {}) {
  const total = bytes.length;
  for (let at = 0; ;) {
    const end = Math.min(at + PIECE, total);
    const res = await get(url, { method: 'PUT', body: bytes.subarray(at, end), headers: { 'Content-Range': `bytes ${at}-${end - 1}/${total}` } });
    if (res.status === 308) { // more to send: Google says up to where it has it
      const has = res.headers.get('Range')?.match(/bytes=0-(\d+)/)?.[1];
      at = has === undefined ? 0 : Number(has) + 1;
      if (at >= total) throw new Error('Google Drive has the whole file but gave no id.');
      continue;
    }
    const body = await res.json().catch(() => ({}));
    if (!res.ok || typeof body.id !== 'string') throw new Error(`Google Drive refused the upload (${res.status}).`);
    return body.id;
  }
}

module.exports = { driveUpload, PIECE };
