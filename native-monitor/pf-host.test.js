// pf-host's JSON-lines protocol against its null device (no audio I/O, internal clock, test tone): part of npm test.
// Skipped when pf-host isn't built (npm run native:build); the plug-in parts are skipped when TONE3000 isn't installed.
const test = require('node:test');
const assert = require('node:assert');
const { spawn } = require('child_process');
const { existsSync } = require('fs');
const path = require('path');

const EXE = path.join(__dirname, 'engine/build/out/pf-host_artefacts/Release', process.platform === 'win32' ? 'pf-host.exe' : 'pf-host');

function start() {
  const p = spawn(EXE, [], { stdio: ['pipe', 'pipe', 'pipe'] });
  const waiting = new Map(), events = [], eventWaiters = [];
  let id = 0, buf = '', pcm = [];
  p.stdout.on('data', (d) => pcm.push(d));
  p.stderr.on('data', (d) => {
    buf += d;
    for (let i; (i = buf.indexOf('\n')) >= 0; buf = buf.slice(i + 1)) {
      let m;
      try { m = JSON.parse(buf.slice(0, i)); } catch { continue; }
      if (m.id && waiting.has(m.id)) { waiting.get(m.id)(m); waiting.delete(m.id); }
      else if (m.event) { events.push(m); eventWaiters.splice(0).forEach((f) => f()); }
    }
  });
  const send = (cmd, args = {}) => new Promise((resolve, reject) => {
    const n = ++id;
    waiting.set(n, resolve);
    p.stdin.write(JSON.stringify({ id: n, cmd, ...args }) + '\n');
    setTimeout(() => reject(new Error(`no reply to ${cmd}`)), 15000);
  });
  const event = async (name) => {
    for (const t = Date.now(); Date.now() - t < 10000;) {
      const e = events.find((x) => x.event === name);
      if (e) { events.splice(events.indexOf(e), 1); return e; }
      await new Promise((r) => { eventWaiters.push(r); setTimeout(r, 200); });
    }
    throw new Error(`no ${name} event`);
  };
  const takePcm = () => { const b = Buffer.concat(pcm); pcm = []; return b; };
  return { p, send, event, takePcm };
}

test('pf-host protocol on the null device', { skip: !existsSync(EXE) && 'pf-host not built (npm run native:build)' }, async (t) => {
  const h = start();
  t.after(() => h.p.kill());
  const ready = await h.event('ready');
  assert.match(ready.version, /^\d+\.\d+\.\d+$/);

  const list = await h.send('list');
  assert.ok(list.ok && list.types.some((x) => x.type === 'null'), 'null device listed');

  assert.strictEqual((await h.send('open', { type: 'null', rate: 44100 })).ok, false, 'only 48 kHz');
  const open = await h.send('open', { type: 'null', buffer: 64 });
  assert.ok(open.ok, open.error);
  assert.strictEqual(open.rate, 48000);
  assert.strictEqual(open.buffer, 64);
  assert.ok(open.roundTripMs > 0);

  await t.test('PCM flows: 16-bit stereo 48 kHz, the test tone', async () => {
    h.takePcm();
    await new Promise((r) => setTimeout(r, 1000));
    const b = h.takePcm();
    const frames = b.length / 4;
    assert.ok(frames > 48000 * 0.6 && frames < 48000 * 1.4, `${frames} frames in 1 s`);
    let peak = 0;
    for (let i = 0; i + 1 < b.length; i += 2) peak = Math.max(peak, Math.abs(b.readInt16LE(i)));
    assert.ok(peak > 300, `tone in the feed (peak ${peak})`);
    const stats = await h.event('stats');
    assert.ok(stats.callbacks > 500 && stats.open && stats.dropouts === 0, JSON.stringify(stats));
  });

  await t.test('monitor and bad input', async () => {
    assert.ok((await h.send('monitor', { on: true })).ok);
    assert.ok((await h.send('monitor', { on: false })).ok);
    const bad = await h.send('nope');
    assert.strictEqual(bad.ok, false);
    h.p.stdin.write('not json\n');
    assert.ok((await h.send('stats')).ok, 'still answering after a bad line');
  });

  await t.test('TONE3000 plug-in: load and state round trip', { skip: !ready.plugin && 'TONE3000 not installed' }, async () => {
    const load = await h.send('load');
    assert.ok(load.ok, load.error);
    assert.strictEqual(load.name, 'TONE3000');
    const a = await h.send('getState');
    assert.ok(a.ok && a.state.length > 10);
    assert.ok((await h.send('setState', { state: a.state })).ok);
    const b = await h.send('getState');
    assert.strictEqual(b.state, a.state);
    assert.strictEqual((await h.send('setState', { state: '***' })).ok, false, 'bad base64 refused');
    h.takePcm();
    await new Promise((r) => setTimeout(r, 500));
    assert.ok(h.takePcm().length > 48000 * 4 * 0.3, 'PCM keeps flowing through the plug-in');
  });

  // Editor windows pop up on screen: only with PF_EDITOR_TEST=1 (CI). PF_EDITOR_SHOT=<file.png> screenshots it (macOS).
  const noEditor = !process.env.PF_EDITOR_TEST && 'editor windows only with PF_EDITOR_TEST=1';
  await t.test('TONE3000 editor opens and hides', { skip: (!ready.plugin && 'TONE3000 not installed') || noEditor }, async () => {
    const show = await h.send('editor', { show: true });
    assert.ok(show.ok && show.visible, show.error);
    await new Promise((r) => setTimeout(r, 3000)); // let it draw
    try { if (process.env.PF_EDITOR_SHOT) require('child_process').execFileSync('screencapture', ['-x', process.env.PF_EDITOR_SHOT]); }
    catch (e) { t.diagnostic(`no screenshot: ${e.message}`); }
    const hide = await h.send('editor', { show: false });
    assert.ok(hide.ok && !hide.visible);
  });

  // Other VST3s by path (CI: the free effects the app recommends): PF_TEST_PLUGINS=<path><path.delimiter><path>...
  for (const f of (process.env.PF_TEST_PLUGINS ?? '').split(path.delimiter).filter(Boolean)) {
    await t.test(`plug-in ${path.basename(f)}: load, state, PCM, editor`, async () => {
      const load = await h.send('load', { path: f });
      assert.ok(load.ok, load.error);
      const a = await h.send('getState');
      assert.ok(a.ok && (await h.send('setState', { state: a.state })).ok);
      h.takePcm();
      await new Promise((r) => setTimeout(r, 500));
      assert.ok(h.takePcm().length > 48000 * 4 * 0.3, 'PCM keeps flowing through the plug-in');
      if (noEditor) return;
      const ed = await h.send('editor', { show: true });
      assert.ok(ed.ok && ed.visible, ed.error);
      assert.ok((await h.send('editor', { show: false })).ok);
    });
  }

  await t.test('closing stdin quits cleanly', async () => {
    const exited = new Promise((r) => h.p.once('exit', r));
    h.p.stdin.end();
    assert.strictEqual(await Promise.race([exited, new Promise((r) => setTimeout(() => r('timeout'), 5000))]), 0);
  });
});
