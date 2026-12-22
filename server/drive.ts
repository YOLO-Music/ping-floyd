// Google Drive storage for jam audio (.claude/notes/jam-storage.md; owner setup: docs/google-drive-setup.md).
// A room admin links their own Drive with OAuth (scope drive.file: only files this app made, nothing else in their Drive).
// The room's Durable Object keeps the refresh token, AES-GCM sealed with the DRIVE_KEY secret (AAD = the room's id, so a
// sealed token can't be moved to another room); access tokens live in memory only. Members never hold a Google token:
// the room starts a resumable upload and hands out only its session URL (startUpload), and downloads stream through the
// room's Durable Object (streamFile) with its token (accessToken). A file's size cap: rules.js JAM.DRIVE_MAX (jamChange).
// Secrets: GOOGLE_CLIENT_ID, GOOGLE_CLIENT_SECRET, DRIVE_KEY. Tests point GOOGLE_API and GOOGLE_TOKEN at a fake Google, and DRIVE_REDIRECT at the local server.
//
// Socket: { t: 'drive', do: 'status' } (anyone) → { t: 'drive', linked, email?, error? }; admins only: do 'link' →
// { t: 'drive', url } (open it in the system browser: Google refuses embedded webviews), do 'unlink' → everyone gets
// { t: 'drive', linked: false } and a notice. Google sends the browser to GET /oauth/google (oauthCallback), and when that
// works everyone gets { t: 'drive', linked: true, email } and a notice.
// Room storage: 'drive' = { iv, enc, folder, email } while linked ({ folder, email, broken } once Google refused the token,
// { folder } after an unlink, so a relink to the same account keeps the old files); 'driveLink' = the pending sign-in.

const SCOPE = 'https://www.googleapis.com/auth/drive.file';
const AUTH = 'https://accounts.google.com/o/oauth2/v2/auth';
const DRIVE = { LINK_MS: 10 * 60000 };
export const UNLINKED = 'Google Drive was unlinked (its access was removed or ran out). A room admin must link it again.';
const BUSY = 'Google Drive is not answering. Try again in a minute.';
const api = (env) => env.GOOGLE_API ?? 'https://www.googleapis.com';
const redirect = (env) => env.DRIVE_REDIRECT ?? 'https://ping.shittydev.com/oauth/google'; // must match the Cloud console exactly
export const ready = (env) => !!(env.GOOGLE_CLIENT_ID && env.GOOGLE_CLIENT_SECRET && env.DRIVE_KEY);
const fileId = (id) => typeof id === 'string' && /^[\w-]{10,100}$/.test(id);

const b64 = (bytes) => btoa(String.fromCharCode(...new Uint8Array(bytes)));
const unb64 = (s) => Uint8Array.from(atob(s), (c) => c.charCodeAt(0));
const b64url = (bytes) => b64(bytes).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
const random = () => b64url(crypto.getRandomValues(new Uint8Array(32))); // 43 characters
const sha256 = (s) => crypto.subtle.digest('SHA-256', new TextEncoder().encode(s));
// any string works as DRIVE_KEY: its SHA-256 is the AES-256 key
const aesKey = async (env) => crypto.subtle.importKey('raw', await sha256(env.DRIVE_KEY), 'AES-GCM', false, ['encrypt', 'decrypt']);

export async function seal(env, aad, text) {
  const iv = crypto.getRandomValues(new Uint8Array(12)); // new for every write
  const enc = await crypto.subtle.encrypt({ name: 'AES-GCM', iv, additionalData: new TextEncoder().encode(aad) }, await aesKey(env), new TextEncoder().encode(text));
  return { iv: b64(iv), enc: b64(enc) };
}
export async function unseal(env, aad, { iv, enc }) {
  // throws on a wrong key, room or a changed blob
  return new TextDecoder().decode(await crypto.subtle.decrypt({ name: 'AES-GCM', iv: unb64(iv), additionalData: new TextEncoder().encode(aad) }, await aesKey(env), unb64(enc)));
}

