// Which device and API a Low latency strip opens (renderer/native-pick.js): the page's choice, main.js's open order and
// fallbacks, and the error texts. No device is opened: pf-host is a fake.
const test = require('node:test');
const assert = require('node:assert');
const { WASAPI, asioFor, nativeFor, outputMatch, wasapiShared, nativeTypes, openOrder, openNative, openError } = require('./renderer/native-pick');

const ASIO = ['ASIO Stadium', 'Focusrite USB ASIO', 'NeuralDSP Quad Cortex', 'Realtek ASIO'].map((name) => ({ type: 'ASIO', name }));
const MICS = ['Analogue 1 + 2 (Focusrite USB Audio)', 'Microphone (Logitech BRIO)', 'Microphone (Realtek(R) Audio)', 'Quad Cortex (1+2) (Quad Cortex)', 'Microphone (Yeti Stereo Microphone)']
  .map((name) => ({ type: 'WASAPI', name }));

test('the device: its ASIO driver when one matches, else the same device through Windows audio', () => {
  const all = [...ASIO, ...MICS];
  assert.deepStrictEqual(nativeFor('Analogue 1 + 2 (Focusrite USB Audio)', all), { type: 'ASIO', name: 'Focusrite USB ASIO' });
  assert.deepStrictEqual(nativeFor('Quad Cortex (1+2) (Quad Cortex)', all), { type: 'ASIO', name: 'NeuralDSP Quad Cortex' });
  assert.deepStrictEqual(nativeFor('Default - Microphone (Realtek(R) Audio)', all), { type: 'ASIO', name: 'Realtek ASIO' }, 'a laptop with a Realtek ASIO driver');
  // no ASIO driver for it: Windows audio, by the endpoint name Chromium shows (with "Default - " or a USB id around it)
  assert.deepStrictEqual(nativeFor('Microphone (Logitech BRIO)', all), { type: 'WASAPI', name: 'Microphone (Logitech BRIO)' });
  assert.deepStrictEqual(nativeFor('Default - Microphone (Yeti Stereo Microphone) (046d:0ab7)', all), { type: 'WASAPI', name: 'Microphone (Yeti Stereo Microphone)' });
  // not a listed device at all (a saved strip with no label): as before, an ASIO driver matching another input, else the first
  assert.deepStrictEqual(nativeFor('', all, ['Analogue 1 + 2 (Focusrite USB Audio)']), { type: 'ASIO', name: 'Focusrite USB ASIO' });
  assert.deepStrictEqual(nativeFor('', MICS, ['Microphone (Logitech BRIO)']), { type: 'WASAPI', name: 'Microphone (Logitech BRIO)' });
  // tests and the Mac: one type, as before
  assert.deepStrictEqual(nativeFor('Fake Default Audio Input', [{ type: 'null', name: 'Null (test tone)' }]), { type: 'null', name: 'Null (test tone)' });
  assert.deepStrictEqual(nativeFor('MacBook Pro Microphone', [{ type: 'CoreAudio', name: 'Quad Cortex' }, { type: 'CoreAudio', name: 'MacBook Pro Microphone' }]).name, 'MacBook Pro Microphone');
  assert.strictEqual(asioFor('Microphone (Logitech BRIO)', ASIO).name, 'ASIO Stadium', 'asioFor alone keeps its old fallback');
  assert.strictEqual(outputMatch('Default - Headphones (Arctis Nova Pro Wireless)', ['Speakers (Focusrite USB Audio)', 'Headphones (Arctis Nova Pro Wireless)']), 'Headphones (Arctis Nova Pro Wireless)');
});

test('exclusive mode is not asked for when a browser strip or friends\' output needs the device', () => {
  const n = { type: 'WASAPI', device: 'Microphone (Realtek(R) Audio)', output: 'Speakers (Realtek(R) Audio)' };
  assert.strictEqual(wasapiShared(n, ['Microphone (Logitech BRIO)'], 'Headphones (USB)'), false);
  assert.strictEqual(wasapiShared(n, ['Default - Microphone (Realtek(R) Audio)'], 'Headphones (USB)'), true, 'the voice mic is the same device');
  assert.strictEqual(wasapiShared(n, [], 'Default - Speakers (Realtek(R) Audio)'), true, 'friends play through that output');
  assert.strictEqual(wasapiShared({ ...n, type: 'ASIO' }, ['Microphone (Realtek(R) Audio)'], ''), false, 'ASIO is never shared');
});

test('list: the platform\'s own types, plus Windows audio once (as "WASAPI") on Windows', () => {
  const types = [{ type: WASAPI.shared, inputs: ['Mic'], outputs: ['Speakers'] }, { type: WASAPI.exclusive, inputs: ['Mic'], outputs: ['Speakers'] },
    { type: 'DirectSound', inputs: ['Mic'], outputs: ['Speakers'] }, { type: 'ASIO', inputs: ['Focusrite USB ASIO'], outputs: ['Focusrite USB ASIO'] }, { type: 'null', inputs: [], outputs: [] }];
  assert.deepStrictEqual(nativeTypes(types, 'ASIO').map((t) => t.type), ['ASIO', 'WASAPI']);
  assert.deepStrictEqual(nativeTypes(types, 'ASIO')[1], { type: 'WASAPI', inputs: ['Mic'], outputs: ['Speakers'] });
  assert.deepStrictEqual(nativeTypes([{ type: 'CoreAudio', inputs: [], outputs: [] }], 'CoreAudio').map((t) => t.type), ['CoreAudio']);
  assert.deepStrictEqual(openOrder({ type: 'ASIO' }), ['ASIO']);
  assert.deepStrictEqual(openOrder({ type: 'WASAPI' }), [WASAPI.exclusive, WASAPI.shared]);
  assert.deepStrictEqual(openOrder({ type: 'WASAPI', shared: true }), [WASAPI.shared]);
});

