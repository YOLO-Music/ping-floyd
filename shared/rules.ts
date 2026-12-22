// Chat and admin rules both room servers share: host.ts (inside the app) and server/worker.ts (Cloudflare; wrangler
// bundles this file). One copy, so the two servers can't drift apart.
// a jam track's EQ is the mixer's (one copy of its ranges: the Worker and the app check it alike)
import { eqOf, eqOn } from '../renderer/presets.ts';
const CHANNELS = ['general', 'random']; // a new room's text channels
const MAX_CHANNELS = 20;
const VOICE_CHANNELS = ['lounge']; // a new room's voice channels
const MAX_VOICE = 10;
const KEEP = 1000; // messages stored per channel
const SEND = 200; // messages sent on join
// at most this much history in a welcome (characters of JSON, ≤ 3 bytes each), shared by the channels: the newest first,
// then older previews and older messages are left out (the app can't page back). Cloudflare documents 32 MiB for a
// received WebSocket message and no limit for a sent one; a default room's full history (2 × 200 messages, 20 previews
// each) is ~5.6 MB and fits whole.
const WELCOME_MAX = 8e6;
const PIC_MAX = 100000; // a picture's preview: a data: URL of a small JPEG (~75 KB) made by the app, or a small GIF as it is (it animates)
const PIC_KEEP = 20; // previews kept per channel (older pictures stay as text): joining stays quick
const JPEG = /^data:image\/jpeg;base64,[A-Za-z0-9+/]+=*$/;
const side = (n) => Math.min(800, Math.max(1, Math.round(Number(n)) || 1));
const GIF = /^data:image\/gif;base64,R0lGOD[A-Za-z0-9+/]*=*$/; // starts with a GIF's own bytes
const preview = (m) => (typeof m.image === 'string' && m.image.length <= PIC_MAX && (JPEG.test(m.image) || GIF.test(m.image)) ? { image: m.image, w: side(m.w), h: side(m.h) } : {});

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
// a message's string field, else '': never String() an untrusted value ({toString: 1} throws)
const str = (s) => (typeof s === 'string' ? s : '');
const plain = (s, max) => (typeof s === 'string' ? [...s.replace(/[\p{Cc}‪-‮⁦-⁩]+/gu, ' ').trim()].slice(0, max).join('').trim() : '');
function profileOf(p) {
  if (!p || typeof p !== 'object' || Array.isArray(p)) return undefined;
  const about = plain(p.about, ABOUT_MAX);
  return { ...(NAME_COLORS.includes(p.color) && { color: p.color }), ...(NAME_FONTS.includes(p.font) && { font: p.font }), ...(about && { about }) };
}

// A sender's own tag for a chat message or DM ({ nonce }, else {}): echoed to that socket only, with the message or the
// notice that refused it, so its app swaps its pending copy (chat.js). Never stored; older apps send none.
const nonceOf = (msg) => (typeof msg.nonce === 'string' && /^[\w-]{1,64}$/.test(msg.nonce) ? { nonce: msg.nonce } : {});
const isChat = (msg, channels) => msg.t === 'chat' && channels.includes(msg.channel) && typeof msg.text === 'string' && !!msg.text.trim();
// baby: babyTalk's { names, ee } while the room's /babytalk is on (not for polls), else false
const chatEntry = (msg, me, baby: any = false) => {
  const poll = pollOf(msg.poll, msg.text);
  return {
    channel: msg.channel,
    from: me.id,
    name: me.name,
    ...byKeyOf(me),
    text: poll ? pollText(poll) : baby ? babyTalk(msg.text.slice(0, TEXT_MAX), baby) : msg.text.slice(0, TEXT_MAX), // converted after the cap: nothing is cut
    ts: Date.now(),
    ...preview(msg),
    ...replyOf(msg.reply),
    ...(poll && { poll })
  };
};
// Whose a stored message is: its byKey (the SHA-256 of the sender's ownerKey, kept on the server only) when it has one,
// so it stays theirs after a restart or reconnect; older messages: the member id of the visit that sent them.
const ownMessage = (m, me) => (m.byKey ? myKey(m, me) : m.from === me.id);
const shown = ({ byKey, ...m }) => m; // a stored message as clients get it: never its byKey
// a lookup keyed by names other people choose (channels, from links, history, storage): with no prototype, toString,
// constructor or __proto__ find nothing (#765: a message with pf:toString/1 threw on every load)
const dict = <T>(o?: Record<string, T> | null): Record<string, T> => Object.assign(Object.create(null), o);

// ---------- messages: reactions, replies, edits, pins. A message's id is assigned by its server (worker: chat.n).
const REACTIONS = ['👍', '❤️', '😂', '😮', '😢', '🔥']; // the quick picks; renderer/chat.js has the same list
const REACTION_KINDS = 20; // different reactions on one message
// any one emoji is a reaction: one RGI emoji (a flag, a keycap, a ZWJ family each count as one), never text; length-capped
// made on first use: the page loads this module too, and a browser without the regex v flag (Safari < 17) throws on it
let RGI;
const reactionOk = (e) => typeof e === 'string' && e.length <= 32 && (RGI ??= new RegExp('^\\p{RGI_Emoji}$', 'v')).test(e);
// a room emoji (#288) as a reaction: its :name:, while the room has one by that name (custom: the room's names)
const roomReaction = (e, custom = []) => typeof e === 'string' && /^:[a-z0-9_]{2,32}:$/.test(e) && custom.includes(e.slice(1, -1));
const MAX_PINS = 50; // per channel
const okId = (id) => Number.isInteger(id) && id > 0;
// a reply's quote is shown as sent: only trimmed (it is the sender's own excerpt of a message they can see)
// ids fit 32 bits: the Rust apps read them so, and a larger one is no message of ours
const replyOf = (r) => (r && okId(r.id) && r.id <= 0xffffffff ? { reply: { id: r.id, name: plain(r.name, 32), text: str(r.text).slice(0, 100) } } : {});
// ---------- polls (renderer/chat.js, /poll): a chat message with poll: { question, options, votes: { name: option index },
// ends? (ms) }; one vote per member name (like reactions), last vote wins. Older apps show the text (pollText).
const POLL = { OPTIONS: 10, OPTION_MAX: 80, QUESTION_MAX: 200, VOTERS: 100, MAX_HOURS: 168 };
// what the app sends, { question, options, hours? }: { question, options, votes: {}, ends? } or undefined when it isn't a
// poll (then the message goes as plain text). text: the message's own text, the question when none is given.
function pollOf(p, text) {
  if (!p || typeof p !== 'object' || !Array.isArray(p.options)) return undefined;
  const question = plain(p.question ?? text, POLL.QUESTION_MAX);
  const options = p.options.slice(0, POLL.OPTIONS).map((o) => plain(o, POLL.OPTION_MAX));
  if (!question || options.length < 2 || options.some((o) => !o)) return undefined;
  const hours = jamNum(p.hours, 0, POLL.MAX_HOURS);
  return { question, options, votes: {}, ...(hours > 0 && { ends: Date.now() + Math.round(hours * 3600000) }) };
}
const pollText = (p) => `📊 ${p.question}\n${p.options.map((o, i) => `${i + 1}. ${o}`).join('\n')}`;
const isMessageChange = (msg, channels) => ['react', 'edit', 'delete', 'pin', 'vote'].includes(msg.t) && channels.includes(msg.channel) && okId(msg.id);
// { t: 'react'|'edit'|'delete'|'pin', channel, id, emoji?, text?, pinned? } on stored message m by member me:
// { entry } the message as it is now (a delete leaves a tombstone, so its id is never reused), or { error }.
// pins(): how many messages of the channel are pinned (only asked when pinning). custom: the room emoji's names.
// baby: babyTalk's { names, ee } for an edit while the room's /babytalk is on, else false
function messageChange(m, msg, me, pins: () => number, custom: string[], baby: any = false) {
  if (!m || m.deleted || m.system || m.channel !== msg.channel) return { error: 'That message is gone.' }; // a system line is nobody's (#637)
  if (msg.t === 'react') {
    if (!reactionOk(msg.emoji) && !roomReaction(msg.emoji, custom)) return { error: 'Unknown reaction.' };
    // keyed by name: member ids change every join (names are free text, fine among friends)
    const reactions = { ...m.reactions };
    if (!reactions[msg.emoji] && Object.keys(reactions).length >= REACTION_KINDS) return { error: `A message can have ${REACTION_KINDS} different reactions.` };
    const names = reactions[msg.emoji] ?? [];
    reactions[msg.emoji] = names.includes(me.name) ? names.filter((n) => n !== me.name) : [...names, me.name].slice(-50);
    if (!reactions[msg.emoji].length) delete reactions[msg.emoji];
    return { entry: { ...m, reactions } };
  }
  if (msg.t === 'vote') {
    // option: an index, or null to take the vote back; the same option again does too
    const p = m.poll;
    if (!p) return { error: "That isn't a poll." };
    if (p.ends && Date.now() > p.ends) return { error: 'That poll is closed.' };
    if (msg.option !== null && !(Number.isInteger(msg.option) && msg.option >= 0 && msg.option < p.options.length)) return { error: 'Unknown option.' };
    const { [me.name]: was, ...votes } = p.votes ?? {};
    if (msg.option !== null && msg.option !== was) {
      if (Object.keys(votes).length >= POLL.VOTERS) return { error: 'That poll is full.' };
      votes[me.name] = msg.option;
    }
    return { entry: { ...m, poll: { ...p, votes } } };
  }
  if (msg.t === 'edit') {
    if (m.poll) return { error: "A poll can't be edited." };
    if (m.file) return { error: "A file can't be edited. Delete it instead." }; // its 📎 line names the stored file
    if (m.fwd) return { error: "A forwarded message can't be edited. Delete it instead." }; // its label says who wrote it
    if (!ownMessage(m, me)) return { error: 'You can only edit your own messages.' };
    if (typeof msg.text !== 'string' || !msg.text.trim()) return { error: 'An edit needs some text. Delete the message instead.' };
    return { entry: { ...m, text: baby ? babyTalk(msg.text.slice(0, TEXT_MAX), baby) : msg.text.slice(0, TEXT_MAX), edited: true } };
  }
  if (msg.t === 'delete') {
    if (!ownMessage(m, me) && !me.admin) return { error: 'You can only delete your own messages.' };
    // a riff's audio or a stored chat file goes with it, and a file kept in the room's Drive to its trash (the room server)
    return { entry: { id: m.id, channel: m.channel, deleted: true }, freed: m.riff ? [m.riff.blob] : m.file ? [m.file.blob] : [], ...(m.drive && { trash: m.drive }) };
  }
  if (!msg.pinned) return { entry: { ...m, pinned: false } };
  if (!m.pinned && pins() >= MAX_PINS) return { error: `A channel can have ${MAX_PINS} pinned messages. Unpin one first.` };
  return { entry: { ...m, pinned: true } };
}

