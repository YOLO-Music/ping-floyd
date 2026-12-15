// Proof that a formatting commit changed no code: every .js file it touched minifies (esbuild) to the same output
// before and after. `node scripts/format-proof.js [base] [head]` (default HEAD~1 HEAD); exits 1 on any difference.
// esbuild comes with the room server's wrangler (server/node_modules: `cd server && npm ci`).
const { execFileSync } = require('child_process');
const path = require('path');
const assert = require('assert');

const root = path.join(__dirname, '..');
const { transformSync } = require(require.resolve('esbuild', { paths: [path.join(root, 'server')] }));
const [base = 'HEAD~1', head = 'HEAD'] = process.argv.slice(2);
const git = (...args) => execFileSync('git', args, { cwd: root, encoding: 'utf8', maxBuffer: 64 << 20 });
const min = (code, file) => transformSync(code, { loader: 'js', minify: true, sourcefile: file }).code;

// the check itself: layout doesn't count, a changed token does
assert.equal(min('if (a) {\n  b( 1 , "x" )\n}', 't'), min("if(a)b(1,'x');", 't'));
assert.notEqual(min('a = b - 1', 't'), min('a = b + 1', 't'));

const files = git('diff', '--name-status', '--no-renames', base, head, '--', '*.js').trim().split('\n').filter(Boolean);
const differ = [];
for (const line of files) {
  const [status, file] = line.split('\t');
  if (status !== 'M') {
    differ.push(`${file} (${status === 'A' ? 'added' : status === 'D' ? 'deleted' : status})`);
    continue;
  }
  try {
    if (min(git('show', `${base}:${file}`), file) !== min(git('show', `${head}:${file}`), file)) differ.push(file);
  } catch (e) {
    differ.push(`${file} (${e.message.split('\n')[0]})`);
  }
}
const stat = git('diff', '--shortstat', base, head, '--', '*.js').trim();
console.log(`format-proof ${base}..${head}: ${files.length} .js files changed (${stat || 'none'})`);
console.log(`${files.length - differ.length} minify identically, ${differ.length} semantic difference(s)`);
differ.forEach((f) => console.log(`  DIFFERS: ${f}`));
process.exitCode = differ.length ? 1 : 0;