// a fake pf-host: refuses the types in `refuse`, and counts `dropouts` per stats call while exclusive
function fake({ refuse = {}, clicks = 0 } = {}) {
  const calls = [];
  let type, stats = 0;
  const cmd = async (c, a = {}) => {
    calls.push(c === 'open' ? `open ${a.type}` : c);
    if (c === 'open') {
      if (refuse[a.type]) throw new Error(refuse[a.type]);
      assert.strictEqual(a.rate, 48000);
      assert.ok(!('shared' in a), 'pf-host never sees the hint');
      type = a.type;
      return { type, rate: 48000, inputNames: ['Input channel 1'] };
    }
    if (c === 'stats') return { dropouts: type === WASAPI.exclusive ? clicks * stats++ : 0 };
    return {};
  };
  return { cmd, calls };
}
const now = async () => {};

test('open: ASIO as is; WASAPI exclusive first, shared after a refusal or clicks; the hint goes straight to shared', async () => {
  const mic = { type: 'WASAPI', device: 'Microphone (Logitech BRIO)', output: 'Headphones (USB)', buffer: 64 };
  let f = fake();
  assert.deepStrictEqual(await openNative({ type: 'ASIO', device: 'Focusrite USB ASIO', buffer: 64 }, f.cmd, now), { type: 'ASIO', rate: 48000, inputNames: ['Input channel 1'], path: 'ASIO' });
  assert.deepStrictEqual(f.calls, ['open ASIO']);

  f = fake();
  const ex = await openNative(mic, f.cmd, now);
  assert.strictEqual(ex.path, 'WASAPI exclusive');
  assert.ok(!ex.refused);
  assert.deepStrictEqual(f.calls, [`open ${WASAPI.exclusive}`, 'stats', 'stats'], 'exclusive must run clean before it is kept');

  f = fake({ refuse: { [WASAPI.exclusive]: 'Couldn\'t open the input device!' } });
  const busy = await openNative(mic, f.cmd, now);
  assert.deepStrictEqual([busy.path, busy.refused], ['WASAPI shared', 'Couldn\'t open the input device!']);
  assert.deepStrictEqual(f.calls, [`open ${WASAPI.exclusive}`, `open ${WASAPI.shared}`]);

  f = fake({ clicks: 3 });
  const clicked = await openNative(mic, f.cmd, now);
  assert.deepStrictEqual([clicked.path, clicked.refused], ['WASAPI shared', 'it clicked in exclusive mode']);
  assert.deepStrictEqual(f.calls, [`open ${WASAPI.exclusive}`, 'stats', 'stats', 'close', `open ${WASAPI.shared}`]);

  f = fake();
  assert.strictEqual((await openNative({ ...mic, shared: true }, f.cmd, now)).path, 'WASAPI shared');
  assert.deepStrictEqual(f.calls, [`open ${WASAPI.shared}`]);
});

test('open errors: how to set 48 kHz, and what to try when nothing opens a Windows audio device', async () => {
  const f = fake({ refuse: { [WASAPI.exclusive]: 'busy', [WASAPI.shared]: 'Couldn\'t open the output device!' } });
  await assert.rejects(openNative({ type: 'WASAPI', device: 'Mic X', output: 'Out Y' }, f.cmd, now),
    /^Error: Windows couldn't open Mic X \(Couldn't open the output device!\)\. Close other apps using it, or install its maker's ASIO driver/);
  assert.match(openError({ type: 'WASAPI', device: 'Mic X' }, new Error('the device runs at 44100 Hz, not 48000')).message,
    /^Mic X runs at 44,100 Hz\. Set it to 48,000 Hz \(Sound settings → the device → Properties → Advanced\), then pick it again\.$/);
  assert.match(openError({ type: 'WASAPI', device: 'Mic X' }, new Error('The input and output devices don\'t share a common sample rate!')).message, /can't run at 48 kHz now\. Set it to 48,000 Hz \(Sound settings/);
  assert.match(openError({ type: 'ASIO', device: 'Focusrite USB ASIO' }, new Error('the device runs at 44100 Hz, not 48000')).message, /\(its control panel\)/);
  assert.match(openError({ type: 'CoreAudio', device: 'Quad Cortex' }, new Error('the device runs at 44100 Hz, not 48000')).message, /Audio MIDI Setup → the device → Format/);
  assert.strictEqual(openError({ type: 'ASIO', device: 'X' }, new Error('No such device: X')).message, 'No such device: X');
});
