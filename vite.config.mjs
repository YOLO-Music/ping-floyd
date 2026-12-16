// Phase 2 S1 (#500): Vite serves renderer/ (npm run dev) and builds it into out/renderer (npm run build). Since S9 (#508)
// the build bundles the page's ES modules (boot.js and its import chain, 45 files) into one minified boot.js: on a phone
// on 3G each module was its own request, four imports deep. Every other file is copied byte for byte (no HTML or CSS
// rewriting: no hashed names, no crossorigin on a file:// page, stamp-build.js's links stay; the worklets, emoji.ts and
// status page load by URL). A renderer/<name>.ts (S6, #505) is <name>.js: bundled, Vite strips its types; served or
// copied, build/page-ts.js does. The Worker's assets (server/wrangler.toml) and the packaged app (package.json build.files,
// desktop/main.js) use out/renderer.
import fs from 'node:fs';
import path from 'node:path';
import { createRequire } from 'node:module';
import { svelte } from '@sveltejs/vite-plugin-svelte';

const root = path.resolve(import.meta.dirname, 'renderer');
const require = createRequire(import.meta.url);
const { rulesScript } = require('./build/rules.js'); // shared/rules.ts as the page's rules.js
const { pageSource } = require('./build/page-ts.js');

export default {
  root,
  publicDir: false,
  logLevel: 'warn',
  optimizeDeps: { noDiscovery: true, entries: [] }, // the page's one npm package, svelte, is ES modules: served as is
  build: {
    outDir: path.resolve(import.meta.dirname, 'out/renderer'),
    emptyOutDir: true,
    modulePreload: false, // nothing to preload: the jam room's chunk loads when a song first opens
    chunkSizeWarningLimit: 1024, // its budget is test/renderer-bundle.test.js's
    // boot.js, and the jam room's lazy part (jam.ts loadRoom: #505) as jam-room-<hash>.js beside it
    rolldownOptions: { input: path.join(root, 'boot.js'), output: { entryFileNames: 'boot.js', chunkFileNames: '[name]-[hash].js' } }
  },
  // npm run dev: the room server (cd server && npx wrangler dev) behind it, so the page's own origin has rooms
  server: { proxy: { '^/(room|account|update|oauth|auth)/|^/busy$': { target: 'http://localhost:8787', ws: true } } }, // regex: not /account.js
  plugins: [
    // S7 (#506): the mixer's Svelte components (renderer/*.svelte), compiled into the bundle. No <style> in them: style.css
    // styles them on the tokens (check-css), and a CSS file Vite emitted would have no <link> in the copied index.html
    svelte({ emitCss: false }),
    {
      name: 'rules-script', // npm run dev: /rules.js is shared/rules.ts, built on each request
      apply: 'serve',
      configureServer(server) {
        server.middlewares.use('/rules.js', (req, res) => {
          res.setHeader('Content-Type', 'text/javascript');
          res.end(rulesScript());
        });
        // a .ts module as the .js the page imports (no file of that name)
        server.middlewares.use((req, res, next) => {
          const f = req.url?.match(/^\/([\w-]+\.js)(?:\?|$)/)?.[1];
          if (!f || !fs.existsSync(path.join(root, f.replace(/\.js$/, '.ts')))) return next();
          res.setHeader('Content-Type', 'text/javascript');
          res.end(pageSource(f));
        });
      }
    },
    {
      name: 'copy-renderer',
      apply: 'build',
      generateBundle(_, bundle) {
        // a module now inside boot.js or the jam room's chunk is left out, unless the page still loads it by URL (a worklet: rtc.module('clip-ring.js'))
        const chunks = Object.values(bundle).filter((c) => c.type === 'chunk'),
          code = chunks.map((c) => c.code).join('\n');
        const ids = new Set(chunks.flatMap((c) => c.moduleIds).map((id) => path.resolve(id))); // Vite's ids use / on Windows too
        // (by the .js name the page loads: clip-ring.ts is clip-ring.js)
        const gone = (f) => ids.has(path.join(f.parentPath, f.name)) && !new RegExp(`[\`'"]${f.name.replace(/\.ts$/, '.js').replaceAll('.', '\\.')}[\`'"?]`).test(code);

        for (const f of fs.readdirSync(root, { recursive: true, withFileTypes: true }).filter((d) => d.isFile() && !gone(d))) {
          const name = path.relative(root, path.join(f.parentPath, f.name)).split(path.sep).join('/');
          if (/^[\w-]+\.ts$/.test(name)) this.emitFile({ type: 'asset', fileName: name.replace(/\.ts$/, '.js'), source: pageSource(name.replace(/\.ts$/, '.js')) });
          else this.emitFile({ type: 'asset', fileName: name, source: fs.readFileSync(path.join(f.parentPath, f.name)) });
        }
        this.emitFile({ type: 'asset', fileName: 'rules.js', source: rulesScript() });
      }
    }
  ]
};
