// ci.yml's `changes` job: does a pull request touch the app (so the e2e jobs run)? Only docs (.md, .claude/), pf-host's
// sources (native/engine/: nothing on a PR builds pf-host) or the Rust rewrite's files (rewrite.yml builds those) don't. Reads the changed paths, one per line, on stdin
// (gh api's list, or "unknown" when the API failed: that runs the e2e) and prints true or false.
// Usage: gh api … | node scripts/changed-app.js
const NOT_APP = /\.md$|^\.claude\/|^native\/engine\/|^(crates|apps|tools|third_party|spikes|\.cargo)\/|^Cargo\.|^(deny|clippy)\.toml$|^rust-toolchain|^rustfmt|^\.github\/workflows\/rewrite\.yml$/;

// as `grep -q -v -E` on a here-string: any line (an empty list is one empty line) that isn't docs or engine
function touchesApp(files) {
  return files
    .replace(/\n$/, '')
    .split('\n')
    .some((f) => !NOT_APP.test(f));
}

module.exports = { touchesApp };

if (require.main === module) console.log(String(touchesApp(require('fs').readFileSync(0, 'utf8'))));
