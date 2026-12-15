const test = require('node:test');
const assert = require('node:assert');
const { checkNames, matcher, shown, pfHostLines, results, report } = require('./e2e-unrun.js');

test('names: quotes, escapes, nested quotes, multi-line calls, not other calls', () => {
  const src = [
    "check('a: it\\'s fine', ok);",
    'check("camera in alice\'s tile", ok);',
    "nativeChecks(X); rtc.check('no'); recheck('no');",
    'check(',
    "  'multi-line',",
    '  ok);',
    "check('a signal check (\"Press play…\") passes', ok); check('run', false, e.message);"
  ].join('\n');
  assert.deepStrictEqual(
    checkNames(src).map((c) => [shown(c.parts), c.line, c.onlyFail]),
    [
      ["a: it's fine", 1, false],
      ["camera in alice's tile", 2, false],
      ['multi-line', 5, false],
      ['a signal check ("Press play…") passes', 7, false],
      ['run', 7, true]
    ]
  );
});

test('names: template literals, holes (nested templates, braces, quotes) become wildcards', () => {
  const src = 'check(`join${k === 1 ? \'\' : ` (shard ${k}/${n})`} done ${f({ a: "}" })}`, ok);\ncheck(`plain \\`tick\\``, ok)';
  assert.deepStrictEqual(
    checkNames(src).map((c) => c.parts),
    [['join', ' done ', ''], ['plain `tick`']]
  );
});

test('matching: holes match any text; the name ends at two spaces or the line end', () => {
  const re = matcher(['account dialog (', '): one title']);
  assert.ok(re.test('account dialog (phone): one title  {"x":1}'));
  assert.ok(re.test('account dialog (computer): one title'));
  assert.ok(re.test('account dialog (a): one title  '));
  assert.ok(!re.test('account dialog (phone): one title and more'));
  assert.ok(!re.test('xaccount dialog (phone): one title'));
  assert.ok(matcher(['a.b (c)']).test('a.b (c)  (detail)') && !matcher(['a.b (c)']).test('aXb (c)'));
});

test('log lines: plain and gh run view --log prefixed', () => {
  assert.deepStrictEqual(results('PASS  one  (x)\nnoise\nmac\tDesktop e2e\t2026-12-15T01:50:00.1Z FAIL  two\nSKIP  three (why)\n'), [
    ['PASS', 'one  (x)'],
    ['FAIL', 'two'],
    ['SKIP', 'three (why)']
  ]);
});

test('pf-host lines: after the SKIP in its function, and functions only called from there', () => {
  const src = [
    'async function inner(X) {', //   1
    "  check('inner', 1);", //        2
    '}', //                           3
    'async function native(X) {', //  4
    "  check('before', 1);", //       5
    "  if (!ok) return console.log('SKIP  native (pf-host not built: npm run native:build)');", // 6
    "  check('after', 1);", //        7
    '  await inner(X);', //           8
    '}', //                           9
    'async function plain(X) {', //   10
    "  check('plain', 1);", //        11
    '}', //                           12
    'plain(1); native(1);' //        13
  ].join('\n');
  const need = pfHostLines(src);
  assert.deepStrictEqual(
    [2, 5, 7, 11].map((l) => need.has(l)),
    [true, false, true, false]
  );
  assert.deepStrictEqual([...pfHostLines(src.replace(/\n/g, '\r\n'))].sort(), [...need].sort()); // a CRLF checkout
  const [r, other] = report(
    { f: src, g: "check('plain', 1);" },
    {
      f: [
        ['PASS', 'before'],
        ['FAIL', 'after'],
        ['PASS', 'plain  ']
      ]
    }
  );
  assert.deepStrictEqual(
    r.checks.map((c) => [c.name, c.pfHost, c.pass, c.fail]),
    [
      ['inner', true, 0, 0],
      ['before', false, 1, 0],
      ['after', true, 0, 1],
      ['plain', false, 1, 0]
    ]
  );
  assert.deepStrictEqual(
    other.checks.map((c) => [c.name, c.pass]),
    [['plain', 0]]
  ); // f's log doesn't pass g's check
});
