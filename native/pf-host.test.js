// pf-host's JSON-lines protocol against its null device (no audio I/O, internal clock, test tones): part of npm test.
// Skipped when pf-host isn't built (npm run native:build); the plug-in parts are skipped when TONE3000 (or any other
// VST3 effect) isn't installed.
const nodeTest = require('node:test');
// npm test runs this file as three at once (pf-host.protocol|aux|console.test.js set PF_PART: the first test, the aux device's four, the rest):
// each test has its own pf-host process and temp folder, so they don't share anything but the CPU (busy() below loosens the aux bounds then).
const partOf = (name) => (/^pf-host protocol/.test(name) ? 'protocol' : /^aux device/.test(name) ? 'aux' : 'console');
// PF_PART=protocol alone is what native-mac.yml's information-only quarantine step runs (its one test loads PF_TEST_PLUGINS)
const PART = process.env.PF_PART;
if (PART && !['protocol', 'aux', 'console'].includes(PART)) throw new Error(`PF_PART=${PART}: not protocol, aux or console (a typo would run no test)`);
const test = (name, ...rest) => (!PART || PART === partOf(name) ? nodeTest(name, ...rest) : undefined);
const assert = require('node:assert');
const { spawn, execFileSync } = require('child_process');
const { existsSync, mkdtempSync, writeFileSync, readFileSync, rmSync, statSync } = require('fs');
const os = require('os');
// The null devices run on thread clocks: on macOS CI's VM, or any machine under load (the owner's Mac at load ≈ 9 with an
// e2e beside it), they wake late and the null main clock drops what it falls behind, so the aux tests' timing bounds loosen
// (a real device's callbacks don't depend on this); Windows idle measures well inside the tight ones. Busy: macOS CI, or
// the CPUs over half used since the test began (os.cpus: Windows has no load average).
const cpu = () => os.cpus().reduce((a, { times: t }) => ({ idle: a.idle + t.idle, all: a.all + t.user + t.nice + t.sys + t.idle + t.irq }), { idle: 0, all: 0 });
let cpu0 = cpu();
const loose = (t) => {
  const b = busy();
  if (b) t.diagnostic('busy: loosened bounds');
  return b;
}; // the tolerance a busy machine gets, said in the report
const busySince = () => {
  cpu0 = cpu();
};
const busy = () => {
  const c = cpu();
  return !!(process.env.CI && process.platform === 'darwin') || 1 - (c.idle - cpu0.idle) / (c.all - cpu0.all || 1) > 0.5;
};
const path = require('path');
const { wavHeader } = require('../desktop/export-file.ts');

const EXE = path.join(__dirname, 'engine/build/out/pf-host_artefacts/Release', process.platform === 'win32' ? 'pf-host.exe' : 'pf-host');
// CI's native jobs set PF_NATIVE_REQUIRED=1: there a missing pf-host is a failure, not a skip
if (process.env.PF_NATIVE_REQUIRED === '1' && !existsSync(EXE)) throw new Error(`pf-host not built: ${EXE}`);
const NATIVE = { skip: !existsSync(EXE) && 'pf-host not built (npm run native:build)' };
// a process's CPU time so far, in ms (centiseconds on macOS): what a render costs, not how long a loaded machine kept it waiting (#459)
const cpuMs = (pid) =>
  process.platform === 'win32'
    ? +execFileSync('powershell', ['-NoProfile', '-Command', `[int](Get-Process -Id ${pid}).TotalProcessorTime.TotalMilliseconds`])
    : Math.round(
        1000 *
          execFileSync('ps', ['-o', 'time=', '-p', String(pid)])
            .toString()
            .split(':')
            .reduce((a, x) => a * 60 + +x, 0)
      ); // [h:]m:ss.cc
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
// runs check (its asserts) until it passes, at most ms, then throws its last failure: what the engine does is waited for,
// not a fixed time (a loaded machine's late clocks and PCM backlog, #452), so a wrong level or a real stall still fails
const until = async (check, ms = 10000) => {
  for (const t0 = Date.now(); ; await sleep(50)) {
    try {
      return await check();
    } catch (e) {
      if (Date.now() - t0 > ms) throw e;
    }
  }
};

function start(...args) {
  // '--test': load {path} takes any file as the amp
  const p = spawn(EXE, args, { stdio: ['pipe', 'pipe', 'ignore', 'pipe'] }); // fd 3: replies and events
  const waiting = new Map(),
    events = [],
    eventWaiters = [];
  let id = 0,
    buf = '',
    pcm = [];
  p.stdout.on('data', (d) => pcm.push(d));
  p.stdio[3].on('data', (d) => {
    buf += d;
    for (let i; (i = buf.indexOf('\n')) >= 0; buf = buf.slice(i + 1)) {
      let m;
      try {
        m = JSON.parse(buf.slice(0, i));
      } catch {
        continue;
      }
      if (m.id && waiting.has(m.id)) {
        waiting.get(m.id)(m);
        waiting.delete(m.id);
      } else if (m.event) {
        events.push(m);
        eventWaiters.splice(0).forEach((f) => f());
      }
    }
  });
  const send = (cmd, args = {}) =>
    new Promise((resolve, reject) => {
      const n = ++id;
      waiting.set(n, resolve);
      p.stdin.write(JSON.stringify({ id: n, cmd, ...args }) + '\n');
      // the deadline catches a hung pf-host, not a slow one: a plug-in's load (add with a file, load) runs third-party code
      // that took over 15 s on a loaded machine (#459), so it gets 60
      setTimeout(() => reject(new Error(`no reply to ${cmd}`)), (cmd === 'add' && args.file) || cmd === 'load' ? 60000 : 15000);
    });
  const event = async (name) => {
    for (const t = Date.now(); Date.now() - t < 10000;) {
      const e = events.find((x) => x.event === name);
      if (e) {
        events.splice(events.indexOf(e), 1);
        return e;
      }
      await new Promise((r) => {
        eventWaiters.push(r);
        setTimeout(r, 200);
      });
    }
    throw new Error(`no ${name} event`);
  };
  const takePcm = () => {
    const b = Buffer.concat(pcm);
    pcm = [];
    return b;
  };
  const frames = () => pcm.reduce((n, b) => n + b.length, 0) / 16;
  // ms of PCM (as samples, not wall time: a loaded machine's null clock runs late), from now on
  const feed = async (ms) => {
    takePcm();
    await until(() => assert.ok(frames() >= ms * 48, `${frames()} frames of ${ms * 48}`), ms + 10000);
    return takePcm();
  };
  // a take under way until it holds ms of audio
  const rec = (ms) =>
    until(async () => {
      const { recorded } = await send('jam.state');
      assert.ok(recorded >= ms * 48, `${recorded} samples recorded of ${ms * 48}`);
    }, ms + 10000);
  // the next event after the one under way (older ones are dropped): it covers only what happened from now on
  const fresh = async (name) => {
    for (let i; (i = events.findIndex((x) => x.event === name)) >= 0;) events.splice(i, 1);
    await event(name);
    return event(name);
  };
  return { p, send, event, events, takePcm, frames, feed, rec, fresh };
}

// a channel of the float32 PCM (4 channels: bus 0 L R, bus 1 L R) as numbers, in 16-bit units (full scale 32768) so thresholds read as 16-bit
const side = (b, c) => Array.from({ length: Math.floor(b.length / 16) }, (_, i) => b.readFloatLE(i * 16 + c * 4) * 32768);
// its frequency, from rising zero crossings (the null device's inputs 1 and 2 are 110 and 220 Hz)
const hz = (x) => {
  let n = 0;
  for (let i = 1; i < x.length; i++) if (x[i - 1] < 0 && x[i] >= 0) n++;
  return Math.round((n * 48000) / x.length / 10) * 10;
};
// The dB a jam track's EQ gives at f Hz in Web Audio (renderer/rtc.js eqNodes): the W3C spec's biquad formulas at 48 kHz,
// shelves with slope 1, the peak Q 1, the high-pass Q -3.0103 dB (Butterworth)
function webEq({ low, mid, freq, high, hp }, f) {
  const w = (2 * Math.PI * f) / 48000;
  const mag = ([b0, b1, b2, a0, a1, a2]) => {
    const h = (x0, x1, x2) => Math.hypot(x0 + x1 * Math.cos(w) + x2 * Math.cos(2 * w), x1 * Math.sin(w) + x2 * Math.sin(2 * w));
    return h(b0, b1, b2) / h(a0, a1, a2);
  };
  const at = (f0) => [Math.cos((2 * Math.PI * f0) / 48000), Math.sin((2 * Math.PI * f0) / 48000)];
  const shelf = (f0, g, s) => {
    // s: 1 a low shelf, -1 a high shelf
    const A = 10 ** (g / 40),
      [c, sn] = at(f0),
      k = 2 * Math.sqrt(A) * (sn / 2) * Math.SQRT2;
    return [
      A * (A + 1 - s * (A - 1) * c + k),
      2 * s * A * (A - 1 - s * (A + 1) * c),
      A * (A + 1 - s * (A - 1) * c - k),
      A + 1 + s * (A - 1) * c + k,
      -2 * s * (A - 1 + s * (A + 1) * c),
      A + 1 + s * (A - 1) * c - k
    ];
  };
  const peak = (f0, g) => {
    const A = 10 ** (g / 40),
      [c, sn] = at(f0),
      a = sn / 2;
    return [1 + a * A, -2 * c, 1 - a * A, 1 + a / A, -2 * c, 1 - a / A];
  };
  const highpass = (f0) => {
    const [c, sn] = at(f0),
      a = sn / (2 * 10 ** (-3.0103 / 20));
    return [(1 + c) / 2, -(1 + c), (1 + c) / 2, 1 + a, -2 * c, 1 - a];
  };
  const bands = [shelf(120, low, 1), peak(freq, mid), shelf(6000, high, -1), ...(hp ? [highpass(hp)] : [])];
  return 20 * Math.log10(bands.reduce((v, x) => v * mag(x), 1));
}
// a mono 16-bit WAV at `rate` with a full-scale-ish click every `every` samples
function clickWav(file, rate, seconds, every) {
  const n = rate * seconds,
    b = Buffer.alloc(44 + n * 2);
  wavHeader(n * 2, 1, 16, rate).copy(b);
  for (let i = 0; i < n; i += every) b.writeInt16LE(29000, 44 + i * 2);
  writeFileSync(file, b);
}
// where the clicks land in a channel: local peaks well above the test tone (min 12000 in 16-bit, 0.35 in float)
const clicks = (x, min = 12000) => x.reduce((a, v, i) => (v > min && v >= (x[i - 1] ?? 0) && v > (x[i + 1] ?? 0) && (!a.length || i - a.at(-1) > 100) ? [...a, i] : a), []);
// a 32-bit float WAV (a take pf-host wrote) as one Float32Array per channel
function readWav(file) {
  const b = readFileSync(file);
  let ch = 0,
    bits = 0,
    data;
  for (let o = 12; o + 8 <= b.length; o += 8 + b.readUInt32LE(o + 4) + (b.readUInt32LE(o + 4) & 1)) {
    const id = b.toString('ascii', o, o + 4);
    if (id === 'fmt ') {
      ch = b.readUInt16LE(o + 10);
      bits = b.readUInt16LE(o + 22);
    }
    if (id === 'data') data = b.subarray(o + 8, o + 8 + b.readUInt32LE(o + 4));
  }
  assert.strictEqual(bits, 32, `${file}: a float WAV`);
  const frames = data.length / 4 / ch;
  return Array.from({ length: ch }, (_, c) => Float32Array.from({ length: frames }, (_, i) => data.readFloatLE((i * ch + c) * 4)));
}
// where sounds start after 2000 quiet samples (the metronome's clicks start at full level)
const onsets = (x, thr) => {
  const a = [];
  let quiet = Infinity;
  for (let i = 0; i < x.length; i++) {
    if (Math.abs(x[i]) > thr) {
      if (quiet > 2000) a.push(i);
      quiet = 0;
    } else quiet++;
  }
  return a;
};
// a take's clicks as timeline positions: file sample offset + k plays at start + k
// a take that isn't a loop take is one clip: its one pass
const one = (take) => {
  assert.strictEqual(take.passes.length, 1, JSON.stringify(take));
  return take.passes[0];
};
const takeClicks = (take, ch = 0) => {
  const c = one(take);
  return clicks(readWav(take.file)[ch], 0.35).map((k) => c.start + k - c.in);
};

