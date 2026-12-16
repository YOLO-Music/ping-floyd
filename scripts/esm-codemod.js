// Phase 2 S4 (#503, plan on #231): turn the page's classic scripts, which share one global scope, into ES modules.
// `node scripts/esm-codemod.js` rewrites renderer/ in place (run it on a fresh main, in its own PR, during the freeze);
// `--report` only prints the dependency report (markdown) and changes nothing.
//
// How: TypeScript 7's API (the devDependency; `typescript/unstable/sync`) builds one program per page from the page's
// <script src> list, exactly as the browser shares the names, and resolves every identifier to its declaration. A
// top-level name used in another file becomes an `export { … }` at the end of its file and an `import { … }` at the top
// of the user. Declarations stay as they are (tests read some with regexes), so the diff is the import/export lines.
//
// Execution order: module scripts run their imports first, so an earlier file importing a later one's name (used in a
// callback) would run that later file first. So every page file's first import is the file before it in index.html
// ("the chain"), and the page loads only the last one (`<script type="module" src="boot.js">`): when a file runs,
// every later file is already on the module graph's stack and is not run early. The order is index.html's, as before.
//
// Not chained (leaves, imported by name only): the dual-format files Node requires (tests, the main process) and the
// page script that is also an AudioWorklet (clip-ring.js): importing a page file there would load the page in Node or in
// the worklet. They must not import page names; the report lists any that do.
//
// A name another file assigns (`x = …` where x is a top-level let of another file) can't be imported (imports are
// read-only): its file exports `set$x`, and the write becomes `set$x(…)`.
// Names reached from outside the module graph (the e2e scripts' page.evaluate strings, `window.x`/`globalThis.x`) are
// kept on globalThis by a getter (and a setter for a let/var/function): the "global bridge", meant to shrink later.
'use strict';
const fs = require('fs');
const path = require('path');

const ROOT = path.join(__dirname, '..');
const R = path.join(ROOT, 'renderer');
const read = (...p) => fs.readFileSync(path.join(...p), 'utf8');
const scriptsOf = (html) => [...html.matchAll(/<script\b[^>]*\bsrc="([^"?]+)"[^>]*><\/script>/g)].map((m) => m[1]);
// the dual-format line (typecheck.js's blankExports): `if (typeof module …) module.exports = …;`, maybe split over lines
const DUAL = /^if \(typeof module [!=]== '(?:undefined|object)'\)\s*module\.exports = ([^;]*);[^\n]*/m;
// in <head> before the first paint: a module script would run after the parse, so theme.js stays a classic script;
// rules.js is shared/rules.ts built as the global `rules` (build/rules.js, not a file in renderer/): classic too, first
const CLASSIC = new Set(['theme.js', 'rules.js']);
// a page script that is also an AudioWorklet module (rtc.module): a leaf, no imports
const WORKLET = new Set(['clip-ring.js']);