// "#Movie Night" -> "movie-night"; null when it can't be a channel name
const channelName = (s) => {
  const n = str(s).trim().toLowerCase().replace(/^#/, '').replace(/\s+/g, '-');
  return /^[a-z0-9][a-z0-9_-]{0,23}$/.test(n) ? n : null;
};

// An admin request ({ t: 'admin', do, id?, name?, password? }): the error to send back, or null if it may go ahead.
// target: the member msg.id names, if they are in the room.
function adminError(me, msg, target) {
  if (!me.admin) return 'Only room admins can do that.';
  if (['kick', 'ban', 'admin', 'unadmin', 'disconnect'].includes(msg.do)) {
    if (!target) return "They aren't in the room.";
    if (target.id === me.id && msg.do !== 'unadmin') return "You can't do that to yourself.";
    if ((msg.do === 'kick' || msg.do === 'ban') && target.admin) return "Admins can't be removed. Take away their admin first.";
  }
  return null;
}

// { t: 'admin', do: 'open', open } (#483): what everyone hears when an admin lets anyone in without the password, or stops
const openNotice = (me, open) => (open ? `${me.name} let anyone join without the password.` : `${me.name} turned the room password back on: new joins need it.`);

// /newchannel, /deletechannel (text) and /newvoice, /deletevoice: { channels, name } with the new list, or { error }.
function channelChange(channels, msg) {
  const voice = /voice$/.test(msg.do),
    tag = voice ? '🔊 ' : '#',
    max = voice ? MAX_VOICE : MAX_CHANNELS,
    kind = voice ? 'voice channel' : 'channel';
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

// { t: 'admin', do: 'renamechannel'|'renamevoice', name, to } (#667): { from, to, channels } with that one renamed in its
// place, {} when `to` is its name already, or { error }.
function renameChange(channels, msg) {
  const tag = msg.do === 'renamevoice' ? '🔊 ' : '#';
  const from = channelName(msg.name),
    to = channelName(msg.to);
  if (!channels.includes(from)) return { error: `There's no ${tag}${from ?? str(msg.name).slice(0, 24)}.` };
  if (!to) return { error: 'A channel name is letters, numbers, - or _, up to 24.' };
  if (to === from) return {};
  if (channels.includes(to)) return { error: `${tag}${to} already exists.` };
  return { from, to, channels: channels.map((c) => (c === from ? to : c)) };
}

// Channel topics (admins: { t: 'admin', do: 'topic', name, text }): plain text up to TOPIC_MAX, '' clears. { name, text,
// topics } as they are now (channel -> text, only channels with one), or { error }. Older apps ignore `topics`.
const TOPIC_MAX = 200;
function topicChange(channels, topics, msg) {
  const name = channelName(msg.name);
  if (!channels.includes(name)) return { error: `There's no #${name ?? str(msg.name).slice(0, 24)}.` };
  const { [name]: _, ...rest } = topics ?? {};
  const text = plain(msg.text, TOPIC_MAX);
  return { name, text, topics: text ? { ...rest, [name]: text } : rest };
}
// the topics of the channels that still exist (a deleted channel's goes)
const topicsOf = (channels, topics) => Object.fromEntries(Object.entries(topics ?? {}).filter(([c]) => channels.includes(c)));

// A name (join and rename): cleaned like other text (no newlines or right-to-left overrides), up to 32 characters; ''
// when there's nothing left.
const nameFrom = (s) => plain(s, 32);
// { t: 'rename', name } (name already through nameFrom): the error to send back, or null. A rename can't take the name of
// someone here (case aside): apps save each person's volume by name, and /kick picks a person by name.
function renameError(me, name, members) {
  if (!name) return 'A name needs at least one character.';
  if (name === me.name) return "That's already your name.";
  if (members.some((m) => m.id !== me.id && m.name.toLowerCase() === name.toLowerCase())) return `Someone here is already called ${name}.`;
  return null;
}
// A join's name (through nameFrom, or 'anon') among the members here, checked like a rename: null when free; { error }
// when someone else has it; { ghost } when it is this install's own older socket (keys: the joiner's byKey and byKeys,
// so also across a sign-in that replaced the ownerKey; a reload or relaunch before the room saw that socket close), or
// one from the same address (ip: its lockout key; a sign-out wipes the ownerKey, and a dead socket may linger unseen),
// which gives way: at worst the one replaced comes back by its resume, two of one name as before names were checked.
// A seamless reconnect (a valid resume) keeps the name it still has here; any other is checked (room-core.ts clash).
function joinName(name, members, keys, ip) {
  const m = members.find((x) => x.name.toLowerCase() === name.toLowerCase());
  const mine = m && ((ip && m.ip === ip) || [m.byKey, ...(m.byKeys ?? [])].some((k) => k && keys.includes(k)));
  return !m ? null : mine ? { ghost: m } : { error: `Someone here is already called ${name}.` };
}

// A direct message ({ t: 'dm', to, text }) to the member `to`: what both of them get, or null. Never stored.
const dmEntry = (msg, me, to) =>
  to.id !== me.id && typeof msg.text === 'string' && msg.text.trim() ? { from: me.id, to: to.id, name: me.name, text: msg.text.trim().slice(0, TEXT_MAX), ts: Date.now(), ...preview(msg) } : null;

// A forward ({ t: 'forward', channel, src: { channel, id } }, or a dm with src): a new message made from the stored source
// message m (the server looked it up in a channel the sender sees, never from what the sender claims). The text is the
// original's; fwd says who wrote it, where and when (a forward of a forward keeps the first author). A riff goes by
// reference to the same blob (no audio copied; the blob is freed only when no message lists it); a file can't (its
// sender serves it); a DM, never stored, carries the riff's text only. `to`: a channel name, or the DM's member.
// { entry } or { error }.
function forwardEntry(m, me, to, now = Date.now()) {
  if (!m || m.deleted || m.system) return { error: 'That message is gone.' };
  if (/\[file:[\w-]+\]/.test(m.text)) return { error: "Files can't be forwarded." };
  const fwd = m.fwd ?? { name: m.name, channel: m.channel, ts: m.ts };
  if (typeof to !== 'string') {
    const entry = dmEntry({ text: m.text }, me, to);
    return entry ? { entry: { ...entry, fwd } } : { error: "You can't forward to yourself." };
  }
  return { entry: { channel: to, from: me.id, name: me.name, text: m.text, ts: now, fwd, ...byKeyOf(me), ...(m.riff && { riff: m.riff }) } }; // byKey: like chatEntry, so you can delete your own forward after a restart
}

// Per-address limits (a stranger can open many sockets): n per ms. limited() counts one and returns the error, or null.
const LIMITS: Record<string, any> = {
  message: { n: 10, ms: 2000, error: 'Slow down: too many messages at once.' }, // DMs; chat on the room server (each its own count)
  rename: { n: 1, ms: 5000, error: 'Wait a few seconds before changing your name again.' },
  change: { n: 10, ms: 2000, error: 'Slow down: too many changes at once.' }, // reactions, edits, deletes, pins
  stickerGet: { n: 120, ms: 60000 }, // room sticker pictures asked for (#623): 30 a room, each up to 350 kB out
  emoji: { n: 5, ms: 10000, error: 'Slow down: too many emoji changes at once.' }, // room emoji: each is a write of the whole list
  channelRename: { n: 5, ms: 10000, error: 'Slow down: too many changes at once.' }, // a rename rewrites up to a channel's whole history
  roomLook: { n: 5, ms: 10000, error: 'Slow down: too many changes at once.' }, // the room's name and picture: a write and a broadcast of up to 64 KB
  state: { n: 30, ms: 10000, error: 'Slow down: too many changes at once.' }, // room server: voice, the clip buffer, status, Mute and Deafen
  // opening a song, per member: each open reads its chat's history (~220 rows; the free plan counts rows read a day)
  open: { n: 10, ms: 60000, error: 'too many' }, // never said: the song still comes, its chat as {t:'jamChat', rationed: true} (no history)
  // relayed WebRTC signals, dropped without a word: trickled ICE candidates come in bursts (dozens a call, a call per
  // member at once), so this only stops a runaway client
  signal: { n: 1000, ms: 10000, error: 'too many' },
  // joins per address and room (host.ts: not loopback); a member's seamless reconnect (a valid resume) isn't counted.
  // shortcut: per room, so a script spraying room names isn't bounded; upgrade: a per-address limit in the Worker before
  // routing (e.g. the Workers Rate Limiting binding, if the free plan has it)
  join: { n: 10, ms: 60000, error: 'Too many joins from your address. Wait a minute, then try again.' },
  // room server, per room on top of the per-address ones: GIF, sound and chat searches, each its own count (KLIPY's key
  // allows ~100 searches an hour in all; a chat search reads rows, which the free plan counts).
  // shortcut: in memory, so a room that sleeps between searches forgets it; store it in `fails` like accounts' rations
  // if KLIPY's quota is ever hit
  roomSearch: { n: 60, ms: 3600000, error: 'This room has searched a lot this hour. Try again later.' },
  // per address: GIF and sound searches (room server; each may be a KLIPY or MyInstants call), soundboard edits (room
  // server: each a write), board sounds played; profile pictures and profiles (each a write on the room server, a
  // broadcast of up to 40 KB on both), dropped without a word
  gifs: { n: 10, ms: 60000, error: 'Slow down a little: too many GIF searches this minute.' },
  sounds: { n: 10, ms: 60000, error: 'Slow down a little: too many sound searches this minute.' },
  board: { n: 5, ms: 10000, error: 'Slow down: too many soundboard changes at once.' },
  sound: { n: 1, ms: 2000, error: 'Wait a moment between sounds.' },
  avatar: { n: 1, ms: 2000, error: 'too many' },
  profile: { n: 1, ms: 2000, error: 'too many' } // a member's first is free (its join wrote too), so housemates joining together both show
};
// Accounts (server/accounts.ts), new accounts a day: n per address, all in all (fails rows, not limited())
LIMITS.signup = { n: 5, all: 200, ms: 864e5, error: 'Too many new accounts from here today. Try again tomorrow.' };
// Both servers: a socket message's most (bigger closes the socket), how long a socket may wait before joining, the newest
// resume secrets kept, wrong passwords before a lockout and its length
const MESSAGE_MAX = 256 * 1024;
const JOIN_WAIT_MS = 10000;
const RESUMES = 500;
const LOCKOUT = { tries: 5, ms: 60000 };
// Who a request comes from, for lockouts, bans and every per-address limit: the address, or for a global IPv6 address
// (2000::/3) its /64 network. One home or phone line gets a whole /64 (2^64 addresses), so locking out single IPv6
// addresses would allow endless guesses. Node reports IPv4 on a dual-stack socket as ::ffff:1.2.3.4: that is the IPv4
// address (else every IPv4 friend would share one /64). Other IPv6 (Tailscale's fd7a:115c:a1e0::/48 ULA, link-local,
// loopback) is per address: one network there is many people, each with an address of their own.
function lockoutKey(ip) {
  ip = String(ip)
    .toLowerCase()
    .replace(/^::ffff:(?=\d+\.\d+\.\d+\.\d+$)/, '');
  if (!ip.includes(':') || (parseInt(ip, 16) & 0xe000) !== 0x2000) return ip; // NaN (a leading ::) & … is 0: not global
  const [head, tail] = ip.split('::');
  const h = head ? head.split(':') : [],
    t = tail ? tail.split(':') : [];
  const groups = tail === undefined ? h : [...h, ...Array(Math.max(0, 8 - h.length - t.length)).fill('0'), ...t];
  return `${groups
    .slice(0, 4)
    .map((g) => (parseInt(g, 16) || 0).toString(16))
    .join(':')}::/64`;
}
// Past this many keys a limited() map drops its stalest (the expired first), so a flood of addresses can't grow it for ever.
// shortcut: past LIMIT_KEYS live keys the stalest lose their count; fine while a room sees far fewer addresses.
const LIMIT_KEYS = 5000;
function limited(times, key, { n, ms, error }) {
  const now = Date.now();
  const recent = (times.get(key) ?? []).filter((t) => now - t < ms);
  if (recent.length >= n) return error;
  times.delete(key); // re-inserted last: the Map's order is how recently each key counted
  times.set(key, [...recent, now]);
  if (times.size > LIMIT_KEYS)
    for (const [k, t] of times) {
      if (times.size <= LIMIT_KEYS * 0.8 && now - t.at(-1) < ms) break;
      times.delete(k);
    }
  return null;
}

// The history a welcome sends ({ channel: messages, oldest first }) within WELCOME_MAX: whole when it fits; else the
// smaller channels go whole and the rest share what's left, each newest first, an older message's preview left out once
// it doesn't fit, then the older messages.
function fitHistory(history) {
  const sizes = Object.entries(history)
    .map(([c, msgs]): [string, number] => [c, JSON.stringify(msgs).length])
    .sort((a, b) => a[1] - b[1]);
  const out = {};
  let left = WELCOME_MAX;
  sizes.forEach(([c, size], i) => {
    const share = left / (sizes.length - i);
    out[c] = size <= share ? history[c] : fitChannel(history[c], share);
    left -= size <= share ? size : share;
  });
  return Object.fromEntries(Object.keys(history).map((c) => [c, out[c]])); // the channels' own order
}
// What a member gets of stored history ({ channel: messages }): fitHistory of it without byKeys, and mine: the ids of
// their own messages in it (ownMessage), so the app offers Edit and Delete on them after a restart.
const historyFor = (history: Record<string, any>, me) => ({
  history: fitHistory(Object.fromEntries(Object.entries(history).map(([c, msgs]) => [c, msgs.map(shown)]))),
  mine: Object.values(history)
    .flat()
    .filter((m) => ownMessage(m, me))
    .map((m) => m.id)
});
function fitChannel(msgs, budget) {
  const out = [];
  let left = budget;
  for (let i = msgs.length - 1; i >= 0; i--) {
    let m = msgs[i],
      size = JSON.stringify(m).length;
    if (size > left && m.image) {
      const { image, w, h, ...rest } = m;
      m = rest;
      size = JSON.stringify(m).length;
    }
    if (size > left) break;
    left -= size;
    out.push(m);
  }
  return out.reverse();
}

// { t: 'voice', joined, channel }: the voice channel the member is in now, or false; undefined for one that doesn't
// exist (ignored). Older apps send joined: true without a channel: the first one. A song's jam voice (renderer/voice.js)
// is `jam:<song id>`, made on demand: taken while that song is in the room (songIds), never stored in voiceChannels (a
// channel name has no ':', so it can't clash; MAX_VOICE and /newvoice are untouched).
const isJamVoice = (v) => typeof v === 'string' && v.startsWith('jam:');
const voiceOf = (msg, voiceChannels, songIds = []) =>
  !msg.joined
    ? false
    : msg.channel === undefined
      ? voiceChannels[0]
      : voiceChannels.includes(msg.channel) || (isJamVoice(msg.channel) && songIds.includes(msg.channel.slice(4)))
        ? msg.channel
        : undefined;
// A song's own text chat (renderer/chat.js "song chat") has the same name, `jam:<song id>`: a channel while that song is in
// the room, never in `channels` (the welcome, channelChange). The channels a message to c may go to: the room's, plus c
// when it is a live song's chat. Its history comes when the song is opened ({t:'jamChat'}), never in the welcome.
const chatChannels = (channels, c, songIds) => (isJamVoice(c) && songIds.includes(c.slice(4)) ? [...channels, c] : channels);

export {
  TOPIC_MAX,
  topicChange,
  topicsOf,
  POLL,
  pollOf,
  pollText,
  REACTIONS,
  REACTION_KINDS,
  reactionOk,
  CHANNELS,
  VOICE_CHANNELS,
  voiceOf,
  isJamVoice,
  chatChannels,
  KEEP,
  SEND,
  PIC_KEEP,
  avatarOf,
  NAME_COLORS,
  NAME_FONTS,
  profileOf,
  isChat,
  chatEntry,
  adminError,
  openNotice,
  channelChange,
  renameChange,
  isMessageChange,
  messageChange,
  LIMITS,
  LIMIT_KEYS,
  nameFrom,
  renameError,
  dmEntry,
  nonceOf,
  forwardEntry,
  limited,
  WELCOME_MAX,
  fitHistory,
  shown,
  historyFor,
  MESSAGE_MAX,
  JOIN_WAIT_MS,
  RESUMES,
  LOCKOUT,
  lockoutKey,
  joinName,
  plain,
  str
};

// ---------- soundboard: MyInstants sounds; each friend's app plays the MP3 straight from myinstants.com (we host none)
const MYINSTANTS = 'https://www.myinstants.com';
const SOUND_URL = /^https:\/\/www\.myinstants\.com\/media\/sounds\/[\w.%-]{1,200}\.mp3$/; // capped: the board goes out in every welcome
const BOARD_MAX = 48;
const SOUND_RESULTS = 36; // one MyInstants page
// { name, url } with a MyInstants sound URL and a 1–40 character name, or null
function soundOf(s) {
  const name = plain(s?.name, 40); // never String(): {toString: 1} throws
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
  return cp <= 0x10ffff ? String.fromCodePoint(cp) : ({ amp: '&', quot: '"', apos: "'", lt: '<', gt: '>' }[name] ?? m);
};
// A MyInstants search page -> [{ name, url }]. Each result is a div.instant with onclick="play('/media/sounds/x.mp3', …)"
// and its title in a.instant-link. Only sound paths make a URL, and we build it, so the page can't point elsewhere.
function parseSounds(html) {
  const results = [];
  for (const chunk of String(html).split('class="instant"').slice(1)) {
    const path = /play\('([^']*)'/.exec(chunk)?.[1] ?? '';
    const title = /class="instant-link[^"]*"[^>]*>([^<]*)</.exec(chunk)?.[1] ?? '';
    const name = title
      .replace(/&(?:#(\d+)|#x([\da-f]+)|(\w+));/gi, entity)
      .replace(/\s+/g, ' ')
      .trim()
      .slice(0, 40); // as soundOf keeps it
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
    res = await fetch(url, {
      headers: { 'User-Agent': 'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0 Safari/537.36' },
      signal: AbortSignal.timeout(8000)
    });
  } catch {
    return { error: 'MyInstants is not answering. Try again.' };
  }
  if (res.status === 404) return { results: [] }; // MyInstants' answer to a search with no results
  if (!res.ok) return { error: `Sound search failed (${res.status}).` };
  return { results: parseSounds(await res.text().catch(() => '')) };
}
export { soundOf, boardChange, parseSounds, searchSounds };

// ---------- room emoji (#288): small pictures admins add; anyone uses them as :name: in messages and reactions. Every
// welcome carries them all (≤ 50 × 8 KB). The app makes each on a canvas (renderer/admin.js emojiFrom: a PNG ≤ 64 px).
const EMOJI_MAX = 50; // per room
const EMOJI_PIC_MAX = 8192; // characters of its data: URL; renderer/admin.js has the same
const EMOJI_PIC = /^data:image\/(?:png;base64,iVBORw0KGgo|gif;base64,R0lGOD)[A-Za-z0-9+/]*={0,2}$/; // a PNG's or a GIF's own first bytes
// { name, pic } with a 2–32 character name (a-z 0-9 _) and a small PNG or GIF data: URL, or null. Shown only with <img>.
const emojiOf = (e) =>
  typeof e?.name === 'string' && /^[a-z0-9_]{2,32}$/.test(e.name) && typeof e.pic === 'string' && e.pic.length <= EMOJI_PIC_MAX && EMOJI_PIC.test(e.pic) ? { name: e.name, pic: e.pic } : null;
// { t: 'emoji', do: 'add'|'remove', name, pic? } by member me (admins only): { emoji } the new list, or { error }
function emojiChange(list, msg, me) {
  if (!me.admin) return { error: 'Only room admins can change the room emoji.' };
  const name = plain(msg.name, 32),
    has = list.some((e) => e.name === name);
  if (msg.do === 'remove') return has ? { emoji: list.filter((e) => e.name !== name) } : { error: `There's no :${name}:.` };
  if (msg.do !== 'add') return { error: 'Unknown emoji change.' };
  const e = emojiOf(msg);
  if (!e) return { error: 'A room emoji is a PNG or GIF up to 8 KB, named with 2–32 letters, numbers or _.' };
  if (has) return { error: `:${name}: already exists.` };
  if (list.length >= EMOJI_MAX) return { error: `A room can have ${EMOJI_MAX} emoji. Remove one first.` };
  return { emoji: [...list, e] };
}
export { EMOJI_MAX, EMOJI_PIC_MAX, emojiOf, emojiChange };

// ---------- a room's display name and picture (#621, #622), set by admins. The address stays the room's id.
const ROOM_NAME_MAX = 40; // characters
const ROOM_PIC_MAX = 65536; // characters of its data: URL (a PNG or GIF, as a room emoji's)
// { t: 'admin', do: 'roomname', name } ('' clears): { name } cleaned, or { error }
const roomNameChange = (msg) => (typeof msg.name === 'string' ? { name: plain(msg.name, ROOM_NAME_MAX) } : { error: 'A room name is up to 40 characters.' });
// { t: 'admin', do: 'roompic', pic } (null removes): { pic } ('' none), or { error }
const roomPicChange = (msg) =>
  msg.pic === null || (typeof msg.pic === 'string' && msg.pic.length <= ROOM_PIC_MAX && EMOJI_PIC.test(msg.pic))
    ? { pic: msg.pic ?? '' }
    : { error: 'A room picture is a PNG or GIF up to 64 KB.' };
export { ROOM_NAME_MAX, ROOM_PIC_MAX, roomNameChange, roomPicChange };

// ---------- /ee (admins): extra phrases for the surprise in renderer/beth.ts (.claude/notes/chat.md). One list per room,
// in every welcome and to everyone on a change ({ t: 'ee', ee }), so each app matches live messages itself.
import { eeNorm, squeeze } from '../renderer/beth.ts';
const EE_MAX = 20;
LIMITS.ee = { n: 5, ms: 10000, error: 'Slow down: too many changes at once.' }; // per address: each is a write
// { t: 'admin', do: 'ee', op: 'add'|'remove', phrase } (adminError has checked the admin): { ee, text } the new list and
// what the admin is told, or { error }
function eeChange(list, msg) {
  if (msg.op !== 'add' && msg.op !== 'remove') return { error: 'Unknown command.' };
  const p = typeof msg.phrase === 'string' && msg.phrase.length <= 200 ? eeNorm(msg.phrase) : '';
  // squeezed as the matcher does: "aa" would be "a", in nearly every message
  if (squeeze(p).length < 2 || p.length > 60) return { error: 'A phrase is 2–60 letters, numbers and spaces.' };
  const has = list.includes(p);
  if (msg.op === 'remove') return has ? { ee: list.filter((x) => x !== p), text: `Removed "${p}".` } : { error: `"${p}" isn't on the list.` };
  if (has) return { error: `"${p}" is already on the list.` };
  if (list.length >= EE_MAX) return { error: `A room can have ${EE_MAX} phrases. Remove one first.` };
  return { ee: [...list, p], text: `Added "${p}".` };
}
// a stored list (chat.json "!ee" on host.ts): its phrases as eeChange keeps them, junk dropped
const eeOf = (list) => (Array.isArray(list) ? list.filter((p) => typeof p === 'string' && p === eeNorm(p) && p.length >= 2 && p.length <= 60).slice(0, EE_MAX) : []);
export { EE_MAX, eeChange, eeOf };

// ---------- magic words (#721; renderer/magic.ts): the room's { off, custom } is for admins only ({ t: 'magic', magic }
// when one asks and to every admin on a change); everyone gets only the markers magicFx puts on a new chat message.
// Separate from /ee, which stays as it is.
import { MAGIC, MAGIC_STYLES, MAGIC_SOUNDS } from '../renderer/magic.ts';
const MAGIC_MAX = 50;
const MAGIC_IDS = MAGIC.map((m) => m.id);
LIMITS.magic = { n: 10, ms: 10000, error: 'Slow down: too many changes at once.' }; // per address: each is a write
// a custom word { word, style, emoji, sound?, on? } as kept, or null: the word cleaned like /ee's phrases (eeNorm), one
// to three emoji, a style and sound from magic.ts's lists
function magicWordOf(c) {
  if (!c || typeof c !== 'object') return null;
  const word = typeof c.word === 'string' && c.word.length <= 200 ? eeNorm(c.word) : '';
  const emoji = Array.isArray(c.emoji) && c.emoji.length <= 3 && c.emoji.every(reactionOk) ? [...new Set(c.emoji)] : [];
  if (squeeze(word).length < 2 || word.length > 40 || !emoji.length || !MAGIC_STYLES.some(([s]) => s === c.style)) return null;
  return { word, style: c.style, emoji, sound: MAGIC_SOUNDS.some(([s]) => s === c.sound) ? c.sound : '', on: c.on !== false };
}
// a stored value (or none) as magicChange keeps it, junk dropped
function magicOf(v) {
  const off = Array.isArray(v?.off) ? [...new Set(v.off.filter((id) => MAGIC_IDS.includes(id)))] : [];
  const custom = [];
  for (const c of Array.isArray(v?.custom) ? v.custom : []) {
    const w = magicWordOf(c);
    if (w && custom.length < MAGIC_MAX && !custom.some((x) => x.word === w.word)) custom.push(w);
  }
  return { off, custom };
}
// { t: 'admin', do: 'magic', op, … } (adminError has checked the admin; 'get' is the servers'): { magic } or { error }.
// toggle { id (a built-in) or word (a custom one), on }; all { on }; save { was? (editing), word, style, emoji, sound };
// remove { word }
function magicChange({ off, custom }, msg) {
  const on = msg.on === true;
  const named = (w) => (typeof w === 'string' && w.length <= 200 ? custom.find((c) => c.word === eeNorm(w)) : undefined);
  if (msg.op === 'all') return { magic: { off: on ? [] : [...MAGIC_IDS], custom: custom.map((c) => ({ ...c, on })) } };
  if (msg.op === 'toggle' && MAGIC_IDS.includes(msg.id)) return { magic: { off: on ? off.filter((x) => x !== msg.id) : [...new Set([...off, msg.id])], custom } };
  if (msg.op === 'toggle' || msg.op === 'remove') {
    const c = named(msg.word);
    if (!c) return { error: 'That magic word is gone.' };
    return { magic: { off, custom: msg.op === 'remove' ? custom.filter((x) => x !== c) : custom.map((x) => (x === c ? { ...x, on } : x)) } };
  }
  if (msg.op !== 'save') return { error: 'Unknown magic word change.' };
  const w = magicWordOf({ ...msg, on: true });
  if (!w) return { error: 'A magic word is 2–40 letters, numbers and spaces, with a style and one to three emoji.' };
  const old = msg.was === undefined ? undefined : named(msg.was);
  if (msg.was !== undefined && !old) return { error: 'That magic word is gone.' };
  if (custom.some((c) => c.word === w.word && c !== old)) return { error: `"${w.word}" is already a magic word.` };
  if (!old && custom.length >= MAGIC_MAX) return { error: `A room can have ${MAGIC_MAX} magic words. Delete one first.` };
  return { magic: { off, custom: old ? custom.map((c) => (c === old ? { ...w, on: old.on } : c)) : [...custom, w] } };
}
// The effects a new chat message (as typed) sets off: at most 3 markers, the room's own words first. Never the words.
function magicFx(text, { off, custom }) {
  if (typeof text !== 'string') return [];
  text = text.slice(0, TEXT_MAX);
  const t = custom.some((c) => c.on) && ` ${squeeze(eeNorm(text))} `; // as eeHit matches
  const out = custom.filter((c) => c.on && t.includes(` ${squeeze(c.word)} `)).map(({ style, emoji, sound }) => ({ style, emoji, ...(sound && { sound }) }));
  for (const m of MAGIC) if (out.length < 3 && !off.includes(m.id) && m.re.test(text)) out.push({ id: m.id });
  return out.slice(0, 3);
}
export { MAGIC_MAX, magicOf, magicChange, magicFx };

// "bob is typing…": { t: 'typing', channel } is relayed to the others as { t: 'typing', id, channel }, never stored.
// The app sends one every 3 s while typing; the relay passes at most one per member per TYPING_GAP.
const TYPING_GAP = 2000;
LIMITS.typing = { n: 1, ms: TYPING_GAP, error: 'too many' }; // per member, dropped without a word
const isTyping = (msg, channels) => msg.t === 'typing' && channels.includes(msg.channel);

// Message search ({ t: 'search', q }): the query to look for, or null (too short). Answered with
// { t: 'search', q, results: [searchHit, ...] } (newest first, at most SEARCH_MAX) or { t: 'search', q, error }.
const SEARCH_MAX = 50;
const SEARCH_PER_MINUTE = 10; // per address, on the room server: each search reads rows
LIMITS.search = { n: SEARCH_PER_MINUTE, ms: 60000, error: 'Slow down a little: too many searches this minute.' }; // chat search
const searchQuery = (q) => {
  const s = plain(q, 100);
  return s.length >= 2 ? s : null;
};
// Filters (renderer/alerts.ts `searchFilters` parses the box): from (a name), in (a channel), has (SEARCH_HAS), before/after (ms
// timestamps, exclusive). searchSpec validates a whole message: { q, from?, in?, has?, before?, after? } or null; q may be ''
// when a filter is there. searchMatch is the same test for host.ts and the room server (which filters the rest in SQL).
const SEARCH_HAS = ['link', 'file', 'image', 'riff'];
const searchSpec = (msg) => {
  const q = searchQuery(msg?.q) ?? '';
  const str = (v, n) => (typeof v === 'string' && v.trim() && v.length <= n ? v.trim() : undefined);
  const ts = (v) => (Number.isFinite(v) && v >= 0 && v < 8.64e15 ? Math.floor(v) : undefined);
  const spec = { q, from: str(msg?.from, 40), in: str(msg?.in, 50), has: SEARCH_HAS.includes(msg?.has) ? msg.has : undefined, before: ts(msg?.before), after: ts(msg?.after) };
  for (const k of Object.keys(spec)) if (spec[k] === undefined) delete spec[k];
  return q || Object.keys(spec).length > 1 ? spec : null;
};
const IMAGE_EXT = /\.(png|jpe?g|gif|webp|avif)/i;
const searchMatch = (s, e) =>
  !e.deleted &&
  !e.system &&
  typeof e.text === 'string' &&
  (!s.q || e.text.toLowerCase().includes(s.q.toLowerCase())) &&
  (!s.from || e.name?.toLowerCase() === s.from.toLowerCase()) &&
  (!s.in || e.channel.toLowerCase() === s.in.toLowerCase()) &&
  (!s.before || e.ts < s.before) &&
  (!s.after || e.ts > s.after) &&
  (!s.has || { link: () => /https?:\/\//i.test(e.text), file: () => e.text.includes('[file:'), image: () => !!e.image || IMAGE_EXT.test(e.text), riff: () => !!e.riff }[s.has]());
const searchHit = ({ channel, name, text, ts }: any) => ({ channel, name, text, ts }); // no picture: results stay small

export { TYPING_GAP, isTyping, SEARCH_MAX, SEARCH_PER_MINUTE, searchQuery, searchSpec, searchMatch, SEARCH_HAS, searchHit };

// ---------- jam room (renderer/jam.js): a shared, stripped-down DAW timeline per song. Both servers keep the songs
// (worker: the jam_songs table; host.ts: "!jam" in chat.json) and the audio (worker: 1 MB rows of jam_chunks; host.ts:
// files in a jam folder). These helpers decide every change; the servers only store what they return.
// A song: { id, name, bpm, beats, by, ts, changed, next, tracks: [track], key? (display only), countIn? (0-2 bars),
// loop? ({ from, to } in bars from 0, the default loop), editors? ('creator': only its maker and admins record and edit) }
// a track: { id, name, by, gain (0-2), pan (-1..1), stereo, mute, color? (0-11), eq?, clips: [clip] }; eq: a browser strip's
// EQ (renderer/presets.ts eqOf: { low, mid, freq, high, hp }), kept only while off flat
// a clip: { id, blob, ext, by, size, ts, start, in, length, lanes?, lane?, gain?, fadeIn?, fadeOut?, comp?, end?, drive? }:
// positions in 48 kHz samples (pf-host's); the clip plays its file from `in` for `length` at timeline `start` (the window:
// older apps play only that). A loop take has `lanes` (each pass: {start, in, length}, one file); `lane` is the pass the
// window plays (picking one keeps a trimmed window). A take recorded over a clip goes into it (Logic's take folder,
// intoFolder): then every lane carries its own file (blob, ext, size, by, byKey?, drive?) and the window's blob, ext,
// size and drive are the playing lane's (so older apps play the right file). gain: linear 0-4 (1); fadeIn/fadeOut: linear, in samples, together no
// longer than the clip; comp: [{lane, from}] plays lanes from `from` (relative to the clip's start) to the next one's.
// end: how far into the file the clip may play (endOf). Split clips share one blob: it is freed when no clip plays it.
// dry: { key } (#512, mix mode #474): the take before its rack or noise suppression, kept on its recorder's computer
// (desktop/jam-files.js userData/dry/<key>.<ext>); key is the take id main made (a uuid). It comes with the upload, goes
// with its file (a split copies it, a take folder's lane carries its own). It stays off the server, and out of the caps,
// until its maker uploads it by hand (`dry`, #476): then every clip and lane with that key has dry: { key, blob, ext, size,
// by, drive? }, a file like any other (filesOf: counted once, against its maker, freed with the last clip that names it).
// by: a member name, shown; byKey: the SHA-256 (hex) of its maker's ownerKey (ownerKeyOf),
// on songs, tracks and clips made since; it decides who may delete (items without one fall back to the name). Apps never
// get it: jamSongFor.
// The record locks (idea from the haxnz-commits/ping-floyd fork's track-locks): each recorder's socket holds jamLock
// {song, tracks, takes, since}: tracks = the existing tracks the take lands on (the armed one), takes = how many takes it
// records (each lands on a new track but the one on the armed track). While it's held nobody else may touch those
// tracks' takes or delete them, change the song's tempo or meter (the grid under the take) or delete the song, and the
// tracks, takes and pieces the take will add are kept free for it (others' adds count them). Everything else stays open:
// other tracks, any track's mix, other songs, uploads, recording other tracks. tracks absent (an app from before track
// locks): the whole song. A lock goes with the recorder's socket (leave, disconnect, kick), or after LOCK_MS.
// A room with a linked Google Drive (server/drive.ts) keeps its audio there: clips with drive: true (blob = the Drive file
// id), up to DRIVE_MAX each, outside the room's caps but in the Drive's own (DRIVE_ROOM_MAX); deleting them trashes the file.
// The room's own storage (no Drive), the owner's defaults (pending their answer: change them here): FILE_MAX a file,
// ROOM_MAX a room (the free plan has 5 GB of Durable Object storage for the whole account), MEMBER_MAX per name, per room.
const JAM: Record<string, any> = {
  VOICE_GAP_MS: 10 * 60000, // one "started jamming" line a song (#637); apps ration their alert the same (pf-proto)
  FILE_MAX: 50 * 2 ** 20,
  ROOM_MAX: 200 * 2 ** 20,
  MEMBER_MAX: 100 * 2 ** 20,
  RATE: 48000,
  SONGS: 20,
  TRACKS: 16,
  CLIPS: 128,
  LANES: 32,
  CHUNK: 2 ** 20,
  LOCK_MS: 30 * 60000,
  EXTS: ['flac', 'wav', 'mp3', 'ogg', 'aif', 'aiff'],
  GAIN_MAX: 4,
  COMP: 32,
  COLORS: 12,
  SEGMENTS: 512, // a clip's gain, a comp's pieces, track colors, pieces a song plays (pf-host's)
  DRIVE_MAX: 2 ** 30, // a Drive file: an hour's take in 24-bit stereo FLAC is ~600 MB
  // the room's Drive (the admin's own; Google gives 15 GB free): its takes and kept chat files, a member half (as ROOM_MAX/MEMBER_MAX)
  DRIVE_ROOM_MAX: 10 * 2 ** 30,
  // upload tickets: one use each, up to TICKETS open per member (back-to-back takes); a Drive upload may take a while
  TICKETS: 4,
  TICKET_MS: 5 * 60000,
  DRIVE_TICKET_MS: 24 * 3600000,
  // per address (its lockout key) across every room, in the room server's account-wide ledger (worker.js reserve): bytes
  // its open tickets may hold, and bytes its tickets may ask for in a day (not given back), so no one address fills it
  ADDR_HELD: 100 * 2 ** 20,
  ADDR_DAY: 2 ** 30,
  // instrument tracks (MIDI): notes a region and a song hold (every edit rewrites and broadcasts the whole song, and every
  // jam message parses all of them: a region's edit stays ~100 KB, under the 256 KB message), ticks a beat, the built-in
  // sounds (pf-host's PfSynth), a bounce's tail and pre-roll (samples)
  NOTES: 4096,
  SONG_NOTES: 8192,
  PPQ: 480,
  SOUNDS: ['keys', 'bass', 'pad', 'drums'],
  TAIL_MAX: 10 * 48000,
  PRE_MAX: 2 * 48000
};
// The app's ownerKey (in join): a random string it makes once per install; null when it isn't one. The servers keep only
// its SHA-256 (hex), as the member's byKey.
const ownerKeyOf = (k) => (typeof k === 'string' && /^[\w-]{22,64}$/.test(k) ? k : null);
const byKeyOf = (me) => (me.byKey ? { byKey: me.byKey } : {});
// An install's earlier ownerKeys (≤ 2, localStorage.ownerKeysOld): an account's ownerKey replaced them, and what they made
// stays this member's (their SHA-256s are the member's byKeys)
const ownerKeysOf = (a) => (Array.isArray(a) ? [...new Set(a.map(ownerKeyOf).filter(Boolean))].slice(0, 2) : []);
const myKey = (x, me) => x.byKey === me.byKey || !!me.byKeys?.includes(x.byKey);
const HOUR = JAM.RATE * 3600; // the timeline's end
const SONG_TEXT = 4000; // a song's notes, in characters (index.html's #jam-notes maxlength)
const MB = (n) => `${Math.round(n / 2 ** 20)} MB`;
const GB = (n) => `${Math.round(n / 2 ** 30)} GB`;
const jamNum = (v, lo, hi) => (typeof v === 'number' && Number.isFinite(v) ? Math.min(hi, Math.max(lo, v)) : undefined);
const jamInt = (v, lo, hi) => (Number.isInteger(v) && v >= lo && v <= hi ? v : undefined);
// Regions being dragged (#697): { t: 'jamDrag', song, at: [{ track, start, length }] } is relayed to the others who have
// that song open as { t: 'jamDrag', id, song, at }, never stored; no `at` or [] ends it. Anything else in it: dropped.
LIMITS.jamDrag = { n: 10, ms: 1000, error: 'too many' }; // per member, dropped without a word
function dragOf(msg) {
  const at = msg.at ?? [];
  if (typeof msg.song !== 'string' || msg.song.length > 40 || !Array.isArray(at) || at.length > 16) return null;
  const out = at.map((r) => ({ track: jamInt(r?.track, 1, 2 ** 31), start: jamInt(r?.start, 0, HOUR), length: jamInt(r?.length, 1, HOUR) }));
  return out.every((r) => Object.values(r).every((v) => v !== undefined)) ? { song: msg.song, at: out } : null;
}
export { dragOf };
const bpmOf = (v) => (typeof v === 'number' && v >= 30 && v <= 300 ? Math.round(v) : undefined);
const clipsOf = (song) => song.tracks.flatMap((t) => t.clips);
// ---------- instrument tracks: a track with `sound` ({kind: keys|bass|pad|drums}, or a VST3 instrument {kind: 'plugin',
// name, vendor, cid, rt?}); its clips are MIDI regions: notes, a flat array [t, dur, key, vel, …] (t in ticks, JAM.PPQ a
// beat, from the region's start; sorted by t then key), plus a bounce: an ordinary audio file pf-host rendered (blob, ext,
// size, drive?), starting `in` samples (its pre-roll) before the region, playing length + tail (the decay past it), cut at
// `end` (the file's length). v: the notes' version, bumped by every change the bounce must follow; stale: the bounce is
// out of date (or there is none yet). Notes are in ticks so a groove follows the tempo (a BPM change rescales the regions).
// Notes outside [0, length) are kept, hidden (a trim and its undo lose nothing), and never rendered.
const isMidi = (c) => Array.isArray(c?.notes);
const TICKS_MAX = (HOUR * 300) / 6000; // an hour at 300 BPM
const ticksOf = (bpm, samples) => Math.sign(samples) * Math.round((Math.abs(samples) * bpm) / 6000); // samples to ticks (48 kHz, PPQ 480), symmetric: a trim and its undo meet
const notesWhere = (n, ok) => {
  const o = [];
  for (let i = 0; i < n.length; i += 4) if (ok(n[i])) o.push(n[i], n[i + 1], n[i + 2], n[i + 3]);
  return o;
};
const rebase = (n, k) => n.map((x, i) => (i % 4 ? x : x - k)); // tick k becomes 0 (k < 0: later)
const notesIn = (song) => clipsOf(song).reduce((n, c) => n + (c.notes?.length ?? 0) / 4, 0);
// notes an app sent: whole numbers in range, ≤ JAM.NOTES, sorted; undefined when not
function notesOf(v) {
  if (!Array.isArray(v) || v.length % 4 || v.length > JAM.NOTES * 4) return undefined;
  const n = [];
  for (let i = 0; i < v.length; i += 4) {
    const [t, dur, key, vel] = v.slice(i, i + 4);
    if (jamInt(t, -TICKS_MAX, TICKS_MAX) === undefined || jamInt(dur, 1, TICKS_MAX) === undefined || jamInt(key, 0, 127) === undefined || jamInt(vel, 1, 127) === undefined) return undefined;
    n.push([t, dur, key, vel]);
  }
  return n.sort((a, b) => a[0] - b[0] || a[2] - b[2]).flat();
}
const NOTES_BAD = `A region holds up to ${JAM.NOTES} notes: whole ticks, keys 0–127, velocities 1–127.`;
// a track's sound an app sent, or undefined (a plug-in's state only comes with its own upload)
function instrumentOf(s) {
  if (JAM.SOUNDS.includes(s?.kind)) return { kind: s.kind };
  const name = plain(s?.name, 64),
    cid = typeof s?.cid === 'string' && /^[0-9a-f]{1,64}$/i.test(s.cid) ? s.cid : '';
  if (s?.kind !== 'plugin' || !name || !cid) return undefined;
  return { kind: 'plugin', name, vendor: plain(s.vendor, 64), cid, ...(s.rt === true && { rt: true }) };
}
const restale = (c) => (isMidi(c) ? { ...c, v: (c.v ?? 0) + 1, stale: true } : c); // its bounce must follow
// every file a clip plays, one per blob ({blob, drive, size, by, …}: a retake lane's own entry over the window's)
// an uploaded dry take, as a file of its own (by: who uploaded it, whoever's clip names it)
const dryOf = (x) => x.dry?.blob && { blob: x.dry.blob, ext: x.dry.ext, size: x.dry.size, by: x.dry.by, ...(x.dry.drive && { drive: true }) };
const filesOf = (c) => [
  ...new Map(
    [c, ...(c.lanes ?? [])]
      .flatMap((x) => [x, dryOf(x)])
      .filter((x) => x?.blob)
      .map((x) => [x.blob, x])
  ).values()
];
// the stored dry take of key, when someone uploaded it
const dryStored = (songs, key) => jamFiles(songs).find((f) => f.dry?.key === key && f.dry.blob)?.dry;
// every file the room's songs play (the servers: orphaned rows, Drive files the room may stream)
const jamFiles = (songs) => songs.flatMap(clipsOf).flatMap(filesOf);
// what deleting these files (filesOf the deleted clips, or a lane) frees, given the room's songs after the change: blobs
// no clip or lane left in any song plays (split clips and a duplicated song's share one), each once; the
// server deletes the stored ones (freed) and trashes the Drive files (trash)
function freedOf(gone, songs) {
  const used = new Set(jamFiles(songs).map((f) => f.blob));
  const free: any[] = [...new Map(gone.filter((c) => !used.has(c.blob)).map((c) => [c.blob, c])).values()];
  return { freed: free.filter((c) => !c.drive).map((c) => c.blob), trash: free.filter((c) => c.drive).map((c) => c.blob) };
}
// segments a song plays (a comp plays each of its segments as a clip): pf-host takes JAM.SEGMENTS
const segmentsOf = (song) => clipsOf(song).reduce((n, c) => n + (c.comp?.length || 1), 0);
// How far into its file a clip may play. The server never decodes the audio, so this is what it was told at upload:
// the window and every pass (a pass is audio in the file), kept as `end` once the clip is trimmed or split, so a trim
// can grow back. A file shorter than that was announced wrong by its uploader; the player clamps or skips a clip past
// the file's real end. blob: another file of a take folder (only its lanes say how long it is).
const endOf = (c, blob = c.blob) => Math.max(blob === c.blob ? (c.end ?? c.in + c.length) : 0, ...(c.lanes ?? []).filter((l) => (l.blob ?? c.blob) === blob).map((l) => l.in + l.length));
// The clip playing its lane k, or undefined (that pass has nothing in the window). Untrimmed (the window is the playing
// pass): the whole pass, as older apps do; trimmed: the same window over that pass, cut (never shifted: it stays in time)
// to its file. The window plays the lane's file (a retake's own). No comp.
function pickLane(c, k) {
  const l = c.lanes[k],
    was = c.lanes[c.lane],
    blob = l.blob ?? c.blob;
  let n;
  if (!was || (was.start === c.start && was.in === c.in && was.length === c.length)) {
    n = { ...c, start: l.start, in: l.in, length: l.length, lane: k };
    if (blob !== c.blob) delete n.end; // the other file's
  } else {
    // a retake folder's take (its own file): only what it recorded, as its window may span other takes (intoFolder)
    const end = endOf(c, blob),
      lo = l.blob ? l.in : 0,
      hi = l.blob ? l.in + l.length : end;
    let { start, length } = c,
      at = l.in + (start - l.start);
    if (at < lo) [start, length, at] = [start + lo - at, length - (lo - at), lo];
    length = Math.min(length, hi - at);
    if (length < 1) return undefined;
    n = { ...c, start, in: at, length, end, lane: k };
  }
  delete n.comp;
  if (blob !== c.blob) {
    Object.assign(n, { blob, ext: l.ext, size: l.size });
    if (l.drive) n.drive = true;
    else delete n.drive;
    if (l.dry) n.dry = l.dry;
    else delete n.dry;
  }
  return n;
}
// A take recorded over clip c (Logic's take folder; jamAdd's `into`, a rebounce's too): its passes become new lanes of c,
// each with the take's file (blob, ext, size, by, byKey?, drive?); c's own lanes get their file too (a plain clip becomes
// a folder whose one lane is its window). The folder grows to span c and the newest pass (the longest, the last of
// equals), as Logic's does; that pass plays: the whole folder when it covers c (no comp), else comped in over what it
// covers (the rest plays as before). A comp-in past JAM.COMP or the `pieces` c may play (the song's JAM.SEGMENTS): the
// new take joins unplayed (comp and window kept). undefined: no pass over c, or past JAM.LANES (a clip of its own).
function intoFolder(c, passes, file, pieces = JAM.COMP) {
  const end = c.start + c.length,
    add = passes.map((p) => ({ start: p.start, in: p.in, length: p.length, ...file }));
  const own = (l) => ({
    start: l.start,
    in: l.in,
    length: l.length,
    blob: c.blob,
    ext: c.ext,
    size: c.size,
    by: c.by,
    ...(c.byKey && { byKey: c.byKey }),
    ...(c.drive && { drive: true }),
    ...(c.dry && { dry: c.dry })
  });
  const old = c.lanes ? c.lanes.map((l) => (l.blob ? l : own(l))) : [own(c)];
  if (!add.some((p) => p.start < end && p.start + p.length > c.start) || old.length + add.length > JAM.LANES) return undefined;
  const longest = Math.max(...add.map((p) => p.length)),
    k = old.length + add.findLastIndex((p) => p.length === longest);
  const n = { ...c, lanes: [...old, ...add], lane: c.lanes ? c.lane : 0 },
    l = n.lanes[k];
  const a = Math.min(c.start, l.start),
    b = Math.max(end, l.start + l.length);
  const base = (n.comp ?? [{ lane: n.lane, from: 0 }]).map((s) => ({ lane: s.lane, from: s.from && s.from + c.start - a })),
    from = l.start - a,
    to = from + l.length;
  const at = (x) => base.findLast((s) => s.from <= x).lane;
  const all = [...base.filter((s) => s.from < from), { lane: k, from }, ...(to < b - a ? [{ lane: at(to), from: to }] : []), ...base.filter((s) => s.from > to)];
  const comp = all.reduce((o, s) => (o.at(-1)?.lane === s.lane ? o : [...o, s]), []);
  if (comp.length > Math.min(JAM.COMP, pieces)) return n;
  // the window grows to [a, b): over the new take's file when that starts it (pickLane: its file), else over its own,
  // so past the end of that take's file where it is shorter (the comp plays each take only where it recorded; an older
  // app's player stops at the file's end)
  const w = a < c.start || comp.length === 1 ? { ...pickLane({ ...n, start: l.start, in: l.in, length: l.length, lane: k }, k), length: b - a } : { ...n, length: b - a };
  if (comp.length > 1) w.comp = comp;
  else delete w.comp;
  return fitFades(w);
}
// a comp cut to the window [from, from + length) of its clip (relative to the clip's start), rebased to that window
function cutComp(comp, from, length) {
  const k = Math.max(
    0,
    comp.findLastIndex((s) => s.from <= from)
  ); // the segment playing at from (before the clip: the first)
  return [
    { lane: comp[k].lane, from: 0 },
    ...comp
      .slice(k + 1)
      .filter((s) => s.from < from + length)
      .map((s) => ({ lane: s.lane, from: s.from - from }))
  ];
}
// a comp sent by an app: [{lane, from}] (first from 0, strictly rising, inside the clip, lanes that exist), null (none),
// or undefined (not a comp)
const compOf = (v, lanes, length) =>
  v === null
    ? null
    : Array.isArray(v) &&
        v.length &&
        v.length <= JAM.COMP &&
        lanes?.length &&
        v.every((s, i) => jamInt(s?.lane, 0, lanes.length - 1) !== undefined && jamInt(s.from, 0, length - 1) !== undefined && (i ? s.from > v[i - 1].from : s.from === 0))
      ? v.map(({ lane, from }) => ({ lane, from }))
      : undefined;
// fades shortened to fit the clip (a trim or split): the fade-in keeps its length first
const fitFades = (c) => {
  if (c.fadeIn > c.length) c.fadeIn = c.length;
  if (c.fadeOut > c.length - (c.fadeIn ?? 0)) c.fadeOut = c.length - (c.fadeIn ?? 0);
  return c;
};
// a clip's place: {start, in, length}, or undefined
const placeOf = (p) => {
  const start = jamInt(p?.start, 0, HOUR),
    at = jamInt(p?.in ?? 0, 0, HOUR),
    length = jamInt(p?.length, 1, HOUR);
  return start === undefined || at === undefined || length === undefined ? undefined : { start, in: at, length };
};
// bytes stored in the room (or by one name): what the caps count; a blob several clips play (a split) once; riffs in
// chat too ([{blob, size, by}]: riffsIn). drive: the bytes in the room's Drive instead (riffs: its kept chat files)
function jamUsed(songs, by, riffs = [], drive = false) {
  const files = [...new Map([...jamFiles(songs), ...riffs].map((f) => [f.blob, f])).values()]; // a retake lane's own file: its maker's
  return files.filter((f) => !f.drive === !drive && (by === undefined || f.by === by)).reduce((n, f) => n + (f.size ?? 0), 0);
}
// The room's and the member's budgets for size more bytes: an error, or null. drive: the room's Drive's (driveMax, a
// member half of it), counting its takes and kept: the chat files kept there ([{blob, size, by, drive: 1}])
type JamCaps = { roomMax?: number; memberMax?: number; drive?: boolean; riffs?: any[]; kept?: any[]; driveMax?: number };
function jamRoom(songs, size, me, { roomMax = JAM.ROOM_MAX, memberMax = JAM.MEMBER_MAX, drive, riffs, kept, driveMax = JAM.DRIVE_ROOM_MAX }: JamCaps = {}) {
  if (drive) {
    if (jamUsed(songs, undefined, kept, true) + size > driveMax) return `The room's Google Drive is full (${GB(driveMax)} for the room): delete some takes or kept files first.`;
    if (jamUsed(songs, me.name, kept, true) + size > driveMax / 2) return `You have ${GB(driveMax / 2)} in the room's Google Drive: delete some of yours first.`;
    return null;
  }
  if (jamUsed(songs, undefined, riffs) + size > roomMax) return `The room is full (${MB(roomMax)} of recordings): delete a song or some takes first.`;
  if (jamUsed(songs, me.name, riffs) + size > memberMax) return `You have ${MB(memberMax)} of recordings in this room: delete some of yours first.`;
  return null;
}
// welcome.jams and { t: 'jams' }: the list, without the tracks
const jamList = (songs) => songs.map(({ id, name, bpm, beats, by, ts, changed, tracks }) => ({ id, name, bpm, beats, by, ts, changed, trackCount: tracks.length }));
// A song as member me gets it (jamSong): no byKey (#317: it would show everyone which items came from one install), and
// mine: the ids of what me made (byKey; an item from before byKey: its name), for the app's delete buttons (jam.js
// mine; admins' it works out itself): the song, tracks and clips by id, a take folder's takes by their file (blob).
// shown: jamShown(song), made once per broadcast
const jamShown = (song) => JSON.parse(JSON.stringify(song, (k, v) => (k === 'byKey' ? undefined : v)));
const jamSongFor = (song, me, shown = jamShown(song)) => ({
  ...shown,
  mine: [song, ...song.tracks, ...clipsOf(song), ...clipsOf(song).flatMap((c) => c.lanes ?? []), ...(song.comments ?? [])]
    .filter((x) => (x.byKey ? myKey(x, me) : x.by && x.by === me.name))
    .map((x) => x.id ?? x.blob)
});
// The live record locks among the members (each { id, name, jamLock? }): [{ id, name, song, tracks (null: the whole
// song), takes }]. shortcut: an expired lock frees edits; its banner stays until the next roster
const jamLocksOf = (members, now = Date.now()) =>
  members.filter((m) => m.jamLock && now - m.jamLock.since < JAM.LOCK_MS).map((m) => ({ id: m.id, name: m.name, song: m.jamLock.song, tracks: m.jamLock.tracks ?? null, takes: m.jamLock.takes ?? 0 }));
// The roster's rec (the song a member is recording in: older apps read only this) and recTracks (the tracks it locks;
// absent: the whole song), so a leave or kick ends the banner too
const recOf = (m) => (m.jamLock && Date.now() - m.jamLock.since < JAM.LOCK_MS ? { rec: m.jamLock.song, ...(m.jamLock.tracks && { recTracks: m.jamLock.tracks }) } : {});
JAM.MARKERS = 32; // song.markers: [{ id, at (a whole beat), name (≤ 24) }], on the ruler ('marker')
// song.comments (#708, 'comment'; "notes" in the app): [{ id, by, byKey, ts, at, len? (a range, in samples), track?, clip?,
// text, color?, edited?, done?: { by, ts }, replies?: [{ by, byKey, ts, text }] }]. On a region (clip), at counts from
// its start, so a move takes the note along; settle keeps it where it sounds when the window shifts. Every edit rewrites and broadcasts
// the whole song: COMMENT_CHARS caps all their text together, each note and reply counting NOTE_COST more (its fields).
Object.assign(JAM, { COMMENTS: 200, COMMENT_TEXT: 500, REPLIES: 20, COMMENT_CHARS: 100000 });
// where a note starts on the timeline (renderer/jam-notes.js noteAt: the same)
const commentAt = (song, n) => {
  const c = n.clip !== undefined && clipsOf(song).find((x) => x.id === n.clip);
  return c ? c.start + n.at : n.at;
};
const NOTE_COST = 100;
const commentChars = (all) => all.reduce((k, n) => k + NOTE_COST + [...n.text].length + (n.replies ?? []).reduce((r, x) => r + NOTE_COST + [...x.text].length, 0), 0);
const noteClean = (v) =>
  v
    .replace(/\r\n?/g, '\n')
    .replace(/(?!\n)[\p{Cc}‪-‮⁦-⁩]/gu, ' ')
    .trim();
// after an edit: a note on a region follows it to its track (a move, or its old track deleted); one on a region whose window shifted over its file (a trim, another pass, a retake, a bounce: its
// `in`, lane or file changed) stays where it sounds; one on a region that went (a delete) stays where it was, on its track; one on a
// track that went covers the whole song
function settle(old, tracks, comments) {
  if (!comments?.length) return comments;
  const now = new Map<number, any>(tracks.flatMap((t) => t.clips.map((c) => [c.id, c]))),
    was = new Map<number, any>(clipsOf(old).map((c) => [c.id, c])),
    trackOf = new Map<number, any>(tracks.flatMap((t) => t.clips.map((c) => [c.id, t.id])));
  return comments.map((note) => {
    const n = note.track !== undefined && now.has(note.clip) ? { ...note, track: trackOf.get(note.clip) } : note;
    const a = was.get(n.clip),
      b = now.get(n.clip);
    // only a move takes a note along: a new window, pass or file (a pick, a retake, a bounce) leaves it where it was
    if (a && b && (a.in !== b.in || a.lane !== b.lane || a.blob !== b.blob)) return { ...n, at: a.start + n.at - b.start };
    if ((n.clip === undefined || b) && (n.track === undefined || tracks.some((t) => t.id === n.track))) return n;
    const { clip, track, ...x } = n;
    return { ...x, at: commentAt(old, n), ...(track !== undefined && tracks.some((t) => t.id === track) && { track }) };
  });
}
// the tracks in `ids`' order, when it names exactly them
const reordered = (tracks, ids) =>
  Array.isArray(ids) && ids.length === tracks.length && new Set(ids).size === ids.length && tracks.every((t) => ids.includes(t.id)) ? ids.map((id) => tracks.find((t) => t.id === id)) : undefined;
// track groups (#672): each one's tracks sit together, where its first one is; a group left with none is gone
function grouped(song) {
  if (!song.groups) return song;
  const { groups: had, ...rest } = song;
  const groups = had.map((g) => ({ ...g, tracks: g.tracks.filter((id) => song.tracks.some((t) => t.id === id)) })).filter((g) => g.tracks.length);
  const of = (t) => groups.find((g) => g.tracks.includes(t.id));
  const tracks = [...new Set(song.tracks.flatMap((t) => (of(t) ? song.tracks.filter((x) => of(x) === of(t)) : [t])))];
  return { ...rest, tracks, ...(groups.length && { groups }) };
}
// { t: 'jam', do, song?, ... } by member me on the room's songs, locks: jamLocksOf (caps: { roomMax, memberMax }, tests make
// them small): { song } (new or changed), { removed: id }, either with freed: [blob ids to delete] and trash: [Drive
// files] (only blobs nothing left plays), { upload } (an upload
// may go ahead: the server hands out a ticket for it), { lock: {song, tracks?, takes?, since} } or { unlock: true }, or
// { error }. Locks are checked here, when a ticket is asked for, not when the bytes land (jamAdd): an upload ticketed
// before someone took a lock (e.g. the last take, still uploading) may land during their take, and is accepted.
function jamChange(songs, msg, me, { now = Date.now(), locks = [], ...caps }: JamCaps & { now?: number; locks?: any[] } = {}) {
  if (msg.do === 'unlock') return { unlock: true };
  if (msg.do === 'batch') return jamBatch(songs, msg, me, { now, locks, ...caps });
  if (msg.do === 'new') {
    if (songs.length >= JAM.SONGS) return { error: `A room holds ${JAM.SONGS} songs. Delete one first.` };
    return {
      song: {
        id: crypto.randomUUID(),
        name: plain(msg.name, 40) || 'New song',
        bpm: bpmOf(msg.bpm) ?? 120,
        beats: jamInt(msg.beats, 1, 12) ?? 4,
        by: me.name,
        ...byKeyOf(me),
        ts: now,
        changed: now,
        next: 1,
        tracks: []
      }
    };
  }
  const song = songs.find((s) => s.id === msg.song);
  if (!song) return { error: 'That song is gone.' };
  const track = song.tracks.find((t) => t.id === msg.track);
  const clip = track?.clips.find((c) => c.id === msg.clip);
  const busy = locks.filter((l) => l.id !== me.id && l.song === song.id); // others recording in this song
  const whole = busy.find((l) => !l.tracks); // an older app's lock
  if (whole) return { error: `${whole.name} is recording: wait for the take.` };
  const holder = track && busy.find((l) => l.tracks.includes(track.id));
  if (holder && HELD.includes(msg.do)) return { error: `${holder.name} is recording on “${track.name}”: wait for the take.` };
  // kept free for their takes: a new track each but the one on its armed track, a clip (and a piece) each
  const resTracks = busy.reduce((n, l) => n + Math.max(0, l.takes - l.tracks.length), 0),
    resClips = busy.reduce((n, l) => n + l.takes, 0);
  const counting = (n) => (n ? ', counting the takes being recorded' : '');
  const tracksFull = (more = 1) => (song.tracks.length + resTracks + more > JAM.TRACKS ? { error: `A song holds ${JAM.TRACKS} tracks${counting(resTracks)}. Delete one first.` } : null);
  const clipsFull = (more = 1) => (clipsOf(song).length + resClips + more > JAM.CLIPS ? { error: `A song holds ${JAM.CLIPS} takes${counting(resClips)}. Delete some first.` } : null);
  const notesFull = (more) => (notesIn(song) + more > JAM.SONG_NOTES ? { error: `A song holds ${JAM.SONG_NOTES} notes. Delete some first.` } : null);
  const piecesFull = (more = 1) =>
    segmentsOf(song) + resClips + more > JAM.SEGMENTS ? { error: `A song plays ${JAM.SEGMENTS} pieces at most${counting(resClips)}: join or delete some first.` } : null;
  // made by me (its byKey; an item from before byKey: its name), or I'm an admin; a take folder: every take recorded over it too
  const mine = (x) => !!me.admin || ((x.byKey ? myKey(x, me) : x.by === me.name) && (x.lanes ?? []).every((l) => !l.by || mine(l)));
  const changed = (tracks, extra?) => {
    const comments = settle(song, tracks, extra && 'comments' in extra ? extra.comments : song.comments);
    return { song: grouped({ ...song, ...extra, tracks, ...(comments && { comments }), changed: now }) };
  };
  const withTrack = (t, extra?) =>
    changed(
      song.tracks.map((x) => (x === track ? t : x)),
      extra
    );
  const withClips = (clips, extra?) => {
    const r = withTrack({ ...track, clips }, extra);
    // only edits that add pieces: two uploads racing past the cap must not lock every edit (resClips: others' takes' pieces)
    return segmentsOf(r.song) + resClips > Math.max(JAM.SEGMENTS, segmentsOf(song) + resClips)
      ? { error: `A song plays ${JAM.SEGMENTS} pieces at most${counting(resClips)}: join or delete some first.` }
      : r;
  };
  // song notes on the region `to` instead (a split's right part, a join's whole), at the same place
  const reanchor = (ok, to) => song.comments && { comments: song.comments.map((n) => (ok(n) ? { ...n, clip: to.id, at: commentAt(song, n) - to.start } : n)) };
  // notes (talk, as the chat) and a copy (the copier's own) stay open; delsong has its own, stricter rule
  if (song.editors === 'creator' && !mine(song) && !['comment', 'dupsong', 'delsong'].includes(msg.do)) return { error: CLOSED };
  // a delete: what it frees, against the songs as they are after it
  // a region may go on this track: the same kind (audio or instrument), and nobody recording there
  const placeOn = (dest, c) => {
    if (!!dest.sound !== isMidi(c)) return { error: isMidi(c) ? 'A MIDI region goes on an instrument track.' : 'Audio goes on an audio track: this one plays an instrument.' };
    const h = busy.find((l) => l.tracks.includes(dest.id));
    return h ? { error: `${h.name} is recording on “${dest.name}”: wait for the take.` } : null;
  };
  const freeing = (r, gone) => ({ ...r, ...freedOf(gone.flatMap(filesOf), r.removed ? songs.filter((x) => x !== song) : songs.map((x) => (x === song ? r.song : x))) });
  // an upload's announced size (upload, dry)
  const sizeBad = !Number.isInteger(msg.size) || msg.size < 1 || msg.size > (caps.drive ? JAM.DRIVE_MAX : JAM.FILE_MAX);
  const sizeError = { error: caps.drive ? 'A file can be up to 1 GB.' : `A file can be up to ${MB(JAM.FILE_MAX)}.` };
  switch (msg.do) {
    case 'lock': {
      // tracks: the existing tracks the take lands on, takes: how many it records; no tracks (an older app): the whole song
      if (Array.isArray(msg.tracks) && song.tracks.some((t) => t.sound && msg.tracks.includes(t.id))) return { error: 'An instrument track takes MIDI, not a recording: arm an audio track.' }; // an older app would record a take refused at upload
      if (msg.tracks === undefined) return busy.length ? { error: `${busy[0].name} is recording: wait for the take.` } : { lock: { song: song.id, since: now } };
      const takes = jamInt(msg.takes ?? 1, 1, JAM.TRACKS),
        ids = Array.isArray(msg.tracks) && msg.tracks.length <= JAM.TRACKS ? [...new Set(msg.tracks)] : null;
      if (!ids || takes === undefined) return { error: 'Bad tracks to record.' };
      if (!ids.every((id) => song.tracks.some((t) => t.id === id))) return { error: 'That track is gone.' };
      const taken = busy.find((l) => l.tracks.some((id) => ids.includes(id)));
      if (taken) return { error: `${taken.name} is recording on that track: wait for the take.` };
      return tracksFull(Math.max(0, takes - ids.length)) || clipsFull(takes) || piecesFull(takes) || { lock: { song: song.id, tracks: ids, takes, since: now } };
    }
    case 'edit': {
      const name = msg.name === undefined ? song.name : plain(msg.name, 40);
      const bpm = msg.bpm === undefined ? song.bpm : bpmOf(msg.bpm);
      const beats = msg.beats === undefined ? song.beats : jamInt(msg.beats, 1, 12);
      if (!name) return { error: 'A song needs a name.' };
      if (!bpm) return { error: 'The tempo goes from 30 to 300 BPM.' };
      if (!beats) return { error: 'A bar has 1 to 12 beats.' };
      // notes (lyrics, chords, structure): plain text with its line breaks, anyone, even during a take; '' clears them
      const text =
        msg.text === undefined
          ? song.text
          : typeof msg.text === 'string' && [...msg.text].length <= SONG_TEXT
            ? msg.text
                .replace(/\r\n?/g, '\n')
                .replace(/(?!\n)[\p{Cc}‪-‮⁦-⁩]/gu, ' ')
                .trimEnd() || undefined
            : null;
      if (text === null) return { error: `Song notes are text up to ${SONG_TEXT} characters.` };
      // the settings (#629): absent keeps, '' / null / 'everyone' clears
      const key = msg.key === undefined ? song.key : typeof msg.key === 'string' ? plain(msg.key, 12) || undefined : null;
      if (key === null) return { error: 'A key is a short text.' };
      const countIn = msg.countIn === undefined ? song.countIn : msg.countIn === null ? undefined : (jamInt(msg.countIn, 0, 2) ?? null);
      if (countIn === null) return { error: 'The count-in is 0, 1 or 2 bars.' };
      let loop = msg.loop === null ? undefined : song.loop;
      if (msg.loop !== undefined && msg.loop !== null) {
        const from = jamInt(msg.loop.from, 0, LOOP_BARS - 1),
          to = jamInt(msg.loop.to, (from ?? 0) + 1, LOOP_BARS);
        if (from === undefined || to === undefined) return { error: 'A loop goes from one bar to a later one.' };
        loop = { from, to };
      }
      if (msg.editors !== undefined && !['everyone', 'creator'].includes(msg.editors)) return { error: 'Everyone, or the maker and admins.' };
      if (msg.editors !== undefined && !mine(song)) return { error: "Only the song's maker or a room admin can change who records and edits." };
      const editors = msg.editors === undefined ? song.editors : msg.editors === 'creator' ? 'creator' : undefined;
      if (busy.length && (bpm !== song.bpm || beats !== song.beats)) return { error: `${busy[0].name} is recording: the tempo and meter wait for the take.` };
      if (busy.length && JSON.stringify([key, countIn, loop, editors]) !== JSON.stringify([song.key, song.countIn, song.loop, song.editors]))
        return { error: `${busy[0].name} is recording: the song's settings wait for the take.` };
      // MIDI regions move with the beat (audio stays put: Logic without Flex); their bounces are then out of date
      const at = (s) => Math.min(HOUR, Math.round((s * song.bpm) / bpm));
      const tracks =
        bpm === song.bpm
          ? song.tracks
          : song.tracks.map((t) =>
              t.clips.some(isMidi)
                ? {
                    ...t,
                    clips: t.clips.map((c) => {
                      // both ends rescaled: regions side by side stay side by side
                      if (!isMidi(c)) return c;
                      const start = at(c.start);
                      return fitFades(restale({ ...c, start, length: Math.max(1, at(c.start + c.length) - start) }));
                    })
                  }
                : t
            );
      return changed(tracks, { name, bpm, beats, text, key, countIn, loop, editors });
    }
    case 'dupsong': {
      // anyone: a copy to try an idea on, theirs; its clips play the same blobs (counted once, freed with the last song playing them)
      if (songs.length >= JAM.SONGS) return { error: `A room holds ${JAM.SONGS} songs. Delete one first.` };
      const { byKey, editors, ...copy } = song; // the copy is theirs: open to all until they say
      return { song: { ...copy, id: crypto.randomUUID(), name: `${plain(song.name, 35)} copy`, by: me.name, ...byKeyOf(me), ts: now, changed: now } };
    }
    case 'addtrack': {
      // sound: an instrument track
      const sound = msg.sound === undefined ? undefined : instrumentOf(msg.sound);
      if (msg.sound !== undefined && !sound) return { error: 'Unknown sound.' };
      if (tracksFull()) return tracksFull();
      return changed([...song.tracks, newTrack(song, msg.name, me, sound)], { next: song.next + 1 });
    }
    case 'duptrack': {
      // anyone (#667): a copy right after the track, the maker's, its regions on the same files (as a pasted region:
      // a file is freed once no region plays it); the song's comments stay with the original
      if (!track) return { error: 'That track is gone.' };
      const full =
        tracksFull() ??
        clipsFull(track.clips.length) ??
        notesFull(notesIn({ tracks: [track] })) ??
        piecesFull(segmentsOf({ tracks: [track] }));
      if (full) return full;
      const { byKey: _, ...rest } = track;
      const copy = { ...rest, id: song.next, name: `${plain(track.name, 35)} copy`, by: me.name, ...byKeyOf(me), clips: track.clips.map((c, i) => ({ ...c, id: song.next + 1 + i })) };
      const groups = song.groups?.map((g) => (g.tracks.includes(track.id) ? { ...g, tracks: [...g.tracks, copy.id] } : g));
      return changed(
        song.tracks.flatMap((x) => (x === track ? [x, copy] : [x])),
        { next: song.next + 1 + copy.clips.length, ...(groups && { groups }) }
      );
    }
    case 'track': {
      if (!track) return { error: 'That track is gone.' };
      const t = { ...track, name: plain(msg.name, 40) || track.name, gain: jamNum(msg.gain, 0, 2) ?? track.gain, pan: jamNum(msg.pan, -1, 1) ?? track.pan };
      for (const k of ['stereo', 'mute']) if (typeof msg[k] === 'boolean') t[k] = msg[k];
      if (msg.eq !== undefined) {
        const eq = eqOf(msg.eq);
        if (!eq) return { error: "A track's EQ is its bands in dB, the mid's frequency and the high-pass." };
        if (eqOn(eq)) t.eq = eq;
        else delete t.eq; // flat: none
      }
      const color = jamInt(msg.color, 0, JAM.COLORS - 1);
      if (color !== undefined) t.color = color;
      if (msg.sound !== undefined) {
        // an instrument track's sound: every region is bounced again
        const sound = instrumentOf(msg.sound);
        if (!track.sound) return { error: 'That track plays audio, not an instrument.' };
        if (!sound) return { error: 'Unknown sound.' };
        if (JSON.stringify(sound) !== JSON.stringify(track.sound)) Object.assign(t, { sound, clips: track.clips.map(restale) });
      }
      return withTrack(t);
    }
    case 'deltrack': // an empty track: anyone; else who recorded all of it, or an admin
      if (!track) return { error: 'That track is gone.' };
      if (!track.clips.every(mine)) return { error: "Only an admin can delete a track with someone else's takes." };
      return freeing(changed(song.tracks.filter((t) => t !== track)), track.clips);
    case 'midi': {
      // a new MIDI region (empty notes are fine) on an instrument track, or with no track on a new one
      // ({name, sound}: a .mid's part, in one change, as an upload makes its track)
      const sound = track ? track.sound : instrumentOf(msg.sound);
      if (msg.track !== undefined && !track) return { error: 'That track is gone.' };
      if (!sound) return { error: track ? 'MIDI goes on an instrument track.' : 'Unknown sound.' };
      const place = placeOf({ start: msg.start, length: msg.length }),
        notes = notesOf(msg.notes ?? []);
      if (!place) return { error: 'That region has no place on the timeline.' };
      if (!notes) return { error: NOTES_BAD };
      const full = (!track && tracksFull()) || clipsFull() || piecesFull() || notesFull(notes.length / 4);
      if (full) return full;
      const t = track ?? newTrack(song, msg.name, me, sound),
        next = song.next + (track ? 1 : 2);
      const r = { ...t, clips: [...t.clips, { id: next - 1, by: me.name, ...byKeyOf(me), ts: now, ...place, notes, v: 1, stale: true }] };
      return changed(track ? song.tracks.map((x) => (x === track ? r : x)) : [...song.tracks, r], { next });
    }
    case 'order': {
      // anyone, even mid-take (a track's takes, lock and routes go by its id): exactly the song's track ids, reordered
      const tracks = reordered(song.tracks, msg.tracks);
      return tracks ? changed(tracks) : { error: 'The tracks changed meanwhile: try again.' };
    }
    case 'group': {
      // track groups (#672), anyone: no group: a new one of `tracks`; else rename, recolour or set its tracks ([]:
      // ungroup). A gone group's number brings it back (an undo). `order`: the tracks reordered in the same step.
      const old = song.groups?.find((g) => g.id === msg.group);
      const make = msg.group === undefined;
      if (!make && !old && !(jamInt(msg.group, 1, song.next - 1) && msg.tracks?.length)) return { error: 'That group is gone.' };
      let members = old?.tracks;
      if (make || msg.tracks !== undefined) {
        if (!Array.isArray(msg.tracks) || msg.tracks.length > JAM.TRACKS || (make && !msg.tracks.length)) return { error: 'Which tracks?' };
        if (!msg.tracks.every((id) => song.tracks.some((t) => t.id === id))) return { error: 'That track is gone.' };
        members = [...new Set(msg.tracks)];
      }
      const tracks = msg.order === undefined ? song.tracks : reordered(song.tracks, msg.order);
      if (!tracks) return { error: 'The tracks changed meanwhile: try again.' };
      const g = {
        ...old,
        id: old?.id ?? msg.group ?? song.next,
        name: plain(msg.name, 40) || old?.name || 'Group',
        color: jamInt(msg.color, 0, JAM.COLORS - 1) ?? old?.color ?? 0,
        tracks: [...members].sort((a, b) => a - b)
      };
      const rest = (song.groups ?? []).map((x) => (x === old ? g : { ...x, tracks: x.tracks.filter((id) => !members.includes(id)) }));
      return changed(tracks, { groups: old ? rest : [...rest, g], ...(make && { next: song.next + 1 }) });
    }
    case 'clip': {
      // anyone: move it (start alone: its lanes with it), trim it (in and/or length, start with them: the
      // window moves over the file, the lanes stay), play another lane, a comp, its gain and fades
      if (!clip) return { error: 'That take is gone.' };
      // ifv: the notes' version an edit was made on (#676): a list of notes replaces them all, so never a stale one
      if (msg.ifv !== undefined && msg.ifv !== clip.v) return { error: 'Someone else changed these notes meanwhile: nothing changed. Try again.' };
      let c = { ...clip }; // unknown fields (newer apps') stay
      // the lane first, then a window sent with it: an undo of a lane pick puts back the lane, its window, then its comp
      if (msg.lane !== undefined) {
        const lane = jamInt(msg.lane, 0, (c.lanes?.length ?? 0) - 1);
        if (lane === undefined) return { error: 'No such pass.' };
        c = pickLane(c, lane);
        if (!c) return { error: 'That pass has nothing there.' };
      }
      const end = endOf(c); // the window's file (a pick may have changed it)
      if (isMidi(c) && (msg.in !== undefined || msg.length !== undefined)) {
        // a MIDI region renders anew: any length;
        // its old bounce stays in place (start and in move together), its notes stay where they sound unless sent
        const p = placeOf({ start: msg.start ?? c.start, in: typeof msg.in === 'number' ? Math.max(0, msg.in) : (msg.in ?? c.in), length: msg.length ?? c.length });
        if (!p) return { error: 'That region has no place on the timeline.' };
        c = { ...c, ...p, notes: rebase(c.notes, ticksOf(song.bpm, p.start - c.start)) };
      } else if (msg.in !== undefined || msg.length !== undefined) {
        const p = placeOf({ start: msg.start ?? c.start, in: msg.in ?? c.in, length: msg.length ?? c.length });
        if (!p) return { error: 'That take has no place on the timeline.' };
        // a retake folder may also span its takes on the timeline (intoFolder grows it past its window's file)
        const span = c.lanes?.[0]?.blob && p.start >= Math.min(...c.lanes.map((l) => l.start)) && p.start + p.length <= Math.max(...c.lanes.map((l) => l.start + l.length));
        if (p.in + p.length > end && !span) return { error: "A take can't play past the end of its recording." };
        c = { ...c, ...p, end, ...(c.comp && { comp: cutComp(c.comp, p.start - c.start, p.length) }) };
      } else if (msg.start !== undefined) {
        const delta = jamInt(msg.start, 0, HOUR) - c.start;
        if (Number.isNaN(delta) || (c.lanes ?? []).some((l) => l.start + delta < 0)) return { error: "A take can't start before the song." };
        c = { ...c, start: c.start + delta, ...(c.lanes && { lanes: c.lanes.map((l) => ({ ...l, start: l.start + delta })) }) };
      }
      if (msg.comp !== undefined) {
        const comp = compOf(msg.comp, c.lanes, c.length);
        if (comp === undefined) return { error: `A comp needs passes to pick from: up to ${JAM.COMP} pieces, the first at the take's start.` };
        if (comp) c.comp = comp;
        else delete c.comp;
      }
      const gain = jamNum(msg.gain, 0, JAM.GAIN_MAX);
      if (gain !== undefined) c.gain = gain;
      for (const k of ['fadeIn', 'fadeOut']) {
        if (msg[k] === undefined) continue;
        c[k] = jamInt(msg[k], 0, HOUR);
        if (c[k] === undefined) return { error: 'A fade is a whole number of samples.' };
      }
      if ((msg.fadeIn !== undefined || msg.fadeOut !== undefined) && (c.fadeIn ?? 0) + (c.fadeOut ?? 0) > c.length) return { error: 'The fades are longer than the take.' };
      if (msg.notes !== undefined) {
        if (!isMidi(c)) return { error: 'Notes go on an instrument track.' };
        c.notes = notesOf(msg.notes);
        if (!c.notes) return { error: NOTES_BAD };
        const full = notesFull((c.notes.length - clip.notes.length) / 4);
        if (full) return full;
      }
      // what the bounce must follow (a move, gain or fades don't change it)
      if (isMidi(c) && (msg.notes !== undefined || c.in !== clip.in || c.length !== clip.length)) c = restale(c);
      if (msg.to !== undefined) {
        // to another track (Logic moves regions up and down): the same kind, none being recorded on
        const dest = song.tracks.find((t) => t.id === msg.to);
        if (!dest) return { error: 'That track is gone.' };
        if (dest !== track) {
          const bad = placeOn(dest, c);
          if (bad) return bad;
          return changed(song.tracks.map((x) => (x === track ? { ...track, clips: track.clips.filter((k) => k !== clip) } : x === dest ? { ...dest, clips: [...dest.clips, fitFades(restale(c))] } : x)));
        }
      }
      return withClips(track.clips.map((x) => (x === clip ? fitFades(c) : x)));
    }
    case 'copy': {
      // anyone: a new region on the same file (a paste: no upload, so no room used), at msg.start, on msg.to or the same
      // track; its comments stay behind. Deleting it frees the file only once no region plays it.
      if (!clip) return { error: 'That take is gone.' };
      const dest = msg.to === undefined ? track : song.tracks.find((t) => t.id === msg.to);
      if (!dest) return { error: 'That track is gone.' };
      const start = jamInt(msg.start, 0, HOUR);
      if (start === undefined) return { error: "A take can't start before the song." };
      const bad = dest === track ? null : placeOn(dest, clip);
      if (bad) return bad;
      if (clipsFull()) return clipsFull();
      if (piecesFull()) return piecesFull();
      const d = start - clip.start;
      if (clip.lanes?.some((l) => l.start + d < 0)) return { error: "A take can't start before the song." };
      const copy = { ...clip, id: song.next, start, ...(clip.lanes && { lanes: clip.lanes.map((l) => ({ ...l, start: l.start + d })) }) };
      return changed(
        song.tracks.map((x) => (x === dest ? { ...dest, clips: [...dest.clips, copy] } : x)),
        { next: song.next + 1 }
      );
    }
    case 'split': {
      // anyone, like a move: two clips on the one file at timeline sample `at`; join undoes it
      if (!clip) return { error: 'That take is gone.' };
      const d = jamInt(msg.at, clip.start + 1, clip.start + clip.length - 1) - clip.start;
      if (Number.isNaN(d)) return { error: 'Split inside the take.' };
      if (clipsFull()) return clipsFull();
      const end = endOf(clip);
      const { fadeOut, ...a } = { ...clip, length: d, end }; // the first half keeps the fade-in, the second the fade-out
      const { fadeIn, ...b } = { ...clip, id: song.next, start: clip.start + d, in: clip.in + d, length: clip.length - d, end };
      if (clip.comp) [a.comp, b.comp] = [cutComp(clip.comp, 0, d), cutComp(clip.comp, d, b.length)];
      if (isMidi(clip)) {
        // notes split at the seam; the halves share the bounce, so the right one's window holds the decay
        const k = ticksOf(song.bpm, d);
        [a.notes, b.notes] = [
          notesWhere(clip.notes, (t) => t < k),
          rebase(
            notesWhere(clip.notes, (t) => t >= k),
            k
          )
        ];
        a.v = (clip.v ?? 0) + 1; // a bounce of the whole region still on its way lands stale here (its decay holds the right half)
        delete a.tail;
      }
      return withClips(
        track.clips.flatMap((x) => (x === clip ? [fitFades(a), fitFades(b)] : [x])),
        { next: song.next + 1, ...reanchor((n) => n.clip === clip.id && commentAt(song, n) >= b.start, b) }
      );
    }
    case 'join': {
      // anyone: two clips of one file, side by side on the timeline and in the file (a split's halves), back into one
      const other = track?.clips.find((x) => x.id === msg.with);
      if (!clip || !other || other === clip) return { error: 'That take is gone.' };
      const [a, b] = clip.start < other.start ? [clip, other] : [other, clip];
      const midi = isMidi(a) && isMidi(b); // MIDI regions side by side join whatever their bounces: it renders anew
      if (a.start + a.length !== b.start || (!midi && (a.blob !== b.blob || a.in + a.length !== b.in))) return { error: 'Only takes split from one recording, side by side, can be joined.' };
      // one take folder: a retake recorded into one half only would lose its file (freed by nothing, then orphaned)
      if (JSON.stringify(a.lanes ?? null) !== JSON.stringify(b.lanes ?? null)) return { error: "These parts have different takes in their folders: they can't be joined." };
      if ((a.gain ?? 1) !== (b.gain ?? 1)) return { error: 'Give both parts the same gain first.' };
      const { fadeOut, comp, ...j } = { ...a, length: a.length + b.length, ...(!midi && { end: Math.max(endOf(a), endOf(b)) }) };
      if (b.fadeOut !== undefined) j.fadeOut = b.fadeOut;
      if (a.comp || b.comp) {
        // one comp: each part's own, or the pass it plays
        const all = [...(a.comp ?? [{ lane: a.lane, from: 0 }]), ...(b.comp ?? [{ lane: b.lane, from: 0 }]).map((s) => ({ lane: s.lane, from: s.from + a.length }))];
        j.comp = all.filter((s, i) => !i || s.lane !== all[i - 1].lane);
        if (j.comp.length > JAM.COMP) return { error: `A comp has ${JAM.COMP} pieces at most.` };
      }
      if (midi) {
        // each part's notes within its own window (hidden ones in the seam would overlap the other part), a's bounce
        const k = ticksOf(song.bpm, a.length);
        j.notes = notesOf([
          ...notesWhere(a.notes, (t) => t < k),
          ...rebase(
            notesWhere(b.notes, (t) => t >= 0),
            -k
          )
        ]);
        if (!j.notes) return { error: NOTES_BAD };
        const same = a.blob === b.blob && a.in + a.length === b.in; // a split's halves: b's decay is j's
        if (same && b.tail) j.tail = b.tail;
        else delete j.tail;
        j.v = Math.max(a.v ?? 0, b.v ?? 0) + 1;
        if (a.stale || b.stale || !same) j.stale = true;
        return freeing(
          withClips(
            track.clips.filter((x) => x !== b).map((x) => (x === a ? fitFades(j) : x)),
            reanchor((n) => n.clip === b.id, j)
          ),
          [b]
        ); // b's own bounce
      }
      return withClips(
        track.clips.filter((x) => x !== b).map((x) => (x === a ? fitFades(j) : x)),
        reanchor((n) => n.clip === b.id, j)
      );
    }
    case 'delclip':
      if (!clip) return { error: 'That take is gone.' };
      if (!mine(clip)) return { error: 'Only whoever recorded it (or an admin) can delete a take.' };
      return freeing(withTrack({ ...track, clips: track.clips.filter((c) => c !== clip) }), [clip]);
    case 'dellane': {
      // a take out of a take folder: by who recorded it (or an admin); its file goes once nothing plays it
      const k = jamInt(msg.lane, 0, (clip?.lanes?.length ?? 0) - 1),
        l = clip?.lanes?.[k];
      if (!clip) return { error: 'That take is gone.' };
      if (!l || clip.lanes.length < 2) return { error: 'No such pass.' };
      if (!mine(l.by ? l : clip)) return { error: 'Only whoever recorded it (or an admin) can delete a take.' };
      // it plays: the newest other take plays instead
      let c =
        clip.lane !== k
          ? clip
          : [...clip.lanes.keys()]
              .reverse()
              .filter((i) => i !== k)
              .map((i) => pickLane(clip, i))
              .find(Boolean);
      if (!c) return { error: 'Pick another take first.' };
      const shift = (i) => (i > k ? i - 1 : i),
        lanes = c.lanes.filter((_, i) => i !== k);
      c = { ...c, lanes, lane: shift(c.lane) };
      if (c.comp?.some((s) => s.lane === k)) delete c.comp;
      else if (c.comp) c.comp = c.comp.map((s) => ({ lane: shift(s.lane), from: s.from }));
      // one take plays (no comp, or one take left): a folder grown to span a retake (intoFolder) back to that take's range
      const play = lanes[c.lane],
        s = Math.max(c.start, play.start),
        e = Math.min(c.start + c.length, play.start + play.length);
      if ((!c.comp || lanes.length === 1) && play.blob && e > s) c = { ...c, start: s, in: c.in + s - c.start, length: e - s };
      if (lanes.length === 1) {
        // one take left: a plain clip again (its file's end kept for trims), that take's maker's
        const [only] = lanes,
          end = endOf(c);
        delete c.lanes;
        delete c.lane;
        delete c.comp;
        if (end > c.in + c.length) c.end = end;
        if (only.by) {
          c.by = only.by;
          delete c.byKey;
          if (only.byKey) c.byKey = only.byKey;
        }
      }
      return freeing(withTrack({ ...track, clips: track.clips.map((x) => (x === clip ? fitFades(c) : x)) }), l.blob ? [l] : []);
    }
    case 'marker': {
      // anyone: add one (no marker id: at, name), move or rename one (at and/or name), or delete one (del)
      const marks = song.markers ?? [],
        m = msg.marker === undefined ? null : marks.find((x) => x.id === msg.marker);
      if (m === undefined || (msg.del === true && !m)) return { error: 'That marker is gone.' };
      if (msg.del === true) return changed(song.tracks, { markers: marks.filter((x) => x !== m) });
      if (!m && marks.length >= JAM.MARKERS) return { error: `A song holds ${JAM.MARKERS} markers. Delete one first.` };
      const at = msg.at === undefined && m ? m.at : jamInt(msg.at, 0, Math.floor(song.bpm * 60)); // an hour of the song
      if (at === undefined) return { error: 'A marker sits on a whole beat of the song.' };
      const mark = { id: m ? m.id : song.next, at, name: plain(msg.name, 24) || (m ? m.name : 'Marker') };
      const markers = [...marks.filter((x) => x !== m), mark].sort((a, b) => a.at - b.at || a.id - b.id);
      return changed(song.tracks, { markers, ...(!m && { next: song.next + 1 }) });
    }
    case 'comment': {
      // a song note (#708), anyone, even mid-take: add one (no comment id: at, len?, track?, clip?, text, color?), reply to
      // one (reply), resolve or reopen it (done), or, its writer or an admin, edit (text, color) or delete it (del)
      const all = song.comments ?? [],
        n = msg.comment === undefined ? null : all.find((x) => x.id === msg.comment);
      if (n === undefined) return { error: 'That note is gone.' };
      const text = (v) => (typeof v === 'string' && [...v].length <= JAM.COMMENT_TEXT ? noteClean(v) || null : null),
        bad = { error: `A note is text up to ${JAM.COMMENT_TEXT} characters.` };
      const put = (x, more = 0) =>
        more > 0 && commentChars(all) + more > JAM.COMMENT_CHARS
          ? { error: "This song's notes are full: delete some first." }
          : changed(song.tracks, { comments: n ? all.map((y) => (y === n ? x : y)) : [...all, x], ...(!n && { next: song.next + 1 }) });
      if (!n) {
        if (all.length >= JAM.COMMENTS) return { error: `A song holds ${JAM.COMMENTS} notes. Delete or resolve some first.` };
        const t = text(msg.text),
          at = jamInt(msg.at, 0, HOUR),
          len = jamInt(msg.len ?? 0, 0, HOUR),
          color = msg.color === undefined ? undefined : jamInt(msg.color, 0, JAM.COLORS - 1);
        if (!t) return bad;
        if (msg.color !== undefined && color === undefined) return { error: 'Unknown color.' };
        if (at === undefined || len === undefined) return { error: 'That note has no place on the timeline.' };
        if (msg.track !== undefined && !track) return { error: 'That track is gone.' };
        if (msg.clip !== undefined && !clip) return { error: 'That take is gone.' };
        const o = clip ? clip.start : 0; // on a region: from its start, so a move takes it along
        const x = {
          id: song.next,
          by: me.name,
          ...byKeyOf(me),
          ts: now,
          at: at - o,
          ...(len && { len }),
          ...(track && { track: track.id }),
          ...(clip && { clip: clip.id }),
          text: t,
          ...(color !== undefined && { color })
        };
        return clip && x.at < 0 ? { error: 'That note has no place on the timeline.' } : put(x, NOTE_COST + [...t].length);
      }
      if (msg.reply !== undefined) {
        const t = text(msg.reply);
        if (!t) return bad;
        if ((n.replies?.length ?? 0) >= JAM.REPLIES) return { error: `A note holds ${JAM.REPLIES} replies.` };
        return put({ ...n, replies: [...(n.replies ?? []), { by: me.name, ...byKeyOf(me), ts: now, text: t }] }, NOTE_COST + [...t].length);
      }
      if (typeof msg.done === 'boolean') {
        const { done, ...x } = n;
        return put(msg.done ? { ...x, done: { by: me.name, ts: now } } : x);
      }
      if (!mine(n)) return { error: 'Only whoever wrote it (or an admin) can change a note.' };
      if (msg.del === true) return changed(song.tracks, { comments: all.filter((x) => x !== n) });
      if (msg.text === undefined && msg.color === undefined && msg.at === undefined) return { error: 'Unknown note change.' };
      // a move (at: where it now starts on the timeline; a note on a region counts from its start), alone it isn't an edit
      const own = n.clip === undefined ? undefined : clipsOf(song).find((x) => x.id === n.clip),
        abs = msg.at === undefined ? 0 : jamInt(msg.at, 0, HOUR),
        to = msg.at === undefined ? n.at : abs - (own?.start ?? 0);
      if (msg.at !== undefined && (abs === undefined || to < 0)) return { error: 'That note has no place on the timeline.' };
      if (msg.text === undefined && msg.color === undefined) return changed(song.tracks, { comments: all.map((y) => (y === n ? { ...n, at: to } : y)) });
      const t = msg.text === undefined ? n.text : text(msg.text),
        color = msg.color === undefined ? n.color : msg.color === null ? undefined : jamInt(msg.color, 0, JAM.COLORS - 1);
      if (!t) return bad;
      if (msg.color !== undefined && msg.color !== null && color === undefined) return { error: 'Unknown color.' };
      const { color: _, ...x } = n;
      return put({ ...x, at: to, text: t, ...(color !== undefined && { color }), edited: true }, [...t].length - [...n.text].length);
    }
    case 'delsong':
      if (busy.length) return { error: `${busy[0].name} is recording: wait for the take.` };
      if (!mine(song)) return { error: 'Only whoever made the song (or an admin) can delete it.' };
      return freeing({ removed: song.id }, clipsOf(song));
    case 'upload': {
      // said on the ticket: jamAdd and jamMove check again when the bytes land
      const editor = song.editors === 'creator' && { editor: true };
      // a take (into msg.track, or a new track) or an imported file (a new track named msg.name)
      if (msg.bounce !== undefined) {
        // a MIDI region's audio as pf-host rendered it: replaces its bounce (jamAdd)
        const r = track?.clips.find((x) => x.id === msg.bounce);
        if (!isMidi(r)) return { error: 'That region is gone.' };
        if (!['flac', 'wav'].includes(msg.ext)) return { error: 'A bounce is FLAC or WAV.' };
        if (sizeBad) return sizeError;
        const pre = jamInt(msg.pre, 0, JAM.PRE_MAX),
          tail = jamInt(msg.tail ?? 0, 0, JAM.TAIL_MAX),
          end = jamInt(msg.end, 1, HOUR + JAM.PRE_MAX + JAM.TAIL_MAX),
          v = jamInt(msg.v, 0, 2 ** 31);
        if ([pre, tail, end, v].includes(undefined)) return { error: 'That bounce has no place on the timeline.' };
        // shortcut: the old bounce still counts against the caps, and the bytes count under the region maker's name
        // (jamUsed reads the clip's by); upgrade if bounces fill rooms
        const full = jamRoom(songs, msg.size, me, caps);
        if (full) return { error: full };
        return { upload: { song: song.id, track: track.id, bounce: r.id, name: plain(msg.name, 40), ext: msg.ext, size: msg.size, pre, tail, end, v, ...(caps.drive && { drive: true }), ...editor } };
      }
      if (msg.clip !== undefined) {
        // or a move: a take in room storage to the linked Drive, same bytes (jamMove); anyone may
        if (!caps.drive) return { error: 'Link a Google Drive first (Room settings) to move takes there.' };
        const f = clip && filesOf(clip).find((x) => x.blob === (msg.blob ?? clip.blob)); // a take folder's lane: its own file
        if (!f) return { error: 'That take is gone.' };
        if (f.drive) return { error: 'That take is on the Drive already.' };
        if (!Number.isInteger(f.size) || f.size < 1) return { error: "That take's size is unknown." };
        const full = jamRoom(songs, f.size, { name: f.by }, caps); // its maker's bytes, as on the Drive
        if (full) return { error: full };
        return { upload: { song: song.id, track: track.id, clip: clip.id, blob: f.blob, name: plain(msg.name, 40), ext: f.ext ?? clip.ext, size: f.size, drive: true, move: true, ...editor } };
      }
      if (msg.track !== undefined && !track) return { error: 'That track is gone.' };
      if (track?.sound) return { error: 'Audio goes on an audio track: this one plays an instrument.' };
      if (!track && tracksFull()) return tracksFull();
      // into: a take recorded over that clip of the track goes into it as new lanes (intoFolder), not a clip of its own
      const into = msg.into === undefined ? undefined : track?.clips.find((x) => x.id === msg.into);
      if (msg.into !== undefined && !into) return { error: 'That take is gone.' };
      if (into && (into.lanes?.length ?? 1) + (Array.isArray(msg.lanes) ? msg.lanes.length : 1) > JAM.LANES) return { error: `A take folder holds ${JAM.LANES} takes. Delete some first.` };
      if (!into && clipsFull()) return clipsFull();
      if (piecesFull()) return piecesFull();
      if (!JAM.EXTS.includes(msg.ext)) return { error: 'WAV, AIFF, FLAC, Ogg or MP3 only.' };
      if (sizeBad) return sizeError;
      const place = placeOf(msg);
      const lanes = msg.lanes === undefined ? undefined : Array.isArray(msg.lanes) && msg.lanes.length <= JAM.LANES ? msg.lanes.map(placeOf) : [undefined];
      if (!place || lanes?.some((l) => !l)) return { error: 'That take has no place on the timeline.' };
      // dry: the take's dry copy stays on this computer (the clip's dry), the key main gave the take
      const dry = msg.dry === undefined ? undefined : typeof msg.dry?.key === 'string' && /^[\w-]{1,64}$/.test(msg.dry.key) ? { key: msg.dry.key } : null;
      // a key on someone else's file: refused (their app would forget its dry copy with this clip)
      // uploaded, anyone may name it: a rebounce of it keeps the old sound one click away
      const theirs = dry && !dryStored(songs, dry.key) && jamFiles(songs).some((f) => f.dry?.key === dry.key && !(f.byKey ? myKey(f, me) : f.by === me.name));
      if (dry === null || theirs) return { error: "That take's dry copy has a bad name." };
      const full = jamRoom(songs, msg.size, me, caps);
      if (full) return { error: full };
      const lane = lanes && (jamInt(msg.lane, 0, lanes.length - 1) ?? lanes.length - 1); // the pass that plays: the last full one
      return {
        upload: {
          song: song.id,
          track: track?.id,
          name: plain(msg.name, 40),
          ext: msg.ext,
          size: msg.size,
          ...place,
          ...(lanes?.length && { lanes, lane }),
          ...(into && { into: into.id }),
          ...(dry && { dry }),
          ...(caps.drive && { drive: true }),
          ...editor
        }
      };
    }
    case 'dry': {
      // upload a take's dry copy (#476): its maker only, once; jamAdd sets it on every clip and lane with the key
      const key = typeof msg.key === 'string' && /^[\w-]{1,64}$/.test(msg.key) ? msg.key : undefined;
      if (!key || !clipsOf(song).flatMap(filesOf).some((f) => f.dry?.key === key)) return { error: 'That take is gone.' };
      if (jamFiles(songs).some((f) => f.dry?.key === key && !(f.byKey ? myKey(f, me) : f.by === me.name))) return { error: 'Only its maker can upload a dry take.' };
      if (dryStored(songs, key)) return { error: 'That dry take is uploaded already.' };
      if (!['flac', 'wav'].includes(msg.ext)) return { error: 'A dry take is FLAC or WAV.' };
      if (sizeBad) return sizeError;
      const full = jamRoom(songs, msg.size, me, caps);
      if (full) return { error: full };
      return { upload: { song: song.id, dryKey: key, name: 'Dry take', ext: msg.ext, size: msg.size, ...(caps.drive && { drive: true }), ...(song.editors === 'creator' && { editor: true }) } };
    }
  }
  return { error: 'Unknown jam change.' };
}
const CLOSED = "Only the song's maker or a room admin can record or edit this song.";
const LOOP_BARS = 20000; // an hour at 300 BPM, one beat a bar, is 18000
// what someone else's lock on a track refuses there (a take onto it, an import, a retake into or move of its takes too); its mix stays open
const HELD = ['deltrack', 'clip', 'copy', 'split', 'join', 'delclip', 'dellane', 'upload', 'midi'];
const newTrack = (song, name, me, sound?) => ({
  id: song.next,
  name: plain(name, 40) || `${me.name}'s track`,
  by: me.name,
  ...byKeyOf(me),
  gain: 1,
  pan: 0,
  stereo: true,
  mute: false,
  ...(sound && { sound }),
  clips: []
});
// a song after jamAdd changed a region (a bounce, a retake into a folder): its notes settled
const withNotes = (old, s) => (old.comments ? { ...s, comments: settle(old, s.tracks, old.comments) } : s);
// what an upload changed: what jamDone saves and frees, or why it couldn't
type JamAdded = { error?: string; song?: any; songs?: any[]; take?: boolean; freed?: any[]; trash?: any[] };
// The bytes of an upload (from jamChange) arrived and were stored as blob: { song } with the new clip (in its track, or
// a new one if it went meanwhile; into: as new lanes of that clip, or a clip of its own if it went or is full), or
// { error } (the song went, or the room filled up meanwhile: the server deletes the blob).
function jamAdd(songs, up, blob, me, { now = Date.now(), ...caps }: JamCaps & { now?: number } = {}): JamAdded {
  const song = songs.find((s) => s.id === up.song);
  if (!song) return { error: 'That song is gone.' };
  if (song.editors === 'creator' && !up.editor) return { error: CLOSED };
  const full = jamRoom(songs, up.size, me, { ...caps, drive: up.drive });
  if (full) return { error: full };
  if (up.dryKey) return dryAdd(songs, up, blob, me);
  // a named dry copy that is uploaded: the stored one, whole
  const dry = up.dry && (dryStored(songs, up.dry.key) ?? up.dry);
  let track = song.tracks.find((t) => t.id === up.track),
    next = song.next;
  if (up.bounce !== undefined) {
    // a MIDI region's new bounce: up to date only if its notes didn't change meanwhile (v)
    const r = track?.clips.find((c) => c.id === up.bounce);
    if (!isMidi(r)) return { error: 'That region is gone.' };
    const { drive, stale, ...n } = { ...r, blob, ext: up.ext, size: up.size, in: up.pre, tail: up.tail, end: up.end };
    if (up.drive) n.drive = true;
    if (r.v !== up.v) n.stale = true;
    const s = withNotes(song, { ...song, changed: now, tracks: song.tracks.map((t) => (t === track ? { ...t, clips: t.clips.map((c) => (c === r ? n : c)) } : t)) });
    return {
      song: s,
      ...freedOf(
        filesOf(r),
        songs.map((x) => (x === song ? s : x))
      )
    }; // the old bounce, unless a split part still plays it
  }
  const { start, in: at, length, lanes, lane, ext, size } = up;
  const folder = up.into !== undefined && track?.clips.find((c) => c.id === up.into);
  const pieces = folder && JAM.SEGMENTS - segmentsOf(song) + (folder.comp?.length || 1); // what the folder may play
  const retake =
    folder && intoFolder(folder, lanes ?? [{ start, in: at, length }], { blob, ext, size, by: me.name, ...byKeyOf(me), ...(up.drive && { drive: true }), ...(dry && { dry }) }, pieces);
  // a clip of its own instead (the folder went, is full, or the take missed it): the take cap, as its ticket was never counted against it
  if (!retake && up.into !== undefined && clipsOf(song).length >= JAM.CLIPS) return { error: `A song holds ${JAM.CLIPS} takes. Delete some first.` };
  // take: room-core.ts jamDone says so in the song's chat
  if (retake) return { take: true, song: withNotes(song, { ...song, changed: now, tracks: song.tracks.map((t) => (t === track ? { ...t, clips: t.clips.map((c) => (c === folder ? retake : c)) } : t)) }) };
  if (!track && song.tracks.length >= JAM.TRACKS) return { error: `A song holds ${JAM.TRACKS} tracks. Delete one first.` };
  if (!track) track = newTrack({ next: next++ }, up.name, me);
  const clip = {
    id: next++,
    blob,
    ext,
    by: me.name,
    ...byKeyOf(me),
    size,
    ts: now,
    start,
    in: at,
    length,
    ...(lanes && { lanes, lane, ...lanes[lane] }),
    ...(up.drive && { drive: true }),
    ...(dry && { dry })
  };
  const t = { ...track, clips: [...track.clips, clip] };
  const tracks = song.tracks.includes(track) ? song.tracks.map((x) => (x === track ? t : x)) : [...song.tracks, t];
  return { take: true, song: { ...song, next, changed: now, tracks } };
}
// A dry take's bytes are stored as blob (jamAdd's `dry` upload): { songs } with it on every clip and lane that names the
// key, a duplicated song's too (each song is saved and sent as usual; their changed times stay: nothing sounds different),
// or { error } (every such take went, or it was uploaded meanwhile).
function dryAdd(songs, up, blob, me) {
  const files = jamFiles(songs).filter((f) => f.dry?.key === up.dryKey);
  if (!files.length) return { error: 'That take is gone.' };
  if (dryStored(songs, up.dryKey)) return { error: 'That dry take is uploaded already.' };
  const set = (x) => (x.dry?.key === up.dryKey ? { ...x, dry: { ...x.dry, blob, ext: up.ext, size: up.size, by: me.name, ...(up.drive && { drive: true }) } } : x);
  return {
    songs: songs
      .filter((s) => clipsOf(s).flatMap(filesOf).some((f) => f.dry?.key === up.dryKey))
      .map((s) => ({ ...s, tracks: s.tracks.map((t) => ({ ...t, clips: t.clips.map((c) => ({ ...set(c), ...(c.lanes && { lanes: c.lanes.map(set) }) })) })) }))
  };
}
// A move's bytes are on the Drive as file (jamChange's move upload): { song } with every clip and lane that plays the
// stored blob (a split's parts, a take folder's retake) swapped to the file (drive: true, places kept) and freed: [the stored blob]
// unless a duplicated song still plays it, or
// { error } (the take went, was moved meanwhile, or someone else is recording on its track). The song's changed time
// stays: where the bytes live is no musical change.
function jamMove(songs, up, file, { locks = [] }: any = {}) {
  const held = locks.find((l) => l.id !== up.id && l.song === up.song && (!l.tracks || l.tracks.includes(up.track)));
  if (held) return { error: `${held.name} is recording: wait for the take.` };
  const song = songs.find((s) => s.id === up.song);
  if (song?.editors === 'creator' && !up.editor) return { error: CLOSED };
  const track = song?.tracks.find((t) => t.id === up.track);
  const clip = track?.clips.find((c) => c.id === up.clip);
  const f = clip && filesOf(clip).find((x) => x.blob === up.blob);
  if (!f || f.drive) return { error: 'That take is gone, or was moved already.' };
  const moved = (x) => (x?.blob === up.blob ? { ...x, blob: file, drive: true } : x);
  const swap = (x) => (x.dry ? { ...moved(x), dry: moved(x.dry) } : moved(x)); // an uploaded dry take moves as any file
  const tracks = song.tracks.map((t) => ({ ...t, clips: t.clips.map((c) => ({ ...swap(c), ...(c.lanes && { lanes: c.lanes.map(swap) }) })) }));
  const n = { ...song, tracks };
  return {
    song: n,
    ...freedOf(
      [f],
      songs.map((x) => (x === song ? n : x))
    )
  };
}
LIMITS.jamEdit = { n: 20, ms: 10000, error: 'Slow down: too many jam changes at once.' }; // room server: each is a write
LIMITS.jamUpload = { n: 10, ms: 60000, error: 'Slow down: too many uploads this minute.' }; // both servers, per address
// An upload's first bytes match its extension (pf-host picks its decoder by extension: never feed one another format,
// or an executable). Lenient where real files vary: an ID3 tag before FLAC, RF64/BW64 WAVs, AIFC, junk before MP3 frames.
// partial: b is only the upload's start (the servers' first 1 MB), so an ID3 tag running past it (big cover art) passes.
const hasAt = (b, at, t) => [...t].every((c, i) => b[at + i] === c.charCodeAt(0));
function audioOk(ext, b, partial = false, wide = false) {
  if (!b || b.length < 12) return false;
  if (ext === 'flac') return hasAt(b, 0, 'fLaC') || hasAt(b, 0, 'ID3');
  if (ext === 'wav') return ['RIFF', 'RF64', 'BW64'].some((t) => hasAt(b, 0, t)) && hasAt(b, 8, 'WAVE');
  if (ext === 'aif' || ext === 'aiff') return hasAt(b, 0, 'FORM') && (hasAt(b, 8, 'AIFF') || hasAt(b, 8, 'AIFC'));
  if (ext === 'ogg') return hasAt(b, 0, 'OggS');
  if (ext === 'mp3') return mp3Ok(b, partial, wide);
  return false;
}
// a plausible MPEG audio frame header (sync; version, layer, bitrate and rate not reserved) in the first 4 KB after any
// ID3v2 tag (skipped by its size). shortcut: one header, not the next frame at its length; check that too if non-audio slips through
// wide: a file already in a room (0.3.0 took any bytes): the frame may come within its first MB (JAM.CHUNK), past 4 KB of junk. Never for uploads.
function mp3Ok(b, partial, wide) {
  let at = 0;
  if (hasAt(b, 0, 'ID3')) {
    if (b[3] < 2 || b[3] > 4 || [6, 7, 8, 9].some((i) => b[i] > 0x7f)) return false; // a tag's header: version 2.2-2.4, syncsafe size
    at = 10 + (b[5] & 0x10 ? 10 : 0) + ((b[6] << 21) | (b[7] << 14) | (b[8] << 7) | b[9]);
    if (partial && at + 4 > b.length) return true;
  }
  for (const end = Math.min(at + (wide ? JAM.CHUNK : 4096), b.length - 4); at <= end; at++) {
    const x = b[at + 1],
      y = b[at + 2];
    if (b[at] === 0xff && (x & 0xe0) === 0xe0 && (x & 0x18) !== 0x08 && (x & 0x06) !== 0 && y >> 4 !== 15 && (y & 0x0c) !== 0x0c) return true;
  }
  return false;
}
// { do: 'batch', song, ops: [1-16 edit ops on that song] }: the ops in order on a copy of the songs (each sees the one before),
// all or none: the first error refuses the batch with its text. One { song, freed?, trash? } as a single edit's: the files
// of every op, only those nothing in the final songs plays. jamChange runs it, so both servers take it without change.
const BATCH_NOT = ['batch', 'upload', 'lock', 'unlock', 'new', 'dupsong', 'delsong', 'open', 'riff', 'file', 'uploaded'];
function jamBatch(songs, msg, me, { now = Date.now(), ...opts }: JamCaps & { now?: number; locks?: any[] } = {}): any {
  const { ops } = msg;
  if (!Array.isArray(ops) || !ops.length || ops.length > 16) return { error: 'A batch holds 1 to 16 changes.' };
  let cur = songs;
  const gone: string[] = [],
    drive = new Set<string>();
  for (const op of ops) {
    if (!op || typeof op !== 'object' || typeof op.do !== 'string' || BATCH_NOT.includes(op.do) || (op.song !== undefined && op.song !== msg.song))
      return { error: "That change can't go in a batch." };
    const r: any = jamChange(cur, { ...op, song: msg.song }, me, { now, ...opts });
    if (r.error) return r;
    if (!r.song) return { error: "That change can't go in a batch." };
    cur = cur.map((s) => (s.id === r.song.id ? r.song : s));
    gone.push(...(r.freed ?? []), ...(r.trash ?? []));
    for (const b of r.trash ?? []) drive.add(b);
  }
  const used = new Set(jamFiles(cur).map((f) => f.blob)),
    free = [...new Set(gone)].filter((b) => !used.has(b)),
    freed = free.filter((b) => !drive.has(b)),
    trash = free.filter((b) => drive.has(b));
  return { song: cur.find((s) => s.id === msg.song), ...(freed.length && { freed }), ...(trash.length && { trash }) };
}
export { jamBatch, eqOf, JAM, ownerKeyOf, ownerKeysOf, jamList, jamShown, jamSongFor, jamChange, jamAdd, jamMove, jamLocksOf, recOf, jamFiles, jamInt, jamNum, audioOk, jamRoom, jamUsed, commentAt };

// ---------- riffs (renderer/riff.js): a short recording in a chat message, stored like a jam take (the same ticket and
// POST; worker: jam_chunks, host.ts: the jam folder) and counted in the jam caps (jamRoom's riffs). The message is a
// chat entry with riff: { blob, ext: 'mp3', size, length (seconds), peaks (0-1, the waveform) } and the text riffText,
// which older apps show. Its audio is freed when the message goes: a delete (messageChange's freed), the history trim,
// its channel deleted (each only when no other message, a forward, still lists the blob); the join's orphan cleanup keeps every riff's blob.
const RIFF = { SECONDS: 60, FILE_MAX: 2 * 2 ** 20, PEAKS: 100 }; // 60 s of MP3 at 192 kbps is ~1.4 MB
// A file shared in chat kept in the room's Google Drive (worker.js keepFile): at most a request Cloudflare's free plan takes;
// it counts in the room's Drive budget (jamRoom's kept)
const FILE_KEEP_MAX = 100e6;
// what the app sends: { length, peaks }, kept to 0.1 s and 0.01, peaks clamped to 0-1 (not a number: 0), at most
// PEAKS of them; undefined when length isn't over 0 or peaks isn't a list (a length over 60 s is cut to 60)
function riffOf(r) {
  const length = jamNum(r?.length, 0, RIFF.SECONDS);
  if (!(length > 0) || !Array.isArray(r.peaks)) return undefined;
  return { length: Math.round(length * 10) / 10, peaks: r.peaks.slice(0, RIFF.PEAKS).map((p) => Math.round((jamNum(p, 0, 1) ?? 0) * 100) / 100) };
}
const riffText = (length) => {
  const t = Math.round(length);
  return `🎸 Riff (${Math.floor(t / 60)}:${String(t % 60).padStart(2, '0')})`;
};
// the riffs among chat messages, as jamUsed counts them (by the sender's name, like takes)
// a forward shares its blob: counted once, under the oldest message (the original's sender), not the forwarder
const riffsIn = (msgs) => {
  const by = new Map();
  for (const m of msgs) if (m.riff && !(by.get(m.riff.blob)?.ts <= m.ts)) by.set(m.riff.blob, { blob: m.riff.blob, size: m.riff.size, by: m.name, ts: m.ts });
  return [...by.values()].map(({ ts, ...f }) => f);
};
// { t: 'jam', do: 'riff', channel, size, length, peaks } by member me: { upload } (the server hands out a ticket) or
// { error }. Always the room's own storage (never its Drive), never held up by the record lock. caps: jamRoom's.
function riffChange(songs, msg, me, channels, caps: JamCaps = {}) {
  if (!channels.includes(msg.channel)) return { error: 'That channel is gone.' };
  const riff = riffOf(msg);
  if (!riff) return { error: `A riff is up to ${RIFF.SECONDS} seconds.` };
  if (!Number.isInteger(msg.size) || msg.size < 1 || msg.size > RIFF.FILE_MAX) return { error: `A riff can be up to ${MB(RIFF.FILE_MAX)}.` };
  const full = jamRoom(songs, msg.size, me, { ...caps, drive: false });
  return full ? { error: full } : { upload: { riff: true, channel: msg.channel, ext: 'mp3', size: msg.size, ...riff } };
}
// A riff's bytes arrived and were stored as blob: { entry } (its chat message; the server gives it an id) or { error }
// (its channel went, or the room filled up meanwhile: the server deletes the blob)
function riffAdd(songs, up, blob, me, channels, { now = Date.now(), ...caps }: any = {}) {
  if (!channels.includes(up.channel)) return { error: 'That channel is gone.' };
  const full = jamRoom(songs, up.size, me, { ...caps, drive: false });
  if (full) return { error: full };
  return {
    entry: { channel: up.channel, from: me.id, name: me.name, ...byKeyOf(me), text: riffText(up.length), ts: now, riff: { blob, ext: up.ext, size: up.size, length: up.length, peaks: up.peaks } }
  };
}
export { RIFF, FILE_KEEP_MAX, riffOf, riffText, riffsIn, riffChange, riffAdd };
// ---------- chat files (#642 phase 1): a file or picture shared in chat on the room server is stored in the room like a
// riff (the same ticket and POST, jam_chunks, the room's cap and the account's ledger), so anyone in the room downloads
// it after its sender has gone. The message is files.js's 📎 one (its text and picture preview, checked as chatEntry
// checks them) with file: { blob, size }. Up to CHAT_FILE.MAX; a bigger file, a full room or server, or a self-hosted room
// (host.ts sends no welcome.fileMax) goes peer to peer as before. A file never counts in a member's own recordings
// (MEMBER_MAX: worker.js riffs() gives it no `by`). Kept KEEP_MS unless pinned, and a full room drops its oldest unpinned
// ones first (worker.js dropFiles): never takes or riffs. A message's file can't be posted or forwarded by a member.
const CHAT_FILE = { MAX: 25 * 2 ** 20, KEEP_MS: 30 * 864e5 };
const FILE_TEXT = /^📎 .+ \([^)]*\)\n\[file:[\w-]{8,64}\]$/; // files.js sendFile's text
// { t: 'jam', do: 'file', req, channel, size, text, image?, w?, h? } by member me: { upload } or { error }. caps: jamRoom's.
function fileChange(songs, msg, me, channels, caps: JamCaps = {}) {
  if (!channels.includes(msg.channel)) return { error: 'That channel is gone.' };
  if (!Number.isInteger(msg.size) || msg.size < 1 || msg.size > CHAT_FILE.MAX) return { error: `Files up to ${MB(CHAT_FILE.MAX)} are kept in the room.` };
  if (typeof msg.text !== 'string' || msg.text.length > TEXT_MAX || !FILE_TEXT.test(msg.text)) return { error: "That isn't a file." };
  const full = jamRoom(songs, msg.size, me, { ...caps, drive: false, memberMax: Infinity });
  return full ? { error: full } : { upload: { file: true, channel: msg.channel, size: msg.size, text: msg.text, ...preview(msg) } };
}
// A chat file's bytes arrived and were stored as blob: { entry } (its message) or { error } (as riffAdd)
function fileAdd(songs, up, blob, me, channels, { now = Date.now(), ...caps }: any = {}) {
  if (!channels.includes(up.channel)) return { error: 'That channel is gone.' };
  const full = jamRoom(songs, up.size, me, { ...caps, drive: false, memberMax: Infinity });
  if (full) return { error: full };
  return { entry: { channel: up.channel, from: me.id, name: me.name, ...byKeyOf(me), text: up.text, ts: now, ...preview(up), file: { blob, size: up.size } } };
}
export { CHAT_FILE, fileChange, fileAdd };
// ---------- playing together in a voice channel (renderer/together.js): the room clock, a click for everyone, a jam song
// played for everyone. { t: 'time', c } is answered { t: 'time', c, s: the server's Date.now() } (c is the app's own
// clock, echoed), at most LIMITS.time per member, silently. { t: 'click', bpm, beats, at } (at: a room time, ms) and
// { t: 'play', song, from (samples), at, loop?: { from, to } (bars) } start; without bpm or song they stop. togetherOf
// gives what to relay to the sender's voice channel ({ ...it, id }), or null; never stored (the click stays in that
// channel's members' memory or attachments, for latecomers; so does a play in a song's jam voice, isJamVoice: a latecomer
// gets it after the click and starts where everyone is by now). `at` must be within 10 s of `now`, the server's Date.now()
// (an app whose clock isn't synced yet, or junk, would start everyone's beat grid far off).
const within = (v, lo, hi) => typeof v === 'number' && v >= lo && v <= hi; // NaN fails both
function togetherOf(msg, now) {
  const at = within(msg.at, now - 10000, now + 10000);
  if (msg.t === 'click') {
    if (msg.bpm === undefined) return { t: 'click' };
    return within(msg.bpm, 20, 300) && Number.isInteger(msg.beats) && within(msg.beats, 1, 12) && at ? { t: 'click', bpm: msg.bpm, beats: msg.beats, at: msg.at } : null;
  }
  if (msg.t === 'play') {
    if (msg.song === undefined) return { t: 'play' };
    const loop = msg.loop === undefined || (within(msg.loop?.from, 1, 9999) && within(msg.loop?.to, 1, 9999) && msg.loop.to > msg.loop.from);
    if (typeof msg.song !== 'string' || !/^[\w-]{1,64}$/.test(msg.song) || !within(msg.from, 0, 2 ** 40) || !at || !loop) return null;
    return { t: 'play', song: msg.song, from: msg.from, at: msg.at, ...(msg.loop && { loop: { from: msg.loop.from, to: msg.loop.to } }) };
  }
  return null;
}
LIMITS.time = { n: 20, ms: 10000, error: 'too many' }; // per member, dropped without a word: 8 round trips on joining, 8 on joining voice, a few to spare
LIMITS.together = { n: 10, ms: 10000, error: 'Slow down: too many changes to playing together.' }; // per address
// Clip that (renderer/clip.js): what the voice channel is told when someone turns the clip buffer on (the badge aside)
const clipNotice = (name) => `${name} turned on the clip buffer: the last few minutes of this call can be saved.`;
// A rejoin's running click ({ t: 'voice', click: { bpm, beats, at, id } }): it becomes the channel's only when nobody else is
// in that channel yet (a restarted room lost its click with its members' sockets). The click to keep and answer, or null.
// Its at is only the grid's phase: kept when it is a number no more than 10 s ahead (a slow bar's nearest line may be well
// behind), else now.
const clickBack = (c, now, id) => {
  const out = c && typeof c === 'object' && togetherOf({ ...c, t: 'click', at: now }, now);
  return out?.bpm ? { ...out, at: within(c.at, 0, now + 10000) ? c.at : now, id: Number.isInteger(c.id) ? c.id : id } : null;
};
// Seamless reconnect: { t: 'join', resume: { id, secret } } asks for the same member id back. The secret came in that id's
// welcome (welcome.resume); the servers keep only its SHA-256. Well-formed or null.
const resumeOf = (r) => (r && typeof r === 'object' && Number.isInteger(r.id) && r.id > 0 && typeof r.secret === 'string' && r.secret.length >= 16 && r.secret.length <= 64 ? r : null);
// Mute and Deafen on friends' call tiles (renderer/voice.js): { t: 'mic', muted, deafened }, taken only while in voice and in
// the roster only then. The flags to keep ({ muted?: true, deafened?: true }), or null for junk. Older apps ignore them.
const micOf = (msg) => (typeof msg.muted === 'boolean' && typeof msg.deafened === 'boolean' ? { ...(msg.muted && { muted: true }), ...(msg.deafened && { deafened: true }) } : null);
const sameMic = (a: any = {}, b: any = {}) => !!a.muted === !!b.muted && !!a.deafened === !!b.deafened;
export { togetherOf, clipNotice, clickBack, resumeOf, micOf, sameMic };

// ---------- status (people.js, #743): a custom status (one emoji and a line of plain text), a presence (none = online) and
// the DAW that's open (desktop, opt-in), carried by the roster (worker: the attachment's `st`; host.ts: the member's).
// invisible: the app lists them under Offline. Activities are only these names: renderer/native-pick.js's DAWS (shared.test.js).
const STATUS_MAX = 128;
const PRESENCES = ['idle', 'dnd', 'invisible'];
const DAW_NAMES = ['Reaper', 'Ableton Live', 'FL Studio', 'Cubase', 'Nuendo', 'Studio One', 'Bitwig Studio', 'Logic Pro', 'GarageBand', 'Pro Tools', 'Reason', 'Ardour'];
// { t: 'status', status, emoji, presence, activity }: only its valid parts (junk left out), so {} is online with nothing to say.
// Invisible says nothing more: the roster carries no line, emoji or DAW for anyone (an older app) to show.
const statusOf = (s): { status?: string; emoji?: string; presence?: string; activity?: string } => {
  if (s?.presence === 'invisible') return { presence: 'invisible' };
  const status = plain(s?.status, STATUS_MAX);
  return {
    ...(status && { status }),
    ...(reactionOk(s?.emoji) && { emoji: s.emoji }),
    ...(PRESENCES.includes(s?.presence) && { presence: s.presence }),
    ...(DAW_NAMES.includes(s?.activity) && { activity: s.activity })
  };
};
// Clear after (the status picker): ms from now, or null for never; today ends at the next local midnight
const CLEAR_AFTER = { never: null, '30m': 30 * 60000, '1h': 3600000, '2h': 2 * 3600000, '4h': 4 * 3600000, today: 'today' };
const clearAt = (k, now = Date.now()) => {
  const v = CLEAR_AFTER[k];
  if (v === undefined || v === null) return null;
  if (v !== 'today') return now + v;
  const d = new Date(now);
  return d.setHours(24, 0, 0, 0);
};
export { STATUS_MAX, PRESENCES, DAW_NAMES, statusOf, CLEAR_AFTER, clearAt };
// ---------- ring a friend into voice (renderer/people.js): { t: 'ring', to } from a member in voice. What `to` alone gets
// ({ t: 'ring', from, channel }: the caller's voice channel), { error } for the caller, or null (junk, yourself, or someone
// already in your channel: ignored). Never stored. `to` is that member, or undefined.
function ringOf(msg, me, to) {
  if (!Number.isInteger(msg.to) || msg.to === me.id) return null;
  if (!me.voice) return { error: 'Join a voice channel first, then ring them.' };
  if (!to) return { error: "They aren't in the room anymore." };
  return to.voice === me.voice ? null : { t: 'ring', from: me.id, channel: me.voice };
}
LIMITS.ring = { n: 1, ms: 30000, error: 'You just rang them: wait 30 seconds before ringing again.' }; // per caller address → callee id (a rejoin keeps it)
LIMITS.rings = { n: 5, ms: 60000, error: 'Slow down: too many rings this minute.' }; // per address
export { ringOf };
// ---------- scheduled jams (renderer/events.ts): a room's events, [{ id, title, when (ms), voice?, by, byKey?, going: [names] }],
// one stored value (room server: storage 'events'; host.ts: chat.json's "!events"), written only on a change. Anyone adds
// one (going to it); Going is by name; its maker (byKey when it has one, else the name) or an admin edits or deletes it. At most
// EVENTS.MAX; one a day past its time is dropped (eventsNow, on every read). Reminders are each app's own timers.
const EVENTS = { MAX: 20, TITLE: 80, GOING: 50, PAST_MS: 864e5, AHEAD_MS: 366 * 864e5 };
LIMITS.event = { n: 10, ms: 10000, error: 'Slow down: too many changes to scheduled jams.' }; // per address: each is a write
const eventsNow = (events, now = Date.now()) => (Array.isArray(events) ? events : []).filter((e) => e?.when > now - EVENTS.PAST_MS);
function eventChange(events, msg, me, { admin = false, voices = [], now = Date.now() }: any = {}) {
  events = eventsNow(events, now);
  if (msg.do === 'add') {
    const title = plain(typeof msg.title === 'string' ? msg.title.replace(/\s+/g, ' ') : '', EVENTS.TITLE); // no control or bidi characters
    const when = Math.round(Number(msg.when));
    if (!title) return { error: 'Give the jam a title.' };
    if (!(when >= now - 60000 && when <= now + EVENTS.AHEAD_MS)) return { error: 'Pick a time in the coming year.' };
    if (events.length >= EVENTS.MAX) return { error: `A room holds ${EVENTS.MAX} scheduled jams: delete one first.` };
    const e = { id: crypto.randomUUID().slice(0, 8), title, when, ...(voices.includes(msg.voice) && { voice: msg.voice }), by: me.name, ...byKeyOf(me), going: [me.name] };
    return { events: [...events, e].sort((a, b) => a.when - b.when) };
  }
  const e = events.find((x) => x.id === msg.id);
  if (!e) return { error: 'That scheduled jam is gone.' };
  if (msg.do === 'rsvp' && typeof msg.going === 'boolean') {
    const going = e.going.filter((n) => n !== me.name);
    if (msg.going && going.length >= EVENTS.GOING) return { error: `${EVENTS.GOING} people are going already.` };
    return { events: events.map((x) => (x === e ? { ...e, going: msg.going ? [...going, me.name] : going } : x)) };
  }
  if (msg.do === 'edit') {
    // title, time and channel (same checks as add); Going stays; a missing or unknown voice clears the channel
    if (!(admin || ownEvent(e, me))) return { error: 'Only whoever made it, or an admin, can change it.' };
    const title = plain(typeof msg.title === 'string' ? msg.title.replace(/\s+/g, ' ') : '', EVENTS.TITLE);
    const when = typeof msg.when === 'number' ? Math.round(msg.when) : NaN;
    if (!title) return { error: 'Give the jam a title.' };
    if (!(when === e.when || (when >= now - 60000 && when <= now + EVENTS.AHEAD_MS))) return { error: 'Pick a time in the coming year.' }; // the same time stays, even once started
    const { voice: _old, ...rest } = e;
    const edited = { ...rest, title, when, ...(voices.includes(msg.voice) && { voice: msg.voice }) };
    return { events: events.map((x) => (x === e ? edited : x)).sort((a, b) => a.when - b.when) };
  }
  if (msg.do === 'delete') {
    return admin || ownEvent(e, me) ? { events: events.filter((x) => x !== e) } : { error: 'Only whoever made it, or an admin, can delete it.' };
  }
  return { error: 'Unknown change to a scheduled jam.' };
}
const ownEvent = (e, me) => (e.byKey ? myKey(e, me) : e.by === me.name); // its maker: byKey when it has one, else the name
// The events as member me gets them ({t:'events'}): never a byKey (#401, as jamShown), and mine: the ids me made (delete buttons)
function eventsFor(events, me) {
  const now = eventsNow(events);
  return { t: 'events', events: now.map(({ byKey, ...e }) => e), mine: now.filter((e) => ownEvent(e, me)).map((e) => e.id) };
}
export { EVENTS, eventsNow, eventChange, eventsFor };

// Lite join (#542): { t: 'join', lite: { since: { <channel>: ts } } } for a room the app isn't showing. No resume and no
// history: only each channel's messages after its since (at most LITE_SEND), and each channel's newest ts (as peek).
// The since time per channel of the room (0 when missing or junk), or null: a full join.
const LITE_SEND = 50;
const liteOf = (l, channels) => (l && typeof l === 'object' ? Object.fromEntries(channels.map((c) => [c, Number.isFinite(l.since?.[c]) ? l.since[c] : 0])) : null);
export { LITE_SEND, liteOf };

// The links the room server may look up for a GIF (#709): renderer/pics.ts gifLookup, the app's own list (GIF_SITES)
import { gifLookup, gifSite } from '../renderer/pics.ts';
// A link the room server may fetch to find its GIF (worker.ts fetchPreview, #709; only if gifLookup), or a redirect's
// Location (base: the URL redirected from): https on its default port, no login, a public name (never an IP address, localhost or a
// local-only name), 500 characters at most. Its URL without the #hash, or null.
function publicPage(link, base) {
  let u;
  try {
    u = new URL(link, base);
  } catch {
    return null;
  }
  u.hash = '';
  const h = u.hostname.replace(/\.$/, '');
  if (u.protocol !== 'https:' || u.username || u.password || u.port || !h.includes('.')) return null;
  if (/^[\d.]+$|^\[|(^|\.)(localhost|local|internal|lan|home\.arpa|in-addr\.arpa|ip6\.arpa)$/i.test(h)) return null; // (URL writes every IPv4 form as a.b.c.d)
  return u.href.length <= 500 ? u.href : null;
}
export { publicPage, gifLookup, gifSite };

// ---------- baby talk (#683, #718): /babytalk (admins) turns every new chat message in the room into baby talk, on the
// server, so every app sees the same. Code, links, @mentions, #channels, :emoji:, a file's 📎 line and tag, and phrases
// that set off chat effects (renderer/beth.ts) are left as typed, so the effects still fire; "chocolate milk" alone becomes
// "choccy miwkies", which beth.ts CHOCO knows too. Seeded by the text, so the same message always comes out the same.
import { BETH, CHOCO } from '../renderer/beth.ts'; // (eeNorm and squeeze: required above, for /ee)
LIMITS.babytalk = { n: 5, ms: 10000, error: 'Slow down: too many changes at once.' }; // per address: each is a write and a notice to everyone
// on: a new seed each time, saved with the setting and sent with it, so every app draws the same babies (beth.ts babyFace)
const babySeed = () => 1 + Math.floor(Math.random() * 0x7ffffffe);
const babySeedOf = (v) => (v === true ? 1 : Number.isInteger(v) && v > 0 ? v : 0); // the stored setting (true: before #718); 0: off
const BABY_KEEP = new RegExp(
  [String.raw`\x60\x60\x60[\s\S]*?\x60\x60\x60|\x60[^\x60\n]*\x60|https?:\/\/\S+|[@#]\S+|:[a-z0-9_]{2,32}:|📎[^\n]*|\[file:[\w-]+\]|\b(?:jam|pf):\S+`, BETH.source, CHOCO.source].join('|'),
  'giu'
);
const CHOCO_TYPED = /^choco(?:late)?[\s-]*milk$/i;
// words a baby says instead (an array: one of them, by the seed); each counts toward the third of a message's words
const BABY_SWAPS = Object.assign(Object.create(null), {
  hello: 'hewwo',
  hi: 'hewwo',
  hey: 'hewwo',
  you: 'you-wou',
  little: 'widdle',
  cute: 'cutie-wootie',
  love: 'wuv',
  yes: 'yesh',
  yeah: 'yesh',
  no: 'no-no',
  mom: 'mama',
  mother: 'mama',
  mum: 'mama',
  dad: 'dada',
  father: 'dada',
  food: 'num-nums',
  eat: 'nom',
  sleep: 'sleepy-weepy',
  tired: 'sweepy',
  hungry: 'hungwy',
  scared: 'scawed',
  stomach: 'tummy',
  belly: 'tummy',
  dog: ['doggo', 'puppers'],
  cat: 'kitty',
  bottle: 'ba-ba',
  blanket: 'bankie',
  diaper: 'nappy',
  friend: 'fwiend',
  friends: 'fwiends',
  guitar: 'geetaw',
  drums: 'bang-bangs',
  song: 'songy-wongy',
  mixer: 'mixy-wixy',
  record: 'wecowd',
  milk: 'miwkies',
  snack: 'snackie',
  snacks: 'snackies',
  water: 'wa-wa',
  bed: 'beddy-bye',
  toy: 'toysie',
  bath: 'baffy',
  play: 'pway-pway',
  thanks: 'fankies',
  please: 'pwease-pwease',
  sorry: 'sowwy-wowwy',
  bad: 'naughty',
  good: 'goodie-goodie',
  big: 'biggie',
  fun: 'funsies',
  nothing: 'nuffin'
});
// how a baby says these: free, like r/l → w
const BABY_SOUNDS = Object.assign(Object.create(null), {
  the: 'da',
  this: 'dis',
  that: 'dat',
  these: 'dese',
  those: 'dose',
  with: 'wif',
  think: 'fink',
  thing: 'fing',
  things: 'fings',
  mouth: 'mouf'
});
const BABY_SAYS = ['*giggles*', '*hic*', '*sucks thumb*', '*dwools*', 'goo goo ga ga', '*bwows waspbewwy*', 'waaah', '*cwaps hands*'];
const BABY_TAILS = [' uwu', ' owo', ' >w<', ' 🍼', ' 👶', ' 🧸', '']; // a sentence's ending, by the seed
// baby talk's own words stay as they are when converted again
const BABY_DONE = new Set(
  [...Object.values(BABY_SWAPS).flat(), ...Object.values(BABY_SOUNDS), ...BABY_SAYS, 'fank yew me is choccy miwkies']
    .flatMap((v: string) => v.match(/\p{L}+/gu) ?? [])
    .filter((x) => !(x in BABY_SWAPS) && !(x in BABY_SOUNDS))
);
// converted before (an edit of a converted message): only the free sounds for its new words, no more extras
const BABY_AGAIN = new RegExp(`${BABY_SAYS.map((s) => s.replace(/\*/g, '\\*')).join('|')}|\\s(?:uwu|owo|>w<|🍼|👶|🧸)(?=[.!?]*(?:\\s|$))`, 'iu');
const babyMix = (h, k) => {
  h = Math.imul(h ^ Math.imul(k + 1, 0x9e3779b1), 0x85ebca6b);
  h = Math.imul(h ^ (h >>> 13), 0xc2b2ae35);
  return (h ^ (h >>> 16)) >>> 0;
};
const babyHash = (s, h = 2166136261) => [...s].reduce((h, c) => Math.imul(h ^ c.codePointAt(0), 16777619), h) >>> 0;
const escapeRe = (s) => s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
// a room's /ee phrase (stored as eeNorm gives it) as typed: any case, letters held ("sooo"), apostrophes, any gap between words
const eeSpan = (p) => `(?<![\\p{L}\\p{N}])${[...squeeze(p)].map((c) => (c === ' ' ? '[^\\p{L}\\p{N}]+' : `${escapeRe(c)}+['’]?`)).join('')}(?![\\p{L}\\p{N}])`;
const sentenceEnd = (last) => (last ? /(\p{L})([.!?]+(?=\s|$)|$)/gu : /(\p{L})([.!?]+(?=\s|$))/gu); // the message's end ends one too
// text as baby talk; anything but a string comes back as it was. names: the room's members, so "@Mary Lou" stays whole;
// ee: the room's /ee phrases, kept as typed like the other effects' phrases. light: only the free sounds (r/l → w, th → d),
// never longer than the text: what a message gets when the full treatment would pass TEXT_MAX.
function babyTalk(text, { names = [], ee = [] }: any = {}, light = false) {
  if (/^\[sticker: [a-z0-9_]{2,32}\]$/.test(text)) return text; // a sticker (#623) stays one
  if (typeof text !== 'string') return text;
  const extra = [...[...names].sort((a, b) => b.length - a.length).map((n) => `@${escapeRe(n)}(?!\\w)`), ...ee.filter((p) => typeof p === 'string' && squeeze(p).length > 1).map(eeSpan)];
  const keep = extra.length ? new RegExp(`${extra.join('|')}|${BABY_KEEP.source}`, 'giu') : BABY_KEEP;
  const gaps = [],
    kept = [];
  let at = 0;
  for (const m of text.matchAll(keep)) {
    gaps.push(text.slice(at, m.index));
    kept.push(m[0]);
    at = m.index + m[0].length;
  }
  gaps.push(text.slice(at));
  const words = gaps.join(' ').match(/\p{L}+/gu) ?? [];
  const caps = words.join('').length >= 3 && !/\p{Ll}/u.test(words.join('')); // ALL CAPS stays caps
  const plainOnly = light || BABY_AGAIN.test(text);
  const h = babyHash(text);
  // 1–2 interjections, at different sentence ends, never the same one twice. A message ending in a kept span (a link,
  // "chocolate milk"; not a file's tag) ends a sentence there too.
  const tailEnd = !plainOnly && kept.length > 0 && words.length > 0 && !/\p{L}/u.test(gaps.at(-1)) && !/\[file:[\w-]+\]\s*$/.test(text); // not after a file's tag
  const ends = gaps.reduce((n, g, i) => n + (g.match(sentenceEnd(i === gaps.length - 1)) ?? []).length, 0) + tailEnd;
  const says = new Map();
  if (!plainOnly && ends) {
    const a = babyMix(h, 1) % ends,
      say = babyMix(h, 2) % BABY_SAYS.length;
    says.set(a, BABY_SAYS[say]);
    if (ends > 1 && babyMix(h, 3) % 2) says.set((a + 1 + (babyMix(h, 4) % (ends - 1))) % ends, BABY_SAYS[(say + 1 + (babyMix(h, 5) % (BABY_SAYS.length - 1))) % BABY_SAYS.length]);
  }
  const fit = (w, out) => (caps || (w.length > 1 && w === w.toUpperCase()) ? out.toUpperCase() : /^\p{Lu}/u.test(w) ? out[0].toUpperCase() + out.slice(1) : out);
  const sound = (w) => {
    const lw = w.toLowerCase();
    if (BABY_DONE.has(lw)) return w;
    if (lw in BABY_SOUNDS) return fit(w, BABY_SOUNDS[lw]);
    return w
      .replace(/^th/i, (t) => (t[0] === 'T' ? 'D' : 'd'))
      .replace(/[rl]/g, 'w')
      .replace(/[RL]/g, 'W');
  };
  // the words that could change, and how; then at most a third of the message's words do: swaps first, spread by the seed
  const WORD = /thank you(?!\p{L})|\bI(?: am|['’]m)(?!\p{L})|\p{L}+/giu;
  const outs = new Map(),
    pris = [];
  let iSeen = 0,
    mine = false;
  const candidate = (w, i, s, k) => {
    const lw = w.toLowerCase();
    if (/^(?:thank you|i(?: am|['’]m))$/i.test(w)) return [0, lw.startsWith('thank') ? fit(w, 'fank yew') : caps ? 'ME IS' : 'me is'];
    if (BABY_DONE.has(lw) || s[i - 1] === '-' || s[i + w.length] === '-') return null; // not inside "no-no"
    const swap = BABY_SWAPS[lw];
    if (swap) return [0, fit(w, Array.isArray(swap) ? swap[babyMix(h, 10 + k) % swap.length] : swap)];
    if (lw === 'i') return iSeen++ % 2 === h % 2 ? [1, caps ? 'ME' : 'me'] : null; // sometimes
    if (lw === 'my' && !mine && /^\s+(?!(?:little|widdle)(?!\p{L}))\p{L}/iu.test(s.slice(i + 2))) return ((mine = true), [1, fit(w, 'my widdle')]); // once
    if (/^[bcdgkmnpst]\p{L}{3}/iu.test(w) && !(lw in BABY_SOUNDS) && babyMix(h, 100 + k) % 5 === 0) {
      const out = sound(w);
      return [2, `${out[0]}-${out[0]}-${out}`]; // a stutter
    }
    return null;
  };
  let k = 0;
  if (!plainOnly)
    for (const g of gaps)
      for (const m of g.matchAll(WORD)) {
        const c = candidate(m[0], m.index, g, k);
        if (c) (outs.set(k, c[1]), pris.push([c[0], babyMix(h, 300 + k), k]));
        k++;
      }
  const budget = Math.max(1, Math.floor(words.length / 3));
  const stutters = pris
    .filter((p) => p[0] === 2)
    .sort((a, b) => a[1] - b[1])
    .slice(2); // two at most
  const chosen = new Set(
    pris
      .filter((p) => !stutters.includes(p))
      .sort((a, b) => a[0] - b[0] || a[1] - b[1])
      .slice(0, budget)
      .map((p) => p[2])
  );
  let wi = 0,
    end = 0;
  const deco = (k) => {
    const say = says.get(k) ?? '',
      tail = plainOnly ? '' : BABY_TAILS[babyMix(h, 200 + k) % BABY_TAILS.length];
    return [caps ? tail.toUpperCase() : tail, say && ` ${caps ? say.toUpperCase() : say}`];
  };
  const talk = (s, last) =>
    s
      .replace(WORD, (w) => {
        const k = wi++;
        return chosen.has(k) ? outs.get(k) : w.replace(/\p{L}+/gu, sound);
      })
      .replace(sentenceEnd(last), (_, l, p) => {
        const [tail, say] = deco(end++);
        return l + tail + p + say;
      });
  let out = '';
  kept.forEach((k, i) => (out += talk(gaps[i], false) + (!light && CHOCO_TYPED.test(k) ? fit(k, 'choccy miwkies') : k)));
  out += talk(gaps.at(-1), true);
  if (tailEnd) {
    const [tail, say] = deco(end);
    out = out.replace(/([.!?]*)(\s*)$/, (_, p, sp) => tail + p + say + sp);
  }
  if (caps && !plainOnly && ends && !/WAAAH$/.test(out)) out += ' WAAAH';
  return !light && out.length > TEXT_MAX ? babyTalk(text, { names, ee }, true) : out;
}
const babyNotice = (me, on) => `🍼 ${me.name} turned ${on ? 'on' : 'off'} baby talk.`;
export { babyTalk, babyNotice, babySeed, babySeedOf };

// ---------- read state (#744): each account's last read message time per channel, kept by the room server
// A {channel: ts} from an app or a store: only channels ok() takes, whole-ms times in the past (a minute of clock skew
// allowed), at most READS_MAX entries; anything else is dropped
const READS_MAX = 100;
function readsOf(x: unknown, ok: (c: string) => boolean = () => true): Record<string, number> {
  const out: Record<string, number> = {};
  if (!x || typeof x !== 'object' || Array.isArray(x)) return out;
  for (const [c, ts] of Object.entries(x).slice(0, READS_MAX)) if (c.length <= 100 && Number.isSafeInteger(ts) && ts > 0 && ts <= Date.now() + 60e3 && ok(c)) out[c] = ts;
  return out;
}
// what in b is newer than in a: the newest read position wins (merged: { ...a, ...newerReads(a, b) })
const newerReads = (a: Record<string, unknown> | null | undefined, b: unknown): Record<string, number> =>
  Object.fromEntries(Object.entries(readsOf(b)).filter(([c, ts]) => ts > (Number(a?.[c]) || 0)));
// @name or @everyone as a word (the app's mentions; the room server's other-room summary counts them)
const mentionOf = (names: string[]) => new RegExp(String.raw`(?<!\w)@(${names.map(escapeRe).join('|')})(?!\w)`, 'gi');
export { READS_MAX, readsOf, newerReads, mentionOf, dict };