const status = (link) => ({ linked: !!link?.enc, ...(link?.email && { email: link.email }), ...(link?.broken && { error: UNLINKED }) });
const everyone = (room, msg) => room.members().forEach((m) => room.send(m.ws, msg));
// plus how much of the room's storage is in use (#644: worker.ts storageUse)
const full = (room, link) => ({ t: 'drive', ...status(link), ...room.storageUse?.(!!link?.enc) });

// A Google error response → what to tell the member.
async function failure(res) {
  const body = await res.json().catch(() => ({}));
  const reason = `${body?.error?.errors?.[0]?.reason ?? ''} ${body?.error?.status ?? ''}`;
  if (/storageQuotaExceeded/.test(reason)) return 'The linked Google Drive is full: the admin can free space there, or delete some takes.';
  if (res.status === 429 || /rateLimitExceeded|dailyLimitExceeded/i.test(reason)) return 'Google Drive is busy. Try again in a minute.';
  if (res.status === 404) return 'That recording is gone from Google Drive.';
  return `Google Drive failed (${res.status}).`;
}

export async function driveMessage(room, ws, me, msg: Untrusted) {
  const reply = (m) => room.send(ws, m);
  if (msg.do === 'status') return reply(full(room, await room.ctx.storage.get('drive')));
  if (msg.do !== 'link' && msg.do !== 'unlink') return;
  if (!me.admin) return reply({ t: 'notice', text: 'Only room admins can do that.' });
  if (msg.do === 'unlink') {
    // not Google's /revoke: that ends the admin's grant for every room they linked. Files stay in their Drive.
    const link = (await room.ctx.storage.get('drive')) ?? {};
    if (!link.enc && !link.broken) return reply(full(room, link)); // nothing linked: nothing to save or tell the others
    const { folder } = link;
    await room.ctx.storage.put('drive', { folder });
    room.driveToken = null;
    everyone(room, full(room, { folder }));
    return everyone(room, { t: 'notice', text: `${me.name} unlinked Google Drive. Recordings stay in that Drive; to remove Ping Floyd's access, use your Google account's settings.` });
  }
  if (!ready(room.env)) return reply({ t: 'notice', text: "Google Drive isn't set up on this server yet." });
  // state = <room>.<nonce>: the nonce is one-time, 10 minutes, and bound to this admin's key or account; PKCE binds the code to us
  const nonce = random(),
    verifier = random();
  await room.ctx.storage.put('driveLink', { nonce, verifier, keyHash: me.keyHash, who: me.who, name: me.name, until: Date.now() + DRIVE.LINK_MS });
  const url = new URL(AUTH);
  for (const [k, v] of Object.entries({
    client_id: room.env.GOOGLE_CLIENT_ID,
    redirect_uri: redirect(room.env),
    response_type: 'code',
    scope: SCOPE,
    access_type: 'offline',
    prompt: 'consent',
    state: `${me.room}.${nonce}`,
    code_challenge: b64url(await sha256(verifier)),
    code_challenge_method: 'S256'
  }))
    url.searchParams.set(k, v);
  reply({ t: 'drive', url: url.href });
}

// The Worker's GET /oauth/google: Google sends the admin's browser here after its consent screen.
export async function oauthCallback(req, env) {
  const q = new URL(req.url).searchParams;
  const [, name, nonce] = (q.get('state') ?? '').match(/^([a-z0-9-]{1,40})\.([\w-]{43})$/) ?? [];
  if (!name) return page(400, 'This sign-in link is broken. Start again from Ping Floyd.');
  const { status, text } = await env.ROOMS.get(env.ROOMS.idFromName(name)).driveLinked(name, nonce, q.get('code'), q.get('error'));
  return page(status, text);
}
const esc = (s) => s.replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);
export const page = (status, text) =>
  new Response(
    `<!doctype html><meta charset="utf-8"><meta name="viewport" content="width=device-width">
<title>Ping Floyd</title><body style="font:17px system-ui,sans-serif;background:#313338;color:#dbdee1;display:grid;place-items:center;min-height:90vh;margin:0">
<p style="max-width:28em;padding:1em;text-align:center">${esc(text)}</p>`,
    {
      status,
      headers: { 'Content-Type': 'text/html; charset=utf-8', 'Content-Security-Policy': "default-src 'none'; style-src 'unsafe-inline'", 'Referrer-Policy': 'no-referrer', 'Cache-Control': 'no-store' }
    }
  );

