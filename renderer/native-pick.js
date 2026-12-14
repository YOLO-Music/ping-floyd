// Which device a Low latency strip opens in pf-host, and how (desktop only). The page (native-strip.js) picks the device per strip:
// its ASIO driver if it has one (CoreAudio on a Mac), else the same device through Windows audio (WASAPI). main.js opens
// it: WASAPI tries exclusive mode (it takes the device over: the least delay) and falls back to shared mode. Loaded by
// index.html, required by main.js and native-pick.test.js.
const WASAPI = { exclusive: 'Windows Audio (Exclusive Mode)', shared: 'Windows Audio' }; // JUCE's device types
const PATHS = { ASIO: 'ASIO', CoreAudio: 'CoreAudio', null: 'Null (test)', [WASAPI.exclusive]: 'WASAPI exclusive', [WASAPI.shared]: 'WASAPI shared' };

// The ASIO driver for a Windows input name: the one sharing the most brand words with it ("Focusrite USB ASIO" for "Analogue
// 1 + 2 (Focusrite USB Audio)"), else the first matching any other input (a guitar added on the webcam mic), else the first
const ASIO_NOISE = new Set(['asio', 'audio', 'usb', 'driver', 'microphone', 'mic', 'input', 'line', 'analogue', 'analog', 'generic', 'low', 'latency', 'device', 'virtual', 'default', 'communications']);
const brandWords = (s) => String(s ?? '').toLowerCase().split(/[^a-z0-9]+/).filter((w) => w.length > 2 && !ASIO_NOISE.has(w));
function brandMatch(labels, devices) {
  // the most brand words in common; "usb" only breaks a tie (Focusrite USB vs Focusrite Thunderbolt for a USB interface)
  const words = labels.flatMap((l) => String(l ?? '').toLowerCase().split(/[^a-z0-9]+/));
  const score = (d) => brandWords(d.name).filter((w) => words.includes(w)).length * 2 + (/\busb\b/i.test(d.name) && words.includes('usb'));
  return devices.reduce((best, d) => (score(d) > (best ? score(best) : 1) ? d : best), null);
}
function asioFor(label, devices, others = []) {
  return brandMatch([label], devices) ?? brandMatch(others, devices) ?? devices[0];
}
// The name among `names` that a browser label is ("Default - Speakers (Realtek(R) Audio)", "Microphone (Yeti) (046d:0ab7)"):
// Windows audio and Chromium both use the endpoint's friendly name
const named = (label, names) => {
  const name = String(label ?? '').replace(/^(Default|Communications) - /, '');
  return names.filter((n) => name.includes(n)).sort((a, b) => b.length - a.length)[0];
};
// The system's output (Chromium's "Default - MacBook Pro Speakers (Built-in)") among pf-host's output devices, else the first
const outputMatch = (label, outputs) => named(label, outputs) ?? outputs[0];

// The pf-host device ({ type, name }) for a strip whose browser input is `label`: an ASIO (CoreAudio) device matching it,
// else that very device through Windows audio, else as before (an ASIO device matching another input, else the first)
function nativeFor(label, devices, others = []) {
  const drivers = devices.filter((d) => d.type !== 'WASAPI'), wasapi = devices.filter((d) => d.type === 'WASAPI');
  const own = (l) => wasapi.find((d) => d.name === named(l, wasapi.map((x) => x.name)));
  return brandMatch([label], drivers) ?? own(label) ?? (drivers.length ? asioFor(label, drivers, others) : others.map(own).find(Boolean) ?? devices[0]);
}
// WASAPI exclusive takes the device over, so shared instead when the user chose it (Use shared mode: native.shared), when a
// browser strip uses the same mic (it would fail or go silent) or when the output (none: the device's own) is the one friends
// play through (the browser would lose it): JUCE has one mode for both sides
const wasapiShared = (native, micLabels, friendsOutput) => native?.type === 'WASAPI'
  && (native.shared === true || micLabels.some((l) => named(l, [native.device])) || !!named(friendsOutput, [native.output ?? native.device]));
// The hint to send with an open (sent: the one the open device got, undefined when none is open): never a new one during
// a jam take, which a reopen would cut
const hintToSend = (shared, sent, taking) => (taking && sent !== undefined ? sent : shared);
// What a changed hint (a default device, Play friends through, Use shared mode) does to the open device
const hintAction = (native, shared, sent, taking) => (native?.type !== 'WASAPI' || sent === undefined || shared === sent ? 'none' : taking ? 'defer' : 'reopen');

