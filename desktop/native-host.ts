// The native guitar engine's supervisor (moved out of main.ts): pf-host, its strips, racks, mixes, crash restarts, the
// plug-in scan, its PCM ports, and the jam room's commands to it. main.ts calls ipc() in app.whenReady.
import electron from 'electron';
import path from 'path';
import fs from 'fs';
import crypto from 'crypto';
import { spawn } from 'child_process';
import type { ChildProcess } from 'child_process';
import type { Readable } from 'stream';
import { JAM, jamInt, jamNum, eqOf } from '../shared/rules.ts';
import * as fxInstall from './fx-install.ts';
import { fileError, fileNames } from './export-file.ts';
import { GUITARS, WASAPI, nativeTypes, openArgs, checkNames, guarded, openNative } from '../renderer/native-pick.ts';
import { cached, dryOr, takeFile, jamBool } from './jam-files.ts';
const { app, BrowserWindow, dialog, ipcMain, MessageChannelMain, net } = electron;
// The page's arguments and pf-host's replies: checked here, field by field (the trust boundary)
type Args = Record<string, any>;
type Effect = { uid: string; state?: string; bypass?: boolean; slot?: number | null };
type Rack = { amp?: string; ampOn?: boolean; inputs?: number[]; outputs?: number[]; pre: Effect[]; post: Effect[]; dry?: boolean } & Args;
type Mix = { gain?: number; send?: boolean; monitor?: boolean; solo?: boolean; trim?: number; pan?: number };
type Strip = { key: string; id?: string; channel?: number; aux?: boolean; vocal?: boolean; jam?: number; rack: Rack; applied?: boolean; missing?: boolean; error?: string; mix?: Mix };
type Plugin = { name: string; vendor: string; category: string; uid: string; file?: string; bundle?: string; inst?: boolean; cid?: string };
type Plugins = { plugins: Plugin[]; bad: string[]; inst?: boolean };
// what pf-host was loading when it died: a plug-in, or a strip's amp state ({ amp })
type Adding = (Partial<Plugin> & { amp?: Strip }) | null;
type Rendering = { render: unknown; plugin?: Plugin; who?: string; file: string; apart: boolean; proc?: ChildProcess; stopped?: boolean; hung?: boolean };
type PcmPort = Electron.MessagePortMain & { bus?: number };
type Take = Args | null; // a jam take: null while armed, then its take.done (or { crashed })

// ---------- native guitar engine (native/engine: pf-host, Windows and macOS)
// pf-host runs the interface (ASIO on Windows, else Windows audio: WASAPI exclusive or shared; CoreAudio on macOS) and a console of up to 16 strips, each an input (or
// stereo pair) of that one interface with its own rack of VST3 plug-ins in the driver's callback: PRE effects, the amp
// (the TONE3000 plug-in, or none for a hardware amp), POST effects, then its fader. Commands go to its stdin as JSON
// lines, replies and events come back on fd 3 (stderr is the plug-ins' own logging, passed through), and its stdout is two stereo call buses
// as float32 48 kHz PCM (unclamped, 4 channels): bus 0 the strips with Send on plus the track (the guitar track), bus 1 the
// vocal strips with Send on (the voice track); each split here and posted on MessagePorts into the page's worklets like Add
// app's chunks (app-audio.js). A strip's input may be another input device beside the interface (the aux device: a
// laptop's mic), which pf-host drift-corrects into the interface's clock. Started on demand, and quits 30 s after nothing needs it (nativeIdle). After a crash
// it is restarted with the last device, strips, racks, mixes and monitoring (the call goes on: the page's worklet plays
// silence meanwhile). The page names strips by its input.key; pf-host knows them by short ids ("main" first) that never
// reach the page. Each rack is saved per key in userData/racks/<key>.json and restored when the strip opens. The page never names a file: effects are
// picked by the uid of a scanned plug-in (`pf-host --scan`, its own process, cached in userData/plugins.json), and a
// backing track by main's own file dialog.
// A test copy (--mute-audio, which doesn't reach pf-host) or PF_NATIVE_NULL gets only pf-host's null device (no audio
// I/O, test tones) and never a real interface: nothing a test runs can play through speakers.
const NATIVE_TEST = !!process.env.PF_NATIVE_NULL || process.argv.includes('--mute-audio');
// Windows and macOS only (CI's e2e-linux runs the desktop app here: no engine, guitar not offered, as on the web). macOS: Contents/Resources/pf-host, signed
// with the app; a child of the app, so macOS asks for the microphone as Ping Floyd (its Info.plist text).
const NATIVE_TYPE = ({ win32: 'ASIO', darwin: 'CoreAudio' } as Partial<Record<NodeJS.Platform, string>>)[process.platform];
// the aux device's type (pf-host opens it input-only beside the interface): Windows audio shared, CoreAudio, the null aux in tests
const AUX_TYPE = NATIVE_TEST ? 'null' : ({ win32: WASAPI.shared, darwin: 'CoreAudio' } as Partial<Record<NodeJS.Platform, string>>)[process.platform];
const NATIVE_BIN = process.platform === 'win32' ? 'pf-host.exe' : 'pf-host';
const NATIVE_EXE = NATIVE_TYPE
  ? [app.isPackaged && path.join(process.resourcesPath, NATIVE_BIN), path.join(import.meta.dirname, '../native/engine/build/out/pf-host_artefacts/Release', NATIVE_BIN)].find(
      (f): f is string => !!f && fs.existsSync(f)
    )
  : null;
const native = {
  proc: null as ChildProcess | null,
  ready: null as Promise<Args> | null,
  onReady: (m: Args): void => {},
  waiting: new Map<number, (m: Args) => void>(),
  id: 0,
  owner: null as Electron.WebContents | null,
  pcm: new Set<PcmPort>(),
  open: null as Args | null,
  opened: null as { key: string; reply: Args } | null,
  aux: null as { device: string; names: string[] } | null,
  auxLost: 0,
  master: null as { on: boolean } | null,
  meters: false,
  crashes: [] as number[],
  strips: [] as Strip[],
  stripsQ: null as Promise<unknown> | null,
  ids: 0,
  adding: null as Adding,
  suspect: null as string | null,
  plugins: null as Plugins | null,
  scanning: null as Promise<void> | null,
  track: null as { load: string; loop: boolean; volume: number; seek: number } | null,
  trackSend: false, // the track bus's Send (the page's)
  takes: new Map<string, Take>(), // jam take id -> null while armed, then its take.done (or { crashed }) until uploaded or dropped
  jam: [] as { key: string; jam: number }[], // the mix tracks' racks (#479): [{ key: jam-<song>-<track id>, jam: the track's index in jam.load }], each jam.load's
  jamMix: [] as { gain: number; pan: number; mute: boolean; solo: boolean }[], // jam.load's tracks' { gain, pan, mute, solo }, kept by jam.mix: what the mix tracks' strips follow
  rendering: null as Rendering | null,
  idle: 0,
  poll: undefined as NodeJS.Timeout | undefined,
  polling: null as Promise<void> | null,
  quitting: false,
  editors: new Set<string>()
}; // `${strip}:${slot}` of each plug-in window shown (pf-host keeps them open past a close): in use
// strips: the page's interface strips in pf-host, in order: [{ key, id (pf-host's), aux, vocal, rack, applied, missing, error, mix }]
// (aux: its input is the aux device's; vocal: the Vocal preset's, on the voice bus while its amp is None)
// rack: { amp: base64 state, ampOn, inputs: [i] | [i, i+1] (of its device), outputs: [o, o+1], pre/post: [{ uid, state, bypass, slot }],
// dry: Record a dry copy (each take's input before the rack, for re-amping; off unless true) }
// aux: { device, names } (the aux device open in pf-host and its channels). pcm: the page's ports, each with its .bus
// (slot: pf-host's id for a running effect, not saved). mix: the page's { gain (dB), send, monitor, solo, trim (dB), pan (-1..1) }.
// plugins: { plugins: [{ name, vendor, category, file, uid, bundle, inst, cid }], bad: [bundle], inst: true (a scan that
// listed instruments too) }
const RACK_KEY = /^[\w-]{1,64}$/;
const SIDES = ['pre', 'post'] as const;
type Side = (typeof SIDES)[number];
const rackFile = (key: string) => path.join(app.getPath('userData'), 'racks', `${key}.json`);
const pluginsFile = () => path.join(app.getPath('userData'), 'plugins.json');
// file -> the JSON writeJson last put there: every rebuild saves each rack (rackView), almost always unchanged, and a
// sync write on main's thread (it forwards pf-host's PCM) for nothing. Anything else that writes or deletes one forgets it.
const written = new Map<string, string>();
const jsonOf = (value: unknown) => JSON.stringify(value, (k, v) => (k === 'slot' ? undefined : v)); // a rack's slots are pf-host's, never saved
function writeJson(f: string, value: unknown) {
  // never a half-written file
  const text = jsonOf(value);
  if (written.get(f) === text) return;
  written.delete(f); // a failed write below leaves it unknown
  fs.mkdirSync(path.dirname(f), { recursive: true });
  fs.writeFileSync(`${f}.tmp`, text);
  fs.renameSync(`${f}.tmp`, f);
  written.set(f, text);
}
function rackRead(key: string): Rack | null {
  try {
    const r = JSON.parse(fs.readFileSync(rackFile(key), 'utf8'));
    return r && typeof r === 'object' ? r : null;
  } catch {
    return null; // none yet
  }
}
const stripOf = (key: string) => native.strips.find((s) => s.key === key);
const keyOf = (id: unknown) => native.strips.find((s) => s.id === id)?.key;
function stripFor(key: unknown) {
  // a rack command's strip, by the page's key
  const st = stripOf(String(key));
  if (!st?.applied) throw new Error("The guitar engine isn't ready.");
  return st;
}
function rackSave(st: Strip) {
  if (!stripOf(st.key)) return; // forgotten (removed)
  try {
    writeJson(rackFile(st.key), st.rack);
  } catch (e) {
    nativeSend({ event: 'error', message: `Your guitar settings weren't saved: ${(e as Error).message}` });
  }
}
const effects = (st: Strip) => SIDES.flatMap((s) => st.rack[s] ?? []);
// pf-host's own effects (pf-fx.h): no file, always there, first in the + list
const BUILTINS: Plugin[] = ['Reverb', 'Delay', 'EQ', 'Compressor'].map((name) => ({ name, vendor: 'Ping Floyd', category: 'Built-in', uid: `builtin:${name.toLowerCase()}` }));
// an effect's plug-in: built in, or a scanned effect (never an instrument)
const pluginOf = (e: Effect) => BUILTINS.find((x) => x.uid === e.uid) ?? pluginsLoad()?.plugins.find((x) => x.uid === e.uid && !x.inst);
function pluginsLoad() {
  try {
    native.plugins ??= JSON.parse(fs.readFileSync(pluginsFile(), 'utf8'));
  } catch {} // not scanned yet
  return native.plugins;
}
function pluginsSave(p: Plugins) {
  native.plugins = p;
  try {
    writeJson(pluginsFile(), p);
  } catch (e) {
    console.warn('plugins', (e as Error).message);
  }
}

