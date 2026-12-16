const test = require('node:test');
const assert = require('node:assert');
const { decide } = require('./release-version');

// a fake repo: package.json's version on disk, before's package.json, the remote's tags; records every command
function run(env, { ver = '0.2.41', bumped = '0.2.42', before = '{"version":"0.2.40"}', tags = [], fail = [], main = 'sha1', fragments = 1 } = {}) {
  const calls = [],
    logs = [];
  let disk = ver;
  const exec = (cmd, args) => {
    const line = [cmd.endsWith('node') || cmd === process.execPath ? 'node' : cmd, ...args].join(' ');
    calls.push(line);
    if (fail.some((f) => line.startsWith(f))) throw Object.assign(new Error(`failed: ${line}`), { status: 128 });
    if (line.startsWith('npm version')) disk = bumped;
    if (line === 'git rev-parse HEAD') return 'newsha\n';
    if (line.startsWith('git ls-remote origin refs/heads/main')) return `${main}\trefs/heads/main\n`;
    if (line.startsWith('git show')) {
      if (before === null) throw new Error('no such commit');
      return before;
    }
    if (line.startsWith('git ls-remote')) {
      if (!tags.includes(args.at(-1).slice(10))) throw Object.assign(new Error('exit 2'), { status: 2 });
      return 'x\trefs/tags/...\n';
    }
    return '';
  };
  const r = decide({ env: { GITHUB_SHA: 'sha1', GITHUB_REF: 'refs/heads/main', GITHUB_REF_TYPE: 'branch', ...env }, exec, version: () => disk, log: (l) => logs.push(l), fragments: () => fragments });
  return { ...r, calls, logs };
}

const button = { GITHUB_EVENT_NAME: 'workflow_dispatch', BUMP: 'patch' };
const push = { GITHUB_EVENT_NAME: 'push', BUMP: '', AUTHOR: 'Aaron', MESSAGE: 'Merge pull request #1', BEFORE: 'b4' };
const bumps = (c) => c.calls.filter((l) => l.startsWith('npm version')).length;

test('the button bumps, writes the notes, commits, pushes and releases the pushed commit', () => {
  const r = run(button);
  assert.deepStrictEqual([r.code, r.tag, r.release, r.sha], [0, 'v0.2.42', true, 'newsha']);
  assert.deepStrictEqual(r.calls, [
    'npm version patch --no-git-tag-version --ignore-scripts',
    'node scripts/changelog.js 0.2.42',
    'git config user.name ping-floyd-release[bot]',
    'git config user.email 369588948+ping-floyd-release[bot]@users.noreply.github.com',
    'git commit -am Release 0.2.42',
    'git push origin HEAD:main',
    'git rev-parse HEAD'
  ]);
});

