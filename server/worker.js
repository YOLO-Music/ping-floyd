// Room server on Cloudflare: one Durable Object per room name, speaking the same messages as host.js, so the app
// talks to either. Voice/video never touch it (peer to peer, or Cloudflare TURN when a direct path fails).
// The room sleeps between messages (WebSocket hibernation), so idle members cost nothing; 'ping' is answered without waking it.
import { DurableObject } from 'cloudflare:workers';

const CHANNELS = ['general', 'random'];
const KEEP = 1000; // messages stored per channel
const SEND = 200; // messages sent on join
const MAX_MESSAGE = 256 * 1024;

const REPO = 'awgibson/ping-floyd';

export default {
  fetch(req, env) {
    const { pathname } = new URL(req.url);
    const file = pathname.match(/^\/update\/([\w.-]+)$/)?.[1];
    if (file) return update(file, env);
    const room = pathname.match(/^\/room\/([a-z0-9-]{1,40})$/)?.[1];
    if (!room) return new Response('Ping Floyd room server. Rooms are at /room/<name>.', { status: 404 });
    if (req.headers.get('Upgrade') !== 'websocket') return new Response('Expected a WebSocket.', { status: 426 });
    return env.ROOMS.get(env.ROOMS.idFromName(room)).fetch(req);
  },
};

// App updates (electron-updater's generic provider, see "publish" in the app's package.json): /update/<file> redirects
// to that file of the private repo's latest release. Only latest-release files are reachable; the token never leaves here.
// shortcut: two GitHub API calls per request (no cache), fine for a few friends; cache the release JSON if it grows.
async function update(file, env) {
  if (!env.GITHUB_TOKEN) return new Response('Updates are not set up on this server.', { status: 404 });
  const gh = (url, accept) => fetch(url, {
    headers: { Authorization: `Bearer ${env.GITHUB_TOKEN}`, Accept: accept, 'User-Agent': 'ping-floyd-room-server' },
    redirect: 'manual',
  });
  const release = await gh(`https://api.github.com/repos/${REPO}/releases/latest`, 'application/vnd.github+json');
  if (!release.ok) return new Response(`GitHub said ${release.status}.`, { status: 502 });
  const asset = (await release.json()).assets.find((a) => a.name === file);
  if (!asset) return new Response(`${file} is not in the latest release.`, { status: 404 });
  const download = await gh(asset.url, 'application/octet-stream'); // a redirect to a short-lived signed link
  const location = download.headers.get('Location');
  if (!location) return new Response(`GitHub said ${download.status}.`, { status: 502 });
  return Response.redirect(location, 302);
}

const sha = async (s) => [...new Uint8Array(await crypto.subtle.digest('SHA-256', new TextEncoder().encode(s)))]
  .map((b) => b.toString(16).padStart(2, '0')).join('');

export class Room extends DurableObject {
  constructor(ctx, env) {
    super(ctx, env);
    ctx.storage.sql.exec(`CREATE TABLE IF NOT EXISTS chat (n INTEGER PRIMARY KEY, channel TEXT, msg TEXT);
      CREATE TABLE IF NOT EXISTS fails (ip TEXT PRIMARY KEY, n INTEGER, until INTEGER)`);
    ctx.setWebSocketAutoResponse(new WebSocketRequestResponsePair('ping', 'pong'));
  }

  fetch(req) {
    const [client, server] = Object.values(new WebSocketPair());
    this.ctx.acceptWebSocket(server);
    server.serializeAttachment({ ip: req.headers.get('CF-Connecting-IP') ?? 'local' });
    return new Response(null, { status: 101, webSocket: client });
  }

  sql(query, ...args) { return this.ctx.storage.sql.exec(query, ...args).toArray(); }
  send(ws, msg) { try { ws.send(JSON.stringify(msg)); } catch {} } // closing sockets throw; nothing to do
  // Members live in their sockets' attachments, so they survive the room going to sleep.
  members(except) {
    return this.ctx.getWebSockets().filter((ws) => ws !== except)
      .map((ws) => ({ ws, ...ws.deserializeAttachment() })).filter((m) => m.id).sort((a, b) => a.id - b.id); // join order, like host.js
  }
  pushRoster(except) {
    const members = this.members(except);
    const msg = { t: 'members', members: members.map(({ id, name, voice }) => ({ id, name, voice })) };
    members.forEach((m) => this.send(m.ws, msg));
  }
  reject(ws, msg) { this.send(ws, { t: 'error', msg }); ws.close(1008, 'rejected'); }

