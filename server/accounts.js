// Optional accounts (.claude/notes/accounts-plan.md, stage 1): a username and password, a recovery code, a session per
// device, and one settings doc per account that the app syncs between devices (renderer/sync.js says which keys; last
// write wins per key). Guests never touch any of this. One Durable Object ('accounts', SQLite) holds every account: it
// is sign-in's single point of failure, never the rooms' or the calls'.
//
// Sessions are opaque random tokens (only their SHA-256 is stored), not signed ones: a sign-out takes effect at once, no
// key to generate, keep or rotate. Rooms don't ask about accounts yet (room membership by account, the plan's stage 2,
// will: see accounts-plan.md), and host.js (a friend's computer) never gets a token: there a signed-in user is a guest.
//
// HTTP: POST /account/<action>, a JSON body sent as text/plain (a "simple" request: no CORS preflight from the desktop
// app's file: page), the token in the body, never in a URL. No cookies, so `Access-Control-Allow-Origin: *` gives a
// page elsewhere nothing it doesn't already hold.
import { DurableObject } from 'cloudflare:workers';
import Argon2 from '@phi-ag/argon2';
import argonWasm from '@phi-ag/argon2/argon2.wasm';
import { lockoutKey, sweepFails } from './ip.js';
import { SYNC_KEYS, SYNC_PREFIXES, SYNC_MAX, SYNC_PREFIX_MAX, isSynced, isSecret, sealedOf } from '../renderer/sync.js';
import { avatarOf, profileOf, nameFrom, ownerKeyOf, limited } from '../rules.js';
import { scenesFrom, presetsFrom, goneFrom, SCENES_CHARS, PRESETS_CHARS } from '../renderer/presets.js';

