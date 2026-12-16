// Files in chat: sent peer to peer over a data channel, signalled through the room.
// A page module importing app.js's names (index.html's order; load-time code uses only earlier files).
// ---------- files: drop one in chat; friends download it straight from you ----------
// The chat message only names it ("[file:<id>]" on its last line); the bytes go over a data channel of their own (one
// RTCPeerConnection per download, signalled through the room like calls), so the room server stores nothing and anyone
// in the room can fetch it, in voice or not. 16 KiB messages work in every browser's data channel.
// On the room server (welcome.fileMax, #642) a file up to that size is stored in the room instead (storeFile), so anyone
// downloads it from there once its sender has left; a bigger one, a refusal (a full room or server) or a self-hosted
// room goes peer to peer. shortcut: the receiver holds a peer-to-peer file in memory (1 GB cap); past the room's storage, R2 (#642 phase 2).
import './chat.js';
import { rtc } from './rtc.js';
import { setIcon, $, state, send, el, iconOf } from './app.js';
import { notice } from './admin.js';
import { appendMessage, myName, redraw } from './chat.js';
import { AUDIO_FILE } from './riff.js';
import { roomAsk, httpBase, jam, fetchBlob } from './jam.js';
const FILE_MAX = 1024 ** 3,
  CHUNK = 16 * 1024,
  FILE_TAG = /\n?\[file:([\w-]{8,64})\]$/;
// a file's name without direction overrides (as rules.js's nameFrom drops them): "photo\u202Egpj.exe" shows as photogpj.exe,
// not photoexe.jpg; the chat's 📎 line, the card, the check against what arrives and the saved file all use it
const unBidi = (s: string) => s.replace(/[\u202a-\u202e\u2066-\u2069]/g, '');
const sharedFiles = new Map<string, File>(); // id -> File: ours, while we're in the room
const downloads = new Map<string, { pc: RTCPeerConnection; fail: (why: string) => void }>(); // transfer id
const fileSize = (n: number) => (n < 1e6 ? `${Math.ceil(n / 1e3)} KB` : n < 1e9 ? `${(n / 1e6).toFixed(1)} MB` : `${(n / 1e9).toFixed(2)} GB`);
// whole offers and answers, network candidates included: no trickling for a one-off transfer
const gathered = (pc: RTCPeerConnection) =>
  new Promise<void>((r) => {
    if (pc.iceGatheringState === 'complete') return r();
    pc.addEventListener('icegatheringstatechange', () => pc.iceGatheringState === 'complete' && r());
    setTimeout(r, 3000);
  });

