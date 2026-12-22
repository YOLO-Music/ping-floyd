// Google Drive linking (drive.js) against a fake Google: the module in Node with a stand-in room, then its hooks in the
// real room server (wrangler's workerd). Never talks to the real Google.
const test = require('node:test');
const assert = require('node:assert');
const http = require('node:http');
const { createHash } = require('node:crypto');
const { unstable_dev } = require('wrangler');
const WS = require('ws'); // the built-in WebSocket can't set headers

const SCOPE = 'https://www.googleapis.com/auth/drive.file';
const REDIRECT = 'http://127.0.0.1/oauth/google';
let d, g, env;

// A fake Google: the token endpoint (code + PKCE, refresh) and the bits of the Drive API drive.js uses.
function fakeGoogle() {
  const g = { tokens: new Set(), refresh: 'rt-secret-1', revoked: false, challenge: null, scope: SCOPE, free: Infinity, files: new Map(), n: 0, metaReads: [] };
  g.mint = () => {
    const t = `at-${++g.n}`;
    g.tokens.add(t);
    return t;
  };
  g.server = http.createServer(async (req, res) => {
    const u = new URL(req.url, 'http://x');
    const parts = [];
    for await (const c of req) parts.push(c);
    const raw = Buffer.concat(parts),
      body = raw.toString();
    const json = (status, obj) => {
      res.writeHead(status, { 'Content-Type': 'application/json' });
      res.end(JSON.stringify(obj));
    };
    if (req.method === 'PUT' && u.searchParams.get('upload_id') === 'LOCAL') {
      // a session URL (no token): the whole file at once
      if (g.holdPuts) await new Promise((r) => g.holdPuts.push(r)); // a test lets each one finish (overlapping uploads)
      const id = `kept-file-${++g.n}`;
      g.files.set(id, { data: new Uint8Array(raw), parents: g.started.meta.parents, appProperties: g.started.meta.appProperties, length: req.headers['content-length'] });
      return json(200, { id, name: g.started.meta.name });
    }
    if (u.pathname === '/token') {
      const f = new URLSearchParams(body);
      if (f.get('client_id') !== 'cid' || f.get('client_secret') !== 'csecret') return json(401, { error: 'invalid_client' });
      if (f.get('grant_type') === 'authorization_code') {
        const pkce =
          createHash('sha256')
            .update(f.get('code_verifier') ?? '')
            .digest('base64url') === g.challenge;
        if (f.get('code') !== 'good' || !pkce || f.get('redirect_uri') !== g.redirect) return json(400, { error: 'invalid_grant' });
        return json(200, { access_token: g.mint(), expires_in: 3599, refresh_token: g.refresh, scope: g.scope, token_type: 'Bearer' });
      }
      g.refreshes = (g.refreshes ?? 0) + 1;
      if (g.holdRefresh) await g.holdRefresh(); // a test unlinks meanwhile
      if (f.get('refresh_token') !== g.refresh || g.revoked) return json(400, { error: 'invalid_grant', error_description: 'Token has been expired or revoked.' });
      return json(200, { access_token: g.mint(), expires_in: 3599, scope: SCOPE });
    }
    if (!g.tokens.has(String(req.headers.authorization).replace('Bearer ', ''))) return json(401, { error: { code: 401, status: 'UNAUTHENTICATED' } });
    if (u.pathname === '/drive/v3/about') return json(200, { user: { emailAddress: 'admin@example.com' } });
    if (req.method === 'POST' && u.pathname === '/drive/v3/files') {
      const id = `folder-${++g.n}-abcdef`;
      g.files.set(id, { folder: JSON.parse(body), parents: ['root'], mimeType: 'application/vnd.google-apps.folder' });
      return json(200, { id });
    }
    if (req.method === 'POST' && u.pathname === '/upload/drive/v3/files' && u.searchParams.get('uploadType') === 'resumable') {
      const size = Number(req.headers['x-upload-content-length']);
      if (size > g.free) return json(403, { error: { code: 403, errors: [{ reason: 'storageQuotaExceeded' }] } });
      g.started = { meta: JSON.parse(body), size, type: req.headers['x-upload-content-type'] };
      res.writeHead(200, { Location: g.session ?? 'https://www.googleapis.com/upload/drive/v3/files?uploadType=resumable&upload_id=SESSION' });
      return res.end();
    }
    const id = u.pathname.match(/^\/drive\/v3\/files\/([\w-]+)$/)?.[1];
    const f = g.files.get(id);
    if (!f) return json(404, { error: { code: 404, errors: [{ reason: 'notFound' }] } });
    if (req.method === 'DELETE') return json(500, { error: 'drive.js trashes, never deletes' });
    if (req.method === 'PATCH' && g.refuseTrash?.delete(id)) return json(500, { error: { code: 500 } }); // once
    if (req.method === 'PATCH') {
      Object.assign(f, JSON.parse(body));
      return json(200, { id, trashed: f.trashed });
    }
    if (u.searchParams.get('alt') === 'media') {
      // in two parts, the second only after g.release(): a reader that gets the first part proves nothing was buffered
      const head = req.headers.range?.match(/^bytes=0-(\d+)$/); // a header read (worker.js jamUploaded): at once
      if (head && !g.noRange) {
        res.writeHead(206, { 'Content-Type': 'audio/flac' });
        return res.end(f.data.subarray(0, Number(head[1]) + 1));
      }
      g.range = req.headers.range;
      res.writeHead(200, { 'Content-Type': 'audio/flac', 'Content-Length': String(f.data.length), 'Accept-Ranges': 'bytes' });
      res.write(f.data.subarray(0, 4));
      await new Promise((r) => {
        g.release = r;
      });
      return res.end(f.data.subarray(4));
    }
    g.metaReads.push(id);
    return json(200, {
      id,
      size: String(f.data?.length ?? 0),
      ...(f.data && { md5Checksum: createHash('md5').update(f.data).digest('hex') }),
      parents: f.parents ?? [],
      trashed: !!f.trashed,
      mimeType: f.mimeType ?? 'audio/flac',
      appProperties: f.appProperties
    });
  });
  return g;
}

// The parts of a Room (worker.js) that drive.js uses.
function fakeRoom(admins = ['alice-hash']) {
  const kv = new Map();
  const sent = [];
  return {
    env,
    kv,
    sent,
    ctx: {
      id: { toString: () => 'room-id-1' },
      storage: {
        get: async (k) => structuredClone(kv.get(k)),
        put: async (k, v) => {
          kv.set(k, structuredClone(v));
        },
        delete: async (k) => kv.delete(k)
      }
    },
    sql: (q, ...args) => (/admins/.test(q) && args.some((a) => admins.includes(a)) ? [{}] : []), // a key hash, or an account (admin_accounts, #749)
    members: () => [{ ws: 'everyone' }],
    send: (to, m) => sent.push({ to, ...m })
  };
}
const alice = { id: 1, name: 'alice', room: 'band', admin: true, keyHash: 'alice-hash' };
const bob = { id: 2, name: 'bob', room: 'band', admin: false, keyHash: null };
const last = (room) => room.sent.at(-1);
async function link(room, who = alice) {
  await d.driveMessage(room, 'me', who, { t: 'drive', do: 'link' });
  const url = new URL(last(room).url);
  g.challenge = url.searchParams.get('code_challenge');
  return { url, nonce: url.searchParams.get('state').split('.')[1] };
}

