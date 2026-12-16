// Which settings follow a signed-in account (server/accounts.ts keeps them; renderer/account.ts syncs them): localStorage
// keys by name or prefix, one value each, last write wins per key. Mixer scenes and strip presets sync (their devices are
// found by name on another computer; their plug-in states stay in userData; presetsGone: the deleted ones' ids, so a
// sync never brings one back). Anything else stays on the device: inputs, output, camera, speaker, zoom, jamOffset:*,
// takes, drafts, MIDI (it names a device), userData. Strict TypeScript (S6, #505) that the page (Vite), the room server
// (wrangler's esbuild) and Node's tests (type stripping) all import as it is: one copy.
const SYNC_KEYS = [
  'name',
  'pic',
  'profile',
  'statusText',
  'statusEmoji',
  'statusUntil',
  'presence',
  'presenceUntil',
  'chatFont',
  'theme',
  'accent',
  'rooms',
  'roomsGone',
  'ownerKey',
  'notify',
  'notifyToast',
  'notifyBadge',
  'notifyFlash',
  'soundJoin',
  'soundMute',
  'soundBoard',
  'songLevel',
  'msgSound',
  'msgSoundKind',
  'jamVoice',
  'jamSongs',
  'jamTakes',
  'dnd',
  'people',
  'pttKey',
  'scenes',
  'stripPresets',
  'presetsGone',
  'saved'
];
const SYNC_PREFIXES = ['adminKey:', 'notify:', 'notifyRoom:', 'mute:']; // a room admin's key, a room's channel levels and default, mutes (a time: the room's or `<url>:<channel>`), per room URL
const SYNC_MAX = 65536; // characters of one account's settings (JSON), checked by the server
const SYNC_PREFIX_MAX = 50; // keys per prefix
const isSynced = (k: string) => SYNC_KEYS.includes(k) || SYNC_PREFIXES.some((p) => k.startsWith(p) && k.length > p.length && k.length <= 200);
// A removal ({ v: null }) is kept 60 days so the account's other devices learn of it (#599): twice a session (server/accounts.ts
// SESSION_MS checks), so a device that missed it is signed out first, and its next sign-in, a first one, skips removals
const GONE_KEEP = 60 * 864e5;
// The server's settings doc before a write (#599): removals and keys no longer synced dropped once GONE_KEEP old, so they
// never fill its 64 KB; a live value of a synced key always stays. Each account's doc is cleaned at its next write. true: it changed
// shortcut: an unsynced key's live value goes after GONE_KEEP too, so a server rolled back for longer drops a newer app's old values
function pruneSettings(doc: Record<string, { v: unknown; t: number }>, now: number) {
  let cut = false;
  for (const [k, e] of Object.entries(doc))
    if ((e.v === null || !isSynced(k)) && e.t < now - GONE_KEEP) {
      delete doc[k];
      cut = true;
    }
  return cut;
}

const list = (s: string | null | undefined): any[] => {
  try {
    const r = JSON.parse(s ?? '[]');
    return Array.isArray(r) ? r : [];
  } catch {
    return [];
  }
};
const ROOMS_GONE_MAX = 30; // roomsGone: the rooms forgotten on any device, newest kept
// Two devices' forgotten rooms ([{address, t}]), the newest forget per room, newest first, as JSON
function roomsGoneUnion(remote: string | null | undefined, local: string | null | undefined) {
  const by = new Map<string, { address: string; t: number }>();
  for (const g of [...list(local), ...list(remote)])
    if (typeof g?.address === 'string' && Number.isFinite(g.t) && !((by.get(g.address)?.t ?? -Infinity) >= g.t)) by.set(g.address, { address: g.address, t: g.t });
  return JSON.stringify([...by.values()].sort((a, b) => b.t - a.t).slice(0, ROOMS_GONE_MAX));
}
// Two devices' saved rooms united (#765, as scenes are), so neither loses one: per room the newer save (t, when it was
// joined: its password), minus the rooms forgotten (gone) since; newest first, the account's first among undated ones, 10 kept, as JSON
function roomsUnion(remote: string | null | undefined, local: string | null | undefined, gone: string | null | undefined) {
  const forgot = new Map<unknown, number>(list(gone).map((g) => [g?.address, g?.t])),
    by = new Map<string, { address: string; t?: number }>();
  for (const r of [...list(remote), ...list(local)]) {
    const had = by.get(r?.address);
    if (typeof r?.address === 'string' && (!had || (r.t ?? 0) > (had.t ?? 0))) by.set(r.address, r);
  }
  const kept = [...by.values()].filter((r) => !((forgot.get(r.address) ?? -1) >= (r.t ?? 0)));
  return JSON.stringify(kept.sort((a, b) => (b.t ?? 0) - (a.t ?? 0)).slice(0, 10));
}

// A short fingerprint of a value (FNV-1a, 32 bits): what the app last synced, so a change is seen without keeping a copy
function syncHash(s: string) {
  let h = 0x811c9dc5;
  for (let i = 0; i < s.length; i++) h = Math.imul(h ^ s.charCodeAt(i), 0x01000193);
  return (h >>> 0).toString(36) + s.length.toString(36);
}