// In the room's Durable Object (Room.driveLinked): check the state, swap the code for tokens, find or make the folder.
export async function driveLinked(room, name, nonce, code, error) {
  const pending = await room.ctx.storage.get('driveLink');
  if (!pending || pending.nonce !== nonce || Date.now() > pending.until) return { status: 400, text: 'This sign-in link was used, ran out or is unknown. Start again from Ping Floyd.' };
  await room.ctx.storage.delete('driveLink'); // one use
  // still an admin: by the key, or by the signed-in account (#749; admin_accounts holds only a:<sub>)
  if (!room.sql('SELECT 1 FROM admins WHERE hash = ? UNION ALL SELECT 1 FROM admin_accounts WHERE who = ?', pending.keyHash ?? '', pending.who ?? '').length)
    return { status: 403, text: 'Only room admins can link Google Drive.' };
  if (error || !code) return { status: 400, text: error === 'access_denied' ? 'Google Drive was not linked: access was declined.' : 'Google sign-in failed. Try again from Ping Floyd.' };
  const res = await fetch(room.env.GOOGLE_TOKEN ?? 'https://oauth2.googleapis.com/token', {
    method: 'POST',
    signal: AbortSignal.timeout(15000),
    body: new URLSearchParams({
      code,
      code_verifier: pending.verifier,
      client_id: room.env.GOOGLE_CLIENT_ID,
      client_secret: room.env.GOOGLE_CLIENT_SECRET,
      redirect_uri: redirect(room.env),
      grant_type: 'authorization_code'
    })
  }).catch(() => null);
  const tok = (await res?.json().catch(() => null)) ?? {};
  if (!res?.ok || !tok.access_token || !tok.refresh_token) return { status: 502, text: 'Google sign-in failed. Try again from Ping Floyd.' };
  // Google's consent screen lets people untick a scope
  if (
    !String(tok.scope ?? '')
      .split(' ')
      .includes(SCOPE)
  )
    return { status: 403, text: 'Ping Floyd needs the Google Drive box ticked. Start again from Ping Floyd and leave it ticked.' };
  const get = (path, init: any = {}) =>
    fetch(api(room.env) + path, { ...init, signal: AbortSignal.timeout(15000), headers: { ...init.headers, Authorization: `Bearer ${tok.access_token}` } })
      .then((r) => (r.ok ? r.json() : null))
      .catch(() => null);
  const email = String((await get('/drive/v3/about?fields=user(emailAddress)'))?.user?.emailAddress ?? '').slice(0, 100);
  const old = (await room.ctx.storage.get('drive'))?.folder;
  let folder = old && (await get(`/drive/v3/files/${old}?fields=id,trashed`));
  folder =
    folder && !folder.trashed
      ? folder.id
      : (
          await get('/drive/v3/files?fields=id', {
            method: 'POST',
            headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify({ name: `Ping Floyd: ${name}`, mimeType: 'application/vnd.google-apps.folder' })
          })
        )?.id;
  if (!folder) return { status: 502, text: 'Google Drive is not answering. Try again from Ping Floyd.' };
  await room.ctx.storage.put('drive', { ...(await seal(room.env, room.ctx.id.toString(), tok.refresh_token)), folder, email });
  room.driveToken = { token: tok.access_token, until: Date.now() + (Number(tok.expires_in) || 3600) * 1000, folder };
  everyone(room, full(room, { enc: true, email }));
  everyone(room, { t: 'notice', text: `${pending.name} linked Google Drive${email ? ` (${email})` : ''}: jam recordings are stored there now.` });
  return {
    status: 200,
    text: `Google Drive${email ? ` (${email})` : ''} is linked to the room ${name}. You can close this tab and go back to Ping Floyd. Didn't start this from Ping Floyd? Remove access at https://myaccount.google.com/connections`
  };
}

