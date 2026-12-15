// ---------- account (optional; server/accounts.js): sign in to keep your settings on every device. renderer/sync.js says
// which localStorage keys follow the account; the rest stays on the device. Guests never need it: nothing here runs
// for them but the join screen's link and User settings' row.
// On the device: localStorage.account is the session token; localStorage.accountKey the key that encrypts the synced
// secrets (rooms, admin keys, the jam key: sync.js sealValue), derived from the password at sign-in, sign-up, a reset
// and a password change, never sent (as safe as the plain room passwords beside it), and accountKsalt the account salt it
// came from (an answer with another one means the key is stale: signed out, sign in again); localStorage.accountSync
// is each synced key's [changed (ms), fingerprint of its value, waiting to go up]; sessionStorage.accountUser the name;
// localStorage.syncSkip the keys this device keeps to itself (its rooms and admin keys, when you said no at sign-in).
// Sync: a scan every 2 s while signed in stamps what changed and sends it (last write wins per key, on the server);
// on launch (once per app session: not on a reconnect's reload) and on sign-in the account's settings come down, and
// the page reloads once if any changed, before boot.js joins, so every script reads them as it always has.
// A classic script sharing app.js's globals; loaded after every other but boot.js.
const ACCOUNT = `${SERVER.replace(/^ws/, 'http')}/account`; // web: its own origin; desktop: the room server
const acct = { mode: 'in', scanTimer: null, pushTimer: null, pushing: false, wait: 0, reload: false, late: false, full: new Set() }; // full: keys the account had no room for
let stamps = {};
try { stamps = JSON.parse(localStorage.accountSync ?? '{}') ?? {}; } catch {}
const saveStamps = () => { if (localStorage.account) localStorage.accountSync = JSON.stringify(stamps); };
const skipped = () => { try { const a = JSON.parse(localStorage.syncSkip ?? '[]'); return Array.isArray(a) ? a : []; } catch { return []; } };
const synced = (k, skip = skipped()) => isSynced(k) && !skip.includes(k);
const syncedNow = () => { const skip = skipped(); return Object.fromEntries(Object.keys(localStorage).filter((k) => synced(k, skip)).map((k) => [k, localStorage[k]])); };
// ask() with an answer: true for its button, false for Cancel, Escape or ×
const askYes = (text, yes) => new Promise((r) => { ask(text, yes, () => r(true)); $('confirm-dialog').addEventListener('close', () => setTimeout(() => r(false)), { once: true }); });
const deviceLabel = () => {
  const ua = navigator.userAgent;
  return `${/iPad/.test(ua) ? 'iPad' : /iPhone/.test(ua) ? 'iPhone' : /Android/.test(ua) ? 'Android' : /Mac/.test(ua) ? 'Mac' : /Win/.test(ua) ? 'Windows' : 'Linux'} ${desktop ? 'app' : 'browser'}`;
};

// POST /account/<what>: JSON as text/plain (no CORS preflight), the token in the body; an Error with the server's words
async function accountCall(what, body = {}, keepalive = false) {
  let res, out;
  try {
    res = await fetch(`${ACCOUNT}/${what}`, { method: 'POST', keepalive, signal: AbortSignal.timeout(15000),
      body: JSON.stringify({ ...body, enc: 'v1', ...(localStorage.account && { token: localStorage.account }) }) }); // enc: we read encrypted values
    out = await res.json();
  } catch { throw Object.assign(new Error("Couldn't reach the account server. Check your internet connection."), { offline: true }); }
  if (res.status === 401 && localStorage.account) forgetAccount(); // signed out elsewhere, or expired
  if (!res.ok) throw new Error(out.error ?? 'Something went wrong. Try again.');
  // the account's salt changed (a reset, a change elsewhere): this device's key is stale, so sign in again to make it anew
  if (out.ksalt && localStorage.accountKsalt && out.ksalt !== localStorage.accountKsalt) { forgetAccount(); throw new Error('Signed out. Sign in again.'); }
  return out;
}

