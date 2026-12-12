// Room server on Cloudflare: one Durable Object per room name, speaking the same messages as host.js, so the app
// talks to either. Voice/video never touch it (peer to peer, or Cloudflare TURN when a direct path fails).
// The room sleeps between messages (WebSocket hibernation), so idle members cost nothing; 'ping' is answered without waking it.
import { DurableObject } from 'cloudflare:workers';

const CHANNELS = ['general', 'random'];
const KEEP = 1000; // messages stored per channel
const SEND = 200; // messages sent on join
const MAX_MESSAGE = 256 * 1024;
const ROLES = ['owner', 'admin', 'group_admin', 'member'];
const SILENCE_DEFAULT_MS = 10 * 60 * 1000; // 10 minutes

export default {
  fetch(req, env) {
    const room = new URL(req.url).pathname.match(/^\/room\/([a-z0-9-]{1,40})$/)?.[1];
    if (!room) return new Response('Ping Floyd room server. Rooms are at /room/<name>.', { status: 404 });
    if (req.headers.get('Upgrade') !== 'websocket') return new Response('Expected a WebSocket.', { status: 426 });
    return env.ROOMS.get(env.ROOMS.idFromName(room)).fetch(req);
  },
};

const sha = async (s) => [...new Uint8Array(await crypto.subtle.digest('SHA-256', new TextEncoder().encode(s)))]
  .map((b) => b.toString(16).padStart(2, '0')).join('');

