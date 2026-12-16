// Host relay: runs inside the hosting user's app. Passes WebRTC signaling between
// peers and keeps the text chat. Voice/video never touch it (they go peer to peer).
const fs = require('fs');
const path = require('path');
const http = require('http');
const stream = require('stream');
const crypto = require('crypto');
const { WebSocketServer } = require('ws');
const {
  JAM,
  ownerKeyOf,
  ownerKeysOf,
  jamList,
  jamShown,
  jamSongFor,
  jamChange,
  jamAdd,
  jamLocksOf,
  recOf,
  audioOk,
  riffsIn,
  riffChange,
  riffAdd,
  togetherOf,
  clipNotice,
  clickBack,
  resumeOf,
  statusOf,
  micOf,
  sameMic,
  ringOf,
  joinName
} = require('../shared/rules.ts');
const { LITE_SEND, liteOf } = require('../shared/rules.ts'); // lite joins (#542)
const { readsOf, newerReads } = require('../shared/rules.ts'); // read state (#744)
const {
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
  eeChange,
  magicOf,
  magicChange,
  magicFx,
  eeOf,
  emojiOf,
  searchSounds,
  soundOf,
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
  lockoutKey
} = require('../shared/rules.ts');
const { str, plain, isTyping, SEARCH_MAX, searchSpec, searchMatch, searchHit } = require('../shared/rules.ts');
const LOOPBACK = ['127.0.0.1', '::1']; // lockout keys (lockoutKey: ::ffff:127.0.0.1 is 127.0.0.1)
const WAITING_MAX = 16; // sockets per address that haven't joined yet, as the room server's (#574)
const IDLE_MS = 75000; // a socket silent this long (the app pings every 30 s), or not joined after JOIN_WAIT_MS, is dropped

const hash = (s) => crypto.createHash('sha256').update(String(s)).digest();
const { eventsNow, eventChange, eventsFor } = require('../shared/rules.ts'); // scheduled jams (apart from the busy require lines above)
// a message that throws (e.g. {"password":{"toString":1}}: String() of it throws) is dropped; uncaught, a stranger
// could take down the app's main process with one message
const guard =
  (f) =>
  (...a) => {
    try {
      f(...a);
    } catch (err) {
      console.error('host: message dropped', err);
    }
  };
