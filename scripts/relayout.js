// #231 phase 1, the repo layout (supersedes #253's one-off move): the root's loose files go into folders and every path
// to them is rewritten. Deterministic and rerunnable, so it is run on whatever main is when it lands:
//   node scripts/relayout.js          on a clean checkout: git mv + path rewrites, staged (commit them yourself).
//                                     A second run changes nothing. A root file it can't place stops it before any change.
//   node scripts/relayout.js --check  nothing points at an old place (scripts/relayout.test.js runs it in npm test)
// desktop/  the Electron main process (DESKTOP)      shared/  rules.js (both servers and desktop/)
// test/     the root's *.test.js, changelog.test.js  native/  was native-monitor/ (pf-host)
// Rewritten: relative require/import/from and path.join(__dirname, '<literal>'…) in .js/.ts (resolved from where the
// file used to be), root-relative names in quotes ('host.js' -> 'desktop/host.js') outside desktop/, package.json
// (main, test, build.files, native-monitor), tsconfig.json's include, native-monitor/ -> native/ in any text, and the
// docs (.claude/*.md, README.md, AGENTS.md, workflow, tsconfig and installer.nsh comments): a bare moved name gets its folder.
// Everything is planned in memory first; a failure anywhere leaves the tree as it was. Only tracked files move: an ignored
// pf-host build stays in native-monitor/ (rebuild it: npm run native:build).
// Delete after: the PRs parked for the move have rebased across it (delete this file and relayout.test.js together).
const fs = require('fs');
const path = require('path').posix;
const { execFileSync } = require('child_process');

const DESKTOP = ['main', 'preload', 'host', 'native-host', 'jam-files', 'export-file', 'fx-install', 'mac-update', 'drive-upload', 'download'];
const KEEP = new Set([
  '.gitattributes',
  '.gitignore',
  '.prettierrc.json',
  '.prettierignore',
  '.git-blame-ignore-revs',
  'AGENTS.md',
  'CHANGELOG.md',
  'README.md',
  'LICENSE',
  'package.json',
  'package-lock.json',
  'tsconfig.json',
  'tsconfig.renderer.json',
  'tsconfig.worklet.json'
]);
// history notes keep the old names; wt.sh finds pf-host under either folder (and wt.test.sh tests the old one)
const HISTORY = /^(CHANGELOG\.md|changes\/|\.claude\/notes\/(history|repo-layout-plan|migration-plan)\.md$|scripts\/(wt\.sh|wt\.test\.sh|relayout(\.test)?\.js)$)/;
const NAMES = `(?:${DESKTOP.join('|')}|rules)`;
const CODE = /\.(c|m)?[jt]s$/;
const LAYOUT_MD =
  "**Layout** (#231): `desktop/` the Electron main process; `renderer/` the page (also the web app's assets root); `server/` the room server; `shared/` what both servers and desktop/ use (`shared/rules.js`); `test/` the unit tests (`server/` and `native/` keep their own); `native/` pf-host; `scripts/`, `build/`, `docs/`, `changes/`. Nothing else at the root but package files, tsconfigs, docs and LICENSE: `node scripts/relayout.js` places a new root file or fails, and npm test (scripts/relayout.test.js) fails on a path to an old place.\n\n";
const LAYOUT_README =
  '- **Layout:** `desktop/` (Electron main process), `renderer/` (the page, also the web app), `server/` (room server), `shared/` (rules both servers and the desktop use), `native/` (pf-host), `test/` (unit tests), `scripts/` (e2e, release, tools).\n';

