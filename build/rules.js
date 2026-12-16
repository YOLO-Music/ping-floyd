// shared/rules.ts for the page (Phase 2 S3, #502): esbuild makes it one classic script whose exports are the global
// `rules` (the page's scripts stay globals until S4), so the page reads the servers' limits instead of keeping copies.
// vite.config.mjs emits it as out/renderer/rules.js (npm run build) and serves it (npm run dev).
const path = require('path');
const esbuild = require('esbuild');

const rulesScript = () =>
  esbuild.buildSync({ entryPoints: [path.join(__dirname, '../shared/rules.ts')], bundle: true, format: 'iife', globalName: 'rules', write: false, logLevel: 'warning' }).outputFiles[0].text;

module.exports = { rulesScript };
