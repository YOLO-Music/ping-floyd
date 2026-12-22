// The Next test site's Worker (wrangler.next.toml): its own rooms, the real Worker's Accounts object through script_name,
// private always. Both Workers run in one local `wrangler dev` (two configs: the only way its RPC reaches another Worker's
// object locally), the real one standing in under another name with a fake Discord. Checks: Sign in with Discord through
// the test site with no keys there (Discord sends the browser to the test site's own callback, and the token exchange
// uses that same redirect_uri), a listed Discord name joins its rooms, an unlisted one is refused, and with no list at all
// nobody gets in.
const test = require('node:test');
const assert = require('node:assert');
const fs = require('fs');
const os = require('os');
const path = require('path');
const net = require('net');
const { spawn } = require('child_process');
const fakeDiscord = require('../scripts/fake-discord.js');
const { client } = require('./test-client');

const slash = (p) => p.replace(/\\/g, '/');
const freePort = () =>
  new Promise((res) => {
    const s = net.createServer().listen(0, '127.0.0.1', () => {
      const p = s.address().port;
      s.close(() => res(p));
    });
  });

// the two Workers on one wrangler dev; allowed: the real Worker's ALLOWED_DISCORD (undefined: none); older: its Accounts
// object is from before invites that wait (#548), as the live one is until its next deploy
async function start(dc, allowed, older) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'pf-next-'));
  const main = slash(path.join(__dirname, 'worker.ts')),
    assets = slash(path.join(__dirname, '../out/renderer')); // in git (.assetsignore): no web build needed
  const next = fs
    .readFileSync(path.join(__dirname, 'wrangler.next.toml'), 'utf8')
    .replace('main = "worker.ts"', `main = "${main}"`)
    .replace('directory = "../apps/web/dist"', `directory = "${assets}"`)
    .replaceAll('"ping-floyd"', '"pf-next-accounts"');
  const real = fs
    .readFileSync(path.join(__dirname, 'wrangler.toml'), 'utf8')
    .replace('name = "ping-floyd"', 'name = "pf-next-accounts"')
    .replace('main = "worker.ts"', `main = "${older ? slash(path.join(dir, 'older.ts')) : main}"`)
    .replace(/^directory = .*$/m, `directory = "${assets}"`)
    .replace(/^routes = .*$/m, '');
  const vars = { DISCORD_CLIENT_ID: 'dcid', DISCORD_CLIENT_SECRET: 'dsecret', DISCORD_AUTH: `${dc.url}/oauth2/authorize`, DISCORD_API: `${dc.url}/api`, ...(allowed && { ALLOWED_DISCORD: allowed }) };
  if (older) fs.writeFileSync(path.join(dir, 'older.ts'), `import { Accounts } from '${main}';\ndelete Accounts.prototype.leaveInvite;\nexport * from '${main}';\nexport { default } from '${main}';\n`);
  fs.writeFileSync(path.join(dir, 'next.toml'), next);
  fs.writeFileSync(
    path.join(dir, 'real.toml'),
    `${real}\n[vars]\n${Object.entries(vars)
      .map(([k, v]) => `${k} = ${JSON.stringify(v)}`)
      .join('\n')}\n`
  );
  const port = await freePort(),
    inspector = await freePort();
  const p = spawn(
    process.execPath,
    [
      path.join(__dirname, 'node_modules/wrangler/bin/wrangler.js'),
      'dev',
      '-c',
      path.join(dir, 'next.toml'),
      '-c',
      path.join(dir, 'real.toml'),
      '--ip',
      '127.0.0.1',
      '--port',
      port,
      '--inspector-port',
      inspector,
      '--persist-to',
      path.join(dir, 'state')
    ],
    { cwd: __dirname, env: { ...process.env, WRANGLER_SEND_METRICS: 'false' } }
  );
  let log = '';
  await new Promise((res, rej) => {
    const t = setTimeout(() => rej(new Error(`wrangler dev didn't start:\n${log}`)), 60000);
    const on = (d) => {
      log += d;
      if (log.includes('Ready on')) {
        clearTimeout(t);
        res();
      }
    };
    p.stdout.on('data', on);
    p.stderr.on('data', on);
    p.on('exit', () => rej(new Error(`wrangler dev exited:\n${log}`)));
  });
  const base = `http://127.0.0.1:${port}`;
  const call = async (what, body, ip, cookie) =>
    (await fetch(`${base}/account/${what}`, { method: 'POST', headers: { 'CF-Connecting-IP': ip, ...(cookie && { Cookie: cookie }) }, body: JSON.stringify(body) })).json();
  // the web's Sign in with Discord, through the test site, as `username`
  const signIn = async (id, username, ip) => {
    dc.user = { id, username };
    const s = await call('discord/start', { device: 'Test', web: true }, ip);
    const q = new URL(s.url).searchParams;
    const cb = await fetch(`${base}/auth/discord?${new URLSearchParams({ code: dc.approve(s.url), state: q.get('state') })}`, { headers: { 'CF-Connecting-IP': ip }, redirect: 'manual' });
    const proof = cb.headers.get('Set-Cookie')?.match(/^pf_discord=([\w-]*);/)?.[1];
    return { redirect: q.get('redirect_uri'), location: cb.headers.get('Location'), ...(await call('discord/finish', { flow: s.flow }, ip, proof && `pf_discord=${proof}`)) };
  };
  const sockets = [];
  const join = async (room, token, ip) => {
    const identity = token && (await call('identity', { token, aud: 'ws://next.shittydev.com' }, ip)).identity; // wrangler dev's origin: the route's host
    const c = client(room, { port, ip });
    sockets.push(c);
    await c.send({ t: 'join', name: `n${sockets.length}`, password: 'pw', ...(identity && { identity }) });
    return Promise.race([c.next('welcome'), c.next('error')]);
  };
  const stop = async () => {
    for (const c of sockets) c.ws.close();
    const gone = new Promise((r) => p.once('exit', r));
    p.kill();
    await gone;
    fs.rmSync(dir, { recursive: true, force: true, maxRetries: 5 });
  };
  return { base, call, signIn, join, stop, last: () => sockets.at(-1) };
}

