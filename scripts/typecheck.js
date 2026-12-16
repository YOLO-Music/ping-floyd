// npm run typecheck: tsc (no emit) on the main process, the page and the AudioWorklets (tsconfig*.json), every .js
// checked; then the page's and desktop/'s .ts files again under strict (tsconfig.strict.json, tsconfig.desktop.json: S6). SKIP's files are in the programs
// (their names reach the others) but their own errors aren't counted yet: take a file out of SKIP once `npm run
// typecheck` passes with it. A list here, not a `// @ts-check` line in each file, so checking a file never edits its
// first line (many PRs edit a renderer file's `/* global */` line).
const { execFileSync } = require('child_process');
const fs = require('fs');
const os = require('os');
const path = require('path');

const SKIP = new Set([
  'desktop/host.js', // rules.ts's result unions ({ error } | { entry } …) read without narrowing
  'desktop/native-host.js', // Electron's option types and a few untyped fields
  'renderer/voice.js',
  'renderer/protect.js'
]);
// arithmetic on a boolean or a Date (`(b === x) - (a === x)` in a sort, `date - ms`): JavaScript's coercion, used on purpose
const IGNORE = /: error TS236[23]:/;
const ROOT = path.join(__dirname, '..');
const tsc = path.join(path.dirname(require.resolve('typescript/package.json')), 'bin', 'tsc');

// The page's dual-format files are plain scripts in the browser, so their top-level names are every page script's; tsc
// reads their `module.exports = {…}` line as a CommonJS module and hides them. The page's programs check a copy of
// renderer/ with that line blanked (the same line numbers), so tsc sees what the browser runs. Not highlight.js's: its
// `Highlight` would clash with the DOM's own (the CSS Custom Highlight API), which the page's const shadows.
function pageCopy() {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'pf-typecheck-'));
  for (const sub of ['renderer', 'types']) fs.mkdirSync(path.join(dir, sub));
  for (const f of fs.readdirSync(path.join(ROOT, 'renderer')).filter((f) => /\.[jt]s$/.test(f))) {
    const src = fs.readFileSync(path.join(ROOT, 'renderer', f), 'utf8');
    fs.writeFileSync(path.join(dir, 'renderer', f), blankExports(src));
  }
  fs.copyFileSync(path.join(ROOT, 'types', 'renderer.d.ts'), path.join(dir, 'types', 'renderer.d.ts'));
  for (const f of ['tsconfig.json', 'tsconfig.renderer.json', 'tsconfig.worklet.json', 'tsconfig.strict.json']) fs.copyFileSync(path.join(ROOT, f), path.join(dir, f));
  // svelte's types (S7, #506): its API and the `*.svelte` modules the page imports.
  // shortcut: a .svelte file's own <script lang="ts"> and template aren't type-checked (svelte-check needs TypeScript
  // 7.1+, the project has 7.0); add `svelte-check --tsgo` here once typescript is 7.1
  fs.symlinkSync(path.join(ROOT, 'node_modules'), path.join(dir, 'node_modules'), 'junction');
  return dir;
}
// the statement may span lines (Prettier splits a long one): blanked up to its `;`, its line breaks kept
const blankExports = (src) => src.replace(/^if \(typeof module [!=]== '(undefined|object)'\)\s*module\.exports = (?!Highlight;)[^;]*;/m, (l) => l.replace(/[^\n]/g, ' '));

// tsc's --pretty false output: a diagnostic starts at column 0 (`file(line,col): error …`), its details are indented
const counted = (out, keep = () => true) =>
  out
    .split('\n')
    .reduce((list, line) => {
      if (/^\S/.test(line)) list.push(line);
      else if (line && list.length) list[list.length - 1] += `\n${line}`;
      return list;
    }, [])
    .filter((d) => !SKIP.has(d.split('(')[0]) && keep(d.split('(')[0]) && !IGNORE.test(d));

{
  // self-checks (as license-check.js): the line blanked in place, other exports kept; details stay with their error
  const assert = require('assert');
  const src = "const a = 1;\nif (typeof module !== 'undefined') module.exports = { a };\n";
  assert.strictEqual(blankExports(src), `const a = 1;\n${' '.repeat(58)}\n`);
  assert.strictEqual(blankExports("if (typeof module !== 'undefined') module.exports = EMOJI;"), ' '.repeat(58));
  assert.strictEqual(blankExports("if (typeof module !== 'undefined') module.exports = Highlight;"), "if (typeof module !== 'undefined') module.exports = Highlight;");
  assert.deepStrictEqual(counted('a.js(1,1): error X\n  detail\nrenderer/voice.js(2,2): error Y\n  more\nb.js(3,3): error TS2362: left\n'), ['a.js(1,1): error X\n  detail']);
}

if (require.main === module) {
  const page = pageCopy();
  let bad = 0;
  try {
    for (const [cwd, project, keep = (file) => !/^desktop\/.*\.ts$/.test(file)] of [
      [ROOT, 'tsconfig.json'],
      [page, 'tsconfig.renderer.json'],
      [page, 'tsconfig.worklet.json'],
      [page, 'tsconfig.strict.json'],
      // desktop/'s .ts count only in their strict program (ES modules there: tsconfig.json reads them as CommonJS), and
      // only they do: shared/rules.ts reached through them isn't strict yet (tsconfig.json checks it, loose)
      [ROOT, 'tsconfig.desktop.json', (file) => file.startsWith('desktop/')]
    ]) {
      let out = '';
      try {
        execFileSync(process.execPath, [tsc, '-p', project, '--pretty', 'false'], { cwd, encoding: 'utf8' });
      } catch (e) {
        out = `${e.stdout ?? ''}${e.stderr ?? ''}` || String(e);
      }
      const errors = counted(out, keep);
      if (errors.length) console.log(errors.join('\n'));
      bad += errors.length;
    }
  } finally {
    fs.rmSync(page, { recursive: true, force: true });
  }
  console.log(bad ? `typecheck: ${bad} error(s)` : 'typecheck: no errors');
  process.exit(bad ? 1 : 0);
}
module.exports = { blankExports, counted };
