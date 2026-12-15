const { test } = require('node:test');
const assert = require('node:assert');
const { checkAll } = require('./check-docs.js');

// The real docs are checked by `node scripts/check-docs.js` in ci.yml's PR gate, not here: npm test runs in the release
// build after the version bump is on main, and a doc nit from two separately green PRs mustn't stop a release there.
test('self-test: a missing file (its folder gone too), link or name fails; a real one and a placeholder pass', () => {
  const files = ['.claude/CLAUDE.md', 'renderer/rtc.js', 'native/engine/pf-host.cpp'];
  const docs = {
    '.claude/CLAUDE.md':
      '`renderer/rtc.js` `rtc.js` `engine/pf-host.cpp` `renderer/*.js` `userData/x.json` `startCall()` `rtc.startCall`\n' +
      '`renderer/gone.js` `gone.js` `old-dir/engine/pf-host.cpp` [n](notes/gone.md) `stopCall()` `fooBar`\n',
    'renderer/rtc.js': 'function startCall() {}',
    'native/engine/pf-host.cpp': ''
  };
  const got = checkAll({ files, read: (f) => docs[f] });
  assert.deepEqual(
    got.map((p) => p.replace(/^[^ ]+ /, '')),
    [
      'link to a missing file notes/gone.md',
      'no such file renderer/gone.js',
      'no such file gone.js',
      'no such file old-dir/engine/pf-host.cpp',
      '`stopCall()` is not in the code',
      '`fooBar` is not in the code'
    ]
  );
});