// Passwords: Argon2id at OWASP's minimum (19 MiB, 2 passes, 1 lane, a 16-byte salt, a 32-byte hash) by @phi-ag/argon2
// (MIT; the reference phc-winner-argon2 C, CC0/Apache-2.0, built to WASM). Its .wasm is bundled as a module (workerd
// won't compile WASM from bytes at run time) and instantiated once. A Durable Object has 30 s of CPU per request, also on
// the free plan, so the hashing runs there and the Worker (10 ms) only forwards (accounts.test.js prints the time). Stored
// with its parameters, so they can change later. Older accounts hold PBKDF2-SHA256 at 100,000 iterations (Cloudflare's
// WebCrypto ceiling, workerd #1346): still checked, and rehashed with Argon2id at their next sign-in.
const ARGON = { m: 19456, t: 2, p: 1 };
const SESSION_MS = 30 * 864e5; // a session lasts 30 days from the app's last launch (refresh)
const DEVICES = 20; // sessions per account: a sign-in past it ends the least recently used
const ACCOUNTS_MAX = 5000; // shortcut: a fixed cap against sign-up floods (≤ ~330 MB at 64 KB each); raise it if friends ever reach it
const BODY_MAX = 3 * SYNC_MAX; // a settings write: its values escaped inside JSON
const USER = /^[a-z0-9_.-]{3,32}$/;
const PASSWORD_MIN = 10;
const SHORT = `A password is ${PASSWORD_MIN} to 256 characters.`;
const BUSY = 'Sign-in is busy. Try again in a minute.';
// Rows written are the free plan's scarcest daily budget (~100k, shared by every Durable Object), so writes are rationed:
// password hashes, all addresses together (in memory): sign-in can't be made to burn CPU all day. Argon2id costs about
// what PBKDF2 did here (~19 ms in local workerd), so the count stays: ≤ ~11 s of the object's CPU a minute
const HASHES_PER_MINUTE = 600;
const SIGNINS_PER_HOUR = 10; // successful sign-ins, sign-ups and recoveries per address (each writes a session row)
const SIGNUPS_PER_HOUR = 5; // sign-up attempts per address (a taken username says so: this slows the probing)
const SIGNUPS_PER_DAY = 50; // new accounts in all: a flood makes sign-up busy for the day, not full for ever
// settings writes a day (in memory: an evicted object forgets): one account, and all of them together, so one signed-in
// client can't spend the free plan's daily writes (SYNC_WRITES_ACCOUNT / SYNC_WRITES_ALL vars: tests)
const SYNC_WRITES_ACCOUNT = 500, SYNC_WRITES_ALL = 20000;
const SYNC_BUSY = 'Sync is busy today. Try again later.';
const WRONG = 'Wrong username or password.'; // the same for an unknown username: no telling which accounts exist
const LOCKED = 'Too many wrong tries. Wait a minute, then try again.';
const SIGNED_OUT = 'Signed out. Sign in again.';
const enc = new TextEncoder();
const b64u = (bytes) => btoa(String.fromCharCode(...bytes)).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
const unb64u = (s) => Uint8Array.from(atob(s.replace(/-/g, '+').replace(/_/g, '/')), (c) => c.charCodeAt(0));
const random = (n) => crypto.getRandomValues(new Uint8Array(n));
const sha = async (s) => b64u(new Uint8Array(await crypto.subtle.digest('SHA-256', enc.encode(s))));
const same = (a, b) => { const x = enc.encode(a), y = enc.encode(b); return x.length === y.length && crypto.subtle.timingSafeEqual(x, y); };
async function pbkdf2(password, salt, n) {
  const key = await crypto.subtle.importKey('raw', enc.encode(password), 'PBKDF2', false, ['deriveBits']);
  return b64u(new Uint8Array(await crypto.subtle.deriveBits({ name: 'PBKDF2', hash: 'SHA-256', salt, iterations: n }, key, 256)));
}
let argon;
async function argon2id(password, salt, { m, t, p }) {
  argon ??= new Argon2(await WebAssembly.instantiate(argonWasm));
  return b64u(argon.hash(password, { salt, memoryCost: m, timeCost: t, parallelism: p, hashLength: 32 }).hash);
}
const hashPassword = async (password) => { const salt = random(16); return `argon2id$m=${ARGON.m},t=${ARGON.t},p=${ARGON.p}$${b64u(salt)}$${await argon2id(password, salt, ARGON)}`; };
// argon2id$m=<KiB>,t=<passes>,p=<lanes>$<salt>$<hash>, or an older account's pbkdf2$<n>$<salt>$<hash>; in constant time
async function passwordOk(password, stored) {
  const [kind, n, salt, hash] = stored.split('$');
  const got = kind === 'argon2id' ? await argon2id(password, unb64u(salt), Object.fromEntries(n.split(',').map((x) => [x[0], Number(x.slice(2))])))
    : await pbkdf2(password, unb64u(salt), Number(n));
  return same(got, hash);
}
// The recovery code: 20 characters of an alphabet without look-alikes (100 bits), shown once; stored as its SHA-256
// (that many bits need no slow hash). Typed back in any case, with or without the dashes.
const CODE = 'ABCDEFGHJKLMNPQRSTUVWXYZ23456789';
const newCode = () => [...random(20)].map((b) => CODE[b & 31]).join('').match(/.{4}/g).join('-');
const codeHash = (code) => sha(`recovery:${code.toUpperCase().replace(/[^A-Z0-9]/g, '')}`);

