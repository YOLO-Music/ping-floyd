// Which device and API a Low latency strip opens (renderer/native-pick.ts): the page's choice, native-host.ts's open order and
// fallbacks, and the error texts. No device is opened: pf-host is a fake.
const test = require('node:test');
const assert = require('node:assert');
const {
  WASAPI,
  VIRTUAL,
  BLUETOOTH,
  dawLowLatency,
  isLoopback,
  dawSource,
  loopbackPair,
  DAWS,
  dawsIn,
  dawOut,
  cableEnd,
  dawHear,
  clickDelay,
  asioFor,
  nativeFor,
  outputMatch,
  wasapiShared,
  hintToSend,
  hintAction,
  nativeTypes,
  openArgs,
  checkNames,
  guarded,
  openOrder,
  openNative,
  openError
} = require('../renderer/native-pick.ts');

const ASIO = ['ASIO Stadium', 'Focusrite USB ASIO', 'NeuralDSP Quad Cortex', 'Realtek ASIO'].map((name) => ({ type: 'ASIO', name }));
const MICS = ['Analogue 1 + 2 (Focusrite USB Audio)', 'Microphone (Logitech BRIO)', 'Microphone (Realtek(R) Audio)', 'Quad Cortex (1+2) (Quad Cortex)', 'Microphone (Yeti Stereo Microphone)'].map(
  (name) => ({ type: 'WASAPI', name })
);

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
  assert.deepStrictEqual(
    nativeFor('MacBook Pro Microphone', [
      { type: 'CoreAudio', name: 'Quad Cortex' },
      { type: 'CoreAudio', name: 'MacBook Pro Microphone' }
    ]).name,
    'MacBook Pro Microphone'
  );
  assert.strictEqual(asioFor('Microphone (Logitech BRIO)', ASIO).name, 'ASIO Stadium', 'asioFor alone keeps its old fallback');
  assert.strictEqual(
    outputMatch('Default - Headphones (Arctis Nova Pro Wireless)', ['Speakers (Focusrite USB Audio)', 'Headphones (Arctis Nova Pro Wireless)']),
    'Headphones (Arctis Nova Pro Wireless)'
  );
});

test("exclusive mode is not asked for when a browser strip or friends' output needs the device", () => {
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
  assert.strictEqual(hintToSend(true, false, true), false, "during a take: the open device's");
  assert.strictEqual(hintToSend(true, false, false), true);
  assert.strictEqual(hintToSend(true, undefined, true), true, 'nothing open yet');
});

test("native-host.ts's open check: WASAPI only on Windows (ASIO builds), never in tests; names from the list", () => {
  assert.deepStrictEqual(openArgs({ type: 'WASAPI', device: 'Mic', output: 'Out', buffer: 128, shared: true }, 'ASIO', false), {
    type: 'WASAPI',
    device: 'Mic',
    buffer: 128,
    output: 'Out',
    shared: true
  });
  assert.deepStrictEqual(openArgs({ type: 'WASAPI', device: 'Mic', shared: 'yes', buffer: 99 }, 'ASIO', false), { type: 'WASAPI', device: 'Mic', buffer: 64, shared: false });
  assert.throws(() => openArgs({ type: 'WASAPI', device: 'Mic' }, 'CoreAudio', false), /No such device/, 'not on a Mac');
  assert.throws(() => openArgs({ type: 'WASAPI', device: 'Mic' }, 'ASIO', true), /No such device/, 'not in tests');
  assert.throws(() => openArgs({ type: 'DirectSound', device: 'Mic' }, 'ASIO', false), /No such device/);
  assert.throws(() => openArgs({ type: WASAPI.exclusive, device: 'Mic' }, 'ASIO', false), /No such device/, 'only main picks the mode');
  assert.deepStrictEqual(
    openArgs({ type: 'ASIO', device: 'Focusrite USB ASIO', output: 'Speakers', shared: true }, 'ASIO', false),
    { type: 'ASIO', device: 'Focusrite USB ASIO', buffer: 64 },
    'ASIO: no output, no hint'
  );
  assert.deepStrictEqual(openArgs({ type: 'null', device: 'Null (test tone)' }, 'ASIO', true), { type: 'null', device: 'Null (test tone)', buffer: 64 });
  const types = [{ type: 'WASAPI', inputs: ['Mic', 'Headset'], outputs: ['Out', 'Headset'] }];
  checkNames({ type: 'WASAPI', device: 'Mic', output: 'Out' }, types);
  checkNames({ type: 'WASAPI', device: 'Headset' }, types); // no output: its own
  assert.throws(() => checkNames({ type: 'WASAPI', device: 'Gone', output: 'Out' }, types), /No device Gone/);
  assert.throws(() => checkNames({ type: 'WASAPI', device: 'Mic', output: 'Gone' }, types), /No output device Gone/);
  assert.throws(() => checkNames({ type: 'WASAPI', device: 'Mic' }, types), /No output device Mic/);
});

