// npm run typecheck: tsc (no emit) on the main process, the page and the AudioWorklets (tsconfig*.json), every .js
// checked. SKIP's files are in the programs (their names reach the others) but their own errors aren't counted yet:
// take a file out of SKIP once `npm run typecheck` passes with it. A list here, not a `// @ts-check` line in each file,
// so checking a file never edits its first line (many PRs edit a renderer file's `/* global */` line).
const { execFileSync } = require('child_process');
const path = require('path');

const SKIP = new Set([
  'host.js', 'jam-files.js', 'native-host.js', // they import names rules.js adds with Object.assign(module.exports, …)
  'renderer/rtc.js', // its Object.assign mixins' `this`, and callbacks app.js and voice.js set (`onX: () => {}`)
  'renderer/voice.js', 'renderer/protect.js',
]);
const tsc = path.join(path.dirname(require.resolve('typescript/package.json')), 'bin', 'tsc');

// tsc's --pretty false output: a diagnostic starts at column 0 (`file(line,col): error …`), its details are indented
const counted = (out) => out.split('\n').reduce((list, line) => {
  if (/^\S/.test(line)) list.push(line);
  else if (line && list.length) list[list.length - 1] += `\n${line}`;
  return list;
}, []).filter((d) => !SKIP.has(d.split('(')[0]));

let bad = 0;
for (const project of ['tsconfig.json', 'tsconfig.renderer.json', 'tsconfig.worklet.json']) {
  let out = '';
  try { execFileSync(process.execPath, [tsc, '-p', project, '--pretty', 'false'], { encoding: 'utf8' }); }
  catch (e) { out = `${e.stdout ?? ''}${e.stderr ?? ''}` || String(e); }
  const errors = counted(out);
  if (errors.length) console.log(errors.join('\n'));
  bad += errors.length;
}
console.log(bad ? `typecheck: ${bad} error(s)` : 'typecheck: no errors');
process.exit(bad ? 1 : 0);
