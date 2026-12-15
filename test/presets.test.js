// renderer/presets.js: mixer scenes and strip presets, what they keep, the checks on what is read back (localStorage or
// an account: untrusted), and how a recall maps them onto this computer.
const test = require('node:test');
const assert = require('node:assert');
const P = require('../renderer/presets.js');

const id = (n) => `00000000-0000-4000-8000-${String(n).padStart(12, '0')}`;
const mic = { id: 'abc', label: 'USB Mic', gain: 1.5, muted: false, send: true, channel: null, name: 'Vox', color: 'red', ns: 'strong', gate: true, threshold: -40, trim: 3, pan: -0.4, agc: false };
const guitar = { id: '', gain: 2, muted: false, send: true, channel: 1, type: 'guitar', key: 'k-gtr', trim: -2, native: { type: 'ASIO', device: 'Focusrite USB ASIO', buffer: 64 } };

test('inputOf: known keys only, numbers clamped, strings capped, enums checked; Listen and Solo never kept', () => {
  const i = P.inputOf({ ...mic, listen: true, solo: true, evil: '<script>', gain: 1e9, trim: -99, pan: -7, threshold: 5, ns: 'max', name: 'x'.repeat(99), channel: 7.6, color: 5 });
  assert.equal(i.gain, 8);
  assert.equal(i.trim, -24);
  assert.equal(i.pan, -1);
  assert.equal(i.threshold, 0);
  assert.equal(i.channel, 8);
  assert.equal(i.name.length, 24);
  for (const k of ['listen', 'solo', 'evil', 'ns', 'color']) assert.ok(!(k in i), k);
  assert.equal(P.inputOf({ channel: null }).channel, null); // In 1 + 2
  assert.equal(P.inputOf({ gain: NaN, trim: Infinity, muted: 'yes' }).gain, undefined);
  assert.ok(!('pan' in P.inputOf({ pan: NaN })) && !('pan' in P.inputOf({ pan: '0.5' })), 'a pan is a number');
  assert.equal(P.inputOf('x'), null);
  assert.deepStrictEqual(P.inputOf(guitar).native, guitar.native);
  assert.ok(!('native' in P.inputOf({ native: { device: 'x' } })), 'a device only on a Low latency strip');
  assert.ok(!('key' in P.inputOf({ key: '../../evil' })), 'a rack key is a plain name');
});

test("eqOf/eqOn: a browser strip's EQ, bands clamped to ±12 dB in half dB, the mid 40 Hz–10 kHz, the high-pass off/80/120; a flat one isn't kept", () => {
  assert.deepStrictEqual(P.eqOf({ low: 30, mid: -3.3, freq: 5, high: '6', hp: 100, evil: 1 }), { low: 12, mid: -3.5, freq: 40, high: 0, hp: 0 });
  assert.deepStrictEqual(P.eqOf({}), { low: 0, mid: 0, freq: 1000, high: 0, hp: 0 });
  assert.equal(P.eqOf({ freq: 1e9, mid: NaN }).freq, 10000);
  assert.equal(P.eqOf('loud'), undefined);
  assert.equal(P.eqOf([]), undefined);
  assert.ok(!P.eqOn(P.eqOf({ freq: 300 })) && P.eqOn(P.eqOf({ hp: 80 })) && P.eqOn(P.eqOf({ high: -1 })) && !P.eqOn(undefined));
  assert.deepStrictEqual(P.inputOf({ ...mic, eq: { low: 3, hp: 120 } }).eq, { low: 3, mid: 0, freq: 1000, high: 0, hp: 120 });
  assert.ok(!('eq' in P.inputOf({ ...mic, eq: { freq: 300 } })), 'a flat EQ is no EQ: the same mix');
  assert.deepStrictEqual(P.presetFrom({ ...mic, eq: { mid: 2 } }, false).eq.mid, 2, 'a strip preset keeps it (processing)');
});