test('pf-host protocol on the null device', NATIVE, async (t) => {
  const h = start('--test');
  t.after(() => h.p.kill());
  const ready = await h.event('ready');

  const list = await h.send('list');
  assert.ok(list.ok && list.types.some((x) => x.type === 'null'), 'null device listed');
  if (process.platform === 'win32') {
    // WASAPI, for devices with no ASIO driver (listed only: tests never open a real device)
    for (const type of ['Windows Audio', 'Windows Audio (Exclusive Mode)'])
      assert.ok(
        list.types.some((x) => x.type === type),
        `${type} listed`
      );
    const no = await h.send('open', { type: 'Windows Audio (Exclusive Mode)', device: 'No such mic', output: 'No such speakers' });
    assert.ok(!no.ok && /No such device/.test(no.error), no.error);
  }

  assert.strictEqual((await h.send('open', { type: 'null', rate: 44100 })).ok, false, 'only 48 kHz');
  const open = await h.send('open', { type: 'null', buffer: 64 });
  assert.ok(open.ok, open.error);
  assert.strictEqual(open.rate, 48000);
  assert.strictEqual(open.buffer, 64);
  assert.ok(open.roundTripMs > 0);
  assert.deepStrictEqual([open.inputNames.length, open.outputNames.length], [4, 4], 'the null device has 4 inputs and 4 outputs');

  await t.test('PCM flows: float32 4 channels (two stereo buses) 48 kHz, input 1 (110 Hz) on both sides of bus 0, bus 1 silent', async () => {
    const t0 = Date.now(),
      b = await h.feed(1000),
      ms = Date.now() - t0;
    const frames = b.length / 16;
    assert.ok(side(b, 2).every((v) => v === 0) && side(b, 3).every((v) => v === 0), 'no bus-1 strip: bus 1 is silence');
    assert.ok(frames > ms * 48 * 0.6 && frames < ms * 48 * 1.4, `${frames} frames in ${ms} ms`);
    assert.deepStrictEqual([hz(side(b, 0)), hz(side(b, 1))], [110, 110]);
    const stats = await h.event('stats');
    assert.ok(stats.callbacks > 500 && stats.open && stats.dropouts === 0, JSON.stringify(stats));
  });

  await t.test('routing: a mono input on both sides, a stereo pair kept stereo, monitoring on the chosen output pair', async () => {
    assert.ok((await h.send('route', { inputs: [1], outputs: [0] })).ok);
    // until: past what was already on its way under the old route (macOS CI's VM: ~25 ms of it, read 210 Hz)
    await until(async () => {
      const b = await h.feed(500);
      assert.deepStrictEqual([hz(side(b, 0)), hz(side(b, 1))], [220, 220], 'input 2 alone');
    });
    assert.ok((await h.send('route', { inputs: [0, 1], outputs: [2] })).ok);
    assert.ok((await h.send('monitor', { on: true })).ok);
    await until(async () => {
      const b = await h.feed(500);
      assert.deepStrictEqual([hz(side(b, 0)), hz(side(b, 1))], [110, 220], 'inputs 1 + 2 as a stereo pair');
    });
    const { outPeaks } = await h.fresh('stats');
    assert.ok(outPeaks[0] === 0 && outPeaks[1] === 0 && outPeaks[2] > 0.01 && outPeaks[3] > 0.01, `monitor on outputs 3 + 4 only: ${outPeaks}`);
    assert.ok((await h.send('monitor', { on: false })).ok);
    assert.strictEqual((await h.send('route', { inputs: [99] })).ok, false, 'no such channel');
    assert.ok((await h.send('route', { inputs: [0], outputs: [0] })).ok);
  });

  await t.test('monitor and bad input', async () => {
    const bad = await h.send('nope');
    assert.strictEqual(bad.ok, false);
    h.p.stdin.write('not json\n');
    assert.ok((await h.send('stats')).ok, 'still answering after a bad line');
  });

  await t.test('backing track: mixed into the feed, clicks exactly on time (48 kHz as is, 44.1 kHz resampled), never on the outputs while monitoring is off, transport', async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), 'pf-track-'));
    t.after(() => rmSync(dir, { recursive: true, force: true }));
    clickWav(path.join(dir, 'a.wav'), 48000, 3, 4800);
    clickWav(path.join(dir, 'b.wav'), 44100, 3, 4410);
    assert.strictEqual((await h.send('track', { load: path.join(dir, 'nope.wav') })).ok, false, 'a missing file is refused');
    for (const f of ['a.wav', 'b.wav']) {
      const loaded = await h.send('track', { load: path.join(dir, f), volume: 1, loop: true, seek: 0 });
      assert.ok(loaded.ok && loaded.name === f && Math.abs(loaded.dur - 3) < 0.01 && !loaded.playing, JSON.stringify(loaded));
      assert.ok((await h.send('track', { play: true })).ok);
      // until: a load while playing fades the old track's last block out, and its PCM may come after the reply
      await until(async () => {
        const b = await h.feed(1500);
        const at = clicks(side(b, 0));
        const gaps = at.slice(1).map((v, i) => v - at[i]);
        assert.ok(gaps.length >= 8 && gaps.every((g) => Math.abs(g - 4800) <= (f === 'a.wav' ? 0 : 1)), `${f}: clicks every 4800 samples in the feed: ${gaps}`);
        assert.deepStrictEqual(clicks(side(b, 1)), at, 'same on both sides');
      });
      const ev = await h.event('track');
      assert.ok(ev.playing && ev.pos > 0 && ev.loop && Math.abs(ev.syncMs - 128 / 48) < 0.01, JSON.stringify(ev));
      const { outPeaks } = await h.fresh('stats');
      assert.ok(
        outPeaks.every((x) => x === 0),
        `monitoring off: exact silence on every output: ${outPeaks}`
      );
    }
    const paused = await h.send('track', { play: false, seek: 2.5, loop: false });
    assert.ok(!paused.playing && Math.abs(paused.pos - 2.5) < 0.05 && !paused.loop, JSON.stringify(paused));
    // a skip counted in samples, not until(): a pause that kept playing would run out (0.5 s left, no loop) and pass
    await h.feed(200); // past what was already on its way
    assert.strictEqual(clicks(side(await h.feed(300), 0)).length, 0, 'paused: no track');
    await h.send('track', { play: true });
    await h.feed(800); // 0.5 s left: within 800 ms of audio, not whenever (a play from 0 would also stop, 3 s later)
    assert.strictEqual((await h.send('track', {})).playing, false, 'stops at the end without loop');
    assert.ok((await h.send('track', { unload: true })).ok);
    assert.strictEqual((await h.send('track', {})).ok, false, 'unloaded');
  });

  await t.test('backing track in sync for friends: the feed delays it by the round trip, so a player in time with it lines up exactly', async () => {
    // inputs 3 + 4 are outputs 1 + 2 back after in + out latency (128 samples): the "guitar" plays the track exactly as heard
    const dir = mkdtempSync(path.join(os.tmpdir(), 'pf-sync-'));
    t.after(() => rmSync(dir, { recursive: true, force: true }));
    clickWav(path.join(dir, 'c.wav'), 48000, 3, 4800);
    assert.ok((await h.send('route', { inputs: [2, 3], outputs: [0, 1] })).ok);
    assert.ok((await h.send('monitor', { on: true, guitar: false })).ok, 'track only: the guitar is not on the outputs (no loop)');
    assert.ok((await h.send('track', { load: path.join(dir, 'c.wav'), volume: 0.5, loop: true, seek: 0, play: true })).ok);
    await until(async () => {
      const x = side(await h.feed(1500), 0),
        at = clicks(x);
      const gaps = at.slice(1).map((v, i) => v - at[i]);
      assert.ok(gaps.length >= 8 && gaps.every((g) => g === 4800), `one click every 4800 samples, not two 128 apart: ${gaps}`);
      assert.ok(
        at.every((i) => x[i] > 27000),
        `each click is the track and the played-back track summed: ${at.map((i) => x[i])}`
      );
    });
    const stats = await h.fresh('stats');
    assert.strictEqual(stats.trackDelaySamples, 128, "delayed by the null device's in + out latency");
    assert.ok(stats.outPeaks[0] > 0.4 && stats.outPeaks[2] === 0, `the track on the monitor outputs, not delayed there: ${stats.outPeaks}`);
    await h.send('track', { unload: true });
    await h.send('monitor', { on: false });
    assert.ok((await h.send('route', { inputs: [0], outputs: [0, 1] })).ok);
  });

  // the timer's stats events from here on (each reads and resets the callback count: a stats command in between would cut one short),
  // waited for until there is one: they come every 20 ticks of a 50 ms JUCE timer, which a loaded machine (macOS CI) runs late,
  // so none may land inside a 1.5 s window; the first after it still counts the callbacks from before the window began
  const statsFrom = () => {
    const stats = () => h.events.filter((x) => x.event === 'stats');
    for (let i; (i = h.events.findIndex((x) => x.event === 'stats')) >= 0;) h.events.splice(i, 1);
    return async () => {
      for (const t = Date.now(); !stats().length && Date.now() - t < 10000;) await sleep(50);
      return stats();
    };
  };
  await t.test('backing track: a stalled disk (its reader asleep 500 ms) never stalls the callback: the block rate holds, the track plays on in time', async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), 'pf-stall-'));
    t.after(() => rmSync(dir, { recursive: true, force: true }));
    clickWav(path.join(dir, 's.wav'), 48000, 3, 4800);
    assert.ok((await h.send('track', { load: path.join(dir, 's.wav'), volume: 1, loop: true, seek: 0, play: true })).ok);
    await sleep(300);
    const u0 = (await h.fresh('stats')).trackUnderruns;
    const during = statsFrom();
    assert.ok((await h.send('trackStall', { ms: 500 })).ok);
    const t0 = Date.now(),
      b = await h.feed(1500),
      ms = Date.now() - t0;
    const frames = b.length / 16,
      at = clicks(side(b, 0)),
      gaps = at.slice(1).map((v, i) => v - at[i]);
    assert.ok(frames > ms * 48 * 0.9, `PCM kept flowing: ${frames} frames in ${ms} ms`);
    assert.ok(gaps.length >= 12 && gaps.every((g) => g === 4800), `the track played on in time: ${gaps}`);
    const st = await during();
    assert.ok(st.length && st.every((x) => x.callbacks > 600), `the block rate (750 a second at 64) held: ${st.map((x) => x.callbacks)}`);
    assert.strictEqual((await h.send('stats')).trackUnderruns, u0, 'the read-ahead covered the stall');
    assert.ok((await h.send('track', { unload: true })).ok);
  });

  await t.test('backing track: a stall past the read-ahead (4 s) is silence, counted, then the track comes back exactly in time (what it missed skipped)', async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), 'pf-stall4-'));
    t.after(() => rmSync(dir, { recursive: true, force: true }));
    clickWav(path.join(dir, 's.wav'), 48000, 3, 4800);
    assert.ok((await h.send('track', { load: path.join(dir, 's.wav'), volume: 1, loop: true, seek: 0, play: true })).ok);
    const u0 = (await h.fresh('stats')).trackUnderruns;
    assert.ok((await h.send('trackStall', { ms: 4000 })).ok);
    const t0 = Date.now(),
      b = await h.feed(6500),
      ms = Date.now() - t0;
    const frames = b.length / 16,
      at = clicks(side(b, 0)),
      gaps = at.slice(1).map((v, i) => v - at[i]),
      gap = Math.max(...gaps),
      k = gaps.indexOf(gap);
    assert.ok(frames > ms * 48 * 0.9, `the callback ran on: ${frames} frames in ${ms} ms`);
    assert.ok(gap >= 48000 && k >= 10 && gaps.length - k >= 10, `clicks, then silence once the ~2.7 s read-ahead ran out, then clicks again: ${gaps}`);
    assert.ok(
      at.every((p) => (p - at[0]) % 4800 === 0),
      `every click after the gap on the same grid as before it (nothing slipped): ${at}`
    );
    assert.ok((await h.send('stats')).trackUnderruns > u0, 'the underruns are counted');
    assert.ok((await h.send('track', { unload: true })).ok);
  });

  await t.test('call PCM: while nobody reads stdout, blocks are dropped and counted (pcmDropped), never waited for; it flows again after', async () => {
    const d0 = (await h.fresh('stats')).pcmDropped;
    const during = statsFrom();
    h.p.stdout.pause(); // the pipe fills, then pf-host's 1 s FIFO
    await sleep(1500);
    const ev = await during(),
      st = await h.send('stats'); // still not reading: the event covers the paused time
    h.p.stdout.resume();
    assert.ok(st.pcmDropped > d0, `dropped: ${d0} -> ${st.pcmDropped}`);
    assert.ok(ev.length && ev.every((x) => x.callbacks > 500), `the callbacks kept counting: ${ev.map((x) => x.callbacks)}`);
    await h.feed(300); // the backlog
    const b = await h.feed(500);
    assert.ok(b.length / 16 > 24000 * 0.6 && hz(side(b, 0)) === 110, `PCM flows again: ${b.length / 16} frames`);
  });

  await t.test('jam room: the timeline plays, and a take recorded to it lands sample-accurately (a take of a take too, a 44.1 kHz clip, punch in)', async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), 'pf-jam-'));
    t.after(() => rmSync(dir, { recursive: true, force: true }));
    const f = (n) => path.join(dir, n);
    clickWav(f('a.wav'), 48000, 3, 4800);
    clickWav(f('c.wav'), 44100, 3, 4410);
    const onA = (p) => (p - 2400) % 4800 === 0; // where a.wav's clicks are on the timeline
    // a take: armed, recorded from `pos` for `ms`, stopped
    const take = async (arm, pos, ms) => {
      assert.ok((await h.send('jam.arm', arm)).ok);
      assert.ok((await h.send('jam.seek', { pos })).ok);
      const rec = await h.send('jam.record', { on: true });
      assert.ok(rec.ok && rec.recording && rec.playing, JSON.stringify(rec));
      await h.rec(ms);
      const st = await h.send('jam.state'); // the page stops a take at the room's file cap from this (jam-play.js engState)
      assert.ok(st.recorded > 0 && st.recorded <= ms * 48 + 48000, `the take's samples so far: ${st.recorded}`);
      assert.ok((await h.send('jam.stop')).ok);
      const done = await h.event('take.done');
      t.diagnostic(`take ${path.basename(done.file)}: ${JSON.stringify(done.passes)}, underruns ${done.underruns}`);
      assert.strictEqual(done.dropped, 0, 'nothing dropped on the way to disk');
      return done;
    };

    assert.strictEqual((await h.send('jam.load', { tracks: [{ clips: [{ file: f('nope.wav'), start: 0 }] }] })).ok, false, 'a missing file is refused');
    assert.strictEqual((await h.send('jam.load', { tracks: [{ clips: [{ file: 'a.wav', start: 0 }] }] })).ok, false, 'a relative path is refused');
    clickWav(f('huge.wav'), 48000, 1, 4800);
    const huge = readFileSync(f('huge.wav'));
    huge.writeUInt32LE(0xffffffff, 24); // a header claiming 4 GHz: the resampler would take ~730 MB
    writeFileSync(f('huge.wav'), huge);
    assert.match((await h.send('jam.load', { tracks: [{ clips: [{ file: f('huge.wav'), start: 0 }] }] })).error, /unsupported file/, 'a rate past 768 kHz is refused');
    assert.strictEqual((await h.send('jam.record', { on: true })).ok, false, 'nothing armed');
    // track 1: a.wav from 2400 (a click every 4800); track 2: c.wav, 44.1 kHz, its first 0.1 s skipped, from 7000 (muted for now)
    const loaded = await h.send('jam.load', { tracks: [{ clips: [{ file: f('a.wav'), start: 2400 }] }, { mute: true, clips: [{ file: f('c.wav'), start: 7000, in: 4800 }] }] });
    assert.ok(loaded.ok && loaded.tracks === 2 && !loaded.playing, JSON.stringify(loaded));
    // the player plays exactly what they hear: the timeline on outputs 1 + 2 comes back on inputs 3 + 4 after 128 samples
    assert.ok((await h.send('route', { inputs: [2, 3], outputs: [0, 1] })).ok);
    assert.ok((await h.send('monitor', { on: true, guitar: false })).ok);

    const t1 = await take({ file: f('take1.wav') }, 24000, 1500); // FLAC: the multi-strip test
    assert.deepStrictEqual([one(t1).start, one(t1).in, t1.latencySamples], [24000 - 128, 0, 128], 'placed one round trip before where it was recorded');
    assert.ok(one(t1).length > 48000, JSON.stringify(t1));
    const hits = takeClicks(t1);
    assert.ok(hits.length >= 8 && hits.every(onA), `every click of the take on the timeline's: ${hits}`);
    assert.deepStrictEqual(takeClicks(t1, 1), hits, 'both sides');

    // another buffer size: another round trip (2 x 256), still in place
    assert.ok((await h.send('open', { type: 'null', buffer: 256 })).ok);
    assert.ok((await h.send('monitor', { on: true, guitar: false })).ok);
    const t2 = await take({ file: f('take2.wav') }, 48000, 1200);
    assert.deepStrictEqual([one(t2).start, t2.latencySamples], [48000 - 512, 512]);
    assert.ok(takeClicks(t2).length >= 6 && takeClicks(t2).every(onA), `at 256: ${takeClicks(t2)}`);

    // a MacBook's built-in mic and speakers (#534): CoreAudio's device latency, safety offset and stream latency as macOS
    // reports them (the mic's ~50 ms stream latency at 48 kHz), on top of the buffer JUCE's figure alone would count; the
    // loopback comes back after that real sum, and the take still lands exactly (Apple's formula: in 2518, out 862)
    const mac = { in: { device: 13, safety: 36, stream: 2405 }, out: { device: 60, safety: 48, stream: 690 } };
    const opened = await h.send('open', { type: 'null', buffer: 64, latency: mac });
    assert.deepStrictEqual([opened.inLatency, opened.outLatency], [13 + 36 + 2405 + 64, 60 + 48 + 690 + 64], 'each side: device + safety + stream + buffer');
    assert.strictEqual(opened.roundTripMs, (3380 * 1000) / 48000);
    assert.match((await h.send('open', { type: 'null', latency: { in: { stream: 1.5 } } })).error, /0-12000/, 'whole samples only');
    assert.ok((await h.send('open', { type: 'null', buffer: 64, latency: mac })).ok);
    assert.ok((await h.send('monitor', { on: true, guitar: false })).ok);
    const tm = await take({ file: f('take-mac.wav') }, 48000, 1200);
    assert.deepStrictEqual([one(tm).start, tm.latencySamples], [48000 - 3380, 3380]);
    assert.ok(takeClicks(tm).length >= 6 && takeClicks(tm).every(onA), `the mac's latencies: ${takeClicks(tm)}`);
    assert.ok((await h.send('open', { type: 'null', buffer: 64 })).ok);
    assert.ok((await h.send('monitor', { on: true, guitar: false })).ok);

    // the 44.1 kHz clip, resampled; recorded from 0, so the take's first 128 samples (before the timeline) are skipped
    assert.ok((await h.send('jam.mix', { track: 0, mute: true })).ok && (await h.send('jam.mix', { track: 1, mute: false })).ok);
    const t3 = await take({ file: f('take3.wav') }, 0, 1200);
    assert.deepStrictEqual([one(t3).start, one(t3).in], [0, 128]);
    const errs = takeClicks(t3).map((p) => p - (7000 + 4800 * Math.round((p - 7000) / 4800)));
    t.diagnostic(`44.1 kHz clip, click errors in samples: ${errs}`);
    assert.ok(errs.length >= 6 && errs.every((e) => Math.abs(e) <= 2), `${errs}`);

    // the take as a clip of a new timeline, recorded over again: its clicks still on a.wav's (no drift over generations)
    assert.ok((await h.send('jam.load', { tracks: [{ clips: [{ file: t1.file, start: one(t1).start, in: one(t1).in }] }] })).ok, 'the FLAC take loads');
    const t4 = await take({ file: f('take4.wav') }, 30000, 1000);
    assert.ok(takeClicks(t4).length >= 6 && takeClicks(t4).every(onA), `a take of the take: ${takeClicks(t4)}`);

    // punch in and out while playing; the timeline is locked while recording
    assert.ok((await h.send('jam.seek', { pos: 30000 })).ok && (await h.send('jam.play')).ok);
    assert.ok((await h.send('jam.arm', { file: f('take5.wav') })).ok);
    await until(async () => assert.ok((await h.send('jam.state')).pos >= 30000 + 300 * 48, 'played 300 ms'));
    assert.ok((await h.send('jam.record', { on: true })).ok);
    assert.strictEqual((await h.send('jam.seek', { pos: 0 })).ok, false, 'no seeking while recording');
    assert.strictEqual((await h.send('jam.load', { tracks: [] })).ok, false, 'no new timeline while recording');
    await h.rec(800);
    const out = await h.send('jam.record', { on: false });
    assert.ok(out.ok && out.playing && !out.recording, JSON.stringify(out));
    const t5 = await h.event('take.done');
    assert.ok(one(t5).start > 30000 && takeClicks(t5).length >= 4 && takeClicks(t5).every(onA), `punched in: ${one(t5).start}: ${takeClicks(t5)}`);
    assert.ok((await h.send('jam.stop')).ok);

    // loop, mixer, disarm
    assert.ok((await h.send('jam.loop', { start: 24000, end: 33600 })).ok);
    assert.strictEqual((await h.send('jam.loop', { start: 0, end: 100 })).ok, false, 'a loop under 0.1 s');
    assert.ok((await h.send('jam.arm', { file: f('take6.wav') })).ok && existsSync(f('take6.wav')));
    assert.ok((await h.send('jam.seek', { pos: 24000 })).ok && (await h.send('jam.play')).ok);
    await sleep(500);
    const ev = await h.fresh('jam');
    assert.ok(ev.playing && ev.pos >= 24000 && ev.pos < 33600 && ev.loop.end === 33600, `wraps at the loop's end: ${JSON.stringify(ev)}`);
    const looped = clicks(side(await h.feed(600), 0));
    assert.ok(looped.length >= 4 && looped.slice(1).every((v, i) => v - looped[i] === 4800), `one click every 4800 samples, across the loop seam too: ${looped}`);
    assert.strictEqual((await h.send('jam.mix', { track: 3 })).ok, false, 'no such track');
    assert.ok((await h.send('jam.arm', { file: null })).ok && !existsSync(f('take6.wav')), 'disarmed: the empty file goes');
    assert.ok((await h.send('jam.loop', {})).ok && (await h.send('jam.stop')).ok && (await h.send('jam.load', { tracks: [] })).ok);
    await h.send('monitor', { on: false });
    assert.ok((await h.send('route', { inputs: [0], outputs: [0, 1] })).ok);
  });

  await t.test('jam room: loop recording: one file, a pass per loop, each placed with 0 samples of error (also across the wrap)', async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), 'pf-loop-'));
    t.after(() => rmSync(dir, { recursive: true, force: true }));
    const f = (n) => path.join(dir, n);
    clickWav(f('a.wav'), 48000, 3, 4800);
    assert.ok((await h.send('jam.load', { tracks: [{ clips: [{ file: f('a.wav'), start: 2400 }] }] })).ok); // clicks at 2400 + 4800m
    assert.ok((await h.send('route', { inputs: [2, 3], outputs: [0, 1] })).ok);
    assert.ok((await h.send('monitor', { on: true, guitar: false })).ok);
    // a click 64 samples after the loop's start and one 32 before its end: both inside the round trip (128), so each
    // comes back after the wrap and must still belong to its own pass
    const loop = { start: 26400 - 64, end: 40800 + 32 },
      len = loop.end - loop.start,
      inLoop = [26400, 31200, 36000, 40800];
    assert.ok((await h.send('jam.loop', loop)).ok);
    assert.ok((await h.send('jam.arm', { file: f('loop.wav') })).ok);
    assert.ok((await h.send('jam.seek', { pos: loop.start })).ok);
    const rec = await h.send('jam.record', { on: true });
    assert.ok(rec.ok && rec.recording && rec.loop, JSON.stringify(rec));
    assert.strictEqual((await h.send('jam.loop', {})).ok, false, 'the loop is locked while recording');
    await h.rec(1700);
    assert.ok((await h.send('jam.stop')).ok);
    const done = await h.event('take.done');
    t.diagnostic(`loop take: ${JSON.stringify(done.passes)}`);
    assert.strictEqual(done.dropped, 0);
    const { passes } = done,
      x = readWav(done.file)[0];
    assert.ok(passes.length >= 4, `${passes.length} passes`);
    assert.deepStrictEqual(passes[0], { in: 128, start: loop.start, length: len }, 'from the loop start: a full first pass, the round trip skipped');
    passes.forEach((p, i) => {
      if (i) assert.strictEqual(p.in, passes[i - 1].in + passes[i - 1].length, 'passes follow each other in the file');
      assert.strictEqual(p.start, loop.start);
      assert.ok(i < passes.length - 1 ? p.length === len : p.length >= 12000 && p.length <= len, `pass ${i}: ${p.length}`);
      const hits = clicks(x.subarray(p.in, p.in + p.length), 0.35).map((k) => p.start + k);
      if (p.length === len) assert.deepStrictEqual(hits, inLoop, `pass ${i}: every click in place`);
      else assert.deepStrictEqual(hits, inLoop.slice(0, hits.length), `last pass ${i}: its clicks in place`);
    });
    assert.ok((await h.send('jam.loop', {})).ok && (await h.send('jam.load', { tracks: [] })).ok);
  });

  await t.test('metronome: a click on each beat on the monitor outputs only (accent on beat 1), exact across loop wraps; never in the call or a take', async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), 'pf-click-'));
    t.after(() => rmSync(dir, { recursive: true, force: true }));
    const f = (n) => path.join(dir, n);
    for (const bad of [
      { bpm: 19 },
      { bpm: 301 },
      { bpm: '120' },
      { beats: 0 },
      { beats: 13 },
      { beats: 2.5 },
      { level: 1.5 },
      { level: -0.1 },
      { countIn: 3 },
      { countIn: 1.5 },
      { click: 'yes' },
      { bpm: 100, beats: 0 }
    ])
      assert.strictEqual((await h.send('jam.tempo', bad)).ok, false, `refused: ${JSON.stringify(bad)}`);
    assert.deepStrictEqual((await h.send('jam.state')).tempo, { bpm: 120, beats: 4, click: false, level: 0.5, countIn: 0 }, 'the defaults, unchanged by the refusals');
    const tempo = await h.send('jam.tempo', { bpm: 120, beats: 4, click: true, level: 0.75 });
    assert.deepStrictEqual(tempo.tempo, { bpm: 120, beats: 4, click: true, level: 0.75, countIn: 0 });
    // the player's input is the monitor output coming back: a take of it shows where on the timeline the click sounded
    assert.ok((await h.send('jam.load', { tracks: [] })).ok);
    assert.ok((await h.send('route', { inputs: [2, 3], outputs: [0, 1] })).ok);
    assert.ok((await h.send('monitor', { on: true, guitar: false })).ok);
    const heard = (take, x, from = 0, to = x.length) => onsets(x.subarray(from, to), 0.2).map((k) => ({ at: one(take).start + from + k - one(take).in, v: x[from + k] }));
    const level = ({ at, v }) => Math.abs(v - ((at / 24000) % 4 === 0 ? 0.75 : 0.45)) < 1e-3; // beat 1: full level, the rest 0.6x

    assert.ok((await h.send('jam.arm', { file: f('m1.wav') })).ok);
    assert.ok((await h.send('jam.seek', { pos: 30000 })).ok);
    assert.ok((await h.send('jam.record', { on: true })).ok);
    await h.rec(2700);
    assert.ok((await h.send('jam.stop')).ok);
    const m1 = await h.event('take.done');
    const beats = heard(m1, readWav(m1.file)[0]);
    t.diagnostic(`clicks: ${beats.map((b) => `${b.at}:${b.v.toFixed(2)}`)}`);
    assert.ok(beats.length >= 4 && beats.every((b) => b.at % 24000 === 0), `on the beat, to the sample: ${beats.map((b) => b.at)}`);
    assert.ok(beats.some((b) => (b.at / 24000) % 4 === 0) && beats.every(level), 'beat 1 accented');

    // in a loop: the same clicks in every pass (the grid comes from the playhead, not a count)
    assert.ok((await h.send('jam.loop', { start: 94000, end: 130000 })).ok);
    assert.ok((await h.send('jam.arm', { file: f('m2.wav') })).ok);
    assert.ok((await h.send('jam.seek', { pos: 94000 })).ok);
    assert.ok((await h.send('jam.record', { on: true })).ok);
    await h.rec(2600);
    assert.ok((await h.send('jam.stop')).ok);
    const m2 = await h.event('take.done'),
      x2 = readWav(m2.file)[0];
    assert.ok(m2.passes.filter((p) => p.length === 36000).length >= 3, JSON.stringify(m2.passes));
    for (const p of m2.passes) {
      const hits = onsets(x2.subarray(p.in, p.in + p.length), 0.2).map((k) => ({ at: p.start + k, v: x2[p.in + k] }));
      assert.deepStrictEqual(
        hits.map((b) => b.at),
        [96000, 120000].slice(0, hits.length),
        `pass at ${p.in}`
      );
      assert.ok(hits.length === (p.length === 36000 ? 2 : hits.length) && hits.every(level), `pass at ${p.in}: ${JSON.stringify(hits)}`);
    }
    assert.ok((await h.send('jam.loop', {})).ok);

    // the guitar alone (no loopback): no click in the call's PCM or in the take, but on the monitor outputs
    assert.ok((await h.send('route', { inputs: [0], outputs: [0, 1] })).ok);
    assert.ok((await h.send('monitor', { on: true })).ok);
    assert.ok((await h.send('jam.arm', { file: f('m3.wav') })).ok);
    assert.ok((await h.send('jam.seek', { pos: 0 })).ok && (await h.send('jam.record', { on: true })).ok);
    const pcm = await h.feed(1500);
    const { outPeaks } = await h.fresh('stats');
    assert.ok((await h.send('jam.stop')).ok);
    const m3 = await h.event('take.done');
    const peak = (x) => x.reduce((m, v) => Math.max(m, Math.abs(v)), 0);
    assert.ok(peak(side(pcm, 0)) < 3000 && peak(side(pcm, 1)) < 3000, `the call: only the 0.05 test tone: ${peak(side(pcm, 0))}`);
    assert.ok(peak(readWav(m3.file)[0]) < 0.1, 'the take: only the test tone');
    assert.ok(outPeaks[0] > 0.4 && outPeaks[1] > 0.4, `the click on the monitor outputs: ${outPeaks}`);
    // monitoring off: the click is off too
    assert.ok((await h.send('monitor', { on: false })).ok && (await h.send('jam.play')).ok);
    const off = await h.fresh('stats');
    assert.ok(
      off.outPeaks.every((x) => x === 0),
      `monitor off: exact silence: ${off.outPeaks}`
    );
    assert.ok((await h.send('jam.stop')).ok);
  });

  await t.test('count-in: countIn bars of clicks before the record point (click off or not), then recording exactly there', async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), 'pf-count-'));
    t.after(() => rmSync(dir, { recursive: true, force: true }));
    const f = (n) => path.join(dir, n);
    clickWav(f('a.wav'), 48000, 3, 4800);
    const P = 108000,
      L = 2 * 3 * (60 / 240) * 48000; // 3 bars of 3/4 at 240 bpm; 2 bars of count-in: 72000 samples
    assert.ok((await h.send('jam.load', { tracks: [{ clips: [{ file: f('a.wav'), start: P }] }] })).ok); // clicks at P + 4800m
    assert.ok((await h.send('jam.tempo', { bpm: 240, beats: 3, click: false, level: 0.75, countIn: 2 })).ok);
    assert.ok((await h.send('route', { inputs: [2, 3], outputs: [0, 1] })).ok);
    assert.ok((await h.send('monitor', { on: true, guitar: false })).ok);

    // jam.play counts in too; stopped during the count-in, the playhead goes back to where it was
    assert.ok((await h.send('jam.seek', { pos: P })).ok);
    const play = await h.send('jam.play');
    assert.ok(play.playing && play.counting && play.pos >= P - L && play.pos < P, JSON.stringify(play));
    assert.ok((await h.send('jam.stop')).ok);
    const stopped = await h.send('jam.state');
    assert.ok(stopped.pos === P && !stopped.counting && !stopped.playing, JSON.stringify(stopped));

    assert.ok((await h.send('jam.arm', { file: f('c1.wav') })).ok);
    await sleep(100);
    h.takePcm();
    const rec = await h.send('jam.record', { on: true });
    assert.ok(rec.recording && rec.counting && rec.pos >= P - L && rec.pos < P, JSON.stringify(rec));
    await h.rec(1100); // after the count-in (1.5 s)
    await until(() => assert.ok(h.frames() >= L + 1100 * 48, "the call's PCM of the count-in and the take"));
    const pcm = h.takePcm();
    assert.ok((await h.send('jam.stop')).ok);
    const done = await h.event('take.done');
    assert.deepStrictEqual([one(done).start, one(done).in], [P - 128, 0], 'placed as without a count-in');
    const hits = takeClicks(done);
    assert.ok(hits[0] === P && hits.length >= 6 && hits.every((p) => (p - P) % 4800 === 0), `recording began at the record point: ${hits}`);
    // the call (the loopback carries the monitor): the count-in's clicks, then the timeline's first click at the record point
    const x = side(pcm, 0),
      on = onsets(x, 0.2 * 32768);
    t.diagnostic(`call onsets: ${on.slice(0, 8).map((i, k) => (k ? i - on[0] : 0))}`);
    assert.deepStrictEqual(
      on.slice(0, 7).map((i) => i - on[0]),
      [0, 1, 2, 3, 4, 5, 6].map((k) => k * 12000),
      'six beats of count-in, then the record point'
    );
    assert.strictEqual(on[6] - on[0], L, 'the count-in is countIn x beats x 60/bpm x 48000 samples');
    assert.ok(x[on[0]] > 24000 && x[on[3]] > 24000 && [1, 2, 4, 5].every((k) => x[on[k]] < 16000), `accent on each bar's first beat: ${on.slice(0, 6).map((i) => x[i])}`);

    // a new loop or timeline during a count-in: back at the record point, never left in the pre-roll
    assert.ok((await h.send('jam.seek', { pos: P })).ok && (await h.send('jam.play')).counting);
    const looped = await h.send('jam.loop', { start: P, end: P + 96000 });
    assert.ok(looped.ok && !looped.counting && looped.pos >= P && looped.pos < P + 96000, JSON.stringify(looped));
    assert.ok((await h.send('jam.stop')).ok && (await h.send('jam.loop', {})).ok);
    assert.ok((await h.send('jam.seek', { pos: P })).ok && (await h.send('jam.play')).counting);
    const loaded = await h.send('jam.load', { tracks: [] });
    assert.ok(loaded.ok && !loaded.counting && !loaded.playing && loaded.pos === P, JSON.stringify(loaded));

    assert.ok((await h.send('jam.tempo', { countIn: 0, click: false })).ok && (await h.send('jam.load', { tracks: [] })).ok);
    await h.send('monitor', { on: false });
    assert.ok((await h.send('route', { inputs: [0], outputs: [0, 1] })).ok);
  });

  await t.test("jam room: a clip's gain and linear fades, to the sample (and nothing outside the clip); bad values refused", async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), 'pf-fade-'));
    t.after(() => rmSync(dir, { recursive: true, force: true }));
    const f = (n) => path.join(dir, n);
    // a mono 16-bit WAV of 0.5 (16384) throughout
    const n = 48000,
      b = Buffer.alloc(44 + n * 2);
    wavHeader(n * 2, 1, 16, 48000).copy(b);
    for (let i = 0; i < n; i++) b.writeInt16LE(16384, 44 + i * 2);
    writeFileSync(f('dc.wav'), b);
    const clip = (c) => ({ tracks: [{ clips: [{ file: f('dc.wav'), start: 0, length: 4800, ...c }] }] });
    for (const bad of [{ gain: -0.1 }, { gain: 4.5 }, { gain: '1' }, { fadeIn: -1 }, { fadeIn: 1.5 }, { fadeOut: 'x' }, { fadeIn: 3000, fadeOut: 1801 }, { length: undefined, fadeIn: 48001 }])
      assert.strictEqual((await h.send('jam.load', clip(bad))).ok, false, `refused: ${JSON.stringify(bad)}`);
    assert.ok((await h.send('jam.load', clip({ fadeIn: 3000, fadeOut: 1800, gain: 4 }))).ok, 'fades filling the clip, gain 4');
    // A: gain 0.5, 64 samples in, 128 out; B: gain 1.5 from its file's sample 1000; C: neither (unity); D: its last 100
    // samples asked for 4800 (cut at the file's end); E, F: at and past the file's end (nothing to play, the song still loads)
    const A = { start: 24000, in: 0, length: 4800, gain: 0.5, fadeIn: 64, fadeOut: 128 },
      B = { start: 33600, in: 1000, length: 2400, gain: 1.5 },
      C = { start: 40000, in: 0, length: 960 };
    const D = { start: 42000, in: 47900, length: 4800 },
      E = { start: 0, in: 48000, length: 100 },
      F = { start: 0, in: 60000 };
    const song = await h.send('jam.load', { tracks: [{ clips: [A, B, C, D, E, F].map((c) => ({ file: f('dc.wav'), ...c })) }] });
    assert.ok(song.ok && song.tracks === 1, `clips past the file's end don't break the load: ${JSON.stringify(song)}`);
    assert.ok((await h.send('jam.tempo', { countIn: 0, click: false })).ok);
    assert.ok((await h.send('route', { inputs: [2, 3], outputs: [0, 1] })).ok);
    assert.ok((await h.send('monitor', { on: true, guitar: false })).ok);
    assert.ok((await h.send('jam.arm', { file: f('g.wav') })).ok && (await h.send('jam.seek', { pos: 0 })).ok && (await h.send('jam.record', { on: true })).ok);
    await h.rec(1400);
    assert.ok((await h.send('jam.stop')).ok);
    const g = await h.event('take.done'),
      take = readWav(g.file),
      { start, in: at } = one(g);
    const want = (p) =>
      [A, B, C, { ...D, length: 100 }].reduce((v, c) => {
        const u = p - c.start,
          r = c.start + c.length - p,
          gain = c.gain ?? 1;
        return u < 0 || r <= 0 ? v : v + 0.5 * gain * (u < (c.fadeIn ?? 0) ? u / c.fadeIn : 1) * (r < (c.fadeOut ?? 0) ? r / c.fadeOut : 1);
      }, 0);
    const end = D.start + 300;
    assert.ok(start + take[0].length - at > end, `the take reaches past the last clip: ${JSON.stringify(g.passes)}`);
    for (const ch of [0, 1]) {
      const off = [];
      for (let p = Math.max(start, 20000); p < end; p++) if (take[ch][p - start + at] !== want(p)) off.push(`${p}: ${take[ch][p - start + at]} not ${want(p)}`);
      assert.deepStrictEqual(off.slice(0, 5), [], `channel ${ch}: every sample exact (${off.length} off)`);
    }
    assert.deepStrictEqual(
      [want(24000), want(24032), want(24064), want(28800 - 64), want(28799), want(28800), want(34000), want(40500), want(42099), want(42100)],
      [0, 0.125, 0.25, 0.125, 0.25 / 128, 0, 0.75, 0.5, 0.5, 0],
      'the numbers checked'
    );
    assert.ok((await h.send('jam.load', { tracks: [] })).ok);
    await h.send('monitor', { on: false });
    assert.ok((await h.send('route', { inputs: [0], outputs: [0, 1] })).ok);
  });

  await t.test("jam room: a track's EQ sounds as the web app's (Web Audio's filters, within 0.5 dB), live through jam.mix; flat again is flat; bad ones refused", async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), 'pf-eq-'));
    t.after(() => rmSync(dir, { recursive: true, force: true }));
    const file = path.join(dir, 'tones.wav'),
      HZ = [60, 300, 1000, 3000, 10000],
      n = 96000;
    // a mono 16-bit WAV of five sines, 0.06 each, for 2 s: whole cycles, so a 2 s loop is seamless
    const b = Buffer.alloc(44 + n * 2);
    wavHeader(n * 2, 1, 16, 48000).copy(b);
    for (let i = 0; i < n; i++) b.writeInt16LE(Math.round(0.06 * 32767 * HZ.reduce((v, f) => v + Math.sin((2 * Math.PI * f * i) / 48000), 0)), 44 + i * 2);
    writeFileSync(file, b);
    const EQ = { low: 6, mid: -6, freq: 3000, high: 4.5, hp: 80 };
    const song = (eq) => ({ tracks: [{ ...(eq !== undefined && { eq }), clips: [{ file, start: 0 }] }] });
    for (const bad of [{ ...EQ, low: 13 }, { ...EQ, freq: 20 }, { ...EQ, hp: 100 }, { ...EQ, mid: 'x' }, { low: 1 }, 'flat'])
      assert.strictEqual((await h.send('jam.load', song(bad))).ok, false, `refused: ${JSON.stringify(bad)}`);
    assert.ok((await h.send('jam.load', song())).ok && (await h.send('jam.loop', { start: 0, end: n })).ok);
    assert.ok((await h.send('mix', { mute: true })).ok, 'the strip silent: the call carries only the track bus');
    assert.ok((await h.send('jam.seek', { pos: 0 })).ok && (await h.send('jam.play')).ok);
    // each tone's level in dB (Goertzel over 0.5 s: whole cycles of each), past what was already on its way and the 20 ms glide
    const levels = async () => {
      await h.feed(300);
      const x = side(await h.feed(500), 0).slice(0, 24000);
      return HZ.map((f) => {
        let re = 0,
          im = 0;
        x.forEach((v, i) => {
          re += v * Math.cos((2 * Math.PI * f * i) / 48000);
          im -= v * Math.sin((2 * Math.PI * f * i) / 48000);
        });
        return 20 * Math.log10(Math.hypot(re, im));
      });
    };
    const flat = await levels();
    assert.ok((await h.send('jam.mix', { track: 0, eq: EQ })).ok);
    const shaped = (await levels()).map((v, k) => +(v - flat[k]).toFixed(2)),
      want = HZ.map((f) => +webEq(EQ, f).toFixed(2));
    t.diagnostic(`EQ at ${HZ} Hz: pf-host ${shaped} dB, Web Audio ${want} dB`);
    assert.ok(
      shaped.every((v, k) => Math.abs(v - want[k]) < 0.5),
      `within 0.5 dB of Web Audio's: ${shaped} vs ${want}`
    );
    assert.ok((await h.send('jam.mix', { track: 0, eq: { low: 0, mid: 0, freq: 1000, high: 0, hp: 0 } })).ok);
    const back = (await levels()).map((v, k) => v - flat[k]);
    assert.ok(
      back.every((v) => Math.abs(v) < 0.1),
      `flat again: ${back}`
    );
    assert.ok((await h.send('jam.stop')).ok && (await h.send('jam.loop', {})).ok && (await h.send('jam.load', { tracks: [] })).ok);
    assert.ok((await h.send('mix', { mute: false })).ok);
  });

  await t.test('jam room: arm never touches an existing file; adjust shifts placement exactly; a mono route still records stereo; bad commands refused', async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), 'pf-arm-'));
    t.after(() => rmSync(dir, { recursive: true, force: true }));
    const f = (n) => path.join(dir, n);
    clickWav(f('a.wav'), 48000, 3, 4800);
    const onA = (p) => (p - 2400) % 4800 === 0;
    writeFileSync(f('mine.wav'), 'mine');
    writeFileSync(f('x.flac.wav'), 'mine');
    writeFileSync(f('y.part.flac'), 'mine'); // where a FLAC take is written live
    for (const arm of [{ file: f('mine.wav') }, { file: f('x.flac') }, { file: f('y.flac') }]) assert.strictEqual((await h.send('jam.arm', arm)).ok, false, `refused: ${JSON.stringify(arm)}`);
    assert.ok(['mine.wav', 'x.flac.wav', 'y.part.flac'].every((n) => readFileSync(f(n), 'utf8') === 'mine') && !existsSync(f('y.flac.wav')), 'existing files untouched');
    for (const adjust of [48001, -48001, 1.5, '5', true]) assert.strictEqual((await h.send('jam.arm', { file: f('adj.wav'), adjust })).ok, false, `adjust ${adjust} refused`);

    // adjust: added to the compensation, so placement moves by exactly that many samples
    assert.ok((await h.send('jam.load', { tracks: [{ clips: [{ file: f('a.wav'), start: 2400 }] }] })).ok);
    assert.ok((await h.send('route', { inputs: [2, 3], outputs: [0, 1] })).ok);
    assert.ok((await h.send('monitor', { on: true, guitar: false })).ok);
    const take = async (arm) => {
      assert.ok((await h.send('jam.arm', arm)).ok);
      assert.ok((await h.send('jam.seek', { pos: 24000 })).ok && (await h.send('jam.record', { on: true })).ok);
      await h.rec(700);
      assert.ok((await h.send('jam.stop')).ok);
      return h.event('take.done');
    };
    for (const adjust of [100, -50]) {
      const a = await take({ file: f(`adj${adjust}.wav`), adjust });
      assert.deepStrictEqual([one(a).start, a.latencySamples], [24000 - 128 - adjust, 128 + adjust]);
      const hits = takeClicks(a);
      assert.ok(hits.length >= 4 && hits.every((p) => onA(p + adjust)), `adjust ${adjust}: every click moved by exactly that: ${hits}`);
    }

    // one input routed: the take is still stereo, the click on both sides
    assert.ok((await h.send('route', { inputs: [2], outputs: [0, 1] })).ok);
    const m = await take({ file: f('m.wav') });
    assert.ok(takeClicks(m).length >= 4 && takeClicks(m).every(onA) && takeClicks(m, 1).join() === takeClicks(m).join(), `${takeClicks(m)}`);
    assert.strictEqual(readWav(m.file).length, 2, 'the processed take stays stereo');

    for (const [cmd, args] of [
      ['jam.load', { tracks: [1, null, { clips: [null, 5] }] }],
      ['jam.load', { tracks: [1] }],
      ['jam.load', { tracks: [null] }],
      ['jam.load', { tracks: [{ clips: [null] }] }],
      ['jam.load', { tracks: [{ clips: [5] }] }],
      ['jam.load', { tracks: [{ clips: 'x' }] }],
      ['jam.load', { tracks: 'x' }],
      ['jam.load', {}],
      ['jam.load', { tracks: [{ clips: [{ file: f('a.wav'), start: '0' }] }] }],
      ['jam.load', { tracks: [{ clips: [{ file: f('a.wav'), start: 0, length: 'all' }] }] }],
      ['jam.load', { tracks: [{ clips: [{ file: f('a.wav'), start: 0, in: [] }] }] }],
      ['jam.seek', { pos: '5' }],
      ['jam.seek', { pos: null }],
      ['jam.seek', {}],
      ['jam.seek', { pos: -1 }],
      ['jam.seek', { pos: {} }],
      ['jam.loop', { start: 'a', end: 96000 }],
      ['jam.loop', { start: 0, end: '96000' }],
      ['jam.mix', { track: '0', gain: 1 }],
      ['jam.mix', {}],
      ['jam.mix', { track: 99 }],
      ['jam.arm', { file: 5 }],
      ['jam.arm', { file: 'rel.wav' }],
      ['jam.arm', { file: f('a.mp3') }]
    ])
      assert.strictEqual((await h.send(cmd, args)).ok, false, `refused: ${cmd} ${JSON.stringify(args)}`);
    assert.ok((await h.send('jam.state')).tracks === 1, 'the timeline unchanged');
    assert.ok((await h.send('stats')).ok, 'still answering');
    assert.ok((await h.send('jam.load', { tracks: [] })).ok);
    await h.send('monitor', { on: false });
    assert.ok((await h.send('route', { inputs: [0], outputs: [0, 1] })).ok);
  });

  await t.test('jam room: closing the device mid-take keeps the take so far', async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), 'pf-close-'));
    t.after(() => rmSync(dir, { recursive: true, force: true }));
    const file = path.join(dir, 'close.flac');
    assert.ok((await h.send('jam.arm', { file })).ok);
    assert.ok((await h.send('jam.seek', { pos: 0 })).ok && (await h.send('jam.record', { on: true })).ok);
    await h.rec(1000);
    assert.ok((await h.send('close')).ok);
    const done = await h.event('take.done');
    assert.ok(done.file === file && existsSync(file) && !existsSync(file + '.wav') && one(done).length > 24000, JSON.stringify(done));
    assert.ok((await h.send('jam.load', { tracks: [] })).ok, 'the timeline unlocked');
    assert.ok((await h.send('open', { type: 'null', buffer: 64 })).ok);
  });

  const amp = !!ready.plugin && (await h.send('load'));
  await t.test('TONE3000 plug-in: load, state round trip, amp off', { skip: !ready.plugin && 'TONE3000 not installed' }, async () => {
    assert.ok(amp.ok, amp.error);
    assert.strictEqual(amp.name, 'TONE3000');
    assert.strictEqual(amp.slot, 0);
    const a = await h.send('getState');
    assert.ok(a.ok && a.state.length > 10);
    assert.ok((await h.send('setState', { state: a.state })).ok);
    const b = await h.send('getState', { slot: 0 });
    assert.strictEqual(b.state, a.state);
    assert.strictEqual((await h.send('setState', { state: '***' })).ok, false, 'bad base64 refused');
    assert.ok((await h.feed(500)).length > 48000 * 16 * 0.3, 'PCM keeps flowing through the plug-in');
    assert.ok((await h.send('amp', { on: false })).ok);
    assert.strictEqual((await h.send('rack')).ampOn, false);
    assert.strictEqual(hz(side(await h.feed(500), 0)), 110, 'amp off: the dry input again');
    // a bigger buffer while the amp is off (it used to keep its 64-frame buffers: heap corruption, pf-host crashed at quit)
    assert.ok((await h.send('open', { type: 'null', buffer: 256 })).ok);
    assert.ok((await h.send('amp', { on: true })).ok);
    assert.ok((await h.feed(500)).length > 48000 * 16 * 0.3, 'PCM flows through the amp at 256');
    assert.ok((await h.send('open', { type: 'null', buffer: 64 })).ok);
  });

  // pf-host --scan, as native-host.ts runs it: its own process
  const scanned = execFileSync(EXE, ['--scan'], { timeout: 60000 })
    .toString()
    .trim()
    .split('\n')
    .map((l) => JSON.parse(l));
  const effects = scanned.filter((x) => x.plugin && !x.plugin.inst).map((x) => x.plugin);
  await t.test('scan: JSON lines, every file announced before it is read, done at the end', () => {
    assert.deepStrictEqual(scanned.at(-1), { done: true });
    for (const e of scanned.filter((x) => x.plugin).map((x) => x.plugin))
      assert.ok(e.name && e.uid && e.file && typeof e.category === 'string' && typeof e.inst === 'boolean' && /^[0-9a-f]{1,8}$/.test(e.cid), JSON.stringify(e));
    if (ready.plugin)
      assert.ok(
        effects.some((e) => e.name === 'TONE3000'),
        'TONE3000 found'
      );
    const skipped = execFileSync(EXE, ['--scan', ...scanned.filter((x) => x.scanning).flatMap((x) => ['--skip', x.scanning])], { timeout: 60000 })
      .toString()
      .trim();
    assert.strictEqual(skipped, '{"done": true}', '--skip leaves those files out');
  });

  const fx = effects.find((e) => e.name !== 'TONE3000') ?? effects[0];
  await t.test('effects rack: add, move, bypass, state, remove, 6 per side; the feed keeps flowing', { skip: !fx && 'no VST3 effect installed' }, async () => {
    const a = await h.send('add', { side: 'pre', index: 0, file: fx.file, uid: fx.uid });
    assert.ok(a.ok && a.slot > 0 && a.name === fx.name && a.uid === fx.uid && a.latencySamples >= 0, JSON.stringify(a));
    const b = await h.send('add', { side: 'post', index: 5, file: fx.file, uid: fx.uid });
    assert.ok(b.ok && b.slot > a.slot);
    assert.strictEqual((await h.send('add', { side: 'pre', index: 0, file: fx.file, uid: 'VST3-nope' })).ok, false, 'another uid in that file is refused');
    assert.strictEqual((await h.send('add', { side: 'middle', file: fx.file, uid: fx.uid })).ok, false);
    let rack = await h.send('rack');
    assert.deepStrictEqual([rack.pre.map((s) => s.slot), rack.post.map((s) => s.slot)], [[a.slot], [b.slot]]);
    rack = await h.send('move', { slot: a.slot, side: 'post', index: 1 });
    assert.deepStrictEqual([rack.pre.length, rack.post.map((s) => s.slot)], [0, [b.slot, a.slot]], 'moved after the amp, last');
    assert.ok((await h.send('bypass', { slot: b.slot, on: true })).ok);
    assert.strictEqual((await h.send('rack')).post[0].bypass, true);
    const s1 = await h.send('getState', { slot: a.slot });
    assert.ok(s1.ok && s1.state.length > 0);
    assert.ok((await h.send('setState', { slot: a.slot, state: s1.state })).ok);
    assert.strictEqual((await h.send('getState', { slot: a.slot })).state, s1.state, 'state round trip');
    assert.strictEqual((await h.send('getState', { slot: 999 })).ok, false);
    assert.ok((await h.feed(500)).length > 48000 * 16 * 0.3, 'PCM keeps flowing through the rack');
    const stats = await h.event('stats');
    assert.strictEqual(stats.pluginLatencySamples, rack.latencySamples, "the readout counts the plug-ins' latency");
    rack = await h.send('remove', { slot: a.slot });
    assert.deepStrictEqual(
      rack.post.map((s) => s.slot),
      [b.slot]
    );
    assert.ok((await h.send('remove', { slot: b.slot })).ok);
    assert.strictEqual((await h.send('remove', { slot: b.slot })).ok, false, 'gone');
    for (let k = 0; k < 7; k++) await h.send('add', { side: 'pre', index: 0, file: fx.file, uid: fx.uid });
    assert.strictEqual((await h.send('rack')).pre.length, 6, '6 per side at most');
  });

  // Editor windows pop up on screen: only with PF_EDITOR_TEST=1 (CI). PF_EDITOR_SHOT=<file.png> screenshots it (macOS).
  const noEditor = !process.env.PF_EDITOR_TEST && 'editor windows only with PF_EDITOR_TEST=1';
  await t.test("editor windows: the amp's and an effect's open and hide", { skip: (!ready.plugin && 'TONE3000 not installed') || noEditor }, async () => {
    const fxSlot = (await h.send('rack')).pre[0]?.slot;
    if (fxSlot) assert.ok((await h.send('editor', { slot: fxSlot, show: true })).ok, "an effect's window");
    const show = await h.send('editor', { show: true });
    assert.ok(show.ok, show.error);
    await new Promise((r) => setTimeout(r, 3000)); // let it draw
    try {
      if (process.env.PF_EDITOR_SHOT) require('child_process').execFileSync('screencapture', ['-x', process.env.PF_EDITOR_SHOT]);
    } catch (e) {
      t.diagnostic(`no screenshot: ${e.message}`);
    }
    const hide = await h.send('editor', { show: false });
    assert.ok(hide.ok);
    if (fxSlot) assert.ok((await h.send('editor', { slot: fxSlot, show: false })).ok);
  });

  // Other plug-ins as the amp, by path (CI: the free effects we recommend, TONE3000's AU): PF_TEST_PLUGINS=<path><path.delimiter>...
  for (const f of (process.env.PF_TEST_PLUGINS ?? '').split(path.delimiter).filter(Boolean)) {
    await t.test(`plug-in ${path.basename(f)}: load, state, PCM, editor`, async () => {
      const load = await h.send('load', { path: f });
      assert.ok(load.ok, load.error);
      const a = await h.send('getState');
      assert.ok(a.ok && (await h.send('setState', { state: a.state })).ok);
      assert.ok((await h.feed(500)).length > 48000 * 16 * 0.3, 'PCM keeps flowing through the plug-in');
      if (noEditor) return;
      const ed = await h.send('editor', { show: true });
      assert.ok(ed.ok, ed.error);
      assert.ok((await h.send('editor', { show: false })).ok);
    });
  }

  await t.test('closing stdin quits cleanly, also with a backing track playing (Electron quitting mid-song)', async () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), 'pf-quit-'));
    t.after(() => rmSync(dir, { recursive: true, force: true }));
    clickWav(path.join(dir, 'q.wav'), 48000, 3, 4800);
    assert.ok((await h.send('track', { load: path.join(dir, 'q.wav'), play: true })).ok);
    const exited = new Promise((r) => h.p.once('exit', r));
    h.p.stdin.end();
    assert.strictEqual(await Promise.race([exited, new Promise((r) => setTimeout(() => r('timeout'), 10000))]), 0);
  });
});