test('list: the platform\'s own types, plus Windows audio once (as "WASAPI") on Windows', () => {
  const types = [
    { type: WASAPI.shared, inputs: ['Mic'], outputs: ['Speakers'] },
    { type: WASAPI.exclusive, inputs: ['Mic'], outputs: ['Speakers'] },
    { type: 'DirectSound', inputs: ['Mic'], outputs: ['Speakers'] },
    { type: 'ASIO', inputs: ['Focusrite USB ASIO'], outputs: ['Focusrite USB ASIO'] },
    { type: 'null', inputs: [], outputs: [] }
  ];
  assert.deepStrictEqual(
    nativeTypes(types, 'ASIO').map((t) => t.type),
    ['ASIO', 'WASAPI']
  );
  assert.deepStrictEqual(nativeTypes(types, 'ASIO')[1], { type: 'WASAPI', inputs: ['Mic'], outputs: ['Speakers'] });
  assert.deepStrictEqual(
    nativeTypes([{ type: 'CoreAudio', inputs: [], outputs: [] }], 'CoreAudio').map((t) => t.type),
    ['CoreAudio']
  );
  assert.deepStrictEqual(openOrder({ type: 'ASIO' }), ['ASIO']);
  assert.deepStrictEqual(openOrder({ type: 'WASAPI' }), [WASAPI.exclusive, WASAPI.shared]);
  assert.deepStrictEqual(openOrder({ type: 'WASAPI', shared: true }), [WASAPI.shared]);
});

// a fake pf-host: refuses the types in `refuse`, and counts `dropouts` per stats call while exclusive
function fake({ refuse = {}, clicks = 0 } = {}) {
  const calls = [];
  let type,
    stats = 0;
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

  f = fake({ refuse: { [WASAPI.exclusive]: "Couldn't open the input device!" } });
  const busy = await openNative(mic, f.cmd, now);
  assert.deepStrictEqual([busy.path, busy.refused], ['WASAPI shared', "Couldn't open the input device!"]);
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
  let current = 'open #1',
    stats = 0;
  const pfHost = async (c, a = {}) => {
    calls.push(c === 'open' ? `open ${a.type}` : c);
    if (c === 'stats' && ++stats === 1) current = null; // the page's close lands now (main sets native.open = null)
    return c === 'stats' ? { dropouts: 0 } : { type: a.type };
  };
  const mine = 'open #1';
  await assert.rejects(
    openNative(
      { type: 'WASAPI', device: 'Mic', output: 'Out' },
      guarded(pfHost, () => current === mine),
      now
    ),
    /^Error: Closed meanwhile\.$/
  );
  assert.deepStrictEqual(calls, [`open ${WASAPI.exclusive}`, 'stats'], 'no second stats, no close of its own, no shared open');
});

