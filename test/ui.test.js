// The picker's keyboard logic (renderer/ui.ts): ↑ ↓ Home End over disabled options, type-ahead and the search filter.
const test = require('node:test');
const assert = require('node:assert');
const { pickerMove, pickerType, pickerFilter, PICKER_SEARCH } = require('../renderer/ui.ts');

const opts = [{ label: 'Off', disabled: true }, { label: 'TONE3000' }, { label: 'Tape' }, { label: 'None (hardware amp)', desc: 'A modeler or amp' }, { label: 'Spare', disabled: true }];

test('pickerMove: ↑ ↓ step over disabled options and stop at the ends', () => {
  assert.equal(pickerMove('ArrowDown', -1, opts), 1); // nothing active yet: the first that can be picked
  assert.equal(pickerMove('ArrowDown', 1, opts), 2);
  assert.equal(pickerMove('ArrowDown', 3, opts), 3); // the last one stays (Spare is disabled)
  assert.equal(pickerMove('ArrowUp', 1, opts), 1); // Off is disabled: stays on TONE3000
  assert.equal(pickerMove('ArrowUp', -1, opts), 3); // ↑ with nothing active: the last
  assert.equal(pickerMove('ArrowUp', 3, opts), 2);
});

test('pickerMove: Home and End go to the first and last that can be picked; other keys are not moves', () => {
  assert.equal(pickerMove('Home', 3, opts), 1);
  assert.equal(pickerMove('End', 1, opts), 3);
  assert.equal(pickerMove('Enter', 2, opts), undefined);
  assert.equal(pickerMove('a', 2, opts), undefined);
  assert.equal(pickerMove('ArrowDown', -1, []), -1); // an empty list (a search with no match)
  assert.equal(pickerMove('Home', -1, [{ disabled: true }]), -1);
});

test('pickerType: the next option starting with the typed text, wrapping, never a disabled one', () => {
  assert.equal(pickerType(opts, 0, 't', -1), 1);
  assert.equal(pickerType(opts, 2, 't', 1), 2); // t again: the next T
  assert.equal(pickerType(opts, 3, 't', 2), 1); // wraps
  assert.equal(pickerType(opts, 1, 'ta', 1), 2); // typed on: "ta" from the current one
  assert.equal(pickerType(opts, 0, 'o', 1), 1); // Off is disabled: stays
  assert.equal(pickerType(opts, 0, 's', 2), 2); // Spare is disabled
  assert.equal(pickerType(opts, 0, 'NONE', 1), 3); // any case
});

test('pickerFilter: label or description, any case, trimmed; a search box over PICKER_SEARCH options', () => {
  assert.deepEqual(
    pickerFilter(opts, ' TA ').map((o) => o.label),
    ['Tape']
  );
  assert.deepEqual(
    pickerFilter(opts, 'modeler').map((o) => o.label),
    ['None (hardware amp)']
  );
  assert.equal(pickerFilter(opts, '').length, opts.length);
  assert.equal(PICKER_SEARCH, 8);
});
