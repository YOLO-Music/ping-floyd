// Takes on this device until the room has them (IndexedDB): the take's facts in `takes`, its sound in `chunks` as it
// is recorded, so a closed page or a failed upload loses at most the last quarter second.
let db = null;
const done = (r) => new Promise((ok, no) => ((r.onsuccess = () => ok(r.result)), (r.onerror = () => no(r.error))));

function open() {
  return (db ??= new Promise((ok, no) => {
    const r = indexedDB.open('pf-takes', 1);
    r.onupgradeneeded = () => {
      r.result.createObjectStore('takes', { keyPath: 'id' });
      r.result.createObjectStore('chunks', { keyPath: ['id', 'n'] });
    };
    r.onsuccess = () => ok(r.result);
    r.onerror = () => ((db = null), no(r.error));
  }));
}
const run = async (names, mode, f) => {
  const t = (await open()).transaction(names, mode);
  const out = f(t);
  await new Promise((ok, no) => ((t.oncomplete = ok), (t.onerror = t.onabort = () => no(t.error))));
  return out;
};
const all = (id) => IDBKeyRange.bound([id, 0], [id, Infinity]);

export const putTake = (take) => run('takes', 'readwrite', (t) => void t.objectStore('takes').put(take));
export const putChunk = (id, n, pcm) => run('chunks', 'readwrite', (t) => void t.objectStore('chunks').put({ id, n, pcm }));
export const takes = async () => done((await open()).transaction('takes').objectStore('takes').getAll());
export const chunks = async (id) => (await done((await open()).transaction('chunks').objectStore('chunks').getAll(all(id)))).map((c) => c.pcm);
export const dropTake = (id) => run(['takes', 'chunks'], 'readwrite', (t) => (t.objectStore('takes').delete(id), void t.objectStore('chunks').delete(all(id))));

/** The samples as a mono 24-bit WAV at `rate`. */
export function wav(pcm, rate) {
  const frames = pcm.reduce((a, c) => a + c.length, 0);
  const out = new Uint8Array(44 + frames * 3);
  const v = new DataView(out.buffer);
  const text = (at, s) => [...s].forEach((c, i) => (out[at + i] = c.charCodeAt(0)));
  text(0, 'RIFF');
  v.setUint32(4, out.length - 8, true);
  text(8, 'WAVEfmt ');
  [16, 1 | (1 << 16), rate, rate * 3, 3 | (24 << 16)].forEach((n, i) => v.setUint32(16 + i * 4, n, true));
  text(36, 'data');
  v.setUint32(40, frames * 3, true);
  let at = 44;
  for (const c of pcm)
    for (const x of c) {
      const s = Math.round(Math.max(-1, Math.min(1, x || 0)) * 8388607);
      out[at++] = s & 255;
      out[at++] = (s >> 8) & 255;
      out[at++] = (s >> 16) & 255;
    }
  return new Blob([out], { type: 'audio/wav' });
}
