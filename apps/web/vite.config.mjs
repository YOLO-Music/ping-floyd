// The web shell (ADR-012): Svelte 5 over pf-wasm, built by build.mjs into dist/ as one script, one stylesheet and the
// .wasm. Svelte and Vite come from the repo root's node_modules (the old app's, until the merge).
import fs from 'node:fs';
import path from 'node:path';
import { svelte } from '@sveltejs/vite-plugin-svelte';

const here = import.meta.dirname;
const stamp = process.env.PF_BUILD;

export default {
  root: here,
  logLevel: 'warn',
  build: {
    outDir: path.join(here, 'dist'),
    emptyOutDir: true,
    modulePreload: false,
    assetsInlineLimit: 0 // the .wasm stays its own file: streamed and compiled while it downloads
  },
  plugins: [
    svelte(),
    {
      name: 'stamp-build',
      transformIndexHtml: (html) => (stamp ? html.replace('<meta name="build" content="dev">', `<meta name="build" content="${stamp.replace(/[^\w.-]/g, '')}">`) : html)
    },
    {
      // after the stylesheet's link, before the module: the theme reads the CSS tokens and is set before the first paint
      name: 'theme',
      transformIndexHtml: { order: 'post', handler: () => [{ tag: 'script', attrs: { src: '/theme.js' }, injectTo: 'head' }] }
    },
    {
      // the release notes the What's new pill shows (the desktop's own file: one list of releases)
      name: 'whats-new',
      closeBundle() {
        fs.copyFileSync(path.join(here, '../../renderer/whats-new.json'), path.join(here, 'dist/whats-new.json'));
      }
    },
    {
      // a .wasm-bindgen glue that's missing means build.mjs wasn't run
      name: 'need-pkg',
      buildStart() {
        if (!fs.existsSync(path.join(here, 'src/pkg/pf_wasm.js'))) throw new Error('src/pkg is missing: run node apps/web/build.mjs');
      }
    }
  ]
};
