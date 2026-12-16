// ---------- account (optional; server/accounts.ts): sign in to keep your settings on every device. renderer/sync.js says
// which localStorage keys follow the account; the rest stays on the device. Guests never need it: nothing here runs
// for them but the join screen's link and User settings' row.
// On the device: localStorage.account is the session token; localStorage.accountKey the key that encrypts the synced
// secrets (rooms, admin keys, the jam key: sync.js sealValue), derived from the password at sign-in, sign-up, a reset
// and a password change, never sent (as safe as the plain room passwords beside it), and accountKsalt the account salt it
// came from (an answer with another one means the key is stale: signed out, sign in again); localStorage.accountSync
// is each synced key's [changed (ms), fingerprint of its value, waiting to go up]; sessionStorage.accountUser the name;
// localStorage.syncSkip the keys this device keeps to itself (its rooms and admin keys, when you said no at sign-in).
// Sign in with Discord (no password): no key, so the secrets stay on the device (keyless) until the account's password,
// or a Discord-only account's passphrase (Protect saved room passwords), is typed here.
// Sync: a scan every 2 s while signed in stamps what changed and sends it (last write wins per key, on the server);
// on launch (once per app session: not on a reconnect's reload) and on sign-in the account's settings come down, and
// the page reloads once if any changed, before boot.js joins, so every script reads them as it always has.
// The core: sign-in state and settings sync; Sign in with Discord is account-discord.ts, the dialog and the sign-in hint
// account-dialog.ts (both loaded just before this file: only handlers run at load, so this one paints).
// A page module, loaded just before menu.js (the chain: account-discord, account-dialog, account, menu).
import './account-dialog.js';
import { SERVER, storedJson, $, desktop, reloadForUpdate } from './app.js';
import { ownerKeysOld } from './connect.js';
import { goneFrom, goneUnion, listUnion } from './presets.js';
import { ask } from './admin.js';
import { discordCheck, discordReturn } from './account-discord.js';
import { keepRoomsHere, listDevices, paintAccount, showRecovery } from './account-dialog.js';
import { isSynced, isSecret, syncHash, sealValue, sealedOf, openValue, roomsUnion, roomsGoneUnion, syncKey } from './sync.js';
const ACCOUNT = `${SERVER.replace(/^ws/, 'http')}/account`; // web: its own origin; desktop: the room server
// a synced key's [changed (ms), fingerprint of its value, waiting to go up]; the account's doc: each key's value and time
type Stamp = [number, string | null, true?];
type Doc = Record<string, { v: string | null; t: number }>;
type Acct = {
  mode: 'in' | 'new' | 'code';
  info: { pass?: boolean; discord?: boolean } | null; // how the account signs in (listDevices)
  flow: string | null; // a Discord sign-in waiting
  linkedAs?: string | null;
  discordOn?: boolean;
  private?: boolean;
  scanTimer?: ReturnType<typeof setInterval>;
  pushTimer?: ReturnType<typeof setTimeout>;
  toastTimer?: ReturnType<typeof setTimeout>;
  pushing: boolean;
  wait: number;
  reload: boolean;
  late: boolean;
  full: Set<string>;
};
const acct: Acct = { mode: 'in', info: null, flow: null, pushing: false, wait: 0, reload: false, late: false, full: new Set() }; // full: keys the account had no room for
let stamps: Record<string, Stamp> = storedJson('accountSync', {});
const saveStamps = () => {
  if (localStorage.account) localStorage.accountSync = JSON.stringify(stamps);
};
const skipped = (): string[] => {
  const a = storedJson('syncSkip', []);
  return Array.isArray(a) ? a : [];
};
// Signed in with no sync key here (with Discord, before this device has the password or the passphrase): the secrets stay
// on this device, never sent (they'd go up in plain text) and never taken (they can't be opened)
const keyless = () => !!localStorage.account && !localStorage.accountKey;
// roomsGone only with rooms (#765): never a room address up from a device whose rooms stay on it
const synced = (k: string, skip = skipped()): boolean => (k === 'roomsGone' ? synced('rooms', skip) : isSynced(k) && !skip.includes(k) && !(isSecret(k) && keyless()));
const syncedNow = () => {
  const skip = skipped();
  return Object.fromEntries(
    Object.keys(localStorage)
      .filter((k) => synced(k, skip))
      .map((k) => [k, localStorage[k]])
  );
};
// ask() with an answer: true for its button, false for Cancel, Escape or ×
const askYes = (text: string, yes: string) =>
  new Promise<boolean>((r) => {
    ask(text, yes, () => r(true));
    $('confirm-dialog').addEventListener('close', () => setTimeout(() => r(false)), { once: true });
  });
