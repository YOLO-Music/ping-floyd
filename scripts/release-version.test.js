const test = require('node:test');
const assert = require('node:assert');
const { decide } = require('./release-version');

// a fake repo: package.json's version on disk, before's package.json, the remote's tags, the published releases;
// records every command
function run(env, { ver = '0.2.41', bumped = '0.2.42', before = '{"version":"0.2.40"}', tags = [], releases = [], fail = [], main = 'sha1', fragments = 1, gh = () => '' } = {}) {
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
    if (line.startsWith('gh release view')) {
      if (!releases.includes(args[2])) throw Object.assign(new Error('release not found'), { status: 1 });
      return 'title:\tPing Floyd\n';
    }
    if (cmd === 'gh') return gh(line);
    if (line.startsWith('git ls-remote')) {
      if (!tags.includes(args.at(-1).slice(10))) throw Object.assign(new Error('exit 2'), { status: 2 });
      return 'x\trefs/tags/...\n';
    }
    return '';
  };
  const r = decide({
    env: { GITHUB_SHA: 'sha1', GITHUB_REF: 'refs/heads/main', GITHUB_REF_TYPE: 'branch', GITHUB_REPOSITORY: 'o/r', ...env },
    exec,
    version: () => disk,
    log: (l) => logs.push(l),
    fragments: () => fragments
  });
  return { ...r, calls, logs };
}

const button = { GITHUB_EVENT_NAME: 'workflow_dispatch', BUMP: 'patch' };
const push = { GITHUB_EVENT_NAME: 'push', BUMP: '', AUTHOR: 'Aaron', MESSAGE: 'Merge pull request #1', BEFORE: 'b4' };
const bumps = (c) => c.calls.filter((l) => l.startsWith('npm version')).length;

