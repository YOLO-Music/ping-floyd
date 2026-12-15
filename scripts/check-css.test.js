const { test } = require('node:test');
const assert = require('node:assert');
const { check, duplicates, checkAll, tokensOf, hexWarnings, used } = require('./check-css.js');

test('style.css and status.css pass check-css', () => {
  const { errors, warnings } = checkAll();
  // report only for now: duplicate selectors (strict after 0.4.0) and hex colors that could be their :root token
  if (warnings.length) console.log(`check-css: ${warnings.length} warning(s), not failing yet:\n  ${warnings.join('\n  ')}`);
  assert.deepEqual(errors, []);
});

test('self-test: each check fails a bad sheet and passes a good one', () => {
  const isUsed = used(['el("div", { className: "a b" }); x.id = \'c\'; `<i class="tok-${k}">`;']);
  const bad = check(
    ['.a { color: red; }', '.gone, #nope { color: red; }', '.b[hidden] { display: none; }', 'p { margin: 0; }', '@media (max-width: 1px) { .a { color: blue; } }', '.a { margin: 0; }'].join('\n'),
    'bad.css',
    isUsed
  );
  assert.deepEqual(
    bad.map((e) => e.split(' ').slice(0, 2).join(' ')),
    ['bad.css:2: .gone', 'bad.css:2: #nope', 'bad.css:3: .b[hidden]', 'bad.css:4: "p"']
  );
  assert.deepEqual(duplicates('.a { color: red; }\n@media (max-width: 1px) { .a { color: blue; } }\n.a { margin: 0; }', 'd.css'), ['d.css:3: ".a" is also at line 1: merge them']);
  assert.deepEqual(
    check(
      [
        ':root { --x: #fff; }',
        '[hidden] { display: none !important; }',
        'button, input:hover { margin: 0; }',
        '.a .tok-kw, #c { color: red; }',
        '.a:not([hidden]) { display: none; }',
        '@media (max-width: 1px) { .a { color: blue; } }',
        '@keyframes k { from { opacity: 0; } }',
        '.b { background: url("data:x.y#z{}"); }'
      ].join('\n'),
      'good.css',
      isUsed
    ),
    []
  );
  assert.deepEqual(hexWarnings('.a { color: #FFF; border-color: #123; }', 'x.css', tokensOf(':root { --text: #fff; }')), ['x.css:1: #FFF is var(--text)']);
});