setIcon($('file-btn'), 'paperclip', 'Send a file');
$('file-btn').onclick = () => $('file-input').click();
$('file-input').onchange = () => {
  const file = $('file-input').files[0];
  $('file-input').value = '';
  if (file) sendFile(file);
};
// Drop a file anywhere on the window to send it, like the paperclip (not on an open dialog). Every drop is cancelled either way: left alone,
// the window would open the file in place of the app (the call drops).
addEventListener('dragover', (e) => e.preventDefault());
addEventListener('drop', () => dropping(0), true); // capture: the outline goes even when a handler stops the drop
addEventListener('drop', (e) => {
  e.preventDefault();
  if ((e.target as Element).closest?.('#jam-dialog')) return; // the jam room takes audio files itself
  if (document.querySelector('dialog:modal')) return; // dropped on a dialog (your picture on the profile): never posted to the channel
  const file = e.dataTransfer?.files[0];
  if (file && state.joined) sendFile(file);
});
// While a file from the computer is dragged over the window: an outline says where it goes (not a mixer slot being moved,
// not in a direct message). dragenter/dragleave fire per element, so they're counted.
let drags = 0;
function dropping(n: number) {
  drags = n;
  $('messages').parentElement.dataset.drop = `#${state.channel}`;
  document.body.classList.toggle('dropping', n > 0);
}
addEventListener('dragenter', (e) => {
  if (e.dataTransfer?.types.includes('Files') && state.joined && !state.dm && !document.querySelector('dialog:modal')) dropping(drags + 1);
}); // not over a dialog: the song takes its own drops (jam.js)
addEventListener('dragleave', (e) => {
  // WebKit gives no relatedTarget inside the window too: out means the pointer is past an edge
  const out = !e.relatedTarget && (e.clientX <= 0 || e.clientY <= 0 || e.clientX >= innerWidth || e.clientY >= innerHeight);
  if (drags) dropping(out ? 0 : drags - 1);
});
// Paste a picture (a screenshot, a copied image) or a copied file into the message box to send it, like Discord.
$('chat-input').addEventListener('paste', (e: ClipboardEvent) => {
  const file = e.clipboardData?.files[0];
  // plain text pastes as usual; Excel and Word copy a picture of the text alongside it, and the text is what's meant
  if (!file || e.clipboardData?.getData('text/plain')) return;
  e.preventDefault();
  sendFile(file);
});
async function sendFile(file: File) {
  const line = `📎 ${unBidi(file.name)} (${fileSize(file.size)})`;
  if (state.dm) {
    // a DM is never stored and has no file to download: only a GIF small enough to go whole, as its picture
    const gif = file.type === 'image/gif' && (await previewOf(file));
    if (!gif || !gif.image?.startsWith('data:image/gif')) return notice('Only a GIF under 75 KB goes in a direct message: other files go in a text channel.');
    return send({ t: 'dm', to: state.dm, text: line, ...gif });
  }
  if (file.size > FILE_MAX) return alert(`${file.name} is over 1 GB, too big to send here.`);
  const id = crypto.randomUUID();
  sharedFiles.set(id, file); // stored or not: older apps still ask you for it
  const msg = { t: 'chat', channel: state.channel, text: `${line}\n[file:${id}]`, ...(await previewOf(file)) };
  if (!(file.size <= (state.fileMax ?? NaN)) || !(await storeFile(file, msg))) send(msg); // no fileMax (a host): not stored
}
// Stored in the room (rules.js fileChange): a ticket, then the bytes over HTTP, its card showing how far; the room then
// posts the message. False when the room says no (a notice says why): it goes peer to peer instead.
async function storeFile(file: File, msg: Preview & { channel: string; text: string }) {
  const li = appendMessage({ ...msg, from: state.me, name: myName(), ts: Date.now(), uploading: true });
  li.classList.add('pending');
  delete (li as any).sender; // the room's copy, drawn under it before it goes, keeps its own name and picture
  const status = li.querySelector('.file-status');
  try {
    const { ticket } = await roomAsk({ do: 'file', channel: msg.channel, size: file.size, text: msg.text, ...(msg.image && { image: msg.image, w: msg.w, h: msg.h }) });
    await new Promise<void>((ok, no) => {
      const x = new XMLHttpRequest(); // fetch has no upload progress
      x.open('POST', `${httpBase()}/jam/${encodeURIComponent(ticket)}`);
      x.upload.onprogress = (e) => {
        if (status && e.total) status.textContent = `Uploading ${Math.floor((e.loaded / e.total) * 100)}%`;
      };
      x.onload = () => {
        if (x.status === 200) return ok();
        let error: string | undefined; // not JSON (a proxy's error page): the status
        try {
          error = JSON.parse(x.responseText).error;
        } catch {}
        no(new Error(error ?? `The upload failed (${x.status}).`));
      };
      x.onerror = () => no(new Error("Couldn't reach the room."));
      x.send(new Blob([file])); // no type: no Content-Type
    });
    return true; // its message comes from the room
  } catch (e) {
    notice(`${unBidi(file.name)} is shared straight from you instead, while you're in the room. ${(e as Error).message}`);
    return false;
  } finally {
    li.remove();
  }
}

