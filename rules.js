// Chat and admin rules both room servers share: host.js (inside the app) and server/worker.js (Cloudflare; wrangler
// bundles this file). One copy, so the two servers can't drift apart.
const CHANNELS = ['general', 'random']; // a new room's text channels
const MAX_CHANNELS = 20;
const VOICE_CHANNELS = ['lounge']; // a new room's voice channels
const MAX_VOICE = 10;
const KEEP = 1000; // messages stored per channel
const SEND = 200; // messages sent on join
const PIC_MAX = 100000; // a picture's preview: a data: URL of a small JPEG (~75 KB), made by the app
const PIC_KEEP = 20; // previews kept per channel (older pictures stay as text): joining stays quick
const JPEG = /^data:image\/jpeg;base64,[A-Za-z0-9+/]+=*$/;
const side = (n) => Math.min(800, Math.max(1, Math.round(Number(n)) || 1));
const preview = (m) => (typeof m.image === 'string' && m.image.length <= PIC_MAX && JPEG.test(m.image)
  ? { image: m.image, w: side(m.w), h: side(m.h) } : {});

// A profile picture ({ t: 'avatar', pic }): a data: URL of a 128 px JPEG the app makes, or null to remove it.
// undefined when it's neither (ignored).
const AVATAR_MAX = 40000;
const avatarOf = (pic) => (pic === null ? null : typeof pic === 'string' && pic.length <= AVATAR_MAX && JPEG.test(pic) ? pic : undefined);

const TEXT_MAX = 4000; // characters in a chat message or a direct message
// A little profile ({ t: 'profile', profile }): name color and font (keys of the app's NAME_COLORS/NAME_FONTS), about me.
// Unknown or invalid fields are dropped; undefined when it isn't an object (ignored).
const NAME_COLORS = ['red', 'orange', 'gold', 'lime', 'green', 'teal', 'sky', 'blue', 'violet', 'purple', 'pink', 'silver'];
const NAME_FONTS = ['serif', 'mono', 'rounded', 'hand', 'narrow'];
const ABOUT_MAX = 190;
// control characters become spaces (no newlines, no right-to-left overrides); capped by characters, not UTF-16 units
const plain = (s, max) => (typeof s === 'string' ? [...s.replace(/[\p{Cc}‪-‮⁦-⁩]+/gu, ' ').trim()].slice(0, max).join('').trim() : '');
function profileOf(p) {
  if (!p || typeof p !== 'object' || Array.isArray(p)) return undefined;
  const about = plain(p.about, ABOUT_MAX);
  return { ...(NAME_COLORS.includes(p.color) && { color: p.color }), ...(NAME_FONTS.includes(p.font) && { font: p.font }), ...(about && { about }) };
}

const isChat = (msg, channels) => msg.t === 'chat' && channels.includes(msg.channel) && typeof msg.text === 'string' && !!msg.text.trim();
const chatEntry = (msg, me) => ({ channel: msg.channel, from: me.id, name: me.name, text: msg.text.slice(0, TEXT_MAX), ts: Date.now(), ...preview(msg), ...replyOf(msg.reply) });

// ---------- messages: reactions, replies, edits, pins. A message's id is assigned by its server (worker: chat.n).
const REACTIONS = ['👍', '❤️', '😂', '😮', '😢', '🔥']; // renderer/app.js has the same list
const MAX_PINS = 50; // per channel
const okId = (id) => Number.isInteger(id) && id > 0;
// a reply's quote is shown as sent: only trimmed (it is the sender's own excerpt of a message they can see)
const replyOf = (r) => (r && okId(r.id) ? { reply: { id: r.id, name: String(r.name ?? '').slice(0, 32), text: String(r.text ?? '').slice(0, 100) } } : {});
const isMessageChange = (msg, channels) => ['react', 'edit', 'delete', 'pin'].includes(msg.t) && channels.includes(msg.channel) && okId(msg.id);
// { t: 'react'|'edit'|'delete'|'pin', channel, id, emoji?, text?, pinned? } on stored message m by member me:
// { entry } the message as it is now (a delete leaves a tombstone, so its id is never reused), or { error }.
// pins(): how many messages of the channel are pinned (only asked when pinning).
function messageChange(m, msg, me, pins) {
  if (!m || m.deleted || m.channel !== msg.channel) return { error: 'That message is gone.' };
  if (msg.t === 'react') {
    if (!REACTIONS.includes(msg.emoji)) return { error: 'Unknown reaction.' };
    // keyed by name: member ids change every join (names are free text, fine among friends)
    const reactions = { ...m.reactions };
    const names = reactions[msg.emoji] ?? [];
    reactions[msg.emoji] = names.includes(me.name) ? names.filter((n) => n !== me.name) : [...names, me.name].slice(-50);
    if (!reactions[msg.emoji].length) delete reactions[msg.emoji];
    return { entry: { ...m, reactions } };
  }
  if (msg.t === 'edit') {
    if (m.from !== me.id) return { error: 'You can only edit your own messages (from this visit).' };
    if (typeof msg.text !== 'string' || !msg.text.trim()) return { error: 'An edit needs some text. Delete the message instead.' };
    return { entry: { ...m, text: msg.text.slice(0, TEXT_MAX), edited: true } };
  }
  if (msg.t === 'delete') {
    if (m.from !== me.id && !me.admin) return { error: 'You can only delete your own messages (from this visit).' };
    return { entry: { id: m.id, channel: m.channel, deleted: true } };
  }
  if (!msg.pinned) return { entry: { ...m, pinned: false } };
  if (!m.pinned && pins() >= MAX_PINS) return { error: `A channel can have ${MAX_PINS} pinned messages. Unpin one first.` };
  return { entry: { ...m, pinned: true } };
}

