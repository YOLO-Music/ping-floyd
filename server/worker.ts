// Room server on Cloudflare: one Durable Object per room name, speaking the same messages as host.ts, so the app
// talks to either. Voice/video never touch it (peer to peer, or Cloudflare TURN when a direct path fails).
// The room sleeps between messages (WebSocket hibernation), so idle members cost nothing; 'ping' is answered without waking it.
import { DurableObject } from 'cloudflare:workers';
import { lockoutKey, sweepFails } from './ip.js';
import { ready as driveReady, driveMessage, driveLinked, oauthCallback, startUpload, verifyUpload, fileStart, deleteFile, streamFile, accessToken } from './drive.js'; // Google Drive for jam audio: the hooks are marked "drive"
import {
  CHANNELS,
  VOICE_CHANNELS,
  isJamVoice,
  chatChannels,
  KEEP,
  SEND,
  PIC_KEEP,
  topicsOf,
  LIMITS,
  nameFrom,
  nonceOf,
  limited,
  shown,
  JOIN_WAIT_MS,
  RESUMES,
  LOCKOUT,
  jamUsed
} from '../shared/rules.ts';
import { plain, str, SEARCH_MAX, searchMatch, searchHit } from '../shared/rules.ts';
import { LITE_SEND, liteOf } from '../shared/rules.ts'; // lite joins (#542)
import { readsOf, mentionOf } from '../shared/rules.ts'; // read state (#744)
import { renameChange } from '../shared/rules.ts';
import { accountHttp, discordCallback, discordDonePage, accounts, siteOf, isPrivate, PRIVATE } from './accounts.js'; // optional accounts: sign-in and settings sync
import { identityOf } from './identity.js'; // signed identities (#541)
export { Accounts } from './accounts.js';
import {
  JAM,
  ownerKeyOf,
  ownerKeysOf,
  jamShown,
  jamSongFor,
  jamChange,
  jamAdd,
  jamMove,
  jamRoom,
  jamLocksOf,
  recOf,
  jamFiles,
  audioOk,
  riffChange,
  riffAdd,
  fileChange,
  fileAdd,
  CHAT_FILE,
  FILE_KEEP_MAX,
  resumeOf
} from '../shared/rules.ts';
import { createRoom } from '../shared/room-core.ts'; // the room logic shared with desktop/host.ts (#504)
import { searchGifs, previewTarget, fetchPreview, PREVIEW_PER_MINUTE, PREVIEW_CACHE_MS, GIF_PAGES_ROOM } from './previews.js'; // GIF search and link previews
import { stickerMessage, stickerNames } from './stickers.js';
import { STICKER_MESSAGE_MAX } from '../shared/stickers.ts';
const IDLE_MS = 90 * 864e5; // a room nobody joins for 90 days is deleted (chat, password, admins): anyone can make rooms
const OFFLINE_MAX = 100; // signed-in accounts listed as Offline (#610; OFFLINE_MAX var: tests); one not seen for IDLE_MS is forgotten
const TRASH_EACH = 40; // Drive files trashed per event (driveTrash)
const WAITING_MAX = 16; // sockets per address that haven't joined yet
const DAY = 864e5;
const DONE_KEEP = 1000; // landed uploads' tickets kept per room, however old, so a retry adds nothing (#1078, #1589)
// shortcut: the newest DONE_KEEP; an older retry uploads again
// The free plan's ~100k Durable Object rows written a day are the whole account's (#523): one address sends at most
// ADDR_WRITES messages that write a UTC day in each room (spend: a join or resume is one, a wrong password WRONG_COST), and
// makes at most ROOMS_MADE rooms in a room's lifetime (the quota object's made), so it costs at most ~5 x 1000 x ~3 rows a
// day. A friend sends a few hundred; one address can never use up anyone else's.
const ADDR_WRITES = 1000;
const PEEK_SCAN = 100; // a peek's summary reads at most this many unread messages in all, from the channels with news (#744; PEEK_SCAN var: tests)
const GRANTS = 20; // access given a day per giver in a room (#544); invite links made a day, too (#545)
const LINK_MS = 7 * DAY; // an invite link works once, this long (#545; LINK_MS var: tests)
const DEAD_LINK = "That invite link doesn't work: it was used, it's over a week old, or it was taken back. Ask for a new one.";
const INVITES = 20; // invites sent a day per person through a room (#547)
const INVITED_ENOUGH = "You've sent a lot of invites today: try again tomorrow.";
const ROOM = /^[a-z0-9-]{1,40}$/; // a room's name, in its address
const WHO = /^(a:[\w-]{1,64}|g:[0-9a-f]{16})$/; // who (#551): an account's or a guest's
const WRONG_COST = 10;
const RENAME_ROWS = 10000; // rows all renames of text channels may rewrite in a room a UTC day, ~3 full channels (RENAME_ROWS var: tests)
const RENAME_FULL = 'Not renamed: it rewrites every message in the channel, and that is more than can be saved today. Try again after 00:00 UTC.';
const ROOMS_MADE = 5;
const WRITES_FULL = 'Slow down: your connection has saved a lot in this room today. Messages and changes work again at 00:00 UTC.';
const today = (w, day) => (w?.day === day ? w.n : 0); // a socket's writes, if counted today
// messages that may write, each one of the sender's budget; not a kick or ban (an admin can always remove someone, and
// each needs a join, which counts), nor opening a song (a read)
const WRITES = new Set(['chat', 'forward', 'react', 'edit', 'delete', 'pin', 'vote', 'avatar', 'profile', 'event', 'board', 'emoji', 'sticker', 'jam', 'admin', 'read', 'drive']);
const FREE = new Set(['sticker:get', 'drive:status', 'jam:open', 'admin:kick', 'admin:ban', 'admin:disconnect']);
// Jam audio stored in all rooms together (the free plan's 5 GB of Durable Object storage is the whole account's, and
// anyone can make rooms): the quota object keeps each room's total and the open tickets' bytes (JAM_ACCOUNT_MAX: tests)
const ACCOUNT_MAX = 3.5 * 2 ** 30;
const SERVER_FULL = 'The server is full of recordings (all rooms together): delete a song, some takes or riffs first.';
// A room's storage while the server is private (#642: only a few trusted rooms exist), else JAM.ROOM_MAX; JAM_ROOM_MAX: tests
const roomMax = (env) => Number(env.JAM_ROOM_MAX) || (isPrivate(env) ? 2 ** 30 : JAM.ROOM_MAX);
// A message's blob in jam_chunks: a riff's audio, or a chat file's (#642). The same text everywhere: SQLite uses a
// partial index (chat_stored, chat_stored_blob) only for a WHERE term written as in its definition.
const BLOB = "coalesce(json_extract(msg, '$.riff.blob'), json_extract(msg, '$.file.blob'))";
// chat files whose stored copy may go (expiry, a full room): not pinned, oldest first
const DROPPABLE = `${BLOB} IS NOT NULL AND json_extract(msg, '$.file') IS NOT NULL AND json_extract(msg, '$.pinned') IS NOT 1`;

const REPO = 'YOLO-Music/ping-floyd';

// Rooms that have had people in voice, kept by one extra Durable Object (not a room: room names have no "!").
const registry = (env) => env.ROOMS.get(env.ROOMS.idFromName('registry!'));
// The account-wide jam audio ledger (reserve, settle), another such object
const quota = (env) => env.ROOMS.get(env.ROOMS.idFromName('quota!'));

// Another room's newest message times for a member's rail dot (#275; Room.peek): a GET with the key its welcome gave,
// answered from Cloudflare's cache for a minute (the key is in the URL: one entry per room and key in each Cloudflare data
// center). That stops bursts (focus events, several tabs); friends in other cities, polling every 5 min, mostly miss it, so
// count about one Durable Object request per poll (30 people x 3 other rooms x 12 an hour x 10 h ~ 11k a day of 100k).
async function peek(req, env, room, ctx) {
  if (req.method !== 'GET') return new Response(null, { status: 405 });
  const hit = await caches.default.match(req);
  if (hit) return hit;
  const res = await env.ROOMS.get(env.ROOMS.idFromName(room)).fetch(req);
  if (res.ok) ctx.waitUntil(caches.default.put(req, res.clone()));
  return res;
}

export default {
  async fetch(req, env, ctx) {
    const { pathname, hostname } = new URL(req.url);
    // workers.dev is only the deploy's door (Cloudflare's bot check 403s GitHub's runners on our domain): /busy, and
    // deploy.yml's health check (scripts/cd.js health: the update feed and a join to a throwaway ci-health-* room)
    if (hostname.endsWith('.workers.dev') && pathname !== '/busy' && !/^\/(update\/|room\/ci-health-[a-z0-9]+$)/.test(pathname)) return new Response('Not here.', { status: 404 });
    // How many people are in voice right now, in all rooms: a manual Deploy run with deploy_now off waits for 0 (a
    // deploy restarts every room; releases deploy right away, seamless reconnect keeps calls up). A number, no names.
    // shortcut: open to anyone; asks each known room at most once per 30 s (inVoice); put it behind a secret if someone hammers it.
    if (pathname === '/busy') return Response.json({ inVoice: await registry(env).inVoice() }, { headers: { 'Cache-Control': 'no-store' } });
    if (pathname === '/oauth/google') return oauthCallback(req, env); // drive: an admin linking Google Drive comes back here
    if (pathname === '/auth/discord/done') return discordDonePage(req); // the desktop's page after the callback (its proof in a cookie)
    if (pathname === '/auth/discord' || pathname === '/oauth/discord') return discordCallback(req, env); // Sign in with Discord comes back here (accounts.js); /oauth/discord: flows started before #556
    if (pathname.startsWith('/account/')) return accountHttp(req, env); // optional accounts (accounts.js)
    // App updates (electron-updater's generic provider, "publish" in the app's package.json): /update/<file> goes to that
    // file of the public repo's latest release; GitHub redirects on to the asset, or 404s a file the release lacks.
    const file = pathname.match(/^\/update\/([\w.-]+)$/)?.[1];
    if (file) return Response.redirect(`https://github.com/${REPO}/releases/latest/download/${file}`, 302);
    const [, room, jam] = pathname.match(/^\/room\/([a-z0-9-]{1,40})(\/jam\/.*|\/peek)?$/) ?? []; // jam: audio up/downloads (Room.jamHttp)
    if (!room) return new Response('Ping Floyd room server. Rooms are at /room/<name>.', { status: 404 });
    if (jam === '/peek') return peek(req, env, room, ctx);
    if (!jam && req.headers.get('Upgrade') !== 'websocket') return new Response('Expected a WebSocket.', { status: 426 });
    return env.ROOMS.get(env.ROOMS.idFromName(room)).fetch(req);
  }
};

const sha = async (s) => [...new Uint8Array(await crypto.subtle.digest('SHA-256', new TextEncoder().encode(s)))].map((b) => b.toString(16).padStart(2, '0')).join('');

export class Room extends DurableObject {
  // In memory only, made on first use: a sleeping room forgets them. Times: rules.js limited's map, per address or member.
  declare joinTimes: Times;
  declare keyAsked: number; // when the Accounts key was last asked for (signedIn)
  declare heardKey: { kid: string; key: string }; // the Accounts key, asked for but not stored yet (signedIn)
  declare renameTimes: Times;
  declare reported: number;
  declare nearlyFull: boolean; // past 80% of its storage, as the admins were last told (#644)
  declare busy: { at: number; n: Promise<number> } | null;
  declare jamUploading: number;
  declare trashing: boolean;
  declare tables: boolean;
  declare life: number | undefined;
  declare roomCore: ReturnType<typeof createRoom>; // core(): its rations and caches are in memory too
  constructor(ctx, env) {
    super(ctx, env);
    ctx.setWebSocketAutoResponse(new WebSocketRequestResponsePair('ping', 'pong'));
  }
  schema() {
    this.ctx.storage.sql.exec(`CREATE TABLE IF NOT EXISTS chat (n INTEGER PRIMARY KEY, channel TEXT, msg TEXT);
      CREATE TABLE IF NOT EXISTS fails (ip TEXT PRIMARY KEY, n INTEGER, until INTEGER);
      CREATE TABLE IF NOT EXISTS bans (ip TEXT PRIMARY KEY);
      CREATE TABLE IF NOT EXISTS admins (hash TEXT PRIMARY KEY);
      CREATE TABLE IF NOT EXISTS admin_accounts (who TEXT, hash TEXT, PRIMARY KEY (who, hash)) WITHOUT ROWID; -- admin by account (#749): a signed-in admin's a:<sub>, with each admin key it came with (removing admin deletes those too)
      CREATE TABLE IF NOT EXISTS pics (id INTEGER PRIMARY KEY, pic TEXT);
      CREATE TABLE IF NOT EXISTS profiles (id INTEGER PRIMARY KEY, profile TEXT);
      CREATE TABLE IF NOT EXISTS seen (who TEXT PRIMARY KEY, name TEXT, pic TEXT, seen INTEGER) WITHOUT ROWID; -- signed-in accounts that joined (#610)
      CREATE TABLE IF NOT EXISTS jam_songs (id TEXT PRIMARY KEY, song TEXT);
      CREATE TABLE IF NOT EXISTS jam_chunks (blob TEXT, n INTEGER, data BLOB, PRIMARY KEY (blob, n)) WITHOUT ROWID;
      CREATE TABLE IF NOT EXISTS grants (who TEXT PRIMARY KEY, by TEXT, at INTEGER); -- access by who (#544): by is the giver's who, or password/admin (the migration)
      CREATE TABLE IF NOT EXISTS links (hash TEXT PRIMARY KEY, by TEXT, until INTEGER, uses INTEGER, key TEXT) WITHOUT ROWID; -- invite links (#545): the code's SHA-256 only; by: its maker's who; uses: left (1, then 0: kept until it expires, for the day's ration); key: the maker's admin key's hash, if they had one
      CREATE TABLE IF NOT EXISTS resumes (id INTEGER PRIMARY KEY, hash TEXT); -- seamless reconnect: each id's resume secret, hashed
      CREATE TABLE IF NOT EXISTS reads (who TEXT, channel TEXT, ts INTEGER, PRIMARY KEY (who, channel)) WITHOUT ROWID; -- each who's last read message time per channel (#744)
      CREATE INDEX IF NOT EXISTS chat_by_channel ON chat (channel, n);
      CREATE INDEX IF NOT EXISTS chat_pins ON chat (channel, n) WHERE json_extract(msg, '$.pinned') IS 1; -- only pinned rows
      DROP INDEX IF EXISTS chat_riffs; DROP INDEX IF EXISTS chat_riff_blob; -- riffs only: chat_stored took over (#642)
      CREATE INDEX IF NOT EXISTS chat_stored ON chat (n) WHERE ${BLOB} IS NOT NULL; -- only riffs and stored chat files: riffs()
      CREATE INDEX IF NOT EXISTS chat_stored_blob ON chat (${BLOB}) WHERE ${BLOB} IS NOT NULL; -- freeRiffs: is a blob still listed? a 1-row lookup
      CREATE INDEX IF NOT EXISTS chat_kept ON chat (n) WHERE json_extract(msg, '$.drive') IS NOT NULL; -- only files kept in the Drive: keptFile()
      CREATE INDEX IF NOT EXISTS chat_images ON chat (channel, n) WHERE json_extract(msg, '$.image') IS NOT NULL`); // only pictures: postChat's preview trim
  }
  async channels() {
    return (await this.ctx.storage.get('channels')) ?? CHANNELS;
  }
  async topics() {
    return (await this.ctx.storage.get('topics')) ?? {};
  } // channel -> topic text
  // where a message to c may go: the channels, plus c when it is a live song's chat (rules.js chatChannels; a row read only then)
  chats(c) {
    return chatChannels(this.ctx.storage.kv.get('channels') ?? CHANNELS, c, this.songLive(c) ? [c.slice(4)] : []);
  }
  songLive(c) {
    return isJamVoice(c) && this.sql('SELECT 1 FROM jam_songs WHERE id = ?', c.slice(4)).length > 0;
  } // `jam:<id>` of a song still in the room
  // a channel's newest SEND messages (deletes left out), oldest first: a welcome's, and a song chat's when the song is opened
  lastOf(c) {
    return this.sql("SELECT msg FROM (SELECT n, msg FROM chat WHERE channel = ? AND json_extract(msg, '$.deleted') IS NULL ORDER BY n DESC LIMIT ?) ORDER BY n", c, SEND).map((r) => JSON.parse(r.msg));
  }
  async voiceChannels() {
    return (await this.ctx.storage.get('voiceChannels')) ?? VOICE_CHANNELS;
  }

