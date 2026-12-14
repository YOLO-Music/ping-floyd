// CI: every production dependency in the given package-lock.json files has a permissive license (the owner's rule: no
// GPL/LGPL/AGPL/SSPL/BUSL/commercial code in the app). Reads the lockfile's `license` fields, installs nothing; a
// missing or unknown license fails too. Usage: node scripts/license-check.js package-lock.json server/package-lock.json
const assert = require('assert');
const fs = require('fs');

const OK = new Set(['MIT', 'MIT-0', 'ISC', 'BSD-2-Clause', 'BSD-3-Clause', 'Apache-2.0', '0BSD', 'BlueOak-1.0.0',
  'Python-2.0', 'CC0-1.0', 'Unlicense', 'WTFPL', 'Zlib', 'CC-BY-4.0']);

// an SPDX expression: OR passes if either side does, AND only if both; "X WITH exception" counts as X
function permissive(expr) {
  const js = String(expr || '').replace(/\s+WITH\s+[\w.+-]+/g, '')
    .replace(/[\w.+-]+/g, (id) => id === 'AND' ? '&&' : id === 'OR' ? '||' : OK.has(id) ? '1' : '0');
  if (!/^[01()&|\s]+$/.test(js)) return false;
  try { return !!Function(`return (${js})`)(); } catch { return false; }
}

assert(permissive('MIT') && permissive('(MIT OR GPL-3.0)') && permissive('Apache-2.0 WITH LLVM-exception'));
assert(!permissive('GPL-3.0') && !permissive('MIT AND LGPL-2.1') && !permissive('') && !permissive('SEE LICENSE IN x'));
assert(!permissive('(MIT') && !permissive('MIT OR'));

let bad = 0;
for (const file of process.argv.slice(2)) {
  const { packages } = JSON.parse(fs.readFileSync(file, 'utf8'));
  for (const [path, p] of Object.entries(packages)) {
    if (!path || p.dev || p.link || permissive(p.license)) continue;
    console.log(`::error file=${file}::${path}: ${p.license || 'no license field'}`);
    bad++;
  }
}
console.log(bad ? `${bad} production dependencies without a permissive license` : 'production licenses: all permissive');
process.exit(bad ? 1 : 0);