// What changed since the last scan: stamped now and marked to go up
function scanSettings() {
  if (!localStorage.account) return;
  const now = syncedNow();
  let changed = false;
  const skip = skipped();
  for (const k of new Set([...Object.keys(now), ...Object.keys(stamps)])) {
    if (skip.includes(k)) continue;
    const h = now[k] === undefined ? null : syncHash(now[k]);
    if ((stamps[k]?.[1] ?? null) === h) continue;
    stamps[k] = [Date.now(), h, true];
    changed = true;
  }
  if (changed) saveStamps();
  if (Object.values(stamps).some((s) => s[2]) && !acct.pushTimer && Date.now() > acct.wait) acct.pushTimer = setTimeout(pushSettings, 1500);
}
// What waits to go up, the secrets encrypted (a device signed in before encryption has no key: it sends them as before)
async function waiting() {
  const key = localStorage.accountKey, set = {};
  for (const [k, [t, , up]] of Object.entries(stamps)) {
    const v = localStorage[k] ?? null;
    if (up) set[k] = { v: key && v !== null && isSecret(k) ? await sealValue(key, k, v) : v, t };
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
      if (out.skipped?.includes(k)) acct.full.add(k); else acct.full.delete(k);
    }
    saveStamps();
    return out.settings;
  } catch { acct.wait = Date.now() + 30000; // offline: try again in 30 s
  } finally { acct.pushing = false; }
}
function startSync() { acct.scanTimer ??= setInterval(scanSettings, 2000); }
addEventListener('pagehide', () => { if (localStorage.account) { scanSettings(); pushSettings(true); } }); // a change made just before closing

// The account's settings into localStorage: a newer value wins (a removal removes). first: this device's first sign-in,
// a merge: the account's values, but Your rooms united, nothing removed here, and this device's own keys sent up.
// true when anything here changed (the page then reloads to use them). Scenes and strip presets are always united
// (listUnion, minus the ids deleted anywhere), so neither side's are lost; what the account lacks goes up.
const UNITED = ['presetsGone', 'scenes', 'stripPresets'];
// The account's doc with its secrets opened by this device's key; one it can't open (no key here yet, or sealed under
// another password's) is left out, so this device keeps its own. Secrets the account still holds in plain text (an older
// app's) are sent up again encrypted once applied (upgrade).
async function openSecrets(remote) {
  const key = localStorage.accountKey, doc = { ...remote }, plain = [];
  for (const [k, e] of Object.entries(remote ?? {})) {
    if (!isSecret(k) || e?.v == null) continue;
    if (!sealedOf(e.v)) { if (key) plain.push(k); continue; }
    const v = key ? await openValue(key, k, e.v) : null;
    if (v === null) delete doc[k]; else doc[k] = { ...e, v };
  }
  return { doc, plain };
}
// applySettings on the account's doc as it comes from the server
async function applyRemote(remote, first) {
  const { doc, plain } = await openSecrets(remote);
  if (first) await keepRoomsHere(doc);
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
    if (v === null) { if (k in localStorage) { localStorage.removeItem(k); changed = true; } } else if (localStorage[k] !== v) { localStorage[k] = v; changed = true; } };
  const skip = skipped();
  for (const [k, { v, t }] of Object.entries(remote ?? {})) {
    if (!synced(k, skip) || UNITED.includes(k)) continue;
    if (first) {
      if (v === null) continue;
      const value = k === 'rooms' ? roomsUnion(v, localStorage[k]) : v;
      put(k, value);
      stamps[k] = value === v ? [t, syncHash(v)] : [Date.now(), syncHash(value), true];
    } else if (t > (stamps[k]?.[0] ?? 0)) {
      put(k, v);
      stamps[k] = [t, v === null ? null : syncHash(v)];
    }
  }
  const gone = goneFrom(goneUnion(remote?.presetsGone?.v, localStorage.presetsGone));
  for (const k of UNITED) {
    const r = remote?.[k];
    if (!synced(k, skip) || (!r?.v && !(k in localStorage))) continue;
    const value = k === 'presetsGone' ? JSON.stringify(gone) : listUnion(r?.v, localStorage[k], k, gone);
    put(k, value);
    stamps[k] = value === r?.v ? [r.t, syncHash(value)] : [Date.now(), syncHash(value), true];
  }
  if (first) for (const [k, v] of Object.entries(syncedNow())) if (!stamps[k]) stamps[k] = [Date.now(), syncHash(v), true];
  saveStamps();
  return changed;
}

// Launch: refresh the session (30 more days), send what waited, take what's newer; reload once if anything changed.
// boot.js waits for this (5 s at most) before it joins. Guests: resolved at once.
const accountReady = !localStorage.account ? Promise.resolve(false) : sessionStorage.accountSynced ? (startSync(), Promise.resolve(false))
  : Promise.race([new Promise((r) => setTimeout(() => { acct.late = true; r(false); }, 5000)), (async () => {
    sessionStorage.accountSynced = 1;
    try {
      sessionStorage.accountUser = (await accountCall('refresh')).user;
      scanSettings(); // changes made while offline
      clearTimeout(acct.pushTimer);
      const remote = (await pushSettings()) ?? (await accountCall('settings')).settings;
      // past the 5 s boot waited, the page is in use: the newer values wait for the next launch (still newer then)
      if (!acct.late && await applyRemote(remote, false)) { location.reload(); return true; }
    } catch {}
    if (localStorage.account) startSync();
    paintAccount();
    return false;
  })()]);

