// Phase 2 S1 (#500): Vite serves renderer/ (npm run dev) and builds it into out/renderer (npm run build), the code
// unchanged: the build copies every file byte for byte (no HTML or CSS rewriting: no hashed names, no crossorigin on a
// file:// page, stamp-build.js's links stay). Since S4 (#503) the page is ES modules, loaded as they are (boot.js and
// its import chain); bundling them is a later step. A renderer/<name>.ts (S6, #505) is <name>.js, its types stripped
// (build/page-ts.js). The Worker's assets (server/wrangler.toml) and the packaged app (package.json build.files,
// desktop/main.js) use out/renderer.
import fs from 'node:fs';
import path from 'node:path';
import { createRequire } from 'node:module';

const root = path.resolve(import.meta.dirname, 'renderer');
const require = createRequire(import.meta.url);
const { rulesScript } = require('./build/rules.js'); // shared/rules.ts as the page's rules.js
const { pageSource } = require('./build/page-ts.js');

export default {
  root,
  publicDir: false,
  logLevel: 'warn',
  optimizeDeps: { noDiscovery: true, entries: [] }, // no npm packages in the page
  build: {
    outDir: path.resolve(import.meta.dirname, 'out/renderer'),
    emptyOutDir: true,
    rolldownOptions: { input: 'virtual:renderer' }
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
      resolveId: (id) => (id === 'virtual:renderer' ? '\0renderer' : null),
      load: (id) => (id === '\0renderer' ? '' : null),
      generateBundle(_, bundle) {
        for (const name of Object.keys(bundle)) delete bundle[name]; // the empty entry's chunk
        for (const f of fs.readdirSync(root, { recursive: true, withFileTypes: true }).filter((d) => d.isFile())) {
          const name = path.relative(root, path.join(f.parentPath, f.name)).split(path.sep).join('/');
          if (/^[\w-]+\.ts$/.test(name)) this.emitFile({ type: 'asset', fileName: name.replace(/\.ts$/, '.js'), source: pageSource(name.replace(/\.ts$/, '.js')) });
          else this.emitFile({ type: 'asset', fileName: name, source: fs.readFileSync(path.join(f.parentPath, f.name)) });
        }
        this.emitFile({ type: 'asset', fileName: 'rules.js', source: rulesScript() });
      }
    }
  ]
};
