// release.yml's `version` job: decides whether this run releases, which tag, and which commit, and for the Run workflow
// button bumps the version, writes the notes (scripts/changelog.js) and pushes "Release x.y.z" to main. Writes tag,
// release and sha to $GITHUB_OUTPUT. Inputs are the job's env: GITHUB_EVENT_NAME, GITHUB_REF, GITHUB_REF_TYPE,
// GITHUB_REF_NAME, GITHUB_SHA, BUMP (inputs.bump), AUTO (inputs.auto: the main commit cd.yml saw CI pass; empty for the
// button), AUTHOR/MESSAGE (the head commit's), BEFORE (github.event.before), GITHUB_ACTOR (who pushed); GH_TOKEN and
// GITHUB_REPOSITORY for the release check and heal, GITHUB_RUN_ID for heal.
// Usage (in the checkout): node scripts/release-version.js
const fs = require('fs');
const { execFileSync } = require('child_process');
const { issue } = require('./cd');

// the ping-floyd-release GitHub App's bot (release.yml's token): the button's commits are its, and its user id
// (`gh api /users/ping-floyd-release%5Bbot%5D -q .id`) makes the noreply email that links them to it
const BOT = 'ping-floyd-release[bot]';
const BOT_EMAIL = '369588948+ping-floyd-release[bot]@users.noreply.github.com';
// bash's [[ =~ ]]: ^/$ are the whole string's ends, [[:space:]] takes git's trailing newline
const BOT_RELEASE = /^Release [0-9]+\.[0-9]+\.[0-9]+[ \t\n\v\f\r]*$/;

