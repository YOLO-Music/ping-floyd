// Host relay: runs inside the hosting user's app. Passes WebRTC signaling between
// peers and keeps the text chat. Voice/video never touch it (they go peer to peer).
import fs from 'fs';
import path from 'path';
import http from 'http';
import type { IncomingMessage, ServerResponse } from 'http';
import stream from 'stream';
import crypto from 'crypto';
import { WebSocketServer } from 'ws';
import type { WebSocket } from 'ws';
import { createRoom } from '../shared/room-core.ts';
import type { Member } from '../shared/room-core.ts';
import { openStore } from './host-store.ts';
import { JAM, ownerKeyOf, ownerKeysOf, jamChange, jamAdd, jamLocksOf, recOf, audioOk, riffsIn, riffChange, riffAdd, resumeOf } from '../shared/rules.ts';
import { LITE_SEND, liteOf } from '../shared/rules.ts'; // lite joins (#542)
import { readsOf } from '../shared/rules.ts'; // read state (#744)
import { CHANNELS, VOICE_CHANNELS, isJamVoice, chatChannels, KEEP, SEND, PIC_KEEP, babySeedOf, topicsOf, magicOf, eeOf, emojiOf, soundOf, LIMITS, nameFrom, limited, shown } from '../shared/rules.ts';
import { MESSAGE_MAX, JOIN_WAIT_MS, RESUMES, LOCKOUT, lockoutKey } from '../shared/rules.ts';
import { str, SEARCH_MAX, searchMatch, searchHit } from '../shared/rules.ts';
import { eventsNow } from '../shared/rules.ts'; // scheduled jams
// a chat message, a song or a client's message: JSON as the app sent it (rules.ts checks each field it reads)
type Msg = Record<string, any>;
type Sock = WebSocket & { ip: string; opened: number; seen: number; joined?: boolean };
type HostMember = Member & { ws: Sock; pic?: string; profile?: object };
type Ticket = Msg & { by: string; byKey?: string; id: number; until: number }; // an upload's (rules.ts jamChange) and who asked

const LOOPBACK = ['127.0.0.1', '::1']; // lockout keys (lockoutKey: ::ffff:127.0.0.1 is 127.0.0.1)
const WAITING_MAX = 16; // sockets per address that haven't joined yet, as the room server's (#574)
const IDLE_MS = 75000; // a socket silent this long (the app pings every 30 s), or not joined after JOIN_WAIT_MS, is dropped

const hash = (s: unknown) => crypto.createHash('sha256').update(String(s)).digest();
// a message that throws (e.g. {"password":{"toString":1}}: String() of it throws) is dropped; uncaught, a stranger
// could take down the app's main process with one message
const guard =
  <A extends unknown[]>(f: (...a: A) => unknown) =>
  (...a: A) => {
    try {
      f(...a);
    } catch (err) {
      console.error('host: message dropped', err);
    }
  };
const requirePassword = (p: unknown) => {
  // the relay listens on every network the host is on, not only Tailscale, so a blank password is an open room
  if (!p) throw new Error('Set a room password to host.');
  return String(p);
};

const BOARD = '!board'; // the soundboard's key in chat.json: never a channel name (the other keys are the channels)
const TOPICS = '!topics'; // channel topics, likewise
const JAMS = '!jam'; // the jam room's songs, likewise
const EMOJI = '!emoji'; // the room emoji (#288), likewise
const EVENTS = '!events'; // scheduled jams (rules.js eventChange), likewise
// access by who (#544) is the room server's: a hosted room listens on every network, so it keeps its password (#549)
const HOSTED_ACCESS = 'A hosted room uses its password: share it to invite someone.';
const EE = '!ee'; // /ee's phrases (rules.js eeChange), likewise
const MAGIC_KEY = '!magic'; // magic words' toggles and custom words (rules.js magicChange; #721), likewise
const BABY = '!babytalk'; // /babytalk on (#683), likewise: its seed (#718; true before)
const READS = '!reads'; // read state (#744): who -> { channel: last read ts }, likewise
const BANS = '!bans'; // banned addresses (rules.js lockoutKey), likewise
const CHANNEL_LIST = '!channels'; // the text channels in order (chat.db only: chat.json's were its keys)

