// native-host.js's disk side without Electron: a stub electron module, userData a temporary folder
const test = require('node:test');
const assert = require('node:assert');
const fs = require('fs');
const os = require('os');
const path = require('path');

process.env.PF_NATIVE_NULL = '1'; // pf-host's null device only (no audio I/O), as in a test copy
const userData = fs.mkdtempSync(path.join(os.tmpdir(), 'pf-native-'));
const app = { getPath: () => userData, isPackaged: false };
require.cache[require.resolve('electron')] = { loaded: true, exports: { app, net: {}, ipcMain: {}, dialog: {}, BrowserWindow: {}, MessageChannelMain: class {}, nativeImage: {}, shell: {} } };
const { native, strand, writeJson, presetRun, jamWhole, nativeRun, rebounceChain } = require('../desktop/native-host');
test.after(() => fs.rmSync(userData, { recursive: true, force: true }));

const quit = async () => {
  const p = native.proc;
  if (!p) return;
  const gone = new Promise((r) => p.once('exit', r));
  p.stdin.end();
  await gone;
}; // nativeExit has run: no proc
const EXE = path.join(__dirname, '../native/engine/build/out/pf-host_artefacts/Release', process.platform === 'win32' ? 'pf-host.exe' : 'pf-host');
const NATIVE = { skip: (!['darwin', 'win32'].includes(process.platform) || !fs.existsSync(EXE)) && 'pf-host not built' };
test('pf-host started only to list devices (a mixer with browser strips) quits at the first idle tick, 5 s; the next command starts a new one', NATIVE, async (t) => {
  t.mock.timers.enable({ apis: ['setInterval'] }); // pf-host's idle poll (its replies' timeouts stay real)
  assert.ok((await nativeRun('list')).length);
  const first = native.proc,
    gone = new Promise((r) => first.once('exit', r));
  t.mock.timers.tick(5000);
  assert.strictEqual(native.proc, null, 'stopped at 5 s');
  await gone;
  assert.ok((await nativeRun('list')).length, 'started again on demand');
  assert.ok(native.proc && native.proc !== first);
  await quit();
});

test("after an idle quit, reopening the interface brings the strip's effects back", NATIVE, async (t) => {
  t.mock.timers.enable({ apis: ['setInterval'] }); // pf-host's idle poll (its replies' timeouts stay real)
  const [{ type, outputs }] = await nativeRun('list');
  const open = () => nativeRun('open', { type, device: outputs[0], buffer: 64 }),
    strips = () => nativeRun('strips', { list: [{ key: 'idle1' }] });
  await open();
  await strips();
  const rack = await nativeRun('add', { key: 'idle1', side: 'post', uid: 'builtin:reverb' });
  assert.strictEqual(rack.post.length, 1);
  await nativeRun('close');
  const first = native.proc;
  await nativeRun('list'); // the mixer reopened: a list on a running pf-host keeps its 30 s
  t.mock.timers.tick(25000);
  assert.strictEqual(native.proc, first, 'still there at 25 s');
  t.mock.timers.tick(5000);
  assert.strictEqual(native.proc, null, 'quit 30 s after the close');
  await open();
  assert.ok(native.proc && native.proc !== first, 'a new pf-host');
  const back = (await strips()).strips.idle1.rack;
  assert.deepStrictEqual(
    back.post.map((e) => e.name),
    rack.post.map((e) => e.name),
    'the effect is back'
  );
  await nativeRun('close');
  await quit();
});

