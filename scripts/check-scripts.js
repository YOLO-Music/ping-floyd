// The page's classic scripts share one global scope, so compile them as one script, in index.html's order: a syntax
// error, or a top-level let/const/class declared in two files (a SyntaxError in the browser), fails here.
// `node scripts/check-scripts.js` (CI) or require it (shared.test.js): it throws on failure.
const fs = require('fs');
const path = require('path');
const vm = require('vm');

const dir = path.join(__dirname, '..', 'renderer');
const html = fs.readFileSync(path.join(dir, 'index.html'), 'utf8');
const files = [...html.matchAll(/<script src="([^"?]+)(?:\?v=[^"]*)?"/g)].map((m) => m[1]);
if (!files.includes('app.js')) throw new Error('no <script src> found in renderer/index.html');
new vm.Script(files.map((f) => fs.readFileSync(path.join(dir, f), 'utf8')).join('\n;\n'), { filename: files.join('+') });
if (require.main === module) console.log(`ok: ${files.join(', ')}`);
