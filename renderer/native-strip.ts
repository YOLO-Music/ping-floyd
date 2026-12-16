// The native guitar engine's UI (desktop, pf-host): the Low latency row, the guitar's channel strip (inserts, amp),
// TONE3000; the backing track and Song strip (native-track.ts) and the effects dialog and free effects (native-fx.ts) are
// split off by job, and re-exported here for the page. Strict TypeScript (S6, #505). A page module importing app.js's
// names (index.html's order: before mixer.js; load-time code uses only earlier files).
// ---------- native guitar engine
// A Guitar strip (desktop, only where main.js found pf-host: Windows and macOS) runs in pf-host: the interface (ASIO
// on Windows, CoreAudio on macOS) and the strip's rack (PRE effects, the TONE3000 plug-in or none, POST effects) in the driver's callback, a few
// ms to hear yourself (rtc.openNatives). Up to 16 guitar strips, each an input (or pair) of the one interface with its own
// rack, fader, Send and Listen (pf-host's mix). main.js saves each rack (channels, effects, plug-in states) per strip
// (input.key) and restores it; the page only draws main's answer (part.native.rack).
import './app.js';
import './ui.js';
import './native-track.js';
import './native-fx.js';
import { MAC } from './sdp.js';
import { rtc } from './rtc.js';
import { BUFFERS, nativeFor, wasapiShared, hintToSend, hintAction, outputMatch } from './native-pick.js';
import { desktop, state, el, iconOf } from './app.js';
import { uiPicker, uiToggle, uiRow, uiInfo } from './ui.js';
import { renderMixer, changeInputs, saveInputs, stripPop, setSlot, popOpener, announce } from './mixer.js';
import { jam } from './jam.js';
import { gotJamEngine } from './jam-play.js';
import { trackLines, set$trackLines, songStrip, clock, playsForPick } from './native-track.js';
import { fx, openFx } from './native-fx.js';
import type { Input } from './mix.js';
type Device = { type: string; name: string }; // an interface pf-host can open, by its driver type
type Native = NonNullable<Input['native']> & { shared?: boolean };
type Level = { peak: number; rms: number; in?: number };
type Stats = { open?: boolean; dropouts: number; buffer?: number; roundTripMs?: number; pluginLatencySamples?: number; strips?: { key: string; latencySamples: number; plugins: number }[] };
type Track = { loaded?: boolean; playing?: boolean; loop?: boolean; name: string; dur: number; pos: number; volume: number; syncMs?: number | null };
type Side = 'pre' | 'post';
type Slot = { slot: number; name: string; uid?: string; bypass?: boolean; hasEditor?: boolean; latencySamples: number }; // an insert
// a strip's rack, main's answer to every rack change (native-host.js)
type Rack = { pre: Slot[]; post: Slot[]; ampOn?: boolean; dry?: boolean; voice?: boolean; latencySamples?: number; inputNames: string[]; outputNames: string[]; inputs: number[]; outputs: number[] };
type Plugin = { uid: string; name: string; vendor: string; category: string }; // pf-host --scan's, and the built-ins
type Ev = any; // pf-host's events as main passes them on: JSON, by their event name
const T3K_PLUGIN = 'https://www.tone3000.com/plugin/download';
const DRIVER = MAC ? 'CoreAudio' : 'ASIO'; // what pf-host opens (main.js; Windows: else WASAPI)
const nativeState: {
  devices: Device[] | null;
  outputs?: string[];
  stats: Stats | null;
  dropAt: number;
  note: string;
  track: Track | null;
  levels: Record<string, Level> | null;
  bus?: Record<string, Level>;
} = { devices: null, stats: null, dropAt: -1e9, note: '', track: null, levels: null }; // devices: [{ type, name }], listed when the mixer opens; track: pf-host's last track event; levels: each strip's meter (key -> { peak, rms } dBFS)
let lateLines: (() => void)[] = []; // the Low latency settings' latency and dropout lines, refreshed each second by drawMeters
window.pingFloyd?.native
  ?.available()
  .then((ok: boolean) => {
    rtc.nativeOk = ok;
    if (ok) window.pingFloyd.native.onEvent(nativeEvent);
    renderMixer();
  })
  .catch(() => {});

// A saved guitar strip. Saved In-app ones (engine 'app' or none, no ASIO device) become native: listNative picks their
// driver by the interface they were on.
function guitarSaved(i: Record<string, any> | null | undefined) {
  const vocal = i?.vocal === true && { vocal: true }; // the Vocal preset's: on the voice track while its amp is None (main.js)
  if (!desktop || i?.type !== 'guitar') return { ...(typeof i?.key === 'string' && { key: i.key }), ...vocal }; // a guitar made Voice keeps its key
  const n = i.native ?? {};
  return {
    ...vocal,
    type: 'guitar',
    key: typeof i.key === 'string' ? i.key : crypto.randomUUID(),
    ...(Number.isInteger(i.channel) && i.channel >= 0 && i.channel < 64 && { channel: i.channel }), // any input of the interface
    native: {
      type: String(n.type ?? 'ASIO'),
      device: typeof n.device === 'string' ? n.device : '',
      buffer: BUFFERS.includes(n.buffer) ? n.buffer : 64,
      ...(typeof n.output === 'string' && { output: n.output }),
      ...(n.shared === true && { shared: true })
    }
  };
}