function forgetAccount() {
  for (const k of ['account', 'accountKey', 'accountKsalt', 'accountSync', 'syncSkip']) localStorage.removeItem(k);
  delete sessionStorage.accountUser;
  stamps = {};
  clearInterval(acct.scanTimer);
  acct.scanTimer = null;
  paintAccount();
}

// ---------- the dialog: sign in / create an account / a recovery code; signed in: devices, sign out, password
function openAccount() {
  paintAccount();
  $('account-dialog').showModal();
  if (localStorage.account) listDevices();
}
function paintAccount() {
  const user = localStorage.account && sessionStorage.accountUser;
  const signed = !!localStorage.account;
  $('account-open').textContent = signed ? `Signed in${user ? ` as ${user}` : ''}: your settings sync` : 'Sign in or create an account (optional): keeps your settings on every device';
  $('us-sync-status').textContent = signed ? `Signed in${user ? ` as ${user}` : ''}: your settings sync` : 'Optional: sign in or create an account';
  $('us-sync').textContent = signed ? 'Manage' : 'Sign in';
  if (!$('acct-code-view').hidden) return; // a recovery code on screen stays until "I saved it"
  $('acct-form').hidden = signed;
  $('acct-in').hidden = !signed;
  $('acct-name').textContent = user || 'Signed in';
  $('acct-pass-user').value = user || '';
  const mode = acct.mode;
  $('acct-tab-in').setAttribute('aria-selected', String(mode !== 'new'));
  $('acct-tab-new').setAttribute('aria-selected', String(mode === 'new'));
  $('acct-code-row').hidden = $('acct-code-note').hidden = mode !== 'code';
  $('acct-forgot').hidden = mode !== 'in';
  $('acct-pass-label').textContent = mode === 'in' ? 'Password' : 'New password (10 characters or more)';
  $('acct-pass').autocomplete = mode === 'in' ? 'current-password' : 'new-password';
  $('acct-go').textContent = { in: 'Sign in', new: 'Create account', code: 'Set the new password' }[mode];
}
const accountMode = (mode) => { acct.mode = mode; $('acct-error').textContent = ''; paintAccount(); };
$('acct-tab-in').onclick = () => accountMode('in');
$('acct-tab-new').onclick = () => accountMode('new');
$('acct-forgot').onclick = () => accountMode('code');
$('account-open').onclick = openAccount;
$('us-sync').onclick = () => { $('user-settings').close(); openAccount(); };

$('acct-form').onsubmit = async (e) => {
  e.preventDefault();
  const mode = acct.mode, go = $('acct-go');
  $('acct-error').textContent = '';
  go.disabled = true;
  try {
    const body = { user: $('acct-user').value.trim(), password: $('acct-pass').value, device: deviceLabel(), ...(mode === 'code' && { code: $('acct-code').value }) };
    const out = await accountCall({ in: 'login', new: 'signup', code: 'recover' }[mode], body);
    if (!out.ksalt) throw new Error('The account server needs an update. Try again later.'); // no key: secrets would go up in plain text
    localStorage.accountKey = await syncKey(body.password, out.ksalt); // ~0.5 s on a phone, once
    localStorage.accountKsalt = out.ksalt;
    localStorage.account = out.token;
    sessionStorage.accountUser = out.user;
    sessionStorage.accountSynced = 1;
    stamps = {};
    $('acct-pass').value = $('acct-code').value = '';
    if (mode === 'new') { scanSettings(); clearTimeout(acct.pushTimer); await pushSettings(); acct.reload = false; } // this device's settings become the account's
    else {
      acct.reload = await applyRemote((await accountCall('settings')).settings, true);
      await pushSettings();
    }
    startSync();
    if (out.recovery) showRecovery(out.recovery);
    else if (acct.reload) return reloadForUpdate();
    paintAccount();
    if (!out.recovery) listDevices();
  } catch (err) {
    // signed in but the account's settings never came down: staying signed in with no stamps would push every local
    // value at the next launch and overwrite the account's
    const half = mode !== 'new' && localStorage.account;
    if (half) forgetAccount();
    $('acct-error').textContent = half ? `${err.message} You're not signed in: sign in again.` : err.message;
  } finally { go.disabled = false; }
};
// A first sign-in would send this device's rooms (with their passwords) and admin keys up to the account: ask first. No
// keeps them on this device only (syncSkip): never sent, and the account's rooms don't replace them here.
async function keepRoomsHere(remote) {
  const has = (k) => remote?.[k] && remote[k].v !== null;
  const theirs = (() => { try { return JSON.parse(remote?.rooms?.v ?? '[]').map((r) => r.address); } catch { return []; } })();
  const keys = Object.keys(localStorage).filter((k) => k.startsWith('adminKey:') && !has(k));
  const rooms = savedRooms().filter((r) => !theirs.includes(r.address));
  if (!keys.length && !rooms.length) return;
  if (!(await askYes("Add this device's rooms and admin keys to this account? If not, they stay on this device only.", 'Add them'))) {
    localStorage.syncSkip = JSON.stringify(['rooms', ...keys]);
  }
}
function showRecovery(code) {
  $('acct-recovery').textContent = code;
  $('acct-form').hidden = $('acct-in').hidden = true;
  $('acct-code-view').hidden = false;
  $('acct-saved').focus();
}
$('acct-copy').onclick = () => navigator.clipboard?.writeText($('acct-recovery').textContent).catch(() => {});
$('acct-saved').onclick = () => {
  $('acct-recovery').textContent = '';
  $('acct-code-view').hidden = true;
  if (acct.reload) return reloadForUpdate();
  paintAccount();
  listDevices();
};
$('account-dialog').addEventListener('close', () => { if (!$('acct-code-view').hidden) $('acct-saved').click(); }); // the code is gone once closed

