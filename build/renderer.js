// npm run build: renderer/ into out/renderer (vite.config.mjs). Also electron-builder's beforePack (build/before-pack.js),
// so no installer ships an old or missing page, and the e2e scripts' `once` before they start (the page they test).
const { execFileSync } = require('child_process');
const path = require('path');

const vite = path.join(path.dirname(require.resolve('vite/package.json')), 'bin', 'vite.js');
const build = () => execFileSync(process.execPath, [vite, 'build'], { cwd: path.join(__dirname, '..'), stdio: 'inherit' });

// once per run: a script's shards (child processes) inherit the flag and don't rebuild under each other's copies
function once() {
  if (process.env.PF_RENDERER_BUILT) return;
  build();
  process.env.PF_RENDERER_BUILT = '1';
}

module.exports = { default: build, once };
if (require.main === module) build();
