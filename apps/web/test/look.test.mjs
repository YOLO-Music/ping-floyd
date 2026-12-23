// node --test apps/web/test/look.test.mjs: the message list's lines and grouping, and a room's letters
import test from 'node:test';
import assert from 'node:assert/strict';
import { chatRows, firstUnread } from '../src/chat-rows.js';
import { railLabel } from '../src/room-label.js';
import { memberGroups } from '../src/member-groups.js';
import { search } from '../src/settings-nav.js';

const at = (day, min) => new Date(2026, 0, day, 12, min).getTime();
const msg = (key, ts, name = 'Jo', extra = {}) => ({ key, ts, name, from: name, mine: false, ...extra });

test('a byline per sender, five minutes, day and New', () => {
  const list = [msg('a', at(1, 0)), msg('b', at(1, 1)), msg('c', at(1, 9)), msg('d', at(1, 10), 'Sam'), msg('e', at(2, 0), 'Sam'), msg('f', at(2, 1), 'Sam')];
  const rows = chatRows(list, 'f');
  assert.deepEqual(rows.map((r) => (r.m ? `${r.key}${r.cont ? '+' : ''}` : r.isNew ? 'new' : 'day')), ['day', 'a', 'b+', 'c', 'd', 'day', 'e', 'new', 'f']);
});

test('a system line breaks a group', () => {
  const rows = chatRows([msg('a', at(1, 0)), msg('b', at(1, 1), 'Jo', { system: true }), msg('c', at(1, 2))]);
  assert.deepEqual(rows.filter((r) => r.m).map((r) => r.cont), [false, false, false]);
});

test('the first unseen is counted from others only', () => {
  const list = [msg('a', 1), msg('b', 2), msg('c', 3, 'Alex', { mine: true }), msg('d', 4)];
  assert.equal(firstUnread(list, 2), 'b');
  assert.equal(firstUnread(list, 0), null);
  assert.equal(firstUnread(list, 9), null);
});

test('room letters', () => {
  assert.deepEqual(['demo', 'band2', 'movie-night-3'].map(railLabel), ['D', 'B2', 'MN3']);
});

test('member groups: guests apart, invisible and seen-before under Offline', () => {
  const m = (id, more = {}) => ({ id, who: `a:${id}`, guest: false, ...more });
  const groups = memberGroups([m(1), m(2, { guest: true, who: 'g:2' }), m(3, { presence: 'invisible' })], [{ who: 'a:1', seen: 1 }, { who: 'a:8', seen: 1 }, { who: 'a:9', seen: 2 }]);
  assert.deepEqual(groups.map(([t, rows]) => [t, rows.map((r) => r.id ?? r.who)]), [['Online', [1]], ['Guests', [2]], ['Offline', [3, 'a:9', 'a:8']]]);
});

test('settings search: every word, and Room settings only for an admin', () => {
  assert.deepEqual([...new Set(search('room pass', true).map((h) => h.section))], ['access']);
  assert.deepEqual(search('room pass', false), []);
  assert.deepEqual(search('accent', false), [{ section: 'appearance', control: 'Accent colour' }]);
  assert.deepEqual(search('  ', true), []);
});
