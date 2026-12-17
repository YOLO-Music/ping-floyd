// A friend's direct (peer to peer) file to play as it comes. pf-wasm's streamFile opens the file on the sender's data
// channel (a DirectFile: any byte range, on request); the page's service worker (public/sw.js) turns the player's range
// requests for /__pf/direct/<id> into those pulls, so <audio> and <video> take a plain URL, seek and stop reading when
// paused. A sender from before ranges sends the whole file instead (a Blob), and so does a page the worker doesn't control.
import { streamFile, downloadFile, fileKind } from './core.svelte.js';

const files = new Map(); // file id -> its DirectFile
const watchers = new Map(); // file id -> onPull
const MIME = { mp3: 'audio/mpeg', wav: 'audio/wav', wave: 'audio/wav', ogg: 'audio/ogg', oga: 'audio/ogg', opus: 'audio/ogg', flac: 'audio/flac', m4a: 'audio/mp4', aac: 'audio/aac', mp4: 'video/mp4', m4v: 'video/mp4', mov: 'video/quicktime', webm: 'video/webm', mkv: 'video/x-matroska' };

// the worker asks for a window of bytes on a MessagePort; the answer is the bytes or an error
navigator.serviceWorker?.addEventListener('message', async (e) => {
  if (e.data?.type !== 'direct') return;
  const [port] = e.ports;
  const { id, start, end } = e.data;
  try {
    const file = files.get(id);
    const bytes = await file.read(start, end);
    port.postMessage({ bytes }, [bytes.buffer]);
    watchers.get(id)?.(Math.min(100, Math.round((file.pulled / file.size) * 100)));
  } catch (err) {
    port.postMessage({ error: String(err?.message ?? err) });
  }
});

/** Opens `f` ({id, name, size: the card's), sent by member `from`: `{url}` to play from (`onPull(percent)` as bytes are
 * pulled), or `{blob}` of the whole file (`progress(percent)`; a rejection over `maxMb` when the sender can't stream). */
export async function streamDirect(from, f, progress, onPull, maxMb) {
  if (!navigator.serviceWorker?.controller) return { blob: await downloadFile(from, f.id, f.name, f.size, progress) };
  const file = await streamFile(from, f.id, f.name, f.size, progress, maxMb);
  if (file instanceof Blob) return { blob: file };
  const url = `/__pf/direct/${encodeURIComponent(f.id)}?size=${file.size}&type=${encodeURIComponent(MIME[f.name.split('.').pop().toLowerCase()] ?? (fileKind(f.name) === 'video' ? 'video/mp4' : 'audio/mpeg'))}`; // an unlisted extension: the kind's common type
  files.get(f.id)?.close();
  files.set(f.id, file);
  watchers.set(f.id, onPull);
  // a worker from before ranges sends this to the network: one byte through the worker tells them apart
  const r = await fetch(url, { headers: { Range: 'bytes=0-0' } }).catch(() => null);
  if (r?.status === 206 && (await r.arrayBuffer().catch(() => null))?.byteLength === 1) return { url };
  file.close();
  files.delete(f.id);
  watchers.delete(f.id);
  return { blob: await downloadFile(from, f.id, f.name, f.size, progress) };
}