async function listNative() {
  if (!rtc.nativeOk) return;
  const types: { type: string; inputs: string[]; outputs: string[] }[] = await window.pingFloyd.native.call('list').catch(() => []);
  nativeState.devices = types.flatMap((t) => t.inputs.map((name) => ({ type: t.type, name })));
  nativeState.outputs = types.filter((t) => t.type !== 'ASIO').flatMap((t) => t.outputs); // to hear an input-only device on (an ASIO driver is both)
  rtc.inputs.filter((x) => x.type === 'guitar' && x.native?.device).forEach((x) => pickNative(x, x.native?.device)); // outputs may have changed
  // a guitar with no driver yet (new, or saved In-app) gets one as soon as one is listed (plugged in later)
  const fresh = rtc.inputs.filter((x) => x.type === 'guitar' && !x.native?.device);
  fresh.forEach(useNative);
  if (fresh.some((x) => x.native?.device)) await changeInputs(() => {});
}

const ENGINE_NOTES: Record<string, string> = {
  restarting: 'The low latency engine stopped: restarting it…',
  restarted: '',
  closed: 'Your interface stopped (unplugged?). Plug it back in, then pick it again.'
};
function nativeEvent(ev: Ev) {
  if (ev.event === 'levels') {
    nativeState.levels = ev.strips;
    nativeState.bus = ev.bus;
    return;
  } // 20x a second: drawMeters reads them
  gotJamEngine?.(ev); // jam-play.js sees every engine event (its own, restarts, errors, stats)
  if (ev.event === 'jam' || ev.event === 'take.done' || ev.event?.startsWith('render') || ev.event === 'stopped' || ev.event === 'jam.reload') return; // a bounce's: jam.js; stopped: idle (native-host.js nativeIdle)
  if (ev.event === 'track') {
    const was = nativeState.track;
    nativeState.track = ev;
    rtc.trackPlaying = !!ev.playing;
    if (was?.playing !== ev.playing || was?.loop !== ev.loop || was?.name !== ev.name) renderMixer();
    else trackLines.forEach((f) => f());
  } else if (ev.event === 'stats') {
    if (ev.dropouts > (nativeState.stats?.dropouts ?? ev.dropouts)) nativeState.dropAt = performance.now(); // counts since the device opened
    nativeState.stats = ev; // drawn by the row's lateLines
    if (rtc.hintWaiting) wasapiCheck(); // after the take
  } else if (ev.event !== 'editor') {
    nativeState.note = ENGINE_NOTES[ev.event] ?? ev.message ?? '';
    if (ev.event === 'restarted' || ev.event === 'closed') nativeState.stats = null;
    if (ev.event === 'restarted') {
      // pf-host gave the effects new ids
      for (const { native, input } of rtc.mixParts)
        if (native)
          window.pingFloyd.native.call('rack', { key: input.key }).then(
            (r: Rack) => {
              native.rack = r;
              renderMixer();
            },
            () => {}
          );
    }
    renderMixer();
  }
}

// The device of the strip's interface (native-pick.js: its ASIO driver, else Windows audio; tests list only the null
// device). Never muted: a strip made Guitar that stayed muted sent friends nothing.
function useNative(input: Input) {
  const devices = nativeState.devices ?? [];
  if (!devices.length) return;
  const mics = (state.devices ?? []).filter((x) => x.kind === 'audioinput');
  const other = rtc.inputs.find((x) => x !== input && x.type === 'guitar' && devices.some((d) => d.name === x.native?.device))?.native; // one interface at a time
  const d = other
    ? { type: other.type, name: other.device }
    : nativeFor(
        mics.find((x) => x.deviceId === input.id)?.label ?? input.label ?? '',
        devices,
        mics.map((x) => x.label)
      );
  input.muted = false;
  input.native = { buffer: other?.buffer ?? 64, ...input.native, type: d.type, device: d.name };
  pickNative(input, d.name);
}
// A browser strip's device name (its saved one while the device isn't listed)
const micLabel = (input: Input, devices: MediaDeviceInfo[] = state.devices ?? []) => devices.find((d) => d.kind === 'audioinput' && d.deviceId === (input.id || 'default'))?.label ?? input.label;
// WASAPI exclusive takes the device over (native-pick.js): shared when chosen, or when a browser strip or friends' output
// needs the device. Never changed during a jam take (a reopen would cut it): wasapiCheck applies it after.
const sharedNow = (native: Native | undefined) =>
  wasapiShared(
    native as Parameters<typeof wasapiShared>[0], // a guitar strip's has its type and device (guitarSaved, useNative)
    rtc.inputs.filter((x) => !x.type && !x.app).map((x) => micLabel(x) ?? ''),
    state.devices?.find((d) => d.kind === 'audiooutput' && d.deviceId === (state.outputId || 'default'))?.label
  );