let dc;
test.before(async () => {
  dc = await fakeDiscord();
});
test.after(() => dc?.server.close());

test('wrangler.next.toml: its own Worker and rooms, the real Worker only for accounts, private, free-plan bindings only', () => {
  const toml = fs.readFileSync(path.join(__dirname, 'wrangler.next.toml'), 'utf8');
  assert.match(toml, /^name = "ping-floyd-next"$/m);
  assert.match(toml, /^routes = \[\{ pattern = "next\.shittydev\.com", custom_domain = true \}\]$/m);
  assert.match(toml, /^PRIVATE_SERVER = "1"$/m);
  assert.match(toml, /name = "ACCOUNTS"\nclass_name = "Accounts"\nscript_name = "ping-floyd"/);
  assert.match(toml, /name = "ROOMS"\nclass_name = "Room"\n\n/); // its own rooms: no script_name
  assert.match(toml, /new_sqlite_classes = \["Room"\]/); // SQLite Durable Objects: the free plan's kind
  assert.doesNotMatch(toml, /queues|new_classes|\[\[(kv_namespaces|r2_buckets|d1_databases|analytics_engine|vectorize|hyperdrive|browser|ai)\b|\[(ai|browser|placement|limits)\]/);
});

test('the test site: Discord sign-in through it with no keys there; a listed name joins its rooms, others are refused', async () => {
  const s = await start(dc, 'dev.one');
  try {
    assert.deepStrictEqual(await (await fetch(`${s.base}/account/discord`)).json(), { on: true, private: true });
    const dev = await s.signIn('7000000000000001', 'Dev.One', '10.7.0.1');
    assert.equal(dev.redirect, 'https://next.shittydev.com/auth/discord'); // the test site's own callback (registered with Discord)
    assert.equal(dev.location, '/?discord=1'); // back to the test site's page
    assert.ok(dev.token, JSON.stringify(dev)); // the fake's token exchange checked the same redirect_uri
    const w = await s.join('next-room', dev.token, '10.7.1.1');
    assert.equal(w.t, 'welcome', JSON.stringify(w));
    // someone not on the list: no account, and no room without one
    const out = await s.signIn('7000000000000002', 'outsider', '10.7.0.2');
    assert.deepStrictEqual([out.token, out.code], [undefined, 'privateServer']);
    const e = await s.join('next-room', undefined, '10.7.1.2');
    assert.deepStrictEqual([e.t, e.code], ['error', 'privateServer']);
  } finally {
    await s.stop();
  }
});

test("an invite waiting for someone away (#548) goes through the shared Accounts object as the test site's own", async () => {
  const s = await start(dc, 'dev.one dev.two');
  try {
    const one = await s.signIn('7000000000000011', 'dev.one', '10.7.2.1');
    const two = await s.signIn('7000000000000012', 'dev.two', '10.7.2.2');
    const sub = JSON.parse(Buffer.from((await s.call('identity', { token: two.token, aud: 'ws://next.shittydev.com' }, '10.7.2.2')).identity.split('.').at(-2), 'base64url')).sub;
    const w = await s.join('next-band', one.token, '10.7.3.1');
    assert.equal(w.t, 'welcome', JSON.stringify(w));
    const c = s.last();
    await c.send({ t: 'grant', who: `a:${sub}`, later: true });
    assert.deepStrictEqual(await c.next('grant'), { t: 'grant', who: `a:${sub}` });
    // the site is the Worker's to say, whatever the app sends
    const got = await s.call('invites', { token: two.token, site: 'ping.shittydev.com' }, '10.7.2.2');
    assert.deepStrictEqual(got.invites.map((i) => i.room), ['next-band'], JSON.stringify(got));
  } finally {
    await s.stop();
  }
});

test("with an account server from before #548, an invite says it couldn't be left, and the access stands", async () => {
  const s = await start(dc, 'dev.one', true);
  try {
    const one = await s.signIn('7000000000000011', 'dev.one', '10.7.4.1');
    assert.equal((await s.join('next-old', one.token, '10.7.4.1')).t, 'welcome');
    const c = s.last();
    await c.send({ t: 'grant', who: 'a:someone-away', later: true });
    assert.match((await c.next('grant', 10000)).error, /have access now, but your invite couldn't be left/);
    await c.send({ t: 'admin', do: 'access' });
    assert.ok((await c.next('access', 10000)).grants.some((g) => g.who === 'a:someone-away'));
  } finally {
    await s.stop();
  }
});

test('the test site with no list: nobody joins, even a signed-in account', async () => {
  const s = await start(dc);
  try {
    const any = await s.signIn('7000000000000003', 'anyone', '10.7.0.3'); // the real site is open here: an account is made
    assert.ok(any.token);
    const e = await s.join('next-room', any.token, '10.7.1.3');
    assert.deepStrictEqual([e.t, e.code], ['error', 'privateServer']);
  } finally {
    await s.stop();
  }
});
