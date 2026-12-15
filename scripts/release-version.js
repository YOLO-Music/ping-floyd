// release.yml's `version` job: decides whether this run releases, which tag, and which commit, and for the Run workflow
// button bumps the version, writes the notes (scripts/changelog.js) and pushes "Release x.y.z" to main. Writes tag,
// release and sha to $GITHUB_OUTPUT. Inputs are the job's env: GITHUB_EVENT_NAME, GITHUB_REF, GITHUB_REF_TYPE,
// GITHUB_REF_NAME, GITHUB_SHA, BUMP (inputs.bump), AUTHOR/MESSAGE (the head commit's), BEFORE (github.event.before).
// Usage (in the checkout): node scripts/release-version.js
const fs = require('fs');
const { execFileSync } = require('child_process');

// bash's [[ =~ ]]: ^/$ are the whole string's ends, [[:space:]] takes git's trailing newline
const BOT_RELEASE = /^Release [0-9]+\.[0-9]+\.[0-9]+[ \t\n\v\f\r]*$/;

// exec(cmd, args, capture): runs it (throws on a non-zero exit); capture returns its stdout, else it goes to the log
// version(): package.json's version as it is now on disk
function decide({ env, exec, version, log }) {
  let sha = env.GITHUB_SHA,
    tag,
    release;
  if (env.GITHUB_EVENT_NAME === 'workflow_dispatch' && env.BUMP !== 'none') {
    if (env.GITHUB_REF !== 'refs/heads/main') {
      log('::error::Release from main only.');
      return { code: 1 };
    }
    exec('npm', ['version', env.BUMP, '--no-git-tag-version', '--ignore-scripts']);
    const v = version();
    exec(process.execPath, ['scripts/changelog.js', v]); // fails when there is nothing to release
    exec('git', ['config', 'user.name', 'github-actions[bot]']);
    exec('git', ['config', 'user.email', '41898283+github-actions[bot]@users.noreply.github.com']);
    exec('git', ['commit', '-am', `Release ${v}`]); // -a takes the deleted fragments too
    try {
      exec('git', ['push', 'origin', 'HEAD:main']);
    } catch {
      log(
        `::error::Couldn't push "Release ${v}" to main. If main moved since this run started, run it again; otherwise check that the RELEASE_DEPLOY_KEY deploy key has write access and is a bypass actor of the 'main protec' ruleset.`
      );
      return { code: 1 };
    }
    tag = `v${v}`;
    release = true;
    sha = exec('git', ['rev-parse', 'HEAD'], true).trim();
  } else if (env.GITHUB_EVENT_NAME === 'push' && env.GITHUB_REF_TYPE === 'tag') {
    // Run workflow with none only builds, from a tag too
    tag = env.GITHUB_REF_NAME;
    release = true;
  } else {
    tag = `v${version()}`;
    const push = env.GITHUB_EVENT_NAME === 'push';
    // The button's push starts this workflow again. The release concurrency group queues that run until the button's
    // run ends, so it usually finds the tag; but if the button's run failed (no tag yet), this run mustn't release the
    // same version beside that run's re-run (rerun-unacquired.yml): skip it by name.
    if (push && env.AUTHOR === 'github-actions[bot]' && BOT_RELEASE.test(env.MESSAGE || '')) {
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

// package.json's version at the commit before the push, '' when it can't be read (as the shell's $(...) gave)
function versionAt(exec, before) {
  try {
    exec('git', ['fetch', '-q', '--depth=1', 'origin', before]);
    return String(JSON.parse(exec('git', ['show', `${before}:package.json`], true)).version);
  } catch {
    return '';
  }
}

// --exit-code exits 2 when the tag isn't there; any other failure (no answer from GitHub) can't tell, so it fails the job
// rather than releasing a version that may be out already
function tagExists(exec, tag) {
  try {
    exec('git', ['ls-remote', '--exit-code', '--tags', 'origin', `refs/tags/${tag}`], true);
    return true;
  } catch (e) {
    if (e.status === 2) return false;
    throw e;
  }
}

module.exports = { decide };

if (require.main === module) {
  const exec = (cmd, args, capture) => execFileSync(cmd, args, { encoding: 'utf8', stdio: capture ? ['ignore', 'pipe', 'inherit'] : 'inherit' });
  const version = () => JSON.parse(fs.readFileSync('package.json', 'utf8')).version;
  let r;
  try {
    r = decide({ env: process.env, exec, version, log: console.log });
  } catch (e) {
    console.error(e.message);
    process.exit(1);
  }
  if (r.code) process.exit(r.code);
  fs.appendFileSync(process.env.GITHUB_OUTPUT, `tag=${r.tag}\nrelease=${r.release}\nsha=${r.sha}\n`);
  console.log(`${r.tag} release=${r.release} sha=${r.sha}`);
}
