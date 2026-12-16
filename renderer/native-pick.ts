// Which device a Low latency strip opens in pf-host, and how (desktop only). The page (native-strip.js) picks the device per strip:
// its ASIO driver if it has one (CoreAudio on a Mac), else the same device through Windows audio (WASAPI). main.js opens
// it: WASAPI tries exclusive mode (it takes the device over: the least delay) and falls back to shared mode. Loaded by
// index.html, required by main.js and native-pick.test.js.
// pf-host's devices ({ type, name }), its device types' lists, an open's arguments, and main's nativeCmd
type Dev = { type: string; name: string };
type Types = { type: string; inputs: string[]; outputs: string[] }[];
type Open = { type: string; device: string; buffer: number; output?: string; shared?: boolean };
type Cmd = (cmd: string, args?: object) => Promise<any>;
const WASAPI = { exclusive: 'Windows Audio (Exclusive Mode)', shared: 'Windows Audio' }; // JUCE's device types
// A device name that is an audio interface (an instrument's input, not a mic you talk into): mixer.js's guess for a new
// input, rtc.mainNative's tier
const INTERFACE =
  /focusrite|scarlett|clarett|audient|evo\b|motu|presonus|behringer|umc|steinberg|universal audio|apollo|volt\b|ssl\b|rme|babyface|fireface|quad cortex|helix|line ?6|boss|tascam|roland|m-audio|komplete|arturia|minifuse|irig|apogee|antelope|zoom [a-z]?\d|analogue|analog \d|instrument|hi-?z|\d ?\+ ?\d/i;
const GUITARS = 16; // pf-host's strips (native-host.ts refuses more)
const BUFFERS = [64, 128, 256]; // the buffer sizes a Low latency device opens with (frames); the first is the default
const PATHS: Record<string, string> = { ASIO: 'ASIO', CoreAudio: 'CoreAudio', null: 'Null (test)', [WASAPI.exclusive]: 'WASAPI exclusive', [WASAPI.shared]: 'WASAPI shared' };

// The ASIO driver for a Windows input name: the one sharing the most brand words with it ("Focusrite USB ASIO" for "Analogue
// 1 + 2 (Focusrite USB Audio)"), else the first matching any other input (a guitar added on the webcam mic), else the first
const ASIO_NOISE = new Set([
  'asio',
  'audio',
  'usb',
  'driver',
  'microphone',
  'mic',
  'input',
  'line',
  'analogue',
  'analog',
  'generic',
  'low',
  'latency',
  'device',
  'virtual',
  'default',
  'communications'
]);
const brandWords = (s: unknown) =>
  String(s ?? '')
    .toLowerCase()
    .split(/[^a-z0-9]+/)
    .filter((w) => w.length > 2 && !ASIO_NOISE.has(w));
function brandMatch(labels: unknown[], devices: Dev[]) {
  // the most brand words in common; "usb" only breaks a tie (Focusrite USB vs Focusrite Thunderbolt for a USB interface)
  const words = labels.flatMap((l) =>
    String(l ?? '')
      .toLowerCase()
      .split(/[^a-z0-9]+/)
  );
  const score = (d: Dev) => brandWords(d.name).filter((w) => words.includes(w)).length * 2 + Number(/\busb\b/i.test(d.name) && words.includes('usb'));
  return devices.reduce<Dev | null>((best, d) => (score(d) > (best ? score(best) : 1) ? d : best), null);
}
function asioFor(label: string, devices: Dev[], others: string[] = []) {
  return brandMatch([label], devices) ?? brandMatch(others, devices) ?? devices[0];
}
// The name among `names` that a browser label is ("Default - Speakers (Realtek(R) Audio)", "Microphone (Yeti) (046d:0ab7)"):
// Windows audio and Chromium both use the endpoint's friendly name
const named = (label: unknown, names: string[]) => {
  const name = String(label ?? '').replace(/^(Default|Communications) - /, '');
  return names.filter((n) => name.includes(n)).sort((a, b) => b.length - a.length)[0];
};
// The system's output (Chromium's "Default - MacBook Pro Speakers (Built-in)") among pf-host's output devices, else the first
const outputMatch = (label: unknown, outputs: string[]) => named(label, outputs) ?? outputs[0];