test(
  "jam.load in Mix: every track plays through its own strip (a clip flipped to Dry: its dry copy), an empty rack a pass-through, its rack saved by song and track, following the track's mix; back in Jam the strips go (#479, #693)",
  NATIVE,
  async (t) => {
    const events = [];
    native.owner = { isDestroyed: () => false, send: (_, ev) => events.push(ev) };
    native.meters = true; // the levels events, as while the page shows a meter
    t.after(async () => {
      native.owner = null;
      native.meters = false;
      await nativeRun('close').catch(() => {});
      await quit();
    });
    // 1 s of a 440 Hz sine, 48 kHz stereo 16-bit: a cached take (wet1) and a kept dry copy (take1)
    const n = 48000,
      wav = Buffer.alloc(44 + n * 4);
    wav.write('RIFF', 0);
    wav.writeUInt32LE(36 + n * 4, 4);
    wav.write('WAVEfmt ', 8);
    wav.writeUInt32LE(16, 16);
    wav.writeUInt16LE(1, 20);
    wav.writeUInt16LE(2, 22);
    wav.writeUInt32LE(48000, 24);
    wav.writeUInt32LE(48000 * 4, 28);
    wav.writeUInt16LE(4, 32);
    wav.writeUInt16LE(16, 34);
    wav.write('data', 36);
    wav.writeUInt32LE(n * 4, 40);
    for (let i = 0; i < n; i++) for (const c of [0, 2]) wav.writeInt16LE(Math.round(16000 * Math.sin((2 * Math.PI * 440 * i) / 48000)), 44 + i * 4 + c);
    for (const [dir, f] of [
      ['jam-cache', 'wet1.wav'],
      ['dry', 'take1.wav']
    ]) {
      fs.mkdirSync(path.join(userData, dir), { recursive: true });
      fs.writeFileSync(path.join(userData, dir, f), wav);
    }
    const clip = { blob: 'wet1', ext: 'wav', start: 0, length: n };
    const song = '11111111-2222-4333-8444-555555555555',
      plain = `jam-${song}-6`, // a take as recorded: no dry copy
      dried = `jam-${song}-7`; // a take with its dry copy
    const tracks = [
      { id: 6, clips: [clip] },
      { id: 7, gain: 0.5, clips: [{ ...clip, dryTake: 'take1' }] } // flipped to Dry (#478): its dry copy is here
    ];
    const [{ type, outputs }] = await nativeRun('list');
    await nativeRun('open', { type, device: outputs[0], buffer: 64 });
    await nativeRun('strips', { list: [{ key: 'live1' }] });
    await nativeRun('mix', { key: 'live1', monitor: false }); // the null device's test tone stays out of the monitor
    await nativeRun('monitor', { on: true });
    const play = async () => {
      await nativeRun('jam.seek', { pos: 0 });
      await nativeRun('jam.play');
      await new Promise((res) => setTimeout(res, 150));
      events.length = 0; // levels from before (a peak is held till the next levels event)
      await new Promise((res) => setTimeout(res, 500));
      await nativeRun('jam.stop');
      const levels = events.filter((e) => e.event === 'levels');
      const peak = (f) => Math.max(...levels.map((e) => f(e) ?? -100));
      return { monitor: peak((e) => e.bus?.monitor?.peak), [plain]: peak((e) => e.strips?.[plain]?.peak), [dried]: peak((e) => e.strips?.[dried]?.peak) };
    };

    // Jam: no strips, the song on the track bus
    const none = await nativeRun('jam.load', { song, tracks });
    assert.strictEqual(none.racks, undefined);
    const jamLevel = (await play()).monitor;
    assert.ok(jamLevel > -20, 'the track bus plays');
    // Mix: every track gets a strip, the plain one too, its rack empty (no amp, no effects)
    const r = await nativeRun('jam.load', { song, mix: true, tracks });
    assert.deepStrictEqual(Object.keys(r.racks), [plain, dried]);
    assert.deepStrictEqual([r.racks[plain].rack.ampOn, r.racks[plain].rack.pre, r.racks[plain].rack.post], [false, [], []], 'a new track rack is empty');
    assert.deepStrictEqual(
      native.strips.map((s) => s.key),
      ['live1', plain, dried],
      "after the page's strips"
    );
    const st = native.strips[2];
    assert.deepStrictEqual(st.mix, { gain: 20 * Math.log10(0.5), pan: 0, send: false, monitor: true }, "the track's fader, never sent, heard");
    await assert.rejects(nativeRun('route', { key: dried, inputs: [0], outputs: [0, 1] }), /no input to pick/);
    const heard = await play();
    assert.ok(heard[plain] > -20 && heard[dried] > -20, `each strip plays its track: ${JSON.stringify(heard)}`);
    assert.ok(Math.abs(heard.monitor - jamLevel) < 0.1, `empty racks pass the song through at its level: ${heard.monitor} vs ${jamLevel} dBFS`);
    // an insert processes the track's clip as recorded (no dry copy): the compressor (-18 dB, 4:1) takes the sine down
    const comp = await nativeRun('add', { key: plain, side: 'post', uid: 'builtin:compressor' });
    const squashed = await play();
    assert.ok(squashed[plain] < heard[plain] - 3, `the insert works on the wet clip: ${squashed[plain]} vs ${heard[plain]} dBFS`);
    await nativeRun('remove', { key: plain, slot: comp.post[0].slot });
    // the strips off the monitor: silence, so neither track also played on the track bus (you never hear both)
    for (const key of [plain, dried]) await nativeRun('mix', { key, monitor: false });
    const alone = await play();
    assert.ok(alone.monitor < -90, `nothing else plays them: ${JSON.stringify(alone)}`);
    // the page's next strip list (a mixer rebuild) keeps them
    await nativeRun('strips', { list: [{ key: 'live1' }] });
    assert.deepStrictEqual(
      native.strips.map((s) => s.key),
      ['live1', plain, dried]
    );
    // the interface closed and opened again (pf-host keeps the song loaded): the strips come back with the page's list
    await nativeRun('close');
    await nativeRun('open', { type, device: outputs[0], buffer: 64 });
    await nativeRun('strips', { list: [{ key: 'live1' }] });
    assert.deepStrictEqual(
      native.strips.map((s) => s.key),
      ['live1', plain, dried],
      'back after a close'
    );
    await nativeRun('mix', { key: 'live1', monitor: false });
    await nativeRun('monitor', { on: true });
    const rack = await nativeRun('add', { key: plain, side: 'post', uid: 'builtin:eq' });
    assert.strictEqual(rack.post.length, 1);
    const saved = JSON.parse(fs.readFileSync(path.join(userData, 'racks', `${plain}.json`), 'utf8'));
    assert.deepStrictEqual(
      saved.post.map((e) => e.uid),
      ['builtin:eq'],
      'saved under the song and track'
    );
    // they follow their tracks
    await nativeRun('jam.mix', { track: 0, solo: true });
    assert.strictEqual(st.mix.monitor, false, 'another track soloed: not heard');
    await nativeRun('jam.mix', { track: 0, solo: false });
    await nativeRun('jam.mix', { track: 1, mute: true, pan: -1 });
    assert.deepStrictEqual([st.mix.monitor, st.mix.pan], [false, -1], 'muted with its track, panned with it');
    // room for one more strip only (15 of the page's): the first track gets it, the other plays as recorded, never silent
    await nativeRun('strips', { list: Array.from({ length: 15 }, (_, k) => ({ key: `live${k + 1}` })) });
    const full = await nativeRun('jam.load', { song, mix: true, tracks });
    assert.deepStrictEqual(Object.keys(full.racks), [plain]);
    await nativeRun('mix', { key: plain, monitor: false }); // what's left on the monitor is the track bus
    assert.ok((await play()).monitor > -20, 'the second track on the track bus');
    // a 16th page strip takes the track's place: the page is told to load the song again (then on the track bus)
    events.length = 0;
    await nativeRun('strips', { list: Array.from({ length: 16 }, (_, k) => ({ key: `live${k + 1}` })) });
    assert.ok(!native.strips.some((s) => s.key === plain) && events.some((e) => e.event === 'jam.reload'), 'told to reload');
    const none16 = await nativeRun('jam.load', { song, mix: true, tracks });
    assert.deepStrictEqual(none16.racks, {}, 'no strip free');
    await nativeRun('strips', { list: [{ key: 'live1' }] });
    // back in Jam: the strips go, the racks stay saved
    const back = await nativeRun('jam.load', { song, tracks });
    assert.deepStrictEqual(back.racks ?? {}, {});
    assert.deepStrictEqual(
      native.strips.map((s) => s.key),
      ['live1']
    );
    assert.ok(fs.existsSync(path.join(userData, 'racks', `${plain}.json`)));
    // in Mix again: the saved rack comes back
    assert.deepStrictEqual(Object.keys((await nativeRun('jam.load', { song, mix: true, tracks: [{ id: 8, clips: [] }, ...tracks] })).racks), [plain, dried], 'an empty track takes no strip');
    assert.deepStrictEqual(
      (await nativeRun('jam.load', { song, mix: true, tracks })).racks[plain].rack.post.map((e) => e.name),
      ['EQ']
    );
  }
);

