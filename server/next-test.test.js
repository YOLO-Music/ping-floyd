// The Next test site's Worker (wrangler.next.toml): its own rooms and accounts, private always. It runs in a local
// `wrangler dev` with a fake Discord. Checks: Sign in with Discord through the test site's own callback (the token
// exchange uses that same redirect_uri), a listed Discord name joins its rooms, an unlisted one is refused, and with no
// list at all nobody gets in. And next-test.yml's deploy step: no deploy with a secret missing, no secrets file left.
const test = require('node:test');
const assert = require('node:assert');
const fs = require('fs');
const os = require('os');
const path = require('path');
const net = require('net');
const { spawn, spawnSync } = require('child_process');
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

// the test site on wrangler dev; allowed: its ALLOWED_DISCORD (undefined: none)
async function start(dc, allowed) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'pf-next-'));
  const vars = { DISCORD_CLIENT_ID: 'dcid', DISCORD_CLIENT_SECRET: 'dsecret', DISCORD_AUTH: `${dc.url}/oauth2/authorize`, DISCORD_API: `${dc.url}/api`, ...(allowed && { ALLOWED_DISCORD: allowed }) };
  const toml = fs
    .readFileSync(path.join(__dirname, 'wrangler.next.toml'), 'utf8')
    .replace('main = "worker.ts"', `main = "${slash(path.join(__dirname, 'worker.ts'))}"`)
    .replace('directory = "../apps/web/dist"', `directory = "${slash(path.join(__dirname, '../out/renderer'))}"`) // in git (.assetsignore): no web build needed
    .replace(
      '[vars]\n',
      () =>
        `[vars]\n${Object.entries(vars)
          .map(([k, v]) => `${k} = ${JSON.stringify(v)}\n`)
          .join('')}`
    );
  fs.writeFileSync(path.join(dir, 'next.toml'), toml);
  const port = await freePort(),
    inspector = await freePort();
  const p = spawn(
    process.execPath,
    [
      path.join(__dirname, 'node_modules/wrangler/bin/wrangler.js'),
      'dev',
      '-c',
      path.join(dir, 'next.toml'),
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

test('wrangler.next.toml: its own Worker, rooms and accounts, private, free-plan bindings only', () => {
  const toml = fs.readFileSync(path.join(__dirname, 'wrangler.next.toml'), 'utf8');
  assert.match(toml, /^name = "ping-floyd-next"$/m);
  assert.match(toml, /^routes = \[\{ pattern = "next\.shittydev\.com", custom_domain = true \}\]$/m);
  assert.match(toml, /^PRIVATE_SERVER = "1"$/m);
  assert.doesNotMatch(toml, /^script_name|^ACCOUNTS_WORKER/m); // nothing of the real Worker's
  assert.match(toml, /new_sqlite_classes = \["Room"\]/); // SQLite Durable Objects: the free plan's kind
  assert.match(toml, /^tag = "v2"\nnew_sqlite_classes = \["Accounts"\]$/m);
  assert.doesNotMatch(toml, /queues|new_classes|\[\[(kv_namespaces|r2_buckets|d1_databases|analytics_engine|vectorize|hyperdrive|browser|ai)\b|\[(ai|browser|placement|limits)\]/);
});

// next-test.yml's deploy step, run as GitHub runs it (bash -e) with npm and npx stubbed: nothing leaves this computer
test('next-test.yml: a missing secret stops the deploy by name; the secrets file goes even when the deploy fails', { skip: process.platform === 'win32' }, () => {
  const yml = fs.readFileSync(path.join(__dirname, '../.github/workflows/next-test.yml'), 'utf8');
  const script = yml
    .split('- name: Deploy ping-floyd-next')[1]
    .match(/run: \|\n((?: {10}.*\n)+)/)[1]
    .replace(/^ {10}/gm, '');
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'pf-next-ci-'));
  fs.writeFileSync(path.join(dir, 'npm'), '#!/bin/sh\n', { mode: 0o755 });
  fs.writeFileSync(path.join(dir, 'npx'), '#!/bin/sh\ncp "$RUNNER_TEMP/secrets.json" "$RUNNER_TEMP/seen.json"\nexit 1\n', { mode: 0o755 }); // a deploy that fails
  const all = { DISCORD_CLIENT_ID: 'id-value', DISCORD_CLIENT_SECRET: 'secret-value', ALLOWED_DISCORD: 'name-value' };
  const run = (env) =>
    spawnSync('bash', ['-e', '-c', script], { cwd: __dirname, env: { PATH: `${dir}:${path.dirname(process.execPath)}:${process.env.PATH}`, RUNNER_TEMP: dir, ...env }, encoding: 'utf8' });
  const seen = path.join(dir, 'seen.json');
  try {
    for (const [name, secret] of [
      ['DISCORD_CLIENT_ID', 'NEXT_DISCORD_CLIENT_ID'],
      ['DISCORD_CLIENT_SECRET', 'NEXT_DISCORD_CLIENT_SECRET'],
      ['ALLOWED_DISCORD', 'ALLOWED_DISCORD']
    ]) {
      const r = run({ ...all, [name]: '' });
      assert.equal(r.status, 1);
      assert.match(r.stdout, new RegExp(`::error::The ${secret} repo secret is empty`));
      assert.doesNotMatch(r.stdout + r.stderr, /-value/);
      assert.ok(!fs.existsSync(seen), 'deployed');
    }
    assert.equal(run(all).status, 1);
    assert.deepStrictEqual(JSON.parse(fs.readFileSync(seen, 'utf8')), all);
    assert.ok(!fs.existsSync(path.join(dir, 'secrets.json')));
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test('the test site: Discord sign-in through it with its own keys and accounts; a listed name joins its rooms, others are refused', async () => {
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

test("an invite waiting for someone away (#548) is kept as the test site's own", async () => {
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
    assert.deepStrictEqual(
      got.invites.map((i) => i.room),
      ['next-band'],
      JSON.stringify(got)
    );
  } finally {
    await s.stop();
  }
});

test('the test site with no list (unset, or "," as deploy.yml writes an empty one): nobody gets an account or a room', async () => {
  for (const allowed of [undefined, ',']) {
    const s = await start(dc, allowed);
    try {
      const any = await s.signIn('7000000000000003', 'anyone', '10.7.0.3');
      assert.deepStrictEqual([any.token, any.code], [undefined, 'privateServer']);
      const e = await s.join('next-room', undefined, '10.7.1.3');
      assert.deepStrictEqual([e.t, e.code], ['error', 'privateServer']);
    } finally {
      await s.stop();
    }
  }
});