// "#Movie Night" -> "movie-night"; null when it can't be a channel name
const channelName = (s) => {
  const n = String(s ?? '').trim().toLowerCase().replace(/^#/, '').replace(/\s+/g, '-');
  return /^[a-z0-9][a-z0-9_-]{0,23}$/.test(n) ? n : null;
};

// An admin request ({ t: 'admin', do, id?, name?, password? }): the error to send back, or null if it may go ahead.
// target: the member msg.id names, if they are in the room.
function adminError(me, msg, target) {
  if (!me.admin) return 'Only room admins can do that.';
  if (['kick', 'ban', 'admin', 'unadmin'].includes(msg.do)) {
    if (!target) return "They aren't in the room.";
    if (target.id === me.id && msg.do !== 'unadmin') return "You can't do that to yourself.";
    if ((msg.do === 'kick' || msg.do === 'ban') && target.admin) return "Admins can't be removed. Take away their admin first.";
  }
  return null;
}

// /newchannel, /deletechannel (text) and /newvoice, /deletevoice: { channels, name } with the new list, or { error }.
function channelChange(channels, msg) {
  const voice = /voice$/.test(msg.do), tag = voice ? '🔊 ' : '#', max = voice ? MAX_VOICE : MAX_CHANNELS, kind = voice ? 'voice channel' : 'channel';
  const name = channelName(msg.name);
  if (!name) return { error: 'A channel name is letters, numbers, - or _, up to 24.' };
  if (/^new/.test(msg.do)) {
    if (channels.includes(name)) return { error: `${tag}${name} already exists.` };
    if (channels.length >= max) return { error: `A room can have ${max} ${kind}s.` };
    return { name, channels: [...channels, name] };
  }
  if (!channels.includes(name)) return { error: `There's no ${tag}${name}.` };
  if (channels.length === 1) return { error: `A room needs at least one ${kind}.` };
  return { name, channels: channels.filter((c) => c !== name) };
}

// A name (join and rename): trimmed, up to 32 characters; '' when there's nothing left.
const nameFrom = (s) => String(s ?? '').trim().slice(0, 32);
// { t: 'rename', name } (name already through nameFrom): the error to send back, or null. A rename can't take the name of
// someone here (case aside): apps save each person's volume by name, and /kick picks a person by name.
// shortcut: joins don't check this (a reconnect can meet its own not-yet-closed socket); check there if duplicates bite.
function renameError(me, name, members) {
  if (!name) return 'A name needs at least one character.';
  if (name === me.name) return "That's already your name.";
  if (members.some((m) => m.id !== me.id && m.name.toLowerCase() === name.toLowerCase())) return `Someone here is already called ${name}.`;
  return null;
}

// A direct message ({ t: 'dm', to, text }) to the member `to`: what both of them get, or null. Never stored.
const dmEntry = (msg, me, to) => (to.id !== me.id && typeof msg.text === 'string' && msg.text.trim()
  ? { from: me.id, to: to.id, name: me.name, text: msg.text.trim().slice(0, TEXT_MAX), ts: Date.now() } : null);

// Per-address limits (a stranger can open many sockets): n per ms. limited() counts one and returns the error, or null.
const LIMITS = {
  message: { n: 10, ms: 2000, error: 'Slow down: too many messages at once.' }, // DMs; chat on the room server (each its own count)
  rename: { n: 1, ms: 5000, error: 'Wait a few seconds before changing your name again.' },
};
function limited(times, key, { n, ms, error }) {
  const now = Date.now();
  const recent = (times.get(key) ?? []).filter((t) => now - t < ms);
  if (recent.length >= n) return error;
  times.set(key, [...recent, now]);
  return null;
}


// { t: 'voice', joined, channel }: the voice channel the member is in now, or false; undefined for one that doesn't
// exist (ignored). Older apps send joined: true without a channel: the first one.
const voiceOf = (msg, voiceChannels) => (!msg.joined ? false : msg.channel === undefined ? voiceChannels[0]
  : voiceChannels.includes(msg.channel) ? msg.channel : undefined);

module.exports = { CHANNELS, VOICE_CHANNELS, voiceOf, KEEP, SEND, PIC_KEEP, avatarOf, NAME_COLORS, NAME_FONTS, profileOf, isChat, chatEntry, channelName, adminError, channelChange, isMessageChange, messageChange, LIMITS, nameFrom, renameError, dmEntry, limited };

// ---------- soundboard: MyInstants sounds; each friend's app plays the MP3 straight from myinstants.com (we host none)
const MYINSTANTS = 'https://www.myinstants.com';
const SOUND_URL = /^https:\/\/www\.myinstants\.com\/media\/sounds\/[\w.%-]{1,200}\.mp3$/; // capped: the board goes out in every welcome
const BOARD_MAX = 48;
const SOUND_RESULTS = 36; // one MyInstants page
// { name, url } with a MyInstants sound URL and a 1–40 character name, or null
function soundOf(s) {
  const name = String(s?.name ?? '').trim().slice(0, 40);
  return name && typeof s?.url === 'string' && SOUND_URL.test(s.url) ? { name, url: s.url } : null;
}
// { t: 'board', do: 'add'|'remove', name, url } (anyone in the room may edit): { board } with the new list, or { error }
function boardChange(board, msg) {
  const sound = soundOf(msg);
  if (!sound) return { error: "That isn't a MyInstants sound." };
  const has = board.some((s) => s.url === sound.url);
  if (msg.do === 'remove') return has ? { board: board.filter((s) => s.url !== sound.url) } : { error: "That sound isn't on the board." };
  if (msg.do !== 'add') return { error: 'Unknown soundboard change.' };
  if (has) return { error: "It's already on the board." };
  if (board.length >= BOARD_MAX) return { error: `The board holds ${BOARD_MAX} sounds. Remove one first.` };
  return { board: [...board, sound] };
}
const entity = (m, dec, hex, name) => {
  const cp = dec ? Number(dec) : hex ? parseInt(hex, 16) : NaN;
  return cp <= 0x10ffff ? String.fromCodePoint(cp) : { amp: '&', quot: '"', apos: "'", lt: '<', gt: '>' }[name] ?? m;
};
// A MyInstants search page -> [{ name, url }]. Each result is a div.instant with onclick="play('/media/sounds/x.mp3', …)"
// and its title in a.instant-link. Only sound paths make a URL, and we build it, so the page can't point elsewhere.
function parseSounds(html) {
  const results = [];
  for (const chunk of String(html).split('class="instant"').slice(1)) {
    const path = /play\('([^']*)'/.exec(chunk)?.[1] ?? '';
    const title = /class="instant-link[^"]*"[^>]*>([^<]*)</.exec(chunk)?.[1] ?? '';
    const name = title.replace(/&(?:#(\d+)|#x([\da-f]+)|(\w+));/gi, entity).replace(/\s+/g, ' ').trim().slice(0, 40); // as soundOf keeps it
    const url = MYINSTANTS + path;
    if (name && SOUND_URL.test(url) && !results.some((r) => r.url === url)) results.push({ name, url });
    if (results.length >= SOUND_RESULTS) break;
  }
  return results;
}
// Search (q '' = the US top list). base: tests point it at a fake.
async function searchSounds(q, base = MYINSTANTS) {
  const url = q ? `${base}/en/search/?name=${encodeURIComponent(q.toWellFormed())}` : `${base}/en/index/us/`;
  let res;
  try {
    // MyInstants answers browsers only
    res = await fetch(url, { headers: { 'User-Agent': 'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0 Safari/537.36' },
      signal: AbortSignal.timeout(8000) });
  } catch { return { error: 'MyInstants is not answering. Try again.' }; }
  if (res.status === 404) return { results: [] }; // MyInstants' answer to a search with no results
  if (!res.ok) return { error: `Sound search failed (${res.status}).` };
  return { results: parseSounds(await res.text().catch(() => '')) };
}
Object.assign(module.exports, { soundOf, boardChange, parseSounds, searchSounds });

// "bob is typing…": { t: 'typing', channel } is relayed to the others as { t: 'typing', id, channel }, never stored.
// The app sends one every 3 s while typing; the relay passes at most one per member per TYPING_GAP.
const TYPING_GAP = 2000;
const isTyping = (msg, channels) => msg.t === 'typing' && channels.includes(msg.channel);

// Message search ({ t: 'search', q }): the query to look for, or null (too short). Answered with
// { t: 'search', q, results: [searchHit, ...] } (newest first, at most SEARCH_MAX) or { t: 'search', q, error }.
const SEARCH_MAX = 50;
const SEARCH_PER_MINUTE = 10; // per address, on the room server: each search reads rows
const searchQuery = (q) => { const s = String(q ?? '').trim().slice(0, 100); return s.length >= 2 ? s : null; };
const searchHit = ({ channel, name, text, ts }) => ({ channel, name, text, ts }); // no picture: results stay small

Object.assign(module.exports, { TYPING_GAP, isTyping, SEARCH_MAX, SEARCH_PER_MINUTE, searchQuery, searchHit });

// ---------- jam room (renderer/jam.js): songs anyone adds takes to, each on their own time. Both servers keep the songs
// (worker: the jam_songs table; host.js: "!jam" in chat.json) and the audio (worker: 1 MB rows of jam_chunks; host.js:
// files in a jam folder). These helpers decide every change; the servers only store what they return.
// A song: { id, name, bpm, by, ts, changed, next, backing?, tracks: [track] };
// a track: { id, blob, label, by, offset (s), dur (s), gain, muted, size, ts }. by: a member name (fine among friends).
// ROOM_MAX: the free plan has 5 GB of Durable Object storage for the whole account; MEMBER_MAX: per name, per room.
const JAM = { FILE_MAX: 20 * 2 ** 20, ROOM_MAX: 200 * 2 ** 20, MEMBER_MAX: 50 * 2 ** 20, TRACKS: 24, SONGS: 20, CHUNK: 2 ** 20, TICKET_MS: 5 * 60000 };
const MB = (n) => `${Math.round(n / 2 ** 20)} MB`;
const jamNum = (v, lo, hi) => (typeof v === 'number' && Number.isFinite(v) ? Math.min(hi, Math.max(lo, v)) : undefined);
const bpmOf = (v) => (typeof v === 'number' && v >= 30 && v <= 300 ? Math.round(v) : undefined);
const partsOf = (song) => [song.backing, ...song.tracks].filter(Boolean);
// bytes stored in the room (or by one name): what the caps count
const jamUsed = (songs, by) => songs.reduce((n, s) => n + partsOf(s).reduce((m, t) => m + (by === undefined || t.by === by ? t.size ?? 0 : 0), 0), 0);
// The room's and the member's budgets for size more bytes: an error, or null
function jamRoom(songs, size, me, { roomMax = JAM.ROOM_MAX, memberMax = JAM.MEMBER_MAX } = {}) {
  if (jamUsed(songs) + size > roomMax) return `Room storage is full (${MB(roomMax)}): delete a song or some takes first.`;
  if (jamUsed(songs, me.name) + size > memberMax) return `You have ${MB(memberMax)} of recordings in this room: delete some of yours first.`;
  return null;
}
// Replacing a backing track deletes it, so it takes the right to delete it: its uploader or an admin
const replaceError = (song, me, kind) => (kind === 'backing' && song.backing && song.backing.by !== me.name && !me.admin ? 'Only whoever uploaded the backing track (or an admin) can replace it.' : null);
// welcome.jams and { t: 'jams' }: the list, without the tracks
const jamList = (songs) => songs.map(({ id, name, bpm, by, ts, changed, tracks }) => ({ id, name, bpm, by, ts, changed, trackCount: tracks.length }));
// { t: 'jam', do, song?, ... } by member me on the room's songs (caps: { roomMax, memberMax }, tests make them small): { song } (new or changed), { removed: id }, either with
// freed: [blob ids to delete], { upload } (an upload may go ahead: the server hands out a ticket for it) or { error }.
function jamChange(songs, msg, me, { now = Date.now(), ...caps } = {}) {
  if (msg.do === 'new') {
    if (songs.length >= JAM.SONGS) return { error: `A room holds ${JAM.SONGS} songs. Delete one first.` };
    return { song: { id: crypto.randomUUID(), name: plain(msg.name, 40) || 'New song', bpm: bpmOf(msg.bpm) ?? 120, by: me.name, ts: now, changed: now, next: 1, tracks: [] } };
  }
  const song = songs.find((s) => s.id === msg.song);
  if (!song) return { error: 'That song is gone.' };
  const part = partsOf(song).find((t) => t.id === msg.track);
  const mayDelete = (who) => who === me.name || me.admin;
  switch (msg.do) {
    case 'edit': {
      const name = msg.name === undefined ? song.name : plain(msg.name, 40);
      const bpm = msg.bpm === undefined ? song.bpm : bpmOf(msg.bpm);
      if (!name) return { error: 'A song needs a name.' };
      if (!bpm) return { error: 'BPM goes from 30 to 300.' };
      return { song: { ...song, name, bpm, changed: now } };
    }
    case 'track': {
      if (!part) return { error: 'That take is gone.' };
      const label = msg.label === undefined ? part.label : plain(msg.label, 40) || part.label;
      const t = { ...part, label, offset: jamNum(msg.offset, -30, 3600) ?? part.offset, gain: jamNum(msg.gain, 0, 2) ?? part.gain,
        muted: typeof msg.muted === 'boolean' ? msg.muted : part.muted };
      return { song: { ...song, changed: now, ...(part === song.backing ? { backing: t } : { tracks: song.tracks.map((x) => (x === part ? t : x)) }) } };
    }
    case 'deltrack': {
      if (!part) return { error: 'That take is gone.' };
      if (!mayDelete(part.by)) return { error: 'Only whoever recorded it (or an admin) can delete a take.' };
      const { backing, ...rest } = song;
      return { song: { ...(part === backing ? rest : song), tracks: song.tracks.filter((t) => t !== part), changed: now }, freed: [part.blob] };
    }
    case 'delsong':
      if (!mayDelete(song.by)) return { error: 'Only whoever made the song (or an admin) can delete it.' };
      return { removed: song.id, freed: partsOf(song).map((t) => t.blob) };
    case 'upload': {
      const backing = msg.kind === 'backing';
      if (!backing && msg.kind !== 'take') return { error: 'Unknown upload.' };
      const taken = replaceError(song, me, msg.kind);
      if (taken) return { error: taken };
      if (!Number.isInteger(msg.size) || msg.size < 1 || msg.size > JAM.FILE_MAX) return { error: `A file can be up to ${MB(JAM.FILE_MAX)}.` };
      if (!backing && song.tracks.length >= JAM.TRACKS) return { error: `A song holds ${JAM.TRACKS} takes. Delete one first.` };
      const full = jamRoom(songs, msg.size, me, caps);
      if (full) return { error: full };
      return { upload: { song: song.id, kind: msg.kind, size: msg.size, label: plain(msg.label, 40) || (backing ? 'Backing track' : 'Take'),
        offset: jamNum(msg.offset, -30, 3600) ?? 0, dur: jamNum(msg.dur, 0, 3600) ?? 0 } };
    }
  }
  return { error: 'Unknown jam change.' };
}
// The bytes of an upload (from jamChange) arrived and were stored as blob: { song } with its new take or backing (freed:
// the backing it replaced), or { error } (the song went, or the room filled up meanwhile: the server deletes the blob).
function jamAdd(songs, upload, blob, me, { now = Date.now(), ...caps } = {}) {
  const song = songs.find((s) => s.id === upload.song);
  if (!song) return { error: 'That song is gone.' };
  if (upload.kind === 'take' && song.tracks.length >= JAM.TRACKS) return { error: `A song holds ${JAM.TRACKS} takes. Delete one first.` };
  const taken = replaceError(song, me, upload.kind); // someone else's backing may have arrived meanwhile
  if (taken) return { error: taken };
  const full = jamRoom(songs, upload.size, me, caps);
  if (full) return { error: full };
  const { label, offset, dur, size } = upload;
  const t = { id: song.next, blob, label, by: me.name, offset, dur, gain: 1, muted: false, size, ts: now };
  const next = { ...song, next: song.next + 1, changed: now };
  if (upload.kind === 'take') return { song: { ...next, tracks: [...song.tracks, t] } };
  return { song: { ...next, backing: { ...t, offset: 0 } }, freed: song.backing ? [song.backing.blob] : [] };
}
LIMITS.jamEdit = { n: 20, ms: 10000, error: 'Slow down: too many jam changes at once.' }; // room server: each is a write
LIMITS.jamUpload = { n: 10, ms: 60000, error: 'Slow down: too many uploads this minute.' }; // both servers, per address
Object.assign(module.exports, { JAM, jamList, jamChange, jamAdd });
