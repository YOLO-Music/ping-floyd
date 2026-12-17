// The web app: pf-wasm for the browser, its JS glue (wasm-bindgen-cli, the crate's exact version), then Vite into
// apps/web/dist, which a room server serves (wrangler dev --assets apps/web/dist; the deploy's swap is a later step).
// PF_BUILD stamps <meta name="build"> (the deploy's commit); unset, it stays "dev" and the page never checks for a new one.
// WASM_BINDGEN: the CLI's path if it isn't on PATH.
import { execFileSync } from 'node:child_process';
import path from 'node:path';
import { build } from 'vite';

const here = import.meta.dirname;
const root = path.resolve(here, '../..');
const run = (cmd, args) => execFileSync(cmd, args, { cwd: root, stdio: 'inherit' });
run('cargo', ['build', '--release', '-p', 'pf-wasm', '--target', 'wasm32-unknown-unknown']);
run(process.env.WASM_BINDGEN ?? 'wasm-bindgen', [
  '--target', 'web', '--no-typescript', '--out-dir', path.join(here, 'src/pkg'),
  path.join(root, 'target/wasm32-unknown-unknown/release/pf_wasm.wasm')
]);
await build({ configFile: path.join(here, 'vite.config.mjs') });