// The pf-host device ({ type, name }) for a strip whose browser input is `label`: an ASIO (CoreAudio) device matching it,
// else that very device through Windows audio, else as before (an ASIO device matching another input, else the first)
function nativeFor(label: string, devices: Dev[], others: string[] = []) {
  const drivers = devices.filter((d) => d.type !== 'WASAPI'),
    wasapi = devices.filter((d) => d.type === 'WASAPI');
  const own = (l: string) =>
    wasapi.find(
      (d) =>
        d.name ===
        named(
          l,
          wasapi.map((x) => x.name)
        )
    );
  return brandMatch([label], drivers) ?? own(label) ?? (drivers.length ? asioFor(label, drivers, others) : (others.map(own).find(Boolean) ?? devices[0]));
}
// WASAPI exclusive takes the device over, so shared instead when the user chose it (Use shared mode: native.shared), when a
// browser strip uses the same mic (it would fail or go silent) or when the output (none: the device's own) is the one friends
// play through (the browser would lose it): JUCE has one mode for both sides
const wasapiShared = (native: { type: string; device: string; output?: string; shared?: boolean } | null | undefined, micLabels: string[], friendsOutput: unknown) =>
  native?.type === 'WASAPI' && (native.shared === true || micLabels.some((l) => named(l, [native.device])) || !!named(friendsOutput, [native.output ?? native.device]));
// The hint to send with an open (sent: the one the open device got, undefined when none is open): never a new one during
// a jam take, which a reopen would cut
const hintToSend = (shared: boolean, sent: boolean | undefined, taking: boolean) => (taking && sent !== undefined ? sent : shared);
// What a changed hint (a default device, Play friends through, Use shared mode) does to the open device
const hintAction = (native: { type?: string } | null | undefined, shared: boolean, sent: boolean | undefined, taking: boolean) =>
  native?.type !== 'WASAPI' || sent === undefined || shared === sent ? 'none' : taking ? 'defer' : 'reopen';

// main.js: pf-host's device types as the page sees them: the platform's own (ASIO, CoreAudio), and on Windows one
// "WASAPI" (the same devices in every Windows audio mode; main picks the mode when it opens)
function nativeTypes(types: Types, own: string): Types {
  const shared = own === 'ASIO' && types.find((t) => t.type === WASAPI.shared);
  return [...types.filter((t) => t.type === own), ...(shared ? [{ type: 'WASAPI', inputs: shared.inputs, outputs: shared.outputs }] : [])];
}
// main.js's check of the page's open: only a type its list offers (WASAPI only on Windows, where the own type is ASIO,
// never in tests), a buffer it allows; output only for a type with separate devices, shared only for WASAPI
function openArgs(args: Record<string, unknown>, own: string, test: boolean) {
  const open: Open = { type: String(args.type), device: String(args.device), buffer: BUFFERS.includes(args.buffer as number) ? (args.buffer as number) : BUFFERS[0]! };
  const wasapi = open.type === 'WASAPI' && own === 'ASIO' && !test;
  if (open.type !== (test ? 'null' : own) && !wasapi) throw new Error('No such device.'); // never DirectSound
  if (args.output != null && open.type !== 'ASIO') open.output = String(args.output); // ASIO is one driver
  if (wasapi) open.shared = args.shared === true;
  return open;
}
// ...and its names, against pf-host's list (nativeTypes): a WASAPI input, and the output (none: the device's own)
function checkNames(open: Open, types: Types) {
  const t = types.find((x) => x.type === open.type);
  if (open.type === 'WASAPI' && !t?.inputs.includes(open.device)) throw new Error(`No device ${open.device}.`);
  if (!t?.outputs.includes(open.output ?? open.device)) throw new Error(`No output device ${open.output ?? open.device}.`);
}
// A cmd that refuses once `still()` is false (the page closed or reopened the device meanwhile), so an open can't reopen
// what was closed during its exclusive check
const guarded =
  (cmd: Cmd, still: () => boolean): Cmd =>
  (c, a) =>
    still() ? cmd(c, a) : Promise.reject(Object.assign(new Error('Closed meanwhile.'), { closed: true }));
