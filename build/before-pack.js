// electron-builder's beforePack (package.json build): every package gets a freshly built page and main process
exports.default = () => {
  require('./renderer').default();
  require('./desktop').build();
};
