const { test } = require('node:test');
const assert = require('node:assert');
const fs = require('fs');
const path = require('path');
const { split, account, BUDGET, SECTIONS } = require('./split-docs.js');

// A one-file CLAUDE.md with every expected heading, a line for every route and a plain line where a section has a home
// for unrouted lines (Key rules is strict: none there). The table lines repeat on purpose: a multiset, not a set.
function fixture({ drop, extra = [] } = {}) {
  const out = ['# Title', '', 'Intro line.'];
  for (const [key, , routes = [], strict] of SECTIONS) {
    if (!key || key === drop) continue;
    out.push('', `${key} (heading)`);
    if (!strict) out.push('| File | Role |', '|---|---|', `plain line of ${key}`);
    for (const [start] of routes) out.push(`${start} routed line`);
    if (key === '## Key rules') out.push(...extra);
  }
  return out.join('\n') + '\n';
}
const nonBlank = (t) => t.split('\n').filter((l) => l.trim());

test('every line of CLAUDE.md lands in exactly one file, none lost or duplicated', () => {
  const old = fixture();
  const { outputs, added } = split(old);
  const got = Object.values(outputs).flatMap(nonBlank);
  assert.equal(got.length - added.length, nonBlank(old).length);
  for (const line of nonBlank(old).filter((l) => l.includes('routed line'))) {
    assert.equal(got.filter((l) => l === line).length, 1, line);
  }
  assert.ok(outputs['notes/voice-call.md'].includes('- **Only the lower member id routed line'));
  assert.ok(outputs['CLAUDE.md'].includes('- **Test copies must run with routed line'));
  assert.deepEqual(split(old).outputs, outputs, 'deterministic');
  // the accounting itself catches a lost or a duplicated line
  const lost = { ...outputs, 'CLAUDE.md': outputs['CLAUDE.md'].replace('Intro line.\n', '') };
  assert.throws(() => account(old, lost, added), /1x in CLAUDE.md, 0x moved: Intro line/);
  const twice = { ...outputs, 'notes/backlog.md': outputs['notes/backlog.md'] + 'Intro line.\n' };
  assert.throws(() => account(old, twice, added), /1x in CLAUDE.md, 2x moved: Intro line/);
});

test('it stops on a missing heading, an unknown one, an unrouted Key rule, an already split file or a CLAUDE.md over budget', () => {
  assert.throws(() => split(fixture({ drop: '## Status' })), /expected heading\(s\) missing from CLAUDE.md: ## Status/);
  assert.throws(() => split(fixture() + '## Something new\nx\n'), /unknown section "## Something new"/);
  assert.throws(() => split(fixture({ extra: ['- **A new rule** with no route'] })), /no route for "- \*\*A new rule/);
  assert.throws(() => split(split(fixture()).outputs['CLAUDE.md']), /already split/);
  const big = fixture().replace('plain line of ## What the owner wants', 'x'.repeat(BUDGET));
  assert.throws(() => split(big), /over 12288/);
});

test(`.claude/CLAUDE.md (loaded into every session) is at most ${BUDGET} bytes`, () => {
  // a Windows checkout has CRLF: count the bytes as committed (LF), the size every session loads
  const size = Buffer.byteLength(fs.readFileSync(path.join(__dirname, '..', '.claude', 'CLAUDE.md'), 'utf8').replace(/\r\n/g, '\n'));
  assert.ok(size <= BUDGET, `${size} bytes: route more to a notes file in scripts/split-docs.js`);
});