const jamTaking = () => typeof jam === 'object' && !!jam?.rec; // jam.js
rtc.wasapiShared = (native) => hintToSend(sharedNow(native), rtc.wasapiSharedSent, jamTaking());
// A default device, Play friends through or Use shared mode changed what the open WASAPI device should be: reopen it, or
// after the take (nativeEvent's stats look again while one waits)
function wasapiCheck() {
  const first = rtc.mainNative(rtc.inputs.filter((x) => x.type === 'guitar')); // the device openNatives opened, not the first by place
  const act = hintAction(first, sharedNow(first), rtc.wasapiSharedSent, jamTaking());
  rtc.hintWaiting = act === 'defer';
  if (act === 'reopen') changeInputs(() => {});
}

// A muted guitar says so in its row: the strip's small Mute lamp was missed and friends heard nothing
function mutedLine(input: Input, i: number, n: number) {
  if (!input.muted) return [];
  const un = el('button', { type: 'button', className: 'file-btn', textContent: 'Unmute', ariaLabel: `Input ${n} unmute` });
  un.onclick = () => {
    rtc.setInputMuted(i, false);
    saveInputs();
    renderMixer();
  };
  return [el('p', { className: 'muted-line' }, "Muted: friends can't hear this input. ", un)];
}

// The interfaces to pick (the strip's tape), the saved one first if it's gone. Beside another strip's interface,
// any other device but an ASIO driver is that strip's "Other input" (pf-host's aux device: rtc.openNatives)
const DRIVER_NAMES: Record<string, string> = { ASIO: 'ASIO (best)', WASAPI: 'Windows audio' };
function nativeOptions(input: Input) {
  const { device } = input.native ?? {},
    devices = nativeState.devices ?? [];
  const first = rtc.mainNative(rtc.inputs.filter((x) => x.type === 'guitar')),
    main = first && first !== input.native && first.device; // the interface
  const as = (d: Device) => (!main || d.name === main ? d.name : d.type === 'ASIO' ? d.name : `Other input: ${d.name}`);
  const option = (d: Device) => new Option(as(d), d.name, false, d.name === device);
  const types = [...new Set(devices.map((d) => d.type))]; // Windows: ASIO drivers, then every device through Windows audio
  const options = types.length > 1 ? types.map((t) => el('optgroup', { label: DRIVER_NAMES[t] ?? t }, ...devices.filter((d) => d.type === t).map(option))) : devices.map(option);
  if (device && !devices.some((d) => d.name === device)) options.unshift(new Option(`${device} (not found)`, device, true, true));
  return options.length ? options : [new Option('No audio device found', '')];
}
function pickNative(input: Input, name: string | undefined) {
  const d = nativeState.devices?.find((x) => x.name === name);
  const native: Native = (input.native ??= {});
  if (d && d.name !== native.device) delete native.shared; // Use shared mode was for the old device
  if (d) Object.assign(native, { type: d.type, device: d.name });
  // a device with no outputs (a Mac's built-in or a USB mic, any Windows audio input) plays you back on another: the
  // system's output at first
  const outs = nativeState.outputs ?? [];
  if (d?.type === 'ASIO' || outs.includes(native.device ?? '')) delete native.output;
  else if (!outs.includes(native.output ?? '')) native.output = outputMatch(state.devices?.find((x) => x.kind === 'audiooutput' && x.deviceId === 'default')?.label, outs);
}

// A Low latency strip's settings. On the strip: a slot with the buffer and how late you hear yourself (red on an error,
// amber while it drops out) and a red line for what needs doing; in its popover the buffer, the device's figures and
// prompts, its errors. (The monitor outputs sit in the rack, with the input and effects: nativeTop.)
function nativeSettings(input: Input, i: number, n: number) {
  const part = rtc.part(input),
    rack = part?.native?.rack,
    error = part?.error ?? nativeState.note;
  const ms = el('small'),
    pop = stripPop(input, n, nativeRow(input, i, ms));
  const shared = part?.native?.path === 'WASAPI shared';
  const slot = setSlot(
    pop,
    `Input ${n} buffer`,
    { ariaLabel: `Input ${n} low latency settings`, title: 'The buffer, how late you hear yourself, the device it runs on' },
    !!part?.native && !error,
    firstGuitar(input) ? `${shared ? part?.native?.buffer : (input.native?.buffer ?? 64)} samples` : 'Latency',
    ms
  );
  slot.classList.toggle('err', !!error);
  slot.classList.toggle('warn', performance.now() - nativeState.dropAt <= 10000); // dropouts lately (the row's show() also keeps it, between renders)
  // what needs doing, said on the strip (the popover has the whole of it)
  const say =
    error ||
    (!rtc.nativeOk
      ? 'Low latency runs only in the desktop app.'
      : !nativeState.devices?.length
        ? 'No audio device is listed.'
        : input.muted
          ? "Muted: friends can't hear this input."
          : rack?.ampOn !== false && part?.native?.missing
            ? "TONE3000 isn't installed."
            : '');
  const alert = say && popOpener(pop, '', el('button', { type: 'button', className: 'strip-alert', textContent: say, title: say }));
  return { pop, slots: [slot], alert };
}