// chat.json, the history before chat.db (#504), in its shape ({ channel: [msgs], '!key': value }), or null when there's
// none. Read once, at the first start with chat.db.
function legacyLoad(dataFile: string, busy: (e: any) => Error) {
  // flush()'s rename at the last quit failed: its .quit is the newest chat (a half-written one is ignored)
  try {
    JSON.parse(fs.readFileSync(`${dataFile}.quit`, 'utf8'));
    fs.renameSync(`${dataFile}.quit`, dataFile);
  } catch (e: any) {
    if (e.code && e.code !== 'ENOENT') throw busy(e);
  }
  try {
    return JSON.parse(fs.readFileSync(dataFile, 'utf8'));
  } catch (e: any) {
    if (e.code && e.code !== 'ENOENT') throw busy(e);
    if (!e.code) {
      // corrupt (a crash mid-write): kept aside under its own name, so an older .bad is never replaced
      const bad = `${dataFile}.bad-${Date.now()}`;
      console.error('chat history unreadable, kept as', bad, e);
      try {
        fs.renameSync(dataFile, bad);
      } catch (err) {
        throw busy(err);
      }
    }
    return null;
  }
}

// The Host button's port: 7777, or for a test copy (main.js passes its PF_PORT_OFFSET only then) 7777 + that offset, so
// parallel e2e runs don't collide. A real app passes nothing: always 7777.
const hostPort = (offset?: string | false) => 7777 + (/^\d{1,5}$/.test(offset || '') && Number(offset) <= 50000 ? Number(offset) : 0);