test('the button bumps, writes the notes, commits, pushes it with its tag and releases the pushed commit', () => {
  const r = run(button);
  assert.deepStrictEqual([r.code, r.tag, r.release, r.sha], [0, 'v0.2.42', true, 'newsha']);
  assert.deepStrictEqual(r.calls, [
    'npm version patch --no-git-tag-version --ignore-scripts',
    'node scripts/changelog.js 0.2.42',
    'git config user.name ping-floyd-release[bot]',
    'git config user.email 369588948+ping-floyd-release[bot]@users.noreply.github.com',
    'git commit -am Release 0.2.42',
    'git tag v0.2.42',
    'git push --atomic origin HEAD:main refs/tags/v0.2.42', // the tag now: main's workflows equal this commit's (v0.10.2's 403)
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

test("never bump twice: the button's own Release push and its tag (re-run after it) don't release", () => {
  for (const MESSAGE of ['Release 0.2.42', 'Release 0.2.42\n', 'Release 10.20.300 \n\n']) {
    const r = run({ ...push, AUTHOR: 'ping-floyd-release[bot]', MESSAGE }, { ver: '0.2.42', before: '{"version":"0.2.41"}' });
    assert.deepStrictEqual([r.code, r.tag, r.release, r.sha], [0, 'v0.2.42', false, 'sha1'], JSON.stringify(MESSAGE));
    assert.deepStrictEqual(r.calls, []); // not even a tag lookup
    assert.strictEqual(r.logs[0], `The Run workflow button's own "${MESSAGE}" push: the run that pushed it releases it.`);
  }
  // its tag push (the same atomic push) skips by who pushed it; a tag a person pushes, even at the bot's commit, releases
  const tagPush = { ...push, GITHUB_REF_TYPE: 'tag', GITHUB_REF_NAME: 'v0.2.42', GITHUB_REF: 'refs/tags/v0.2.42', AUTHOR: 'ping-floyd-release[bot]', MESSAGE: 'Release 0.2.42' };
  const t = run({ ...tagPush, GITHUB_ACTOR: 'ping-floyd-release[bot]' });
  assert.deepStrictEqual([t.code, t.tag, t.release, t.calls, t.logs], [0, 'v0.2.42', false, [], ["The Run workflow button's own v0.2.42 tag: the run that pushed it releases it."]]);
  assert.strictEqual(run({ ...tagPush, GITHUB_ACTOR: 'awgibson' }).release, true);
  assert.strictEqual(run({ ...tagPush, GITHUB_ACTOR: 'ping-floyd-release[bot]', GITHUB_EVENT_NAME: 'workflow_dispatch', BUMP: 'none' }).release, true);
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
  const r = run(auto, { releases: ['v0.2.41'] });
  assert.deepStrictEqual([r.code, r.tag, r.release, r.sha], [0, 'v0.2.42', true, 'newsha']);
  assert.strictEqual(r.calls[0], 'git ls-remote origin refs/heads/main');
  for (const [e, o, why] of [
    [auto, { main: 'sha2', releases: ['v0.2.41'] }, 'main moved on to sha2'],
    [{ ...auto, GITHUB_SHA: 'sha1', AUTO: 'sha0' }, { releases: ['v0.2.41'] }, 'main moved on to sha1'], // dispatched after a newer merge
    [auto, { fragments: 0, releases: ['v0.2.41'] }, 'no changes/ fragments are left'],
    [auto, { tags: ['v0.2.41'] }, "v0.2.41 isn't published yet (re-run its failed jobs first)"] // its tag alone (pushed with the bump) isn't a release
  ]) {
    const s = run(e, o);
    assert.deepStrictEqual([s.code, s.release, s.sha, bumps(s)], [0, false, 'sha1', 0], why);
    assert.strictEqual(s.logs[0], `Automatic release skipped: ${why}.`);
  }
  assert.strictEqual(run(button, { main: 'sha2' }).release, true); // the button doesn't check: its push fails if main moved
});

// a fake GitHub for heal: "Release 0.2.41" on main (parent p0), release runs at p0, their jobs and annotations
function github({ runs, jobs = [], note = 'The job was not acquired by Runner of type hosted even after multiple attempts', issues = '' }) {
  return (line) => {
    if (line.includes('/commits?'))
      return JSON.stringify([
        { commit: { message: 'Merge pull request #9' }, parents: [{ sha: 'x' }] },
        { commit: { message: 'Release 0.2.41' }, parents: [{ sha: 'p0' }] }
      ]);
    if (line.includes('/runs?') && line.includes('head_sha=p0')) return JSON.stringify({ workflow_runs: runs });
    if (line.includes('/jobs?')) return JSON.stringify({ jobs });
    if (line.includes('/annotations')) return JSON.stringify([{ message: note }]);
    if (line.startsWith('gh issue list')) return issues;
    return '';
  };
}

test('an automatic run re-runs the last release run if a job got no runner, else reports it', () => {
  const auto = { ...button, AUTO: 'sha1', GITHUB_REPOSITORY: 'o/r', GITHUB_RUN_ID: '9' };
  const stuck = { id: 7, status: 'completed', conclusion: 'failure', run_attempt: 1, html_url: 'u7' };
  const skipped = { id: 8, status: 'completed', conclusion: 'success', run_attempt: 1, html_url: 'u8' };
  const replaced = { id: 6, status: 'completed', conclusion: 'cancelled', run_attempt: 1, html_url: 'u6' };
  const mac = [
    { id: 1, name: 'version', conclusion: 'success', runner_name: 'r' },
    { id: 2, name: 'build (macos-26)', conclusion: 'cancelled', runner_name: '' },
    { id: 3, name: 'deploy', conclusion: 'skipped', runner_name: null }
  ];
  const reruns = (r) => r.calls.filter((l) => l.startsWith('gh run rerun'));
  const filed = (r) => r.calls.filter((l) => l.startsWith('gh issue'));

  const r = run(auto, { gh: github({ runs: [skipped, stuck], jobs: mac }) });
  assert.deepStrictEqual([r.code, r.release, bumps(r)], [0, false, 0]); // still skips: the re-run publishes v0.2.41
  assert.deepStrictEqual(reruns(r), ['gh run rerun 7 --failed -R o/r']);
  assert.deepStrictEqual(filed(r), []);
  assert.ok(r.calls.includes('gh api repos/o/r/actions/runs/7/attempts/1/jobs?per_page=100'));

  // at most twice: attempt 3 goes to the issue; so does a failure that isn't for want of a runner
  for (const [o, why] of [
    [{ runs: [{ ...stuck, run_attempt: 3 }], jobs: mac }, 'a job got no runner, re-run twice already'],
    [{ runs: [stuck], jobs: mac, note: 'Process completed with exit code 1.' }, 'it failure'],
    [{ runs: [stuck], jobs: [mac[0], { ...mac[1], conclusion: 'failure', runner_name: 'r' }] }, 'it failure']
  ]) {
    const s = run(auto, { gh: github({ ...o, issues: '42\n' }) });
    assert.deepStrictEqual(reruns(s), [], why);
    assert.strictEqual(s.logs[1], `::warning::v0.2.41's release run needs a person (${why}): u7`);
    assert.match(filed(s).at(-1), /^gh issue comment 42 -R o\/r --body \*\*Release v0\.2\.41 is stuck\*\*/);
  }

  // a run still going (a re-run waiting or by hand), the current run, a replaced run with no build: nothing to do
  const going = run(auto, { gh: github({ runs: [{ ...stuck, status: 'queued' }], jobs: mac }) });
  assert.deepStrictEqual([reruns(going), filed(going), going.logs[1]], [[], [], 'Its release run is still going (u7).']);
  // no run found (the current run and a replaced one skipped) goes to the issue too: never a silent skip
  const none = run(auto, { gh: github({ runs: [{ ...stuck, id: 9 }, replaced], jobs: [mac[0]] }) });
  assert.deepStrictEqual(reruns(none), []);
  assert.strictEqual(none.logs[1], "::warning::v0.2.41's release run needs a person (no release run found for its parent p0): ");
  assert.strictEqual(filed(none).at(-1).split(' ')[2], 'create');
  // a re-run that a newer automatic run replaced while it waited (it never started) is re-run again, up to the limit
  const again = run(auto, { gh: github({ runs: [{ ...stuck, conclusion: 'cancelled', run_attempt: 2 }], jobs: [mac[0]] }) });
  assert.deepStrictEqual(reruns(again), ['gh run rerun 7 --failed -R o/r']);
  const waited = run(auto, { gh: github({ runs: [{ ...stuck, run_attempt: 2 }], jobs: mac, note: "Canceling since a higher priority waiting request for 'release' exists" }) });
  assert.deepStrictEqual(reruns(waited), ['gh run rerun 7 --failed -R o/r']);

  // the release is there or the skip is for another reason: heal doesn't ask GitHub
  assert.ok(!run(auto, { releases: ['v0.2.41'], main: 'sha2', gh: () => assert.fail('asked') }).calls.some((l) => l.startsWith('gh')));
  // a GitHub error never fails the version job
  const err = run(auto, { gh: () => 'not json' });
  assert.match(err.logs[1], /^::warning::Couldn't check v0\.2\.41's release run: /);
});