test('a plug-in window still shown keeps pf-host running after the interface closes; hiding it lets it quit', NATIVE, async (t) => {
  t.mock.timers.enable({ apis: ['setInterval'] }); // pf-host's idle poll (its replies' timeouts stay real)
  await nativeRun('list');
  const proc = native.proc;
  native.editors.add('main:0'); // as nativeRun('editor', { key, show: true }) leaves it (a real window would open on screen here)
  t.mock.timers.tick(60000);
  assert.strictEqual(native.proc, proc, 'still running at 60 s');
  await nativeRun('editor', { show: false }); // every window hidden (main.js on a reload)
  assert.strictEqual(native.editors.size, 0);
  t.mock.timers.tick(30000);
  assert.strictEqual(native.proc, null, 'quit 30 s after');
});

test('strand: a take cut short is offered (a FLAC at any size); an armed, never recorded WAV (a header only) or none is forgotten', () => {
  const dir = path.join(userData, 'takes');
  fs.mkdirSync(dir, { recursive: true });
  fs.writeFileSync(path.join(dir, 'real.flac.wav'), Buffer.alloc(50000)); // pf-host stopped mid-take: the WAV is the take
  fs.writeFileSync(path.join(dir, 'real.part.flac'), Buffer.alloc(30000)); // and its live FLAC, never finished: deleted
  fs.writeFileSync(path.join(dir, 'empty.flac.wav'), Buffer.alloc(80)); // a WAV header
  fs.writeFileSync(path.join(dir, 'quiet.flac'), Buffer.alloc(200)); // a finished FLAC of silence: ~180 bytes a second
  for (const t of ['real', 'empty', 'quiet', 'none']) native.takes.set(t, null);
  for (const t of ['real', 'empty', 'quiet', 'none']) strand(t);
  assert.deepStrictEqual(native.takes.get('real'), { take: 'real', ext: 'wav', size: 50000, crashed: true });
  assert.deepStrictEqual(native.takes.get('quiet'), { take: 'quiet', ext: 'flac', size: 200, crashed: true });
  assert.deepStrictEqual(
    ['empty', 'none'].map((t) => native.takes.has(t)),
    [false, false]
  );
  assert.deepStrictEqual(fs.readdirSync(dir).sort(), ['quiet.flac', 'real.wav']);
});