test('run without fd 3 (by hand): replies on stderr, nothing on stdout', NATIVE, async (t) => {
  const p = spawn(EXE, [], { stdio: ['pipe', 'pipe', 'pipe'] });
  t.after(() => p.kill());
  let err = '',
    out = 0;
  p.stdout.on('data', (d) => {
    out += d.length;
  });
  p.stderr.on('data', (d) => {
    err += d;
  });
  for (const t0 = Date.now(); !err.includes('\n') && Date.now() - t0 < 10000;) await sleep(50);
  assert.strictEqual(JSON.parse(err.slice(0, err.indexOf('\n'))).event, 'ready', 'ready is the first stderr line');
  p.stdin.write(`${JSON.stringify({ id: 1, cmd: 'list' })}\n`);
  for (const t0 = Date.now(); !err.includes('"id": 1') && Date.now() - t0 < 10000;) await sleep(50);
  assert.ok(err.includes('"id": 1'), 'the reply on stderr');
  assert.strictEqual(out, 0, 'no reply bytes on stdout (the PCM stream)');
});

test("pf-host killed mid-take: the take's WAV keeps all but about the last second", NATIVE, async (t) => {
  const h = start();
  t.after(() => h.p.kill());
  await h.event('ready');
  assert.strictEqual((await h.send('load', { path: EXE })).error, 'path is for tests only', 'no file as a plug-in without --test');
  const dir = mkdtempSync(path.join(os.tmpdir(), 'pf-crash-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  assert.ok((await h.send('open', { type: 'null', buffer: 64 })).ok);
  assert.ok((await h.send('route', { inputs: [0, 1] })).ok);
  assert.ok((await h.send('jam.arm', { file: path.join(dir, 'crash.flac') })).ok);
  const t0 = Date.now();
  assert.ok((await h.send('jam.record', { on: true })).ok);
  await h.rec(3200);
  const { recorded } = await h.send('jam.state'); // what it had recorded (a loaded machine's null clock runs behind the wall clock)
  const exited = new Promise((r) => h.p.once('exit', r));
  h.p.kill('SIGKILL');
  await exited;
  const secs = (Date.now() - t0) / 1000;
  const x = readWav(path.join(dir, 'crash.flac.wav')); // the FLAC take records to this WAV until punch-out
  t.diagnostic(`${x[0].length} frames kept of ${recorded} recorded, ~${Math.round(secs * 48000)} in ${secs} s`);
  assert.ok(x.length === 2 && x[0].length >= recorded - 1.6 * 48000 && x[0].length <= secs * 48000, `${x[0].length} frames of ${recorded} recorded, after ${secs} s`);
  assert.strictEqual(hz(Array.from(x[0].subarray(0, 48000), (v) => v * 32768)), 110, 'the test tone, readable');
});

// ---------- the console: several strips on one interface (null device: inputs 1 + 2 are 110 and 220 Hz tones at 0.05)
// a tone's amplitude in a channel of PCM (0-1): one DFT bin over whole periods (4800 samples hold whole
// periods of 110 and 220 Hz), so the other tone adds nothing
const amp = (x, f) => {
  const n = Math.floor(x.length / 4800) * 4800;
  let re = 0,
    im = 0;
  for (let i = 0; i < n; i++) {
    const w = (2 * Math.PI * f * i) / 48000;
    re += x[i] * Math.cos(w);
    im += x[i] * Math.sin(w);
  }
  return (2 * Math.hypot(re, im)) / n / 32768;
};
const near = (v, want, tol = 0.001) => Math.abs(v - want) <= tol;

test('console: strips with their own inputs; send, monitor, mute, solo and pan route exactly; gain ramps; levels', NATIVE, async (t) => {
  const h = start();
  t.after(() => h.p.kill());
  await h.event('ready');
  assert.ok((await h.send('open', { type: 'null', buffer: 64 })).ok);
  assert.strictEqual((await h.send('mix', {})).send, true, "the one-strip protocol's implicit main strip is sent, as before");
  const sixteen = Array.from({ length: 16 }, (_, i) => ({ id: `s${i}`, inputs: [i % 4] }));
  for (const list of [
    undefined,
    [],
    'x',
    [...sixteen, { id: 'x', inputs: [0] }],
    [{ id: 'a' }],
    [{ id: '', inputs: [0] }],
    [{ id: 'a'.repeat(33), inputs: [0] }],
    [
      { id: 'a', inputs: [0] },
      { id: 'a', inputs: [1] }
    ],
    [{ id: 'a', inputs: [0, 1, 2] }],
    [{ id: 'a', inputs: [96] }],
    [{ id: 'a', inputs: [-1] }],
    [{ id: 'a', inputs: ['0'] }],
    [{ id: 5, inputs: [0] }],
    [null]
  ])
    assert.strictEqual((await h.send('strips', { list })).ok, false, `refused: ${JSON.stringify(list)?.slice(0, 80)}`);
  assert.strictEqual((await h.send('strips', { list: sixteen })).strips.length, 16, '16 strips');
  const s = await h.send('strips', {
    list: [
      { id: 'a', inputs: [0] },
      { id: 'b', inputs: [1] }
    ]
  });
  assert.deepStrictEqual(s.strips, [
    { id: 'a', inputs: [0], bus: 0 },
    { id: 'b', inputs: [1], bus: 0 }
  ]);
  for (const bad of [
    { strip: 'nope' },
    { strip: 'a', gain: 18.1 },
    { strip: 'a', gain: '0' },
    { strip: 'a', pan: 1.1 },
    { strip: 'a', pan: -2 },
    { strip: 'a', mute: 1 },
    { strip: 'a', send: 'no' },
    { strip: 'a', gain: 0, monitor: null },
    { strip: 'a', trim: 24.5 },
    { strip: 'a', trim: '3' }
  ])
    assert.strictEqual((await h.send('mix', bad)).ok, false, `refused: ${JSON.stringify(bad)}`);
  const { id: _, ...defaults } = await h.send('mix', { strip: 'b' });
  assert.deepStrictEqual(
    defaults,
    { ok: true, strip: 'b', gain: 0, pan: 0, mute: false, solo: false, send: false, monitor: false, trim: 0 },
    'the defaults (a new strip is private until its mix sends it), unchanged by the refusals'
  );

  // a new strip isn't in the call, not even for a block; sent, each at unity
  // each check runs until the call's PCM is past what was on its way before the change (until)
  const call = (check) =>
    until(async () => {
      const b = await h.feed(600);
      check(side(b, 0), side(b, 1));
    });
  await call((L, R) => assert.ok(L.every((v) => v === 0) && R.every((v) => v === 0), 'new strips: the call is exact silence'));
  // sent with its fader far down in one mix (a pf-host restart's strips): it starts at that fader, no block at unity
  h.takePcm();
  assert.ok((await h.send('mix', { strip: 'a', gain: -100, send: true })).ok);
  await sleep(200);
  assert.ok(
    side(h.takePcm(), 0).every((v) => Math.abs(v) < 1),
    'sent at −100 dB: under −90 dBFS from its first block'
  );
  assert.ok((await h.send('mix', { strip: 'a', gain: 0 })).ok);
  for (const strip of ['a', 'b']) assert.ok((await h.send('mix', { strip, send: true })).ok);
  await call((L, R) => {
    assert.ok(
      [L, R].every((x) => near(amp(x, 110), 0.05) && near(amp(x, 220), 0.05)),
      `both strips in the call, both sides: ${amp(L, 110)} ${amp(L, 220)}`
    );
    // the pan at centre is a balance's unity: a mono input exactly the same on both sides, before and after a move away and back
    assert.ok(
      L.every((v, i) => v === R[i]),
      'centre: L and R sample for sample'
    );
  });
  assert.ok(
    (await h.fresh('stats')).outPeaks.every((x) => x === 0),
    'monitoring off: silence on every output'
  );
  assert.ok((await h.send('mix', { strip: 'a', pan: 0.3 })).ok && (await h.send('mix', { strip: 'a', pan: 0 })).ok);
  await call((L, R) => assert.ok(L.every((v, i) => v === R[i]) && near(amp(L, 110), 0.05), `back at centre: bit-exact, unity: ${amp(L, 110)}`));

  // send off: that strip is gone from the call; gain and pan: exact
  assert.ok((await h.send('mix', { strip: 'b', send: false })).ok);
  const ga = await h.send('mix', { strip: 'a', gain: 6, pan: -1 });
  assert.ok(ga.ok && ga.gain === 6 && ga.pan === -1, JSON.stringify(ga));
  await call((L, R) => {
    assert.ok(amp(L, 220) < 2e-4 && amp(R, 220) < 2e-4, `b not sent: ${amp(L, 220)}`);
    assert.ok(near(amp(L, 110), 0.05 * 10 ** (6 / 20)) && R.every((v) => v === 0), `a at +6 dB, hard left: the right exact silence: ${amp(L, 110)} ${amp(R, 110)}`);
  });
  assert.ok((await h.send('mix', { strip: 'a', mute: true })).ok);
  await call((L, R) => assert.ok(L.every((v) => v === 0) && R.every((v) => v === 0), 'a muted, b not sent: the call is exact silence'));

  // the monitor: the strips with monitor on, panned apart (a left, b right), under the master switch
  assert.ok((await h.send('mix', { strip: 'a', mute: false, monitor: true })).ok && (await h.send('mix', { strip: 'b', pan: 1, monitor: true })).ok);
  assert.ok((await h.send('monitor', { on: true })).ok);
  let { outPeaks } = await h.fresh('stats');
  assert.ok(near(outPeaks[0], 0.0998, 0.002) && near(outPeaks[1], 0.05, 0.002) && outPeaks[2] === 0 && outPeaks[3] === 0, `a on out 1, b on out 2: ${outPeaks}`);
  const lv = await h.fresh('levels');
  assert.ok(near(lv.strips.a.peak, -20, 0.3) && near(lv.strips.b.peak, -26, 0.3) && lv.strips.a.rms < lv.strips.a.peak, `post-fader levels in dBFS: ${JSON.stringify(lv)}`);
  assert.ok(near(lv.strips.a.in, -26, 0.3) && near(lv.strips.b.in, -26, 0.3), `each input's peak before its trim: ${JSON.stringify(lv)}`);
  // the trim: an input gain before the rack and the fader (a take records after it); the converter's peak stays as it came
  const tr = await h.send('mix', { strip: 'a', trim: 6 });
  assert.ok(tr.ok && tr.trim === 6, JSON.stringify(tr));
  // levels events until one is past the change (a loaded machine meters blocks from before it late)
  await until(async () => {
    const lt = await h.fresh('levels');
    assert.ok(near(lt.strips.a.peak, -14, 0.3) && near(lt.strips.a.in, -26, 0.3) && near(lt.strips.b.peak, -26, 0.3), `a trimmed +6 dB: ${JSON.stringify(lt)}`);
  });
  assert.strictEqual((await h.send('mix', { strip: 'a', trim: 0 })).trim, 0);
  // solo: the monitor plays only the soloed strip (b, though a has monitor on); the call is unchanged
  assert.ok((await h.send('mix', { strip: 'b', solo: true })).ok);
  ({ outPeaks } = await h.fresh('stats'));
  assert.ok(outPeaks[0] === 0 && near(outPeaks[1], 0.05, 0.002), `solo b: ${outPeaks}`);
  await call((L) => assert.ok(near(amp(L, 110), 0.0998, 0.002) && amp(L, 220) < 2e-4, 'solo leaves the call alone'));
  assert.ok((await h.send('mix', { strip: 'b', solo: false, monitor: false })).ok);
  ({ outPeaks } = await h.fresh('stats'));
  assert.ok(near(outPeaks[0], 0.0998, 0.002) && outPeaks[1] === 0, `b's monitor off: ${outPeaks}`);
  assert.ok((await h.send('monitor', { on: false })).ok);
  ({ outPeaks } = await h.fresh('stats'));
  assert.ok(
    outPeaks.every((x) => x === 0),
    `master off: exact silence: ${outPeaks}`
  );
  assert.ok((await h.send('mix', { strip: 'b', mute: true })).ok);
  await until(async () => assert.strictEqual((await h.fresh('levels')).strips.b.peak, -100, 'a muted strip meters silence'));

  // gain ramps: muting and unmuting a loud strip (+18 dB: 0.4) never steps (a 110 Hz sine moves < 190 a sample, a
  // block's ramp < 210 more); unramped, each toggle would jump up to 13000
  assert.ok((await h.send('mix', { strip: 'a', gain: 18, pan: 0 })).ok);
  await sleep(100);
  h.takePcm();
  for (let k = 0; k < 8; k++) {
    await sleep(120);
    assert.ok((await h.send('mix', { strip: 'a', mute: k % 2 === 0 })).ok);
  }
  await sleep(150);
  const x = side(h.takePcm(), 0);
  const steps = x.slice(1).map((v, i) => Math.abs(v - x[i]));
  t.diagnostic(`largest step: ${Math.max(...steps)}, peak ${Math.max(...x)}`);
  assert.ok(Math.max(...x) > 12000 && x.filter((v) => v === 0).length > 2000, 'loud, and muted stretches');
  assert.ok(Math.max(...steps) < 600, `no step: ${Math.max(...steps)}`);
  // pan ramps the same: the loud strip thrown hard left and hard right never steps on either side
  h.takePcm();
  for (let k = 0; k < 8; k++) {
    await sleep(120);
    assert.ok((await h.send('mix', { strip: 'a', pan: k % 2 ? 1 : -1 })).ok);
  }
  await sleep(150);
  const pb = h.takePcm();
  for (const c of [0, 1]) {
    const y = side(pb, c),
      py = y.slice(1).map((v, i) => Math.abs(v - y[i]));
    t.diagnostic(`pan: side ${c} largest step ${Math.max(...py)}, peak ${Math.max(...y)}`);
    assert.ok(Math.max(...y) > 12000 && y.filter((v) => v === 0).length > 2000, `side ${c}: loud, and silent stretches`);
    assert.ok(Math.max(...py) < 600, `pan: no step on side ${c}: ${Math.max(...py)}`);
  }
  const st = await h.fresh('stats');
  assert.deepStrictEqual(
    st.strips.map((x) => [x.id, x.plugins, x.latencySamples]),
    [
      ['a', 0, 0],
      ['b', 0, 0]
    ],
    JSON.stringify(st.strips)
  );
});

test("console: the track bus has its own Send, independent of the strips' (and still monitored when off)", NATIVE, async (t) => {
  const h = start();
  const dir = mkdtempSync(path.join(os.tmpdir(), 'pf-tsend-'));
  t.after(() => {
    h.p.kill();
    rmSync(dir, { recursive: true, force: true });
  });
  await h.event('ready');
  assert.ok((await h.send('open', { type: 'null', buffer: 64 })).ok);
  assert.strictEqual((await h.send('strips', { list: [{ id: 'track', inputs: [0] }] })).ok, false, '"track" is no strip\'s id');
  assert.ok((await h.send('strips', { list: [{ id: 'a', inputs: [0] }] })).ok);
  assert.deepStrictEqual((({ id, ...r }) => r)(await h.send('mix', { strip: 'track' })), { ok: true, strip: 'track', send: true }, 'the track is sent by default, as before');
  for (const bad of [{ send: 'no' }, { gain: 0 }, { send: true, monitor: true }, { mute: true }])
    assert.strictEqual((await h.send('mix', { strip: 'track', ...bad })).ok, false, `refused: ${JSON.stringify(bad)}`);
  clickWav(path.join(dir, 't.wav'), 48000, 3, 4800);
  assert.ok((await h.send('track', { load: path.join(dir, 't.wav'), volume: 1, loop: true, seek: 0, play: true })).ok);
  // each check runs until the call's PCM is past what was on its way before the change (until)
  const call = (check) =>
    until(async () => {
      const x = side(await h.feed(800), 0);
      check({ tone: amp(x, 110), clicks: clicks(x).length });
    });

  assert.ok((await h.send('mix', { strip: 'a', send: true })).ok);
  assert.strictEqual((await h.send('mix', { strip: 'track', send: false })).send, false);
  await call((c) => assert.ok(near(c.tone, 0.05, 0.002) && c.clicks === 0, `the strip sent, the track not: ${JSON.stringify(c)}`));
  assert.ok((await h.send('monitor', { on: true })).ok); // a's monitor is off: the monitor plays only the track
  assert.ok((await h.fresh('stats')).outPeaks[0] > 0.8, 'the track still on the monitor while its Send is off');
  assert.ok((await h.send('monitor', { on: false })).ok);

  assert.ok((await h.send('mix', { strip: 'a', send: false })).ok && (await h.send('mix', { strip: 'track', send: true })).ok);
  await call((c) => assert.ok(c.tone < 0.001 && c.clicks >= 6, `the track sent, the strip not: ${JSON.stringify(c)}`));
  assert.ok((await h.send('mix', { strip: 'a', send: true })).ok);
  await call((c) => assert.ok(near(c.tone, 0.05, 0.002) && c.clicks >= 6, `both sent: ${JSON.stringify(c)}`));
});

test('console: a mix caught half-stored never sends the new fader with the old Send (#530)', NATIVE, async (t) => {
  const h = start('--test');
  t.after(() => h.p.kill());
  await h.event('ready');
  assert.ok((await h.send('open', { type: 'null', buffer: 64 })).ok);
  assert.ok((await h.send('strips', { list: [{ id: 'a', inputs: [0] }] })).ok);
  assert.ok((await h.send('mix', { strip: 'a', gain: -100, send: true })).ok);
  await until(async () =>
    assert.ok(
      side(await h.feed(200), 0).every((v) => Math.abs(v) < 1),
      'sent at −100 dB: silent'
    )
  );
  // up to unity and out of the call in one mix, the message thread stalled 300 ms after storing the gain: the audio
  // thread keeps the old mix meanwhile, then the call's gain (fader × Send) ramps from ~0 to 0: silent throughout
  assert.strictEqual((await h.send('mixStall', { ms: 300 })).ok, true);
  h.takePcm();
  assert.ok((await h.send('mix', { strip: 'a', gain: 0, send: false })).ok);
  await sleep(200);
  const peak = Math.max(...side(h.takePcm(), 0).map(Math.abs));
  assert.ok(peak < 1, `the tone never in the call while the mix was half-stored or after it: peak ${peak / 32768}`);
  // the mix took (not held for good): sent now, the tone at unity
  assert.ok((await h.send('mix', { strip: 'a', send: true })).ok);
  await until(async () => assert.ok(near(amp(side(await h.feed(200), 0), 110), 0.05), 'sent at unity after the stalled mix'));
});

test('console: a jam.mix caught half-stored never plays the new gain with the old mute (#572)', NATIVE, async (t) => {
  const h = start('--test');
  const dir = mkdtempSync(path.join(os.tmpdir(), 'pf-jmix-'));
  t.after(() => {
    h.p.kill();
    rmSync(dir, { recursive: true, force: true });
  });
  await h.event('ready');
  assert.ok((await h.send('open', { type: 'null', buffer: 64 })).ok);
  assert.ok((await h.send('strips', { list: [{ id: 'a', inputs: [0] }] })).ok); // a new strip, not sent: only the jam in the call
  clickWav(path.join(dir, 'c.wav'), 48000, 20, 480); // a click every 10 ms: on the track bus, so in the call
  assert.ok((await h.send('jam.load', { tracks: [{ gain: 0, clips: [{ file: path.join(dir, 'c.wav'), start: 0 }] }] })).ok);
  assert.ok((await h.send('jam.play')).ok);
  await until(async () =>
    assert.ok(
      side(await h.feed(200), 0).every((v) => v === 0),
      'at gain 0: silent'
    )
  );
  // up to unity and muted in one jam.mix, the message thread stalled 300 ms after storing the gain: silent throughout
  assert.strictEqual((await h.send('mixStall', { ms: 300 })).ok, true);
  h.takePcm();
  assert.ok((await h.send('jam.mix', { track: 0, gain: 1, mute: true })).ok);
  await sleep(200);
  const peak = Math.max(...side(h.takePcm(), 0).map(Math.abs));
  assert.ok(peak === 0, `no click in the call while the jam.mix was half-stored or after it: peak ${peak / 32768}`);
  // the mix took: unmuted, the clicks at unity
  assert.ok((await h.send('jam.mix', { track: 0, mute: false })).ok);
  await until(async () => assert.ok(clicks(side(await h.feed(200), 0)).length >= 10, 'unmuted: the clicks in the call'));
});

test('console: a take of two strips: two files, sample-aligned with each other, each placed exactly', NATIVE, async (t) => {
  const h = start();
  t.after(() => h.p.kill());
  await h.event('ready');
  const dir = mkdtempSync(path.join(os.tmpdir(), 'pf-takes-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const f = (n) => path.join(dir, n);
  clickWav(f('a.wav'), 48000, 3, 4800);
  const onA = (p) => (p - 2400) % 4800 === 0;
  assert.ok((await h.send('open', { type: 'null', buffer: 64 })).ok);
  // the player plays what they hear: the timeline on outputs 1 + 2 comes back on inputs 3 + 4 after 128 samples
  assert.ok(
    (
      await h.send('strips', {
        list: [
          { id: 'a', inputs: [2] },
          { id: 'b', inputs: [2, 3] },
          { id: 'c', inputs: [3] }
        ]
      })
    ).ok
  );
  assert.ok((await h.send('jam.load', { tracks: [{ clips: [{ file: f('a.wav'), start: 2400 }] }] })).ok);
  assert.ok((await h.send('monitor', { on: true })).ok, 'the track only: no strip monitored');
  for (const arm of [
    { takes: 'x' },
    {
      takes: [
        { strip: 'a', file: f('x.wav') },
        { strip: 'a', file: f('y.wav') }
      ]
    },
    { takes: [{ strip: 'nope', file: f('x.wav') }] },
    {
      takes: [
        { strip: 'a', file: f('x.wav') },
        { strip: 'b', file: f('x.wav') }
      ]
    },
    {
      takes: [
        { strip: 'a', file: f('x.flac') },
        { strip: 'b', file: f('x.flac.wav') }
      ]
    },
    { takes: [null] }
  ])
    assert.strictEqual((await h.send('jam.arm', arm)).ok, false, `refused: ${JSON.stringify(arm)}`);
  assert.ok(!existsSync(f('x.wav')) && !existsSync(f('x.flac.wav')), 'refused arms leave no files');
  const armed = await h.send('jam.arm', {
    takes: [
      { strip: 'a', file: f('ta.wav') },
      { strip: 'b', file: f('tb.wav') },
      { strip: 'c', file: f('tc.flac') }
    ]
  });
  assert.ok(armed.ok && armed.armed, armed.error);
  assert.strictEqual(
    (
      await h.send('strips', {
        list: [
          { id: 'a', inputs: [2] },
          { id: 'b', inputs: [2, 3] }
        ]
      })
    ).ok,
    false,
    'an armed strip stays'
  );
  assert.ok((await h.send('jam.seek', { pos: 24000 })).ok && (await h.send('jam.record', { on: true })).ok);
  await h.rec(700);
  const mid = await h.send('jam.state');
  assert.ok(existsSync(f('tc.flac.wav')) && existsSync(f('tc.part.flac')), 'a FLAC take records to its WAV (crash safety) and, live, to its FLAC');
  await h.rec(1500);
  const end = await h.send('jam.state'); // the page stops a take at the room's file cap from these (jam-play.js engState)
  assert.ok((await h.send('jam.stop')).ok);
  const done = await h.event('take.done');
  const size = statSync(f('tc.flac')).size,
    bound = end.bytes + (end.recorded - end.encoded + 4096 + 48000) * 6; // the page's
  t.diagnostic(`tc.flac: ${size} bytes; mid-take ${mid.bytes} (${mid.encoded} of ${mid.recorded} samples), at the stop ${end.bytes} (${end.encoded} of ${end.recorded})`);
  assert.ok(mid.bytes > 0 && end.bytes > mid.bytes && end.encoded > mid.encoded, 'the FLAC count grows as the take records');
  assert.ok(end.bytes <= size && size <= bound, `the final FLAC (${size}) between the count (${end.bytes}) and the page's bound (${bound})`);
  t.diagnostic(JSON.stringify(done.takes.map((x) => [x.strip, x.passes])));
  assert.strictEqual(done.dropped, 0);
  assert.deepStrictEqual(
    done.takes.map((x) => x.strip),
    ['a', 'b', 'c']
  );
  assert.deepStrictEqual([done.file, done.latencySamples, done.passes], [done.takes[0].file, done.takes[0].latencySamples, done.takes[0].passes], "the first take's fields at the top");
  for (const k of done.takes)
    assert.deepStrictEqual([one(k).start, one(k).in, k.latencySamples, one(k).length], [24000 - 128, 0, 128, one(done).length], `${k.strip}: placed one round trip early, same length`);
  assert.ok(done.takes[2].file === f('tc.flac') && existsSync(f('tc.flac')) && !existsSync(f('tc.flac.wav')) && !existsSync(f('tc.part.flac')), 'a FLAC take finished at punch-out');
  const [A, B] = [readWav(f('ta.wav')), readWav(f('tb.wav'))];
  assert.deepStrictEqual([A.length, B.length], [2, 2], 'stereo takes');
  assert.ok(A[0].length === B[0].length && A[0].every((v, i) => v === B[0][i]), 'a and b recorded the same input from the same sample: identical, 0 samples apart');
  const hits = takeClicks(done.takes[0]);
  assert.ok(hits.length >= 8 && hits.every(onA), `every click on the timeline's: ${hits}`);
  assert.deepStrictEqual(takeClicks(done.takes[1]), hits);
  assert.deepStrictEqual(clicks(B[1], 0.35), clicks(A[0], 0.35), "b's right side (input 4) in step with its left (input 3)");
  assert.ok((await h.send('strips', { list: [{ id: 'a', inputs: [0] }] })).ok, 'disarmed after the take: strips can go');
});

test("console: a jam track's dry clips feed a strip (input 128), on the click's sample through an empty rack and one with latency (#513)", NATIVE, async (t) => {
  const h = start('--test');
  t.after(() => h.p.kill());
  await h.event('ready');
  const dir = mkdtempSync(path.join(os.tmpdir(), 'pf-dry-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const f = (n) => path.join(dir, n);
  clickWav(f('a.wav'), 48000, 3, 4800);
  const onA = (p) => (p - 2400) % 4800 === 0;
  assert.ok((await h.send('open', { type: 'null', buffer: 64 })).ok);
  for (const inputs of [[128, 129], [127], [144], [0, 128]]) assert.strictEqual((await h.send('strips', { list: [{ id: 'x', inputs }] })).ok, false, `refused: ${inputs}`);
  const two = await h.send('strips', { list: ['x', 'y'].map((id) => ({ id, inputs: [128] })) });
  assert.ok(!two.ok && /one strip/.test(two.error), `a dry pair feeds one strip: ${JSON.stringify(two)}`);
  // 'dry' (first, for roundTripMs) is track 0's dry pair, monitored; 'ear' hears the monitor come back (inputs 3 + 4,
  // 128 samples later), like a player: a take of it shows where on the timeline the rack's output sounded
  assert.ok(
    (
      await h.send('strips', {
        list: [
          { id: 'dry', inputs: [128] },
          { id: 'ear', inputs: [2, 3] }
        ]
      })
    ).ok
  );
  assert.ok((await h.send('mix', { strip: 'dry', monitor: true })).ok && (await h.send('monitor', { on: true })).ok);
  // the clip is dry only: the track bus stays silent, so all the ear hears is the dry strip
  assert.ok((await h.send('jam.load', { tracks: [{ clips: [{ file: f('a.wav'), start: 2400, dry: true }] }] })).ok);
  const takes = async (n) => {
    assert.ok((await h.send('jam.arm', { takes: ['dry', 'ear'].map((strip) => ({ strip, file: f(`${strip}${n}.wav`), dry: strip === 'dry' })), adjust: 300 })).ok);
    assert.ok((await h.send('jam.seek', { pos: 24000 })).ok && (await h.send('jam.record', { on: true })).ok);
    await h.rec(1500);
    assert.ok((await h.send('jam.stop')).ok);
    const done = await h.event('take.done');
    t.diagnostic(JSON.stringify(done.takes.map((x) => [x.strip, x.latencySamples, x.passes])));
    assert.strictEqual(done.dropped, 0);
    return done.takes;
  };
  const check = (label, [dry, ear], rack) => {
    assert.deepStrictEqual([dry.latencySamples, ear.latencySamples], [0, 128 + 300], `${label}: the dry strip's take has no device latency or Recording offset`);
    assert.strictEqual(dry.dry.latencySamples, 0 - rack, `${label}: its dry take (before the rack) is read ahead by the rack's latency`);
    for (const [k, shift] of [
      [dry, 0],
      [dry.dry, 0],
      [ear, 300]
    ]) {
      const hits = takeClicks(k); // the ear's take placed 300 samples early by its Recording offset
      assert.ok(hits.length >= 8 && hits.every((p) => onA(p + shift)), `${label}, ${k.strip}: every click on the clip's: ${hits}`);
    }
  };
  check('empty rack', await takes(1), 0);

  // a rack that delays by 1200 samples and says so: read ahead for, so its output still lands on the click
  const a = await h.send('add', { strip: 'dry', side: 'pre', index: 0, uid: 'builtin:delay', latency: 1200 });
  assert.ok(a.ok && a.latencySamples === 1200, JSON.stringify(a));
  assert.ok((await h.send('setState', { strip: 'dry', slot: a.slot, state: Buffer.from(JSON.stringify({ time: 25, feedback: 0, mix: 1 })).toString('base64') })).ok);
  await sleep(200); // the delay's time glides 50 ms
  check('a 1200-sample rack', await takes(2), 1200);
  const st = await h.send('stats');
  assert.ok(st.trackDelaySamples === 128 && Math.abs(st.roundTripMs - (128 * 1000) / 48000) < 1e-6, `the dry strip moves neither the track delay nor the round trip: ${JSON.stringify(st)}`);
});

test("console: a jam-input strip's call send goes through the track delay: its stem and the track's clips land on the same call sample (#701)", NATIVE, async (t) => {
  const h = start('--test');
  t.after(() => h.p.kill());
  await h.event('ready');
  const dir = mkdtempSync(path.join(os.tmpdir(), 'pf-drysend-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const f = path.join(dir, 'a.wav');
  clickWav(f, 48000, 3, 4800);
  assert.ok((await h.send('open', { type: 'null', buffer: 64 })).ok);
  assert.strictEqual((await h.send('strips', { list: [{ id: 'dry', inputs: [129], bus: 1 }] })).ok, false, 'a dry pair is never on the voice bus');
  assert.ok((await h.send('strips', { list: [{ id: 'dry', inputs: [129] }] })).ok && (await h.send('mix', { strip: 'dry', send: true })).ok);
  // track 0's clicks on its bus, track 1's half a period later on its dry pair (the strip's input): every call gap is 2400
  const tracks = [{ clips: [{ file: f, start: 0 }] }, { clips: [{ file: f, start: 2400, dry: true }] }];
  assert.ok((await h.send('jam.load', { tracks })).ok && (await h.send('jam.loop', { start: 0, end: 96000 })).ok);
  assert.ok((await h.send('jam.seek', { pos: 0 })).ok && (await h.send('jam.play')).ok);
  const check = (label) =>
    until(async () => {
      const at = clicks(side(await h.feed(1500), 0));
      const gaps = at.slice(1).map((v, i) => v - at[i]);
      assert.ok(gaps.length >= 8 && gaps.every((g) => g === 2400), `${label}: every call gap 2400 samples, not 2400 ± the track delay: ${gaps}`);
    });
  await check('empty rack');
  // a rack that delays by 1200 samples and says so: read ahead for, then through the same delay as the track
  const a = await h.send('add', { strip: 'dry', side: 'pre', index: 0, uid: 'builtin:delay', latency: 1200 });
  assert.ok(a.ok && a.latencySamples === 1200, JSON.stringify(a));
  assert.ok((await h.send('setState', { strip: 'dry', slot: a.slot, state: Buffer.from(JSON.stringify({ time: 25, feedback: 0, mix: 1 })).toString('base64') })).ok);
  await check('a 1200-sample rack');
});

test("console: a jam track's dry pair sounds as its bus (#576): the track's EQ and a mono track's sum on both, so an empty rack is a pass-through", NATIVE, async (t) => {
  const h = start('--test');
  t.after(() => h.p.kill());
  await h.event('ready');
  const dir = mkdtempSync(path.join(os.tmpdir(), 'pf-dryeq-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const f = (n) => path.join(dir, n);
  // a stereo 16-bit WAV, a different tone on each side (L 300 Hz, R 1000 Hz), 2 s
  const n = 96000,
    b = Buffer.alloc(44 + n * 4);
  wavHeader(n * 4, 2, 16, 48000).copy(b);
  for (let i = 0; i < n; i++) {
    b.writeInt16LE(Math.round(0.2 * 32767 * Math.sin((2 * Math.PI * 300 * i) / 48000)), 44 + i * 4);
    b.writeInt16LE(Math.round(0.1 * 32767 * Math.sin((2 * Math.PI * 1000 * i) / 48000)), 46 + i * 4);
  }
  writeFileSync(f('lr.wav'), b);
  assert.ok((await h.send('open', { type: 'null', buffer: 64 })).ok);
  // 'dry' takes track 0's dry pair through an empty rack, unmonitored; 'ear' hears the monitor (the track bus) come back
  assert.ok(
    (
      await h.send('strips', {
        list: [
          { id: 'dry', inputs: [128] },
          { id: 'ear', inputs: [2, 3] }
        ]
      })
    ).ok && (await h.send('monitor', { on: true })).ok
  );
  const EQ = { low: 6, mid: -6, freq: 1000, high: 4.5, hp: 120 };
  for (const stereo of [true, false]) {
    // the same clip on the bus and on the dry pair of one track: one EQ, one stereo switch
    const clips = [
      { file: f('lr.wav'), start: 0 },
      { file: f('lr.wav'), start: 0, dry: true }
    ];
    assert.ok((await h.send('jam.load', { tracks: [{ stereo, eq: EQ, clips }] })).ok);
    assert.ok((await h.send('jam.arm', { takes: ['dry', 'ear'].map((strip) => ({ strip, file: f(`${strip}-${stereo}.wav`) })) })).ok);
    assert.ok((await h.send('jam.seek', { pos: 0 })).ok && (await h.send('jam.record', { on: true })).ok);
    await h.rec(1000);
    assert.ok((await h.send('jam.stop')).ok);
    const [dry, ear] = (await h.event('take.done')).takes.map((k) => ({ x: readWav(k.file), at: one(k).start - one(k).in }));
    // each take's sample at timeline position p: x[p - at]; compared from 0.1 s (the EQ's glide from flat) to 0.9 s
    let most = 0,
      level = 0;
    for (let p = 4800; p < 43200; p++)
      for (const c of [0, 1]) {
        most = Math.max(most, Math.abs(dry.x[c][p - dry.at] - ear.x[c][p - ear.at]));
        level = Math.max(level, Math.abs(dry.x[c][p - dry.at]));
      }
    t.diagnostic(`stereo ${stereo}: dry pair vs bus, the most apart ${most}, level ${level}`);
    assert.ok(level > 0.05 && most < 1e-5, `stereo ${stereo}: the dry pair is the bus, sample for sample (${most} apart)`);
    const sides = Math.max(...dry.x[0].slice(4800, 43200).map((v, i) => Math.abs(v - dry.x[1][4800 + i])));
    assert.ok(stereo ? sides > 0.05 : sides === 0, `stereo ${stereo}: its sides ${stereo ? 'differ' : 'are one (L + R) / 2'} (${sides})`);
  }
});

test('console: a take with dry on records its dry input beside it (#475): after the trim, before the rack, from the same sample, the same length; dry off: none', NATIVE, async (t) => {
  const h = start();
  t.after(() => h.p.kill());
  await h.event('ready');
  const dir = mkdtempSync(path.join(os.tmpdir(), 'pf-dry-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const f = (n) => path.join(dir, n);
  const tone = (x) =>
    amp(
      Array.from(x, (v) => v * 32768),
      110
    ); // a float take's 110 Hz amplitude
  assert.ok((await h.send('open', { type: 'null', buffer: 64 })).ok);
  // g: the EQ lifts its 110 Hz tone 6 dB; p and q: no rack (q records FLAC); n: the EQ, dry off. All on input 1, trimmed -6 dB (0.05 -> 0.025)
  assert.ok((await h.send('strips', { list: ['g', 'p', 'q', 'n'].map((id) => ({ id, inputs: [0] })) })).ok);
  for (const strip of ['g', 'p', 'q', 'n']) assert.ok((await h.send('mix', { strip, trim: -6 })).ok);
  const eq = await h.send('add', { strip: 'g', side: 'pre', index: 0, uid: 'builtin:eq' });
  assert.ok(eq.ok && (await h.send('setState', { strip: 'g', slot: eq.slot, state: Buffer.from(JSON.stringify({ mid: 6, freq: 110 })).toString('base64') })).ok);
  assert.ok((await h.send('add', { strip: 'n', side: 'pre', index: 0, uid: 'builtin:eq' })).ok);
  assert.strictEqual((await h.send('jam.arm', { takes: [{ strip: 'g', file: f('z.wav'), dry: 1 }] })).ok, false, 'dry is true or false');

  assert.ok((await h.send('jam.arm', { takes: [{ strip: 'g', file: f('x.wav'), dry: true }] })).ok && existsSync(f('x-dry.wav')));
  assert.ok((await h.send('jam.arm', { file: null })).ok && !existsSync(f('x.wav')) && !existsSync(f('x-dry.wav')), 'disarmed: both empty files go');
  writeFileSync(f('y-dry.wav'), 'mine');
  assert.strictEqual((await h.send('jam.arm', { takes: [{ strip: 'g', file: f('y.wav'), dry: true }] })).ok, false, 'a file where the dry take goes: refused');
  assert.ok(readFileSync(f('y-dry.wav'), 'utf8') === 'mine' && !existsSync(f('y.wav')), 'and untouched');

  const takes = [
    { strip: 'g', file: f('g.wav'), dry: true },
    { strip: 'p', file: f('p.wav'), dry: true },
    { strip: 'q', file: f('q.flac'), dry: true },
    { strip: 'n', file: f('n.wav'), dry: false }
  ];
  assert.ok((await h.send('jam.arm', { takes })).ok);
  assert.ok((await h.send('jam.seek', { pos: 24000 })).ok && (await h.send('jam.record', { on: true })).ok);
  await h.rec(1000);
  assert.ok((await h.send('jam.stop')).ok);
  const done = await h.event('take.done');
  assert.strictEqual(done.dry, undefined, 'the dry take only in takes');
  const off = done.takes.pop();
  assert.ok(off.strip === 'n' && off.dry === undefined && existsSync(f('n.wav')) && !existsSync(f('n-dry.wav')), 'dry off: no dry copy, even with a plug-in');
  for (const [i, k] of done.takes.entries())
    assert.deepStrictEqual(
      [k.dry.file, k.dry.latencySamples, k.dry.passes],
      [takes[i].file.replace(/\.(\w+)$/, '-dry.$1'), k.latencySamples, k.passes],
      `${k.strip}: beside its take, placed the same (the EQ adds no latency)`
    );
  assert.ok(existsSync(f('q-dry.flac')) && !existsSync(f('q-dry.flac.wav')) && !existsSync(f('q-dry.part.flac')), 'a FLAC dry take finished at punch-out');
  const [wet, dry, plain] = [readWav(f('g.wav')), readWav(f('g-dry.wav')), readWav(f('p.wav'))];
  assert.deepStrictEqual([dry.length, dry[0].length], [2, wet[0].length], 'stereo, the same length as the take');
  assert.ok(dry[0].length > 24000 && [0, 1].every((c) => dry[c].every((v, i) => v === plain[c][i])), "g's dry take is p's take (no rack), sample for sample: the same input from the same sample");
  const lift = 20 * Math.log10(tone(wet[0]) / tone(dry[0]));
  assert.ok(near(tone(dry[0]), 0.025, 0.002) && Math.abs(lift - 6) <= 0.5, `dry: the trimmed input (${tone(dry[0]).toFixed(4)}); the take 6 dB over it (${lift.toFixed(2)})`);
});

const scanned = existsSync(EXE)
  ? execFileSync(EXE, ['--scan'], { timeout: 60000 })
      .toString()
      .trim()
      .split('\n')
      .map((l) => JSON.parse(l))
      .filter((x) => x.plugin)
      .map((x) => x.plugin)
  : [];
const fxs = scanned.filter((x) => !x.inst),
  insts = scanned.filter((x) => x.inst);
const fx2 = fxs.find((e) => e.name !== 'TONE3000') ?? fxs[0];
test(
  'rack: a plug-in with a sidechain gets 2 channels (its main bus stereo, the sidechain off)',
  { skip: (!existsSync(EXE) && 'pf-host not built') || (!fxs.length && 'no VST3 effect installed') },
  async (t) => {
    const h = start();
    t.after(() => h.p.kill());
    await h.event('ready');
    assert.ok((await h.send('open', { type: 'null', buffer: 64 })).ok);
    const likely = (e) => (/comp/i.test(e.name) ? 2 : 0) + (/dynamics/i.test(e.category) ? 1 : 0); // compressors have sidechains
    let found;
    for (const e of [...fxs].sort((a, b) => likely(b) - likely(a)).slice(0, 4)) {
      // loading every plug-in would take long
      const a = await h.send('add', { side: 'pre', index: 0, file: e.file, uid: e.uid });
      if (a.ok && a.inputBuses > 1) {
        found = e;
        break;
      }
      if (a.ok) await h.send('remove', { slot: a.slot });
    }
    if (!found) return t.skip('none of the first 4 effects tried has a sidechain');
    const [slot] = (await h.send('rack')).pre;
    assert.strictEqual(slot.channels, 2, `${found.name}: ${JSON.stringify(slot)}`);
    assert.ok((await h.feed(500)).length > 48000 * 16 * 0.3, 'PCM flows through it');
  }
);
test('console: each strip has its own rack; a strip keeps it when its id survives', { skip: (!existsSync(EXE) && 'pf-host not built') || (!fx2 && 'no VST3 effect installed') }, async (t) => {
  const h = start();
  t.after(() => h.p.kill());
  await h.event('ready');
  assert.ok((await h.send('open', { type: 'null', buffer: 64 })).ok);
  assert.ok(
    (
      await h.send('strips', {
        list: [
          { id: 'a', inputs: [0] },
          { id: 'b', inputs: [1] }
        ]
      })
    ).ok
  );
  const a = await h.send('add', { strip: 'a', side: 'pre', index: 0, file: fx2.file, uid: fx2.uid });
  assert.ok(a.ok, a.error);
  assert.strictEqual((await h.send('add', { strip: 'nope', side: 'pre', index: 0, file: fx2.file, uid: fx2.uid })).ok, false, 'no such strip');
  assert.deepStrictEqual(
    (await h.send('rack')).pre.map((x) => x.slot),
    [a.slot],
    'no strip: the first'
  );
  assert.deepStrictEqual((await h.send('rack', { strip: 'b' })).pre, [], "b's rack is its own");
  assert.strictEqual((await h.send('bypass', { strip: 'b', slot: a.slot, on: true })).ok, false, "a's effect is not in b");
  assert.strictEqual((await h.send('getState', { strip: 'b', slot: a.slot })).ok, false);
  assert.ok((await h.send('getState', { strip: 'a', slot: a.slot })).ok);
  for (let k = 0; k < 7; k++) await h.send('add', { strip: 'b', side: 'post', index: 0, file: fx2.file, uid: fx2.uid });
  assert.deepStrictEqual([(await h.send('rack', { strip: 'b' })).post.length, (await h.send('rack', { strip: 'a' })).pre.length], [6, 1], '6 per side, per strip');
  assert.ok((await h.feed(500)).length > 48000 * 16 * 0.3, 'PCM keeps flowing through both racks');
  const st = await h.fresh('stats');
  assert.deepStrictEqual(
    st.strips.map((x) => [x.id, x.plugins]),
    [
      ['a', 1],
      ['b', 6]
    ],
    JSON.stringify(st.strips)
  );
  // reordered, b gone, c new: a keeps its rack, b's plug-ins are released
  assert.ok(
    (
      await h.send('strips', {
        list: [
          { id: 'c', inputs: [1] },
          { id: 'a', inputs: [0] }
        ]
      })
    ).ok
  );
  assert.deepStrictEqual(
    (await h.send('rack', { strip: 'a' })).pre.map((x) => x.slot),
    [a.slot],
    'a kept its rack'
  );
  assert.strictEqual((await h.send('rack', { strip: 'b' })).ok, false, 'b is gone');
  assert.deepStrictEqual((await h.send('rack')).pre, [], 'the first strip is c now, with an empty rack');
  assert.ok((await h.feed(300)).length > 0, 'still flowing');
});

test('console: no levels without strips; a hot call bus shows over 0 dBFS and reaches the page unclipped; the outputs stay clamped', NATIVE, async (t) => {
  const h = start();
  t.after(() => h.p.kill());
  await h.event('ready');
  let levels = 0;
  h.p.stdio[3].on('data', (d) => {
    levels += String(d).split('"event": "levels"').length - 1;
  });
  assert.ok((await h.send('open', { type: 'null', buffer: 64 })).ok);
  await sleep(300);
  assert.strictEqual(levels, 0, "the one-strip protocol has no levels events (today's page re-renders on any unknown event)");
  // three strips of the 0.05 tone at +18 dB: 1.19 summed, past full scale
  assert.ok((await h.send('strips', { list: ['a', 'b', 'c'].map((id) => ({ id, inputs: [0] })) })).ok);
  for (const id of ['a', 'b', 'c']) assert.ok((await h.send('mix', { strip: id, gain: 18, send: true })).ok);
  await until(async () => {
    const lv = await h.fresh('levels');
    assert.ok(near(lv.bus.call.peak, 20 * Math.log10(3 * 0.05 * 10 ** (18 / 20)), 0.3) && lv.bus.monitor.peak === -100, `call bus over 0 dBFS, monitor off: ${JSON.stringify(lv.bus)}`);
  });
  const hot = Math.max(...side(await h.feed(300), 0)) / 32768;
  assert.ok(near(hot, 3 * 0.05 * 10 ** (18 / 20), 0.01), `the PCM itself is unclipped (for the page's soft clip): ${hot}`);
  // the same strips monitored: over full scale on the bus, but the interface's outputs stay clamped at ±1
  for (const id of ['a', 'b', 'c']) assert.ok((await h.send('mix', { strip: id, monitor: true })).ok);
  assert.ok((await h.send('monitor', { on: true })).ok);
  const { outPeaks } = await h.fresh('stats');
  assert.ok(
    outPeaks.slice(0, 2).every((x) => x > 0.99 && x <= 1),
    `outputs 1 + 2 clamped at full scale: ${outPeaks}`
  );
  await until(async () => assert.ok((await h.fresh('levels')).bus.monitor.peak > 0, 'the monitor bus itself is over 0 dBFS'));
});

test('console: meters {on: false} stops the levels events (on by default), on brings them back', NATIVE, async (t) => {
  const h = start();
  t.after(() => h.p.kill());
  await h.event('ready');
  let levels = 0;
  h.p.stdio[3].on('data', (d) => {
    levels += String(d).split('"event": "levels"').length - 1;
  });
  assert.ok((await h.send('open', { type: 'null', buffer: 64 })).ok);
  assert.ok((await h.send('strips', { list: [{ id: 'a', inputs: [0] }] })).ok);
  assert.ok((await h.send('mix', { strip: 'a', send: true })).ok);
  await until(async () => assert.ok((await h.fresh('levels')).strips.a.peak > -60, 'levels flow by default'));
  assert.ok((await h.send('meters', { on: false })).ok);
  levels = 0;
  await sleep(400);
  assert.strictEqual(levels, 0, 'no levels events while off');
  assert.ok((await h.feed(100)).length > 0, 'the engine itself goes on');
  assert.ok((await h.send('meters', { on: true })).ok);
  await until(async () => assert.ok((await h.fresh('levels')).strips.a.peak > -60, 'levels again once on'));
});

test('console: 16 strips record 5 s with nothing dropped', NATIVE, async (t) => {
  const h = start();
  t.after(() => h.p.kill());
  await h.event('ready');
  const dir = mkdtempSync(path.join(os.tmpdir(), 'pf-16-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  assert.ok((await h.send('open', { type: 'null', buffer: 64 })).ok);
  const ids = Array.from({ length: 16 }, (_, k) => `s${k}`);
  assert.ok((await h.send('strips', { list: ids.map((id, k) => ({ id, inputs: k % 2 ? [k % 4] : [0, 1] })) })).ok);
  assert.ok((await h.send('jam.arm', { takes: ids.map((strip) => ({ strip, file: path.join(dir, `${strip}.wav`) })) })).ok);
  assert.ok((await h.send('jam.record', { on: true })).ok);
  await h.rec(5000);
  const t0 = Date.now();
  assert.ok((await h.send('jam.stop')).ok);
  t.diagnostic(`jam.stop answered in ${Date.now() - t0} ms`);
  const done = await h.event('take.done');
  assert.strictEqual(done.dropped, 0, 'nothing dropped on the way to disk');
  assert.strictEqual(done.takes.length, 16);
  const lens = done.takes.map((k) => readWav(k.file)[0].length);
  assert.ok(lens.every((n) => n === lens[0]) && lens[0] > 4 * 48000, `16 files, ${lens[0]} frames each`);
});

const lagFx = async (h) => {
  // a scanned effect that reports plug-in latency, added to strip a's rack
  for (const f of fxs) {
    const a = await h.send('add', { strip: 'a', side: 'pre', index: 0, file: f.file, uid: f.uid });
    if (a.ok && a.latencySamples > 0) return a;
    if (a.ok) await h.send('remove', { strip: 'a', slot: a.slot });
  }
  return null;
};
test(
  "console: a strip's plug-in latency delays the track (sent or not) and places only its own take",
  { skip: (!existsSync(EXE) && 'pf-host not built') || (!fxs.length && 'no VST3 effect installed') },
  async (t) => {
    const h = start();
    t.after(() => h.p.kill());
    await h.event('ready');
    const dir = mkdtempSync(path.join(os.tmpdir(), 'pf-lag-'));
    t.after(() => rmSync(dir, { recursive: true, force: true }));
    assert.ok((await h.send('open', { type: 'null', buffer: 64 })).ok);
    assert.ok(
      (
        await h.send('strips', {
          list: [
            { id: 'a', inputs: [2] },
            { id: 'b', inputs: [2] }
          ]
        })
      ).ok
    );
    const fx = await lagFx(h);
    if (!fx) return t.skip('no installed effect reports latency');
    const L = fx.latencySamples;
    t.diagnostic(`${fx.name}: ${L} samples`);
    assert.strictEqual((await h.fresh('stats')).trackDelaySamples, 128 + L, 'the track waits for the slowest rack');
    assert.ok((await h.send('mix', { strip: 'a', send: false })).ok);
    assert.strictEqual((await h.fresh('stats')).trackDelaySamples, 128 + L, "Send off doesn't move the track");
    assert.ok(
      (
        await h.send('jam.arm', {
          takes: [
            { strip: 'a', file: path.join(dir, 'a.wav') },
            { strip: 'b', file: path.join(dir, 'b.wav') }
          ]
        })
      ).ok
    );
    assert.ok((await h.send('jam.seek', { pos: 48000 })).ok && (await h.send('jam.record', { on: true })).ok);
    await h.rec(700);
    assert.ok((await h.send('jam.stop')).ok);
    const done = await h.event('take.done');
    assert.deepStrictEqual(
      done.takes.map((k) => [k.strip, k.latencySamples, one(k).start]),
      [
        ['a', 128 + L, 48000 - 128 - L],
        ['b', 128, 48000 - 128]
      ],
      'each take placed by its own rack'
    );
  }
);

test('console: a quit right after punch-out still finishes the FLAC (or leaves the whole WAV)', NATIVE, async (t) => {
  const h = start();
  t.after(() => h.p.kill());
  await h.event('ready');
  const dir = mkdtempSync(path.join(os.tmpdir(), 'pf-quit-flac-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const f = path.join(dir, 'q.flac');
  assert.ok((await h.send('open', { type: 'null', buffer: 64 })).ok);
  assert.ok((await h.send('jam.arm', { file: f })).ok && (await h.send('jam.record', { on: true })).ok);
  await h.rec(2000);
  assert.ok((await h.send('jam.stop')).ok);
  const exited = new Promise((r) => h.p.once('exit', r));
  h.p.stdin.end();
  assert.strictEqual(await Promise.race([exited, sleep(10000).then(() => 'timeout')]), 0);
  assert.ok((existsSync(f) && !existsSync(`${f}.wav`)) || readWav(`${f}.wav`)[0].length > 48000, 'the FLAC, or the whole WAV');
  assert.ok(!existsSync(path.join(dir, 'q.part.flac')), 'no half FLAC left');
});

// The built-in effects (pf-fx.h) in a strip's rack, no VST3 needed. The call carries only the strip (the track's Send
// off): input 1's 110 Hz tone (amplitude 0.05) for the EQ and the compressor; for the delay and the reverb, Loopback 1
// (input 3: output 1 back), where the monitor plays only a click track (the strip's own monitor is off: no feedback loop).
test('built-in effects: Reverb, Delay, EQ, Compressor: add with no file, 0 latency, JSON state, and each does its job', NATIVE, async (t) => {
  const h = start();
  const dir = mkdtempSync(path.join(os.tmpdir(), 'pf-fx-'));
  t.after(() => {
    h.p.kill();
    rmSync(dir, { recursive: true, force: true });
  });
  await h.event('ready');
  assert.ok((await h.send('open', { type: 'null', buffer: 64 })).ok);
  assert.ok((await h.send('strips', { list: [{ id: 'fx', inputs: [0] }] })).ok);
  assert.ok((await h.send('mix', { strip: 'fx', send: true })).ok && (await h.send('mix', { strip: 'track', send: false })).ok);
  const state = async (slot) => JSON.parse(Buffer.from((await h.send('getState', { strip: 'fx', slot })).state, 'base64').toString());
  const add = async (name, params) => {
    const a = await h.send('add', { strip: 'fx', side: 'pre', index: 0, uid: `builtin:${name}` });
    assert.ok(a.ok && a.slot > 0 && a.latencySamples === 0 && a.hasEditor && a.uid === `builtin:${name}`, JSON.stringify(a));
    assert.ok((await h.send('setState', { strip: 'fx', slot: a.slot, state: Buffer.from(JSON.stringify(params)).toString('base64') })).ok);
    return a;
  };
  const db = (a, b) => 20 * Math.log10(a / b);
  const rms = (x, a, b) => Math.sqrt(x.slice(a, b).reduce((s, v) => s + v * v, 0) / (b - a));
  const tone = async () => amp(side(await h.feed(1000), 0), 110);
  // the dry tone, once the PCM is past what was on its way before the last change (until)
  const dryTone = () =>
    until(async () => {
      const dry = await tone();
      assert.ok(near(dry, 0.05, 0.002), `${dry}`);
      return dry;
    });

  assert.strictEqual((await h.send('add', { strip: 'fx', side: 'pre', uid: 'builtin:nope' })).ok, false, 'an unknown built-in is refused');
  const names = { reverb: 'Reverb', delay: 'Delay', eq: 'EQ', compressor: 'Compressor' };
  for (const [uid, name] of Object.entries(names)) {
    const a = await add(uid, { mix: 5, nope: 1 });
    assert.strictEqual(a.name, name);
    const s = await state(a.slot);
    if ('mix' in s) assert.strictEqual(s.mix, 1, `${name}: a value past its range is clamped`);
    assert.ok(!('nope' in s) && Object.values(s).every(Number.isFinite), JSON.stringify(s));
    assert.ok((await h.send('setState', { strip: 'fx', slot: a.slot, state: Buffer.from('not json {').toString('base64') })).ok);
    assert.deepStrictEqual(await state(a.slot), s, `${name}: a state that isn't JSON changes nothing`);
    if (process.env.PF_EDITOR_TEST) {
      // its window: JUCE's generic sliders (pops up on screen, as the other editor tests)
      assert.ok((await h.send('editor', { strip: 'fx', slot: a.slot, show: true })).ok, `${name}'s window`);
      assert.ok((await h.send('editor', { strip: 'fx', slot: a.slot, show: false })).ok);
      assert.ok((await h.send('editor', { strip: 'fx', slot: a.slot, show: true })).ok);
      for (let i; (i = h.events.findIndex((x) => x.event === 'editor')) >= 0;) h.events.splice(i, 1);
      assert.ok((await h.send('remove', { strip: 'fx', slot: a.slot })).ok);
      assert.strictEqual((await h.event('editor')).slot, a.slot, `${name}: a window removed while shown says it closed`);
      continue;
    }
    assert.ok((await h.send('remove', { strip: 'fx', slot: a.slot })).ok);
  }

  await t.test('EQ: the mid band at 110 Hz +6 dB lifts the 110 Hz tone by 6 dB (±0.5)', async () => {
    const dry = await dryTone();
    const a = await add('eq', { mid: 6, freq: 110 });
    await until(async () => {
      const lift = db(await tone(), dry);
      assert.ok(Math.abs(lift - 6) <= 0.5, `${lift.toFixed(2)} dB`);
    });
    await h.send('remove', { strip: 'fx', slot: a.slot });
  });

  await t.test('Compressor: a tone 12 dB over the threshold at 4:1 comes out 9 dB down (±1)', async () => {
    const dry = await dryTone();
    const a = await add('compressor', { threshold: db(0.05, 1) - 12, ratio: 4, attack: 1, release: 1000, makeup: 0 });
    await until(async () => {
      const gr = db(await tone(), dry);
      assert.ok(Math.abs(gr + 9) <= 1, `${gr.toFixed(2)} dB`);
    });
    await h.send('remove', { strip: 'fx', slot: a.slot });
  });

  assert.ok((await h.send('route', { strip: 'fx', inputs: [2], outputs: [0, 1] })).ok && (await h.send('monitor', { on: true })).ok);
  await t.test('Delay: the echo of each click lands exactly 100 ms (4800 samples) later, at the mix level', async () => {
    const a = await add('delay', { time: 100, feedback: 0, mix: 0.5 });
    clickWav(path.join(dir, 'd.wav'), 48000, 1, 24000); // a click every 0.5 s
    assert.ok((await h.send('track', { load: path.join(dir, 'd.wav'), volume: 1, loop: true, seek: 0, play: true })).ok);
    await until(async () => {
      const x = side(await h.feed(1500), 0),
        at = clicks(x);
      const gaps = at.slice(1).map((v, i) => v - at[i]);
      assert.ok(gaps.filter((g) => g === 4800).length >= 2 && gaps.every((g) => g === 4800 || g === 19200), `clicks then echoes: ${gaps}`);
      assert.ok(
        at.every((i) => Math.abs(x[i] - 29000 / 2) < 300),
        `dry and echo each at half: ${at.map((i) => Math.round(x[i]))}`
      );
    });
    await h.send('track', { unload: true });
    await h.send('remove', { strip: 'fx', slot: a.slot });
  });

  await t.test('Reverb: a click leaves a tail, which decays more than 60 dB by 1.8 s', async () => {
    const a = await add('reverb', { size: 0.3, damping: 0.5, width: 1, mix: 0.5 });
    clickWav(path.join(dir, 'r.wav'), 48000, 4, 96000); // a click every 2 s
    assert.ok((await h.send('track', { load: path.join(dir, 'r.wav'), volume: 1, loop: true, seek: 0, play: true })).ok);
    await until(async () => {
      const x = side(await h.feed(4500), 0),
        heads = clicks(x, 3000).filter((p) => p + 91200 <= x.length);
      assert.ok(heads.length >= 1, `a whole click and tail: ${clicks(x, 3000)}`);
      for (const p of heads) {
        const early = rms(x, p + 2400, p + 12000),
          late = rms(x, p + 86400, p + 91200); // 50-250 ms, 1.8-1.9 s
        assert.ok(early > 20 && db(late, early) < -60, `tail ${early.toFixed(1)}, ${db(late, early).toFixed(1)} dB at 1.8 s`);
      }
    });
    await h.send('track', { unload: true });
    await h.send('remove', { strip: 'fx', slot: a.slot });
  });
});

// ---------- render: a MIDI region's bounce, offline on its own thread, with no device open
async function rendered(h, args) {
  const r = await h.send('render', args);
  assert.ok(r.ok, JSON.stringify(r));
  const d = await h.event('render.done');
  assert.strictEqual(d.render, args.render);
  return d;
}
test('render: the built-in sounds, each note on the sample it was sent, the same bytes twice, the tail cut; FLAC; stop; refusals', NATIVE, async (t) => {
  const h = start();
  t.after(() => h.p.kill());
  await h.event('ready');
  const dir = mkdtempSync(path.join(os.tmpdir(), 'pf-render-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const pre = 24000,
    k = 12000,
    length = 48000,
    base = { length, pre, tail: 480000 };
  const sounds = [
    ['keys', 60],
    ['bass', 36],
    ['pad', 60],
    ['drums', 36],
    ['drums', 38],
    ['drums', 42],
    ['drums', 49],
    ['drums', 51]
  ];
  for (const [kind, key] of sounds) {
    const name = `${kind}-${key}`,
      file = path.join(dir, `${name}.wav`);
    const c0 = cpuMs(h.p.pid),
      t0 = Date.now();
    const d = await rendered(h, { ...base, render: name, file, sound: { kind }, notes: [k, 24000, key, 100] });
    const ms = Date.now() - t0,
      cpu = cpuMs(h.p.pid) - c0;
    const [L, R] = readWav(file);
    assert.strictEqual(d.file, file);
    assert.ok(d.tail >= 0 && d.tail <= 480000 && d.end === pre + length + d.tail && L.length === d.end, `${name}: ${JSON.stringify(d)}, ${L.length} frames`);
    const first = L.findIndex((x, i) => x !== 0 || R[i] !== 0);
    assert.ok(first >= pre + k && first <= pre + k + 2, `${name}: first sound at ${first}, sent at ${pre + k}`); // nothing early
    assert.ok(d.peak > 0.05 && d.peak < 1, `${name}: peak ${d.peak}`);
    // the render's work, as pf-host's CPU time (its one render thread, no device open): idle, about its wall time; under
    // load the wall time also counts the wait for a core (1.93 s in 237 ms with every core shared, #459)
    t.diagnostic(`${name}: ${cpu} ms CPU, ${ms} ms wall`);
    assert.ok(cpu < d.end / 48 / 10, `${name}: rendered ${d.end / 48000} s with ${cpu} ms of CPU (over 10x real time)`);
  }
  // a closed hat is over within the region: no tail; a pad still sounding at the region's end: its tail cut at `tail`
  const hat = await rendered(h, { ...base, render: 'hat', file: path.join(dir, 'hat.wav'), sound: { kind: 'drums' }, notes: [k, 10, 42, 100] });
  assert.strictEqual(hat.tail, 0, 'a closed hat has no tail');
  assert.strictEqual(readWav(hat.file)[0].length, pre + length);
  const pad = await rendered(h, { ...base, tail: 4800, render: 'pad', file: path.join(dir, 'pad.wav'), sound: { kind: 'pad' }, notes: [0, 48000, 60, 100] });
  assert.deepStrictEqual([pad.tail, pad.end], [4800, pre + length + 4800], 'the tail stops at its cap');
  // a note past the region's end isn't played; one held past it is cut there (the release is the tail)
  const past = await rendered(h, { ...base, render: 'past', file: path.join(dir, 'past.wav'), sound: { kind: 'keys' }, notes: [length, 100, 60, 100] });
  assert.deepStrictEqual([past.peak, past.tail], [0, 0], "a note at the region's end plays nothing");
  // the same notes make the same bytes
  const again = await rendered(h, { ...base, render: 'again', file: path.join(dir, 'again.wav'), sound: { kind: 'keys' }, notes: [k, 24000, 60, 100] });
  assert.ok(readFileSync(again.file).equals(readFileSync(path.join(dir, 'keys-60.wav'))), 'a render is deterministic');
  // full velocity stacked: a soft clip keeps it under full scale
  for (const [kind, notes] of [
    ['keys', [0, 24000, 60, 127, 0, 24000, 64, 127, 0, 24000, 67, 127]],
    ['pad', [0, 24000, 48, 127, 0, 24000, 60, 127, 0, 24000, 67, 127]],
    ['drums', [0, 100, 36, 127, 0, 100, 49, 127, 0, 100, 38, 127]]
  ]) {
    const loud = await rendered(h, { ...base, render: `loud-${kind}`, file: path.join(dir, `loud-${kind}.wav`), sound: { kind }, notes });
    assert.ok(loud.peak > 0.3 && loud.peak < 1, `${kind} at 127, stacked: peak ${loud.peak}`);
  }
  // FLAC 24, converted from the WAV it writes first
  const flac = await rendered(h, { ...base, render: 'flac', file: path.join(dir, 'b.flac'), sound: { kind: 'drums' }, notes: [0, 100, 36, 127, 24000, 100, 38, 90] });
  assert.ok(flac.file.endsWith('b.flac') && readFileSync(flac.file).subarray(0, 4).toString() === 'fLaC' && !existsSync(`${flac.file}.wav`), JSON.stringify(flac));

  // one at a time; render.stop cancels (its file goes); refusals
  const slow = path.join(dir, 'slow.wav');
  assert.ok((await h.send('render', { render: 'slow', file: slow, length: 48000 * 30, rt: true, sound: { kind: 'pad' }, notes: [0, 48000, 60, 100] })).ok);
  const t0 = Date.now(); // the render runs on its own thread: commands still answer (it runs 30 s; under load a reply may take a moment)
  assert.ok((await h.send('stats')).ok, 'stats during a render');
  assert.ok(Date.now() - t0 < 5000, `stats took ${Date.now() - t0} ms during a render`);
  assert.match((await h.send('render', { ...base, render: 'two', file: path.join(dir, 'two.wav'), sound: { kind: 'keys' }, notes: [] })).error, /a render is running/);
  assert.strictEqual((await h.send('render.stop', { render: 'nope' })).ok, false, 'an unknown render');
  assert.ok((await h.send('render.stop', { render: 'slow' })).ok);
  assert.deepStrictEqual((({ render, error }) => ({ render, error }))(await h.event('render.error')), { render: 'slow', error: 'stopped' });
  assert.ok(!existsSync(slow), 'a stopped render leaves no file');
  const bad = [
    {},
    { file: 'rel.wav' },
    { file: path.join(dir, 'x.mp3') },
    { file: path.join(dir, 'keys-60.wav') }, // no id, not absolute, not FLAC/WAV, exists
    { length: 0 },
    { length: 1.5 },
    { pre: 48000 * 3 },
    { tail: -1 },
    { rt: 'yes' },
    { notes: [0, 1, 60] },
    { notes: [0, 0, 60, 100] },
    { notes: [0, 1, 128, 100] },
    { notes: [0, 1, 60, 0] },
    { notes: [-1, 1, 60, 1] },
    { notes: 'x' },
    { notes: Array(4097 * 4).fill(1) },
    { sound: { kind: 'tuba' } },
    { sound: { plugin: { file: path.join(dir, 'none.vst3') } } }
  ];
  for (const b of bad) {
    const r = await h.send('render', {
      render: 'bad',
      file: path.join(dir, 'bad.wav'),
      ...base,
      sound: { kind: 'keys' },
      notes: [],
      ...(b.file === undefined && !Object.keys(b).length && { render: '' }),
      ...b
    });
    assert.strictEqual(r.ok, false, `refused: ${JSON.stringify(b).slice(0, 80)}`);
  }
  if (fxs[0])
    assert.match(
      (await h.send('render', { ...base, render: 'fx', file: path.join(dir, 'bad.wav'), sound: { plugin: { file: fxs[0].file } }, notes: [] })).error,
      /no instrument/,
      'an effect is no instrument'
    );
  assert.ok(!existsSync(path.join(dir, 'bad.wav')));
  // refused while a take records (it would compete for the CPU), fine again after
  const take = path.join(dir, 'take.wav');
  assert.ok((await h.send('open', { type: 'null', buffer: 64 })).ok);
  // a take starting stops a render (its file goes)
  assert.ok((await h.send('render', { render: 'cut', file: slow, length: 48000 * 30, rt: true, sound: { kind: 'pad' }, notes: [0, 48000, 60, 100] })).ok);
  assert.ok((await h.send('jam.arm', { file: take })).ok && (await h.send('jam.record', { on: true })).ok);
  assert.deepStrictEqual((({ render, error }) => ({ render, error }))(await h.event('render.error')), { render: 'cut', error: 'stopped' });
  assert.ok(!existsSync(slow), 'the stopped render leaves no file');
  assert.match((await h.send('render', { ...base, render: 'rec', file: path.join(dir, 'rec.wav'), sound: { kind: 'keys' }, notes: [] })).error, /Bounce after the take/);
  assert.ok((await h.send('jam.record', { on: false })).ok);
  await h.event('take.done');
  await rendered(h, { ...base, render: 'rec', file: path.join(dir, 'rec.wav'), sound: { kind: 'keys' }, notes: [0, 4800, 64, 80] });
});

// #514: a rebounce, offline: a dry file through a rack (the built-in EQ and Delay) sounds as the realtime take of the same
// clip through the same rack on a jam-input strip (#480), sample for sample
test(
  'render: a rebounce of a file through the built-in EQ and Delay, offline, is the realtime take of that clip through the same rack within -90 dBFS, on the same sample (#514)',
  NATIVE,
  async (t) => {
    const h = start('--test');
    t.after(() => h.p.kill());
    await h.event('ready');
    const dir = mkdtempSync(path.join(os.tmpdir(), 'pf-rebounce-'));
    t.after(() => rmSync(dir, { recursive: true, force: true }));
    const f = (n) => path.join(dir, n);
    // 2 s mono: a 300 Hz tone with a click every 0.1 s
    const n = 96000,
      b = Buffer.alloc(44 + n * 2);
    wavHeader(n * 2, 1, 16, 48000).copy(b);
    for (let i = 0; i < n; i++) b.writeInt16LE(i % 4800 ? Math.round(6000 * Math.sin((2 * Math.PI * 300 * i) / 48000)) : 29000, 44 + i * 2);
    writeFileSync(f('dry.wav'), b);
    const states = { eq: { low: 4, mid: -6, freq: 800, high: 3 }, delay: { time: 60, feedback: 0.4, mix: 0.5 } };
    const chain = Object.entries(states).map(([k, v]) => ({ uid: `builtin:${k}`, state: Buffer.from(JSON.stringify(v)).toString('base64') }));
    // realtime: the clip on track 0's dry pair, its strip's rack the same two, a take of that strip
    assert.ok((await h.send('open', { type: 'null', buffer: 64 })).ok);
    assert.ok((await h.send('strips', { list: [{ id: 'dry', inputs: [128] }] })).ok);
    for (const [k, e] of Object.entries(chain)) {
      const a = await h.send('add', { strip: 'dry', side: 'post', index: Number(k), uid: e.uid });
      assert.ok(a.ok && (await h.send('setState', { strip: 'dry', slot: a.slot, state: e.state })).ok, JSON.stringify(a));
    }
    await sleep(300); // the EQ's and the delay's glides to their settings
    assert.ok((await h.send('jam.load', { tracks: [{ clips: [{ file: f('dry.wav'), start: 2400, dry: true }] }] })).ok);
    assert.ok((await h.send('jam.arm', { takes: [{ strip: 'dry', file: f('rt.wav') }] })).ok);
    assert.ok((await h.send('jam.seek', { pos: 0 })).ok && (await h.send('jam.record', { on: true })).ok);
    await h.rec(3000);
    assert.ok((await h.send('jam.stop')).ok);
    const [take] = (await h.event('take.done')).takes,
      x = readWav(take.file),
      at = one(take).start - one(take).in; // timeline p is x[p - at]
    // offline: the same file through the same chain, the region from its sample 0
    const d = await rendered(h, { render: 'rb', file: f('off.wav'), length: n, source: { file: f('dry.wav') }, chain, tail: 48000 });
    const y = readWav(d.file);
    let most = 0,
      level = 0;
    for (let k = 0; k < n + 24000 && 2400 + k - at < x[0].length; k++)
      for (const c of [0, 1]) {
        most = Math.max(most, Math.abs(y[c][d.pre + k] - x[c][2400 + k - at]));
        level = Math.max(level, Math.abs(y[c][d.pre + k]));
      }
    t.diagnostic(`offline vs realtime: the most apart ${most}, level ${level}, pre ${d.pre}, end ${d.end}`);
    assert.ok(level > 0.3 && most < 3.1623e-5, `the offline rebounce is the realtime one, sample for sample (${most} apart)`);
    assert.ok(d.tail > 0 && d.latencySamples === 0, `the delay's echoes kept as its tail: ${JSON.stringify(d)}`);
    // refusals: a missing file, a source past its end, an unknown effect
    for (const [args, re] of [
      [{ source: { file: f('none.wav') }, chain }, /not an audio file/],
      [{ source: { file: f('dry.wav'), in: n }, chain }, /source.in/],
      [{ source: { file: f('dry.wav') }, chain: [{ uid: 'builtin:nope' }] }, /no built-in effect/]
    ])
      assert.match((await h.send('render', { render: 'x', file: f('x.wav'), length: n, ...args })).error, re);
  }
);

// native-host.ts (main) over pf-host: one render at a time; pf-host dying mid-render leaves no file, tells the page and
// strikes the instrument in flight like an effect being added (a second crash in a row takes it out)
test('render through main: one at a time; pf-host killed mid-render: no files left, render.error, the instrument struck', NATIVE, async (t) => {
  const dir = mkdtempSync(path.join(os.tmpdir(), 'pf-main-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  require.cache[require.resolve('electron')] = {
    loaded: true,
    exports: { app: { isPackaged: false, getPath: () => dir }, BrowserWindow: {}, dialog: {}, ipcMain: {}, MessageChannelMain: {}, nativeImage: {}, shell: {} }
  };
  const { native, nativeRun, nativeStop } = require('../desktop/native-host.ts');
  t.after(nativeStop);
  const events = [];
  native.owner = { isDestroyed: () => false, send: (ch, ev) => events.push(ev) };
  const args = { render: 'slow', length: 48000 * 30, rt: true, sound: { kind: 'pad' }, notes: [0, 48000, 60, 100] };
  assert.ok((await nativeRun('jam.render', args)).ok);
  await assert.rejects(nativeRun('jam.render', { ...args, render: 'two' }), /a render is running/);
  const file = path.join(dir, 'jam-cache', 'r-slow.flac');
  for (let i = 0; i < 50 && !existsSync(`${file}.wav`); i++) await sleep(100);
  assert.ok(existsSync(`${file}.wav`), 'it is writing');
  native.rendering.plugin = { uid: 'inst', name: 'Big Sampler' }; // as for a plug-in instrument (none needed to crash)
  const proc = native.proc;
  proc.kill('SIGKILL');
  await new Promise((r) => (native.proc === proc ? proc.once('exit', () => setImmediate(r)) : r()));
  assert.deepStrictEqual(
    events.filter((e) => e.event === 'render.error'),
    [{ event: 'render.error', render: 'slow', error: 'the guitar engine stopped' }]
  );
  for (const f of [file, `${file}.wav`, file.replace(/\.flac$/, '.part.flac')]) assert.ok(!existsSync(f), `${path.basename(f)} is gone`);
  assert.strictEqual(native.suspect, 'inst', 'the instrument has its first strike');
  assert.ok(
    events.some((e) => e.event === 'error' && /Big Sampler may have stopped/.test(e.message)),
    JSON.stringify(events)
  );
  // a plug-in instrument renders in a pf-host of its own (it loads on that one's message thread): the engine's isn't it
  native.plugins = { plugins: [{ inst: true, cid: 'c0', name: 'Fake', vendor: 'v', file: path.join(dir, 'none.vst3'), uid: 'u0' }], bad: [] };
  await nativeRun('stats');
  const engine = native.proc;
  const apart = nativeRun('jam.render', { ...args, render: 'apart', sound: { kind: 'plugin', cid: 'c0', name: 'Fake' } });
  apart.catch(() => {});
  for (const t0 = Date.now(); !native.rendering?.proc && Date.now() - t0 < 10000;) await sleep(10);
  assert.ok(native.rendering?.proc && native.rendering.proc !== engine, 'its own process');
  await assert.rejects(apart, /no instrument/);
  assert.strictEqual(native.rendering, null, 'done: the next may start');
  assert.ok(native.proc === engine && (await nativeRun('stats')), 'the engine still runs and answers');
  // stopped at once: rejected as stopped, no files, no strike; killed (a crash): render.error and the instrument struck
  const fake = { ...args, sound: { kind: 'plugin', cid: 'c0', name: 'Fake' } },
    struck = native.suspect;
  const stopped = nativeRun('jam.render', { ...fake, render: 'stop1' });
  stopped.catch(() => {});
  for (const t0 = Date.now(); !native.rendering?.apart && Date.now() - t0 < 10000;) await sleep(5); // polled finely: stopped before it fails
  await nativeRun('jam.render.stop', { render: 'stop1' });
  await assert.rejects(stopped, /^Error: stopped$/);
  const f1 = path.join(dir, 'jam-cache', 'r-stop1.flac');
  for (const f of [f1, `${f1}.wav`, f1.replace(/\.flac$/, '.part.flac')]) assert.ok(!existsSync(f), `${path.basename(f)} is gone`);
  assert.strictEqual(native.rendering, null);
  assert.strictEqual(native.suspect, struck, 'a stop strikes nothing');
  events.length = 0;
  const crashed = nativeRun('jam.render', { ...fake, render: 'crash1' });
  crashed.catch(() => {});
  for (const t0 = Date.now(); !native.rendering?.proc && Date.now() - t0 < 10000;) await sleep(5);
  const child = native.rendering.proc;
  child.kill();
  await assert.rejects(crashed, /Fake stopped/);
  assert.strictEqual(native.suspect, 'u0', 'the instrument struck');
  assert.ok(
    events.some((e) => e.event === 'render.error' && e.render === 'crash1'),
    JSON.stringify(events)
  );
});

// an installed VST3 instrument; on a Mac without one, Apple's own DLS synth (an AU: the same hosting path)
const inst = insts[0] ?? (process.platform === 'darwin' && { name: 'DLSMusicDevice', file: 'AudioUnit:Synths/aumu,dls ,appl', uid: '' });
test('render: an installed plug-in instrument, its latency compensated', { skip: (!existsSync(EXE) && 'pf-host not built') || (!inst && 'no VST3 instrument installed') }, async (t) => {
  const h = start();
  t.after(() => h.p.kill());
  await h.event('ready');
  const dir = mkdtempSync(path.join(os.tmpdir(), 'pf-render-vst-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const pre = 24000,
    k = 24000,
    length = 96000;
  const d = await rendered(h, { render: 'vst', file: path.join(dir, 'v.wav'), length, pre, sound: { plugin: { file: inst.file, uid: inst.uid } }, notes: [k, 24000, 60, 110] });
  const [L, R] = readWav(d.file);
  assert.ok(L.length === d.end && d.end >= pre + length && d.latencySamples >= 0, JSON.stringify(d));
  // a plug-in may make noise of its own; its note starts within 10 ms of where it was sent, never before, past its latency
  const first = onsets(
    L.map((x, i) => Math.max(Math.abs(x), Math.abs(R[i]))),
    0.01
  ).find((i) => i >= pre);
  assert.ok(d.peak === 0 || (first >= pre + k - 48 && first <= pre + k + 480), `${inst.name}: sound at ${first}, sent at ${pre + k}`);
  assert.strictEqual(
    (await h.send('render', { render: 'fx', file: path.join(dir, 'fx.wav'), length, sound: { plugin: { file: inst.file, uid: 'VST3-nope' } }, notes: [] })).ok,
    false,
    'another uid is refused'
  );
});

test('voice bus: a bus-1 strip only on stdout channels 3 + 4, a bus-0 strip and the track only on 1 + 2', NATIVE, async (t) => {
  const h = start();
  t.after(() => h.p.kill());
  await h.event('ready');
  const dir = mkdtempSync(path.join(os.tmpdir(), 'pf-bus-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  clickWav(path.join(dir, 'a.wav'), 48000, 3, 4800);
  assert.ok((await h.send('open', { type: 'null', buffer: 64 })).ok);
  for (const bus of [2, -1, '1', 0.5, true]) assert.strictEqual((await h.send('strips', { list: [{ id: 'a', inputs: [0], bus }] })).ok, false, `bus ${bus} refused`);
  const s = await h.send('strips', {
    list: [
      { id: 'guitar', inputs: [0] },
      { id: 'vocal', inputs: [1], bus: 1 }
    ]
  });
  assert.deepStrictEqual(s.strips, [
    { id: 'guitar', inputs: [0], bus: 0 },
    { id: 'vocal', inputs: [1], bus: 1 }
  ]);
  for (const strip of ['guitar', 'vocal']) assert.ok((await h.send('mix', { strip, send: true })).ok); // new strips start unsent
  await until(async () => {
    const b = await h.feed(600);
    const [L0, R0, L1, R1] = [0, 1, 2, 3].map((c) => side(b, c));
    assert.ok(
      [L0, R0].every((x) => near(amp(x, 110), 0.05) && amp(x, 220) < 2e-4),
      `bus 0: the guitar (110 Hz) alone: ${amp(L0, 110)} ${amp(L0, 220)}`
    );
    assert.ok(
      [L1, R1].every((x) => near(amp(x, 220), 0.05) && amp(x, 110) < 2e-4),
      `bus 1: the vocal (220 Hz) alone: ${amp(L1, 220)} ${amp(L1, 110)}`
    );
  });
  const lv = await h.fresh('levels');
  assert.ok(near(lv.bus.call.peak, -26, 0.3) && near(lv.bus.voice.peak, -26, 0.3), JSON.stringify(lv.bus));
  // the jam timeline (the track bus) rides bus 0 only
  assert.ok((await h.send('mix', { strip: 'guitar', send: false })).ok && (await h.send('mix', { strip: 'vocal', send: false })).ok);
  assert.ok((await h.send('jam.load', { tracks: [{ clips: [{ file: path.join(dir, 'a.wav'), start: 0 }] }] })).ok && (await h.send('jam.play')).ok);
  await until(async () => {
    const c = await h.feed(800);
    assert.ok(clicks(side(c, 0)).length >= 5, 'the track on bus 0');
    assert.ok(side(c, 2).every((v) => v === 0) && side(c, 3).every((v) => v === 0), 'bus 1: exact silence (no track, the vocal not sent)');
  });
  assert.ok((await h.send('jam.stop')).ok);
});

test(
  'aux device: the null aux (its clock 0.05% fast) beside the null device: inputs from 64, drift-corrected with no underruns, takes placed in time with the guitar, off and close',
  NATIVE,
  async (t) => {
    const h = start();
    t.after(() => h.p.kill());
    busySince();
    await h.event('ready');
    const dir = mkdtempSync(path.join(os.tmpdir(), 'pf-aux-'));
    t.after(() => rmSync(dir, { recursive: true, force: true }));
    const f = (n) => path.join(dir, n);
    clickWav(f('a.wav'), 48000, 3, 4800);
    const onA = (p) => (p - 2400) % 4800 === 0;
    const open = await h.send('open', { type: 'null', buffer: 64 });
    assert.ok(open.ok && open.mainInputs === 4 && open.aux === null && open.auxLatencySamples === 0 && open.inputNames.length === 4, JSON.stringify(open));
    assert.strictEqual((await h.send('aux', { type: 'nope', device: 'x' })).ok, false, 'no such type');
    const aux = await h.send('aux', { type: 'null', device: 'Test mic' });
    assert.ok(aux.ok, aux.error);
    assert.deepStrictEqual([aux.mainInputs, aux.aux, aux.inputNames.slice(4)], [4, 'Test mic', ['Test mic: 330 Hz', 'Test mic: 440 Hz + Out 1']]);
    assert.deepStrictEqual(aux.inputNames.slice(0, 4), open.inputNames);
    assert.ok(aux.auxLatencySamples > 64, JSON.stringify(aux));
    t.diagnostic(`auxLatencySamples ${aux.auxLatencySamples}`);

    // a strip on aux channel 1 (input 64: the aux device's are 64 on): the 330 Hz tone at the engine's clock, continuously
    assert.ok(
      (
        await h.send('strips', {
          list: [
            { id: 'guitar', inputs: [0] },
            { id: 'vocal', inputs: [64], bus: 1 }
          ]
        })
      ).ok
    );
    for (const strip of ['guitar', 'vocal']) assert.ok((await h.send('mix', { strip, send: true })).ok); // new strips start unsent
    // settling: on a jittery host (macOS CI's VM) the FIFO margin doubles at each underrun in its first 10 s, then freezes:
    // wait until 3 s pass with none (at most 20 s), so the drift steer has settled at the final fill too
    for (let t0 = Date.now(), last = -1, since = Date.now(); Date.now() - since < 3000 && Date.now() - t0 < 20000; await sleep(500)) {
      const u = (await h.fresh('stats')).aux.underruns;
      if (u !== last) {
        last = u;
        since = Date.now();
      }
    }
    const before = (await h.fresh('stats')).aux,
      fed = h.feed(10500),
      polls = [];
    for (const t0 = Date.now(); Date.now() - t0 < 9500; await sleep(500)) polls.push((await h.fresh('stats')).aux);
    const b = await fed;
    const after = (await h.fresh('stats')).aux;
    t.diagnostic(`aux before ${JSON.stringify(before)}, after ${JSON.stringify(after)}`);
    const v = side(b, 2),
      g = side(b, 0);
    assert.ok(v.length > 48000 * 9.5, `${v.length} frames`);
    const wins = Array.from({ length: Math.floor(v.length / 4800) }, (_, k) => amp(v.slice(k * 4800, (k + 1) * 4800), 330));
    t.diagnostic(`330 Hz per 0.1 s: min ${Math.min(...wins).toFixed(4)} max ${Math.max(...wins).toFixed(4)} over ${wins.length}`);
    const bad = wins.filter((a) => !near(a, 0.05, 0.003)).length;
    assert.ok(bad <= (loose(t) ? 2 : 0), `the vocal: 330 Hz in every 0.1 s, no gap: ${bad} bad windows`);
    assert.strictEqual(hz(v), 330, '330 Hz at 48 kHz: the drift resampled away');
    assert.ok(near(amp(g, 110), 0.05) && amp(g, 330) < 2e-4, 'the guitar on bus 0 untouched');
    assert.ok(after.underruns - before.underruns <= (loose(t) ? 2 : 0) && after.overruns === before.overruns, `no underruns or overruns after settling: ${JSON.stringify([before, after])}`);
    // no drift (owner): the steer's slow part (its PI integral) settles at the aux clock's 0.05%, and the ratio actually used
    // over the window (aux frames read per engine frame) averages it. Not one ratio reading: its fast part swings with the fill.
    const late = polls.slice(-6).map((x) => x.steer),
      avg = (after.in - before.in) / (after.out - before.out);
    t.diagnostic(`steer over the last 3 s: ${late.join(' ')}; average ratio ${avg}`);
    assert.ok(
      late.every((x) => Math.abs(x - 1.0005) <= 2e-4),
      `the steer settles at the aux clock (0.05% fast): ${late.join(' ')}`
    );
    assert.ok(Math.abs(avg - 1.0005) <= 3e-4, `the ratio over 10 s averages the aux clock's 0.05%: ${avg}`);
    assert.ok(after.fill < 1024, `the fill stays within the null aux's cap (960): ${after.fill}`);
    assert.ok(Math.abs(after.fill - before.fill) < 480, `no drift: the fill (the vocal's delay) holds within 10 ms over 10 s: ${before.fill} → ${after.fill}`);

    // a take of two strips: the guitar on the main loopback (input 3: out 1 back), the vocal on the aux mic (input 65: it
    // hears out 1 too, on its own clock): the timeline's clicks land in the same place in both
    assert.ok(
      (
        await h.send('strips', {
          list: [
            { id: 'guitar', inputs: [2] },
            { id: 'vocal', inputs: [65], bus: 1 }
          ]
        })
      ).ok
    );
    assert.ok((await h.send('jam.load', { tracks: [{ clips: [{ file: f('a.wav'), start: 2400 }] }] })).ok);
    assert.ok((await h.send('monitor', { on: true })).ok, 'the track on out 1, no strip monitored');
    await sleep(500);
    // macOS CI's VM wakes the null aux's clock thread late, in bursts, so its samples are older than the FIFO's fill says
    // (VM clock-thread jitter: 1.5-4.5 ms seen there, 17-20 samples on Windows); a real device's callbacks report their own latency.
    // With every core shared, one burst can still put a click 643 samples off (#459): a busy machine gets 3 takes for the
    // vocal's placement, each with the same tolerance; the guitar's is exact in every one, and an idle machine gets one take.
    const slack = loose(t),
      tol = slack ? 288 : 96;
    for (let i = 1, tries = slack ? 3 : 1; ; i++) {
      assert.ok(
        (
          await h.send('jam.arm', {
            takes: [
              { strip: 'guitar', file: f(`g${i}.wav`) },
              { strip: 'vocal', file: f(`v${i}.wav`) }
            ]
          })
        ).ok
      );
      assert.ok((await h.send('jam.seek', { pos: 24000 })).ok && (await h.send('jam.record', { on: true })).ok);
      await h.rec(1500);
      assert.ok((await h.send('jam.stop')).ok);
      const done = await h.event('take.done');
      assert.strictEqual(done.dropped, 0);
      const [gt, vt] = done.takes;
      t.diagnostic(`take ${i}: guitar ${gt.latencySamples} ${JSON.stringify(gt.passes)}, vocal ${vt.latencySamples} ${JSON.stringify(vt.passes)}`);
      const gh = takeClicks(gt);
      assert.ok(gh.length >= 8 && gh.every(onA), `the guitar's clicks exactly on the timeline's: ${gh}`);
      const vh = (() => {
        const c = one(vt);
        return clicks(readWav(vt.file)[0], 0.15).map((k) => c.start + k - c.in);
      })();
      const err = vh.map((p) => p - (2400 + 4800 * Math.round((p - 2400) / 4800)));
      t.diagnostic(`take ${i}: vocal placement error (samples): ${err}`);
      const ok = vh.length >= 8 && err.every((e) => Math.abs(e) <= tol);
      if (ok || i === tries) {
        assert.ok(ok, `the vocal's within ${tol / 48} ms of the guitar's (take ${i} of ${tries}): ${err}`);
        break;
      }
    }

    // aux off and close while the vocal uses it: it goes silent, nothing breaks
    const off = await h.send('aux', { off: true });
    assert.ok(off.ok && off.aux === null && off.inputNames.length === 4, JSON.stringify(off));
    await until(async () => {
      const s = await h.feed(500);
      assert.ok(side(s, 2).every((x) => x === 0) && side(s, 0).length > 48000 * 0.3, 'the vocal silent, the feed flowing');
    });
    assert.ok((await h.send('aux', { type: 'null' })).ok);
    assert.ok((await h.send('close')).ok);
    assert.strictEqual((await h.send('stats')).aux, null, 'close closes the aux device too');
    assert.ok((await h.send('open', { type: 'null', buffer: 64 })).ok && (await h.send('aux', { type: 'null' })).ok);
    assert.ok((await h.feed(300)).length > 0, 'reopened');
  }
);

test('aux device at 44.1 kHz (a MacBook mic): resampled into the 48 kHz engine, its tone at its pitch, drift-corrected', NATIVE, async () => {
  const h = start();
  busySince();
  try {
    await h.event('ready');
    assert.ok((await h.send('open', { type: 'null', buffer: 64 })).ok);
    assert.strictEqual((await h.send('aux', { type: 'null', rate: 8000 })).ok, false, 'rate out of range refused');
    const aux = await h.send('aux', { type: 'null', device: 'Mac mic', rate: 44100 });
    assert.ok(aux.ok && aux.auxLatencySamples > 64, JSON.stringify(aux));
    assert.ok((await h.send('strips', { list: [{ id: 'vocal', inputs: [64], bus: 1 }] })).ok);
    assert.ok((await h.send('mix', { strip: 'vocal', send: true })).ok);
    await sleep(4000); // settling
    const b = await h.feed(3000),
      st = (await h.fresh('stats')).aux,
      v = side(b, 2);
    assert.strictEqual(st.rate, 44100);
    assert.strictEqual(hz(v), 330, '330 Hz at 48 kHz, not 330 × 48/44.1');
    const wins = Array.from({ length: Math.floor(v.length / 4800) }, (_, k) => amp(v.slice(k * 4800, (k + 1) * 4800), 330)).sort((x, y) => x - y);
    assert.ok(near(wins[wins.length >> 1], 0.05, 0.003), `its level (the median 0.1 s): ${wins[wins.length >> 1]}`);
    let steer = st.steer; // the steer's slow part converging: polled up to 10 s
    for (let k = 0; k < 50 && Math.abs(steer - 1.0005) > 2e-4; k++) {
      await sleep(200);
      steer = (await h.fresh('stats')).aux.steer;
    }
    assert.ok(Math.abs(steer - 1.0005) <= 2e-4, `the steer at the clock's 0.05%: ${steer}`);
  } finally {
    h.p.kill();
  }
});

test(
  "aux device: after a step in its fill (a lost buffer, a stalled engine) the steer's slow part holds (no windup): the fill comes home without overshooting, the learned 0.05% stays",
  NATIVE,
  async (t) => {
    const h = start('--test');
    try {
      await h.event('ready');
      assert.ok((await h.send('open', { type: 'null', buffer: 64 })).ok);
      assert.strictEqual((await h.send('auxNudge', { frames: -300 })).ok, false, 'no aux open: refused');
      assert.ok((await h.send('aux', { type: 'null', device: 'Test mic' })).ok);
      assert.strictEqual((await h.send('auxNudge', { frames: 1.5 })).ok, false, 'whole frames only');
      assert.ok((await h.send('strips', { list: [{ id: 'vocal', inputs: [64], bus: 1 }] })).ok);
      assert.ok((await h.send('mix', { strip: 'vocal', send: true })).ok);
      const aux = async () => (await h.send('stats')).aux;
      // settled first: 3 s with no underrun (the margin frozen), then the steer at the clock's 0.05% (at most 30 s in all)
      for (let t0 = Date.now(), last = -1, since = Date.now(); Date.now() - since < 3000 && Date.now() - t0 < 20000; await sleep(500)) {
        const u = (await aux()).underruns;
        if (u !== last) {
          last = u;
          since = Date.now();
        }
      }
      // (a loaded host, macOS CI: its null clocks skip, small real steps that hold the slow part often, so it learns slower)
      for (let t0 = Date.now(); Math.abs((await aux()).steer - 1.0005) > 1e-4 && Date.now() - t0 < 30000;) await sleep(250);
      for (const frames of [-300, 300]) {
        // -300: a lost buffer (the fill drops); 300: the engine stalls 6 ms (the fill rises)
        const base = [];
        for (let k = 0; k < 8; k++, await sleep(250)) base.push((await aux()).fill);
        const target = base.reduce((a, x) => a + x, 0) / base.length,
          noise = Math.max(...base.map((x) => Math.abs(x - target)));
        const { underruns: u0, steer: s0 } = await aux();
        assert.ok((await h.send('auxNudge', { frames })).ok);
        const seen = [];
        let mid;
        for (const t0 = Date.now(); Date.now() - t0 < 25000; await sleep(250)) {
          const a = await aux();
          seen.push({ t: Date.now() - t0, fill: a.fill - target, steer: a.steer });
          if (!mid && Date.now() - t0 >= 15000) mid = a;
        }
        const end = await aux(),
          avg = (end.in - mid.in) / (end.out - mid.out);
        const left = seen.findIndex((x) => Math.abs(x.fill) > 150),
          back = seen.slice(left).find((x) => Math.abs(x.fill) <= 48),
          after = seen.slice(seen.indexOf(back));
        // an overshoot is a slow swing past the target: 1 s means, not a single reading (a loaded machine's jitter)
        const over = back ? Math.max(0, ...after.slice(3).map((x, i) => (-Math.sign(frames) * (after[i].fill + after[i + 1].fill + after[i + 2].fill + x.fill)) / 4)) : NaN;
        const dev = Math.max(...seen.map((x) => Math.abs(x.steer - s0))); // windup: what the step moved the slow part
        t.diagnostic(
          `step ${frames}: fill ${Math.round(target)} back within 48 after ${back?.t} ms, overshoot ${over} (noise before ${noise.toFixed(0)}); steer ${s0.toFixed(5)} → ${seen
            .map((x) => x.steer.toFixed(5))
            .filter((x, i) => i % 8 === 0)
            .join(' ')} (max off ${dev.toExponential(2)}); fill ${seen
            .filter((x, i) => i % 4 === 0)
            .map((x) => Math.round(x.fill))
            .join(' ')}; average ratio over the last 10 s ${avg}`
        );
        assert.strictEqual(end.underruns, u0, 'the step made no underrun');
        assert.ok(left >= 0, `step ${frames}: the fill moved: ${JSON.stringify(seen.slice(0, 4))}`);
        assert.ok(back && back.t < 15000, `step ${frames}: the fill comes back within 48 frames of its target in 15 s: ${back?.t}`);
        assert.ok(over <= 96 + noise, `step ${frames}: the fill doesn't overshoot past its target by more than 96 frames (2 ms) beyond its noise before (${noise}): ${over}`);
        assert.ok(dev <= 2e-4, `step ${frames}: the steer's slow part doesn't wind up (the old one swung 5e-4 to 14e-4): moved ${dev}`);
        assert.ok(
          seen.filter((x) => x.t >= 15000).every((x) => Math.abs(x.steer - 1.0005) <= 2e-4),
          `step ${frames}: the steer settled at the clock's 0.05% within 15 s`
        );
        assert.ok(Math.abs(avg - 1.0005) <= 3e-4, `step ${frames}: the ratio over the last 10 s averages the clock's 0.05%: ${avg}`);
      }
    } finally {
      h.p.kill();
    }
  }
);

test('aux device at 96 kHz: low-passed before the resampler, so a 30 kHz tone never folds back (below -40 dBFS) while 1 kHz passes', NATIVE, async (t) => {
  const h = start();
  try {
    await h.event('ready');
    assert.ok((await h.send('open', { type: 'null', buffer: 64 })).ok);
    const level = async (tone) => {
      assert.ok((await h.send('aux', { type: 'null', device: 'Hi-res mic', rate: 96000, tone })).ok);
      assert.ok((await h.send('strips', { list: [{ id: 'vocal', inputs: [64], bus: 1 }] })).ok);
      assert.ok((await h.send('mix', { strip: 'vocal', send: true })).ok);
      await sleep(3000); // settling
      const v = side(await h.feed(2000), 2);
      // the level: the median 0.1 s window (a null-clock gap under load would drag a whole-window DFT down)
      const wins = Array.from({ length: Math.floor(v.length / 4800) }, (_, k) => amp(v.slice(k * 4800, (k + 1) * 4800), tone)).sort((x, y) => x - y);
      return { rms: Math.sqrt(v.reduce((s, x) => s + x * x, 0) / v.length) / 32768, at: wins[wins.length >> 1] };
    };
    const hi = await level(30000),
      lo = await level(1000);
    const db = (x) => 20 * Math.log10(x);
    t.diagnostic(`30 kHz in at -26 dBFS: ${db(hi.rms).toFixed(1)} dBFS out; 1 kHz: ${lo.at.toFixed(4)}`);
    assert.ok(db(hi.rms) < -40, `no alias: ${db(hi.rms).toFixed(1)} dBFS`);
    assert.ok(near(lo.at, 0.05, 0.003), `1 kHz passes: ${lo.at}`);
  } finally {
    h.p.kill();
  }
});
