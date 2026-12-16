// What's new's decisions (renderer/whats-new.ts), with fixed version lists: not the whats-new.json each release rewrites.
const test = require('node:test');
const assert = require('node:assert');
const { newer, launchNote, notesSince } = require('../renderer/whats-new.ts');

test('newer: numeric parts, so 0.10.0 is after 0.9.0', () => {
  assert.ok(newer('0.10.0', '0.9.0'));
  assert.ok(newer('1.0.0', '0.99.99'));
  assert.ok(!newer('0.9.0', '0.10.0'));
  assert.ok(!newer('0.9.0', '0.9.0'));
});

test('launchNote: a pill after an update; quietly stored on a first install or a rollback; nothing in a dev build or on the same version', () => {
  assert.strictEqual(launchNote('0.10.0', '0.9.0', true), 'pill');
  assert.strictEqual(launchNote('0.10.0', undefined, true), 'pill', 'a friend from before the pill came (a name, no lastVersion)');
  assert.strictEqual(launchNote('0.10.0', undefined, false), 'store', 'a first install: no name yet');
  assert.strictEqual(launchNote('0.9.0', '0.10.0', true), 'store', 'a rollback');
  assert.strictEqual(launchNote('dev', '0.9.0', true), '');
  assert.strictEqual(launchNote('0.10.0', '0.10.0', true), '');
});

test('notesSince: from the pill the releases since the one you came from, never one newer than this build; else all; the newest if none', () => {
  const all = ['0.11.0', '0.10.0', '0.9.1', '0.9.0', '0.8.0'].map((version) => ({ version }));
  const v = (list) => list.map((n) => n.version).join();
  assert.strictEqual(v(notesSince(all, '0.10.0', '0.9.0')), '0.10.0,0.9.1', 'since 0.9.0, up to this build');
  assert.strictEqual(v(notesSince(all, '0.10.0', null)), '0.10.0,0.9.1,0.9.0,0.8.0', 'from User settings: all up to this build');
  assert.strictEqual(v(notesSince(all, '', null)), '0.11.0,0.10.0,0.9.1,0.9.0,0.8.0', 'a dev build: all');
  assert.strictEqual(v(notesSince(all, '0.10.0', '0.10.0')), '0.10.0', 'nothing newer: the newest of this build');
  assert.deepStrictEqual(notesSince([], '0.10.0', '0.9.0'), []);
});
