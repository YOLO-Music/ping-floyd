// menu.js menuNav: the one menu's keys (arrows wrap, Home, End, type-ahead), #659
const { test } = require('node:test');
const assert = require('node:assert');
const { menuNav, menuItem, subKey } = require('vm').runInNewContext(`${require('./classic')('menu.js')}\n({ menuNav, menuItem, subKey })`, {});

const L = ['Profile', 'Message', 'Mention', 'Copy name', 'Mute for me', 'Kick'];
test('arrows move and wrap; Home and End; from no focus yet', () => {
  assert.equal(menuNav('ArrowDown', 0, L), 1);
  assert.equal(menuNav('ArrowDown', 5, L), 0);
  assert.equal(menuNav('ArrowUp', 0, L), 5);
  assert.equal(menuNav('ArrowUp', -1, L), 5);
  assert.equal(menuNav('ArrowDown', -1, L), 0);
  assert.equal(menuNav('Home', 3, L), 0);
  assert.equal(menuNav('End', 0, L), 5);
});
test("keys it doesn't handle stay the control's (a slider's left and right)", () => {
  assert.equal(menuNav('ArrowLeft', 2, L), -1);
  assert.equal(menuNav('Enter', 2, L), -1);
  assert.equal(menuNav('ArrowDown', -1, []), -1);
});
test('type-ahead: a letter jumps to the next item starting with it, again moves on, a word narrows it', () => {
  assert.equal(menuNav('m', 0, L, 'm'), 1);
  assert.equal(menuNav('m', 1, L, 'mm'), 2); // the same letter again: the next one
  assert.equal(menuNav('m', 4, L, 'm'), 1); // wraps
  assert.equal(menuNav('u', 1, L, 'mu'), 4); // "mu": Mute for me
  assert.equal(menuNav('K', 0, L, 'K'), 5); // any case
  assert.equal(menuNav('z', 2, L, 'z'), 2); // no match: stays
});

// the item model (#772): the older forms read as the new one
test('menuItem: arrays, checked and act null read as the item model; a heading; a divider as it is', () => {
  const act = () => {};
  assert.deepEqual({ ...menuItem(['All messages', act, undefined, true]) }, { text: 'All messages', act, swatch: undefined, check: true });
  assert.equal(menuItem({ text: 'Mic', act, checked: false }).check, false);
  assert.deepEqual({ ...menuItem(['Notifications', null]) }, { heading: 'Notifications' });
  assert.deepEqual({ ...menuItem({ heading: 'Room' }) }, { heading: 'Room' });
  assert.equal(menuItem({ text: 'Mute', sub: [] }).text, 'Mute'); // a submenu's item needs no act
  assert.equal(menuItem('-'), '-');
});
test("subKey: → opens an item's submenu, ← closes the submenu it is in, else nothing", () => {
  assert.equal(subKey('ArrowRight', false, true), 'open');
  assert.equal(subKey('ArrowRight', false, false), '');
  assert.equal(subKey('ArrowLeft', true, false), 'close');
  assert.equal(subKey('ArrowLeft', false, true), '');
  assert.equal(subKey('ArrowDown', true, true), '');
});
