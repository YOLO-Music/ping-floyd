// The repo layout holds (#231): no loose root file, nothing pointing at an old place (scripts/relayout.js --check)
const test = require('node:test');
const assert = require('node:assert');
const path = require('path');

process.chdir(path.join(__dirname, '..'));
const { check, rewriteCode, rewriteDoc } = require('./relayout');

test("nothing points at an old place (node scripts/relayout.js fixes most; it says what it can't)", () => {
  assert.deepStrictEqual(check(), []);
});

test("rewrites: a moved file's requires and __dirname paths, an unmoved one's, root names in quotes, docs", () => {
  assert.strictEqual(
    rewriteCode("require('./rules'); require('./host'); path.join(__dirname, 'renderer', f);", 'test/host.test.js', 'host.test.js'),
    "require('../shared/rules'); require('../desktop/host'); path.join(__dirname, '../renderer', f);"
  );
  assert.strictEqual(
    rewriteCode("import { a } from '../rules.js'; const NEED = ['main.js', 'renderer/app.js'];", 'server/worker.ts', 'server/worker.ts'),
    "import { a } from '../shared/rules.js'; const NEED = ['desktop/main.js', 'renderer/app.js'];"
  );
  assert.strictEqual(rewriteCode("path.join(__dirname, 'preload.js'); require('./host');", 'desktop/main.js', 'main.js'), "path.join(__dirname, 'preload.js'); require('./host');");
  assert.strictEqual(
    rewriteDoc('`main.js` and rules.js, renderer/host.js, native-host.js, ../host.js'),
    '`desktop/main.js` and shared/rules.js, renderer/host.js, desktop/native-host.js, ../desktop/host.js'
  );
});

// A throwaway repo shaped like main: a Windows (CRLF) CLAUDE.md, an ignored pf-host build in native-monitor/
function fixture(claude) {
  const fs = require('fs'),
    os = require('os'),
    { execFileSync } = require('child_process');
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'relayout-'));
  const files = {
    '.gitignore': 'native-monitor/engine/build/\n',
    'package.json': `${JSON.stringify({ name: 'f', main: 'main.js', scripts: { test: 'node --test host.test.js' }, build: { files: ['main.js', 'rules.js', 'renderer/**'] } }, null, 2)}\n`,
    'tsconfig.json': '{\n  "include": ["*.js", "types/node.d.ts"],\n  "exclude": ["*.test.js"]\n}\n',
    '.claude/CLAUDE.md': claude,
    'README.md': '- **Room server and web app:** as `host.js`\n',
    'main.js': "require('./host');\n",
    'host.js': "require('./rules');\n",
    'rules.js': '',
    'host.test.js': "require('./host');\n",
    'native-monitor/engine/pf-host.cpp': '',
    'native-monitor/engine/build/out/pf-host': 'old build',
    'scripts/changelog.test.js': '',
    'scripts/relayout.js': fs.readFileSync(path.join(__dirname, 'relayout.js')),
    'scripts/relayout.test.js': ''
  };
  for (const [f, s] of Object.entries(files)) {
    fs.mkdirSync(path.dirname(path.join(dir, f)), { recursive: true });
    fs.writeFileSync(path.join(dir, f), s);
  }
  const git = (...a) => execFileSync('git', ['-c', 'user.name=t', '-c', 'user.email=t@t', '-c', 'core.autocrlf=false', ...a], { cwd: dir, encoding: 'utf8' });
  git('init', '-q');
  git('add', '-A');
  git('commit', '-qm', 'main');
  const run = () => {
    try {
      return { out: execFileSync(process.execPath, ['scripts/relayout.js'], { cwd: dir, encoding: 'utf8', stdio: 'pipe' }) };
    } catch (e) {
      return { err: e.stderr };
    }
  };
  return { dir, git, run, has: (f) => fs.existsSync(path.join(dir, f)), read: (f) => fs.readFileSync(path.join(dir, f), 'utf8'), done: () => fs.rmSync(dir, { recursive: true, force: true }) };
}

test('a CRLF CLAUDE.md works and keeps CRLF; an ignored pf-host build stays put; a second run does nothing', () => {
  const f = fixture('# X\r\n\r\n## Architecture (read these files first)\r\n| `main.js` | the main process |\r\nchangelog.test.js (scripts/changelog.test.js) checks it\r\n');
  try {
    const { out, err } = f.run();
    assert.ok(out, err);
    assert.match(out, /native-monitor\/ is still there/);
    assert.ok(f.has('desktop/main.js') && f.has('shared/rules.js') && f.has('test/host.test.js') && f.has('native/engine/pf-host.cpp') && !f.has('main.js'));
    assert.ok(f.has('native-monitor/engine/build/out/pf-host') && !f.has('native/engine/build'), 'the ignored build is not moved');
    assert.strictEqual(f.read('desktop/host.js'), "require('../shared/rules');\n");
    const md = f.read('.claude/CLAUDE.md');
    assert.ok(md.includes('**Layout** (#231)') && md.includes('`desktop/main.js`') && md.includes('test/changelog.test.js (test/changelog.test.js)') && !/[^\r]\n/.test(md), md);
    assert.ok(!f.has('native-monitor/engine/pf-host.cpp') && f.has('test/changelog.test.js'));
    assert.ok(!f.read('tsconfig.json').includes('exclude'));
    f.git('commit', '-qm', 'moved');
    assert.match(f.run().out, /nothing to do/);
  } finally {
    f.done();
  }
});

test('an anchor that changed fails before anything moves: the tree is as it was', () => {
  const f = fixture('# X\n\n## Architecture\n');
  try {
    assert.match(f.run().err, /CLAUDE\.md: no place for the Layout line/);
    assert.strictEqual(f.git('status', '--porcelain'), '');
    assert.ok(f.has('main.js') && !f.has('desktop'));
  } finally {
    f.done();
  }
});
