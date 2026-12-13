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

const TEXT_MAX = 4000; // characters in a chat message or a direct message
const isChat = (msg, channels) => msg.t === 'chat' && channels.includes(msg.channel) && typeof msg.text === 'string' && !!msg.text.trim();
const chatEntry = (msg, me) => ({ channel: msg.channel, from: me.id, name: me.name, text: msg.text.slice(0, TEXT_MAX), ts: Date.now(), ...preview(msg) });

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

module.exports = { CHANNELS, KEEP, SEND, PIC_KEEP, LIMITS, avatarOf, isChat, chatEntry, channelName, adminError, channelChange, nameFrom, renameError, dmEntry, limited };
