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
