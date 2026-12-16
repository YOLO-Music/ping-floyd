// release.yml's `version` job: decides whether this run releases, which tag, and which commit, and for the Run workflow
// button bumps the version, writes the notes (scripts/changelog.js) and pushes "Release x.y.z" to main. Writes tag,
// release and sha to $GITHUB_OUTPUT. Inputs are the job's env: GITHUB_EVENT_NAME, GITHUB_REF, GITHUB_REF_TYPE,
// GITHUB_REF_NAME, GITHUB_SHA, BUMP (inputs.bump), AUTO (inputs.auto: the main commit cd.yml saw CI pass; empty for the
// button), AUTHOR/MESSAGE (the head commit's), BEFORE (github.event.before).
// Usage (in the checkout): node scripts/release-version.js
const fs = require('fs');
const { execFileSync } = require('child_process');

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
    // (no tag yet: its re-run would publish it after this one, as Latest)
    if (env.AUTO) {
      const main = exec('git', ['ls-remote', 'origin', 'refs/heads/main'], true).split('\t')[0];
      const why =
        main !== env.AUTO || env.GITHUB_SHA !== env.AUTO
          ? `main moved on to ${main.slice(0, 7)}`
          : !fragments()
            ? 'no changes/ fragments are left'
            : !tagExists(exec, `v${version()}`)
              ? `v${version()} isn't published yet (re-run its failed jobs first)`
              : '';
      if (why) {
        log(`Automatic release skipped: ${why}.`);
        return { code: 0, tag: `v${version()}`, release: false, sha };
      }
    }
    exec('npm', ['version', env.BUMP, '--no-git-tag-version', '--ignore-scripts']);
    const v = version();
    exec(process.execPath, ['scripts/changelog.js', v]); // fails when there is nothing to release
    exec('git', ['config', 'user.name', BOT]);
    exec('git', ['config', 'user.email', BOT_EMAIL]);
    exec('git', ['commit', '-am', `Release ${v}`]); // -a takes the deleted fragments too
    try {
      exec('git', ['push', 'origin', 'HEAD:main']);
    } catch {
      log(
        `::error::Couldn't push "Release ${v}" to main. If main moved since this run started, run it again; otherwise check that the ping-floyd-release GitHub App is installed on this repo with Contents write and is a bypass actor of the 'main protec' ruleset.`
      );
      return { code: 1 };
    }
    tag = `v${v}`;
    release = true;
    sha = exec('git', ['rev-parse', 'HEAD'], true).trim();
  } else if (env.GITHUB_REF_TYPE === 'tag') {
    // any event from a tag releases it: a pushed tag, or Run workflow with none started from a tag (a re-release)
    tag = env.GITHUB_REF_NAME;
    release = true;
  } else {
    tag = `v${version()}`;
    const push = env.GITHUB_EVENT_NAME === 'push';
    // The button's push starts this workflow again. The release concurrency group queues that run until the button's
    // run ends, so it usually finds the tag; but if the button's run failed (no tag yet), this run mustn't release the
    // same version beside that run's re-run (rerun-unacquired.yml): skip it by name.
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
