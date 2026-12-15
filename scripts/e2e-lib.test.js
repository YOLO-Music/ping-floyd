const test = require('node:test');
const assert = require('node:assert');
const { PORTS, MAX_SHARDS, SLOT, SLOTS, portsAt } = require('./e2e-lib');

const used = (name, o, n) => {
  const { ports, step = 0 } = PORTS[name];
  return Array.from({ length: step ? n : 1 }, (_, i) => ports.map((p) => p + o + i * step)).flat();
};

test('no two scripts share a port at one offset, with 1 to 3 shards (and up to the most)', () => {
  for (let o = 0; o <= 1000; o += 10)
    for (let n = 1; n <= MAX_SHARDS; n++) {
      const owner = new Map();
      for (const name of Object.keys(PORTS))
        for (const p of new Set(used(name, o, n))) {
          assert.ok(!owner.has(p), `offset ${o}, ${n} shards: port ${p} is ${owner.get(p)}'s and ${name}'s`);
          owner.set(p, name);
        }
    }
});

test('runs at different free-offset slots never share a port, and every port fits', () => {
  const owner = new Map();
  for (let k = 0; k < SLOTS; k++)
    for (const p of new Set(portsAt(k * SLOT))) {
      assert.ok(p < 65536, `port ${p}`);
      assert.ok(!owner.has(p) || owner.get(p) === k, `port ${p} at slots ${owner.get(p)} and ${k}`);
      owner.set(p, k);
    }
});

test('with PF_PORT_OFFSET unset, a second run picks another slot than a live one', () => {
  const { execFileSync } = require('child_process');
  const env = { ...process.env };
  delete env.PF_PORT_OFFSET;
  const pick = `const l = require(${JSON.stringify(require.resolve('./e2e-lib'))}); console.log(l.portOffset())`;
  const both = execFileSync(
    process.execPath,
    ['-e', `${pick}; console.log(require('child_process').execFileSync(process.execPath, ['-e', ${JSON.stringify(pick)}], { env: { ...process.env, PF_PORT_OFFSET: '' } }).toString().trim())`],
    { env }
  )
    .toString()
    .trim()
    .split('\n')
    .map(Number);
  assert.strictEqual(both.length, 2);
  assert.notStrictEqual(both[0], both[1]);
  assert.ok(
    both.every((o) => o % SLOT === 0),
    both.join()
  );
});
