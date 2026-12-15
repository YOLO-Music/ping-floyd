const test = require('node:test');
const assert = require('node:assert');
const fs = require('fs');
const os = require('os');
const path = require('path');
const { check } = require('./check-fragments');

// a temp repo from { path: text }
function repo(tree) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'pf-frag-'));
  for (const [f, t] of Object.entries(tree)) {
    fs.mkdirSync(path.dirname(path.join(root, f)), { recursive: true });
    fs.writeFileSync(path.join(root, f), t);
  }
  return root;
}
const LOG = '# Changelog\n\n## 0.3.0 (2026-12-14)\n- Old.\n';

test('good fragments, or none, pass and nothing is written', () => {
  for (const tree of [{ 'CHANGELOG.md': LOG }, { 'CHANGELOG.md': LOG, 'changes/a.md': 'New:\n- A thing.\n', 'changes/b.md': 'Plain line.\n', 'README.md': 'Bethany says hi.\n' }]) {
    const root = repo(tree);
    assert.deepStrictEqual(check(root), []);
    assert.strictEqual(fs.readFileSync(path.join(root, 'CHANGELOG.md'), 'utf8'), LOG);
    assert.strictEqual(fs.existsSync(path.join(root, 'changes/a.md')), 'changes/a.md' in tree);
  }
});

test("a fragment the release would refuse fails the PR", () => {
  assert.deepStrictEqual(check(repo({ 'CHANGELOG.md': LOG, 'changes/empty.md': '\n\n' })),
    ['changes/: Nothing to release: no changes/ fragments and an empty Unreleased section.']);
  assert.deepStrictEqual(check(repo({ 'CHANGELOG.md': LOG, 'changes/x.md': 'Fixed:\n- A party for BETH.\n' })),
    ['changes/: Release notes mention Beth: keep the surprise.', 'changes/x.md:2: mentions Beth: keep the surprise.']);
});

test('Beth in CHANGELOG.md, README.md or docs/ fails, with where; pictures are skipped', () => {
  const root = repo({ 'CHANGELOG.md': LOG + '- beth\'s banner\n', 'README.md': 'ok\nHi Beth!\n', 'docs/a/guide.md': 'BETH\n', 'docs/shot.png': 'beth', 'other.md': 'Beth\n' });
  assert.deepStrictEqual(check(root), ['CHANGELOG.md:5: mentions Beth: keep the surprise.', 'README.md:2: mentions Beth: keep the surprise.',
    'docs/a/guide.md:1: mentions Beth: keep the surprise.']);
});

test('this repo passes', () => assert.deepStrictEqual(check(path.join(__dirname, '..')), []));