// A picture also goes in the chat as a small preview everyone sees, now and later (the room keeps the newest 20 per
// channel): a JPEG of up to 800 px, under the room's 100 KB limit, or a GIF that fits it as it is, so it animates. The
// full file is still the Download.
type Preview = { image?: string; w?: number; h?: number };
async function previewOf(file: File): Promise<Preview> {
  if (!file.type.startsWith('image/')) return {};
  let bmp: ImageBitmap | undefined;
  try {
    bmp = await createImageBitmap(file);
    if (file.type === 'image/gif' && file.size < 74980) {
      // as base64 it stays under the room's 100,000-character limit
      const image = await new Promise<string>((ok, no) =>
        Object.assign(new FileReader(), { onload: (e: ProgressEvent<FileReader>) => ok(e.target!.result as string), onerror: no }).readAsDataURL(file)
      );
      const k = Math.min(1, 800 / Math.max(bmp.width, bmp.height)); // the room keeps sizes up to 800 px; the GIF scales down to it
      return { image, w: Math.max(1, Math.round(bmp.width * k)), h: Math.max(1, Math.round(bmp.height * k)) };
    }
    for (const [max, q] of [
      [800, 0.75],
      [800, 0.55],
      [600, 0.55],
      [400, 0.5]
    ]) {
      const k = Math.min(1, max / Math.max(bmp.width, bmp.height));
      const w = Math.max(1, Math.round(bmp.width * k)),
        h = Math.max(1, Math.round(bmp.height * k));
      const image = jpegOf(bmp, w, h, q);
      if (image.length <= 100000) return { image, w, h };
    }
  } catch {
  } finally {
    // a picture this browser can't read (e.g. HEIC): just the file
    bmp?.close();
  } // a big photo is hundreds of MB decoded
  return {};
}
// A JPEG data URL of a picture (or its `crop` [x, y, w, h]) drawn at w × h (also profile pictures: profiles.ts)
function jpegOf(bmp: ImageBitmap, w: number, h: number, q: number, crop: [number, number, number, number] = [0, 0, bmp.width, bmp.height]) {
  const c: HTMLCanvasElement = el('canvas', { width: w, height: h });
  const g = c.getContext('2d')!;
  g.fillStyle = '#2b2d31'; // JPEG has no transparency
  g.fillRect(0, 0, w, h);
  g.drawImage(bmp, ...crop, 0, 0, w, h);
  return c.toDataURL('image/jpeg', q);
}

