// The Mac app's latencyHint (renderer/rtc.js audio()): 0 there, 'interactive' elsewhere and once safeHint is set; more
// than 5 underruns in a minute sets it. rtc.js runs in a vm with a fake AudioContext and timers.
const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const path = require('path');
const vm = require('vm');

const load = ({ mac = true, app = true, safe } = {}) => {
  const ticks = [];
  const localStorage = safe ? { safeHint: safe } : {};
  const ctx = vm.createContext({
    window: app ? { pingFloyd: {} } : {},
    navigator: { platform: mac ? 'MacIntel' : 'Win32' },
    localStorage,
    setInterval: (f) => ticks.push(f),
    clearInterval: () => ticks.splice(0),
    AudioContext: class {
      constructor(o) {
        this.hint = o.latencyHint;
        this.playbackStats = { underrunEvents: 0 };
      }
    }
  });
  const rtc = vm.runInContext(fs.readFileSync(path.join(__dirname, '../renderer/rtc.js'), 'utf8') + '\nrtc', ctx);
  rtc.setOutput = rtc.loadProtect = () => {};
  const actx = rtc.audio();
  const minute = (underruns) => {
    actx.playbackStats.underrunEvents += underruns;
    ticks.forEach((f) => f());
  };
  return { actx, localStorage, minute, ticks };
};

test('latencyHint: 0 in the Mac app only, until safeHint is set', () => {
  assert.equal(load().actx.hint, 0);
  assert.equal(load({ mac: false }).actx.hint, 'interactive');
  assert.equal(load({ app: false }).actx.hint, 'interactive');
  assert.equal(load({ safe: '1' }).actx.hint, 'interactive');
  assert.equal(load({ mac: false }).ticks.length, 0); // no watch where the hint is already safe
});

test('latencyHint: more than 5 underruns in a minute (not the first) sets safeHint once', () => {
  const m = load();
  m.minute(50); // the first minute: the start's underruns, not counted
  m.minute(5);
  assert.equal(m.localStorage.safeHint, undefined);
  m.minute(6);
  assert.equal(m.localStorage.safeHint, '1');
  assert.equal(m.ticks.length, 0); // stopped
});