// A child's output a line at a time (pf-host's JSON lines); a UTF-8 character split across two chunks stays whole
function lines(stream: Readable, onLine: (line: string) => void) {
  let text = '';
  stream.setEncoding('utf8');
  stream.on('data', (d: string) => {
    text += d;
    for (let i; (i = text.indexOf('\n')) >= 0; text = text.slice(i + 1)) onLine(text.slice(0, i));
  });
}
// pf-host left <name>.flac.wav when its FLAC conversion failed: renamed to `to` (its .wav name) so the extension says what it
// is. 'wav' for such a file, else 'flac'.
function wavFallback(file: unknown, to: string) {
  if (!String(file).endsWith('.flac.wav')) return 'flac';
  try {
    fs.renameSync(String(file), to);
  } catch (e) {
    console.warn('jam: wav rename', (e as Error).message);
  }
  return 'wav';
}

// pf-host --scan lists the VST3 effects in the standard folders, a line per file before it reads it. A file it crashes
// or hangs on (30 s) is left out from then on and the scan starts again without it.
function scanOnce(skip: string[]): Promise<{ done: boolean; found: Plugin[]; current: string | null }> {
  return new Promise((resolve) => {
    const p = spawn(NATIVE_EXE!, ['--scan', ...skip.flatMap((f) => ['--skip', f])], { stdio: ['ignore', 'pipe', 'ignore'], windowsHide: true });
    const found: Plugin[] = [];
    let current: string | null = null,
      done = false,
      timer: NodeJS.Timeout | undefined;
    const hang = () => {
      clearTimeout(timer);
      timer = setTimeout(() => p.kill(), 30000);
    };
    hang();
    lines(p.stdout, (line) => {
      let m;
      try {
        m = JSON.parse(line);
      } catch {
        return;
      }
      if (m?.scanning) current = m.scanning;
      if (m?.plugin) found.push({ ...m.plugin, bundle: current });
      if (m?.done) done = true;
    });
    p.stdout.on('data', hang); // after the lines above, as before
    p.on('error', () => resolve({ done: false, found: [], current: null }));
    p.on('close', () => {
      clearTimeout(timer);
      resolve({ done, found, current });
    }); // not 'exit': it can come before stdout's last chunk (its done)
  });
}
async function scanPlugins() {
  const bad = [...(pluginsLoad()?.bad ?? [])];
  for (let tries = 0; tries < 20; tries++) {
    const { done, found, current } = await scanOnce(bad);
    if (done) return pluginsSave({ plugins: found.filter((p) => p.name !== 'TONE3000'), bad, inst: true }); // TONE3000 is the amp slot
    if (!current || bad.includes(current)) break;
    bad.push(current);
  }
  throw new Error('The plug-in scan failed.');
}

// Monitoring: a strip's monitor is the page's Hear (off with a hardware amp, which monitors the guitar itself).
// `monitor {on}` is the master switch for the strips, the track, the song and the click: the page keeps it on, so the
// song plays with every Hear off; off on Deafen (and while only a browser strip is soloed).
const mixCmd = (st: Strip) => st.mix && nativeCmd('mix', { strip: st.id, ...st.mix, monitor: !!st.mix.monitor });
const TRACK_DIALOG: Electron.OpenDialogOptions = { title: 'Backing track', properties: ['openFile'], filters: [{ name: 'Audio', extensions: ['wav', 'aiff', 'aif', 'flac', 'ogg', 'mp3'] }] };