// Secrets (room passwords, admin keys, the jam key) are encrypted on the device before they go up, end to end: AES-GCM
// with a key derived from the account password (syncKey: PBKDF2-SHA256, 600,000 iterations, on the account's own salt
// `ksalt`, which the server keeps and isn't secret), a random 12-byte IV per value and the key's name as additional
// data (a value can't be moved to another key). The server holds only {"enc":"v1","iv","ct"}; the key stays on the
// device (localStorage.accountKey), never sent. Fingerprints (syncHash) stay on the plaintext, so a new IV isn't a change.
const isSecret = (k: string) => k === 'rooms' || k === 'roomsGone' || k === 'ownerKey' || k.startsWith('adminKey:');
const SYNC_ITERATIONS = 600000;
const syncB64 = (bytes: Uint8Array) =>
  btoa(String.fromCharCode(...bytes))
    .replace(/\+/g, '-')
    .replace(/\//g, '_')
    .replace(/=+$/, '');
const syncBytes = (s: string) => Uint8Array.from(atob(s.replace(/-/g, '+').replace(/_/g, '/')), (c) => c.charCodeAt(0));
// An encrypted value's envelope, checked (a ciphertext of at most max characters), as its canonical JSON; else null
function sealedOf(v: string, max = 12000) {
  try {
    const o = JSON.parse(v);
    return o?.enc === 'v1' && Object.keys(o).length === 3 && /^[\w-]{16}$/.test(o.iv) && typeof o.ct === 'string' && /^[\w-]{22,}$/.test(o.ct) && o.ct.length <= max
      ? JSON.stringify({ enc: 'v1', iv: o.iv, ct: o.ct })
      : null;
  } catch {
    return null;
  }
}
async function syncKey(password: string, ksalt: string) {
  const base = await crypto.subtle.importKey('raw', new TextEncoder().encode(password), 'PBKDF2', false, ['deriveBits']);
  const salt = new TextEncoder().encode(`ping-floyd sync key v1:${ksalt}`); // its own context: never the sign-in's hash
  return syncB64(new Uint8Array(await crypto.subtle.deriveBits({ name: 'PBKDF2', hash: 'SHA-256', salt, iterations: SYNC_ITERATIONS }, base, 256)));
}
// The ownerKey (who made what) a room is sent (#418): our room server's rooms (server: its wss origin) get it as it is;
// any other host (a friend's app, host.js) one derived for that host's origin, which can't pass as you anywhere else.
// The parsed origin: an exact compare (no userinfo, look-alike or port tricks) and one key however the address is typed.
// shortcut: two hosts at one address (192.168.1.5 on two home networks) get the same key; a host keypair proving itself
// with a signed challenge if that matters (an id the host sends is its own choice, so it can't help)
async function roomOwnerKey(key: string, url: string, server: string) {
  const { origin } = new URL(url);
  if (origin === server) return key;
  const k = await crypto.subtle.importKey('raw', new TextEncoder().encode(key), { name: 'HMAC', hash: 'SHA-256' }, false, ['sign']);
  return syncB64(new Uint8Array(await crypto.subtle.sign('HMAC', k, new TextEncoder().encode(`ping-floyd owner key v1:${origin}`))));
}
const aesKey = (key: string, use: 'encrypt' | 'decrypt') => crypto.subtle.importKey('raw', syncBytes(key), 'AES-GCM', false, [use]);
async function sealValue(key: string, name: string, plain: string) {
  const iv = crypto.getRandomValues(new Uint8Array(12));
  const ct = await crypto.subtle.encrypt({ name: 'AES-GCM', iv, additionalData: new TextEncoder().encode(name) }, await aesKey(key, 'encrypt'), new TextEncoder().encode(plain));
  return JSON.stringify({ enc: 'v1', iv: syncB64(iv), ct: syncB64(new Uint8Array(ct)) });
}
// The plaintext, or null: not encrypted, another key (another password, a reset), another key's value, or tampered with
async function openValue(key: string, name: string, v: string) {
  try {
    const { iv, ct } = JSON.parse(sealedOf(v)!); // null: its destructuring throws, caught below
    return new TextDecoder().decode(await crypto.subtle.decrypt({ name: 'AES-GCM', iv: syncBytes(iv), additionalData: new TextEncoder().encode(name) }, await aesKey(key, 'decrypt'), syncBytes(ct)));
  } catch {
    return null;
  }
}

export {
  roomOwnerKey,
  isSynced,
  pruneSettings,
  GONE_KEEP,
  isSecret,
  syncHash,
  sealValue,
  sealedOf,
  openValue,
  roomsUnion,
  roomsGoneUnion,
  syncKey,
  SYNC_KEYS,
  SYNC_PREFIXES,
  SYNC_MAX,
  SYNC_PREFIX_MAX
};
