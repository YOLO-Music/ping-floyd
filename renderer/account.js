// ---------- account (optional; server/accounts.js): sign in to keep your settings on every device. renderer/sync.js says
// which localStorage keys follow the account; the rest stays on the device. Guests never need it: nothing here runs
// for them but the join screen's link and User settings' row.
// On the device: localStorage.account is the session token (the only account secret kept); localStorage.accountSync
// is each synced key's [changed (ms), fingerprint of its value, waiting to go up]; sessionStorage.accountUser the name.
// Sync: a scan every 2 s while signed in stamps what changed and sends it (last write wins per key, on the server);
// on launch (once per app session: not on a reconnect's reload) and on sign-in the account's settings come down, and
// the page reloads once if any changed, before boot.js joins, so every script reads them as it always has.
// A classic script sharing app.js's globals; loaded after every other but boot.js.
const ACCOUNT = `${SERVER.replace(/^ws/, 'http')}/account`; // web: its own origin; desktop: the room server
const acct = { mode: 'in', scanTimer: null, pushTimer: null, pushing: false, wait: 0, reload: false };
let stamps = {};
try { stamps = JSON.parse(localStorage.accountSync ?? '{}') ?? {}; } catch {}
const saveStamps = () => { if (localStorage.account) localStorage.accountSync = JSON.stringify(stamps); };
const syncedNow = () => Object.fromEntries(Object.keys(localStorage).filter(isSynced).map((k) => [k, localStorage[k]]));
const deviceLabel = () => {
  const ua = navigator.userAgent;
  return `${/iPad/.test(ua) ? 'iPad' : /iPhone/.test(ua) ? 'iPhone' : /Android/.test(ua) ? 'Android' : /Mac/.test(ua) ? 'Mac' : /Win/.test(ua) ? 'Windows' : 'Linux'} ${desktop ? 'app' : 'browser'}`;
};

// POST /account/<what>: JSON as text/plain (no CORS preflight), the token in the body; an Error with the server's words
async function accountCall(what, body = {}, keepalive = false) {
  let res, out;
  try {
    res = await fetch(`${ACCOUNT}/${what}`, { method: 'POST', keepalive, signal: AbortSignal.timeout(15000),
      body: JSON.stringify({ ...body, ...(localStorage.account && { token: localStorage.account }) }) });
    out = await res.json();
  } catch { throw new Error("Couldn't reach the account server. Check your internet connection."); }
  if (res.status === 401 && localStorage.account) forgetAccount(); // signed out elsewhere, or expired
  if (!res.ok) throw new Error(out.error ?? 'Something went wrong. Try again.');
  return out;
}

// What changed since the last scan: stamped now and marked to go up
function scanSettings() {
  if (!localStorage.account) return;
  const now = syncedNow();
  let changed = false;
  for (const k of new Set([...Object.keys(now), ...Object.keys(stamps)])) {
    const h = now[k] === undefined ? null : syncHash(now[k]);
    if ((stamps[k]?.[1] ?? null) === h) continue;
    stamps[k] = [Date.now(), h, true];
    changed = true;
  }
  if (changed) saveStamps();
  if (Object.values(stamps).some((s) => s[2]) && !acct.pushTimer && Date.now() > acct.wait) acct.pushTimer = setTimeout(pushSettings, 1500);
}
const waiting = () => Object.fromEntries(Object.entries(stamps).filter(([, s]) => s[2]).map(([k, [t]]) => [k, { v: localStorage[k] ?? null, t }]));
// Send what waits; the answer is the account's whole doc (applied only at launch and sign-in, see applySettings)
async function pushSettings(keepalive = false) {
  acct.pushTimer = null;
  const set = waiting();
  if (!Object.keys(set).length || acct.pushing || !localStorage.account) return;
  acct.pushing = true;
  try {
    const out = await accountCall('settings', { set }, keepalive);
    for (const [k, { t }] of Object.entries(set)) if (stamps[k]?.[0] === t) stamps[k] = stamps[k].slice(0, 2); // sent (skipped ones too: never kept)
    saveStamps();
    return out.settings;
  } catch { acct.wait = Date.now() + 30000; // offline: try again in 30 s
  } finally { acct.pushing = false; }
}
function startSync() { acct.scanTimer ??= setInterval(scanSettings, 2000); }
addEventListener('pagehide', () => { if (localStorage.account) { scanSettings(); pushSettings(true); } }); // a change made just before closing