  async alarm() {
    // only members keep a room: a stranger's socket that never joined goes with it
    if (this.members().length) return this.ctx.storage.setAlarm(Date.now() + (Number(this.env.ROOM_IDLE_MS) || IDLE_MS));
    for (const ws of this.ctx.getWebSockets())
      try {
        ws.close(1001, 'room deleted');
      } catch {}
    await quota(this.env).settle(this.ctx.id.toString(), 0); // its audio leaves the account's ledger (a failure retries the alarm)
    if (this.members().length) return this.ctx.storage.setAlarm(Date.now() + (Number(this.env.ROOM_IDLE_MS) || IDLE_MS)); // joined while we waited
    await this.erase();
  }
  // Everything the room keeps goes. A room made again under this name starts from nothing: no tables until its first
  // write (deleteAll drops them; sql makes them again), and a new core (no old magic words or baby talk)
  async erase() {
    await this.ctx.storage.deleteAlarm();
    await this.ctx.storage.deleteAll();
    this.tables = false;
    this.life = (this.life ?? 0) + 1; // an upload still on its way belongs to the room that was (jamHttp)
    this.roomCore = undefined;
  }
  // An admin deleted the room (Room settings' Danger zone): erased first (storage calls hold the input gate: no join
  // lands meanwhile), then everyone out at once, told why, their apps forget it (code deleted); a socket left without an
  // id, so its close stores nothing
  async destroy(why) {
    await this.erase();
    for (const ws of this.ctx.getWebSockets()) {
      const { ip } = ws.deserializeAttachment() ?? {};
      ws.serializeAttachment({ ip });
      this.reject(ws, why, 'deleted');
    }
    // its audio leaves the account's ledger; a failure retries in the alarm (an empty room: settle, nothing left to erase)
    await quota(this.env)
      .settle(this.ctx.id.toString(), 0)
      .catch(() => this.ctx.storage.setAlarm(Date.now() + 60000));
  }

  fetch(req) {
    const jam = new URL(req.url).pathname.match(/^\/room\/[a-z0-9-]+(\/jam\/.*)$/)?.[1]; // checked by the Worker
    if (jam) return this.jamHttp(req, jam);
    if (/^\/room\/[a-z0-9-]+\/peek$/.test(new URL(req.url).pathname)) return this.peek(req);
    // Strangers: an address's sockets that haven't joined within JOIN_WAIT_MS are closed as its next one comes in (no
    // timer: a pending one keeps the room from hibernating; the alarm closes any left), and at most WAITING_MAX wait.
    // Members' sockets don't count, so a household's seamless reconnects are never refused.
    const ip = lockoutKey(req.headers.get('CF-Connecting-IP') ?? 'local'),
      now = Date.now();
    let waiting = 0;
    for (const ws of this.ctx.getWebSockets(ip)) {
      const { id, at = 0 } = ws.deserializeAttachment() ?? {};
      if (id) continue;
      if (now - at < (Number(this.env.JOIN_WAIT_MS) || JOIN_WAIT_MS)) waiting++;
      else
        try {
          ws.close(1008, 'join first');
        } catch {}
    }
    if (waiting >= WAITING_MAX) return new Response('Too many connections from your address.', { status: 429 });
    const [client, server] = Object.values(new WebSocketPair());
    this.ctx.acceptWebSocket(server, [ip]); // tagged: getWebSockets(ip)
    const room = new URL(req.url).pathname.slice(6); // /room/<name>, checked by the Worker
    // aud: this room's origin as the app dialled it (a signed identity's, #541): only until the join
    server.serializeAttachment({ ip, room, at: now, aud: new URL(req.url).origin.replace(/^http/, 'ws') });
    return new Response(null, { status: 101, webSocket: client });
  }

  // GET /room/<name>/peek?key=<welcome.peek>: { latest: { channel: the newest message's ts } } for a member's rail dot (the
  // Worker's peek caches it). The key is a hash of the room's password hash, which never leaves the room: a password change
  // ends every key, and so does a kick or ban (peekSalt: the removed member's key stops working; those here get the new one).
  // A guess can't be checked offline. Anything else is a bare 403, whether the room exists or not.
  // Reads ~1 row per channel, writes nothing.
  async peek(req) {
    const cors = { 'Access-Control-Allow-Origin': '*' }; // the desktop app's page is a file
    const url = new URL(req.url);
    // a private server: the peeker's signed identity (id=) must be an allowed account's, as for a join
    const signed = url.searchParams.get('id') ? await this.signedIn(url.searchParams.get('id'), url.origin.replace(/^http/, 'ws')) : null;
    if (isPrivate(this.env) && !signed?.ok) return new Response('Private.', { status: 403, headers: cors });
    const stored = await this.ctx.storage.get('password'),
      key = url.searchParams.get('key');
    // an invite-only room (no password, #544) has its salt alone: set when the password was removed
    if (!(stored || (await this.ctx.storage.get('peekSalt'))) || !key || key !== (await this.peekKey(stored))) return new Response('No.', { status: 403, headers: cors });
    const latest = {};
    for (const c of await this.channels()) {
      const ts = this.newest(c);
      if (ts) latest[c] = ts;
    }
    return Response.json({ latest, ...(signed && this.summary(`a:${signed.sub}`, latest)) }, { headers: { ...cors, 'Cache-Control': 'max-age=60' } });
  }
  // A signed-in peeker's unread summary (#744): their read times here and, per channel read before, how many messages after
  // it mention them (by their name here, from seen) or @everyone; counts only, never the messages. Reads at most
  // PEEK_SCAN unread messages in all, newest first, plus one read row per channel where its walk stops.
  summary(who, latest) {
    const reads = this.readsOf(who),
      name = this.sql('SELECT name FROM seen WHERE who = ?', who)[0]?.name,
      named = (m) => mentionOf(['everyone', ...(name ? [name] : [])]).test(m.text ?? ''), // a new RegExp each: 'g' keeps lastIndex
      mentions = {};
    if (!Object.keys(reads).length) return null;
    let left = Number(this.env.PEEK_SCAN) || PEEK_SCAN; // shared by the channels: rows already read don't spend it
    for (const c of Object.keys(latest).filter((c) => reads[c] && latest[c] > reads[c])) {
      if (left <= 0) break;
      let n = 0;
      // a cursor reads rows only as it's walked (as search's): stopping at the first read row stops the reads. Not
      // ts > ? in SQL: SQLite would scan the rest of the channel for more.
      for (const { msg } of this.ctx.storage.sql.exec('SELECT msg FROM chat WHERE channel = ? ORDER BY n DESC', c)) {
        const m = JSON.parse(msg as string);
        if (m.ts <= reads[c] || left-- <= 0) break;
        if (!m.deleted && !m.fwd && named(m)) n++;
      }
      if (n) mentions[c] = n;
    }
    return { reads, mentions };
  }

  newest(c) {
    return this.sql("SELECT json_extract(msg, '$.ts') AS ts FROM chat WHERE channel = ? AND json_extract(msg, '$.deleted') IS NULL ORDER BY n DESC LIMIT 1", c)[0]?.ts;
  } // a channel's newest message time (deletes skipped): peek's, and a lite welcome's

