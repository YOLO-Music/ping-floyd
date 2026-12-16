// rtc.startShare (renderer/rtc.js, a page script run here in a vm): a share whose picker was still open when you left
// voice is stopped, never kept for the next call (#578).
const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const path = require('path');
const vm = require('vm');

test('a share that starts after you left voice is stopped, not kept for the next call', async () => {
  let pick;
  const track = (kind) => ({
    kind,
    readyState: 'live',
    stop() {
      this.readyState = 'ended';
    },
    applyConstraints: async () => {},
    getSettings: () => ({})
  });
  const tracks = [track('video'), track('audio')];
  const stream = { getTracks: () => tracks, getAudioTracks: () => tracks.filter((t) => t.kind === 'audio'), getVideoTracks: () => tracks.filter((t) => t.kind === 'video'), removeTrack() {} };
  const navigator = { mediaDevices: { getDisplayMedia: () => new Promise((r) => (pick = () => r(stream))) } };
  const ctx = vm.createContext({ console, setTimeout, clearTimeout, document: { querySelector: () => null }, window: {}, navigator, Float32Array, Map, Set, Promise });
  const rtc = vm.runInContext(fs.readFileSync(path.join(__dirname, '../renderer/rtc.js'), 'utf8') + '\nrtc', ctx);
  rtc.holds.add('voice');
  const started = rtc.startShare(null, { fps: 30 });
  await new Promise(setImmediate);
  rtc.leave(); // the channel deleted while the browser's picker is open
  pick();
  await assert.rejects(started, /left the call/);
  assert.equal(rtc.share, null);
  assert.ok(
    tracks.every((t) => t.readyState === 'ended'),
    'the capture stopped'
  );
});
