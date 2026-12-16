// build/desktop.js: the bundles package.json's main and main.js's preload point at
const test = require('node:test');
const assert = require('assert');
const fs = require('fs');
const path = require('path');
const { build } = require('../build/desktop');

test('main and preload bundle into out/desktop: only electron and native packages stay require()s, the preload sandbox-safe', () => {
  build();
  const out = path.join(__dirname, '../out/desktop');
  const requires = (f) => [...new Set([...fs.readFileSync(path.join(out, f), 'utf8').matchAll(/\brequire\("([^"]+)"\)/g)].map((m) => m[1]))];
  // a sandboxed preload may require only electron (and a few built-ins), never path: window.pingFloyd would be missing
  for (const f of ['preload.js', 'overlay-preload.js']) assert.deepStrictEqual(requires(f), ['electron'], f);
  const main = requires('main.js');
  for (const m of main)
    assert.ok(
      // electron-updater, ws and our own files are inside: only these are left
      require('module').isBuiltin(m) || ['electron', 'loopback-capture', 'bufferutil', 'utf-8-validate'].includes(m),
      `unexpected require("${m}")`
    );
  // ES modules (desktop/*.ts) share the bundle's top level: debug-guard.ts still quits before the rest loads (#567), and
  // export-file.ts keeps the names its worker's source text calls (esbuild renames a top-level name another module has)
  const text = fs.readFileSync(path.join(out, 'main.js'), 'utf8');
  assert.ok(text.indexOf('refusing to start') < text.indexOf('function startHost('), 'the debug-switch guard runs first');
  for (const name of ['function clamp(', 'function wavBytes(', 'function wavHeader(', '({ RATE } = JAM)']) assert.ok(text.includes(name), `export-file.ts's ${name} renamed`);
  const pkg = require(path.join(__dirname, '../package.json'));
  assert.strictEqual(pkg.main, 'out/desktop/main.js');
  // package.json is read at run time (the packed one: -c.extraMetadata's allowDebugSwitches, version), never inlined
  assert.doesNotMatch(fs.readFileSync(path.join(out, 'main.js'), 'utf8'), new RegExp(pkg.description));
  assert.match(fs.readFileSync(path.join(out, 'licenses.txt'), 'utf8'), /^electron-updater [\d.]+ \(MIT\)$[\s\S]*^ws [\d.]+ \(MIT\)$/m);
});
