// deploy.yml: stamps the web app with this build, so phones load matching files and notice new versions (checkBuild in
// app.js): index.html's and status.html's `<meta name="build">` and `<meta name="version">` (from "dev") and `?v=<commit>`
// on their style and script links, and on boot.js where a chunk imports it (the jam room's, #505: else the browser loads
// boot.js?v=… and ./boot.js as two modules, and the page runs twice). Then checks the stamps are there, failing the
// deploy if not. Was sed and 4 greps.
// Usage: node scripts/stamp-build.js <renderer dir> <version> <commit>
const fs = require('fs');
const path = require('path');

const FILES = ['index.html', 'status.html'];

// sed's s/// without g: the first match on each line, the expressions in order
function stamp(html, version, build) {
  return html
    .split('\n')
    .map((l) =>
      l
        .replace('<meta name="build" content="dev">', `<meta name="build" content="${build}">`)
        .replace('<meta name="version" content="dev">', `<meta name="version" content="${version}">`)
        .replace(/href="([a-z0-9-]*)\.css"/, (_, n) => `href="${n}.css?v=${build}"`)
        .replace(/src="([a-z0-9-]*)\.js"/, (_, n) => `src="${n}.js?v=${build}"`)
    )
    .join('\n');
}

// what the greps asked of the stamped files; each missing one is an error
function missing({ index, status }, version, build) {
  return [
    [index, `content="${build}"`, 'index.html'],
    [index, `boot.js?v=${build}`, 'index.html'],
    [status, `status.js?v=${build}`, 'status.html'],
    [index, `content="${version}"`, 'index.html']
  ]
    .filter(([text, want]) => !text.includes(want))
    .map(([, want, file]) => `${file} has no ${want}`);
}

// a chunk's imports of the page's entry (Vite writes them minified: from"./boot.js")
const BOOT_IMPORT = /(\bfrom\s*["'])\.\/boot\.js(["'])/g;
function stampDir(dir, version, build) {
  const out = {};
  for (const f of FILES) {
    const file = path.join(dir, f);
    fs.writeFileSync(file, stamp(fs.readFileSync(file, 'utf8'), version, build));
    out[f.replace('.html', '')] = fs.readFileSync(file, 'utf8');
  }
  const chunks = fs.readdirSync(dir).filter((f) => f.endsWith('.js') && f !== 'boot.js');
  for (const f of chunks) {
    const file = path.join(dir, f),
      js = fs.readFileSync(file, 'utf8'),
      stamped = js.replace(BOOT_IMPORT, `$1./boot.js?v=${build}$2`);
    if (stamped !== js) fs.writeFileSync(file, stamped);
  }
  const unstamped = chunks.filter((f) => fs.readFileSync(path.join(dir, f), 'utf8').match(BOOT_IMPORT)).map((f) => `${f} imports ./boot.js unstamped`);
  return [...missing(out, version, build), ...unstamped];
}

module.exports = { stamp, stampDir };

if (require.main === module) {
  const [dir, version, build] = process.argv.slice(2);
  if (!dir || !version || !build) {
    console.error('Usage: node scripts/stamp-build.js <dir> <version> <commit>');
    process.exit(2);
  }
  const bad = stampDir(dir, version, build);
  for (const b of bad) console.log(`::error::Build stamp: ${b}`);
  if (bad.length) process.exit(1);
  console.log(`Stamped ${FILES.join(' and ')}: version ${version}, build ${build}`);
}
