// desktop/dock-recents.ts: reading macOS's "Show suggested and recent apps in Dock" (#628)
const test = require('node:test');
const assert = require('node:assert');
const { showRecents } = require('../desktop/dock-recents.ts');

test('showRecents: 0 is off, 1 is on, a missing key is on, anything else unknown', () => {
  const failed = new Error('Command failed');
  assert.strictEqual(showRecents(null, '0\n', ''), 'off');
  assert.strictEqual(showRecents(null, '1\n', ''), 'on');
  assert.strictEqual(showRecents(failed, '', "Error: Could not find key 'show-recents' in domain 'com.apple.dock'.\n"), 'on'); // macOS 27
  assert.strictEqual(showRecents(failed, '', '\nThe domain/default pair of (com.apple.dock, show-recents) does not exist\n'), 'on');
  assert.strictEqual(showRecents(failed, '', ''), 'unknown'); // a timeout, no defaults
  assert.strictEqual(showRecents(Object.assign(new Error('spawn ENOENT'), { code: 'ENOENT' }), undefined, undefined), 'unknown');
  for (const out of ['', 'yes', '2', 'constructor']) assert.strictEqual(showRecents(null, out, ''), 'unknown', out);
});