// The device types to try, in order
const openOrder = (open: Open) => (open.type !== 'WASAPI' ? [open.type] : open.shared ? [WASAPI.shared] : [WASAPI.exclusive, WASAPI.shared]);
// Opens it with pf-host (cmd: main's nativeCmd), answering the open reply plus `path` (shown in the strip's row) and, after a
// fallback, `refused` (why exclusive mode wasn't used). Exclusive mode must also run clean: JUCE reads the input on the
// output's clock there, and some pairs (a webcam mic with an interface's outputs) glitched several times a second, measured.
async function openNative(open: Open, cmd: Cmd, wait = (ms: number) => new Promise((r) => setTimeout(r, ms))) {
  const { shared, ...args } = open;
  let refused = '',
    error: any;
  for (const type of openOrder(open)) {
    try {
      const reply = await cmd('open', { ...args, type, rate: 48000 });
      if (type === WASAPI.exclusive) {
        await wait(700); // a few clicks while it starts are normal
        const before = (await cmd('stats')).dropouts;
        await wait(1500);
        if ((await cmd('stats')).dropouts > before) {
          refused = 'it clicked in exclusive mode';
          await cmd('close');
          continue;
        }
      }
      return { ...reply, path: PATHS[type] ?? type, ...(refused && { refused }) };
    } catch (e: any) {
      if (e.closed) throw e; // not a refusal: stop
      error = e;
      refused ||= e.message;
    }
  }
  throw openError(open, error);
}
// What a failed open tells the user: how to set 48 kHz, or (Windows audio) what else to try
function openError(open: Open, e: Error) {
  const hz = /runs at ([\d.]+) Hz|sample ?rate/i.exec(e.message); // pf-host's check, or the driver refusing 48 kHz
  const where = ({ CoreAudio: 'Audio MIDI Setup → the device → Format', WASAPI: 'Sound settings → the device → Properties → Advanced' } as Record<string, string>)[open.type] ?? 'its control panel';
  if (hz) return new Error(`${open.device} ${hz[1] ? `runs at ${Number(hz[1]).toLocaleString('en-US')} Hz` : "can't run at 48 kHz now"}. Set it to 48,000 Hz (${where}), then pick it again.`);
  if (open.type === 'WASAPI') return new Error(`Windows couldn't open ${open.device} (${e.message}). Close other apps using it, or install its maker's ASIO driver, then pick it again.`);
  return e;
}

// A virtual audio device a DAW plays into, by its name as a mic: VB-Audio's cables ("CABLE Output (VB-Audio Virtual
// Cable)") and Voicemeeter, Banana, Potato ("Voicemeeter Out B1 (VB-Audio Voicemeeter VAIO)") on Windows; BlackHole
// ("BlackHole 2ch"), Loopback ("Loopback Audio"), Virtual Audio Cable, Soundflower and Background Music on a Mac. Add input's DAW / Music preset (mixer.js)
const VIRTUAL = /vb-audio|virtual audio cable|\bcable(-[a-d])? output\b|voicemeeter|blackhole|soundflower|background music|\bloopback audio\b/i; // not a Focusrite's "Loopback 1 + 2"
// A Bluetooth device by its Chromium label (Mac: "AirPods Pro", "… (Bluetooth)"; Windows: "… Hands-Free AG Audio", "(BT)"):
// the jam room's one-time hint (#534); a name that doesn't say so counts as wired
const BLUETOOTH = /bluetooth|airpods|\bbuds|hands-?free|\(BT\)/i;
// A DAW strip on Voicemeeter can be Low latency when pf-host lists Voicemeeter's own ASIO driver (Windows)
const dawLowLatency = (label: string | null | undefined, devices: Dev[]) => /voicemeeter/i.test(label ?? '') && devices.some((d) => d.type === 'ASIO' && /voicemeeter.*asio/i.test(d.name));

// ---------- hooking up a DAW (mixer.js's DAW / Music preset and #daw-help, main.js's `daws`, jam-play.js's Measure)
// An interface's loopback (what it plays, back as an input), by a browser label (Focusrite's "Loopback 1 + 2 (Focusrite USB
// Audio)") or pf-host's channel names ("Loopback 1", MOTU's "Loopback L", Audient's "Loop-back 1"). Rogue Amoeba's "Loopback
// Audio" is a virtual device (VIRTUAL). RME's TotalMix loopback reuses the normal input names: not found by name.
const isLoopback = (label: string | null | undefined) => /\bloop-?back\b/i.test(label ?? '') && !VIRTUAL.test(label ?? '');
const dawSource = (label: string | null | undefined) => VIRTUAL.test(label ?? '') || isLoopback(label); // a device a DAW plays into: not a mic
// pf-host's input channel names: the first channel of the first loopback pair, else null
const loopbackPair = (names: string[] | null | undefined) => {
  const c = (names ?? []).findIndex((n, k) => isLoopback(n) && isLoopback(names?.[k + 1]));
  return c < 0 ? null : c;
};
// DAWs by their process: Windows' ProcessName ("reaper", "FL64", "Ableton Live 12 Suite"), the Mac's executable path ("/Applications/
// Logic Pro X.app/Contents/MacOS/Logic Pro X"). main.js answers only these names, never the process list.
const DAWS: [string, RegExp][] = [
  ['Reaper', /(^|\/)reaper(64)?$/i],
  ['Ableton Live', /ableton live/i],
  ['FL Studio', /fl studio|(^|\/)(fl(64)?|osxfl)$/i],
  ['Cubase', /cubase/i],
  ['Nuendo', /nuendo/i],
  ['Studio One', /studio one/i],
  ['Bitwig Studio', /bitwig/i],
  ['Logic Pro', /logic pro/i],
  ['GarageBand', /garageband/i],
  ['Pro Tools', /pro ?tools/i],
  ['Reason', /(^|\/)reason( \d+)?$/i],
  ['Ardour', /(^|\/)ardour[-\d.]*$/i]
];
const dawsIn = (procs: unknown[]) => DAWS.filter(([, re]) => procs.some((p) => re.test(String(p).trim()))).map(([name]) => name);
const plainName = (label: unknown) =>
  String(label ?? '')
    .replace(/^(Default|Communications) - /, '')
    .replace(/\s*\((Virtual|Built-in|Aggregate)\)$/, '');
