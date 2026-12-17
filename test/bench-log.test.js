// desktop/bench-log.ts: --bench-log's lines are the rewrite's tools/bench contract (rewrite-adr.md ADR-004): pinned here
const test = require('node:test');
const assert = require('node:assert');
const { benchLine } = require('../desktop/bench-log.ts');

test('benchLine: exactly "<name> unix_ms=<n>" per event, nothing for anything else', () => {
  assert.equal(benchLine('interactive', 1797459513147), 'first interactive frame unix_ms=1797459513147\n');
  assert.equal(benchLine('joined', 1797459513150), 'joined unix_ms=1797459513150\n');
  assert.equal(benchLine('in-call', 1797459513999), 'in-call unix_ms=1797459513999\n');
  for (const bad of ['toString', 'first interactive frame', '', null, 5, { event: 'joined' }]) assert.equal(benchLine(bad, 1), null);
});