const deviceLabel = () => {
  const ua = navigator.userAgent;
  return `${/iPad/.test(ua) ? 'iPad' : /iPhone/.test(ua) ? 'iPhone' : /Android/.test(ua) ? 'Android' : /Mac/.test(ua) ? 'Mac' : /Win/.test(ua) ? 'Windows' : 'Linux'} ${desktop ? 'app' : 'browser'}`;
};

// POST /account/<what>: JSON as text/plain (no CORS preflight), the token in the body; an Error with the server's words
async function accountCall(what: string, body: object = {}, keepalive = false): Promise<any> {
  let res, out;
  try {
    res = await fetch(`${ACCOUNT}/${what}`, {
      method: 'POST',
      keepalive,
      signal: AbortSignal.timeout(15000),
      body: JSON.stringify({ ...body, enc: 'v1', ...(localStorage.account && { token: localStorage.account }) })
    }); // enc: we read encrypted values
    out = await res.json();
  } catch {
    throw Object.assign(new Error("Couldn't reach the account server. Check your internet connection."), { offline: true });
  }
  if (res.status === 401 && localStorage.account) forgetAccount(); // signed out elsewhere, or expired
  if (!res.ok) throw Object.assign(new Error(out.error ?? 'Something went wrong. Try again.'), { code: out.code, who: out.name }); // who: acctError's not-on-the-list card
  // the account's salt changed (a reset, a change elsewhere): this device's key is stale, so sign in again to make it anew
  if (out.ksalt && localStorage.accountKsalt && out.ksalt !== localStorage.accountKsalt) {
    forgetAccount();
    throw new Error('Signed out. Sign in again.');
  }
  return out;
}

// What changed since the last scan: stamped now and marked to go up
function scanSettings() {
  if (!localStorage.account) return;
  const now = syncedNow();
  let changed = false;
  const skip = skipped();
  for (const k of new Set([...Object.keys(now), ...Object.keys(stamps)])) {
    if (!synced(k, skip)) continue;
    const h: string | null = now[k] === undefined ? null : syncHash(now[k]);
    if ((stamps[k]?.[1] ?? null) === h) continue;
    stamps[k] = [Date.now(), h, true];
    changed = true;
  }
  if (changed) saveStamps();
  if (Object.values(stamps).some((s) => s[2]) && !acct.pushTimer && Date.now() > acct.wait) acct.pushTimer = setTimeout(pushSettings, 1500);
}
// What waits to go up, the secrets encrypted (without a key here they don't go: keyless)
async function waiting() {
  const key = localStorage.accountKey,
    set: Doc = {};
  for (const [k, [t, , up]] of Object.entries(stamps)) {
    const v = localStorage[k] ?? null;
    if (up && (key || !isSecret(k))) set[k] = { v: key && v !== null && isSecret(k) ? await sealValue(key, k, v) : v, t };
  }
  return set;
}
// Send what waits; the answer is the account's whole doc (applied only at launch and sign-in, see applySettings)
async function pushSettings(keepalive = false) {
  acct.pushTimer = undefined;
  if (acct.pushing || !localStorage.account || !Object.values(stamps).some((s) => s[2])) return;
  acct.pushing = true;
  try {
    const set = await waiting();
    const out = await accountCall('settings', { set }, keepalive);
    for (const [k, { t }] of Object.entries(set)) {
      if (stamps[k]?.[0] === t) stamps[k] = [stamps[k][0], stamps[k][1]]; // sent (skipped ones too: never kept)
      if (out.skipped?.includes(k)) acct.full.add(k);
      else acct.full.delete(k);
    }
    saveStamps();
    return out.settings;
  } catch {
    acct.wait = Date.now() + 30000; // offline: try again in 30 s
  } finally {
    acct.pushing = false;
  }
}
// every 2 s while the page shows, every 30 s while it's hidden (the tray: few changes); hiding or showing scans at once
function startSync() {
  clearInterval(acct.scanTimer);
  acct.scanTimer = setInterval(scanSettings, document.hidden ? 30000 : 2000);
}
document.addEventListener('visibilitychange', () => {
  if (acct.scanTimer) {
    scanSettings();
    startSync();
  }
});
addEventListener('pagehide', () => {
  if (localStorage.account) {
    scanSettings();
    pushSettings(true);
  }
}); // a change made just before closing

