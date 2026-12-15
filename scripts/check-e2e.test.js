const { test } = require('node:test');
const assert = require('node:assert');
const { check, checkAll } = require('./check-e2e.js');

test('the e2e scripts hand the page its code intact', () => assert.deepEqual(checkAll(), []));

test('self-test: a bad snippet fails, a good one passes', () => {
  // the two bugs that broke runs: \' in a quoted string (a SyntaxError once cooked) and \( in a regex (a group)
  const bad = check("await X(`$('x').querySelector('[aria-label=\"alice\\'s\"]')`);\nawait A.run(`return /a \\(b\\)/.test(${v})`);\nX(`return (`);", 'bad.js');
  assert.equal(bad.filter((m) => /loses its backslash/.test(m)).length, 3);
  assert.equal(bad.filter((m) => /SyntaxError/.test(m)).length, 2);
  assert.deepEqual(check("const s = `a\\'b`; await B.run(`return /a \\\\(b\\\\)/.test(${v}) && \"it's\"`); X(`${WAIT} const x = 1;`);", 'good.js'), []);
});

// web-e2e.js runs without Electron, so it keeps copies of e2e.js's tone helpers (until a shared module exists): keep them alike
test('web-e2e.js\'s TONE, LR_TONE, LR_HEARD and lrOk equal e2e.js\'s', () => {
  const read = (f) => require('fs').readFileSync(require('path').join(__dirname, f), 'utf8');
  const [desk, web] = [read('e2e.js'), read('web-e2e.js')];
  for (const name of ['TONE', 'LR_TONE', 'LR_HEARD', 'lrOk']) {
    const decl = (src) => src.match(new RegExp(`^const ${name} = .*(?:\\n .*)*`, 'm'))?.[0]; // the line and its indented ones
    assert.ok(decl(desk), `${name} in e2e.js`);
    assert.equal(decl(web), decl(desk), `${name} differs`);
  }
});