// A file in chat as a card, like Discord's attachment: its icon, name and size, then Download (not on your own: friends
// fetch it from you). Text only (names come from other people). null without the 📎 line: nothing to name the download
// by, so no download either (downloadFile refuses it). A picture with a preview (pic): the card is the preview's caption
// (chat.js puts it in the picture's figure), no icon, its Download shown on hover.
const FILE_LINE = /^📎 (.*) \(([^)]*)\)\n\[file:/; // the name and size the chat shows
// a chat message that names a file (the 📎 line), as fileCard and downloadFile read it
type FileMsg = { id: number; from: number; name: string; text: string; channel?: string; file?: { blob: string }; drive?: string; uploading?: boolean };
function fileCard(m: FileMsg, id: string, pic = false) {
  const [, line, size] = m.text.match(FILE_LINE) ?? [];
  const name = line && unBidi(line);
  if (!name) return null;
  const mine = m.from === state.me;
  const status = el('span', {
    className: 'file-status',
    textContent: m.uploading ? 'Uploading' : m.drive ? "Kept in the room's Drive" : mine && !m.file && sharedFiles.has(id) ? "Stays available while you're in the room" : ''
  });
  // on the room server: stored, or (too big, the room was full) straight from its sender, and the card says which
  const chip = m.file
    ? el('span', { className: 'file-chip', textContent: 'In the room', title: 'Stored in the room for 30 days (pinned: until unpinned): anyone here can download it.' })
    : state.fileMax &&
      !m.uploading &&
      !m.drive &&
      el('span', { className: 'file-chip', textContent: 'Direct', title: "Not stored in the room: it downloads straight from its sender while they're in the room." });
  const card = el(
    pic ? 'figcaption' : 'div',
    {
      className: pic ? 'pic-file' : 'file-card',
      title: m.file
        ? `Stored in the room: it downloads from there, whether ${mine ? 'you are' : `${m.name} is`} here or not.`
        : m.drive
          ? `Kept in the room's Google Drive: it downloads from there once ${mine ? 'you have' : `${m.name} has`} left.`
          : mine
            ? 'Friends download it from you while you stay in the room.'
            : `Downloads straight from ${m.name} while they're in the room.`
    },
    ...(pic ? [] : [iconOf(AUDIO_FILE.test(name) ? 'file-audio' : VIDEO_FILE.test(name) ? 'video' : 'file')]),
    el('div', { className: 'file-meta' }, el('span', { className: 'file-name', title: name, textContent: name }), el('span', { className: 'file-size', textContent: size }), status, chip || '')
  );
  if (!mine || m.file) {
    const b = setIcon(el('button', { type: 'button', className: 'btn-ghost btn-icon file-get' }), 'download', `Download ${name}`);
    b.onclick = () => downloadFile(m, id, b, name, null, status);
    card.append(b);
  }
  if (mine && !m.drive && !m.file && !m.uploading && state.drive?.linked && sharedFiles.get(id)!.size <= KEEP_MAX) keepButton(card, m, id, name, status);
  if (VIDEO_FILE.test(name)) videoIn(card, m, id, name, size, status);
  return card;
}

// A video plays in its card, like Discord's: ours from its File, a friend's once Play has downloaded it into memory
// (downloadFile: its 1 GB cap), as a Blob URL in a <video>, its first frame shown as the poster (#t: Safari too).
// A friend's over PLAY_MAX (by the size its card shows) has only Download: a phone's tab would run out of memory.
// shortcut: a friend's video stays in memory until the page reloads; cap it like riff.js keepUrl if people share many.
const PLAY_MAX = 200e6;
const sizeOf = (size: string) => {
  const [n, unit] = size.split(' ');
  return Number(n) * (({ KB: 1e3, MB: 1e6, GB: 1e9 } as Record<string, number>)[unit] ?? NaN);
}; // fileSize's text
const VIDEO_FILE = /\.(mp4|m4v|mov|ogv)$/i; // .webm: an audio player (AUDIO_FILE), as before
const videoUrls = new Map<string, string>(); // file id -> Blob URL: a redrawn message (a reaction) keeps its video
function videoIn(card: HTMLElement, m: FileMsg, id: string, name: string, size: string, status: HTMLElement) {
  if (!videoUrls.has(id) && sharedFiles.has(id)) videoUrls.set(id, URL.createObjectURL(sharedFiles.get(id)!));
  const url = videoUrls.get(id);
  if (url)
    return card.append(
      el('video', {
        className: 'file-video',
        src: `${url}#t=0.001`,
        controls: true,
        playsInline: true,
        preload: 'auto',
        onerror: () => {
          status.textContent = "This video doesn't play here: download it";
        }
      })
    );
  if (m.from === state.me || !(sizeOf(size) <= PLAY_MAX)) return; // ours shared before a rejoin: that copy's memory is gone
  const b = setIcon(el('button', { type: 'button', className: 'btn-ghost btn-icon file-play' }), 'play', `Play ${name}`);
  b.onclick = () =>
    downloadFile(
      m,
      id,
      b,
      name,
      (blob: Blob | null) => {
        if (!blob) return;
        if (!videoUrls.has(id)) videoUrls.set(id, URL.createObjectURL(blob));
        if (!card.isConnected) return redraw(state.history[m.channel!]?.find((x: FileMsg) => x.id === m.id) ?? m); // drawn again meanwhile (a reaction)
        b.remove();
        videoIn(card, m, id, name, size, status);
      },
      status
    );
  card.append(b);
}

// Keep in the room's Drive (a linked Google Drive, worker.js keepFile): your file goes to the room, which passes it on to
// the Drive; the room's update then draws the card again, kept, and friends download it from there once you've left.
// shortcut: no progress shown while it uploads (fetch has none for a request).
const KEEP_MAX = rules.FILE_KEEP_MAX;
function keepButton(card: HTMLElement, m: FileMsg, id: string, name: string, status: HTMLElement) {
  const b = setIcon(el('button', { type: 'button', className: 'btn-ghost btn-icon file-keep' }), 'upload', `Keep ${name} in the room's Drive`);
  b.onclick = async () => {
    b.disabled = true;
    status.textContent = "Keeping it in the room's Drive…";
    // a Blob without a type: no Content-Type, so no CORS preflight from the desktop app's file: page (riff.js too)
    const res = await fetch(`${httpBase()}/jam/file/${m.id}?key=${encodeURIComponent(jam.key ?? '')}`, { method: 'POST', body: new Blob([sharedFiles.get(id)!]) }).catch(() => null);
    if (res?.ok) return;
    b.disabled = false;
    status.textContent = (await res?.json().catch(() => null))?.error ?? "Couldn't reach the room. Try again";
  };
  card.append(b);
}

// done(blob, or null when it failed): the player's (riff.js) instead of saving it; b is off meanwhile, status says how it goes.
// A stored file (m.file) from the room. Else from its sender while they're in the room, else (gone, their copy gone, no
// connection) from the room's Drive if it was kept there (m.drive).
async function downloadFile(m: FileMsg, id: string, b: HTMLButtonElement, name: string, done: ((blob: Blob | null) => void) | null, status: HTMLElement = b, again = false): Promise<void> {
  const from = m.from;
  const say = (text: string) => {
    if (status.textContent !== text) status.textContent = text;
  };
  const deliver = (blob: Blob) => {
    b.disabled = false;
    if (done) {
      say('');
      return done(blob);
    }
    const url = URL.createObjectURL(blob);
    el('a', { href: url, download: name }).click();
    setTimeout(() => URL.revokeObjectURL(url), 60000);
    say('Downloaded');
  };
  const fromRoom = async () => {
    b.disabled = true;
    say(m.file ? 'Downloading…' : "Downloading from the room's Drive…");
    try {
      return deliver((await fetchBlob({ blob: m.file?.blob ?? m.drive }, true)) as Blob);
    } catch (e) {
      b.disabled = false;
      say(`${(e as Error).message.replace(/\.$/, '')}. Try again`);
      return done?.(null);
    }
  };
  if (m.file) return fromRoom();
  if (!state.members.some((x) => x.id === from)) {
    if (!m.drive) {
      say('They left: ask them to send it again');
      return done?.(null);
    }
    return fromRoom();
  }
  b.disabled = true;
  say('Connecting…');
  const xfer = crypto.randomUUID();
  const pc = new RTCPeerConnection({ iceServers: rtc.iceServers });
  const dc = pc.createDataChannel('file');
  dc.binaryType = 'arraybuffer';
  dc.onopen = () => dc.send('ready'); // the sender waits for it: sent at once from ondatachannel, its first message was sometimes lost (#412)
  let meta: any = null, // the sender's { name, size, type }: checked before use
    got = 0;
  const parts: ArrayBuffer[] = [];
  const fail = (why: string) => {
    if (!downloads.delete(xfer)) return;
    pc.close();
    if (m.drive) return fromRoom(); // e.g. they reloaded (their copy is gone) or can't be reached
    b.disabled = false;
    say(`${why}. Try again`);
    done?.(null);
  };
  const finish = () => {
    downloads.delete(xfer);
    pc.close();
    deliver(new Blob(parts, { type: meta!.type }));
  };
  downloads.set(xfer, { pc, fail });
  setTimeout(() => !meta && fail("Couldn't connect"), 20000); // the sender never answered (asleep, left, signal lost)
  dc.onmessage = ({ data }) => {
    if (!downloads.has(xfer)) return;
    if (typeof data === 'string' && data.startsWith('ping:')) return dc.send(data); // the sender times these
    if (typeof data === 'string') {
      try {
        meta = JSON.parse(data);
      } catch {
        return fail('Download went wrong');
      }
      // the file must be the one the chat shows: a modified sender could post photo.jpg and send photo.jpg.exe
      if (!(meta?.size >= 0 && meta.size <= FILE_MAX) || typeof meta.name !== 'string' || unBidi(meta.name) !== name) return fail('Download went wrong'); // no name line: no download
      return meta.size === 0 && finish();
    }
    if (!meta) return fail('Download went wrong');
    parts.push(data);
    got += data.byteLength;
    if (got > meta.size) return fail('Download went wrong');
    say(`Downloading ${Math.floor((got / meta.size) * 100)}%`);
    if (got === meta.size) finish();
  };
  dc.onclose = () => fail('Connection lost');
  pc.onconnectionstatechange = () => pc.connectionState === 'failed' && fail("Couldn't connect");
  try {
    await pc.setLocalDescription();
  } catch {
    // Chrome now and then refuses a new connection's own offer ("Fingerprint provided but no identity available"): a fresh one, once
    if (again) return fail("Couldn't connect");
    downloads.delete(xfer);
    pc.close();
    return downloadFile(m, id, b, name, done, status, true);
  }
  await gathered(pc);
  rtc.sendSignal(from, { file: { want: id, xfer, description: pc.localDescription, voice: state.inVoice, pings: true, ready: true } });
}

// Signals for files: a friend asks for one of ours (want), or the sender answers our ask.
async function fileSignal(from: number, f: Record<string, any>) {
  if (typeof f.xfer !== 'string') return;
  if (typeof f.want === 'string') return serveFile(from, f);
  const d = downloads.get(f.xfer);
  if (!d) return;
  if (f.error) return d.fail(f.error === 'gone' ? 'No longer shared' : f.error === 'busy' ? "They're sending other files" : 'Download went wrong');
  try {
    await d.pc.setRemoteDescription(f.description);
  } catch {
    d.fail("Couldn't connect");
  }
}

// While either side is in a call, a file must not fill the line: voice then waits behind it in a router's queue and
// cuts out. So, like LEDBAT (BitTorrent's background mode): 4 pings a second ride the transfer and the receiver sends
// them straight back. Back as fast as the quickest so far: the line is clear, speed up; 25 ms later or more: a queue is
// building (the one voice waits in), slow down. Several downloads at once each back off. Receivers from before pings
// (0.2.18) get the old fixed ~2.4 Mbps.
const FILE_RATE_IN_CALL = 300 * 1024; // bytes per second, without pings
const PACE = { start: 64 * 1024, min: 16 * 1024, max: 4 << 20, queued: 25 }; // bytes/s; ms of extra round trip
const nextRate = (rate: number, extraMs: number) => (extraMs > PACE.queued ? Math.max(PACE.min, rate * 0.7) : Math.min(PACE.max, rate * 1.25));
// At most SERVE_MAX transfers served at once: each is an RTCPeerConnection, and near Chrome's ~500 new calls fail
const SERVE_MAX = 8,
  serving = new Set<RTCPeerConnection>();
async function serveFile(from: number, f: Record<string, any>, again = false) {
  const { want, xfer, description, voice, pings, ready } = f;
  const file = sharedFiles.get(want);
  if (!file) return rtc.sendSignal(from, { file: { xfer, error: 'gone' } });
  if (serving.size >= SERVE_MAX) return rtc.sendSignal(from, { file: { xfer, error: 'busy' } });
  const pc = new RTCPeerConnection({ iceServers: rtc.iceServers });
  serving.add(pc);
  let started = false; // the data channel opened: a real transfer, however slow
  const close = () => {
    serving.delete(pc);
    pc.close();
  };
  setTimeout(() => !started && close(), 30000); // never opened (connecting, or connected with no channel): the asker gave up after 20 s
  pc.ondatachannel = ({ channel: dc }) => {
    dc.bufferedAmountLowThreshold = 1 << 20;
    dc.onclose = close; // they have it all, or gave up
    const go = async () => {
      started = true;
      try {
        dc.send(JSON.stringify({ name: unBidi(file.name), size: file.size, type: file.type }));
        let rate = PACE.start,
          base = Infinity,
          next = performance.now(); // bytes/s; quickest ping; when the next piece may go
        if (pings === true) {
          dc.onmessage = ({ data }) => {
            const rtt = performance.now() - Number(String(data).slice(5));
            if (!(rtt >= 0)) return;
            base = Math.min(base, rtt);
            rate = nextRate(rate, rtt - base);
          };
          const timer = setInterval(() => (dc.readyState === 'open' ? dc.send(`ping:${performance.now()}`) : clearInterval(timer)), 250);
        }
        for (let off = 0; off < file.size; off += 1 << 20) {
          const buf = await file.slice(off, off + (1 << 20)).arrayBuffer();
          for (let i = 0; i < buf.byteLength; i += CHUNK) {
            if (dc.bufferedAmount > 8 << 20)
              await new Promise((r) => {
                dc.onbufferedamountlow = r;
              });
            if (voice === true || state.inVoice) {
              next = Math.max(next, performance.now()) + (CHUNK / (pings === true ? rate : FILE_RATE_IN_CALL)) * 1000;
              const wait = next - performance.now();
              if (wait > 20) await new Promise((r) => setTimeout(r, wait));
            }
            dc.send(buf.slice(i, i + CHUNK));
          }
        }
      } catch {
        close();
      } // the channel closed under us
    };
    if (ready === true)
      dc.onmessage = () => {
        dc.onmessage = null;
        go();
      }; // the asker's end is open too (askers before #412 never say)
    else if (dc.readyState === 'open') go();
    else dc.onopen = go;
  };
  pc.onconnectionstatechange = () => pc.connectionState === 'failed' && close();
  try {
    await pc.setRemoteDescription(description);
    await pc.setLocalDescription();
    await gathered(pc);
    rtc.sendSignal(from, { file: { xfer, description: pc.localDescription } });
  } catch {
    close();
    // Chrome now and then refuses a new connection's answer too, as it does the asker's offer (downloadFile): a fresh one, once
    if (!again) return serveFile(from, f, true);
    rtc.sendSignal(from, { file: { xfer, error: 'failed' } });
  }
}

export { fileSignal, FILE_TAG, fileCard, sharedFiles, unBidi, FILE_LINE, downloadFile, jpegOf, serving, serveFile }; // serving, serveFile: web-e2e's
