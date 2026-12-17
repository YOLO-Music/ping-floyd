// npm test: the pure parts of scripts/bench.js (stats, the trace's input latency, the latency scripts' lines)
const test = require('node:test');
const assert = require('node:assert');
const { stats, eventLatencies, parseLatency, parseMonitor } = require('./bench');

test('stats: median, p95, min, max', () => {
  assert.deepStrictEqual(stats([5, 1, 3, 2, 4]), { n: 5, median: 3, p95: 5, min: 1, max: 5 });
  assert.strictEqual(stats(Array.from({ length: 20 }, (_, i) => i + 1)).p95, 19);
  assert.strictEqual(stats([]), null);
});

test('EventLatency: paired by process and id, only presented key presses', () => {
  const ev = (ph, pid, local, ts, args) => ({ name: 'EventLatency', ph, pid, id2: { local }, ts, ...(args && { args: { event_latency: args } }) });
  const events = [
    ev('b', 1, '0x1', 1000, { event_type: 'KEY_PRESSED', display_trace_id: 7 }),
    ev('b', 2, '0x1', 1500, { event_type: 'KEY_PRESSED', display_trace_id: 8 }), // same id, another process
    ev('b', 1, '0x2', 2000, { event_type: 'KEY_PRESSED' }), // no frame
    ev('b', 1, '0x3', 2500, { event_type: 'KEY_RELEASED', display_trace_id: 9 }),
    { name: 'Other', ph: 'e', pid: 1, id2: { local: '0x1' }, ts: 1100 },
    ev('e', 1, '0x1', 17000),
    ev('e', 2, '0x1', 9500),
    ev('e', 1, '0x2', 2100),
    ev('e', 1, '0x3', 3000)
  ];
  assert.deepStrictEqual(eventLatencies(events, 'KEY_PRESSED'), [16, 8]);
});

test('latency scripts: their lines parsed', () => {
  const lat = `voice mic: one-way 39.3 ms (min 39.2, max 44.8, 20/20 bursts); app estimate 40 ms; jitter buffer 30.0 ms (target 20.0); concealed 0.00%; clock skew 0.03 ms
music mix: one-way 44.7 ms (min 44.6, max 44.8, 19/19 bursts); app estimate 40 ms; jitter buffer 30.0 ms (target 20.0); concealed 0.00%; clock skew 0.00 ms
FAIL voice did not connect`;
  assert.deepStrictEqual(parseLatency(lat), [
    { mode: 'voice', via: 'mic', oneWayMs: 39.3, minMs: 39.2, maxMs: 44.8, bursts: 20, sent: 20, jitterBufferMs: 30 },
    { mode: 'music', via: 'mix', oneWayMs: 44.7, minMs: 44.6, maxMs: 44.8, bursts: 19, sent: 19, jitterBufferMs: 30 }
  ]);
  const mon = `darwin Chrome/156.0.8078.129 --use-fake-device-for-media-stream
system default                               interactive base 5.33   output 27 -> 27 ms  underruns 0  speed 0.9998
Speakers (Focusrite USB Audio)               0           base 2.67   output 22 -> 21 ms  underruns 3  speed 1.0002`;
  assert.deepStrictEqual(parseMonitor(mon), [
    { output: 'system default', hint: 'interactive', baseMs: 5.33, outputMs: 27, underruns: 0 },
    { output: 'Speakers (Focusrite USB Audio)', hint: '0', baseMs: 2.67, outputMs: 21, underruns: 3 }
  ]);
});
