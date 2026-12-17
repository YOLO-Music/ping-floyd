const test = require('node:test');
const assert = require('node:assert');
const { touchesApp } = require('./changed-app');

test('docs-only and engine-only pull requests skip the e2e; anything else, or an unknown list, runs it', () => {
  const cases = [
    ['README.md\n.claude/CLAUDE.md\nchanges/x.md\n', false],
    ['native/engine/pf-host.cpp\nnative/engine/CMakeLists.txt\n', false],
    ['.claude/notes/history.md\nnative/engine/build.sh\n', false],
    ['crates/pf-core/src/lib.rs\napps/desktop/src/main.rs\ntools/bench/src/main.rs\nthird_party/x/a.c\nspikes/m0c/run.sh\n', false], // the Rust rewrite
    ['Cargo.toml\nCargo.lock\ndeny.toml\nclippy.toml\nrust-toolchain.toml\nrustfmt.toml\n.cargo/config.toml\n.github/workflows/rewrite.yml\n', false],
    ['.github/workflows/ci.yml\n', true], // the old app's workflow still runs it
    ['crates/a.rs\nrenderer/app.js\n', true], // a mixed PR runs it
    ['server/crates/x.ts\n', true], // only at the root
    ['README.md\ndesktop/main.js\n', true],
    ['native/pf-host.test.js\n', true], // outside engine/
    ['renderer/app.js', true], // no trailing newline
    ['docs/screenshots/a.png\n', true],
    ['README.mdx\n', true],
    ['x/.claude/y\n', true], // only at the root
    ['unknown\n', true], // the API failed
    ['\n', true], // an empty list: grep sees one empty line
    ['', true],
    ['a.md\n\n', true] // a blank line counts, as it did for grep
  ];
  for (const [files, app] of cases) assert.strictEqual(touchesApp(files), app, JSON.stringify(files));
});
