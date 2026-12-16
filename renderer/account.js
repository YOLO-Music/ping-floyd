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
// A page module importing app.js's names; loaded after every other but boot.js.
import './events.js';
import './sync.js';
import { SERVER, storedJson, $, desktop, ownerKeysOld, reloadForUpdate, state, addressError, connect, iconOf, el, savedRooms, toStart } from './app.js';
import { goneFrom, goneUnion, listUnion } from './presets.js';
import { ask } from './admin.js';
import { uiToast } from './ui.js';
import { jam, closeSong } from './jam.js';
import { isSynced, isSecret, syncHash, sealValue, sealedOf, openValue, roomsUnion, roomsGoneUnion, syncKey } from './sync.js';
const ACCOUNT = `${SERVER.replace(/^ws/, 'http')}/account`; // web: its own origin; desktop: the room server
const acct = { mode: 'in', info: null, flow: null, scanTimer: null, pushTimer: null, pushing: false, wait: 0, reload: false, late: false, full: new Set() }; // full: keys the account had no room for
let stamps = storedJson('accountSync', {});
const saveStamps = () => {
  if (localStorage.account) localStorage.accountSync = JSON.stringify(stamps);
};
const skipped = () => {
  const a = storedJson('syncSkip', []);
  return Array.isArray(a) ? a : [];
};
// Signed in with no sync key here (with Discord, before this device has the password or the passphrase): the secrets stay
// on this device, never sent (they'd go up in plain text) and never taken (they can't be opened)
const keyless = () => !!localStorage.account && !localStorage.accountKey;
// roomsGone only with rooms (#765): never a room address up from a device whose rooms stay on it
const synced = (k, skip = skipped()) => (k === 'roomsGone' ? synced('rooms', skip) : isSynced(k) && !skip.includes(k) && !(isSecret(k) && keyless()));
const syncedNow = () => {
  const skip = skipped();
  return Object.fromEntries(
    Object.keys(localStorage)
      .filter((k) => synced(k, skip))
      .map((k) => [k, localStorage[k]])
  );
};
// ask() with an answer: true for its button, false for Cancel, Escape or ×
const askYes = (text, yes) =>
  new Promise((r) => {
    ask(text, yes, () => r(true));
    $('confirm-dialog').addEventListener('close', () => setTimeout(() => r(false)), { once: true });
  });
const deviceLabel = () => {
  const ua = navigator.userAgent;
  return `${/iPad/.test(ua) ? 'iPad' : /iPhone/.test(ua) ? 'iPhone' : /Android/.test(ua) ? 'Android' : /Mac/.test(ua) ? 'Mac' : /Win/.test(ua) ? 'Windows' : 'Linux'} ${desktop ? 'app' : 'browser'}`;
};