async function listDevices() {
  try {
    const { devices } = await accountCall('devices');
    $('acct-devices').replaceChildren(...devices.map((d) => {
      const when = d.current ? 'This device' : `Last used ${new Date(d.last).toLocaleDateString()}`;
      const out = el('button', { type: 'button', className: 'btn-secondary', textContent: 'Sign out' });
      out.setAttribute('aria-label', `Sign out ${d.label}`);
      out.onclick = async () => {
        if (d.current) return signOutHere({});
        try { await accountCall('logout', { device: d.id }); } catch (err) { $('acct-in-error').textContent = err.message; }
        listDevices();
      };
      return el('li', { className: 'us-row' }, el('span', {}, d.label, el('small', { textContent: when })), out);
    }));
  } catch (err) { $('acct-in-error').textContent = err.message; }
}
// A sign-out you ask for (a 401 just forgets the token: forgetAccount): the settings stay, and you choose whether this
// device keeps the secrets that came with the account too (a borrowed computer, say)
async function signOutHere(body) {
  await accountCall('logout', body).catch(() => {});
  forgetAccount();
  if (!(await askYes('Also remove your rooms, admin keys and jam key from this device?', 'Remove them'))) return;
  for (const k of Object.keys(localStorage)) if (['rooms', 'ownerKey', 'ownerKeysOld'].includes(k) || k.startsWith('adminKey:')) localStorage.removeItem(k);
  renderRooms();
}
$('acct-signout').onclick = () => signOutHere({});
$('acct-everywhere').onclick = () => ask('Sign out on every device, this one too? Your settings stay on each device.', 'Sign out everywhere', () => signOutHere({ all: true }));
// A new password: the account's secrets are encrypted again under its key (opened with this device's key, or the old
// password's), sent with the change; the server can't do it
$('acct-pass-form').onsubmit = async (e) => {
  e.preventDefault();
  $('acct-in-error').textContent = '';
  const password = $('acct-cur').value, next = $('acct-new').value;
  try {
    const { settings, ksalt } = await accountCall('settings');
    const set = {}, [old, key] = ksalt ? await Promise.all([localStorage.accountKey ?? syncKey(password, ksalt), syncKey(next, ksalt)]) : [];
    if (key) {
      for (const [k, { v }] of Object.entries(settings)) {
        const plain = isSecret(k) && v !== null ? (sealedOf(v) ? await openValue(old, k, v) : v) : null;
        if (plain !== null) set[k] = { v: await sealValue(key, k, plain), t: Date.now() };
      }
    }
    let out;
    try { out = await accountCall('password', { password, next, set }); } catch (err) {
      if (!err.offline) throw err;
      // the answer was lost: the change may have gone through, and then this device's key is the old one's
      forgetAccount();
      $('acct-error').textContent = "Couldn't confirm the password change. Sign in again.";
      return;
    }
    localStorage.accountKey = key ?? await syncKey(next, out.ksalt);
    localStorage.accountKsalt = out.ksalt;
    $('acct-in-error').textContent = 'Password changed. Your other devices are signed out.';
    $('acct-cur').value = $('acct-new').value = '';
    listDevices();
  } catch (err) { $('acct-in-error').textContent = err.message; }
};
$('acct-newcode').onclick = async () => {
  $('acct-in-error').textContent = '';
  if (!$('acct-cur').reportValidity()) return;
  try {
    const { recovery } = await accountCall('recovery', { password: $('acct-cur').value });
    $('acct-cur').value = '';
    acct.reload = false;
    showRecovery(recovery);
  } catch (err) { $('acct-in-error').textContent = err.message; }
};
paintAccount();
