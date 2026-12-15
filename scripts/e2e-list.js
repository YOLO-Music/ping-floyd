// Lists the e2e checks by name, read from the scripts' text (requiring e2e.js would load Electron): every
// `check('…'`, `check("…"` and `check(`…``, grouped by file and by the function it sits in (a `${…}` stays as written).
// Usage: node scripts/e2e-list.js [files...]  (default scripts/e2e.js and scripts/web-e2e.js). No dependencies.
// shortcut: its own check-name parser, a second copy of #234's `checkNames` (scripts/e2e-unrun.js); once #234 is on main,
// build this on `checkNames` (or the other way round) so the two can't drift.
const fs = require('fs');
const path = require('path');

// the string literal starting at s[i] (a quote or backtick); returns [its text as written, the index after it]
function literal(s, i) {
  const q = s[i];
  let j = i + 1;
  while (j < s.length && s[j] !== q) {
    if (s[j] === '\\') j += 2;
    else if (q === '`' && s[j] === '$' && s[j + 1] === '{') j = expr(s, j + 2);
    else j++;
  }
  return [s.slice(i + 1, j), j + 1];
}

// skips a `${…}` expression from just inside its brace, nested strings and braces included; returns the index after `}`
function expr(s, j) {
  for (let depth = 1; j < s.length && depth;) {
    const c = s[j];
    if (c === '\'' || c === '"' || c === '`') j = literal(s, j)[1];
    else { depth += c === '{' ? 1 : c === '}' ? -1 : 0; j++; }
  }
  return j;
}

function list(src) {
  const out = []; // [function name, check name]
  const fns = [...src.matchAll(/^(?:async\s+)?function\*?\s+([\w$]+)/gm)];
  for (const m of src.matchAll(/\bcheck\(\s*(?=['"`])/g)) {
    const start = m.index + m[0].length;
    const fn = fns.filter((f) => f.index < m.index).pop();
    out.push([fn ? fn[1] : '(top level)', literal(src, start)[0].replace(/\\(['"`\\])/g, '$1')]);
  }
  return out;
}

if (require.main === module) {
  const root = path.join(__dirname, '..');
  const files = process.argv.slice(2);
  for (const file of files.length ? files : ['scripts/e2e.js', 'scripts/web-e2e.js']) {
    const checks = list(fs.readFileSync(path.resolve(root, file), 'utf8'));
    console.log(`\n${file}: ${checks.length} checks`);
    let last;
    for (const [fn, name] of checks) {
      if (fn !== last) console.log(`  ${fn}`);
      last = fn;
      console.log(`    - ${name}`);
    }
  }
}

module.exports = { list };
