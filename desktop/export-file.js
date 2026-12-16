// native-host.js's require('./export-file'): Node finds a .ts only by its full name. Goes once native-host.js requires './export-file.ts'.
module.exports = require('./export-file.ts');
