// The jam room's Export, main's side (jam-files.js jamFiles export/exportDir): the WAV writer and the MP3 encoder
// (renderer/mp3.ts), both in a worker thread, file names and never overwriting. No Electron here: export-file.test.js.
import fs from 'fs';
import path from 'path';
import crypto from 'crypto';
import { Worker } from 'worker_threads';
import { stripTypeScriptTypes } from 'module';

import { JAM } from '../shared/rules.ts';
const { RATE } = JAM; // 48 kHz: the jam room's
const FORMATS: Record<string, 'wav' | 'mp3'> = { wav24: 'wav', wav16: 'wav', 'mp3-320': 'mp3', 'mp3-192': 'mp3' };
const MAX = RATE * 60 * 30; // 30 min a file (stereo float32: ~690 MB in memory)

// The page's {format, channels} checked at the trust boundary: 1-2 Float32Arrays of one length, 1..MAX samples
function checkAudio(format: string, channels: Float32Array[]) {
  if (!Object.hasOwn(FORMATS, format)) throw new Error('No such export format.');
  if (!Array.isArray(channels) || channels.length < 1 || channels.length > 2 || !channels.every((c) => c instanceof Float32Array)) throw new Error('Export needs 1 or 2 channels of audio.');
  const n = channels[0].length;
  if (n < 1 || n > MAX || channels.some((c) => c.length !== n)) throw new Error('Export is empty, longer than 30 minutes, or its channels differ.');
}
// At most ±1 (no normalising: mp3.ts would normalise a peak over 1; the page says "Export clipped"), NaN as silence
function clamp(channels: Float32Array[]) {
  for (const c of channels) for (let i = 0; i < c.length; i++) c[i] = Math.max(-1, Math.min(1, c[i] || 0));
}

// A PCM WAV (the 44-byte header) of clamped channels, 16-bit with TPDF dither (±1 LSB triangular) or 24-bit, interleaved
function wavBytes(channels: Float32Array[], bits: number, rand = Math.random) {
  const ch = channels.length,
    n = channels[0].length,
    bytes = bits / 8,
    size = n * ch * bytes,
    b = Buffer.alloc(44 + size);
  wavHeader(size, ch, bits, RATE).copy(b);
  const top = 2 ** (bits - 1) - 1;
  for (let i = 0, o = 44; i < n; i++) {
    for (let k = 0; k < ch; k++, o += bytes) {
      const x = channels[k][i] * top;
      const v = Math.max(-top - 1, Math.min(top, Math.round(bits === 16 ? x + rand() - rand() : x))); // the dither can pass full scale
      if (bits === 16) b.writeInt16LE(v, o);
      else b.writeIntLE(v, o, 3);
    }
  }
  return b;
}
// A PCM WAV's 44-byte header for `size` bytes of data (also a browser strip's take, jam-files.js recTake: rewritten as it grows)
function wavHeader(size: number, ch: number, bits: number, rate: number) {
  const b = Buffer.alloc(44),
    bytes = bits / 8;
  b.write('RIFF', 0);
  b.writeUInt32LE(36 + size, 4);
  b.write('WAVEfmt ', 8);
  b.writeUInt32LE(16, 16);
  b.writeUInt16LE(1, 20);
  b.writeUInt16LE(ch, 22);
  b.writeUInt32LE(rate, 24);
  b.writeUInt32LE(rate * ch * bytes, 28);
  b.writeUInt16LE(ch * bytes, 32);
  b.writeUInt16LE(bits, 34);
  b.write('data', 36);
  b.writeUInt32LE(size, 40);
  return b;
}