// The saved channels if the strip's device has them, else its first input and outputs 1 + 2. pf-host numbers the aux
// device's inputs from 64 (pfRoute); the page and the saved rack count each device's from 0.
const chans = (a: unknown, n: number, sizes: number[]): a is number[] => Array.isArray(a) && sizes.includes(a.length) && a.every((c, k) => Number.isInteger(c) && c >= 0 && c < n && c === a[0] + k);
const mainNames = () => {
  const { inputNames = [], mainInputs } = native.opened?.reply ?? {};
  return inputNames.slice(0, mainInputs ?? inputNames.length);
};
const namesOf = (st: Strip): string[] => (st.aux ? (native.aux?.names ?? []) : mainNames());
function routeOf(st: Strip) {
  const { outputNames = [] } = native.opened?.reply ?? {},
    r = st.rack;
  return { inputs: chans(r.inputs, namesOf(st).length, [1, 2]) ? r.inputs : [0], outputs: chans(r.outputs, outputNames.length, [2]) ? r.outputs : [0, 1] };
}
const pfRoute = (st: Strip) => {
  const r = routeOf(st),
    at = st.aux ? 64 : 0;
  if (st.jam !== undefined) return { ...r, inputs: [128 + st.jam] }; // pf-host JAM_BASE: a mix track's dry clips
  /* pf-host AUX_BASE */ return { ...r, inputs: r.inputs.map((c: number) => c + at) };
};
// A mix track's strip follows its track: its fader and pan, heard unless muted or another track is soloed, never sent (the
// call gets the track bus). pf-host's dry pair already has the track's EQ and mono sum (#576): an empty rack is the bus's sound
function jamStripsMix() {
  const solo = native.jamMix.some((t) => t.solo);
  return Promise.all(
    native.strips
      .filter((st): st is Strip & { jam: number } => st.jam !== undefined && !!native.jamMix[st.jam]) // a mix track's (one left from a closed device waits for the next list)
      .map((st) => {
        const t = native.jamMix[st.jam];
        st.mix = { gain: t.gain > 0 ? Math.max(-100, 20 * Math.log10(t.gain)) : -100, pan: t.pan, send: false, monitor: t.gain > 0 && !t.mute && (!solo || t.solo) }; // 0: silent, as the track bus (-100 dB isn't)
        return st.applied && mixCmd(st);
      })
  );
}
const busOf = (st: Strip) => (st.vocal && st.rack.ampOn === false ? 1 : 0); // a vocal (amp None) goes on the voice track
// What the page draws: pf-host's rack (names, latency, bypass) and the channels. Brings our order in line with pf-host's.
async function rackView(st: Strip) {
  const r = await nativeCmd('rack', { strip: st.id });
  const all = effects(st);
  for (const s of SIDES) st.rack[s] = r[s].map((x: Args) => all.find((e) => e.slot === x.slot)).filter((e: Effect | undefined) => !!e);
  rackSave(st);
  const { outputNames = [] } = native.opened?.reply ?? {};
  return {
    pre: r.pre,
    post: r.post,
    amp: r.amp,
    ampOn: r.ampOn,
    latencySamples: r.latencySamples,
    ...routeOf(st),
    inputNames: namesOf(st),
    outputNames,
    aux: st.aux ? native.aux?.device : undefined,
    voice: busOf(st) === 1,
    dry: st.rack.dry === true
  };
}
// An effect into pf-host, with its saved state and bypass (a restore)
async function rackAdd(st: Strip, side: Side, index: number, e: Effect) {
  const p = pluginOf(e);
  if (!p) throw new Error("it isn't installed (any more?)");
  native.adding = p.file ? p : null; // if pf-host dies now, this plug-in did it (never blamed on a built-in: it has no bundle to ban)
  try {
    e.slot = (await nativeCmd('add', { strip: st.id, side, index, file: p.file, uid: p.uid })).slot;
    if (typeof e.state === 'string') await nativeCmd('setState', { strip: st.id, slot: e.slot, state: e.state });
    if (e.bypass) await nativeCmd('bypass', { strip: st.id, slot: e.slot, on: true });
    await new Promise((r) => setTimeout(r, 100)); // its first blocks run with it in flight
    if (native.suspect === p.uid) native.suspect = null; // it loaded fine: an old strike was something else
  } finally {
    native.adding = null;
  }
}
// What pf-host's death blames: the item in flight (an effect's uid, or amp:<key>), guilty on its second crash in a row
const strike = (suspect: string | null, adding: Adding) => {
  const id = adding ? (adding.amp ? `amp:${adding.amp.key}` : (adding.uid ?? null)) : null;
  return { id, guilty: !!id && suspect === id };
};
// The amp plug-in into the strip: missing (not installed) is told to the page, which offers the download
async function ampLoad(st: Strip) {
  st.error = '';
  try {
    await nativeCmd('load', { strip: st.id });
    native.editors.delete(`${st.id}:0`); // the old amp's window went with it
    st.missing = false;
  } catch (e) {
    st.missing = /not installed/.test((e as Error).message);
    if (!st.missing) st.error = `Sending your dry guitar: ${(e as Error).message}`;
  }
}
// The saved rack into its pf-host strip (when the strip opens, and after a crash)
async function rackApply(st: Strip) {
  const r = st.rack,
    strip = st.id,
    warn = (e: Error) => console.warn('rack', e.message);
  await ampLoad(st);
  const running = await nativeCmd('rack', { strip }).catch(() => ({ pre: [], post: [] }));
  for (const s of [...running.pre, ...running.post]) await nativeCmd('remove', { strip, slot: s.slot }).catch(warn);
  if (st.jam === undefined) await nativeCmd('route', { strip, ...pfRoute(st) }).catch(warn); // a mix track's input is set by strips alone
  await nativeCmd('amp', { strip, on: r.ampOn !== false }).catch(warn);
  if (typeof r.amp === 'string') {
    native.adding = { amp: st }; // the amp's saved state crashing it (an old preset after an update): nativeExit
    await nativeCmd('setState', { strip, state: r.amp }).catch(warn);
    await new Promise((res) => setTimeout(res, 100)); // its first blocks with that state
    native.adding = null;
    if (native.suspect === `amp:${st.key}`) native.suspect = null;
  }
  for (const side of SIDES) {
    for (const e of r[side]) {
      e.slot = null;
      try {
        await rackAdd(st, side, 6, e);
      } catch (err) {
        nativeSend({ event: 'error', message: `An effect in your rack didn't load: ${(err as Error).message}` });
      }
    }
  }
  st.applied = true;
  await mixCmd(st)?.catch(warn); // its fader, Send and monitor as the page last set them
  return rackView(st); // what didn't load is dropped
}
// The page's strip list into pf-host. A strip that stays keeps its pf-host id, rack and mix; the first new one gets
// "main" (pf-host's one strip before any `strips`), later ones a fresh id, and its saved rack (channel: the strip's input
// from before racks were saved).
// One strip list at a time (the page's, a crash restart's): two interleaved would mix up ids and racks
const stripsQueued = (list: StripIn[]) => {
  const q = (native.stripsQ ?? Promise.resolve()).catch(() => {}).then(() => stripsSet(list));
  native.stripsQ = q;
  return q;
};
type StripIn = { key: string; channel?: number; aux?: boolean; vocal?: boolean; jam?: number };
async function stripsSet(list: StripIn[]) {
  // the mix tracks' strips (native.jam) after the page's, as many as pf-host has room for
  const all: StripIn[] = [...list.filter((s) => s.jam === undefined), ...native.jam].slice(0, GUITARS);
  // a page strip took a mix track's place: its Dry clips would go to a pair nothing reads. The page loads the song again
  // (jam-play.js gotJamEngine), and that track plays on the track bus till there's room
  if (native.jam.some((j) => !all.includes(j))) nativeSend({ event: 'jam.reload' });
  const next = all.map(({ key, channel, aux, vocal, jam }) => {
    const st: Strip = stripOf(key) ?? { key, rack: null as unknown as Rack, channel }; // its rack: read below
    if (st.rack && st.aux !== !!aux) st.rack.inputs = [0]; // moved to or from the aux device: that device's first input
    return Object.assign(st, { aux: !!aux, vocal: !!vocal, jam });
  });
  for (const st of next.filter((s) => !s.id)) {
    st.id = native.ids++ ? `s${native.ids}` : 'main'; // main, then s2, s3…, never reused: a removed strip's rack may still be in pf-host
    const rack = rackRead(st.key);
    const r: Rack = rack ?? { pre: [], post: [], inputs: [!st.aux && Number.isInteger(st.channel) ? (st.channel as number) : 0], ...((st.vocal || st.jam !== undefined) && { ampOn: false }) }; // a vocal: no amp, heard; a mix track: empty, a pass-through (#693)
    for (const s of SIDES) r[s] = (Array.isArray(r[s]) ? r[s] : []).filter((e) => typeof e?.uid === 'string').slice(0, 6);
    Object.assign(st, { rack: r, applied: false });
  }
  // the monitor pair is the interface's: a new strip takes the running one, so adding a strip never moves Hear on
  const outputs = (next.find((s) => s.applied) ?? next[0]).rack.outputs;
  for (const st of next) if (outputs) st.rack.outputs = outputs;
  await nativeCmd('strips', { list: next.map((st) => ({ id: st.id, inputs: pfRoute(st).inputs, bus: busOf(st) })) });
  for (const k of native.editors) if (!next.some((st) => k.startsWith(`${st.id}:`))) native.editors.delete(k); // a dropped strip's windows went with it (its event can beat a show's reply)
  // private until the page's mix sends it (pf-host starts a new strip unsent; a reused implicit main was sent)
  for (const st of next) if (!st.applied) await nativeCmd('mix', { strip: st.id, send: false });
  await nativeCmd('mix', { strip: 'track', send: native.trackSend }); // the track bus too (pf-host starts it sent)
  native.strips = next;
  const out: Record<string, Args> = {};
  for (const st of next) {
    if (st.applied && st.missing && st.rack.ampOn !== false) await ampLoad(st); // Check again: installed meanwhile?
    const rack = st.applied ? await rackView(st) : await rackApply(st);
    out[st.key] = { rack, missing: !!st.missing, error: st.error || undefined };
  }
  return out;
}
async function auxOpen(device: string) {
  native.aux = null;
  const r = await nativeCmd('aux', { type: AUX_TYPE, device });
  native.aux = { device, names: r.inputNames.slice(r.mainInputs).map((n: string) => n.slice(device.length + 2)) }; // "<device>: <channel>"
  return { aux: device, inputNames: native.aux.names };
}
const nativeSend = (ev: Args) => native.owner && !native.owner.isDestroyed() && native.owner.send('native-event', ev);

function nativeStart(): Promise<Args> {
  if (native.proc) return native.ready!;
  const proc = (native.proc = spawn(NATIVE_EXE!, [], { stdio: ['pipe', 'pipe', 'inherit', 'pipe'], windowsHide: true })); // fd 3: replies
  const ready = (native.ready = new Promise<Args>((resolve, reject) => {
    native.onReady = (m) =>
      m.pcm === 4
        ? resolve(m) // 4 float32 channels on stdout: an older build's PCM would read as noise
        : (console.error(`pf-host: an old build (pcm ${m.pcm}): rebuild it (npm run native:build)`), reject(new Error('The guitar engine is out of date: reinstall Ping Floyd.')));
    proc.once('error', reject);
    proc.once('exit', () => reject(new Error("The guitar engine didn't start."))); // e.g. a missing DLL: no caller waits forever
  }));
  ready.catch(() => {});
  ready.then(() => (native.proc === proc && !native.meters ? nativeCmd('meters', { on: false }) : null)).catch(() => {}); // pf-host starts them on: off until the page shows a meter
  // pf-host's implicit "main" strip starts sent: out of the call before any open (a crash restart's open played input 1
  // into the call until its strips and mixes came back), until the page's mix sends it. Written before any caller's command
  ready.then(() => (native.proc === proc ? nativeCmd('mix', { send: false }) : null)).catch(() => {});
  let rest: Buffer = Buffer.alloc(0);
  proc.stdout!.on('data', (d: Buffer) => {
    const all = rest.length ? Buffer.concat([rest, d]) : d;
    const n = all.length - (all.length % 16); // whole frames of both buses only (4 float32)
    rest = all.subarray(n);
    if (!n || !native.pcm.size) return;
    const four = new Float32Array(new Uint8Array(all.subarray(0, n)).buffer); // a copy: aligned, and a view would clone its whole backing buffer
    for (const bus of [0, 1]) {
      const ports = [...native.pcm].filter((p) => p.bus === bus);
      if (!ports.length) continue; // nobody listens to the voice bus without a vocal strip: not split
      const two = new Float32Array(four.length / 2);
      for (let i = 0, j = 2 * bus; i < two.length; i += 2, j += 4) {
        two[i] = four[j];
        two[i + 1] = four[j + 1];
      }
      const chunk = new Uint8Array(two.buffer);
      for (const port of ports) port.postMessage(chunk);
    }
  });
  lines(proc.stdio[3] as Readable, nativeLine);
  proc.stdin!.on('error', () => {}); // it died: 'exit' handles that
  proc.on('error', (e: NodeJS.ErrnoException) => nativeExit(proc, e.code)); // a failed spawn (antivirus, EACCES) has no 'exit': the next use spawns again
  proc.on('exit', (code) => nativeExit(proc, code));
  // the plug-ins' states (the tone) change in their own windows: fetch them now and then to save, and to restore after a crash
  native.idle = 0;
  native.poll = setInterval(() => {
    if (native.proc !== proc) return;
    if (native.opened) pollStates(); // while a device is open (close polls once more)
    // nothing needs it (no interface open or opening, no bounce, no reply awaited, no plug-in window shown): it quits after IDLE_TICKS, the next command starts it again
    native.idle = native.open || native.rendering || native.waiting.size || native.editors.size ? 0 : native.idle + 1;
    if (native.idle >= IDLE_TICKS) nativeIdle(proc);
  }, 5000);
  return ready;
}
const IDLE_TICKS = 6; // 30 s: a mixer reopened soon after doesn't wait for a new pf-host
function nativeIdle(proc: ChildProcess) {
  // not a crash: nothing is restarted, blamed or stranded
  clearInterval(native.poll);
  native.proc = null; // its 'exit' is ignored (nativeExit), and a command meanwhile starts a new one
  for (const st of native.strips) st.applied = false; // applied again by the page's next strip list
  nativeSend({ event: 'stopped' }); // the page's jam song isn't in the next one
  proc.stdin!.end(); // pf-host quits when its stdin closes
  setTimeout(() => proc.exitCode === null && proc.signalCode === null && proc.kill(), 10000);
}
function pollStates(): Promise<void> | null {
  if (!native.proc || native.polling) return native.polling; // one at a time: a preset's save waits for the running one
  native.polling = (async () => {
    for (const st of native.strips.filter((s) => s.applied)) {
      const rack = st.rack;
      const get = (slot: number) =>
        nativeCmd('getState', { strip: st.id, slot }).then(
          (r) => r.state,
          () => null
        );
      let changed = false;
      const amp = await get(0);
      if (amp && amp !== rack.amp) {
        rack.amp = amp;
        changed = true;
      }
      for (const e of SIDES.flatMap((s) => rack[s])) {
        const state = e.slot && (await get(e.slot));
        if (state && state !== e.state) {
          e.state = state;
          changed = true;
        }
      }
      if (changed && st.applied) rackSave(st); // still running (rackSave skips a forgotten strip)
    }
  })().finally(() => {
    native.polling = null;
  });
  return native.polling;
}

