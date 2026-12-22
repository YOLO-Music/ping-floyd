// Optional accounts (.claude/notes/accounts-plan.md, stage 1): a username and password, a recovery code, a session per
// device, and one settings doc per account that the app syncs between devices (renderer/sync.ts says which keys; last
// write wins per key). Guests never touch any of this. One Durable Object ('accounts', SQLite) holds every account: it
// is sign-in's single point of failure, never the rooms' or the calls'.
//
// Sessions are opaque random tokens (only their SHA-256 is stored), not signed ones: a sign-out takes effect at once, no
// key to generate, keep or rotate. Rooms don't ask about accounts yet (room membership by account, the plan's stage 2,
// will: see accounts-plan.md), and host.ts (a friend's computer) never gets a token: there a signed-in user is a guest.
//
// HTTP: POST /account/<action>, a JSON body sent as text/plain (a "simple" request: no CORS preflight from the desktop
// app's file: page), the token in the body, never in a URL. No cookies, so `Access-Control-Allow-Origin: *` gives a
// page elsewhere nothing it doesn't already hold.
import { DurableObject } from 'cloudflare:workers';
import Argon2 from '@phi-ag/argon2';
import argonWasm from '@phi-ag/argon2/argon2.wasm';
import { lockoutKey, sweepFails } from './ip.js';
import { SYNC_KEYS, SYNC_PREFIXES, SYNC_MAX, SYNC_PREFIX_MAX, isSynced, isSecret, sealedOf, pruneSettings, GONE_KEEP } from '../renderer/sync.ts';
import { avatarOf, profileOf, nameFrom, ownerKeyOf, limited, statusOf, LIMITS } from '../shared/rules.ts';
import { scenesFrom, presetsFrom, goneFrom, SCENES_CHARS, PRESETS_CHARS } from '../renderer/presets.ts';
import { audOf, newIdentityKey, signIdentity, IDENTITY_MS } from './identity.js';

// Passwords: Argon2id at OWASP's minimum (19 MiB, 2 passes, 1 lane, a 16-byte salt, a 32-byte hash) by @phi-ag/argon2
// (MIT; the reference phc-winner-argon2 C, CC0/Apache-2.0, built to WASM). Its .wasm is bundled as a module (workerd
// won't compile WASM from bytes at run time) and instantiated once. A Durable Object has 30 s of CPU per request, also on
// the free plan, so the hashing runs there and the Worker (10 ms) only forwards (accounts.test.js prints the time). Stored
// with its parameters, so they can change later. Older accounts hold PBKDF2-SHA256 at 100,000 iterations (Cloudflare's
// WebCrypto ceiling, workerd #1346): still checked, and rehashed with Argon2id at their next sign-in.
const ARGON = { m: 19456, t: 2, p: 1 };
const SESSION_MS = 30 * 864e5; // a session lasts 30 days from the app's last launch (refresh)
const FRESH_MS = 10 * 60000; // a first password and Unlink need a sign-in this recent: a copied token alone can't take the account (#765)
if (GONE_KEEP < 2 * SESSION_MS) throw new Error('accounts.ts: a removal must outlive a session (sync.js GONE_KEEP)');
const DEVICES = 20; // sessions per account: a sign-in past it ends the least recently used
const ACCOUNTS_MAX = 5000; // shortcut: a fixed cap against sign-up floods (≤ ~1 GB at 64 KB of settings and 128 KB of racks each; the free plan keeps 5 GB); raise it if friends ever reach it
const BODY_MAX = 3 * SYNC_MAX; // a settings write: its values escaped inside JSON
// Next's effect racks (#1093): one more secret key, kept here and not in renderer/sync.ts (today's app has no use for
// it). Outside SYNC_MAX, with its own cap: plug-in states would crowd out every other setting. Its ciphertext holds
// the app's 96 KB (pf-core's RACKS_MAX), and fits BODY_MAX when a password change sends it with the other secrets.
const RACKS = 'racks',
  RACKS_MAX = 132000;
const kept = (k) => k === RACKS || isSynced(k);
const secret = (k) => k === RACKS || isSecret(k);
const sealed = (v) => sealedOf(v, RACKS_MAX); // each key's own cap is its CHECK's
// Next's direct message history (#625): one encrypted row per conversation, outside the settings, so no settings write
// touches it. id: a keyed hash of whose conversation it is (the server can't tell); rev: a write names the one it was made
// from, so two devices never write over each other.
const DM_ID = /^[\w-]{43}$/;
const DM_BYTES = 2 * 1024 * 1024, // per account, all its conversations
  DM_ROWS = 500,
  DM_DATABASE = 500 * 1024 * 1024; // no more once every account's data together is this big (one object holds 1 GB on the free plan)
// conversations written a day (in memory, as SYNC_WRITES_*, and apart from them: DMs never use up the settings' writes)
const DM_WRITES_ACCOUNT = 1000,
  DM_WRITES_ALL = 20000;
// rows read a day for one account's messages (in memory too): a call reads every row's rev, so 500 conversations synced
// every 5 minutes on three devices, day and night, stay under it (the free plan has 5 million; DM_READS var: tests)
const DM_READS = 1000000;
const DM_PART = 256 * 1024; // the most rows' text in one answer: a slow link brings a full account in parts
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
// new accounts a day (rules.js LIMITS.signup): per address, and in all (a flood makes sign-up busy for the day, not
// full for ever; SIGNUPS_ALL var: tests)
const signupsAll = (env) => Number(env.SIGNUPS_ALL) || LIMITS.signup.all;
// settings writes a day (in memory: an evicted object forgets): one account, and all of them together, so one signed-in
// client can't spend the free plan's daily writes (SYNC_WRITES_ACCOUNT / SYNC_WRITES_ALL vars: tests)
const SYNC_WRITES_ACCOUNT = 500,
  SYNC_WRITES_ALL = 20000;