// The popover's body under the chain: one status line ("7.9 ms · 64 samples · ASIO · 1 plug-in", the buffer a picker in
// it, the latency's colour its band), then only what needs doing, a line each; the longer help is in ⓘs (#639)
function nativeRow(input: Input, i: number, ms: HTMLElement) {
  const n = i + 1,
    part = rtc.part(input);
  const row = el('div', { className: 'pop-body guitar-row' });
  if (!rtc.nativeOk) return (row.append(el('p', { className: 'hint', textContent: 'Low latency runs in the Windows and Mac desktop apps. Turn it off on this input, or remove it.' })), row);
  const native: Native = (input.native ??= {}),
    rack: Rack | undefined = part?.native?.rack,
    first = firstGuitar(input); // the interface's settings (buffer, output) are its first strip's
  if (!nativeState.devices?.length) {
    const how =
      DRIVER === 'ASIO'
        ? "Plug in your mic or interface (its maker's ASIO driver is best, if it has one), then open the mixer again."
        : 'Plug it in (most need no driver on a Mac), set it to 48 kHz in Audio MIDI Setup, then open the mixer again.';
    row.append(el('p', { className: 'strip-error' }, 'Low latency needs an audio device: none is listed. ', uiInfo(how, 'connecting a device')));
    return row;
  }
  if (rack?.ampOn !== false && part?.native?.missing) {
    const check = el('button', { type: 'button', className: 'file-btn', textContent: 'Check again', ariaLabel: `Input ${n} check for TONE3000` });
    check.onclick = () => changeInputs(() => {});
    row.append(
      el('a', { className: 'file-btn primary big', href: T3K_PLUGIN, target: '_blank', textContent: 'Install the TONE3000 plug-in (free)' }),
      el('div', { className: 'pop-buttons' }, check, el('span', { textContent: "Friends hear your dry sound until it's installed." }))
    );
  }
  if (!part?.native) row.append(el('p', { className: 'hint', textContent: 'Your effects and backing track show on the strip once your interface opens.' }));

  // the status line: the driver's own figures (in + out + this strip's plug-ins), not a cable measurement
  const path = part?.native?.path, // what main.js opened (native-pick.js)
    shared = path === 'WASAPI shared';
  const late = el('span', { className: 'st late' }),
    count = el('span', { className: 'st plugin-count' });
  let buffer: HTMLElement | null = null;
  if (first && shared) buffer = el('span', { className: 'st', title: 'Windows sets it in shared mode', textContent: `${part?.native?.buffer} samples` });
  else if (first) {
    const pick = uiPicker(
      { className: 'inline', ariaLabel: `Input ${n} buffer`, title: 'Smaller is less late; bigger if you hear clicks' },
      BUFFERS.map((b) => ({ value: String(b), label: `${b} samples` })),
      native.buffer ?? 64
    );
    pick.onchange = () =>
      changeInputs(() => {
        native.buffer = +pick.value;
      });
    buffer = pick;
  }
  const why = (
    {
      'WASAPI exclusive': `Ping Floyd has ${native.device} to itself while the mixer runs (other apps can't use it).`,
      'WASAPI shared': `Windows mixes it with other apps, which adds delay. ${native.shared ? 'You chose shared mode.' : part?.native?.refused ? `Exclusive mode didn't work (${part.native.refused}).` : "Exclusive mode would take the device from your other inputs or from friends' sound."} An ASIO driver is quickest, if the device has one.`
    } as Record<string, string>
  )[path];
  const driver = path && el('span', { className: 'st path', title: `Running on ${path}` }, path, ...(why ? [uiInfo(why, path)] : []));
  row.append(el('p', { className: 'strip-status' }, late, ...(buffer ? [el('span', { className: 'st' }, buffer)] : []), ...(driver ? [driver] : []), count));
  const drops = el('p', { className: 'cpu-warn', hidden: true, textContent: 'Dropouts (clicks): pick a bigger buffer.' });
  // exclusive mode that clicks: shared instead, kept for this device (wasapiShared; after a take, wasapiCheck)
  const useShared =
    path === 'WASAPI exclusive' &&
    first &&
    el('button', {
      type: 'button',
      className: 'file-btn',
      hidden: true,
      textContent: 'Use shared mode',
      ariaLabel: `Input ${n} use shared mode`,
      title: 'Windows mixes it with other apps: a little more delay, fewer clicks'
    });
  if (useShared)
    useShared.onclick = () => {
      native.shared = true;
      saveInputs();
      renderMixer();
      wasapiCheck();
    };
  const show = () => {
    const s = nativeState.stats?.open ? nativeState.stats : part?.native,
      mine = nativeState.stats?.strips?.find((x) => x.key === input.key);
    // roundTripMs counts the first strip's plug-ins: this strip's instead
    const ms2 = s?.roundTripMs && s.roundTripMs + ((mine?.latencySamples ?? rack?.latencySamples ?? 0) - (s.pluginLatencySamples ?? 0)) / 48;
    const band = !ms2 ? '' : ms2 < 10 ? 'feels instant' : ms2 < 15 ? 'playable' : ms2 < 25 ? 'OK' : 'laggy';
    late.textContent = ms2 ? `${ms2.toFixed(1)} ms, ${band}` : ''; // the band in words too, not by its colour alone
    late.dataset.band = ({ 'feels instant': 'green', playable: 'green', OK: 'amber', laggy: 'red' } as Record<string, string>)[band] ?? '';
    late.title = ms2 ? `How late you hear yourself. The driver's figure at ${s.buffer} samples (in + out + plug-ins), not a cable measurement` : '';
    ms.textContent = ms2 ? `${ms2.toFixed(1)} ms` : ''; // the strip's slot
    count.textContent = mine ? `${mine.plugins} plug-in${mine.plugins === 1 ? '' : 's'}` : '';
    const hide = performance.now() - nativeState.dropAt > 10000;
    if (drops.hidden && !hide) announce(drops.textContent);
    drops.hidden = hide;
    ms.parentElement?.classList.toggle('warn', !hide); // the slot's LED goes amber
    if (useShared) useShared.hidden = hide;
  };
  show();
  lateLines.push(show);
  row.append(drops, ...(useShared ? [useShared] : []));
  if (native.shared && shared && first) {
    // the choice back (Use shared mode)
    const ex = el('button', { type: 'button', className: 'file-btn', textContent: 'Try exclusive mode', ariaLabel: `Input ${n} try exclusive mode` });
    ex.onclick = () => {
      delete native.shared;
      saveInputs();
      renderMixer();
      wasapiCheck();
    };
    row.append(ex);
  }
  if (native.output && first) {
    // an input-only device (a Mac's or a Windows audio mic): you hear yourself and the song on another
    const out = uiPicker(
      { ariaLabel: `Input ${n} hear on device`, title: 'Where you hear yourself and the song' },
      (nativeState.outputs ?? []).map((o) => ({ value: o, label: o, icon: 'headphones' })),
      native.output
    );
    out.onchange = () =>
      changeInputs(() => {
        native.output = out.value;
      });
    row.append(uiRow('Hear on', '', out, 'Where you hear yourself and the song. Wear headphones while you record: from speakers the song bleeds into the mic.'));
  }
  const slow = rack ? [...rack.pre, ...rack.post].filter((s) => s.latencySamples > 0) : [];
  if (slow.length)
    row.append(
      el(
        'p',
        { className: 'cpu-warn' },
        `Adds delay: ${slow.map((s) => `${s.name} +${(s.latencySamples / 48).toFixed(1)} ms`).join(', ')} `,
        uiInfo('These plug-ins add delay to what you hear. Bypassing keeps it; remove one for the least delay.', 'plug-in delay')
      )
    );
  if (nativeState.track?.loaded && first && !input.listen) row.append(el('p', { className: 'hint', textContent: 'Turn on Hear to hear yourself too (the track plays either way).' }));
  row.append(...mutedLine(input, i, n), ...voiceLine(rack));
  const error = part?.error ?? nativeState.note;
  if (error) row.append(el('p', { className: 'strip-error', textContent: error }));
  trackLines.forEach((f) => f());
  return row;
}

