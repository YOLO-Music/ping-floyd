// Room server on Cloudflare: one Durable Object per room name, speaking the same messages as host.js, so the app
// talks to either. Voice/video never touch it (peer to peer, or Cloudflare TURN when a direct path fails).
// The room sleeps between messages (WebSocket hibernation), so idle members cost nothing; 'ping' is answered without waking it.
import { DurableObject } from 'cloudflare:workers';
import { lockoutKey, sweepFails } from './ip.js';
import { driveMessage, driveLinked, oauthCallback, startUpload, verifyUpload, fileStart, deleteFile, streamFile, accessToken } from './drive.js'; // Google Drive for jam audio: the hooks are marked "drive"
import {
  CHANNELS,
  VOICE_CHANNELS,
  voiceOf,
  isJamVoice,
  chatChannels,
  KEEP,
  SEND,
  PIC_KEEP,
  avatarOf,
  profileOf,
  isChat,
  chatEntry,
  adminError,
  openNotice,
  babyNotice,
  babySeed,
  babySeedOf,
  channelChange,
  topicChange,
  topicsOf,
  isMessageChange,
  messageChange,
  boardChange,
  emojiChange,
  searchSounds,
  LIMITS,
  nameFrom,
  renameError,
  dmEntry,
  nonceOf,
  forwardEntry,
  limited,
  shown,
  historyFor,
  MESSAGE_MAX,
  JOIN_WAIT_MS,
  RESUMES,
  LOCKOUT,
  joinName,
  jamUsed
} from '../shared/rules.ts';
import { plain, str, isTyping, SEARCH_MAX, searchSpec, searchMatch, searchHit } from '../shared/rules.ts';
import { eventChange, eventsFor } from '../shared/rules.ts'; // scheduled jams
import { LITE_SEND, liteOf } from '../shared/rules.ts'; // lite joins (#542)
import { eeChange, magicOf, magicChange, magicFx } from '../shared/rules.ts'; // /ee (admins; .claude/notes/chat.md); magic words (#721)
import { publicPage, gifLookup, gifSite } from '../shared/rules.ts'; // GIF links in chat (#709)
import { readsOf, newerReads, mentionOf } from '../shared/rules.ts'; // read state (#744)
import { accountHttp, discordCallback, discordDonePage, accounts, isPrivate, PRIVATE } from './accounts.js'; // optional accounts: sign-in and settings sync
import { identityOf } from './identity.js'; // signed identities (#541)
export { Accounts } from './accounts.js';
import {
  JAM,
  ownerKeyOf,
  ownerKeysOf,
  jamList,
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
  togetherOf,
  clipNotice,
  clickBack,
  resumeOf,
  statusOf,
  micOf,
  sameMic,
  ringOf
} from '../shared/rules.ts';
const IDLE_MS = 90 * 864e5; // a room nobody joins for 90 days is deleted (chat, password, admins): anyone can make rooms
const OFFLINE_MAX = 100; // signed-in accounts listed as Offline (#610; OFFLINE_MAX var: tests); one not seen for IDLE_MS is forgotten
const TRASH_EACH = 40; // Drive files trashed per event (driveTrash)
const WAITING_MAX = 16; // sockets per address that haven't joined yet
const DAY = 864e5;
// The free plan's ~100k Durable Object rows written a day are the whole account's (#523): one address sends at most
// ADDR_WRITES messages that write a UTC day in each room (spend: a join or resume is one, a wrong password WRONG_COST), and
// makes at most ROOMS_MADE rooms in a room's lifetime (the quota object's made), so it costs at most ~5 x 1000 x ~3 rows a
// day. A friend sends a few hundred; one address can never use up anyone else's.
const ADDR_WRITES = 1000;
const PEEK_SCAN = 100; // a peek's summary reads at most this many unread messages in all, from the channels with news (#744; PEEK_SCAN var: tests)
const GRANTS = 20; // access given a day per giver in a room (#544)
const WHO = /^(a:[\w-]{1,64}|g:[0-9a-f]{16})$/; // who (#551): an account's or a guest's
const WRONG_COST = 10;
const ROOMS_MADE = 5;
const WRITES_FULL = 'Slow down: your connection has saved a lot in this room today. Messages and changes work again at 00:00 UTC.';
// messages that may write, each one of the sender's budget; not a kick or ban (an admin can always remove someone, and
// each needs a join, which counts), nor opening a song (a read)
const WRITES = new Set(['chat', 'forward', 'react', 'edit', 'delete', 'pin', 'vote', 'avatar', 'profile', 'event', 'board', 'emoji', 'jam', 'admin', 'read']);
const FREE = new Set(['jam:open', 'admin:kick', 'admin:ban']);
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

// GIF search (KLIPY, its Tenor-style v2 API). The key is a server secret (KLIPY_API_KEY), so it never ships in the app,
// and only room members can search: it goes over the room's socket. A test key allows ~100 searches an hour in all,
// so results are cached per room and each member gets a few searches a minute (the app also waits for a typing pause).
const KLIPY = 'https://api.klipy.com/v2';
const GIF_LIMIT = 50; // results per search (KLIPY's most); More GIFs asks for the next 50 (pos)
const SEARCH_CACHE_MS = 30 * 60 * 1000; // GIF and sound results
async function searchGifs(env, q, pos) {
  if (!env.KLIPY_API_KEY) return { error: "GIF search isn't set up on this server yet." };
  const url = new URL(`${env.KLIPY_API ?? KLIPY}/${q ? 'search' : 'featured'}`); // KLIPY_API: tests point it at a fake
  for (const [k, v] of Object.entries({
    key: env.KLIPY_API_KEY,
    client_key: 'ping-floyd',
    limit: GIF_LIMIT,
    media_filter: 'tinygif,mediumgif,gif',
    contentfilter: 'medium',
    ...(q && { q }),
    ...(pos && { pos })
  }))
    url.searchParams.set(k, v);
  let res;
  try {
    res = await fetch(url, { signal: AbortSignal.timeout(8000) });
  } catch {
    return { error: 'GIF search is not answering. Try again.' };
  }
  if (res.status === 429) return { error: 'Too many GIF searches for now. Try again in a while.' };
  if (!res.ok) return { error: `GIF search failed (${res.status}).` };
  const body = await res.json().catch(() => ({}));
  const results = [];
  for (const r of Array.isArray(body.results) ? body.results : []) {
    const f = r?.media_formats ?? {};
    const full = f.mediumgif ?? f.gif;
    const small = f.tinygif ?? full;
    if (typeof full?.url !== 'string' || typeof small?.url !== 'string') continue; // e.g. an ad
    const [w, h] = Array.isArray(full.dims) ? full.dims.map(Number) : [];
    results.push({ title: String(r.content_description ?? r.title ?? '').slice(0, 100), preview: small.url, url: full.url, w: w > 0 ? w : undefined, h: h > 0 ? h : undefined });
  }
  const next = typeof body.next === 'string' && body.next && body.next !== '0' ? body.next.slice(0, 200) : undefined; // where the next page starts
  return { results, next };
}