test('scenesFrom/presetsFrom: junk is nothing, bad entries dropped, ids unique, counts capped', () => {
  assert.deepStrictEqual(P.scenesFrom('not json'), []);
  assert.deepStrictEqual(P.scenesFrom('{"a":1}'), []);
  assert.deepStrictEqual(P.scenesFrom(undefined), []);
  const good = { id: id(1), name: '  Band  ', at: 5, inputs: [mic, guitar], protect: false };
  const list = P.scenesFrom(JSON.stringify([good, good, { ...good, id: 'nope' }, { ...good, id: id(2), name: '' }, { ...good, id: id(3), inputs: [] }, null]));
  assert.equal(list.length, 1);
  assert.equal(list[0].name, 'Band');
  assert.equal(list[0].protect, false);
  const many = Array.from({ length: 40 }, (_, n) => ({ ...good, id: id(n + 10) }));
  assert.equal(P.scenesFrom(JSON.stringify(many)).length, P.SCENES_MAX);
  const big = { ...good, inputs: Array.from({ length: 99 }, () => mic) };
  assert.equal(P.sceneOf(big).inputs.length, 24);
  const preset = { id: id(4), name: 'Crunch', strip: { ...guitar, gain: 3, name: 'Lead' } };
  const [p] = P.presetsFrom(JSON.stringify([preset, { id: id(5), name: 'x' }]));
  assert.deepStrictEqual(Object.keys(p.strip).sort(), ['gain', 'key', 'name', 'trim', 'type'].sort(), 'its source (device, channel) is never kept');
});

test('mixSig: the same mix whatever its keys, Listen or order of saving; another trim or pan differs', () => {
  assert.equal(P.mixSig([{ ...guitar, listen: true }], true), P.mixSig([{ ...guitar, key: 'other' }], true));
  assert.notEqual(P.mixSig([guitar], true), P.mixSig([{ ...guitar, trim: 0 }], true));
  assert.notEqual(P.mixSig([guitar], true), P.mixSig([{ ...guitar, pan: 0.3 }], true));
  assert.equal(P.sceneOf({ id: id(1), name: 'S', inputs: [mic] }).inputs[0].pan, -0.4, 'a scene keeps the pan');
  assert.notEqual(P.mixSig([guitar], true), P.mixSig([guitar], false));
});

test("recallScene: devices by id, then by name, else kept; fresh rack keys; what this computer can't run left out", () => {
  const mics = [
    { deviceId: 'new-id', label: 'USB Mic' },
    { deviceId: 'abc2', label: 'Other' }
  ];
  const scene = P.sceneOf({ id: id(1), name: 'S', inputs: [mic, { ...mic, id: 'gone', label: 'Nothing like it' }, { ...mic, key: 'old' }, guitar, { id: '', app: 'Spotify.exe', gain: 1 }] });
  let n = 0;
  const r = P.recallScene(scene, { mics, lowOk: true, appsOk: true, newKey: () => `fresh${++n}` });
  assert.deepStrictEqual(
    r.inputs.map((x) => x.id),
    ['new-id', 'gone', 'new-id', '', '']
  ); // by name; missing: the saved id (the mixer's missing-device path)
  assert.ok(!('key' in r.inputs[2]), 'a browser strip gets no key: none can repeat a live one');
  assert.equal(r.inputs[3].key, 'fresh1');
  assert.deepStrictEqual(r.racks, [['k-gtr', 'fresh1']]);
  assert.deepStrictEqual(r.skipped, []);
  assert.equal(
    P.recallScene(P.sceneOf({ id: id(1), name: 'S', inputs: [{ id: 'abc', label: 'X' }] }), { mics: [{ deviceId: 'abc', label: 'Y' }], newKey: () => 'k' }).inputs[0].id,
    'abc',
    'its id first'
  );
  const web = P.recallScene(scene, { mics, newKey: () => 'k' }); // the web app: no pf-host, no apps
  assert.equal(web.inputs.length, 3);
  assert.deepStrictEqual(web.skipped, ['Focusrite USB ASIO', 'Spotify.exe']);
  assert.equal(web.racks.length, 0);
});