// A vocal with no amp goes to friends on your voice track (main.js busOf), not the guitar track
const voiceLine = (rack: Rack | undefined) =>
  rack?.voice
    ? [
        el(
          'p',
          { className: 'hint' },
          'On your voice track, not the guitar track ',
          uiInfo("Friends hear this vocal with your voice, so Mute friends' instruments (Mute instr.) doesn't mute it. An amp puts it on the guitar track.", 'the voice track')
        )
      ]
    : [];

// The strip that shows the interface's settings (its buffer, output, monitor pair): the one whose device pf-host opens
// (rtc.mainNative), not the first by place, so a reorder moves neither the settings nor the device
const firstGuitar = (input: Input) => !!input.native && input.native === rtc.mainNative(rtc.inputs.filter((x) => x.type === 'guitar'));

// The guitar's input (one, or a stereo pair kept stereo) or the output pair you hear it on, by the driver's names
function routePick(input: Input, n: number, rack: Rack, which: 'inputs' | 'outputs') {
  const pairs = (names: string[], more: object) => names.slice(0, -1).flatMap((x, c) => (c % 2 ? [] : [{ value: `${c},${c + 1}`, label: `${x} + ${names[c + 1]}`, ...more }]));
  const pick =
    which === 'inputs'
      ? uiPicker(
          { ariaLabel: `Input ${n} input channels`, title: 'Where your guitar is plugged in: one input, or a stereo pair (kept stereo)' },
          [...rack.inputNames.map((x, c) => ({ value: `${c}`, label: x, icon: 'mic', group: 'One input' })), ...pairs(rack.inputNames, { icon: 'audio-lines', group: 'Stereo pair (kept stereo)' })],
          rack.inputs.join(',')
        )
      : uiPicker({ ariaLabel: `Input ${n} monitor outputs`, title: 'The outputs you hear yourself and the backing track on' }, pairs(rack.outputNames, { icon: 'headphones' }), rack.outputs.join(','));
  pick.onchange = () => rackDo(input, 'route', { inputs: rack.inputs, outputs: rack.outputs, [which]: pick.value.split(',').map(Number) });
  return pick;
}