// Mixer scenes' and strip presets' racks (renderer/presets.js; the page keeps the rest in localStorage): one file per
// scene or preset, userData/presets/<uuid>.json = { racks: { <strip key>: rack } }, a copy of racks/<key>.json as it is
// now (plug-in states fetched first). The page names only the uuid and strip keys, never a path. Load copies a saved rack
// to a new strip's key (not running yet), so the page's next strip list applies it like any saved rack (rackApply: an
// effect that isn't installed is left out and said). Doesn't start pf-host.
const PRESET_ID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;
const PRESET_MAX = 16 << 20; // characters of one file (plug-in states are base64: a few MB at most)
const presetFile = (id: string) => path.join(app.getPath('userData'), 'presets', `${id}.json`);
const readRack = (key: string): Promise<Rack | null> =>
  fs.promises
    .readFile(rackFile(key), 'utf8')
    .then(JSON.parse)
    .catch(() => null);
const presetKeys = <T>(a: unknown, n: number): T[] | null =>
  Array.isArray(a) && a.length <= 16 && a.every((k) => (Array.isArray(k) ? k.length <= n && k.every((x) => RACK_KEY.test(String(x))) : RACK_KEY.test(String(k)))) ? a : null;
async function writeJsonAsync(f: string, value: unknown) {
  // never a half-written file, off main's thread's way
  written.delete(f);
  await fs.promises.mkdir(path.dirname(f), { recursive: true });
  const text = jsonOf(value);
  if (text.length > PRESET_MAX) throw new Error('Too big to save (plug-in states over 16 MB).');
  await fs.promises.writeFile(`${f}.tmp`, text);
  await fs.promises.rename(`${f}.tmp`, f);
}
async function presetRun(a: Args) {
  if (!PRESET_ID.test(String(a.id))) throw new Error('Bad preset id.');
  const f = presetFile(a.id);
  if (a.do === 'drop') return fs.promises.rm(f, { force: true });
  if (a.do === 'save') {
    // keys: the strips whose racks it keeps
    const keys = presetKeys<string>(a.keys, 0);
    if (!keys?.length) throw new Error('No Low latency strips to save.');
    await pollStates()?.catch(() => {});
    const racks = Object.create(null); // a page-given key (`__proto__` passes RACK_KEY) stays a plain key
    for (const k of keys) {
      const r = stripOf(k)?.rack ?? (await readRack(k));
      if (r && typeof r === 'object') racks[k] = r;
    }
    await writeJsonAsync(f, { racks });
    return { saved: Object.keys(racks) };
  }
  if (a.do === 'load') {
    // map: [[saved key, new key, old key?]]: a saved rack onto a new strip key, keeping the old key's channels
    const map = presetKeys<string[]>(a.map, 3);
    if (!map || map.some((m) => !Array.isArray(m) || m.length < 2 || stripOf(m[1]))) throw new Error('Bad preset map.');
    const st = await fs.promises.stat(f).catch(() => null);
    if (!st || st.size > PRESET_MAX) return { loaded: [] }; // saved on another computer (or by the web app): no plug-in settings here
    const racks = JSON.parse(await fs.promises.readFile(f, 'utf8')).racks ?? {};
    const loaded = [];
    for (const [from, to, route] of map) {
      const r = Object.hasOwn(racks, from) ? racks[from] : null; // never an inherited one (`__proto__`)
      if (!r || typeof r !== 'object' || Array.isArray(r)) continue;
      const old = route ? (stripOf(route)?.rack ?? (await readRack(route))) : null;
      if (Array.isArray(old?.inputs)) r.inputs = old.inputs; // a strip preset keeps the strip's own channels
      if (route) r.dry = old?.dry === true; // and its own Record a dry copy
      await writeJsonAsync(rackFile(to), r);
      loaded.push(to);
    }
    return { loaded };
  }
  throw new Error('Unknown preset command.');
}

function nativeLine(line: string) {
  let m;
  try {
    m = JSON.parse(line);
  } catch {}
  if (!m || typeof m !== 'object') return console.log('pf-host:', line); // a plug-in's own logging (a bare `null` line threw below)
  if (m.event === 'ready') return native.onReady(m);
  if (m.id) {
    native.waiting.get(m.id)?.(m);
    return native.waiting.delete(m.id);
  }
  if (m.event === 'closed') native.opened = null; // the interface went away
  if (m.event === 'editor') native.editors.delete(`${m.strip}:${m.slot}`); // its window closed (before strip becomes key below)
  if (m.event === 'aux') {
    // pf-host closed it (no callbacks, or another app moved its rate): reopened once (at its new rate), else said
    const device = m.lost,
      said = { event: 'error', message: `${device} stopped (unplugged?). Plug it back in, then pick it again.` };
    const again = Date.now() - native.auxLost < 10000;
    native.aux = null;
    native.auxLost = Date.now();
    if (again || !native.opened) return nativeSend(said);
    return auxOpen(device).catch(() => nativeSend(said));
  }
  if (m.event === 'track' && native.track) native.track.seek = m.pos; // where it comes back after a crash
  if (m.event === 'take.done') m = takeDone(m);
  if (m.event?.startsWith('render.')) native.rendering = null;
  if (m.event === 'render.done') m = renderDone(m);
  // pf-host's strip ids never reach the page: its keys instead
  if (m.event === 'levels')
    m.strips = Object.fromEntries(
      Object.entries(m.strips ?? {})
        .map(([id, v]) => [keyOf(id), v])
        .filter(([k]) => k)
    );
  if (m.event === 'stats' && Array.isArray(m.strips)) m.strips = m.strips.map(({ id, ...s }: Args) => ({ ...s, key: keyOf(id) }));
  if ('strip' in m) {
    m.key = keyOf(m.strip);
    delete m.strip;
  }
  nativeSend(m);
}

function nativeCmd(cmd: string, args: Args = {}): Promise<Args> {
  if (!native.proc) return Promise.reject(new Error("The guitar engine isn't running."));
  const id = ++native.id;
  return new Promise((resolve, reject) => {
    const timer = setTimeout(
      () => {
        native.waiting.get(id)?.({ ok: false, error: `the guitar engine didn't answer (${cmd})` });
        // an effect that loads after all (a licence dialog) would play unseen and unremovable: out when its answer comes
        if (cmd === 'add')
          native.waiting.set(id, (m) => {
            native.waiting.delete(id);
            if (m.ok) nativeCmd('remove', { strip: args.strip, slot: m.slot }).catch(() => {});
          });
      },
      cmd === 'add' || cmd === 'render' ? 120000 : 20000
    ); // an add may wait on a licence dialog; a big sampler loads slowly
    native.waiting.set(id, (m) => {
      clearTimeout(timer);
      native.waiting.delete(id);
      return m.ok ? resolve(m) : reject(new Error(fileNames(m.error)));
    }); // file names only: fileError lets it through
    native.proc!.stdin!.write(`${JSON.stringify({ ...args, id, cmd })}\n`);
  });
}