test.before(async () => {
  d = await import('./drive.ts');
  g = fakeGoogle();
  await new Promise((r) => g.server.listen(0, '127.0.0.1', r));
  const base = `http://127.0.0.1:${g.server.address().port}`;
  g.redirect = REDIRECT;
  env = { GOOGLE_CLIENT_ID: 'cid', GOOGLE_CLIENT_SECRET: 'csecret', DRIVE_KEY: 'a test key, not a real one', GOOGLE_API: base, GOOGLE_TOKEN: `${base}/token`, DRIVE_REDIRECT: REDIRECT };
});
test.after(() => g.server.close());

test('seal/unseal: a round trip; another room, key or a changed byte fails', async () => {
  const sealed = await d.seal(env, 'room-a', 'refresh-token');
  assert.ok(!JSON.stringify(sealed).includes('refresh-token'));
  assert.equal(await d.unseal(env, 'room-a', sealed), 'refresh-token');
  assert.notEqual((await d.seal(env, 'room-a', 'refresh-token')).iv, sealed.iv); // a new IV every time
  await assert.rejects(d.unseal(env, 'room-b', sealed));
  await assert.rejects(d.unseal({ ...env, DRIVE_KEY: 'another' }, 'room-a', sealed));
  const bytes = Buffer.from(sealed.enc, 'base64');
  bytes[0] ^= 1;
  await assert.rejects(d.unseal(env, 'room-a', { ...sealed, enc: bytes.toString('base64') }));
});