// The account's settings into localStorage: a newer value wins (a removal removes). first: this device's first sign-in,
// a merge: the account's values, but Your rooms united, nothing removed here, and this device's own keys sent up.
// true when anything here changed (the page then reloads to use them). Scenes and strip presets are always united
// (listUnion, minus the ids deleted anywhere), so neither side's are lost; what the account lacks goes up. So are Your
// rooms (#765: roomsUnion, per room the newer save, minus the ones forgotten since: roomsGone).
const UNITED = ['presetsGone', 'scenes', 'stripPresets', 'roomsGone', 'rooms'];
// The account's doc with its secrets opened by this device's key; one it can't open (no key here yet, or sealed under
// another password's) is left out, so this device keeps its own. Secrets the account still holds in plain text (an older
// app's) are sent up again encrypted once applied (upgrade).
async function openSecrets(remote: Doc | undefined) {
  const key = localStorage.accountKey,
    doc = { ...remote },
    plain: string[] = [];
  for (const [k, e] of Object.entries(remote ?? {})) {
    if (!isSecret(k) || e?.v == null) continue;
    if (!sealedOf(e.v)) {
      if (key) plain.push(k);
      continue;
    }
    const v = key ? await openValue(key, k, e.v) : null;
    if (v === null) delete doc[k];
    else doc[k] = { ...e, v };
  }
  return { doc, plain };
}
// applySettings on the account's doc as it comes from the server. ask: a first sign-in asks before this device's rooms go up
// (not when you just chose to sync them: a passphrase or a password typed here)
async function applyRemote(remote: Doc | undefined, first: boolean, ask = first) {
  const { doc, plain } = await openSecrets(remote);
  if (ask) await keepRoomsHere(doc);
  const changed = applySettings(doc, first);
  for (const k of plain) if (stamps[k]?.[1] && !stamps[k][2]) stamps[k] = [Date.now(), stamps[k][1], true];
  saveStamps();
  return changed;
}
function applySettings(remote: Doc | undefined, first: boolean) {
  let changed = false;
  const put = (k: string, v: string | null) => {
    // the account's jam key replaces this install's: the old one is kept (≤ 2, never synced), so what it made stays ours
    const old = localStorage.ownerKey;
    if (k === 'ownerKey' && v && old && old !== v) localStorage.ownerKeysOld = JSON.stringify([old, ...ownerKeysOld().filter((x) => x !== old && x !== v)].slice(0, 2));
    if (v === null) {
      if (k in localStorage) {
        localStorage.removeItem(k);
        changed = true;
      }
    } else if (localStorage[k] !== v) {
      localStorage[k] = v;
      changed = true;
    }
  };
  const skip = skipped();
  for (const [k, { v, t }] of Object.entries(remote ?? {})) {
    if (!synced(k, skip) || UNITED.includes(k)) continue;
    if (first) {
      if (v === null) continue;
      // a working admin key here is never replaced (both work: the room keeps every key's hash); this one goes up instead
      if (k.startsWith('adminKey:') && localStorage[k]) continue;
      put(k, v);
      stamps[k] = [t, syncHash(v)];
    } else if (t > (stamps[k]?.[0] ?? 0)) {
      put(k, v);
      stamps[k] = [t, v === null ? null : syncHash(v)];
    }
  }
  const gone = goneFrom(goneUnion(remote?.presetsGone?.v, localStorage.presetsGone)),
    roomsGone = roomsGoneUnion(remote?.roomsGone?.v, localStorage.roomsGone);
  for (const k of UNITED) {
    const r = remote?.[k];
    if (!synced(k, skip) || (!r?.v && !(k in localStorage))) continue;
    if (k === 'rooms' && !r?.v) continue; // none the account holds that this device can open: its own go up as a change (scanSettings)
    const value =
      k === 'presetsGone' ? JSON.stringify(gone) : k === 'roomsGone' ? roomsGone : k === 'rooms' ? roomsUnion(r?.v, localStorage.rooms, roomsGone) : listUnion(r?.v, localStorage[k], k, gone);
    put(k, value);
    stamps[k] = value === r?.v ? [r.t, syncHash(value)] : [Date.now(), syncHash(value), true];
  }
  if (first) for (const [k, v] of Object.entries(syncedNow())) if (!stamps[k]) stamps[k] = [Date.now(), syncHash(v), true];
  saveStamps();
  return changed;
}

// Launch: refresh the session (30 more days), send what waited, take what's newer; reload once if anything changed.
// boot.js waits for this (5 s at most) before it joins. Guests: resolved at once. Back on the web page from Discord
// (/?discord=1; the proof is in a cookie only discord/finish gets): that sign-in or link is picked up first (discordReturn), only by the tab that
// started it (its flow in sessionStorage): a link someone sent you never signs you in to their account.
const discordBack = new URLSearchParams(location.search).get('discord'),
  discordFlow = sessionStorage.discordFlow;
