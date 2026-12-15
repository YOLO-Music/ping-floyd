// A private room server (#603): with ROOM_CREATORS set, only owners and creators make new rooms; anyone else is refused
// and leaves nothing stored, and existing rooms still take the password. With it unset (every other server test,
// room.test.js and parity.test.js among them) anyone makes rooms, as before. Made-up names only.
const test = require('node:test');
const assert = require('node:assert');
const fs = require('fs');
const os = require('os');
const path = require('path');
const { DatabaseSync } = require('node:sqlite');
const { unstable_dev } = require('wrangler');
const { client } = require('./test-client');
const fakeDiscord = require('../scripts/fake-discord.js');

test('ROOM_CREATORS: owners and creators make rooms, others are refused with nothing stored; owners manage roles, never the last owner', async () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'pf-creators-'));
  const dc = await fakeDiscord();
  dc.user = { id: '111122223333444455', username: 'dee.dev' }; // made up
  const discordVars = {
    DISCORD_CLIENT_ID: 'dcid',
    DISCORD_CLIENT_SECRET: 'dsecret',
    DISCORD_AUTH: `${dc.url}/oauth2/authorize`,
    DISCORD_API: `${dc.url}/api`,
    DISCORD_REDIRECT: 'http://127.0.0.1/auth/discord'
  };
  const start = (owners) =>
    unstable_dev('worker.ts', {
      config: 'wrangler.toml',
      ip: '127.0.0.1',
      persistTo: dir,
      logLevel: 'error',
      vars: { ROOM_CREATORS: owners, JOIN_LIMIT: '100', ...discordVars },
      experimental: { disableExperimentalWarning: true }
    });
  let w = await start(' Boss , other-dev, discord:111122223333444455'); // case and spaces don't matter; other-dev has no account
  const call = (what, body, ip) =>
    fetch(`http://127.0.0.1:${w.port}/account/${what}`, { method: 'POST', headers: { 'CF-Connecting-IP': ip }, body: JSON.stringify(body) }).then(async (r) => ({
      status: r.status,
      ...(await r.json())
    }));
  const aud = 'ws://ping.shittydev.com'; // the room's own origin as wrangler dev hands it (room.test.js's #541 case)
  const ips = { boss: '10.0.7.1', amy: '10.0.7.2', cal: '10.0.7.3' };
  const account = async (user) => {
    const { token } = await call('signup', { user, password: 'correct horse' }, ips[user]);
    return { token, identity: (await call('identity', { token, aud }, ips[user])).identity };
  };
  // Sign in with Discord as the desktop app does (accounts.test.js viaDiscord): start, Discord approves, the 6-digit code
  const discordAccount = async (ip) => {
    const s = await call('discord/start', { device: 'Test app' }, ip);
    const u = new URL(s.url);
    const back = new URLSearchParams({ code: dc.approve(s.url), state: u.searchParams.get('state') });
    const page = await (await fetch(`http://127.0.0.1:${w.port}/auth/discord?${back}`, { headers: { 'CF-Connecting-IP': ip } })).text();
    const code = page
      .match(/code in Ping Floyd: (\d{3}) (\d{3})/)
      .slice(1)
      .join('');
    const { token } = await call('discord/finish', { flow: s.flow, code }, ip);
    return { token, identity: (await call('identity', { token, aud }, ip)).identity };
  };
  const set = (who, body) => call('creators', { token: who.token, ...body }, '10.0.7.9');
  // the first message a join gets: welcome or error
  const join = async (room, name, identity) => {
    const c = client(room, { port: w.port });
    await c.send({ t: 'join', name, password: 'pw', ...(identity && { identity }) });
    const m = await Promise.race([c.next('welcome'), c.next('error')]);
    c.ws.close();
    return m;
  };
  try {
    const boss = await account('boss');
    const amy = await account('amy');
    const cal = await account('cal');

    const refused = await join('r-guest', 'guest'); // signed out
    assert.equal(refused.t, 'error');
    assert.equal(refused.why, 'invite-only');
    assert.match(refused.msg, /^Rooms on this server are invite-only\. .*Host in the app \(desktop\)\. .*ask a developer/);
    assert.equal((await join('r-amy', 'amy', amy.identity)).why, 'invite-only'); // signed in, not on the list
    assert.equal((await join('r-junk', 'junk', 'a.b')).why, 'invite-only');

    assert.equal((await join('r-boss', 'boss', boss.identity)).t, 'welcome'); // a ROOM_CREATORS owner
    assert.equal((await join('r-boss', 'stranger')).t, 'welcome'); // an existing room: the password, signed out, not listed

    // a discord: entry: no owner until that Discord account signs in; a password account with its Discord name isn't one
    const dee = await account('dee.dev');
    assert.equal((await join('r-dee', 'dee', dee.identity)).why, 'invite-only');
    assert.deepEqual((await call('devices', { token: boss.token }, ips.boss)).creators, [{ user: 'boss', role: 'owner', fixed: true }]);
    const deeDiscord = await discordAccount('10.0.7.5');
    assert.equal((await join('r-dee-2', 'dee', deeDiscord.identity)).t, 'welcome'); // an owner from the first sign-in
    const fixed = (await call('devices', { token: deeDiscord.token }, '10.0.7.5')).creators;
    assert.deepEqual(
      fixed.map((c) => c.fixed),
      [true, true]
    );
    assert.ok(fixed.some((c) => c.user.startsWith('dee.dev-'))); // dee.dev was taken: a suffix

    // only an owner sees and changes the list
    assert.equal((await set(amy, { set: 'amy' })).status, 403);
    assert.equal((await call('devices', { token: amy.token }, ips.amy)).creators, undefined);
    assert.equal((await set(boss, { set: 'nobody-here' })).status, 404);
    assert.equal((await set(boss, { remove: 'boss' })).status, 400); // set on the server: not here
    assert.deepEqual((await set(boss, { set: ' AMY ' })).creators.slice(2), [{ user: 'amy', role: 'creator' }]);
    assert.equal((await call('devices', { token: boss.token }, ips.boss)).creators.length, 3);
    assert.equal((await join('r-amy-2', 'amy', amy.identity)).t, 'welcome'); // a creator makes rooms
    assert.equal((await set(amy, { set: 'cal' })).status, 403); // but can't add anyone
    assert.equal((await set(boss, { remove: 'amy' })).creators.length, 2);
    assert.equal((await join('r-amy-3', 'amy', amy.identity)).why, 'invite-only'); // removed: at once, same identity
    assert.equal((await join('r-amy-2', 'amy', amy.identity)).t, 'welcome'); // her room stays hers to join

    // an owner made in the app adds others
    await set(boss, { set: 'amy', role: 'owner' });
    assert.equal((await set(amy, { set: 'cal' })).status, 200);
    assert.equal((await join('r-cal', 'cal', cal.identity)).t, 'welcome');

    // the secret is only the starting set: changed to a name with no account, amy is the last owner and stays one
    await w.stop();
    w = await start('someone-new');
    assert.equal((await join('r-boss-2', 'boss', boss.identity)).why, 'invite-only'); // no longer an owner
    assert.equal((await set(amy, { set: 'amy', role: 'creator' })).error, 'Keep at least one owner.');
    assert.equal((await set(amy, { remove: 'amy' })).error, 'Keep at least one owner.');
    await set(amy, { set: 'cal', role: 'owner' });
    assert.equal((await set(amy, { remove: 'amy' })).status, 200); // another owner left: fine
    assert.equal((await set(amy, { set: 'amy' })).status, 403);
  } finally {
    await w.stop();
    dc.server.close();
  }
  // refused names left no tables: only r-boss, r-dee-2, r-amy-2 and r-cal (and the server's own quota!) have any
  const rooms = path.join(dir, 'v3/do/ping-floyd-Room');
  let made = 0;
  for (const f of fs.readdirSync(rooms).filter((f) => f.endsWith('.sqlite'))) {
    const db = new DatabaseSync(path.join(rooms, f));
    const name = db.prepare("SELECT name FROM sqlite_master WHERE name = '__miniflare_do_name'").get() && db.prepare('SELECT * FROM __miniflare_do_name').get();
    const n = db
      .prepare("SELECT COUNT(*) AS n FROM sqlite_master WHERE type = 'table' AND name NOT LIKE '\\_\\_miniflare%' ESCAPE '\\' AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' AND name != '_cf_ALARM'")
      .get().n;
    db.close();
    if (n && !JSON.stringify(name ?? '').includes('!')) made++; // quota!, registry!: the server's own
  }
  fs.rmSync(dir, { recursive: true, force: true });
  assert.equal(made, 4);
});
