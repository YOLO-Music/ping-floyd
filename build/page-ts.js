// The page's TypeScript (S6, #505): renderer/<name>.ts is served (npm run dev) and built (npm run build) as <name>.js,
// its types stripped by Node's own stripper (the one Node runs the tests' .ts files with): every line and column stay
// where they were, so a stack trace's line is the source's, and the checks that read the page's code (check-scripts.js,
// test/classic.js) read what the browser runs. tsconfig.json's erasableSyntaxOnly keeps each .ts strippable.
const fs = require('fs');
const path = require('path');
const { stripTypeScriptTypes } = require('module');

const DIR = path.join(__dirname, '../renderer');

function stripTypes(code) {
  const { emitWarning } = process;
  process.emitWarning = () => {}; // its one "experimental" warning, on every build and test run
  try {
    return stripTypeScriptTypes(code);
  } finally {
    process.emitWarning = emitWarning;
  }
}
// renderer/<f> as the page loads it (f a .js name): the file, or its .ts with the types stripped
const pageSource = (f, dir = DIR) => {
  const ts = path.join(dir, f.replace(/\.js$/, '.ts'));
  // both: the build would emit the .ts over the .js (an old status.ts, the user's status, once hid the release dashboard's status.js)
  if (f.endsWith('.js') && fs.existsSync(ts) && fs.existsSync(path.join(dir, f))) throw new Error(`renderer/${f} and its .ts both exist: rename one`);
  return f.endsWith('.js') && fs.existsSync(ts) ? stripTypes(fs.readFileSync(ts, 'utf8')) : fs.readFileSync(path.join(dir, f), 'utf8');
};
// renderer/'s file names as the page knows them: a .ts by its .js name
const pageFiles = (dir = DIR) => fs.readdirSync(dir).map((f) => f.replace(/\.ts$/, '.js'));

module.exports = { pageSource, pageFiles };
