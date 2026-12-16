// The native guitar engine's UI (desktop, pf-host): the Low latency row, the guitar's channel strip (inserts, amp,
// backing track), TONE3000, the effects dialog and free effects. A page module importing app.js's names (index.html's
// order: before mixer.js; load-time code uses only earlier files).
// ---------- native guitar engine
// A Guitar strip (desktop, only where main.js found pf-host: Windows and macOS) runs in pf-host: the interface (ASIO
// on Windows, CoreAudio on macOS) and the strip's rack (PRE effects, the TONE3000 plug-in or none, POST effects) in the driver's callback, a few
// ms to hear yourself (rtc.openNatives). Up to 16 guitar strips, each an input (or pair) of the one interface with its own
// rack, fader, Send and Listen (pf-host's mix). main.js saves each rack (channels, effects, plug-in states) per strip
// (input.key) and restores it; the page only draws main's answer (part.native.rack).
import './app.js';
import './ui.js';
import { MAC } from './sdp.js';
import { rtc } from './rtc.js';
import { BUFFERS, nativeFor, wasapiShared, hintToSend, hintAction, outputMatch } from './native-pick.js';
import { desktop, state, el, $, iconOf } from './app.js';
import { uiPicker, uiToggle, uiRow, uiInfo } from './ui.js';
import { renderMixer, changeInputs, saveInputs, stripPop, setSlot, popOpener, announce } from './mixer.js';
import { jam } from './jam.js';
import { gotJamEngine } from './jam-play.js';
import { setPlaysFor } from './together.js';
import { uiFader, fromDb, gainDb } from './fader.js';
const T3K_PLUGIN = 'https://www.tone3000.com/plugin/download';
const DRIVER = MAC ? 'CoreAudio' : 'ASIO'; // what pf-host opens (main.js; Windows: else WASAPI)
const nativeState = /** @type {{ stats: any, [k: string]: any }} */ ({ devices: null, stats: null, dropAt: -1e9, note: '', track: null, levels: null }); // devices: [{ type, name }], listed when the mixer opens; track: pf-host's last track event; levels: each strip's meter (key -> { peak, rms } dBFS)
let lateLines = []; // the Low latency settings' latency and dropout lines, refreshed each second by drawMeters
window.pingFloyd?.native
  ?.available()
  .then((ok) => {
    rtc.nativeOk = ok;
    if (ok) window.pingFloyd.native.onEvent(nativeEvent);
    renderMixer();
  })
  .catch(() => {});

// A saved guitar strip. Saved In-app ones (engine 'app' or none, no ASIO device) become native: listNative picks their
// driver by the interface they were on.
function guitarSaved(i) {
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
  const types = await window.pingFloyd.native.call('list').catch(() => []);
  nativeState.devices = types.flatMap((t) => t.inputs.map((name) => ({ type: t.type, name })));
  nativeState.outputs = types.filter((t) => t.type !== 'ASIO').flatMap((t) => t.outputs); // to hear an input-only device on (an ASIO driver is both)
  rtc.inputs.filter((x) => x.type === 'guitar' && x.native?.device).forEach((x) => pickNative(x, x.native.device)); // outputs may have changed
  // a guitar with no driver yet (new, or saved In-app) gets one as soon as one is listed (plugged in later)
  const fresh = rtc.inputs.filter((x) => x.type === 'guitar' && !x.native?.device);
  fresh.forEach(useNative);
  if (fresh.some((x) => x.native?.device)) await changeInputs(() => {});
}