async function analyze(page) {
  const { API } = await import('typescript/unstable/sync');
  const { SyntaxKind: K } = await import('typescript/unstable/ast');
  const files = scriptsOf(read(R, page)).filter((f) => !CLASSIC.has(f));
  const abs = (f) => path.join(R, f);
  const cfg = path.join(ROOT, `tsconfig.esm-${page}.json`);
  const blank = (src) => src.replace(DUAL, (l) => l.replace(/[^\n]/g, ' '));
  const lower = (p) => p.toLowerCase();
  const byPath = new Map(files.map((f) => [lower(abs(f)), f]));
  const api = new API({
    cwd: ROOT,
    fs: {
      // the page's own program: its scripts in its order, the dual-format lines blanked (as in the browser)
      readFile: (p) => {
        if (lower(p) === lower(cfg)) return JSON.stringify({ extends: './tsconfig.renderer.json', include: [], files: [...files.map((f) => `renderer/${f}`), 'types/renderer.d.ts'] });
        const f = byPath.get(lower(p));
        return f ? blank(read(R, f)) : undefined;
      },
      fileExists: (p) => (lower(p) === lower(cfg) ? true : undefined)
    }
  });
  try {
    const project = api.updateSnapshot({ openProjects: [cfg] }).getProject(cfg);
    const { program, checker } = project;
    const out = { page, files, decls: new Map(), uses: [], globalProps: [], src: {}, effects: {}, shadowed: new Set() };
    const top = new Map(); // symbol id -> decl
    const sfs = files.map((f) => program.getSourceFile(abs(f)));
    // top-level declarations
    files.forEach((f, i) => {
      const sf = sfs[i];
      const src = read(R, f);
      out.src[f] = src;
      const names = [];
      const bind = (n, kind) => {
        if (n.kind === K.Identifier) names.push({ node: n, kind });
        else n.forEachChild((c) => (c.kind === K.BindingElement ? bind(c.name, kind) : c.forEachChild((d) => d.kind === K.BindingElement && bind(d.name, kind))));
      };
      out.effects[f] = 0; // top-level statements that do something when the file runs (not a declaration)
      for (const s of sf.statements) {
        if (s.kind === K.VariableStatement) {
          const kind = /^\s*(const|let|var)\b/.exec(src.slice(s.getStart(sf)))?.[1] ?? 'var';
          for (const d of s.declarationList.declarations) bind(d.name, kind);
        } else if ((s.kind === K.FunctionDeclaration || s.kind === K.ClassDeclaration) && s.name) names.push({ node: s.name, kind: s.kind === K.ClassDeclaration ? 'class' : 'function' });
        else if (!/^if \(typeof module/.test(s.getText(sf))) out.effects[f]++;
      }
      const syms = checker.getSymbolAtLocation(names.map((n) => n.node));
      names.forEach((n, j) => {
        const d = { file: f, name: n.node.text, kind: n.kind };
        out.decls.set(`${f}:${d.name}`, d);
        if (syms[j]) top.set(syms[j].id, d);
      });
    });
    const byName = new Map([...out.decls.values()].map((d) => [d.name, d]));
    const FN = new Set([K.FunctionDeclaration, K.FunctionExpression, K.ArrowFunction, K.MethodDeclaration, K.GetAccessor, K.SetAccessor, K.Constructor]);
    const ASSIGN = new Set(
      [
        'EqualsToken',
        'PlusEqualsToken',
        'MinusEqualsToken',
        'AsteriskEqualsToken',
        'AsteriskAsteriskEqualsToken',
        'SlashEqualsToken',
        'PercentEqualsToken',
        'LessThanLessThanEqualsToken',
        'GreaterThanGreaterThanEqualsToken',
        'GreaterThanGreaterThanGreaterThanEqualsToken',
        'AmpersandEqualsToken',
        'BarEqualsToken',
        'CaretEqualsToken',
        'BarBarEqualsToken',
        'AmpersandAmpersandEqualsToken',
        'QuestionQuestionEqualsToken'
      ].map((k) => K[k])
    );
    const loadTime = (n) => {
      for (let p = n.parent; p && p.kind !== K.SourceFile; p = p.parent) if (FN.has(p.kind)) return false;
      return true;
    };
    // how an identifier is written: null (a read), or the node to rewrite and how
    const writeOf = (id) => {
      let n = id;
      while (n.parent.kind === K.ParenthesizedExpression) n = n.parent;
      const p = n.parent;
      if (p.kind === K.BinaryExpression && p.left === n && ASSIGN.has(p.operatorToken.kind)) return { node: p, op: p.operatorToken.getText(), rhs: p.right };
      if ((p.kind === K.PrefixUnaryExpression || p.kind === K.PostfixUnaryExpression) && (p.operator === K.PlusPlusToken || p.operator === K.MinusMinusToken))
        return {
          node: p,
          op: p.operator === K.PlusPlusToken ? '++' : '--',
          prefix: p.kind === K.PrefixUnaryExpression,
          statement: p.parent.kind === K.ExpressionStatement || (p.parent.kind === K.ForStatement && p.parent.incrementor === p)
        };
      // a destructuring target or a for-in/of variable: not rewritten, reported
      for (let q = p; q && q.kind !== K.SourceFile && q.kind !== K.Block; q = q.parent) {
        if (
          q.parent?.kind === K.BinaryExpression &&
          q.parent.left === q &&
          q.parent.operatorToken.kind === K.EqualsToken &&
          (q.kind === K.ArrayLiteralExpression || q.kind === K.ObjectLiteralExpression)
        )
          return { node: q.parent, op: 'destructure' };
        if ((q.parent?.kind === K.ForOfStatement || q.parent?.kind === K.ForInStatement) && q.parent.initializer === q && q.kind !== K.VariableDeclarationList) return { node: q.parent, op: 'for' };
        if (![K.ArrayLiteralExpression, K.ObjectLiteralExpression, K.PropertyAssignment, K.ShorthandPropertyAssignment, K.SpreadElement, K.SpreadAssignment].includes(q.kind)) break;
      }
      return null;
    };
    files.forEach((f, i) => {
      const sf = sfs[i];
      const ids = [],
        shorts = [];
      const walk = (n) => {
        if (n.kind === K.Identifier) {
          if (n.parent.kind === K.ShorthandPropertyAssignment && n.parent.name === n) shorts.push(n);
          else ids.push(n);
        }
        n.forEachChild(walk);
      };
      walk(sf);
      const syms = checker.getSymbolAtLocation(ids);
      const shortSyms = shorts.map((n) => checker.getShorthandAssignmentValueSymbol(n.parent));
      const add = (n, s) => {
        const p = n.parent;
        // `window.x` / `globalThis.x` / `self.x`: the classic global behind a top-level var or function
        if (p.kind === K.PropertyAccessExpression && p.name === n && ['window', 'globalThis', 'self'].includes(p.expression.getText?.(sf))) {
          out.globalProps.push({ file: f, name: n.text, pos: p.getStart(sf), end: p.end, write: !!writeOf(p) });
          return;
        }
        let d = s && top.get(s.id);
        // a page name that is also a DOM global (highlight.js's Highlight): tsc resolves it to lib.dom's, the browser to
        // the page's (a script's top-level const shadows the global); not a property name, and not declared in this page
        const named = p.name === n || p.propertyName === n || p.label === n;
        if (!d && s && !named && byName.has(n.text) && !s.declarations.some((h) => byPath.has(lower(h.path)))) {
          d = byName.get(n.text);
          out.shadowed.add(n.text);
        }
        if (!d || d.file === f) return;
        const w = writeOf(n);
        out.uses.push({
          from: f,
          to: d.file,
          name: d.name,
          kind: d.kind,
          pos: n.getStart(sf),
          end: n.end,
          load: loadTime(n),
          write: w && { op: w.op, start: w.node.getStart(sf), end: w.node.end, rhs: w.rhs && [w.rhs.getStart(sf), w.rhs.end], prefix: w.prefix, statement: w.statement }
        });
      };
      ids.forEach((n, j) => add(n, syms[j]));
      shorts.forEach((n, j) => add(n, shortSyms[j]));
    });
    return out;
  } finally {
    api.close();
  }
}

// the scripts that evaluate code in the page (CDP / executeJavaScript): the page names they use stay on globalThis
const EVALUATORS = ['e2e.js', 'web-e2e.js', 'e2e-lib.js', 'mac-update-e2e.js', 'resources.js', 'smoke-packaged.js', 'latency.js', 'perf.js'];
const idsIn = (t) => t.match(/[A-Za-z_$][\w$]*/g) ?? [];
const e2eText = () =>
  EVALUATORS.filter((f) => fs.existsSync(path.join(__dirname, f)))
    .map((f) => read(__dirname, f))
    .join('\n');
// a page function the e2e may replace with a stub (`playCue = (k) => …`, `window.gotJamEngine = …`): its bridge gets a
// setter too (a function declaration's binding is mutable, and every importer sees the stub, as all scripts did)
const stubbed = (text, name) => new RegExp(`(?:(?<![\\w$.])|(?<![\\w$.])(?:window|globalThis|self)\\.)${name.replace(/\$/g, '\\$')}\\s*=(?![=>])`).test(text);
// and the page names the classic scripts left (theme.js) use: bridged too, and declared for tsc (types/renderer.d.ts)
const classicNames = () => new Set([...CLASSIC].filter((f) => fs.existsSync(path.join(R, f))).flatMap((f) => idsIn(read(R, f).replace(/\/\/.*$|\/\*[\s\S]*?\*\/|\$\{/gm, ''))));
const dualNames = (src) => {
  const m = DUAL.exec(src);
  if (!m) return null;
  const list = m[1].trim();
  return list.startsWith('{')
    ? {
        names: list
          .slice(1, -1)
          .split(',')
          .map((s) => s.trim())
          .filter(Boolean),
        single: null
      }
    : { names: [list], single: list };
};

// what each file gets: imports by file, exports, setters, bridged names, and the write rewrites
function plan(a, e2e = e2eText(), classic = classicNames()) {
  const { files, uses, src } = a;
  // a dual-format file whose top-level code uses page names when it runs (menu.js: its listeners) is a page script
  // first: chained in its place, no longer required by Node (its test reads it through test/classic.js)
  const pageFirst = (f) => DUAL.test(src[f]) && uses.some((u) => u.from === f && u.load && !WORKLET.has(u.to) && !DUAL.test(src[u.to]));
  const leaf = (f) => WORKLET.has(f) || (DUAL.test(src[f]) && !pageFirst(f));
  const P = Object.fromEntries(files.map((f) => [f, { imports: new Map(), exports: new Set(), setters: new Set(), bridge: new Map(), writes: [], leaf: leaf(f), pageFirst: pageFirst(f) }]));
  const manual = [],
    leafGlobals = new Set();
  const imp = (from, to, name) => {
    if (!P[from].imports.has(to)) P[from].imports.set(to, new Set());
    P[from].imports.get(to).add(name);
    P[to].exports.add(name);
  };
  for (const u of uses) {
    // a leaf reads a page name (in a function, after the page ran) through the global bridge, as theme.js does: an import
    // would load the page in Node or in the worklet
    if (P[u.from].leaf && !P[u.to].leaf) {
      if (u.write || u.load) manual.push(`${u.from}: ${u.name} (${u.to}'s) is ${u.write ? 'written' : 'read when the file runs'} by a leaf: by hand`);
      P[u.to].bridge.set(u.name, u.kind);
      leafGlobals.add(u.name);
      continue;
    }
    const hand = u.write && (u.write.op === 'destructure' || u.write.op === 'for');
    if (hand) manual.push(`${u.from}: ${u.name} (${u.to}'s) is a ${u.write.op} target: rewrite by hand`);
    if (u.write && !hand) {
      P[u.to].setters.add(u.name);
      imp(u.from, u.to, `set$${u.name}`);
      P[u.from].writes.push(u);
      if (u.write.op !== '=') imp(u.from, u.to, u.name); // x += 1 reads x too
    } else imp(u.from, u.to, u.name);
  }
  for (const f of files) {
    P[f].dual = dualNames(src[f]);
    for (const n of P[f].dual?.names ?? []) P[f].exports.add(n);
  }
  // the bridge: names the e2e evaluates in the page, and `window.x` / `globalThis.x` of a page name
  const own = new Map([...a.decls.values()].map((d) => [d.name, d]));
  for (const n of new Set(idsIn(e2e))) {
    const d = own.get(n);
    if (d) P[d.file].bridge.set(n, d.kind === 'function' && stubbed(e2e, n) ? 'stub' : d.kind);
  }
  const fromClassic = [...classic].filter((n) => own.has(n));
  for (const n of fromClassic) P[own.get(n).file].bridge.set(n, own.get(n).kind);
  for (const g of a.globalProps) {
    const d = own.get(g.name);
    if (!d) continue; // window.pingFloyd, window.open: the real globals
    if (g.write)
      P[d.file].bridge.set(g.name, d.kind); // window.x = …: kept, x stays a global
    else {
      // window.x / globalThis.x of a page name (a guard for a later file's function): x itself, imported
      P[g.file].writes.push({ name: g.name, write: { op: 'name', start: g.pos, end: g.end } });
      if (d.file !== g.file) imp(g.file, d.file, g.name);
    }
  }
  for (const f of files) if (P[f].leaf && [...P[f].imports.keys()].some((t) => !P[t].leaf)) manual.push(`${f} is a leaf (Node requires it, or it is a worklet) but imports page names`);
  // the chain: each non-leaf file's first import is the non-leaf file before it, then the leaves between them
  let prev = null,
    leaves = [];
  for (const f of files) {
    if (P[f].leaf) leaves.push(f);
    else {
      P[f].chain = [prev, ...leaves].filter(Boolean);
      prev = f;
      leaves = [];
    }
  }
  return { P, entry: prev, fromClassic, leafGlobals, manual: manual.concat(leaves.map((f) => `${f} is after the last chained file: nothing loads it`)) };
}

// the source between start and end with the write rewrites inside it applied (nested ones too)
function rewrite(src, writes, start = 0, end = src.length) {
  let out = '',
    at = start;
  const inner = writes.filter((u) => u.write.start >= start && u.write.end <= end).sort((x, y) => x.write.start - y.write.start);
  for (const u of inner) {
    const w = u.write;
    if (w.start < at) continue; // nested in an earlier one: done there
    out += src.slice(at, w.start);
    const set = `set$${u.name}`,
      rhs =
        w.rhs &&
        rewrite(
          src,
          writes.filter((x) => x !== u),
          w.rhs[0],
          w.rhs[1]
        );
    if (w.op === 'name') out += u.name;
    else if (w.op === '=') out += `${set}(${rhs})`;
    else if (['||=', '&&=', '??='].includes(w.op)) out += `(${u.name} ${w.op.slice(0, -1)} ${set}(${rhs}))`;
    else if (w.op === '++' || w.op === '--') out += w.prefix || w.statement ? `${set}(${u.name} ${w.op[0]} 1)` : `(${set}(${u.name} ${w.op[0]} 1) ${w.op[0] === '+' ? '-' : '+'} 1)`;
    else out += `${set}(${u.name} ${w.op.slice(0, -1)} (${rhs}))`;
    at = w.end;
  }
  return out + src.slice(at, end);
}

// a file's new text
function moduleOf(f, a, { P }) {
  const p = P[f],
    order = a.files;
  let src = rewrite(a.src[f], p.writes)
    // the comments that said so: a `/* global … */` line is the imports now, and a classic script a module
    .replace(/^\/\* global [^*]*\*\/\n/m, '')
    .replace(/A classic script sharing app\.js's globals/g, "A page module importing app.js's names")
    .replace(/A classic script/g, 'A page module');
  const lines = [];
  // the chain as bare imports (the file before this one, then the leaves between), then the names
  for (const c of p.chain ?? []) lines.push(`import './${c}';`);
  for (const [from, names] of [...p.imports].sort(([x], [y]) => order.indexOf(x) - order.indexOf(y))) lines.push(`import { ${[...names].join(', ')} } from './${from}';`);
  const tail = [];
  for (const n of p.setters) tail.push(`function set$${n}(v) {\n  return (${n} = v);\n}`);
  if (p.bridge.size) {
    const entries = [...p.bridge].map(([n, kind]) =>
      kind === 'let' || kind === 'var'
        ? `${n}: { get: () => ${n}, set: (v) => (${n} = v) }`
        : kind === 'stub'
          ? `${n}: {\n get: () => ${n},\n // @ts-expect-error: the e2e stubs this function\n set: (v) => (${n} = v)\n}`
          : `${n}: { get: () => ${n} }`
    );
    tail.push(
      // own properties only: a named element (an id like "dms") is on the prototype, and the page name shadowed it before too
      `// S4's global bridge: the e2e scripts' page.evaluate and theme.js (a classic script) reach these as globals (shrink it)\nObject.entries({ ${entries.join(', ')} }).forEach(([k, d]) => Object.hasOwn(globalThis, k) || Object.defineProperty(globalThis, k, { ...d, configurable: true }));`
    );
  }
  const exp = [...p.exports];
  const end = [...tail, exp.length ? `export { ${exp.join(', ')} };` : ''].filter(Boolean).join('\n');
  if (p.dual) src = src.replace(DUAL, () => end);
  else if (end) src = `${src.replace(/\n*$/, '\n')}\n${end}\n`;
  if (lines.length) {
    // after the file's opening comment lines
    const head = /^(?:(?:\/\/[^\n]*|\/\*[\s\S]*?\*\/)[ \t]*\n)*/.exec(src)[0];
    src = `${head}${lines.join('\n')}\n${src.slice(head.length)}`;
  }
  return src;
}

// the page's module scripts become one: the chain's last file, where the first of them was
function htmlOf(html, a, entry) {
  const mods = new Set(a.files);
  let first = true;
  return html.replace(/^([ \t]*)<script src="([^"?]+)"><\/script>[^\n]*\n/gm, (line, indent, f) => {
    if (!mods.has(f)) return line;
    if (!first) return '';
    first = false;
    return `${indent}<script type="module" src="${entry}"></script>\n`;
  });
}

