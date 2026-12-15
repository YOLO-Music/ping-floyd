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