test('open errors: how to set 48 kHz, and what to try when nothing opens a Windows audio device', async () => {
  const f = fake({ refuse: { [WASAPI.exclusive]: 'busy', [WASAPI.shared]: "Couldn't open the output device!" } });
  await assert.rejects(
    openNative({ type: 'WASAPI', device: 'Mic X', output: 'Out Y' }, f.cmd, now),
    /^Error: Windows couldn't open Mic X \(Couldn't open the output device!\)\. Close other apps using it, or install its maker's ASIO driver/
  );
  assert.match(
    openError({ type: 'WASAPI', device: 'Mic X' }, new Error('the device runs at 44100 Hz, not 48000')).message,
    /^Mic X runs at 44,100 Hz\. Set it to 48,000 Hz \(Sound settings → the device → Properties → Advanced\), then pick it again\.$/
  );
  assert.match(
    openError({ type: 'WASAPI', device: 'Mic X' }, new Error("The input and output devices don't share a common sample rate!")).message,
    /can't run at 48 kHz now\. Set it to 48,000 Hz \(Sound settings/
  );
  assert.match(openError({ type: 'ASIO', device: 'Focusrite USB ASIO' }, new Error('the device runs at 44100 Hz, not 48000')).message, /\(its control panel\)/);
  assert.match(openError({ type: 'CoreAudio', device: 'Quad Cortex' }, new Error('the device runs at 44100 Hz, not 48000')).message, /Audio MIDI Setup → the device → Format/);
  assert.strictEqual(openError({ type: 'ASIO', device: 'X' }, new Error('No such device: X')).message, 'No such device: X');
});

test('virtual devices a DAW plays into are told apart from mics and interfaces (Windows and Mac labels)', () => {
  const virtual = [
    'CABLE Output (VB-Audio Virtual Cable)',
    'Default - CABLE Output (VB-Audio Virtual Cable)',
    'CABLE-A Output (VB-Audio Cable A)',
    'Hi-Fi Cable Output (VB-Audio Hi-Fi Cable)',
    'Voicemeeter Out B1 (VB-Audio Voicemeeter VAIO)',
    'VoiceMeeter Output (VB-Audio VoiceMeeter VAIO)',
    'VoiceMeeter Aux Output (VB-Audio VoiceMeeter AUX VAIO)',
    'Voicemeeter Out B3 (VB-Audio Voicemeeter VAIO3)',
    'BlackHole 2ch',
    'BlackHole 16ch (Virtual)',
    'Loopback Audio',
    'Line 1 (Virtual Audio Cable)',
    'Soundflower (2ch)',
    'Background Music'
  ];
  const real = [
    'Microphone (Realtek(R) Audio)',
    'MacBook Pro Microphone',
    'Analogue 1 + 2 (Focusrite USB Audio)',
    'Quad Cortex (1+2) (Quad Cortex)',
    'Headset Microphone (Jabra Evolve 65)',
    'Microphone (Logitech BRIO)',
    'Line (Steinberg UR22C)',
    'Cable Guy USB Mic',
    'Loopback 1 + 2 (Focusrite USB Audio)',
    'Fake Default Audio Input',
    ''
  ];
  assert.deepStrictEqual(
    virtual.filter((l) => !VIRTUAL.test(l)),
    []
  );
  assert.deepStrictEqual(
    real.filter((l) => VIRTUAL.test(l)),
    []
  );
  // Low latency only for Voicemeeter, and only when pf-host lists its ASIO driver; nativeFor then picks that driver
  const asio = [
    { type: 'ASIO', name: 'Focusrite USB ASIO' },
    { type: 'ASIO', name: 'Voicemeeter Virtual ASIO' },
    { type: 'ASIO', name: 'Voicemeeter AUX Virtual ASIO' }
  ];
  assert.strictEqual(dawLowLatency('Voicemeeter Out B1 (VB-Audio Voicemeeter VAIO)', asio), true);
  assert.deepStrictEqual(nativeFor('Voicemeeter Out B1 (VB-Audio Voicemeeter VAIO)', asio), { type: 'ASIO', name: 'Voicemeeter Virtual ASIO' });
  assert.strictEqual(dawLowLatency('Voicemeeter Out B1 (VB-Audio Voicemeeter VAIO)', asio.slice(0, 1)), false, 'no Voicemeeter ASIO listed');
  assert.strictEqual(dawLowLatency('CABLE Output (VB-Audio Virtual Cable)', asio), false, 'VB-CABLE has no ASIO driver');
  assert.strictEqual(dawLowLatency('BlackHole 2ch', [{ type: 'CoreAudio', name: 'BlackHole 2ch' }]), false);
});

