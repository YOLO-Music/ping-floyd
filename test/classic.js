// A renderer file's text as the classic script it was before ES modules (#503), for the tests that run it, or a piece of
// it, in a vm: an import's names come from the global scope again (the vm context's, or undefined), and the exports and
// bare imports are blanked. Line numbers are kept. A .ts file (S6) by its .js name, its types stripped.
// `together`: files run as one script with it, whose imports of each other are blanked (their names are the script's own).
const { pageSource } = require('../build/page-ts.js');

const classic = (f, together = []) =>
  pageSource(f)
    .replace(/^import (\{[^}]*\}) from '\.\/([^']*)';/gm, (s, names, from) => (together.includes(from) ? s : `var ${names} = globalThis;`))
    .replace(/^(?:import|export) [^;]*;/gm, (s) => s.replace(/[^\n]/g, ' '));
module.exports = classic;
// rtc (S6): rtc.ts makes it from its own part and mix.ts's and native-mix.ts's, in the page's order
const RTC = ['mix.js', 'native-mix.js', 'rtc.js'];
module.exports.rtc = () => RTC.map((f) => classic(f, RTC)).join('\n');
