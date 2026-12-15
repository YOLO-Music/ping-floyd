// shared/rules.ts as the page's classic script `rules.js` (Phase 2 S3, #502): esbuild makes it one IIFE whose exports
// are the global `rules`, so the page reads the servers' limits (rules.JAM.TRACKS, rules.SEND…) instead of keeping
// copies. vite.config.mjs emits it into out/renderer (npm run build) and serves it (npm run dev).
const path = require('path');
const esbuild = require('esbuild');

const rulesScript = () =>
  esbuild.buildSync({ entryPoints: [path.join(__dirname, '../shared/rules.ts')], bundle: true, format: 'iife', globalName: 'rules', target: 'es2022', minify: true, write: false, logLevel: 'warning' })
    .outputFiles[0].text;

module.exports = { rulesScript };
