// Host relay: runs inside the hosting user's app. Passes WebRTC signaling between
// peers and keeps the text chat. Voice/video never touch it (they go peer to peer).
const fs = require('fs');
const crypto = require('crypto');
const { WebSocketServer } = require('ws');

const CHANNELS = ['general', 'random'];
const KEEP = 1000; // messages stored per channel
const SEND = 200; // messages sent on join
const PIC_MAX = 100000; // a picture's preview: a data: URL of a small JPEG (~75 KB), made by the app
const PIC_KEEP = 20; // previews kept per channel (older pictures stay as text): joining stays quick
const side = (n) => Math.min(800, Math.max(1, Math.round(Number(n)) || 1));
const preview = (m) => (typeof m.image === 'string' && m.image.length <= PIC_MAX && /^data:image\/jpeg;base64,[A-Za-z0-9+/]+=*$/.test(m.image)
  ? { image: m.image, w: side(m.w), h: side(m.h) } : {});

const hash = (s) => crypto.createHash('sha256').update(String(s)).digest();
const requirePassword = (p) => {
  // the relay listens on every network the host is on, not only Tailscale, so a blank password is an open room
  if (!p) throw new Error('Set a room password to host.');
  return String(p);
};

// host: the address to listen on; default is every network (friends join over Tailscale). Tests pass 127.0.0.1.
function startHost({ port = 7777, host, password, dataFile }) {
  password = requirePassword(password);
  let history = Object.fromEntries(CHANNELS.map((c) => [c, []]));
  try {
    history = { ...history, ...JSON.parse(fs.readFileSync(dataFile, 'utf8')) };
  } catch (e) {
    if (e.code !== 'ENOENT') {
      // unreadable (e.g. a crash mid-write): keep it aside instead of overwriting it with the next message
      console.error('chat history unreadable, kept as', `${dataFile}.bad`, e);
      try { fs.renameSync(dataFile, `${dataFile}.bad`); } catch {}
    }
  }
  const save = () => {
    // shortcut: rewrites the whole file per message, fine for a few friends; move to sqlite if it gets busy
    try {
      fs.writeFileSync(`${dataFile}.tmp`, JSON.stringify(history));
      fs.renameSync(`${dataFile}.tmp`, dataFile); // all-or-nothing, so a crash never leaves a half-written file
    } catch (e) {
      console.error('chat save failed', e);
    }
  };

  const wss = new WebSocketServer({ host, port, maxPayload: 256 * 1024 });
  const members = new Map(); // id -> { ws, name, voice }
  let nextId = 1;

  const send = (ws, msg) => ws.readyState === 1 && ws.send(JSON.stringify(msg));
  const broadcast = (msg) => members.forEach((m) => send(m.ws, msg));
  const roster = () => [...members].map(([id, m]) => ({ id, name: m.name, voice: m.voice }));
  const pushRoster = () => broadcast({ t: 'members', members: roster() });

  // The relay listens on every network (LAN friends, the Docker test), so slow down password guessing per address.
  const fails = new Map(); // ip -> { n, until }
  wss.on('connection', (ws, req) => {
    const ip = req.socket.remoteAddress;
    let id = null;
    ws.on('error', () => ws.terminate()); // e.g. a message over maxPayload; unhandled, it would crash the host
    ws.on('message', (raw) => {
      let msg;
      try { msg = JSON.parse(raw); } catch { return; }
      if (!msg || typeof msg !== 'object') return;

      if (id === null) {
        if (msg.t !== 'join') return;
        const fail = fails.get(ip) ?? { n: 0, until: 0 };
        if (Date.now() < fail.until) {
          send(ws, { t: 'error', msg: 'Too many wrong passwords. Wait a minute, then try again.' });
          return ws.close();
        }
        if (!crypto.timingSafeEqual(hash(msg.password ?? ''), hash(password))) {
          fails.set(ip, ++fail.n >= 5 ? { n: 0, until: Date.now() + 60000 } : fail); // 5 tries, then 1 minute out
          send(ws, { t: 'error', msg: 'Wrong password' });
          return ws.close();
        }
        fails.delete(ip);
        id = nextId++;
        members.set(id, { ws, name: String(msg.name || 'anon').slice(0, 32), voice: false });
        send(ws, {
          t: 'welcome', id, channels: CHANNELS,
          history: Object.fromEntries(CHANNELS.map((c) => [c, history[c].slice(-SEND)])),
        });
        return pushRoster();
      }

      const me = members.get(id);
      if (msg.t === 'chat' && CHANNELS.includes(msg.channel) && typeof msg.text === 'string' && msg.text.trim()) {
        const entry = { channel: msg.channel, from: id, name: me.name, text: msg.text.slice(0, 4000), ts: Date.now(), ...preview(msg) };
        const h = history[msg.channel] = [...history[msg.channel], entry].slice(-KEEP);
        for (let i = h.length - 1, pics = 0; i >= 0; i--) if (h[i].image && ++pics > PIC_KEEP) { const { image, w, h: hh, ...rest } = h[i]; h[i] = rest; }
        save();
        broadcast({ t: 'chat', msg: entry });
      } else if (msg.t === 'voice') {
        me.voice = !!msg.joined;
        pushRoster();
      } else if (msg.t === 'signal' && members.has(msg.to)) {
        send(members.get(msg.to).ws, { t: 'signal', from: id, data: msg.data });
      } else if (msg.t === 'gifs') {
        // the search key lives on the room server only; pasted GIF links still show here
        send(ws, { t: 'gifs', q: String(msg.q ?? ''), error: 'GIF search works in rooms on the room server. Pasted GIF links still show.' });
      }
    });
    ws.on('close', () => {
      if (id !== null && members.delete(id)) pushRoster();
    });
  });

  return {
    setPassword: (p) => { password = requirePassword(p); }, // affects new joins; people already in stay
    ready: new Promise((res, rej) => { wss.once('listening', res); wss.once('error', rej); }),
    close: () => new Promise((res) => { members.forEach((m) => m.ws.terminate()); wss.close(res); }),
  };
}

module.exports = { startHost };
