// The mix rebuild queue (renderer/rtc.js restartMic/rebuildMic): rtc.js is a page script, run here in a vm with
// getMic patched, so each build finishes when the test says.
const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const path = require('path');
const vm = require('vm');

const load = () => {
  const ctx = vm.createContext({ console, setTimeout, clearTimeout, document: { querySelector: () => null }, window: {}, Float32Array, Map, Set, Promise });
  const rtc = vm.runInContext(fs.readFileSync(path.join(__dirname, '../renderer/rtc.js'), 'utf8') + '\nrtc', ctx);
  rtc.applyMonitor = () => {}; // Web Audio only
  rtc.holds.add('voice');
  rtc.inputs = [{ id: 'a' }];
  const builds = []; // one per getMic call: what rtc.inputs said then, and how to finish it
  rtc.getMic = () =>
    new Promise((resolve) => {
      const tracks = [
        {
          enabled: true,
          stopped: false,
          stop() {
            this.stopped = true;
          }
        }
      ];
      const mix = {
        stream: { id: `mix${builds.length}`, getAudioTracks: () => tracks, getTracks: () => tracks },
        parts: [
          {
            set() {},
            close() {
              this.closed = true;
            }
          }
        ],
        direct: false
      };
      builds.push({ inputs: JSON.stringify(rtc.inputs), mix, tracks, done: () => resolve(mix) });
    });
  return { rtc, builds };
};
const tick = () => new Promise((r) => setImmediate(r));

test('rebuild queue: at most one waits, and it reads the inputs when it starts', async () => {
  const { rtc, builds } = load();
  const first = rtc.restartMic();
  await tick();
  assert.equal(builds.length, 1);
  rtc.inputs = [{ id: 'b' }];
  const second = rtc.restartMic(),
    third = rtc.restartMic(),
    fourth = rtc.restartMic();
  assert.equal(second, third);
  assert.equal(third, fourth); // one waiter shared
  rtc.inputs = [{ id: 'c' }]; // changed again while it waits
  await tick();
  assert.equal(builds.length, 1, 'nothing starts while the first runs');
  builds[0].done();
  await first;
  await tick();
  assert.equal(builds.length, 2);
  assert.equal(builds[1].inputs, JSON.stringify([{ id: 'c' }]), 'read at its start, not when queued');
  builds[1].done();
  await Promise.all([second, third, fourth]);
  assert.equal(rtc.queued, null);
  assert.equal(builds.length, 2, 'three calls, one rebuild');
});

test('rebuild queue: builds go on air in order; a failed one does not block the next', async () => {
  const { rtc, builds } = load();
  const first = rtc.restartMic();
  await tick();
  const second = rtc.restartMic();
  builds[0].done();
  await first;
  await tick();
  assert.equal(rtc.mic, builds[0].mix.stream, 'the first is on air once done');
  builds[1].done();
  await second;
  assert.equal(rtc.mic, builds[1].mix.stream, 'the newest wins, in order');
  // a rejection
  rtc.getMic = () => Promise.reject(new Error('no device'));
  const bad = rtc.restartMic(),
    failed = assert.rejects(bad, /no device/);
  await tick();
  const after = rtc.restartMic();
  rtc.getMic = () => Promise.resolve({ stream: rtc.mic, parts: rtc.mixParts, direct: false });
  await failed;
  assert.equal(await after, rtc.mic);
});

test('rebuild queue: stopMic (every hold released) during a build makes it drop what it made', async () => {
  const { rtc, builds } = load();
  const run = rtc.restartMic();
  await tick();
  rtc.release('voice'); // nothing holds: stopMic
  builds[0].done();
  assert.equal(await run, null);
  assert.equal(rtc.mic, null);
  assert.ok(builds[0].mix.parts[0].closed, 'its parts closed');
  assert.ok(builds[0].tracks[0].stopped, 'its track stopped');
  // and with no hold at all a rebuild does not even build
  assert.equal(await rtc.restartMic(), null);
  assert.equal(builds.length, 1);
});

test('rebuild queue: a build whose mix was stopped and restarted meanwhile is dropped, not put on air over the new one', async () => {
  const { rtc, builds } = load();
  const first = rtc.restartMic();
  await tick();
  builds[0].done();
  await first;
  const run = rtc.restartMic();
  await tick(); // build 1 is on its way, built from build 0's mix
  rtc.release('voice');
  rtc.hold('voice'); // stopMic, then a fresh hold: holds is not empty again, but rtc.mic is not the mix it began from
  builds[1].done();
  assert.equal(await run, null);
  assert.ok(builds[1].tracks[0].stopped, 'its track stopped');
  assert.notEqual(rtc.mic, builds[1].mix.stream);
});

