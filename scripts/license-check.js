// CI: every production dependency in the given package-lock.json files has a permissive license (the owner's rule: no
// GPL/LGPL/AGPL/SSPL/BUSL/commercial code in the app; MPL-2.0 is fine: its copyleft covers only its own files, owner 2026-12-16). Reads the lockfile's `license` fields, installs nothing; a
// missing or unknown license fails too. Usage: node scripts/license-check.js package-lock.json server/package-lock.json
// Dev packages are build tools that never ship, so they
// aren't gated, except BUNDLED: dev packages whose code ships anyway, checked with their
// dependencies like production ones (vendored into renderer/ or bundled into out/desktop).
const assert = require('assert');
const fs = require('fs');

const OK = new Set(['MIT', 'MIT-0', 'ISC', 'BSD-2-Clause', 'BSD-3-Clause', 'Apache-2.0', '0BSD', 'BlueOak-1.0.0', 'Python-2.0', 'CC0-1.0', 'Unlicense', 'WTFPL', 'Zlib', 'CC-BY-4.0', 'MPL-2.0']);

// an SPDX expression: OR passes if either side does, AND only if both; "X WITH exception" counts as X
function permissive(expr) {
  const js = String(expr || '')
    .replace(/\s+WITH\s+[\w.+-]+/g, '')
    .replace(/[\w.+-]+/g, (id) => (id === 'AND' ? '&&' : id === 'OR' ? '||' : OK.has(id) ? '1' : '0'));
  if (!/^[01()&|\s]+$/.test(js)) return false;
  try {
    return !!Function(`return (${js})`)();
  } catch {
    return false;
  }
}

assert(permissive('MIT') && permissive('MPL-2.0') && permissive('(MIT OR GPL-3.0)') && permissive('Apache-2.0 WITH LLVM-exception'));
assert(!permissive('GPL-3.0') && !permissive('MIT AND LGPL-2.1') && !permissive('') && !permissive('SEE LICENSE IN x'));
assert(!permissive('(MIT') && !permissive('MIT OR'));

const BUNDLED = ['@sapphi-red/web-noise-suppressor', 'electron-updater', 'ws', 'svelte']; // electron-updater, ws: in out/desktop's bundle (build/desktop.js); svelte: in the page's boot.js

// the lockfile paths of BUNDLED and everything they depend on (Node's lookup: the nearest node_modules up the tree)
function bundled(packages, names = BUNDLED) {
  const out = new Set(),
    todo = names.map((name) => `node_modules/${name}`);
  while (todo.length) {
    const at = todo.pop();
    if (out.has(at) || !packages[at]) continue;
    out.add(at);
    for (const dep of Object.keys({ ...packages[at].dependencies, ...packages[at].optionalDependencies })) {
      for (let dir = at; ; dir = dir.slice(0, dir.lastIndexOf('/node_modules/'))) {
        if (packages[`${dir}/node_modules/${dep}`]) {
          todo.push(`${dir}/node_modules/${dep}`);
          break;
        }
        if (!dir.includes('/node_modules/')) {
          todo.push(`node_modules/${dep}`);
          break;
        }
      }
    }
  }
  return out;
}
{
  // a's own b, then the top-level c (b's c resolves to the same one); d isn't reached
  const pk = {
    'node_modules/a': { dependencies: { b: '1', c: '1' } },
    'node_modules/a/node_modules/b': { dependencies: { c: '1' } },
    'node_modules/b': {},
    'node_modules/c': {},
    'node_modules/d': {}
  };
  assert.deepStrictEqual([...bundled(pk, ['a'])].sort(), ['node_modules/a', 'node_modules/a/node_modules/b', 'node_modules/c']);
}

let bad = 0;
for (const file of process.argv.slice(2)) {
  const { packages } = JSON.parse(fs.readFileSync(file, 'utf8'));
  const ships = bundled(packages);
  for (const [path, p] of Object.entries(packages)) {
    if (!path || (p.dev && !ships.has(path)) || p.link || permissive(p.license)) continue;
    console.log(`::error file=${file}::${path}: ${p.license || 'no license field'}`);
    bad++;
  }
}
console.log(bad ? `${bad} shipped dependencies without a permissive license` : 'shipped licenses (production and BUNDLED): all permissive');
process.exit(bad ? 1 : 0);