// A fresh access token (memory only, refreshed a minute before Google's hour runs out): { token, folder } or { error }.
// The room's jam download route gets it, then streams the file (streamFile).
export function accessToken(room) {
  if (room.driveToken?.until > Date.now() + 60000) return room.driveToken;
  return (room.driveRefresh ??= refresh(room).finally(() => {
    room.driveRefresh = null;
  })); // one refresh at a time
}
async function refresh(room) {
  const link = await room.ctx.storage.get('drive');
  if (!link?.enc) return { error: link?.broken ? UNLINKED : 'No Google Drive is linked to this room.' };
  const broken = async () => {
    // revoked, unused for 6 months, or 7 days old while the consent screen is still "Testing"
    room.driveToken = null;
    await room.ctx.storage.put('drive', { folder: link.folder, email: link.email, broken: true });
    everyone(room, full(room, { email: link.email, broken: true }));
    return { error: UNLINKED };
  };
  let token;
  try {
    token = await unseal(room.env, room.ctx.id.toString(), link);
  } catch {
    return broken();
  } // DRIVE_KEY was changed
  const res = await fetch(room.env.GOOGLE_TOKEN ?? 'https://oauth2.googleapis.com/token', {
    method: 'POST',
    signal: AbortSignal.timeout(15000),
    body: new URLSearchParams({ refresh_token: token, client_id: room.env.GOOGLE_CLIENT_ID, client_secret: room.env.GOOGLE_CLIENT_SECRET, grant_type: 'refresh_token' })
  }).catch(() => null);
  const tok = (await res?.json().catch(() => null)) ?? {};
  // unlinked or relinked while Google answered: this answer is about the old link, so neither keep it nor mark it broken
  if ((await room.ctx.storage.get('drive'))?.enc !== link.enc) return { error: 'Google Drive was just changed. Try again.' };
  if (tok.error === 'invalid_grant') return broken();
  if (!res?.ok || !tok.access_token) return { error: BUSY };
  return (room.driveToken = { token: tok.access_token, until: Date.now() + (Number(tok.expires_in) || 3600) * 1000, folder: link.folder });
}

// A Drive API call with the room's token, again once with a new token if Google says it's no longer good.
async function call(room, make, again = true) {
  const auth = await accessToken(room);
  if (auth.error) return auth;
  const [path, init = {}] = make(auth.folder);
  const res = await fetch(api(room.env) + path, { ...init, signal: AbortSignal.timeout(15000), headers: { ...init.headers, Authorization: `Bearer ${auth.token}` } }).catch(() => null);
  if (!res) return { error: BUSY };
  if (res.status === 401 && again) {
    room.driveToken = null;
    return call(room, make, false);
  }
  return res.ok ? { res, folder: auth.folder } : { error: await failure(res) };
}

// Upload: { url } (the resumable session; the member PUTs the bytes there in 256 KiB multiples, no Authorization, and
// Google's last answer carries the file's id) or { error }. Then check what arrived with verifyUpload. The size is
// checked by the caller (rules.js jamChange). ticket: the room's upload ticket, kept on the file, so a refused report
// trashes only the reporter's own upload (verifyUpload, deleteFile).
export async function startUpload(room, { name, size, type = 'application/octet-stream', ticket = undefined }) {
  const r = await call(room, (folder) => [
    '/upload/drive/v3/files?uploadType=resumable',
    {
      method: 'POST',
      headers: { 'Content-Type': 'application/json; charset=UTF-8', 'X-Upload-Content-Type': String(type).slice(0, 100), 'X-Upload-Content-Length': String(size) },
      body: JSON.stringify({ name: String(name ?? 'take').slice(0, 100), parents: [folder], appProperties: { room: room.ctx.id.toString(), ...(ticket && { ticket }) } })
    }
  ]);
  if (r.error) return r;
  const url = r.res.headers.get('Location');
  return url ? { url } : { error: BUSY };
}

// A drive.file token reaches every file the app made in that account (the same admin's other rooms too), so every file
// id from a member is checked against this room's folder first: one metadata read.
const META = (id) => `/drive/v3/files/${id}?fields=id,size,md5Checksum,parents,trashed,mimeType,appProperties`;
const inRoom = (f, folder) => !!folder && f?.mimeType !== 'application/vnd.google-apps.folder' && !!f?.parents?.includes(folder);
const NOT_OURS = "That file isn't one of this room's recordings.";