// the order the browser runs the modules in (the spec's depth-first walk: a file runs after its imports, unless it is
// already on the stack), for the self-check that the chain keeps index.html's order
function runOrder(dir, entry) {
  const out = [],
    seen = new Set();
  const visit = (f) => {
    if (seen.has(f)) return;
    seen.add(f);
    for (const [, d] of read(dir, f).matchAll(/^import (?:[^;]*? from )?'\.\/([\w-]+\.js)';/gm)) visit(d);
    out.push(f);
  };
  visit(entry);
  return out;
}

// what the module files' readers outside the page need: [file, old text, new text], each must match once
const ESM_LINES = String.raw`/^(?:import|export) [^;]*;/gm`;
const TOOLING = (entry, singles) => [
  [
    'scripts/check-scripts.js',
    `const order = [...html.matchAll(/<script\\b[^>]*\\bsrc="([^"?]+)/g)].map((m) => m[1]);`,
    `// the load order: the classic scripts, and a module script's chain (its bare imports: the module before it, then the
// leaf modules between them; scripts/esm-codemod.js)
const chainOf = (f) => {
  const bare = [...read(dir, f).matchAll(/^import '\\.\\/([\\w-]+\\.js)';/gm)].map((m) => m[1]);
  return [...(bare.length ? chainOf(bare[0]) : []), ...bare.slice(1), f];
};
const order = [...html.matchAll(/<script\\b([^>]*)\\bsrc="([^"?]+)/g)].flatMap(([, attrs, f]) => (/type="module"/.test(attrs) ? chainOf(f) : [f]));`
  ],
  [
    'scripts/check-scripts.js',
    `// The page's classic scripts share one global scope, so compile them as one script, in index.html's order: a syntax
// error, or a top-level let/const/class declared in two files (a SyntaxError in the browser), fails here. So does a
// top-level function declared in two files: the browser lets the later one replace the earlier, silently.`,
    `// The page's scripts (theme.js, rules.js, then the modules in their chain's order, imports and exports blanked) compiled
// as one script: a syntax error fails here, and so does a top-level name declared in two files (modules since S4, #503:
// two would compile, but one name for one thing keeps the imports and the global bridge unambiguous).`
  ],
  // compiled together as one script: their import and export statements blanked
  ['scripts/check-scripts.js', 'const src = files.map((f) => read(dir, f));', `const src = files.map((f) => read(dir, f).replace(${ESM_LINES}, (s) => s.replace(/[^\\n]/g, ' ')));`],
  ['scripts/stamp-build.js', "[index, `app.js?v=${build}`, 'index.html'],", `[index, \`${entry}?v=\${build}\`, 'index.html'],`],
  ['scripts/stamp-build.test.js', 'assert.match(index, /src="app\\.js\\?v=abc1234"/);', `assert.match(index, /src="${entry.replace('.', '\\.')}\\?v=abc1234"/);`],
  [
    'scripts/stamp-build.test.js',
    `['index.html', (t) => t.replace('src="app.js"', 'src="App.js"'), ['index.html has no app.js?v=abc1234']],`,
    `['index.html', (t) => t.replace('src="${entry}"', 'src="Boot.js"'), ['index.html has no ${entry}?v=abc1234']],`
  ],
  ...singles.map(([f, name]) => ['test/host.test.js', `require('../renderer/${f.replace(/\.js$/, '')}')`, `require('../renderer/${f.replace(/\.js$/, '')}').${name}`])
];
// the tests that run a page file (or a piece of it) in a vm read it through test/classic.js: imports and exports blanked
const CLASSIC_JS = `// A renderer file's text as the classic script it was before ES modules (#503), for the tests that run it, or a piece of
// it, in a vm: an import's names come from the global scope again (the vm context's, or undefined), and the exports and
// bare imports are blanked. Line numbers are kept.
const fs = require('fs');
const path = require('path');

module.exports = (f) =>
  fs
    .readFileSync(path.join(__dirname, '../renderer', f), 'utf8')
    .replace(/^import (\\{[^}]*\\}) from '[^']*';/gm, 'var $1 = globalThis;')
    .replace(${ESM_LINES}, (s) => s.replace(/[^\\n]/g, ' '));
`;
const READ_RENDERER = /fs\.readFileSync\(path\.join\(__dirname, '\.\.\/renderer(?:\/([\w-]+\.js)'|', (\w+))\), 'utf8'\)/g;

function patchTooling(entry, singles, firsts) {
  const todo = [];
  for (const [f, from, to] of TOOLING(entry, singles)) {
    const file = path.join(ROOT, f),
      text = read(file);
    if (text.split(from).length !== 2) todo.push(`${f}: expected once: ${from}`);
    else
      fs.writeFileSync(
        file,
        text.replace(from, () => to)
      );
  }
  fs.writeFileSync(path.join(ROOT, 'test', 'classic.js'), CLASSIC_JS);
  for (const f of fs.readdirSync(path.join(ROOT, 'test')).filter((f) => f.endsWith('.test.js'))) {
    const file = path.join(ROOT, 'test', f),
      text = read(file);
    let next = text.replace(READ_RENDERER, (_, name, v) => `require('./classic')(${name ? `'${name}'` : v})`);
    // a page-first file's names (menu.js menuNav): its classic text run in a vm, as the other page files' tests do
    for (const [f, names] of firsts)
      next = next.replace(
        new RegExp(`require\\('\\.\\./renderer/${f.replace(/\.js$/, '')}(?:\\.js)?'\\)`, 'g'),
        () => `require('vm').runInNewContext(\`\${require('./classic')('${f}')}\\n({ ${names.join(', ')} })\`, {})`
      );
    if (next !== text) fs.writeFileSync(file, next);
  }
  return todo;
}

{
  // self-checks (as typecheck.js): the write rewrites, nested ones too; one module script where the first was
  const assert = require('assert');
  const at = (src, name, op, text, rhs, extra) => {
    const start = src.indexOf(text);
    return { name, write: { op, start, end: start + text.length, rhs: rhs && [src.indexOf(rhs, start + name.length), src.indexOf(rhs, start + name.length) + rhs.length], ...extra } };
  };
  const src = 'a = b = 1; a += 2; x(a++); a ??= 3; window.f?.();';
  const w = [
    at(src, 'a', '=', 'a = b = 1', 'b = 1'),
    at(src, 'b', '=', 'b = 1', '1'),
    at(src, 'a', '+=', 'a += 2', '2'),
    at(src, 'a', '++', 'a++', null, { prefix: false, statement: false }),
    at(src, 'a', '??=', 'a ??= 3', '3'),
    at(src, 'f', 'name', 'window.f')
  ];
  assert.strictEqual(rewrite(src, w), 'set$a(set$b(1)); set$a(a + (2)); x((set$a(a + 1) - 1)); (a ?? set$a(3)); f?.();');
  const html = '<head>\n  <script src="theme.js"></script>\n</head>\n  <script src="a.js"></script>\n<script src="b.js"></script>\n</body>\n';
  assert.strictEqual(htmlOf(html, { files: ['a.js', 'b.js'] }, 'b.js'), '<head>\n  <script src="theme.js"></script>\n</head>\n  <script type="module" src="b.js"></script>\n</body>\n');
}

module.exports = { analyze, plan, rewrite, moduleOf, htmlOf, runOrder };

// the import graph's strongly connected components of more than one file (Tarjan): the cycles
function cycles(files, edges) {
  const idx = new Map(),
    low = new Map(),
    stack = [],
    on = new Set(),
    out = [];
  let i = 0;
  const visit = (v) => {
    idx.set(v, i);
    low.set(v, i++);
    stack.push(v);
    on.add(v);
    for (const w of edges.get(v) ?? []) {
      if (!idx.has(w)) {
        visit(w);
        low.set(v, Math.min(low.get(v), low.get(w)));
      } else if (on.has(w)) low.set(v, Math.min(low.get(v), idx.get(w)));
    }
    if (low.get(v) === idx.get(v)) {
      const c = [];
      let w;
      do (on.delete((w = stack.pop())), c.push(w));
      while (w !== v);
      if (c.length > 1) out.push(c.sort((x, y) => files.indexOf(x) - files.indexOf(y)));
    }
  };
  for (const f of files) if (!idx.has(f)) visit(f);
  return out;
}

// the dependency report (markdown): the graph, cycles, load-order constraints, what the codemod does and doesn't
function reportOf({ a, pl }) {
  const { files, uses } = a,
    { P } = pl;
  const edges = new Map(files.map((f) => [f, [...P[f].imports.keys()]]));
  const n = (f) => f.replace(/\.js$/, '');
  const load = new Map();
  for (const u of uses.filter((u) => u.load)) load.set(`${u.from} ← ${u.to}`, [...(load.get(`${u.from} ← ${u.to}`) ?? []), u.name]);
  const later = uses.filter((u) => files.indexOf(u.to) > files.indexOf(u.from));
  const bridged = files.flatMap((f) => [...P[f].bridge.keys()]);
  const L = [`### ${a.page}: ${files.length} modules, entry \`${pl.entry}\``, ''];
  L.push(`Order: ${files.map((f) => (P[f].leaf ? `(${n(f)})` : n(f))).join(' → ')}  (in parentheses: leaves, not chained)`, '');
  L.push(
    `**Graph** (${uses.length} cross-file references, ${[...edges.values()].reduce((s, e) => s + e.length, 0)} file→file edges; a file: the files it imports names from, and how many names):`,
    ''
  );
  for (const f of files) if (P[f].imports.size) L.push(`- ${n(f)}: ${[...P[f].imports].map(([t, s]) => `${n(t)} ${s.size}`).join(', ')}`);
  const cyc = cycles(files, edges);
  L.push('', `**Cycles** (strongly connected parts of the name graph; the chain keeps their order): ${cyc.length ? cyc.map((c) => c.map(n).join(', ')).join(' / ') : 'none'}`);
  L.push(`Back references (an earlier file uses a later one's name, in a callback): ${later.length}, ${new Set(later.map((u) => `${u.from}>${u.to}`)).size} file pairs.`, '');
  L.push(
    `**Load-order side effects:** files with top-level statements that run code: ${files
      .filter((f) => a.effects[f])
      .map((f) => `${n(f)} ${a.effects[f]}`)
      .join(', ')}.`
  );
  const ahead = uses.filter((u) => u.load && files.indexOf(u.to) > files.indexOf(u.from));
  L.push(
    `Load-time uses of another file's names (these need the order; ${ahead.length ? `**${ahead.length} reach a later file: fix by hand**` : 'every one reaches an earlier file'}): ${[...load].map(([k, v]) => `${k.replace(/\.js/g, '')} (${[...new Set(v)].join(', ')})`).join('; ') || 'none'}.`,
    ''
  );
  L.push(
    `**Rewritten:** ${uses.filter((u) => u.write).length} cross-file writes through setters (${files.flatMap((f) => [...P[f].setters].map((s) => `${n(f)}.${s}`)).join(', ') || 'none'}); ${a.globalProps.filter((g) => P[g.file].writes.some((w) => w.write.start === g.pos)).length} \`window.x\`/\`globalThis.x\` reads of a page function now the function itself.`
  );
  L.push(
    `**Global bridge:** ${bridged.length} names stay on globalThis for the e2e's page.evaluate and theme.js (${pl.fromClassic.join(', ') || 'none'}) and the leaves (${[...pl.leafGlobals].join(', ') || 'none'}).`
  );
  const firsts = files.filter((f) => P[f].pageFirst);
  if (firsts.length) L.push(`**Page-first dual-format files** (chained; their Node test runs their classic text in a vm): ${firsts.map(n).join(', ')}.`);
  if (pl.manual.length) L.push('', `**By hand:**`, ...pl.manual.map((m) => `- ${m}`));
  L.push(`**Page names that are also DOM globals** (imported by name, as the page's const shadowed them): ${[...a.shadowed].join(', ') || 'none'}.`);
  return L.join('\n');
}

async function main() {
  const report = process.argv.includes('--report');
  const results = [];
  for (const page of ['index.html', 'status.html']) {
    const a = await analyze(page);
    const pl = plan(a);
    results.push({ a, pl });
    if (report) continue;
    for (const f of a.files) fs.writeFileSync(path.join(R, f), moduleOf(f, a, pl));
    fs.writeFileSync(path.join(R, page), htmlOf(read(R, page), a, pl.entry));
  }
  if (!report) {
    const [index] = results;
    const singles = results.flatMap(({ a, pl }) => a.files.filter((f) => pl.P[f].dual?.single).map((f) => [f, pl.P[f].dual.single]));
    const firsts = results.flatMap(({ a, pl }) => a.files.filter((f) => pl.P[f].pageFirst).map((f) => [f, pl.P[f].dual.names]));
    index.pl.manual.push(...patchTooling(index.pl.entry, singles, firsts));
    const globals = [...new Set([...index.pl.fromClassic, ...index.pl.leafGlobals])];
    if (globals.length)
      fs.appendFileSync(
        path.join(ROOT, 'types', 'renderer.d.ts'),
        `\n// the module names theme.js (a classic script: it runs before the first paint) and the leaf modules (ui.js, composer.js:\n// Node requires them) read: on globalThis (the bridge)\ndeclare var ${globals.map((n) => `${n}: any`).join(', ')};\n`
      );
    const changed = results.flatMap(({ a }) => a.files.map((f) => path.join(R, f)));
    require('child_process').execFileSync(process.execPath, [require.resolve('prettier/bin/prettier.cjs'), '--write', '--log-level', 'warn', ...changed, 'scripts', 'test'], {
      cwd: ROOT,
      stdio: 'inherit'
    });
    // self-check: the browser's run order keeps index.html's for every chained file; a leaf may run earlier (it is pure)
    for (const { a, pl } of results) {
      const ran = runOrder(R, pl.entry),
        chained = (list) => list.filter((f) => !pl.P[f].leaf);
      if (chained(ran).join() !== chained(a.files).join()) throw new Error(`${a.page}: the modules would run as ${ran.join(', ')}`);
      const lost = a.files.filter((f) => !ran.includes(f));
      if (lost.length) throw new Error(`${a.page}: nothing imports ${lost.join(', ')}`);
      const early = ran.filter((f, i) => pl.P[f].leaf && i < a.files.indexOf(f));
      if (early.length) pl.notes = [`leaves that now run earlier than listed (pure, so harmless): ${early.join(', ')}`];
    }
  }
  if (report) return console.log(results.map(reportOf).join('\n\n'));
  for (const { a, pl } of results)
    console.log(`${a.page}: ${a.files.length} modules, entry ${pl.entry}; ${pl.manual.length} to do by hand${[...pl.manual, ...(pl.notes ?? [])].map((m) => `\n  ${m}`).join('')}`);
}
if (require.main === module)
  main().catch((e) => {
    console.error(e);
    process.exit(1);
  });
