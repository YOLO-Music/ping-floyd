// Checks the stylesheets (in npm test via check-css.test.js; `node scripts/check-css.js` prints the same):
// (a) every .class and #id a selector names is used: a string or attribute in renderer/*.js|ts|html|svelte or the e2e scripts, or
//     after a `stem-${` template prefix (highlight.js's `tok-${cls}`); (c) no `X[hidden] { display: none }` (the global
//     `[hidden] { display: none !important }` covers it); (d) element-only selectors use only ELEMENTS; (f) no raw value
//     where a token exists (#772): a hex colour, a px font-size or radius, a drop shadow in a literal colour, or a padding
//     or gap equal to a --s-* step. Token files and custom properties (`--x: …`) define them; ALLOW's effects are exempt.
//     Warns only: (e) a top-level selector written twice outside an at-rule (strict after 0.4.0: open PRs add some).
const fs = require('fs');
const path = require('path');

const ROOT = path.join(__dirname, '..');
const TOKENS = 'renderer/tokens.css'; // the :root and theme blocks: every raw value lives here
const CSS = [TOKENS, 'renderer/style.css', 'renderer/fader.css', 'renderer/menu.css', 'renderer/status.css', 'renderer/overlay.css'];
// (f)'s exemptions: the code-highlight colours, the rainbow accent swatch, and the effects (magic words, the parties) with their own palettes and sizes
const ALLOW = /\.(?:tok-|accent-custom|mw(?![\w-])|mw-(?!tile|row|chip)|beth|baby-(?:party|banner|rattle|paci)|choco)/;
const SOURCES = () => [
  ...fs
    .readdirSync(path.join(ROOT, 'renderer'))
    .filter((f) => /\.(js|ts|html|svelte)$/.test(f))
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

// the px steps of a scale in the :root rules: scale(tokens.css, 's') → Map '8px' → '--s-2'
function scale(css, prefix) {
  const out = new Map();
  for (const r of rules(css).filter((r) => r.sel.startsWith(':root')))
    for (const m of r.body.matchAll(new RegExp(`(--${prefix}-[\\w-]+)\\s*:\\s*(\\d+px)\\s*;`, 'g'))) if (!out.has(m[2])) out.set(m[2], m[1]);
  return out;
}

// (f) ['file:line: …'] for each raw value where a token exists; space and type: scale() of the spacing and type steps
function raw(css, file, space = new Map(), type = new Map()) {
  const out = [];
  for (const r of rules(css).filter((r) => !ALLOW.test(r.sel))) {
    for (const m of r.body.matchAll(/(?:^|;)\s*([\w-]+)\s*:\s*([^;]+)/g)) {
      const [, prop] = m,
        value = m[2].trim(),
        at = `${file}:${r.line + r.body.slice(0, m.index + m[0].indexOf(prop)).split('\n').length - 1}: ${prop}: ${value}`;
      if (prop.startsWith('--')) continue; // a token's definition
      if (/#[0-9a-fA-F]{3,8}\b/.test(value)) out.push(`${at}: a raw colour: use a token (tokens.css)`);
      if (/^font(-size)?$/.test(prop) && /(^|[\s/])\d*\.?\d+px\b/.test(value) && !value.includes('(')) out.push(`${at}: a raw size: use ${type.get(value) ?? '--fs-*'}`);
      if (/^border(-[a-z]+)*-radius$/.test(prop) && /\b(?!0px)\d*\.?\d+px\b/.test(value)) out.push(`${at}: a raw radius: use --r-*`);
      if (prop === 'box-shadow')
        for (const l of parts(value)) {
          const len = l.replace(/\w+\([^)]*\)/g, '').match(/-?\d*\.?\d+(px)?\b/g) ?? []; // x, y, blur
          if (!/^inset\b/.test(l) && parseFloat(len[2] ?? '0') > 0 && /rgba?\(|#[0-9a-fA-F]{3,8}\b|\bblack\b/.test(l)) out.push(`${at}: a raw drop shadow: use --elev-*`);
        }
      if (/^(padding(-[a-z]+)*|(row-|column-)?gap)$/.test(prop)) for (const v of value.split(/\s+/)) if (space.has(v)) out.push(`${at}: ${v} is var(${space.get(v)})`);
    }
  }
  return [...new Set(out)];
}

function checkAll() {
  const isUsed = used(SOURCES().map((f) => fs.readFileSync(path.join(ROOT, f), 'utf8')));
  const read = (f) => fs.readFileSync(path.join(ROOT, f), 'utf8');
  const space = scale(read(TOKENS), 's'),
    type = scale(read(TOKENS), 'fs');
  const errors = [],
    warnings = [];
  for (const f of CSS) {
    errors.push(...check(read(f), f, isUsed), ...(f === TOKENS ? [] : raw(read(f), f, space, type)));
    warnings.push(...duplicates(read(f), f));
  }
  return { errors, warnings };
}

module.exports = { rules, check, duplicates, scale, raw, used, checkAll };

if (require.main === module) {
  const { errors, warnings } = checkAll();
  if (warnings.length) console.log(`${warnings.length} warning(s), report only (duplicate selectors):\n  ${warnings.join('\n  ')}`);
  if (errors.length) {
    console.error(errors.join('\n'));
    process.exit(1);
  }
  console.log('check-css: ok');
}
