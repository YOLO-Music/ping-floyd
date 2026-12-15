// Checks renderer/style.css and status.css (in npm test via check-css.test.js; `node scripts/check-css.js` prints the same):
// (a) every .class and #id a selector names is used: a string or attribute in renderer/*.js|html or the e2e scripts, or
//     after a `stem-${` template prefix (highlight.js's `tok-${cls}`); (c) no `X[hidden] { display: none }` (the global
//     `[hidden] { display: none !important }` covers it); (d) element-only selectors use only ELEMENTS. Warns only:
//     (e) a top-level selector written twice outside an at-rule (strict after 0.4.0: open PRs add some), and (b) a hex
//     color equal to a :root token outside :root.
const fs = require('fs');
const path = require('path');

const ROOT = path.join(__dirname, '..');
const CSS = ['renderer/style.css', 'renderer/status.css'];
const SOURCES = () => [
  ...fs
    .readdirSync(path.join(ROOT, 'renderer'))
    .filter((f) => /\.(js|html)$/.test(f))
    .map((f) => `renderer/${f}`),
  'scripts/e2e.js',
  'scripts/web-e2e.js'
];
// the element names a selector with no class or id may use (styles for every one of them, app-wide)
const ELEMENTS = new Set(['html', 'body', 'h2', 'input', 'select', 'button', 'kbd', 'ul', 'ol', 'dialog']);