// The account's settings into localStorage: a newer value wins (a removal removes). first: this device's first sign-in,
// a merge: the account's values, but Your rooms united, nothing removed here, and this device's own keys sent up.
// true when anything here changed (the page then reloads to use them).
function applySettings(remote, first) {
  let changed = false;
  const put = (k, v) => { if (v === null) { if (k in localStorage) { localStorage.removeItem(k); changed = true; } } else if (localStorage[k] !== v) { localStorage[k] = v; changed = true; } };
  for (const [k, { v, t }] of Object.entries(remote ?? {})) {
    if (!isSynced(k)) continue;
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
  if (first) for (const [k, v] of Object.entries(syncedNow())) if (!stamps[k]) stamps[k] = [Date.now(), syncHash(v), true];
  saveStamps();
  return changed;
}

// Launch: refresh the session (30 more days), send what waited, take what's newer; reload once if anything changed.
// boot.js waits for this (5 s at most) before it joins. Guests: resolved at once.
const accountReady = !localStorage.account ? Promise.resolve(false) : sessionStorage.accountSynced ? (startSync(), Promise.resolve(false))
  : Promise.race([new Promise((r) => setTimeout(() => r(false), 5000)), (async () => {
    sessionStorage.accountSynced = 1;
    try {
      sessionStorage.accountUser = (await accountCall('refresh')).user;
      scanSettings(); // changes made while offline
      clearTimeout(acct.pushTimer);
      const remote = (await pushSettings()) ?? (await accountCall('settings')).settings;
      if (applySettings(remote, false)) { location.reload(); return true; }
    } catch {}
    if (localStorage.account) startSync();
    paintAccount();
    return false;
  })()]);

function forgetAccount() {
  for (const k of ['account', 'accountSync']) localStorage.removeItem(k);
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
  $('acct-code-row').hidden = mode !== 'code';
  $('acct-forgot').hidden = mode !== 'in';
  $('acct-pass-label').textContent = mode === 'in' ? 'Password' : 'New password (8 characters or more)';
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
    localStorage.account = out.token;
    sessionStorage.accountUser = out.user;
    sessionStorage.accountSynced = 1;
    stamps = {};
    $('acct-pass').value = $('acct-code').value = '';
    if (mode === 'new') { scanSettings(); clearTimeout(acct.pushTimer); await pushSettings(); acct.reload = false; } // this device's settings become the account's
    else { acct.reload = applySettings((await accountCall('settings')).settings, true); await pushSettings(); }
    startSync();
    if (out.recovery) showRecovery(out.recovery);
    else if (acct.reload) return reloadForUpdate();
    paintAccount();
    if (!out.recovery) listDevices();
  } catch (err) {
    $('acct-error').textContent = err.message;
  } finally { go.disabled = false; }
};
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
        try { await accountCall('logout', d.current ? {} : { device: d.id }); } catch (err) { $('acct-in-error').textContent = err.message; }
        if (d.current) forgetAccount(); else listDevices();
      };
      return el('li', { className: 'us-row' }, el('span', {}, d.label, el('small', { textContent: when })), out);
    }));
  } catch (err) { $('acct-in-error').textContent = err.message; }
}
$('acct-signout').onclick = async () => { await accountCall('logout').catch(() => {}); forgetAccount(); };
$('acct-everywhere').onclick = () => ask('Sign out on every device, this one too? Your settings stay on each device.', 'Sign out everywhere', async () => {
  await accountCall('logout', { all: true }).catch(() => {});
  forgetAccount();
});
$('acct-pass-form').onsubmit = async (e) => {
  e.preventDefault();
  $('acct-in-error').textContent = '';
  try {
    await accountCall('password', { password: $('acct-cur').value, next: $('acct-new').value });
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