test('jamWhole: a jam position the page sends is refused unless whole and in range (never replaced); a missing one takes its default only where it has one', () => {
  assert.strictEqual(jamWhole(4800, 0, 9600, 'pos'), 4800);
  for (const bad of [1.5, -1, 9601, '4800', NaN, null, undefined]) assert.throws(() => jamWhole(bad, 0, 9600, 'pos'), /pos must be a whole number, 0 to 9600/, String(bad));
  assert.strictEqual(jamWhole(undefined, 0, 9600, 'pre', 24000), 24000);
  assert.throws(() => jamWhole(0.5, 0, 9600, 'pre', 24000), /pre must be/);
});

test('writeJson: an unchanged value is not written again', (t) => {
  const f = path.join(userData, 'racks', 'k.json');
  const writes = t.mock.method(fs, 'writeFileSync');
  writeJson(f, { amp: 'a', pre: [{ uid: 'x', slot: 3 }] });
  writeJson(f, { amp: 'a', pre: [{ uid: 'x', slot: 4 }] }); // slot isn't saved
  assert.strictEqual(writes.mock.callCount(), 1);
  writeJson(f, { amp: 'b', pre: [] });
  assert.strictEqual(writes.mock.callCount(), 2);
  assert.deepStrictEqual(JSON.parse(fs.readFileSync(f, 'utf8')), { amp: 'b', pre: [] });
});