const SYNC_BUSY = 'Sync is busy today. Try again later.';
const WRONG = 'Wrong username or password.'; // the same for an unknown username: no telling which accounts exist
const LOCKED = 'Too many wrong tries. Wait a minute, then try again.';
const SIGNED_OUT = 'Signed out. Sign in again.';
const enc = new TextEncoder();
const b64u = (bytes) =>
  btoa(String.fromCharCode(...bytes))
    .replace(/\+/g, '-')
    .replace(/\//g, '_')
    .replace(/=+$/, '');
const unb64u = (s) => Uint8Array.from(atob(s.replace(/-/g, '+').replace(/_/g, '/')), (c) => c.charCodeAt(0));
const random = (n) => crypto.getRandomValues(new Uint8Array(n));
const sha = async (s) => b64u(new Uint8Array(await crypto.subtle.digest('SHA-256', enc.encode(s))));
const same = (a, b) => {
  const x = enc.encode(a),
    y = enc.encode(b);
  return x.length === y.length && crypto.subtle.timingSafeEqual(x, y);
};
async function pbkdf2(password, salt, n) {
  const key = await crypto.subtle.importKey('raw', enc.encode(password), 'PBKDF2', false, ['deriveBits']);
  return b64u(new Uint8Array(await crypto.subtle.deriveBits({ name: 'PBKDF2', hash: 'SHA-256', salt, iterations: n }, key, 256)));
}
let argon;
async function argon2id(password, salt, { m, t, p }: Record<string, number>) {
  argon ??= new Argon2(await WebAssembly.instantiate(argonWasm));
  return b64u(argon.hash(password, { salt, memoryCost: m, timeCost: t, parallelism: p, hashLength: 32 }).hash);
}
const hashPassword = async (password) => {
  const salt = random(16);
  return `argon2id$m=${ARGON.m},t=${ARGON.t},p=${ARGON.p}$${b64u(salt)}$${await argon2id(password, salt, ARGON)}`;
};
// argon2id$m=<KiB>,t=<passes>,p=<lanes>$<salt>$<hash>, or an older account's pbkdf2$<n>$<salt>$<hash>; in constant time
async function passwordOk(password, stored) {
  const [kind, n, salt, hash] = stored.split('$');
  const got = kind === 'argon2id' ? await argon2id(password, unb64u(salt), Object.fromEntries(n.split(',').map((x) => [x[0], Number(x.slice(2))]))) : await pbkdf2(password, unb64u(salt), Number(n));
  return same(got, hash);
}
// The recovery code: 20 characters of an alphabet without look-alikes (100 bits), shown once; stored as its SHA-256
// (that many bits need no slow hash). Typed back in any case, with or without the dashes.
const CODE = 'ABCDEFGHJKLMNPQRSTUVWXYZ23456789';
const newCode = () =>
  [...random(20)]
    .map((b) => CODE[b & 31])
    .join('')
    .match(/.{4}/g)
    .join('-');
const codeHash = (code) => sha(`recovery:${code.toUpperCase().replace(/[^A-Z0-9]/g, '')}`);

// Strings at the trust boundary: the right type and size, or undefined
const str = (v, min, max) => (typeof v === 'string' && [...v].length >= min && [...v].length <= max ? v : undefined);
const isObj = (o): o is Untrusted => !!o && typeof o === 'object' && !Array.isArray(o);
const json = (v, max, keep) => {
  if (v.length > max) return;
  try {
    return keep(JSON.parse(v));
  } catch {}
};
const only = (re) => (v) => (re.test(v) ? v : undefined);
// Each synced key's value (a localStorage string) as the app writes it, or undefined (not kept)
const CHECK = {
  name: (v) => (v && nameFrom(v) === v ? v : undefined),
  pic: (v) => (avatarOf(v) === v ? v : undefined),
  profile: (v) =>
    json(v, 1024, (o) => {
      const p = profileOf(o);
      return p && JSON.stringify(p);
    }),
  statusText: (v) => (statusOf({ status: v }).status === v ? v : undefined), // people.js's status line, already plain and capped
  statusEmoji: (v) => (statusOf({ emoji: v }).emoji === v ? v : undefined), // one emoji (#743)
  statusUntil: only(/^\d{13}$/), // when the custom status clears (ms)
  presence: only(/^(idle|invisible)$/), // the status you chose (Do Not Disturb is dnd; none: online)
  presenceUntil: only(/^\d{13}$/),
  chatFont: only(/^[a-z]{1,20}$/),
  theme: only(/^(slate|blurple|midnight|aubergine|light|contrast|system)$/), // none: dark (renderer/theme.js THEMES)
  accent: only(/^#[0-9a-f]{6}$/), // none: the theme's own (theme.js)
  rooms: (v) =>
    json(v, 4096, (a) =>
      Array.isArray(a) && a.length <= 10 && a.every((r) => isObj(r) && str(r.address, 1, 100) && typeof r.password === 'string' && r.password.length <= 200)
        ? JSON.stringify(a.map(({ address, password, t }) => ({ address, password, ...(Number.isFinite(t) && { t }) })))
        : undefined
    ),
  // the rooms forgotten on any device (#765), so a merge of Your rooms doesn't bring them back
  roomsGone: (v) =>
    json(v, 4096, (a) =>
      Array.isArray(a) && a.length <= 30 && a.every((g) => isObj(g) && str(g.address, 1, 100) && Number.isFinite(g.t)) ? JSON.stringify(a.map(({ address, t }) => ({ address, t }))) : undefined
    ),
  ownerKey: (v) => ownerKeyOf(v) ?? undefined,
  notify: only(/^[a-z]{1,12}$/),
  notifyToast: only(/^off$/),
  notifyBadge: only(/^off$/),
  notifyFlash: only(/^off$/),
  soundJoin: only(/^off$/),
  soundMute: only(/^off$/),
  soundBoard: only(/^off$/),
  songLevel: only(/^(all|mentions|none)$/),
  msgSound: only(/^off$/),
  msgSoundKind: only(/^(uhoh|classic|custom)$/),
  jamVoice: only(/^off$/),
  jamSongs: only(/^off$/),
  jamTakes: only(/^on$/),
  dnd: only(/^1$/),
  people: (v) =>
    json(v, 24576, (o) =>
      isObj(o) &&
      Object.keys(o).length <= 200 &&
      Object.entries(o).every(
        ([k, p]) => k.length <= 64 && isObj(p) && Object.keys(p).length <= 8 && Object.values(p).every((x) => typeof x === 'boolean' || (typeof x === 'number' && Number.isFinite(x)))
      )
        ? v
        : undefined
    ),
  pttKey: only(/^[\w+]{1,60}$/),
  // mixer scenes and strip presets: renderer/presets.ts's own checks (known keys, clamped, capped), kept as they clean up
  scenes: (v) => json(v, SCENES_CHARS, (a) => (Array.isArray(a) ? JSON.stringify(scenesFrom(v)) : undefined)),
  stripPresets: (v) => json(v, PRESETS_CHARS, (a) => (Array.isArray(a) ? JSON.stringify(presetsFrom(v)) : undefined)),
  presetsGone: (v) => json(v, 4096, (a) => (Array.isArray(a) ? JSON.stringify(goneFrom(v)) : undefined)), // deleted ones' ids
  // Saved for later (renderer/chat.js): message refs and a snippet only, up to 50
  saved: (v) =>
    json(v, 32768, (a) =>
      Array.isArray(a) &&
      a.length <= 50 &&
      a.every(
        (s) =>
          isObj(s) &&
          str(s.room, 1, 200) &&
          str(s.channel, 1, 40) &&
          Number.isInteger(s.id) &&
          (s.id as number) > 0 &&
          str(s.name ?? '', 0, 32) !== undefined &&
          str(s.snippet ?? '', 0, 80) !== undefined &&
          (s.ts === undefined || Number.isFinite(s.ts)) &&
          (s.remindAt === undefined || Number.isFinite(s.remindAt))
      )
        ? v
        : undefined
    ),
  'adminKey:': only(/^[\w-]{8,64}$/),
  'notifyRoom:': only(/^(all|mentions|none)$/),
  'mute:': only(/^\d{1,15}$/), // when it ends (ms since 1970), or 0: until turned back on
  'notify:': (v) => json(v, 2048, (o) => (isObj(o) && Object.entries<any>(o).every(([k, l]) => k.length <= 40 && ['all', 'mentions', 'none'].includes(l)) ? v : undefined))
};
// The secrets (sync.js isSecret) come encrypted by the app: only their envelope and size can be checked here, never what's
// inside (the room list's shape, a key's format). Plaintext from an older app is still checked as before and kept.
for (const [k, max] of [
  ['rooms', 8000],
  ['roomsGone', 8000],
  ['ownerKey', 200],
  ['adminKey:', 200]
] as [string, number][]) {
  const plain = CHECK[k];
  CHECK[k] = (v) => sealedOf(v, max) ?? plain(v);
}
CHECK[RACKS] = (v) => sealed(v) ?? undefined; // only ever encrypted: no older app sends it plain
for (const k of [...SYNC_KEYS, ...SYNC_PREFIXES]) if (!CHECK[k]) throw new Error(`accounts.js: no check for the synced key ${k}`);
const checkOf = (k) => CHECK[k] ?? CHECK[SYNC_PREFIXES.find((p) => k.startsWith(p))];

// ---------- Sign in with Discord (scope identify: Discord's user id, nothing else; no email). The app asks to start
// (discord/start: a flow row with its state and PKCE verifier, 10 minutes), the browser goes through Discord's consent to
// GET /auth/discord (or /oauth/discord, older flows; discordCallback: the state checked, the code swapped with the verifier, the user's id read, Discord's
// token dropped; only noted, nothing linked or made yet), and the app picks the result up once with the flow's id (128 bits)
// AND the proof: a one-time secret the callback hands only to the browser that approved it (web: a cookie for discord/finish, redeemed
// only by the tab whose sessionStorage has the flow; desktop: a 6-digit code on /auth/discord/done's page, which hands it to
// the app as pingfloyd://discord?proof=… or shows it to type; either way only the app holding the flow id can use it, 3 tries). So a sign-in link sent to someone else can't give its sender their account (login CSRF): the sender
// never sees the proof. Never a redirect to 127.0.0.1 (#529: Chrome flags a public page sending a secret there). discord/finish
// then finds, makes or links the account and makes the session token (never stored but as its hash). Secrets DISCORD_CLIENT_ID/SECRET; tests point DISCORD_AUTH,
// DISCORD_API and DISCORD_REDIRECT at a fake (scripts/fake-discord.js).
// ACCOUNTS_WORKER: the Accounts object is another Worker's (wrangler.next.toml's script_name), which holds the keys
const discordOn = (env) => !!((env.DISCORD_CLIENT_ID && env.DISCORD_CLIENT_SECRET) || env.ACCOUNTS_WORKER);
// New flows' redirect_uri: it must be registered with Discord (OAuth2 > Redirects), or Discord refuses the sign-in page.
// The callback serves /auth/discord and /oauth/discord either way. Check a new one before switching: open discord/start's
// url with this redirect_uri in a browser signed in to Discord ("Invalid OAuth2 redirect_uri" = not registered; Discord's
// page and API answer the same without a Discord session, so curl can't tell).
const DISCORD_REDIRECT = (env) => env.DISCORD_REDIRECT ?? 'https://ping.shittydev.com/auth/discord'; // registered 2026-12-15
// The cookie that carries the web proof from the callback to discord/finish (never in a URL: Chrome flagged the callback, #556)
const PROOF_COOKIE = (proof, age) => `pf_discord=${proof}; Path=/account/discord/finish; Max-Age=${age}; HttpOnly; Secure; SameSite=Lax`;
// Which room server a Worker is: the test site's rooms use this same Accounts object (wrangler.next.toml), and an invite
// left on one (#548) must never show on the other, where the same name is another room.
export const siteOf = (env) => new URL(DISCORD_REDIRECT(env)).host;
const WAITING = 20, // invites waiting for an account (#548)
  WAITING_MS = 30 * 864e5;
const FLOW = /^[\w-]{22}$/; // b64u of 16 random bytes
const FLOW_MS = 10 * 60000,
  TICKET_MS = 2 * 60000; // a flow waits for Discord 10 minutes, its result for the app 2
const NO_DISCORD = "Sign in with Discord isn't set up on this server yet.";
const AGAIN = 'Discord sign-in failed. Try again from Ping Floyd.';
const discordName = (name) => {
  // Discord's username (untrusted) as ours: the allowed characters, 3 to 32 of them
  const s = String(name ?? '')
    .toLowerCase()
    .replace(/[^a-z0-9_.-]/g, '')
    .slice(0, 27);
  return s.length >= 3 ? s : `discord${s}`;
};
// the desktop's code: 6 digits, uniform (2^32 values above 4,294,000,000 skipped: a multiple of 10^6 below)
const sixDigits = () => {
  let n;
  do n = crypto.getRandomValues(new Uint32Array(1))[0];
  while (n >= 4294000000);
  return String(n % 1e6).padStart(6, '0');
};
const suffix = () => [...random(4)].map((b) => 'abcdefghijklmnopqrstuvwxyz0123456789'[b % 36]).join('');

export const accounts = (env) => env.ACCOUNTS.get(env.ACCOUNTS.idFromName('accounts'));
// A private server (#613): the ALLOWED_DISCORD secret lists Discord usernames (comma- or space-separated, any case) whose accounts may
// use its rooms; allowed people add more in the app (the allowed table). Unset or empty: open to anyone, as before.
// Self-hosting (desktop/host.ts) never asks.
export const builtIn = (env): string[] =>
  String(env.ALLOWED_DISCORD ?? '')
    .split(/[\s,]+/)
    .map((s) => s.toLowerCase())
    .filter(Boolean);
// PRIVATE_SERVER = "1" (the Next test site, wrangler.next.toml): private even with no names, so then nobody gets in
export const isPrivate = (env) => builtIn(env).length > 0 || env.PRIVATE_SERVER === '1';
export const PRIVATE = 'This server is private. Host your own room with Host in the desktop app.';
const PRIVATE_SIGNUP = 'This server is private: new accounts are for its developers only. Host your own room with Host in the desktop app.';
const DNAME = /^[a-z0-9_.]{2,32}$/; // a Discord username as Discord makes them now
const ADDED_MAX = 200;
const CORS = { 'Access-Control-Allow-Origin': '*', 'Cache-Control': 'no-store' };
const ACTIONS = [
  'signup',
  'login',
  'recover',
  'refresh',
  'logout',
  'devices',
  'settings',
  'password',
  'recovery',
  'unlock',
  'dms',
  'discord/start',
  'discord/finish',
  'discord/unlink',
  'identity',
  'access',
  'invites'
];
const OPEN = ['signup', 'login', 'recover', 'discord/start', 'discord/finish']; // no session needed (discord/start checks its own for a link)

// GET /auth/discord (/oauth/discord for flows started before #556): Discord sends the browser here. A small page (desktop: with the code to type), or on the web back to the app.
export async function discordCallback(req, env) {
  if (!discordOn(env)) return card(503, { text: NO_DISCORD });
  const q = new URL(req.url).searchParams;
  try {
    // the token exchange needs the redirect_uri the flow started with: the callback path Discord sent the browser to
    const redirect = new URL(new URL(req.url).pathname, DISCORD_REDIRECT(env)).href;
    const r = await accounts(env).discordDone(q.get('state') ?? '', q.get('code'), q.get('error'), lockoutKey(req.headers.get('CF-Connecting-IP') ?? 'local'), redirect);
    // web: back to the page that started it, a flag only; the proof goes in a cookie only discord/finish gets (a failure
    // clears it: the app reads the error). Same origin only: no open redirect.
    if (r.web)
      return new Response(null, {
        status: 302,
        headers: { Location: '/?discord=1', 'Set-Cookie': PROOF_COOKIE(r.proof ?? '', r.proof ? 120 : 0), 'Cache-Control': 'no-store', 'Referrer-Policy': 'no-referrer' }
      });
    if (!r.proof) return card(r.status ?? 400, { text: r.text ?? AGAIN });
    // desktop: on to a clean path (Discord's code and the state never stay in the address bar or history); the 6-digit
    // proof and Discord's name go in a cookie only that page gets, once
    return new Response(null, {
      status: 302,
      headers: { Location: DONE_PATH, 'Set-Cookie': DONE_COOKIE(r.proof + encodeURIComponent(r.name ?? ''), 120), ...PAGE_HEADERS }
    });
  } catch (e) {
    console.error('discord', e?.message);
    return card(500, { text: AGAIN });
  }
}

// GET /auth/discord/done: the desktop's page after the callback. It reads its cookie once and clears it: a reload says
// the sign-in moved on. "Open Ping Floyd" is pingfloyd://discord?proof=…, tried once on load; apps before the link
// handler (0.5.1 to 0.5.3) take the code typed. The proof is useless without the flow id only the app that started it holds.
export function discordDonePage(req) {
  const v = /(?:^|;\s*)pf_dc_done=([^;]*)/.exec(req.headers.get('Cookie') ?? '')?.[1] ?? '';
  const proof = /^\d{6}/.exec(v)?.[0];
  let name = '';
  try {
    name = decodeURIComponent(v.slice(6)).slice(0, 32);
  } catch {}
  const res = proof
    ? card(200, { head: 'Almost done', text: `${name ? `Signed in to Discord as ${name}` : 'Signed in with Discord'}. Open Ping Floyd to finish.`, proof })
    : card(410, { head: 'This page was already used', text: 'You can close this tab. If Ping Floyd is still waiting, start again there.' });
  res.headers.set('Set-Cookie', DONE_COOKIE('', 0));
  return res;
}
const DONE_PATH = '/auth/discord/done';
const DONE_COOKIE = (v, age) => `pf_dc_done=${v}; Path=${DONE_PATH}; Max-Age=${age}; HttpOnly; Secure; SameSite=Lax`;
const PAGE_HEADERS = { 'Cache-Control': 'no-store', 'Referrer-Policy': 'no-referrer', 'X-Robots-Tag': 'noindex' };
const esc = (s) => String(s).replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);
// The Discord pages' card, in the app's look (renderer/style.css's tokens, copied: this page loads nothing else). head: the
// title; text: an error; proof: the link and the code, with one inline script (a nonce) that tries the link (then says it's
// finishing in the app) and copies the code.
function card(status, { head = "Couldn't sign in", text = '', proof = '' }) {
  const nonce = b64u(random(16));
  const body = proof
    ? `<h1 id="head">${esc(head)}</h1><p id="lead" class="lead">${esc(text)}</p>
<p class="ask">Your browser may ask to open Ping Floyd: choose <strong>Open</strong>.</p>
<a id="open" class="btn" href="pingfloyd://discord?proof=${proof}">Open Ping Floyd</a>
<p class="muted">Didn't open? Type this code in Ping Floyd</p>
<div class="row"><code id="code">${proof.slice(0, 3)} ${proof.slice(3)}</code><button id="copy" type="button" aria-label="Copy code to clipboard">Copy code</button></div>
<p id="said" class="sr" role="status"></p>
<p class="small">Didn't start a sign-in? Close this tab, and never share this code.</p>
<script nonce="${nonce}">
const code = document.getElementById('code'), copy = document.getElementById('copy'), said = document.getElementById('said');
// tried once in a hidden frame: a browser without the scheme (an older app) then fails quietly instead of replacing this page and its code
document.body.append(Object.assign(document.createElement('iframe'), { hidden: true, src: document.getElementById('open').href }));
document.getElementById('head').textContent = 'Finishing in Ping Floyd…';
document.getElementById('lead').textContent = document.getElementById('lead').textContent.replace('Open Ping Floyd to finish.', 'You can close this tab.'); // the Discord name stays
copy.onclick = () => navigator.clipboard.writeText(code.textContent.replace(/\\s/g, '')).then(() => {
  copy.textContent = said.textContent = 'Copied';
  setTimeout(() => { copy.textContent = 'Copy code'; said.textContent = ''; }, 2000);
}, () => getSelection().selectAllChildren(code));
</script>`
    : `<h1>${esc(head)}</h1><p class="lead">${esc(text)}</p>`;
  return new Response(
    `<!doctype html><html lang="en"><meta charset="utf-8"><meta name="viewport" content="width=device-width"><meta name="robots" content="noindex">
<meta name="color-scheme" content="dark light"><meta name="darkreader-lock"><link rel="icon" href="/icon-192.png">
<title>Ping Floyd</title><style>
:root{--bg-3:#1e1f22;--surface:#2b2d31;--well:#111214;--text:#dbdee1;--text-2:#b5bac1;--muted:#949ba4;--line:rgba(255,255,255,.06);--line-2:rgba(255,255,255,.12);--secondary:#4e5058;--secondary-hover:#6d6f78;--accent:#5865f2;--accent-hover:#4752c4;--focus:#00a8fc;--elev-3:0 0 0 1px var(--line-2),0 16px 40px rgba(0,0,0,.5),0 2px 8px rgba(0,0,0,.3);color-scheme:dark}
@media (prefers-color-scheme:light){:root{--bg-3:#e3e5e8;--surface:#fff;--well:#f2f3f5;--text:#313338;--text-2:#4e5058;--muted:#5c5e66;--line:rgba(0,0,0,.08);--line-2:rgba(0,0,0,.16);--secondary:#6d6f78;--secondary-hover:#5c5e66;--focus:#006ce7;--elev-3:0 0 0 1px var(--line-2),0 16px 40px rgba(0,0,0,.18),0 2px 8px rgba(0,0,0,.1);color-scheme:light}}
body{margin:0;min-height:100vh;display:grid;place-items:center;background:var(--bg-3);color:var(--text);font:15px/1.4 -apple-system,BlinkMacSystemFont,"Segoe UI",system-ui,sans-serif}
main{box-sizing:border-box;width:min(440px,calc(100vw - 32px));margin:16px 0;padding:40px 32px 32px;background:var(--surface);border-radius:12px;text-align:center;box-shadow:var(--elev-3)}
.brand{margin:0 0 24px;color:var(--muted);font-size:13px;font-weight:600;letter-spacing:.08em;text-transform:uppercase}
.brand img{display:block;width:48px;height:48px;margin:0 auto 8px;border-radius:12px}
h1{margin:0 0 8px;font-size:24px;line-height:1.25}
.lead{margin:0 0 32px;color:var(--text-2);overflow-wrap:anywhere}
.lead:last-child{margin:0}
.btn{display:block;padding:12px;border-radius:8px;background:var(--accent);color:#fff;font-weight:600;text-decoration:none}
.btn:hover{background:var(--accent-hover)}
a:focus-visible,button:focus-visible{outline:2px solid var(--focus);outline-offset:2px}
.ask{margin:-20px 0 12px;color:var(--text-2);font-size:14px}
.muted{margin:32px 0 12px;color:var(--text-2);font-size:14px}
.row{display:flex;flex-wrap:wrap;gap:12px;justify-content:center;align-items:center}
code{padding:8px 14px;background:var(--well);border:1px solid var(--line-2);border-radius:8px;font:600 20px/1.25 ui-monospace,"SF Mono",Menlo,Consolas,monospace;letter-spacing:.12em;word-spacing:.3em;white-space:nowrap;user-select:all}
button{padding:10px 14px;border:0;border-radius:4px;background:var(--secondary);color:#fff;font:inherit;font-size:14px;cursor:pointer;min-width:7.5em}
button:hover{background:var(--secondary-hover)}
.small{margin:32px 0 0;padding-top:16px;border-top:1px solid var(--line);color:var(--muted);font-size:12px}
.sr{position:absolute;width:1px;height:1px;overflow:hidden;clip:rect(0 0 0 0)}
</style><main><p class="brand"><img src="/icon-192.png" alt="">Ping Floyd</p>
${body}</main>`,
    {
      status,
      headers: {
        'Content-Type': 'text/html; charset=utf-8',
        'Content-Security-Policy': `default-src 'none'; style-src 'unsafe-inline'; img-src 'self'; frame-src pingfloyd:; script-src 'nonce-${nonce}'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'`,
        ...PAGE_HEADERS
      }
    }
  );
}

// The Worker's part: the path, the size, JSON, then one call to the Accounts object. Never logs a body.
export async function accountHttp(req, env) {
  const out = (status, body, more = {}) => Response.json(body, { status, headers: { ...CORS, ...more } });
  if (req.method === 'OPTIONS') return new Response(null, { status: 204, headers: { ...CORS, 'Access-Control-Allow-Methods': 'POST', 'Access-Control-Allow-Headers': 'Content-Type' } });
  const path = new URL(req.url).pathname;
  if (path === '/account/discord' && req.method === 'GET') return out(200, { on: discordOn(env), private: isPrivate(env) }); // the app shows its buttons only then; private: the join card leads with Discord (#694)
  if (path === '/account/identity-key' && req.method === 'GET') return out(200, await accounts(env).identityKey(), { 'Cache-Control': 'public, max-age=3600' }); // public: checks signed identities (#541)
  const what = path.match(/^\/account\/([a-z]{1,20}(?:\/[a-z]{1,10})?)$/)?.[1];
  if (!(ACTIONS.includes(what) || (what === 'peek' && env.ACCOUNTS_TEST)) || req.method !== 'POST') return out(404, { error: 'Not found.' });
  const body = await readJson(req);
  if (!isObj(body)) return out(400, { error: 'Bad request.' });
  // the web proof only from the callback's cookie (never the body: no proof in a URL to copy), cleared on use
  const cookie = what === 'discord/finish' && /(?:^|;\s*)pf_discord=([^;]*)/.exec(req.headers.get('Cookie') ?? '');
  if (what === 'discord/finish') body.proof = cookie?.[1];
  if (what === 'invites') body.site = siteOf(env); // ours to say, never the app's
  try {
    const { status = 200, ...res } = await accounts(env).act(what, body, lockoutKey(req.headers.get('CF-Connecting-IP') ?? 'local'));
    // Discord sends the browser back to this Worker's callback (the same address unless the Accounts object is another Worker's)
    if (what === 'discord/start' && typeof res.url === 'string') {
      const u = new URL(res.url);
      u.searchParams.set('redirect_uri', DISCORD_REDIRECT(env));
      res.url = u.href;
    }
    return out(status, res, cookie ? { 'Set-Cookie': PROOF_COOKIE('', 0) } : {});
  } catch (e) {
    console.error('account', what, e?.message); // the message only: bodies hold passwords
    return out(500, { error: 'The account server failed. Try again.' });
  }
}
async function readJson(req): Promise<unknown> {
  if (Number(req.headers.get('Content-Length')) > BODY_MAX) return;
  let text = '';
  const dec = new TextDecoder();
  for (const reader = req.body?.getReader(); reader;) {
    const { done, value } = await reader.read();
    if (done) break;
    text += dec.decode(value, { stream: true });
    if (text.length > BODY_MAX) {
      reader.cancel().catch(() => {});
      return;
    }
  }
  try {
    return JSON.parse(text);
  } catch {}
}

export class Accounts extends DurableObject {
  // In memory only, made on first use (rules.js limited's maps): a sleeping object forgets them.
  declare calls: Times;
  declare polls: Times;
  declare starts: Times;
  declare writes: Times;
  declare dmWrites: Times;
  declare hashes: Times;
  declare daily: Times;
  declare dailyAll: Times;
  declare dmDaily: Times;
  declare dmDailyAll: Times;
  declare dmReads: Map<string, { day: number; n: number }>;
  declare busyFlows: Set<string>;
  declare dummy: string;
  declare signer: Promise<any>;
  declare idCalls: Times;
  declare dmRows: number; // tests only: rows the last DM write cost, as Cloudflare bills them
  constructor(ctx, env) {
    super(ctx, env);
    ctx.storage.sql.exec(`CREATE TABLE IF NOT EXISTS accounts (id TEXT PRIMARY KEY, user TEXT UNIQUE, pass TEXT, recovery TEXT, settings TEXT, created INTEGER);
      CREATE TABLE IF NOT EXISTS devices (hash TEXT PRIMARY KEY, id TEXT UNIQUE, account TEXT, label TEXT, created INTEGER, last INTEGER, expires INTEGER);
      CREATE INDEX IF NOT EXISTS devices_by_account ON devices (account, last);
      CREATE TABLE IF NOT EXISTS fails (key TEXT PRIMARY KEY, n INTEGER, until INTEGER);
      CREATE TABLE IF NOT EXISTS dms (account TEXT, id TEXT, rev INTEGER, size INTEGER, v TEXT, PRIMARY KEY (account, id)) WITHOUT ROWID`);
    // ksalt: the salt the app derives its sync key from (sync.js syncKey; not secret), added after the first accounts
    if (!this.sql("SELECT 1 FROM pragma_table_info('accounts') WHERE name = 'ksalt'").length) ctx.storage.sql.exec('ALTER TABLE accounts ADD COLUMN ksalt TEXT');
    // discord: the linked Discord user's id (null: none; a Discord-only account has pass null), added after ksalt.
    // flows: Sign in with Discord in progress, one row each, deleted when the app picks it up or once it ran out.
    if (!this.sql("SELECT 1 FROM pragma_table_info('accounts') WHERE name = 'discord'").length) ctx.storage.sql.exec('ALTER TABLE accounts ADD COLUMN discord TEXT');
    // web: the web page started it (else the desktop app); tries: wrong desktop codes. The older flows had a 127.0.0.1 port
    // instead: dropped (its rows live 10 minutes at most).
    if (this.sql("SELECT 1 FROM pragma_table_info('flows') WHERE name = 'port'").length) ctx.storage.sql.exec('DROP TABLE flows');
    // dname: the Discord username (lowercase) as Discord gave it at the account's last Discord sign-in (a private server's
    // check, isPrivate); allowed: the names allowed people added in the app (name, the adder's dname, when)
    if (!this.sql("SELECT 1 FROM pragma_table_info('accounts') WHERE name = 'dname'").length) ctx.storage.sql.exec('ALTER TABLE accounts ADD COLUMN dname TEXT');
    ctx.storage.sql.exec(`CREATE UNIQUE INDEX IF NOT EXISTS accounts_by_discord ON accounts (discord);
      CREATE TABLE IF NOT EXISTS allowed (name TEXT PRIMARY KEY, by TEXT, at INTEGER);
      CREATE TABLE IF NOT EXISTS waiting (account TEXT, site TEXT, room TEXT, by TEXT, name TEXT, at INTEGER, PRIMARY KEY (account, site, room, by)) WITHOUT ROWID;
      CREATE TABLE IF NOT EXISTS flows (id TEXT PRIMARY KEY, state TEXT UNIQUE, verifier TEXT, link TEXT, device TEXT, web INTEGER, until INTEGER, done TEXT, proof TEXT, tries INTEGER)`);
  }
  sql(q: string, ...args): any[] {
    return this.ctx.storage.sql.exec(q, ...args).toArray();
  }

  async act(what, body: Untrusted, ip) {
    // tests only (accounts.test.js sets ACCOUNTS_TEST): an account's row as stored, after planting an older hash in it
    if (what === 'peek' && this.env.ACCOUNTS_TEST) {
      if (body.pass) this.sql('UPDATE accounts SET pass = ?, ksalt = NULL WHERE user = ?', body.pass, body.user);
      if (body.expire) this.sql('UPDATE flows SET until = 0 WHERE id = ?', body.expire); // a Discord flow that ran out
      if (body.stale) this.sql('UPDATE devices SET created = 0 WHERE account = (SELECT id FROM accounts WHERE user = ?)', body.user); // signed in long ago
      if (body.age) this.sql('UPDATE waiting SET at = at - ? WHERE account = (SELECT id FROM accounts WHERE user = ?)', body.age, body.user); // invites left long ago
      if (body.site) this.sql('UPDATE waiting SET site = ? WHERE account = (SELECT id FROM accounts WHERE user = ?)', body.site, body.user); // …or on the other site
      if (body.settings) this.sql('UPDATE accounts SET settings = ? WHERE user = ?', JSON.stringify(body.settings), body.user); // an older account's doc
      return {
        ...this.sql('SELECT pass, ksalt, settings, discord, dname FROM accounts WHERE user = ?', body.user)[0],
        flows: this.sql('SELECT COUNT(*) AS n FROM flows')[0].n,
        dms: this.sql('SELECT id, rev, size, v FROM dms WHERE account = (SELECT id FROM accounts WHERE user = ?)', body.user),
        rowsWritten: this.dmRows
      };
    }
    if (!ACTIONS.includes(what)) return { status: 404, error: 'Not found.' };
    // every call, per address, in memory (a restart forgets: a few more pass): a script can't make it hash all day. The
    // app polls discord/finish every 1.5 s, so that has its own ration (a 128-bit id can't be guessed; each try reads a row)
    // A signed identity (#541) comes with joins, so it has its own too: a household's reconnects never starve a sign-in.
    const slow =
      what === 'discord/finish'
        ? limited((this.polls ??= new Map()), ip, { n: 90, ms: 60000, error: 'Slow down: too many Discord checks.' })
        : what === 'identity'
          ? limited((this.idCalls ??= new Map()), ip, { n: 60, ms: 60000, error: 'Slow down: too many identity requests.' })
          : limited((this.calls ??= new Map()), ip, { n: Number(this.env.ACCOUNT_CALLS) || 60, ms: 60000, error: 'Slow down: too many account requests.' }); // ACCOUNT_CALLS: the web e2e's two devices share one address
    if (slow) return { status: 429, error: slow };
    if (OPEN.includes(what)) return this[what](body, ip);
    const me = await this.session(body.token);
    if (!me) return { status: 401, error: SIGNED_OUT };
    return this[what](body, ip, me);
  }

  // ---------- lockouts: 5 wrong tries from one address lock it a minute (as room passwords: ip.js), 10 on one
  // username lock it 15 minutes (so many addresses can't keep guessing one password); a right one clears both
  locked(keys) {
    const now = Date.now();
    return keys.some((k) => (this.sql('SELECT until FROM fails WHERE key = ?', k)[0]?.until ?? 0) > now);
  }
  failed(key, max, ms) {
    const n = (this.sql('SELECT n FROM fails WHERE key = ?', key)[0]?.n ?? 0) + 1;
    // until: the lockout's end, else when it was touched (never a lockout: until <= now), so old rows can be swept
    this.sql('INSERT OR REPLACE INTO fails VALUES (?, ?, ?)', key, n >= max ? 0 : n, n >= max ? Date.now() + ms : Date.now());
    sweepFails(this);
  }
  // a ration kept in fails (survives a restart): over: max used within the window; spend counts one (a row write)
  over(key, max) {
    const r = this.sql('SELECT n, until FROM fails WHERE key = ?', key)[0];
    return !!r && r.until > Date.now() && r.n >= max;
  }
  spend(key, ms) {
    const now = Date.now(),
      r = this.sql('SELECT n, until FROM fails WHERE key = ?', key)[0],
      live = r && r.until > now;
    this.sql('INSERT OR REPLACE INTO fails VALUES (?, ?, ?)', key, live ? r.n + 1 : 1, live ? r.until : now + ms);
    sweepFails(this);
  }
  busy() {
    return limited((this.hashes ??= new Map()), 'all', { n: HASHES_PER_MINUTE, ms: 60000, error: BUSY });
  }
  wrong(ip, user) {
    this.failed(`ip:${ip}`, 5, 60000);
    this.failed(`user:${user}`, 10, 15 * 60000);
    return { status: 403, error: WRONG };
  }
  // a sign-in's credentials: the account, or an error to send. An unknown username costs the same hash as a known one.
  async credentials(body: Untrusted, ip, proof) {
    const user = typeof body.user === 'string' ? body.user.trim().toLowerCase() : '';
    const secret = proof === 'code' ? str(body.code, 1, 64) : str(body.password, 1, 256);
    if (!USER.test(user) || !secret) return { error: { status: 400, error: WRONG } };
    if (this.locked([`ip:${ip}`, `user:${user}`])) return { error: { status: 429, error: LOCKED } };
    if (this.busy()) return { error: { status: 429, error: BUSY } };
    const acct = this.sql('SELECT * FROM accounts WHERE user = ?', user)[0];
    const ok =
      proof === 'code' ? same(await codeHash(secret), acct?.recovery ?? '-') && !!acct : (await passwordOk(secret, acct?.pass ?? (this.dummy ??= await hashPassword(b64u(random(16)))))) && !!acct;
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
    const token = b64u(random(32)),
      now = Date.now();
    return sha(token).then((hash) => {
      this.sql('INSERT INTO devices VALUES (?, ?, ?, ?, ?, ?, ?)', hash, b64u(random(9)), account, str(label, 1, 40)?.replace(/[\p{Cc}]/gu, ' ') ?? 'A device', now, now, now + SESSION_MS);
      this.sql(`DELETE FROM devices WHERE account = ? AND hash NOT IN (SELECT hash FROM devices WHERE account = ? ORDER BY last DESC LIMIT ${DEVICES})`, account, account);
      return token;
    });
  }
  async session(token) {
    if (typeof token !== 'string' || !/^[\w-]{40,64}$/.test(token)) return null;
    const hash = await sha(token);
    const d = this.sql(
      'SELECT d.id AS device, d.label, d.account, d.expires, d.created, a.user, a.pass IS NOT NULL AS pass, a.discord IS NOT NULL AS discord, a.dname FROM devices d JOIN accounts a ON a.id = d.account WHERE d.hash = ?',
      hash
    )[0];
    if (!d) return null;
    if (d.expires < Date.now()) {
      this.sql('DELETE FROM devices WHERE hash = ?', hash);
      return null;
    }
    return { ...d, hash };
  }

  // ---------- actions: each answers an object (status: the HTTP status, 200 when missing)
  async signup(body: Untrusted, ip) {
    if (isPrivate(this.env)) return { status: 403, error: PRIVATE_SIGNUP, code: 'privateServer' }; // only Discord sign-ins by allowed names
    const user = typeof body.user === 'string' ? body.user.trim().toLowerCase() : '';
    if (!USER.test(user)) return { status: 400, error: 'A username is 3 to 32 letters, digits, dots, dashes or underscores.' };
    if (!str(body.password, PASSWORD_MIN, 256)) return { status: 400, error: SHORT };
    if (this.over(`day:${ip}`, LIMITS.signup.n)) return { status: 429, error: LIMITS.signup.error };
    if (this.over(`new:${ip}`, SIGNUPS_PER_HOUR) || this.over(`in:${ip}`, SIGNINS_PER_HOUR)) return { status: 429, error: 'Too many new accounts from here. Try again in an hour.' };
    if (this.over('new:all', signupsAll(this.env))) return { status: 429, error: 'Sign-up is busy today. Try again tomorrow.' };
    this.spend(`new:${ip}`, 3600000);
    // shortcut: a taken username says so (sign-up can't hide it); the hourly ration above is what limits the probing
    if (this.sql('SELECT 1 FROM accounts WHERE user = ?', user).length) return { status: 409, error: 'That username is taken.' };
    if (this.sql('SELECT COUNT(*) AS n FROM accounts')[0].n >= ACCOUNTS_MAX) return { status: 503, error: 'No new accounts for now.' };
    if (this.busy()) return { status: 429, error: BUSY };
    const id = crypto.randomUUID(),
      recovery = newCode(),
      ksalt = b64u(random(16));
    this.sql(
      'INSERT INTO accounts (id, user, pass, recovery, settings, created, ksalt) VALUES (?, ?, ?, ?, ?, ?, ?)',
      id,
      user,
      await hashPassword(body.password),
      await codeHash(recovery),
      '{}',
      Date.now(),
      ksalt
    );
    this.spend('new:all', LIMITS.signup.ms);
    this.spend(`day:${ip}`, LIMITS.signup.ms);
    return { token: await this.signedIn(id, body.device, ip), user, recovery, ksalt };
  }
  async login(body: Untrusted, ip) {
    if (this.over(`in:${ip}`, SIGNINS_PER_HOUR)) return { status: 429, error: 'Too many sign-ins from here. Try again in an hour.' };
    const { acct, error } = await this.credentials(body, ip, 'password');
    return error ?? { token: await this.signedIn(acct.id, body.device, ip), user: acct.user, ksalt: acct.ksalt };
  }
  // a new session, counted in the address's sign-in ration
  signedIn(account, label, ip) {
    this.spend(`in:${ip}`, 3600000);
    return this.newSession(account, label);
  }
  // A forgotten password: the recovery code sets a new one, signs out every device, and is replaced (shown once again).
  // The encrypted secrets go (their key came from the old password: nobody can read them now) and the sync key gets a
  // new salt; each device that still has its own copies sends them back, encrypted anew, when it signs in.
  async recover(body: Untrusted, ip) {
    if (!str(body.password, PASSWORD_MIN, 256)) return { status: 400, error: SHORT };
    if (this.over(`in:${ip}`, SIGNINS_PER_HOUR)) return { status: 429, error: 'Too many sign-ins from here. Try again in an hour.' };
    const { acct, error } = await this.credentials(body, ip, 'code');
    if (error) return error;
    const recovery = newCode(),
      ksalt = b64u(random(16)),
      doc = JSON.parse(acct.settings);
    for (const k of Object.keys(doc)) if (secret(k) && sealed(doc[k].v)) delete doc[k]; // gone, not a removal: devices keep theirs
    this.sql('UPDATE accounts SET pass = ?, recovery = ?, ksalt = ?, settings = ? WHERE id = ?', await hashPassword(body.password), await codeHash(recovery), ksalt, JSON.stringify(doc), acct.id);
    this.sql('DELETE FROM dms WHERE account = ?', acct.id); // nobody can open them now, as the secrets: devices keep theirs
    this.sql('DELETE FROM devices WHERE account = ?', acct.id);
    return { token: await this.signedIn(acct.id, body.device, ip), user: acct.user, recovery, ksalt };
  }
  // On each launch: the session lives 30 more days (the token stays the same: two tabs share it); written at most once a
  // day per device (each launch writing a row would spend the free plan's daily writes)
  refresh(body: Untrusted, ip, me) {
    const now = Date.now();
    this.sql('UPDATE devices SET last = ?, expires = ? WHERE hash = ? AND last < ?', now, now + SESSION_MS, me.hash, now - 864e5);
    return { user: me.user, device: me.device, discord: !!me.discord }; // discord: the join card's mark
  }
  // ---------- invites waiting for someone who was away (#548)
  // RPC, from a room of ours only (never a route: act answers what ACTIONS lists), which checked that by may invite there and
  // gave this account access first. One per sender and room, the oldest give way. An unknown account is nobody's business:
  // no error. One write, and one for each that gives way.
  leaveInvite(account: string, { site, room, by, name }: { site: string; room: string; by: string; name: string }) {
    if (!this.sql('SELECT 1 FROM accounts WHERE id = ?', account).length) return;
    const now = Date.now();
    this.sql('INSERT OR REPLACE INTO waiting VALUES (?, ?, ?, ?, ?, ?)', account, site, room, by, name, now);
    this.sql('DELETE FROM waiting WHERE account = ? AND at <= ?', account, now - WAITING_MS);
    const over = this.sql('SELECT site, room, by FROM waiting WHERE account = ? ORDER BY at DESC LIMIT -1 OFFSET ?', account, WAITING);
    for (const w of over) this.sql('DELETE FROM waiting WHERE account = ? AND site = ? AND room = ? AND by = ?', account, w.site, w.room, w.by);
  }
  // The ones waiting for me on this site, oldest first; answered: { room, by? }[] that go first, everyone's to that room or
  // one sender's (accepted, declined or blocked: nobody is told which). Only reading writes nothing.
  invites(body: Untrusted, ip, me) {
    const answered = Array.isArray(body.answered) ? body.answered.slice(0, WAITING) : [];
    for (const a of answered)
      if (isObj(a) && typeof a.room === 'string')
        this.sql('DELETE FROM waiting WHERE account = ?1 AND site = ?2 AND room = ?3 AND (?4 IS NULL OR by = ?4)', me.account, body.site, a.room, typeof a.by === 'string' ? a.by : null);
    return { invites: this.sql('SELECT room, by, name FROM waiting WHERE account = ? AND site = ? AND at > ? ORDER BY at', me.account, body.site, Date.now() - WAITING_MS) };
  }
  // This device (nothing given), another of yours (device: its id), or all of them (all: true)
  logout(body: Untrusted, ip, me) {
    if (body.all === true) this.sql('DELETE FROM devices WHERE account = ?', me.account);
    else if (body.device !== undefined) this.sql('DELETE FROM devices WHERE account = ? AND id = ?', me.account, String(body.device).slice(0, 20));
    else this.sql('DELETE FROM devices WHERE hash = ?', me.hash);
    return { ok: true };
  }
  // ---------- signed identities (#541, server/identity.ts): the key pair is made once (one write, ever); a token reads
  // the session and writes nothing. aud: the room's origin, so a token a friend's host gets is no use anywhere else.
  idKey() {
    return (this.signer ??= (async () => {
      let k: any = await this.ctx.storage.get('idkey');
      if (!k) await this.ctx.storage.put('idkey', (k = await newIdentityKey()));
      return k;
    })().catch((e) => {
      this.signer = undefined; // a failure tries again next time
      throw e;
    }));
  }
  async identityKey() {
    const { kid, key } = await this.idKey();
    return { kid, key };
  }
  async identity(body: Untrusted, ip, me) {
    const aud = audOf(str(body.aud, 1, 200));
    if (!aud) return { status: 400, error: 'Bad request.' };
    const now = Date.now();
    // relink: Discord linked but no name kept yet (an account from before #613): a Discord sign-in confirms it (the app asks)
    const relink = isPrivate(this.env) && !!me.discord && !me.dname;
    return {
      identity: await signIdentity(await this.idKey(), me.account, aud, now, { dev: me.device, dl: me.label, ...(this.allowedName(me.dname) && { ok: true }) }),
      exp: now + IDENTITY_MS,
      ...(relink && { relink })
    };
  }
  // ---------- a private server's list (isPrivate): an account is allowed when its Discord username is built in or added
  allowedName(dname) {
    return !!dname && (builtIn(this.env).includes(dname) || this.sql('SELECT 1 FROM allowed WHERE name = ?', dname).length > 0);
  }
  accessList() {
    return { builtIn: builtIn(this.env), added: this.sql('SELECT name, by, at FROM allowed ORDER BY name') };
  }
  // Server access: any allowed person adds or removes an in-app name ({ add } or { remove }; none: just the list). A
  // removed name's tokens end within the hour (IDENTITY_MS); new ones stop at once. Built-in names stay (the secret's).
  access(body: Untrusted, ip, me) {
    if (!this.allowedName(me.dname)) return { status: 403, error: 'Only allowed people manage server access.' };
    const given = body.add ?? body.remove,
      name = typeof given === 'string' ? given.trim().toLowerCase() : '';
    if (body.add !== undefined) {
      if (!DNAME.test(name)) return { status: 400, error: 'A Discord username is 2 to 32 letters, digits, dots or underscores.' };
      if (!this.allowedName(name) && this.sql('SELECT COUNT(*) AS n FROM allowed')[0].n >= ADDED_MAX) return { status: 400, error: 'The list is full.' };
      if (!builtIn(this.env).includes(name)) this.sql('INSERT OR IGNORE INTO allowed VALUES (?, ?, ?)', name, me.dname, Date.now());
    } else if (body.remove !== undefined) {
      if (builtIn(this.env).includes(name)) return { status: 400, error: "Built-in names can't be removed in the app." };
      this.sql('DELETE FROM allowed WHERE name = ?', name);
    }
    return this.accessList();
  }
  devices(body: Untrusted, ip, me) {
    // pass, discord: how this account signs in (the dialog's Set a password, Link or Unlink Discord)
    return {
      devices: this.sql('SELECT id, label, created, last FROM devices WHERE account = ? ORDER BY last DESC', me.account).map((d) => ({ ...d, current: d.id === me.device })),
      pass: !!me.pass,
      discord: !!me.discord,
      ...(this.allowedName(me.dname) && { access: this.accessList() }) // the Server access section, for allowed people only
    };
  }
  // A new password; set: the account's secrets the app encrypted again under the new password's key (the server can't).
  // They replace the stored ones in the same write as the password, whatever their t (never refused as older, rationed
  // or too big: one left sealed under the old key would be lost); any other encrypted secret goes, as in a reset.
  // A Discord-only account (no password yet) sets its first one with its session alone.
  async password(body: Untrusted, ip, me) {
    if (!str(body.next, PASSWORD_MIN, 256)) return { status: 400, error: SHORT };
    if (!me.pass && Date.now() - me.created > FRESH_MS) return { status: 403, error: 'Sign out and sign in with Discord again first, then set your password.' };
    if (!me.pass && this.busy()) return { status: 429, error: BUSY };
    const { acct, error } = me.pass ? await this.credentials({ user: me.user, password: body.password }, ip, 'password') : { acct: this.sql('SELECT ksalt FROM accounts WHERE id = ?', me.account)[0] };
    if (error) return error;
    // a first password comes with a recovery code (a Discord-only account had none), shown once as at sign-up (#765)
    const recovery = me.pass ? null : newCode(),
      codeOf = recovery && (await codeHash(recovery));
    const pass = await hashPassword(body.next),
      now = Date.now(),
      set = (isObj(body.set) ? body.set : {}) as Record<string, Untrusted>; // each entry's v is checked below
    const doc = JSON.parse(this.sql('SELECT settings FROM accounts WHERE id = ?', me.account)[0].settings); // read after the awaits
    for (const [k, e] of Object.entries<any>(doc)) {
      if (!secret(k) || e.v === null) continue;
      const v = typeof set[k]?.v === 'string' && sealed(set[k].v) ? checkOf(k)(set[k].v) : undefined;
      if (v) doc[k] = { v, t: Math.max(e.t, now) };
      else if (sealed(e.v)) delete doc[k];
    }
    const set1 = this.sql(
      `UPDATE accounts SET pass = ?, settings = ?, recovery = COALESCE(?, recovery) WHERE id = ?${me.pass ? '' : ' AND pass IS NULL'} RETURNING id`,
      pass,
      JSON.stringify(doc),
      codeOf,
      me.account
    );
    if (!set1.length) return { status: 409, error: 'A password was just set. Sign in with it.' }; // another first password won
    this.sql('DELETE FROM dms WHERE account = ?', me.account); // sealed under the old key: the devices send theirs again
    this.sql('DELETE FROM devices WHERE account = ? AND hash != ?', me.account, me.hash); // the others sign in with the new one
    return { ok: true, ksalt: acct.ksalt, ...(recovery && { recovery }) };
  }
  // A device signed in with Discord types the account's password to open the synced secrets: checked like a sign-in
  async unlock(body: Untrusted, ip, me) {
    const { error } = await this.credentials({ user: me.user, password: body.password }, ip, 'password');
    return error ?? { ok: true };
  }

  // ---------- Sign in with Discord (see discordCallback). Start: { url, flow }; link: true (with the session) links
  // Discord to this account instead of signing in. web: the web page; else the desktop app (it types the browser's code).
  async ['discord/start'](body: Untrusted, ip) {
    if (!discordOn(this.env)) return { status: 503, error: NO_DISCORD };
    const me = body.link === true ? await this.session(body.token) : null;
    if (body.link === true && !me) return { status: 401, error: SIGNED_OUT };
    // a first link needs a recent sign-in too (#765): a copied token alone can't add the copier's Discord as a way in
    if (me && !me.discord && Date.now() - me.created > FRESH_MS) return { status: 403, error: 'Sign out and sign in again first, then link Discord.' };
    const slow = limited((this.starts ??= new Map()), ip, { n: 10, ms: 600000, error: 'Too many Discord sign-ins from here. Wait a few minutes.' }); // each is a row
    if (slow) return { status: 429, error: slow };
    // an app before #529 sends its 127.0.0.1 port and waits for a redirect there that no longer comes
    if (body.web !== true && body.port !== undefined) return { status: 400, error: 'Update Ping Floyd to sign in with Discord.' };
    const now = Date.now(),
      flow = b64u(random(16)),
      state = b64u(random(32)),
      verifier = b64u(random(32));
    this.sql('DELETE FROM flows WHERE until < ?', now); // the ones that ran out (a small table: every start sweeps it)
    this.sql(
      'INSERT INTO flows VALUES (?, ?, ?, ?, ?, ?, ?, NULL, NULL, 0)',
      flow,
      state,
      verifier,
      me?.account ?? null,
      str(body.device, 1, 40)?.replace(/[\p{Cc}]/gu, ' ') ?? 'A device',
      body.web === true ? 1 : 0,
      now + FLOW_MS
    );
    const url = new URL(this.env.DISCORD_AUTH ?? 'https://discord.com/oauth2/authorize');
    for (const [k, v] of Object.entries({
      client_id: this.env.DISCORD_CLIENT_ID,
      response_type: 'code',
      redirect_uri: DISCORD_REDIRECT(this.env),
      scope: 'identify',
      state,
      code_challenge: await sha(verifier),
      code_challenge_method: 'S256',
      prompt: me ? 'consent' : 'none'
    }))
      url.searchParams.set(k, v); // sha: b64u SHA-256, PKCE's S256
    return { url: url.href, flow };
  }
  // The callback's part (an RPC from discordCallback): { status, text } for an error page, else the proof (and Discord's name) to send the browser on with
  async discordDone(state, code, error, ip, redirect) {
    if (limited((this.calls ??= new Map()), ip, { n: 60, ms: 60000, error: 'slow' })) return { status: 429, text: 'Slow down. Try again in a minute.' };
    const f = /^[\w-]{43}$/.test(state) ? this.sql('SELECT * FROM flows WHERE state = ?', state)[0] : null; // exact: the unique index
    if (!f || f.done || f.until < Date.now() || (this.busyFlows ??= new Set()).has(f.id))
      return { status: 400, text: 'This sign-in link was used, ran out or is unknown. Start again from Ping Floyd.' };
    this.busyFlows.add(f.id); // one callback per flow, also while this one waits for Discord
    try {
      const r = await this.discordWho(f, code, error, redirect),
        proof = r.error ? null : f.web ? b64u(random(32)) : sixDigits();
      this.sql('UPDATE flows SET done = ?, proof = ?, until = ? WHERE id = ?', JSON.stringify(r), proof && (await sha(proof)), Date.now() + TICKET_MS, f.id);
      return { status: r.error ? 400 : 200, text: r.error, proof, name: r.name, web: !!f.web };
    } finally {
      this.busyFlows.delete(f.id);
    }
  }
  // Discord's answer → { id, name } (its user id; the name is shown once at a link, never kept) or { error }.
  // Discord's tokens are used for the one read and dropped: never stored.
  async discordWho(f, code, error, redirect) {
    if (error || typeof code !== 'string' || !code || code.length > 200) return { error: error === 'access_denied' ? 'Discord was not linked: access was declined.' : AGAIN };
    const api = this.env.DISCORD_API ?? 'https://discord.com/api';
    const res = await fetch(`${api}/oauth2/token`, {
      method: 'POST',
      signal: AbortSignal.timeout(15000),
      body: new URLSearchParams({
        client_id: this.env.DISCORD_CLIENT_ID,
        client_secret: this.env.DISCORD_CLIENT_SECRET,
        grant_type: 'authorization_code',
        code,
        redirect_uri: redirect,
        code_verifier: f.verifier
      })
    }).catch(() => null);
    const tok = (await res?.json().catch(() => null)) ?? {};
    if (!res?.ok || typeof tok.access_token !== 'string') return { error: AGAIN };
    const who = await fetch(`${api}/users/@me`, { signal: AbortSignal.timeout(15000), headers: { Authorization: `Bearer ${tok.access_token}` } })
      .then((r) => (r.ok ? r.json() : null))
      .catch(() => null);
    const id = typeof who?.id === 'string' && /^\d{1,25}$/.test(who.id) ? who.id : null; // a snowflake
    if (!id) return { error: AGAIN };
    // unique: a username under Discord's unique-name system (discriminator "0"); an older "name#1234" one can be shared
    return { id, name: String(who.username ?? '').slice(0, 32), unique: who.discriminator === '0' };
  }
  // The app picks the result up, once, with the proof the callback gave only to the browser that approved it: web, proof
  // (from the callback's cookie): { waiting } until then (also with no or a wrong proof: the app's may still be on its way); desktop,
  // code (typed from the callback's page): { waiting, wrong } for a wrong one (or before the browser has one), the 3rd
  // wrong one ends the flow. Then the account is found, made or linked, and a session
  // as a password sign-in gives ({ token, user, ksalt, pass: false when Discord-only, made: a new account }), or
  // { linked, name }, or the error. The row goes either way.
  async ['discord/finish'](body: Untrusted, ip) {
    if (typeof body.flow !== 'string' || !FLOW.test(body.flow)) return { status: 400, error: 'Bad request.' };
    // hashed before the row is read: no await from here to its delete (or its tries' update)
    const typed = typeof body.code === 'string' ? body.code.replace(/\s/g, '') : null;
    const proof = typeof body.proof === 'string' && /^[\w-]{43}$/.test(body.proof) ? await sha(body.proof) : /^\d{6}$/.test(typed ?? '') ? await sha(typed) : null;
    const f = this.sql('SELECT link, device, web, until, done, proof, tries FROM flows WHERE id = ?', body.flow)[0];
    if (!f || f.until < Date.now()) {
      if (f) this.sql('DELETE FROM flows WHERE id = ?', body.flow);
      return { status: 410, error: 'This Discord sign-in ran out. Try again.' };
    }
    const r = f.done ? JSON.parse(f.done) : null;
    const gone = (status, error) => {
      this.sql('DELETE FROM flows WHERE id = ?', body.flow);
      return { status, error };
    }; // single use
    if (r?.error) return gone(400, r.error);
    const right = !!r && !!proof && same(proof, f.proof); // a web proof never matches a desktop code's hash, nor the reverse
    if (!f.web && typed !== null && !right) {
      if (!r) return { waiting: true, wrong: true }; // no code shown yet: not a try
      if (f.tries >= 2) return gone(400, 'That code was wrong 3 times. Start again.');
      this.sql('UPDATE flows SET tries = tries + 1 WHERE id = ?', body.flow);
      return { waiting: true, wrong: true };
    }
    if (!right || !!f.web !== (typed === null)) return { waiting: true };
    const dname = (r.unique && String(r.name ?? '').toLowerCase()) || null; // from Discord itself (discordWho), unique names only: kept at each sign-in, so a rename counts from the next
    const owner = this.sql('SELECT id, dname FROM accounts WHERE discord = ?', r.id)[0];
    if (f.link) {
      if (owner && owner.id !== f.link) return gone(400, 'That Discord account is already linked to another Ping Floyd account.');
      const mine = this.sql('SELECT discord FROM accounts WHERE id = ?', f.link)[0];
      if (!mine) return gone(401, SIGNED_OUT);
      // never replaces the Discord linked now (#765: a copied token would swap in the copier's, then sign in with it); the same one relinks
      if (mine.discord && mine.discord !== r.id) return gone(400, 'Another Discord account is linked to this one. Unlink it first.');
      this.sql('UPDATE accounts SET discord = ?, dname = ? WHERE id = ?', r.id, dname, f.link);
      this.sql('DELETE FROM flows WHERE id = ?', body.flow);
      return { linked: true, name: r.name };
    }
    if (this.over(`in:${ip}`, SIGNINS_PER_HOUR)) return { status: 429, error: 'Too many sign-ins from here. Try again in an hour.' }; // kept: it can be picked up later
    let account = owner?.id;
    if (!account) {
      // a new account, under the sign-up rations: Discord's username, a suffix if taken; on a private server allowed names only
      // not on the list: the app's card names who to ask for (Discord's name: only to the browser that proved it)
      if (isPrivate(this.env) && !this.allowedName(dname)) return { ...gone(403, PRIVATE_SIGNUP), code: 'privateServer', name: r.name };
      if (this.over(`day:${ip}`, LIMITS.signup.n) || this.over(`new:${ip}`, SIGNUPS_PER_HOUR) || this.over('new:all', signupsAll(this.env)))
        return gone(400, 'Too many new accounts right now. Try again later.');
      if (this.sql('SELECT COUNT(*) AS n FROM accounts')[0].n >= ACCOUNTS_MAX) return gone(400, 'No new accounts for now.');
      const base = discordName(r.name);
      const user = [base, ...Array.from({ length: 5 }, () => `${base}-${suffix()}`)].find((u) => !this.sql('SELECT 1 FROM accounts WHERE user = ?', u).length);
      if (!user) return gone(400, AGAIN);
      account = crypto.randomUUID();
      this.sql(
        'INSERT INTO accounts (id, user, pass, recovery, settings, created, ksalt, discord, dname) VALUES (?, ?, NULL, NULL, ?, ?, ?, ?, ?)',
        account,
        user,
        '{}',
        Date.now(),
        b64u(random(16)),
        r.id,
        dname
      );
      this.spend(`new:${ip}`, 3600000);
      this.spend('new:all', LIMITS.signup.ms);
      this.spend(`day:${ip}`, LIMITS.signup.ms);
    } else if (owner.dname !== dname) this.sql('UPDATE accounts SET dname = ? WHERE id = ?', dname, account);
    this.sql('DELETE FROM flows WHERE id = ?', body.flow);
    const acct = this.sql('SELECT id, user, ksalt, pass FROM accounts WHERE id = ?', account)[0];
    return { token: await this.signedIn(acct.id, f.device, ip), user: acct.user, ksalt: acct.ksalt, pass: !!acct.pass, made: !owner };
  }
  // Unlink: only with a password, so nobody locks themselves out
  ['discord/unlink'](body: Untrusted, ip, me) {
    if (!me.pass) return { status: 400, error: 'Set a password first, so you can still sign in without Discord.' };
    if (Date.now() - me.created > FRESH_MS) return { status: 403, error: 'Sign out and sign in again first, then unlink Discord.' };
    this.sql('UPDATE accounts SET discord = NULL, dname = NULL WHERE id = ?', me.account); // no longer allowed by a Discord name
    return { ok: true };
  }
  // A new recovery code (the old one stops working): only with the password, since the code itself is never kept
  async recovery(body: Untrusted, ip, me) {
    const { error } = await this.credentials({ user: me.user, password: body.password }, ip, 'password');
    if (error) return error;
    const recovery = newCode();
    this.sql('UPDATE accounts SET recovery = ? WHERE id = ?', await codeHash(recovery), me.account);
    return { recovery };
  }
  // Settings: { set: { key: { v: string | null (removed), t: when it changed, ms } } } merges, newest per key wins;
  // the answer is the whole doc and ksalt. Keys or values outside the allowlist are left out (skipped), never stored.
  // An app that doesn't say enc: 'v1' (older than encryption) never gets an encrypted value: it would save it as its rooms.
  settings(body: Untrusted, ip, me) {
    const row = this.sql('SELECT settings, ksalt FROM accounts WHERE id = ?', me.account)[0],
      doc = JSON.parse(row.settings);
    const answer = (extra?) => ({
      settings: body.enc === 'v1' ? doc : Object.fromEntries(Object.entries<any>(doc).filter(([k, e]) => !secret(k) || !sealed(e.v))),
      ksalt: row.ksalt,
      racks: true,
      dms: true,
      ...extra
    }); // racks, dms: this server keeps them, so Next offers it
    if (body.set === undefined) return answer();
    if (!isObj(body.set) || Object.keys(body.set).length > 300) return { status: 400, error: 'Bad settings.' };
    const slow = limited((this.writes ??= new Map()), me.device, { n: 30, ms: 60000, error: 'Slow down: too many settings changes.' });
    if (slow) return { status: 429, error: slow };
    const daily = (map, key, n) => limited(map, key, { n, ms: 864e5, error: SYNC_BUSY });
    const busy =
      daily((this.daily ??= new Map()), me.account, Number(this.env.SYNC_WRITES_ACCOUNT) || SYNC_WRITES_ACCOUNT) ??
      daily((this.dailyAll ??= new Map()), 'all', Number(this.env.SYNC_WRITES_ALL) || SYNC_WRITES_ALL);
    if (busy) return { status: 429, error: busy }; // the app keeps them waiting and tries again later, as after a failed send
    const now = Date.now(),
      skipped = [];
    // the doc's size kept as it grows: a key that would pass 64 KB, or a prefix's 50th, is skipped alone
    const size = (k, e) => (e && k !== RACKS ? JSON.stringify(k).length + JSON.stringify(e).length + 2 : 0);
    const racks = doc[RACKS];
    delete doc[RACKS]; // pruneSettings doesn't know the key: it would drop racks 60 days old
    let changed = pruneSettings(doc, now), // #599: older removals and keys no longer synced go first, so they never hold the cap
      total = JSON.stringify(doc).length;
    if (racks) doc[RACKS] = racks;
    const count = (p) => Object.keys(doc).filter((k) => k.startsWith(p) && doc[k].v !== null).length; // removals don't count (#575): the doc's 64 KB caps them
    for (const [k, e] of Object.entries<any>(body.set)) {
      const v = !kept(k) || !isObj(e) || typeof e.t !== 'number' || !Number.isFinite(e.t) ? undefined : e.v === null ? null : typeof e.v === 'string' ? checkOf(k)(e.v) : undefined;
      const t = Math.min(Math.max(0, Math.round(e?.t)), now); // a clock ahead can't win forever
      const prefix = SYNC_PREFIXES.find((p) => k.startsWith(p));
      const grown = total + size(k, { v, t }) - size(k, doc[k]);
      // plaintext (an older app, a device without the key) never replaces ciphertext: no wiping, no downgrade
      if (typeof v === 'string' && secret(k) && sealed(doc[k]?.v) && !sealed(v)) {
        skipped.push(k.slice(0, 60));
        continue;
      }
      if (v !== undefined && (doc[k]?.t ?? -1) >= t) continue; // an older change than the one kept
      if (v === undefined || grown > SYNC_MAX || (prefix && v !== null && doc[k]?.v == null && count(prefix) >= SYNC_PREFIX_MAX)) {
        skipped.push(k.slice(0, 60));
        continue;
      }
      doc[k] = { v, t };
      total = grown;
      changed = true;
    }
    if (changed) this.sql('UPDATE accounts SET settings = ? WHERE id = ?', JSON.stringify(doc), me.account);
    return answer(skipped.length && { skipped });
  }

  // Direct message history. known: { id: rev } this device has; answers the rows that differ. set: { id: { v, base } }
  // (base: the rev it was made from, 0 for a new one): one written since comes back in rows instead (null: gone), for the
  // device to unite with its own and send again; revs: the ones written; full: the ones there's no room for. more: rows were
  // left out of this part: the same question again, with these in known, brings the next.
  dms(body: Untrusted, ip, me) {
    const today = Math.floor(Date.now() / 864e5);
    let reads = (this.dmReads ??= new Map()).get(me.account);
    if (reads?.day !== today) this.dmReads.set(me.account, (reads = { day: today, n: 0 }));
    if (reads.n >= (Number(this.env.DM_READS) || DM_READS)) return { status: 429, error: SYNC_BUSY };
    const at = () => {
      const rows = this.sql('SELECT id, rev, size FROM dms WHERE account = ?', me.account);
      reads.n += rows.length + 1;
      return Object.fromEntries(rows.map((r) => [r.id, r]));
    };
    let part = 0;
    // past the part's size, but always one
    const fits = (size) => !part || part + size <= DM_PART;
    const row = (id) => {
      const r = this.sql('SELECT v, rev FROM dms WHERE account = ? AND id = ?', me.account, id)[0] ?? null;
      reads.n++;
      part += r?.v.length ?? 0;
      return r;
    };
    if (body.set === undefined) {
      const known = isObj(body.known) ? body.known : {};
      const out = { rows: {}, more: false };
      for (const r of Object.values<any>(at()).filter((r) => known[r.id] !== r.rev)) {
        if (fits(r.size)) out.rows[r.id] = row(r.id);
        else out.more = true;
      }
      return out;
    }
    const set = isObj(body.set) ? Object.entries<any>(body.set) : [];
    if (!set.length || set.length > DM_ROWS || set.some(([id, e]) => !DM_ID.test(id) || !isObj(e) || !Number.isSafeInteger(e.base) || typeof e.v !== 'string' || !sealed(e.v)))
      return { status: 400, error: 'Bad messages.' };
    const slow = limited((this.dmWrites ??= new Map()), me.device, { n: 30, ms: 60000, error: 'Slow down: too many message changes.' });
    if (slow) return { status: 429, error: slow };
    const now = at(),
      out = { rows: {}, revs: {}, full: [] as string[] };
    let total = Object.values<any>(now).reduce((n, r) => n + r.size, 0);
    const grows = ([id, e]) => e.v.length - (now[id]?.size ?? 0);
    set.sort((a, b) => grows(a) - grows(b)); // what makes room goes before what needs it
    this.dmRows = 0;
    for (const [id, e] of set) {
      const v = sealed(e.v)!,
        was = now[id];
      if ((was?.rev ?? 0) !== e.base) {
        if (fits(was?.size ?? 0)) out.rows[id] = row(id); // else it's asked again
        continue;
      }
      const grown = v.length - (was?.size ?? 0);
      if (grown > 0 && (total + grown > DM_BYTES || (!was && Object.keys(now).length >= DM_ROWS))) {
        out.full.push(id);
        continue;
      }
      const daily = (map, key, n) => limited(map, key, { n, ms: 864e5, error: SYNC_BUSY });
      const busy =
        (grown > 0 && this.ctx.storage.sql.databaseSize > DM_DATABASE ? 'The account server is full.' : null) ??
        daily((this.dmDaily ??= new Map()), me.account, DM_WRITES_ACCOUNT) ??
        daily((this.dmDailyAll ??= new Map()), 'all', DM_WRITES_ALL);
      // the ones written before it are said, so the device knows; the rest wait for its next try
      if (busy) return Object.keys(out.revs).length ? out : { status: 429, error: busy };
      const cursor = this.ctx.storage.sql.exec('INSERT OR REPLACE INTO dms VALUES (?, ?, ?, ?, ?)', me.account, id, e.base + 1, v.length, v);
      cursor.toArray();
      this.dmRows += cursor.rowsWritten;
      total += grown;
      now[id] = { id, rev: e.base + 1, size: v.length };
      out.revs[id] = e.base + 1;
    }
    return out;
  }
}