// exec(cmd, args, capture): runs it (throws on a non-zero exit); capture returns its stdout, else it goes to the log
// version(): package.json's version as it is now on disk; fragments(): how many changes/*.md there are
function decide({ env, exec, version, log, fragments }) {
  let sha = env.GITHUB_SHA,
    tag,
    release;
  if (env.GITHUB_EVENT_NAME === 'workflow_dispatch' && env.BUMP !== 'none') {
    if (env.GITHUB_REF !== 'refs/heads/main') {
      log('::error::Release from main only.');
      return { code: 1 };
    }
    // cd.yml's automatic run releases only the commit whose CI it saw pass, so it skips if main moved on (a newer merge,
    // whose own CI run decides next, or a release), if a release took the fragments, or if the last release is unfinished
    // (no published release yet, though its tag is pushed with the bump: its re-run would publish it after this one, as
    // Latest)
    if (env.AUTO) {
      const main = exec('git', ['ls-remote', 'origin', 'refs/heads/main'], true).split('\t')[0];
      const why =
        main !== env.AUTO || env.GITHUB_SHA !== env.AUTO
          ? `main moved on to ${main.slice(0, 7)}`
          : !fragments()
            ? 'no changes/ fragments are left'
            : !published(exec, env.GITHUB_REPOSITORY, `v${version()}`)
              ? `v${version()} isn't published yet (re-run its failed jobs first)`
              : '';
      if (why) {
        log(`Automatic release skipped: ${why}.`);
        if (why.includes("isn't published")) heal({ exec, log, repo: env.GITHUB_REPOSITORY, v: version(), self: env.GITHUB_RUN_ID });
        return { code: 0, tag: `v${version()}`, release: false, sha };
      }
    }
    exec('npm', ['version', env.BUMP, '--no-git-tag-version', '--ignore-scripts']);
    const v = version();
    exec(process.execPath, ['scripts/changelog.js', v]); // fails when there is nothing to release
    exec('git', ['config', 'user.name', BOT]);
    exec('git', ['config', 'user.email', BOT_EMAIL]);
    exec('git', ['commit', '-am', `Release ${v}`]); // -a takes the deleted fragments too
    // The tag goes now, with the bump in one atomic push, not with the release at the end: GitHub refuses this run's
    // token a new tag at a commit whose workflow files differ from main's (no `workflows` permission), and main's
    // workflows may change while the builds wait for runners (v0.10.2's 403). Right now they equal this commit's.
    exec('git', ['tag', `v${v}`]);
    try {
      exec('git', ['push', '--atomic', 'origin', 'HEAD:main', `refs/tags/v${v}`]);
    } catch {
      log(
        `::error::Couldn't push "Release ${v}" to main. If main moved since this run started, run it again; otherwise check that the ping-floyd-release GitHub App is installed on this repo with Contents write and is a bypass actor of the 'main protec' ruleset.`
      );
      return { code: 1 };
    }
    tag = `v${v}`;
    release = true;
    sha = exec('git', ['rev-parse', 'HEAD'], true).trim();
  } else if (env.GITHUB_REF_TYPE === 'tag' && env.GITHUB_EVENT_NAME === 'push' && env.GITHUB_ACTOR === BOT) {
    // The button's tag push starts this workflow again (the App's pushes start workflows, unlike GITHUB_TOKEN's): the
    // run that pushed it releases it, never this one beside it. A tag a person pushes still releases.
    log(`The Run workflow button's own ${env.GITHUB_REF_NAME} tag: the run that pushed it releases it.`);
    tag = env.GITHUB_REF_NAME;
    release = false;
  } else if (env.GITHUB_REF_TYPE === 'tag') {
    // any event from a tag releases it: a pushed tag, or Run workflow with none started from a tag (a re-release)
    tag = env.GITHUB_REF_NAME;
    release = true;
  } else {
    tag = `v${version()}`;
    const push = env.GITHUB_EVENT_NAME === 'push';
    // The button's push starts this workflow again, in its own concurrency group: if the button's run failed, this
    // run mustn't release the same version beside that run's re-run (rerun-unacquired.yml): skip it by name.
    if (push && env.AUTHOR === BOT && BOT_RELEASE.test(env.MESSAGE || '')) {
      log(`The Run workflow button's own "${env.MESSAGE}" push: the run that pushed it releases it.`);
      release = false;
      // A push releases only when it changed the version itself (package.json before it differs), so a later PR's push
      // never releases an untested commit after a failed button run. An unreadable "before" (a force push) falls back to
      // the tag check alone.
    } else if (push && versionAt(exec, env.BEFORE) !== tag.slice(1) && !tagExists(exec, tag)) {
      release = true;
    } else {
      release = false;
    }
  }
  return { code: 0, tag, release, sha };
}