// The device the DAW plays into, for the input picked here ("CABLE Output (VB-Audio Virtual Cable)": "CABLE Input")
function dawOut(label: unknown) {
  const name = plainName(label);
  if (isLoopback(name)) return 'your audio interface';
  if (/voicemeeter/i.test(name)) return /aux/i.test(name) ? 'Voicemeeter AUX Input' : /vaio3/i.test(name) ? 'Voicemeeter VAIO3 Input' : 'Voicemeeter Input';
  if (/vb-audio|virtual audio cable/i.test(name)) return name.replace(/\bOutput\b/, 'Input').replace(/\s*\(.*\)$/, '');
  return name || null; // BlackHole, Loopback Audio, Soundflower: one name for both ends
}
// Measure's output: the cable's other end among the output devices ({ deviceId, label }), for an interface's loopback its
// own outputs (the same device in brackets); none: undefined
function cableEnd(label: unknown, outputs: { deviceId: string; label: string }[]) {
  const own = outputs.filter((d) => !['default', 'communications'].includes(d.deviceId)),
    name = plainName(label),
    out = dawOut(label);
  if (!name) return undefined;
  if (isLoopback(name)) {
    const dev = /\(([^()]+)\)$/.exec(name)?.[1];
    return dev ? own.find((d) => plainName(d.label).endsWith(`(${dev})`)) : undefined;
  }
  return own.find((d) => plainName(d.label) === name || plainName(d.label) === out || plainName(d.label).startsWith(`${out} (`));
}
// Whether a new DAW strip's Hear starts on: off when it would feed the cable back into itself (its other end is your
// output) or you already hear the DAW another way (why), so not twice. warn: the strip's red line while Hear is on
// anyway, only where that is sure (feedback, a loopback), not for the guesses (Voicemeeter's A1, a Multi-Output Device).
function dawHear(label: string | null | undefined, systemOutput: string | null | undefined) {
  const end = dawOut(label);
  if (
    end &&
    String(systemOutput ?? '')
      .toLowerCase()
      .includes(end.toLowerCase())
  )
    return { listen: false, why: `${end} is also your output: Hear would feed it back into itself`, warn: 'Feeds back: turn Hear off', feeds: true };
  if (isLoopback(label)) return { listen: false, why: 'your interface already plays your DAW', warn: 'Heard twice? Turn Hear off' };
  if (/voicemeeter/i.test(label ?? '')) return { listen: false, why: 'Voicemeeter plays your DAW on A1 (when its A1 is on)' };
  if (/multi-output/i.test(systemOutput ?? '')) return { listen: false, why: "your Mac's Multi-Output Device already plays it" };
  return { listen: true };
}
// Measure: how many frames the clicks (at frames `clicks`) took to come back in `samples` (mono, from frame `from`): the
// median of those heard clearly over what was there just before; null when fewer than two came back (none heard, or the
// DAW still playing)
function clickDelay(samples: ArrayLike<number>, from: number, clicks: number[], max = 24000) {
  const peak = (a: number, b: number) => {
    let m = 0;
    for (let i = Math.max(0, a); i < Math.min(samples.length, b); i++) m = Math.max(m, Math.abs(samples[i]));
    return m;
  };
  const got = [];
  for (const c of clicks) {
    const at = c - from,
      before = peak(at - 4800, at),
      top = peak(at, at + max);
    if (at < 0 || top < 0.01 || before > top / 4) continue;
    let i = at;
    while (Math.abs(samples[i]) < top / 2) i++;
    got.push(i - at);
  }
  return got.length < 2 ? null : got.sort((a, b) => a - b)[got.length >> 1];
}

export {
  INTERFACE,
  BUFFERS,
  nativeFor,
  wasapiShared,
  hintToSend,
  hintAction,
  outputMatch,
  dawSource,
  GUITARS,
  brandWords,
  loopbackPair,
  isLoopback,
  dawHear,
  dawLowLatency,
  dawOut,
  plainName,
  BLUETOOTH,
  cableEnd,
  clickDelay,
  WASAPI,
  VIRTUAL,
  DAWS,
  dawsIn,
  asioFor,
  nativeTypes,
  openArgs,
  checkNames,
  guarded,
  openOrder,
  openNative,
  openError
};