  // no salt until the first kick or ban: the keys apps already hold stay good
  async peekKey(hash) {
    const salt = await this.ctx.storage.get('peekSalt');
    return sha(salt ? `peek:${hash ?? ''}:${salt}` : `peek:${hash}`);
  }
  // An address's daily write budget in this room (ADDR_WRITES a UTC day; WRITES_DAY_MS: tests). Each socket counts its
  // own in its attachment (w), which survives the room going to sleep (a quiet minute must not reset it) and costs no
  // write; a socket that closes or leaves the roster adds its count to the stored 'writes' (fold). Why not, or counts cost.
  day() {
    return Math.floor(Date.now() / (Number(this.env.WRITES_DAY_MS) || DAY));
  }
  // the writes an address has spent today in this room
  spent(ip) {
    const day = this.day(),
      kept: any = this.ctx.storage.kv.get('writes');
    return (kept?.day === day ? (kept.by[ip] ?? 0) : 0) + this.ctx.getWebSockets(ip).reduce((s, x) => s + today(x.deserializeAttachment()?.w, day), 0);
  }
  spend(ws, me, cost = 1) {
    const day = this.day();
    if (this.spent(me.ip) >= (Number(this.env.ADDR_WRITES) || ADDR_WRITES)) return WRITES_FULL;
    me.w = { day, n: today(me.w, day) + cost };
    ws.serializeAttachment(me);
  }
  // #667: a text rename rewrites every stored message of the channel, so it costs the rows it writes (each row and its
  // index rows, and the read places), checked before anything changes. A big channel is more than a day's budget: it needs
  // half a day's left and uses the day up, and the room's own allowance (RENAME_ROWS) caps them all together.
  renameFits(ws, me, msg) {
    const { from, to } = me.admin ? renameChange(this.ctx.storage.kv.get('channels') ?? CHANNELS, msg) : ({} as any);
    if (!to) return true; // not a rename that will happen: the core answers
    const [{ rows }] = this.sql(
      `SELECT COALESCE(SUM(2 + (json_extract(msg, '$.pinned') IS 1) + (json_extract(msg, '$.image') IS NOT NULL) + 2 * (${BLOB} IS NOT NULL) + (json_extract(msg, '$.drive') IS NOT NULL)), 0) AS rows FROM chat WHERE channel = ?`,
      from
    );
    const [{ n }] = this.sql('SELECT COUNT(*) AS n FROM reads WHERE channel IN (?, ?)', from, to);
    const cost = rows + 2 * n + 2; // a read place moves its key (2); the channel list and the topics
    const day = this.day(),
      limit = Number(this.env.ADDR_WRITES) || ADDR_WRITES,
      room: any = this.ctx.storage.kv.get('renamed'),
      used = room?.day === day ? room.rows : 0;
    if (used + cost > (Number(this.env.RENAME_ROWS) || RENAME_ROWS) || this.spent(me.ip) + Math.min(cost, Math.ceil(limit / 2)) > limit) return false;
    this.ctx.storage.kv.put('renamed', { day, rows: used + cost });
    me.w = { day, n: today(me.w, day) + cost - 1 }; // this message's 1 is spent already
    ws.serializeAttachment(me);
    return true;
  }
  fold({ ip, w }) {
    const kv = this.ctx.storage.kv;
    if (w?.day !== this.day() || (!kv.get('password') && kv.get('made') === undefined)) return; // a room nobody made keeps no storage (#573); an invite-only one has made (#544), as join checks
    const kept: any = this.ctx.storage.kv.get('writes'),
      by = kept?.day === w.day ? kept.by : {};
    this.ctx.storage.kv.put('writes', { day: w.day, by: { ...by, [ip]: (by[ip] ?? 0) + w.n } });
  }
  // The tables are made on the first write, not when the object wakes: a peek, a stranger's socket or a refused join for
  // a name nobody made must leave nothing behind (#573: each schema is ~86 KB, kept for ever, as no alarm is set). Until
  // then a SELECT finds no rows, as the empty tables would.
  sql(query: string, ...args): any[] {
    if (!this.tables) {
      if (/^\s*SELECT\b/i.test(query) && !this.ctx.storage.sql.exec("SELECT 1 FROM sqlite_master WHERE name = 'chat'").toArray().length) return [];
      this.schema(); // IF NOT EXISTS: a room made by an older version gets what's new
      this.tables = true;
    }
    return this.ctx.storage.sql.exec(query, ...args).toArray();
  }
  // the shared room core (#504), made on first use. Its port: members from the sockets' attachments, the channels from
  // the sync KV API (the same keys storage.get reads)
  core() {
    return (this.roomCore ??= createRoom({
      members: () => this.members(),
      send: (m, msg) => this.send(m.ws, msg),
      update: (m, patch) => {
        const { ws, ...a } = Object.assign(m, patch); // m too: the core reads its own member after a change
        ws.serializeAttachment(Object.fromEntries(Object.entries(a).filter(([, v]) => v !== undefined)));
      },
      exempt: () => false,
      roster: (gone) => this.pushRoster(undefined, gone),
      chats: (c) => this.chats(c),
      kv: { get: (k) => this.ctx.storage.kv.get(k), put: (k, v) => this.ctx.storage.kv.put(k, v) },
      source: (src) => this.source(src),
      pic: (m, pic) => (pic ? this.sql('INSERT OR REPLACE INTO pics VALUES (?, ?)', m.id, pic) : this.sql('DELETE FROM pics WHERE id = ?', m.id)),
      profile: (m, profile) => this.sql('INSERT OR REPLACE INTO profiles VALUES (?, ?)', m.id, JSON.stringify(profile)),
      // into voice: noted in the registry (/busy), a write: past the address's budget voice still works, unnoted
      voiced: ({ ws, ...m }) => {
        if (m.room && !this.spend(ws, m)) return registry(this.env).note(m.room);
      },
      rekey: () => this.rekey(),
      chat: {
        add: (entry) => this.saveChat(entry),
        get: (_c, id) => {
          const row = this.sql('SELECT msg FROM chat WHERE n = ?', id)[0];
          return row && JSON.parse(row.msg);
        },
        put: (entry) => this.sql('UPDATE chat SET msg = ? WHERE n = ?', JSON.stringify(entry), entry.id),
        // only pinned rows, ≤ 50: the chat_pins index, which SQLite uses only for the same WHERE term
        pinned: (c) =>
          this.sql("SELECT json_remove(msg, '$.image', '$.w', '$.h', '$.byKey') AS msg FROM chat WHERE channel = ? AND json_extract(msg, '$.pinned') IS 1 ORDER BY n", c).map((r) => JSON.parse(r.msg)),
        search: (spec) => this.search(spec),
        last: (c) => this.lastOf(c),
        // the messages after since, as peek. The boundary (the last message at or before since) is looked for only among
        // the newest LITE_SEND + 1, so a since of 0 or older than the channel reads ~50 rows, not all
        after: (c, since) =>
          this.sql(
            "SELECT msg FROM (SELECT n, msg FROM chat WHERE channel = ? AND n > IFNULL((SELECT n FROM (SELECT n, msg FROM chat WHERE channel = ? ORDER BY n DESC LIMIT ?) WHERE json_extract(msg, '$.ts') <= ? ORDER BY n DESC LIMIT 1), 0) AND json_extract(msg, '$.ts') > ? AND json_extract(msg, '$.deleted') IS NULL ORDER BY n DESC LIMIT ?) ORDER BY n",
            c,
            c,
            LITE_SEND + 1,
            since,
            since,
            LITE_SEND
          ).map((r) => JSON.parse(r.msg)),
        newest: (c) => this.newest(c),
        rename: (from, to) => {
          this.sql("UPDATE chat SET channel = ?1, msg = json_set(msg, '$.channel', ?1) WHERE channel = ?2", to, from);
          this.sql('DELETE FROM reads WHERE channel = ?', to); // left by an earlier channel of that name
          this.sql('UPDATE reads SET channel = ? WHERE channel = ?', to, from);
        },
        drop: (c) => {
          this.keepLast();
          if (this.freeRiffs(this.sql(`DELETE FROM chat WHERE channel = ? RETURNING ${BLOB} AS blob, json_extract(msg, '$.drive') AS drive`, c))) return this.jamReport();
        },
        // a deleted riff's audio, and a deleted file kept in the Drive to its trash (keepFile)
        free: async (blobs, trash) => {
          if (trash) this.trashLater([trash]);
          if (this.freeRiffs(blobs.map((blob) => ({ blob })))) await this.jamReport();
          if (trash) await this.driveTrash();
        }
      },
      jam: {
        songs: () => this.jamSongs(),
        change: (me, msg, upload) => this.jamChange(me, msg, upload),
        ticket: ({ ws, ...me }, change, msg) => this.jamTicket(ws, me, change, msg),
        save: (change) => this.jamSave(change)
      },
      guard: {
        ban: (m) => {
          this.sql('INSERT OR IGNORE INTO bans VALUES (?)', m.ip);
          if (!m.who) return;
          this.sql('DELETE FROM grants WHERE who = ?', m.who); // a ban ends their access too; a kick doesn't
          this.sql('INSERT OR IGNORE INTO bans VALUES (?)', m.who); // nor from another address
        },
        unban: () => this.sql('DELETE FROM bans')
      },
      people: () => ({
        pics: Object.fromEntries(this.sql('SELECT id, pic FROM pics').map((r) => [r.id, r.pic])),
        profiles: Object.fromEntries(this.sql('SELECT id, profile FROM profiles').map((r) => [r.id, JSON.parse(r.profile)]))
      }),
      // out of the roster now; its close cleans nothing up (pics, profile) under an id given back
      drop: ({ ws, ...m }, resumed) => {
        this.fold(m);
        ws.serializeAttachment({ ip: m.ip });
        try {
          ws.close(1000, resumed ? 'resumed' : 'replaced');
        } catch {}
      },
      remove: ({ ws, ...m }, why) => {
        this.fold(m);
        ws.serializeAttachment({ ip: m.ip }); // out of the roster now, not when the close lands
        this.sql('DELETE FROM resumes WHERE id = ?', m.id); // and no way back under that id
        this.forget(m.who); // and not listed as Offline (#610)
        this.reject(ws, why);
      },
      promote: (m, on) => this.promote(m, on),
      destroy: (_me, why) => this.destroy(why),
      reads: {
        get: (who) => this.readsOf(who),
        // a row each: the first was spent with the message, the rest as a chat file's ticket
        put: ({ ws, ...me }, reads) => {
          const n = Object.keys(reads).length;
          if (n > 1 && this.spend(ws, me, n - 1)) return false;
          for (const [c, ts] of Object.entries(reads)) this.sql('INSERT INTO reads VALUES (?1, ?2, ?3) ON CONFLICT (who, channel) DO UPDATE SET ts = ?3', me.who, c, ts);
        }
      },
      myinstants: this.env.MYINSTANTS,
      rowBudget: true
    }));
  }
  // someone may have lost access (a kick or ban, open turned off, access removed): a new peek salt ends their peek key
  // (one write), and everyone here but `except` gets the new one
  async rekey(except?) {
    await this.ctx.storage.put('peekSalt', crypto.randomUUID());
    const peek = await this.peekKey(await this.ctx.storage.get('password'));
    this.members().forEach((m) => (!except || m.who !== except) && this.send(m.ws, { t: 'peek', peek }));
  }
  send(ws, msg) {
    try {
      ws.send(JSON.stringify(msg));
    } catch {}
  } // closing sockets throw; nothing to do
  // Members live in their sockets' attachments, so they survive the room going to sleep.
  members(except?) {
    return this.ctx
      .getWebSockets()
      .filter((ws) => ws !== except)
      .map((ws) => ({ ws, ...ws.deserializeAttachment() }))
      .filter((m) => m.id)
      .sort((a, b) => a.id - b.id); // join order, like host.ts
  }
  pushRoster(except?, gone?) {
    const members = this.members(except);
    const msg = {
      t: 'members',
      ...(gone && { gone }),
      members: members.map((m) => ({
        id: m.id,
        name: m.name,
        ...(m.who && { who: m.who }),
        ...(m.dl && { device: m.dl }),
        voice: m.voice,
        admin: !!m.admin,
        ...(m.lite && { lite: true }),
        ...recOf(m),
        ...(m.voice && m.clip && { clip: true }),
        ...m.st,
        ...(m.voice && m.mic)
      }))
    };
    members.forEach((m) => this.send(m.ws, msg));
  }
  reject(ws, msg, code?) {
    this.send(ws, { t: 'error', msg, ...(code && { code }) });
    ws.close(1008, 'rejected');
  }

  async webSocketMessage(ws, raw) {
    if (typeof raw !== 'string' || raw.length > STICKER_MESSAGE_MAX) return ws.close(1009, 'too big');
    let msg: Untrusted;
    try {
      msg = JSON.parse(raw);
    } catch {
      return;
    }
    if (!msg || typeof msg !== 'object') return;
    const me = ws.deserializeAttachment();
    if (!me.id) return msg.t === 'join' && this.join(ws, me, msg);
    if (WRITES.has(msg.t as string) && !(typeof msg.do === 'string' && FREE.has(`${msg.t}:${msg.do}`))) {
      const error = this.spend(ws, me);
      if (error)
        return msg.t === 'read' ? undefined : this.send(ws, msg.t === 'jam' && Number.isInteger(msg.req) ? { t: 'jamTicket', req: msg.req, error } : { t: 'notice', text: error, ...nonceOf(msg) }); // a read in the background: no notice
    }
    if (msg.t === 'admin' && msg.do === 'renamechannel' && !this.renameFits(ws, me, msg)) return this.send(ws, { t: 'notice', text: RENAME_FULL });
    if (msg.t === 'jam' && msg.do === 'uploaded') {
      await this.jamUploaded(ws, me, msg); // a take that went to the room's Drive (the room server's own)
      return this.driveTrash();
    }
    const done = this.core().message({ ws, ...me }, msg); // the shared room core's types (#504), after the write budget
    if (done !== false) {
      await done;
      if (msg.t === 'jam') await this.driveTrash(); // a deleted song's or take's Drive files
      return;
    }

    if (msg.t === 'leave') {
      this.forget(me.who); // Leave (#610)
    } else if (msg.t === 'admin') {
      await this.admin(ws, me, msg);
    } else if (msg.t === 'grant') {
      await this.grant(ws, me, msg);
    } else if (msg.t === 'invite') {
      this.invite(ws, me, msg);
    } else if (msg.t === 'link') {
      await this.link(ws);
    } else if (msg.t === 'drive') {
      await driveMessage(this, ws, me, msg); // drive: status (anyone), link and unlink (admins)
    } else if (msg.t === 'gifs') {
      const q = plain(msg.q, 50).toLowerCase(),
        pos = plain(msg.pos, 200), // never String(): {toString: 1} throws
        stickers = msg.stickers === true; // the picker's Stickers tab (#623)
      // rationed per address: a stranger's many sockets share one ration
      const found = await this.core().searchOnce('gifs', me, `${q}\n${pos}\n${stickers}`, LIMITS.gifs, () => searchGifs(this.env, q, pos, stickers));
      this.send(ws, { t: 'gifs', q, pos, ...(stickers && { stickers }), ...found });
    } else if (msg.t === 'sticker') {
      await stickerMessage(this, ws, me, msg);
    } else if (msg.t === 'preview') {
      const url = typeof msg.url === 'string' && msg.url.length <= 500 ? msg.url : '';
      const target = previewTarget(url); // cached per page, so every way of writing one link shares a fetch
      this.send(ws, {
        t: 'preview',
        url,
        ...(target
          ? await this.core().searchOnce(
              target.provider === 'gif' ? 'gifpage' : 'preview',
              me,
              target.page,
              { n: PREVIEW_PER_MINUTE, error: 'Too many link previews this minute.', room: target.provider === 'gif' ? GIF_PAGES_ROOM : undefined },
              () => fetchPreview(this.env, target),
              PREVIEW_CACHE_MS
            )
          : { error: 'No preview for that link.' })
      });
    }
  }

