// Chat and admin rules both room servers share: host.js (inside the app) and server/worker.js (Cloudflare; wrangler
// bundles this file). One copy, so the two servers can't drift apart.
const CHANNELS = ['general', 'random']; // a new room's text channels
const MAX_CHANNELS = 20;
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

const isChat = (msg, channels) => msg.t === 'chat' && channels.includes(msg.channel) && typeof msg.text === 'string' && !!msg.text.trim();
const chatEntry = (msg, me) => ({ channel: msg.channel, from: me.id, name: me.name, text: msg.text.slice(0, 4000), ts: Date.now(), ...preview(msg), ...replyOf(msg.reply) });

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
    return { entry: { ...m, text: msg.text.slice(0, 4000), edited: true } };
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

// /newchannel and /deletechannel: { channels, name } with the new list, or { error }.
function channelChange(channels, msg) {
  const name = channelName(msg.name);
  if (!name) return { error: 'A channel name is letters, numbers, - or _, up to 24.' };
  if (msg.do === 'newchannel') {
    if (channels.includes(name)) return { error: `#${name} already exists.` };
    if (channels.length >= MAX_CHANNELS) return { error: `A room can have ${MAX_CHANNELS} channels.` };
    return { name, channels: [...channels, name] };
  }
  if (!channels.includes(name)) return { error: `There's no #${name}.` };
  if (channels.length === 1) return { error: 'A room needs at least one channel.' };
  return { name, channels: channels.filter((c) => c !== name) };
}

module.exports = { CHANNELS, KEEP, SEND, PIC_KEEP, avatarOf, isChat, chatEntry, channelName, adminError, channelChange, isMessageChange, messageChange };