// The file's bytes, made in a worker thread: main's thread forwards pf-host's call PCM, and a 5-minute WAV 16 written
// there stalled it ~0.9 s. clamp, then wavBytes or renderer/mp3.ts; it runs as eval code (a worker can't read the
// packaged app's asar; its types stripped as page-ts.js does), the buffers moved both ways, not copied. onProgress(0..1): the MP3's encoding.
let mp3Src = '';
function encode(format: string, channels: Float32Array[], onProgress?: (p: number) => void) {
  const src = (mp3Src ||= stripTypeScriptTypes(fs.readFileSync(path.join(import.meta.dirname, '../renderer/mp3.ts'), 'utf8')));

  const code = `${src}\n;const RATE = ${RATE};\n${clamp}\n${wavHeader}\n${wavBytes}\n{ const { parentPort: port, workerData: d } = require('worker_threads');
    clamp(d.channels);
    const out = d.format.startsWith('wav') ? wavBytes(d.channels, d.format === 'wav16' ? 16 : 24) : encodeMp3(d.channels, RATE, Number(d.format.slice(4)), (p) => port.postMessage({ p }));
    port.postMessage({ out }, [out.buffer]); }`;
  return new Promise<Buffer>((resolve, reject) => {
    const w = new Worker(code, { eval: true, workerData: { format, channels }, transferList: [...new Set(channels.map((c) => c.buffer as ArrayBuffer))] }); // never a shared buffer: IPC copies
    w.on('message', (m) => (m.out ? resolve(Buffer.from(m.out.buffer, m.out.byteOffset, m.out.byteLength)) : onProgress?.(m.p)));
    w.on('error', reject);
    w.on('exit', (c) => reject(new Error(`The encoder stopped (${c}).`))); // after resolve: ignored
  });
}

// A file name from the page's text: no / \ : * ? " < > | or control characters, no leading/trailing dots or spaces
// (Windows drops them), not a Windows device name, at most 80 characters
function safeName(name: unknown) {
  let s = String(name ?? '')
    .replace(/[/\\:*?"<>|\x00-\x1f\x7f]/g, '_')
    .slice(0, 80)
    .replace(/^[.\s]+|[.\s]+$/g, '');
  if (/^(con|prn|aux|nul|com[\d¹²³]|lpt[\d¹²³]|conin\$|conout\$)(\s*\..*)?$/i.test(s)) s = `_${s}`; // Windows' devices, with any extension
  return s || 'Song';
}
// Writes `bytes` as dir/<base>.<ext>, never over a file: "<base> (2).<ext>"… (wx: created only if absent). Its path.
async function writeNew(dir: string, base: string, ext: string, bytes: Uint8Array) {
  for (let i = 1; i < 1000; i++) {
    const file = path.join(dir, `${base}${i > 1 ? ` (${i})` : ''}.${ext}`);
    try {
      await fs.promises.writeFile(file, bytes, { flag: 'wx' });
      return file;
    } catch (e: any) {
      if (e.code === 'EEXIST') continue;
      await fs.promises.rm(file, { force: true }).catch(() => {}); // ours, cut short (a full disk); wx never opened another's
      throw e;
    }
  }
  throw new Error('Too many files with that name.');
}

// A region dragged out (jam-files.js dragFile): root/<uuid>/<safe name>.<ext>, a folder of its own so the file keeps its
// plain name (another region, or the same one changed, never collides). ext: one main checked (JAM.EXTS, or wav).
const dragTarget = (root: string, name: unknown, ext: string) => path.join(root, crypto.randomUUID(), `${safeName(name)}.${ext}`);

// A disk error as the page may see it: never a path (fs errors name theirs). Our own messages pass as they are.
const PLAIN: Record<string, string> = {
  EPERM: 'the file is busy',
  EBUSY: 'the file is busy',
  EACCES: 'the file is busy',
  ENOENT: 'the file is gone',
  ENOSPC: 'the disk is full',
  EEXIST: 'the file is already there'
};
const PATHLIKE = /[A-Za-z]:[\\/]|\\\\|(^|[\s'"])\/(Users|home|private|var|tmp|Volumes)\//;
// err: whatever was thrown
function fileError(err: any) {
  if (!err?.code && !err?.syscall && !err?.path && !PATHLIKE.test(String(err?.message ?? ''))) return err;
  const code = /^E[A-Z]+$/.test(err?.code ?? '') ? err.code : '';
  return new Error(code ? `${PLAIN[code] ?? 'a file error'} (${code})` : 'a file error');
}

// pf-host's own messages (`no plug-in in <path>`, JUCE's load errors, `can't write <take>`): each path cut to its file name,
// so the player still sees which effect or file failed. shortcut: a message with a later `/` after a path loses the text between.
const fileNames = (text: unknown) => String(text).replace(/(?:[A-Za-z]:[\\/]|\\\\|(?<=^|[\s'"(])\/(?=[^\s/]))(?:[^\\/\n]*[\\/])*/g, '');

export { FORMATS, MAX, checkAudio, clamp, wavBytes, wavHeader, encode, safeName, writeNew, dragTarget, fileError, fileNames };
