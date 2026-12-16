// The Electron main process and its preload, each bundled by esbuild into out/desktop (still JavaScript, CommonJS).
// `node build/desktop.js` (npm start), electron-builder's beforePack (a packaged app always has a fresh bundle), and
// once() in the scripts that launch the app.
// Only `electron` and the packages with native code (loopback-capture, ws's optional bufferutil/utf-8-validate) stay
// require()s; everything else, electron-updater and ws included, is in the bundle.
const fs = require('fs');
const path = require('path');
const esbuild = require('esbuild');

const ROOT = path.join(__dirname, '..');

function build() {
  const common = {
    absWorkingDir: ROOT,
    bundle: true,
    platform: 'node',
    format: 'cjs',
    target: 'node24', // Electron 45's Node (24.x): raise with Electron
    external: ['electron', 'loopback-capture', 'bufferutil', 'utf-8-validate'],
    logLevel: 'warning'
  };
  // the preload is sandboxed (it may require only electron and a few others, not path): its own bundle, nothing added
  esbuild.buildSync({ ...common, entryPoints: ['desktop/preload.js'], outfile: 'out/desktop/preload.js' });
  esbuild.buildSync({ ...common, entryPoints: ['desktop/overlay-preload.ts'], outfile: 'out/desktop/overlay-preload.js' }); // the in-game overlay's (#710)
  const { metafile } = esbuild.buildSync({
    ...common,
    entryPoints: ['desktop/main.js'],
    outfile: 'out/desktop/main.js',
    // desktop/'s files find renderer/, the tray icons and pf-host's dev build from their own folder: in the bundle
    // __dirname (a .ts file's import.meta.dirname: an ES module's) stays desktop/ (the app root's, from out/desktop), so
    // those paths work bundled and in the tests alike
    define: { __dirname: '__pfDesktopDir', 'import.meta.dirname': '__pfDesktopDir' },
    banner: { js: "const __pfDesktopDir = require('path').join(__dirname, '../../desktop');" },
    metafile: true
  });
  // the bundled packages' license texts (MIT and alike ask for them with every copy), as their node_modules folders shipped them
  const pkgs = new Set(Object.keys(metafile.inputs).flatMap((f) => f.match(/^(.*node_modules\/(?:@[^/]+\/)?[^/]+)\//)?.[1] ?? []));
  const text = [...pkgs].sort().map((dir) => {
    const lic = fs.readdirSync(path.join(ROOT, dir)).find((f) => /^licen[cs]e/i.test(f));
    const { name, version, license } = require(path.join(ROOT, dir, 'package.json'));
    return `${name} ${version} (${license})\n\n${lic ? fs.readFileSync(path.join(ROOT, dir, lic), 'utf8').trim() : `${license}: no license file in the package`}\n`;
  });
  fs.writeFileSync(path.join(ROOT, 'out/desktop/licenses.txt'), text.join(`\n${'-'.repeat(80)}\n\n`));
}

// The scripts that launch the unpackaged app (e2e, latency, resources…) build first, once per run: the env var tells
// e2e's shard processes (and their own launches) it's done, so two never write out/desktop at once
function once() {
  if (process.env.PF_DESKTOP_BUILT) return;
  build();
  process.env.PF_DESKTOP_BUILT = '1';
}

if (require.main === module) build();
module.exports = { default: build, build, once };
