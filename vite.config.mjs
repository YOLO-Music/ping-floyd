// Phase 2 S1 (#500): Vite serves renderer/ (npm run dev) and builds it into out/renderer (npm run build). Since S9 (#508)
// the build bundles the page's ES modules (boot.js and its import chain, 45 files) into one minified boot.js: on a phone
// on 3G each module was its own request, four imports deep. Every other file is copied byte for byte (no HTML or CSS
// rewriting: no hashed names, no crossorigin on a file:// page, stamp-build.js's links stay; the worklets, emoji.js and
// status page load by URL). The Worker's assets (server/wrangler.toml) and the packaged app (package.json build.files,
// desktop/main.js) use out/renderer.
import fs from 'node:fs';
import path from 'node:path';
import { createRequire } from 'node:module';

const root = path.resolve(import.meta.dirname, 'renderer');
const { rulesScript } = createRequire(import.meta.url)('./build/rules.js'); // shared/rules.ts as the page's rules.js

export default {
  root,
  publicDir: false,
  logLevel: 'warn',
  optimizeDeps: { noDiscovery: true, entries: [] }, // no npm packages in the page
  build: {
    outDir: path.resolve(import.meta.dirname, 'out/renderer'),
    emptyOutDir: true,
    modulePreload: false, // one chunk, nothing to preload
    chunkSizeWarningLimit: 1024, // one chunk by design; its budget is test/renderer-bundle.test.js's
    rolldownOptions: { input: path.join(root, 'boot.js'), output: { entryFileNames: 'boot.js' } }
  },
  // npm run dev: the room server (cd server && npx wrangler dev) behind it, so the page's own origin has rooms
  server: { proxy: { '^/(room|account|update|oauth|auth)/|^/busy$': { target: 'http://localhost:8787', ws: true } } }, // regex: not /account.js
  plugins: [
    {
      name: 'rules-script', // npm run dev: /rules.js is shared/rules.ts, built on each request
      apply: 'serve',
      configureServer(server) {
        server.middlewares.use('/rules.js', (req, res) => {
          res.setHeader('Content-Type', 'text/javascript');
          res.end(rulesScript());
        });
      }
    },
    {
      name: 'copy-renderer',
      apply: 'build',
      generateBundle(_, bundle) {
        // a module now inside boot.js is left out, unless the page still loads it by URL (a worklet: rtc.module('clip-ring.js'))
        const { code, moduleIds } = bundle['boot.js'];
        const ids = new Set(moduleIds.map((id) => path.resolve(id))); // Vite's ids use / on Windows too
        const gone = (f) => ids.has(path.join(f.parentPath, f.name)) && !new RegExp(`[\`'"]${f.name.replaceAll('.', '\\.')}[\`'"?]`).test(code);
        for (const f of fs.readdirSync(root, { recursive: true, withFileTypes: true }).filter((d) => d.isFile() && !gone(d)))
          this.emitFile({ type: 'asset', fileName: path.relative(root, path.join(f.parentPath, f.name)).split(path.sep).join('/'), source: fs.readFileSync(path.join(f.parentPath, f.name)) });
        this.emitFile({ type: 'asset', fileName: 'rules.js', source: rulesScript() });
      }
    }
  ]
};