test('Bluetooth outputs and mics by their label; wired and unclear names are not', () => {
  for (const l of ['Default - AirPods Pro', 'AirPods Pro (Bluetooth)', 'Galaxy Buds2 Pro', 'Headset (WH-1000XM4 Hands-Free AG Audio)', 'Headphones (Jabra Elite 85t) (BT)', 'Bose QC45 (Bluetooth)'])
    assert.ok(BLUETOOTH.test(l), l);
  for (const l of [
    'Default - MacBook Pro Speakers (Built-in)',
    'External Headphones',
    'Scarlett 2i2 USB',
    'EarPods (Lightning)',
    'Speakers (Realtek(R) Audio)',
    'Fake Default Audio Output',
    'Rosebuds Mixer'
  ])
    assert.ok(!BLUETOOTH.test(l), l);
});

test("an interface's loopback by its browser label or pf-host's channel names, never a mic or Rogue Amoeba's Loopback Audio", () => {
  const loop = ['Loopback 1 + 2 (Focusrite USB Audio)', 'Default - Loopback 1 + 2 (Focusrite USB Audio)', 'Loopback (MOTU M Series)', 'Loop-back 1+2 (Audient EVO)', 'Loopback L', 'Loop-back 2'];
  const not = ['Loopback Audio', 'Analogue 1 + 2 (Focusrite USB Audio)', 'MacBook Pro Microphone', 'CABLE Output (VB-Audio Virtual Cable)', 'Loopbacks', ''];
  assert.deepStrictEqual(
    loop.filter((l) => !isLoopback(l)),
    []
  );
  assert.deepStrictEqual(
    not.filter((l) => isLoopback(l)),
    []
  );
  assert.deepStrictEqual(['Loopback 1 + 2 (Focusrite USB Audio)', 'BlackHole 2ch', 'Loopback Audio', 'Microphone (Realtek(R) Audio)'].map(dawSource), [true, true, true, false]);
  // pf-host's names: a Scarlett's ASIO inputs, MOTU's, the null test device's, none
  assert.strictEqual(loopbackPair(['Analogue 1', 'Analogue 2', 'Loopback 1', 'Loopback 2']), 2);
  assert.strictEqual(loopbackPair(['Input 1', 'Input 2', 'Loopback L', 'Loopback R']), 2);
  assert.strictEqual(loopbackPair(['Test tone 1', 'Test tone 2', 'Loopback 1', 'Loopback 2']), 2);
  assert.strictEqual(loopbackPair(['In 1', 'In 2']), null);
  assert.strictEqual(loopbackPair(['In 1', 'Loopback 1']), null, 'a lone loopback channel is no pair');
  assert.strictEqual(loopbackPair(undefined), null);
});

test('a running DAW by its process: Windows process names and Mac executable paths, only names from the fixed list', () => {
  const win = ['explorer', 'reaper', 'FL64', 'Ableton Live 12 Suite', 'Cubase14', 'Studio One', 'Bitwig Studio', 'ProTools', 'Reason', 'ardour8', 'Nuendo13', 'chrome', 'Spotify'];
  assert.deepStrictEqual(dawsIn(win), ['Reaper', 'Ableton Live', 'FL Studio', 'Cubase', 'Nuendo', 'Studio One', 'Bitwig Studio', 'Pro Tools', 'Reason', 'Ardour']);
  const mac = [
    '/System/Library/CoreServices/Finder.app/Contents/MacOS/Finder',
    '/Applications/Logic Pro X.app/Contents/MacOS/Logic Pro X',
    '/Applications/GarageBand.app/Contents/MacOS/GarageBand',
    '/Applications/Ableton Live 12 Suite.app/Contents/MacOS/Live',
    '/Applications/REAPER.app/Contents/MacOS/REAPER',
    '/Applications/FL Studio 2024.app/Contents/MacOS/OsxFL',
    '/Applications/Reason 13.app/Contents/MacOS/Reason'
  ];
  assert.deepStrictEqual(dawsIn(mac), ['Reaper', 'Ableton Live', 'FL Studio', 'Logic Pro', 'GarageBand', 'Reason']);
  // look-alikes are not DAWs: a word inside another name, a flute app, a live stream
  assert.deepStrictEqual(dawsIn(['reasonable', 'grimreaper', 'flute', 'Flash', '/usr/bin/reasonably', 'florist', 'livestream', '']), []);
  assert.ok(
    dawsIn(win).every((n) => DAWS.some(([name]) => name === n)),
    "only the list's own names"
  );
});