test('presetOnto: the strip keeps its source, takes the processing; a Low latency rack only onto a Low latency strip', () => {
  const live = { ...mic, ns: 'off', gate: false, key: 'mine' };
  const voice = { id: id(7), name: 'Talk', strip: P.presetFrom({ ...mic, gain: 4 }, false) };
  assert.ok(!('gain' in voice.strip) && !('pan' in voice.strip) && !('name' in voice.strip) && !('id' in voice.strip));
  const { input, racks } = P.presetOnto(live, voice, () => 'never');
  assert.equal(input.id, 'abc');
  assert.equal(input.name, 'Vox');
  assert.equal(input.gain, 1.5);
  assert.equal(input.pan, -0.4, 'its own pan stays');
  assert.equal(input.ns, 'strong');
  assert.equal(input.gate, true);
  assert.equal(input.agc, false);
  assert.equal(input.key, 'mine', 'a browser strip keeps its own key');
  assert.deepStrictEqual(racks, []);
  // agc unset in the preset: the strip's own Off goes (on by default)
  assert.ok(!('agc' in P.presetOnto({ ...mic }, { id: id(8), name: 'x', strip: { ns: 'off' } }, () => 'k').input));
  // Record a dry copy (#477) is processing too: a preset carries it
  assert.equal(P.presetOnto({ ...mic }, { id: id(8), name: 'x', strip: P.presetFrom({ ...mic, recordDry: true }, false) }, () => 'k').input.recordDry, true);
  // a looks preset (it has a fader) saved centred puts a panned strip back in the centre; one without looks keeps its pan
  assert.ok(!('pan' in P.presetOnto({ ...mic, pan: -0.4 }, { id: id(8), name: 'x', strip: { ns: 'off', gain: 1 } }, () => 'k').input));
  assert.equal(P.presetOnto({ ...mic, pan: -0.4 }, { id: id(8), name: 'x', strip: { ns: 'off' } }, () => 'k').input.pan, -0.4);
  const amp = { id: id(9), name: 'Amp', strip: P.presetFrom({ ...guitar, name: 'Lead', gain: 3, pan: 0.5 }, true) };
  assert.equal(
    P.presetOnto(live, amp, () => 'k'),
    null,
    'not onto a strip with Low latency off'
  );
  assert.equal(
    P.presetOnto({ ...guitar, app: 'x' }, amp, () => 'k'),
    null
  );
  const other = { ...guitar, key: 'g2', channel: 3, native: { type: 'ASIO', device: 'Other ASIO', buffer: 128 } };
  const on = P.presetOnto(other, amp, () => 'g3');
  assert.equal(on.input.channel, 3);
  assert.equal(on.input.native.device, 'Other ASIO');
  assert.equal(on.input.name, 'Lead');
  assert.equal(on.input.gain, 3);
  assert.equal(on.input.trim, -2);
  assert.equal(on.input.pan, 0.5, 'the pan with the looks');
  assert.equal(on.input.key, 'g3');
  assert.deepStrictEqual(on.racks, [['k-gtr', 'g3', 'g2']], "its rack onto the new key, the old strip's channels kept");
});

test("listUnion: the account's first, then this device's it lacks, minus the deleted; caps and sizes kept", () => {
  const s = (n, name = `S${n}`) => ({ id: id(n), name, at: n, inputs: [{ id: '' }] });
  const names = (text) =>
    JSON.parse(text)
      .map((x) => x.name)
      .join();
  assert.equal(names(P.listUnion(JSON.stringify([s(1, 'Renamed'), s(2)]), JSON.stringify([s(1), s(3), s(4)]), 'scenes', [id(4)])), 'Renamed,S2,S3');
  assert.equal(P.listUnion(null, 'junk', 'scenes'), '[]');
  assert.equal(names(P.listUnion(undefined, JSON.stringify([s(5)]), 'scenes')), 'S5', "nothing on the account: this device's go up");
  const many = Array.from({ length: 20 }, (_, n) => s(n + 10));
  assert.equal(JSON.parse(P.listUnion(JSON.stringify(many), '[]', 'scenes')).length, P.SCENES_MAX);
  const big = Array.from({ length: 12 }, (_, n) => ({ ...s(n + 40), inputs: Array.from({ length: 24 }, () => ({ id: 'x'.repeat(100), label: 'y'.repeat(100) })) }));
  assert.ok(P.listUnion(JSON.stringify(big), '[]', 'scenes').length <= P.SCENES_CHARS, 'never past what an account takes');
  const p = { id: id(7), name: 'Crunch', strip: { type: 'guitar', key: 'k1' } };
  assert.equal(names(P.listUnion('[]', JSON.stringify([p]), 'stripPresets')), 'Crunch');
  assert.deepStrictEqual(P.goneFrom(JSON.stringify([id(1), id(1), '../x', 3])), [id(1)]);
  assert.deepStrictEqual(JSON.parse(P.goneUnion(JSON.stringify([id(1), id(2)]), JSON.stringify([id(3), id(1)]))), [id(3), id(1), id(2)], "this device's first");
  assert.equal(JSON.parse(P.goneUnion(JSON.stringify(Array.from({ length: 150 }, (_, n) => id(n))), '[]')).length, P.GONE_MAX);
  assert.ok(P.goneUnion(JSON.stringify(Array.from({ length: 150 }, (_, n) => id(n))), '[]').length <= 4096, "fits the server's check");
});