function nativeEvent(ev) {
  if (ev.event === 'levels') {
    nativeState.levels = ev.strips;
    nativeState.bus = ev.bus;
    return;
  } // 20x a second: drawMeters reads them
  gotJamEngine?.(ev); // jam-play.js sees every engine event (its own, restarts, errors, stats)
  if (ev.event === 'jam' || ev.event === 'take.done' || ev.event?.startsWith('render') || ev.event === 'stopped' || ev.event === 'jam.reload') return; // a bounce's: jam.js; stopped: idle (native-host.ts nativeIdle)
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
    nativeState.note =
      { restarting: 'The low latency engine stopped: restarting it…', restarted: '', closed: 'Your interface stopped (unplugged?). Plug it back in, then pick it again.' }[ev.event] ??
      ev.message ??
      '';
    if (ev.event === 'restarted' || ev.event === 'closed') nativeState.stats = null;
    if (ev.event === 'restarted') {
      // pf-host gave the effects new ids
      for (const part of rtc.mixParts.filter((x) => x.native))
        window.pingFloyd.native.call('rack', { key: part.input.key }).then(
          (r) => {
            part.native.rack = r;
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
function useNative(input) {
  const devices = nativeState.devices ?? [];
  if (!devices.length) return;
  const mics = state.devices.filter((x) => x.kind === 'audioinput');
  const other = rtc.inputs.find((x) => x !== input && x.type === 'guitar' && devices.some((d) => d.name === x.native?.device))?.native; // one interface at a time
  const d = other
    ? { type: other.type, name: other.device }
    : nativeFor(
        mics.find((x) => x.deviceId === input.id)?.label ?? input.label,
        devices,
        mics.map((x) => x.label)
      );
  input.muted = false;
  input.native = { buffer: other?.buffer ?? 64, ...input.native, type: d.type, device: d.name };
  pickNative(input, d.name);
}
// A browser strip's device name (its saved one while the device isn't listed)
const micLabel = (input, devices = state.devices) => devices.find((d) => d.kind === 'audioinput' && d.deviceId === (input.id || 'default'))?.label ?? input.label;
// WASAPI exclusive takes the device over (native-pick.js): shared when chosen, or when a browser strip or friends' output
// needs the device. Never changed during a jam take (a reopen would cut it): wasapiCheck applies it after.
const sharedNow = (native) =>
  wasapiShared(
    native,
    rtc.inputs.filter((x) => !x.type && !x.app).map((x) => micLabel(x)),
    state.devices.find((d) => d.kind === 'audiooutput' && d.deviceId === (state.outputId || 'default'))?.label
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
function mutedLine(input, i, n) {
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
function nativeOptions(input) {
  const { device } = input.native ?? {},
    devices = nativeState.devices ?? [];
  const first = rtc.mainNative(rtc.inputs.filter((x) => x.type === 'guitar')),
    main = first && first !== input.native && first.device; // the interface
  const as = (d) => (!main || d.name === main ? d.name : d.type === 'ASIO' ? d.name : `Other input: ${d.name}`);
  const option = (d) => new Option(as(d), d.name, false, d.name === device);
  const types = [...new Set(devices.map((d) => d.type))]; // Windows: ASIO drivers, then every device through Windows audio
  const options =
    types.length > 1 ? types.map((t) => el('optgroup', { label: { ASIO: 'ASIO (best)', WASAPI: 'Windows audio' }[t] ?? t }, ...devices.filter((d) => d.type === t).map(option))) : devices.map(option);
  if (device && !devices.some((d) => d.name === device)) options.unshift(new Option(`${device} (not found)`, device, true, true));
  return options.length ? options : [new Option('No audio device found', '')];
}
function pickNative(input, name) {
  const d = nativeState.devices?.find((x) => x.name === name);
  if (d && d.name !== input.native.device) delete input.native.shared; // Use shared mode was for the old device
  if (d) Object.assign(input.native, { type: d.type, device: d.name });
  // a device with no outputs (a Mac's built-in or a USB mic, any Windows audio input) plays you back on another: the
  // system's output at first
  const outs = nativeState.outputs ?? [];
  if (d?.type === 'ASIO' || outs.includes(input.native.device)) delete input.native.output;
  else if (!outs.includes(input.native.output)) input.native.output = outputMatch(state.devices.find((x) => x.kind === 'audiooutput' && x.deviceId === 'default')?.label, outs);
}

// A Low latency strip's settings. On the strip: a slot with the buffer and how late you hear yourself (red on an error,
// amber while it drops out) and a red line for what needs doing; in its popover the buffer, the device's figures and
// prompts, its errors. (The monitor outputs sit in the rack, with the input and effects: nativeTop.)
function nativeSettings(input, i, n) {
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
    firstGuitar(input) ? `${shared ? part.native.buffer : (input.native?.buffer ?? 64)} samples` : 'Latency',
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
function nativeRow(input, i, ms) {
  const n = i + 1,
    part = rtc.part(input);
  const row = el('div', { className: 'pop-body guitar-row' });
  if (!rtc.nativeOk) return (row.append(el('p', { className: 'hint', textContent: 'Low latency runs in the Windows and Mac desktop apps. Turn it off on this input, or remove it.' })), row);
  const native = (input.native ??= {}),
    rack = part?.native?.rack,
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
  let buffer = null;
  if (first && shared) buffer = el('span', { className: 'st', title: 'Windows sets it in shared mode', textContent: `${part.native.buffer} samples` });
  else if (first) {
    buffer = uiPicker(
      { className: 'inline', ariaLabel: `Input ${n} buffer`, title: 'Smaller is less late; bigger if you hear clicks' },
      BUFFERS.map((b) => ({ value: String(b), label: `${b} samples` })),
      native.buffer ?? 64
    );
    buffer.onchange = () =>
      changeInputs(() => {
        native.buffer = +buffer.value;
      });
  }
  const why = {
    'WASAPI exclusive': `Ping Floyd has ${native.device} to itself while the mixer runs (other apps can't use it).`,
    'WASAPI shared': `Windows mixes it with other apps, which adds delay. ${native.shared ? 'You chose shared mode.' : part?.native?.refused ? `Exclusive mode didn't work (${part.native.refused}).` : "Exclusive mode would take the device from your other inputs or from friends' sound."} An ASIO driver is quickest, if the device has one.`
  }[path];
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
    late.dataset.band = { 'feels instant': 'green', playable: 'green', OK: 'amber', laggy: 'red' }[band] ?? '';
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
const voiceLine = (rack) =>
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
const firstGuitar = (input) => !!input.native && input.native === rtc.mainNative(rtc.inputs.filter((x) => x.type === 'guitar'));

// The guitar's input (one, or a stereo pair kept stereo) or the output pair you hear it on, by the driver's names
function routePick(input, n, rack, which) {
  const pairs = (names, more) => names.slice(0, -1).flatMap((x, c) => (c % 2 ? [] : [{ value: `${c},${c + 1}`, label: `${x} + ${names[c + 1]}`, ...more }]));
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
let drag = null; // the insert being dragged: { s, side, k }
// The rack itself (IN, PRE, AMP, POST, ON): in the strip's settings popover, and in the jam room's (a track header's Rack:
// jam-timeline.js rackPop, home its dialog, where the effects dialog then opens). null while pf-host has no rack for it.
function rackBody(input, n, home) {
  const part = rtc.part(input),
    rack = part?.native?.rack;
  if (!rack) return null;
  const call = window.pingFloyd.native.call,
    oops = (e) => {
      nativeState.note = e.message;
      renderMixer();
    };
  const button = (props, ...kids) => el('button', { type: 'button', ...props }, ...kids);
  // a drop lands before the slot it's on (or last, on +): one place along the chain, across the amp too
  const dropAt = (side, idx) => ({
    ondragover: (e) => {
      if (drag) {
        e.preventDefault();
        e.currentTarget.classList.add('drop');
      }
    },
    ondragleave: (e) => e.currentTarget.classList.remove('drop'),
    ondrop: (e) => {
      e.preventDefault();
      const d = drag;
      drag = null;
      if (!d) return;
      const index = d.side === side && d.k < idx ? idx - 1 : idx;
      if (d.side !== side || index !== d.k) rackDo(input, 'move', { slot: d.s.slot, side, index });
      else renderMixer();
    }
  });
  const slot = (s, side, k) => {
    const list = rack[side],
      other = side === 'pre' ? 'post' : 'pre';
    const pos = (side === 'pre' ? k : rack.pre.length + k) + 1;
    const move = (to, index) => () => rackDo(input, 'move', { slot: s.slot, side: to, index });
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
    /** @type {[string, string, string, () => void, boolean?][]} */
    const items = [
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
    pop.onkeydown = (e) => {
      const all = [...pop.querySelectorAll('button')],
        i = all.indexOf(pop.ownerDocument.activeElement),
        to = { ArrowDown: i + 1, ArrowUp: i - 1, Home: 0, End: all.length - 1 }[e.key];
      if (to === undefined) return;
      e.preventDefault();
      all[(to + all.length) % all.length].focus();
    };
    const menu = button({ className: 'slot-menu', ariaLabel: `${s.name} options`, title: 'Replace, move, remove' }, iconOf('ellipsis'));
    menu.setAttribute('aria-haspopup', 'menu');
    menu.popoverTargetElement = pop;
    pop.ontoggle = (e) => {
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
        ondragstart: (e) => {
          drag = { s, side, k };
          e.dataTransfer.setData('text/plain', String(s.slot));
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
  const inserts = (side) => [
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
      { value: 'on', label: 'TONE3000', desc: part.native.missing ? 'Not installed' : 'Powered by TONE3000', icon: 'audio-lines' },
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
    !part.native.missing &&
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
function nativeTop(input, n, set) {
  const rack = rtc.part(input)?.native?.rack;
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

// ---------- backing track (native guitar)
// A song to play along to, picked in main's file dialog and played by pf-host after the rack: on your monitor outputs,
// and in the call delayed by your interface's round trip (a few ms), so friends hear it in time with your playing ("In sync").
let trackLines = []; // refresh the time, position and sync readout from pf-host's track events (4x a second)
const clock = (s) => `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, '0')}`;
async function trackDo(args, file) {
  try {
    nativeState.track = await window.pingFloyd.native.call(file ? 'trackFile' : 'track', args);
    nativeState.note = '';
  } catch (e) {
    nativeState.note = e.message;
  }
  renderMixer();
}
// The Song's Plays for (rtc.playsFor), the same picker in the Song strip and the jam bar (#jam-plays-for): Into the call
// needs pf-host (it delays the song by your interface's round trip, a few ms), Everyone needs a voice channel
function playsForPick(sel) {
  const opts = [
    ['me', 'Just me', 'Only you hear the song'],
    ['call', 'Into the call', rtc.nativeUsers ? "Friends hear your copy through the call, delayed by your interface's round trip (a few ms), in line with your playing" : 'Needs a Low latency input'],
    ['all', 'Everyone', state.inVoice ? 'Each app in your voice channel plays its own copy, in sync: Play starts it for all' : 'Join a voice channel first']
  ];
  const off = (value) => (value === 'call' && !rtc.nativeUsers) || (value === 'all' && !state.inVoice);
  // the jam bar's is a uiPicker (#733): its options' descriptions say what enables each, read when it opens
  if (sel.matches('.ui-picker')) sel.options.forEach((o, i) => Object.assign(o, { desc: opts[i][2], disabled: off(o.value) }));
  // a select: rebuilt only when its options change (each title says what enables it): jams broadcasts repaint the open one
  else if (sel.dataset.opts !== JSON.stringify(opts)) {
    sel.dataset.opts = JSON.stringify(opts);
    sel.replaceChildren(...opts.map(([value, text, title]) => el('option', { value, textContent: text, title, disabled: off(value) })));
  }
  if (sel.value !== rtc.playsFor) sel.value = rtc.playsFor;
  sel.dataset.v = rtc.playsFor; // style.css: Everyone tints it
  sel.title = `The song plays for: ${opts.find(([v]) => v === rtc.playsFor)[2]}`;
  sel.onchange = () => {
    setPlaysFor(sel.value);
  };
  return sel;
}
// The Song strip: pf-host's track bus, the jam song (while one is open) or a backing track, and who it plays for
function songStrip() {
  const pick = playsForPick(el('select', { className: 'tape', ariaLabel: 'Song plays for' }));
  const low = rtc.inputs.some((x) => x.type === 'guitar'); // the backing track plays in pf-host
  const sync = el('span', {
    className: 'track-sync',
    title: 'Friends get the song this much later, the time your playing takes to come back through your interface and plug-ins, so it lines up with you'
  });
  const synced = rtc.playsFor === 'call' && nativeState.track?.syncMs != null; // pf-host delays it by your interface's round trip (a few ms)
  const line = () => {
    sync.textContent = `In sync (+${nativeState.track.syncMs.toFixed(1)} ms)`;
  };
  if (synced) {
    line();
    trackLines.push(line);
  } // at once: a paused track sends no events
  return el(
    'section',
    { className: 'strip song', ariaLabel: 'Song' },
    el('div', { className: 'strip-head' }, el('b', { textContent: 'Song' })),
    el(
      'div',
      { className: 'strip-top' },
      ...(jam.song ? [el('p', { className: 'hint', textContent: `Jam song: ${jam.song.name}` })] : []),
      low ? trackStrip() : el('p', { className: 'hint', textContent: 'A backing track plays with a Low latency input.' }),
      el('label', { className: 'strip-in' }, el('b', { className: 'ins-label', textContent: 'FOR' }), pick),
      ...(synced ? [sync] : []),
      ...(rtc.playsFor === 'all' && nativeState.track?.loaded
        ? [el('p', { className: 'hint', textContent: 'Everyone plays the jam song; your backing track stays yours (Into the call sends it).' })]
        : [])
    )
  );
}
function trackStrip() {
  const t = nativeState.track,
    button = (props, text) => el('button', { type: 'button', textContent: text, ...props });
  if (!t?.loaded) {
    return el(
      'div',
      { className: 'strip-track' },
      el(
        'div',
        { className: 'track-controls' },
        button(
          {
            className: 'slot-add',
            ariaLabel: 'Load a backing track',
            title: 'A song to play along to (WAV, AIFF, FLAC, Ogg or MP3): its Plays for says who hears it',
            onclick: () => trackDo({}, true)
          },
          '+ Backing track'
        )
      )
    );
  }
  const name = button({ className: 'track-name', ariaLabel: 'Change the backing track', title: `${t.name}: click to pick another song`, onclick: () => trackDo({}, true) }, t.name);
  const play = button({ className: 'track-btn', ariaLabel: 'Backing track play', title: t.playing ? 'Pause' : 'Play', onclick: () => trackDo({ play: !t.playing }) }, t.playing ? '❚❚' : '▶');
  play.setAttribute('aria-pressed', !!t.playing);
  const loop = button({ className: 'track-btn', ariaLabel: 'Backing track loop', title: 'Play it again from the start when it ends', onclick: () => trackDo({ loop: !t.loop }) }, '⟳');
  loop.setAttribute('aria-pressed', !!t.loop);
  const remove = button({ className: 'track-btn', ariaLabel: 'Remove the backing track', title: 'Remove', onclick: () => trackDo({ unload: true }) }, '×');
  const seek = el('input', { type: 'range', className: 'track-seek', min: 0, max: t.dur || 0, step: 0.1, value: t.pos, ariaLabel: 'Backing track position' });
  const time = el('span', { className: 'track-time', ariaHidden: 'true' });
  let dragging = false;
  seek.oninput = () => {
    dragging = true;
    time.textContent = `${clock(+seek.value)} / ${clock(t.dur)}`;
  };
  seek.onchange = () => {
    dragging = false;
    trackDo({ seek: +seek.value });
  };
  // its level for you and for friends
  const volume = uiFader({
    kind: 'compact',
    label: 'Backing track volume',
    value: gainDb(t.volume),
    oninput: (db) => window.pingFloyd.native.call('track', { volume: fromDb(db) }).catch(() => {})
  });
  trackLines.push(() => {
    const now = nativeState.track;
    if (!now?.loaded || dragging) return;
    seek.max = now.dur;
    seek.value = now.pos;
    time.textContent = `${clock(now.pos)} / ${clock(now.dur)}`;
    seek.setAttribute('aria-valuetext', `${clock(now.pos)} of ${clock(now.dur)}`);
  });
  return el(
    'div',
    { className: 'strip-track', role: 'group', ariaLabel: 'Backing track' },
    el('div', { className: 'strip-in' }, el('b', { className: 'ins-label', textContent: 'TRACK' }), name),
    el('div', { className: 'track-controls' }, play, loop, time, remove),
    seek,
    el('label', { className: 'track-vol', title: 'Volume' }, el('span', { ariaHidden: 'true', textContent: 'VOL' }), volume.node)
  );
}

// ---------- effects (native guitar)
const FREE_EFFECTS = [
  // official download pages, for the empty rack
  ['BYOD (amps and pedals)', 'https://github.com/Chowdhury-DSP/BYOD/releases'],
  ['Dragonfly Reverb', 'https://github.com/michaelwillis/dragonfly-reverb/releases'],
  ['Airwindows Consolidated', 'https://www.airwindows.com/consolidated/'],
  ['Surge XT (its effects)', 'https://surge-synth-team.org/surge-xt/'],
  ['TAL-Chorus-LX', 'https://tal-software.com/products/tal-chorus-lx'],
  ['Valhalla Supermassive', 'https://valhalladsp.com/shop/reverb/valhalla-supermassive/'],
  ['Kilohearts Essentials', 'https://kilohearts.com/products/kilohearts_essentials']
];
// Install free effects: main.js downloads its own pinned list (fx-install.js) into the per-user VST3 folder, then a rescan
const FX_INSTALLS = DRIVER === 'CoreAudio' ? 'BYOD (amps and pedals), ChowTapeModel, Dragonfly Reverb and Surge XT Effects' : 'Dragonfly Reverb and Surge XT Effects';
const fxGet = { busy: false, text: '' }; // its progress or result, on every free-effects box
const freeEffects = () =>
  el(
    'details',
    { className: 'free-fx', open: fxGet.busy || !!fxGet.text },
    el('summary', { textContent: 'Get free effects' }),
    el(
      'p',
      {},
      el('button', { type: 'button', className: 'file-btn', textContent: 'Install free effects', disabled: fxGet.busy, onclick: installFx }),
      ` ${FX_INSTALLS} (chorus, phaser, flanger, delay, reverb…), from their makers, for you only.`
    ),
    el('p', { className: 'fx-status', role: 'status', textContent: fxGet.text }),
    el('p', { textContent: 'More from their sites:' }),
    el('ul', {}, ...FREE_EFFECTS.map(([name, href]) => el('li', {}, el('a', { href, target: '_blank', textContent: name }))))
  );
async function installFx() {
  const show = (text) => {
    fxGet.text = text;
    $('mixer')
      .querySelectorAll('.fx-status')
      .forEach((s) => {
        s.textContent = text;
      });
  };
  fxGet.busy = true;
  $('mixer')
    .querySelectorAll('.free-fx button')
    .forEach((b) => {
      b.disabled = true;
    });
  try {
    const r = await window.pingFloyd.native.installFx(show);
    show(
      [r.installed.length && `Installed ${r.installed.join(', ')}: pick one with +.`, r.skipped.length && `Already there: ${r.skipped.join(', ')}.`, ...r.failed.map((f) => `Couldn't install ${f}.`)]
        .filter(Boolean)
        .join(' ')
    );
    if (r.installed.length) await loadFx(true); // the rescan, so + lists them
  } catch (e) {
    show(e.message);
  }
  fxGet.busy = false;
  renderMixer();
}
const fx = { input: null, side: 'pre', replace: null, list: null, home: null }; // the effects dialog: for which strip, side and insert, the dialog it opened in (null: the mixer); list: the scanned effects

async function rackDo(input, cmd, args) {
  const part = rtc.part(input);
  try {
    const rack = await window.pingFloyd.native.call(cmd, { key: input.key, ...args });
    if (part?.native) part.native.rack = rack;
    rtc.applyGuitar(); // an amp on a vocal moves it onto the guitar track (rack.voice), and None back
    nativeState.note = '';
  } catch (e) {
    nativeState.note = e.message;
  }
  renderMixer();
  return !nativeState.note;
}

function openFx(input, side, replace = null, home = null) {
  const d = $('fx-dialog');
  if (d.open) d.close(); // open in the other window (the mixer's or the song's): one strip's pick at a time
  Object.assign(fx, { input, side, replace, home });
  (home ?? $('mixer')).append(d); // the jam room's rack: a closed mixer shows nothing inside it (back on close)
  $('fx-title').textContent = replace ? `Replace ${replace.name}` : side === 'pre' ? 'Add an effect before the amp' : 'Add an effect after the amp';
  $('fx-search').value = '';
  $('fx-dialog').showModal();
  loadFx(false);
}
async function loadFx(rescan) {
  $('fx-error').textContent = '';
  if (!fx.list || rescan) {
    $('fx-list').replaceChildren(el('p', { className: 'hint', textContent: 'Looking for your plug-ins…' }));
    const r = await window.pingFloyd.native.call('plugins', { rescan }).catch((e) => ({ error: e.message, plugins: null }));
    fx.list = r.plugins; // the built-ins even when the VST3 scan failed
    $('fx-error').textContent = r.error ?? '';
  }
  drawFx();
}
// a pick: added at the end of its side, or in the replaced insert's place. The old one goes only once the new one
// loaded (a plug-in that fails to load lost it and its settings), unless the side is full.
async function pickFx(p) {
  $('fx-dialog').close();
  const { input, side, replace } = fx,
    rack = rtc.part(input)?.native?.rack;
  const index = replace ? rack?.[side].findIndex((s) => s.slot === replace.slot) : 6,
    full = rack?.[side].length >= 6;
  if (replace && full && !(await rackDo(input, 'remove', { slot: replace.slot }))) return;
  if ((await rackDo(input, 'add', { side, index, uid: p.uid })) && replace && !full) rackDo(input, 'remove', { slot: replace.slot });
}
// the built-in effects first (category Built-in), then the scanned ones grouped by their VST3 category, filtered by the
// search. Each a picker row: an icon, its name over a line (what a built-in does, a plug-in's maker)
const FX_LINES = { 'builtin:reverb': 'Puts it in a room', 'builtin:delay': 'Echoes in time', 'builtin:eq': 'Low, mid, high', 'builtin:compressor': 'Evens out the level' };
function drawFx() {
  const q = $('fx-search').value.trim().toLowerCase();
  const kind = (p) => p.category.split('|').find((c) => !['Fx', 'Stereo', 'Mono', 'Surround'].includes(c)) ?? 'Other';
  const hits = (fx.list ?? []).filter((p) => `${p.name} ${p.vendor} ${p.category}`.toLowerCase().includes(q));
  const groups = [...Map.groupBy(hits, kind)].sort(([a], [b]) => (b === 'Built-in') - (a === 'Built-in') || a.localeCompare(b));
  $('fx-list').replaceChildren(
    ...groups.map(([group, list]) =>
      el(
        'section',
        {},
        el('h3', { textContent: group }),
        ...list.map((p) =>
          el(
            'button',
            { type: 'button', className: 'fx-pick', ariaLabel: `Add ${p.name}`, onclick: () => pickFx(p) },
            el('span', { className: 'ui-ic' }, iconOf(kind(p) === 'Built-in' ? 'sliders-vertical' : 'audio-lines')),
            el('span', { className: 'ui-txt' }, el('b', { textContent: p.name }), el('small', { textContent: FX_LINES[p.uid] ?? p.vendor }))
          )
        )
      )
    )
  );
  if (fx.list?.every((p) => p.category === 'Built-in') && !q) $('fx-list').append(el('p', { className: 'hint', textContent: 'No VST3 effects found. Install one, then Rescan.' }));
  else if (fx.list && !hits.length) $('fx-list').append(el('p', { className: 'hint', textContent: 'No effect matches.' }));
  if (fx.list) $('fx-list').append(freeEffects()); // Get free effects: at the bottom of the picker (#639)
}
$('fx-search').oninput = drawFx;
$('fx-search').onkeydown = (e) => {
  if (e.key === 'Enter') e.preventDefault();
}; // the dialog form would close
$('fx-rescan').onclick = () => loadFx(true);
$('fx-dialog').addEventListener('close', () => $('fx-dialog').open || $('mixer').contains($('fx-dialog')) || $('mixer').append($('fx-dialog'))); // its home (popMixer takes it along); not once reopened

function set$trackLines(v) {
  return (trackLines = v);
}
function set$lateLines(v) {
  return (lateLines = v);
}
// S4's global bridge: the e2e scripts' page.evaluate and theme.js (a classic script) reach these as globals (shrink it)
Object.entries({
  clock: { get: () => clock },
  nativeState: { get: () => nativeState },
  mutedLine: { get: () => mutedLine },
  fx: { get: () => fx },
  rackDo: { get: () => rackDo },
  firstGuitar: { get: () => firstGuitar },
  drag: { get: () => drag, set: (v) => (drag = v) }
}).forEach(([k, d]) => Object.hasOwn(globalThis, k) || Object.defineProperty(globalThis, k, { ...d, configurable: true }));
export {
  nativeState,
  guitarSaved,
  listNative,
  wasapiCheck,
  micLabel,
  useNative,
  DRIVER,
  rackDo,
  set$trackLines,
  set$lateLines,
  nativeSettings,
  nativeTop,
  nativeOptions,
  pickNative,
  songStrip,
  lateLines,
  clock,
  jamTaking,
  fx,
  rackBody,
  openFx,
  firstGuitar,
  playsForPick
};