test("the DAW's output for the input picked here, the cable's other end for Measure, and Hear on unless heard another way", () => {
  assert.strictEqual(dawOut('CABLE Output (VB-Audio Virtual Cable)'), 'CABLE Input');
  assert.strictEqual(dawOut('Default - CABLE-A Output (VB-Audio Cable A)'), 'CABLE-A Input');
  assert.strictEqual(dawOut('Voicemeeter Out B1 (VB-Audio Voicemeeter VAIO)'), 'Voicemeeter Input');
  assert.strictEqual(dawOut('VoiceMeeter Aux Output (VB-Audio VoiceMeeter AUX VAIO)'), 'Voicemeeter AUX Input');
  assert.strictEqual(dawOut('BlackHole 2ch (Virtual)'), 'BlackHole 2ch');
  assert.strictEqual(dawOut('Line 1 (Virtual Audio Cable)'), 'Line 1');
  assert.strictEqual(dawOut('Loopback 1 + 2 (Focusrite USB Audio)'), 'your audio interface');
  const outs = [
    ['default', 'Default - Speakers (Realtek(R) Audio)'],
    ['spk', 'Speakers (Realtek(R) Audio)'],
    ['cable', 'CABLE Input (VB-Audio Virtual Cable)'],
    ['bh', 'BlackHole 2ch (Virtual)'],
    ['vm', 'Voicemeeter Input (VB-Audio Voicemeeter VAIO)'],
    ['foc', 'Speakers (Focusrite USB Audio)']
  ].map(([deviceId, label]) => ({ deviceId, label }));
  const end = (l) => cableEnd(l, outs)?.deviceId;
  assert.deepStrictEqual(
    [
      'CABLE Output (VB-Audio Virtual Cable)',
      'BlackHole 2ch',
      'Voicemeeter Out B1 (VB-Audio Voicemeeter VAIO)',
      'Loopback 1 + 2 (Focusrite USB Audio)',
      'Microphone (Realtek(R) Audio)',
      'Loopback Audio',
      ''
    ].map(end),
    ['cable', 'bh', 'vm', 'foc', undefined, undefined, undefined]
  );
  assert.strictEqual(
    cableEnd('CABLE Output (VB-Audio Virtual Cable)', [{ deviceId: 'default', label: 'Default - CABLE Input (VB-Audio Virtual Cable)' }]),
    undefined,
    'only a device of its own, not the default entry'
  );
  assert.deepStrictEqual(dawHear('CABLE Output (VB-Audio Virtual Cable)', 'Default - Speakers (Realtek(R) Audio)'), { listen: true });
  assert.strictEqual(dawHear('Loopback 1 + 2 (Focusrite USB Audio)', '').listen, false);
  assert.strictEqual(dawHear('Voicemeeter Out B1 (VB-Audio Voicemeeter VAIO)', '').listen, false);
  assert.strictEqual(dawHear('BlackHole 2ch', 'Default - Multi-Output Device (Aggregate)').listen, false);
  assert.strictEqual(dawHear('BlackHole 2ch', 'Default - MacBook Pro Speakers (Built-in)').listen, true);
  // the cable's other end is your output: Hear would feed it back into itself (a sure warning); the guesses warn nothing
  for (const [l, out] of [
    ['CABLE Output (VB-Audio Virtual Cable)', 'Default - CABLE Input (VB-Audio Virtual Cable)'],
    ['BlackHole 2ch', 'BlackHole 2ch (Virtual)'],
    ['Voicemeeter Out B1 (VB-Audio Voicemeeter VAIO)', 'Default - VoiceMeeter Input (VB-Audio VoiceMeeter VAIO)']
  ]) {
    const h = dawHear(l, out);
    assert.ok(!h.listen && h.feeds && /is also your output: Hear would feed it back into itself$/.test(h.why) && h.warn === 'Feeds back: turn Hear off', `${l} on ${out}`);
  }
  assert.strictEqual(dawHear('Loopback 1 + 2 (Focusrite USB Audio)', '').warn, 'Heard twice? Turn Hear off');
  assert.strictEqual(dawHear('Voicemeeter Out B1 (VB-Audio Voicemeeter VAIO)', 'Speakers (Realtek(R) Audio)').warn, undefined, 'A1 is a guess');
  assert.strictEqual(dawHear('BlackHole 2ch', 'Multi-Output Device').warn, undefined, 'so is what a Multi-Output Device holds');
  assert.strictEqual(dawHear('', 'Speakers (Realtek(R) Audio)').listen, true);
});

