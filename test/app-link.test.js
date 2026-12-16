// desktop/app-link.ts: the pingfloyd:// link main.js takes from the OS (open-url on a Mac, second-instance's argv on Windows)
const test = require('node:test');
const assert = require('node:assert');
const { proofOf } = require('../desktop/app-link.ts');

test('proofOf: only pingfloyd://discord?proof= and 6 digits', () => {
  assert.equal(proofOf('pingfloyd://discord?proof=012345'), '012345');
  assert.equal(proofOf('pingfloyd://discord/?proof=999999'), '999999'); // an OS may add the slash
  for (const no of [
    'pingfloyd://discord?proof=12345',
    'pingfloyd://discord?proof=1234567',
    'pingfloyd://discord?proof=12345a',
    'pingfloyd://discord?proof=123456&x=1',
    'pingfloyd://discord?x=1&proof=123456',
    'pingfloyd://discord?proof=123456#x',
    'pingfloyd://discord?proof=123456\n',
    'pingfloyd://discord?proof=１２３４５６',
    'pingfloyd://evil?proof=123456',
    'pingfloyd://discord.evil?proof=123456',
    'pingfloyd://user@discord?proof=123456',
    'pingfloyd://discord/x?proof=123456',
    'pingfloyd:discord?proof=123456',
    'PINGFLOYD://discord?proof=123456x',
    'https://discord?proof=123456',
    'xpingfloyd://discord?proof=123456',
    ' pingfloyd://discord?proof=123456',
    '--inspect',
    '',
    null,
    undefined,
    123456,
    { toString: () => 'pingfloyd://discord?proof=123456' }
  ])
    assert.equal(proofOf(no), null, String(no));
});
