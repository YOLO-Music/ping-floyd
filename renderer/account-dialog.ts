// The account dialog, split from account.ts (S6): sign in, create an account, reset with the recovery code, the recovery
// code, and signed in: Discord, devices, server access, sign out, the password; then the one-time sign-in hint. A page
// module: only handlers run at load (account.ts, loaded after it, paints).
import './account-discord.js';
import { $, el, reloadForUpdate, storedJson } from './app.js';
import { savedRooms } from './connect.js';
import { toStart } from './rooms.js';
import { ask } from './admin.js';
import { uiToast } from './ui.js';
import { jam, closeSong } from './jam.js';
import { isSecret, openValue, sealValue, sealedOf, syncKey } from './sync.js';
import type { Acct, Doc } from './account.js';
import { accountCall, acct, applyRemote, askYes, deviceLabel, forgetAccount, keyless, signedIn } from './account.js';
import { busy, discordCheck, discordStart } from './account-discord.js';
// ---------- the dialog: sign in / create an account / reset with the recovery code (one column; Continue with Discord
// first when the server has it); the browser wait; the recovery code; signed in: Discord, devices, sign out, password
const MODES: Record<Acct['mode'], { title: string; sub: string; go: string; ask: string; link: string; to: Acct['mode'] }> = {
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
const accountMode = (mode: Acct['mode']) => {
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

$('acct-form').onsubmit = async (e: SubmitEvent) => {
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
  } catch (err: any) {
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
async function keepRoomsHere(remote: Doc) {
  if (!localStorage.accountKey) return; // no key: they stay here anyway (keyless)
  const has = (k: string) => remote?.[k] && remote[k].v !== null;
  const theirs = (() => {
    try {
      return JSON.parse(remote?.rooms?.v ?? '[]').map((r: { address: string }) => r.address);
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
function showRecovery(code: string) {
  $('acct-recovery').textContent = code;
  $('acct-form').hidden = $('acct-in').hidden = $('acct-wait').hidden = true;
  $('acct-code-view').hidden = false;
  paintAccount();
  $('acct-saved').focus();
}
$('acct-copy').onclick = async () => {
  const b = $('acct-copy'),
    say = (text: string, icon: string) => {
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
      ...devices.map((d: { id: string; label: string; current: boolean; last: number }) => {
        const when = d.current ? 'This device' : `Last used ${new Date(d.last).toLocaleDateString()}`;
        const out = el('button', { type: 'button', className: 'btn-secondary', textContent: 'Sign out' });
        out.setAttribute('aria-label', `Sign out ${d.label}`);
        out.onclick = async () => {
          if (d.current) return signOutHere({});
          try {
            await accountCall('logout', { device: d.id });
          } catch (err: any) {
            $('acct-in-error').textContent = err.message;
          }
          listDevices();
        };
        return el('li', { className: 'us-row' }, el('span', {}, d.label, el('small', { textContent: when })), out);
      })
    );
  } catch (err: any) {
    $('acct-in-error').textContent = err.message;
  }
}
// Server access (a private server, server/accounts.ts), User settings' page (#707), linked from the account window: the
// list for allowed people, Sign in with Discord again for an account from before #613 (the identity said relink), else
// hidden. The secret's names are built in; the ones added here can be removed by any allowed person.
function paintAccess(access: { builtIn: string[]; added: { name: string; by?: string }[] } | null) {
  const relink = !access && !!localStorage.account && Object.values<{ relink?: boolean } | null>(storedJson('accountIds', {}, sessionStorage)).some((x) => x?.relink);
  $('us-access').hidden = $('acct-access-row').hidden = !access && !relink;
  $('acct-access').hidden = !access;
  $('us-relink-row').hidden = !relink;
  if (!access) return;
  const row = (name: string, note: string, ...button: Node[]) => el('li', { className: 'us-row' }, el('span', {}, name, el('small', { textContent: note })), ...button);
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
async function changeAccess(body: { add?: string; remove?: string }) {
  $('acct-access-error').textContent = '';
  try {
    paintAccess(await accountCall('access', body));
    return true;
  } catch (err: any) {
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
$('acct-access').onsubmit = async (e: SubmitEvent) => {
  e.preventDefault();
  if (await changeAccess({ add: $('acct-access-name').value })) $('acct-access-name').value = '';
};
// A sign-out you ask for (a 401 just forgets the token: forgetAccount): the settings stay, and you choose whether this
// device keeps the secrets that came with the account too (a borrowed computer, say)
// Remove them takes only what the account holds (encrypted, the same value: the next sign-in brings it back); what only
// this device has always stays (a guest's admin key, a Discord-only account without a passphrase), so admin is never lost
// Then the join screen (#674), as Leave, but the room isn't told ({t:'leave'}): your other devices are still in it (#610)
async function signOutHere(body: { all?: boolean }) {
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
const roomsIn = (here: string, there: string) => {
  try {
    const t = JSON.parse(there);
    return JSON.parse(here).every((r: { address: string; password: string }) => t.some((x: { address: string; password: string }) => x.address === r.address && x.password === r.password));
  } catch {
    return false;
  }
};
$('acct-signout').onclick = () => signOutHere({});
$('acct-everywhere').onclick = () => ask('Sign out on every device, this one too? Your settings stay on each device.', 'Sign out everywhere', () => signOutHere({ all: true }));
// A new password: the account's secrets are encrypted again under its key (opened with this device's key, or the old
// password's), sent with the change; the server can't do it. A Discord-only account sets its first one (no current one).
// A device that had no key (signed in with Discord) then merges the account's secrets as at a first sign-in.
$('acct-pass-form').onsubmit = async (e: SubmitEvent) => {
  e.preventDefault();
  $('acct-in-error').textContent = '';
  const password = $('acct-cur').value,
    next = $('acct-new').value,
    wasKeyless = keyless(),
    first = acct.info?.pass === false,
    go = $('acct-change');
  busy(go, true);
  try {
    const { settings, ksalt }: { settings: Doc; ksalt?: string } = await accountCall('settings');
    // sealed under a passphrase this device never had: the server would drop what isn't sealed again under the new key
    if (first && wasKeyless && Object.entries(settings).some(([k, x]) => isSecret(k) && sealedOf(x?.v ?? ''))) {
      throw new Error('Type your passphrase under Protect saved room passwords first, so your saved rooms move to the new password.');
    }
    const set: Doc = {},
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
    } catch (err: any) {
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
  } catch (err: any) {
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
  } catch (err: any) {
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

// the e2e stubs this (scripts/e2e-lib.js assigns through set$<name>)
function set$openAccount(v: typeof openAccount) {
  // @ts-expect-error: a function declaration, replaced only by an e2e stub
  openAccount = v;
}
export { MODES, keepRoomsHere, listDevices, openAccount, paintAccount, set$openAccount, showRecovery, signinHint };