const requirePassword = (p) => {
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

// The Host button's port: 7777, or for a test copy (main.js passes its PF_PORT_OFFSET only then) 7777 + that offset, so
// parallel e2e runs don't collide. A real app passes nothing: always 7777.
const hostPort = (offset) => 7777 + (/^\d{1,5}$/.test(offset ?? '') && Number(offset) <= 50000 ? Number(offset) : 0);

// host: the address to listen on; default is every network (friends join over Tailscale). Tests pass 127.0.0.1.
function startHost({ port = 7777, host, password, dataFile }) {
  password = requirePassword(password);
  let history = Object.fromEntries(CHANNELS.map((c) => [c, []])); // its keys are the channels, in order
  // The voice channels go in the same file under "!voice", a key no text channel can have (files from before have none).
  let voiceChannels = VOICE_CHANNELS;
  // A file error (a virus scanner holding chat.json: EBUSY, EPERM) refuses to host: starting empty would let the next
  // message overwrite the whole history. Thrown before anything listens or saves; the Host button shows it.
  const busy = (e) => new Error(`Couldn't read the chat history (${e.code}). Try again.`);
  // flush()'s rename at the last quit failed: its .quit is the newest chat (a half-written one is ignored)
  try {
    JSON.parse(fs.readFileSync(`${dataFile}.quit`, 'utf8'));
    fs.renameSync(`${dataFile}.quit`, dataFile);
  } catch (e) {
    if (e.code && e.code !== 'ENOENT') throw busy(e);
  }
  try {
    ({ '!voice': voiceChannels = VOICE_CHANNELS, ...history } = JSON.parse(fs.readFileSync(dataFile, 'utf8')));
  } catch (e) {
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
  }
  let board = Array.isArray(history[BOARD]) ? history[BOARD].map(soundOf).filter(Boolean) : [];
  delete history[BOARD];
  let topics = history[TOPICS] && typeof history[TOPICS] === 'object' && !Array.isArray(history[TOPICS]) ? topicsOf(Object.keys(history), history[TOPICS]) : {};
  delete history[TOPICS];
  let emoji = Array.isArray(history[EMOJI]) ? history[EMOJI].map(emojiOf).filter(Boolean) : [];
  delete history[EMOJI];
  // jam songs (rules.js) under "!jam"; their audio as files in a jam folder beside chat.json, named by blob id
  let jams = Array.isArray(history[JAMS]) ? history[JAMS].filter((s) => s?.id && Array.isArray(s.tracks)) : [];
  delete history[JAMS];
  let events = eventsNow(history[EVENTS]);
  delete history[EVENTS];
  let ee = eeOf(history[EE]);
  delete history[EE];
  let magic = magicOf(history[MAGIC_KEY]);
  delete history[MAGIC_KEY];
  let baby = babySeedOf(history[BABY]); // its seed for everyone's babies, 0 when off
  delete history[BABY];
  const reads = Object.fromEntries(Object.entries(history[READS] && typeof history[READS] === 'object' ? history[READS] : {}).map(([w, r]) => [w, readsOf(r)]));
  delete history[READS];
  // a key this version doesn't know (a newer one's "!…" meta key, or not a message list) is no channel: skip it, never join it
  for (const k of Object.keys(history)) if (k.startsWith('!') || !Array.isArray(history[k])) delete history[k];
  const jamDir = path.join(path.dirname(dataFile), 'jam');
  // Saves never block Electron main (it forwards call audio): one async write at a time, and whatever changed meanwhile is
  // written once more after it. A temp file and a rename, so a crash never leaves a half-written file; flush() at quit.
  // shortcut: still the whole file (several MB) per write, fine for a few friends; move to sqlite if it gets busy
  const snapshot = () =>
    JSON.stringify({
      ...history,
      '!voice': voiceChannels,
      ...(board.length && { [BOARD]: board }),
      ...(Object.keys(topics).length && { [TOPICS]: topics }),
      ...(emoji.length && { [EMOJI]: emoji }),
      ...(jams.length && { [JAMS]: jams }),
      ...(events.length && { [EVENTS]: events }),
      ...(ee.length && { [EE]: ee }),
      ...((magic.off.length || magic.custom.length) && { [MAGIC_KEY]: magic }),
      ...(baby && { [BABY]: baby }),
      ...(Object.keys(reads).length && { [READS]: reads })
    });
  let saving = null,
    dirty = false,
    closed = false,
    failed = false; // failed: the last write didn't land
  const save = () => {
    if (closed) return;
    dirty = true;
    saving ??= (async () => {
      while (dirty && !closed) {
        dirty = false;
        try {
          await fs.promises.writeFile(`${dataFile}.tmp`, snapshot());
          // Windows: a virus scanner or indexer may hold chat.json a moment; a few tries with backoff (~1.5 s)
          for (let i = 0; ; i++) {
            // synchronous from here, so flush() can't run between this check and the rename
            // closed: flush() wrote the newer state: never put this older one back
            if (closed) {
              fs.unlinkSync(`${dataFile}.tmp`);
              break;
            }
            try {
              fs.renameSync(`${dataFile}.tmp`, dataFile);
              failed = false;
              break;
            } catch (e) {
              if (i >= 4 || !['EPERM', 'EBUSY', 'EACCES'].includes(e.code)) throw e;
            }
            await new Promise((r) => setTimeout(r, 50 * 2 ** i));
          }
        } catch (e) {
          failed = true; // flush() at quit writes it again
          console.error('chat save failed', e);
        }
      }
      saving = null;
    })();
  };
  // Quitting (or close): what isn't on disk yet, written now. Its own temp file: an async write may still hold the other.
  const flush = () => {
    if (closed) return;
    closed = true;
    if (!dirty && !saving && !failed) return;
    try {
      fs.writeFileSync(`${dataFile}.quit`, snapshot());
      fs.renameSync(`${dataFile}.quit`, dataFile);
    } catch (e) {
      console.error('chat save failed', e);
    }
  };

  // One port for both: the WebSocket relay, and HTTP for jam audio (POST …/jam/<ticket>, GET …/jam/blob/<id>?key=).
  const server = http.createServer((req, res) => jamHttp(req, res));
  server.on('clientError', (e, socket) => socket.destroy()); // a malformed request must not take the host down
  // connections that never send a whole request (or never upgrade) go after JOIN_WAIT_MS, and there are at most 512 in all (#574)
  server.headersTimeout = JOIN_WAIT_MS;
  server.maxConnections = 512;
  // Only the app may connect: its page is a file (Electron sends Origin: file://) and Node clients (tests) send none. A
  // website in the host's browser could otherwise reach ws://127.0.0.1, where loopback is the admin with no limits.
  const wss = new WebSocketServer({ server, maxPayload: MESSAGE_MAX, verifyClient: ({ origin }) => origin === undefined || origin === 'file://' });
  wss.on('error', () => {}); // the server's errors are re-emitted here; `ready` reports a failed listen
  server.listen(port, host);
  const members = new Map(); // id -> { id, ws, name, voice, admin, ip, jamKey, byKey?, jamLock?, clip?, st? }
  // ids after any in the chat: after a restart, a new member must not own (edit) an older visit's messages
  const stored = Object.values(history).flat();
  let nextId = 1 + Math.max(0, ...stored.map((m) => m.from ?? 0));
  let nextMsg = 1 + Math.max(0, ...stored.map((m) => m.id ?? 0)); // message ids (deletes leave a tombstone: never reused)
  // Seamless reconnect: id -> the SHA-256 of the secret its last welcome gave (rules.js resumeOf). In memory: a host that
  // quit and came back knows none, so its friends' apps start clean (reload) as before. The newest RESUMES kept.
  const resumes = new Map();
  // { id, voice, click }, or null: a new id. A blip the host hasn't noticed yet: that socket leaves quietly (one id, one
  // member), handing over its voice channel, click, clip flag and record lock, so friends never see it out of voice (their apps would hang up)
  const resumeOk = (r) => ((r = resumeOf(r)) && resumes.has(r.id) && crypto.timingSafeEqual(hash(r.secret), resumes.get(r.id)) ? r : null);
  const resumed = (r) => {
    if (!(r = resumeOk(r))) return null;
    const old = members.get(r.id);
    if (old) {
      members.delete(r.id);
      old.ws.close();
    }
    return { id: r.id, voice: old?.voice ?? false, click: old?.click, play: old?.play, clip: old?.voice && old.clip, mic: old?.voice && old.mic, jamLock: old?.jamLock };
  };

  const send = (ws, msg) => ws.readyState === 1 && ws.send(JSON.stringify(msg));
  const broadcast = (msg, except = null) => {
    const text = JSON.stringify(msg);
    members.forEach((m) => m.ws !== except && m.ws.readyState === 1 && m.ws.send(text));
  }; // stringified once
  const pics = () => Object.fromEntries([...members].filter(([, m]) => m.pic).map(([id, m]) => [id, m.pic]));
  const profiles = () => Object.fromEntries([...members].filter(([, m]) => m.profile).map(([id, m]) => [id, m.profile]));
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
  const pushRoster = (gone) => broadcast({ t: 'members', ...(gone && { gone }), members: roster() });

  // The relay listens on every network (LAN friends, the Docker test), so slow down password guessing per address.
  let open = false; // an admin let anyone join without the password (#483): until the host closes, as bans; hosting always starts locked
  const fails = new Map(); // ip (lockoutKey, as every ip here) -> { n, until }
  const bans = new Set(); // shortcut: bans last until the host closes the app; store them with the chat if that bites
  const notice = (ws, text, tag = {}) => send(ws, { t: 'notice', text, ...tag });
  const dmTimes = new Map(),
    renameTimes = new Map(),
    togetherTimes = new Map(),
    joinTimes = new Map(),
    ringTimes = new Map(); // ip -> recent times (LIMITS)
  const ringPairs = new Map(); // "caller address>callee id" -> recent rings (LIMITS.ring)
  const timeTimes = new Map(),
    signalTimes = new Map(); // member id -> recent clock round trips, relayed signals (LIMITS)
  const stateTimes = new Map(),
    searchTimes = new Map(),
    openTimes = new Map(); // ip -> voice, clip and status (LIMITS.state); searches; member id -> song opens (LIMITS.open)
  const soundTimes = new Map(),
    picTimes = new Map(),
    profileTimes = new Map(),
    typingTimes = new Map(); // ip -> board sounds, pictures, profiles; member id -> typing
  const jamUploads = new Map(); // ip -> recent upload tickets (LIMITS.jamUpload)
  // Chat, message changes and jam edits (each a save), as on the room server, per address. Not the host's own app (this
  // machine, admin): the desktop e2e's copies host on loopback too.
  const chatTimes = new Map(),
    changeTimes = new Map(),
    jamEdits = new Map(),
    emojiTimes = new Map(),
    eventTimes = new Map(),
    boardTimes = new Map(),
    eeTimes = new Map(),
    magicTimes = new Map(),
    babyTimes = new Map();
  const babyKeep = () => baby && { names: [...members.values()].map((m) => m.name), ee }; // babyTalk's, while /babytalk is on
  const limit = (me, times, l, key = me.ip) => (me.admin && LOOPBACK.includes(me.ip) ? null : limited(times, key, l));
  const timeMaps = [
    dmTimes,
    ringTimes,
    ringPairs,
    renameTimes,
    togetherTimes,
    joinTimes,
    timeTimes,
    signalTimes,
    stateTimes,
    searchTimes,
    openTimes,
    jamUploads,
    chatTimes,
    changeTimes,
    jamEdits,
    emojiTimes,
    soundTimes,
    picTimes,
    profileTimes,
    typingTimes,
    eventTimes,
    boardTimes,
    eeTimes,
    magicTimes,
    babyTimes
  ];
  const forget = (id) => {
    // a member left: its own counts, and every count older than the longest window (a minute)
    timeTimes.delete(id);
    signalTimes.delete(id);
    openTimes.delete(id);
    typingTimes.delete(id);
    const old = Date.now() - 60000;
    for (const m of timeMaps) for (const [k, t] of m) if (!(t.at(-1) > old)) m.delete(k);
  };
  const jamTickets = new Map(); // ticket -> { ...upload, by, byKey, id, until }: one use, JAM.TICKETS open per member
  // history's keys are the text channels and the songs' chats (`jam:<song id>`, rules.js chatChannels: never channels)
  const texts = () => Object.keys(history).filter((c) => !isJamVoice(c));
  const chats = (c) =>
    chatChannels(
      texts(),
      c,
      jams.map((s) => s.id)
    ); // where a message to c may go

  // ---------- jam room: the same rules as the room server (rules.js); songs in chat.json, audio in jamDir (riffs' too)
  const riffs = () => riffsIn(Object.values(history).flat()); // riffs in chat: counted in the jam caps
  // called after the messages are gone from history: a blob another message (a forward) still lists stays
  const freeBlobs = (blobs) => blobs.forEach((b) => b && !riffs().some((r) => r.blob === b) && fs.unlink(path.join(jamDir, b), () => {}));
  const freeRiffs = (msgs) => freeBlobs(msgs.map((m) => m.riff?.blob));
  function jamDone({ song, removed, freed = [] }, me, created) {
    jams = removed ? jams.filter((s) => s.id !== removed) : jams.some((s) => s.id === song.id) ? jams.map((s) => (s.id === song.id ? song : s)) : [...jams, song];
    if (removed && history[`jam:${removed}`]) {
      const gone = history[`jam:${removed}`];
      delete history[`jam:${removed}`];
      freeRiffs(gone);
    } // its chat goes with it
    save();
    for (const blob of freed) fs.unlink(path.join(jamDir, blob), () => {});
    const out = { t: 'jamSong', song: { id: removed, deleted: true }, from: me.id, ...(created && { created }) },
      shown = song && jamShown(song);
    members.forEach((m) => send(m.ws, song ? { ...out, song: jamSongFor(song, m, shown) } : out)); // each their own mine
    broadcast({ t: 'jams', jams: jamList(jams) });
    // its jam voice goes with it: those in it are out of voice (their apps leave when the song leaves their list)
    const gone = removed ? [...members.values()].filter((m) => m.voice === `jam:${removed}`) : [];
    gone.forEach((m) => Object.assign(m, { voice: false, click: undefined, play: undefined, clip: false, mic: undefined }));
    if (gone.length) pushRoster();
  }
  function jam(ws, me, msg) {
    if (msg.do === 'open') {
      const song = jams.find((s) => s.id === msg.song),
        c = song && `jam:${song.id}`;
      // its chat's history first, as a welcome sends a channel's (the app takes none before the song as an older server);
      // only that is rationed (LIMITS.open, per member): the song itself always comes
      if (song && limit(me, openTimes, LIMITS.open, me.id))
        send(ws, { t: 'jamChat', channel: c, rationed: true }); // the app keeps what it has
      else if (song) {
        const seen = historyFor({ [c]: (history[c] ?? []).filter((m) => !m.deleted).slice(-SEND) }, me);
        send(ws, { t: 'jamChat', channel: c, msgs: seen.history[c], mine: seen.mine });
      }
      return send(ws, { t: 'jamSong', song: song ? jamSongFor(song, me) : { id: str(msg.song).slice(0, 40), deleted: true } });
    }
    const upload = msg.do === 'upload' || msg.do === 'riff'; // a riff: a chat message's audio (rules.js riffChange)
    const req = Number.isInteger(msg.req) ? msg.req : undefined;
    const change =
      upload && limited(jamUploads, me.ip, LIMITS.jamUpload)
        ? { error: LIMITS.jamUpload.error }
        : !upload && limit(me, jamEdits, LIMITS.jamEdit)
          ? { error: LIMITS.jamEdit.error }
          : msg.do === 'riff'
            ? riffChange(jams, msg, me, chats(msg.channel), { riffs: riffs() })
            : jamChange(jams, msg, me, { locks: jamLocksOf([...members.values()]), ...(upload && { riffs: riffs() }) });
    if (change.error) return send(ws, upload ? { t: 'jamTicket', req, error: change.error } : { t: 'notice', text: change.error });
    if (change.lock || change.unlock) {
      me.jamLock = change.lock;
      return pushRoster();
    } // the record lock: rec in the roster
    if (!upload) return jamDone(change, me, msg.do === 'new' || msg.do === 'dupsong'); // created: the maker's app opens it
    const now = Date.now();
    for (const [k, t] of jamTickets) if (now > t.until) jamTickets.delete(k);
    if ([...jamTickets.values()].filter((t) => t.id === me.id).length >= JAM.TICKETS) return send(ws, { t: 'jamTicket', req, error: `You have ${JAM.TICKETS} uploads going: wait for one to finish.` });
    const ticket = crypto.randomUUID();
    jamTickets.set(ticket, { ...change.upload, by: me.name, ...(me.byKey && { byKey: me.byKey }), id: me.id, until: now + JAM.TICKET_MS });
    send(ws, { t: 'jamTicket', req, ticket });
  }
  function jamHttp(req, res) {
    req.on('error', () => {});
    res.on('error', () => {});
    const head = (status, type = 'application/json', etag) =>
      res.writeHead(status, {
        'Access-Control-Allow-Origin': '*',
        'Content-Type': type, // the desktop app's page is a file
        ...(etag && { 'Cache-Control': 'public, max-age=31536000, immutable', ETag: etag })
      }); // blob ids are never reused
    const reply = (status, body) => {
      if (!res.headersSent) {
        head(status);
        res.end(body);
      }
    };
    const no = (status, error) => reply(status, JSON.stringify({ error }));
    let url;
    try {
      url = new URL(req.url, 'http://host');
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
    if (!up) return no(403, 'That upload ticket was used, or is unknown.');
    jamTickets.delete(ticket); // one use
    if (Date.now() > up.until) return no(403, 'That upload ticket expired.');
    if (Number(req.headers['content-length']) > up.size) return no(413, 'Bigger than announced.');
    const me = { id: up.id, name: up.by, ...(up.byKey && { byKey: up.byKey }) }; // who asked for it (they may have left since)
    const id = crypto.randomUUID(); // never reused
    const file = path.join(jamDir, id);
    let got = 0,
      first = Buffer.alloc(0); // its first 1 MB (as the room server's first row): audioOk
    // streamed to disk as it comes (unlisted until jamAdd), never whole in main's memory; any failure deletes it
    fs.mkdir(jamDir, { recursive: true }, () => {
      req.on('data', (c) => {
        if (first.length < JAM.CHUNK) first = Buffer.concat([first, c]).subarray(0, JAM.CHUNK);
        if ((got += c.length) <= up.size) return;
        no(413, 'Bigger than announced.');
        req.destroy();
      });
      const out = fs.createWriteStream(file);
      stream.pipeline(req, out, (e) => {
        if (e || got !== up.size) {
          const drop = () => fs.unlink(file, () => {});
          if (out.closed) drop();
          else out.once('close', drop); // a pipeline cut at once may end before the file is even open: its late open would outlive the unlink
          return no(...(e && req.complete ? [500, "Couldn't save the recording on the host."] : [400, 'The upload was cut short, or not the size announced.']));
        }
        if (!audioOk(up.ext, first, up.size > first.length)) {
          fs.unlink(file, () => {});
          return no(415, `That file isn't ${up.ext} audio.`);
        }
        // after the write: the songs (and riffs) as they are now
        const change = up.riff ? riffAdd(jams, up, id, me, chats(up.channel), { riffs: riffs() }) : jamAdd(jams, up, id, me, { riffs: riffs() });
        if (change.error) {
          fs.unlink(file, () => {});
          return no(409, change.error);
        }
        if (change.entry)
          postChat(change.entry); // a riff: its chat message
        else jamDone(change, me);
        reply(200, JSON.stringify({ blob: id }));
      });
    });
  }

  // The host is the admin (it connects from this machine), plus anyone it makes admin while they stay connected.
  function admin(me, msg) {
    const target = members.get(msg.id);
    const error = adminError(me, msg, target) ?? (msg.do === 'ban' && target.ip === me.ip ? 'They share your internet connection: kick them instead.' : null);
    if (error) return notice(me.ws, error);
    if (msg.do === 'kick' || msg.do === 'ban') {
      if (msg.do === 'ban') bans.add(target.ip);
      send(target.ws, { t: 'error', msg: `${me.name} removed you from the room.` });
      target.ws.close();
      members.delete(msg.id);
      resumes.delete(msg.id); // no way back under that id
      broadcast({ t: 'members', gone: msg.id, members: roster() }); // gone: removed, so apps hang up at once (never kept as reconnecting)
      return broadcast({ t: 'notice', text: `${me.name} ${msg.do === 'ban' ? 'banned' : 'removed'} ${target.name}.` });
    }
    if (msg.do === 'unban') {
      bans.clear();
      return notice(me.ws, 'Everyone banned can join again.');
    }
    if (msg.do === 'admin' || msg.do === 'unadmin') {
      target.admin = msg.do === 'admin';
      pushRoster();
      return broadcast({ t: 'notice', text: `${target.name} ${target.admin ? 'is now an admin' : 'is no longer an admin'}.` });
    }
    if (msg.do === 'newchannel' || msg.do === 'deletechannel') {
      const change = channelChange(texts(), msg);
      if (change.error) return notice(me.ws, change.error);
      if (msg.do === 'newchannel') history[change.name] = [];
      else {
        const gone = history[change.name];
        delete history[change.name];
        delete topics[change.name];
        freeRiffs(gone);
      }
      save();
      broadcast({ t: 'channels', channels: change.channels, topics });
      return broadcast({ t: 'notice', text: `${me.name} ${msg.do === 'newchannel' ? 'added' : 'deleted'} #${change.name}.` });
    }
    if (msg.do === 'topic') {
      const change = topicChange(texts(), topics, msg);
      if (change.error) return notice(me.ws, change.error);
      topics = change.topics;
      save();
      broadcast({ t: 'channels', channels: texts(), topics });
      return broadcast({ t: 'notice', text: `${me.name} ${change.text ? 'set' : 'cleared'} the topic of #${change.name}.` });
    }
    if (msg.do === 'newvoice' || msg.do === 'deletevoice') {
      const change = channelChange(voiceChannels, msg);
      if (change.error) return notice(me.ws, change.error);
      voiceChannels = change.channels;
      save();
      members.forEach((m) => {
        if (m.voice === change.name) m.voice = false;
      }); // their apps leave on voiceChannels
      broadcast({ t: 'voiceChannels', voiceChannels });
      if (msg.do === 'deletevoice') pushRoster();
      return broadcast({ t: 'notice', text: `${me.name} ${msg.do === 'newvoice' ? 'added' : 'deleted'} 🔊 ${change.name}.` });
    }
    if (msg.do === 'access' || msg.do === 'invites' || msg.do === 'revoke' || msg.do === 'revokeall') return notice(me.ws, HOSTED_ACCESS);
    if (msg.do === 'ee') {
      // the surprise's extra phrases (rules.js eeChange); every app gets the list to match with
      const error = limit(me, eeTimes, LIMITS.ee);
      const change = error ? { error } : eeChange(ee, msg);
      if (change.error) return notice(me.ws, change.error);
      ee = change.ee;
      save();
      broadcast({ t: 'ee', ee });
      return notice(me.ws, change.text);
    }
    if (msg.do === 'magic') {
      // magic words (rules.js magicChange): the list to admins only; everyone else gets only the markers on new messages
      if (msg.op === 'get') return send(me.ws, { t: 'magic', magic });
      const error = limit(me, magicTimes, LIMITS.magic);
      const change = error ? { error } : magicChange(magic, msg);
      if (change.error) return notice(me.ws, change.error);
      magic = change.magic;
      save();
      return members.forEach((m) => m.admin && send(m.ws, { t: 'magic', magic }));
    }
    if (msg.do === 'open') {
      open = msg.open === true;
      broadcast({ t: 'open', open });
      return broadcast({ t: 'notice', text: openNotice(me, open) });
    }
    if (msg.do === 'babytalk') {
      const slow = limit(me, babyTimes, LIMITS.babytalk);
      if (slow) return notice(me.ws, slow);
      baby = msg.on === true ? babySeed() : 0; // a new one each time it's turned on: the babies reshuffle (#718)
      save();
      broadcast({ t: 'babytalk', on: !!baby, ...(baby && { seed: baby }) });
      return broadcast({ t: 'notice', text: babyNotice(me, !!baby) });
    }
    notice(me.ws, msg.do === 'password' ? "Change a hosted room's password in the host's app." : msg.do === 'claim' ? 'The host is the admin here.' : 'Unknown command.');
  }

  // The stored message a forward copies, or null: only from a channel that exists
  const source = (src) => (typeof src?.channel === 'string' && chats(src.channel).includes(src.channel) && (history[src.channel] ?? []).find((x) => x.id === src.id)) || null;
  // A new chat message: its id, the channel trimmed to KEEP (pins stay; a trimmed riff's audio goes), the newest
  // PIC_KEEP pictures' previews kept; saved and sent to everyone
  function postChat(entry, from = null, tag = {}, fx = []) {
    entry = { ...entry, id: nextMsg++ };
    const all = [...(history[entry.channel] ?? []), entry]; // a song's chat starts with its first message
    const keep = (m, i) => i >= all.length - KEEP || m.pinned;
    const h = (history[entry.channel] = all.filter(keep));
    freeRiffs(all.filter((m, i) => !keep(m, i)));
    for (let i = h.length - 1, pics = 0; i >= 0; i--)
      if (h[i].image && ++pics > PIC_KEEP) {
        const { image, w, h: hh, ...rest } = h[i];
        h[i] = rest;
      }
    save();
    const out = { t: 'chat', msg: shown(entry), ...(fx.length && { fx }) }; // fx: its magic words' markers (rules.js magicFx)
    broadcast(out, tag.nonce && from); // the nonce: to its sender only
    if (tag.nonce) send(from, { ...out, ...tag });
  }

  // Sockets that went silent (a laptop that slept, a dropped network: no close ever comes) or never joined are dropped
  const sweep = setInterval(() => {
    const now = Date.now();
    wss.clients.forEach((ws) => {
      if (now - ws.seen > IDLE_MS || (!ws.joined && now - ws.opened > JOIN_WAIT_MS)) ws.terminate();
    });
  }, 5000);
  sweep.unref();

  wss.on('connection', (ws, req) => {
    const ip = lockoutKey(req.socket.remoteAddress); // as the room server: a global IPv6 address by its /64
    // a stranger can't hold thousands of sockets (file descriptors in main) open without a password; this one isn't counted yet
    if (!LOOPBACK.includes(ip) && [...wss.clients].filter((c) => c.ip === ip && !c.joined).length >= WAITING_MAX) return ws.terminate();
    ws.ip = ip;
    let id = null;
    ws.opened = ws.seen = Date.now();
    ws.on('error', () => ws.terminate()); // e.g. a message over maxPayload; unhandled, it would crash the host
    ws.on(
      'message',
      guard((raw, binary) => {
        ws.seen = Date.now();
        if (!binary && raw.length === 4 && String(raw) === 'ping') return ws.send('pong'); // the app's keepalive (the room server auto-answers it)
        let msg;
        try {
          msg = JSON.parse(raw);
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
          if (!open && Date.now() < fail.until) {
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
          if (!open && !crypto.timingSafeEqual(hash(str(msg.password)), hash(password))) {
            fails.set(ip, ++fail.n >= LOCKOUT.tries ? { n: 0, until: Date.now() + LOCKOUT.ms } : fail); // LOCKOUT.tries, then LOCKOUT.ms out
            send(ws, { t: 'error', msg: 'Wrong password' });
            return ws.close();
          }
          fails.delete(ip);
          const owner = ownerKeyOf(msg.ownerKey); // the app's, once per install: who made which jam songs, tracks and takes
          const hex = (k) => crypto.createHash('sha256').update(k).digest('hex');
          const byKey = owner && hex(owner);
          const byKeys = ownerKeysOf(msg.ownerKeysOld).map(hex); // this install's keys from before an account's replaced it (account.js)
          const who = owner && 'g:' + hex(`who:${req.headers.host}:${owner}`).slice(0, 16); // who this is (#551): the room is the host's address
          // names are unique in a room (rules.js joinName): someone else's is refused; this install's lingering socket gives way
          const name = nameFrom(msg.name) || 'anon';
          const clash =
            !resumeOk(asked) &&
            joinName(
              name,
              [...members.values()].filter((m) => !lite || m.lite),
              [byKey, ...byKeys],
              ip
            ); // a lite join never replaces a full one (another device's call)
          if (clash?.error) {
            send(ws, { t: 'error', msg: clash.error });
            return ws.close();
          }
          if (clash?.ghost) {
            members.delete(clash.ghost.id);
            forget(clash.ghost.id);
            clash.ghost.ws.close();
          }
          ws.joined = true;
          const back = resumed(asked);
          id = back?.id ?? nextId++; // the same id back for its secret, else a new one
          nextId = Math.max(nextId, id + 1);
          const resume = lite ? undefined : crypto.randomUUID(); // a new secret each welcome
          if (resume) {
            resumes.delete(id); // re-inserted last: the Map's order is the age the cap goes by
            resumes.set(id, hash(resume));
            if (resumes.size > RESUMES) resumes.delete(resumes.keys().next().value);
          }
          const jamKey = lite ? undefined : crypto.randomUUID(); // lets this member download jam audio while connected
          members.set(id, {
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
          });
          if (lite) {
            // the messages after each since, and each channel's newest ts (as the room server's peek)
            const shown = (c) => history[c].filter((m) => !m.deleted);
            const after = Object.fromEntries(
              texts().map((c) => [
                c,
                shown(c)
                  .filter((m) => m.ts > lite[c])
                  .slice(-LITE_SEND)
              ])
            );
            const latest = Object.fromEntries(
              texts()
                .map((c) => [c, shown(c).at(-1)?.ts])
                .filter(([, ts]) => ts)
            );
            send(ws, { t: 'welcome', v: 2, id, lite: true, channels: texts(), voiceChannels, ...historyFor(after, members.get(id)), latest, ...(open && { open }) });
            if (reads[who]) send(ws, { t: 'read', reads: reads[who] }); // its read state (#744), as the room server
            return pushRoster();
          }
          send(ws, {
            t: 'welcome',
            v: 2, // the protocol: who in the roster (#551)
            id,
            resume,
            ...(back && { resumed: true }),
            channels: texts(),
            topics,
            voiceChannels,
            ...historyFor(Object.fromEntries(texts().map((c) => [c, history[c].filter((m) => !m.deleted).slice(-SEND)])), members.get(id)),
            pics: pics(),
            profiles: profiles(),
            board,
            emoji, // not the songs' chats: those come on opening the song
            jams: jamList(jams),
            jamKey,
            ...(ee.length && { ee }),
            ...(open && { open }),
            ...(baby && { babytalk: true, babySeed: baby })
          });
          pushRoster();
          if (reads[who]) send(ws, { t: 'read', reads: reads[who] }); // its read state (#744), as the room server
          return send(ws, eventsFor(events, members.get(id))); // scheduled jams: their own message (the welcome is where every change adds a field)
        }

        const me = members.get(id);
        if (me?.ws !== ws) return; // removed by an admin (its socket is closing), or its id resumed on a newer socket
        if (isChat(msg, chats(msg.channel))) {
          const error = limit(me, chatTimes, LIMITS.message);
          if (error) return notice(ws, error, nonceOf(msg));
          postChat(chatEntry(msg, me, babyKeep()), ws, nonceOf(msg), magicFx(msg.text, magic));
        } else if (msg.t === 'read') {
          // read state (#744), as the room server: newer times for a channel or live song chat; the same who's other sockets get them
          // (no account check here, #549: who is the install's, and an account's devices share its synced ownerKey)
          if (!me.who || limit(me, changeTimes, LIMITS.change)) return; // each a save, as the room server's budget; silent (a background read)
          const got = newerReads(
            reads[me.who],
            readsOf(msg.reads, (c) => chats(c).includes(c))
          );
          if (!Object.keys(got).length) return;
          reads[me.who] = { ...reads[me.who], ...got };
          save();
          for (const m of members.values()) if (m.who === me.who && m.ws !== ws) send(m.ws, { t: 'read', reads: got });
        } else if (msg.t === 'forward') {
          const f = chats(msg.channel).includes(msg.channel) ? forwardEntry(source(msg.src), me, msg.channel) : { error: 'That channel is gone.' };
          const error = f.error ?? limit(me, chatTimes, LIMITS.message);
          if (error) return notice(ws, error);
          postChat(f.entry);
        } else if (msg.t === 'voice') {
          const voice = voiceOf(
            msg,
            voiceChannels,
            jams.map((s) => s.id)
          );
          if (voice === undefined) return;
          if (limit(me, stateTimes, LIMITS.state)) return notice(ws, LIMITS.state.error);
          const ownPlay = me.voice === voice && me.play; // alone after a reconnect: its own
          me.voice = voice;
          if (!voice) Object.assign(me, { clip: false, mic: undefined }); // the clip buffer ends with voice; Mute and Deafen too
          // the channel's running click; a reconnecting app's own when nobody else is there yet (the room forgot it); a jam
          // voice's song playing for everyone too, so a latecomer joins it in step
          const there = voice ? [...members.values()].filter((m) => m !== me && m.voice === voice) : [];
          me.click = there.find((m) => m.click)?.click ?? (voice && !there.length ? (clickBack(msg.click, Date.now(), id) ?? undefined) : undefined);
          me.play = isJamVoice(voice) ? (there.find((m) => m.play)?.play ?? (ownPlay || undefined)) : undefined;
          send(ws, me.click ?? { t: 'click' });
          if (me.play) send(ws, me.play);
          pushRoster(!voice && id); // gone: left voice, so friends hang up at once (never kept as reconnecting)
        } else if (msg.t === 'mic') {
          // Mute and Deafen: the badges on friends' call tiles (rules.js micOf)
          const mic = micOf(msg);
          if (!me.voice || !mic || sameMic(me.mic, mic)) return;
          if (limit(me, stateTimes, LIMITS.state)) return notice(ws, LIMITS.state.error);
          me.mic = mic;
          pushRoster();
        } else if (msg.t === 'clip') {
          // Clip that's buffer (renderer/clip.js): the roster's clip, so the channel knows
          if (!me.voice || typeof msg.on !== 'boolean' || !!me.clip === msg.on) return;
          if (limit(me, stateTimes, LIMITS.state)) return notice(ws, LIMITS.state.error); // each turn-on tells the channel
          me.clip = msg.on;
          pushRoster();
          if (msg.on)
            members.forEach((m) => {
              if (m !== me && m.voice === me.voice) notice(m.ws, clipNotice(me.name));
            }); // apps without the badge show notices
        } else if (msg.t === 'status') {
          // people.js: the status line, idle/DND, the DAW that's open (rules.js statusOf)
          const st = statusOf(msg);
          if (JSON.stringify(st) === JSON.stringify(me.st ?? {})) return; // no change: no roster
          if (limit(me, stateTimes, LIMITS.state)) return notice(ws, LIMITS.state.error);
          me.st = st;
          pushRoster();
        } else if (msg.t === 'time') {
          // the room clock
          if (typeof msg.c === 'number' && !limited(timeTimes, id, LIMITS.time)) send(ws, { t: 'time', c: msg.c, s: Date.now() });
        } else if (msg.t === 'click' || msg.t === 'play') {
          // playing together: to the sender's voice channel (the sender too), never stored
          const out = me.voice && togetherOf(msg, Date.now());
          if (!out || (out.song && isJamVoice(me.voice) && out.song !== me.voice.slice(4))) return; // a jam voice plays only its own song
          const error = limited(togetherTimes, ip, LIMITS.together);
          if (error) return notice(ws, error);
          members.forEach((m) => {
            if (m.voice !== me.voice) return;
            if (out.t === 'click') m.click = out.bpm ? { ...out, id } : undefined;
            else if (isJamVoice(me.voice)) m.play = out.song ? { ...out, id } : undefined; // kept for latecomers (a plain channel's play isn't)
            send(m.ws, { ...out, id });
          });
        } else if (msg.t === 'avatar' && avatarOf(msg.pic) !== undefined) {
          if (limit(me, picTimes, LIMITS.avatar)) return; // each is up to 40 KB to everyone, from main's thread
          me.pic = msg.pic;
          broadcast({ t: 'avatar', id, pic: msg.pic });
        } else if (msg.t === 'profile' && profileOf(msg.profile)) {
          if (limit(me, profileTimes, LIMITS.profile) && me.profiled) return; // a member's first is free, as on the room server
          me.profiled = true;
          me.profile = profileOf(msg.profile);
          broadcast({ t: 'profile', id, profile: me.profile });
        } else if (msg.t === 'signal' && members.has(msg.to)) {
          if (limit(me, signalTimes, LIMITS.signal, id)) return; // per member, silently: housemates share an address
          send(members.get(msg.to).ws, { t: 'signal', from: id, data: msg.data });
        } else if (msg.t === 'admin') {
          admin(me, msg);
        } else if (msg.t === 'grant') {
          notice(ws, HOSTED_ACCESS);
        } else if (msg.t === 'gifs') {
          // the search key lives on the room server only; pasted GIF links still show here
          send(ws, { t: 'gifs', q: str(msg.q), error: 'GIF search works in rooms on the room server. Pasted GIF links still show.' });
        } else if (msg.t === 'preview') {
          // link previews: the room server fetches them; none here (the link still shows)
          send(ws, { t: 'preview', url: typeof msg.url === 'string' ? msg.url.slice(0, 500) : '', error: 'Link previews work in rooms on the room server.' });
        } else if (isTyping(msg, chats(msg.channel))) {
          if (limited(typingTimes, id, LIMITS.typing)) return;
          members.forEach((m) => m.id !== id && send(m.ws, { t: 'typing', id, channel: msg.channel }));
        } else if (msg.t === 'search' && searchSpec(msg)) {
          const spec = searchSpec(msg);
          const error = limit(me, searchTimes, LIMITS.search);
          if (error) return send(ws, { t: 'search', q: spec.q, error });
          const found = Object.values(history)
            .flat()
            .filter((e) => searchMatch(spec, e));
          send(ws, {
            t: 'search',
            q: spec.q,
            results: found
              .sort((a, b) => b.ts - a.ts)
              .slice(0, SEARCH_MAX)
              .map(searchHit)
          });
        } else if (isMessageChange(msg, chats(msg.channel))) {
          const error = limit(me, changeTimes, LIMITS.change);
          if (error) return notice(ws, error);
          const h = history[msg.channel] ?? []; // a song's chat with no message yet: "gone"
          const i = h.findIndex((m) => m.id === msg.id);
          const change = messageChange(
            h[i],
            msg,
            me,
            () => h.filter((m) => m.pinned).length,
            emoji.map((e) => e.name),
            msg.t === 'edit' && babyKeep()
          );
          if (change.error) return notice(ws, change.error);
          h[i] = change.entry;
          save();
          freeBlobs(change.freed ?? []); // a deleted riff's audio
          broadcast({ t: 'update', msg: shown(change.entry) });
        } else if (msg.t === 'pins' && chats(msg.channel).includes(msg.channel)) {
          if (limit(me, changeTimes, LIMITS.change)) return notice(ws, LIMITS.change.error); // as the room server's messageChange
          send(ws, { t: 'pins', channel: msg.channel, msgs: (history[msg.channel] ?? []).filter((m) => m.pinned).map(({ image, w, h, byKey, ...m }) => m) }); // the list shows no pictures
        } else if (msg.t === 'sounds') {
          // shortcut: no cache or ration here (a few friends with the password); copy the room server's if abused
          const q = plain(msg.q, 50).toLowerCase(); // as the room server's
          searchSounds(q, process.env.MYINSTANTS).then((found) => send(ws, { t: 'sounds', q, ...found })); // MYINSTANTS: tests use a fake
        } else if (msg.t === 'event') {
          // scheduled jams: anyone adds and says Going; its maker or an admin deletes
          const error = limit(me, eventTimes, LIMITS.event);
          if (error) return notice(ws, error);
          const change = eventChange(events, msg, me, { admin: me.admin, voices: voiceChannels });
          if (change.error) return notice(ws, change.error);
          events = change.events;
          save();
          members.forEach((m) => send(m.ws, eventsFor(events, m))); // each their own mine
        } else if (msg.t === 'board') {
          // anyone may edit the board
          const error = limit(me, boardTimes, LIMITS.board);
          if (error) return notice(ws, error);
          const change = boardChange(board, msg);
          if (change.error) return notice(ws, change.error);
          board = change.board;
          save();
          broadcast({ t: 'board', sounds: board });
        } else if (msg.t === 'emoji') {
          // admins only (rules.js emojiChange)
          const error = limit(me, emojiTimes, LIMITS.emoji);
          if (error) return notice(ws, error);
          const change = emojiChange(emoji, msg, me);
          if (change.error) return notice(ws, change.error);
          emoji = change.emoji;
          save();
          broadcast({ t: 'emoji', emoji });
        } else if (msg.t === 'sound') {
          // to the sender's voice channel, one per 2 s per address
          const sound = me.voice && board.find((s) => s.url === msg.url);
          if (!sound) return;
          const error = limited(soundTimes, ip, LIMITS.sound);
          if (error) return notice(ws, error);
          members.forEach((m) => m.voice === me.voice && send(m.ws, { t: 'sound', from: id, ...sound }));
        } else if (msg.t === 'dm') {
          const to = members.get(msg.to);
          if (!to) return notice(ws, "They aren't in the room anymore.", nonceOf(msg));
          const fwd = msg.src && forwardEntry(source(msg.src), me, to);
          if (fwd?.error) return notice(ws, fwd.error, nonceOf(msg));
          const entry = fwd ? fwd.entry : dmEntry(msg, me, to);
          const error = entry && limited(dmTimes, ip, LIMITS.message);
          if (error) return notice(ws, error, nonceOf(msg));
          if (entry) [to.ws, ws].forEach((w) => send(w, { t: 'dm', msg: entry, ...(w === ws ? nonceOf(msg) : {}) })); // never stored
        } else if (msg.t === 'ring') {
          // ring a friend into voice: to them only, never stored
          const to = members.get(msg.to),
            out = ringOf(msg, me, to);
          const error = out?.error ?? (out && (limited(ringTimes, ip, LIMITS.rings) ?? limited(ringPairs, `${ip}>${to.id}`, LIMITS.ring)));
          if (error) return notice(ws, error);
          if (out) send(to.ws, out);
        } else if (msg.t === 'jam' && typeof msg.do === 'string') {
          jam(ws, me, msg);
        } else if (msg.t === 'rename') {
          const name = nameFrom(msg.name);
          const error = renameError(me, name, [...members.values()]) ?? limited(renameTimes, ip, LIMITS.rename);
          if (error) return notice(ws, error);
          const old = me.name;
          me.name = name;
          pushRoster();
          broadcast({ t: 'notice', text: `${old} is now ${name}.` });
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
    setPassword: (p) => {
      password = requirePassword(p);
    }, // affects new joins; people already in stay
    ready: new Promise((res, rej) => {
      server.once('listening', res);
      server.once('error', rej);
    }),
    flush, // the app quitting: unsaved chat written now
    close: () => {
      flush();
      clearInterval(sweep);
      return Promise.all([
        saving,
        new Promise((res) => {
          members.forEach((m) => m.ws.terminate());
          wss.close();
          server.close(res);
          server.closeAllConnections();
        })
      ]);
    }
  };
}

module.exports = { startHost, hostPort };
