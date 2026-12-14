const test = require('node:test');
const assert = require('node:assert');
const { build } = require('./changelog');

const HEAD = '# Changelog\n\nIntro.\n\n';
const OLD = '## 0.2.40 (2026-12-14)\n\n### New\n- Old thing.\n';

test('fragments and Unreleased become the version section, grouped', () => {
  const log = HEAD + '## Unreleased\n\n### Fixed\n- Hand-written fix.\n\n' + OLD;
  const out = build(log, ['New:\n- **Tray**: close hides.\nMore sound.\n', 'Fixed\n- A crash.\n', '- No heading.\n'], '0.2.41', '2026-12-15');
  assert.strictEqual(out, HEAD + '## 0.2.41 (2026-12-15)\n\n- No heading.\n\n### New\n- **Tray**: close hides.\n- More sound.\n\n'
    + '### Fixed\n- Hand-written fix.\n- A crash.\n\n' + OLD);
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
  assert.throws(() => build(HEAD + '## Unreleased\n\n' + OLD, ['\n'], '0.2.41', 'd'),
    /^Error: Nothing to release: no changes\/ fragments and an empty Unreleased section\.$/);
});
