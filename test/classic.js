// A renderer file's text as the classic script it was before ES modules (#503), for the tests that run it, or a piece of
// it, in a vm: an import's names come from the global scope again (the vm context's, or undefined), and the exports and
// bare imports are blanked. Line numbers are kept. A .ts file (S6) by its .js name, its types stripped.
const { pageSource } = require('../build/page-ts.js');

module.exports = (f) =>
  pageSource(f)
    .replace(/^import (\{[^}]*\}) from '[^']*';/gm, 'var $1 = globalThis;')
    .replace(/^(?:import|export) [^;]*;/gm, (s) => s.replace(/[^\n]/g, ' '));