test("Measure: the clicks' round trip in frames, none when nothing came back or the DAW was playing", () => {
  const from = 1000,
    clicks = [20000, 53600, 87200],
    rec = (delay, noise = 0, skip = -1) => {
      const s = new Float32Array(110000).map(() => (Math.random() * 2 - 1) * noise);
      clicks.forEach((c, k) => {
        if (k !== skip) for (let i = 0; i < 192; i++) s[c - from + delay + i] = 0.5 * Math.sin((2 * Math.PI * 1000 * (i + 1)) / 48000);
      });
      return s;
    };
  const near = (d, want) => d !== null && Math.abs(d - want) <= 3;
  assert.ok(near(clickDelay(rec(2210), from, clicks), 2211), 'clean');
  assert.ok(near(clickDelay(rec(2210, 0.001), from, clicks), 2211), 'a little noise');
  assert.ok(near(clickDelay(rec(500, 0, 1), from, clicks), 501), 'two of three are enough');
  assert.strictEqual(clickDelay(rec(500, 0, 1).fill(0, 52000), from, clicks), null, 'one click is not');
  assert.strictEqual(clickDelay(new Float32Array(110000), from, clicks), null, 'silence');
  assert.strictEqual(clickDelay(rec(2210, 0.4), from, clicks), null, 'the DAW still playing');
});

// native-host.ts's crash blame (nativeExit): the item in flight, guilty only on its second crash in a row
test('crash blame: two strikes in a row for the plug-in in flight, nothing for a crash with none', () => {
  require.cache[require.resolve('electron')] = {
    loaded: true,
    exports: { app: { isPackaged: false }, BrowserWindow: {}, dialog: {}, ipcMain: {}, MessageChannelMain: {}, nativeImage: {}, shell: {} }
  };
  const { strike } = require('../desktop/native-host.ts');
  const fx = { uid: 'fx', name: 'Fx' },
    other = { uid: 'other' };
  assert.deepStrictEqual(strike(null, fx), { id: 'fx', guilty: false }, 'first strike: a warning');
  assert.deepStrictEqual(strike('fx', fx), { id: 'fx', guilty: true }, 'second in a row: out');
  assert.deepStrictEqual(strike('fx', null), { id: null, guilty: false }, 'nothing loading: no blame (and the suspect goes)');
  assert.deepStrictEqual(strike('fx', other), { id: 'other', guilty: false }, 'another plug-in replaces the suspect');
  assert.deepStrictEqual(strike('amp:k', { amp: { key: 'k' } }), { id: 'amp:k', guilty: true }, "the amp's settings by strip key");
});