// Strings at the trust boundary: the right type and size, or undefined
const str = (v, min, max) => (typeof v === 'string' && [...v].length >= min && [...v].length <= max ? v : undefined);
const isObj = (o) => !!o && typeof o === 'object' && !Array.isArray(o);
const json = (v, max, keep) => { if (v.length > max) return; try { return keep(JSON.parse(v)); } catch {} };
const only = (re) => (v) => (re.test(v) ? v : undefined);
// Each synced key's value (a localStorage string) as the app writes it, or undefined (not kept)
const CHECK = {
  name: (v) => (v && nameFrom(v) === v ? v : undefined),
  pic: (v) => (avatarOf(v) === v ? v : undefined),
  profile: (v) => json(v, 1024, (o) => { const p = profileOf(o); return p && JSON.stringify(p); }),
  chatFont: only(/^[a-z]{1,20}$/),
  rooms: (v) => json(v, 4096, (a) => (Array.isArray(a) && a.length <= 10 && a.every((r) => isObj(r) && str(r.address, 1, 100) && typeof r.password === 'string' && r.password.length <= 200)
    ? JSON.stringify(a.map(({ address, password }) => ({ address, password }))) : undefined)),
  ownerKey: (v) => ownerKeyOf(v) ?? undefined,
  notify: only(/^[a-z]{1,12}$/),
  notifyToast: only(/^off$/),
  notifyBadge: only(/^off$/),
  notifyFlash: only(/^off$/),
  soundJoin: only(/^off$/),
  soundBoard: only(/^off$/),
  songLevel: only(/^(all|mentions|none)$/),
  msgSound: only(/^off$/),
  msgSoundKind: only(/^(uhoh|classic|custom)$/),
  jamAlerts: only(/^off$/),
  dnd: only(/^1$/),
  people: (v) => json(v, 24576, (o) => (isObj(o) && Object.keys(o).length <= 200 && Object.entries(o).every(([k, p]) => k.length <= 64 && isObj(p)
    && Object.keys(p).length <= 8 && Object.values(p).every((x) => typeof x === 'boolean' || (typeof x === 'number' && Number.isFinite(x)))) ? v : undefined)),
  pttKey: only(/^[\w+]{1,60}$/),
  // mixer scenes and strip presets: renderer/presets.js's own checks (known keys, clamped, capped), kept as they clean up
  scenes: (v) => json(v, SCENES_CHARS, (a) => (Array.isArray(a) ? JSON.stringify(scenesFrom(v)) : undefined)),
  stripPresets: (v) => json(v, PRESETS_CHARS, (a) => (Array.isArray(a) ? JSON.stringify(presetsFrom(v)) : undefined)),
  presetsGone: (v) => json(v, 4096, (a) => (Array.isArray(a) ? JSON.stringify(goneFrom(v)) : undefined)), // deleted ones' ids
  'adminKey:': only(/^[\w-]{8,64}$/),
  'notifyRoom:': only(/^(all|mentions|none)$/),
  'mute:': only(/^\d{1,15}$/), // when it ends (ms since 1970), or 0: until turned back on
  'notify:': (v) => json(v, 2048, (o) => (isObj(o) && Object.entries(o).every(([k, l]) => k.length <= 40 && ['all', 'mentions', 'none'].includes(l)) ? v : undefined)),
};
// The secrets (sync.js isSecret) come encrypted by the app: only their envelope and size can be checked here, never what's
// inside (the room list's shape, a key's format). Plaintext from an older app is still checked as before and kept.
for (const [k, max] of [['rooms', 8000], ['ownerKey', 200], ['adminKey:', 200]]) { const plain = CHECK[k]; CHECK[k] = (v) => sealedOf(v, max) ?? plain(v); }
for (const k of [...SYNC_KEYS, ...SYNC_PREFIXES]) if (!CHECK[k]) throw new Error(`accounts.js: no check for the synced key ${k}`);
const checkOf = (k) => CHECK[k] ?? CHECK[SYNC_PREFIXES.find((p) => k.startsWith(p))];

const accounts = (env) => env.ACCOUNTS.get(env.ACCOUNTS.idFromName('accounts'));
const CORS = { 'Access-Control-Allow-Origin': '*', 'Cache-Control': 'no-store' };
const ACTIONS = ['signup', 'login', 'recover', 'refresh', 'logout', 'devices', 'settings', 'password', 'recovery'];

// The Worker's part: the path, the size, JSON, then one call to the Accounts object. Never logs a body.
export async function accountHttp(req, env) {
  const out = (status, body) => Response.json(body, { status, headers: CORS });
  if (req.method === 'OPTIONS') return new Response(null, { status: 204, headers: { ...CORS, 'Access-Control-Allow-Methods': 'POST', 'Access-Control-Allow-Headers': 'Content-Type' } });
  const what = new URL(req.url).pathname.match(/^\/account\/([a-z]{1,20})$/)?.[1];
  if (!(ACTIONS.includes(what) || (what === 'peek' && env.ACCOUNTS_TEST)) || req.method !== 'POST') return out(404, { error: 'Not found.' });
  const body = await readJson(req);
  if (!isObj(body)) return out(400, { error: 'Bad request.' });
  try {
    const { status = 200, ...res } = await accounts(env).act(what, body, lockoutKey(req.headers.get('CF-Connecting-IP') ?? 'local'));
    return out(status, res);
  } catch (e) {
    console.error('account', what, e?.message); // the message only: bodies hold passwords
    return out(500, { error: 'The account server failed. Try again.' });
  }
}
async function readJson(req) {
  if (Number(req.headers.get('Content-Length')) > BODY_MAX) return;
  let text = '';
  const dec = new TextDecoder();
  for (const reader = req.body?.getReader(); reader;) {
    const { done, value } = await reader.read();
    if (done) break;
    text += dec.decode(value, { stream: true });
    if (text.length > BODY_MAX) { reader.cancel().catch(() => {}); return; }
  }
  try { return JSON.parse(text); } catch {}
}

