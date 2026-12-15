// npm test: the pure parts of scripts/resources.js (the process tree, kinds, stats, power assertions)
const test = require('node:test');
const assert = require('node:assert');
const { cpuSecs, parsePs, treeOf, kindOf, p95, slope, summarize, assertionsOf } = require('./resources');

const H = '/x/Electron.app/Contents/Frameworks/Electron Helper';
const PS = `    1     0   9000   1:02.50 /sbin/launchd
  100     1 180000   0:03.25 /x/Electron.app/Contents/MacOS/Electron /repo --mute-audio
  101   100 200000   0:10.00 ${H} (Renderer).app/Contents/MacOS/Electron Helper (Renderer) --type=renderer --lang=en
  102   100 100000   0:01.00 ${H} (GPU).app/Contents/MacOS/Electron Helper (GPU) --type=gpu-process
  103   100  50000   0:00.50 ${H}.app/Contents/MacOS/Electron Helper --type=utility --utility-sub-type=audio.mojom.AudioService
  104   100  57000   0:00.40 ${H}.app/Contents/MacOS/Electron Helper --type=utility --utility-sub-type=network.mojom.NetworkService
  105   100  66000 1-01:00:01.5 /repo/native/engine/build/out/pf-host_artefacts/Release/pf-host
  106   105   1000   0:00.00 /bin/ps -axo comm=
  200     1  70000   0:00.10 /Applications/Other.app/Contents/MacOS/Other --type=renderer`;

test('ps listing: time column, tree from the main pid, kinds', () => {
  assert.strictEqual(cpuSecs('0:03.25'), 3.25);
  assert.strictEqual(cpuSecs('1:02:03'), 3723);
  assert.strictEqual(cpuSecs('1-01:00:01.5'), 86400 + 3601.5);
  const rows = parsePs(PS);
  assert.strictEqual(rows.length, 9);
  assert.deepStrictEqual(rows[1], { pid: 100, ppid: 1, kb: 180000, cpu: 3.25, cmd: '/x/Electron.app/Contents/MacOS/Electron /repo --mute-audio' });
  const tree = treeOf(rows, 100);
  assert.deepStrictEqual(
    tree.map((r) => r.pid),
    [100, 101, 102, 103, 104, 105, 106]
  ); // not launchd, not another app's renderer
  assert.deepStrictEqual(
    tree.map((r) => kindOf(r, 100)),
    ['main', 'renderer', 'gpu', 'audio', 'network', 'pf-host', 'ps']
  );
  assert.strictEqual(kindOf({ pid: 7, cmd: `${H} --type=utility --utility-sub-type=foo.mojom.Bar` }, 1), 'utility');
  assert.strictEqual(kindOf({ pid: 7, cmd: 'C:\\app\\pf-host.exe' }, 1), 'pf-host');
});

test('stats: p95, slope, per-kind summary', () => {
  assert.strictEqual(p95([]), 0);
  assert.strictEqual(p95(Array.from({ length: 100 }, (_, i) => i + 1)), 95);
  assert.strictEqual(slope([0, 1, 2, 3], [5, 7, 9, 11]), 2);
  assert.strictEqual(slope([1, 1], [3, 4]), 0);
  const s = summarize([
    { main: { n: 1, mb: 100, cpu: 1 }, renderer: { n: 1, mb: 200, cpu: 4 } },
    { main: { n: 1, mb: 102, cpu: 3 }, renderer: { n: 2, mb: 300, cpu: 8 } }
  ]);
  assert.deepStrictEqual(s.kinds.main, { n: 1, rss: { mean: 101, p95: 102 }, cpu: { mean: 2, p95: 3 } });
  assert.deepStrictEqual(s.kinds.renderer.n, '1–2');
  assert.deepStrictEqual(s.total, { n: '2–3', rss: { mean: 351, p95: 402 }, cpu: { mean: 8, p95: 11 } });
});

test('power assertions: only ours, owned or created for', () => {
  const text = `Listed by owning process:
   pid 741(coreaudiod): [0x0000a44000019982] 00:00:04 PreventUserIdleSystemSleep named: "com.apple.audio.BuiltIn.context.preventuseridlesleep"
	Created for PID: 103.
	Resources: audio-out BuiltInSpeakerDevice
   pid 741(coreaudiod): [0x0000a44000019980] 00:00:04 PreventUserIdleSystemSleep named: "other"
	Created for PID: 999.
   pid 100(Electron): [0x0000a440000199ee] 00:00:04 NoIdleSleepAssertion named: "WebRTC has active PeerConnections"
   pid 994(sharingd): [0x0000a426000199b4] 00:00:31 PreventUserIdleSystemSleep named: "Handoff"  `;
  assert.deepStrictEqual(
    assertionsOf(
      text,
      new Map([
        [100, 'main'],
        [103, 'audio']
      ])
    ),
    ['PreventUserIdleSystemSleep "com.apple.audio.BuiltIn.context.preventuseridlesleep" (coreaudiod for audio)', 'NoIdleSleepAssertion "WebRTC has active PeerConnections" (main)']
  );
});