const TESTS = new Set(); // the tests a planned move puts in test/ (scripts/changelog.test.js), before they're there
// Where a repo path lives after the move (itself if it doesn't move). `p` may lack its .js, as a require does.
function newOf(p) {
  if (/^native-monitor(\/|$)/.test(p)) return p.replace(/^native-monitor/, 'native');
  if (p === 'scripts/changelog.test.js' || p === 'scripts/changelog.test') return `test/${p.slice(8)}`;
  if (p.includes('/')) return p;
  if (new RegExp(`^${NAMES}(\\.js)?$`).test(p)) return `${/^rules/.test(p) ? 'shared' : 'desktop'}/${p}`;
  // a root test (there now, or moved already): not another folder's (pf-host.test.js, room.test.js)
  const t = /^[\w.-]+\.test$/.test(p) ? `${p}.js` : p;
  if (/^[\w.-]+\.test\.js$/.test(t) && (TESTS.has(t) || fs.existsSync(t) || fs.existsSync(`test/${t}`))) return `test/${p}`;
  return p;
}
const rel = (from, to) => {
  const r = path.relative(path.dirname(from), to) || '.';
  return r.startsWith('.') ? r : `./${r}`;
};
const SPEC = /(require\(\s*|\bfrom\s+|import\(\s*)(['"])(\.\.?\/[^'"]+)\2/g;
const JOIN = /(path\.(?:join|resolve)\(__dirname)((?:\s*,\s*'[^']*')+)(?=\s*[,)])/g;

// One code file's paths, resolved from where it was (`was`), written relative to where it is (`file`)
function rewriteCode(src, file, was) {
  return (
    src
      .replace(SPEC, (m, pre, q, spec) => {
        const to = rel(file, newOf(path.join(path.dirname(was), spec)));
        return to === spec ? m : `${pre}${q}${to}${q}`;
      })
      .replace(JOIN, (m, pre, lits) => {
        const joined = path.join(...lits.match(/'[^']*'/g).map((s) => s.slice(1, -1)));
        const to = rel(file, newOf(path.join(path.dirname(was), joined))).replace(/^\.\//, '');
        return to === path.normalize(joined) ? m : `${pre}, '${to}'`;
      })
      // a root-relative name in quotes (shared.test.js's file('host.js'), typecheck.js's SKIP, smoke-packaged.js's NEED);
      // in desktop/ a bare name is a sibling, and smoke-packaged.test.js's 'main.js' is its own fixture
      .replace(/(['"`])((?:[\w.-]+)\.js)\1/g, (m, q, p) => (/^desktop\/|^scripts\/smoke-packaged\.test\.js$/.test(file) ? m : `${q}${newOf(p)}${q}`))
  );
}
// A doc's bare moved name gets its folder (`main.js` -> `desktop/main.js`); a name after a folder or a dash is left alone
const rewriteDoc = (src) =>
  src
    .replace(new RegExp(`(?<![\\w/.-])((?:\\.\\./)?)(${NAMES}\\.js|[\\w-]+\\.test\\.js)(?![\\w-])`, 'g'), (m, up, p) => `${up}${newOf(p)}`)
    .replace(/scripts\/changelog\.test\.js/g, 'test/changelog.test.js');

const git = (...a) => execFileSync('git', a, { encoding: 'utf8' });
const tracked = (...p) =>
  git('ls-files', '-z', '--', ...p)
    .split('\0')
    .filter(Boolean);
const read = (f) => fs.readFileSync(f, 'utf8');
const BINARY = /\.(png|jpe?g|gif|webp|wasm|ico|icns|woff2?|ttf|mp3|wav|flac|mid|bin)$/;
// a Windows checkout has CRLF: anchors take \r?\n, and a rewritten file keeps its own line endings
const eolOf = (s) => (s.includes('\r\n') ? '\r\n' : '\n');
const withEol = (out, eol) => (eol === '\n' ? out : out.replace(/\r?\n/g, eol));
const OLD_BUILD = 'native-monitor/engine/build';
const AFTER = `a pf-host build in the old folder isn't found: delete ${OLD_BUILD} (or native-monitor/) and run npm run native:build`;

// Every move and every rewritten file, worked out in memory: nothing on disk changes here, so any failure (a root file
// with no place, a target already there, an anchor that changed) leaves the tree as it was.
function plan() {
  if (git('status', '--porcelain', '--untracked-files=no').trim()) throw new Error('the working tree has changes: run this on a clean checkout');
  const unplaced = [],
    moves = new Map(); // tracked file's old path -> new path (tracked files only: an ignored build never moves)
  for (const f of tracked()) {
    if (!f.includes('/')) {
      if (KEEP.has(f)) continue;
      if (newOf(f) === f) {
        unplaced.push(f);
        continue;
      }
    }
    if (newOf(f) !== f) moves.set(f, newOf(f));
  }
  if (unplaced.length) throw new Error(`no place for these root files (add them to KEEP or newOf in scripts/relayout.js): ${unplaced.join(', ')}`);
  for (const to of moves.values()) if (to.startsWith('test/')) TESTS.add(path.basename(to));
  for (const to of moves.values()) if (fs.existsSync(to)) throw new Error(`${to} is there already (an untracked file?): move it away first`);
  const was = new Map([...moves].map(([a, b]) => [b, a]));
  const writes = new Map(); // new path -> its new content
  const rewrite = (to, fn) => {
    const src = writes.get(to) ?? read(was.get(to) ?? to),
      eol = eolOf(src);
    const out = withEol(fn(src.replace(/\r\n/g, '\n')), eol);
    if (out !== src) writes.set(to, out);
  };
  const files = tracked()
    .filter((f) => fs.existsSync(f))
    .map((f) => moves.get(f) ?? f);

  // ---- code: requires, __dirname paths, root-relative names, native-monitor/ in comments
  for (const f of files.filter((f) => CODE.test(f) && !f.startsWith('renderer/vendor/') && !HISTORY.test(f))) {
    rewrite(f, (s) => rewriteCode(s, f, was.get(f) ?? f).replace(/native-monitor\//g, 'native/'));
  }
  // shared.test.js's file() reads root-relative names (rewritten above): from test/ that is one folder up
  if (was.has('test/shared.test.js'))
    rewrite('test/shared.test.js', (s) => {
      const out = s.replace("const file = (f) => fs.readFileSync(path.join(__dirname, f), 'utf8');", "const file = (f) => fs.readFileSync(path.join(__dirname, '..', f), 'utf8');");
      if (out === s) throw new Error('test/shared.test.js: its file() helper changed; make it read from the repo root by hand');
      return out;
    });
  // ---- package.json: main, test, build.files (desktop/** and shared/** for the 11 names), native-monitor paths
  rewrite('package.json', (s) => {
    const pkg = JSON.parse(s.replace(/native-monitor/g, 'native'));
    pkg.main = newOf(pkg.main);
    const tests = pkg.scripts.test.split(' ').map((w) => (/\.test\.js$/.test(w) ? newOf(w) : w));
    if (!tests.includes('scripts/relayout.test.js')) tests.push('scripts/relayout.test.js');
    pkg.scripts.test = tests.join(' ');
    const kept = pkg.build.files.filter((f) => newOf(f) === f && !['desktop/**', 'shared/**'].includes(f));
    pkg.build.files = ['desktop/**', 'shared/**', ...kept];
    return `${JSON.stringify(pkg, null, 2)}\n`;
  });
  // ---- tsconfig.json: the main process's program was the root's *.js (and its tests, now in test/, were excluded)
  rewrite('tsconfig.json', (s) => {
    const out = s.replace('"include": ["*.js",', '"include": ["desktop/*.js", "shared/*.js",').replace(/,\n\s*"exclude": \["\*\.test\.js"\]/, '');
    if (!out.includes('"desktop/*.js"')) throw new Error('tsconfig.json: its include changed; point it at desktop/*.js and shared/*.js by hand');
    return out;
  });
  // ---- everything else that names native-monitor/ (CI, .gitignore, LICENSE), and the docs
  for (const f of files.filter((f) => !CODE.test(f) && !HISTORY.test(f) && !f.startsWith('native/') && !BINARY.test(f) && f !== 'package.json')) {
    const doc = /^\.claude\/.*\.md$|^(README|AGENTS)\.md$|^\.github\/.*\.ya?ml$|(^|\/)tsconfig[\w.]*\.json$|^build\/.*\.nsh$/.test(f);
    rewrite(f, (s) => {
      let out = s.replace(/native-monitor\//g, 'native/');
      if (doc) out = rewriteDoc(out);
      // a workflow's `node -e "require('./fx-install')…"` runs at the root
      if (/^\.github\//.test(f))
        out = out.replace(SPEC, (m, pre, q, spec) => {
          const to = rel('x', newOf(path.join('.', spec)));
          return to === spec ? m : `${pre}${q}${to}${q}`;
        });
      return out;
    });
  }
  // a Layout line, once: before CLAUDE.md's architecture table, and in README's developer notes
  const anchored = (f, mark, re, line) =>
    rewrite(f, (s) => {
      if (s.includes(mark)) return s;
      const out = s.replace(re, (h) => line + h);
      if (out === s) throw new Error(`${f}: no place for the Layout line (its anchor changed)`);
      return out;
    });
  anchored('.claude/CLAUDE.md', '**Layout** (#231)', /^## Architecture \(read these files first\)\n/m, LAYOUT_MD);
  anchored('README.md', '- **Layout:**', /^- \*\*Room server and web app:\*\*/m, LAYOUT_README);
  return { moves, writes };
}

// the empty folders above a file that moved away
const rmEmpty = (f) => {
  for (let d = path.dirname(f); d !== '.'; d = path.dirname(d))
    try {
      fs.rmdirSync(d);
    } catch {
      return;
    }
};

function relayout() {
  const { moves, writes } = plan();
  try {
    for (const [from, to] of moves) {
      fs.mkdirSync(path.dirname(to), { recursive: true });
      git('mv', from, to);
    }
    for (const from of moves.keys()) rmEmpty(from); // native-monitor/ goes once only ignored files would be left: none
    for (const [f, s] of writes) fs.writeFileSync(f, s);
    if (writes.size) git('add', '--', ...writes.keys());
    const bad = check();
    if (bad.length) throw new Error(`still pointing at old places:\n  ${bad.join('\n  ')}`);
  } catch (e) {
    // put the tree back as it was (it was clean): the moved files, then the folders the moves made
    git('reset', '-q', '--hard', 'HEAD');
    for (const to of moves.values()) rmEmpty(to);
    throw new Error(`${e.message}\n(nothing changed: the tree is back as it was)`);
  }
  console.log(`relayout: ${moves.size} files moved, ${writes.size} written${moves.size + writes.size ? ', staged: commit them' : ': nothing to do'}`);
  if (fs.existsSync('native-monitor')) console.log(`relayout: native-monitor/ is still there (untracked): ${AFTER}`);
}

// Every path that still points at an old place, as "file: what" lines (none: the layout holds)
function check() {
  const bad = [];
  const files = tracked().filter((f) => fs.existsSync(f));
  for (const f of files.filter((f) => !f.includes('/') && !KEEP.has(f))) bad.push(`${f}: a file at the root (run node scripts/relayout.js)`);
  const exists = (p) => ['', '.js', '.ts', '.json', '/index.js'].some((e) => fs.existsSync(p + e)) || (p.endsWith('.js') && fs.existsSync(p.replace(/\.js$/, '.ts')));
  for (const f of files.filter((f) => CODE.test(f) && !f.startsWith('renderer/vendor/') && !HISTORY.test(f))) {
    const s = read(f);
    for (const [, , , spec] of s.matchAll(SPEC)) if (!exists(path.join(path.dirname(f), spec))) bad.push(`${f}: ${spec} is not there`);
    for (const [, , lits] of s.matchAll(JOIN)) {
      const p = path.join(...lits.match(/'[^']*'/g).map((x) => x.slice(1, -1)));
      // missing here but there one folder up: written for the file's old place (a root file moved into a folder)
      if (!fs.existsSync(path.join(path.dirname(f), p)) && fs.existsSync(path.join(path.dirname(f), '..', p)) && path.dirname(f) !== '.')
        bad.push(`${f}: path.join(__dirname, '${p}') is one folder up`);
    }
    if (!/^desktop\/|^scripts\/smoke-packaged\.test\.js$/.test(f)) {
      for (const [m, , p] of s.matchAll(/(['"`])([\w.-]+\.js)\1/g)) if (newOf(p) !== p) bad.push(`${f}: ${m} is ${newOf(p)} now`);
    }
  }
  for (const f of files.filter((f) => !HISTORY.test(f) && !BINARY.test(f))) {
    if (read(f).includes('native-monitor/')) bad.push(`${f}: native-monitor/ is native/ now`);
  }
  const pkg = JSON.parse(read('package.json'));
  for (const p of [pkg.main, ...pkg.scripts.test.split(' ').filter((w) => w.endsWith('.js')), ...pkg.build.files.filter((f) => !/[*!{]/.test(f))]) {
    if (!fs.existsSync(p)) bad.push(`package.json: ${p} is not there`);
  }
  return bad;
}

if (require.main === module) {
  process.chdir(path.join(__dirname, '..'));
  try {
    if (process.argv[2] === '--check') {
      const bad = check();
      if (bad.length) {
        console.error(`old paths:\n  ${bad.join('\n  ')}`);
        process.exit(1);
      }
      console.log('relayout --check: ok');
    } else relayout();
  } catch (e) {
    console.error(`relayout: ${e.message}`);
    process.exit(1);
  }
}
module.exports = { newOf, rewriteCode, rewriteDoc, check };