// The member's reported file: made for this room (and for this ticket, when the file names one: files started before
// tickets were kept name none), in its folder, the size announced, not trashed? { id, size } or { error }.
// The caller must also refuse an id already in the room's take list (a second take naming the same file).
export async function verifyUpload(room, id, size, ticket) {
  if (!fileId(id)) return { error: 'That upload is unknown.' };
  const r = await call(room, () => [META(id)]);
  if (r.error) return r;
  const f = (await r.res.json().catch(() => null)) ?? {};
  if (f.trashed || !inRoom(f, r.folder) || f.appProperties?.room !== room.ctx.id.toString() || Number(f.size) !== size || (f.appProperties?.ticket && f.appProperties.ticket !== ticket))
    return { error: 'That upload is not the file announced.' };
  return { id, size, md5: f.md5Checksum }; // md5: a move compares it with the stored take (jamUploaded)
}
// A verified file's first n bytes (one ranged read; never more held, should Google send the whole file): bytes or { error }
export async function fileStart(room, id, n) {
  const r = await call(room, () => [`/drive/v3/files/${id}?alt=media`, { headers: { Range: `bytes=0-${n - 1}` } }]);
  if (r.error) return r;
  const out = new Uint8Array(n),
    reader = r.res.body?.getReader();
  let got = 0;
  try {
    while (reader && got < n) {
      const { done, value } = await reader.read();
      if (done) break;
      const k = Math.min(value.length, n - got);
      out.set(value.subarray(0, k), got);
      got += k;
    }
  } catch {
    return { error: BUSY };
  } finally {
    reader?.cancel().catch(() => {});
  }
  return out.subarray(0, got);
}
// A take or track deleted in the room: its file goes to the Drive's trash (the admin can restore it for 30 days).
// One already gone or trashed is fine; a file outside the room's folder is refused (a metadata read), unless the id is
// known: one from the room's own takes (it passed verifyUpload), trashed with one call. ticket: a refused upload report's;
// only the file that ticket started goes (another member's upload, still on its way, stays).
export async function deleteFile(room, id, known = false, ticket?) {
  if (!fileId(id)) return { error: NOT_OURS };
  if (!known) {
    const r = await call(room, () => [META(id)]);
    if (r.error) return /gone/.test(r.error) ? {} : r;
    const f = (await r.res.json().catch(() => null)) ?? {};
    if (!inRoom(f, r.folder) || (ticket !== undefined && f.appProperties?.ticket !== ticket)) return { error: NOT_OURS };
    if (f.trashed) return {};
  }
  const t = await call(room, () => [`/drive/v3/files/${id}`, { method: 'PATCH', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ trashed: true }) }]);
  return t.error && !/gone/.test(t.error) ? t : {};
}

// In the room's Durable Object (its jam download route): stream a file to a member who passed the key check, with
// { token, folder } from accessToken.
// The file must be in the room's folder (a metadata read first). The body goes straight through (nothing buffered: the
// free plan's 128 MB and 10 ms of CPU), Range included.
export async function streamFile(env, { token, folder }, id, range) {
  const cors = { 'Access-Control-Allow-Origin': '*' };
  const no = (status, error) => Response.json({ error }, { status, headers: cors });
  if (!fileId(id)) return no(404, 'That recording is unknown.');
  const get = (path, headers = {}) => fetch(api(env) + path, { headers: { ...headers, Authorization: `Bearer ${token}` } }).catch(() => null);
  const m = await get(META(id));
  if (!m?.ok) return no(m?.status === 404 ? 404 : 502, m ? await failure(m) : BUSY);
  const f = (await m.json().catch(() => null)) ?? {};
  if (!inRoom(f, folder)) return no(403, NOT_OURS);
  if (f.trashed) return no(404, 'That recording is gone from Google Drive.');
  const res = await get(`/drive/v3/files/${id}?alt=media`, range ? { Range: range } : {});
  if (!res?.ok) return no(res?.status === 404 ? 404 : 502, res ? await failure(res) : BUSY);
  const headers = { ...cors, 'Content-Type': 'application/octet-stream', 'Cache-Control': 'private, max-age=31536000, immutable' }; // ids are never reused
  for (const h of ['Content-Length', 'Content-Range', 'Accept-Ranges']) if (res.headers.has(h)) headers[h] = res.headers.get(h);
  return new Response(res.body, { status: res.status, headers });
}