  async webSocketMessage(ws, raw) {
    if (typeof raw !== 'string' || raw.length > MAX_MESSAGE) return ws.close(1009, 'too big');
    let msg;
    try { msg = JSON.parse(raw); } catch { return; }
    if (!msg || typeof msg !== 'object') return;
    const me = ws.deserializeAttachment();
    if (!me.id) return msg.t === 'join' && this.join(ws, me, msg);

    if (msg.t === 'chat' && CHANNELS.includes(msg.channel) && typeof msg.text === 'string' && msg.text.trim()) {
      const entry = { channel: msg.channel, from: me.id, name: me.name, text: msg.text.slice(0, 4000), ts: Date.now() };
      this.sql('INSERT INTO chat (channel, msg) VALUES (?, ?)', msg.channel, JSON.stringify(entry));
      this.sql('DELETE FROM chat WHERE channel = ? AND n <= (SELECT n FROM chat WHERE channel = ? ORDER BY n DESC LIMIT 1 OFFSET ?)',
        msg.channel, msg.channel, KEEP);
      this.members().forEach((m) => this.send(m.ws, { t: 'chat', msg: entry }));
    } else if (msg.t === 'voice') {
      ws.serializeAttachment({ ...me, voice: !!msg.joined });
      this.pushRoster();
    } else if (msg.t === 'signal') {
      const to = this.members().find((m) => m.id === msg.to);
      if (to) this.send(to.ws, { t: 'signal', from: me.id, data: msg.data });
    }
  }

  async join(ws, me, msg) {
    const now = Date.now();
    const fail = this.sql('SELECT n, until FROM fails WHERE ip = ?', me.ip)[0] ?? { n: 0, until: 0 };
    if (now < fail.until) return this.reject(ws, 'Too many wrong passwords. Wait a minute, then try again.');
    const password = String(msg.password ?? '');
    const hash = await sha(`${this.ctx.id}:${password}`);
    let stored = await this.ctx.storage.get('password');
    if (!stored) {
      // shortcut: the first person into a new room name sets its password; pick a room name strangers won't guess.
      if (!password) return this.reject(ws, 'Set a room password: the first person into a new room picks it.');
      await this.ctx.storage.put('password', (stored = hash));
    }
    if (hash !== stored) {
      const n = fail.n + 1; // 5 tries, then 1 minute out
      this.sql('INSERT OR REPLACE INTO fails VALUES (?, ?, ?)', me.ip, n >= 5 ? 0 : n, n >= 5 ? now + 60000 : 0);
      return this.reject(ws, 'Wrong password');
    }
    this.sql('DELETE FROM fails WHERE ip = ?', me.ip);
    const iceServers = await this.ice(); // before taking an id, so no roster reaches this socket ahead of its welcome
    const id = ((await this.ctx.storage.get('nextId')) ?? 1);
    await this.ctx.storage.put('nextId', id + 1);
    ws.serializeAttachment({ ...me, id, name: String(msg.name || 'anon').slice(0, 32), voice: false });
    const history = Object.fromEntries(CHANNELS.map((c) => [c, this.sql(
      'SELECT msg FROM (SELECT n, msg FROM chat WHERE channel = ? ORDER BY n DESC LIMIT ?) ORDER BY n', c, SEND,
    ).map((r) => JSON.parse(r.msg))]));
    this.send(ws, { t: 'welcome', id, channels: CHANNELS, history, iceServers });
    this.pushRoster();
  }

  // Short-lived Cloudflare TURN logins, for calls that can't connect directly. Without the secrets, calls use STUN only.
  async ice() {
    if (!this.env.TURN_KEY_ID || !this.env.TURN_KEY_API_TOKEN) return undefined;
    try {
      const res = await fetch(`https://rtc.live.cloudflare.com/v1/turn/keys/${this.env.TURN_KEY_ID}/credentials/generate-ice-servers`, {
        method: 'POST',
        headers: { Authorization: `Bearer ${this.env.TURN_KEY_API_TOKEN}`, 'Content-Type': 'application/json' },
        body: JSON.stringify({ ttl: 86400 }), // a day: new calls after that fall back to STUN until the next join
      });
      if (res.ok) return (await res.json()).iceServers;
      console.error('TURN credentials failed', res.status, await res.text());
    } catch (e) {
      console.error('TURN credentials failed', e);
    }
  }

  webSocketClose(ws) {
    try { ws.close(1000); } catch {} // answer the close, or the app waits ~10 s for it before reconnecting
    if (ws.deserializeAttachment()?.id) this.pushRoster(ws);
  }
  webSocketError(ws) { this.webSocketClose(ws); }
}
