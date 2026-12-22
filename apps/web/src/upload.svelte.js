// A chat file on its way to the room's storage (pf-core's StoreFile): the room gives a ticket, the page POSTs the bytes
// (an XHR, for the progress) and the room posts the message itself. A refusal or a failed upload sends the same message
// peer to peer instead (the file is already shared from this page), saying why.
import { send, notice } from './core.svelte.js';

export const mine = $state({}); // file id -> our File (friends fetch it from us; Keep and Play use it): kept for the page
export const urls = $state({}); // file id -> a Blob URL we can play
export const uploads = $state({}); // file id -> { name, pct: null | 0..100 }
const held = new Map(); // file id -> { file, direct: [command, payload], timer }

/** Asks the room to store `file` (≤ its fileMax); `direct` is the peer-to-peer command to fall back to. */
export function store(file, ask, direct) {
  uploads[ask.id] = { name: file.name, pct: null };
  // shortcut: a lost answer after a good POST sends the file again; a duplicate message is rare enough
  held.set(ask.id, { file, direct, timer: setTimeout(() => fallback(ask.id, 'The room did not answer'), 15000) });
  send('storeFile', ask);
}

function fallback(id, why) {
  const h = held.get(id);
  clearTimeout(h?.timer);
  held.delete(id);
  delete uploads[id];
  if (!h) return;
  notice(`${why.replace(/\.?$/, '.')} It's shared straight from you while you're in the room.`, true);
  send(...h.direct);
}

export function onFileEvent(t, c) {
  const h = held.get(c.id);
  if (!h) return;
  clearTimeout(h.timer);
  if (t === 'fileRefused') return fallback(c.id, c.text);
  const x = new XMLHttpRequest();
  x.open('POST', c.url);
  x.timeout = 10 * 60e3;
  x.ontimeout = x.onabort = () => fallback(c.id, 'The upload stopped');
  x.upload.onprogress = (e) => e.lengthComputable && uploads[c.id] && (uploads[c.id].pct = Math.round((e.loaded / e.total) * 100));
  x.onerror = () => fallback(c.id, 'The upload failed');
  x.onload = () => {
    if (x.status >= 200 && x.status < 300) {
      held.delete(c.id);
      delete uploads[c.id]; // the room's message replaces this line
    } else {
      let why = `The upload failed (${x.status})`;
      try {
        why = JSON.parse(x.responseText).error || why;
      } catch {}
      fallback(c.id, why);
    }
  };
  x.send(h.file);
}