if (discordBack !== null) history.replaceState(null, '', location.pathname + location.hash); // not left in the address bar or history
delete sessionStorage.discordFlow;
const accountReady =
  discordFlow && discordBack !== null
    ? Promise.resolve().then(() => discordReturn(discordFlow)) // once this script has run
    : !localStorage.account
      ? Promise.resolve(false)
      : sessionStorage.accountSynced
        ? (startSync(), Promise.resolve(false))
        : Promise.race([
            new Promise((r) =>
              setTimeout(() => {
                acct.late = true;
                r(false);
              }, 5000)
            ),
            (async () => {
              sessionStorage.accountSynced = 1;
              try {
                const me = await accountCall('refresh');
                sessionStorage.accountUser = me.user;
                sessionStorage.accountDiscord = me.discord ? '1' : ''; // the join card's Discord mark
                scanSettings(); // changes made while offline
                clearTimeout(acct.pushTimer);
                const remote = (await pushSettings()) ?? (await accountCall('settings')).settings;
                // past the 5 s boot waited, the page is in use: the newer values wait for the next launch (still newer then)
                if (!acct.late && (await applyRemote(remote, false))) {
                  location.reload();
                  return true;
                }
              } catch {}
              if (localStorage.account) startSync();
              paintAccount();
              return false;
            })()
          ]);

function forgetAccount() {
  for (const k of ['account', 'accountKey', 'accountKsalt', 'accountSync', 'syncSkip']) localStorage.removeItem(k);
  delete sessionStorage.accountUser;
  delete sessionStorage.accountDiscord;
  stamps = {};
  acct.info = acct.linkedAs = null;
  sessionStorage.removeItem('accountIds');
  clearInterval(acct.scanTimer);
  acct.scanTimer = undefined;
  paintAccount();
}

// A signed identity for a room (#541): proves the account to that room's origin only, never sending the session token
// there. Kept per origin until 5 minutes before it runs out (sessionStorage: a room switch reloads the page, so one a
// device an hour, not one a join); at most 1 s (wait), else the join goes on as a guest. fresh: a new one, not the kept.
async function identityFor(url: string, wait = 1000, fresh = false): Promise<string | undefined> {
  const aud = new URL(url).origin;
  const ids = storedJson('accountIds', {}, sessionStorage),
    had = ids[aud];
  if (!localStorage.account) return;
  if (!fresh && had?.exp - Date.now() > 300000) return had.identity;
  const out = await Promise.race([accountCall('identity', { aud }), new Promise((r) => setTimeout(r, wait))]).catch(() => null);
  if (out?.identity) sessionStorage.accountIds = JSON.stringify({ ...ids, [aud]: out });
  return out?.identity;
}

// Signed in (a password, a new account, a recovery code, or Discord: no password, so no sync key yet: keyless): the
// session, the key, then the settings (a first sign-in's merge). true when the page reloads to use them.
async function signedIn(out: any, mode: string, password?: string) {
  if (out.ksalt && password)
    localStorage.accountKey = await syncKey(password, out.ksalt); // ~0.5 s on a phone, once
  else localStorage.removeItem('accountKey'); // no password (Discord): never another account's key
  localStorage.accountKsalt = out.ksalt; // Discord too: the key a passphrase makes later is under it
  localStorage.account = out.token;
  sessionStorage.accountUser = out.user;
  sessionStorage.accountSynced = 1;
  stamps = {};
  sessionStorage.removeItem('accountIds'); // no identity of another account
  if (mode === 'new') {
    scanSettings();
    clearTimeout(acct.pushTimer);
    await pushSettings();
    acct.reload = false;
  } // this device's settings become the account's
  else {
    acct.reload = await applyRemote((await accountCall('settings')).settings, true);
    await pushSettings();
  }
  startSync();
  if (out.recovery) showRecovery(out.recovery);
  else if (acct.reload) {
    reloadForUpdate();
    return true;
  }
  paintAccount();
  if (!out.recovery) listDevices();
  return false;
}

paintAccount();
discordCheck(); // whether to show Continue with Discord (a GET the Worker answers itself)

// the e2e stubs this (scripts/e2e-lib.js assigns through set$<name>)
function set$identityFor(v: typeof identityFor) {
  // @ts-expect-error: a function declaration, replaced only by an e2e stub
  identityFor = v;
}
export type { Acct, Doc };
export {
  ACCOUNT,
  accountCall,
  accountReady,
  acct,
  applyRemote,
  askYes,
  deviceLabel,
  discordBack,
  forgetAccount,
  identityFor,
  keyless,
  set$identityFor,
  signedIn,
  skipped,
  stamps,
  startSync,
  synced,
  waiting
};