test('link: admins only; state is one-time and bound to the room, the admin key and PKCE; the token is stored sealed', async () => {
  const room = fakeRoom();
  for (const what of ['link', 'unlink']) {
    await d.driveMessage(room, 'me', bob, { t: 'drive', do: what });
    assert.deepEqual(last(room), { to: 'me', t: 'notice', text: 'Only room admins can do that.' });
  }
  assert.equal(room.kv.size, 0);
  await d.driveMessage(room, 'me', alice, { t: 'drive', do: 'unlink' }); // nothing linked: the status, to them alone
  assert.deepEqual([last(room).to, last(room).t, last(room).linked], ['me', 'drive', false]);
  assert.equal(room.kv.size, 0);
  const unset = { ...room, env: { ...env, DRIVE_KEY: undefined } };
  await d.driveMessage(unset, 'me', alice, { t: 'drive', do: 'link' });
  assert.match(last(room).text, /isn't set up/);

  const { url, nonce } = await link(room);
  assert.equal(url.origin + url.pathname, 'https://accounts.google.com/o/oauth2/v2/auth');
  for (const [k, v] of Object.entries({ client_id: 'cid', redirect_uri: REDIRECT, response_type: 'code', scope: SCOPE, access_type: 'offline', code_challenge_method: 'S256' }))
    assert.equal(url.searchParams.get(k), v, k);
  assert.match(url.searchParams.get('state'), /^band\.[\w-]{43}$/);
  assert.equal((await d.driveLinked(room, 'band', 'x'.repeat(43), 'good')).status, 400); // a forged state
  assert.equal((await d.driveLinked(room, 'band', nonce, 'stolen')).status, 502); // an attacker's code: not ours (PKCE), and the state is spent
  assert.equal((await d.driveLinked(room, 'band', nonce, 'good')).status, 400);

  // declined, Drive box unticked, an admin demoted meanwhile
  assert.match((await d.driveLinked(room, 'band', (await link(room)).nonce, null, 'access_denied')).text, /declined/);
  g.scope = 'openid';
  assert.match((await d.driveLinked(room, 'band', (await link(room)).nonce, 'good')).text, /box ticked/);
  g.scope = SCOPE;
  const gone = fakeRoom([]);
  assert.equal((await d.driveLinked(gone, 'band', (await link(gone)).nonce, 'good')).status, 403);
  const ann = { id: 3, name: 'ann', room: 'band', admin: true, keyHash: null, who: 'a:ann' }; // admin by her account only, no key (#749)
  const byAccount = fakeRoom(['a:ann']);
  assert.equal((await d.driveLinked(byAccount, 'band', (await link(byAccount, ann)).nonce, 'good')).status, 200);
  assert.equal((await d.driveLinked(gone, 'band', (await link(gone, ann)).nonce, 'good')).status, 403); // her admin removed

  const ok = await d.driveLinked(room, 'band', (await link(room)).nonce, 'good');
  assert.equal(ok.status, 200);
  assert.match(ok.text, /admin@example\.com.*band.*go back to Ping Floyd\. Didn't start this from Ping Floyd\? Remove access at https:\/\/myaccount\.google\.com\/connections/);
  assert.deepEqual(
    room.sent
      .filter((m) => m.to === 'everyone')
      .slice(-2)
      .map((m) => (m.t === 'drive' ? m : m.text)),
    [{ to: 'everyone', t: 'drive', linked: true, email: 'admin@example.com' }, 'alice linked Google Drive (admin@example.com): jam recordings are stored there now.']
  );
  const stored = room.kv.get('drive');
  assert.ok(!JSON.stringify(stored).includes(g.refresh), 'no plain refresh token in storage');
  assert.equal(await d.unseal(env, 'room-id-1', stored), g.refresh);
  assert.equal(g.files.get(stored.folder).folder.name, 'Ping Floyd: band');
  await d.driveMessage(room, 'me', bob, { t: 'drive', do: 'status' });
  assert.deepEqual(last(room), { to: 'me', t: 'drive', linked: true, email: 'admin@example.com' });
});

test('refresh, upload start (size and quota), verify, streamed download, delete', async () => {
  const room = fakeRoom();
  await d.driveLinked(room, 'band', (await link(room)).nonce, 'good');
  const { folder } = room.kv.get('drive');
  room.driveToken = null; // as after the room slept: memory is gone, the sealed token isn't
  const before = g.refreshes ?? 0;
  const [a, b] = await Promise.all([d.accessToken(room), d.accessToken(room)]);
  assert.equal(a.token, b.token);
  assert.equal(g.refreshes, before + 1, 'one refresh for both');
  assert.equal((await d.accessToken(room)).token, a.token, 'cached');
  g.tokens.clear(); // Google dropped the access token early: refreshed and tried again
  assert.ok((await d.startUpload(room, { name: 'take.flac', size: 10, type: 'audio/flac' })).url);
  room.driveToken.until = Date.now(); // its hour is up
  const up = await d.startUpload(room, { name: 'take.flac', size: 10, type: 'audio/flac' });
  assert.deepEqual(up, { url: 'https://www.googleapis.com/upload/drive/v3/files?uploadType=resumable&upload_id=SESSION' });
  assert.deepEqual(g.started, { meta: { name: 'take.flac', parents: [folder], appProperties: { room: 'room-id-1' } }, size: 10, type: 'audio/flac' });
  assert.equal(g.refreshes, before + 3);
  g.free = 5;
  assert.match((await d.startUpload(room, { size: 10 })).error, /Drive is full/);
  g.free = Infinity;

  // the member PUT the bytes to the session URL (straight to Google) and reports the file id
  const data = Buffer.from('fLaC and some audio');
  const mine = { room: 'room-id-1' };
  g.files.set('file-take-123', { data, parents: [folder], appProperties: mine });
  g.files.set('file-elsewhere', { data, parents: ['another-rooms-folder'], appProperties: { room: 'room-id-9' } }); // the same admin's other room
  g.files.set('file-untagged', { data, parents: [folder] });
  assert.deepEqual(await d.verifyUpload(room, 'file-take-123', data.length), { id: 'file-take-123', size: data.length, md5: createHash('md5').update(data).digest('hex') });
  assert.match((await d.verifyUpload(room, 'file-take-123', 999)).error, /not the file announced/);
  assert.match((await d.verifyUpload(room, 'file-elsewhere', data.length)).error, /not the file announced/);
  assert.match((await d.verifyUpload(room, 'file-untagged', data.length)).error, /not the file announced/);
  assert.match((await d.verifyUpload(room, folder, 0)).error, /not the file announced/);
  assert.match((await d.verifyUpload(room, 'nope-not-there', 1)).error, /gone/);
  assert.match((await d.verifyUpload(room, '../../about', 1)).error, /unknown/);

  const auth = await d.accessToken(room);
  const res = await d.streamFile(env, auth, 'file-take-123', 'bytes=0-');
  assert.equal(res.status, 200);
  assert.equal(res.headers.get('Access-Control-Allow-Origin'), '*');
  assert.equal(res.headers.get('Content-Length'), String(data.length));
  assert.equal(g.range, 'bytes=0-');
  const reader = res.body.getReader();
  assert.equal(Buffer.from((await reader.read()).value).toString(), 'fLaC'); // before Google sent the rest: streamed
  g.release();
  let rest = '';
  for (let r; !(r = await reader.read()).done;) rest += Buffer.from(r.value);
  assert.equal(rest, ' and some audio');
  // a header read Google answers with the whole file (Range ignored): fileStart keeps n bytes and cancels, never waiting for the rest
  g.noRange = true;
  g.release = null;
  assert.equal(Buffer.from(await d.fileStart(room, 'file-take-123', 4)).toString(), 'fLaC');
  g.noRange = false;
  g.release?.();
  const missing = await d.streamFile(env, auth, 'nope-not-there');
  assert.equal(missing.status, 404);
  assert.match((await missing.json()).error, /gone/);
  assert.equal((await d.streamFile(env, { ...auth, token: 'at-forged' }, 'file-take-123')).status, 502);
  for (const id of ['file-elsewhere', folder]) {
    // another room's file, or a folder: refused before any byte is read
    const r = await d.streamFile(env, auth, id);
    assert.equal(r.status, 403);
    assert.match((await r.json()).error, /isn't one of this room's/);
  }

  for (const id of ['file-elsewhere', folder]) assert.match((await d.deleteFile(room, id)).error, /isn't one of this room's/);
  assert.ok(!g.files.get('file-elsewhere').trashed && !g.files.get(folder).trashed);
  assert.deepEqual(await d.deleteFile(room, 'file-take-123'), {});
  assert.equal(g.files.get('file-take-123').trashed, true, 'trashed, not deleted: the admin can restore it');
  assert.equal((await d.streamFile(env, auth, 'file-take-123')).status, 404);
  assert.deepEqual(await d.deleteFile(room, 'file-take-123'), {}, 'already trashed is fine');
  assert.deepEqual(await d.deleteFile(room, 'nope-not-there'), {}, 'already gone is fine');
});

test('refresh racing an unlink: the answer is dropped, not cached, and the link is not marked broken', async () => {
  for (const revoked of [false, true]) {
    const room = fakeRoom();
    await d.driveLinked(room, 'band', (await link(room)).nonce, 'good');
    const { folder } = room.kv.get('drive');
    room.driveToken = null;
    g.revoked = revoked;
    let asked, release;
    const held = new Promise((r) => {
      asked = r;
    });
    g.holdRefresh = () => {
      asked();
      return new Promise((r) => {
        release = r;
      });
    };
    const pending = d.accessToken(room);
    await held; // Google has the refresh request
    g.holdRefresh = null;
    await d.driveMessage(room, 'me', alice, { t: 'drive', do: 'unlink' });
    const sent = room.sent.length;
    release();
    assert.match((await pending).error, /just changed/);
    assert.equal(room.driveToken, null);
    assert.deepEqual(room.kv.get('drive'), { folder });
    assert.equal(room.sent.length, sent, 'nobody told it broke');
    g.revoked = false;
  }
});

test('unlinked: a revoked token tells everyone and every call says relink; unlink keeps the folder for a relink', async () => {
  const room = fakeRoom();
  await d.driveLinked(room, 'band', (await link(room)).nonce, 'good');
  const { folder } = room.kv.get('drive');
  g.revoked = true;
  room.driveToken = null;
  assert.equal((await d.startUpload(room, { size: 10 })).error, d.UNLINKED);
  assert.deepEqual(last(room), { to: 'everyone', t: 'drive', linked: false, email: 'admin@example.com', error: d.UNLINKED });
  assert.deepEqual(room.kv.get('drive'), { folder, email: 'admin@example.com', broken: true });
  assert.equal((await d.verifyUpload(room, 'file-take-123', 1)).error, d.UNLINKED);
  await d.driveMessage(room, 'me', bob, { t: 'drive', do: 'status' });
  assert.deepEqual(last(room), { to: 'me', t: 'drive', linked: false, email: 'admin@example.com', error: d.UNLINKED });

  g.revoked = false; // the admin links again (same account): the same folder, so old recordings stay reachable
  await d.driveLinked(room, 'band', (await link(room)).nonce, 'good');
  assert.equal(room.kv.get('drive').folder, folder);
  await d.driveMessage(room, 'me', alice, { t: 'drive', do: 'unlink' });
  assert.deepEqual(room.kv.get('drive'), { folder });
  assert.equal(room.driveToken, null);
  assert.equal((await d.startUpload(room, { size: 10 })).error, 'No Google Drive is linked to this room.');
  assert.match(last(room).text, /alice unlinked Google Drive/);

  const other = fakeRoom(); // a sealed token can't be replayed into another room
  await d.driveLinked(room, 'band', (await link(room)).nonce, 'good');
  other.kv.set('drive', room.kv.get('drive'));
  other.ctx.id.toString = () => 'room-id-2';
  assert.equal((await d.accessToken(other)).error, d.UNLINKED);
});

test('in the room server: /oauth/google and { t: "drive" } (admins link and unlink, members see the status)', async () => {
  const worker = await unstable_dev('test-clock.js', {
    config: 'wrangler.toml',
    ip: '127.0.0.1',
    persist: false,
    logLevel: 'error',
    experimental: { disableExperimentalWarning: true },
    vars: { ...env, DRIVE_REDIRECT: 'http://127.0.0.1:1/oauth/google', JAM_ROOM_MAX: '1000', JAM_DRIVE_TICKET_MS: '1500', CHAT_KEEP: '2' }
  });
  g.redirect = 'http://127.0.0.1:1/oauth/google';
  try {
    const client = async (name, ip, ownerKey) => {
      // ip: as if from that address (uploads are rationed per address)
      const url = `ws://127.0.0.1:${worker.port}/room/drv`;
      const ws = ip ? new WS(url, { headers: { 'CF-Connecting-IP': ip } }) : new WebSocket(url);
      const inbox = [];
      let wake;
      ws.onmessage = ({ data }) => {
        inbox.push(JSON.parse(data));
        wake?.();
      };
      const next = async (t) => {
        for (;;) {
          const i = inbox.findIndex((m) => m.t === t);
          if (i >= 0) return inbox.splice(i, 1)[0];
          await new Promise((r) => {
            wake = r;
          });
        }
      };
      await new Promise((r) => {
        ws.onopen = r;
      });
      ws.send(JSON.stringify({ t: 'join', name, password: 'pw', ...(ownerKey && { ownerKey }) }));
      const w = await next('welcome');
      return { ws, next, w, send: (m) => ws.send(JSON.stringify(m)) };
    };
    const a = await client('alice'); // made the room: admin
    const b = await client('bob');
    b.send({ t: 'drive', do: 'link' });
    assert.equal((await b.next('notice')).text, 'Only room admins can do that.');
    b.send({ t: 'drive', do: 'status' });
    const rideAlong = await b.next('drive');
    assert.deepEqual([rideAlong.linked, rideAlong.max > 0, rideAlong.used >= 0, rideAlong.driveUsed], [false, true, true, undefined]); // #644: the room's storage rides along

    a.send({ t: 'drive', do: 'link' });
    const url = new URL((await a.next('drive')).url);
    g.challenge = url.searchParams.get('code_challenge');
    const state = url.searchParams.get('state');
    assert.match(state, /^drv\./);
    const back = (q) => fetch(`http://127.0.0.1:${worker.port}/oauth/google?${new URLSearchParams(q)}`);
    assert.equal((await back({ state: 'drv.broken', code: 'good' })).status, 400);
    assert.equal((await back({ state: `other${state.slice(3)}`, code: 'good' })).status, 400); // another room's state
    const res = await back({ state, code: 'good' });
    assert.equal(res.status, 200);
    assert.match(res.headers.get('Content-Security-Policy'), /default-src 'none'/);
    assert.match(await res.text(), /linked to the room drv/);
    assert.deepEqual(await b.next('drive'), { t: 'drive', linked: true, email: 'admin@example.com', used: 0, max: 1000, driveUsed: 0, driveMax: 10 * 2 ** 30 });
    assert.match((await b.next('notice')).text, /^alice linked Google Drive/);
    assert.equal((await back({ state, code: 'good' })).status, 400, 'one use');

    // the jam room's audio goes to the Drive now: past the room's own cap (1000 bytes here), the member's app PUTs to Google
    a.send({ t: 'jam', do: 'new', name: 'Drive song' });
    const song = (await a.next('jamSong')).song.id;
    const bytes = new Uint8Array(3000).map((_, i) => i & 255);
    bytes.set(Buffer.from('fLaC')); // its header (rules.js audioOk)
    a.send({ t: 'jam', do: 'upload', song, name: 'Take', ext: 'flac', size: bytes.length, start: 0, length: 48000, req: 1 });
    const t = await a.next('jamTicket');
    assert.match(t.drive, /^https:\/\/www\.googleapis\.com\/upload\/drive\/v3\/files\?/);
    assert.deepEqual([g.started.meta.name, g.started.size, g.started.type], ['Take.flac', 3000, 'audio/flac']);
    const folder = g.started.meta.parents[0]; // the room's folder
    g.files.set('take-file-0001', { data: bytes, parents: [folder], appProperties: g.started.meta.appProperties }); // what Google got
    a.send({ t: 'jam', do: 'uploaded', ticket: t.ticket, file: 'take-file-0001', req: 2 });
    assert.deepEqual(await a.next('jamTicket'), { t: 'jamTicket', req: 2, blob: 'take-file-0001' });
    let clip, track;
    do {
      track = (await b.next('jamSong')).song.tracks[0];
      clip = track?.clips[0];
    } while (!clip);
    assert.deepEqual([clip.blob, clip.drive, clip.size, clip.by], ['take-file-0001', true, 3000, 'alice']);
    const ahead = (ms) => fetch(`http://127.0.0.1:${worker.port}/__ahead?ms=${ms}`);
    await ahead(2 * 3600e3); // long after: an hour used to be all it was remembered (#1589)
    a.send({ t: 'jam', do: 'uploaded', ticket: t.ticket, file: 'take-file-0001', req: 3 }); // a retry whose answer was lost (#1078)
    assert.deepEqual(await a.next('jamTicket'), { t: 'jamTicket', req: 3, blob: 'take-file-0001' }, 'answered again, not added twice');
    await ahead(0);
    a.send({ t: 'jam', do: 'uploaded', ticket: t.ticket, file: 'other-file', req: 3 }); // a ticket is spent
    assert.match((await a.next('jamTicket')).error, /used, or is unknown/);
    a.send({ t: 'jam', do: 'upload', song, ext: 'flac', size: bytes.length, start: 0, length: 48000, req: 4 });
    const t2 = await a.next('jamTicket');
    a.send({ t: 'jam', do: 'uploaded', ticket: t2.ticket, file: 'take-file-0001', req: 5 }); // the same file twice
    assert.match((await a.next('jamTicket')).error, /not the file announced/); // made for the first ticket
    assert.ok(!g.files.get('take-file-0001').trashed, 'a refused report never trashes a take in use');
    a.send({ t: 'jam', do: 'upload', song, ext: 'flac', size: bytes.length, start: 0, length: 48000, req: 9 });
    const t3 = await a.next('jamTicket'); // a Drive ticket can't put the bytes in the room's own storage (its caps)
    assert.equal((await fetch(`http://127.0.0.1:${worker.port}/room/drv/jam/${t3.ticket}`, { method: 'POST', body: bytes })).status, 403);
    // a download streams through from the Drive, for members only
    const blobUrl = (key) => `http://127.0.0.1:${worker.port}/room/drv/jam/blob/take-file-0001?key=${key}`;
    assert.equal((await fetch(blobUrl('nope'))).status, 403);
    g.release = null; // an earlier test's
    const down = fetch(blobUrl(b.w.jamKey));
    for (let i = 0; i < 50 && !g.release; i++) await new Promise((r) => setTimeout(r, 20));
    g.release?.();
    g.release = null;
    const got = await down;
    assert.equal(got.status, 200);
    assert.deepEqual(new Uint8Array(await got.arrayBuffer()), bytes);
    // deleting the take trashes its file
    a.send({ t: 'jam', do: 'delclip', song, track: track.id, clip: clip.id });
    for (let i = 0; i < 50 && !g.files.get('take-file-0001').trashed; i++) await new Promise((r) => setTimeout(r, 20));
    assert.equal(g.files.get('take-file-0001').trashed, true);

    // tickets live in room storage: up to 4 open per member, each one use; a refused or expired report trashes its file
    const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
    const until = async (who, t, ok) => {
      let m;
      do m = await who.next(t);
      while (!ok(m));
      return m;
    };
    const c = await client('carol', '203.0.113.50');
    const askTicket = async (who, req) => {
      who.send({ t: 'jam', do: 'upload', song, ext: 'flac', size: bytes.length, start: 0, length: 48000, req });
      return who.next('jamTicket');
    };
    const report = async (who, ticket, file, req) => {
      who.send({ t: 'jam', do: 'uploaded', ticket, file, req });
      return who.next('jamTicket');
    };
    // what Google got: the ticket's own appProperties (the newest ticket's, unless named)
    const ours = (id, size = bytes.length, ticket) => g.files.set(id, { data: bytes.slice(0, size), parents: [folder], appProperties: { ...g.started.meta.appProperties, ...(ticket && { ticket }) } });
    const ct = [];
    for (let i = 1; i <= 4; i++) ct.push((await askTicket(c, i)).ticket);
    assert.ok(ct.every(Boolean));
    assert.equal((await askTicket(c, 5)).error, 'You have 4 uploads going: wait for one to finish.');
    ['carol-file-01', 'carol-file-02', 'carol-file-03', 'carol-file-04'].forEach((id, i) => ours(id, i === 2 ? 10 : bytes.length, ct[i])); // 03: not the size announced
    assert.equal((await report(c, ct[1], 'carol-file-02', 6)).blob, 'carol-file-02'); // the second ticket first
    assert.equal((await report(c, ct[0], 'carol-file-01', 7)).blob, 'carol-file-01');
    assert.match((await report(c, ct[2], 'carol-file-03', 8)).error, /not the file announced/);
    assert.equal(g.files.get('carol-file-03').trashed, true);
    await sleep(1600); // JAM_DRIVE_TICKET_MS
    assert.equal((await report(c, ct[3], 'carol-file-04', 9)).error, 'That upload ticket expired.');
    assert.equal(g.files.get('carol-file-04').trashed, true);
    for (let i = 10; i < 14; i++) assert.ok((await askTicket(c, i)).ticket);
    await sleep(1600);
    assert.ok((await askTicket(c, 14)).ticket, 'expired tickets are not open');
    assert.ok(!g.files.get('carol-file-01').trashed && !g.files.get('carol-file-02').trashed);
    // someone else's upload, still on its way: a report naming it is refused and leaves it alone; its owner's lands
    const d = await client('dave', '203.0.113.51');
    const dt = (await askTicket(d, 1)).ticket,
      at = (await askTicket(a, 15)).ticket;
    ours('alice-file-01', bytes.length, at);
    assert.match((await report(d, dt, 'alice-file-01', 2)).error, /not the file announced/);
    assert.ok(!g.files.get('alice-file-01').trashed, "another member's upload is not trashed");
    assert.equal((await report(a, at, 'alice-file-01', 16)).blob, 'alice-file-01');
    // a file that isn't what its extension says (not FLAC) is refused and trashed, as the room's own uploads refuse it
    const xt = (await askTicket(a, 17)).ticket;
    g.files.set('alice-file-02', { data: new Uint8Array(bytes.length), parents: [folder], appProperties: { ...g.started.meta.appProperties, ticket: xt } });
    assert.equal((await report(a, xt, 'alice-file-02', 18)).error, "That file isn't flac audio.");
    assert.equal(g.files.get('alice-file-02').trashed, true);

    // a song with many Drive takes: 40 files trashed with its delete (one call each, no metadata read), the rest
    // by the next jam message
    a.send({ t: 'jam', do: 'new', name: 'Many' });
    const many = (await until(a, 'jamSong', (m) => m.song.name === 'Many')).song.id;
    a.send({ t: 'jam', do: 'addtrack', song: many });
    const track1 = (await until(a, 'jamSong', (m) => m.song.id === many && m.song.tracks.length)).song.tracks[0].id;
    const ids = [];
    for (let k = 0; k < 5; k++) {
      const m = await client(`m${k}`, `203.0.113.${k + 1}`);
      for (let i = 0; i < 9; i++) {
        m.send({ t: 'jam', do: 'upload', song: many, track: track1, ext: 'flac', size: bytes.length, start: 0, length: 48000, req: i });
        const { ticket } = await m.next('jamTicket');
        const id = `many-file-${k}-${i}`;
        ours(id);
        assert.equal((await report(m, ticket, id, 100 + i)).blob, id);
        ids.push(id);
      }
      m.ws.close();
    }
    const trashed = () => ids.filter((id) => g.files.get(id).trashed).length;
    g.metaReads = [];
    a.send({ t: 'jam', do: 'delsong', song: many });
    for (let i = 0; i < 100 && trashed() < 40; i++) await sleep(20);
    await sleep(200);
    assert.equal(trashed(), 40);
    a.send({ t: 'jam', do: 'open', song: many });
    for (let i = 0; i < 100 && trashed() < 45; i++) await sleep(20);
    assert.equal(trashed(), 45);
    assert.deepEqual(
      g.metaReads.filter((id) => ids.includes(id)),
      []
    );

    // a file shared in chat kept in the Drive (files.js Keep): its sender POSTs it, the room passes it on to Google (one PUT,
    // its length known), the message gains drive for everyone, friends download it through the room, a delete trashes it
    g.session = `${env.GOOGLE_API}/upload/drive/v3/files?uploadType=resumable&upload_id=LOCAL`;
    const e = await client('erin', '203.0.113.60', 'erin-install-key-0123456789'); // an app with an install key: its stored messages carry a byKey
    const share = async (text) => {
      e.send({ t: 'chat', channel: 'general', text });
      return (await b.next('chat')).msg;
    };
    const shared = await share('📎 chart.pdf (3 KB)\n[file:0123456789abcdef]');
    const keep = (key, id, body = bytes) => fetch(`http://127.0.0.1:${worker.port}/room/drv/jam/file/${id}?key=${key}`, { method: 'POST', body });
    assert.equal((await keep('nope', shared.id)).status, 403, 'members only');
    assert.equal((await keep(b.w.jamKey, shared.id)).status, 403, 'only its sender');
    assert.equal((await keep(e.w.jamKey, (await share('no file here')).id)).status, 403, 'only a file');
    assert.equal((await keep(e.w.jamKey, shared.id, new Uint8Array(0))).status, 413, 'a size to pass on'); // past the cap: Cloudflare's edge refuses it too
    const kept = await keep(e.w.jamKey, shared.id);
    assert.equal(kept.status, 200);
    const { drive } = await kept.json();
    const f = g.files.get(drive);
    assert.deepEqual([g.started.meta.name, g.started.size, f.length, f.parents[0], f.data], ['chart.pdf', bytes.length, String(bytes.length), folder, bytes]);
    const upd = (await b.next('update')).msg;
    assert.deepEqual(upd, { ...shared, drive, driveSize: bytes.length }); // its size: the Drive's budget counts it
    assert.ok(!('byKey' in shared) && !('byKey' in upd), "the sender's install key hash never reaches clients");
    assert.equal((await keep(e.w.jamKey, shared.id)).status, 409, 'kept once');
    g.release = null;
    const fromDrive = fetch(`http://127.0.0.1:${worker.port}/room/drv/jam/blob/${drive}?key=${b.w.jamKey}`);
    for (let i = 0; i < 50 && !g.release; i++) await sleep(20);
    g.release?.();
    g.release = null;
    const gotKept = await fromDrive;
    assert.equal(gotKept.status, 200);
    assert.deepEqual(new Uint8Array(await gotKept.arrayBuffer()), bytes);
    e.send({ t: 'delete', channel: 'general', id: shared.id });
    for (let i = 0; i < 50 && !f.trashed; i++) await sleep(20);
    assert.equal(f.trashed, true);
    assert.equal((await fetch(`http://127.0.0.1:${worker.port}/room/drv/jam/blob/${drive}?key=${b.w.jamKey}`)).status, 404, 'gone with its message');
    // a kept file in a channel that is deleted goes to the trash too (as with the history trim: freeRiffs)
    e.send({ t: 'chat', channel: 'random', text: '📎 tab.pdf (3 KB)\n[file:0123456789abcdef]' });
    const inRandom = (await b.next('chat')).msg;
    const k2 = await (await keep(e.w.jamKey, inRandom.id)).json();
    a.send({ t: 'admin', do: 'deletechannel', name: 'random' });
    for (let i = 0; i < 50 && !g.files.get(k2.drive)?.trashed; i++) await sleep(20);
    assert.equal(g.files.get(k2.drive)?.trashed, true, 'trashed with its channel');
    assert.match((await b.next('notice')).text, /deleted #random/);
    // more kept files than one trim trashes (#417): the history trim (CHAT_KEEP 2 here, at every 50th message) trashes
    // 40 (TRASH_EACH); the rest, and one Google refused, wait in the list for the next trim
    const ks = [];
    for (let k = 0; k < 5; k++) ks.push(await client(`k${k}`, `203.0.113.${70 + k}`)); // each its own message and upload ration
    let last = inRandom.id,
      sent = 0;
    const say = async (text) => {
      // round-robin, and a pause every 25: 10 messages per 2 s per address
      if (++sent % 25 === 0) await sleep(2100);
      ks[sent % 5].send({ t: 'chat', channel: 'general', text });
      return (last = (await b.next('chat')).msg.id);
    };
    const fillTo50 = async () => {
      do await say('filler');
      while (last % 50);
    };
    await fillTo50(); // a trim with no kept file in it: from here the next 45 messages are ours
    await sleep(2100);
    const kept45 = [];
    for (let i = 0; i < 45; i++) {
      const who = ks[i % 5];
      who.send({ t: 'chat', channel: 'general', text: `📎 part${i}.pdf (3 KB)\n[file:0123456789abcdef]` });
      const r = await keep(who.w.jamKey, (await b.next('chat')).msg.id);
      assert.equal(r.status, 200);
      kept45.push((await r.json()).drive);
    }
    const binned = () => kept45.filter((id) => g.files.get(id).trashed).length;
    g.refuseTrash = new Set([kept45[0]]); // the fake's PATCH answers 500 once for it
    await sleep(2100);
    sent = 0;
    await fillTo50();
    for (let i = 0; i < 100 && binned() < 39; i++) await sleep(20);
    await sleep(200);
    assert.equal(binned(), 39, 'TRASH_EACH tried, one refused');
    assert.ok(!g.files.get(kept45[0]).trashed);
    await sleep(2100);
    await fillTo50();
    for (let i = 0; i < 100 && binned() < 45; i++) await sleep(20);
    assert.equal(binned(), 45, 'the rest and the refused one went with the next trim');
    ks.forEach((k) => k.ws.close());
    g.session = undefined;

    b.send({ t: 'drive', do: 'unlink' });
    assert.equal((await b.next('notice')).text, 'Only room admins can do that.');
    a.send({ t: 'drive', do: 'unlink' });
    const unlinked = await b.next('drive');
    assert.deepEqual([unlinked.linked, unlinked.max > 0, unlinked.used >= 0, unlinked.driveUsed], [false, true, true, undefined]); // #644: the room's storage rides along
    a.send({ t: 'jam', do: 'upload', song, ext: 'flac', size: bytes.length, start: 0, length: 48000, req: 6 }); // the room's own storage again
    assert.match((await a.next('jamTicket')).error, /room is full .*link Google Drive for more space/);
    a.ws.close();
    b.ws.close();
  } finally {
    await worker.stop();
    g.redirect = REDIRECT;
  }
});

test('moving stored takes to the Drive: the clip swaps to the file (place kept), its rows go, only the same bytes; refused unlinked, while someone records, twice, after a delete', async () => {
  const worker = await unstable_dev('worker.ts', {
    config: 'wrangler.toml',
    ip: '127.0.0.1',
    persist: false,
    logLevel: 'error',
    experimental: { disableExperimentalWarning: true },
    vars: { ...env, DRIVE_REDIRECT: 'http://127.0.0.1:1/oauth/google', JAM_ROOM_MAX: '5000', JAM_DRIVE_MAX: '8000' } // the Drive's budget: 8000, 4000 a member
  });
  g.redirect = 'http://127.0.0.1:1/oauth/google';
  const base = `http://127.0.0.1:${worker.port}`;
  try {
    const client = async (name, ip) => {
      // ip: its own upload ration (10 a minute per address)
      const ws = new WS(`ws://127.0.0.1:${worker.port}/room/mv`, { headers: { 'CF-Connecting-IP': ip } });
      const inbox = [];
      let wake;
      ws.onmessage = ({ data }) => {
        inbox.push(JSON.parse(data));
        wake?.();
      };
      // the next message of type t that passes ok; earlier ones of that type are dropped (a stale roster can't pass)
      const next = async (t, ok = () => true) => {
        for (;;) {
          const i = inbox.findIndex((m) => m.t === t);
          if (i >= 0) {
            const m = inbox.splice(i, 1)[0];
            if (ok(m)) return m;
            continue;
          }
          await new Promise((r) => {
            wake = r;
          });
        }
      };
      await new Promise((r) => {
        ws.onopen = r;
      });
      ws.send(JSON.stringify({ t: 'join', name, password: 'pw' }));
      const w = await next('welcome');
      return { ws, next, w, send: (m) => ws.send(JSON.stringify(m)) };
    };
    const a = await client('alice', '203.0.113.1'); // admin
    const b = await client('bob', '203.0.113.2');
    const c = await client('carol', '203.0.113.3');
    // takes recorded before the Drive was linked: in the room's own storage
    a.send({ t: 'jam', do: 'new', name: 'Old song' });
    const song = (await a.next('jamSong')).song.id;
    const bytes = new Uint8Array(3000).map((_, i) => (i * 7) & 255);
    bytes.set(Buffer.from('fLaC')); // its header (rules.js audioOk)
    const small = bytes.slice(0, 500);
    const place = {
      start: 96000,
      in: 480,
      length: 48000,
      lanes: [
        { start: 96000, in: 0, length: 48000 },
        { start: 96000, in: 480, length: 48000 }
      ],
      lane: 1
    };
    const store = async (body, more, req) => {
      a.send({ t: 'jam', do: 'upload', song, ext: 'flac', size: body.length, ...more, req });
      const up = await a.next('jamTicket', (m) => m.req === req);
      assert.ok(!up.drive);
      return (await (await fetch(`${base}/room/mv/jam/${up.ticket}`, { method: 'POST', body })).json()).blob;
    };
    const blob = await store(bytes, place, 1);
    const blob2 = await store(small, { start: 0, length: 48000 }, 2);
    const part = bytes.slice(0, 700),
      blob3 = await store(part, { start: 0, length: 48000 }, 30); // split below
    const stored = (await a.next('jamSong', (m) => m.song.tracks.length === 3)).song;
    const [track, track2, split3] = stored.tracks,
      clip = track.clips[0],
      clip2 = track2.clips[0];
    const move = (who, req, t = track, k = clip) => {
      who.send({ t: 'jam', do: 'upload', song, track: t.id, clip: k.id, name: 'Old take', req });
      return who.next('jamTicket', (m) => m.req === req);
    };
    const report = (who, ticket, file, req) => {
      who.send({ t: 'jam', do: 'uploaded', ticket, file, req });
      return who.next('jamTicket', (m) => m.req === req);
    };
    const get = async (id) => {
      const r = await fetch(`${base}/room/mv/jam/blob/${id}?key=${b.w.jamKey}`);
      return r.ok ? new Uint8Array(await r.arrayBuffer()) : r.status;
    };
    const clipNow = async (k = clip) => {
      b.send({ t: 'jam', do: 'open', song });
      return (await b.next('jamSong', (m) => m.song.id === song && m.from === undefined)).song.tracks.flatMap((t) => t.clips).find((x) => x.id === k.id);
    };

    assert.match((await move(b, 3)).error, /Link a Google Drive first/, 'no Drive: refused');
    // link the Drive
    a.send({ t: 'drive', do: 'link' });
    const url = new URL((await a.next('drive', (m) => m.url)).url);
    g.challenge = url.searchParams.get('code_challenge');
    assert.equal((await fetch(`${base}/oauth/google?${new URLSearchParams({ state: url.searchParams.get('state'), code: 'good' })}`)).status, 200);
    await b.next('drive', (m) => m.linked);

    // someone recording: no move ticket
    a.send({ t: 'jam', do: 'lock', song });
    await b.next('members', (m) => m.members?.some((x) => x.rec));
    assert.match((await move(b, 4)).error, /alice is recording/);
    a.send({ t: 'jam', do: 'unlock' });
    await b.next('members', (m) => !m.members?.some((x) => x.rec));

    // bob (not its maker) asks; the ticket is for a Drive upload of the stored size
    const t1 = await move(b, 5);
    assert.match(t1.drive, /^https:\/\/www\.googleapis\.com\/upload\//, JSON.stringify(t1));
    assert.deepEqual([g.started.meta.name, g.started.size], ['Old take.flac', 3000]);
    const folder = g.started.meta.parents[0],
      props = g.started.meta.appProperties;
    const ours = (id, data, ticket) => g.files.set(id, { data, parents: [folder], appProperties: { ...props, ticket } }); // what Google got for that ticket
    ours('moved-short-01', bytes.slice(0, 2999), t1.ticket);
    assert.match((await report(b, t1.ticket, 'moved-short-01', 6)).error, /not the file announced/, 'a size mismatch is refused');
    assert.equal(g.files.get('moved-short-01').trashed, true);
    // the same size, other bytes (md5Checksum): refused and trashed; the stored take and its clip stay as they were
    const t2 = await move(b, 7);
    ours(
      'moved-other-01',
      bytes.map((x) => x ^ 1),
      t2.ticket
    );
    assert.match((await report(b, t2.ticket, 'moved-other-01', 8)).error, /not the take it replaces/);
    assert.equal(g.files.get('moved-other-01').trashed, true);
    assert.deepEqual(await get(blob), bytes, 'its rows are still there');
    assert.deepEqual(await clipNow(), clip);
    // a failed Drive PUT gives its ticket back with an empty file: refused without a Google call
    const t3 = await move(b, 9);
    g.metaReads = [];
    const calls = g.n;
    assert.match((await report(b, t3.ticket, '', 10)).error, /unknown/);
    assert.deepEqual([g.metaReads, g.n], [[], calls]);
    assert.match((await report(b, t3.ticket, 'moved-file-01', 11)).error, /used, or is unknown/, 'spent');

    // the lock taken after the ticket: the report is refused too, and its file trashed
    const t4 = await move(c, 12);
    a.send({ t: 'jam', do: 'lock', song });
    await b.next('members', (m) => m.members?.some((x) => x.rec));
    ours('moved-locked-1', bytes, t4.ticket);
    assert.match((await report(c, t4.ticket, 'moved-locked-1', 13)).error, /alice is recording/);
    assert.equal(g.files.get('moved-locked-1').trashed, true);
    a.send({ t: 'jam', do: 'unlock' });
    await b.next('members', (m) => !m.members?.some((x) => x.rec));

    // two moves of one take at once: the first lands, the second is refused and its file trashed
    const [t5, t6] = [await move(b, 14), await move(c, 15)];
    ours('moved-file-01', bytes, t5.ticket);
    ours('moved-file-02', bytes, t6.ticket);
    assert.deepEqual(await report(b, t5.ticket, 'moved-file-01', 16), { t: 'jamTicket', req: 16, blob: 'moved-file-01' });
    const after = (await a.next('jamSong', (m) => m.song.tracks[0]?.clips[0]?.drive)).song;
    assert.match((await report(c, t6.ticket, 'moved-file-02', 17)).error, /moved already/);
    assert.equal(g.files.get('moved-file-02').trashed, true);
    assert.ok(!g.files.get('moved-file-01').trashed);
    const { blob: nb, drive, ...rest } = after.tracks[0].clips[0];
    const { blob: ob, ...was } = clip;
    assert.deepEqual([nb, drive, rest], ['moved-file-01', true, was], 'the same take, its place and lanes, on the Drive');
    assert.equal(after.changed, stored.changed, 'no musical change');
    // the stored rows are gone (the old blob is no longer served), the Drive file streams through the room
    assert.equal(await get(blob), 404);
    g.release = null;
    const down = get('moved-file-01');
    for (let i = 0; i < 50 && !g.release; i++) await new Promise((r) => setTimeout(r, 20));
    g.release?.();
    g.release = null;
    assert.deepEqual(await down, bytes);
    assert.match((await move(b, 18)).error, /on the Drive already/);

    // a split take: moving one part moves the file under both; its Drive file is trashed only with the last part
    a.send({ t: 'jam', do: 'split', song, track: split3.id, clip: split3.clips[0].id, at: 24000 });
    const [p1, p2] = (await a.next('jamSong', (m) => m.song.tracks[2]?.clips.length === 2)).song.tracks[2].clips;
    const t8 = await move(c, 31, split3, p2);
    ours('moved-split-1', part, t8.ticket);
    assert.deepEqual(await report(c, t8.ticket, 'moved-split-1', 32), { t: 'jamTicket', req: 32, blob: 'moved-split-1' });
    const both = (await a.next('jamSong', (m) => m.song.tracks[2]?.clips.every((x) => x.drive))).song.tracks[2].clips;
    assert.deepEqual(
      both.map((x) => [x.id, x.blob, x.start]),
      [
        [p1.id, 'moved-split-1', 0],
        [p2.id, 'moved-split-1', 24000]
      ]
    );
    assert.equal(await get(blob3), 404, 'the stored rows went once both parts play the Drive file');
    a.send({ t: 'jam', do: 'delclip', song, track: split3.id, clip: p1.id });
    await a.next('jamSong', (m) => m.song.tracks[2]?.clips.length === 1);
    assert.ok(!g.files.get('moved-split-1').trashed, 'the other part still plays it');
    a.send({ t: 'jam', do: 'delclip', song, track: split3.id, clip: p2.id });
    await a.next('jamSong', (m) => m.song.tracks[2]?.clips.length === 0);
    for (let i = 0; i < 50 && !g.files.get('moved-split-1').trashed; i++) await new Promise((r) => setTimeout(r, 20));
    assert.equal(g.files.get('moved-split-1').trashed, true);

    // a ticket, then the take is deleted, then the report: refused and trashed
    const t7 = await move(c, 19, track2, clip2);
    a.send({ t: 'jam', do: 'delclip', song, track: track2.id, clip: clip2.id });
    await b.next('jamSong', (m) => !m.song.tracks[1]?.clips.length);
    ours('moved-gone-01', small, t7.ticket);
    assert.match((await report(c, t7.ticket, 'moved-gone-01', 20)).error, /is gone/);
    assert.equal(g.files.get('moved-gone-01').trashed, true);
    assert.equal(await get(blob2), 404);

    // the Drive's budget (8000 here, 4000 a member): its takes and files kept from chat together, refused before any Google call
    g.session = `${env.GOOGLE_API}/upload/drive/v3/files?uploadType=resumable&upload_id=LOCAL`;
    const share = async (name, who = c) => {
      who.send({ t: 'chat', channel: 'general', text: `📎 ${name} (3 KB)\n[file:0123456789abcdef]` });
      return (await b.next('chat')).msg;
    };
    const keep = (id, body, who = c) => fetch(`${base}/room/mv/jam/file/${id}?key=${who.w.jamKey}`, { method: 'POST', body });
    const k1 = await share('one.pdf');
    assert.equal((await keep(k1.id, bytes)).status, 200, 'the moved take (3000) and this (3000) fit');
    assert.equal((await b.next('update', (m) => m.msg.id === k1.id)).msg.driveSize, 3000);
    const k2 = await share('two.pdf');
    g.started = null;
    const over = await keep(k2.id, new Uint8Array(2001));
    assert.deepEqual([over.status, (await over.json()).error, g.started], [413, "The room's Google Drive is full (0 GB for the room): delete some takes or kept files first.", null]);
    assert.equal((await keep(k2.id, new Uint8Array(1001))).status, 413, "carol's half: 3000 + 1001 > 4000");
    b.send({ t: 'jam', do: 'upload', song, ext: 'flac', size: 2001, start: 0, length: 48000, req: 40 });
    assert.match((await b.next('jamTicket', (m) => m.req === 40)).error, /room's Google Drive is full/, 'a take to the Drive counts the kept file');
    // two keeps at once (6000 used): each fits alone, both don't; the one landing second is refused and its file trashed
    const d = await client('dave', '203.0.113.4');
    const [d1, d2] = [await share('three.pdf', d), await share('four.pdf', d)];
    g.holdPuts = [];
    const twice = [keep(d1.id, new Uint8Array(1500), d), keep(d2.id, new Uint8Array(1500), d)];
    for (let i = 0; i < 100 && g.holdPuts.length < 2; i++) await new Promise((r) => setTimeout(r, 20));
    assert.equal(g.holdPuts.length, 2, 'both passed the first check and reached Google');
    const [r1, r2] = g.holdPuts;
    g.holdPuts = undefined;
    r1();
    const first = await Promise.race(twice);
    assert.equal(first.status, 200);
    r2();
    const [a1, a2] = await Promise.all(twice),
      second = a1 === first ? a2 : a1;
    assert.deepEqual([second.status, (await second.json()).error], [413, "The room's Google Drive is full (0 GB for the room): delete some takes or kept files first."]);
    const late = [...g.files].filter(([, f]) => f.data?.length === 1500);
    assert.deepEqual(late.map(([, f]) => !!f.trashed).sort(), [false, true], 'the refused copy is trashed, the kept one stays');
    d.ws.close();
    g.session = undefined;

    // the moved bytes no longer count against the room's cap (5000 bytes here): unlinked, 4500 more fit
    a.send({ t: 'drive', do: 'unlink' });
    await b.next('drive', (m) => m.linked === false);
    a.send({ t: 'jam', do: 'upload', song, ext: 'flac', size: 4500, start: 0, length: 48000, req: 21 });
    assert.ok((await a.next('jamTicket', (m) => m.req === 21)).ticket);
    a.ws.close();
    b.ws.close();
    c.ws.close();
  } finally {
    await worker.stop();
    g.redirect = REDIRECT;
  }
});

test('#644: past 80% of the room\'s storage the admins are told, and a "full" refusal says an admin can link Google Drive', async () => {
  const worker = await unstable_dev('worker.ts', {
    config: 'wrangler.toml',
    ip: '127.0.0.1',
    persist: false,
    logLevel: 'error',
    experimental: { disableExperimentalWarning: true },
    vars: { ...env, JAM_ROOM_MAX: '2400' }
  });
  try {
    const client = async (name) => {
      const ws = new WebSocket(`ws://127.0.0.1:${worker.port}/room/low`);
      const inbox = [];
      let wake;
      ws.onmessage = ({ data }) => (inbox.push(JSON.parse(data)), wake?.());
      const next = async (t) => {
        for (;;) {
          const i = inbox.findIndex((m) => m.t === t);
          if (i >= 0) return inbox.splice(i, 1)[0];
          await new Promise((r) => (wake = r));
        }
      };
      await new Promise((r) => (ws.onopen = r));
      ws.send(JSON.stringify({ t: 'join', name, password: 'pw' }));
      await next('welcome');
      return { ws, inbox, next, send: (m) => ws.send(JSON.stringify(m)) };
    };
    const a = await client('alice'); // made the room: admin
    const b = await client('bob');
    b.send({ t: 'jam', do: 'new', name: 'Riff' });
    const { song } = await b.next('jamSong');
    const take = { t: 'jam', do: 'upload', song: song.id, ext: 'flac', size: 2000, start: 0, length: 48000, req: 1 };
    b.send(take);
    const { ticket } = await b.next('jamTicket');
    const bytes = Buffer.alloc(2000);
    bytes.write('fLaC');
    assert.equal((await fetch(`http://127.0.0.1:${worker.port}/room/low/jam/${ticket}`, { method: 'POST', body: bytes })).status, 200);
    assert.deepEqual(await a.next('drive'), { t: 'drive', linked: false, used: 2000, max: 2400 });
    b.send(take);
    assert.match((await b.next('jamTicket')).error, /^The room is full .* An admin can link Google Drive for more space\.$/);
    b.send({ t: 'jam', do: 'riff', channel: 'general', size: 2000, length: 2.5, peaks: [0.5], req: 2 });
    assert.match((await b.next('jamTicket')).error, /An admin can link Google Drive/);
    assert.ok(!b.inbox.some((m) => m.t === 'drive'), 'told to admins only');
    a.ws.close();
    b.ws.close();
  } finally {
    await worker.stop();
  }
});