// v<v> has no published release (its tag may be there: the bump pushes it): the run that pushed "Release <v>" is
// unfinished. rerun-unacquired.yml never sees cd.yml's runs (their actor is GITHUB_TOKEN's, and a GITHUB_TOKEN run's
// completion starts no workflow_run), so this automatic run does its job: a job that never got a runner is re-run (Re-run failed jobs, at most twice in all, as rerun-unacquired.yml); any
// other failure goes to the release-failure issue. That run's re-run waits in the release group until this run ends;
// a newer automatic run queued in those seconds replaces it (cancelled before it started), and the next run re-runs it.
// The fragments that started this run wait for the next merge (nothing dispatches again once the re-run publishes).
const NO_RUNNER = /not acquired|higher priority waiting request/;
function heal({ exec, log, repo, v, self }) {
  const api = (path) => JSON.parse(exec('gh', ['api', `repos/${repo}/${path}`], true));
  try {
    const bump = api('commits?sha=main&path=package.json&per_page=30').find((c) => c.commit.message.split('\n')[0].trim() === `Release ${v}`);
    if (!bump) return log(`No "Release ${v}" commit on main (a release PR's push releases it): nothing to re-run.`);
    const runs = api(`actions/workflows/release.yml/runs?event=workflow_dispatch&head_sha=${bump.parents[0].sha}`).workflow_runs;
    let why = `no release run found for its parent ${bump.parents[0].sha.slice(0, 7)}`,
      url = '';
    for (const run of runs.filter((r) => String(r.id) !== String(self))) {
      if (run.status !== 'completed') return log(`Its release run is still going (${run.html_url}).`);
      if (run.conclusion === 'success') continue; // a run that skipped itself
      const jobs = api(`actions/runs/${run.id}/attempts/${run.run_attempt}/jobs?per_page=100`).jobs;
      const built = jobs.some((j) => j.name.startsWith('build') && j.conclusion !== 'skipped');
      if (!built && run.run_attempt === 1) continue; // replaced while waiting, or it didn't bump
      const noRunner =
        !built || // a re-run replaced while waiting
        jobs.some((j) => ['failure', 'cancelled'].includes(j.conclusion) && !j.runner_name && api(`check-runs/${j.id}/annotations`).some((a) => NO_RUNNER.test(a.message)));
      if (noRunner && run.run_attempt < 3) {
        log(`A job of ${run.html_url} never got a runner: re-running its failed jobs (attempt ${run.run_attempt + 1}).`);
        exec('gh', ['run', 'rerun', String(run.id), '--failed', '-R', repo]);
        return;
      }
      [why, url] = [noRunner ? 'a job got no runner, re-run twice already' : `it ${run.conclusion}`, run.html_url];
      break;
    }
    log(`::warning::v${v}'s release run needs a person (${why}): ${url}`);
    issue({
      exec: (cmd, args) => exec(cmd, args, true),
      repo,
      title: `Release v${v} is stuck`,
      body: `v${v}'s release run (${why}): ${url || 'Actions > Release'}\nUse *Re-run failed jobs* on it; automatic releases skip until v${v} is published. Close this issue once it is green.`
    });
  } catch (e) {
    log(`::warning::Couldn't check v${v}'s release run: ${e.message}`);
  }
}

// package.json's version at the commit before the push, '' when it can't be read (as the shell's $(...) gave)
function versionAt(exec, before) {
  try {
    exec('git', ['fetch', '-q', '--depth=1', 'origin', before]);
    return String(JSON.parse(exec('git', ['show', `${before}:package.json`], true)).version);
  } catch {
    return '';
  }
}

// --exit-code exits 2 when the tag isn't there; like the old shell's `! git ls-remote --exit-code`, any failure counts
// as no tag
function tagExists(exec, tag) {
  try {
    exec('git', ['ls-remote', '--exit-code', '--tags', 'origin', `refs/tags/${tag}`], true);
    return true;
  } catch {
    return false;
  }
}

// a GitHub release for the tag (not the tag alone: the button pushes the tag with its bump, long before the release);
// any failure counts as none (shortcut: a GitHub API error reads as unpublished, as a failed ls-remote did; tell
// "not found" apart if false "stuck" issues show up)
function published(exec, repo, tag) {
  try {
    exec('gh', ['release', 'view', tag, '-R', repo], true);
    return true;
  } catch {
    return false;
  }
}

module.exports = { decide };

if (require.main === module) {
  const exec = (cmd, args, capture) => execFileSync(cmd, args, { encoding: 'utf8', stdio: capture ? ['ignore', 'pipe', 'inherit'] : 'inherit' });
  const version = () => JSON.parse(fs.readFileSync('package.json', 'utf8')).version;
  let r;
  try {
    const fragments = () => (fs.existsSync('changes') ? fs.readdirSync('changes').filter((f) => f.endsWith('.md')).length : 0); // git drops an empty folder
    r = decide({ env: process.env, exec, version, log: console.log, fragments });
  } catch (e) {
    console.error(e.message);
    process.exit(1);
  }
  if (r.code) process.exit(r.code);
  fs.appendFileSync(process.env.GITHUB_OUTPUT, `tag=${r.tag}\nrelease=${r.release}\nsha=${r.sha}\n`);
  console.log(`${r.tag} release=${r.release} sha=${r.sha}`);
}