export class Accounts extends DurableObject {
  constructor(ctx, env) {
    super(ctx, env);
    ctx.storage.sql.exec(`CREATE TABLE IF NOT EXISTS accounts (id TEXT PRIMARY KEY, user TEXT UNIQUE, pass TEXT, recovery TEXT, settings TEXT, created INTEGER);
      CREATE TABLE IF NOT EXISTS devices (hash TEXT PRIMARY KEY, id TEXT UNIQUE, account TEXT, label TEXT, created INTEGER, last INTEGER, expires INTEGER);
      CREATE INDEX IF NOT EXISTS devices_by_account ON devices (account, last);
      CREATE TABLE IF NOT EXISTS fails (key TEXT PRIMARY KEY, n INTEGER, until INTEGER)`);
    // ksalt: the salt the app derives its sync key from (sync.js syncKey; not secret), added after the first accounts
    if (!this.sql("SELECT 1 FROM pragma_table_info('accounts') WHERE name = 'ksalt'").length) ctx.storage.sql.exec('ALTER TABLE accounts ADD COLUMN ksalt TEXT');
  }
  sql(q, ...args) { return this.ctx.storage.sql.exec(q, ...args).toArray(); }

  async act(what, body, ip) {
    // tests only (accounts.test.js sets ACCOUNTS_TEST): an account's row as stored, after planting an older hash in it
    if (what === 'peek' && this.env.ACCOUNTS_TEST) {
      if (body.pass) this.sql('UPDATE accounts SET pass = ?, ksalt = NULL WHERE user = ?', body.pass, body.user);
      return this.sql('SELECT pass, ksalt, settings FROM accounts WHERE user = ?', body.user)[0] ?? {};
    }
    if (!ACTIONS.includes(what)) return { status: 404, error: 'Not found.' };
    // every call, per address, in memory (a restart forgets: a few more pass): a script can't make it hash all day
    const slow = limited(this.calls ??= new Map(), ip, { n: 60, ms: 60000, error: 'Slow down: too many account requests.' });
    if (slow) return { status: 429, error: slow };
    if (['signup', 'login', 'recover'].includes(what)) return this[what](body, ip);
    const me = await this.session(body.token);
    if (!me) return { status: 401, error: SIGNED_OUT };
    return this[what](body, ip, me);
  }

