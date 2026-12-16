// The in-game overlay (desktop/overlay.ts, #710): where its window goes. Electron's window code runs in the e2e (overlayChecks).
const test = require('node:test');
const assert = require('assert');
const { placeOverlay, CORNERS } = require('../desktop/overlay.ts');

test('the overlay sits in the corner picked, inside the work area, top-left for anything else', () => {
  const area = { x: 100, y: 25, width: 1920, height: 1055 }; // a second display, under a menu bar
  const size = { width: 240, height: 360 };
  assert.deepStrictEqual(CORNERS, ['top-left', 'top-right', 'bottom-left', 'bottom-right']);
  assert.deepStrictEqual(placeOverlay('top-left', area, size, 16), { x: 116, y: 41, ...size });
  assert.deepStrictEqual(placeOverlay('top-right', area, size, 16), { x: 1764, y: 41, ...size });
  assert.deepStrictEqual(placeOverlay('bottom-left', area, size, 16), { x: 116, y: 704, ...size });
  assert.deepStrictEqual(placeOverlay('bottom-right', area, size, 16), { x: 1764, y: 704, ...size });
  for (const junk of [undefined, null, 'middle', 42, { corner: 'top-right' }]) assert.deepStrictEqual(placeOverlay(junk, area, size, 16), placeOverlay('top-left', area, size, 16));
});