test('the button: only from main; nothing to release or a failed push stops it before outputs', () => {
  const r = run({ ...button, GITHUB_REF: 'refs/heads/integ66' });
  assert.deepStrictEqual([r.code, r.calls, r.logs], [1, [], ['::error::Release from main only.']]);
  assert.throws(() => run(button, { fail: ['node scripts/changelog.js'] }), /changelog/); // the step fails, no push
  const p = run(button, { fail: ['git push'] });
  assert.strictEqual(p.code, 1);
  assert.match(p.logs[0], /^::error::Couldn't push "Release 0\.2\.42" to main\. If main moved/);
  assert.match(p.logs[0], /ping-floyd-release GitHub App/);
  assert.ok(!p.calls.includes('git rev-parse HEAD'));
});

test('a pushed tag releases that tag at this commit, bumping nothing', () => {
  const r = run({ GITHUB_EVENT_NAME: 'push', GITHUB_REF_TYPE: 'tag', GITHUB_REF_NAME: 'v0.2.30', GITHUB_REF: 'refs/tags/v0.2.30' });
  assert.deepStrictEqual([r.code, r.tag, r.release, r.sha, r.calls], [0, 'v0.2.30', true, 'sha1', []]);
});

test("never bump twice: the button's own Release push (re-run after it) doesn't release", () => {
  for (const MESSAGE of ['Release 0.2.42', 'Release 0.2.42\n', 'Release 10.20.300 \n\n']) {
    const r = run({ ...push, AUTHOR: 'ping-floyd-release[bot]', MESSAGE }, { ver: '0.2.42', before: '{"version":"0.2.41"}' });
    assert.deepStrictEqual([r.code, r.tag, r.release, r.sha], [0, 'v0.2.42', false, 'sha1'], JSON.stringify(MESSAGE));
    assert.deepStrictEqual(r.calls, []); // not even a tag lookup
    assert.strictEqual(r.logs[0], `The Run workflow button's own "${MESSAGE}" push: the run that pushed it releases it.`);
  }
  // not the bot's own message: the version check decides
  for (const [AUTHOR, MESSAGE] of [
    ['ping-floyd-release[bot]', 'Release 0.2.42 and more'],
    ['ping-floyd-release[bot]', 'Release v0.2.42'],
    ['github-actions[bot]', 'Release 0.2.42'], // another bot's
    ['Aaron', 'Merge pull request #472 from YOLO-Music/release-0.4.2'], // a release PR's merge: releases
    ['Aaron', 'Release 0.2.42']
  ]) {
    const r = run({ ...push, AUTHOR, MESSAGE }, { ver: '0.2.42', before: '{"version":"0.2.41"}' });
    assert.strictEqual(r.release, true, `${AUTHOR}: ${MESSAGE}`);
  }
});

test('a push releases only when it changed the version to one without a tag', () => {
  const cases = [
    // [before's package.json (null: unreadable), tags, release]
    ['{"version":"0.2.40"}', [], true], // a release PR merged
    ['{"version":"0.2.40"}', ['v0.2.41'], false], // already released
    ['{"version":"0.2.41"}', [], false], // version unchanged: after a failed button run a later PR never releases
    [null, [], true], // force push: the tag alone decides
    [null, ['v0.2.41'], false],
    ['not json', [], true],
    ['{"name":"x"}', [], true] // no version before ("undefined")
  ];
  for (const [before, tags, release] of cases) {
    const r = run(push, { before, tags });
    assert.deepStrictEqual([r.code, r.tag, r.release, r.sha], [0, 'v0.2.41', release, 'sha1'], `${before} ${tags}`);
    assert.strictEqual(bumps(r), 0);
  }
  const r = run(push, { before: '{"version":"0.2.41"}' });
  assert.ok(!r.calls.some((l) => l.startsWith('git ls-remote')), 'unchanged version: no tag lookup');
  assert.deepStrictEqual(run(push).calls.slice(0, 2), ['git fetch -q --depth=1 origin b4', 'git show b4:package.json']);
  // a failed fetch counts as unreadable; a failed ls-remote (any exit, as the old shell's `!`) counts as no tag
  assert.strictEqual(run(push, { fail: ['git fetch'], tags: ['v0.2.41'] }).release, false);
  assert.strictEqual(run(push, { fail: ['git ls-remote'], tags: ['v0.2.41'] }).release, true);
  assert.strictEqual(run(push, { fail: ['git ls-remote'] }).release, true);
});

test('Run workflow with none only builds from a branch, releases from a tag', () => {
  const r = run({ GITHUB_EVENT_NAME: 'workflow_dispatch', BUMP: 'none' });
  assert.deepStrictEqual([r.code, r.tag, r.release, r.sha, r.calls], [0, 'v0.2.41', false, 'sha1', []]);
  // none started from a tag releases that tag, as before (the old shell's tag branch took any event)
  const t = run({ GITHUB_EVENT_NAME: 'workflow_dispatch', BUMP: 'none', GITHUB_REF_TYPE: 'tag', GITHUB_REF_NAME: 'v0.2.30', GITHUB_REF: 'refs/tags/v0.2.30' });
  assert.deepStrictEqual([t.code, t.tag, t.release, t.sha, t.calls], [0, 'v0.2.30', true, 'sha1', []]);
});

test("cd.yml's automatic run releases like the button, unless main moved on or the fragments are gone", () => {
  const auto = { ...button, AUTO: 'sha1' };
  const r = run(auto, { tags: ['v0.2.41'] });
  assert.deepStrictEqual([r.code, r.tag, r.release, r.sha], [0, 'v0.2.42', true, 'newsha']);
  assert.strictEqual(r.calls[0], 'git ls-remote origin refs/heads/main');
  for (const [e, o, why] of [
    [auto, { main: 'sha2', tags: ['v0.2.41'] }, 'main moved on to sha2'],
    [{ ...auto, GITHUB_SHA: 'sha1', AUTO: 'sha0' }, { tags: ['v0.2.41'] }, 'main moved on to sha1'], // dispatched after a newer merge
    [auto, { fragments: 0, tags: ['v0.2.41'] }, 'no changes/ fragments are left'],
    [auto, {}, "v0.2.41 isn't published yet (re-run its failed jobs first)"]
  ]) {
    const s = run(e, o);
    assert.deepStrictEqual([s.code, s.release, s.sha, bumps(s)], [0, false, 'sha1', 0], why);
    assert.deepStrictEqual(s.logs, [`Automatic release skipped: ${why}.`]);
  }
  assert.strictEqual(run(button, { main: 'sha2' }).release, true); // the button doesn't check: its push fails if main moved
});
