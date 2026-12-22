// The third-party notices the web build ships (#1602), as one text file: the npm packages Vite and esbuild put in it,
// Lucide's icons, and pf-wasm's crates by cargo-about, with the desktop packages' config (#983).
// CARGO_ABOUT: the tool's path if it isn't on PATH (cargo install cargo-about --version 0.9.3 --locked --features cli).
// Without it a local build ships no file and shows no link; PF_NOTICES=required (the deploy) fails instead.
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';

const root = path.resolve(import.meta.dirname, '../..');
const packaging = path.join(root, 'apps/desktop/packaging/notices');
const about = process.env.CARGO_ABOUT ?? 'cargo-about';

export function canWrite() {
  try {
    execFileSync(about, ['--version'], { stdio: 'ignore' });
    return true;
  } catch {
    if (process.env.PF_NOTICES === 'required') throw new Error(`no cargo-about (${about}): the licence notices can't be written`);
    console.warn('cargo-about not found: building without the licence notices');
    return false;
  }
}

const rule = (title) => `\n${'='.repeat(79)}\n${title}\n${'='.repeat(79)}\n\n`;

/** A bundled module's package folder, or null for our own code. */
export const packageOf = (id) => /^([^\0?]*\/node_modules\/(?:@[^/]+\/)?[^/]+)\//.exec(id.replaceAll('\\', '/'))?.[1] ?? null;

function npm(dir) {
  const { name, version, license } = JSON.parse(fs.readFileSync(path.join(dir, 'package.json'), 'utf8'));
  const texts = fs.readdirSync(dir).filter((f) => /^(licen[sc]e|copying|notice)/i.test(f));
  if (!texts.length) throw new Error(`${name} ${version} has no licence file`);
  return rule(`${name} ${version} (${license})`) + texts.map((f) => fs.readFileSync(path.join(dir, f), 'utf8')).join('\n');
}

/** Writes `file`: `packages` are the bundled npm packages' folders. */
export function write(file, packages) {
  // cargo-about runs offline and reads crates a wasm build never fetches (as in notices.sh)
  execFileSync('cargo', ['fetch', '--locked'], { cwd: root, stdio: 'inherit' });
  const crates = execFileSync(
    about,
    ['generate', '--offline', '--locked', '--fail', '--target', 'wasm32-unknown-unknown', '-c', path.join(packaging, 'about.toml'), '-m', path.join(root, 'crates/pf-wasm/Cargo.toml'), path.join(packaging, 'about.hbs')],
    { encoding: 'utf8', maxBuffer: 1 << 26, stdio: ['ignore', 'pipe', 'inherit'] }
  );
  if (!crates.includes('used by:')) throw new Error('no Rust crates listed');
  fs.writeFileSync(
    file,
    "Ping Floyd: third-party notices for the web app\n\nPing Floyd's own source: https://github.com/YOLO-Music/ping-floyd (branch rewrite).\nThe app includes the Rust standard library (MIT or Apache-2.0) and the software listed below.\n" +
      [...packages].sort().map(npm).join('') +
      rule('Lucide icons') + fs.readFileSync(path.join(root, 'apps/desktop/assets/icons/LICENSE'), 'utf8') +
      rule('Rust crates') + crates
  );
}
