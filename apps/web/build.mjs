// The web app: pf-wasm for the browser, its JS glue (wasm-bindgen-cli, the crate's exact version), then Vite into
// apps/web/dist, which a room server serves (wrangler dev --assets apps/web/dist; the deploy's swap is a later step).
// PF_BUILD stamps <meta name="build"> (the deploy's commit); unset, it stays "dev" and the page never checks for a new one.
// WASM_BINDGEN: the CLI's path if it isn't on PATH.
import { execFileSync } from 'node:child_process';
import path from 'node:path';
import fs from 'node:fs';
import { build as bundle } from 'esbuild';
import { build } from 'vite';

const here = import.meta.dirname;
const root = path.resolve(here, '../..');
const run = (cmd, args) => execFileSync(cmd, args, { cwd: root, stdio: 'inherit' });
run('cargo', ['build', '--profile', 'wasm', '-p', 'pf-wasm', '--target', 'wasm32-unknown-unknown']);
run(process.env.WASM_BINDGEN ?? 'wasm-bindgen', [
  '--target', 'web', '--no-typescript', '--out-dir', path.join(here, 'src/pkg'),
  path.resolve(root, process.env.CARGO_TARGET_DIR ?? 'target', 'wasm32-unknown-unknown/wasm/pf_wasm.wasm')
]);
// wasm-opt (binaryen) shrinks it further where the machine has it
try {
  const w = path.join(here, 'src/pkg/pf_wasm_bg.wasm');
  execFileSync('wasm-opt', ['-Oz', '-all', w, '-o', w], { stdio: 'inherit' });
} catch (e) {
  if (e.code !== 'ENOENT') throw e; // no wasm-opt here: the file stays as the compiler made it
}
await build({ configFile: path.join(here, 'vite.config.mjs') });
// the release page (status.html, in public/): today's renderer/status.ts bundled as status.js, with its styles
await bundle({ entryPoints: [path.join(root, 'renderer/status.ts')], bundle: true, format: 'esm', target: 'es2022', outfile: path.join(here, 'dist/status.js'), logLevel: 'warning' });
for (const f of ['tokens.css', 'status.css']) fs.copyFileSync(path.join(root, 'renderer', f), path.join(here, 'dist', f));
