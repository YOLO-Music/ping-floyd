// Phase 2 S1 (#500): Vite serves renderer/ (npm run dev) and builds it into out/renderer (npm run build), the code
// unchanged: the page is ~35 classic scripts sharing one global scope, in index.html's order, so the build copies every
// file byte for byte (no HTML or CSS rewriting: no hashed names, no crossorigin on a file:// page, stamp-build.js's
// links stay). S4 turns the scripts into modules and lets Vite bundle them. The Worker's assets (server/wrangler.toml)
// and the packaged app (package.json build.files, desktop/main.js) use out/renderer.
import fs from 'node:fs';
import path from 'node:path';
import { createRequire } from 'node:module';

const root = path.resolve(import.meta.dirname, 'renderer');
const { rulesScript } = createRequire(import.meta.url)('./build/rules.js'); // CommonJS, loaded as is (Vite bundles the config's imports)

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
  server: { proxy: { '^/(room|account|update|oauth)/|^/busy$': { target: 'http://localhost:8787', ws: true } } }, // regex: not /account.js
  plugins: [
    {
      name: 'rules-script', // npm run dev: /rules.js is shared/rules.ts, built on each request (build/rules.js)
      apply: 'serve',
      configureServer(server) {
        server.middlewares.use('/rules.js', (req, res) => {
          res.setHeader('Content-Type', 'text/javascript');
          res.end(rulesScript());
        }); // no return: a returned function would run as a post hook
      }
    },
    {
      name: 'copy-renderer',
      apply: 'build',
      resolveId: (id) => (id === 'virtual:renderer' ? '\0renderer' : null),
      load: (id) => (id === '\0renderer' ? '' : null),
      generateBundle(_, bundle) {
        for (const name of Object.keys(bundle)) delete bundle[name]; // the empty entry's chunk
        this.emitFile({ type: 'asset', fileName: 'rules.js', source: rulesScript() }); // shared/rules.ts for the page (build/rules.js)
        for (const f of fs.readdirSync(root, { recursive: true, withFileTypes: true }).filter((d) => d.isFile()))
          this.emitFile({ type: 'asset', fileName: path.relative(root, path.join(f.parentPath, f.name)).split(path.sep).join('/'), source: fs.readFileSync(path.join(f.parentPath, f.name)) });
      }
    }
  ]
};