// The page's commands, checked here (it never picks a plug-in file). Opening the same device again, or loading the
// plug-in again, answers from what is already running: a mix rebuild must not reopen the interface.
async function nativeRun(cmd: string, args: Args = {}): Promise<any> {
  const fresh = !native.proc;
  await nativeStart();
  const slot = Number(args.slot);
  // what the page may open: the null device in tests, else the platform's own (ASIO, CoreAudio) and, on Windows, any
  // device through Windows audio ("WASAPI": main picks exclusive or shared mode, renderer/native-pick.ts)
  const listTypes = async () => {
    const { types } = await nativeCmd('list');
    return NATIVE_TEST ? types.filter((t: Args) => t.type === 'null') : nativeTypes(types, NATIVE_TYPE!); // set wherever pf-host runs (NATIVE_EXE)
  };
  if (cmd === 'list') {
    if (fresh) native.idle = IDLE_TICKS - 1; // started only to list (a mixer with browser strips): quits at the first idle tick (5 s), not 30 s
    return listTypes();
  }
  if (cmd === 'open') {
    // only what list offers (renderer/native-pick.ts); CoreAudio and Windows audio: a device with no outputs (a mic) plays
    // you back on another device (output); WASAPI: shared when exclusive mode would take a device the browser uses
    const open = openArgs(args, NATIVE_TYPE!, NATIVE_TEST);
    const key = JSON.stringify(open);
    if (native.opened?.key === key) return native.opened.reply; // a rebuild: no rescan of the devices
    if (open.output !== undefined || open.type === 'WASAPI') checkNames(open, await listTypes());
    native.open = open; // a crash restart opens it the same way (WASAPI: exclusive first again)
    native.idle = 0; // in use now: a close gets the whole 30 s, even right after a list's start
    native.opened = null;
    // the aux device becomes the interface: not opened twice
    if (native.aux?.device === open.device) {
      native.aux = null;
      await nativeCmd('aux', { off: true });
    }
    // a close (or another open) during the exclusive check stops it: nothing reopens what the page closed
    const reply = await openNative(
      open,
      guarded(nativeCmd, () => native.open === open)
    );
    native.opened = { key, reply };
    for (const st of native.strips) if (st.applied && st.jam === undefined) await nativeCmd('route', { strip: st.id, ...pfRoute(st) }); // another interface may have fewer channels (the aux device's stay at 64)
    return reply;
  }
  if (cmd === 'close') {
    pollStates()?.catch(() => {}); // the last tweaks in a plug-in's window: the timer stops polling now
    native.open = native.opened = native.master = native.track = native.aux = null; // pf-host keeps the track loaded: unloaded below; closes the aux device too
    await nativeCmd('track', { unload: true }).catch(() => {});
    nativeSend({ event: 'track', loaded: false });
    return nativeCmd('close');
  }
  // Another input device beside the interface (a laptop's mic: pf-host's aux device), {device} from the aux type's
  // inputs but the interface itself, or {off: true}. The same device again answers from what's running.
  if (cmd === 'aux') {
    if (!native.opened) throw new Error("Your interface isn't open.");
    if (args.off) {
      if (native.aux) {
        native.aux = null;
        await nativeCmd('aux', { off: true });
      }
      return {};
    }
    const device = String(args.device);
    if (native.aux?.device === device) return { aux: device, inputNames: native.aux.names };
    const t = (await nativeCmd('list')).types.find((x: Args) => x.type === AUX_TYPE);
    if (!t?.inputs.includes(device) || device === native.open?.device) throw new Error(`No other input ${device}.`);
    return auxOpen(device);
  }
  // The page's interface strips (input.key; channel: a strip's input from before racks were saved; aux: on the aux device;
  // vocal: the Vocal preset's), in its order, all on the open interface (or the aux device): each strip's saved rack is
  // applied once per running engine. Answers each strip's rack.
  if (cmd === 'strips') {
    if (!native.opened) throw new Error("Your interface isn't open.");
    const list = Array.isArray(args.list) ? args.list : [];
    if (!list.length || list.length > GUITARS) throw new Error(`1 to ${GUITARS} interface strips.`);
    const keys = list.map((x) => String(x?.key));
    if (keys.some((k) => !RACK_KEY.test(k)) || new Set(keys).size !== keys.length) throw new Error('Bad guitar strip key.');
    if (list.some((x) => x.aux === true) && !native.aux) throw new Error("Your other input isn't open.");
    return {
      strips: await stripsQueued(
        list.map((x, k) => ({ key: keys[k], channel: Number.isInteger(x.channel) && x.channel >= 0 && x.channel < 64 ? x.channel : 0, aux: x.aux === true, vocal: x.vocal === true }))
      )
    };
  }
  if (cmd === 'forget') {
    // the strip was removed
    if (!RACK_KEY.test(String(args.key))) throw new Error('Bad guitar strip key.');
    native.strips = native.strips.filter((s) => s.key !== args.key); // pf-host drops it with the page's next strip list
    written.delete(rackFile(args.key));
    return fs.promises.rm(rackFile(args.key), { force: true });
  }
  if (cmd === 'plugins') {
    // the effects to pick from, or {inst: true} the instruments (never their files): the built-in effects even when the scan fails
    let error = '';
    // a list from before instruments were scanned: scan again for them
    if (args.rescan || !pluginsLoad() || (args.inst && !native.plugins?.inst))
      await (native.scanning ??= scanPlugins().finally(() => {
        native.scanning = null;
      })).catch((e) => {
        error = e.message;
      });
    const found = (native.plugins?.plugins ?? []).filter((p) => !p.inst === !args.inst).map(({ name, vendor, category, uid, cid }) => ({ name, vendor, category, uid, ...(args.inst && { cid }) }));
    return { error, plugins: args.inst ? found : [...BUILTINS, ...found] };
  }
  if (cmd === 'monitor') {
    native.master = { on: !!args.on };
    return nativeCmd('monitor', native.master);
  } // the master switch
  // The track bus's Send (the backing track and the jam song in the call): {track: true, send}
  if (cmd === 'mix' && args.track === true) {
    if (typeof args.send !== 'boolean') throw new Error("The track's Send is on or off.");
    native.trackSend = args.send;
    return native.strips.length ? nativeCmd('mix', { strip: 'track', send: args.send }) : {}; // none yet: stripsSet sends it
  }
  // A strip's fader (dB), Send (the app's Mute too: off), Listen (monitor), Solo, trim and pan
  if (cmd === 'mix') {
    const st = stripOf(String(args.key)),
      m: Mix = {};
    if (!st) throw new Error('No such interface strip.');
    if (args.gain !== undefined) {
      if (!Number.isFinite(args.gain)) throw new Error('A fader level is a number of dB.');
      m.gain = Math.min(18, Math.max(-100, args.gain));
    }
    if (args.trim !== undefined) {
      // the input trim, before the rack
      if (!Number.isFinite(args.trim)) throw new Error('A trim is a number of dB.');
      m.trim = Math.min(24, Math.max(-24, args.trim));
    }
    if (args.pan !== undefined) {
      // after the fader, to the call and the monitor: -1 left … 1 right (a balance)
      if (!Number.isFinite(args.pan)) throw new Error('A pan is a number from -1 to 1.');
      m.pan = Math.min(1, Math.max(-1, args.pan));
    }
    for (const k of ['send', 'monitor', 'solo'] as const) if (typeof args[k] === 'boolean') m[k] = args[k];
    st.mix = { ...st.mix, ...m };
    return st.applied ? mixCmd(st) : {}; // not yet: rackApply sends it (a restart under way)
  }
  const RACK_CMDS = ['rack', 'add', 'remove', 'move', 'bypass', 'amp', 'route', 'dry'];
  // null only for the commands below that take no strip (editor's every-window hide checks it)
  const st = (RACK_CMDS.includes(cmd) || (cmd === 'editor' && args.key !== undefined) ? stripFor(args.key) : null) as Strip,
    strip = st?.id;
  if (cmd === 'rack') return rackView(st);
  if (cmd === 'add') {
    const side = args.side === 'post' ? 'post' : 'pre',
      e = { uid: String(args.uid), bypass: false };
    await rackAdd(st, side, Number(args.index) || 0, e);
    st.rack[side].push(e); // rackView puts it in pf-host's order
    return rackView(st);
  }
  if (cmd === 'remove' || cmd === 'move' || cmd === 'bypass') {
    const e = effects(st).find((x) => x.slot === slot);
    if (!e) throw new Error('No such effect.');
    if (cmd === 'bypass') await nativeCmd('bypass', { strip, slot, on: (e.bypass = !!args.on) });
    else if (cmd === 'move') await nativeCmd('move', { strip, slot, side: args.side === 'post' ? 'post' : 'pre', index: Number(args.index) || 0 });
    else {
      await nativeCmd('remove', { strip, slot });
      native.editors.delete(`${strip}:${slot}`);
    } // its window went with it
    return rackView(st);
  }
  if (cmd === 'amp') {
    // TONE3000, or none (a hardware amp)
    const bus = busOf(st);
    st.rack.ampOn = !!args.on;
    await nativeCmd('amp', { strip, on: st.rack.ampOn });
    if (busOf(st) !== bus) await stripsQueued(native.strips); // a vocal with an amp goes on the guitar track, and back
    return rackView(st);
  }
  if (cmd === 'dry') {
    // Record a dry copy: saved with the rack (rackView), read when a take is armed
    st.rack.dry = args.on === true;
    return rackView(st);
  }
  if (cmd === 'route') {
    if (st.jam !== undefined) throw new Error("A track's rack plays that track: it has no input to pick.");
    // the strip's input (one, or a stereo pair, of its device), and the monitor's output pair (the interface's: every strip's), on the open device
    const { outputNames = [] } = native.opened?.reply ?? {};
    if (!chans(args.inputs, namesOf(st).length, [1, 2]) || !chans(args.outputs, outputNames.length, [2])) throw new Error('No such channel on this interface.');
    st.rack.inputs = args.inputs;
    for (const s of native.strips) {
      s.rack.outputs = args.outputs;
      if (s !== st) rackSave(s);
    }
    await nativeCmd('route', { strip, ...pfRoute(st) });
    return rackView(st);
  }
  // the backing track: a file picked in main's own dialog (the page never names one), played into the outputs and the call
  if (cmd === 'trackFile') {
    if (!native.opened) throw new Error('Join voice first: the track plays through your interface.');
    const win = BrowserWindow.getFocusedWindow() ?? (native.owner && BrowserWindow.fromWebContents(native.owner)); // the mixer's or the song's own window (mac: its sheet), else the app's
    const { canceled, filePaths } =
      NATIVE_TEST && process.env.PF_TEST_TRACK
        ? { filePaths: [process.env.PF_TEST_TRACK] } // tests can't click a dialog
        : await (win ? dialog.showOpenDialog(win, TRACK_DIALOG) : dialog.showOpenDialog(TRACK_DIALOG));
    if (canceled || !filePaths[0]) return native.track ? nativeCmd('track', {}) : { loaded: false };
    const track = { load: filePaths[0], loop: native.track?.loop ?? false, volume: native.track?.volume ?? 0.8, seek: 0 };
    const info = await nativeCmd('track', track);
    native.track = track;
    return info;
  }
  if (cmd === 'track') {
    if (!native.track || !native.opened) return { loaded: false };
    if (args.unload) {
      native.track = null;
      return nativeCmd('track', { unload: true });
    }
    const t: Args = {};
    if (typeof args.play === 'boolean') t.play = args.play;
    if (typeof args.loop === 'boolean') native.track.loop = t.loop = args.loop;
    if (Number.isFinite(args.volume)) native.track.volume = t.volume = Math.min(1, Math.max(0, args.volume));
    if (Number.isFinite(args.seek)) native.track.seek = t.seek = Math.max(0, args.seek);
    return nativeCmd('track', t);
  }
  // a strip's amp (no slot) or effect window; no strip and show false: every window
  if (cmd === 'editor') {
    const id = args.slot === undefined ? 0 : Number.isInteger(slot) ? slot : -1; // pf-host's slot: 0 the amp
    const r = await nativeCmd('editor', { ...(st && { strip }), ...(args.slot !== undefined && { slot: id }), show: !!args.show });
    if (!st)
      native.editors.clear(); // every window hidden
    else if (args.show) native.editors.add(`${strip}:${id}`);
    else native.editors.delete(`${strip}:${id}`);
    return r;
  }
  if (cmd === 'stats') {
    const s = await nativeCmd('stats');
    return { ...s, strips: (s.strips ?? []).map(({ id, ...x }: Args) => ({ ...x, key: keyOf(id) })) };
  }
  if (cmd.startsWith('jam.')) return jamRun(cmd.slice(4), args);
  throw new Error(`Unknown guitar engine command: ${cmd}`);
}

