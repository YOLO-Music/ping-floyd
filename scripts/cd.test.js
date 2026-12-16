const test = require('node:test');
const assert = require('node:assert');
const { plan, changed, prs, health, issue, DEPLOYED } = require('./cd');

const SHA = 'a'.repeat(40);
const head = { author: 'Aaron', message: 'Merge pull request #9 from x/y\n\nThing' };
const P = (env, o = {}) => plan({ env: { CONCLUSION: 'success', ...env }, sha: SHA, main: SHA, fragments: ['a.md'], head, ...o });

test('plan: green main with fragments deploys and releases a patch; without fragments it only deploys', () => {
  assert.deepStrictEqual([P({}).deploy, P({}).release], [true, true]);
  const r = P({}, { fragments: [] });
  assert.deepStrictEqual([r.deploy, r.release], [true, false]);
  assert.match(r.why[1], /no changes\/ fragments/);
});

test("plan: a red or cancelled CI, a newer main, or the release App's own commit do nothing", () => {
  for (const c of ['failure', 'cancelled', '']) assert.deepStrictEqual([P({ CONCLUSION: c }).deploy, P({ CONCLUSION: c }).release], [false, false], c);
  assert.match(P({ CONCLUSION: 'failure' }).why[0], /until main is green/);
  const moved = P({}, { main: 'b'.repeat(40) });
  assert.deepStrictEqual([moved.deploy, moved.release], [false, false]);
  assert.match(moved.why[0], /main moved on to bbbbbbb/);
  const bot = P({}, { head: { author: 'ping-floyd-release[bot]', message: 'Release 0.4.3\n' } });
  assert.deepStrictEqual([bot.deploy, bot.release], [false, false]);
  // someone else's "Release" commit, or the bot's other commits, are ordinary pushes
  assert.ok(P({}, { head: { author: 'Aaron', message: 'Release 0.4.3' } }).release);
  assert.ok(P({}, { head: { author: 'ping-floyd-release[bot]', message: 'Release notes tweak' } }).release);
});

test('plan: AUTO_RELEASE=off pauses releases, not deploys; a dry run only says what it would do', () => {
  const off = P({ AUTO_RELEASE: 'off' });
  assert.deepStrictEqual([off.deploy, off.release], [true, false]);
  assert.match(off.why[1], /paused \(repo variable AUTO_RELEASE=off\)/);
  const dry = P({ DRY_RUN: 'true' });
  assert.deepStrictEqual([dry.deploy, dry.release], [false, false]);
  assert.deepStrictEqual(dry.why.slice(1), P({}).why);
});

// git: answers by the first argument; ancestor: is ref in live's history
const G =
  ({ ancestor = false, files = '', fail = false } = {}) =>
  (args, ok) => {
    if (fail) throw new Error('bad object');
    if (ok) return ancestor;
    return files;
  };

test('changed: a manual deploy always, an unknown live build deploys, a live build that has ref skips', () => {
  assert.ok(changed({ live: 'abc1234', ref: '', cd: true, git: G({ ancestor: true }) }).deploy);
  assert.ok(changed({ live: '', ref: SHA, cd: true, git: G() }).deploy);
  assert.ok(changed({ live: 'abc1234', ref: SHA, cd: true, git: G({ fail: true }) }).deploy);
  const has = changed({ live: 'abc1234', ref: SHA, cd: false, git: G({ ancestor: true }) }); // a release older than a CD deploy
  assert.deepStrictEqual([has.deploy, /already has aaaaaaa/.test(has.why)], [false, true]);
});

test('changed: CD deploys only when the server or the web app changed; a release always deploys a change', () => {
  const docs = 'README.md\ndesktop/main.js\ntest/x.test.js\nchanges/a.md\n.github/workflows/ci.yml\nnative/engine/pf-host.cpp\nscripts/cd.js\n';
  assert.strictEqual(changed({ live: 'abc1234', ref: SHA, cd: true, git: G({ files: docs }) }).deploy, false);
  assert.strictEqual(changed({ live: 'abc1234', ref: SHA, cd: false, git: G({ files: docs }) }).deploy, true);
  for (const f of [
    'server/worker.ts',
    'renderer/app.js',
    'shared/rules.ts',
    'build/renderer.js',
    'build/rules.js',
    'vite.config.mjs',
    'package.json',
    'package-lock.json',
    'server/package-lock.json',
    'scripts/stamp-build.js'
  ])
    assert.ok(changed({ live: 'abc1234', ref: SHA, cd: true, git: G({ files: docs + f }) }).deploy, f);
  for (const f of ['build/desktop.js', 'serverless.md', 'renderers/x']) assert.ok(!DEPLOYED.test(f), f);
});

