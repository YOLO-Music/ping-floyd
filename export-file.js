// The jam room's Export, main's side (main.js jamFiles export/exportDir): the WAV writer, the MP3 encoder
// (renderer/mp3.js) in a worker thread, file names and never overwriting. No Electron here: export-file.test.js.
const fs = require('fs');
const path = require('path');
const { Worker } = require('worker_threads');

const RATE = 48000;
const FORMATS = { wav24: 'wav', wav16: 'wav', 'mp3-320': 'mp3', 'mp3-192': 'mp3' };
const MAX = RATE * 60 * 30; // 30 min a file (stereo float32: ~690 MB in memory)

// The page's {format, channels} checked at the trust boundary: 1-2 Float32Arrays of one length, 1..MAX samples
function checkAudio(format, channels) {
  if (!Object.hasOwn(FORMATS, format)) throw new Error('No such export format.');
  if (!Array.isArray(channels) || channels.length < 1 || channels.length > 2 || !channels.every((c) => c instanceof Float32Array)) throw new Error('Export needs 1 or 2 channels of audio.');
  const n = channels[0].length;
  if (n < 1 || n > MAX || channels.some((c) => c.length !== n)) throw new Error('Export is empty, longer than 30 minutes, or its channels differ.');
}
// At most ±1 (no normalising), NaN as silence
function clamp(channels) {
  for (const c of channels) for (let i = 0; i < c.length; i++) c[i] = Math.max(-1, Math.min(1, c[i] || 0));
}

// A PCM WAV (the 44-byte header), 16-bit with TPDF dither (±1 LSB triangular) or 24-bit, interleaved, 48 kHz
function wavBytes(channels, bits, rand = Math.random) {
  const ch = channels.length, n = channels[0].length, bytes = bits / 8, size = n * ch * bytes, b = Buffer.alloc(44 + size);
  b.write('RIFF', 0); b.writeUInt32LE(36 + size, 4); b.write('WAVEfmt ', 8); b.writeUInt32LE(16, 16);
  b.writeUInt16LE(1, 20); b.writeUInt16LE(ch, 22); b.writeUInt32LE(RATE, 24); b.writeUInt32LE(RATE * ch * bytes, 28);
  b.writeUInt16LE(ch * bytes, 32); b.writeUInt16LE(bits, 34); b.write('data', 36); b.writeUInt32LE(size, 40);
  const top = 2 ** (bits - 1) - 1;
  for (let i = 0, o = 44; i < n; i++) {
    for (let k = 0; k < ch; k++, o += bytes) {
      const x = Math.max(-1, Math.min(1, channels[k][i] || 0)) * top;
      const v = Math.max(-top - 1, Math.min(top, Math.round(bits === 16 ? x + rand() - rand() : x)));
      if (bits === 16) b.writeInt16LE(v, o); else b.writeIntLE(v, o, 3);
    }
  }
  return b;
}

// renderer/mp3.js in a worker thread (main's event loop stays free). Its source goes in as eval code: a worker can't
// read the packaged app's asar. The channels' buffers are moved there, not copied. onProgress(0..1).
function mp3Bytes(channels, kbps, onProgress) {
  const src = fs.readFileSync(path.join(__dirname, 'renderer', 'mp3.js'), 'utf8');
  const code = `${src}\n;{ const { parentPort: port, workerData: d } = require('worker_threads');
    const out = encodeMp3(d.channels, ${RATE}, d.kbps, (p) => port.postMessage({ p }));
    port.postMessage({ out }, [out.buffer]); }`;
  return new Promise((resolve, reject) => {
    const w = new Worker(code, { eval: true, workerData: { channels, kbps }, transferList: [...new Set(channels.map((c) => c.buffer))] });
    w.on('message', (m) => (m.out ? resolve(Buffer.from(m.out.buffer, m.out.byteOffset, m.out.byteLength)) : onProgress?.(m.p)));
    w.on('error', reject);
    w.on('exit', (code) => reject(new Error(`The MP3 encoder stopped (${code}).`))); // after resolve: ignored
  });
}

// mp3.js would normalise a peak over 1: clamped first, as the WAV writer does (the page says "Export clipped")
function encode(format, channels, onProgress) {
  if (format.startsWith('wav')) return Promise.resolve(wavBytes(channels, format === 'wav16' ? 16 : 24));
  clamp(channels);
  return mp3Bytes(channels, Number(format.slice(4)), onProgress);
}

// A file name from the page's text: no / \ : * ? " < > | or control characters, no leading/trailing dots or spaces
// (Windows drops them), not a Windows device name, at most 80 characters
function safeName(name) {
  let s = String(name ?? '').replace(/[/\\:*?"<>|\x00-\x1f\x7f]/g, '_').slice(0, 80).replace(/^[.\s]+|[.\s]+$/g, '');
  if (/^(con|prn|aux|nul|com\d|lpt\d)$/i.test(s)) s = `_${s}`;
  return s || 'Song';
}
// Writes `bytes` as dir/<base>.<ext>, never over a file: "<base> (2).<ext>"… (wx: created only if absent). Its path.
async function writeNew(dir, base, ext, bytes) {
  for (let i = 1; i < 1000; i++) {
    const file = path.join(dir, `${base}${i > 1 ? ` (${i})` : ''}.${ext}`);
    try { await fs.promises.writeFile(file, bytes, { flag: 'wx' }); return file; } catch (e) {
      if (e.code === 'EEXIST') continue;
      await fs.promises.rm(file, { force: true }).catch(() => {}); // ours, cut short (a full disk); wx never opened another's
      throw e;
    }
  }
  throw new Error('Too many files with that name.');
}

module.exports = { FORMATS, MAX, checkAudio, clamp, wavBytes, mp3Bytes, encode, safeName, writeNew };
