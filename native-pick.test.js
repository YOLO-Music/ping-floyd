// Which device and API a Low latency strip opens (renderer/native-pick.js): the page's choice, native-host.js's open order and
// fallbacks, and the error texts. No device is opened: pf-host is a fake.
const test = require('node:test');
const assert = require('node:assert');
const { WASAPI, VIRTUAL, dawLowLatency, asioFor, nativeFor, outputMatch, wasapiShared, hintToSend, hintAction, nativeTypes, openArgs, checkNames, guarded, openOrder, openNative, openError, noteOf } = require('./renderer/native-pick');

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
  // a device that is both input and output under one name (no separate output): compared as its own output
  const headset = { type: 'WASAPI', device: 'Headset (Jabra Evolve)' };
  assert.strictEqual(wasapiShared(headset, [], 'Default - Headset (Jabra Evolve)'), true);
  assert.strictEqual(wasapiShared(headset, [], 'Speakers (Realtek(R) Audio)'), false);
  assert.strictEqual(wasapiShared({ ...n, shared: true }, [], 'Headphones (USB)'), true, 'Use shared mode is honoured');
});

test('a changed hint: reopen, wait for the jam take to end, or nothing; a rebuild during a take keeps the sent one', () => {
  const n = { type: 'WASAPI', device: 'Mic' };
  assert.strictEqual(hintAction(n, true, false, false), 'reopen');
  assert.strictEqual(hintAction(n, true, false, true), 'defer');
  assert.strictEqual(hintAction(n, false, false, false), 'none', 'unchanged');
  assert.strictEqual(hintAction(n, true, undefined, false), 'none', 'nothing open');
  assert.strictEqual(hintAction({ type: 'ASIO', device: 'X' }, true, false, false), 'none');
  assert.strictEqual(hintAction(undefined, false, false, false), 'none');
  assert.strictEqual(hintToSend(true, false, true), false, 'during a take: the open device\'s');
  assert.strictEqual(hintToSend(true, false, false), true);
  assert.strictEqual(hintToSend(true, undefined, true), true, 'nothing open yet');
});

