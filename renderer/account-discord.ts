// Sign in with Discord, split from account.ts (S6): the buttons, the desktop's typed code and the web's round trip, the
// "Signed in with Discord" toast, unlinking, and the passphrase a keyless device types. A page module: only handlers run
// at load (account.ts, loaded after it, paints).
import './events.js';
import './sync.js';
import { $, desktop, el, iconOf, reloadForUpdate, state, storedJson } from './app.js';
import { addressError, connect } from './connect.js';
import { isSecret, openValue, sealedOf, syncKey } from './sync.js';
import type { Doc } from './account.js';
import { ACCOUNT, accountCall, acct, applyRemote, askYes, deviceLabel, signedIn, startSync } from './account.js';
import { listDevices, openAccount, paintAccount } from './account-dialog.js';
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
const busy = (b: HTMLButtonElement, on: boolean) => {
  b.disabled = on;
  b.classList.toggle('busy', on);
  b.setAttribute('aria-busy', String(on));
};
// text, or an error: a private server refusing a new Discord account shows the join card's "not on the list" card instead
const acctError = (e: any) => {
  if (e?.code === 'privateServer' && e.who) {
    $('account-dialog').close();
    $('not-listed-name').textContent = e.who;
    $('not-listed').hidden = false;
    return;
  }
  $(localStorage.account ? 'acct-dc-error' : 'acct-error').textContent = e?.message ?? e;
};
async function discordStart(link: boolean) {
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
  } catch (err: any) {
    busy(b, false);
    acctError(err.message);
  }
}
// Web, back from Discord: polls discord/finish every 1.5 s for 10 minutes at most, until Cancel or the dialog closes; true
// when the page reloads or joins the room the sign-in started from. The proof goes as the callback's cookie (same origin: fetch sends it), never in the page
function discordWait(flow: string): Promise<boolean> {
  acct.flow = flow;
  paintAccount();
  if ($('account-dialog').open) $('acct-wait-cancel').focus(); // the form it came from is hidden now
  const end = Date.now() + 10 * 60000;
  const stop = (text?: any) => {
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
      } catch (err: any) {
        resolve(acct.flow === flow || !acct.flow ? stop(err) : false);
      }
    };
    tick();
  });
}
// Desktop: the code the browser showed, typed here (3 tries; the server says wrong, or ends the flow with an error)
$('acct-wait-form').onsubmit = async (e: SubmitEvent) => {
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
  } catch (err: any) {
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
window.pingFloyd?.onDiscordProof?.((proof: string) => {
  if (!acct.flow || $('acct-wait-go').getAttribute('aria-busy') === 'true') return;
  $('acct-wait-code').value = proof;
  $('acct-wait-form').requestSubmit();
});
// Linked (Discord's name shown this once, never kept), or signed in like a password sign-in. Either way a toast says so
// once you're in a room (signedToast), after any reload. Started from the join screen with a room filled in (discordStart):
// that room next, joined here or, after a reload, by boot.js launch (sessionStorage.retry). true when the page reloads or joins.
async function discordDone(out: any) {
  sessionStorage.discordToast = JSON.stringify(out.linked ? (out.name ? ['Discord linked: ', out.name] : ['Discord linked']) : ['Signed in with Discord as ', out.user]);
  const rejoin = !state.joined && storedJson('discordRejoin', null, sessionStorage);
  delete sessionStorage.discordRejoin;
  if (rejoin) sessionStorage.retry = JSON.stringify(rejoin);
  // a newcomer (no name typed) joins under the account's name, also through a reload (app.js fills the field from localStorage.name)
  if (rejoin && !$('name').value.trim()) $('name').value = localStorage.name = out.user ?? sessionStorage.accountUser ?? '';
  if (!out.linked) {
    try {
      if (await signedIn(out, out.made ? 'new' : 'discord')) return true; // a new account takes this device's settings, as a sign-up
    } catch (err: any) {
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
  // a popover: the top layer, so over the account dialog (modal) the sign-in may have left open; filled once shown (announced)
  $('acct-toast').togglePopover(true); // no throw when it's already up (a second sign-in within 5 s)
  $('acct-toast').replaceChildren(iconOf('check'), el('span', {}, said[0], el('strong', { textContent: said[1] ?? '' })));
  $('me-discord').hidden = false;
  clearTimeout(acct.toastTimer);
  acct.toastTimer = setTimeout(() => {
    $('acct-toast').hidePopover();
    $('me-discord').hidden = true;
  }, 5000);
}
// A private server's refusal of an account from before #613 (app.js handle 'error'): the Discord link flow keeps its name,
// then the join again (discordStart keeps the room, discordDone joins it)
$('relink').onclick = () => {
  $('address').value = state.address; // the refused room (a launch's join never filled it in)
  openAccount();
  discordStart(true);
};
// Back on the web page from Discord: the dialog shows how it went (unless the page reloads with the new settings or joins a room)
async function discordReturn(flow: string) {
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
  } catch (err: any) {
    acctError(err.message);
  }
};
// A device without the sync key (signed in with Discord): the account's password, or a Discord-only account's passphrase,
// makes it (sync.js syncKey, the same as a password sign-in), checked against what the account already holds
$('acct-phrase-form').onsubmit = async (e: SubmitEvent) => {
  e.preventDefault();
  const phrase = $('acct-phrase').value,
    go = $('acct-phrase-go'),
    hasPass = !!acct.info?.pass;
  $('acct-phrase-error').textContent = '';
  busy(go, true);
  try {
    if (!hasPass && phrase.length < 10) throw new Error('A passphrase is 10 characters or more.');
    const { settings, ksalt }: { settings: Doc; ksalt: string } = await accountCall('settings');
    if (hasPass) await accountCall('unlock', { password: phrase });
    const key = await syncKey(phrase, ksalt);
    const sealed = Object.entries(settings).find(([k, x]) => isSecret(k) && sealedOf(x?.v ?? ''));
    if (sealed && (await openValue(key, sealed[0], sealed[1].v!)) === null) {
      throw new Error(
        hasPass ? "Your password doesn't open this account's saved rooms." : "That isn't the passphrase this account's saved rooms were protected with: type the one you chose on your other device."
      );
    }
    localStorage.accountKey = key;
    $('acct-phrase').value = '';
    if (await applyRemote(settings, true, false)) return reloadForUpdate();
    paintAccount();
  } catch (err: any) {
    $('acct-phrase-error').textContent = err.message;
  } finally {
    busy(go, false);
  }
};

// the e2e stubs this (scripts/e2e-lib.js assigns through set$<name>)
function set$discordStart(v: typeof discordStart) {
  // @ts-expect-error: a function declaration, replaced only by an e2e stub
  discordStart = v;
}
export { busy, discordCheck, discordDone, discordReturn, discordStart, set$discordStart, signedToast };