// openInput (#579): a saved mic that's missing falls back to the system default only when no other strip is on it
test('a missing mic uses the default unless another strip is on it', async () => {
  const devices = [
    { kind: 'audioinput', deviceId: 'default', groupId: 'built-in', label: 'Default - MacBook Pro Microphone' },
    { kind: 'audioinput', deviceId: 'mbp', groupId: 'built-in', label: 'MacBook Pro Microphone' },
    { kind: 'audioinput', deviceId: 'brio', groupId: 'cam', label: 'Logitech BRIO' }
  ];
  const navigator = {
    mediaDevices: {
      enumerateDevices: async () => devices,
      getUserMedia: async ({ audio }) => {
        const id = audio.deviceId?.exact ?? 'default';
        if (!devices.some((d) => d.deviceId === id)) throw Object.assign(new Error('missing'), { name: 'OverconstrainedError' });
        return { id };
      }
    }
  };
  const ctx = vm.createContext({ console, setTimeout, clearTimeout, document: { querySelector: () => null }, window: {}, navigator, Float32Array, Map, Set, Promise });
  const rtc = vm.runInContext(fs.readFileSync(path.join(__dirname, '../renderer/rtc.js'), 'utf8') + '\nrtc', ctx);
  const usb = { id: 'usb', label: 'USB headset' };
  const open = (others) => {
    rtc.inputs = [...others, usb];
    return rtc.openInput(usb);
  };
  assert.equal((await open([])).id, 'default', 'a lone voice mic: the default');
  assert.equal((await open([{ id: 'brio' }])).id, 'default', 'another strip on another mic');
  assert.equal((await open([{ id: '', app: 'Spotify' }])).id, 'default', "an app strip's id '' is no mic");
  assert.equal((await open([{ id: '', type: 'guitar' }])).id, 'default', "a Low latency strip's id '' is pf-host's interface");
  devices.shift(); // Firefox, Safari: no 'default' entry, the first listed is the default
  for (const other of [{ id: '' }, { id: 'mbp' }]) await assert.rejects(open([other]), { name: 'OverconstrainedError', message: "USB headset isn't plugged in." });
});

test('rebuild queue: a build that ends in the grace (an all Low latency mix closed meanwhile) goes on air, its kept parts open', async () => {
  const { rtc } = load();
  const part = {
      native: {},
      input: {},
      set() {},
      close() {
        this.closed = true;
      }
    },
    pcm = {
      stop() {
        this.stopped = true;
      }
    },
    stream = { id: 'nat', getAudioTracks: () => [], getTracks: () => [] };
  Object.assign(rtc, { mic: stream, mixParts: [part], nat: pcm, actx: { suspend() {} }, sendTrack() {} }); // sendTrack: pf-host's
  let done;
  rtc.getMic = () => new Promise((r) => (done = () => r({ stream, parts: [part], pcm }))); // the same interface: all kept
  const run = rtc.restartMic();
  await tick();
  rtc.release('voice'); // the mixer closed mid-build: the grace keeps the mix on air
  assert.ok(rtc.graceTimer);
  done();
  assert.equal(await run, stream);
  assert.ok(!part.closed && !pcm.stopped, 'what is on air stays open');
  assert.equal(rtc.nat, pcm);
  assert.equal(await rtc.hold('voice'), stream, 'held again within the grace: the live mix');
  rtc.release('voice');
  clearTimeout(rtc.graceTimer);
});

test('rebuild queue: a build that ends in the grace with a browser mic in it stops at once (no mic left open unheld)', async () => {
  const { rtc } = load();
  const part = { native: {}, input: {}, set() {}, close() {} },
    mic = {
      input: {},
      set() {},
      close() {
        this.closed = true;
      }
    },
    stream = { id: 'nat', getAudioTracks: () => [], getTracks: () => [] };
  Object.assign(rtc, { mic: stream, mixParts: [part], nat: null, actx: { suspend() {} }, sendTrack() {} });
  let done;
  rtc.getMic = () => new Promise((r) => (done = () => r({ stream, parts: [part, mic] }))); // a mic strip added
  const run = rtc.restartMic();
  await tick();
  rtc.release('voice'); // into the grace
  done();
  assert.equal(await run, null);
  assert.equal(rtc.mic, null);
  assert.ok(mic.closed, 'the browser mic closed');
  clearTimeout(rtc.graceTimer);
});
