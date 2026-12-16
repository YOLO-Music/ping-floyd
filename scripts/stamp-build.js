// deploy.yml: stamps the web app with this build, so phones load matching files and notice new versions (checkBuild in
// app.js): index.html's and status.html's `<meta name="build">` and `<meta name="version">` (from "dev") and `?v=<commit>`
// on their style and script links. Then checks the stamps are there, failing the deploy if not. Was sed and 4 greps.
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

function stampDir(dir, version, build) {
  const out = {};
  for (const f of FILES) {
    const file = path.join(dir, f);
    fs.writeFileSync(file, stamp(fs.readFileSync(file, 'utf8'), version, build));
    out[f.replace('.html', '')] = fs.readFileSync(file, 'utf8');
  }
  return missing(out, version, build);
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