// Link previews (chat.js linkPreview): a YouTube, Spotify, SoundCloud or Bandcamp link unfurls into a card. The app sends
// {t:'preview', url}; the room fetches the provider's public oEmbed (Bandcamp has none: its page's og: tags), so friends'
// addresses never reach those sites. SSRF: only these URL shapes pass (previewTarget), the URL fetched is built from the
// parsed id (never the link as sent), no redirect is followed, 5 s at most and PREVIEW_BYTES read. Only the title,
// author, provider and an https thumbnail on that provider's image host (with its size) go back.
// A GIF link (chat.js askGif, #709: a GIF site's page like Tenor's, a .gif that didn't load; only gifLookup's: a GIF or
// clip site, or a .gif .gifv .mp4 .webm path, never any other link, which could be a one-time login or reset link) asks
// for its GIF: the link itself when it is an image/gif, else its page's og:/twitter: GIF, or a GIF-style mp4/webm
// (provider 'gif').
// SSRF: publicPage only (https, a public name, no IP address; Cloudflare's fetch can't reach a private network
// anyway), one redirect checked the same way, the same 5 s and PREVIEW_BYTES for both, and only an https image or
// video URL goes back, never a page. Its own ration and cache (kind 'gifpage'), so these never starve the cards.
const PREVIEW_BYTES = 64 * 1024; // an oEmbed answer is ~1 KB; Bandcamp's og: tags are in its page's first 2 KB
const PREVIEW_CACHE_MS = 864e5; // a day
const PREVIEW_PER_MINUTE = 20; // per address (the app asks only for messages scrolled into view)
const GIF_PAGES_ROOM = { ...LIMITS.roomSearch, n: 600 }; // every plain link in view is asked about once: a room's hour of them (each a cheap GET)
const PREVIEW_THUMBS = {
  youtube: /^i\.ytimg\.com$/,
  spotify: /^(i|mosaic)\.scdn\.co$|^image-cdn-(ak|fa)\.spotifycdn\.com$/,
  soundcloud: /^i\d\.sndcdn\.com$/,
  bandcamp: /^f\d\.bcbits\.com$/
};
// shortcut: a page's mp4/webm counts as a GIF when "gif" is in its link or the video's, or either is on a GIF site; a real video there plays muted, looped
const gifVideo = (url) => /gif/i.test(url) || gifSite(new URL(url).hostname);
function previewTarget(link) {
  let u;
  try {
    u = new URL(link);
  } catch {
    return null;
  }
  if (u.protocol !== 'https:' || u.username || u.password || u.port) return null;
  const h = u.hostname,
    p = u.pathname.replace(/(.)\/$/, '$1');
  const oembed = (provider, base, page) => ({ provider, page, fetch: `${base}${encodeURIComponent(page)}` });
  let m;
  if (/^((www|m|music)\.)?youtube\.com$|^youtu\.be$/.test(h)) {
    const id = h === 'youtu.be' ? p.slice(1) : p === '/watch' ? u.searchParams.get('v') : p.match(/^\/(?:shorts|live)\/(.*)$/)?.[1];
    return /^[\w-]{11}$/.test(id ?? '') ? oembed('youtube', 'https://www.youtube.com/oembed?format=json&url=', `https://www.youtube.com/watch?v=${id}`) : null;
  }
  if (h === 'open.spotify.com' && (m = p.match(/^(?:\/intl-[a-z]{2}(?:-[a-z]{2})?)?\/(track|album|playlist|artist|episode|show)\/([A-Za-z0-9]{22})$/i))) {
    return oembed('spotify', 'https://open.spotify.com/oembed?url=', `https://open.spotify.com/${m[1].toLowerCase()}/${m[2]}`);
  }
  if (/^((www|m)\.)?soundcloud\.com$/.test(h) && /^(\/[\w-]{1,100}){1,3}$/.test(p)) {
    return oembed('soundcloud', 'https://soundcloud.com/oembed?format=json&url=', `https://soundcloud.com${p.toLowerCase()}`);
  }
  const band = h.match(/^([a-z0-9-]{1,63})\.bandcamp\.com$/)?.[1],
    item = p.toLowerCase().match(/^\/(album|track)\/([a-z0-9-]{1,200})$/);
  if (band && item) {
    // no oEmbed: the page itself, rebuilt from its parts
    const page = `https://${band}.bandcamp.com/${item[1]}/${item[2]}`;
    return { provider: 'bandcamp', page, fetch: page, html: true };
  }
  return gifLookup(u) && !/(^|\.)(youtube\.com|youtu\.be|spotify\.com|soundcloud\.com|bandcamp\.com)$/.test(h) ? gifTarget(link) : null;
}
// a GIF link (or its redirect): fetched for its GIF (fetchPreview), or null when publicPage refuses it
function gifTarget(link, base?) {
  const page = publicPage(link, base);
  return page && { provider: 'gif', page, fetch: page, html: true, any: true };
}
const ENTITIES = { amp: '&', quot: '"', apos: "'", lt: '<', gt: '>' };
const unescapeHtml = (s) =>
  s.replace(/&(?:#(\d{1,7})|#x([0-9a-f]{1,6})|(amp|quot|apos|lt|gt));/gi, (_, dec, hex, name) =>
    name ? ENTITIES[name.toLowerCase()] : String.fromCodePoint(Math.min(dec ? Number(dec) : parseInt(hex, 16), 0x10ffff))
  );
async function fetchPreview(env, t, signal = AbortSignal.timeout(5000), hops = 0) {
  const none = { preview: null, error: 'No preview for that link.' }; // the provider's answer: cached like a preview (searchOnce)
  const later = { error: 'No preview right now.' }; // a timeout, a 5xx or 429: not cached, so a later ask fetches again
  // PREVIEW_API: tests send every fetch to a fake, as <PREVIEW_API>/<host>/<path>
  const url = env.PREVIEW_API ? t.fetch.replace('https://', `${env.PREVIEW_API}/`) : t.fetch;
  let body = '';
  try {
    const res = await fetch(url, { redirect: 'manual', signal });
    if (t.any && res.status >= 300 && res.status < 400) {
      // one redirect (tenor.com/<id>.gif is one to its page), checked like the link
      res.body?.cancel().catch(() => {});
      const to = res.headers.get('location');
      const next = !hops && to && gifTarget(to, t.fetch);
      return next ? fetchPreview(env, next, signal, 1) : none; // the same 5 s
    }
    if (res.status !== 200 || !res.body) return res.status === 404 || (t.any && res.status < 500 && res.status !== 429) ? none : later;
    const type = res.headers.get('content-type') ?? '';
    if (t.any && !/^text\/html/i.test(type)) {
      res.body.cancel().catch(() => {});
      return /^image\/gif/i.test(type) ? { preview: { provider: 'gif', thumb: t.fetch } } : none; // a .gif that is a GIF; never another file
    }
    const reader = res.body.getReader(),
      dec = new TextDecoder();
    for (let n = 0; ;) {
      // stop at PREVIEW_BYTES: a JSON cut there fails to parse; a page's og: tags are long past
      const { done, value } = await reader.read();
      if (done) break;
      body += dec.decode(value.subarray(0, PREVIEW_BYTES - n), { stream: true });
      if ((n += value.length) >= PREVIEW_BYTES) {
        reader.cancel().catch(() => {});
        break;
      }
    }
  } catch {
    return later;
  }
  let d;
  if (t.html) {
    // <meta property|name="k" content="v">, in either order; bounded, so a crafted page can't make the regexes backtrack for seconds
    const tags = (body.match(/<meta\s[^<>]{0,2000}>/gi) ?? []).map((tag) =>
      Object.fromEntries([...tag.matchAll(/([\w:-]{1,60})\s*=\s*(?:"([^"]*)"|'([^']*)')/g)].map((a) => [a[1].toLowerCase(), a[2] ?? a[3]]))
    );
    const meta = (k) => unescapeHtml(tags.find((a) => (a.property ?? a.name) === k)?.content ?? ''),
      og = (k) => meta(`og:${k}`);
    if (t.any) return gifOf(meta, t.fetch);
    d = { title: og('title'), author_name: og('site_name'), thumbnail_url: og('image'), thumbnail_width: Number(og('image:width')), thumbnail_height: Number(og('image:height')) };
  } else {
    try {
      d = JSON.parse(body);
    } catch {
      return none;
    }
  }
  if (!d || typeof d !== 'object') return none;
  const text = (v, n) =>
    typeof v === 'string'
      ? v
          .replace(/[\u0000-\u001f\u007f-\u009f\u2028\u2029]/g, ' ')
          .trim()
          .slice(0, n)
      : '';
  const title = text(d.title, 200);
  if (!title) return none;
  let thumb;
  try {
    const u = new URL(d.thumbnail_url);
    if (u.protocol === 'https:' && !u.username && !u.password && !u.port && PREVIEW_THUMBS[t.provider].test(u.hostname) && u.href.length <= 500) thumb = u.href;
  } catch {
    /* none */
  }
  const dim = (v) => (thumb && Number.isInteger(v) && v > 0 && v <= 4000 ? v : undefined);
  return { preview: { provider: t.provider, title, author: text(d.author_name, 100) || undefined, thumb, w: dim(d.thumbnail_width), h: dim(d.thumbnail_height) } };
}
// A page's GIF (meta(k): its <meta> k): its image when that's a .gif, else a GIF-style mp4/webm (gifVideo); an https URL
// on a public name (publicPage), with its size. Else no preview (cached).
function gifOf(meta, page) {
  const pick = (keys, file) => keys.map((k) => meta(k) && publicPage(meta(k), page)).find((u) => u && file.test(new URL(u).pathname));
  const dim = (k) => {
    const v = Number(meta(k));
    return Number.isInteger(v) && v > 0 && v <= 4000 ? v : undefined;
  };
  const gif = pick(['og:image', 'og:image:secure_url', 'og:image:url', 'twitter:image', 'twitter:image:src'], /\.gif$/i);
  if (gif) return { preview: { provider: 'gif', thumb: gif, w: dim('og:image:width'), h: dim('og:image:height') } };
  const video = pick(['og:video:secure_url', 'og:video', 'og:video:url', 'twitter:player:stream'], /\.(mp4|webm)$/i);
  if (video && (gifVideo(page) || gifVideo(video))) return { preview: { provider: 'gif', thumb: video, video: true, w: dim('og:video:width'), h: dim('og:video:height') } };
  return { preview: null, error: 'No preview for that link.' };
}

// Soundboard (rules.js): MyInstants searches are cached and rationed like GIFs (MYINSTANTS: tests point it at a fake);
// the room's board is one storage value, written only when someone edits it. Plays are relayed, never stored.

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
  declare babyTimes: Times;
  declare baby: number; // babyOn()
  declare boardTimes: Times;
  declare changeTimes: Times;
  declare chatTimes: Times;
  declare dmTimes: Times;
  declare joinTimes: Times;
  declare keyAsked: number; // when the Accounts key was last asked for (signedIn)
  declare heardKey: { kid: string; key: string }; // the Accounts key, asked for but not stored yet (signedIn)
  declare openTimes: Times;
  declare renameTimes: Times;
  declare signalTimes: Times;
  declare stateTimes: Times;
  declare timeTimes: Times;
  declare togetherTimes: Times;
  declare jamUploads: Times;
  declare jamEdits: Times;
  declare roomSearches: Times;
  declare searchTimes: Record<string, Times>;
  declare searchCache: Record<string, Map<string, { at: number; found: any }>>;
  declare picTimes: Map<string, number>;
  declare profileTimes: Map<string, number>;
  declare playTimes: Map<string, number>;
  declare typedAt: Map<number, number>;
  declare eventTimes: Times;
  declare ringTimes: Times;
  declare ringPairs: Times;
  declare emojiTimes: Times;
  declare eeTimes: Times;
  declare magicTimes: Times;
  declare magicNow: ReturnType<typeof magicOf>; // magic()
  declare searchRuns: Map<string, any>;
  declare reported: number;
  declare busy: { at: number; n: Promise<number> } | null;
  declare jamUploading: number;
  declare trashing: boolean;
  declare tables: boolean;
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
  // /babytalk (#683): its seed for everyone's babies (#718), 0 when off; read once per wake
  async babyOn() {
    return (this.baby ??= babySeedOf(await this.ctx.storage.get('babytalk')));
  }
  // babyTalk's { names, ee } while it's on, else false
  async babyKeep() {
    return (await this.babyOn()) && { names: this.members().map((m) => m.name), ee: (await this.ctx.storage.get('ee')) ?? [] };
  }
  // the room's magic words (rules.js magicOf; #721): read once per wake, as every chat message needs it
  async magic() {
    return (this.magicNow ??= magicOf(await this.ctx.storage.get('magic')));
  }
  async topics() {
    return (await this.ctx.storage.get('topics')) ?? {};
  } // channel -> topic text
  // where a message to c may go: the channels, plus c when it is a live song's chat (rules.js chatChannels; a row read only then)
  async chats(c) {
    return chatChannels(await this.channels(), c, this.songLive(c) ? [c.slice(4)] : []);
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
    await this.ctx.storage.deleteAll();
    this.tables = false; // deleteAll drops the tables too: the next write makes them again (sql)
    this.magicNow = this.baby = undefined; // a room made again under this name starts without the old one's magic words or baby talk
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
  spend(ws, me, cost = 1) {
    const day = this.day(),
      today = (w) => (w?.day === day ? w.n : 0),
      kept: any = this.ctx.storage.kv.get('writes');
    const n = (kept?.day === day ? (kept.by[me.ip] ?? 0) : 0) + this.ctx.getWebSockets(me.ip).reduce((s, x) => s + today(x.deserializeAttachment()?.w), 0);
    if (n >= (Number(this.env.ADDR_WRITES) || ADDR_WRITES)) return WRITES_FULL;
    me.w = { day, n: today(me.w) + cost };
    ws.serializeAttachment(me);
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
      .sort((a, b) => a.id - b.id); // join order, like host.js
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
    if (typeof raw !== 'string' || raw.length > MESSAGE_MAX) return ws.close(1009, 'too big');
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

    if (isChat(msg, await this.chats(msg.channel))) {
      // per address: friends never hit it; a script would use up the free plan's daily writes
      const error = limited((this.chatTimes ??= new Map()), me.ip, LIMITS.message);
      if (error) return this.send(ws, { t: 'notice', text: error, ...nonceOf(msg) });
      await this.postChat(chatEntry(msg, me, await this.babyKeep()), ws, nonceOf(msg), magicFx(msg.text, await this.magic()));
    } else if (msg.t === 'read') {
      // read state (#744): newer times than stored, for a channel or live song chat; the same who's other sockets get them
      if (!me.who) return;
      const chans = await this.channels(),
        reads = newerReads(
          this.readsOf(me.who),
          readsOf(msg.reads, (c) => chans.includes(c) || this.songLive(c))
        );
      const n = Object.keys(reads).length;
      if (n > 1 && this.spend(ws, me, n - 1)) return; // a row each (the first was spent above), as a chat file's ticket
      for (const [c, ts] of Object.entries(reads)) this.sql('INSERT INTO reads VALUES (?1, ?2, ?3) ON CONFLICT (who, channel) DO UPDATE SET ts = ?3', me.who, c, ts);
      if (n) for (const m of this.members(ws)) if (m.who === me.who) this.send(m.ws, { t: 'read', reads });
    } else if (msg.t === 'forward') {
      await this.forward(ws, me, msg, await this.chats(msg.channel));
    } else if (msg.t === 'voice') {
      const voice = voiceOf(msg, await this.voiceChannels(), this.songLive(msg.channel) ? [(msg.channel as string).slice(4)] : []); // songLive: a `jam:<id>` string
      if (voice === undefined) return;
      const error = limited((this.stateTimes ??= new Map()), me.ip, LIMITS.state);
      if (error) return this.send(ws, { t: 'notice', text: error });
      const note = voice && !me.voice && me.room && !this.spend(ws, me); // the registry write counts; past the budget voice still works, unnoted
      // the channel's running click (each member there keeps it: together()), or none, which ends ours from elsewhere; a
      // reconnecting app's own when nobody else is there yet (a restarted room forgot it). A jam voice's song playing for
      // everyone too, so a latecomer joins it in step.
      const there = voice ? this.members(ws).filter((m) => m.voice === voice) : [];
      const click = there.find((m) => m.click)?.click ?? (voice && !there.length ? clickBack(msg.click, Date.now(), me.id) : null);
      const play = isJamVoice(voice) && (there.find((m) => m.play)?.play ?? (me.voice === voice && me.play)); // alone after a reconnect: its own
      const { click: _, clip, play: _p, mic, ...rest } = me; // the clip buffer ends with voice (clip.js turns it off there too); Mute and Deafen too
      ws.serializeAttachment({ ...rest, voice, ...(click && { click }), ...(play && { play }), ...(voice && clip && { clip }), ...(voice && mic && { mic }) });
      this.send(ws, click ?? { t: 'click' });
      if (play) this.send(ws, play);
      // one device per account in voice (#560): its other device here drops out of voice (no echo of yourself), staying in the room
      const moved = voice && me.who?.startsWith('a:') ? this.members(ws).find((m) => m.who === me.who && m.voice) : undefined;
      if (moved) {
        const { ws: mws, click: _c, clip: _cl, play: _pl, mic: _m, ...was } = moved;
        mws.serializeAttachment({ ...was, voice: false });
        this.send(mws, { t: 'moved' });
      }
      this.pushRoster(undefined, voice ? moved?.id : me.id); // gone: left voice, so friends hang up at once (never kept as reconnecting)
      if (note) await registry(this.env).note(me.room); // a write: only on joining voice, not on a switch
    } else if (msg.t === 'mic') {
      // Mute and Deafen: the badges on friends' call tiles (rules.js micOf)
      const mic = micOf(msg);
      if (!me.voice || !mic || sameMic(me.mic, mic)) return;
      const error = limited((this.stateTimes ??= new Map()), me.ip, LIMITS.state);
      if (error) return this.send(ws, { t: 'notice', text: error });
      ws.serializeAttachment({ ...me, mic });
      this.pushRoster();
    } else if (msg.t === 'clip') {
      // Clip that's buffer (renderer/clip.js): the roster's clip, so the channel knows
      if (!me.voice || typeof msg.on !== 'boolean' || !!me.clip === msg.on) return;
      const error = limited((this.stateTimes ??= new Map()), me.ip, LIMITS.state); // each turn-on tells the channel
      if (error) return this.send(ws, { t: 'notice', text: error });
      const { clip: _, ...rest } = me;
      ws.serializeAttachment(msg.on ? { ...rest, clip: true } : rest);
      this.pushRoster();
      // said in the channel too: apps without the badge show notices
      if (msg.on)
        this.members(ws)
          .filter((m) => m.voice === me.voice)
          .forEach((m) => this.send(m.ws, { t: 'notice', text: clipNotice(me.name) }));
    } else if (msg.t === 'status') {
      // people.js: the status line, idle/DND, the DAW that's open (rules.js statusOf)
      const st = statusOf(msg);
      if (JSON.stringify(st) === JSON.stringify(me.st ?? {})) return; // no change: no roster
      const error = limited((this.stateTimes ??= new Map()), me.ip, LIMITS.state);
      if (error) return this.send(ws, { t: 'notice', text: error });
      ws.serializeAttachment({ ...me, st }); // ≤ 88 characters: the worst-case attachment (room.test.js) holds it
      this.pushRoster();
    } else if (msg.t === 'avatar') {
      const pic = avatarOf(msg.pic);
      if (pic === undefined || limited((this.picTimes ??= new Map()), me.ip, LIMITS.avatar)) return; // each change is a write
      if (pic) this.sql('INSERT OR REPLACE INTO pics VALUES (?, ?)', me.id, pic);
      else this.sql('DELETE FROM pics WHERE id = ?', me.id);
      this.members().forEach((m) => this.send(m.ws, { t: 'avatar', id: me.id, pic }));
    } else if (msg.t === 'profile') {
      const profile = profileOf(msg.profile);
      // each change is a write; a member's first is free (LIMITS.profile), counted all the same
      if (!profile || (limited((this.profileTimes ??= new Map()), me.ip, LIMITS.profile) && me.profiled)) return;
      if (!me.profiled) ws.serializeAttachment({ ...me, profiled: true });
      this.sql('INSERT OR REPLACE INTO profiles VALUES (?, ?)', me.id, JSON.stringify(profile));
      this.members().forEach((m) => this.send(m.ws, { t: 'profile', id: me.id, profile }));
    } else if (msg.t === 'leave') {
      this.forget(me.who); // Leave (#610)
    } else if (msg.t === 'time') {
      // the room clock; counted in memory per member (a sleeping room forgets: a few more pass)
      if (typeof msg.c === 'number' && !limited((this.timeTimes ??= new Map()), me.id, LIMITS.time)) this.send(ws, { t: 'time', c: msg.c, s: Date.now() });
    } else if (msg.t === 'click' || msg.t === 'play') {
      this.together(ws, me, msg);
    } else if (msg.t === 'signal') {
      if (limited((this.signalTimes ??= new Map()), me.id, LIMITS.signal)) return; // per member: housemates share an address
      const to = this.members().find((m) => m.id === msg.to);
      if (to) this.send(to.ws, { t: 'signal', from: me.id, data: msg.data });
    } else if (msg.t === 'admin') {
      await this.admin(ws, me, msg);
    } else if (msg.t === 'grant') {
      await this.grant(ws, me, msg);
    } else if (msg.t === 'drive') {
      await driveMessage(this, ws, me, msg); // drive: status (anyone), link and unlink (admins)
    } else if (msg.t === 'gifs') {
      const q = plain(msg.q, 50).toLowerCase(),
        pos = plain(msg.pos, 200); // never String(): {toString: 1} throws
      // rationed per address: a stranger's many sockets share one ration
      this.send(ws, { t: 'gifs', q, pos, ...(await this.searchOnce('gifs', me.ip, `${q}\n${pos}`, LIMITS.gifs, () => searchGifs(this.env, q, pos))) });
    } else if (msg.t === 'preview') {
      const url = typeof msg.url === 'string' && msg.url.length <= 500 ? msg.url : '';
      const target = previewTarget(url); // cached per page, so every way of writing one link shares a fetch
      this.send(ws, {
        t: 'preview',
        url,
        ...(target
          ? await this.searchOnce(
              target.provider === 'gif' ? 'gifpage' : 'preview',
              me.ip,
              target.page,
              { n: PREVIEW_PER_MINUTE, error: 'Too many link previews this minute.', room: target.provider === 'gif' ? GIF_PAGES_ROOM : undefined },
              () => fetchPreview(this.env, target),
              PREVIEW_CACHE_MS
            )
          : { error: 'No preview for that link.' })
      });
    } else if (isTyping(msg, await this.chats(msg.channel))) {
      // relayed, never stored: no writes. In memory per member; a sleeping room forgets, which only lets one more through
      if (limited((this.typedAt ??= new Map()), me.id, LIMITS.typing)) return;
      this.members(ws).forEach((m) => this.send(m.ws, { t: 'typing', id: me.id, channel: msg.channel }));
    } else if (msg.t === 'search' && searchSpec(msg)) {
      const spec = searchSpec(msg);
      this.send(ws, { t: 'search', q: spec.q, ...(await this.searchOnce('chat', me.ip, undefined, LIMITS.search, () => this.search(spec))) });
    } else if (isMessageChange(msg, await this.chats(msg.channel)) || (msg.t === 'pins' && (await this.chats(msg.channel)).includes(msg.channel))) {
      await this.messageChange(ws, me, msg);
    } else if (msg.t === 'sounds') {
      const q = plain(msg.q, 50).toLowerCase();
      this.send(ws, { t: 'sounds', q, ...(await this.searchOnce('sounds', me.ip, q, LIMITS.sounds, () => searchSounds(q, this.env.MYINSTANTS))) });
    } else if (msg.t === 'event') {
      // scheduled jams (rules.js eventChange): one storage value, written on a change
      const error = limited((this.eventTimes ??= new Map()), me.ip, LIMITS.event);
      if (error) return this.send(ws, { t: 'notice', text: error });
      const change = eventChange(await this.ctx.storage.get('events'), msg, me, { admin: me.admin, voices: await this.voiceChannels() });
      if (change.error) return this.send(ws, { t: 'notice', text: change.error });
      await this.ctx.storage.put('events', change.events);
      this.members().forEach((m) => this.send(m.ws, eventsFor(change.events, m))); // each their own mine
    } else if (msg.t === 'board') {
      await this.editBoard(ws, me, msg);
    } else if (msg.t === 'emoji') {
      await this.editEmoji(ws, me, msg);
    } else if (msg.t === 'sound') {
      await this.playSound(ws, me, msg);
    } else if (msg.t === 'dm') {
      const to = this.members().find((m) => m.id === msg.to);
      if (!to) return this.send(ws, { t: 'notice', text: "They aren't in the room anymore.", ...nonceOf(msg) });
      const ration = () => limited((this.dmTimes ??= new Map()), me.ip, LIMITS.message);
      let entry, error;
      if (msg.src) {
        // a forward: the ration first, then the one row read
        error = ration();
        if (!error) ({ entry, error } = forwardEntry(await this.source(msg.src), me, to));
      } else error = (entry = dmEntry(msg, me, to)) && ration();
      if (error) return this.send(ws, { t: 'notice', text: error, ...nonceOf(msg) });
      if (entry) [to.ws, ws].forEach((w) => this.send(w, { t: 'dm', msg: entry, ...(w === ws ? nonceOf(msg) : {}) })); // never stored
    } else if (msg.t === 'ring') {
      // ring a friend into voice: to them only, never stored; counted in memory (no writes)
      const to = this.members().find((m) => m.id === msg.to),
        out = ringOf(msg, me, to);
      const error = out?.error ?? (out && (limited((this.ringTimes ??= new Map()), me.ip, LIMITS.rings) ?? limited((this.ringPairs ??= new Map()), `${me.ip}>${to.id}`, LIMITS.ring)));
      if (error) return this.send(ws, { t: 'notice', text: error });
      if (out) this.send(to.ws, out);
    } else if (msg.t === 'jam' && typeof msg.do === 'string') {
      await this.jam(ws, me, msg);
      await this.driveTrash();
    } else if (msg.t === 'rename') {
      const name = nameFrom(msg.name);
      const error = renameError(me, name, this.members()) ?? limited((this.renameTimes ??= new Map()), me.ip, LIMITS.rename);
      if (error) return this.send(ws, { t: 'notice', text: error });
      ws.serializeAttachment({ ...me, name });
      this.pushRoster();
      this.members().forEach((m) => this.send(m.ws, { t: 'notice', text: `${me.name} is now ${name}.` }));
    }
  }

  // A new chat message: stored (the row's n is its id, stored in it too; deletes leave a tombstone row, so the newest n is
  // never reused), the channel trimmed now and then, sent to everyone
  async postChat(entry, from = null, tag = {}, fx = []) {
    const { channel } = entry;
    const [{ n }] = this.sql('SELECT COALESCE(MAX(n), 0) + 1 AS n FROM chat');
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
    this.members().forEach((m) => this.send(m.ws, { t: 'chat', msg: shown(entry), ...(fx.length && { fx }), ...(m.ws === from ? tag : {}) })); // the nonce: to its sender only; fx: its magic words' markers (rules.js magicFx)
    if (freed) await this.jamReport();
  }
  // The stored message a forward copies, or null: only from a channel that exists (a song's chat while the song does)
  async source(src) {
    const n = Number(src?.id);
    const row = typeof src?.channel === 'string' && (await this.chats(src.channel)).includes(src.channel) && Number.isInteger(n) && this.sql('SELECT msg FROM chat WHERE n = ?', n)[0];
    const m = row && JSON.parse(row.msg);
    return m && m.channel === src.channel ? m : null;
  }
  // { t: 'forward', channel, src: { channel, id } } into a channel: the same ration as chat
  async forward(ws, me, msg: Untrusted, targets) {
    if (!targets.includes(msg.channel)) return this.send(ws, { t: 'notice', text: 'That channel is gone.' });
    const error = limited((this.chatTimes ??= new Map()), me.ip, LIMITS.message);
    if (error) return this.send(ws, { t: 'notice', text: error });
    const f = forwardEntry(await this.source(msg.src), me, msg.channel);
    if (f.error) return this.send(ws, { t: 'notice', text: f.error });
    this.postChat(f.entry);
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

  // Reactions, edits, deletes and pins: each is a 1-row read and a 1-row write. The pins list (and the pin cap) reads
  // only pinned rows, ≤ 50: the chat_pins index, which SQLite uses only for the same WHERE term. Same ration as chat, its own count.
  async messageChange(ws, me, msg: Untrusted) {
    const error = limited((this.changeTimes ??= new Map()), me.ip, LIMITS.change);
    if (error) return this.send(ws, { t: 'notice', text: error });
    // without picture previews: the list doesn't show them (up to 20 × 100 KB)
    const pinned = () => this.sql("SELECT json_remove(msg, '$.image', '$.w', '$.h', '$.byKey') AS msg FROM chat WHERE channel = ? AND json_extract(msg, '$.pinned') IS 1 ORDER BY n", msg.channel);
    if (msg.t === 'pins') return this.send(ws, { t: 'pins', channel: msg.channel, msgs: pinned().map((r) => JSON.parse(r.msg)) });
    const custom = str(msg.emoji).startsWith(':') ? (await this.emojiList()).map((e) => e.name) : []; // a room emoji's: 1 more row read
    const row = this.sql('SELECT msg FROM chat WHERE n = ?', msg.id)[0];
    const change: any = messageChange(row && JSON.parse(row.msg), msg, me, () => pinned().length, custom, msg.t === 'edit' && (await this.babyKeep()));
    if (change.error) return this.send(ws, { t: 'notice', text: change.error });
    this.sql('UPDATE chat SET msg = ? WHERE n = ?', JSON.stringify(change.entry), msg.id);
    const freed = this.freeRiffs((change.freed ?? []).map((blob) => ({ blob }))); // a deleted riff's audio
    this.members().forEach((m) => this.send(m.ws, { t: 'update', msg: shown(change.entry) }));
    if (freed) await this.jamReport();
    if (change.trash) {
      this.trashLater([change.trash]);
      await this.driveTrash();
    } // a deleted file kept in the Drive: to its trash (keepFile)
  }

  // GIF, sound and chat searches and link previews: rationed per address (`ration`: LIMITS.gifs, sounds or search, or n a minute) and per room
  // (LIMITS.roomSearch). With a `key`, what was found is cached `ms` (30 min) per query, in memory: a sleeping room
  // forgets the cache, which only costs a search. Errors aren't cached, but a link with no preview is.
  async searchOnce(kind, ip, key, ration, run, ms = SEARCH_CACHE_MS) {
    const now = Date.now(),
      cache = key !== undefined && ((this.searchCache ??= {})[kind] ??= new Map());
    const hit = cache && cache.get(key);
    if (hit && now - hit.at < ms) return hit.found;
    const runs = (this.searchRuns ??= new Map()),
      at = `${kind}\n${key}`;
    if (cache && runs.has(at)) return runs.get(at); // the same search already running: shared (one fetch, one count)
    const error = limited(((this.searchTimes ??= {})[kind] ??= new Map()), ip, { ms: 60000, ...ration }) ?? limited((this.roomSearches ??= new Map()), kind, ration.room ?? LIMITS.roomSearch);
    if (error) return { error };
    const running = Promise.resolve(run()); // chat search answers at once (not a promise)
    if (cache) runs.set(at, running);
    const found = await running.finally(() => runs.delete(at));
    if (cache && (found.results || 'preview' in found)) {
      if (cache.size > 200) cache.delete(cache.keys().next().value);
      cache.set(key, { at: now, found });
    }
    return found;
  }

  // Newest first, stopping at SEARCH_MAX hits: rows read (the free plan's daily budget) are the rows scanned until then,
  // at most every stored message (KEEP per channel). The text and name are matched here, not in SQL: SQLite's lower() and
  // NOCASE fold ASCII only, and É must find é (as in a hosted room).
  search(s) {
    const where = [`json_extract(msg, '$.text') IS NOT NULL`],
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
  async editEmoji(ws, me, msg: Untrusted) {
    const error = limited((this.emojiTimes ??= new Map()), me.ip, LIMITS.emoji);
    if (error) return this.send(ws, { t: 'notice', text: error });
    const change = emojiChange(await this.emojiList(), msg, me);
    if (change.error) return this.send(ws, { t: 'notice', text: change.error });
    await this.ctx.storage.put('emoji', change.emoji);
    this.members().forEach((m) => this.send(m.ws, { t: 'emoji', emoji: change.emoji }));
  }
  async boardList() {
    return (await this.ctx.storage.get('board')) ?? [];
  }
  // Anyone in the room may add or remove sounds; LIMITS.board per address, since each is a write.
  async editBoard(ws, me, msg: Untrusted) {
    const error = limited((this.boardTimes ??= new Map()), me.ip, LIMITS.board);
    if (error) return this.send(ws, { t: 'notice', text: error });
    const change = boardChange(await this.boardList(), msg);
    if (change.error) return this.send(ws, { t: 'notice', text: change.error });
    await this.ctx.storage.put('board', change.board);
    this.members().forEach((m) => this.send(m.ws, { t: 'board', sounds: change.board }));
  }
  // A sound from the board, to everyone in the sender's voice channel (the sender too): one per 2 s per address.
  // Playing together (rules.js togetherOf): to the sender's voice channel only (the sender too: every app starts from the
  // same message), never stored; a click stays in those members' attachments, so a latecomer gets it after a sleep
  together(ws, me, msg: Untrusted) {
    const out: any = me.voice && togetherOf(msg, Date.now());
    if (!out) return;
    const error = limited((this.togetherTimes ??= new Map()), me.ip, LIMITS.together);
    if (error) return this.send(ws, { t: 'notice', text: error });
    if (out.song && isJamVoice(me.voice) && out.song !== me.voice.slice(4)) return; // a jam voice plays only its own song
    const relay = { ...out, id: me.id };
    const keep = out.t === 'click' ? 'click' : isJamVoice(me.voice) && 'play'; // kept for latecomers (a plain channel's play isn't)
    for (const { ws: w, ...m } of this.members().filter((x) => x.voice === me.voice)) {
      if (keep) {
        delete m[keep];
        w.serializeAttachment(out.bpm || out.song ? { ...m, [keep]: relay } : m);
      }
      this.send(w, relay);
    }
  }

  async playSound(ws, me, msg: Untrusted) {
    const sound = me.voice && (await this.boardList()).find((s) => s.url === msg.url);
    if (!sound) return;
    const error = limited((this.playTimes ??= new Map()), me.ip, LIMITS.sound);
    if (error) return this.send(ws, { t: 'notice', text: error });
    this.members()
      .filter((m) => m.voice === me.voice)
      .forEach((m) => this.send(m.ws, { t: 'sound', from: me.id, ...sound }));
  }

  async join(ws, me, msg: Untrusted) {
    const now = Date.now();
    // a private server (accounts.ts isPrivate): an allowed account's signed identity or nothing, before anything is stored
    const signed = await this.signedIn(msg.identity, me.aud);
    if (isPrivate(this.env) && !signed?.ok) return this.reject(ws, PRIVATE, 'privateServer');
    if (this.sql('SELECT 1 FROM bans WHERE ip = ?', me.ip).length) return this.reject(ws, 'You are banned from this room.');
    // open (#483): an admin let anyone join without the password; the password stays stored for when it's turned off
    const open = (await this.ctx.storage.get('open')) === true;
    const fail = this.sql('SELECT n, until FROM fails WHERE ip = ?', me.ip)[0] ?? { n: 0, until: 0 };
    // each join writes (its resume row, the alarm): rationed per address, but a member's seamless reconnect never is.
    // JOIN_LIMIT var: the web e2e, whose two tabs (two devices) share 127.0.0.1 and reload ~12 times in 20 s (#409)
    const lite = liteOf(msg.lite, await this.channels()); // a room the app isn't showing (#542): no resume, no history
    const asked = lite ? undefined : msg.resume;
    const resuming = await this.resumeOk(asked);
    const joins = !resuming && limited((this.joinTimes ??= new Map()), me.ip, { ...LIMITS.join, n: Number(this.env.JOIN_LIMIT) || LIMITS.join.n });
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
    const owner = ownerKeyOf(msg.ownerKey); // the app's, once per install: who made which jam songs, tracks and takes
    const byKey = owner && (await sha(owner));
    const byKeys = await Promise.all(ownerKeysOf(msg.ownerKeysOld).map(sha)); // this install's keys from before an account's replaced it (account.js): still its own
    // who this is (#551): a signed-in person's account (a signed identity, #541), else per room, so rooms can't link a guest
    const { aud, ...was } = me;
    const who = signed ? `a:${signed.sub}` : owner && 'g:' + (await sha(`who:${me.room}:${owner}`)).slice(0, 16);
    // an admin's app keeps its key per room (localStorage) and sends it with every join
    const keyHash = key ? await sha(key) : typeof msg.key === 'string' ? await sha(msg.key) : null;
    const keyOk = !!keyHash && this.sql('SELECT 1 FROM admins WHERE hash = ?', keyHash).length > 0;
    // admin follows a signed-in account (#749): any device signed in to an admin account is admin; a guest has only its key
    const account = signed ? who : null;
    const admin = keyOk || (!!account && this.sql('SELECT 1 FROM admin_accounts WHERE who = ?', account).length > 0);
    // access (#544), in order: a ban (above), an admin key, a grant for who, open, the password; else invite-only
    const granted = !!who && this.sql('SELECT 1 FROM grants WHERE who = ?', who).length > 0;
    const knew = !!stored && hash === stored;
    if (!admin && !granted && !open) {
      if (!stored) return this.reject(ws, `This room is invite-only. Ask someone in it for an invite${Number(msg.v) >= 2 ? '.' : ' or update Ping Floyd.'}`);
      if (now < fail.until) return this.reject(ws, 'Too many wrong passwords. Wait a minute, then try again.');
      if (!knew) {
        this.spend(ws, me, WRONG_COST - 1);
        const n = fail.n + 1,
          out = n >= LOCKOUT.tries; // LOCKOUT.tries, then LOCKOUT.ms out
        // until: the lockout's end, else when it was touched (never a lockout: until <= now), so old rows can be swept
        this.sql('INSERT OR REPLACE INTO fails VALUES (?, ?, ?)', me.ip, out ? 0 : n, out ? now + LOCKOUT.ms : now);
        sweepFails(this);
        return this.reject(ws, 'Wrong password');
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
    // a lite join never replaces a full one (another device's call)
    const others = (lite ? this.members().filter((m) => m.lite) : this.members()).filter((m) => !(signed && m.who === who && m.dev !== signed.dev));
    const clash = !resuming && joinName(name, others, [byKey, ...byKeys], me.ip);
    if (clash?.error) return this.reject(ws, clash.error);
    if (clash?.ghost) {
      this.fold(clash.ghost);
      clash.ghost.ws.serializeAttachment({ ip: clash.ghost.ip }); // out of the roster now; its close cleans nothing up
      try {
        clash.ghost.ws.close(1000, 'replaced');
      } catch {}
    }
    // TURN logins only where a call can come: someone else is here (not this member's own old socket), or the room is
    // over a day old (rooms from before `made` count as old), so a stranger making rooms gets none
    const made = await this.ctx.storage.get('made');
    const turn = this.members().some((m) => m.id !== resuming?.id) || !(now - made < DAY);
    const iceServers = turn && !lite ? await this.ice() : undefined; // before taking an id, so no roster reaches this socket ahead of its welcome
    // seamless reconnect: the same id back for its secret (resumes keeps the hash from that id's welcome on, so a restarted
    // room still knows it), else a new id
    const back = await this.resumed(asked);
    const next = (await this.ctx.storage.get('nextId')) ?? 1;
    const id = back?.id ?? next;
    if (id >= next) await this.ctx.storage.put('nextId', id + 1); // an id is never given out twice
    const resume = lite ? undefined : crypto.randomUUID(); // a new secret each welcome
    if (resume) this.sql('INSERT OR REPLACE INTO resumes VALUES (?, ?)', id, await sha(resume));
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
      ...((admin || granted || knew) && { pw: true }), // in on their own (the password, a key or a grant), not only through open: only they may /claim an open room or give access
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
    const channels = await this.channels();
    if (lite) {
      // the messages after each since, and each channel's newest ts, as peek. The boundary (the last message at or before
      // since) is looked for only among the newest LITE_SEND + 1, so a since of 0 or older than the channel reads ~50 rows, not all
      const after = (c) =>
        this.sql(
          "SELECT msg FROM (SELECT n, msg FROM chat WHERE channel = ? AND n > IFNULL((SELECT n FROM (SELECT n, msg FROM chat WHERE channel = ? ORDER BY n DESC LIMIT ?) WHERE json_extract(msg, '$.ts') <= ? ORDER BY n DESC LIMIT 1), 0) AND json_extract(msg, '$.ts') > ? AND json_extract(msg, '$.deleted') IS NULL ORDER BY n DESC LIMIT ?) ORDER BY n",
          c,
          c,
          LITE_SEND + 1,
          lite[c],
          lite[c],
          LITE_SEND
        ).map((r) => JSON.parse(r.msg));
      const latest = Object.fromEntries(channels.map((c) => [c, this.newest(c)]).filter(([, ts]) => ts));
      this.send(ws, {
        t: 'welcome',
        v: 2,
        id,
        lite: true,
        channels,
        voiceChannels: await this.voiceChannels(),
        ...historyFor(Object.fromEntries(channels.map((c) => [c, after(c)])), self),
        latest,
        ...(open && { open }),
        ...(key && { key })
      });
      this.sendReads(ws, who);
      return this.pushRoster();
    }
    this.expireFiles(); // before the history it sends; the ledger heals below (jamReport)
    const { history, mine } = historyFor(Object.fromEntries(channels.map((c) => [c, this.lastOf(c)])), self); // not the songs' chats: those come on opening the song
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
    const pics = Object.fromEntries(this.sql('SELECT id, pic FROM pics').map((r) => [r.id, r.pic]));
    const ee: string[] = (await this.ctx.storage.get('ee')) ?? []; // /ee's phrases: only when there are some
    const profiles = Object.fromEntries(this.sql('SELECT id, profile FROM profiles').map((r) => [r.id, JSON.parse(r.profile)]));
    this.send(ws, {
      t: 'welcome',
      v: 2, // the protocol: who in the roster (#551)
      id,
      resume,
      ...(back && { resumed: true }),
      channels,
      topics: topicsOf(channels, await this.topics()),
      voiceChannels: await this.voiceChannels(),
      history,
      mine,
      iceServers,
      pics,
      profiles,
      offline: this.offline(),
      board: await this.boardList(),
      emoji: await this.emojiList(),
      jams: jamList(songs),
      jamKey,
      ...(ee.length && { ee }),
      fileMax: CHAT_FILE.MAX, // chat files are stored here (#642); host.js sends none: peer to peer
      ...(open && { open }),
      ...((await this.babyOn()) && { babytalk: true, babySeed: this.baby }),
      ...(key && { key })
    });
    this.pushRoster();
    // the ledger heals here: a report lost (or out of order) is put right at the room's next join (once per wake)
    const used = jamUsed(songs, undefined, riffs);
    if (used !== (this.reported ?? 0)) await this.jamReport(undefined, used);
    this.send(ws, { t: 'peek', peek: await this.peekKey(stored) }); // the key for this room's rail dot elsewhere (peek); not in the welcome: fewer merge clashes
    this.sendReads(ws, who); // this who's read state (#744), likewise
    this.send(ws, eventsFor(await this.ctx.storage.get('events'), self)); // scheduled jams, likewise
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
  sendReads(ws, who) {
    const reads = who ? this.readsOf(who) : {};
    if (Object.keys(reads).length) this.send(ws, { t: 'read', reads });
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

  // A rejoin's { id, secret } (rules.js resumeOf): { id, voice, click } when the secret's hash is the one kept for that id.
  // Its old socket, if the room hasn't seen it close yet (a network blip), leaves the roster quietly (one id, one member),
  // handing over its voice channel, click, clip flag and record lock, so friends' rosters never show it out of voice (their apps would hang up).
  // The app re-sends its voice, clip flag and record lock itself. Else undefined: a new id.
  async resumeOk(r) {
    // the resume, if its secret is the one kept for its id (a row read, nothing changed)
    const row = (r = resumeOf(r)) && this.sql('SELECT hash FROM resumes WHERE id = ?', r.id)[0];
    return row && row.hash === (await sha(r.secret)) ? r : undefined;
  }
  async resumed(r) {
    if (!(r = await this.resumeOk(r))) return;
    let was: any = {};
    for (const m of this.members().filter((x) => x.id === r.id)) {
      was = m;
      this.fold(m);
      m.ws.serializeAttachment({ ip: m.ip }); // so its close cleans nothing up (pics, profile) under the id we give back
      try {
        m.ws.close(1000, 'resumed');
      } catch {}
    }
    return { id: r.id, voice: was.voice ?? false, click: was.click, play: was.play, clip: was.clip, mic: was.mic, jamLock: was.jamLock };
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
  async jam(ws, me, msg: Untrusted) {
    if (msg.do === 'uploaded') return this.jamUploaded(ws, me, msg);
    const songs = this.jamSongs();
    if (msg.do === 'open') {
      // reads every song row
      const song = songs.find((s) => s.id === msg.song),
        c = song && `jam:${song.id}`;
      // its chat's history first, as a welcome sends a channel's (the app takes none before the song as an older server).
      // Only that read (~220 rows) is rationed, per member: the song itself always comes (the app has already cleared it)
      if (song && limited((this.openTimes ??= new Map()), me.id, LIMITS.open))
        this.send(ws, { t: 'jamChat', channel: c, rationed: true }); // the app keeps what it has
      else if (song) {
        const { history, mine } = historyFor({ [c]: this.lastOf(c) }, me);
        this.send(ws, { t: 'jamChat', channel: c, msgs: history[c], mine });
      }
      return this.send(ws, { t: 'jamSong', song: song ? jamSongFor(song, me) : { id: str(msg.song).slice(0, 40), deleted: true } });
    }
    const upload = msg.do === 'upload' || msg.do === 'riff' || msg.do === 'file'; // a riff: a chat message's audio (rules.js riffChange); a file: a chat file (fileChange)
    const req = Number.isInteger(msg.req) ? msg.req : undefined; // the app's own number for this upload
    const fail = (error) => this.send(ws, upload ? { t: 'jamTicket', req, error } : { t: 'notice', text: error });
    const limit = limited(upload ? (this.jamUploads ??= new Map()) : (this.jamEdits ??= new Map()), me.ip, upload ? LIMITS.jamUpload : LIMITS.jamEdit);
    if (limit) return fail(limit);
    const drive = msg.do === 'upload' && (await this.driveOn());
    const changeOf = async (caps = {}) =>
      msg.do === 'riff'
        ? riffChange(songs, msg, me, await this.chats(msg.channel), { ...this.jamBudget(), ...caps })
        : msg.do === 'file'
          ? fileChange(songs, msg, me, await this.chats(msg.channel), { ...this.jamBudget(), ...caps })
          : jamChange(songs, msg, me, { ...(upload && { ...this.jamBudget(drive), ...caps }), drive, locks: jamLocksOf(this.members()) });
    let change = await changeOf();
    // full, but dropping its oldest chat files would make room: they go once the bytes land (jamHttp)
    if (upload && !drive && /^The room is full/.test(change.error ?? '') && this.filesToDrop(Number(msg.size)).length) change = await changeOf({ roomMax: Infinity });
    const orDrive = (error) => (msg.do === 'upload' ? `${error} Or a room admin can link a Google Drive (Room settings).` : error);
    if (change.error) return fail(/room is full/.test(change.error) ? orDrive(change.error) : change.error);
    if (change.lock || change.unlock) {
      // the record lock lives in the recorder's attachment; the roster tells everyone (rec)
      const { jamLock, ...rest } = me;
      ws.serializeAttachment(change.lock ? { ...rest, jamLock: change.lock } : rest);
      return this.pushRoster();
    }
    if (upload) {
      const now = Date.now();
      const open = await this.ctx.storage.list({ prefix: 'jamUp:' });
      const spent = [...open].filter(([, t]) => now > t.until).map(([k]) => k);
      if (spent.length) await this.ctx.storage.delete(spent.slice(0, 128)); // the most one delete takes
      if ([...open.values()].filter((t) => t.id === me.id && now <= t.until).length >= JAM.TICKETS) return fail(`You have ${JAM.TICKETS} uploads going: wait for one to finish.`);
      // a chat file's rows count in the daily write budget (#523): ~1 a MB, on top of this message's 1
      const cost = msg.do === 'file' && this.spend(ws, me, Math.ceil(change.upload.size / JAM.CHUNK));
      if (cost) return fail(cost);
      const ticket = crypto.randomUUID();
      const full = !drive && (await this.jamReserve(ticket, change.upload.size, me.ip)); // the room's own storage
      if (full) return fail(orDrive(full));
      // Drive: the member's app PUTs the bytes to Google's resumable session, then says { do: 'uploaded', ticket, file }
      const session = drive && (await startUpload(this, { name: `${change.upload.name || 'take'}.${change.upload.ext}`, size: change.upload.size, type: `audio/${change.upload.ext}`, ticket }));
      if (session?.error) return fail(session.error);
      const until = Date.now() + (drive ? Number(this.env.JAM_DRIVE_TICKET_MS) || JAM.DRIVE_TICKET_MS : JAM.TICKET_MS); // JAM_DRIVE_TICKET_MS: tests
      await this.ctx.storage.put(`jamUp:${ticket}`, { ...change.upload, by: me.name, ...(me.byKey && { byKey: me.byKey }), id: me.id, until });
      return this.send(ws, { t: 'jamTicket', req, ticket, ...(session && { drive: session.url }) });
    }
    await this.jamDone(change, me, msg.do === 'new' || msg.do === 'dupsong'); // created: the maker's app opens it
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
    if (!up?.drive) return fail('That upload ticket was used, or is unknown.');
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
    await this.jamDone(change, this.ticketOwner(up));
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
  // Store a change and tell everyone: the song (or that it's gone), then the list.
  async jamDone({ song, removed, freed = [], trash = [] }, me, created?) {
    let n = 0;
    this.trashLater(trash); // Drive files go to its trash (30 days to restore) after this message (driveTrash)
    if (removed) {
      // its chat goes with it: messages, pins and riffs' audio, as a deleted channel's
      this.sql('DELETE FROM jam_songs WHERE id = ?', removed);
      n = this.freeRiffs(this.sql(`DELETE FROM chat WHERE channel = ? RETURNING ${BLOB} AS blob, json_extract(msg, '$.drive') AS drive`, `jam:${removed}`));
    } else this.sql('INSERT OR REPLACE INTO jam_songs VALUES (?, ?)', song.id, JSON.stringify(song));
    for (const blob of freed) this.sql('DELETE FROM jam_chunks WHERE blob = ?', blob);
    const all = this.members();
    const out = { t: 'jamSong', song: { id: removed, deleted: true }, from: me.id, ...(created && { created }) },
      shown = song && jamShown(song);
    all.forEach((m) => this.send(m.ws, song ? { ...out, song: jamSongFor(song, m, shown) } : out)); // each their own mine
    const list = { t: 'jams', jams: jamList(this.jamSongs()) };
    all.forEach((m) => this.send(m.ws, list));
    // its jam voice goes with it: those in it are out of voice (their apps leave when the song leaves their list)
    const gone = removed && all.filter((m) => m.voice === `jam:${removed}`);
    if (gone?.length) {
      for (const { ws: mws, click, play, clip, mic, ...m } of gone) mws.serializeAttachment({ ...m, voice: false });
      this.pushRoster();
    }
    if (n || freed.length) await this.jamReport();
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
    const limit = limited((this.jamUploads ??= new Map()), me.ip, LIMITS.jamUpload); // the jam uploads' ration: each is a few Google calls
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
      const body = new ReadableStream({
        pull: (c) => {
          // one 1 MB row per pull
          if (!next) return c.close();
          c.enqueue(new Uint8Array(next.data));
          next = row(n++);
        }
      });
      // blob ids are never reused, so a stored copy never goes stale
      return new Response(body, {
        headers: { ...cors, 'Content-Type': 'application/octet-stream', 'X-Content-Type-Options': 'nosniff', 'Cache-Control': 'public, max-age=31536000, immutable', ETag: `"${blob}"` }
      });
    }
    const kept = path.match(/^\/jam\/file\/(\d{1,15})$/)?.[1];
    if (kept && req.method === 'POST') return this.keepFile(req, Number(kept), no);
    const ticket = path.match(/^\/jam\/([\w-]{1,40})$/)?.[1];
    // a chat file's upload shows its progress (files.js: an XHR upload listener), which makes the browser ask first
    if (ticket && req.method === 'OPTIONS') return new Response(null, { status: 204, headers: { ...cors, 'Access-Control-Allow-Methods': 'POST', 'Access-Control-Max-Age': '86400' } });
    if (!ticket || req.method !== 'POST') return no(404, 'Not found.');
    const up = await this.ctx.storage.get(`jamUp:${ticket}`);
    if (!up) return no(403, 'That upload ticket was used, or is unknown.');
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
    this.jamUploading = (this.jamUploading ?? 0) + 1; // join's cleanup waits
    const id = crypto.randomUUID(); // never reused
    const buf = new Uint8Array(JAM.CHUNK);
    let n = 0,
      fill = 0,
      got = 0;
    const flush = () => {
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
      if (change.error) throw { status: 409, error: change.error };
      if (change.entry)
        await this.postChat(change.entry); // a riff or a chat file: its chat message
      else await this.jamDone(change, me);
      return Response.json({ blob: id }, { headers: cors });
    } catch (e) {
      try {
        this.sql('DELETE FROM jam_chunks WHERE blob = ?', id);
      } catch {}
      if (e.status) return no(e.status, e.error);
      console.error('jam upload failed', e); // e.g. SQLITE_FULL: the account's storage is used up
      return no(507, 'The room is full: delete a song or some takes, then try again.');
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
  }

  async newAdmin() {
    const key = crypto.randomUUID();
    this.sql('INSERT INTO admins VALUES (?)', await sha(key));
    return key;
  }

  // Who may give access (#544): 'members' (the default: rooms are friends) or 'admins'
  async invites() {
    return (await this.ctx.storage.get('invites')) ?? 'members';
  }
  // { t: 'grant', who }: access for that who, from an admin, or when invites is members from a member who has access now
  // (a grant: never someone only in through open, nor one revoked while still here). Rationed GRANTS a day per giver in this room (kept in fails: it survives sleep) and by the
  // address's daily writes. One write (two with the ration's row).
  async grant(ws, me, msg: Untrusted) {
    const tell = (text) => this.send(ws, { t: 'notice', text });
    if (typeof msg.who !== 'string' || !WHO.test(msg.who)) return tell("That isn't someone who can be given access.");
    const has = !!me.who && this.sql('SELECT 1 FROM grants WHERE who = ?', me.who).length > 0;
    if (!me.admin && (!has || (await this.invites()) !== 'members')) return tell('Only room admins can give access here.');
    const by = me.who ?? `admin:${me.id}`,
      key = `grant:${by}`,
      now = Date.now();
    const row = this.sql('SELECT n, until FROM fails WHERE ip = ?', key)[0];
    const live = row && row.until > now;
    if (live && row.n >= GRANTS) return tell("Slow down: you've given access to a lot of people today.");
    const full = this.spend(ws, me);
    if (full) return tell(full);
    if (!this.sql('INSERT OR IGNORE INTO grants VALUES (?, ?, ?) RETURNING who', msg.who, by, now).length) return tell('They have access already.');
    this.sql('INSERT OR REPLACE INTO fails VALUES (?, ?, ?)', key, live ? row.n + 1 : 1, live ? row.until : now + DAY);
    sweepFails(this);
    tell('Access given.');
  }

  async admin(ws, me, msg: Untrusted) {
    const tell = (text) => this.send(ws, { t: 'notice', text });
    const all = (m) => this.members().forEach((x) => this.send(x.ws, m));
    const claim = msg.do === 'claim'; // a room with no admin (made before admins existed, or its last admin unadmined): its first claimer
    if (claim) {
      if (this.sql('SELECT 1 FROM admins UNION ALL SELECT 1 FROM admin_accounts LIMIT 1').length) return tell('This room already has an admin.');
      if (!me.pw) return tell('Join with the room password to claim it.'); // an open room: a stranger who walked in can't take it
      msg = { do: 'admin', id: me.id };
      me = { ...me, admin: true };
    }
    const target = this.members().find((m) => m.id === msg.id); // after the claim's rewrite: admin.js sends no id
    // only a claim skips adminError: do 'admin' with your own id is refused like any other non-admin request
    const error = claim ? null : (adminError(me, msg, target) ?? (msg.do === 'ban' && target.ip === me.ip ? 'They share your internet connection: kick them instead.' : null));
    if (error) return tell(error);
    const { ws: tws, ...them } = target ?? {};
    switch (msg.do) {
      case 'kick':
      case 'ban':
        if (msg.do === 'ban') this.sql('INSERT OR IGNORE INTO bans VALUES (?)', them.ip);
        if (msg.do === 'ban' && them.who) this.sql('DELETE FROM grants WHERE who = ?', them.who); // a ban ends their access too; a kick doesn't
        this.fold(them);
        tws.serializeAttachment({ ip: them.ip }); // out of the roster now, not when the close lands
        this.sql('DELETE FROM resumes WHERE id = ?', them.id); // and no way back under that id
        this.forget(them.who); // and not listed as Offline (#610)
        this.reject(tws, `${me.name} removed you from the room.`);
        this.pushRoster(tws, them.id); // gone: removed, so apps hang up at once (never kept as reconnecting)
        await this.ctx.storage.put('peekSalt', crypto.randomUUID()); // their peek key ends (one write); everyone still here gets the new one
        all({ t: 'peek', peek: await this.peekKey(await this.ctx.storage.get('password')) });
        return all({ t: 'notice', text: `${me.name} ${msg.do === 'ban' ? 'banned' : 'removed'} ${them.name}.` });
      case 'unban':
        this.sql('DELETE FROM bans');
        return tell('Everyone banned can join again.');
      case 'admin':
      case 'unadmin': {
        const key = msg.do === 'admin' ? crypto.randomUUID() : null;
        const keyHash = key && (await sha(key));
        // admin follows a signed-in account (#749): written and removed for the account and its keys, so its other devices
        // here change too, and no device keeps an old key that still works. Removing it from a key (a device signed out
        // now) reaches the accounts that key came with too.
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
        this.pushRoster();
        return all({ t: 'notice', text: `${them.name} ${key ? 'is now an admin' : 'is no longer an admin'}.` });
      }
      case 'newchannel':
      case 'deletechannel': {
        const change = channelChange(await this.channels(), msg);
        if (change.error) return tell(change.error);
        await this.ctx.storage.put('channels', change.channels);
        const topics = await this.topics();
        if (msg.do === 'deletechannel' && topics[change.name]) {
          delete topics[change.name];
          await this.ctx.storage.put('topics', topics);
        }
        if (msg.do === 'deletechannel' && this.freeRiffs(this.sql(`DELETE FROM chat WHERE channel = ? RETURNING ${BLOB} AS blob, json_extract(msg, '$.drive') AS drive`, change.name)))
          await this.jamReport();
        all({ t: 'channels', channels: change.channels, topics });
        return all({ t: 'notice', text: `${me.name} ${msg.do === 'newchannel' ? 'added' : 'deleted'} #${change.name}.` });
      }
      case 'topic': {
        const channels = await this.channels(),
          change = topicChange(channels, await this.topics(), msg);
        if (change.error) return tell(change.error);
        await this.ctx.storage.put('topics', change.topics);
        all({ t: 'channels', channels, topics: change.topics });
        return all({ t: 'notice', text: change.text ? `${me.name} set the topic of #${change.name}.` : `${me.name} cleared the topic of #${change.name}.` });
      }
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
      case 'open': {
        const open = msg.open === true;
        await this.ctx.storage.put('open', open);
        all({ t: 'open', open });
        if (!open) {
          // strangers who came in while it was open lose their peek key (as after a kick); those here get the new one
          await this.ctx.storage.put('peekSalt', crypto.randomUUID());
          all({ t: 'peek', peek: await this.peekKey(await this.ctx.storage.get('password')) });
        }
        return all({ t: 'notice', text: openNotice(me, open) });
      }
      // access by who (#544): the list, who may give it, taking it from one person or from everyone
      case 'access':
        return this.send(ws, { t: 'access', grants: this.sql('SELECT who, by, at FROM grants ORDER BY at'), invites: await this.invites() });
      case 'invites': {
        if (msg.invites !== 'members' && msg.invites !== 'admins') return tell('Who can invite is members or admins.');
        await this.ctx.storage.put('invites', msg.invites);
        return all({ t: 'notice', text: `${me.name} let ${msg.invites === 'admins' ? 'only admins' : 'members'} give access to the room.` });
      }
      case 'revoke': {
        if (!this.sql('DELETE FROM grants WHERE who = ? RETURNING who', String(msg.who)).length) return tell('They have no access to remove.');
        // their peek key ends too (as after a kick); everyone else here gets the new one
        await this.ctx.storage.put('peekSalt', crypto.randomUUID());
        const peek = await this.peekKey(await this.ctx.storage.get('password'));
        this.members().forEach((m) => m.who !== msg.who && this.send(m.ws, { t: 'peek', peek }));
        return tell('Their access is removed. They can still join with the password, if the room has one.');
      }
      case 'revokeall': {
        this.sql('DELETE FROM grants');
        // their peek keys end too (as after a kick); everyone here gets the new one
        await this.ctx.storage.put('peekSalt', crypto.randomUUID());
        all({ t: 'peek', peek: await this.peekKey(await this.ctx.storage.get('password')) });
        return all({ t: 'notice', text: `${me.name} removed everyone's access: new joins need the password or a new invite.` });
      }
      case 'ee': {
        // the surprise's extra phrases (rules.js eeChange): one storage value; every app gets the list to match with
        const error = limited((this.eeTimes ??= new Map()), me.ip, LIMITS.ee);
        const change: any = error ? { error } : eeChange((await this.ctx.storage.get('ee')) ?? [], msg);
        if (change.error) return tell(change.error);
        await this.ctx.storage.put('ee', change.ee);
        all({ t: 'ee', ee: change.ee });
        return tell(change.text);
      }
      case 'magic': {
        // magic words (rules.js magicChange): the list to admins only; everyone else gets only the markers on new messages
        if (msg.op === 'get') return this.send(ws, { t: 'magic', magic: await this.magic() });
        const error = limited((this.magicTimes ??= new Map()), me.ip, LIMITS.magic);
        const change: any = error ? { error } : magicChange(await this.magic(), msg);
        if (change.error) return tell(change.error);
        await this.ctx.storage.put('magic', change.magic);
        this.magicNow = change.magic;
        return this.members().forEach((m) => m.admin && this.send(m.ws, { t: 'magic', magic: change.magic }));
      }
      case 'babytalk': {
        const slow = limited((this.babyTimes ??= new Map()), me.ip, LIMITS.babytalk);
        if (slow) return tell(slow);
        const seed = msg.on === true ? babySeed() : 0; // a new one each time it's turned on: the babies reshuffle (#718)
        await this.ctx.storage.put('babytalk', seed);
        this.baby = seed;
        all({ t: 'babytalk', on: !!seed, ...(seed && { seed }) });
        return all({ t: 'notice', text: babyNotice(me, !!seed) });
      }
      case 'newvoice':
      case 'deletevoice': {
        const change = channelChange(await this.voiceChannels(), msg);
        if (change.error) return tell(change.error);
        await this.ctx.storage.put('voiceChannels', change.channels);
        // people in a deleted channel are out of voice; their apps leave the call on voiceChannels
        for (const { ws: mws, ...m } of this.members()) if (m.voice === change.name) mws.serializeAttachment({ ...m, voice: false });
        all({ t: 'voiceChannels', voiceChannels: change.channels });
        if (msg.do === 'deletevoice') this.pushRoster();
        return all({ t: 'notice', text: `${me.name} ${msg.do === 'newvoice' ? 'added' : 'deleted'} 🔊 ${change.name}.` });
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
    this.signalTimes?.delete(id);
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
