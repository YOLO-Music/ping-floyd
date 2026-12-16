// native-host.js's require('./fx-install'): Node finds a .ts only by its full name. Goes once native-host.js requires './fx-install.ts'.
module.exports = require('./fx-install.ts');
