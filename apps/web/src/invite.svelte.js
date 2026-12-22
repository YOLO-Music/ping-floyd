// Invite links (#545, pf-core's `invite`): one opened in this tab, or pasted into the Room box, waits here for the join to
// its room; and Copy invite link. A link's code or password never stays in the address bar or the history.
import { core, session, send, signin, notice } from './core.svelte.js';
import { inviteOf, inviteLink } from './pkg/pf_wasm.js';
import { copyText } from './clip.js';

// now: { room, password, code }, kept for this tab until the room lets us in (a sign-in reloads the page); go: just
// opened, so the page joins by itself once
export const invite = $state({ now: null, go: false });

const OPENED = 'inviteOpened'; // the link as opened, until pf-wasm is up to read it
function take() {
  if (!location.hash.startsWith('#join=')) return false;
  sessionStorage[OPENED] = location.hash;
  history.replaceState(history.state, '', location.pathname + location.search);
  return true;
}
take(); // before anything else runs
addEventListener('hashchange', () => take() && core.ready && readInvite());

/** Reads the link this tab was opened with, or the one still waiting from before a reload. */
export function readInvite() {
  const opened = sessionStorage[OPENED];
  delete sessionStorage[OPENED];
  if (opened) invite.go = pasteInvite(opened);
  else invite.now = JSON.parse(sessionStorage.invite ?? 'null');
}

/** A link, or text with one in it; false (and it says so) when it isn't a valid one. */
export function pasteInvite(text) {
  const got = JSON.parse(inviteOf(text) ?? 'null');
  if (!got) {
    const bad = "That invite link isn't valid: ask for a new one.";
    if (core.room.phase.kind === 'joined') notice(bad);
    else signin.error = bad;
    return false;
  }
  signin.error = '';
  invite.now = got;
  sessionStorage.invite = JSON.stringify(got);
  return true;
}

const roomOf = (address) => address.trim().toLowerCase();
/** The one-time code for a join to `address`, if the link is for it. */
export const codeFor = (address) => (invite.now?.room === roomOf(address) ? invite.now.code : null);
/** In: the link is used, or wasn't needed. */
export function doneInvite(address) {
  if (invite.now?.room !== roomOf(address)) return;
  invite.now = null;
  delete sessionStorage.invite;
}

let waiting = null; // { address, link, resolve, reject }: the one we asked this room for
/** The room's answer to Copy invite link. */
export function inviteAnswer(link, why) {
  if (link) waiting?.resolve(link);
  else waiting?.reject(new Error(why));
  waiting = null;
}
/** This room's link: a second tap waits for the same one. A room left before it answered never does. */
function askLink() {
  const { address } = session;
  if (waiting?.address === address) return waiting.link;
  inviteAnswer(null, 'You left the room before its invite link came.');
  const asked = { address };
  asked.link = new Promise((resolve, reject) => Object.assign(asked, { resolve, reject }));
  waiting = asked;
  setTimeout(() => waiting === asked && inviteAnswer(null, "The room didn't answer. Try again."), 10000);
  send('inviteLink');
  return asked.link;
}

// Safari copies only within the tap, so the link still on its way is handed over as a promise
async function copyLater(link) {
  try {
    await navigator.clipboard.write([new ClipboardItem({ 'text/plain': link.then((t) => new Blob([t], { type: 'text/plain' })) })]);
    return true;
  } catch {
    return copyText(await link); // refused by the room: thrown on
  }
}

/** Copies an invite to this room: a link that works once where the room makes them, else the one with the password. */
export async function copyInvite() {
  const once = core.room.links;
  try {
    let ok;
    if (once) {
      ok = await copyLater(askLink());
    } else ok = await copyText(inviteLink(location.origin, session.address, session.password));
    if (!ok) notice("Couldn't copy the invite link.");
    else if (once) notice('Invite link copied. It works once, for a week.', true);
    else notice(`Invite link copied.${session.password ? ' It carries the room password: share it only with friends.' : ''}`, true);
  } catch (e) {
    notice(e.message);
  }
}