// POST /account/<what>: JSON as text/plain (no CORS preflight), the token in the body; an Error with the server's words
async function accountCall(what, body = {}, keepalive = false) {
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
    const h = now[k] === undefined ? null : syncHash(now[k]);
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
    set = {};
  for (const [k, [t, , up]] of Object.entries(stamps)) {
    const v = localStorage[k] ?? null;
    if (up && (key || !isSecret(k))) set[k] = { v: key && v !== null && isSecret(k) ? await sealValue(key, k, v) : v, t };
  }
  return set;
}
// Send what waits; the answer is the account's whole doc (applied only at launch and sign-in, see applySettings)
async function pushSettings(keepalive = false) {
  acct.pushTimer = null;
  if (acct.pushing || !localStorage.account || !Object.values(stamps).some((s) => s[2])) return;
  acct.pushing = true;
  try {
    const set = await waiting();
    const out = await accountCall('settings', { set }, keepalive);
    for (const [k, { t }] of Object.entries(set)) {
      if (stamps[k]?.[0] === t) stamps[k] = stamps[k].slice(0, 2); // sent (skipped ones too: never kept)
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
async function openSecrets(remote) {
  const key = localStorage.accountKey,
    doc = { ...remote },
    plain = [];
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
async function applyRemote(remote, first, ask = first) {
  const { doc, plain } = await openSecrets(remote);
  if (ask) await keepRoomsHere(doc);
  const changed = applySettings(doc, first);
  for (const k of plain) if (stamps[k]?.[1] && !stamps[k][2]) stamps[k] = [Date.now(), stamps[k][1], true];
  saveStamps();
  return changed;
}
function applySettings(remote, first) {
  let changed = false;
  const put = (k, v) => {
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
      k === 'presetsGone' ? JSON.stringify(gone) : k === 'roomsGone' ? roomsGone : k === 'rooms' ? roomsUnion(r.v, localStorage.rooms, roomsGone) : listUnion(r?.v, localStorage[k], k, gone);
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
  acct.scanTimer = null;
  paintAccount();
}

// A signed identity for a room (#541): proves the account to that room's origin only, never sending the session token
// there. Kept per origin until 5 minutes before it runs out (sessionStorage: a room switch reloads the page, so one a
// device an hour, not one a join); at most 1 s (wait), else the join goes on as a guest. fresh: a new one, not the kept.
async function identityFor(url, wait = 1000, fresh = false) {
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
async function signedIn(out, mode, password) {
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

// ---------- Sign in with Discord (server/accounts.ts discordCallback). Continue with Discord (signed out) or Link Discord
// (signed in): desktop opens Discord's page in the browser (main.js takes only that URL) and you type the code the
// browser then shows (never a redirect to 127.0.0.1: #529); the web page goes there itself and comes back to
// /?discord=1 (the proof in a cookie). The buttons show only when the server has Discord set up.
async function discordCheck() {
  if (acct.discordOn !== undefined) return;
  try {
    const dc = await (await fetch(`${ACCOUNT}/discord`, { signal: AbortSignal.timeout(10000) })).json();
    acct.discordOn = !!dc.on;
    acct.private = !!dc.private; // the join card leads with Discord (paintAccount)
  } catch {
    return;
  }
  paintAccount();
}
const busy = (b, on) => {
  b.disabled = on;
  b.classList.toggle('busy', on);
  b.setAttribute('aria-busy', String(on));
};
// text, or an error: a private server refusing a new Discord account shows the join card's "not on the list" card instead
const acctError = (e) => {
  if (e?.code === 'privateServer' && e.who) {
    $('account-dialog').close();
    $('not-listed-name').textContent = e.who;
    $('not-listed').hidden = false;
    return;
  }
  $(localStorage.account ? 'acct-dc-error' : 'acct-error').textContent = e?.message ?? e;
};
async function discordStart(link) {
  const b = $(link ? 'acct-link' : 'acct-discord');
  acctError('');
  $('not-listed').hidden = true;
  busy(b, true);
  // from the join screen with a room filled in (a private server's refusal, or just signing in): that room once Discord
  // confirms (discordDone). In sessionStorage: the web's round trip through Discord is a new page. No name needed: a newcomer
  // (the Discord-first card folds the name away) joins under the account's (discordDone)
  const address = $('address').value.trim();
  if (!state.joined && !addressError(address)) sessionStorage.discordRejoin = JSON.stringify({ address, password: $('password').value, n: 0 });
  else delete sessionStorage.discordRejoin;
  try {
    const { url, flow } = await accountCall('discord/start', { link, web: !desktop, device: deviceLabel() });
    if (!desktop) {
      sessionStorage.discordFlow = flow;
      return location.assign(url);
    } // the button stays busy while the page goes
    window.pingFloyd.openDiscord(url);
    busy(b, false);
    acct.flow = flow; // Cancel, closing the dialog or 10 minutes (the server's) end it
    $('acct-wait-code').value = $('acct-wait-error').textContent = '';
    paintAccount();
    $('acct-wait-code').focus();
  } catch (err) {
    busy(b, false);
    acctError(err.message);
  }
}
// Web, back from Discord: polls discord/finish every 1.5 s for 10 minutes at most, until Cancel or the dialog closes; true
// when the page reloads or joins the room the sign-in started from. The proof goes as the callback's cookie (same origin: fetch sends it), never in the page
function discordWait(flow) {
  acct.flow = flow;
  paintAccount();
  if ($('account-dialog').open) $('acct-wait-cancel').focus(); // the form it came from is hidden now
  const end = Date.now() + 10 * 60000;
  const stop = (text) => {
    acct.flow = null;
    paintAccount();
    if (text) acctError(text);
    return false;
  };
  return new Promise((resolve) => {
    const tick = async () => {
      if (acct.flow !== flow) return resolve(false);
      try {
        const out = await accountCall('discord/finish', { flow });
        if (acct.flow !== flow) return resolve(false);
        if (out.waiting) return Date.now() > end ? resolve(stop('Discord took too long. Try again.')) : setTimeout(tick, 1500);
        acct.flow = null;
        resolve(await discordDone(out));
      } catch (err) {
        resolve(acct.flow === flow || !acct.flow ? stop(err) : false);
      }
    };
    tick();
  });
}
// Desktop: the code the browser showed, typed here (3 tries; the server says wrong, or ends the flow with an error)
$('acct-wait-form').onsubmit = async (e) => {
  e.preventDefault();
  const flow = acct.flow,
    go = $('acct-wait-go');
  $('acct-wait-error').textContent = '';
  busy(go, true);
  try {
    const out = await accountCall('discord/finish', { flow, code: $('acct-wait-code').value });
    if (acct.flow !== flow) return;
    if (out.waiting) {
      $('acct-wait-error').textContent = "That code doesn't match. Check the one in your browser.";
      return $('acct-wait-code').select();
    }
    acct.flow = null;
    await discordDone(out);
  } catch (err) {
    if (acct.flow === flow) {
      acct.flow = null;
      paintAccount();
      acctError(err);
    }
  } finally {
    busy(go, false);
  }
};
// Desktop: the browser's page opened pingfloyd://discord?proof=… (main.js checks it): only a sign-in waiting here uses it,
// with this app's own flow id, exactly as if the code were typed (same 3 tries and expiry)
window.pingFloyd?.onDiscordProof?.((proof) => {
  if (!acct.flow || $('acct-wait-go').getAttribute('aria-busy') === 'true') return;
  $('acct-wait-code').value = proof;
  $('acct-wait-form').requestSubmit();
});
// Linked (Discord's name shown this once, never kept), or signed in like a password sign-in. Either way a toast says so
// once you're in a room (signedToast), after any reload. Started from the join screen with a room filled in (discordStart):
// that room next, joined here or, after a reload, by boot.js launch (sessionStorage.retry). true when the page reloads or joins.
async function discordDone(out) {
  sessionStorage.discordToast = JSON.stringify(out.linked ? (out.name ? ['Discord linked: ', out.name] : ['Discord linked']) : ['Signed in with Discord as ', out.user]);
  const rejoin = !state.joined && storedJson('discordRejoin', null, sessionStorage);
  delete sessionStorage.discordRejoin;
  if (rejoin) sessionStorage.retry = JSON.stringify(rejoin);
  // a newcomer (no name typed) joins under the account's name, also through a reload (app.js fills the field from localStorage.name)
  if (rejoin && !$('name').value.trim()) $('name').value = localStorage.name = out.user ?? sessionStorage.accountUser ?? '';
  if (!out.linked) {
    try {
      if (await signedIn(out, out.made ? 'new' : 'discord')) return true; // a new account takes this device's settings, as a sign-up
    } catch (err) {
      delete sessionStorage.discordToast; // the error shows instead
      if (rejoin) delete sessionStorage.retry;
      throw err;
    }
  } else {
    sessionStorage.removeItem('accountIds'); // a private server's ok may come with the name this link kept
    acct.info = { ...acct.info, discord: true };
    acct.linkedAs = out.name;
    paintAccount();
  }
  signedToast(); // with a rejoin: at its welcome
  if (!rejoin) return false;
  $('account-dialog').close();
  $('password').value = rejoin.password;
  connect(rejoin.address);
  return true;
}
// "✓ Signed in with Discord as name" at the top, the Discord mark by your name, for a few seconds: now if you're in a room,
// else at the room's welcome (app.js). Kept in sessionStorage across the reload a sign-in may do.
function signedToast() {
  if (!state.joined) return;
  const said = localStorage.account && storedJson('discordToast', null, sessionStorage); // signed out since: never a stale "Signed in"
  delete sessionStorage.discordToast;
  if (!said) return;
  uiToast([said[0], el('strong', { textContent: said[1] ?? '' })], () => ($('me-discord').hidden = true)); // over the account dialog the sign-in may have left open
  $('me-discord').hidden = false;
}
// A private server's refusal of an account from before #613 (app.js handle 'error'): the Discord link flow keeps its name,
// then the join again (discordStart keeps the room, discordDone joins it)
$('relink').onclick = () => {
  $('address').value = state.address; // the refused room (a launch's join never filled it in)
  openAccount();
  discordStart(true);
};
// Back on the web page from Discord: the dialog shows how it went (unless the page reloads with the new settings or joins a room)
async function discordReturn(flow) {
  $('account-dialog').showModal();
  const done = await discordWait(flow); // true: reloading, or joining the room it started from (boot.js then doesn't launch)
  if (localStorage.account) {
    startSync();
    listDevices();
  }
  discordCheck();
  return done;
}
$('acct-discord').onclick = () => discordStart(false);
$('acct-wait-cancel').onclick = () => {
  acct.flow = null;
  paintAccount();
  $(localStorage.account ? 'acct-link' : 'acct-discord').focus();
};
$('acct-link').onclick = async () => {
  if (!acct.info?.discord) return discordStart(true);
  if (!(await askYes('Unlink Discord? You then sign in with your username and password.', 'Unlink'))) return;
  try {
    await accountCall('discord/unlink');
    delete sessionStorage.discordToast; // a link not yet shown: never "Discord linked" after this
    acct.info = { ...acct.info, discord: false };
    acct.linkedAs = null;
    paintAccount();
  } catch (err) {
    acctError(err.message);
  }
};
// A device without the sync key (signed in with Discord): the account's password, or a Discord-only account's passphrase,
// makes it (sync.js syncKey, the same as a password sign-in), checked against what the account already holds
$('acct-phrase-form').onsubmit = async (e) => {
  e.preventDefault();
  const phrase = $('acct-phrase').value,
    go = $('acct-phrase-go'),
    hasPass = !!acct.info?.pass;
  $('acct-phrase-error').textContent = '';
  busy(go, true);
  try {
    if (!hasPass && phrase.length < 10) throw new Error('A passphrase is 10 characters or more.');
    const { settings, ksalt } = await accountCall('settings');
    if (hasPass) await accountCall('unlock', { password: phrase });
    const key = await syncKey(phrase, ksalt);
    const sealed = Object.entries(settings).find(([k, x]) => isSecret(k) && sealedOf(x?.v));
    if (sealed && (await openValue(key, sealed[0], sealed[1].v)) === null) {
      throw new Error(
        hasPass ? "Your password doesn't open this account's saved rooms." : "That isn't the passphrase this account's saved rooms were protected with: type the one you chose on your other device."
      );
    }
    localStorage.accountKey = key;
    $('acct-phrase').value = '';
    if (await applyRemote(settings, true, false)) return reloadForUpdate();
    paintAccount();
  } catch (err) {
    $('acct-phrase-error').textContent = err.message;
  } finally {
    busy(go, false);
  }
};

// ---------- the dialog: sign in / create an account / reset with the recovery code (one column; Continue with Discord
// first when the server has it); the browser wait; the recovery code; signed in: Discord, devices, sign out, password
const MODES = {
  in: {
    title: 'Sign in to Ping Floyd',
    sub: 'Optional: keeps your name, picture, rooms and settings the same on every device.',
    go: 'Sign in',
    ask: 'New to Ping Floyd?',
    link: 'Create an account',
    to: 'new'
  },
  new: {
    title: 'Create your account',
    sub: 'Your settings follow you to every device. Rooms still use their own passwords.',
    go: 'Create account',
    ask: 'Have an account?',
    link: 'Sign in',
    to: 'in'
  },
  code: { title: 'Reset your password', sub: 'Use the recovery code you saved when you made your account.', go: 'Set the new password', ask: 'Remembered it?', link: 'Back to sign in', to: 'in' }
};
function openAccount() {
  paintAccount();
  if (!$('account-dialog').open) $('account-dialog').showModal();
  if (!localStorage.account && !acct.flow) $('acct-user').focus();
  if (localStorage.account) listDevices();
  discordCheck();
}
function paintAccount() {
  if (localStorage.account) $('signin-hint').hidden = true;
  const user = (localStorage.account && sessionStorage.accountUser) || 'you',
    signed = !!localStorage.account,
    m = MODES[acct.mode];
  $('account-open').replaceChildren(
    ...(signed
      ? [...((acct.info?.discord ?? sessionStorage.accountDiscord) ? [$('who-discord').querySelector('svg').cloneNode(true)] : []), 'Signed in as ', el('strong', { textContent: user }), ' · Manage']
      : [el('strong', { textContent: 'Sign in' }), ' · optional, keeps your settings on every device'])
  );
  // the join card (#694): a private server, signed out: Sign in with Discord leads, the rest folded away (.pick) until "Join a
  // room another way" or a saved name; an open server (a self-hosted one): the room fields first, Sign in a quiet link
  const who = !!acct.discordOn && !!acct.private && !signed,
    pick = who && !localStorage.name && !localStorage.guest && !$('name').value; // booleans: toggle(c, undefined) flips; a name being typed is a choice
  $('connect').classList.toggle('pick', pick);
  $('who').hidden = !who;
  $('acct-line').hidden = who;
  $('who-out').hidden = !signed;
  if (signed && !$('name').value) $('name').value = sessionStorage.accountUser ?? ''; // a new account's name, to change as you like
  $('us-sync-status').textContent = signed ? `Signed in as ${user}: your settings sync` : 'Optional: keeps your settings on every device';
  $('us-sync').textContent = signed ? 'Manage' : 'Sign in';
  const code = !$('acct-code-view').hidden,
    wait = !!acct.flow;
  $('account-title').textContent = code ? 'Your recovery code' : wait ? 'Continue in your browser' : signed ? 'Account' : m.title;
  $('account-sub').textContent = code || wait ? '' : signed ? `Signed in as ${user}` : m.sub;
  $('account-sub').hidden = !$('account-sub').textContent;
  if (code) return; // a recovery code on screen stays until "I saved it"
  $('acct-wait').hidden = !wait;
  $('acct-form').hidden = signed || wait;
  $('acct-in').hidden = !signed || wait;
  // signed out: the mode's fields, helper lines and links; Discord on sign-in and sign-up when the server has it
  $('acct-discord-box').hidden = !acct.discordOn || acct.mode === 'code';
  $('acct-code-row').hidden = $('acct-code-note').hidden = acct.mode !== 'code';
  $('acct-forgot').hidden = acct.mode !== 'in';
  $('acct-user-hint').hidden = acct.mode !== 'new';
  $('acct-pass-hint').hidden = acct.mode === 'in';
  $('acct-pass-label').textContent = acct.mode === 'in' ? 'Password' : 'New password';
  $('acct-pass').autocomplete = acct.mode === 'in' ? 'current-password' : 'new-password';
  $('acct-go').textContent = m.go;
  $('acct-switch-text').textContent = m.ask;
  $('acct-switch').textContent = m.link;
  // signed in: Discord, the secrets without a key here, and Set a password for a Discord-only account
  const info = acct.info ?? {},
    noPass = info.pass === false;
  $('acct-name').textContent = user;
  $('acct-pass-user').value = user;
  $('acct-discord-row').hidden = !acct.discordOn && !info.discord;
  $('acct-dc-status').textContent = !info.discord
    ? 'Not linked: one click to sign in, no password to type'
    : noPass
      ? 'Linked. Set a password below before you unlink it.'
      : acct.linkedAs
        ? `Linked as ${acct.linkedAs}`
        : 'Linked';
  $('acct-link').textContent = info.discord ? 'Unlink' : 'Link Discord';
  $('acct-link').disabled = !!info.discord && noPass;
  $('acct-phrase-form').hidden = !signed || !!localStorage.accountKey || info.pass === undefined;
  $('acct-phrase-note').textContent = info.pass
    ? 'You signed in with Discord, so this device keeps your saved room passwords, admin keys and jam key to itself. Type your account password to sync them, encrypted.'
    : 'Your saved room passwords, admin keys and jam key stay on this device only. Choose a passphrase to sync them, encrypted, and type the same one on your other devices.';
  $('acct-phrase-label').textContent = info.pass ? 'Account password' : 'Passphrase (10 characters or more)';
  $('acct-pass-title').textContent = noPass ? 'Set a password' : 'Password and recovery code';
  $('acct-cur-row').hidden = noPass;
  $('acct-cur').required = !noPass;
  $('acct-new-label').textContent = noPass ? 'Password' : 'New password';
  $('acct-newcode').hidden = noPass;
  $('acct-change').textContent = noPass ? 'Set password' : 'Change password';
}
const accountMode = (mode) => {
  acct.mode = mode;
  $('acct-error').textContent = '';
  paintAccount();
  $('acct-user').focus();
};
$('acct-switch').onclick = () => accountMode(MODES[acct.mode].to);
$('acct-forgot').onclick = () => accountMode('code');
$('account-open').onclick = openAccount;
$('who-user').onclick = openAccount;
// the join card's Discord button: in the dialog, which shows the desktop's wait for the browser and any error
$('who-discord').onclick = () => {
  openAccount();
  discordStart(false);
};
$('who-guest').onclick = () => {
  localStorage.guest = '1';
  paintAccount();
  $('name').focus();
}; // per device: not asked again
$('not-listed-host').onclick = () => {
  localStorage.guest = '1'; // the name field, for Host's check
  paintAccount();
  $('host-btn').click();
};
$('who-out').onclick = () => signOutHere({});
$('us-sync').onclick = () => {
  $('user-settings').close();
  openAccount();
};

$('acct-form').onsubmit = async (e) => {
  e.preventDefault();
  const mode = acct.mode,
    go = $('acct-go');
  $('acct-error').textContent = '';
  busy(go, true);
  try {
    const body = { user: $('acct-user').value.trim(), password: $('acct-pass').value, device: deviceLabel(), ...(mode === 'code' && { code: $('acct-code').value }) };
    const out = await accountCall({ in: 'login', new: 'signup', code: 'recover' }[mode], body);
    if (!out.ksalt) throw new Error('The account server needs an update. Try again later.'); // no key: secrets would go up in plain text
    $('acct-pass').value = $('acct-code').value = '';
    await signedIn(out, mode, body.password);
  } catch (err) {
    // signed in but the account's settings never came down: staying signed in with no stamps would push every local
    // value at the next launch and overwrite the account's
    const half = mode !== 'new' && localStorage.account;
    if (half) forgetAccount();
    $('acct-error').textContent = half ? `${err.message} You're not signed in: sign in again.` : err.message;
  } finally {
    busy(go, false);
  }
};
// A first sign-in would send this device's rooms (with their passwords) and admin keys up to the account: ask first. No
// keeps them on this device only (syncSkip): never sent, and the account's rooms don't replace them here.
async function keepRoomsHere(remote) {
  if (!localStorage.accountKey) return; // no key: they stay here anyway (keyless)
  const has = (k) => remote?.[k] && remote[k].v !== null;
  const theirs = (() => {
    try {
      return JSON.parse(remote?.rooms?.v ?? '[]').map((r) => r.address);
    } catch {
      return [];
    }
  })();
  const keys = Object.keys(localStorage).filter((k) => k.startsWith('adminKey:') && !has(k));
  const rooms = savedRooms().filter((r) => !theirs.includes(r.address));
  if (!keys.length && !rooms.length) return;
  if (!(await askYes("Add this device's rooms and admin keys to this account? If not, they stay on this device only.", 'Add them'))) {
    localStorage.syncSkip = JSON.stringify(['rooms', ...keys]);
  }
}
function showRecovery(code) {
  $('acct-recovery').textContent = code;
  $('acct-form').hidden = $('acct-in').hidden = $('acct-wait').hidden = true;
  $('acct-code-view').hidden = false;
  paintAccount();
  $('acct-saved').focus();
}
$('acct-copy').onclick = async () => {
  const b = $('acct-copy'),
    say = (text, icon) => {
      b.querySelector('span').textContent = text;
      b.querySelector('use').setAttribute('href', icon);
    };
  try {
    await navigator.clipboard.writeText($('acct-recovery').textContent);
  } catch {
    return;
  }
  say('Copied', '#i-check');
  setTimeout(() => say('Copy', '#i-copy'), 2000);
};
$('acct-saved').onclick = () => {
  $('acct-recovery').textContent = '';
  $('acct-code-view').hidden = true;
  if (acct.reload) return reloadForUpdate();
  paintAccount();
  listDevices();
};
$('account-dialog').addEventListener('close', () => {
  if (!$('acct-code-view').hidden) $('acct-saved').click(); // the code is gone once closed
  if (acct.flow) {
    acct.flow = null;
    paintAccount();
  } // closing stops waiting for Discord
});

async function listDevices() {
  try {
    const { devices, pass, discord, access } = await accountCall('devices');
    acct.info = { pass, discord }; // how this account signs in: the Discord row, Set a password, the passphrase
    paintAccount();
    paintAccess(access);
    $('acct-devices').replaceChildren(
      ...devices.map((d) => {
        const when = d.current ? 'This device' : `Last used ${new Date(d.last).toLocaleDateString()}`;
        const out = el('button', { type: 'button', className: 'btn-secondary', textContent: 'Sign out' });
        out.setAttribute('aria-label', `Sign out ${d.label}`);
        out.onclick = async () => {
          if (d.current) return signOutHere({});
          try {
            await accountCall('logout', { device: d.id });
          } catch (err) {
            $('acct-in-error').textContent = err.message;
          }
          listDevices();
        };
        return el('li', { className: 'us-row' }, el('span', {}, d.label, el('small', { textContent: when })), out);
      })
    );
  } catch (err) {
    $('acct-in-error').textContent = err.message;
  }
}
// Server access (a private server, server/accounts.ts), User settings' page (#707), linked from the account window: the
// list for allowed people, Sign in with Discord again for an account from before #613 (the identity said relink), else
// hidden. The secret's names are built in; the ones added here can be removed by any allowed person.
function paintAccess(access) {
  const relink = !access && !!localStorage.account && Object.values(storedJson('accountIds', {}, sessionStorage)).some((x) => x?.relink);
  $('us-access').hidden = $('acct-access-row').hidden = !access && !relink;
  $('acct-access').hidden = !access;
  $('us-relink-row').hidden = !relink;
  if (!access) return;
  const row = (name, note, ...button) => el('li', { className: 'us-row' }, el('span', {}, name, el('small', { textContent: note })), ...button);
  $('acct-access-list').replaceChildren(
    ...access.builtIn.map((name) => row(name, 'Built in')),
    ...access.added.map(({ name, by }) => {
      const remove = el('button', { type: 'button', className: 'btn-secondary', textContent: 'Remove' });
      remove.setAttribute('aria-label', `Remove ${name}`);
      remove.onclick = () => changeAccess({ remove: name });
      return row(name, by ? `Added by ${by}` : 'Added in the app', remove);
    })
  );
}
async function changeAccess(body) {
  $('acct-access-error').textContent = '';
  try {
    paintAccess(await accountCall('access', body));
    return true;
  } catch (err) {
    $('acct-access-error').textContent = err.message;
  }
}
// each open of User settings: the list as it is now (another allowed person may have changed it)
$('me-settings').addEventListener('click', () =>
  localStorage.account
    ? accountCall('devices').then(
        (r) => paintAccess(r.access),
        () => {}
      )
    : paintAccess(null)
);
$('us-relink').onclick = () => {
  $('user-settings').close();
  openAccount();
  discordStart(true);
};
$('acct-access').onsubmit = async (e) => {
  e.preventDefault();
  if (await changeAccess({ add: $('acct-access-name').value })) $('acct-access-name').value = '';
};
// A sign-out you ask for (a 401 just forgets the token: forgetAccount): the settings stay, and you choose whether this
// device keeps the secrets that came with the account too (a borrowed computer, say)
// Remove them takes only what the account holds (encrypted, the same value: the next sign-in brings it back); what only
// this device has always stays (a guest's admin key, a Discord-only account without a passphrase), so admin is never lost
// Then the join screen (#674), as Leave, but the room isn't told ({t:'leave'}): your other devices are still in it (#610)
async function signOutHere(body) {
  if (jam.rec) return closeSong(); // recording: asked to stop first, as Leave
  const key = localStorage.accountKey,
    doc = key
      ? await accountCall('settings').then(
          (r) => r.settings,
          () => ({})
        )
      : {};
  const mine = Object.keys(localStorage).filter((k) => k === 'rooms' || k === 'ownerKey' || k.startsWith('adminKey:')),
    held = [];
  for (const k of mine) {
    const v = sealedOf(doc[k]?.v) ? await openValue(key, k, doc[k].v) : null;
    if (v !== null && (k === 'rooms' ? roomsIn(localStorage[k], v) : v === localStorage[k])) held.push(k);
  }
  await accountCall('logout', body).catch(() => {});
  forgetAccount();
  const stay = held.length < mine.length ? " Rooms and admin keys only on this device stay, so you don't lose admin." : '';
  if (held.length && (await askYes(`Also remove your rooms, admin keys and jam key from this device?${stay}`, 'Remove them'))) for (const k of held) localStorage.removeItem(k);
  toStart();
}
// every room saved here (with its password) is in the account's list
const roomsIn = (here, there) => {
  try {
    const t = JSON.parse(there);
    return JSON.parse(here).every((r) => t.some((x) => x.address === r.address && x.password === r.password));
  } catch {
    return false;
  }
};
$('acct-signout').onclick = () => signOutHere({});
$('acct-everywhere').onclick = () => ask('Sign out on every device, this one too? Your settings stay on each device.', 'Sign out everywhere', () => signOutHere({ all: true }));
// A new password: the account's secrets are encrypted again under its key (opened with this device's key, or the old
// password's), sent with the change; the server can't do it. A Discord-only account sets its first one (no current one).
// A device that had no key (signed in with Discord) then merges the account's secrets as at a first sign-in.
$('acct-pass-form').onsubmit = async (e) => {
  e.preventDefault();
  $('acct-in-error').textContent = '';
  const password = $('acct-cur').value,
    next = $('acct-new').value,
    wasKeyless = keyless(),
    first = acct.info?.pass === false,
    go = $('acct-change');
  busy(go, true);
  try {
    const { settings, ksalt } = await accountCall('settings');
    // sealed under a passphrase this device never had: the server would drop what isn't sealed again under the new key
    if (first && wasKeyless && Object.entries(settings).some(([k, x]) => isSecret(k) && sealedOf(x?.v))) {
      throw new Error('Type your passphrase under Protect saved room passwords first, so your saved rooms move to the new password.');
    }
    const set = {},
      [old, key] = ksalt ? await Promise.all([localStorage.accountKey ?? (password ? syncKey(password, ksalt) : null), syncKey(next, ksalt)]) : [];
    if (key) {
      for (const [k, { v }] of Object.entries(settings)) {
        const plain = isSecret(k) && v !== null ? (sealedOf(v) ? old && (await openValue(old, k, v)) : v) : null;
        if (plain !== null) set[k] = { v: await sealValue(key, k, plain), t: Date.now() };
      }
    }
    let out;
    try {
      out = await accountCall('password', { password, next, set });
    } catch (err) {
      if (!err.offline) throw err;
      // the answer was lost: the change may have gone through, and then this device's key is the old one's
      forgetAccount();
      $('acct-error').textContent = "Couldn't confirm the password change. Sign in again.";
      return;
    }
    localStorage.accountKey = key ?? (await syncKey(next, out.ksalt));
    localStorage.accountKsalt = out.ksalt;
    $('acct-cur').value = $('acct-new').value = '';
    uiToast([first ? 'Password set: sign in with it or with Discord. Your other devices are signed out.' : 'Password saved. Your other devices are signed out.']);
    acct.reload = false;
    if (out.recovery) showRecovery(out.recovery); // a first password's code (#765), shown once before anything can fail; "I saved it" then reloads if needed
    acct.reload = wasKeyless && (await applyRemote((await accountCall('settings')).settings, true, false));
    if (acct.reload && $('acct-code-view').hidden) return reloadForUpdate(); // no code shown, or "I saved it" already clicked
    listDevices();
  } catch (err) {
    $('acct-in-error').textContent = err.message;
  } finally {
    busy(go, false);
  }
};
$('acct-newcode').onclick = async () => {
  $('acct-in-error').textContent = '';
  if (!$('acct-cur').reportValidity()) return;
  try {
    const { recovery } = await accountCall('recovery', { password: $('acct-cur').value });
    $('acct-cur').value = '';
    acct.reload = false;
    showRecovery(recovery);
  } catch (err) {
    $('acct-in-error').textContent = err.message;
  }
};
// ---------- the one-time sign-in hint: someone who used the app before (a name saved before this page loaded) launches
// straight into their last room and never sees the join screen's link, so after a join a card says so, once per device
const hintable = !!localStorage.name;
function signinHint() {
  if (hintable && !localStorage.account && !localStorage.signinHinted) $('signin-hint').hidden = false;
}
const hintDone = () => {
  localStorage.signinHinted = '1';
  $('signin-hint').hidden = true;
};
$('signin-hint-go').onclick = () => {
  hintDone();
  openAccount();
};
$('signin-hint-no').onclick = hintDone;

paintAccount();
discordCheck(); // whether to show Continue with Discord (a GET the Worker answers itself)

// S4's global bridge: the e2e scripts' page.evaluate and theme.js (a classic script) reach these as globals (shrink it)
Object.entries({
  busy: { get: () => busy },
  skipped: { get: () => skipped },
  stamps: { get: () => stamps, set: (v) => (stamps = v) },
  synced: { get: () => synced },
  acct: { get: () => acct },
  paintAccount: { get: () => paintAccount },
  identityFor: {
    get: () => identityFor,
    // @ts-expect-error: the e2e stubs this function
    set: (v) => (identityFor = v)
  },
  discordStart: {
    get: () => discordStart,
    // @ts-expect-error: the e2e stubs this function
    set: (v) => (discordStart = v)
  },
  openAccount: {
    get: () => openAccount,
    // @ts-expect-error: the e2e stubs this function
    set: (v) => (openAccount = v)
  },
  discordDone: { get: () => discordDone },
  signinHint: { get: () => signinHint },
  showRecovery: { get: () => showRecovery },
  waiting: { get: () => waiting },
  signedIn: { get: () => signedIn },
  signedToast: { get: () => signedToast },
  forgetAccount: { get: () => forgetAccount },
  MODES: { get: () => MODES }
}).forEach(([k, d]) => Object.hasOwn(globalThis, k) || Object.defineProperty(globalThis, k, { ...d, configurable: true }));
export { identityFor, signinHint, signedToast, askYes, acct, discordBack, accountReady };
