// The release dashboard's pure helpers (renderer/status-lib.ts): versions, times, fragments, runs and the call budget.
const test = require('node:test');
const assert = require('node:assert');
const { versionOf, liveState, headline, ago, took, metaOf, fragmentOf, quiet, jobName, allowance } = require('../renderer/status-lib.ts');

test('liveState: the web version against the latest release tag', () => {
  assert.deepEqual(versionOf('v0.2.40'), [0, 2, 40]);
  assert.equal(versionOf('dev'), null);
  assert.equal(liveState('0.2.40', 'v0.2.40'), 'live');
  assert.equal(liveState('0.2.9', 'v0.2.10'), 'deploying'); // numbers, not text
  assert.equal(liveState('0.2.40', 'v0.3.0'), 'deploying');
  assert.equal(liveState('0.2.41', 'v0.2.40'), 'ahead');
  assert.equal(liveState('dev', 'v0.2.40'), 'unknown');
  assert.equal(liveState('0.2.40', undefined), 'unknown');
});

test('headline: release.yml deploys, then publishes the release', () => {
  assert.equal(headline('0.2.40', 'v0.2.40', false), 'live');
  assert.equal(headline('0.2.40', 'v0.2.40', true), 'deploying'); // a Release run building or deploying 0.2.41
  assert.equal(headline('0.2.41', 'v0.2.40', true), 'publishing'); // deployed, the release not out yet
  assert.equal(headline('0.2.41', 'v0.2.40', false), 'ahead'); // a manual deploy of something newer
  assert.equal(headline('0.2.39', 'v0.2.40', false), 'deploying'); // the release newer than the web
  assert.equal(headline('dev', 'v0.2.40', true), 'unknown');
});

test('ago and took: short times', () => {
  const now = Date.parse('2026-12-14T12:00:00Z');
  assert.equal(ago('2026-12-14T11:59:30Z', now), 'just now');
  assert.equal(ago('2026-12-14T11:55:00Z', now), '5 min ago');
  assert.equal(ago('2026-12-14T09:30:00Z', now), '2 h ago');
  assert.equal(ago('2026-12-11T12:00:00Z', now), '3 d ago');
  assert.equal(ago('2026-12-14T12:00:05Z', now), 'just now'); // a clock a little ahead
  assert.equal(ago('junk', now), '');
  assert.equal(took('2026-12-14T12:00:00Z', '2026-12-14T12:00:45Z'), '45 s');
  assert.equal(took('2026-12-14T12:00:00Z', '2026-12-14T12:25:10Z'), '25 min');
  assert.equal(took('2026-12-14T12:00:00Z', '2026-12-14T13:05:00Z'), '1 h 5 min');
});

test('metaOf: the deployed version and build from index.html', () => {
  const html = '<meta name="version" content="0.2.40">\n<meta name="build" content="abc1234"> <!-- x -->';
  assert.equal(metaOf(html, 'version'), '0.2.40');
  assert.equal(metaOf(html, 'build'), 'abc1234');
  assert.equal(metaOf('<html></html>', 'version'), null);
});

test('fragmentOf: a changes/*.md fragment, grouped as scripts/changelog.js groups it', () => {
  assert.deepEqual(fragmentOf('New:\n- A release page.\n- It shows what is live.\n'), [['New', ['A release page.', 'It shows what is live.']]]);
  assert.deepEqual(fragmentOf('## Fixed\r\n* Riffs play on iPhone.\r\nbetter\nfaster'), [
    ['Fixed', ['Riffs play on iPhone.']],
    ['Better', ['faster']]
  ]);
  assert.deepEqual(fragmentOf('\n\nThe mixer opens quicker.\n'), [['', ['The mixer opens quicker.']]]);
  assert.deepEqual(fragmentOf('Fixed: riffs on iPhone.'), [['', ['Fixed: riffs on iPhone.']]]); // text after the colon: a line, as changelog.js reads it
  assert.deepEqual(fragmentOf(''), []);
  assert.deepEqual(fragmentOf('Better:'), []);
});

test('quiet: a Release run that did nothing worth showing', () => {
  const run = (status, conclusion) => ({ status, conclusion });
  const job = (name, conclusion) => ({ name, status: 'completed', conclusion });
  const versionOnly = [job('version', 'success'), job('build (windows-latest)', 'skipped'), job('deploy / deploy', 'skipped'), job('release', 'skipped')];
  assert.equal(quiet(run('completed', 'success'), versionOnly), true); // a merge's version check
  assert.equal(quiet(run('completed', 'success'), [job('version', 'success')]), true);
  assert.equal(quiet(run('completed', 'success'), [job('version', 'success'), job('build (windows-latest)', 'success'), job('release', 'skipped')]), false); // a build
  assert.equal(quiet(run('completed', 'failure'), [job('version', 'failure'), job('build (windows-latest)', 'skipped')]), false); // a failed version check shows
  assert.equal(quiet(run('completed', 'cancelled')), true); // cancelled: no jobs needed
  assert.equal(quiet(run('completed', 'success')), false); // jobs not known: the caller decides
  assert.equal(quiet(run('queued', null), []), false); // a queued run always shows
  assert.equal(quiet(run('in_progress', null), [job('version', 'success')]), false); // its build jobs come later
});

test('jobName: matrix and called-workflow jobs, short', () => {
  assert.equal(jobName('build (windows-latest)'), 'build Windows');
  assert.equal(jobName('build (macos-26)'), 'build Mac');
  assert.equal(jobName('build (ubuntu-latest)'), 'build Linux');
  assert.equal(jobName('deploy / deploy'), 'deploy');
  assert.equal(jobName('release'), 'release');
});

test("allowance: the hour's calls spread over the refreshes left, a few kept for Refresh", () => {
  const now = 1_000_000_000_000,
    min = 60e3;
  assert.equal(allowance(null, now, 2 * min), Infinity);
  assert.equal(allowance({ remaining: 50, reset: (now + 60 * min) / 1000 }, now, 2 * min), 1); // 45 over 30 refreshes
  assert.equal(allowance({ remaining: 25, reset: (now + 4 * min) / 1000 }, now, 2 * min), 10);
  assert.equal(allowance({ remaining: 3, reset: (now + 4 * min) / 1000 }, now, 2 * min), 0);
  assert.equal(allowance({ remaining: 0, reset: (now - 1) / 1000 }, now, 2 * min), Infinity); // reset already
});