// A take pf-host finished: the page gets its take id, not its file
// (<take>.flac, or <take>.flac.wav when pf-host couldn't convert it: renamed <take>.wav so the extension says what it is)
// A multi-strip take has one per armed strip (`takes`), each its own file, all from the same sample; the first one's
// fields stay at the top as before.
function takeDone(m: Args) {
  const { file, takes = [{ strip: undefined, file, latencySamples: m.latencySamples, passes: m.passes }], ...rest } = m; // no paths for the page
  // a file pf-host finished: its extension (a .flac.wav, which it couldn't convert, becomes <name>.wav) and size
  const fin = (file: unknown, name: string) => {
    const ext = String(file).endsWith('.flac') ? 'flac' : 'wav';
    wavFallback(file, takeFile(name, 'wav'));
    let size = 0;
    try {
      size = fs.statSync(takeFile(name, ext)).size;
    } catch {}
    return { ext, size };
  };
  const done = (takes as Args[]).map((t) => {
    const take = path.basename(String(t.file)).split('.')[0];
    if (!native.takes.has(take)) console.warn("jam: a take main.js didn't arm", t.file);
    // its dry copy (Record a dry copy on: <take>-dry.<ext>), as the browser's takes give it (#477): key is the take id
    const dry = t.dry?.file && { key: take, ...fin(t.dry.file, `${take}-dry`), passes: t.dry.passes };
    const one = { dropped: rest.dropped, underruns: rest.underruns, latencySamples: t.latencySamples, passes: t.passes, take, ...fin(t.file, take), key: keyOf(t.strip), ...(dry && { dry }) };
    native.takes.set(take, one); // pending until uploaded (keep) or dropped
    return one;
  });
  return { ...rest, ...done[0], takes: done };
}
// A take with no take.done (pf-host or the app stopped mid-take): its WAV is all but ~the last second (pf-host rewrites
// the header every second). Pending as { take, ext, crashed: true }; nothing on disk, or a WAV header only (armed, never
// recorded: under 4 KB; a FLAC is kept at any size: ~20 s of silence fits in 4 KB): forgotten. Never throws: nativeExit calls it before it restarts pf-host.
const TAKE_EMPTY = 4096;
function strand(take: string) {
  for (const name of [take, `${take}-dry`]) {
    // the take and its dry copy (Record a dry copy): pf-host's FLAC cut short, the .flac.wav beside it is the file
    const flac = takeFile(name);
    try {
      fs.rmSync(flac.replace(/\.flac$/, '.part.flac'), { force: true });
    } catch {}
    if (fs.existsSync(`${flac}.wav`)) wavFallback(`${flac}.wav`, takeFile(name, 'wav'));
  }
  for (const ext of ['flac', 'wav']) {
    let size;
    try {
      size = fs.statSync(takeFile(take, ext)).size;
    } catch {
      continue;
    } // none
    if (size >= TAKE_EMPTY || ext === 'flac') return void native.takes.set(take, { take, ext, size, crashed: true });
    try {
      fs.rmSync(takeFile(take, ext), { force: true });
    } catch {}
  }
  try {
    for (const ext of ['flac', 'wav']) fs.rmSync(takeFile(`${take}-dry`, ext), { force: true }); // its dry copy (#512) goes with it
  } catch {}
  native.takes.delete(take);
}
// A render pf-host finished: the page gets its render id and the file's extension, not its path (r-<render>.flac, or
// .flac.wav when pf-host couldn't convert it: renamed r-<render>.wav)
function renderDone({ file, ...m }: Args) {
  const ext = wavFallback(file, cached({ blob: `r-${m.render}`, ext: 'wav' }));
  let size = 0; // for the upload ticket: the page needn't read the file
  try {
    size = fs.statSync(cached({ blob: `r-${m.render}`, ext })).size;
  } catch {}
  return { ...m, ext, size };
}
// A whole number the page always sends whole and in range (a position in 48 kHz samples, a track index): anything else
// is refused, never replaced by a stand-in (a seek to 0, a 1-sample clip). dflt: what leaving it out means, where allowed.
function jamWhole(v: unknown, lo: number, hi: number, what: string, dflt?: number): number {
  if (v === undefined && dflt !== undefined) return dflt;
  if (!Number.isInteger(v) || (v as number) < lo || (v as number) > hi) throw new Error(`${what} must be a whole number, ${lo} to ${hi}.`);
  return v as number;
}
// The page's jam commands for pf-host, checked (positions: whole 48 kHz samples). The tempo keeps its stand-ins: the page
// ignores a jam.tempo refusal (an older engine has none), so refusing would silently leave the old tempo playing.
async function jamRun(cmd: string, a: Args): Promise<any> {
  const HOUR = JAM.RATE * 3600;
  if (['play', 'stop', 'state'].includes(cmd)) return nativeCmd(`jam.${cmd}`);
  if (cmd === 'seek') return nativeCmd('jam.seek', { pos: jamWhole(a.pos, 0, HOUR, 'pos') });
  if (cmd === 'loop') {
    // {start, end}, or {} for off
    if (a.end === undefined) return nativeCmd('jam.loop', {});
    return nativeCmd('jam.loop', { start: jamWhole(a.start, 0, HOUR, 'start'), end: jamWhole(a.end, 0, HOUR, 'end') });
  }
  if (cmd === 'record') {
    if (jamBool(a.on) && native.rendering?.apart) stopApart(native.rendering); // a take comes first, as pf-host stops its own
    return nativeCmd('jam.record', { on: jamBool(a.on) });
  }
  if (cmd === 'tempo') {
    // the metronome: on the monitor only, never in the call or the take
    return nativeCmd('jam.tempo', {
      bpm: jamNum(a.bpm, 20, 300) ?? 120,
      beats: jamInt(a.beats, 1, 12) ?? 4,
      click: jamBool(a.click),
      level: jamNum(a.level, 0, 1) ?? 0.5,
      countIn: jamInt(a.countIn, 0, 2) ?? 0
    });
  }
  if (cmd === 'mix') {
    const m: Args = { track: jamWhole(a.track, 0, JAM.TRACKS - 1, 'track') };
    if (a.gain !== undefined) m.gain = jamNum(a.gain, 0, 2) ?? 1;
    if (a.pan !== undefined) m.pan = jamNum(a.pan, -1, 1) ?? 0;
    for (const k of ['mute', 'solo', 'stereo']) if (typeof a[k] === 'boolean') m[k] = a[k];
    if (a.eq !== undefined) m.eq = eqOf(a.eq) ?? eqOf({}); // checked and clamped: pf-host refuses anything else
    const r = await nativeCmd('jam.mix', m);
    if (native.jamMix[m.track]) Object.assign(native.jamMix[m.track], m);
    await jamStripsMix();
    return r;
  }
  if (cmd === 'load') {
    // the song's tracks, each clip a cached blob
    const tracks: Args[] = Array.isArray(a.tracks) ? a.tracks : [];
    if (tracks.length > JAM.TRACKS || tracks.reduce((n, t) => n + (t?.clips?.length ?? 0), 0) > JAM.SEGMENTS) throw new Error('Too many tracks or clips.');
    // Mix (#479, #693): every track plays through its own strip, its rack being the track's inserts (an empty one passes it
    // through): its clips as recorded, or a piece flipped to Dry its dry copy here (#478, dryOr). All its pieces go to
    // pf-host as dry, into the track's dry pair, so the track bus never plays them too. Saved in racks/jam-<song>-<id>.json
    const keys = tracks.map((t) => {
      const key = `jam-${a.song}-${t?.id}`; // a song id and a track id, as the page sent them
      return Number.isInteger(t?.id) && RACK_KEY.test(key) ? key : null;
    });
    const clipsOf = (t: Args): Args[] => (Array.isArray(t.clips) ? t.clips : []);
    // only as many as pf-host has strips left for (none without a device), and none for a track with nothing to play: the
    // rest play on the track bus, as in Jam
    let room = native.opened ? GUITARS - native.strips.filter((s) => s.jam === undefined).length : 0;
    const racked = keys.map((k, i) => a.mix === true && !!k && clipsOf(tracks[i]).length > 0 && room-- > 0);
    const r = await nativeCmd('jam.load', {
      tracks: tracks.map((t, i) => ({
        gain: jamNum(t.gain, 0, 2) ?? 1,
        pan: jamNum(t.pan, -1, 1) ?? 0,
        mute: jamBool(t.mute),
        solo: jamBool(t.solo),
        stereo: t.stereo !== false,
        eq: eqOf(t.eq) ?? eqOf({}),
        clips: clipsOf(t).map((c) => {
          const file = dryOr(c),
            dry = racked[i]; // its dry pair, else (Jam, or no room) the track bus
          if (!fs.existsSync(file)) throw new Error("A clip isn't downloaded yet.");
          const length = jamWhole(c.length, 1, HOUR, "a clip's length"),
            fadeIn = Math.min(jamWhole(c.fadeIn, 0, HOUR, 'a fade', 0), length); // fades: whole samples, within the clip
          return {
            file,
            start: jamWhole(c.start, 0, HOUR, "a clip's start"),
            in: jamWhole(c.in, 0, HOUR, "a clip's in", 0),
            length,
            gain: jamNum(c.gain, 0, 4) ?? 1,
            fadeIn,
            fadeOut: Math.min(jamWhole(c.fadeOut, 0, HOUR, 'a fade', 0), length - fadeIn),
            ...(dry && { dry: true }) // into its track's dry pair, heard only through the track's rack (pf-host input 128 + track)
          };
        })
      }))
    });
    // each of those tracks gets a strip, its rack saved by song and track
    const had = native.jam.length;
    native.jamMix = tracks.map((t) => ({ gain: jamNum(t.gain, 0, 2) ?? 1, pan: jamNum(t.pan, -1, 1) ?? 0, mute: jamBool(t.mute), solo: jamBool(t.solo) }));
    native.jam = keys.flatMap((key, jam) => (racked[jam] && key ? [{ key, jam }] : []));
    if (!native.opened || !(had || native.jam.length)) return r;
    let strips: Record<string, Args>;
    try {
      strips = await stripsQueued(native.strips);
    } catch (e) {
      // refused (e.g. a pf-host without jam inputs): no mix track strips, the song as in Jam, the page's strips as they were
      console.warn('jam: mix track strips', (e as Error).message);
      native.jam = [];
      await stripsQueued(native.strips).catch(() => {});
      return jamRun('load', { ...a, mix: false });
    }
    await jamStripsMix();
    return { ...r, racks: Object.fromEntries(native.jam.map(({ key }) => [key, strips[key]]).filter(([, s]) => s)) };
  }
  // {keys: the interface strips to record}: a new take file each (FLAC, 24-bit; a fresh name: pf-host refuses one that
  // exists), all starting on the same sample; {off: true} disarms
  if (cmd === 'arm') {
    if (a.off) {
      for (const [t, d] of native.takes) if (d === null) native.takes.delete(t);
      return nativeCmd('jam.arm', { file: null });
    } // pf-host deletes the empty files
    const keys = (Array.isArray(a.keys) && a.keys.length ? a.keys : native.strips.slice(0, 1).map((s) => s.key)).map(String);
    if (!keys.length || new Set(keys).size !== keys.length) throw new Error('Arm one or more interface strips.');
    const takes = keys.map((key) => ({ key, strip: stripFor(key).id, dry: stripFor(key).rack.dry === true, take: crypto.randomUUID() }));
    await fs.promises.mkdir(path.dirname(takeFile(takes[0].take)), { recursive: true });
    // adjust: the "Recording offset" (converter delay the driver doesn't report), in samples
    const reply = await nativeCmd('jam.arm', { takes: takes.map((t) => ({ strip: t.strip, file: takeFile(t.take), dry: t.dry })), adjust: jamWhole(a.adjust, -48000, 48000, 'adjust', 0) });
    for (const t of takes) native.takes.set(t.take, null); // armed: recording until take.done
    return { ...reply, take: takes[0].take, takes: takes.map(({ key, take }) => ({ key, take })) };
  }
  // A MIDI region's bounce (see pf-host's render) into jam-cache/r-<render>.flac: render is the page's id for what it renders.
  // Notes are [on, length, key, velocity, …] in samples from the region's start (pf-host checks their ranges). A plug-in
  // instrument is one this computer scanned: by the song's cid, else vendor and name; the page never names a file.
  if (cmd === 'render') {
    const file = cached({ blob: `r-${a.render}`, ext: 'flac' }); // a plain id, or it throws
    let sound = { kind: String(a.sound?.kind) },
      plugin: Plugin | undefined, // a built-in kind (pf-host refuses others)
      who: string | undefined, // a rebounce's one plug-in, for its error
      apart = false,
      what: Args = {};
    if (a.rack !== undefined) {
      // A rebounce (#514): a clip's piece (its dry take here, dryOr) through a mix track's saved rack, as the realtime one (#480) plays it
      await pollStates()?.catch(() => {}); // the rack's plug-ins as they sound now (their windows' last turns)
      const key = String(a.rack),
        rack = RACK_KEY.test(key) && (stripOf(key)?.rack ?? rackRead(key));
      if (!rack) throw new Error('That track has no rack.');
      const rb = rebounceChain(rack, stripOf(key));
      ({ who, apart } = rb);
      what = { source: { file: dryOr(a.clip), in: jamWhole(a.clip?.in, 0, HOUR, "a clip's in", 0) }, chain: rb.chain, ...(rb.rt && { rt: true }) };
    } else {
      if (!Array.isArray(a.notes) || a.notes.length > 4 * JAM.NOTES || !a.notes.every(Number.isInteger)) throw new Error(`Notes are whole numbers, up to ${JAM.NOTES}.`);
      what = { notes: a.notes, sound };
    }
    if (a.sound?.kind === 'plugin' && a.rack === undefined) {
      const insts = pluginsLoad()?.plugins.filter((p) => p.inst) ?? [];
      plugin = insts.find((x) => x.cid === a.sound.cid) ?? insts.find((x) => x.vendor === a.sound.vendor && x.name === a.sound.name);
      if (!plugin) throw new Error(`${String(a.sound.name ?? 'That instrument').slice(0, 64)} isn't installed on this computer.`);
      apart = true;
      what.sound = { plugin: { file: plugin.file, uid: plugin.uid } }; // shortcut: no saved state yet (the plan's PR 5 uploads it with the song)
    }
    await fs.promises.mkdir(path.dirname(file), { recursive: true });
    if (native.rendering) throw new Error('a render is running'); // no await between this and the claim; before the rm: it could take the running one's file
    const r: Rendering = (native.rendering = { render: a.render, plugin, who: plugin?.name ?? who, file, apart }); // if pf-host dies now, the plug-in did it
    for (const f of renderFiles(file)) await fs.promises.rm(f, { force: true }); // an older render of it
    const args = {
      render: String(a.render),
      file,
      length: jamWhole(a.length, 1, HOUR, 'length'),
      pre: jamWhole(a.pre, 0, 2 * JAM.RATE, 'pre', JAM.RATE / 2),
      tail: jamWhole(a.tail, 0, 10 * JAM.RATE, 'tail', 10 * JAM.RATE),
      rt: jamBool(a.rt),
      ...what
    };
    if (r.stopped) {
      native.rendering = null;
      throw new Error('stopped');
    } // stopped while the old files went
    if (apart) return renderApart(r, args);
    try {
      return await nativeCmd('render', args);
    } catch (e) {
      native.rendering = null;
      throw e;
    }
  }
  if (cmd === 'render.stop') {
    const r = native.rendering;
    if (!r?.apart) return nativeCmd('render.stop', { render: String(a.render) });
    if (String(r.render) !== String(a.render)) throw new Error('no such render');
    return (stopApart(r), { ok: true });
  }
  throw new Error(`Unknown jam command: ${cmd}`);
}

