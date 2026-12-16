// desktop/debug-switch.ts: the switches a packaged mac app refuses to start with (#567)
const test = require('node:test');
const assert = require('node:assert');
const { debugSwitch } = require('../desktop/debug-switch.ts');

test('debugSwitch: remote debugging and launcher switches, in any form Chromium takes', () => {
  const app = '/Applications/Ping Floyd.app/Contents/MacOS/Ping Floyd';
  for (const s of [
    '--remote-debugging-port=9222',
    '--remote-debugging-pipe',
    '-remote-debugging-port=0',
    '--Remote-Debugging-Port=1',
    '--remote-debugging-address=0.0.0.0',
    '--renderer-cmd-prefix=/tmp/x',
    '--gpu-launcher=/tmp/x',
    '--utility-cmd-prefix=/tmp/x',
    '--browser-subprocess-path=/tmp/x'
  ])
    assert.strictEqual(debugSwitch([app, '--hidden', s]), s, s);
  // what a normal launch, the updater's relaunch and the tests pass; --inspect is the fuse's job
  assert.strictEqual(debugSwitch([app]), undefined);
  assert.strictEqual(debugSwitch([app, '--hidden', '--mute-audio', '--user-data-dir=/tmp/remote-debugging-port', '-psn_0_123', '--inspect=9229']), undefined);
});