// host: the address to listen on; default is every network (friends join over Tailscale). Tests pass 127.0.0.1.
function startHost({ port = 7777, host, password: given, dataFile }: { port?: number; host?: string; password: unknown; dataFile: string }) {
  let password = requirePassword(given);
  let history: Record<string, Msg[]> = Object.fromEntries(CHANNELS.map((c) => [c, []])); // its keys are the channels, in order
  // The voice channels are stored under "!voice", a key no text channel can have (files from before have none).
  let voiceChannels: string[] = VOICE_CHANNELS;
  // A file error (a virus scanner holding chat.db or chat.json: EBUSY, EPERM) refuses to host: starting empty would let
  // the next message overwrite the history. Thrown before anything listens or saves; the Host button shows it.
  const busy = (e: any) => new Error(`Couldn't read the chat history (${e.errstr ?? e.code ?? e.message}). Try again.`);
  const store = openStore(dataFile.replace(/(\.json)?$/, '.db'), busy); // SQLite: each change writes its own rows (#504)
  let loaded: Record<string, any> | null;
  try {
    loaded = store.data ?? legacyLoad(dataFile, busy); // the first start: chat.json from before is imported once
  } catch (e) {
    store.close();
    throw e;
  }
  if (loaded) ({ '!voice': voiceChannels = VOICE_CHANNELS, ...history } = loaded);
  const board = Array.isArray(history[BOARD]) ? history[BOARD].map(soundOf).filter(Boolean) : [];
  delete history[BOARD];
  const topics = history[TOPICS] && typeof history[TOPICS] === 'object' && !Array.isArray(history[TOPICS]) ? topicsOf(Object.keys(history), history[TOPICS]) : {};
  delete history[TOPICS];
  const emoji = Array.isArray(history[EMOJI]) ? history[EMOJI].map(emojiOf).filter(Boolean) : [];
  delete history[EMOJI];
  // jam songs (rules.js) under "!jam"; their audio as files in a jam folder beside chat.json, named by blob id
  let jams: Msg[] = Array.isArray(history[JAMS]) ? history[JAMS].filter((s: Msg) => s?.id && Array.isArray(s.tracks)) : [];
  delete history[JAMS];
  const events = eventsNow(history[EVENTS]);
  delete history[EVENTS];
  const ee = eeOf(history[EE]);
  delete history[EE];
  const magic = magicOf(history[MAGIC_KEY]);
  delete history[MAGIC_KEY];
  const baby = babySeedOf(history[BABY]); // its seed for everyone's babies, 0 when off
  delete history[BABY];
  const reads: Record<string, Record<string, number>> = Object.fromEntries(Object.entries(history[READS] && typeof history[READS] === 'object' ? history[READS] : {}).map(([w, r]) => [w, readsOf(r)]));
  delete history[READS];
  const bans = new Set<string>(Array.isArray(history[BANS]) ? (history[BANS] as unknown[]).filter((ip) => typeof ip === 'string') : []); // lockoutKey addresses, kept across restarts
  delete history[BANS];
  // a key this version doesn't know (a newer one's "!…" meta key, or not a message list) is no channel: skip it, never join it
  for (const k of Object.keys(history)) if (k.startsWith('!') || !Array.isArray(history[k])) delete history[k];
  const jamDir = path.join(path.dirname(dataFile), 'jam');
  // history's keys are the text channels and the songs' chats (`jam:<song id>`, rules.js chatChannels: never channels)
  const texts = () => Object.keys(history).filter((c) => !isJamVoice(c));
  // the room's settings, as the shared core reads and writes them (its kv); each change is its meta row. open (#483) is
  // in memory: hosting always starts locked
  const meta: Record<string, any> = { voiceChannels, topics, board, emoji, events, ee, magic, babytalk: baby, open: false };
  const META: Record<string, string> = { voiceChannels: '!voice', topics: TOPICS, board: BOARD, emoji: EMOJI, events: EVENTS, ee: EE, magic: MAGIC_KEY, babytalk: BABY };
  // everything in one transaction (thrown when it fails): the first start with chat.db, and a deleted room's fresh start
  const saveAll = () =>
    store.saveAll({
      ...history,
      [CHANNEL_LIST]: texts(),
      ...Object.fromEntries(Object.entries(META).map(([k, key]) => [key, meta[k]])),
      [JAMS]: jams,
      [READS]: reads,
      [BANS]: [...bans]
    });
  if (!store.data) {
    // the first start with chat.db: everything above saved in one go; chat.json stays beside it, renamed
    try {
      saveAll();
    } catch (e) {
      store.close();
      throw busy(e);
    }
    if (loaded) fs.rename(dataFile, `${dataFile}.imported`, () => {}); // never read again (chat.db says it was imported)
  }
  const flush = () => store.close(); // quitting: every change is already on disk, so this only ends the writes
  const kv = {
    get: (k: string) => (k === 'channels' ? texts() : meta[k]),
    put: (k: string, v: any) => {
      if (k === 'channels') return setChannels(v);
      meta[k] = v;
      if (META[k]) store.put(META[k], v);
    }
  };
  // the text channels are history's keys, in order, then the songs' chats
  const setChannels = (list: string[]) => {
    history = Object.fromEntries([...list.map((c) => [c, history[c] ?? []]), ...Object.entries(history).filter(([c]) => isJamVoice(c))]);
    store.put(CHANNEL_LIST, list);
  };

  // One port for both: the WebSocket relay, and HTTP for jam audio (POST …/jam/<ticket>, GET …/jam/blob/<id>?key=).
  const server = http.createServer((req, res) => jamHttp(req, res));
  server.on('clientError', (e, socket) => socket.destroy()); // a malformed request must not take the host down
  // connections that never send a whole request (or never upgrade) go after JOIN_WAIT_MS, and there are at most 512 in all (#574)
  server.headersTimeout = JOIN_WAIT_MS;
  server.maxConnections = 512;
  // Only the app may connect: its page is a file (Electron sends Origin: file://) and Node clients (tests) send none. A
  // website in the host's browser could otherwise reach ws://127.0.0.1, where loopback is the admin with no limits.
  const wss = new WebSocketServer({ server, maxPayload: MESSAGE_MAX, verifyClient: ({ origin }: { origin?: string }) => origin === undefined || origin === 'file://' });
  wss.on('error', () => {}); // the server's errors are re-emitted here; `ready` reports a failed listen
  server.listen(port, host);
  const members = new Map<number, HostMember>(); // id -> { id, ws, name, voice, admin, ip, jamKey, byKey?, jamLock?, clip?, st? }
  // ids after any in the chat: after a restart, a new member must not own (edit) an older visit's messages
  const stored: Msg[] = Object.values(history).flat();
  let nextId = 1 + Math.max(0, ...stored.map((m) => m.from ?? 0));
  let nextMsg = 1 + Math.max(0, ...stored.map((m) => m.id ?? 0)); // message ids (deletes leave a tombstone: never reused)
  // Seamless reconnect: id -> the SHA-256 of the secret its last welcome gave (rules.js resumeOf). In memory: a host that
  // quit and came back knows none, so its friends' apps start clean (reload) as before. The newest RESUMES kept.
  const resumes = new Map<number, Buffer>();
  // { id, secret } when the secret's hash is the one kept for that id, else null: a new id (room-core.ts resumed carries
  // the member over)
  const resumeOk = (asked: unknown) => {
    const r = resumeOf(asked);
    return r && resumes.has(r.id) && crypto.timingSafeEqual(hash(r.secret), resumes.get(r.id)!) ? (r as { id: number; secret: string }) : null;
  };

  const send = (ws: Sock, msg: object) => ws.readyState === 1 && ws.send(JSON.stringify(msg));
  const broadcast = (msg: object, except: Sock | null = null) => {
    const text = JSON.stringify(msg);
    members.forEach((m) => m.ws !== except && m.ws.readyState === 1 && m.ws.send(text));
  }; // stringified once
  const roster = () =>
    [...members]
      .map(([id, m]) => ({
        id,
        name: m.name,
        ...(m.who && { who: m.who }),
        voice: m.voice,
        admin: m.admin,
        ...(m.lite && { lite: true }),
        ...recOf(m),
        ...(m.voice && m.clip && { clip: true }),
        ...m.st,
        ...(m.voice && m.mic)
      }))
      .sort((a, b) => a.id - b.id); // join order (a resumed id keeps its place), like the room server
  const pushRoster = (gone?: number) => broadcast({ t: 'members', ...(gone && { gone }), members: roster() });

  // The relay listens on every network (LAN friends, the Docker test), so slow down password guessing per address.
  const fails = new Map<string, { n: number; until: number }>(); // ip (lockoutKey, as every ip here) -> { n, until }
  const notice = (ws: Sock, text: string, tag = {}) => send(ws, { t: 'notice', text, ...tag });
  const joinTimes = new Map<string, number[]>(); // ip -> recent times (LIMITS)
  const forget = (id: number) => {
    // a member left: its own counts, and every join count older than the longest window (a minute)
    core.forget(id);
    const old = Date.now() - 60000;
    for (const [k, t] of joinTimes) if (!((t.at(-1) ?? 0) > old)) joinTimes.delete(k);
  };
  const jamTickets = new Map<string, Ticket>(); // ticket -> { ...upload, by, byKey, id, until }: one use, JAM.TICKETS open per member
  const jamLanded = new Map<string, string>(); // a used ticket -> its blob: a retry whose answer was lost gets it again (#1078)
  const landed = (ticket: string, blob: string) => {
    jamLanded.set(ticket, blob);
    if (jamLanded.size > 1000) jamLanded.delete(jamLanded.keys().next().value as string); // the oldest
  };
  const chats = (c: string) =>
    chatChannels(
      texts(),
      c,
      jams.map((s) => s.id)
    ); // where a message to c may go
  // the shared room core (#504): the message types it has, answered alike on the room server
  const core = createRoom<HostMember>({
    members: () => [...members.values()],
    send: (m, msg) => send(m.ws, msg),
    update: (m, patch) => Object.assign(m, patch),
    exempt: (m) => !!m.admin && LOOPBACK.includes(m.ip), // the host's own app, as limit() above
    chats,
    roster: (gone) => pushRoster(gone),
    kv,
    source: (src) => source(src),
    pic: (m, pic) => (m.pic = pic ?? undefined), // on the member: a hosted room keeps no one's picture after they leave
    profile: (m, profile) => (m.profile = profile),
    chat: {
      add: (entry) => ({ entry: saveChat(entry) }),
      get: (c, id) => history[c]?.find((m) => m.id === id),
      put: (entry) => {
        const h = history[entry.channel] ?? [],
          i = h.findIndex((m) => m.id === entry.id);
        if (i < 0) return;
        store.replace(h[i], entry);
        h[i] = entry;
      },
      pinned: (c) => (history[c] ?? []).filter((m) => m.pinned).map(({ image, w, h, byKey, ...m }) => m),
      last: (c) => (history[c] ?? []).filter((m) => !m.deleted).slice(-SEND),
      after: (c, since) => (history[c] ?? []).filter((m) => !m.deleted && m.ts > since).slice(-LITE_SEND),
      newest: (c) => (history[c] ?? []).findLast((m) => !m.deleted)?.ts,
      search: (spec) => ({
        results: Object.values(history)
          .flat()
          .filter((e) => searchMatch(spec, e))
          .sort((a, b) => b.ts - a.ts)
          .slice(0, SEARCH_MAX)
          .map(searchHit)
      }),
      free: (blobs) => freeBlobs(blobs),
      drop: (c) => {
        const gone = history[c] ?? [];
        delete history[c];
        store.drop(c);
        freeRiffs(gone);
      }
    },
    jam: {
      songs: () => jams,
      change: (me, msg, upload) =>
        msg.do === 'riff'
          ? riffChange(jams, msg, me, chats(msg.channel), { riffs: riffs() }) // a riff: a chat message's audio
          : jamChange(jams, msg, me, { locks: jamLocksOf([...members.values()]), ...(upload && { riffs: riffs() }) }),
      ticket: (me, change) => {
        const now = Date.now();
        for (const [k, t] of jamTickets) if (now > t.until) jamTickets.delete(k);
        if ([...jamTickets.values()].filter((t) => t.id === me.id).length >= JAM.TICKETS) return { error: `You have ${JAM.TICKETS} uploads going: wait for one to finish.` };
        const ticket = crypto.randomUUID();
        jamTickets.set(ticket, { ...change.upload, by: me.name, ...(me.byKey && { byKey: me.byKey }), id: me.id, until: now + JAM.TICKET_MS });
        return { ticket };
      },
      save: (change) => jamSave(change)
    },
    guard: {
      ban: (m) => store.put(BANS, [...bans.add(m.ip)]),
      unban: () => {
        bans.clear();
        store.put(BANS, []);
      }
    },
    people: () => ({
      pics: Object.fromEntries([...members.values()].filter((m) => m.pic).map((m) => [m.id, m.pic!])),
      profiles: Object.fromEntries([...members.values()].filter((m) => m.profile).map((m) => [m.id, m.profile!]))
    }),
    drop: (m, resumed) => {
      members.delete(m.id);
      if (!resumed) forget(m.id); // a resumed id goes on: its counts stay
      m.ws.close();
    },
    remove: (m, why) => {
      send(m.ws, { t: 'error', msg: why });
      m.ws.close();
      members.delete(m.id);
      resumes.delete(m.id); // no way back under that id
    },
    promote: (m, on) => {
      m.admin = on; // while they stay connected
    },
    destroy: (me, why) => {
      if (!(me.admin && LOOPBACK.includes(me.ip))) return 'Only the host can delete a hosted room.';
      jamTickets.clear();
      // a fresh room, as a first start: the same password, nothing else kept (ids go on: a message id is never reused)
      history = Object.fromEntries(CHANNELS.map((c) => [c, []]));
      jams = [];
      Object.assign(meta, { voiceChannels: VOICE_CHANNELS, topics: {}, board: [], emoji: [], events: [], ee: [], magic: magicOf(undefined), babytalk: 0, open: false });
      for (const who of Object.keys(reads)) delete reads[who];
      bans.clear();
      saveAll(); // on disk before anyone is told (a failed save throws: nobody hears it was deleted)
      fs.rmSync(jamDir, { recursive: true, force: true }); // gone before the room takes an upload again
      for (const m of members.values()) {
        send(m.ws, { t: 'error', msg: why, code: 'deleted' });
        m.ws.close();
      }
      members.clear();
      resumes.clear();
    },
    reads: {
      get: (who) => reads[who],
      put: (me, got) => {
        reads[me.who!] = { ...reads[me.who!], ...got }; // room-core.ts read: only a member with a who
        store.put(READS, reads);
      }
    },
    get myinstants() {
      return process.env.MYINSTANTS; // tests: a fake
    }
  });

  // ---------- jam room: the same rules as the room server (rules.js); songs in chat.json, audio in jamDir (riffs' too)
  const riffs = () => riffsIn(Object.values(history).flat()); // riffs in chat: counted in the jam caps
  // called after the messages are gone from history: a blob another message (a forward) still lists stays
  const freeBlobs = (blobs: (string | undefined)[]) => blobs.forEach((b) => b && !riffs().some((r) => r.blob === b) && fs.unlink(path.join(jamDir, b), () => {}));
  const freeRiffs = (msgs: Msg[]) => freeBlobs(msgs.map((m) => m.riff?.blob));
  // a change stored (room-core.ts jamDone tells everyone): the song, or it and its chat gone, and freed audio
  function jamSave({ song, removed, freed = [] }: { song: Msg; removed?: string; freed?: string[] }) {
    const next = removed ? jams.filter((s) => s.id !== removed) : jams.some((s) => s.id === song.id) ? jams.map((s) => (s.id === song.id ? song : s)) : [...jams, song];
    if (removed && history[`jam:${removed}`]) {
      const gone = history[`jam:${removed}`];
      delete history[`jam:${removed}`];
      store.drop(`jam:${removed}`);
      freeRiffs(gone);
    } // its chat goes with it
    store.put(JAMS, next);
    jams = next; // only once saved: a failed save (a full disk) leaves the songs as they were
    for (const blob of freed) fs.unlink(path.join(jamDir, blob), () => {});
  }
  function jamHttp(req: IncomingMessage, res: ServerResponse) {
    req.on('error', () => {});
    res.on('error', () => {});
    const head = (status: number, type = 'application/json', etag?: string) =>
      res.writeHead(status, {
        'Access-Control-Allow-Origin': '*',
        'Content-Type': type, // the desktop app's page is a file
        ...(etag && { 'Cache-Control': 'public, max-age=31536000, immutable', ETag: etag })
      }); // blob ids are never reused
    const reply = (status: number, body: string) => {
      if (!res.headersSent) {
        head(status);
        res.end(body);
      }
    };
    const no = (status: number, error: string) => reply(status, JSON.stringify({ error }));
    let url: URL;
    try {
      url = new URL(req.url ?? '', 'http://host');
    } catch {
      return no(400, 'Bad request.');
    }
    const blob = url.pathname.match(/\/jam\/blob\/([\w-]{1,40})$/)?.[1];
    if (blob && req.method === 'GET') {
      const key = url.searchParams.get('key');
      if (!key || ![...members.values()].some((m) => m.jamKey === key)) return no(403, 'Join the room first.');
      // streamed from disk (files up to 50 MB, several friends at once): never whole in main's memory
      const file = fs.createReadStream(path.join(jamDir, blob));
      file.once('open', () => {
        head(200, 'application/octet-stream', `"${blob}"`);
        stream.pipeline(file, res, () => {});
      }); // a cut-off download closes the file
      return file.once('error', () => (res.headersSent ? res.destroy() : no(404, 'That recording is gone.')));
    }
    const ticket = url.pathname.match(/\/jam\/([\w-]{1,40})$/)?.[1];
    if (!ticket || req.method !== 'POST') return no(404, 'Not found.');
    const up = jamTickets.get(ticket);
    if (!up) {
      const blob = jamLanded.get(ticket);
      if (blob === '') return no(409, 'That upload is still on its way.');
      return blob ? reply(200, JSON.stringify({ blob })) : no(403, 'That upload ticket was used, or is unknown.');
    }
    jamTickets.delete(ticket); // one use
    if (Date.now() > up.until) return no(403, 'That upload ticket expired.');
    if (Number(req.headers['content-length']) > up.size) return no(413, 'Bigger than announced.');
    const me = { id: up.id, name: up.by, ...(up.byKey && { byKey: up.byKey }) }; // who asked for it (they may have left since)
    const id = crypto.randomUUID(); // never reused
    jamLanded.set(ticket, ''); // under way: a retry meanwhile waits (409)
    const fail = (status: number, error: string) => {
      jamLanded.delete(ticket); // nothing landed: a retry asks a new ticket
      return no(status, error);
    };
    const file = path.join(jamDir, id);
    const room = jams; // a new list once the room is deleted: an upload still going then never lands in the new room
    let got = 0,
      first = Buffer.alloc(0); // its first 1 MB (as the room server's first row): audioOk
    // streamed to disk as it comes (unlisted until jamAdd), never whole in main's memory; any failure deletes it
    fs.mkdir(jamDir, { recursive: true }, () => {
      req.on('data', (c: Buffer) => {
        if (first.length < JAM.CHUNK) first = Buffer.concat([first, c]).subarray(0, JAM.CHUNK);
        if ((got += c.length) <= up.size) return;
        fail(413, 'Bigger than announced.');
        req.destroy();
      });
      const out = fs.createWriteStream(file);
      stream.pipeline(req, out, (e) => {
        if (e || got !== up.size) {
          const drop = () => fs.unlink(file, () => {});
          if (out.closed) drop();
          else out.once('close', drop); // a pipeline cut at once may end before the file is even open: its late open would outlive the unlink
          return e && req.complete ? fail(500, "Couldn't save the recording on the host.") : fail(400, 'The upload was cut short, or not the size announced.');
        }
        if (!audioOk(up.ext, first, up.size > first.length)) {
          fs.unlink(file, () => {});
          return fail(415, `That file isn't ${up.ext} audio.`);
        }
        if (jams !== room) {
          fs.unlink(file, () => {});
          return fail(410, 'The room was deleted.');
        }
        // after the write: the songs (and riffs) as they are now
        const change = up.riff ? riffAdd(jams, up, id, me, chats(up.channel), { riffs: riffs() }) : jamAdd(jams, up, id, me, { riffs: riffs() });
        if (change.error) {
          fs.unlink(file, () => {});
          return fail(409, change.error);
        }
        if ('entry' in change && change.entry)
          core.post(change.entry); // a riff: its chat message
        else
          return core.jamDone(change, me).then(
            () => {
              landed(ticket, id);
              reply(200, JSON.stringify({ blob: id }));
            },
            (e: unknown) => {
              console.error('host: jam upload not saved', e);
              fs.unlink(file, () => {});
              fail(500, "Couldn't save the recording on the host.");
            }
          );
        landed(ticket, id);
        reply(200, JSON.stringify({ blob: id }));
      });
    });
  }

  // The host is the admin (it connects from this machine), plus anyone it makes admin while they stay connected.
  function admin(me: HostMember, msg: Msg) {
    if (!me.admin) return notice(me.ws, 'Only room admins can do that.');
    if (msg.do === 'access' || msg.do === 'invites' || msg.do === 'revoke' || msg.do === 'revokeall') return notice(me.ws, HOSTED_ACCESS);
    notice(me.ws, msg.do === 'password' ? "Change a hosted room's password in the host's app." : msg.do === 'claim' ? 'The host is the admin here.' : 'Unknown command.');
  }

  // The stored message a forward copies, or null: only from a channel that exists
  const source = (src: any) => (typeof src?.channel === 'string' && chats(src.channel).includes(src.channel) && (history[src.channel] ?? []).find((x: Msg) => x.id === src.id)) || null;
  // A new chat message: its id, the channel trimmed to KEEP (pins stay; a trimmed riff's audio goes), the newest
  // PIC_KEEP pictures' previews kept; saved (the core sends it)
  function saveChat(entry: Msg) {
    entry = { ...entry, id: nextMsg++ };
    const all = [...(history[entry.channel] ?? []), entry]; // a song's chat starts with its first message
    const keep = (m: Msg, i: number) => i >= all.length - KEEP || m.pinned;
    const h = (history[entry.channel] = all.filter(keep));
    const trimmed = all.filter((m, i) => !keep(m, i));
    store.add(entry.channel, entry);
    store.remove(trimmed);
    freeRiffs(trimmed);
    for (let i = h.length - 1, pics = 0; i >= 0; i--)
      if (h[i].image && ++pics > PIC_KEEP) {
        const { image, w, h: hh, ...rest } = h[i];
        store.replace(h[i], rest);
        h[i] = rest;
      }
    return entry;
  }

  // Sockets that went silent (a laptop that slept, a dropped network: no close ever comes) or never joined are dropped
  const sweep = setInterval(() => {
    const now = Date.now();
    (wss.clients as Set<Sock>).forEach((ws) => {
      if (now - ws.seen > IDLE_MS || (!ws.joined && now - ws.opened > JOIN_WAIT_MS)) ws.terminate();
    });
  }, 5000);
  sweep.unref();

  wss.on('connection', (ws: Sock, req: IncomingMessage) => {
    const ip = lockoutKey(req.socket.remoteAddress); // as the room server: a global IPv6 address by its /64
    // a stranger can't hold thousands of sockets (file descriptors in main) open without a password; this one isn't counted yet
    if (!LOOPBACK.includes(ip) && [...(wss.clients as Set<Sock>)].filter((c) => c.ip === ip && !c.joined).length >= WAITING_MAX) return ws.terminate();
    ws.ip = ip;
    let id: number | null = null;
    ws.opened = ws.seen = Date.now();
    ws.on('error', () => ws.terminate()); // e.g. a message over maxPayload; unhandled, it would crash the host
    ws.on(
      'message',
      guard((raw: Buffer, binary: boolean) => {
        ws.seen = Date.now();
        if (!binary && raw.length === 4 && String(raw) === 'ping') return ws.send('pong'); // the app's keepalive (the room server auto-answers it)
        let msg;
        try {
          msg = JSON.parse(String(raw));
        } catch {
          return;
        }
        if (!msg || typeof msg !== 'object') return;

        if (id === null) {
          if (msg.t !== 'join') return;
          const fail = fails.get(ip) ?? { n: 0, until: 0 };
          if (bans.has(ip)) {
            send(ws, { t: 'error', msg: 'You are banned from this room.' });
            return ws.close();
          }
          if (!meta.open && Date.now() < fail.until) {
            send(ws, { t: 'error', msg: 'Too many wrong passwords. Wait a minute, then try again.' });
            return ws.close();
          }
          const lite = liteOf(msg.lite, texts()); // a room the app isn't showing (#542): no resume, no history
          const asked = lite ? undefined : msg.resume;
          const joins = !LOOPBACK.includes(ip) && !resumeOk(asked) && limited(joinTimes, ip, LIMITS.join);
          if (joins) {
            send(ws, { t: 'error', msg: joins });
            return ws.close();
          }
          if (!meta.open && !crypto.timingSafeEqual(hash(str(msg.password)), hash(password))) {
            fails.set(ip, ++fail.n >= LOCKOUT.tries ? { n: 0, until: Date.now() + LOCKOUT.ms } : fail); // LOCKOUT.tries, then LOCKOUT.ms out
            send(ws, { t: 'error', msg: 'Wrong password' });
            return ws.close();
          }
          fails.delete(ip);
          const owner = ownerKeyOf(msg.ownerKey); // the app's, once per install: who made which jam songs, tracks and takes
          const hex = (k: string) => crypto.createHash('sha256').update(k).digest('hex');
          const byKey = owner ? hex(owner) : undefined;
          const byKeys = (ownerKeysOf(msg.ownerKeysOld) as string[]).map(hex); // this install's keys from before an account's replaced it (account.js)
          const who = owner ? 'g:' + hex(`who:${req.headers.host}:${owner}`).slice(0, 16) : undefined; // who this is (#551): the room is the host's address
          // names are unique in a room (rules.js joinName): someone else's is refused; this install's lingering socket gives way
          const name = nameFrom(msg.name) || 'anon';
          const again = resumeOk(asked);
          const clash = !again && core.clash(name, [byKey, ...byKeys], ip, !!lite);
          if (clash) {
            send(ws, { t: 'error', msg: clash });
            return ws.close();
          }
          ws.joined = true;
          const back = again && core.resumed(again.id);
          id = back?.id ?? nextId++; // the same id back for its secret, else a new one
          nextId = Math.max(nextId, id + 1);
          const resume = lite ? undefined : crypto.randomUUID(); // a new secret each welcome
          if (resume) {
            resumes.delete(id); // re-inserted last: the Map's order is the age the cap goes by
            resumes.set(id, hash(resume));
            if (resumes.size > RESUMES) resumes.delete(resumes.keys().next().value!);
          }
          const jamKey = lite ? undefined : crypto.randomUUID(); // lets this member download jam audio while connected
          const m: HostMember = {
            id,
            ws,
            name,
            voice: back?.voice ?? false,
            click: back?.click,
            play: back?.play,
            clip: back?.clip,
            mic: back?.mic,
            jamLock: back?.jamLock,
            admin: LOOPBACK.includes(ip),
            ip,
            jamKey,
            ...(lite && { lite: true }),
            ...(byKey && { byKey }),
            ...(byKeys.length && { byKeys }),
            ...(who && { who })
          };
          members.set(id, m);
          // the welcome, the roster, its read state and the scheduled jams (room-core.ts welcome)
          return core.welcome(m, { resume, resumed: !!back, lite });
        }

        const me = members.get(id);
        if (me?.ws !== ws) return; // removed by an admin (its socket is closing), or its id resumed on a newer socket
        const done = core.message(me, msg); // the shared room core's types (#504)
        if (done !== false) return void Promise.resolve(done).catch((e) => console.error('host: message dropped', e));
        if (msg.t === 'admin') {
          admin(me, msg);
        } else if (msg.t === 'grant') {
          notice(ws, HOSTED_ACCESS);
        } else if (msg.t === 'gifs') {
          // the search key lives on the room server only; pasted GIF links still show here
          send(ws, { t: 'gifs', q: str(msg.q), error: 'GIF search works in rooms on the room server. Pasted GIF links still show.' });
        } else if (msg.t === 'preview') {
          // link previews: the room server fetches them; none here (the link still shows)
          send(ws, { t: 'preview', url: typeof msg.url === 'string' ? msg.url.slice(0, 500) : '', error: 'Link previews work in rooms on the room server.' });
        }
      })
    );
    ws.on('close', () => {
      if (id !== null && members.get(id)?.ws === ws && members.delete(id)) {
        forget(id);
        pushRoster();
      } // not a newer socket's that resumed the id
    });
  });

  return {
    setPassword: (p: unknown) => {
      password = requirePassword(p);
    }, // affects new joins; people already in stay
    ready: new Promise<void>((res, rej) => {
      server.once('listening', () => res());
      server.once('error', rej);
    }),
    flush, // the app quitting: no more writes after this
    close: () => {
      flush();
      clearInterval(sweep);
      return new Promise<void>((res) => {
        members.forEach((m) => m.ws.terminate());
        wss.close();
        server.close(() => res());
        server.closeAllConnections();
      });
    }
  };
}

export { startHost, hostPort };
