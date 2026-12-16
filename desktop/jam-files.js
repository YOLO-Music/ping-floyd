// native-host.js's require('./jam-files'): Node finds a .ts only by its full name. Goes once native-host.js requires './jam-files.ts'.
module.exports = require('./jam-files.ts');