  // A new chat message: stored (the row's n is its id, stored in it too; no n is given out twice: a deleted message
  // leaves a tombstone row, and keepLast covers rows that go), the channel trimmed now and then (the core sends it); done: the ledger's report of freed audio
  saveChat(entry) {
    const { channel } = entry;
    const [{ top }] = this.sql('SELECT COALESCE(MAX(n), 0) AS top FROM chat');
    const n = Math.max(top, this.ctx.storage.kv.get<number>('lastMsg') ?? 0) + 1;
    entry = { ...entry, id: n };
    this.sql('INSERT INTO chat (n, channel, msg) VALUES (?, ?, ?)', n, channel, JSON.stringify(entry));
    if (entry.image)
      this.sql(
        `UPDATE chat SET msg = json_remove(msg, '$.image', '$.w', '$.h') WHERE channel = ? AND json_extract(msg, '$.image') IS NOT NULL
      AND n < (SELECT n FROM chat WHERE channel = ? AND json_extract(msg, '$.image') IS NOT NULL ORDER BY n DESC LIMIT 1 OFFSET ?)`,
        channel,
        channel,
        PIC_KEEP - 1
      );
    // trimmed after 1 message in 50 on average, not every one: each trim reads ~KEEP rows, and the free plan counts rows
    // read per day. By chance, not every 50th n (global across channels): a client could time its messages so the 50th
    // always lands in another channel and grow its own for ever. Pins stay; a trimmed riff's audio goes. CHAT_KEEP: tests
    // make it small, and get every 50th n, so they can tell when it runs.
    const freed =
      (this.env.CHAT_KEEP ? n % 50 === 0 : Math.random() < 1 / 50) &&
      this.freeRiffs(
        this.sql(
          `DELETE FROM chat WHERE channel = ? AND n <= (SELECT n FROM chat WHERE channel = ? ORDER BY n DESC LIMIT 1 OFFSET ?)
      AND json_extract(msg, '$.pinned') IS NOT 1 RETURNING ${BLOB} AS blob, json_extract(msg, '$.drive') AS drive`,
          channel,
          channel,
          Number(this.env.CHAT_KEEP) || KEEP
        )
      );
    return { entry, done: freed ? this.jamReport() : undefined };
  }
  // Before a channel's or song's rows go: the highest number yet, so theirs are not given out again (#1608). A row
  // written per delete, none per message. (The history trim keeps each channel's newest, so it needs no call.)
  keepLast() {
    const [{ top }] = this.sql('SELECT COALESCE(MAX(n), 0) AS top FROM chat');
    if (top > (this.ctx.storage.kv.get<number>('lastMsg') ?? 0)) this.ctx.storage.kv.put('lastMsg', top);
  }
  // The stored message a forward copies, or null: only from a channel that exists (a song's chat while the song does)
  source(src) {
    const n = Number(src?.id);
    const row = typeof src?.channel === 'string' && this.chats(src.channel).includes(src.channel) && Number.isInteger(n) && this.sql('SELECT msg FROM chat WHERE n = ?', n)[0];
    const m = row && JSON.parse(row.msg);
    return m && m.channel === src.channel ? m : null;
  }
  // Riffs and stored chat files in chat (rules.js): their blobs, counted in the jam caps and kept by join's cleanup. Reads
  // only those rows (the chat_stored index). A chat file has no `by`: it never counts in its sender's own recordings.
  // A forward shares its riff's blob: listed once, under the oldest message (bare columns come from the MIN row).
  riffs() {
    return this.sql(`SELECT ${BLOB} AS blob, coalesce(json_extract(msg, '$.riff.size'), json_extract(msg, '$.file.size')) AS size,
      iif(json_extract(msg, '$.riff') IS NOT NULL, json_extract(msg, '$.name'), NULL) AS by, MIN(n) FROM chat WHERE ${BLOB} IS NOT NULL GROUP BY blob`);
  }
  // Called after the messages are gone: a blob another message (a forward) still lists stays; files kept in the room's
  // Drive (keepFile) join the 'driveTrash' list, trashed TRASH_EACH at a time after this event and the next ones.
  // Returns how many it freed: the caller reports the room's new total (jamReport).
  freeRiffs(rows) {
    let n = 0;
    for (const blob of new Set(rows.map((r) => r.blob)))
      if (blob && !this.sql(`SELECT 1 FROM chat WHERE ${BLOB} IS NOT NULL AND ${BLOB} = ? LIMIT 1`, blob).length) {
        this.sql('DELETE FROM jam_chunks WHERE blob = ?', blob);
        n++;
      }
    this.trashLater(rows.map((r) => r.drive).filter(Boolean));
    if (rows.length) this.ctx.waitUntil(this.driveTrash()); // also what an earlier trim left
    return n;
  }
  // Chat files' stored copies go (rows: [{ n, blob }]): each message stays, its 📎 line and card, without its file (so a
  // download asks its sender again), and everyone gets it as an update. The caller reports the room's total (jamReport).
  unfile(rows) {
    for (const { n } of rows) {
      const [r] = this.sql("UPDATE chat SET msg = json_remove(msg, '$.file') WHERE n = ? RETURNING msg", n);
      const entry = shown(JSON.parse(r.msg));
      this.members().forEach((m) => this.send(m.ws, { t: 'update', msg: entry }));
    }
    return this.freeRiffs(rows);
  }
  // The room is full (#642): its oldest unpinned chat files go first, as many as make room for size more bytes; never
  // takes or riffs. These rows ([{ n, blob }]), or none when all of them together wouldn't make room. A ticket only asks
  // (jam); they go when the bytes have landed (jamHttp), so a refused or unused ticket drops nothing.
  filesToDrop(size) {
    let over = jamUsed(this.jamSongs(), undefined, this.riffs()) + size - roomMax(this.env);
    const gone = [];
    for (const r of this.sql(`SELECT n, ${BLOB} AS blob, json_extract(msg, '$.file.size') AS size FROM chat WHERE ${DROPPABLE} ORDER BY n`)) {
      if (over <= 0) break;
      gone.push(r);
      over -= r.size;
    }
    return over > 0 ? [] : gone;
  }
  // Chat files shared over CHAT_FILE.KEEP_MS ago (CHAT_FILE_MS: tests) and not pinned lose their stored copy; a full join
  // asks (it reads only the stored rows). shortcut: a room nobody joins keeps them until its idle deletion (90 days).
  expireFiles() {
    const before = Date.now() - (Number(this.env.CHAT_FILE_MS) || CHAT_FILE.KEEP_MS);
    return this.unfile(this.sql(`SELECT n, ${BLOB} AS blob FROM chat WHERE ${DROPPABLE} AND json_extract(msg, '$.ts') < ?`, before));
  }

  // Newest first, stopping at SEARCH_MAX hits: rows read (the free plan's daily budget) are the rows scanned until then,
  // at most every stored message (KEEP per channel). The text and name are matched here, not in SQL: SQLite's lower() and
  // NOCASE fold ASCII only, and É must find é (as in a hosted room).
  search(s) {
    const where = [`json_extract(msg, '$.text') IS NOT NULL`, `json_extract(msg, '$.system') IS NULL`],
      args = [];
    const add = (sql, ...a) => {
      where.push(sql);
      args.push(...a);
    };
    if (s.in) add(`channel = ? COLLATE NOCASE`, s.in);
    if (s.before) add(`json_extract(msg, '$.ts') < ?`, s.before);
    if (s.after) add(`json_extract(msg, '$.ts') > ?`, s.after);
    const text = "json_extract(msg, '$.text')";
    if (s.has === 'link') add(`(${text} LIKE '%http://%' OR ${text} LIKE '%https://%')`);
    if (s.has === 'file') add(`${text} LIKE '%[file:%'`);
    if (s.has === 'riff') add(`json_extract(msg, '$.riff') IS NOT NULL`);
    if (s.has === 'image') add(`(json_extract(msg, '$.image') IS NOT NULL OR ${['.png', '.jpg', '.jpeg', '.gif', '.webp', '.avif'].map((x) => `${text} LIKE '%${x}%'`).join(' OR ')})`);
    const results = [];
    // the cursor reads rows only as it's walked, so stopping at SEARCH_MAX stops the reads
    for (const row of this.ctx.storage.sql.exec(
      `SELECT json_extract(msg, '$.channel') AS channel, json_extract(msg, '$.name') AS name,
      json_extract(msg, '$.text') AS text, json_extract(msg, '$.ts') AS ts FROM chat
      WHERE ${where.join(' AND ')} ORDER BY n DESC`,
      ...args
    ))
      if (searchMatch({ q: s.q, from: s.from }, row) && results.push(searchHit(row)) >= SEARCH_MAX) break;
    return { results };
  }

  // Room emoji (rules.js): one storage value like the board, written only on an edit (admins; LIMITS.emoji per address)
  async emojiList() {
    return (await this.ctx.storage.get('emoji')) ?? [];
  }
  async boardList() {
    return (await this.ctx.storage.get('board')) ?? [];
  }

  async join(ws, me, msg: Untrusted) {
    const now = Date.now();
    // a private server (accounts.ts isPrivate): an allowed account's signed identity or nothing, before anything is stored
    const signed = await this.signedIn(msg.identity, me.aud);
    if (isPrivate(this.env) && !signed?.ok) return this.reject(ws, PRIVATE, 'privateServer');
    const owner = ownerKeyOf(msg.ownerKey); // the app's, once per install: who made which jam songs, tracks and takes
    // who this is (#551): a signed-in person's account (a signed identity, #541), else per room, so rooms can't link a guest
    const who = signed ? `a:${signed.sub}` : owner && 'g:' + (await sha(`who:${me.room}:${owner}`)).slice(0, 16);
    // a ban is of the address and the person (#495). shortcut: someone with a new key, or who signs in or out, is a new person
    if (this.sql('SELECT 1 FROM bans WHERE ip IN (?, ?)', me.ip, who || me.ip).length) return this.reject(ws, 'You are banned from this room.');
    // open (#483): an admin let anyone join without the password; the password stays stored for when it's turned off
    const open = (await this.ctx.storage.get('open')) === true;
    const fail = this.sql('SELECT n, until FROM fails WHERE ip = ?', me.ip)[0] ?? { n: 0, until: 0 };
    // each join writes (its resume row, the alarm): rationed per address, but a member's seamless reconnect never is.
    // JOIN_LIMIT var: the web e2e, whose two tabs (two devices) share 127.0.0.1 and reload ~12 times in 20 s (#409)
    const lite = liteOf(msg.lite, await this.channels()); // a room the app isn't showing (#542): no resume, no history
    const asked = lite ? undefined : msg.resume;
    const resuming = await this.resumeOk(asked);
    const joinRation = () => limited((this.joinTimes ??= new Map()), me.ip, { ...LIMITS.join, n: Number(this.env.JOIN_LIMIT) || LIMITS.join.n });
    const joins = !resuming && joinRation();
    if (joins) return this.reject(ws, joins);
    const full = this.spend(ws, me); // every join writes (its resume, the alarm; a wrong password its lockout row)
    if (full) return this.reject(ws, full);
    const password = str(msg.password);
    const hash = await sha(`${this.ctx.id}:${password}`);
    let stored = await this.ctx.storage.get('password');
    let key = null;
    // a room exists once made: an admin may have removed its password (invite-only, #544); rooms from before made have one
    const exists = !!stored || (await this.ctx.storage.get('made')) !== undefined;
    if (!exists && lite) return this.reject(ws, 'No such room.'); // a saved room deleted while idle: a lite join never makes one
    if (!exists && msg.inv !== undefined) return this.reject(ws, DEAD_LINK); // a link to a room since deleted never makes it again
    if (!exists) {
      // shortcut: the first person into a new room name sets its password; pick a room name strangers won't guess.
      if (!password) return this.reject(ws, 'Set a room password: the first person into a new room picks it.');
      // loopback is only ever a local test: Cloudflare always sends the caller's address
      const many = /^(127\.|::1$|local$)/.test(me.ip) ? null : await quota(this.env).made(me.ip);
      if (many) return this.reject(ws, many);
      // read again: another first join may have made the room while we asked
      if (!(stored = await this.ctx.storage.get('password'))) {
        await this.ctx.storage.put({ password: (stored = hash), made: now }); // made: TURN logins wait a day (or a second member)
        key = await this.newAdmin(); // whoever makes the room is its admin
      }
    }
    const byKey = owner && (await sha(owner));
    const byKeys = await Promise.all(ownerKeysOf(msg.ownerKeysOld).map(sha)); // this install's keys from before an account's replaced it (account.js): still its own
    const inv = msg.inv === undefined ? undefined : await sha(str(msg.inv)); // an invite link's code (#545), only ever as its hash
    const { aud, ...was } = me;
    // an admin's app keeps its key per room (localStorage) and sends it with every join
    const keyHash = key ? await sha(key) : typeof msg.key === 'string' ? await sha(msg.key) : null;
    const keyOk = !!keyHash && this.sql('SELECT 1 FROM admins WHERE hash = ?', keyHash).length > 0;
    // admin follows a signed-in account (#749): any device signed in to an admin account is admin; a guest has only its key
    const account = signed ? who : null;
    const admin = keyOk || (!!account && this.sql('SELECT 1 FROM admin_accounts WHERE who = ?', account).length > 0);
    // access (#544), in order: a ban (above), an admin key, a grant for who, open, the password, an invite link; else
    // invite-only. Whoever has access already doesn't use the link up; while the room is open it still gives access that lasts
    const granted = this.granted(who);
    const knew = !!stored && hash === stored;
    const invited = !admin && !granted && !knew && !!inv && now >= fail.until && this.redeem(inv, who, now);
    if (!admin && !granted && !invited && !open) {
      if (!stored && !inv) return this.reject(ws, `This room is invite-only. Ask someone in it for an invite${Number(msg.v) >= 2 ? '.' : ' or update Ping Floyd.'}`);
      if (now < fail.until) return this.reject(ws, 'Too many wrong passwords. Wait a minute, then try again.');
      if (!knew) {
        this.spend(ws, me, WRONG_COST - 1);
        const n = fail.n + 1,
          out = n >= LOCKOUT.tries; // LOCKOUT.tries, then LOCKOUT.ms out
        // until: the lockout's end, else when it was touched (never a lockout: until <= now), so old rows can be swept
        this.sql('INSERT OR REPLACE INTO fails VALUES (?, ?, ?)', me.ip, out ? 0 : n, out ? now + LOCKOUT.ms : now);
        sweepFails(this);
        return this.reject(ws, inv ? DEAD_LINK : 'Wrong password');
      }
    }
    this.sql('DELETE FROM fails WHERE ip = ?', me.ip);
    // migration (#544): in by the password or an admin key (never only through open) gives a grant, once, so an admin
    // can remove the password later without locking friends out
    if (who && !granted && (admin || knew)) this.sql('INSERT OR IGNORE INTO grants VALUES (?, ?, ?)', who, admin ? 'admin' : 'password', now);
    // migration (#749): an admin key joining signed in makes the account admin, so its other devices are too
    if (keyOk && account) this.sql('INSERT OR IGNORE INTO admin_accounts VALUES (?, ?)', account, keyHash);
    // names are unique in a room (rules.js joinName): someone else's is refused; this install's lingering socket gives way.
    // One account is one person (#560): its other devices share the name (each device's own socket still gives way).
    const name = nameFrom(msg.name) || 'anon';
    // a lite join never replaces a full one (another device's call). Checked now, so this install's old socket is gone
    // before TURN counts who is here, and again below, after the waits
    const nameCheck = (back?: number) => this.core().clash(name, [byKey, ...byKeys], me.ip, !!lite, (m) => signed && m.who === who && m.dev !== signed.dev, back);
    const clash = nameCheck(resuming?.id);
    if (clash) return this.reject(ws, clash);
    // TURN logins only where a call can come: someone else is here (not this member's own old socket), or the room is
    // over a day old (rooms from before `made` count as old), so a stranger making rooms gets none
    const made = await this.ctx.storage.get('made');
    const turn = this.members().some((m) => m.id !== resuming?.id) || !(now - made < DAY);
    const iceServers = turn && !lite ? await this.ice() : undefined; // before taking an id, so no roster reaches this socket ahead of its welcome
    const resume = lite ? undefined : crypto.randomUUID(); // a new secret each welcome
    const resumeHash = resume && (await sha(resume));
    // seamless reconnect: the same id back for its secret (resumes keeps the hash from that id's welcome on, so a restarted
    // room still knows it), else a new id. From resumeOk's row read to the attachment nothing waits but storage (its input
    // gate holds other joins), so two joins with one secret never both get its id, and a resume another join used
    // meanwhile is a new join after all: rationed and name-checked like one (this install's newest socket wins, as on host.js).
    const again = await this.resumeOk(asked);
    const late = (!again && resuming && joinRation()) || nameCheck(again?.id);
    if (late) return this.reject(ws, late);
    const back = again ? this.core().resumed(again.id) : undefined;
    const next = (await this.ctx.storage.get('nextId')) ?? 1;
    const id = back?.id ?? next;
    if (id >= next) await this.ctx.storage.put('nextId', id + 1); // an id is never given out twice
    if (resume) this.sql('INSERT OR REPLACE INTO resumes VALUES (?, ?)', id, resumeHash);
    if (resume && id % 50 === 0) this.sql('DELETE FROM resumes WHERE id <= (SELECT id FROM resumes ORDER BY id DESC LIMIT 1 OFFSET ?)', RESUMES);
    const jamKey = lite ? undefined : crypto.randomUUID(); // lets this member download the room's jam audio while connected
    // an attachment holds at most 2 KB (room.test.js checks the worst case): hashes, no tickets
    const self = {
      ...was,
      id,
      name,
      voice: back?.voice ?? false,
      ...(back?.click && { click: back.click }),
      ...(back?.play && { play: back.play }),
      ...(back?.voice && back.clip && { clip: true }),
      ...(back?.voice && back.mic && { mic: back.mic }),
      ...(back?.jamLock && { jamLock: back.jamLock }),
      admin,
      keyHash: keyOk ? keyHash : null,
      ...((admin || granted || knew || invited) && { pw: true }), // in on their own (the password, a key, a grant or an invite link), not only through open: only they may /claim an open room or give access
      ...(jamKey && { jamKey }),
      ...(lite && { lite: true }),
      ...(byKey && { byKey }),
      ...(byKeys.length && { byKeys }),
      ...(who && { who }),
      ...(signed?.dev && { dev: signed.dev }), // which of the account's devices (#560); dl: its label, shown on hover
      ...(signed?.dl && { dl: signed.dl })
    };
    ws.serializeAttachment(self);
    if (who?.startsWith('a:')) this.remember(self); // part of this join's write (spend above)
    // the idle alarm moves only when it's a 90th of the idle time (a day) short: a read each join, a write once a day
    const idle = Number(this.env.ROOM_IDLE_MS) || IDLE_MS,
      alarm = await this.ctx.storage.getAlarm();
    if (!alarm || alarm < now + idle - idle / 90) await this.ctx.storage.setAlarm(now + idle);
    if (lite) return this.core().welcome({ ws, ...self }, { lite }, { links: true, ...(this.mayInvite(self) && { mayInvite: true }), ...(key && { key }) });
    this.expireFiles(); // before the history it sends; the ledger heals below (jamReport)
    // pictures of members who left without a close (e.g. a deploy) go now
    const here = JSON.stringify(this.members().map((m) => m.id));
    this.sql('DELETE FROM pics WHERE id NOT IN (SELECT value FROM json_each(?))', here);
    this.sql('DELETE FROM profiles WHERE id NOT IN (SELECT value FROM json_each(?))', here);
    this.sql('DELETE FROM seen WHERE seen < ?', now - idle); // accounts not seen for 90 days (#610)
    // jam audio rows no song lists (an upload cut off by a restart); not while one is coming in (its rows aren't listed yet)
    // (riffs' audio is listed by their chat messages: kept)
    const songs = this.jamSongs(),
      riffs = this.riffs();
    if (!this.jamUploading)
      this.sql(
        'DELETE FROM jam_chunks WHERE blob NOT IN (SELECT value FROM json_each(?))',
        JSON.stringify([
          ...jamFiles(songs)
            .filter((f) => !f.drive)
            .map((f) => f.blob),
          ...riffs.map((r) => r.blob)
        ])
      ); // a take folder's lanes too
    // the welcome, the roster, its read state and the scheduled jams (room-core.ts welcome), with this server's own fields
    this.core().welcome(
      { ws, ...self },
      { resume, resumed: !!back },
      {
        iceServers,
        offline: this.offline(),
        ...(this.mayInvite(self) && { mayInvite: true }), // #547
        links: true, // it makes invite links (#545): its apps copy one instead of the password
        stickers: await stickerNames(this), // room stickers (#623): names only
        fileMax: CHAT_FILE.MAX, // chat files are stored here (#642); host.ts sends none: peer to peer
        ...(key && { key })
      }
    );
    // the ledger heals here: a report lost (or out of order) is put right at the room's next join (once per wake)
    const used = jamUsed(songs, undefined, riffs);
    if (used !== (this.reported ?? 0)) await this.jamReport(undefined, used);
    this.send(ws, { t: 'peek', peek: await this.peekKey(stored) }); // the key for this room's rail dot elsewhere (peek); not in the welcome: fewer merge clashes
  }

