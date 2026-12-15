// ci.yml: a bad changes/ fragment fails the pull request, not the release. Runs scripts/changelog.js's build on
// CHANGELOG.md and the changes/*.md fragments without writing anything (a fragment with nothing in it, or one that
// mentions Beth, fails as it would at release), and fails if CHANGELOG.md, README.md, docs/ or changes/ mention Beth
// (the PR checklist's "no Beth in docs": the easter egg is a surprise). No fragments is fine (friends won't notice).
// Usage: node scripts/check-fragments.js [repo root]
const fs = require('fs');
const path = require('path');
const { build } = require('./changelog');

const BETH = /\bbeth\b/i; // as changelog.js: whole word, so Bethany passes
const IMAGE = /\.(png|jpe?g|gif|webp|avif|ico)$/i;

// every text file under a path (a file or a folder), relative to root
function files(root, rel) {
  const p = path.join(root, rel);
  if (!fs.existsSync(p)) return [];
  if (!fs.statSync(p).isDirectory()) return [rel];
  return fs
    .readdirSync(p)
    .sort()
    .flatMap((f) => files(root, path.posix.join(rel, f)));
}

function check(root) {
  const errors = [];
  const read = (f) => fs.readFileSync(path.join(root, f), 'utf8');
  const fragments = files(root, 'changes').filter((f) => f.endsWith('.md'));
  if (fragments.length) {
    try {
      build(fs.existsSync(path.join(root, 'CHANGELOG.md')) ? read('CHANGELOG.md') : '', fragments.map(read), '0.0.0', 'today');
    } catch (e) {
      errors.push(`changes/: ${e.message}`);
    }
  }
  for (const f of ['CHANGELOG.md', 'README.md', 'docs', 'changes'].flatMap((p) => files(root, p)).filter((f) => !IMAGE.test(f))) {
    read(f)
      .split(/\r?\n/)
      .forEach((l, i) => {
        if (BETH.test(l)) errors.push(`${f}:${i + 1}: mentions Beth: keep the surprise.`);
      });
  }
  return errors;
}

module.exports = { check };

if (require.main === module) {
  const errors = check(process.argv[2] || path.join(__dirname, '..'));
  for (const e of errors) console.log(`::error::${e}`);
  if (errors.length) process.exit(1);
  console.log('changes/ fragments and docs: OK');
}