// ---------- the guitar's channel strip (native guitar)
// Like a DAW mixer strip, top to bottom: the input, PRE inserts, the AMP slot, POST inserts, the backing track, Hear
// (then the strip's usual meter, fader, Listen/Solo/Mute and tape). Every change goes through main.js, which answers
// with the whole rack (part.native.rack). Effects are pf-host's built-ins or any VST3 the user installed (pf-host --scan), picked by uid.
let drag: { s: Slot; side: Side; k: number } | null = null; // the insert being dragged: { s, side, k }
// The rack itself (IN, PRE, AMP, POST, ON): in the strip's settings popover, and in the jam room's (a track header's Rack:
// jam-timeline.js rackPop, home its dialog, where the effects dialog then opens). null while pf-host has no rack for it.
function rackBody(input: Input, n: number, home?: HTMLElement | null) {
  const part = rtc.part(input),
    rack: Rack | undefined = part?.native?.rack;
  if (!rack) return null;
  const call = window.pingFloyd.native.call,
    oops = (e: Error) => {
      nativeState.note = e.message;
      renderMixer();
    };
  const button = (props: Record<string, unknown>, ...kids: (Node | string)[]) => el('button', { type: 'button', ...props }, ...kids);
  // a drop lands before the slot it's on (or last, on +): one place along the chain, across the amp too
  type Over = DragEvent & { currentTarget: HTMLElement };
  const dropAt = (side: Side, idx: number) => ({
    ondragover: (e: Over) => {
      if (drag) {
        e.preventDefault();
        e.currentTarget.classList.add('drop');
      }
    },
    ondragleave: (e: Over) => e.currentTarget.classList.remove('drop'),
    ondrop: (e: DragEvent) => {
      e.preventDefault();
      const d = drag;
      drag = null;
      if (!d) return;
      const index = d.side === side && d.k < idx ? idx - 1 : idx;
      if (d.side !== side || index !== d.k) rackDo(input, 'move', { slot: d.s.slot, side, index });
      else renderMixer();
    }
  });
  const slot = (s: Slot, side: Side, k: number) => {
    const list = rack[side],
      other = side === 'pre' ? 'post' : 'pre';
    const pos = (side === 'pre' ? k : rack.pre.length + k) + 1;
    const move = (to: Side, index: number) => () => rackDo(input, 'move', { slot: s.slot, side: to, index });
    const led = button({
      className: 'slot-led',
      ariaLabel: `${s.name} on`,
      title: s.bypass ? 'Bypassed: click to turn on' : 'On: click to bypass',
      onclick: () => rackDo(input, 'bypass', { slot: s.slot, on: !s.bypass })
    });
    led.setAttribute('aria-pressed', !s.bypass);
    // a row: the lamp, its name over where it's from (a click opens its window), its ⋯
    const from = s.uid?.startsWith('builtin:') ? 'Built in' : (fx.list?.find((p) => p.uid === s.uid)?.vendor ?? 'VST3');
    const name = button(
      {
        className: 'slot-name',
        ariaLabel: `Insert ${pos}: ${s.name}, ${s.bypass ? 'bypassed' : 'on'}`,
        title: s.hasEditor ? `${s.name}: open its window (drag to move)` : `${s.name} has no window`,
        disabled: !s.hasEditor,
        onclick: () => call('editor', { key: input.key, slot: s.slot, show: true }).catch(oops)
      },
      el('b', { textContent: s.name }),
      el('small', { textContent: from })
    );
    // the ⋯: what dragging does, for the keyboard too, in the one menu's look (menu.css). Its own popover nested in the
    // slot, not openMenu's: that one would light-dismiss the strip's settings or the song's rack it sits in
    const items: [string, string, string, () => void, boolean?][] = [
      ['Replace…', `Replace ${s.name}`, 'repeat', () => openFx(input, side, s, home)],
      ['Move up', `Move ${s.name} up`, 'arrow-up', side === 'pre' ? move('pre', k - 1) : k ? move('post', k - 1) : move('pre', rack.pre.length), side === 'pre' && k === 0],
      ['Move down', `Move ${s.name} down`, 'arrow-down', side === 'post' ? move('post', k + 1) : k + 1 < list.length ? move('pre', k + 1) : move('post', 0), side === 'post' && k === list.length - 1],
      [`Move to ${other.toUpperCase()}`, `Move ${s.name} to ${other.toUpperCase()}`, 'chevrons-up-down', move(other, side === 'pre' ? 0 : rack.pre.length), rack[other].length >= 6],
      ['Remove', `Remove ${s.name}`, 'trash-2', () => rackDo(input, 'remove', { slot: s.slot })]
    ];
    const pop = el(
      'div',
      { className: 'slot-pop jam-menu', role: 'menu', popover: 'auto' },
      ...items
        .filter((x) => !x[4]) // a move it can't make isn't offered
        .map(([text, ariaLabel, icon, onclick]) => {
          const b = button(
            {
              ariaLabel,
              onclick: () => {
                pop.hidePopover();
                onclick();
              }
            },
            el('span', { className: 'jam-menu-ic' }, iconOf(icon)),
            el('span', { className: 'jam-menu-txt', textContent: text })
          );
          b.role = 'menuitem';
          if (icon === 'trash-2') b.classList.add('danger');
          return b;
        })
    );
    pop.onkeydown = (e: KeyboardEvent) => {
      const all: HTMLButtonElement[] = [...pop.querySelectorAll('button')],
        i = all.indexOf(pop.ownerDocument.activeElement),
        to = ({ ArrowDown: i + 1, ArrowUp: i - 1, Home: 0, End: all.length - 1 } as Record<string, number>)[e.key];
      if (to === undefined) return;
      e.preventDefault();
      all[(to + all.length) % all.length].focus();
    };
    const menu = button({ className: 'slot-menu', ariaLabel: `${s.name} options`, title: 'Replace, move, remove' }, iconOf('ellipsis'));
    menu.setAttribute('aria-haspopup', 'menu');
    menu.popoverTargetElement = pop;
    pop.ontoggle = (e: ToggleEvent) => {
      menu.ariaExpanded = e.newState === 'open';
      if (e.newState !== 'open') return;
      const r = menu.getBoundingClientRect();
      Object.assign(pop.style, { left: `${Math.min(r.left, pop.ownerDocument.defaultView.innerWidth - pop.offsetWidth - 8)}px`, top: `${r.bottom + 2}px` });
      pop.querySelector('button')?.focus();
    };
    return el(
      'div',
      {
        className: `slot${s.bypass ? ' off' : ''}`,
        draggable: true,
        ondragstart: (e: DragEvent) => {
          drag = { s, side, k };
          e.dataTransfer?.setData('text/plain', String(s.slot));
        },
        ondragend: () => {
          drag = null;
        },
        ...dropAt(side, k)
      },
      led,
      name,
      menu,
      pop
    );
  };
  // an empty place is a quiet + Add (the effect picker); PRE and POST are where the inserts sit, before and after the amp
  const inserts = (side: Side) => [
    ...rack[side].map((s, k) => slot(s, side, k)),
    button(
      {
        className: 'slot-add',
        ariaLabel: `Add an effect ${side === 'pre' ? 'before' : 'after'} the amp`,
        title: side === 'pre' ? 'Before the amp: drive, compressor, wah…' : 'After the amp: chorus, delay, reverb…',
        disabled: rack[side].length >= 6,
        onclick: () => openFx(input, side, null, home),
        ...dropAt(side, rack[side].length)
      },
      iconOf('plus'),
      'Add'
    )
  ];
  // AMP: a picker row, TONE3000 (its window opens from the button beside it) or none, for a hardware amp or modeler
  const amp = uiPicker(
    { ariaLabel: `Input ${n} amp`, title: "TONE3000's plug-in, or none when you play through a hardware amp or modeler" },
    [
      { value: 'on', label: 'TONE3000', desc: part?.native?.missing ? 'Not installed' : 'Powered by TONE3000', icon: 'audio-lines' },
      { value: 'off', label: 'None', desc: 'Your hardware amp or modeler', icon: 'volume-2' }
    ],
    rack.ampOn ? 'on' : 'off'
  );
  amp.onchange = () => {
    // None: a hardware amp you already hear, so this strip's Hear goes off (as before; not a vocal's: no amp there is the default, and you hear yourself sing)
    if (amp.value !== 'on' && !input.vocal && input.jamTrack === undefined) rtc.setListen(rtc.inputs.indexOf(input), false);
    rackDo(input, 'amp', { on: amp.value === 'on' });
  };
  const open =
    rack.ampOn &&
    !part?.native?.missing &&
    button(
      {
        className: 'amp-open',
        ariaLabel: `Input ${n} open TONE3000`,
        title: "The TONE3000 plug-in's window: pick a tone, set the amp",
        onclick: () => call('editor', { key: input.key, show: true }).catch(oops)
      },
      iconOf('sliders-vertical')
    );
  // OUT: where you hear yourself, the track and the song (the interface's monitor pair: every strip's, so on the first).
  // Hear off is the old "track only" (a hardware amp or modeler already lets you hear your guitar).
  const where = firstGuitar(input) ? [el('div', { className: 'strip-in' }, el('b', { className: 'ins-label', textContent: 'OUT' }), routePick(input, n, rack, 'outputs'))] : [];
  // Record a dry copy, beside IN where it's taken: each take's input before the rack, to re-amp later (main saves it,
  // read when a take starts). The strip face has its DRY chip (mixer.js dryChip)
  const dry = uiToggle({ checked: !!rack.dry, ariaLabel: `Input ${n} record a dry copy`, title: 'Each take also records your input before the rack, to re-amp later' });
  dry.onchange = () => rackDo(input, 'dry', { on: dry.checked });
  const dryParts =
    rack.dry && !rack.ampOn
      ? [
          el(
            'p',
            { className: 'hint warn dry-same' }, // the amber line of the browser strips' switch (#597)
            "No amp in this rack: if a modeler or hardware amp shapes your sound, a dry copy can't change it later. ",
            uiInfo('Use it when TONE3000 or another amp plug-in shapes the sound here.', 'the dry copy')
          )
        ]
      : [];
  // one flow down a line: IN → PRE → AMP → POST → OUT
  const strip = input.jamTrack === undefined; // a mix track's rack (jam-timeline.js trackRack) plays its track: no input to pick, nothing recorded
  return el(
    'div',
    { className: 'pop-body rack' },
    ...(strip
      ? [
          el(
            'div',
            { className: 'strip-in' },
            el('b', { className: 'ins-label', textContent: 'IN' }),
            routePick(input, n, rack, 'inputs'),
            el('label', { className: 'chain-dry', title: dry.title }, 'Dry', dry) // the switch inside: the same rack can show in the mixer and the jam room
          ),
          ...dryParts
        ]
      : []),
    el(
      'div',
      { className: 'inserts', role: 'group', ariaLabel: `Input ${n} effects` },
      ...inserts('pre'),
      el('div', { className: 'amp-slot' }, el('b', { className: 'ins-label', textContent: 'AMP' }), amp, ...(open ? [open] : [])),
      ...inserts('post')
    ),
    ...where
  );
}
function nativeTop(input: Input, n: number, set: { pop: HTMLElement; slots: HTMLElement[] }) {
  const rack: Rack | undefined = rtc.part(input)?.native?.rack;
  if (!rack) return null;
  // the chain lives in the strip's settings popover, after the trim; on the strip one Rack slot says what's in it (owner:
  // the mixer was crowded, and a long chain made the strip scroll)
  set.pop.insertBefore(rackBody(input, n), set.pop.children[2]); // its title, the trim, then this
  const fx = [...rack.pre, ...rack.post],
    on = fx.filter((s) => !s.bypass).length,
    ampText = rack.ampOn ? 'TONE3000' : 'No amp';
  set.slots.push(
    setSlot(
      set.pop,
      `Input ${n} input channels`,
      { ariaLabel: `Input ${n} rack: ${ampText}, ${fx.length} effect${fx.length === 1 ? '' : 's'}`, title: 'The input, amp and effects: click to open the rack' },
      rack.ampOn || on > 0,
      'Rack',
      el('small', { textContent: `${rack.ampOn ? 'Amp' : 'No amp'}${fx.length ? ` + ${fx.length} fx` : ''}` })
    )
  );
  return el('div', { className: 'strip-top' }, ...set.slots);
}

async function rackDo(input: Input, cmd: string, args?: Record<string, unknown>) {
  const part = rtc.part(input);
  try {
    const rack = await window.pingFloyd.native.call(cmd, { key: input.key, ...args });
    if (part?.native) part.native.rack = rack;
    rtc.applyGuitar(); // an amp on a vocal moves it onto the guitar track (rack.voice), and None back
    nativeState.note = '';
  } catch (e) {
    nativeState.note = (e as Error).message;
  }
  renderMixer();
  return !nativeState.note;
}

function set$lateLines(v: (() => void)[]) {
  return (lateLines = v);
}
export type { Device, Native, Rack, Slot, Side, Plugin, Track };
export {
  set$trackLines,
  songStrip,
  clock,
  playsForPick,
  fx,
  openFx,
  nativeState,
  guitarSaved,
  listNative,
  wasapiCheck,
  micLabel,
  useNative,
  DRIVER,
  rackDo,
  set$lateLines,
  nativeSettings,
  nativeTop,
  nativeOptions,
  pickNative,
  lateLines,
  jamTaking,
  rackBody,
  firstGuitar
};
