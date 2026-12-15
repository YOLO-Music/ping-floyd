// electron-builder's beforePack (package.json build): every installer packs a fresh page (out/renderer, Vite) and a
// fresh main process bundle (out/desktop, esbuild), never an old or missing one.
module.exports = () => {
  require('./renderer').default();
  require('./desktop').build();
};
