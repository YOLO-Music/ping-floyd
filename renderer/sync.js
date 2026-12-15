// Which settings follow a signed-in account (server/accounts.js keeps them; renderer/account.js syncs them): localStorage
// keys by name or prefix, one value each, last write wins per key. Mixer scenes and strip presets sync (their devices are
// found by name on another computer; their plug-in states stay in userData; presetsGone: the deleted ones' ids, so a
// sync never brings one back). Anything else stays on the device: inputs, output, camera, speaker, zoom, jamOffset:*,
// takes, drafts, MIDI (it names a device), userData. A plain script that also sets module.exports: the page and the
// room server (wrangler bundles it) share this one copy.
const SYNC_KEYS = ['name', 'pic', 'profile', 'chatFont', 'rooms', 'ownerKey', 'notify', 'notifyToast', 'notifyBadge', 'notifyFlash', 'soundJoin', 'soundBoard', 'songLevel', 'msgSound', 'msgSoundKind', 'jamAlerts', 'dnd', 'people', 'pttKey', 'scenes', 'stripPresets', 'presetsGone'];
const SYNC_PREFIXES = ['adminKey:', 'notify:', 'notifyRoom:', 'mute:']; // a room admin's key, a room's channel levels and default, mutes (a time: the room's or `<url>:<channel>`), per room URL
const SYNC_MAX = 65536; // characters of one account's settings (JSON), checked by the server
const SYNC_PREFIX_MAX = 50; // keys per prefix
const isSynced = (k) => SYNC_KEYS.includes(k) || SYNC_PREFIXES.some((p) => k.startsWith(p) && k.length > p.length && k.length <= 200);

// A device's first sign-in: the account's rooms first, then this device's others (by address), 10 kept, as JSON
function roomsUnion(remote, local) {
  const list = (s) => { try { const r = JSON.parse(s ?? '[]'); return Array.isArray(r) ? r : []; } catch { return []; } };
  const all = list(remote);
  for (const r of list(local)) if (!all.some((x) => x?.address === r?.address)) all.push(r);
  return JSON.stringify(all.slice(0, 10));
}

// A short fingerprint of a value (FNV-1a, 32 bits): what the app last synced, so a change is seen without keeping a copy
function syncHash(s) {
  let h = 0x811c9dc5;
  for (let i = 0; i < s.length; i++) h = Math.imul(h ^ s.charCodeAt(i), 0x01000193);
  return (h >>> 0).toString(36) + s.length.toString(36);
}

if (typeof module !== 'undefined') module.exports = { SYNC_KEYS, SYNC_PREFIXES, SYNC_MAX, SYNC_PREFIX_MAX, isSynced, roomsUnion, syncHash };
