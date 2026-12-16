const { test } = require('node:test');
const assert = require('node:assert');
const { check, duplicates, checkAll, scale, raw, used } = require('./check-css.js');

test('the stylesheets pass check-css', () => {
  const { errors, warnings } = checkAll();
  // report only for now: duplicate selectors (strict after 0.4.0)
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
});

test('raw values where a token exists fail (#772); tokens, custom properties, off-scale steps and ALLOW pass', () => {
  const tokens = ':root { --s-2: 8px; --fs-md: 13px; --x: #fff; }\n:root { --s-9: 8px; }';
  const space = scale(tokens, 's'),
    type = scale(tokens, 'fs');
  assert.deepEqual([...space], [['8px', '--s-2']]);
  const bad = [
    '.a { color: #FFF; border-radius: 3px; }',
    '.b { font-size: 13px; padding: 8px 10px; }',
    '.c { box-shadow: inset 0 1px 3px rgba(0, 0, 0, .5), 0 2px 6px rgba(0, 0, 0, .5); gap: 0 8px; }',
    '.d {\n  font: 600 12px/1 sans-serif; }'
  ].join('\n');
  assert.deepEqual(
    raw(bad, 'x.css', space, type).map((e) => e.replace(/: [^:]*$/, '').replace(/^(x\.css:\d+: [\w-]+).*/, '$1')),
    ['x.css:1: color', 'x.css:1: border-radius', 'x.css:2: font-size', 'x.css:2: padding', 'x.css:3: box-shadow', 'x.css:3: gap', 'x.css:5: font']
  );
  assert.match(raw('.b { font-size: 13px; }', 'x.css', space, type)[0], /use --fs-md$/);
  const good = [
    '.a { --c: #fff; color: var(--c); border-radius: 50% var(--r-md) 0; padding: 10px var(--s-2) calc(8px + 1px); }',
    '.b { box-shadow: 0 0 0 2px var(--focus), inset 0 2px 4px rgba(0, 0, 0, .3), 0 0 6px var(--led-red), var(--elev-2); font-size: 1.5em; }',
    '.c { font-size: clamp(20px, 4vw, 40px); mask: linear-gradient(black, transparent); }',
    '.tok-keyword { color: #a40e26; }',
    '.mw-rain i { color: #fff; font-size: 64px; }'
  ].join('\n');
  assert.deepEqual(raw(good, 'x.css', space, type), []);
});