// A rebounce's chain for pf-host's render (#514): the rack's effects in order (PRE, the amp, POST), bypassed ones left out,
// each by uid with its file (a scanned plug-in's) and saved state. rt: the amp (TONE3000, and NAM through it) renders
// wrong offline, so it is paced to real time; one the live strip st plays without (not installed, or it failed to load)
// is left out too. apart: any VST3 (the amp too) renders in a pf-host of its own; its crash isn't blamed (blame takes it
// out of the saved rack, while the live strip keeps playing it). who: the one plug-in there, named in its error.
function rebounceChain(rack: Rack, st?: Strip) {
  const vst: string[] = [];
  const fx = (e: Effect) => {
    const p = pluginOf(e);
    if (!p) throw new Error(`An effect in the rack isn't installed (any more?).`);
    if (p.file) vst.push(p.name);
    return { uid: p.uid, ...(p.file && { file: p.file }), ...(typeof e.state === 'string' && { state: e.state }) };
  };
  const side = (s: Side) => (Array.isArray(rack[s]) ? rack[s] : []).filter((e) => !e.bypass).map(fx);
  const amp = rack.ampOn !== false && !st?.missing && !st?.error; // on unless turned off, as pf-host gets it (a mix track's starts off)
  const chain = [...side('pre'), ...(amp ? [{ uid: 'amp', ...(typeof rack.amp === 'string' && { state: rack.amp }) }] : []), ...side('post')];
  if (amp) vst.push('TONE3000');
  return { chain, rt: amp, apart: vst.length > 0, who: vst.length === 1 ? vst[0] : undefined };
}
// A VST3 instrument loads on its process's message thread (JUCE and VST3 require it), which is pf-host's command loop: a big
// sampler would stall the call's engine (its replies, meters, a lost device) for as long as it loads. So it renders in a
// pf-host of its own, which opens no device and quits when done; a crash there takes only the bounce (and strikes the
// instrument, as a crash of the engine would).
function renderApart(r: Rendering, args: Args) {
  const proc = (r.proc = spawn(NATIVE_EXE!, [], { stdio: ['pipe', 'ignore', 'inherit', 'pipe'], windowsHide: true }));
  let ended = false;
  const end = () => {
    // it quits once its stdin closes; one that doesn't is killed
    ended = true;
    if (native.rendering === r) native.rendering = null;
    proc.stdin!.end();
    setTimeout(() => proc.exitCode === null && proc.signalCode === null && proc.kill(), 10000);
  };
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => {
      r.hung = true;
      proc.kill();
    }, 120000); // a big sampler loads slowly
    proc.once('error', (e) => {
      clearTimeout(timer);
      end();
      reject(e);
    });
    proc.stdin!.on('error', () => {}); // it may be gone already
    lines(proc.stdio[3] as Readable, (line) => {
      let m;
      try {
        m = JSON.parse(line);
      } catch {}
      if (!m || typeof m !== 'object') return console.log('pf-host (render):', line);
      if (m.event === 'ready') proc.stdin!.write(`${JSON.stringify({ ...args, id: 1, cmd: 'render' })}\n`);
      else if (m.id === 1) {
        clearTimeout(timer);
        if (m.ok) resolve(m);
        else {
          end();
          reject(new Error(m.error));
        }
      } else if (m.event === 'render') nativeSend({ ...m, render: r.render });
      else if (m.event === 'render.error') {
        end();
        nativeSend({ ...m, render: r.render });
      } else if (m.event === 'render.done') {
        // its id and file are main's, never what a plug-in in it may have written
        end();
        nativeSend(renderDone({ ...m, render: r.render, file: String(m.file).endsWith('.flac.wav') ? `${r.file}.wav` : r.file }));
      }
    });
    proc.once('exit', () => {
      clearTimeout(timer);
      if (ended) return;
      if (native.rendering === r) native.rendering = null;
      for (const f of renderFiles(r.file))
        try {
          fs.rmSync(f, { force: true });
        } catch {}
      const who = r.who ?? 'A plug-in in the rack';
      const error = r.stopped ? 'stopped' : r.hung ? `${who} didn't load in 2 minutes` : `${who} stopped`;
      reject(new Error(error)); // before its reply; after it, the event below
      nativeSend({ event: 'render.error', render: r.render, error });
      if (!r.stopped && !r.hung && r.plugin) blame(r.plugin, 'its bounce');
    });
  });
}
const stopApart = (r: Rendering) => {
  r.stopped = true;
  r.proc?.kill();
}; // before its spawn too

