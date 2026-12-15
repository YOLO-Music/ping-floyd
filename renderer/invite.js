// Invite links: https://ping.shittydev.com/#join=<room>&inv=<code> (#545: a code from the room, single use, 7 days; it
// never carries the password), or the older #join=<room>&pw=<password>. The password rides in the fragment, which a
// browser never sends to a server; the page reads it on load and takes it out of the address bar and history at once
// (app.js takeInvite). Only a room server's room name, never an IP or a URL: a link can't point the app at someone's host.
// Dual-format (host.test.js): a plain script in the page, module.exports in Node.
const INVITE_PW_MAX = 200;
// A link (or just its fragment, or a whole pasted link) -> { address, password, inv? }, or null when it isn't a valid invite
function inviteOf(link) {
  const s = String(link ?? '');
  const at = s.indexOf('#join=');
  if (at < 0 || s.length > 1000) return null;
  const p = new URLSearchParams(s.slice(at + 1).split(/\s/)[0]); // up to a space (text pasted after it); never throws
  const room = p.get('join') ?? '',
    password = p.get('pw') ?? '',
    inv = p.get('inv');
  if (!/^[a-z0-9-]{1,40}$/i.test(room) || password.length > INVITE_PW_MAX || (inv !== null && !/^[\w-]{22}$/.test(inv))) return null;
  return { address: room.toLowerCase(), password, ...(inv && { inv }) };
}
// origin: the room server's https address (the web app's own origin); inv: a code, which the link carries instead
const inviteLink = (origin, room, password, inv) => `${origin}/#${new URLSearchParams(inv ? { join: room, inv } : { join: room, pw: password })}`;

if (typeof module !== 'undefined') module.exports = { inviteOf, inviteLink, INVITE_PW_MAX };
