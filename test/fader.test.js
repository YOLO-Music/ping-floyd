// The one fader's maths (renderer/fader.ts): dB and gain, the value said, a saved gain as a fader shows it, Alt-drag.
const test = require('node:test');
const assert = require('node:assert');
const { toDb, fromDb, dbText, gainDb, fineValue, FLOOR } = require('../renderer/fader.ts');

test('dB and gain: 0 dB is unity, −60 dB and below is silence, and back', () => {
  assert.equal(toDb(1), 0);
  assert.equal(fromDb(0), 1);
  assert.equal(toDb(0), FLOOR);
  assert.equal(fromDb(FLOOR), 0);
  assert.ok(Math.abs(fromDb(6) - 2) < 0.01); // +6 dB: the jam head's old 200 %
  assert.ok(Math.abs(toDb(fromDb(-12.5)) + 12.5) < 1e-9);
});

test('the value said: signed, one decimal, −∞ at the bottom', () => {
  assert.equal(dbText(0), '0.0 dB');
  assert.equal(dbText(-6), '−6.0 dB');
  assert.equal(dbText(3.5), '+3.5 dB');
  assert.equal(dbText(-60), '−∞');
});

test('a saved gain as a fader shows it: 0.5 dB steps, between −60 and its top', () => {
  assert.equal(gainDb(1), 0);
  assert.equal(gainDb(0.5), -6); // the soundboard's old 50 %
  assert.equal(gainDb(0), FLOOR);
  assert.equal(gainDb(2), 0); // a friend's volume stops at 0 dB (no boost)
  assert.equal(gainDb(2, 6), 6); // a jam track's 200 %: +6 dB
  assert.equal(gainDb(1.5, 6), 3.5);
});

test('Alt-drag: a tenth of the speed, on the steps, inside the range', () => {
  // a 240 px strip from −60 to +6: the whole length moves it 6.6 dB, not 66
  assert.equal(fineValue(0, 240, 240, -60, 6, 0.5), 6); // 6.6, stopped at the top
  assert.equal(fineValue(0, 120, 240, -60, 6, 0.5), 3.5); // 3.3 dB, on the 0.5 steps
  assert.equal(fineValue(0, -120, 240, -60, 6, 0.5), -3.5);
  assert.equal(fineValue(-59, -240, 240, -60, 6, 0.5), -60); // never below the bottom
  assert.equal(fineValue(-50, 0, 120, -80, 0, 1), -50);
});
