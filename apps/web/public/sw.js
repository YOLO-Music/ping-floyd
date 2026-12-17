// Android Chrome shows a notification only from a service worker, so this one exists for that: it shows what the page
// hands to registration.showNotification, and a click focuses or opens the tab on the room or channel. It is also the
// range proxy for a friend's direct file (below). No cache: the app's code always comes from the network.
self.addEventListener('install', () => self.skipWaiting());
self.addEventListener('activate', (e) => e.waitUntil(clients.claim()));

self.addEventListener('notificationclick', (e) => {
  e.notification.close();
  const t = e.notification.data;
  const target = t && (t.kind === 'channel' || t.kind === 'dm') && typeof t.to === 'string' ? { kind: t.kind, to: t.to } : null;
  e.waitUntil(
    (async () => {
      const tabs = await clients.matchAll({ type: 'window', includeUncontrolled: true });
      const tab = tabs.find((c) => c.url.startsWith(self.location.origin + '/'));
      if (tab) {
        await tab.focus();
        if (target) tab.postMessage({ type: 'open', target });
      } else {
        await clients.openWindow(target ? `/?${new URLSearchParams({ open: target.kind, to: target.to })}` : '/');
      }
    })()
  );
});

// A friend's direct (peer to peer) file plays from /__pf/direct/<id>?size=<bytes>&type=<audio|video mime>: the player
// asks for byte ranges as it plays and seeks, and this worker has the page pull each one from the sender over its data
// channel (core.svelte.js directUrl). Nothing is kept here: a worker is stopped when idle, so the size and type ride in
// the URL, and the bytes are asked a window at a time as the player reads (a paused player stops reading, so stops pulling).
const WINDOW = 1 << 20;
const MOST = 8 << 20; // one response covers this much: the player asks again for more, so a long pause never leaves a stream open here
const ASK_MS = 60000;
self.addEventListener('fetch', (e) => {
  const u = new URL(e.request.url);
  if (u.origin === self.location.origin && u.pathname.startsWith('/__pf/direct/')) e.respondWith(direct(e, u));
});

async function direct(e, u) {
  const id = u.pathname.slice('/__pf/direct/'.length);
  const size = Number(u.searchParams.get('size'));
  const type = /^(audio|video)\/[\w.+-]+$/.test(u.searchParams.get('type') ?? '') ? u.searchParams.get('type') : 'application/octet-stream';
  const client = e.clientId && (await clients.get(e.clientId));
  if (!client || !(size > 0)) return new Response('', { status: 404 });
  const range = /^bytes=(\d*)-(\d*)$/.exec(e.request.headers.get('Range') ?? '');
  let start = 0;
  let last = size - 1;
  if (range) {
    const [, a, b] = range;
    if (a === '') start = Math.max(0, size - Number(b)); // bytes=-N: the last N
    else {
      start = Number(a);
      if (b !== '') last = Math.min(Number(b), last);
    }
    last = Math.min(last, start + MOST - 1);
    if ((a === '' && b === '') || start > last) return new Response('', { status: 416, headers: { 'Content-Range': `bytes */${size}` } });
  }
  let at = start;
  const body = new ReadableStream(
    {
      async pull(c) {
        if (at > last) return c.close();
        try {
          const to = Math.min(at + WINDOW, last + 1);
          c.enqueue(await ask(client, id, at, to));
          at = to;
        } catch (err) {
          c.error(err);
        }
      }
    },
    new ByteLengthQueuingStrategy({ highWaterMark: 2 * WINDOW })
  );
  return new Response(body, {
    status: range ? 206 : 200,
    headers: { 'Content-Type': type, 'Content-Length': String(last - start + 1), 'Accept-Ranges': 'bytes', ...(range && { 'Content-Range': `bytes ${start}-${last}/${size}` }) }
  });
}

// the page answers on a MessagePort with the bytes (a Uint8Array) or an error
function ask(client, id, start, end) {
  return new Promise((ok, no) => {
    const { port1, port2 } = new MessageChannel();
    const t = setTimeout(() => no(new Error('The sender took too long')), ASK_MS);
    port1.onmessage = (e) => {
      clearTimeout(t);
      e.data.bytes ? ok(e.data.bytes) : no(new Error(e.data.error || "Couldn't read it"));
    };
    client.postMessage({ type: 'direct', id, start, end }, [port2]);
  });
}