test('native-host.js\'s open check: WASAPI only on Windows (ASIO builds), never in tests; names from the list', () => {
  assert.deepStrictEqual(openArgs({ type: 'WASAPI', device: 'Mic', output: 'Out', buffer: 128, shared: true }, 'ASIO', false),
    { type: 'WASAPI', device: 'Mic', buffer: 128, output: 'Out', shared: true });
  assert.deepStrictEqual(openArgs({ type: 'WASAPI', device: 'Mic', shared: 'yes', buffer: 99 }, 'ASIO', false), { type: 'WASAPI', device: 'Mic', buffer: 64, shared: false });
  assert.throws(() => openArgs({ type: 'WASAPI', device: 'Mic' }, 'CoreAudio', false), /No such device/, 'not on a Mac');
  assert.throws(() => openArgs({ type: 'WASAPI', device: 'Mic' }, 'ASIO', true), /No such device/, 'not in tests');
  assert.throws(() => openArgs({ type: 'DirectSound', device: 'Mic' }, 'ASIO', false), /No such device/);
  assert.throws(() => openArgs({ type: WASAPI.exclusive, device: 'Mic' }, 'ASIO', false), /No such device/, 'only main picks the mode');
  assert.deepStrictEqual(openArgs({ type: 'ASIO', device: 'Focusrite USB ASIO', output: 'Speakers', shared: true }, 'ASIO', false), { type: 'ASIO', device: 'Focusrite USB ASIO', buffer: 64 }, 'ASIO: no output, no hint');
  assert.deepStrictEqual(openArgs({ type: 'null', device: 'Null (test tone)' }, 'ASIO', true), { type: 'null', device: 'Null (test tone)', buffer: 64 });
  const types = [{ type: 'WASAPI', inputs: ['Mic', 'Headset'], outputs: ['Out', 'Headset'] }];
  checkNames({ type: 'WASAPI', device: 'Mic', output: 'Out' }, types);
  checkNames({ type: 'WASAPI', device: 'Headset' }, types); // no output: its own
  assert.throws(() => checkNames({ type: 'WASAPI', device: 'Gone', output: 'Out' }, types), /No device Gone/);
  assert.throws(() => checkNames({ type: 'WASAPI', device: 'Mic', output: 'Gone' }, types), /No output device Gone/);
  assert.throws(() => checkNames({ type: 'WASAPI', device: 'Mic' }, types), /No output device Mic/);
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

test('a close during the exclusive check stops the open: nothing reopens what the page closed', async () => {
  const calls = [];
  let current = 'open #1', stats = 0;
  const pfHost = async (c, a = {}) => {
    calls.push(c === 'open' ? `open ${a.type}` : c);
    if (c === 'stats' && ++stats === 1) current = null; // the page's close lands now (main sets native.open = null)
    return c === 'stats' ? { dropouts: 0 } : { type: a.type };
  };
  const mine = 'open #1';
  await assert.rejects(openNative({ type: 'WASAPI', device: 'Mic', output: 'Out' }, guarded(pfHost, () => current === mine), now), /^Error: Closed meanwhile\.$/);
  assert.deepStrictEqual(calls, [`open ${WASAPI.exclusive}`, 'stats'], 'no second stats, no close of its own, no shared open');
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

test('virtual devices a DAW plays into are told apart from mics and interfaces (Windows and Mac labels)', () => {
  const virtual = ['CABLE Output (VB-Audio Virtual Cable)', 'Default - CABLE Output (VB-Audio Virtual Cable)', 'CABLE-A Output (VB-Audio Cable A)', 'Hi-Fi Cable Output (VB-Audio Hi-Fi Cable)',
    'Voicemeeter Out B1 (VB-Audio Voicemeeter VAIO)', 'VoiceMeeter Output (VB-Audio VoiceMeeter VAIO)', 'VoiceMeeter Aux Output (VB-Audio VoiceMeeter AUX VAIO)', 'Voicemeeter Out B3 (VB-Audio Voicemeeter VAIO3)',
    'BlackHole 2ch', 'BlackHole 16ch (Virtual)', 'Loopback Audio', 'Line 1 (Virtual Audio Cable)', 'Soundflower (2ch)', 'Background Music'];
  const real = ['Microphone (Realtek(R) Audio)', 'MacBook Pro Microphone', 'Analogue 1 + 2 (Focusrite USB Audio)', 'Quad Cortex (1+2) (Quad Cortex)', 'Headset Microphone (Jabra Evolve 65)',
    'Microphone (Logitech BRIO)', 'Line (Steinberg UR22C)', 'Cable Guy USB Mic', 'Loopback 1 + 2 (Focusrite USB Audio)', 'Fake Default Audio Input', ''];
  assert.deepStrictEqual(virtual.filter((l) => !VIRTUAL.test(l)), []);
  assert.deepStrictEqual(real.filter((l) => VIRTUAL.test(l)), []);
  // Low latency only for Voicemeeter, and only when pf-host lists its ASIO driver; nativeFor then picks that driver
  const asio = [{ type: 'ASIO', name: 'Focusrite USB ASIO' }, { type: 'ASIO', name: 'Voicemeeter Virtual ASIO' }, { type: 'ASIO', name: 'Voicemeeter AUX Virtual ASIO' }];
  assert.strictEqual(dawLowLatency('Voicemeeter Out B1 (VB-Audio Voicemeeter VAIO)', asio), true);
  assert.deepStrictEqual(nativeFor('Voicemeeter Out B1 (VB-Audio Voicemeeter VAIO)', asio), { type: 'ASIO', name: 'Voicemeeter Virtual ASIO' });
  assert.strictEqual(dawLowLatency('Voicemeeter Out B1 (VB-Audio Voicemeeter VAIO)', asio.slice(0, 1)), false, 'no Voicemeeter ASIO listed');
  assert.strictEqual(dawLowLatency('CABLE Output (VB-Audio Virtual Cable)', asio), false, 'VB-CABLE has no ASIO driver');
  assert.strictEqual(dawLowLatency('BlackHole 2ch', [{ type: 'CoreAudio', name: 'BlackHole 2ch' }]), false);
});

// native-host.js's crash blame (nativeExit): the item in flight, guilty only on its second crash in a row
test('crash blame: two strikes in a row for the plug-in in flight, nothing for a crash with none', () => {
  require.cache[require.resolve('electron')] = { loaded: true, exports: { app: { isPackaged: false }, BrowserWindow: {}, dialog: {}, ipcMain: {}, MessageChannelMain: {}, nativeImage: {}, shell: {} } };
  const { strike } = require('./native-host');
  const fx = { uid: 'fx', name: 'Fx' }, other = { uid: 'other' };
  assert.deepStrictEqual(strike(null, fx), { id: 'fx', guilty: false }, 'first strike: a warning');
  assert.deepStrictEqual(strike('fx', fx), { id: 'fx', guilty: true }, 'second in a row: out');
  assert.deepStrictEqual(strike('fx', null), { id: null, guilty: false }, 'nothing loading: no blame (and the suspect goes)');
  assert.deepStrictEqual(strike('fx', other), { id: 'other', guilty: false }, 'another plug-in replaces the suspect');
  assert.deepStrictEqual(strike('amp:k', { amp: { key: 'k' } }), { id: 'amp:k', guilty: true }, 'the amp\'s settings by strip key');
});

test('the tuner\'s note: nearest note, octave and cents from A4 = 440 Hz; nothing for no pitch', () => {
  const of = (hz) => { const n = noteOf(hz); return n && [n.name + n.octave, Math.round(n.cents)]; };
  assert.deepStrictEqual(of(440), ['A4', 0]);
  assert.deepStrictEqual(of(110), ['A2', 0]); // the null device's test tones
  assert.deepStrictEqual(of(82.41), ['E2', 0]); // a guitar's low E
  assert.deepStrictEqual(of(30.87), ['B0', 0]); // a 5-string bass's low B
  assert.deepStrictEqual(of(261.63), ['C4', 0]); // middle C: a new octave starts at C
  assert.deepStrictEqual(of(440 * 2 ** (10 / 1200)), ['A4', 10]); // sharp
  assert.deepStrictEqual(of(440 * 2 ** (-49 / 1200)), ['A4', -49]); // flat, still the nearest
  assert.deepStrictEqual(of(440 * 2 ** (51 / 1200)), ['A♯4', -49]); // past half way: the next note, flat
  for (const none of [0, -1, NaN, undefined, null]) assert.strictEqual(noteOf(none), null);
});
