// The page's classic scripts share one global scope, so compile them as one script, in index.html's order: a syntax
// error, or a top-level let/const/class declared in two files (a SyntaxError in the browser), fails here. So does a
// top-level function declared in two files: the browser lets the later one replace the earlier, silently.
// `node scripts/check-scripts.js` (CI) or require it (shared.test.js): it throws on failure.
const fs = require('fs');
const path = require('path');
const vm = require('vm');

const dir = path.join(__dirname, '..', 'renderer');
const html = fs.readFileSync(path.join(dir, 'index.html'), 'utf8');
const files = [...html.matchAll(/<script\b[^>]*\bsrc="([^"?]+)/g)].map((m) => m[1]);
if (!files.includes('app.js')) throw new Error('no <script src> found in renderer/index.html');
const src = files.map((f) => fs.readFileSync(path.join(dir, f), 'utf8'));
new vm.Script(src.join('\n;\n'), { filename: files.join('+') });
const fns = new Map(); // name -> the file declaring it (top-level: at the line's start)
src.forEach((s, i) => {
  for (const [, name] of s.matchAll(/^(?:async\s+)?function\*?\s*([\w$]+)/gm)) {
    if (fns.has(name) && fns.get(name) !== files[i]) throw new Error(`function ${name} is declared in both ${fns.get(name)} and ${files[i]}: the later one wins`);
    fns.set(name, files[i]);
  }
});
if (require.main === module) console.log(`ok: ${files.join(', ')}`);