test('presetRun load: a page-given `__proto__` key reads nothing inherited (no rack written, Object.prototype untouched)', async () => {
  const id = '11111111-2222-4333-8444-555555555555';
  fs.mkdirSync(path.join(userData, 'presets'), { recursive: true });
  fs.writeFileSync(path.join(userData, 'presets', `${id}.json`), JSON.stringify({ racks: { real: { pre: [], dry: true } } }));
  fs.mkdirSync(path.join(userData, 'racks'), { recursive: true });
  fs.writeFileSync(path.join(userData, 'racks', 'old.json'), JSON.stringify({ inputs: [0, 1] }));
  const r = await presetRun({
    do: 'load',
    id,
    map: [
      ['__proto__', 'fresh1', 'old'],
      ['constructor', 'fresh2'],
      ['real', 'fresh3', 'old']
    ]
  });
  assert.deepStrictEqual(r, { loaded: ['fresh3'] });
  assert.equal(Object.prototype.inputs, undefined);
  assert.deepStrictEqual(
    ['fresh1', 'fresh2'].map((k) => fs.existsSync(path.join(userData, 'racks', `${k}.json`))),
    [false, false]
  );
  assert.deepStrictEqual(
    JSON.parse(fs.readFileSync(path.join(userData, 'racks', 'fresh3.json'), 'utf8')),
    { pre: [], inputs: [0, 1], dry: false },
    'the strip keeps its own channels and Record a dry copy'
  );
});

test("rules.js jamInt/jamNum with ?? fallback give what jam-files.js's old 4-argument copies gave, for every kind of input", () => {
  const { jamInt, jamNum } = require('../shared/rules.ts');
  const oldInt = (v, lo, hi, fallback) => (Number.isInteger(v) && v >= lo && v <= hi ? v : fallback); // the copies this replaced
  const oldNum = (v, lo, hi, fallback) => (Number.isFinite(v) ? Math.min(hi, Math.max(lo, v)) : fallback);
  const inputs = [
    undefined,
    null,
    true,
    false,
    '',
    '5',
    '1e3',
    [],
    [3],
    {},
    NaN,
    Infinity,
    -Infinity,
    -0,
    0,
    0.5,
    1,
    4,
    12,
    13,
    -1,
    -48000,
    48000,
    48001,
    47952,
    48048,
    2 ** 53,
    -(2 ** 53),
    1e10,
    1e11,
    3.7
  ];
  const ranges = [
    [0, 2, 1],
    [-1, 1, 0],
    [1, 12, 4],
    [0, 1e10, 0],
    [47952, 48048, 48000],
    [-48000, 48000, 0],
    [0, 15, -1]
  ];
  for (const v of inputs)
    for (const [lo, hi, fb] of ranges) {
      assert.ok(Object.is(jamInt(v, lo, hi) ?? fb, oldInt(v, lo, hi, fb)), `jamInt(${String(v)}, ${lo}, ${hi})`);
      assert.ok(Object.is(jamNum(v, lo, hi) ?? fb, oldNum(v, lo, hi, fb)), `jamNum(${String(v)}, ${lo}, ${hi})`);
    }
});