  // Signed-in accounts (#610): one row each, with the name, picture and time last seen. A join writes its row only when the
  // name changed or it was last seen before today (UTC): at most one write a day plus name changes. The last device's close
  // (pic given, null for none) always writes it: one write per close, so the stored time is when they left. The time, not
  // the day: the page counts days in its own time zone (#765).
  // shortcut: rows are capped only by the 90 days (accounts need a sign-in); trim to the newest few hundred if rooms pile them up.
  remember(m, pic?) {
    const seen = Date.now();
    this.sql(
      'INSERT INTO seen VALUES (?1, ?2, ?3, ?4) ON CONFLICT (who) DO UPDATE SET name = ?2, seen = ?4, pic = IIF(?5, ?3, pic) WHERE ?5 OR name IS NOT ?2 OR seen < ?6',
      m.who,
      m.name,
      pic ?? null,
      seen,
      pic === undefined ? 0 : 1,
      this.day() * (Number(this.env.WRITES_DAY_MS) || DAY) // today's start
    );
    return seen;
  }
  // Leave, kick, ban (#610): the account is forgotten at once, and its sockets here (other devices too) don't bring it back
  // as they close; a later join remembers it again
  forget(who) {
    if (!who) return;
    this.sql('DELETE FROM seen WHERE who = ?', who);
    this.sql('DELETE FROM reads WHERE who = ?', who);
    for (const { ws, ...m } of this.members()) if (m.who === who) ws.serializeAttachment({ ...m, left: true });
  }
  // read state (#744): a who's { channel: last read ts }, and after a join its own message (none if empty)
  // shortcut: a deleted channel's or song's rows stay until the who leaves (a few bytes; a new channel of that name is newer anyway)
  readsOf(who) {
    return Object.fromEntries(this.sql('SELECT channel, ts FROM reads WHERE who = ?', who).map((r) => [r.channel, r.ts]));
  }
  // the Offline list (#610): accounts not here, last seen first.
  // shortcut: pictures ride along (≤ 100 × AVATAR_MAX, ~13 KB each typically); send them only for the first few dozen if rooms get that big.
  offline() {
    const here = JSON.stringify(this.members().map((m) => m.who ?? ''));
    return this.sql('SELECT who, name, pic, seen FROM seen WHERE who NOT IN (SELECT value FROM json_each(?)) ORDER BY seen DESC LIMIT ?', here, Number(this.env.OFFLINE_MAX) || OFFLINE_MAX).map(
      ({ pic, ...r }) => ({ ...r, ...(pic && { pic }) })
    );
  }

  // A join's (or a peek's) signed identity (#541): { sub: the account id, ok }, or null. The Accounts public key is kept in
  // this room's kv (one write per room, ever, and only for a token it lets in: a refused one stores nothing) and asked for
  // again for a token it can't check, at most once a minute and 1 s at most, so junk can't make every join wait on Accounts.
  async signedIn(token, aud) {
    if (typeof token !== 'string' || !aud) return null;
    const stored: any = await this.ctx.storage.get('idkey');
    let k = stored ?? this.heardKey,
      got = await identityOf(token, aud, k);
    if (!got && Date.now() - (this.keyAsked ?? 0) >= 60000) {
      this.keyAsked = Date.now();
      const key: any = await Promise.race([accounts(this.env).identityKey(), new Promise((r) => setTimeout(r, 1000))]).catch(() => null);
      if (key?.kid && key.kid !== k?.kid) got = await identityOf(token, aud, (k = this.heardKey = { kid: key.kid, key: key.key })); // in memory until a token it lets in
    }
    if (got && k !== stored && (got.ok || !isPrivate(this.env))) await this.ctx.storage.put('idkey', k);
    return got;
  }

  // A rejoin's { id, secret } (rules.js resumeOf), when the secret's hash is the one kept for that id; else undefined: a
  // new id. room-core.ts resumed carries its member over (the app re-sends its voice, clip flag and record lock itself).
  async resumeOk(r) {
    // the resume, if its secret is the one kept for its id (a row read, nothing changed); read after the hash's wait, so
    // the answer is still true when the join goes on
    const h = (r = resumeOf(r)) && (await sha(r.secret));
    return h && this.sql('SELECT hash FROM resumes WHERE id = ?', r.id)[0]?.hash === h ? r : undefined;
  }