  // ---------- lockouts: 5 wrong tries from one address lock it a minute (as room passwords: ip.js), 10 on one
  // username lock it 15 minutes (so many addresses can't keep guessing one password); a right one clears both
  locked(keys) { const now = Date.now(); return keys.some((k) => (this.sql('SELECT until FROM fails WHERE key = ?', k)[0]?.until ?? 0) > now); }
  failed(key, max, ms) {
    const n = (this.sql('SELECT n FROM fails WHERE key = ?', key)[0]?.n ?? 0) + 1;
    // until: the lockout's end, else when it was touched (never a lockout: until <= now), so old rows can be swept
    this.sql('INSERT OR REPLACE INTO fails VALUES (?, ?, ?)', key, n >= max ? 0 : n, n >= max ? Date.now() + ms : Date.now());
    sweepFails(this);
  }
  // a ration kept in fails (survives a restart): over: max used within the window; spend counts one (a row write)
  over(key, max) { const r = this.sql('SELECT n, until FROM fails WHERE key = ?', key)[0]; return !!r && r.until > Date.now() && r.n >= max; }
  spend(key, ms) {
    const now = Date.now(), r = this.sql('SELECT n, until FROM fails WHERE key = ?', key)[0], live = r && r.until > now;
    this.sql('INSERT OR REPLACE INTO fails VALUES (?, ?, ?)', key, live ? r.n + 1 : 1, live ? r.until : now + ms);
    sweepFails(this);
  }
  busy() { return limited(this.hashes ??= new Map(), 'all', { n: HASHES_PER_MINUTE, ms: 60000, error: BUSY }); }
  wrong(ip, user) { this.failed(`ip:${ip}`, 5, 60000); this.failed(`user:${user}`, 10, 15 * 60000); return { status: 403, error: WRONG }; }
  // a sign-in's credentials: the account, or an error to send. An unknown username costs the same hash as a known one.
  async credentials(body, ip, proof) {
    const user = typeof body.user === 'string' ? body.user.trim().toLowerCase() : '';
    const secret = proof === 'code' ? str(body.code, 1, 64) : str(body.password, 1, 256);
    if (!USER.test(user) || !secret) return { error: { status: 400, error: WRONG } };
    if (this.locked([`ip:${ip}`, `user:${user}`])) return { error: { status: 429, error: LOCKED } };
    if (this.busy()) return { error: { status: 429, error: BUSY } };
    const acct = this.sql('SELECT * FROM accounts WHERE user = ?', user)[0];
    const ok = proof === 'code' ? same(await codeHash(secret), acct?.recovery ?? '-') && !!acct
      : (await passwordOk(secret, acct?.pass ?? (this.dummy ??= await hashPassword(b64u(random(16)))))) && !!acct;
    if (!ok) return { error: this.wrong(ip, user) };
    this.sql('DELETE FROM fails WHERE key IN (?, ?)', `ip:${ip}`, `user:${user}`);
    if (proof === 'password' && (!acct.ksalt || !acct.pass.startsWith('argon2id$'))) {
      // once per older account, one row write: PBKDF2 rehashed with Argon2id, and a sync key salt if it had none
      const pass = acct.pass.startsWith('argon2id$') ? acct.pass : await hashPassword(secret);
      // COALESCE: two first sign-ins at once (the hashes await, so they interleave) must agree on one ksalt
      acct.ksalt = this.sql('UPDATE accounts SET pass = ?, ksalt = COALESCE(ksalt, ?) WHERE id = ? RETURNING ksalt', pass, b64u(random(16)), acct.id)[0].ksalt;
    }
    return { acct };
  }
  // a new session for a device: the token goes to the app once; only its hash stays
  newSession(account, label) {
    const token = b64u(random(32)), now = Date.now();
    return sha(token).then((hash) => {
      this.sql('INSERT INTO devices VALUES (?, ?, ?, ?, ?, ?, ?)', hash, b64u(random(9)), account, str(label, 1, 40)?.replace(/[\p{Cc}]/gu, ' ') ?? 'A device', now, now, now + SESSION_MS);
      this.sql(`DELETE FROM devices WHERE account = ? AND hash NOT IN (SELECT hash FROM devices WHERE account = ? ORDER BY last DESC LIMIT ${DEVICES})`, account, account);
      return token;
    });
  }
  async session(token) {
    if (typeof token !== 'string' || !/^[\w-]{40,64}$/.test(token)) return null;
    const hash = await sha(token);
    const d = this.sql('SELECT d.id AS device, d.account, d.expires, a.user FROM devices d JOIN accounts a ON a.id = d.account WHERE d.hash = ?', hash)[0];
    if (!d) return null;
    if (d.expires < Date.now()) { this.sql('DELETE FROM devices WHERE hash = ?', hash); return null; }
    return { ...d, hash };
  }