// main.js: pf-host's device types as the page sees them: the platform's own (ASIO, CoreAudio), and on Windows one
// "WASAPI" (the same devices in every Windows audio mode; main picks the mode when it opens)
function nativeTypes(types, own) {
  const shared = own === 'ASIO' && types.find((t) => t.type === WASAPI.shared);
  return [...types.filter((t) => t.type === own), ...(shared ? [{ type: 'WASAPI', inputs: shared.inputs, outputs: shared.outputs }] : [])];
}
// main.js's check of the page's open: only a type its list offers (WASAPI only on Windows, where the own type is ASIO,
// never in tests), a buffer it allows; output only for a type with separate devices, shared only for WASAPI
function openArgs(args, own, test) {
  const open = { type: String(args.type), device: String(args.device), buffer: [64, 128, 256].includes(args.buffer) ? args.buffer : 64 };
  const wasapi = open.type === 'WASAPI' && own === 'ASIO' && !test;
  if (open.type !== (test ? 'null' : own) && !wasapi) throw new Error('No such device.'); // never DirectSound
  if (args.output != null && open.type !== 'ASIO') open.output = String(args.output); // ASIO is one driver
  if (wasapi) open.shared = args.shared === true;
  return open;
}
// ...and its names, against pf-host's list (nativeTypes): a WASAPI input, and the output (none: the device's own)
function checkNames(open, types) {
  const t = types.find((x) => x.type === open.type);
  if (open.type === 'WASAPI' && !t?.inputs.includes(open.device)) throw new Error(`No device ${open.device}.`);
  if (!t?.outputs.includes(open.output ?? open.device)) throw new Error(`No output device ${open.output ?? open.device}.`);
}
// A cmd that refuses once `still()` is false (the page closed or reopened the device meanwhile), so an open can't reopen
// what was closed during its exclusive check
const guarded = (cmd, still) => (c, a) => (still() ? cmd(c, a) : Promise.reject(Object.assign(new Error('Closed meanwhile.'), { closed: true })));
// The device types to try, in order
const openOrder = (open) => (open.type !== 'WASAPI' ? [open.type] : open.shared ? [WASAPI.shared] : [WASAPI.exclusive, WASAPI.shared]);
// Opens it with pf-host (cmd: main's nativeCmd), answering the open reply plus `path` (shown in the strip's row) and, after a
// fallback, `refused` (why exclusive mode wasn't used). Exclusive mode must also run clean: JUCE reads the input on the
// output's clock there, and some pairs (a webcam mic with an interface's outputs) glitched several times a second, measured.
async function openNative(open, cmd, wait = (ms) => new Promise((r) => setTimeout(r, ms))) {
  const { shared, ...args } = open;
  let refused = '', error;
  for (const type of openOrder(open)) {
    try {
      const reply = await cmd('open', { ...args, type, rate: 48000 });
      if (type === WASAPI.exclusive) {
        await wait(700); // a few clicks while it starts are normal
        const before = (await cmd('stats')).dropouts;
        await wait(1500);
        if ((await cmd('stats')).dropouts > before) { refused = 'it clicked in exclusive mode'; await cmd('close'); continue; }
      }
      return { ...reply, path: PATHS[type] ?? type, ...(refused && { refused }) };
    } catch (e) {
      if (e.closed) throw e; // not a refusal: stop
      error = e;
      refused ||= e.message;
    }
  }
  throw openError(open, error);
}
// What a failed open tells the user: how to set 48 kHz, or (Windows audio) what else to try
function openError(open, e) {
  const hz = /runs at ([\d.]+) Hz|sample ?rate/i.exec(e.message); // pf-host's check, or the driver refusing 48 kHz
  const where = { CoreAudio: 'Audio MIDI Setup → the device → Format', WASAPI: 'Sound settings → the device → Properties → Advanced' }[open.type] ?? 'its control panel';
  if (hz) return new Error(`${open.device} ${hz[1] ? `runs at ${Number(hz[1]).toLocaleString('en-US')} Hz` : 'can\'t run at 48 kHz now'}. Set it to 48,000 Hz (${where}), then pick it again.`);
  if (open.type === 'WASAPI') return new Error(`Windows couldn't open ${open.device} (${e.message}). Close other apps using it, or install its maker's ASIO driver, then pick it again.`);
  return e;
}

// A virtual audio device a DAW plays into, by its name as a mic: VB-Audio's cables ("CABLE Output (VB-Audio Virtual
// Cable)") and Voicemeeter, Banana, Potato ("Voicemeeter Out B1 (VB-Audio Voicemeeter VAIO)") on Windows; BlackHole
// ("BlackHole 2ch"), Loopback ("Loopback Audio"), Virtual Audio Cable, Soundflower and Background Music on a Mac. Add input's DAW / Music preset (mixer.js)
const VIRTUAL = /vb-audio|virtual audio cable|\bcable(-[a-d])? output\b|voicemeeter|blackhole|soundflower|background music|\bloopback audio\b/i; // not a Focusrite's "Loopback 1 + 2"
// A DAW strip on Voicemeeter can be Low latency when pf-host lists Voicemeeter's own ASIO driver (Windows)
const dawLowLatency = (label, devices) => /voicemeeter/i.test(label ?? '') && devices.some((d) => d.type === 'ASIO' && /voicemeeter.*asio/i.test(d.name));

// The tuner (native-strip.js): pf-host's pitch as the nearest note (A4 = 440 Hz, equal temperament), its octave and how
// far off it is in cents (-50 to +50); null for no pitch (0)
const NOTE_NAMES = ['C', 'C♯', 'D', 'D♯', 'E', 'F', 'F♯', 'G', 'G♯', 'A', 'A♯', 'B'];
function noteOf(hz) {
  if (!(hz > 0)) return null;
  const m = 69 + 12 * Math.log2(hz / 440), k = Math.round(m);
  return { name: NOTE_NAMES[((k % 12) + 12) % 12], octave: Math.floor(k / 12) - 1, cents: (m - k) * 100 };
}

if (typeof module !== 'undefined') module.exports = { WASAPI, VIRTUAL, dawLowLatency, asioFor, nativeFor, outputMatch, wasapiShared, hintToSend, hintAction, nativeTypes, openArgs, checkNames, guarded, openOrder, openNative, openError, noteOf };