  // ---------- jam room (rules.js jamChange/jamAdd): songs are rows of jam_songs (≤ 20, each edit rewrites one), audio is
  // 1 MB rows of jam_chunks (WITHOUT ROWID: no extra index writes). Bytes come over HTTP, streamed a row at a time (an
  // isolate has 128 MB): the socket hands out a one-time ticket, then POST /room/<name>/jam/<ticket>, or with a Drive
  // the app PUTs to Google and says { do: 'uploaded', ticket, file }. Nothing goes over the socket per chunk. Tickets are
  // room storage 'jamUp:<ticket>' = { ...upload, by, byKey, id, until } (not the attachment: 2 KB), deleted on use,
  // JAM.TICKETS open per member.
  jamSongs() {
    return this.sql('SELECT song FROM jam_songs')
      .map((r) => JSON.parse(r.song))
      .sort((a, b) => a.ts - b.ts);
  }
  // The room's budget for audio (JAM_ROOM_MAX: tests make it small); the account's is the quota object's (jamReserve).
  // drive: the linked Drive's budget instead (JAM_DRIVE_MAX in tests), its takes and the files kept there.
  jamBudget(drive?) {
    return drive ? { driveMax: Number(this.env.JAM_DRIVE_MAX) || undefined, kept: this.kept() } : { roomMax: roomMax(this.env), riffs: this.riffs() };
  } // riffs in chat count too
  async driveOn() {
    return !!(await this.ctx.storage.get('drive'))?.enc;
  } // a Google Drive linked: the audio goes there
  // The core's jam port (room-core.ts jam): a change with this room's caps (its audio budget, or the Drive's), and an
  // upload's ticket. Full, but dropping the room's oldest chat files would make room: they go once the bytes land (jamHttp).
  async jamChange(me, msg: Untrusted, upload: boolean) {
    const songs = this.jamSongs();
    const drive = (msg.do === 'upload' || msg.do === 'dry') && (await this.driveOn());
    const changeOf = async (caps = {}) =>
      msg.do === 'riff'
        ? riffChange(songs, msg, me, await this.chats(msg.channel), { ...this.jamBudget(), ...caps })
        : msg.do === 'file'
          ? fileChange(songs, msg, me, await this.chats(msg.channel), { ...this.jamBudget(), ...caps })
          : jamChange(songs, msg, me, { ...(upload && { ...this.jamBudget(drive), ...caps }), drive, locks: jamLocksOf(this.members()) });
    let change = await changeOf();
    if (upload && !drive && /^The room is full/.test(change.error ?? '') && this.filesToDrop(Number(msg.size)).length) change = await changeOf({ roomMax: Infinity });
    if (change.error) change.error = await this.orDrive(change.error);
    return { ...change, drive };
  }
  // a "full" refusal points at Google Drive (#644), only where one can still be linked
  async orDrive(error: string) {
    const offer = /room is full|server is full/i.test(error) && driveReady(this.env) && !(await this.driveOn());
    return offer ? `${error} An admin can link Google Drive for more space.` : error;
  }
  // the room's own storage and (linked) its Drive's, for the drive status (#644); unset: no Drive can be linked here
  storageUse(linked: boolean) {
    const songs = this.jamSongs();
    return {
      used: jamUsed(songs, undefined, this.riffs()),
      max: roomMax(this.env),
      ...(linked && { driveUsed: jamUsed(songs, undefined, this.kept(), true), driveMax: Number(this.env.JAM_DRIVE_MAX) || JAM.DRIVE_ROOM_MAX }),
      ...(!driveReady(this.env) && { unset: true })
    };
  }
  async jamTicket(ws, me, change, msg: Untrusted) {
    const { drive } = change;
    const now = Date.now();
    const open = await this.ctx.storage.list({ prefix: 'jamUp:' });
    const done = await this.ctx.storage.list({ prefix: 'jamDone:' });
    // a ticket under way expires; a landed one only falls off the end (`at`: when it landed; older entries have none)
    const landed = [...done].filter(([, t]) => t.blob).sort(([, a], [, b]) => (a.at ?? 0) - (b.at ?? 0));
    const gone = [...[...open].filter(([, t]) => now > t.until), ...[...done].filter(([, t]) => !t.blob && now > t.until), ...landed.slice(0, -DONE_KEEP)];
    const spent = gone.map(([k]) => k);
    if (spent.length) await this.ctx.storage.delete(spent.slice(0, 128)); // the most one delete takes
    if ([...open.values()].filter((t) => t.id === me.id && now <= t.until).length >= JAM.TICKETS) return { error: `You have ${JAM.TICKETS} uploads going: wait for one to finish.` };
    // a chat file's rows count in the daily write budget (#523): ~1 a MB, on top of this message's 1
    const cost = msg.do === 'file' && this.spend(ws, me, Math.ceil(change.upload.size / JAM.CHUNK));
    if (cost) return { error: cost };
    const ticket = crypto.randomUUID();
    const full = !drive && (await this.jamReserve(ticket, change.upload.size, me.ip)); // the room's own storage
    if (full) return { error: await this.orDrive(full) };
    // Drive: the member's app PUTs the bytes to Google's resumable session, then says { do: 'uploaded', ticket, file }
    const session = drive && (await startUpload(this, { name: `${change.upload.name || 'take'}.${change.upload.ext}`, size: change.upload.size, type: `audio/${change.upload.ext}`, ticket }));
    if (session?.error) return { error: session.error };
    const until = Date.now() + (drive ? Number(this.env.JAM_DRIVE_TICKET_MS) || JAM.DRIVE_TICKET_MS : JAM.TICKET_MS); // JAM_DRIVE_TICKET_MS: tests
    await this.ctx.storage.put(`jamUp:${ticket}`, { ...change.upload, by: me.name, ...(me.byKey && { byKey: me.byKey }), id: me.id, until });
    return { ticket, ...(session && { drive: session.url }) };
  }
  // The member who held a ticket (it may have reconnected since: another id), for jamAdd and jamDone
  ticketOwner(up) {
    return { id: up.id, name: up.by, ...(up.byKey && { byKey: up.byKey }) };
  }
  // A Drive upload finished: the file must be the one announced (a move: the stored take's size), in the room's
  // folder, made for this ticket, and not already in the room (a move: jamMove swaps the clip's blob to it, keeping its place).
  // A refused one goes to the Drive's trash, unless a take uses that file or another ticket made it (someone else's upload).
  async jamUploaded(ws, me, msg: Untrusted) {
    const req = Number.isInteger(msg.req) ? msg.req : undefined;
    const fail = (error) => this.send(ws, { t: 'jamTicket', req, error });
    const ticket = str(msg.ticket).slice(0, 40);
    const key = `jamUp:${ticket}`;
    const up = await this.ctx.storage.get(key);
    if (!up?.drive) {
      // a retry of a confirmation whose answer was lost (#1078): the same file, answered again
      const done = await this.ctx.storage.get(`jamDone:${ticket}`);
      if (done?.blob && done.blob === str(msg.file)) return this.send(ws, { t: 'jamTicket', req, blob: done.blob });
      return fail('That upload ticket was used, or is unknown.');
    }
    await this.ctx.storage.delete(key); // one use
    const file = str(msg.file);
    const has = (songs) => jamFiles(songs).some((f) => f.blob === file);
    const refuse = async (error) => {
      if (!has(this.jamSongs())) await deleteFile(this, file, false, ticket);
      return fail(error);
    };
    if (Date.now() > up.until) return refuse('That upload ticket expired.');
    const ok = await verifyUpload(this, file, up.size, ticket);
    if (ok.error) return refuse(ok.error);
    // its header, as the room's own uploads' first row (audioOk), read once it is known to be this room's file; a move
    // needs none: its MD5 must equal the stored take's, whose header passed on the way in
    const head = !up.move && (await fileStart(this, file, JAM.CHUNK));
    if (head?.error) return refuse(head.error);
    if (head && !audioOk(up.ext, head, up.size > head.length)) return refuse(`That file isn't ${up.ext} audio.`);
    // a move: the very bytes stored (anyone may move a take, so nobody may swap it for other audio); ~60 ms of CPU for 50 MB
    if (up.move) {
      const md5 = await this.blobMd5(up.blob);
      if (md5 === null) return refuse('That take is gone, or was moved already.'); // deleted, or another move landed first
      if (!ok.md5 || ok.md5 !== md5) return refuse('That upload is not the take it replaces.');
    }
    const songs = this.jamSongs(); // as they are now; no await from here to jamAdd, so one file can't land twice
    if (has(songs)) return fail('That file is already in the room.');
    // a move (a stored take to the Drive): its clip now plays the file and its rows go (jamDone's freed)
    const change: any = up.move ? jamMove(songs, up, file, { locks: jamLocksOf(this.members()) }) : jamAdd(songs, up, file, this.ticketOwner(up), this.jamBudget(true));
    if (change.error) return refuse(change.error);
    await this.core().jamDone(change, this.ticketOwner(up));
    await this.ctx.storage.put(`jamDone:${ticket}`, { blob: file, at: Date.now() });
    this.send(ws, { t: 'jamTicket', req, blob: file });
  }
  // A stored blob's MD5 (hex, as Drive's md5Checksum), a 1 MB row at a time; null: no rows (gone)
  async blobMd5(blob) {
    const d = new crypto.DigestStream('MD5'),
      w = d.getWriter();
    let n = 0;
    for (let row; (row = this.sql('SELECT data FROM jam_chunks WHERE blob = ? AND n = ?', blob, n)[0]); n++) await w.write(new Uint8Array(row.data));
    if (!n) return null;
    await w.close();
    return [...new Uint8Array(await d.digest)].map((b) => b.toString(16).padStart(2, '0')).join('');
  }
  // Store a change (room-core.ts jamDone tells everyone): the song, or its row and chat gone, and freed audio. Not
  // async: a failed write throws before anyone is told; the ledger's report (its promise) after the telling
  jamSave({ song, removed, freed = [], trash = [] }) {
    let n = 0;
    this.trashLater(trash); // Drive files go to its trash (30 days to restore) after this message (driveTrash)
    if (removed) {
      // its chat goes with it: messages, pins and riffs' audio, as a deleted channel's
      this.sql('DELETE FROM jam_songs WHERE id = ?', removed);
      this.keepLast();
      n = this.freeRiffs(this.sql(`DELETE FROM chat WHERE channel = ? RETURNING ${BLOB} AS blob, json_extract(msg, '$.drive') AS drive`, `jam:${removed}`));
    } else this.sql('INSERT OR REPLACE INTO jam_songs VALUES (?, ?)', song.id, JSON.stringify(song));
    for (const blob of freed) this.sql('DELETE FROM jam_chunks WHERE blob = ?', blob);
    if (n || freed.length) return this.jamReport();
  }
  // Drive files waiting for its trash (deleted takes, kept files whose messages went): storage 'driveTrash', read and
  // written with the synchronous API, so two changes in one event never overwrite each other. Neither counts in the
  // Drive's budget any more (jamBudget lists songs and chat rows): a take or kept file stops counting when it leaves them.
  trashLater(ids) {
    const kv = this.ctx.storage.kv;
    if (ids.length) kv.put('driveTrash', [...(kv.get<string[]>('driveTrash') ?? []), ...ids]);
  }
  // Trash the first TRASH_EACH (a song can have 128 takes, a trim many kept files; the free plan allows 50 subrequests
  // per event), one call each (the room's own ids need no metadata read), one drain at a time; after each jam message,
  // trim, channel or song delete. A file leaves the list only once trashed: one Google refused goes to its end for a
  // later drain (a room evicted mid-drain tries them all again: trashing twice is harmless).
  async driveTrash() {
    const kv = this.ctx.storage.kv,
      ids = (kv.get<string[]>('driveTrash') ?? []).slice(0, TRASH_EACH);
    if (this.trashing || !ids.length) return;
    this.trashing = true;
    const done = new Set();
    try {
      for (const id of ids) {
        const r = await deleteFile(this, id, true).catch((e) => ({ error: String(e) }));
        if (r.error) console.error('a Drive file was not trashed (kept for the next try)', id, r.error);
        else done.add(id);
      }
    } finally {
      this.trashing = false;
      const tried = new Set(ids),
        left = [...(kv.get<string[]>('driveTrash') ?? []).filter((id) => !tried.has(id)), ...ids.filter((id) => !done.has(id))];
      if (left.length) kv.put('driveTrash', left);
      else kv.delete('driveTrash');
    }
  }
  // A file shared in chat, kept in the room's Google Drive (files.js "Keep in the room's Drive"), so friends can download
  // it after its sender leaves: the sender POSTs it to /jam/file/<message id>?key=<jamKey> and the bytes go straight on
  // to a resumable upload (nothing stored or buffered here), then the message gains drive: the file's id, which the jam
  // blob route streams back (keptFile). Deleting the message trashes the file (messageChange), and so do the history trim
  // and deleting its channel or song (freeRiffs). Kept files count in the room's Drive budget with its takes (rules.js
  // jamRoom), by their driveSize; kept() lists them through the chat_kept index (only kept rows: at most the budget's worth).
  kept() {
    return this.sql(`SELECT json_extract(msg, '$.drive') AS blob, json_extract(msg, '$.driveSize') AS size, json_extract(msg, '$.name') AS by, 1 AS drive
      FROM chat WHERE json_extract(msg, '$.drive') IS NOT NULL`);
  }
  keptFile(id) {
    return this.sql("SELECT 1 FROM chat WHERE json_extract(msg, '$.drive') IS NOT NULL AND json_extract(msg, '$.drive') = ?", id).length > 0;
  }
  async keepFile(req, n, no) {
    const key = new URL(req.url).searchParams.get('key');
    const me = key && this.members().find((m) => m.jamKey === key);
    if (!me) return no(403, 'Join the room first.');
    const row = () => {
      const r = this.sql('SELECT msg FROM chat WHERE n = ?', n)[0];
      return r && JSON.parse(r.msg);
    };
    const m = row();
    const name = typeof m?.text === 'string' && m.text.match(/^📎 (.*) \([^)]*\)\n\[file:[\w-]{8,64}\]$/)?.[1];
    if (!name || m.from !== me.id) return no(403, 'Only its sender can keep a file, while still in the room.');
    if (m.drive) return no(409, "That file is in the room's Drive already.");
    const size = Number(req.headers.get('Content-Length'));
    if (!(size > 0 && size <= FILE_KEEP_MAX)) return no(413, `Files up to ${FILE_KEEP_MAX / 1e6} MB can be kept in the room's Drive.`);
    const limit = this.core().limit('jamUpload', me, LIMITS.jamUpload); // the jam uploads' ration (the socket's too: room-core.ts jam): each is a few Google calls
    if (limit) return no(429, limit);
    const full = jamRoom(this.jamSongs(), size, me, { drive: true, ...this.jamBudget(true) }); // before any Google call
    if (full) return no(413, full);
    if (!(await this.driveOn())) return no(403, 'No Google Drive is linked to this room.');
    const session = await startUpload(this, { name, size });
    if (session.error) return no(502, session.error);
    const { readable, writable } = new FixedLengthStream(size); // Google wants its length; a short or long body fails
    req.body.pipeTo(writable).catch(() => {});
    const res = await fetch(session.url, { method: 'PUT', body: readable }).catch(() => null);
    const id = (await res?.json().catch(() => null))?.id;
    if (!res?.ok || typeof id !== 'string') return no(502, `Google Drive refused the file${res ? ` (${res.status})` : ''}.`);
    const now = row(); // deleted, or kept by another request, meanwhile: this copy goes
    if (!now || now.deleted || now.drive) {
      await deleteFile(this, id, true);
      return no(409, 'That message is gone, or its file is kept already.');
    }
    // other keeps or Drive takes may have landed during the upload: the budget again, with no await from here to the write
    const over = jamRoom(this.jamSongs(), size, me, { drive: true, ...this.jamBudget(true) });
    if (over) {
      await deleteFile(this, id, true);
      return no(413, over);
    }
    const entry = { ...now, drive: id, driveSize: size };
    this.sql('UPDATE chat SET msg = ? WHERE n = ?', JSON.stringify(entry), n);
    this.members().forEach((x) => this.send(x.ws, { t: 'update', msg: shown(entry) })); // never its byKey
    return Response.json({ drive: id }, { headers: { 'Access-Control-Allow-Origin': '*' } });
  }
  async jamHttp(req, path) {
    const cors = { 'Access-Control-Allow-Origin': '*' }; // the desktop app's page is a file; the ticket or key is the secret
    const no = (status, error) => Response.json({ error }, { status, headers: cors });
    const blob = path.match(/^\/jam\/blob\/([\w-]{1,100})$/)?.[1]; // a stored blob's id, or a Drive file's
    if (blob && req.method === 'GET') {
      const key = new URL(req.url).searchParams.get('key');
      if (!key || !this.members().some((m) => m.jamKey === key)) return no(403, 'Join the room first.');
      const row = (n) => this.sql('SELECT data FROM jam_chunks WHERE blob = ? AND n = ?', blob, n)[0];
      let next = row(0),
        n = 1;
      if (!next) {
        // in the room's Google Drive? streamed through from there
        if (!jamFiles(this.jamSongs()).some((f) => f.drive && f.blob === blob) && !this.keptFile(blob)) return no(404, 'That recording is gone.');
        const auth = await accessToken(this);
        return auth.error ? no(502, auth.error) : streamFile(this.env, auth, blob, req.headers.get('Range'));
      }
      // Range (a media element streams and seeks with it): rows are JAM.CHUNK each but the last, so a byte's row is a division
      const tail = this.sql('SELECT n, length(data) AS len FROM jam_chunks WHERE blob = ? ORDER BY n DESC LIMIT 1', blob)[0]; // the last row only
      const total = (tail.n as number) * JAM.CHUNK + (tail.len as number);
      const ask = /^bytes=(\d+-\d*|-\d+)$/.test(req.headers.get('Range') ?? '') ? /^bytes=(\d*)-(\d*)$/.exec(req.headers.get('Range')) : null;
      let start = 0,
        end = total - 1;
      if (ask) {
        start = ask[1] ? Number(ask[1]) : Math.max(0, total - Number(ask[2]));
        end = ask[1] && ask[2] ? Math.min(Number(ask[2]), total - 1) : total - 1;
        if (start > end) return new Response(null, { status: 416, headers: { ...cors, 'Content-Range': `bytes */${total}` } });
      }
      const first = Math.floor(start / JAM.CHUNK);
      if (first) next = row(first);
      n = first + 1;
      let skip = start - first * JAM.CHUNK,
        left = end - start + 1;
      const body = new ReadableStream({
        pull: (c) => {
          // one 1 MB row per pull
          if (!next || left <= 0) return c.close();
          const part = new Uint8Array(next.data).subarray(skip, skip + left);
          skip = 0;
          left -= part.length;
          c.enqueue(part);
          next = row(n++);
        }
      });
      // blob ids are never reused, so a stored copy never goes stale
      return new Response(body, {
        status: ask ? 206 : 200,
        headers: {
          ...cors,
          'Content-Type': 'application/octet-stream',
          'X-Content-Type-Options': 'nosniff',
          'Cache-Control': 'public, max-age=31536000, immutable',
          ETag: `"${blob}"`,
          'Accept-Ranges': 'bytes',
          'Content-Length': String(end - start + 1),
          ...(ask ? { 'Content-Range': `bytes ${start}-${end}/${total}` } : {})
        }
      });
    }
    const kept = path.match(/^\/jam\/file\/(\d{1,15})$/)?.[1];
    if (kept && req.method === 'POST') return this.keepFile(req, Number(kept), no);
    const ticket = path.match(/^\/jam\/([\w-]{1,40})$/)?.[1];
    // a chat file's upload shows its progress (files.js: an XHR upload listener), which makes the browser ask first
    if (ticket && req.method === 'OPTIONS') return new Response(null, { status: 204, headers: { ...cors, 'Access-Control-Allow-Methods': 'POST', 'Access-Control-Max-Age': '86400' } });
    if (!ticket || req.method !== 'POST') return no(404, 'Not found.');
    const life = this.life; // the room this upload is for
    const up = await this.ctx.storage.get(`jamUp:${ticket}`);
    if (!up) {
      // a retry of an upload whose answer was lost (#1078): its blob, never a second copy
      const done = await this.ctx.storage.get(`jamDone:${ticket}`);
      if (!done || (!done.blob && Date.now() > done.until)) return no(403, 'That upload ticket was used, or is unknown.');
      return done.blob ? Response.json({ blob: done.blob }, { headers: cors }) : no(409, 'That upload is still on its way.');
    }
    if (up.drive) return no(403, 'That upload goes to Google Drive.'); // a Drive ticket skips the room's caps
    await this.ctx.storage.delete(`jamUp:${ticket}`); // one use
    if (Date.now() > up.until) {
      await this.jamReport(ticket);
      return no(403, 'That upload ticket expired.');
    } // its reservation ends
    if (Number(req.headers.get('Content-Length')) > up.size) {
      await this.jamReport(ticket);
      return no(413, 'Bigger than announced.');
    }
    const me = this.ticketOwner(up);
    await this.ctx.storage.put(`jamDone:${ticket}`, { until: Date.now() + JAM.TICKET_MS }); // a retry meanwhile waits; a lost one frees it soon
    this.jamUploading = (this.jamUploading ?? 0) + 1; // join's cleanup waits
    const id = crypto.randomUUID(); // never reused
    const buf = new Uint8Array(JAM.CHUNK);
    let n = 0,
      fill = 0,
      got = 0;
    const here = () => {
      if (this.life !== life) throw { status: 410, error: 'The room was deleted.' };
    };
    const flush = () => {
      here();
      if (!n && !up.file && !audioOk(up.ext, buf.subarray(0, fill), up.size > fill)) throw { status: 415, error: `That file isn't ${up.ext} audio.` };
      if (fill) this.sql('INSERT INTO jam_chunks VALUES (?, ?, ?)', id, n++, buf.slice(0, fill).buffer);
      fill = 0;
    }; // the first row: its header must match (audioOk)
    try {
      // rows are written as they come, unlisted (no song names this blob) until jamDone; any failure deletes them
      for (const reader = req.body?.getReader(); reader;) {
        const { done, value } = await reader.read();
        if (done) break;
        if ((got += value.length) > up.size) throw { status: 413, error: 'Bigger than announced.' };
        for (let at = 0; at < value.length;) {
          const k = Math.min(value.length - at, JAM.CHUNK - fill);
          buf.set(value.subarray(at, at + k), fill);
          fill += k;
          at += k;
          if (fill === JAM.CHUNK) flush();
        }
      }
      if (got !== up.size) throw { status: 400, error: 'The upload was cut short, or not the size announced.' };
      flush();
      // the songs (and riffs) as they are now
      const chat = (up.riff || up.file) && (await this.chats(up.channel));
      here();
      const add = () =>
        up.riff
          ? riffAdd(this.jamSongs(), up, id, me, chat, this.jamBudget())
          : up.file
            ? fileAdd(this.jamSongs(), up, id, me, chat, this.jamBudget())
            : jamAdd(this.jamSongs(), up, id, me, this.jamBudget());
      let change: any = add();
      const gone = /^The room is full/.test(change.error ?? '') ? this.filesToDrop(up.size) : []; // its oldest chat files make room (#642)
      if (gone.length) {
        this.unfile(gone);
        change = add();
      }
      if (change.error) throw { status: 409, error: await this.orDrive(change.error) };
      if (change.entry)
        await this.core().post(change.entry); // a riff or a chat file: its chat message
      else await this.core().jamDone(change, me);
      await this.ctx.storage.put(`jamDone:${ticket}`, { blob: id, at: Date.now() });
      return Response.json({ blob: id }, { headers: cors });
    } catch (e) {
      try {
        if (this.life === life) this.sql('DELETE FROM jam_chunks WHERE blob = ?', id); // a deleted room kept no rows
      } catch {}
      await this.ctx.storage.delete(`jamDone:${ticket}`); // nothing landed: a retry asks a new ticket
      if (e.status) return no(e.status, e.error);
      console.error('jam upload failed', e); // e.g. SQLITE_FULL: the account's storage is used up
      return no(507, await this.orDrive('The room is full: delete a song or some takes, then try again.'));
    } finally {
      this.jamUploading--;
      await this.jamReport(ticket); // stored or not, the room's total now; the ticket's reservation ends
    }
  }

  // The account-wide cap: a ticket for the room's own storage reserves its bytes in the quota object first. Its
  // reservation lasts the ticket's 5 min plus 5 for the bytes to come. shortcut: an upload still streaming past that
  // isn't held until it lands and reports; fine at friends' sizes (50 MB a file). A quota object that fails never blocks
  // an upload: a full account still stops it (SQLITE_FULL, the 507 below).
  // Its answer: null, or why not.
  async jamReserve(ticket, size, ip) {
    try {
      return await quota(this.env).reserve(this.ctx.id.toString(), ticket, size, Date.now() + 2 * JAM.TICKET_MS, ip);
    } catch (e) {
      console.error('quota: reserve failed', e);
      return null;
    }
  }
  // This room's stored audio (jamUsed: takes and riffs, each blob once) to the quota object, which keeps it in place of
  // the room's last figure (a total, not a change: nothing drifts); ticket: its reservation ends too. Every path that
  // stores or frees audio calls it; the join heals a lost one.
  async jamReport(ticket?, used = jamUsed(this.jamSongs(), undefined, this.riffs())) {
    try {
      await quota(this.env).settle(this.ctx.id.toString(), used, ticket);
      this.reported = used;
    } catch (e) {
      console.error('quota: report failed', e);
    }
    // the admins' banner (#644) follows the room past 80% and back without them asking
    const low = used >= 0.8 * roomMax(this.env);
    if (low === !!this.nearlyFull) return;
    this.nearlyFull = low;
    for (const m of this.members().filter((m) => m.admin)) await driveMessage(this, m.ws, m, { do: 'status' });
  }

  async newAdmin() {
    const key = crypto.randomUUID();
    this.sql('INSERT INTO admins VALUES (?)', await sha(key));
    return key;
  }

  // Who may give access (#544): 'members' (the default: rooms are friends) or 'admins'
  invites() {
    return this.ctx.storage.kv.get('invites') ?? 'members';
  }
  granted(who) {
    return !!who && this.sql('SELECT 1 FROM grants WHERE who = ?', who).length > 0;
  }
  // { t: 'grant', who, later? }: access for that who, from an admin, or when invites is members from a member who has access now
  // (a grant: never someone only in through open, nor one revoked while still here). Rationed GRANTS a day per giver in this room (kept in fails: it survives sleep) and by the
  // address's daily writes. One write (two with the ration's row). Its answer, to the giver only: { t: 'grant', who, error? }.
  // later (#548): the account isn't here to be told, so the invite waits on the account server until its app looks; rationed
  // with the invites. Only from an account (it must be someone the other can block), and the answer never says whether
  // there is such an account, nor what became of the invite.
  async grant(ws, me, msg: Untrusted) {
    const who = typeof msg.who === 'string' && WHO.test(msg.who) ? msg.who : '';
    const tell = (error?: string) => this.send(ws, { t: 'grant', who, ...(error && { error }) });
    if (!who) return tell("That isn't someone who can be given access.");
    if (!this.mayInvite(me)) return tell('Only room admins can give access here.');
    const later = msg.later === true && who !== me.who,
      has = this.granted(who);
    if (has && !later) return tell();
    if (later && !who.startsWith('a:')) return tell("They're a guest: send them an invite link.");
    if (later && !me.who?.startsWith('a:')) return tell("Sign in to invite someone who isn't online.");
    const by = me.who ?? `admin:${me.id}`,
      gives = `grant:${by}`,
      invites = `invite:${by}`;
    if (!has && this.used(gives) >= GRANTS) return tell("Slow down: you've given access to a lot of people today.");
    if (later && this.used(invites) >= INVITES) return tell(INVITED_ENOUGH);
    const full = this.spend(ws, me);
    if (full) return tell(full);
    if (!has) {
      this.sql('INSERT INTO grants VALUES (?, ?, ?)', who, by, Date.now());
      this.use(gives);
    }
    if (later) {
      this.use(invites);
      try {
        await accounts(this.env).leaveInvite(who.slice(2), { site: siteOf(this.env), room: me.room, by, name: me.name });
      } catch (e) {
        console.error('invite left', e?.message); // no names
        return tell("They have access now, but your invite couldn't be left for them. Try again later, or tell them yourself.");
      }
    }
    tell();
  }
  // a day's ration kept in fails (it survives sleep): how much is used, and one more (a write)
  used(key) {
    const row = this.sql('SELECT n, until FROM fails WHERE ip = ?', key)[0];
    return row && row.until > Date.now() ? row.n : 0;
  }
  use(key) {
    const now = Date.now(),
      row = this.sql('SELECT n, until FROM fails WHERE ip = ?', key)[0],
      live = row && row.until > now;
    this.sql('INSERT OR REPLACE INTO fails VALUES (?, ?, ?)', key, live ? row.n + 1 : 1, live ? row.until : now + DAY);
    sweepFails(this);
  }
  mayInvite(me) {
    return !!me.admin || (this.invites() === 'members' && this.granted(me.who));
  }
  // { t: 'invite', who, room } (#547): tells an account in this room, on every device it is here with, that it has access to
  // another room on this server: { t: 'invite', from, room }, never stored. Only a room's name goes through, never an
  // address, so it can't point an app at another server. Rationed INVITES a day per person (a guest: per address, they
  // can be someone new at will), kept in fails: one write. Its answer, to the sender only: { t: 'invited', who, error? }.
  invite(ws, me, msg: Untrusted) {
    const who = typeof msg.who === 'string' && WHO.test(msg.who) ? msg.who : '';
    const tell = (error?: string) => this.send(ws, { t: 'invited', who, ...(error && { error }) });
    const room = typeof msg.room === 'string' ? msg.room.toLowerCase() : '';
    if (!ROOM.test(room)) return tell("That isn't a room you can invite someone to.");
    const to = this.members().filter((m) => who && m.who === who && m.who !== me.who);
    if (!to.length) return tell("They aren't in the room anymore.");
    if (!who.startsWith('a:')) return tell("They're a guest: send them an invite link.");
    const key = `invite:${me.who?.startsWith('a:') ? me.who : me.ip}`;
    if (this.used(key) >= INVITES) return tell(INVITED_ENOUGH);
    const full = this.spend(ws, me);
    if (full) return tell(full);
    this.use(key);
    for (const m of to) this.send(m.ws, { t: 'invite', from: me.id, room });
    tell();
  }
  // { t: 'link' } (#545): { t: 'link', code } to its maker only, or { t: 'link', error }: whoever may give access, GRANTS a day (counted in links
  // itself). One write. The code is never stored, logged or sent again: only its SHA-256 is kept.
  async link(ws) {
    const code = btoa(String.fromCharCode(...crypto.getRandomValues(new Uint8Array(16))))
      .replace(/\+/g, '-')
      .replace(/\//g, '_')
      .slice(0, 22); // 128 random bits
    const hash = await sha(code);
    // read after that wait, and nothing waits from here on: a burst can't pass the ration, nor someone just removed
    const me = ws.deserializeAttachment(),
      now = Date.now(),
      life = Number(this.env.LINK_MS) || LINK_MS;
    if (!me?.id) return;
    const no = (error) => this.send(ws, { t: 'link', error });
    const has = this.granted(me.who);
    if (!me.admin && (!has || this.invites() !== 'members'))
      return no(
        this.ctx.storage.kv.get('open') === true
          ? 'This room is open: anyone can join it by its name, with no link.'
          : has
            ? 'Only room admins can invite here.'
            : 'Only people with access to this room can invite.'
      );
    const by = me.who ?? `admin:${me.id}`;
    if (this.sql('SELECT COUNT(*) AS n FROM links WHERE by = ? AND until > ?', by, now + life - DAY)[0]?.n >= GRANTS) return no("You've made a lot of invite links today: try again tomorrow.");
    const full = this.spend(ws, me);
    if (full) return no(full);
    this.sql('DELETE FROM links WHERE until <= ?', now); // expired ones go here, never on a join
    this.sql('INSERT INTO links VALUES (?, ?, ?, 1, ?)', hash, by, now + life, me.keyHash ?? null);
    this.send(ws, { t: 'link', code });
  }
  // A link's one use: access for who, by its maker. Not when its maker may no longer invite (removed, banned, no longer
  // admin, or only admins invite now), nor for someone banned. Two writes. Never async: nothing may run between the look
  // and the writes, so two joins at the same moment can't both use it.
  redeem(hash, who, now) {
    const l = who && this.sql('SELECT by, key FROM links WHERE hash = ? AND uses > 0 AND until > ?', hash, now)[0];
    if (!l || this.sql('SELECT 1 FROM bans WHERE ip IN (?, ?)', who, l.by).length) return false;
    const admin = this.sql('SELECT 1 FROM admins WHERE hash = ? UNION ALL SELECT 1 FROM admin_accounts WHERE who = ?', l.key, l.by).length > 0;
    if (!admin && (!this.granted(l.by) || this.invites() !== 'members')) return false;
    this.sql('UPDATE links SET uses = 0 WHERE hash = ?', hash);
    this.sql('INSERT INTO grants VALUES (?, ?, ?)', who, l.by, now);
    return true;
  }

  // Admin or not (#749): written and removed for the account and its keys, so its other devices here change too, and no
  // device keeps an old key that still works. Removing it from a key (a device signed out now) reaches the accounts that
  // key came with too. The new admin's app gets its key.
  async promote({ ws: tws, ...them }, on) {
    const key = on ? crypto.randomUUID() : null;
    const keyHash = key && (await sha(key));
    const account = them.who?.startsWith('a:') ? them.who : null;
    const linked = (q, v) => (v ? this.sql(q, v).map((r) => Object.values(r)[0]) : []);
    const accounts = [...new Set([account, ...(key ? [] : linked('SELECT who FROM admin_accounts WHERE hash = ?', them.keyHash))].filter(Boolean))];
    const hashes = key ? [] : [...new Set([them.keyHash, ...accounts.flatMap((a) => linked('SELECT hash FROM admin_accounts WHERE who = ?', a))].filter(Boolean))];
    const theirs = (m) => m.id === them.id || accounts.includes(m.who) || hashes.includes(m.keyHash);
    // the attachments first: if one throws, no admin row is left that nobody holds the key to
    for (const { ws: o, ...m } of this.members()) if (theirs(m)) o.serializeAttachment({ ...m, admin: !!key, keyHash: m.id === them.id ? keyHash : key ? m.keyHash : null });
    if (them.keyHash) this.sql('DELETE FROM admins WHERE hash = ?', them.keyHash); // a new key replaces the old one
    for (const h of hashes) {
      this.sql('DELETE FROM admins WHERE hash = ?', h);
      this.sql('DELETE FROM admin_accounts WHERE hash = ?', h);
    }
    if (!key) for (const a of accounts) this.sql('DELETE FROM admin_accounts WHERE who = ?', a);
    if (key) this.sql('INSERT INTO admins VALUES (?)', keyHash);
    if (key && account) this.sql('INSERT INTO admin_accounts VALUES (?, ?)', account, keyHash);
    if (key) this.send(tws, { t: 'key', key });
  }

  async admin(ws, me, msg: Untrusted) {
    const tell = (text) => this.send(ws, { t: 'notice', text });
    const all = (m) => this.members().forEach((x) => this.send(x.ws, m));
    if (msg.do === 'claim') {
      // a room with no admin (made before admins existed, or its last admin unadmined): its first claimer
      if (this.sql('SELECT 1 FROM admins UNION ALL SELECT 1 FROM admin_accounts LIMIT 1').length) return tell('This room already has an admin.');
      if (!me.pw) return tell('Join with the room password to claim it.'); // an open room: a stranger who walked in can't take it
      await this.promote({ ws, ...me }, true);
      this.pushRoster();
      return all({ t: 'notice', text: `${me.name} is now an admin.` });
    }
    if (!me.admin) return tell('Only room admins can do that.');
    switch (msg.do) {
      case 'password': {
        const password = str(msg.password);
        if (msg.password === '') {
          // removed (#544): invite-only; people with access and people here stay. The room stays made, and its peek key
          // needs a salt of its own now (made: 0 for a room from before made, so TURN still counts it as old)
          const kept = await this.ctx.storage.get(['made', 'peekSalt']);
          await this.ctx.storage.put({ made: kept.get('made') ?? 0, peekSalt: kept.get('peekSalt') ?? crypto.randomUUID() });
          await this.ctx.storage.delete('password');
          all({ t: 'peek', peek: await this.peekKey(undefined) });
          return all({ t: 'notice', text: `${me.name} removed the room password: only people with access can join now.` });
        }
        if (!password) return tell('The new password is empty.');
        const hash = await sha(`${this.ctx.id}:${password}`);
        await this.ctx.storage.put('password', hash);
        all({ t: 'peek', peek: await this.peekKey(hash) }); // the old key ends: everyone here gets the new one
        return tell('Password changed. People here stay; new joins without access need the new one. To keep someone out, remove their access or ban them.');
      }
      // access by who (#544): the list, who may give it, taking it from one person or from everyone
      case 'access':
        return this.send(ws, { t: 'access', grants: this.sql('SELECT who, by, at FROM grants ORDER BY at'), invites: this.invites() });
      case 'invites': {
        if (msg.invites !== 'members' && msg.invites !== 'admins') return tell('Who can invite is members or admins.');
        await this.ctx.storage.put('invites', msg.invites);
        return all({ t: 'notice', text: `${me.name} let ${msg.invites === 'admins' ? 'only admins' : 'members'} give access to the room.` });
      }
      case 'revoke': {
        if (!this.sql('DELETE FROM grants WHERE who = ? RETURNING who', str(msg.who)).length) return tell('They have no access to remove.');
        await this.rekey(msg.who); // their peek key ends too (as after a kick); everyone else here gets the new one
        return tell('Their access is removed. They can still join with the password, if the room has one.');
      }
      case 'revokeall': {
        this.sql('DELETE FROM grants');
        this.sql('DELETE FROM links'); // open invite links too, an admin's as well: nobody comes in by an old one
        await this.rekey(); // their peek keys end too (as after a kick); everyone here gets the new one
        return all({ t: 'notice', text: `${me.name} removed everyone's access: new joins need the password or a new invite.` });
      }
    }
    tell('Unknown command.');
  }

  // Short-lived Cloudflare TURN logins, for calls that can't connect directly. Without the secrets, calls use STUN only.
  async ice() {
    if (!this.env.TURN_KEY_ID || !this.env.TURN_KEY_API_TOKEN) return undefined;
    try {
      const res = await fetch(`${this.env.TURN_API ?? 'https://rtc.live.cloudflare.com/v1/turn/keys'}/${this.env.TURN_KEY_ID}/credentials/generate-ice-servers`, {
        // TURN_API: tests
        method: 'POST',
        headers: { Authorization: `Bearer ${this.env.TURN_KEY_API_TOKEN}`, 'Content-Type': 'application/json' },
        body: JSON.stringify({ ttl: 3600 }) // an hour (a leaked login is good that long): new calls after it fall back to STUN until the next join
      });
      if (res.ok) return (await res.json()).iceServers;
      console.error('TURN credentials failed', res.status, await res.text());
    } catch (e) {
      console.error('TURN credentials failed', e);
    }
  }

  webSocketClose(ws) {
    try {
      ws.close(1000);
    } catch {} // answer the close, or the app waits ~10 s for it before reconnecting
    const me = ws.deserializeAttachment() ?? {},
      { id } = me;
    this.fold(me);
    if (!id) return;
    this.roomCore?.forget(id);
    // an account's last device gone (not by Leave): it's Offline now (#610), with the picture it had. Not spent: at most one
    // write per close, and every close follows a join that was
    if (me.who?.startsWith('a:') && !me.left && !this.members(ws).some((m) => m.who === me.who)) {
      const pic = this.sql('SELECT pic FROM pics WHERE id = ?', id)[0]?.pic ?? null;
      const seen = this.remember(me, pic);
      this.members(ws).forEach((m) => this.send(m.ws, { t: 'offline', who: me.who, name: me.name, ...(pic && { pic }), seen }));
    }
    this.sql('DELETE FROM pics WHERE id = ?', id);
    this.sql('DELETE FROM profiles WHERE id = ?', id);
    this.pushRoster(ws);
  }

  driveLinked(name, nonce, code, error) {
    return driveLinked(this, name, nonce, code, error);
  } // drive: the OAuth callback, by RPC from the Worker
  voiceCount() {
    return this.members().filter((m) => m.voice).length;
  }
  // On the registry object only:
  async note(room) {
    await this.ctx.storage.put(`room:${room}`, Date.now());
  } // when: inVoice keeps a note made while it asked
  // Cached 30 s in memory (BUSY_CACHE_MS: tests), so hammering /busy doesn't wake every room; an evicted object asks anew
  inVoice() {
    const ms = Number(this.env.BUSY_CACHE_MS ?? 30000);
    if (!this.busy || Date.now() - this.busy.at >= ms) {
      const busy = (this.busy = { at: Date.now(), n: this.countVoice() });
      busy.n.catch(() => {
        if (this.busy === busy) this.busy = null;
      }); // a failure isn't kept
    }
    return this.busy.n;
  }
  async countVoice() {
    let n = 0;
    for (const [key, at] of await this.ctx.storage.list({ prefix: 'room:' })) {
      const here = await this.env.ROOMS.get(this.env.ROOMS.idFromName(key.slice(5))).voiceCount();
      // empty now; noted again at its next voice join (a join noted while we asked keeps it: the note changed)
      if (here) n += here;
      else if ((await this.ctx.storage.get(key)) === at) await this.ctx.storage.delete(key);
    }
    return n;
  }
  // On the quota object only (per room its stored jam bytes `jam:<room id>`, per open ticket `held:<ticket>`, per address
  // what its tickets asked for today `addr:<ip>`): may a ticket for size more bytes go out? null, or why not. One address
  // holds at most JAM.ADDR_HELD open and asks for JAM.ADDR_DAY a day, so tickets never used (or one stranger's rooms)
  // can't fill the account for everyone. Storage calls only, so no other request runs between the sums and the puts.
  // shortcut: `addr:` rows are never pruned (one per address that ever uploaded); prune them if strangers ever pile them up.
  async reserve(room, ticket, size, until, ip) {
    const now = Date.now(),
      env = this.env;
    let total = 0,
      mine = 0;
    for (const n of (await this.ctx.storage.list({ prefix: 'jam:' })).values()) total += n;
    const spent = [];
    for (const [k, h] of await this.ctx.storage.list({ prefix: 'held:' })) {
      if (h.until < now) spent.push(k);
      else {
        total += h.size;
        if (h.ip === ip) mine += h.size;
      }
    }
    if (spent.length) await this.ctx.storage.delete(spent.slice(0, 128)); // the most one delete takes
    if (mine + size > (Number(env.JAM_ADDR_HELD) || JAM.ADDR_HELD)) return 'Too many uploads going from your connection: wait for one to finish.';
    const day = await this.ctx.storage.get(`addr:${ip}`);
    const today = day && day.until > now ? day : { bytes: 0, until: now + DAY };
    if (today.bytes + size > (Number(env.JAM_ADDR_DAY) || JAM.ADDR_DAY)) return 'Your connection has uploaded a lot of audio today: try again tomorrow.';
    if (total + size > (Number(env.JAM_ACCOUNT_MAX) || ACCOUNT_MAX)) return SERVER_FULL;
    await this.ctx.storage.put({ [`held:${ticket}`]: { room, size, until, ip }, [`addr:${ip}`]: { ...today, bytes: today.bytes + size } });
    return null;
  }
  // On the quota object only: may this address make another room? ROOMS_MADE in a room's lifetime (IDLE_MS, from its
  // first), so it can't pile up rooms, each with its own budget. `made:<ip>` = { until, n }.
  // shortcut: `made:` rows are never pruned, like `addr:`; prune them if strangers ever pile them up.
  made(ip) {
    const now = Date.now(),
      kv = this.ctx.storage.kv,
      m: any = kv.get(`made:${ip}`),
      cur = m?.until > now ? m : { until: now + IDLE_MS, n: 0 };
    if (cur.n >= (Number(this.env.ROOMS_MADE) || ROOMS_MADE)) return 'Too many new rooms from your address lately. Join one you have, or try again in a few weeks.';
    kv.put(`made:${ip}`, { ...cur, n: cur.n + 1 });
    return null;
  }
  async settle(room, used, ticket) {
    if (ticket) await this.ctx.storage.delete(`held:${ticket}`);
    if (used > 0) await this.ctx.storage.put(`jam:${room}`, used);
    else await this.ctx.storage.delete(`jam:${room}`);
  }
  webSocketError(ws) {
    this.webSocketClose(ws);
  }
}