// Style rules as {sel, body, line, top}: top = not inside @media/@supports/@starting-style. Comments blanked first
// (lengths kept, so lines stay right); @keyframes and other at-rules with declarations are skipped.
function rules(css) {
  css = css.replace(/\/\*[\s\S]*?\*\//g, (c) => c.replace(/[^\n]/g, ' '));
  const out = [];
  const line = (at) => css.slice(0, at).split('\n').length;
  let i = 0,
    start = 0,
    depth = 0;
  const close = (from) => {
    // index after the } matching the { at from
    let d = 0,
      q = null;
    for (let j = from; j < css.length; j++) {
      const c = css[j];
      if (q) {
        if (c === '\\') j++;
        else if (c === q) q = null;
      } else if (c === '"' || c === "'") q = c;
      else if (c === '{') d++;
      else if (c === '}' && --d === 0) return j + 1;
    }
    return css.length;
  };
  while (i < css.length) {
    const c = css[i];
    if (c === '"' || c === "'") {
      for (i++; i < css.length && css[i] !== c; i += css[i] === '\\' ? 2 : 1);
      i++;
    } else if (c === ';')
      start = ++i; // a statement at-rule (@import)
    else if (c === '}') {
      depth--;
      start = ++i;
    } else if (c === '{') {
      const prelude = css.slice(start, i).trim(),
        at = start + css.slice(start, i).search(/\S/);
      if (/^@(media|supports|starting-style|container|layer)\b/.test(prelude)) {
        depth++;
        start = ++i;
      } else {
        const end = close(i);
        if (!prelude.startsWith('@')) out.push({ sel: prelude.replace(/\s+/g, ' '), body: css.slice(i + 1, end - 1), line: line(at), top: depth === 0 });
        start = i = end;
      }
    } else i++;
  }
  return out;
}

// a selector list's parts, split on top-level commas only (`:is(a, b)` stays whole)
function parts(sel) {
  const out = [];
  let d = 0,
    from = 0;
  for (let i = 0; i < sel.length; i++) {
    if (sel[i] === '(' || sel[i] === '[') d++;
    else if (sel[i] === ')' || sel[i] === ']') d--;
    else if (sel[i] === ',' && d === 0) {
      out.push(sel.slice(from, i).trim());
      from = i + 1;
    }
  }
  return [...out, sel.slice(from).trim()];
}

const names = (sel, mark) => [...sel.replace(/\[[^\]]*\]/g, '').matchAll(mark === '.' ? /\.(-?[_a-zA-Z][\w-]*)/g : /#(-?[_a-zA-Z][\w-]*)/g)].map((m) => m[1]);

// What the sources can name: every word inside a string, template or attribute value, and every `stem-${` prefix.
// shortcut: quotes are matched by regex (a stray ' in a comment eats that line only); a parser if that ever misses a name
function used(srcs) {
  const words = new Set(),
    stems = new Set();
  for (const src of srcs) {
    for (const m of src.matchAll(/'(?:\\.|[^'\\\n])*'|"(?:\\.|[^"\\\n])*"|`(?:\\.|[^`\\])*`/g)) {
      for (const w of m[0].matchAll(/[\w-]+/g)) words.add(w[0]);
    }
    for (const s of src.matchAll(/([\w-]+-)\$\{/g)) stems.add(s[1]); // `${` is only ever in a template
  }
  return (name) => words.has(name) || [...stems].some((s) => name.startsWith(s));
}

// Errors for one stylesheet: check(css, file, isUsed) → ['file:line: …']
function check(css, file, isUsed = () => true) {
  const errs = [];
  for (const r of rules(css)) {
    const at = `${file}:${r.line}`;
    for (const p of parts(r.sel)) {
      for (const n of names(p, '.')) if (!isUsed(n)) errs.push(`${at}: .${n} is in no script or page (a dead rule, or a name to fix)`);
      for (const n of names(p, '#')) if (!isUsed(n)) errs.push(`${at}: #${n} is in no script or page (a dead rule, or a name to fix)`);
      if (/[^\s(]\[hidden\]$/.test(p) && /display:\s*none\s*(;|$)/.test(r.body.trim())) errs.push(`${at}: ${p} { display: none } repeats the global [hidden] rule: delete it`);
      const bare = p.replace(/\[[^\]]*\]/g, '');
      if (!/[.#]/.test(bare)) {
        for (const m of bare.matchAll(/(?:^|[\s>+~(])([a-z][a-z0-9]*)(?![\w-])/g))
          if (!ELEMENTS.has(m[1])) errs.push(`${at}: "${p}" styles every <${m[1]}>: scope it with a class (or add it to ELEMENTS in check-css.js)`);
      }
    }
  }
  return [...new Set(errs)];
}

// (e) ['file:line: "sel" is also at line N: merge them'] for a top-level selector written twice outside an at-rule
function duplicates(css, file) {
  const out = [],
    seen = new Map();
  for (const r of rules(css).filter((r) => r.top && !r.sel.startsWith(':root'))) {
    if (seen.has(r.sel)) out.push(`${file}:${r.line}: "${r.sel}" is also at line ${seen.get(r.sel)}: merge them`);
    else seen.set(r.sel, r.line);
  }
  return out;
}

// (b) hex colors outside :root equal to a :root token: tokensOf(style.css) → Map hex → names; then
// hexWarnings(css, file, tokens) → ['file:line: #hex is var(--a) / var(--b)']
function tokensOf(css) {
  const tokens = new Map();
  for (const r of rules(css).filter((r) => r.sel === ':root')) {
    for (const m of r.body.matchAll(/(--[\w-]+)\s*:\s*(#[0-9a-fA-F]{3,8})\b/g)) {
      const hex = m[2].toLowerCase();
      tokens.set(hex, [...(tokens.get(hex) ?? []), m[1]]);
    }
  }
  return tokens;
}

function hexWarnings(css, file, tokens) {
  const out = [];
  for (const r of rules(css).filter((r) => r.sel !== ':root')) {
    for (const m of r.body.matchAll(/#[0-9a-fA-F]{3,8}\b/g)) {
      const t = tokens.get(m[0].toLowerCase());
      if (t) out.push(`${file}:${r.line + r.body.slice(0, m.index).split('\n').length - 1}: ${m[0]} is ${t.map((n) => `var(${n})`).join(' / ')}`);
    }
  }
  return out;
}

function checkAll() {
  const isUsed = used(SOURCES().map((f) => fs.readFileSync(path.join(ROOT, f), 'utf8')));
  const read = (f) => fs.readFileSync(path.join(ROOT, f), 'utf8');
  const tokens = tokensOf(read(CSS[0])); // status.css uses style.css's tokens
  const errors = [],
    warnings = [];
  for (const f of CSS) {
    errors.push(...check(read(f), f, isUsed));
    warnings.push(...duplicates(read(f), f), ...hexWarnings(read(f), f, tokens));
  }
  return { errors, warnings };
}

module.exports = { rules, check, duplicates, tokensOf, hexWarnings, used, checkAll };

if (require.main === module) {
  const { errors, warnings } = checkAll();
  if (warnings.length) console.log(`${warnings.length} warning(s), report only (duplicate selectors, hex colors equal to a :root token):\n  ${warnings.join('\n  ')}`);
  if (errors.length) {
    console.error(errors.join('\n'));
    process.exit(1);
  }
  console.log('check-css: ok');
}