  // ---------- actions: each answers an object (status: the HTTP status, 200 when missing)
  async signup(body, ip) {
    const user = typeof body.user === 'string' ? body.user.trim().toLowerCase() : '';
    if (!USER.test(user)) return { status: 400, error: 'A username is 3 to 32 letters, digits, dots, dashes or underscores.' };
    if (!str(body.password, PASSWORD_MIN, 256)) return { status: 400, error: SHORT };
    if (this.over(`new:${ip}`, SIGNUPS_PER_HOUR) || this.over(`in:${ip}`, SIGNINS_PER_HOUR)) return { status: 429, error: 'Too many new accounts from here. Try again in an hour.' };
    if (this.over('new:all', SIGNUPS_PER_DAY)) return { status: 429, error: 'Sign-up is busy today. Try again tomorrow.' };
    this.spend(`new:${ip}`, 3600000);
    // shortcut: a taken username says so (sign-up can't hide it); the hourly ration above is what limits the probing
    if (this.sql('SELECT 1 FROM accounts WHERE user = ?', user).length) return { status: 409, error: 'That username is taken.' };
    if (this.sql('SELECT COUNT(*) AS n FROM accounts')[0].n >= ACCOUNTS_MAX) return { status: 503, error: 'No new accounts for now.' };
    if (this.busy()) return { status: 429, error: BUSY };
    const id = crypto.randomUUID(), recovery = newCode(), ksalt = b64u(random(16));
    this.sql('INSERT INTO accounts (id, user, pass, recovery, settings, created, ksalt) VALUES (?, ?, ?, ?, ?, ?, ?)', id, user, await hashPassword(body.password), await codeHash(recovery), '{}', Date.now(), ksalt);
    this.spend('new:all', 864e5);
    return { token: await this.signedIn(id, body.device, ip), user, recovery, ksalt };
  }
  async login(body, ip) {
    if (this.over(`in:${ip}`, SIGNINS_PER_HOUR)) return { status: 429, error: 'Too many sign-ins from here. Try again in an hour.' };
    const { acct, error } = await this.credentials(body, ip, 'password');
    return error ?? { token: await this.signedIn(acct.id, body.device, ip), user: acct.user, ksalt: acct.ksalt };
  }
  // a new session, counted in the address's sign-in ration
  signedIn(account, label, ip) { this.spend(`in:${ip}`, 3600000); return this.newSession(account, label); }
  // A forgotten password: the recovery code sets a new one, signs out every device, and is replaced (shown once again).
  // The encrypted secrets go (their key came from the old password: nobody can read them now) and the sync key gets a
  // new salt; each device that still has its own copies sends them back, encrypted anew, when it signs in.
  async recover(body, ip) {
    if (!str(body.password, PASSWORD_MIN, 256)) return { status: 400, error: SHORT };
    if (this.over(`in:${ip}`, SIGNINS_PER_HOUR)) return { status: 429, error: 'Too many sign-ins from here. Try again in an hour.' };
    const { acct, error } = await this.credentials(body, ip, 'code');
    if (error) return error;
    const recovery = newCode(), ksalt = b64u(random(16)), doc = JSON.parse(acct.settings);
    for (const k of Object.keys(doc)) if (isSecret(k) && sealedOf(doc[k].v)) delete doc[k]; // gone, not a removal: devices keep theirs
    this.sql('UPDATE accounts SET pass = ?, recovery = ?, ksalt = ?, settings = ? WHERE id = ?', await hashPassword(body.password), await codeHash(recovery), ksalt, JSON.stringify(doc), acct.id);
    this.sql('DELETE FROM devices WHERE account = ?', acct.id);
    return { token: await this.signedIn(acct.id, body.device, ip), user: acct.user, recovery, ksalt };
  }
  // On each launch: the session lives 30 more days (the token stays the same: two tabs share it); written at most once a
  // day per device (each launch writing a row would spend the free plan's daily writes)
  refresh(body, ip, me) {
    const now = Date.now();
    this.sql('UPDATE devices SET last = ?, expires = ? WHERE hash = ? AND last < ?', now, now + SESSION_MS, me.hash, now - 864e5);
    return { user: me.user, device: me.device };
  }
  // This device (nothing given), another of yours (device: its id), or all of them (all: true)
  logout(body, ip, me) {
    if (body.all === true) this.sql('DELETE FROM devices WHERE account = ?', me.account);
    else if (body.device !== undefined) this.sql('DELETE FROM devices WHERE account = ? AND id = ?', me.account, String(body.device).slice(0, 20));
    else this.sql('DELETE FROM devices WHERE hash = ?', me.hash);
    return { ok: true };
  }
  devices(body, ip, me) {
    return { devices: this.sql('SELECT id, label, created, last FROM devices WHERE account = ? ORDER BY last DESC', me.account).map((d) => ({ ...d, current: d.id === me.device })) };
  }
  // A new password; set: the account's secrets the app encrypted again under the new password's key (the server can't).
  // They replace the stored ones in the same write as the password, whatever their t (never refused as older, rationed
  // or too big: one left sealed under the old key would be lost); any other encrypted secret goes, as in a reset.
  async password(body, ip, me) {
    if (!str(body.next, PASSWORD_MIN, 256)) return { status: 400, error: SHORT };
    const { acct, error } = await this.credentials({ user: me.user, password: body.password }, ip, 'password');
    if (error) return error;
    const pass = await hashPassword(body.next), now = Date.now(), set = isObj(body.set) ? body.set : {};
    const doc = JSON.parse(this.sql('SELECT settings FROM accounts WHERE id = ?', me.account)[0].settings); // read after the awaits
    for (const [k, e] of Object.entries(doc)) {
      if (!isSecret(k) || e.v === null) continue;
      const v = typeof set[k]?.v === 'string' && sealedOf(set[k].v) ? checkOf(k)(set[k].v) : undefined;
      if (v) doc[k] = { v, t: Math.max(e.t, now) }; else if (sealedOf(e.v)) delete doc[k];
    }
    this.sql('UPDATE accounts SET pass = ?, settings = ? WHERE id = ?', pass, JSON.stringify(doc), me.account);
    this.sql('DELETE FROM devices WHERE account = ? AND hash != ?', me.account, me.hash); // the others sign in with the new one
    return { ok: true, ksalt: acct.ksalt };
  }
  // A new recovery code (the old one stops working): only with the password, since the code itself is never kept
  async recovery(body, ip, me) {
    const { error } = await this.credentials({ user: me.user, password: body.password }, ip, 'password');
    if (error) return error;
    const recovery = newCode();
    this.sql('UPDATE accounts SET recovery = ? WHERE id = ?', await codeHash(recovery), me.account);
    return { recovery };
  }
  // Settings: { set: { key: { v: string | null (removed), t: when it changed, ms } } } merges, newest per key wins;
  // the answer is the whole doc and ksalt. Keys or values outside the allowlist are left out (skipped), never stored.
  // An app that doesn't say enc: 'v1' (older than encryption) never gets an encrypted value: it would save it as its rooms.
  settings(body, ip, me) {
    const row = this.sql('SELECT settings, ksalt FROM accounts WHERE id = ?', me.account)[0], doc = JSON.parse(row.settings);
    const answer = (extra) => ({ settings: body.enc === 'v1' ? doc : Object.fromEntries(Object.entries(doc).filter(([k, e]) => !isSecret(k) || !sealedOf(e.v))), ksalt: row.ksalt, ...extra });
    if (body.set === undefined) return answer();
    if (!isObj(body.set) || Object.keys(body.set).length > 300) return { status: 400, error: 'Bad settings.' };
    const slow = limited(this.writes ??= new Map(), me.device, { n: 30, ms: 60000, error: 'Slow down: too many settings changes.' });
    if (slow) return { status: 429, error: slow };
    const daily = (map, key, n) => limited(map, key, { n, ms: 864e5, error: SYNC_BUSY });
    const busy = daily(this.daily ??= new Map(), me.account, Number(this.env.SYNC_WRITES_ACCOUNT) || SYNC_WRITES_ACCOUNT)
      ?? daily(this.dailyAll ??= new Map(), 'all', Number(this.env.SYNC_WRITES_ALL) || SYNC_WRITES_ALL);
    if (busy) return { status: 429, error: busy }; // the app keeps them waiting and tries again later, as after a failed send
    const now = Date.now(), skipped = [];
    // the doc's size kept as it grows: a key that would pass 64 KB, or a prefix's 50th, is skipped alone
    const size = (k, e) => (e ? JSON.stringify(k).length + JSON.stringify(e).length + 2 : 0);
    let total = JSON.stringify(doc).length, changed = false;
    const count = (p) => Object.keys(doc).filter((k) => k.startsWith(p)).length;
    for (const [k, e] of Object.entries(body.set)) {
      const v = !isSynced(k) || !isObj(e) || typeof e.t !== 'number' || !Number.isFinite(e.t) ? undefined
        : e.v === null ? null : typeof e.v === 'string' ? checkOf(k)(e.v) : undefined;
      const t = Math.min(Math.max(0, Math.round(e?.t)), now); // a clock ahead can't win forever
      const prefix = SYNC_PREFIXES.find((p) => k.startsWith(p));
      const grown = total + size(k, { v, t }) - size(k, doc[k]);
      // plaintext (an older app, a device without the key) never replaces ciphertext: no wiping, no downgrade
      if (typeof v === 'string' && isSecret(k) && sealedOf(doc[k]?.v) && !sealedOf(v)) { skipped.push(k.slice(0, 60)); continue; }
      if (v !== undefined && (doc[k]?.t ?? -1) >= t) continue; // an older change than the one kept
      if (v === undefined || grown > SYNC_MAX || (prefix && !doc[k] && count(prefix) >= SYNC_PREFIX_MAX)) { skipped.push(k.slice(0, 60)); continue; }
      doc[k] = { v, t };
      total = grown;
      changed = true;
    }
    if (changed) this.sql('UPDATE accounts SET settings = ? WHERE id = ?', JSON.stringify(doc), me.account);
    return answer(skipped.length && { skipped });
  }
}