// a render's file and what pf-host writes on the way to it (renderDone renames a WAV it fell back to)
const renderFiles = (file: string) => [file, `${file}.wav`, file.replace(/\.flac$/, '.wav'), file.replace(/\.flac$/, '.part.flac')];

function nativeExit(proc: ChildProcess, code: number | string | null | undefined) {
  if (native.proc !== proc) return;
  clearInterval(native.poll);
  native.proc = null;
  native.polling = null;
  native.waiting.forEach((done) => done({ ok: false, error: 'the guitar engine stopped' }));
  for (const [take, done] of native.takes) if (!done) strand(take); // the take it was recording
  const { open } = native,
    rendering = native.rendering?.apart ? null : native.rendering; // one in a pf-host of its own goes on
  const adding = native.adding ?? rendering?.plugin ?? null,
    aux = native.aux?.device;
  Object.assign(native, { opened: null, adding: null, aux: null }, rendering && { rendering: null });
  native.editors.clear(); // its windows went with it
  if (rendering) {
    // its half-written files go too
    for (const f of renderFiles(rendering.file))
      try {
        fs.rmSync(f, { force: true });
      } catch {}
    nativeSend({ event: 'render.error', render: rendering.render, error: 'the guitar engine stopped' });
  }
  for (const st of native.strips) st.applied = false;
  // what was in flight is blamed on its second crash in a row (a restart restores a saved rack's again; an effect the user
  // was adding they add again themselves): a one-off driver crash bans nothing
  blame(adding);
  if (typeof code === 'string') return nativeSend({ event: 'error', message: `Couldn't start the guitar engine (pf-host: ${code}). Is antivirus blocking it?` });
  if (!open || native.quitting) return;
  native.crashes = native.crashes.filter((t) => Date.now() - t < 60000);
  if (native.crashes.push(Date.now()) > 3) {
    native.open = null;
    return nativeSend({ event: 'error', message: "The guitar engine keeps stopping. Check your interface's driver, or take out the last effect you added." });
  }
  nativeRestart(open, aux, code);
}
// what was in flight when a pf-host died (what: which one) is blamed on its second crash in a row
function blame(adding: Adding, what = 'the guitar engine') {
  const { id, guilty } = strike(native.suspect, adding);
  native.suspect = guilty ? null : id;
  if (id && !guilty)
    nativeSend({
      event: 'error',
      message: adding?.amp
        ? `Your amp's saved settings may have stopped ${what}: if they do again, they'll be reset.`
        : `${adding?.name} may have stopped ${what}: if it does again, it'll be taken out.`
    });
  else if (adding?.amp) {
    // the amp's saved state: back to the plug-in's default
    delete adding.amp.rack.amp;
    rackSave(adding.amp);
    nativeSend({ event: 'error', message: `Your amp's saved settings stopped ${what}, so they were reset.` });
  } else if (adding) {
    // that plug-in took the engine down: out of every rack, and left out of the list from now on
    const { plugins, bad } = native.plugins!; // a scanned plug-in's: loaded
    pluginsSave({ ...native.plugins, plugins: plugins.filter((p) => p.bundle !== adding.bundle), bad: [...bad, adding.bundle as string] });
    for (const st of native.strips) {
      for (const s of SIDES) st.rack[s] = st.rack[s]?.filter((e) => e.uid !== adding.uid);
      rackSave(st);
    }
    nativeSend({ event: 'error', message: `${adding.name} stopped ${what}, so it was taken out of your rack and the effects list.` });
  }
}
function nativeRestart(open: Args, aux: string | undefined, code: unknown) {
  nativeSend({ event: 'restarting', code });
  setTimeout(async () => {
    if (native.open !== open) return; // the page closed the device (left voice) or opened another meanwhile
    try {
      await nativeRun('open', open);
      if (aux) await nativeRun('aux', { device: aux }).catch((e) => nativeSend({ event: 'error', message: `${aux} didn't reopen: ${e.message}` }));
      const strips = native.strips.filter((s) => !s.aux || native.aux); // the aux device's wait for the page's next mix if it didn't reopen
      if (strips.length) await stripsQueued(strips); // every strip, its rack and mix
      if (native.master) await nativeRun('monitor', native.master); // as it is now: a Deafen may have come meanwhile
      if (native.track)
        await nativeCmd('track', native.track).catch(() => {
          native.track = null;
          nativeSend({ event: 'track', loaded: false });
        }); // paused where it was
      nativeSend({ event: 'restarted' });
    } catch (e) {
      nativeSend({ event: 'error', message: `The guitar engine stopped and couldn't restart: ${(e as Error).message}` });
    }
  }, 500);
}

function nativeStop() {
  native.quitting = true;
  native.proc?.stdin?.end(); // pf-host closes its device and quits when its stdin closes
  if (native.rendering?.apart) stopApart(native.rendering);
}

const NO_ENGINE = "The native guitar engine isn't in this build.";
function ipc() {
  ipcMain.handle('native-available', () => !!NATIVE_EXE);
  // a port for a pf-host call bus (0: the guitar track's, 1: the voice's), straight into the page's worklet like Add app's; outlives pf-host restarts
  ipcMain.handle('native-pcm', (e, key, bus) => {
    const { port1, port2 }: { port1: PcmPort; port2: Electron.MessagePortMain } = new MessageChannelMain();
    port1.bus = bus === 1 ? 1 : 0;
    native.pcm.add(port1);
    port1.on('close', () => native.pcm.delete(port1)); // the worklet closed it (its mix stopped) or its page went
    port1.start();
    e.sender.postMessage('pcm-port', String(key), [port2]);
  });
  ipcMain.handle('native-call', async (e, cmd, args) => {
    if (!NATIVE_EXE) throw new Error(NO_ENGINE);
    native.owner = e.sender; // events and PCM go to this window
    const a = args && typeof args === 'object' ? args : {};
    if (cmd === 'meters') {
      // pf-host's levels events (20 a second) only while the page shows a meter; never starts pf-host
      native.meters = !!args?.on;
      return native.proc ? nativeCmd('meters', { on: native.meters }).then(() => ({})) : {};
    }
    // preset: files only, no pf-host. Errors as jam-file's: the page never sees a path (a userData file's)
    return (cmd === 'preset' ? presetRun(a) : nativeRun(String(cmd), a)).catch((err) => {
      throw fileError(err);
    });
  });
  // Install free effects (fx-install.ts: its own pinned URLs and hashes, the per-user VST3 folder); progress to the page
  let fxBusy: ReturnType<typeof fxInstall.install> | null = null;
  ipcMain.handle('fx-install', (e) => {
    if (!NATIVE_EXE) throw new Error(NO_ENGINE);
    return (fxBusy ??= fxInstall.install({ fetch: (u, o) => net.fetch(u, o), progress: (text) => e.sender.send('fx-progress', text) }).finally(() => {
      fxBusy = null;
    }));
  });
}

export { native, NATIVE_TEST, nativeRun, nativeStop, strand, takeDone, ipc, strike, writeJson, presetRun, jamWhole, rebounceChain };