test("a rebounce's chain (#514): the rack's effects in order, bypassed ones out; the amp paces it to real time and renders apart", () => {
  const state = Buffer.from('{}').toString('base64');
  const mix = rebounceChain(
    {
      ampOn: false,
      pre: [
        { uid: 'builtin:eq', state },
        { uid: 'builtin:delay', bypass: true }
      ],
      post: [{ uid: 'builtin:reverb' }]
    },
    null
  );
  assert.deepStrictEqual(mix, { chain: [{ uid: 'builtin:eq', state }, { uid: 'builtin:reverb' }], rt: false, apart: false, plugin: undefined });
  const st = { key: 'g' },
    amp = rebounceChain({ amp: state, pre: [], post: [{ uid: 'builtin:eq' }] }, st);
  assert.deepStrictEqual(amp.chain, [{ uid: 'amp', state }, { uid: 'builtin:eq' }]);
  assert.ok(amp.rt && amp.apart && amp.plugin.amp === st, 'TONE3000 renders in real time, in a pf-host of its own');
  assert.deepStrictEqual(rebounceChain({ amp: state }, { key: 'g', missing: true }).chain, [], 'a missing amp is left out, as the live strip plays without it');
  const offline = rebounceChain({ amp: state }, undefined);
  assert.ok(offline.apart && !offline.plugin, 'no live strip: nothing to reset, so the amp is not struck');
  assert.throws(() => rebounceChain({ ampOn: false, pre: [{ uid: 'nope' }] }, null), /isn't installed/);
});

test("jam.render with a rack (#514): a clip's dry take through a mix track's saved rack, offline, into jam-cache", NATIVE, async (t) => {
  const events = [];
  native.owner = { isDestroyed: () => false, send: (_, ev) => events.push(ev) };
  t.after(async () => {
    native.owner = null;
    await quit();
  });
  const n = 24000,
    wav = Buffer.alloc(44 + n * 2);
  wav.write('RIFF', 0);
  wav.writeUInt32LE(36 + n * 2, 4);
  wav.write('WAVEfmt ', 8);
  wav.writeUInt32LE(16, 16);
  wav.writeUInt16LE(1, 20);
  wav.writeUInt16LE(1, 22);
  wav.writeUInt32LE(48000, 24);
  wav.writeUInt32LE(48000 * 2, 28);
  wav.writeUInt16LE(2, 32);
  wav.writeUInt16LE(16, 34);
  wav.write('data', 36);
  wav.writeUInt32LE(n * 2, 40);
  for (let i = 0; i < n; i++) wav.writeInt16LE(Math.round(16000 * Math.sin((2 * Math.PI * 440 * i) / 48000)), 44 + i * 2);
  fs.mkdirSync(path.join(userData, 'dry'), { recursive: true });
  fs.writeFileSync(path.join(userData, 'dry', 'take2.wav'), wav);
  const key = 'jam-11111111-2222-4333-8444-555555555555-9';
  writeJson(path.join(userData, 'racks', `${key}.json`), { ampOn: false, pre: [], post: [{ uid: 'builtin:eq', state: Buffer.from(JSON.stringify({ high: 6 })).toString('base64') }] });
  await assert.rejects(nativeRun('jam.render', { render: 'rb0', rack: 'jam-none', clip: { blob: 'x', ext: 'wav' }, length: n }), /no rack/);
  const r = await nativeRun('jam.render', { render: 'rb1', rack: key, clip: { blob: 'x', ext: 'wav', dryTake: 'take2', in: 0 }, length: n, pre: 0, tail: 0 });
  assert.ok(r.ok !== false, JSON.stringify(r));
  for (const t0 = Date.now(); !events.some((e) => e.event?.startsWith('render.')) && Date.now() - t0 < 10000;) await new Promise((res) => setTimeout(res, 50));
  const done = events.find((e) => e.event === 'render.done');
  assert.ok(done && done.render === 'rb1' && done.size > 0 && done.end === n, JSON.stringify(events));
  assert.ok(fs.existsSync(path.join(userData, 'jam-cache', `r-rb1.${done.ext}`)));
});
