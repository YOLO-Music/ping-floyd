const test = require('node:test');
const assert = require('node:assert');
const { touchesApp } = require('./changed-app');

test('docs-only and engine-only pull requests skip the e2e; anything else, or an unknown list, runs it', () => {
  const cases = [
    ['README.md\n.claude/CLAUDE.md\nchanges/x.md\n', false],
    ['native-monitor/engine/pf-host.cpp\nnative-monitor/engine/CMakeLists.txt\n', false],
    ['.claude/notes/history.md\nnative-monitor/engine/build.sh\n', false],
    ['README.md\nmain.js\n', true],
    ['native-monitor/pf-host.test.js\n', true], // outside engine/
    ['renderer/app.js', true], // no trailing newline
    ['docs/screenshots/a.png\n', true],
    ['README.mdx\n', true],
    ['x/.claude/y\n', true], // only at the root
    ['unknown\n', true], // the API failed
    ['\n', true], // an empty list: grep sees one empty line
    ['', true],
    ['a.md\n\n', true], // a blank line counts, as it did for grep
  ];
  for (const [files, app] of cases) assert.strictEqual(touchesApp(files), app, JSON.stringify(files));
});
