// drag.ts edgeScroll (#722): how far a drag held near a list's edge scrolls it, with a stub scroller (a rect, scroll values).
// The e2e (scripts/e2e.js) keeps one real drag for the wiring; the maths is here, free of a CI runner's frame rate.
const test = require('node:test');
const assert = require('node:assert');
const vm = require('vm');
const { edgeScroll } = vm.runInNewContext(require('./classic')('drag.js') + '\n;({ edgeScroll })', {});

// a list 400 px tall (top 100) or wide (left 100), scrolled to `at`
const box = (at = 1000) => ({ scrollTop: at, scrollLeft: at, getBoundingClientRect: () => ({ top: 100, bottom: 500, left: 100, right: 500 }) });
const step = (p, x, inset, at) => {
  const s = box(at),
    k = x ? 'scrollLeft' : 'scrollTop',
    moved = edgeScroll(s, p, x, inset);
  return { by: s[k] - (at ?? 1000), moved };
};
const y = (clientY) => ({ clientX: 300, clientY });
const x = (clientX) => ({ clientX, clientY: 300 });

test('edgeScroll: none in the middle; down near the bottom, up near the top, faster nearer the edge, at most 24 px a frame', () => {
  assert.deepStrictEqual(step(y(300)), { by: 0, moved: false });
  assert.deepStrictEqual(step(y(160)), { by: 0, moved: false }, 'just outside the 48 px zone');
  const near = step(y(480)).by,
    nearer = step(y(498)).by;
  assert.ok(near > 0 && nearer > near, `${near} then ${nearer}`);
  assert.ok(step(y(110)).by < 0, 'up near the top');
  assert.strictEqual(step(y(499)).by, 23.5);
  assert.strictEqual(step(y(120)).by, -14);
});

test('edgeScroll: past the window edge it keeps scrolling at full speed; sideways with x; inset moves the start zone (sticky heads)', () => {
  assert.strictEqual(step(y(900)).by, 24, 'the pointer left the window below');
  assert.strictEqual(step(y(-50)).by, -24, 'and above');
  assert.ok(step(x(490), true).by > 0, 'right');
  assert.ok(step(x(110), true).by < 0, 'left');
  assert.deepStrictEqual(step(x(300), true), { by: 0, moved: false });
  assert.deepStrictEqual(step(x(200), true), { by: 0, moved: false });
  assert.ok(step(x(200), true, 120).by < 0, 'within 48 px past a 120 px inset');
});

test('edgeScroll: says false at the end of the list (the scroller clamps), so a hold stops moving what it drags', () => {
  const s = { scrollTop: 0, getBoundingClientRect: () => ({ top: 100, bottom: 500 }) };
  Object.defineProperty(s, 'scrollTop', { get: () => 0, set: () => {} }); // already at the top: the browser keeps 0
  assert.strictEqual(edgeScroll(s, y(110), false), false);
});
