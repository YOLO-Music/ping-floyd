const test = require('node:test');
const assert = require('node:assert');
const fs = require('fs');
const path = require('path');
const { build, notes, releaseNotes } = require('../scripts/changelog');

const HEAD = '# Changelog\n\nIntro.\n\n';
const OLD = '## 0.2.40 (2026-12-14)\n\n### New\n- Old thing.\n';

test('fragments and Unreleased become the version section, grouped', () => {
  const log = HEAD + '## Unreleased\n\n### Fixed\n- Hand-written fix.\n\n' + OLD;
  const out = build(log, ['New:\n- **Tray**: close hides.\nMore sound.\n', 'Fixed\n- A crash.\n', '- No heading.\n'], '0.2.41', '2026-12-15');
  assert.strictEqual(out, HEAD + '## 0.2.41 (2026-12-15)\n\n- No heading.\n\n### New\n- **Tray**: close hides.\n- More sound.\n\n' + '### Fixed\n- Hand-written fix.\n- A crash.\n\n' + OLD);
});

test('no Unreleased heading: inserted above the newest release', () => {
  const out = build(HEAD + OLD, ['better:\n  - indented stays\n'], '1.0.0', '2027-01-01');
  assert.strictEqual(out, HEAD + '## 1.0.0 (2027-01-01)\n\n### Better\n  - indented stays\n\n' + OLD);
});

test('CRLF input and an Unreleased section alone', () => {
  const out = build('# Changelog\r\n\r\n## Unreleased\r\n- Only this.\r\n', [], '0.3.0', '2027-02-02');
  assert.strictEqual(out, '# Changelog\n\n## 0.3.0 (2027-02-02)\n\n- Only this.\n');
});

test('nothing to release', () => {
  assert.throws(() => build(HEAD + '## Unreleased\n\n' + OLD, ['\n'], '0.2.41', 'd'), /^Error: Nothing to release: no changes\/ fragments and an empty Unreleased section\.$/);
});

test('[Unreleased] heading, and Beth stays a surprise', () => {
  const out = build('# Changelog\n\n## [Unreleased] - soon\n- Kept.\n', [], '0.4.0', '2027-03-03');
  assert.strictEqual(out, '# Changelog\n\n## 0.4.0 (2027-03-03)\n\n- Kept.\n');
  assert.throws(() => build(HEAD + OLD, ['Fixed:\n- A party for BETH.\n'], '0.2.41', 'd'), /^Error: Release notes mention Beth: keep the surprise\.$/);
  assert.throws(() => build(HEAD + "## Unreleased\n- beth's banner\n" + OLD, [], '0.2.41', 'd'), /Beth/);
  build(HEAD + OLD, ['- Bethany-free bethel words pass.\n'], '0.2.41', 'd'); // whole word only
});

test('--release-notes: the version section as the release.yml awk took it, then the install and live lines', () => {
  const now = new Date('2026-12-15T09:05:59Z');
  const tail =
    '\nInstallers for Windows and Mac (Apple Silicon and Intel); on Linux or a phone, use the web app. Install steps are in the README.\n' +
    '\nLive on ping.shittydev.com and the desktop update feed since 2026-12-15 09:05 UTC.\n';
  const log = HEAD + '## 0.2.41 (2026-12-15)\n\n### New\n- A thing.\n\n' + OLD + '## 0.2.4\n- not 0.2.41\n';
  const warned = [];
  const warn = (w) => warned.push(w);
  assert.strictEqual(releaseNotes(log, 'v0.2.41', now, warn), '\n### New\n- A thing.\n\n' + tail);
  assert.strictEqual(releaseNotes(log, 'v0.2.40', now, warn), '\n### New\n- Old thing.\n' + tail);
  assert.strictEqual(releaseNotes('## 0.2.4\n- last, no newline', 'v0.2.4', now, warn), '- last, no newline\n' + tail); // heading alone, last section
  assert.deepStrictEqual(warned, []);
  assert.strictEqual(releaseNotes(log, 'v0.2.4', now, warn), '- not 0.2.41\n' + tail); // `## 0.2.4` never matches `## 0.2.41 …`
  assert.strictEqual(releaseNotes(log, 'v9.9.9', now, warn), tail);
  assert.deepStrictEqual(warned, ["::warning::No '## 9.9.9' section in CHANGELOG.md; the release notes are just the install line."]);
});

test("notes: the newest releases as plain text for the app's What's new", () => {
  const log =
    HEAD +
    '## Unreleased\n- Not yet.\n\n## 0.3.1 (2027-01-02)\n\n- Loose.\n\n### New\n- **Bold**: a `code` [link](https://x.y) thing\n' +
    '  wrapped on.\n#### A sub-heading\n- Still new.\n\n### Fixed\n- A fix.\n\n### For developers\n- Hidden.\n\n' +
    OLD +
    '\n## 0.1.0\n- Oldest.\n';
  assert.deepStrictEqual(notes(log), [
    { version: '0.3.1', date: '2027-01-02', groups: { '': ['Loose.'], New: ['Bold: a code link thing wrapped on.', 'Still new.'], Fixed: ['A fix.'] } },
    { version: '0.2.40', date: '2026-12-14', groups: { New: ['Old thing.'] } },
    { version: '0.1.0', date: '', groups: { '': ['Oldest.'] } }
  ]);
  assert.deepStrictEqual(
    notes(log, 1).map((r) => r.version),
    ['0.3.1']
  );
  assert.throws(() => notes(HEAD + "## 0.3.1 (d)\n### Fixed\n- Beth's party.\n"), /^Error: Release notes mention Beth: keep the surprise\.$/);
});

test('renderer/whats-new.json matches CHANGELOG.md (else: node scripts/changelog.js --notes)', () => {
  const root = path.join(__dirname, '..');
  const read = (f) => fs.readFileSync(path.join(root, f), 'utf8');
  assert.deepStrictEqual(JSON.parse(read('renderer/whats-new.json')), notes(read('CHANGELOG.md'))); // parsed: a Windows checkout may have CRLF
});