test('prs: merged PRs oldest first', () => {
  assert.strictEqual(prs('Merge pull request #12 from a/b\nMerge branch main\nMerge pull request #9 from c/d\n'), '#9 #12');
  assert.strictEqual(prs(''), '');
});

// a fake server: page, update and ws answers taken in turn (the last repeats)
async function H({ page = [[200, '<meta name="build" content="abc1234">']], update = [[302, 'https://github.com/o/r/releases/latest/download/latest.yml']], ws = ['welcome'] } = {}) {
  const logs = [],
    slept = [],
    urls = [];
  const take = (l) => (l.length > 1 ? l.shift() : l[0]);
  const fetch = async (url) => {
    urls.push(url);
    const [status, x] = take(url.endsWith('/latest.yml') ? update : page);
    return { status, text: async () => x, headers: { get: () => x } };
  };
  class WebSocket {
    constructor(url) {
      urls.push(url);
      const a = take(ws);
      setImmediate(() => {
        this.onopen();
        if (a === 'silent') return;
        if (a === 'close') return this.onclose({ code: 1006 });
        this.onmessage({ data: 'pong' });
        this.onmessage({ data: JSON.stringify(typeof a === 'string' ? { t: a } : a) });
      });
    }
    send(m) {
      assert.strictEqual(JSON.parse(m).t, 'join');
    }
    close() {}
  }
  const code = await health({ fetch, WebSocket, base: 'https://ping-floyd.sub.workers.dev', build: 'abc1234', sleep: async (ms) => slept.push(ms), log: (l) => logs.push(l), tries: 3 });
  return { code, logs, slept, urls };
}

test('health: passes on this build, the update redirect and a welcome (or a private server refusal)', async () => {
  const r = await H();
  assert.strictEqual(r.code, 0);
  assert.strictEqual(r.logs.length, 3);
  assert.ok(r.logs.every((l) => l.startsWith('PASS')));
  assert.match(r.urls.at(-1), /^wss:\/\/ping-floyd\.sub\.workers\.dev\/room\/ci-health-[a-f0-9]{8}$/);
  assert.strictEqual((await H({ ws: [{ t: 'error', code: 'privateServer', msg: 'This server is private.' }] })).code, 0);
});

test('health: retries while a deploy spreads, then fails on an old build, a bad feed or a refused join', async () => {
  const late = await H({
    page: [
      [200, '<meta name="build" content="old0000">'],
      [200, '<meta name="build" content="abc1234">']
    ]
  });
  assert.deepStrictEqual([late.code, late.slept.length], [0, 1]);
  const old = await H({ page: [[200, '<meta name="build" content="old0000">']] });
  assert.deepStrictEqual([old.code, old.slept.length], [1, 2]);
  assert.match(old.logs[0], /^::error::FAIL {2}the app page is build abc1234: it is build old0000/);
  assert.match((await H({ page: [[403, 'challenge']] })).logs[0], /HTTP 403/);
  assert.strictEqual((await H({ update: [[404, '']] })).code, 1);
  assert.strictEqual((await H({ update: [[302, 'https://evil.example/x']] })).code, 1);
  assert.match((await H({ ws: [{ t: 'error', msg: 'You are banned from this room.' }] })).logs[2], /refused: You are banned/);
  assert.match((await H({ ws: ['close'] })).logs[2], /closed \(1006\) before a welcome/);
});

test('issue: comments on the open release-failure issue, else opens one', () => {
  const calls = [];
  const exec = (open) => (cmd, args) => {
    calls.push(args.slice(0, 2).join(' '));
    if (args[0] === 'label') throw new Error('exists');
    return args[1] === 'list' ? open : '';
  };
  assert.strictEqual(issue({ exec: exec('42\n'), repo: 'o/r', title: 'T', body: 'B' }), '42');
  assert.deepStrictEqual(calls.splice(0), ['label create', 'issue list', 'issue comment']);
  issue({ exec: exec(''), repo: 'o/r', title: 'T', body: 'B' });
  assert.deepStrictEqual(calls, ['label create', 'issue list', 'issue create']);
});
