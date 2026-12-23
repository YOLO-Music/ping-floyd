// The web app: pf-wasm for the browser, its JS glue (wasm-bindgen-cli, the crate's exact version), then Vite into
// apps/web/dist, which a room server serves (wrangler dev --assets apps/web/dist; the deploy's swap is a later step).
// PF_BUILD stamps <meta name="build"> (the deploy's commit); unset, it stays "dev" and the page never checks for a new one.
// WASM_BINDGEN: the CLI's path if it isn't on PATH.
import { execFileSync } from 'node:child_process';
import path from 'node:path';
import fs from 'node:fs';
import { build as bundle } from 'esbuild';
import { build } from 'vite';
import * as notices from './notices.mjs';

const here = import.meta.dirname;
const root = path.resolve(here, '../..');
const run = (cmd, args) => execFileSync(cmd, args, { cwd: root, stdio: 'inherit' });
run('cargo', ['build', '--profile', 'wasm', '-p', 'pf-wasm', '--target', 'wasm32-unknown-unknown']);
run(process.env.WASM_BINDGEN ?? 'wasm-bindgen', [
  '--target', 'web', '--no-typescript', '--out-dir', path.join(here, 'src/pkg'),
  path.resolve(root, process.env.CARGO_TARGET_DIR ?? 'target', 'wasm32-unknown-unknown/wasm/pf_wasm.wasm')
]);
// no wasm-opt: -Oz made the download 9-11% bigger compressed (#868's PR has the numbers)
const licences = notices.canWrite();
const packages = new Set(); // the npm packages that end up in the build, as the bundlers saw them
const used = (ids) => ids.forEach((id) => notices.packageOf(id) && packages.add(notices.packageOf(id)));
await build({
  configFile: path.join(here, 'vite.config.mjs'),
  define: { __LICENSES__: String(licences) }, // the "Licenses" links
  plugins: [{ name: 'bundled', generateBundle: (_, out) => used(Object.values(out).flatMap((c) => Object.keys(c.modules ?? {}))) }]
});
// the release page (status.html, in public/): today's renderer/status.ts bundled as status.js, with its styles
const status = await bundle({ metafile: true, entryPoints: [path.join(root, 'renderer/status.ts')], bundle: true, format: 'esm', target: 'es2022', outfile: path.join(here, 'dist/status.js'), logLevel: 'warning' });
used(Object.keys(status.metafile.inputs).map((f) => path.resolve(f)));
// today's themes (renderer/theme.ts), shared as it is: a classic script, so its THEMES, ACCENTS and applyTheme are globals
await bundle({ entryPoints: [path.join(root, 'renderer/theme.ts')], bundle: false, target: 'es2022', outfile: path.join(here, 'dist/theme.js'), logLevel: 'warning' });
if (licences) notices.write(path.join(here, 'dist/licenses.txt'), packages);
for (const f of ['tokens.css', 'status.css']) fs.copyFileSync(path.join(root, 'renderer', f), path.join(here, 'dist', f));