export class Room extends DurableObject {
  constructor(ctx, env) {
    super(ctx, env);
    ctx.storage.sql.exec(`CREATE TABLE IF NOT EXISTS chat (n INTEGER PRIMARY KEY, channel TEXT, msg TEXT);
      CREATE TABLE IF NOT EXISTS fails (ip TEXT PRIMARY KEY, n INTEGER, until INTEGER);
      CREATE TABLE IF NOT EXISTS roles (member_id INTEGER PRIMARY KEY, role TEXT);
      CREATE TABLE IF NOT EXISTS channel_admins (channel TEXT, member_id INTEGER, PRIMARY KEY (channel, member_id));
      CREATE TABLE IF NOT EXISTS silences (channel TEXT, member_id INTEGER, until INTEGER, PRIMARY KEY (channel, member_id))`);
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
  async getRole(memberId) {
    const row = this.sql('SELECT role FROM roles WHERE member_id = ?', memberId)[0];
    return row?.role ?? 'member';
  }
  async getChannelAdmins(channel) {
    return this.sql('SELECT member_id FROM channel_admins WHERE channel = ?', channel).map((r) => r.member_id);
  }
  async isAdmin(memberId) {
    const role = await this.getRole(memberId);
    return role === 'owner' || role === 'admin';
  }
  async isGroupAdmin(memberId, channel) {
    if (await this.isAdmin(memberId)) return true;
    const admins = await this.getChannelAdmins(channel);
    return admins.includes(memberId);
  }
  async canModerate(memberId, channel) {
    return await this.isAdmin(memberId) || await this.isGroupAdmin(memberId, channel);
  }
  async getMemberRoles() {
    const rows = this.sql('SELECT member_id, role FROM roles');
    const map = {};
    for (const r of rows) map[r.member_id] = r.role;
    return map;
  }
  async getChannelAdminMap() {
    const rows = this.sql('SELECT channel, member_id FROM channel_admins');
    const map = {};
    for (const r of rows) { if (!map[r.channel]) map[r.channel] = []; map[r.channel].push(r.member_id); }
    return map;
  }
  async pushRoster(except) {
    const members = this.members(except);
    const roles = await this.getMemberRoles();
    const channelAdmins = await this.getChannelAdminMap();
    const msg = { t: 'members', members: members.map(({ id, name, voice }) => ({
      id, name, voice, role: roles[id] || 'member', channelAdmins: channelAdmins[id] || []
    })) };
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

    // Handle /commands
    if (msg.t === 'cmd') return this.handleCmd(ws, me, msg);

    if (msg.t === 'chat' && CHANNELS.includes(msg.channel) && typeof msg.text === 'string' && msg.text.trim()) {
      // Check if silenced in this channel
      const silence = this.sql('SELECT until FROM silences WHERE channel = ? AND member_id = ?', msg.channel, me.id)[0];
      if (silence && Date.now() < silence.until) {
        return this.send(ws, { t: 'error', msg: `You are silenced in #${msg.channel} for ${Math.ceil((silence.until - Date.now()) / 60000)} more minutes.` });
      }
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

  async handleCmd(ws, me, msg) {
    const { cmd, args } = msg;
    const canAdmin = await this.isAdmin(me.id);
    // For group_admin check, we need a channel - default to 'general' if not specified
    const channelForGroupAdmin = args.find(a => CHANNELS.includes(a)) || 'general';
    const canGroupAdmin = await this.isGroupAdmin(me.id, channelForGroupAdmin);

    try {
      switch (cmd) {
        case 'kick': {
          if (!canAdmin) return this.send(ws, { t: 'error', msg: 'Admins only.' });
          const targetName = args[0]?.replace(/^@/, '');
          if (!targetName) return this.send(ws, { t: 'error', msg: 'Usage: /kick @name [reason]' });
          const target = this.members().find((m) => m.name.toLowerCase() === targetName.toLowerCase());
          if (!target) return this.send(ws, { t: 'error', msg: 'User not found.' });
          if (target.id === me.id) return this.send(ws, { t: 'error', msg: "Can't kick yourself." });
          const targetRole = await this.getRole(target.id);
          if (targetRole === 'owner') return this.send(ws, { t: 'error', msg: "Can't kick the owner." });
          const reason = args.slice(1).join(' ') || 'No reason given';
          this.send(target.ws, { t: 'error', msg: `Kicked by ${me.name}: ${reason}` });
          target.ws.close(1008, 'kicked');
          this.members().forEach((m) => this.send(m.ws, { t: 'chat', msg: {
            channel: 'general', from: 0, name: 'System', text: `👢 ${target.name} was kicked by ${me.name}: ${reason}`, ts: Date.now()
          }}));
          break;
        }
        case 'silence': {
          if (!canAdmin && !canGroupAdmin) return this.send(ws, { t: 'error', msg: 'Admins or group admins only.' });
          const targetName = args[0]?.replace(/^@/, '');
          if (!targetName) return this.send(ws, { t: 'error', msg: 'Usage: /silence @name [minutes] [channel]' });
          const target = this.members().find((m) => m.name.toLowerCase() === targetName.toLowerCase());
          if (!target) return this.send(ws, { t: 'error', msg: 'User not found.' });
          if (target.id === me.id) return this.send(ws, { t: 'error', msg: "Can't silence yourself." });
          const minutes = Math.max(1, parseInt(args[1]) || 10);
          const channel = args[2] || 'general';
          if (!CHANNELS.includes(channel)) return this.send(ws, { t: 'error', msg: 'Invalid channel.' });
          const until = Date.now() + minutes * 60 * 1000;
          this.sql('INSERT OR REPLACE INTO silences VALUES (?, ?, ?)', channel, target.id, until);
          this.members().forEach((m) => this.send(m.ws, { t: 'chat', msg: {
            channel: 'general', from: 0, name: 'System', text: `🔇 ${target.name} silenced in #${channel} for ${minutes} min by ${me.name}`, ts: Date.now()
          }}));
          break;
        }
        case 'unsilence': {
          if (!canAdmin && !canGroupAdmin) return this.send(ws, { t: 'error', msg: 'Admins or group admins only.' });
          const targetName = args[0]?.replace(/^@/, '');
          if (!targetName) return this.send(ws, { t: 'error', msg: 'Usage: /unsilence @name [channel]' });
          const target = this.members().find((m) => m.name.toLowerCase() === targetName.toLowerCase());
          if (!target) return this.send(ws, { t: 'error', msg: 'User not found.' });
          const channel = args[1] || 'general';
          this.sql('DELETE FROM silences WHERE channel = ? AND member_id = ?', channel, target.id);
          this.members().forEach((m) => this.send(m.ws, { t: 'chat', msg: {
            channel: 'general', from: 0, name: 'System', text: `🔊 ${target.name} unsilenced in #${channel} by ${me.name}`, ts: Date.now()
          }}));
          break;
        }
        case 'add': {
          if (!canAdmin) return this.send(ws, { t: 'error', msg: 'Admins only.' });
          const targetName = args[0]?.replace(/^@/, '');
          const role = args[1]?.toLowerCase();
          if (!targetName || !role) return this.send(ws, { t: 'error', msg: 'Usage: /add @name <admin|group_admin> [channel]' });
          const target = this.members().find((m) => m.name.toLowerCase() === targetName.toLowerCase());
          if (!target) return this.send(ws, { t: 'error', msg: 'User not found.' });
          if (role === 'admin') {
            await this.ctx.storage.sql.exec('INSERT OR REPLACE INTO roles VALUES (?, ?)', target.id, 'admin');
            this.members().forEach((m) => this.send(m.ws, { t: 'chat', msg: {
              channel: 'general', from: 0, name: 'System', text: `⭐ ${target.name} is now an admin (by ${me.name})`, ts: Date.now()
            }}));
            this.pushRoster(); // role changed
          } else if (role === 'group_admin') {
            const channel = args[2] || 'general';
            if (!CHANNELS.includes(channel)) return this.send(ws, { t: 'error', msg: 'Invalid channel.' });
            await this.ctx.storage.sql.exec('INSERT OR REPLACE INTO channel_admins VALUES (?, ?)', channel, target.id);
            this.members().forEach((m) => this.send(m.ws, { t: 'chat', msg: {
              channel: 'general', from: 0, name: 'System', text: `🛡️ ${target.name} is now a group admin for #${channel} (by ${me.name})`, ts: Date.now()
            }}));
            this.pushRoster();
          } else {
            this.send(ws, { t: 'error', msg: 'Role must be admin or group_admin.' });
          }
          break;
        }
        case 'demote': {
          if (!canAdmin) return this.send(ws, { t: 'error', msg: 'Admins only.' });
          const targetName = args[0]?.replace(/^@/, '');
          if (!targetName) return this.send(ws, { t: 'error', msg: 'Usage: /demote @name' });
          const target = this.members().find((m) => m.name.toLowerCase() === targetName.toLowerCase());
          if (!target) return this.send(ws, { t: 'error', msg: 'User not found.' });
          if (target.id === me.id) return this.send(ws, { t: 'error', msg: "Can't demote yourself." });
          const targetRole = await this.getRole(target.id);
          if (targetRole === 'owner') return this.send(ws, { t: 'error', msg: "Can't demote the owner." });
          await this.ctx.storage.sql.exec('DELETE FROM roles WHERE member_id = ?', target.id);
          await this.ctx.storage.sql.exec('DELETE FROM channel_admins WHERE member_id = ?', target.id);
          this.members().forEach((m) => this.send(m.ws, { t: 'chat', msg: {
            channel: 'general', from: 0, name: 'System', text: `📉 ${target.name} demoted to member by ${me.name}`, ts: Date.now()
          }}));
          this.pushRoster();
          break;
        }
        case 'topic': {
          if (!canAdmin && !canGroupAdmin) return this.send(ws, { t: 'error', msg: 'Admins or group admins only.' });
          // Topic stored in chat as a system message for simplicity
          const topic = args.join(' ');
          if (!topic) return this.send(ws, { t: 'error', msg: 'Usage: /topic <text>' });
          // For topic, use the channel from args or default to general
          const channel = args.find(a => CHANNELS.includes(a)) || 'general';
          const entry = { channel, from: 0, name: 'System', text: `📌 Topic set by ${me.name}: ${topic}`, ts: Date.now() };
          this.sql('INSERT INTO chat (channel, msg) VALUES (?, ?)', channel, JSON.stringify(entry));
          this.members().forEach((m) => this.send(m.ws, { t: 'chat', msg: entry }));
          break;
        }
        default:
          this.send(ws, { t: 'error', msg: `Unknown command: ${cmd}` });
      }
    } catch (e) {
      console.error('cmd error', e);
      this.send(ws, { t: 'error', msg: 'Command failed: ' + e.message });
    }
  }

  async join(ws, me, msg) {
    const now = Date.now();
    const fail = this.sql('SELECT n, until FROM fails WHERE ip = ?', me.ip)[0] ?? { n: 0, until: 0 };
    if (now < fail.until) return this.reject(ws, 'Too many wrong passwords. Wait a minute, then try again.');
    const password = String(msg.password ?? '');
    const hash = await sha(`${this.ctx.id}:${password}`);
    let stored = await this.ctx.storage.get('password');
    const isFirst = !stored;
    if (isFirst) {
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
    // First person becomes owner
    if (isFirst) await this.ctx.storage.sql.exec('INSERT INTO roles VALUES (?, ?)', id, 'owner');
    ws.serializeAttachment({ ...me, id, name: String(msg.name || 'anon').slice(0, 32), voice: false });
    const history = Object.fromEntries(CHANNELS.map((c) => [c, this.sql(
      'SELECT msg FROM (SELECT n, msg FROM chat WHERE channel = ? ORDER BY n DESC LIMIT ?) ORDER BY n', c, SEND,
    ).map((r) => JSON.parse(r.msg))]));
    const roles = await this.getMemberRoles();
    const channelAdmins = await this.getChannelAdminMap();
    this.send(ws, { t: 'welcome', id, channels: CHANNELS, history, iceServers, roles, channelAdmins });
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
