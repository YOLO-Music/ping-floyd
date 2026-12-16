// The mixer: inputs and output, Add input's presets, the console strips and their meters, its own window (desktop), noise
// suppression. A classic script sharing app.js's globals (index.html's order: after native-strip.js and presets.js, whose
// guitarSaved and eqOf the saved inputs use at load; load-time code uses only earlier files).
// ---------- mixer ----------
// Inputs (one or more, mixed) and output. A virtual cable (VB-Cable, BlackHole) as an input
// sends a DAW mix; as the output it lets a DAW record friends.
try {
  const saved = JSON.parse(localStorage.inputs ?? 'null');
  if (Array.isArray(saved) && saved.length) {
    rtc.inputs = saved.map((i) => ({
      id: String(i?.id ?? ''),
      label: typeof i?.label === 'string' ? i.label : undefined,
      app: i?.app ? String(i.app) : undefined,
      gain: Number.isFinite(+i?.gain) ? +i.gain : 1,
      muted: !!i?.muted,
      send: i?.send !== false,
      channel: [0, 1].includes(i?.channel) ? i.channel : null,
      name: typeof i?.name === 'string' && i.name.trim() ? i.name.trim().slice(0, 24) : undefined,
      color: typeof i?.color === 'string' ? i.color : undefined,
      music: i?.music === true || undefined,
      ...noiseSaved(i),
      ...guitarSaved(i)
    })); // Listen/Solo aren't restored: Listen on speakers would feed back at launch
  }
} catch {} // bad saved value: keep the default input
const saveInputs = () => {
  localStorage.inputs = JSON.stringify(rtc.inputs);
};
// Protect from clipping (rtc.protect, the master strip's lamp): saved, on unless turned off
rtc.protect = localStorage.protect !== 'off';
setPressed($('protect'), rtc.protect);
$('protect').onclick = () => {
  rtc.setProtect(!rtc.protect);
  localStorage.protect = rtc.protect ? 'on' : 'off';
  setPressed($('protect'), rtc.protect);
};
state.outputId = localStorage.outputId ?? '';
rtc.setOutput(state.outputId);
state.devices = [];
state.apps = []; // [{ name, label }] open apps whose sound can be mixed (Windows)

async function fillDevices() {
  window.pingFloyd
    ?.listApps()
    .then((apps) => {
      state.apps = apps;
      renderMixer();
    })
    .catch(() => {}); // Windows only; slow-ish, so not awaited
  state.devices = await navigator.mediaDevices.enumerateDevices();
  if ($('mixer').open || rtc.inputs.some((x) => x.type === 'guitar')) await listNative(); // else a device change would start pf-host for nothing
  $('output-device').replaceChildren(...state.devices.filter((d) => d.kind === 'audiooutput').map((d) => new Option(d.label || 'Unnamed device', d.deviceId, false, d.deviceId === state.outputId)));
  renderMixer();
}
// An unplugged device's track ends; a saved device plugged back in isn't in the mix yet (a guitar sat silent, a voice on
// the default): either way, rebuild the mix. Also run when the mixer opens. On Linux the event can come before
// PulseAudio/PipeWire has made the source, and no second one follows: so look once more 2 s later.
navigator.mediaDevices.ondevicechange = async (e) => {
  if (e) setTimeout(() => /** @type {any} */ (navigator.mediaDevices).ondevicechange(), 2000);
  await fillDevices();
  const stale = rtc.inputs.some((x) => {
    const track = rtc.part(x)?.stream?.getAudioTracks()[0];
    return track?.readyState === 'ended' || (x.id && state.devices.some((d) => d.deviceId === x.id) && track?.getSettings().deviceId !== x.id) || (rtc.part(x)?.error && !x.app && !x.type); // a missing mic's strip (openInput): back on a new id too
  });
  if (rtc.mic && stale)
    swapMic(() => rtc.restartMic()).then(() => {
      renderMixer();
      wasapiCheck();
    });
  else wasapiCheck(); // the default mic or output may have moved onto (or off) the Windows audio strip's device
};
const routeOutput = (el) => state.outputId && el.setSinkId(state.outputId).catch((e) => console.warn('setSinkId', e));

const hasFaders = () => rtc.inputs.length > 1 || rtc.inputs.some((x) => x.app || x.type);
// A strip made Guitar never starts muted: an old Mute carried through left friends hearing nothing. Its ASIO driver is
// picked now (the other guitar strips' interface: one at a time), or by listNative once one is listed. A new one starts
// on the next input after the other guitar strips' (main.js falls back to the first if the interface has fewer).
// Stored as type 'guitar' (older versions read it): "Low latency" in the UI, any source on the engine's device
const asVoice = (input) => {
  delete input.type;
  input.channel = null;
}; // keeps its key: back on finds its rack; a voice's channel pick is opt-in
// What a new input starts as: an interface's input (by its name, native-pick.js INTERFACE) runs in pf-host, a mic you talk into in the browser
const lowLatencyFirst = (label) => rtc.nativeOk && !!nativeState.devices?.length && INTERFACE.test(label ?? ''); // an ASIO/CoreAudio device is listed
// A strip's name (its own, else from its source) and color (a small fixed palette; none: the console's gray)
const STRIP_COLORS = { red: '#f23f43', orange: '#f0883e', yellow: '#f2c94c', green: '#3ecf6e', teal: '#2dbdb6', blue: '#00a8fc', purple: '#a970ff', pink: '#ec6cb9' };
function sourceName(input) {
  if (input.app) return state.apps.find((a) => a.name === input.app)?.label ?? input.app;
  return shortLabel((input.type && input.native?.device) || micLabel(input) || 'Input');
}
const asGuitar = (input) => {
  // the first input no other Low latency strip uses (null: the pair In 1 + 2)
  const used = new Set(rtc.inputs.filter((x) => x !== input && x.type === 'guitar').flatMap((x) => (x.channel == null ? [0, 1] : x.music ? [x.channel, x.channel + 1] : [x.channel]))); // a DAW strip holds a pair (dawRoute)
  let free = 0;
  while (used.has(free)) free++;
  Object.assign(input, { type: 'guitar', channel: input.channel ?? free, key: input.key ?? crypto.randomUUID(), muted: false, native: input.native ?? {} });
  useNative(input);
  return input;
};
// The Low latency switch in plain words, with this computer's figures where there are any (a dialog: focus, Esc)
function lowLatencyHelp(from) {
  const ms = nativeState.stats?.open && nativeState.stats.roundTripMs;
  const part = rtc.mixParts.find((p) => p.stream && !p.native),
    web = part && rtc.selfLatency(part.stream.getAudioTracks()[0]);
  $('ll-on').textContent =
    `On: you hear yourself almost instantly (a few ms${ms ? `; here ${ms.toFixed(1)} ms` : ''}), you can use amp and effect plug-ins, and you can record on the jam timeline. All Low latency inputs share one audio device. Wear headphones when recording, or the song gets recorded too.${
      DRIVER === 'ASIO'
        ? " No special driver needed: an ASIO driver from your interface's maker is best; without one it uses Windows audio in exclusive mode, which takes the device over (other apps can't use it meanwhile), else shared mode (a little more delay)."
        : ''
    }`;
  $('ll-off').textContent =
    `Off: best for talking. It uses noise suppression and echo cancelling, but hearing yourself lags (about ${web ? Math.round(web * 1000) : 70} ms${web ? ' here' : ''}), and you can't use plug-ins or record on the timeline. While any input is Low latency, Off inputs lose echo cancelling too: wear headphones.`;
  const label = from.getAttribute('aria-label'); // the strips may be re-made meanwhile: back to the same strip's ?
  $('ll-help').onclose = () => (from.isConnected ? from : $('mixer').querySelector(`[aria-label="${CSS.escape(label)}"]`))?.focus();
  $('ll-help').showModal();
}

// Add input asks what the new input is for (#add-dialog), with a guess from the next unused device already focused (a
// virtual cable: DAW / Music; an interface: Instrument; else Voice), so Enter or one click adds it. A preset only sets the
// input's usual fields (Low latency, channel, noise, gate, name, color, music): all stay editable on the strip and its row.
function choosePreset(mics, unusedMic) {
  const micName = (id) => mics.find((d) => d.deviceId === (id || 'default'))?.label ?? '';
  const isInterface = (l) => INTERFACE.test(l) && !dawSource(l);
  const fits = rtc.nativeOk && rtc.inputs.filter((x) => x.type).length < GUITARS;
  // Low latency at once when it's an interface, another input of the interface pf-host already has open, or nothing but
  // that interface is left (id '', on the next free input of it)
  const open = rtc.mainNative(rtc.inputs.filter((x) => x.type === 'guitar'))?.device;
  const lowFirst = (id) => fits && ((open && (!id || brandWords(open).some((w) => brandWords(micName(id)).includes(w)))) || lowLatencyFirst(micName(id)));
  const realMic = () => unusedMic((l) => !dawSource(l)); // a mic or interface, never a virtual cable or a loopback
  const onInterface = () => unusedMic(isInterface) || (open ? '' : realMic()); // an instrument or a sung mic: the interface first
  const off = { ns: 'off', nsMusic: 'off', gate: false }; // nothing that eats music
  const talkers = rtc.inputs.some((x) => !x.type && !x.app && !x.music); // mics that lose echo cancelling in music mode
  // a DAW's source: the open interface's loopback pair in pf-host (its channel names), else an unused cable or loopback input
  const nat = rtc.mixParts.find((p) => p.native?.rack)?.native,
    loop = fits && open ? loopbackPair(nat?.rack.inputNames ?? nat?.inputNames) : null;
  const dawId = loop != null ? '' : unusedMic(dawSource),
    viaLoop = loop != null || isLoopback(micName(dawId));
  const presets = [
    {
      key: 'voice',
      title: 'Voice',
      about: rtc.stereo ? 'A mic you talk into: noise suppression. Music mode is on, so no echo cancelling: wear headphones.' : 'A mic you talk into: noise suppression and echo cancelling.',
      id: () => realMic() || unusedMic((l) => !isLoopback(l)),
      set: (input) => Object.assign(input, { ns: 'standard', nsMusic: 'standard', gate: false })
    },
    rtc.nativeOk && {
      key: 'instrument',
      title: 'Instrument / Low latency',
      about: 'Guitar, bass or keys on an audio interface: you hear yourself in a few ms, with plug-ins.',
      id: onInterface,
      set: (input) => (fits ? asGuitar(input) : Object.assign(input, off))
    },
    // vocal: Low latency with no amp, sent with your voice (not the guitar track: main.js), on the interface's next input
    {
      key: 'vocal',
      title: 'Vocal',
      about: `A mic you sing into: no noise suppression or gate, so notes aren't cut.${rtc.nativeOk ? ' Low latency on an interface, sent with your voice.' : ''}`,
      id: rtc.nativeOk ? onInterface : realMic,
      set: (input) => (Object.assign(input, { vocal: true }), lowFirst(input.id) ? asGuitar(input) : Object.assign(input, off))
    },
    // a DAW's stereo out, no voice processing: music mode (input.music holds it on while the strip is there, rtc.getMic)
    (desktop || mics.some((d) => dawSource(d.label))) && {
      key: 'daw',
      title: 'DAW / Music',
      about: `${viaLoop ? "Your interface's loopback: no virtual cable needed. Stereo" : 'Your DAW or a music app through a virtual cable: stereo'}, no voice processing.${talkers && !rtc.stereo ? ' It turns on music mode, so your talking mic loses echo cancelling: wear headphones.' : ''}`,
      id: () => dawId,
      set: (input) => {
        // Hear on unless you already hear the DAW another way (dawHear): never twice, and never a loopback fed back into itself
        Object.assign(input, off, { channel: null, name: 'DAW', color: 'purple', music: true, listen: dawHear(loop != null ? 'Loopback' : micName(input.id), systemOut()).listen });
        if (loop != null)
          asGuitar(input).channel = loop; // routed as the pair once open (dawRoute)
        else if (fits && !open && dawLowLatency(micName(input.id), nativeState.devices ?? [])) asGuitar(input).channel = null; // Voicemeeter's ASIO driver: In 1 + 2 (dawRoute)
      }
    }
  ].filter(Boolean);
  const first = unusedMic();
  const guess = dawSource(first && micName(first)) ? 'daw' : lowFirst(first) ? 'instrument' : 'voice'; // DAW shows when a cable is listed; lowFirst needs pf-host
  $('add-presets').replaceChildren(
    ...presets.map((p) => {
      const id = p.id(),
        none = p.key === 'daw' && !id && loop == null; // no unused virtual cable or loopback: how to get one instead of a strip on a mic
      const b = el(
        'button',
        { type: 'button', className: 'preset', autofocus: p.key === guess },
        el('b', { textContent: p.title }),
        el('span', { textContent: p.about }),
        el('small', {
          textContent: none
            ? 'No virtual cable found: see how to set one up'
            : `Uses ${p.key === 'daw' && loop != null ? `${shortLabel(open)}'s loopback` : shortLabel(id === '' && open && ['instrument', 'vocal'].includes(p.key) ? open : micName(id) || 'the default mic')}`
        })
      );
      b.dataset.preset = p.key;
      b.onclick = () => {
        if (none) return dawHelp(b);
        $('add-dialog').close();
        const input = { id, gain: 1, muted: false },
          added = changeInputs(() => {
            p.set(input);
            rtc.inputs.push(input);
          });
        if (p.key === 'daw') added.then(() => dawRoute(input)).then(() => dawHelp(null, input)); // its signal check and the steps for your DAW
      };
      if (p.key !== 'daw') return b;
      const why = el('button', { type: 'button', className: 'lamp-help', textContent: '?', ariaLabel: 'How to send your DAW here', title: 'How to send your DAW here' });
      why.onclick = () => dawHelp(why);
      return el('div', { className: 'preset-row' }, b, why);
    })
  );
  $('add-dialog').showModal();
}
// #daw-help: how to send a DAW here; for a DAW strip just added (input) also its signal check, its Hear note and the
// steps for its device. The DAWs running are asked for only now (main.js runningDaws: names from a fixed list).
function dawHelp(from, input) {
  if (input && !$('mixer').open) return; // closed meanwhile
  const to = input ? dawOut(dawLabel(input)) : DRIVER === 'CoreAudio' ? 'BlackHole (or your Loopback device)' : 'CABLE Input',
    hear = $('daw-hear');
  $('daw-get').hidden = !!input || state.devices.some((d) => d.kind === 'audioinput' && dawSource(d.label));
  hear.dataset.text ??= hear.textContent;
  hear.textContent = input ? dawNote(input) : hear.dataset.text;
  $('daw-steps').hidden = true;
  window.pingFloyd
    ?.daws?.()
    .then((names) => {
      const steps = names.filter((n) => DAW_STEPS[n]).map((n) => el('p', {}, el('b', { textContent: `${n} is open: ` }), DAW_STEPS[n](to)));
      $('daw-steps').replaceChildren(...steps);
      $('daw-steps').hidden = !steps.length;
    })
    .catch(() => {}); // none found: the general steps below
  $('daw-check').hidden = !input;
  if (input) dawCheck(input);
  $('daw-help').onclose = () => (from?.isConnected ? from : input && $('strips').querySelector(`[aria-label="Input ${rtc.inputs.indexOf(input) + 1} name"]`))?.focus();
  $('daw-help').showModal();
}
// The signal check: the new strip's level (its part's level(), once a frame while the help is open), ✓ once it has been
// over −50 dBFS for 300 ms
function dawCheck(input) {
  // Prettier would move the JSDoc cast onto the whole assignment, and tsc then fails
  // prettier-ignore
  const d = $('daw-help'), w = d.ownerDocument.defaultView, say = $('daw-check-text'), run = (/** @type {any} */ (dawCheck).run = /** @type {{ ok?: boolean }} */ ({}));
  let above = 0,
    then = 0;
  say.textContent = 'Press play in your DAW…';
  const frame = (now) => {
    if (!d.open || /** @type {any} */ (dawCheck).run !== run) return;
    const peak = rtc.part(input)?.level?.().peak ?? -100;
    $('daw-meter').value = Math.max(-60, peak);
    above = peak > -50 ? above + Math.min(100, now - (then || now)) : 0;
    then = now;
    if (above >= 300 && !run.ok) {
      run.ok = true;
      say.textContent = '✓ Got it: your DAW is coming through.';
    }
    w.requestAnimationFrame(frame);
  };
  w.requestAnimationFrame(frame);
}
// A Low latency DAW strip records a stereo pair: the interface's loopback channels when pf-host names some, else 1 + 2
async function dawRoute(input) {
  const rack = input.type && rtc.part(input)?.native?.rack,
    c = loopbackPair(rack?.inputNames) ?? 0;
  if (rack?.inputNames && c + 1 < rack.inputNames.length && rack.inputs.join() !== `${c},${c + 1}`) await rackDo(input, 'route', { inputs: [c, c + 1], outputs: rack.outputs });
}
// A DAW strip's source as dawHear reads it: pf-host's channel when it records the interface's loopback, else its device
const dawLabel = (input) => {
  const r = rtc.part(input)?.native?.rack,
    ch = r?.inputNames?.[r.inputs?.[0]];
  return isLoopback(ch) ? ch : (micLabel(input) ?? '');
};
// The system's output and the one friends play through (a Mac's Multi-Output Device plays the DAW already)
const systemOut = () =>
  state.devices
    .filter((d) => d.kind === 'audiooutput' && [state.outputId || 'default', 'default'].includes(d.deviceId))
    .map((d) => d.label)
    .join(' | ');
// A DAW strip's one line on Hear: why it is on or off, and a warning when it feeds back or you probably hear it twice
function dawNote(input) {
  const { why, feeds } = dawHear(dawLabel(input), systemOut());
  if (why) return input.listen ? `Hear is on, but ${why}${feeds ? '' : ': you probably hear it twice'}. Turn Hear off.` : `Hear is off: ${why}. Hear nothing? Turn Hear on.`;
  return input.listen ? 'Hear is on: you hear your DAW through Ping Floyd. Hear it twice? Turn Hear off.' : 'Hear is off: turn it on to hear your DAW (it plays only into the cable).';
}
// #daw-help's steps for a DAW that is running: where it sets its output device, `to` the one to pick (text only)
const DAW_STEPS = ((mac) => {
  const cubase = (to) =>
    `Studio → Studio Setup → Audio System: pick the driver for ${to}${mac ? '' : ' (Generic Low Latency, with it as the output)'}, then Studio → Audio Connections → Outputs: send Stereo Out to it.`;
  return {
    Reaper: (to) => `${mac ? 'REAPER → Settings' : 'Options → Preferences'} → Audio → Device: set the output device to ${to}${mac ? '' : ' (Audio system: WASAPI)'}.`,
    'Ableton Live': (to) => `${mac ? 'Live' : 'Options'} → Settings → Audio: set Audio Output Device to ${to}${mac ? '' : ' (Driver Type: MME/DirectX)'}.`,
    'FL Studio': (to) => (mac ? `Options → Audio settings: set Output to ${to}.` : `Options → Audio settings: Device "FL Studio ASIO", then Show ASIO panel: set Output to ${to}.`),
    Cubase: cubase,
    Nuendo: cubase,
    'Studio One': (to) => `Studio One → ${mac ? 'Settings' : 'Options'} → Audio Setup: set the playback device to ${to}${mac ? '' : ' (Audio Device: Windows Audio)'}.`,
    'Bitwig Studio': (to) => `Settings → Audio: set the output device to ${to}${mac ? '' : ' (Driver model: WASAPI)'}.`,
    'Logic Pro': (to) => `Logic Pro → Settings → Audio → Devices: set Output Device to ${to}.`,
    GarageBand: (to) => `GarageBand → Settings → Audio/MIDI: set Output Device to ${to}.`,
    'Pro Tools': (to) => `Setup → Playback Engine: pick ${to}${mac ? '' : " (on Windows it needs an ASIO driver for it, such as Voicemeeter's)"}.`,
    Reason: (to) => `${mac ? 'Reason → Settings' : 'Edit → Preferences'} → Audio: set Audio Device to ${to}.`,
    Ardour: (to) => `Window → Audio/MIDI Setup: set the output device to ${to}.`
  };
})(DRIVER === 'CoreAudio');

function changeInputs(edit) {
  edit();
  if (!rtc.inputs.length) rtc.inputs.push({ id: '', gain: 1, muted: false }); // a lone app strip removed: the default mic
  if (!hasFaders()) Object.assign(rtc.inputs[0], { gain: 1, muted: false });
  if (!rtc.inputs.some((x) => x.type))
    rtc.inputs.forEach((x) => {
      x.gain = Math.min(x.gain, 2);
    }); // faders stop at +6 dB without a guitar
  rtc.inputs.forEach((x) => {
    if (x.id) x.label = micLabel(x);
  }); // the device's name finds it on another port (the default's isn't kept)
  saveInputs();
  renderMixer();
  return swapMic(() => rtc.restartMic()).then(renderMixer);
}

const toDb = (gain) => (gain <= 0.001 ? -60 : 20 * Math.log10(gain));
const fromDb = (db) => (db <= -60 ? 0 : 10 ** (db / 20));
const dbText = (db) => (db <= -60 ? '−∞' : `${db > 0 ? '+' : db < 0 ? '−' : ''}${Math.abs(db).toFixed(1)} dB`);
const shortLabel = (label) =>
  plainName(label.replace(/\s*\([0-9a-f]{4}:[0-9a-f]{4}\)$/i, ''))
    .replace(/\s*\(Bluetooth\)$/, '')
    .replace(/ Microphone$/, ' Mic')
    .replace(/^MacBook (Pro|Air) /, ''); // native-pick.js plainName, then a USB id, (Bluetooth), Mic

let meters = []; // [{ el, level }] while the mixer is open; level() -> { peak, rms } dBFS

function lamp(kind, label, title, pressed, toggle, n) {
  const b = el('button', { className: `lamp ${kind}`, textContent: label, title, ariaLabel: `Input ${n} ${kind === 'listen' ? 'hear' : kind}` });
  b.setAttribute('aria-pressed', !!pressed);
  b.onclick = () => {
    toggle();
    saveInputs();
    renderMixer();
  };
  return b;
}

// The devices to pick for a voice input (a guitar's tape lists ASIO drivers: nativeOptions)
function micOptions(input, mics) {
  const id = input.id || 'default';
  return mics.map((d) => new Option(shortLabel(d.label || 'Unnamed device'), d.deviceId, false, d.deviceId === id));
}

// A strip's pan dial (app.js's knob, in hundredths) and its value under it, at the top of the fader zone beside the
// fader: the same place on every strip, and no height of its own (fitFaders, the lamps). Live as it turns (rtc.setPan glides); a lone mic moving off or back to centre leaves or rejoins the
// direct path once let go, like the trim; saved once per gesture
const panShort = (v) => (v ? `${v < 0 ? 'L' : 'R'}${Math.abs(v)}` : 'C');
function panDial(input, i, n) {
  const v = Math.round(panOf(input.pan) * 100),
    value = el('output', { className: 'pan-value', value: panShort(v), ariaHidden: 'true' }); // the dial says it (aria-valuetext)
  const dial = knob(
    'strip-pan',
    -100,
    100,
    v,
    `Input ${n} pan`,
    (x) => panText(x / 100),
    (x) => {
      rtc.setPan(i, x / 100);
      value.value = panShort(x);
    },
    () => {
      saveInputs();
      if (rtc.direct() !== rtc.micDirect) swapMic(() => rtc.restartMic()).then(renderMixer);
    }
  );
  dial.title = 'Pan: where friends and you hear this input, left to right. Drag, wheel or arrows; double-click centres it.';
  return el('div', { className: 'pan-zone' }, dial, value);
}

// the dB numbers beside a fader (fitFaders hides the ones that would touch); decorative: aria-valuetext is the value
const dbScale = (dbs) =>
  el(
    'div',
    { className: 'fader-scale', ariaHidden: 'true' },
    ...[...new Set(dbs)].map((d) => {
      const s = el('span', { textContent: d <= -60 ? '−∞' : `${d > 0 ? '+' : d < 0 ? '−' : ''}${Math.abs(d)}`, className: d ? '' : 'zero' });
      s.dataset.db = d;
      s.style.setProperty('--db', d);
      return s;
    })
  );
$('master-meter').parentElement.append(dbScale([0, -6, -12, -24, -36, -60])); // To call's meter: 0 dBFS at its top

// One live region for the mixer (the error lines are re-made on every render, so they can't be their own)
const announce = (text) => {
  if ($('mixer-status').textContent !== text) $('mixer-status').textContent = text;
};

let shownInputs = null; // the inputs the last render showed (null: the mixer just opened, nothing rises in)
const addedAt = new WeakMap(); // an input added while the mixer shows: when (its strip's rise-in)
function renderMixer() {
  if (typeof paintRack === 'function') paintRack(); // a rack open from a jam track header (jam-timeline.js), mixer open or not
  if (!$('mixer').open) return;
  if (rtc.protectError) {
    // its module didn't load: the lamp can't do anything, say why
    const p = $('protect');
    p.disabled = true;
    setPressed(p, false);
    p.title = `Protect from clipping couldn't load here (${rtc.protectError}). The soft clip still keeps friends from hearing hard clipping.`;
  }
  // the strips and rows are re-made: keep the keyboard on the control it was on (by name, else by place)
  const controls = () => [...$('mixer').querySelectorAll('button, select, input, [role="slider"]')]; // the pan dials are role=slider
  const focused = $('mixer').ownerDocument.activeElement,
    name = focused?.getAttribute('aria-label'),
    at = controls().indexOf(focused); // its own window's focus when popped out
  meters = [];
  trackLines = [];
  lateLines = [];
  const mics = state.devices.filter((d) => d.kind === 'audioinput');
  const mixing = hasFaders(); // a guitar is always in Web Audio: it gets a fader
  const guitar = rtc.inputs.some((x) => x.type);

  const strips = rtc.inputs.map((input, i) => {
    const n = i + 1;
    const low = !!input.type,
      lowFull = !low && rtc.inputs.filter((x) => x.type).length >= GUITARS;
    const meter = el('div', { className: 'meter', ariaHidden: 'true' }, el('i'));
    const faderTop = mixing ? (guitar ? 18 : 6) : 0; // the fader's top (dB): the meter's scale is the fader's, 0 dBFS on its 0 line
    const mm = { el: meter, level: rtc.part(input)?.level, max: faderTop },
      pk = peakButton(mm, `Input ${n}`, input);
    if (!mm.level) {
      pk.classList.add('idle');
      pk.tabIndex = -1;
    } // no meter to read (an app, an error): its place held, not a dead tab stop
    if (mm.level) meters.push(mm); // post-fader: Send off still shows

    const body = el('div', { className: 'strip-body' }, meter);
    body.style.setProperty('--max', faderTop); // the ticks, the dB numbers and the meter's colors (style.css)
    const error = rtc.part(input)?.error;
    let readout = null,
      setDb = null;
    if (mixing) {
      const db = toDb(input.gain);
      readout = el('output', { className: 'db', value: dbText(db), ariaHidden: 'true' }); // the fader says it (aria-valuetext)
      // +18 dB with a guitar: a quiet capture (no loudness in the file) needs ~+13 to sit with voices; the bus soft-clips.
      // Every strip then, so 0 dB sits at one height across the console.
      const fader = el('input', { type: 'range', className: 'fader', min: -60, max: faderTop, step: 0.5, value: db, ariaLabel: `Input ${n} level`, ariaValueText: dbText(db) });
      setDb = (v) => {
        rtc.setGain(i, fromDb(v));
        fader.value = v;
        readout.value = fader.ariaValueText = dbText(v); // the settings' fader needs no mirror: a click on this one closes them
        saveInputs();
      };
      fader.oninput = () => setDb(+fader.value);
      fader.ondblclick = () => {
        fader.value = 0;
        fader.oninput();
      }; // console habit: double-click resets to unity
      body.append(el('div', { className: 'fader-slot' }, fader, dbScale([faderTop, 6, 0, -6, -12, -24, -36, -60])));
    }

    // its name (a scribble strip: its own, else what it is: the device is the pill under it) and color: a numbered dot with an invisible select over it
    const kind = input.app ? 'App' : input.vocal ? 'Vocal' : input.type ? 'Instrument' : input.music ? 'Music' : 'Voice';
    const name = el('input', { className: 'strip-name', value: input.name ?? '', placeholder: kind, maxLength: 24, ariaLabel: `Input ${n} name`, title: `${input.name || kind}: click to rename` }); // its whole name, when the strip cuts it
    name.oninput = () => {
      input.name = name.value.trim() || undefined;
      saveInputs();
    }; // saved as you type
    const color = el(
      'select',
      { className: 'strip-color', ariaLabel: `Input ${n} color`, title: 'Color' },
      new Option('No color', ''),
      ...Object.keys(STRIP_COLORS).map((c) => new Option(c[0].toUpperCase() + c.slice(1), c, false, c === input.color))
    );
    color.onchange = () => {
      input.color = color.value || undefined;
      saveInputs();
      renderMixer();
    };
    const head = el('div', { className: 'strip-head' }, el('span', { className: 'swatch' }, el('span', { className: 'strip-num', ariaHidden: 'true', textContent: n }), color), name);
    const strip = el('section', { className: 'strip', ariaLabel: `Input ${n}` }, head);
    strip.input = input;
    if (rtc.inputs.length > 1) {
      // its place: dragged by the grip, ← → on it, or its menu (Enter)
      const grip = el('button', { type: 'button', className: 'strip-grip', ariaLabel: `Move input ${n}`, title: 'Drag to move this input. ← or → on it moves it too.' }, iconOf('grip-vertical'));
      grip.setAttribute('aria-keyshortcuts', 'ArrowLeft ArrowRight'); // on the grip only: Option + ← → is a Mac's word jump
      grip.setAttribute('aria-haspopup', 'menu');
      const at = () => rtc.inputs.indexOf(input);
      grip.onclick = () => {
        if (grip.moved) return; // a drop, not a click
        openMenu(grip, [...(at() > 0 ? [['Move left', () => moveInput(input, at() - 1)]] : []), ...(at() < rtc.inputs.length - 1 ? [['Move right', () => moveInput(input, at() + 1)]] : [])]); // jam-timeline.js's
      };
      grip.onkeydown = (e) => {
        const d = { ArrowLeft: -1, ArrowRight: 1 }[e.key];
        if (d) {
          e.preventDefault();
          moveInput(input, at() + d);
        }
      };
      grip.onpointerdown = (e) =>
        dragOrder(e, grip, { items: () => [...$('strips').children].filter((s) => s.input), isIt: (s) => s.input === input, scroller: $('strips'), x: true, drop: (to) => moveInput(input, to) });
      head.prepend(grip);
    }
    strip.style.setProperty('--strip-color', STRIP_COLORS[input.color] ?? Object.values(STRIP_COLORS)[i % 8]); // no color picked: one by its place (shown, not saved)
    if (shownInputs && !shownInputs.has(input)) addedAt.set(input, performance.now());
    const age = performance.now() - (addedAt.get(input) ?? -1e9);
    if (age < 200) {
      strip.classList.add('new');
      strip.style.animationDelay = `${-age}ms`;
    } // just added: it rises in (--t-3), a render right after carries on from where it was
    const set = !input.app && (low ? nativeSettings(input, i, n) : micSettings(input, i, n)); // its settings: slots on the strip, the controls in a popover
    if (set) trimSettings(input, i, n, set); // its Trim slot first (it says Clipping), the trim and what to do in its popover
    if (set && setDb) {
      // the header: its name, the fader and its dB on one row (#639)
      const popFader = uiSlider({ ariaLabel: `Input ${n} fader` }, { min: -60, max: faderTop, step: 0.5, value: toDb(input.gain), text: dbText, reset: 0, oninput: setDb });
      set.pop.querySelector('.pop-title').after(popFader);
    }
    if (!mixing && set) {
      // a lone input (always a mic) has no fader: a chip in the readout's place says how it goes out, its sentence in the popover
      const say = rtc.direct() ? 'Direct' : input.send === false ? 'To call off' : 'Web Audio',
        why = rtc.direct()
          ? 'Sent direct, no mixing delay. Add an input to mix.'
          : input.send === false
            ? 'To call is off: only you hear it (Hear).'
            : `Through Web Audio for ${rtc.processed(input) ? 'noise processing' : trimOf(input.trim) ? 'its trim' : eqOn(input.eq) ? 'its EQ' : panOf(input.pan) ? 'its pan' : 'its channel pick'} (a little delay).`;
      if (!(say === 'Web Audio' && rtc.processed(input))) set.pop.append(el('p', { className: 'hint', textContent: why })); // else the noise note says it
      readout = popOpener(set.pop, '', el('button', { type: 'button', className: 'db direct', textContent: say, title: why, ariaLabel: `Input ${n}: ${say}, how it's sent` }));
    }
    const top = low && nativeTop(input, n, set); // a guitar: a Rack slot; its input, amp and effects in the popover
    if (top) strip.classList.add('native');
    const taking = typeof jam === 'object' && !!jam?.rec,
      held = taking && (low || !!jam.rec.strips?.includes(input)); // a take records the Low latency strips and the armed ones: they stay until it stops
    if (rtc.inputs.length > 1 || input.app) {
      const rm = el('button', { className: 'strip-remove', textContent: '×', ariaLabel: `Remove input ${n}`, title: held ? 'Stop the take first' : 'Remove input', disabled: held });
      rm.onclick = () =>
        changeInputs(() => {
          rtc.inputs.splice(i, 1);
          if (input.key && rtc.nativeOk) window.pingFloyd.native.call('forget', { key: input.key }).catch(() => {});
        });
      head.append(rm);
    }
    // the source picker (a pill under the name)
    const tape = el('select', { className: 'tape', ariaLabel: `Input ${n} ${input.app ? 'app' : 'device'}`, title: `Choose the ${input.app ? 'app' : 'device'} for this input` });
    if (input.app) {
      const apps = state.apps.some((a) => a.name === input.app) ? state.apps : [{ name: input.app, label: input.app }, ...state.apps];
      tape.append(...apps.map((a) => new Option(`♪ ${a.label}`, a.name, false, a.name === input.app)));
      tape.onchange = () =>
        changeInputs(() => {
          input.app = tape.value;
        });
    } else if (input.type) {
      tape.append(...nativeOptions(input));
      tape.onchange = () => changeInputs(() => pickNative(input, tape.value));
    } else {
      tape.append(...micOptions(input, mics));
      tape.onchange = () =>
        changeInputs(() => {
          input.id = tape.value;
        });
    }
    strip.append(tape);
    // Low latency: the strip runs in pf-host (never an app; only where pf-host is, but a saved one can always be turned off)
    if (!input.app && (rtc.nativeOk || low)) {
      const ll = el('button', {
        type: 'button',
        className: 'lamp low',
        textContent: 'Low latency',
        ariaLabel: `Input ${n} low latency`,
        disabled: lowFull || taking,
        title: taking
          ? 'Stop the take first'
          : lowFull
            ? `${GUITARS} Low latency inputs at most`
            : 'Hear this input in a few ms, with plug-ins, and record on the jam timeline. Off: noise suppression, for talking.'
      });
      ll.setAttribute('aria-pressed', low);
      ll.onclick = () =>
        changeInputs(() => (input.type ? asVoice(input) : asGuitar(input))) // it widens: keep it in view
          .then(() =>
            $('strips')
              .querySelector(`section[aria-label="Input ${n}"]`)
              ?.scrollIntoView({ block: 'nearest', inline: 'nearest', behavior: reducedMotion.matches ? 'auto' : 'smooth' })
          );
      const why = el('button', { type: 'button', className: 'lamp-help', textContent: '?', ariaLabel: `Input ${n}: what is Low latency?`, title: 'What is Low latency?' });
      why.onclick = () => lowLatencyHelp(why);
      strip.append(el('div', { className: 'low-row' }, ll, why, ...dryChip(input, n)));
    } else if (rtc.nativeOk)
      strip.append(el('div', { className: 'low-row', ariaHidden: 'true' })); // an app's: its place kept, so the strips line up
    else if (desktop && !input.app) strip.append(el('div', { className: 'low-row' }, ...dryChip(input, n))); // desktop without pf-host: DRY alone
    // Every strip has the same zones: the processing (its well: a mic's Noise and Gate, a guitar's rack, an app's tip), then
    // what needs doing, in red; the room left goes above the dB readout, so it, the fader and lamps line up across the console
    const zone =
      top ||
      el(
        'div',
        { className: 'strip-top' },
        ...(set
          ? set.slots
          : input.app && rtc.nativeOk // the track you jam to belongs in the Song strip: Into the call keeps it in sync for friends
            ? [el('p', { className: 'hint', textContent: 'Jamming to a track? Load it as a Backing track in the Song strip; Into the call keeps it in sync for friends.' })]
            : [])
      );
    if (input.music && set) set.pop.append(el('p', { className: 'hint', textContent: dawNote(input) })); // a DAW strip: why Hear is on or off
    const warn = input.music && input.listen && dawHear(dawLabel(input), systemOut()).warn; // sure only: feedback or a loopback heard twice
    const alert =
      set?.alert ||
      (error && !low && el('p', { className: 'strip-error strip-alert', textContent: error, title: error })) || // a guitar's is set.alert
      (warn && el('p', { className: 'strip-error strip-alert', textContent: warn, title: dawNote(input) }));
    if (set) presetSettings(input, i, n, set); // Save/Load strip preset, last in its popover (scenes.js)
    strip.append(zone, ...(alert ? [alert] : []), el('div', { className: 'readouts' }, pk, ...(readout ? [readout] : [])), body); // the peak over the meter, the dB over the fader
    body.append(panDial(input, i, n));
    // To call (the Send): in what friends hear in voice (off: practise privately, still heard with Hear). Hear and Solo
    // change only what you hear yourself; Mute changes what friends hear
    const send = lamp('send', '', 'To call: friends hear this input. Off: only you hear it (Hear), to practise privately.', input.send !== false, () =>
      swapMic(() => rtc.setSend(i, input.send === false)).then(renderMixer)
    );
    send.replaceChildren(iconOf('send'), 'Send');
    send.setAttribute('aria-label', `Input ${n} to call`);
    strip.append(
      el(
        'div',
        { className: 'lamps' },
        send,
        lamp(
          'listen',
          'Hear',
          input.type
            ? "Hear this input (and the backing track) on your interface's outputs, at the driver's latency. Not sent to friends."
            : 'Hear this input yourself, after its fader. Not sent to friends. Use headphones.',
          input.listen,
          () => rtc.setListen(i, !input.listen),
          n
        ),
        mixing
          ? lamp('mute', 'Mute', 'Friends stop hearing this input. You still see its meter and hear it with Hear.', input.muted, () => rtc.setInputMuted(i, !input.muted), n)
          : lamp('mute', 'Mute', 'Friends stop hearing you (same as the master Mute).', state.muted || state.deafened, toggleMute, n),
        lamp('solo', 'Solo', 'Hear only soloed inputs yourself, before the fader. Friends still hear the normal mix.', input.solo, () => rtc.setSolo(i, !input.solo), n)
      ),
      ...(set ? [set.pop] : [])
    );
    return strip;
  });

  // Windows lists one mic as "default", "communications" and its own name: skip hardware already in the mix
  // (want: only devices whose label it accepts)
  const unusedMic = (/** @type {(label: string) => boolean} */ want = () => true) => {
    const groupOf = (id) => mics.find((d) => d.deviceId === (id || 'default'))?.groupId;
    const used = new Set(rtc.inputs.map((x) => groupOf(x.id)).filter(Boolean));
    return mics.find((d) => !['default', 'communications'].includes(d.deviceId) && !rtc.inputs.some((x) => x.id === d.deviceId) && !used.has(d.groupId) && want(d.label))?.deviceId ?? '';
  };
  const add = el('button', { className: 'strip add', ariaLabel: 'Add input to the mix' }, el('span', { textContent: '+' }), 'Add input');
  add.onclick = () => choosePreset(mics, unusedMic);
  const addApp = el('button', { className: 'strip add', ariaLabel: 'Add app to the mix' }, el('span', { textContent: '♪' }), 'Add app');
  addApp.onclick = async () => {
    try {
      state.apps = await window.pingFloyd.listApps();
    } catch (e) {
      return (mixWin ?? window).alert(e.message);
    }
    const unused = state.apps.find((a) => !rtc.inputs.some((x) => x.app === a.name));
    if (!unused) return (mixWin ?? window).alert('No other open apps found. Open the app (Apple Music, Chrome…) and try again.');
    changeInputs(() => rtc.inputs.push({ id: '', app: unused.name, gain: 1, muted: false }));
  };
  const song = desktop && (rtc.inputs.some((x) => x.type) || (typeof jam === 'object' && !!jam?.song) || !!nativeState.track?.loaded); // else it's an empty column
  $('strips').replaceChildren(...strips, ...(song ? [songStrip()] : []), add, ...(desktop ? [addApp] : []));
  shownInputs = new Set(rtc.inputs);
  fitFaders();
  // the settings that were open stay open (their controls were re-made): the focus below goes back into them
  const pop = popOpen && strips[rtc.inputs.indexOf(popOpen)]?.querySelector('.strip-pop');
  if (pop) {
    pop.from = pop.openers.find((b) => openerKey(b) === popFrom);
    pop.showPopover();
    placePop(pop);
  } else popOpen = null; // its input was removed

  // after the bus soft clip (tops out at 0.89) its LED means squashing: the bus driven ~3 dB over full scale
  // the louder of the voice track and the guitar track, each read off its one analyser (rtc.micMeter, the guitar bus's
  // meter: no second source on a sent track), and only while that track is on (muted, nothing is sent)
  const master = { el: $('master-meter'), clip: toDb(rtc.direct() ? 0.99 : 0.88) };
  peakButton(master, 'To call', MASTER_HOLD, $('master-pk'));
  $('master-pk').classList.toggle('idle', !rtc.mic);
  $('master-pk').tabIndex = rtc.mic ? 0 : -1;
  if (rtc.mic) {
    const silent = { peak: -100, rms: -100 },
      on = (s) => s?.getAudioTracks()[0]?.enabled;
    const read = (m, s) => (m && on(s) ? rtc.levelOf(m) : silent);
    master.level = () => {
      const a = read(rtc.micMeter(), rtc.mic),
        b = read(rtc.gbus?.meter, rtc.guitar);
      return b.peak > a.peak ? b : a;
    };
    meters.push(master);
    meters.push(grBar); // Protect's gain reduction beside it
  }
  $('master-mute').setAttribute('aria-pressed', state.muted || state.deafened);
  $('stereo').checked = rtc.stereo;
  const stereoLamp = $('stereo').parentElement;
  stereoLamp.dataset.title ??= stereoLamp.title;
  stereoLamp.title = (rtc.guitarStereo ? 'On because a Low latency or DAW input is in the mix. ' : '') + stereoLamp.dataset.title;
  // a guitar turns music mode on for every input: the master says what that does to a voice mic
  const echo = rtc.guitarStereo && rtc.inputs.some((x) => !x.type && !x.app && !x.music);
  Object.assign($('mixer-hint'), {
    hidden: !echo,
    textContent: 'No echo cancelling: use headphones.',
    title: "A Low latency or DAW input put you in music mode, so the other inputs have no echo cancellation or auto gain, and their noise suppression is music mode's (Off unless you pick one)."
  });
  renderEars(true); // My ears: the friends in your call (voice.js)
  announce([...new Set([...$('mixer').querySelectorAll('.strip-error:not([hidden])')].map((p) => p.textContent))].join(' ')); // once: a strip's error is in its popover too
  if (at >= 0 && !$('mixer').contains($('mixer').ownerDocument.activeElement)) ((name && $('mixer').querySelector(`[aria-label="${CSS.escape(name)}"]`)) || controls()[at])?.focus();
}

// A strip to place `to` (0-based) among the inputs: only their order changes (a new array: a build in progress iterates
// the old one), saved. Nothing reopens or rebuilds: parts, popOpen, arms and pf-host's strips go by the input, not its place;
// the open interface by the strip that opened it (rtc.mainNative), and what a take records is pinned (armedStrips' default
// is by place)
function moveInput(input, to) {
  const from = rtc.inputs.indexOf(input),
    doc = $('mixer').ownerDocument;
  to = Math.max(0, Math.min(rtc.inputs.length - 1, to));
  if (from < 0 || to === from) return;
  const label = doc.activeElement?.getAttribute('aria-label'),
    mine = [...$('strips').children].find((s) => s.input === input)?.contains(doc.activeElement);
  if (desktop && !jam.arms.size) armedStrips().forEach((x) => jam.arms.add(x));
  const names = Object.keys(STRIP_COLORS);
  rtc.inputs.forEach((x, i) => (x.color ??= names[i % names.length])); // a strip keeps the color it showed (renderMixer's by-place default), so a move doesn't repaint it
  rtc.inputs = rtc.inputs.filter((x) => x !== input);
  rtc.inputs.splice(to, 0, input);
  saveInputs();
  renderMixer();
  if (mine && label)
    $('mixer')
      .querySelector(`[aria-label="${CSS.escape(label.replace(/(input) \d+/i, `$1 ${to + 1}`))}"]`)
      ?.focus(); // the same control on the moved strip
  announce(`${input.name || sourceName(input)} moved to place ${to + 1} of ${rtc.inputs.length}.`);
}
// Dragging an item by its grip (mouse, pen or touch: the grip takes no scroll) along its list (a strip across the lane,
// x; a jam track down the rows): a line where it would land, then drop(to) once let go elsewhere. Listened for on the
// document and the items found again each move: a render mid-drag (a friend's edit) remakes them
/** @param {any} e @param {any} grip @param {{ items: () => any[], isIt: (x: any) => boolean, scroller?: any, x?: boolean, drop: (to: any) => void }} opts */
function dragOrder(e, grip, { items, isIt, scroller, x, drop }) {
  if (e.button) return;
  e.preventDefault();
  grip.setPointerCapture(e.pointerId); // moves outside the window too
  const doc = grip.ownerDocument,
    ends = ['pointerup', 'pointercancel'];
  const place = (m) => {
    // the gap the pointer is over: before item `at`; `to` is where the dragged one lands
    const all = items(),
      from = all.findIndex(isIt),
      p = x ? m.clientX : m.clientY;
    let at = all.findIndex((s) => {
      const r = s.getBoundingClientRect();
      return p < (x ? r.left + r.width / 2 : r.top + r.height / 2);
    });
    if (at < 0) at = all.length;
    return { all, from, at, to: at > from ? at - 1 : at };
  };
  const clear = () => items().forEach((s) => s.classList.remove('dragging', 'drop-before', 'drop-after'));
  const move = (m) => {
    const r = scroller.getBoundingClientRect(),
      p = x ? m.clientX : m.clientY,
      k = x ? 'scrollLeft' : 'scrollTop';
    if (p < (x ? r.left + 40 : r.top + 60)) scroller[k] -= 12;
    else if (p > (x ? r.right - 40 : r.bottom - 30)) scroller[k] += 12; // to items out of view (the jam ruler's on top)
    const { all, from, at, to } = place(m);
    clear();
    all[from]?.classList.add('dragging');
    if (from >= 0 && to !== from) (all[at] ?? all.at(-1)).classList.add(all[at] ? 'drop-before' : 'drop-after');
  };
  const end = (m) => {
    doc.removeEventListener('pointermove', move);
    ends.forEach((t) => doc.removeEventListener(t, end));
    clear();
    const { from, to } = m.type === 'pointerup' ? place(m) : {};
    if (from >= 0 && to !== from) {
      grip.moved = true;
      setTimeout(() => (grip.moved = false));
      drop(to);
    } // the click that follows is no menu
  };
  doc.addEventListener('pointermove', move);
  ends.forEach((t) => doc.addEventListener(t, end));
  items().find(isIt)?.classList.add('dragging');
}
let lateAt = 0,
  meterAt = 0;
function drawMeters(now) {
  // now: the frame's time (rAF), so a late callback doesn't skip a frame
  if (!$('mixer').open) return;
  // 30 fps: each drawn frame costs a composite of the window (renderer + GPU); 60 fps meters doubled that for no visible gain
  if (now - meterAt < 30) return nextMeters(0); // just early (75/144/240 Hz): the next frame, not another 25 ms
  const dt = Math.min(100, now - meterAt);
  meterAt = now;
  if (mixerView === 'inputs')
    for (const m of meters) drawMeter(m, now, dt); // only the view that shows
  else for (const c of ears.chans) drawMeter(c.meter, now, dt); // My ears (voice.js)
  if (now - lateAt > 1000) {
    lateAt = now;
    lateLines.forEach((show) => show());
  }
  nextMeters();
}
// one meter's frame (also My ears' and the person popover's: voice.js); dt: ms since the last
function drawMeter(m, now, dt) {
  if (m.draw) return m.draw(now); // its own drawing (the trim's)
  const { peak, rms } = m.level();
  if (m.pk) peakNum(m, peak);
  if (m.gate) {
    // a gate's level bar: RMS, as the gate measures; green while it's open
    m.cover ??= m.el.insertBefore(document.createElement('b'), m.el.querySelector('i').nextSibling); // under the slider
    paintMeter(m, 'drawn', Math.min(1, Math.max(0, 1 - rms / GATE_MIN)), (v) => {
      m.cover.style.transform = `scaleX(${1 - v})`;
    });
    m.el.classList.toggle('open', rms > +m.gate.value);
    return;
  }
  const level = Math.min(1, Math.max(0, (peak + 60) / (60 + (m.max ?? 0)))); // -60 dBFS up to the fader's top (m.max: 0 dBFS on its 0 line)
  m.shown = Math.max(level, (m.shown ?? 0) - dt * 0.0015); // fast attack, slow fall (full scale in ~0.7 s), like a real meter
  m.cover ??= m.el.querySelector('b') ?? m.el.appendChild(document.createElement('b')); // the master meter's element outlives a render
  if (m.h)
    return paintMeter(m, 'drawn', m.shown, (v) => {
      m.cover.style.transform = `scaleX(${1 - v})`;
    }); // a sideways bar: level only
  if (level >= (m.hold ?? 0) || now - m.holdAt > 1000) Object.assign(m, { hold: level, holdAt: now }); // peak hold, 1 s
  if (peak >= (m.clip ?? toDb(0.99))) {
    if (m.clipped && now - clipSaid > 5000) {
      announce(m.clipped);
      clipSaid = now;
    } // the meters are visual only
    m.clipAt = now; // at full scale: the clip LED holds 1 s
  }
  m.peak ??= m.el.querySelector('u') ?? m.el.appendChild(document.createElement('u'));
  paintMeter(m, 'drawn', m.shown, (v) => {
    m.cover.style.transform = `scaleY(${1 - v})`;
  });
  paintMeter(m, 'peakShown', m.hold, (v) => {
    m.peak.style.transform = `translateY(${(1 - v) * 100}%)`;
  });
  m.el.classList.toggle('clip', now - (m.clipAt ?? -1e9) < 1000);
}
// the mixer's own window's frames (this one's stop while it's minimized), its time moved onto this page's clock;
// a timer first: each rAF wake costs a whole frame even when drawMeters skips it, 3 of 4 on a 120 Hz screen
function nextMeters(wait = 25) {
  const w = $('mixer').ownerDocument.defaultView;
  w.setTimeout(() => w.requestAnimationFrame((t) => drawMeters(t + w.performance.timeOrigin - performance.timeOrigin)), wait);
}
let clipSaid = 0;
// the number above a meter: the highest peak (dBFS) since it was made or clicked; its text is written only when it changes
let peakHolds = new WeakMap(); // the highest peak per input (MASTER_HOLD: To call): kept across renders, only a click or the mixer closing resets it
const MASTER_HOLD = {};
function peakButton(m, label, key, pk = el('button', { type: 'button', className: 'peak', title: 'Highest peak since reset, in dBFS. Click to reset.' })) {
  if (!peakHolds.has(key)) peakHolds.set(key, { max: -100 });
  Object.assign(m, { pk, pkHold: peakHolds.get(key), pkText: null });
  const say = () => pk.setAttribute('aria-label', `${label} peak: ${m.pkText} dB, reset`); // on focus and a click, not at 30 fps
  pk.onfocus = say;
  pk.onclick = () => {
    m.pkHold.max = -100;
    m.pkText = null;
    peakNum(m, -100);
    say();
  };
  peakNum(m, -100);
  say();
  return pk;
}
function peakNum(m, peak) {
  if (peak <= m.pkHold.max && m.pkText) return;
  m.pkHold.max = Math.max(m.pkHold.max, peak);
  const v = Math.round(m.pkHold.max * 10) / 10,
    t = dbText(v).replace(' dB', '');
  if (t === m.pkText) return;
  m.pkText = t;
  m.pk.textContent = t;
  m.pk.classList.toggle('hot', v >= 0); // full scale or over: red; past -6: amber (the Trim slot's logic)
  m.pk.classList.toggle('warn', v < 0 && v > -6);
}
// a meter's style is written only when it moves visibly (1/500 of its height): a still meter costs nothing
function paintMeter(m, key, v, write) {
  if (Math.abs(v - (m[key] ?? -1)) < 0.002) return;
  m[key] = v;
  write(v);
}

// Opens any time on desktop (the footer's button; the web app's only in voice): the open mixer holds the mix, so inputs,
// meters, Listen and the guitar's interface work without voice (rtc.hold)
$('mixer-btn').onclick = $('mixer-open').onclick = async () => {
  if (mixWin) {
    // already open in its window: the button closes it (a toggle, like the call bar's other buttons)
    dockMixer();
    return $('mixer').close();
  }
  rtc.audio().resume(); // inside the tap: Listen must be heard
  if (!desktop || !popMixer()) $('mixer').showModal();
  if (mixerView === 'friends') {
    mixerTab('inputs'); // kept on Friends: Inputs measures the dialog's height first (no paint between)
    mixerTab('friends');
  }
  await /** @type {any} */ (navigator.mediaDevices).ondevicechange(); // renders the mixer; a re-plugged interface the system was late with comes back
  if ($('mixer').open) await swapMic(() => rtc.hold('mixer')); // after the devices: a guitar picks its interface first
  renderMixer();
  nextMeters();
};
function popMixer() {
  mixWin = popOut($('mixer'), 'mixer', 'Mixer', () => {
    dockMixer();
    $('mixer').close();
  });
  if (mixWin) {
    $('mixer').show();
    mixWin.addEventListener('resize', fitMixer);
    mixWin.document.addEventListener('visibilitychange', nativeMeters);
  }
  return !!mixWin;
}
// pf-host's levels (20 a second, through main) only while a meter shows them: the mixer or a song open where it can be seen
// (main keeps them off until told; a reload says off again)
function nativeMeters() {
  const seen = (d) => d.open && !d.ownerDocument.hidden,
    on = seen($('mixer')) || seen($('jam-dialog'));
  // Prettier would move the JSDoc cast onto the whole assignment, and tsc then fails
  // prettier-ignore
  if (on !== /** @type {any} */ (nativeMeters).on) window.pingFloyd?.native?.call('meters', { on: /** @type {any} */ (nativeMeters).on = on }).catch(() => {});
}
nativeMeters();
document.addEventListener('visibilitychange', nativeMeters);
for (const d of ['mixer', 'jam-dialog']) $(d).addEventListener('toggle', nativeMeters); // opened or closed by any path
// The faders (--fh, the 6 dB ticks follow it) get what's left once the tallest strip (or To call) shows whole: nothing in a
// strip scrolls. Up to 320 px in the web dialog, 560 px in the mixer's own window, which the user sizes; at least 48 (a
// window shorter than POPS' minimum).
const NUM_PRIO = [0, -60, 18, 6, -12, -24, -36, -6]; // which dB numbers survive a short fader
function fitFaders(hiddenToo = false) {
  const m = $('mixer'),
    lane = $('strips'),
    h = (e) => e.getBoundingClientRect().height; // fractional: whole px (offsetHeight) left a strip 0.28 px short
  if (!m.open || (mixerView !== 'inputs' && !hiddenToo)) return; // the Inputs view measures when it shows (mixerTab)
  m.classList.add('measuring');
  m.style.setProperty('--fh', '120px');
  const cs = getComputedStyle(lane),
    room = h(lane) - (lane.offsetHeight - lane.clientHeight) - parseFloat(cs.paddingTop) - parseFloat(cs.paddingBottom);
  const strips = [...lane.querySelectorAll(':scope > .strip:not(.add)'), $('mixer-inputs').querySelector('.master')]; // To call: the same top and bottom margins
  const need = Math.max(0, ...strips.map(h)); // each whole, its fader at 120
  m.classList.remove('measuring');
  const fh = Math.max(48, Math.min(120 + room - need, m.ownerDocument.body.classList.contains('mixer-window') ? 560 : 320));
  m.style.setProperty('--fh', `${Math.floor(fh)}px`);
  const cap = parseFloat(getComputedStyle(m).getPropertyValue('--th')) || 14; // the cap's height (22 on touch)
  for (const sc of m.querySelectorAll('.fader-scale')) {
    // the dB numbers: keep each only if 12 px clear of those kept (0 first); the cap travels fh - its height over 60 dB + the top
    const step = (Math.floor(fh) - cap) / (60 + +sc.closest('.strip-body').style.getPropertyValue('--max')),
      kept = [];
    for (const s of [...sc.children].sort((a, b) => NUM_PRIO.indexOf(+a.dataset.db) - NUM_PRIO.indexOf(+b.dataset.db))) {
      const ok = kept.every((k) => Math.abs(k - +s.dataset.db) * step >= 12);
      s.classList.toggle('off', !ok);
      if (ok) kept.push(+s.dataset.db);
    }
  }
  m.style.setProperty('--sb', `${lane.offsetHeight - lane.clientHeight}px`); // its sideways scrollbar, if any
  m.style.setProperty('--mixh', `${h(m)}px`); // the dialog's height on the Friends tab (style.css): as tall as Inputs
}
const placeOpen = () => {
  const pop = $('mixer').querySelector('.strip-pop.open');
  if (pop) placePop(pop);
};
const fitMixer = () => {
  if ($('mixer').open && mixerView !== 'inputs') {
    // resized on Friends: show Inputs for one synchronous measure (no paint between), so --mixh follows the window
    const shown = $(`mixer-${mixerView}`);
    [shown.hidden, $('mixer-inputs').hidden] = [true, false];
    fitFaders(true);
    [shown.hidden, $('mixer-inputs').hidden] = [false, true];
  } else fitFaders();
  placeOpen();
};
addEventListener('resize', fitMixer);
$('strips').addEventListener('scroll', placeOpen); // the node moves between windows with its listener
function dockMixer() {
  const m = $('mixer'),
    w = mixWin;
  mixWin = null;
  dock(m, w);
} // $ finds the node in mixWin: look it up first
$('mixer-close').onclick = () => $('mixer').close();
// Its two views (owner: "a toggle to flip between the views"): Inputs, the console (strips and To call), or Friends, what you
// hear (My ears). Tabs: a click, or ← → between them; the last one kept (localStorage.mixerTab). Only the shown one draws.
const MIXER_TABS = ['inputs', 'friends'];
let mixerView = 'inputs';
function mixerTab(name, focus = false) {
  mixerView = MIXER_TABS.includes(name) ? name : 'inputs';
  localStorage.mixerTab = mixerView;
  for (const t of MIXER_TABS) {
    const tab = $(`mixer-tab-${t}`),
      on = t === mixerView;
    tab.ariaSelected = on;
    tab.tabIndex = on ? 0 : -1;
    $(`mixer-${t}`).hidden = !on;
  }
  if (focus) $(`mixer-tab-${mixerView}`).focus();
  if (mixerView === 'inputs') return fitFaders();
  popOpen = null; // a strip's settings don't stay open out of view
  $('mixer').querySelector('.strip-pop.open')?.hidePopover();
}
for (const t of MIXER_TABS) $(`mixer-tab-${t}`).onclick = () => mixerTab(t);
$('mixer-tab-inputs').parentElement.onkeydown = (e) => {
  const d = { ArrowLeft: -1, ArrowRight: 1 }[e.key];
  if (!d) return;
  e.preventDefault();
  mixerTab(MIXER_TABS[(MIXER_TABS.indexOf(mixerView) + d + MIXER_TABS.length) % MIXER_TABS.length], true);
};

$('mixer').onclose = () => {
  popOpen = null;
  shownInputs = null;
  $('mixer').querySelector('.strip-pop.open')?.hidePopover();
  meters = [];
  peakHolds = new WeakMap();
  ears = { key: null, chans: [] };
  rtc.release('mixer');
  dockMixer();
};
$('master-mute').onclick = toggleMute;

$('output-device').onchange = (e) => {
  state.outputId = localStorage.outputId = e.target.value;
  state.media.forEach(({ el }) => el && routeOutput(el));
  rtc.setOutput(state.outputId); // Listen and Solo too
  wasapiCheck(); // a Windows audio strip may now share friends' output, or no longer
};

// ---------- noise suppression
// A mic strip's settings: suppression Off / Standard / Strong, and the gate with its threshold over a live level, like
// Discord's input sensitivity. Saved on the input (localStorage.inputs); music mode keeps its own suppression choice
// (rtc.noise). Changes rebuild the mic through the queue; the threshold applies live.
function noiseSaved(i) {
  const ns = (v) => (['off', 'standard', 'strong'].includes(v) ? v : undefined);
  const db = i?.threshold == null ? NaN : Number(i.threshold);
  return {
    ns: ns(i?.ns),
    nsMusic: ns(i?.nsMusic),
    gate: i?.gate === true,
    threshold: Number.isFinite(db) ? Math.min(0, Math.max(-100, db)) : undefined,
    trim: trimOf(i?.trim) || undefined,
    pan: panOf(i?.pan) || undefined,
    agc: i?.agc === false ? false : undefined,
    eq: eqOf(i?.eq),
    recordDry: i?.recordDry === true || undefined
  }; // the input trim, pan, Auto level (on unless turned off), EQ and Record a dry copy (off unless turned on)
}
const GATE_MIN = -80; // dB at the threshold slider's left end

// On the strip (in its well) the In 1 / In 2 pick in music mode, a Noise and a Gate slot (lit when on); the slots open the
// popover with the controls and the note
function micSettings(input, i, n) {
  const key = rtc.stereo ? 'nsMusic' : 'ns';
  const pick = uiPicker(
    { ariaLabel: `Input ${n} noise suppression`, title: 'Noise suppression' },
    [
      { value: 'off', label: 'Off', desc: 'Your mic as it comes', icon: 'mic' },
      { value: 'standard', label: 'Standard', desc: 'Built in', icon: 'ear' },
      { value: 'strong', label: 'Strong', desc: 'RNNoise: removes more, ~20 ms later', icon: 'audio-lines' }
    ],
    input[key] ?? (rtc.stereo ? 'off' : 'standard')
  );
  pick.onchange = () =>
    changeInputs(() => {
      input[key] = pick.value;
    });
  const note = rtc.noiseError
    ? `Strong and the gate couldn't load here (${rtc.noiseError}), so Standard is used.`
    : `Standard is ${desktop ? "the app's" : "your browser's"} own. Strong (RNNoise) removes more, but delays you ~20 ms${rtc.stereo ? ' and can color music' : ''}. Strong and the gate send your mic through Web Audio, a little more delay. The gate sends silence while you're below its line: set it just above your level when quiet.`;
  const ns = pick.options.find((o) => o.value === pick.value).label,
    gate = el('small', { textContent: input.gate ? `${input.threshold ?? -50} dB` : 'Off' }),
    eq = el('small', { textContent: eqOn(input.eq) ? 'On' : 'Off' }),
    dry = dryToggle(input, n);
  const pop = stripPop(
    input,
    n,
    el(
      'div',
      { className: 'pop-body', oninput: dry.paint, ondblclick: dry.paint }, // an EQ band moved or reset live: the dry copy's line again
      uiRow('Noise suppression', '', pick, rtc.noiseError ? '' : note),
      ...gateControls(input, i, n, gate),
      ...(rtc.noiseError ? [el('p', { className: 'hint', textContent: note })] : []), // why Strong isn't there: on the panel
      ...eqControls(
        `Input ${n} EQ`,
        () => input.eq,
        (e) => {
          rtc.setEq(i, e);
          eq.textContent = eqOn(input.eq) ? 'On' : 'Off';
          eq.parentElement?.querySelector('.led')?.classList.toggle('on', eqOn(input.eq));
          saveInputs();
        },
        () => {
          if (rtc.direct() !== rtc.micDirect) swapMic(() => rtc.restartMic()).then(renderMixer);
        } // off flat takes a lone mic off Direct, once let go (as a trim)
      ),
      ...dry
    )
  );
  // music mode opens 2 channels: a vocal mic on an interface's In 2 would carry the guitar on In 1 too. A mono device
  // (a laptop mic) has no inputs to pick.
  const mono = rtc.part(input)?.stream?.getAudioTracks()[0]?.getSettings().channelCount === 1 && input.channel !== 1;
  return {
    pop,
    slots: [
      ...(rtc.stereo && !mono ? [channelPick(input, n, 'In 1 + 2 (stereo)')] : []),
      setSlot(
        pop,
        `Input ${n} noise suppression`,
        { ariaLabel: `Input ${n} noise: ${ns}`, title: 'Noise suppression: click for its settings' },
        pick.value !== 'off',
        'Noise',
        el('small', { textContent: ns })
      ),
      setSlot(pop, `Input ${n} noise gate`, { ariaLabel: `Input ${n} gate: ${input.gate ? 'on' : 'off'}`, title: 'Noise gate: click for its settings' }, input.gate, 'Gate', gate),
      setSlot(pop, `Input ${n} EQ high-pass`, { ariaLabel: `Input ${n} EQ: ${eqOn(input.eq) ? 'on' : 'off'}`, title: 'EQ: click for its settings' }, eqOn(input.eq), 'EQ', eq)
    ]
  };
}

// The gate's checkbox, and while on, its threshold slider over the live level (rtc.denoise); shown: the strip's Gate value
function gateControls(input, i, n, shown) {
  const gate = uiToggle({ checked: !!input.gate, ariaLabel: `Input ${n} noise gate` });
  gate.onchange = () =>
    changeInputs(() => {
      input.gate = gate.checked;
    });
  const parts = [uiRow('Noise gate', 'Silence below a level you set', gate)];
  if (input.gate) {
    const db = input.threshold ?? -50;
    const out = el('output', { value: `${db} dB`, ariaHidden: 'true' });
    const slider = el('input', {
      type: 'range',
      min: GATE_MIN,
      max: 0,
      step: 1,
      value: db,
      ariaLabel: `Input ${n} gate threshold`,
      ariaValueText: `${db} dB`,
      title: 'Below this level friends hear silence'
    });
    slider.oninput = () => {
      rtc.setThreshold(i, +slider.value);
      out.value = slider.ariaValueText = shown.textContent = `${slider.value} dB`;
      saveInputs();
    };
    const bar = el('div', { className: 'gate-level' }, el('i'), slider); // the level under the slider; its thumb marks the threshold
    const heard = rtc.part(input)?.gateLevel; // what the gate hears
    if (heard) meters.push({ el: bar, level: () => rtc.levelOf(heard), gate: slider }); // drawn by drawMeters
    parts.push(el('div', { className: 'gate' }, bar, out));
  }
  return parts;
}

// Record a dry copy (desktop: jam takes; off unless turned on): a take also keeps the strip's sound before Strong and the
// gate and the EQ, on this computer (jam.js startWeb, #477); read when a take starts, so no rebuild. None of them on: a
// line says the copy sounds the same (the browser's Standard suppression and Auto level come before both files).
// The array's paint: the line again (micSettings, as an EQ band moves)
function dryToggle(input, n) {
  if (!desktop) return Object.assign([], { paint: null });
  const on = uiToggle({ checked: input.recordDry === true, ariaLabel: `Input ${n} record a dry copy` }),
    same = el('p', { className: 'hint warn dry-same', textContent: 'Nothing is processed on this input, so the dry copy will sound the same as the take.' });
  const paint = () => (same.hidden = !on.checked || rtc.processed(input) || eqOn(input.eq));
  on.onchange = () => {
    input.recordDry = on.checked || undefined;
    saveInputs();
    renderMixer(); // the strip's DRY chip too (dryChip); its popover stays open
  };
  paint();
  return Object.assign([uiRow('Record a dry copy', 'To re-amp later', on, 'Jam takes also keep the sound before noise suppression, the gate and the EQ, on this computer.'), same], { paint });
}
// DRY on the strip face (desktop, #639): a toggle chip, lit while takes also record the strip's dry copy. A Low latency
// strip's is its rack's (pf-host: once the rack is open), a browser strip's input.recordDry (dryToggle's)
function dryChip(input, n) {
  const rack = rtc.part(input)?.native?.rack;
  if (!desktop || input.app || (input.type && !rack)) return [];
  const on = input.type ? !!rack.dry : input.recordDry === true;
  const chip = uiChip('DRY', 'green', { ariaLabel: `Input ${n} dry copy`, title: on ? 'Takes also record a dry copy, to re-amp later' : 'Record a dry copy too, to re-amp later' }, on);
  chip.onclick = () => {
    if (input.type) return rackDo(input, 'dry', { on: !on });
    input.recordDry = !on || undefined;
    saveInputs();
    renderMixer();
  };
  return [chip];
}

// The built-in EQ's controls (rtc.js eqNodes: a Low latency strip's built-in EQ's bands), a mic strip's and a jam track's:
// a high-pass, then Low, Mid (and its frequency) and High, ±12 dB; a double-click puts a band back at 0 dB. aria: their
// names' start; get(): the EQ now; set(eq): a live change; done(): let go (a slider's change, the high-pass's pick)
const EQ_HZ = [40, 50, 63, 80, 100, 125, 160, 200, 250, 315, 400, 500, 630, 800, 1000, 1250, 1600, 2000, 2500, 3150, 4000, 5000, 6300, 8000, 10000]; // the mid's third-octave steps
const hzText = (hz) => (hz >= 1000 ? `${hz / 1000} kHz` : `${hz} Hz`);
function eqControls(aria, get, set, done) {
  const now = () => eqOf(get()) ?? eqOf({});
  const edit = (patch) => set({ ...now(), ...patch });
  const slider = (label, min, max, step, value, text, set) => {
    const r = el('input', { type: 'range', className: 'slider', min, max, step, value, ariaLabel: `${aria} ${label.toLowerCase()}`, ariaValueText: text(value) }),
      out = el('output', { value: text(value), ariaHidden: 'true' });
    fillSlider(r);
    r.oninput = () => {
      set(+r.value);
      fillSlider(r);
      out.value = r.ariaValueText = text(+r.value);
    };
    r.onchange = done;
    return [r, el('label', { className: 'eq-row' }, el('span', { textContent: label }), r, out)];
  };
  const band = (key, label) => {
    const [r, row] = slider(label, -12, 12, 0.5, now()[key], trimText, (db) => edit({ [key]: db }));
    r.title = 'Double-click: 0 dB';
    r.ondblclick = () => {
      r.value = '0';
      r.oninput();
      done();
    };
    return row;
  };
  const near = EQ_HZ.reduce((a, hz, k) => (Math.abs(Math.log(hz / now().freq)) < Math.abs(Math.log(EQ_HZ[a] / now().freq)) ? k : a), 0);
  const hp = uiPicker(
    { ariaLabel: `${aria} high-pass`, title: 'Cuts rumble and handling noise below it' },
    [
      { value: '0', label: 'Off', desc: 'Everything passes', icon: 'audio-lines' },
      { value: '80', label: '80 Hz', desc: 'Rumble and handling noise', icon: 'signal' },
      { value: '120', label: '120 Hz', desc: 'More of the low end', icon: 'signal' }
    ],
    now().hp
  );
  hp.onchange = () => {
    edit({ hp: +hp.value });
    done();
  };
  return [
    uiRow('EQ high-pass', '', hp),
    band('low', 'Low'),
    band('mid', 'Mid'),
    slider(
      'Mid freq',
      0,
      EQ_HZ.length - 1,
      1,
      near,
      (k) => hzText(EQ_HZ[k]),
      (k) => edit({ freq: EQ_HZ[k] })
    )[1],
    band('high', 'High')
  ];
}

// Which input of a 2-channel device (rtc.pick): In 1, In 2, or both (stereo)
function channelPick(input, n, both) {
  const channel = el(
    'select',
    { className: 'tape', ariaLabel: `Input ${n} channel`, title: 'The input of your audio interface it is plugged into' },
    new Option('In 1', '0'),
    new Option('In 2', '1'),
    new Option(both, 'both')
  );
  channel.value = input.channel ?? 'both';
  channel.onchange = () =>
    changeInputs(() => {
      input.channel = channel.value === 'both' ? null : +channel.value;
    });
  return channel;
}

// ---------- strip settings
// Everything for an input is on its strip, like a DAW channel strip: summary slots (an LED and a value) and, in a popover
// anchored to the strip, the detailed controls, hints and errors. renderMixer re-makes it with the strip, shows the open
// one again (popOpen) and puts the focus back in it (by aria-label). Its own document: the mixer may be in its window.
let popOpen = null,
  popFrom = ''; // the input whose settings are open, and which of its openers (openerKey) opened them
const openerKey = (b) => b.ariaLabel || b.className;
const POPOVER = 'showPopover' in HTMLElement.prototype; // iOS Safari before 17 has none: stripPop opens and closes them itself
const shown = (x) => x.checkVisibility?.() ?? x.getClientRects().length > 0; // checkVisibility: Safari 17.4+
const focusables = (root) => [...root.querySelectorAll('button:not(:disabled), select:not(:disabled), input:not(:disabled), a[href], summary')].filter(shown);
function stripPop(input, n, ...body) {
  const close = el('button', { type: 'button', className: 'pop-close', textContent: '×', ariaLabel: `Close input ${n} settings` });
  const pop = el(
    'div',
    { className: 'strip-pop', popover: 'auto', role: 'dialog', ariaLabel: `Input ${n} settings` },
    el('div', { className: 'pop-head' }, el('h3', { className: 'pop-title', textContent: `Input ${n}${input.name ? `: ${input.name}` : ''}` }), close),
    ...body
  );
  pop.openers = [];
  if (!POPOVER) {
    // the same calls and toggle events as the Popover API, without the top layer or light dismiss
    pop.hidden = true;
    pop.classList.add('no-popover');
    const show = (open) => {
      if (pop.hidden !== open) return;
      if (open) pop.ownerDocument.querySelectorAll('.strip-pop.open').forEach((x) => x.hidePopover()); // one at a time, as popover=auto
      pop.hidden = !open;
      pop.ontoggle({ newState: open ? 'open' : 'closed' });
    };
    pop.showPopover = () => show(true);
    pop.hidePopover = () => show(false);
  }
  close.onclick = () => pop.hidePopover();
  pop.ontoggle = (e) => {
    if (!pop.isConnected) return; // re-made by a render, which showed the new one
    const open = e.newState === 'open',
      doc = pop.ownerDocument,
      at = doc.activeElement;
    pop.openers.forEach((b) => {
      b.ariaExpanded = open;
    });
    pop.classList.toggle('open', open);
    if (open) {
      popOpen = input;
      placePop(pop);
      if (!pop.contains(at)) (pop.querySelector(`[aria-label="${CSS.escape(pop.want ?? '')}"]`) ?? focusables(pop).find((x) => x !== close) ?? close).focus();
    } else {
      if (popOpen === input) popOpen = null;
      if (!at || at === doc.body || pop.contains(at)) pop.openers.find((b) => shown(b))?.focus(); // back where it opened from
    }
  };
  pop.onkeydown = (e) => {
    // Tab stays inside (Escape closes: the popover's own)
    if (e.key === 'Escape' && !POPOVER) {
      e.preventDefault();
      e.stopPropagation();
      pop.hidePopover();
    } // not the dialog's cancel
    if (e.key !== 'Tab') return;
    const f = focusables(pop),
      at = pop.ownerDocument.activeElement;
    if (e.shiftKey ? at === f[0] : at === f.at(-1)) {
      e.preventDefault();
      (e.shiftKey ? f.at(-1) : f[0]).focus();
    }
  };
  return pop;
}
// under its opener, from the strip's left edge, inside the window (above the opener when there's no room below)
function placePop(pop) {
  const w = pop.ownerDocument.defaultView,
    strip = pop.closest('.strip');
  const r = ([pop.from, ...pop.openers].find((b) => b?.isConnected && shown(b)) ?? strip).getBoundingClientRect();
  const h = pop.offsetHeight,
    below = r.bottom + 4,
    above = r.top - 4 - h,
    room = w.innerHeight - 8;
  Object.assign(pop.style, {
    left: `${Math.max(8, Math.min(strip.getBoundingClientRect().left, w.innerWidth - pop.offsetWidth - 8))}px`,
    top: `${Math.max(8, below + h <= room || above < 8 ? Math.min(below, room - h) : above)}px`
  });
}
// a button that opens the strip's settings (focus: the aria-label of the control to land on)
function popOpener(pop, focus, b) {
  b.popoverTargetElement = pop;
  b.ariaHasPopup = 'dialog';
  b.ariaExpanded = 'false';
  b.addEventListener('click', () => {
    Object.assign(pop, { want: focus, from: b });
    popFrom = openerKey(b);
  });
  if (!POPOVER) b.addEventListener('click', () => (pop.hidden ? pop.showPopover() : pop.hidePopover()));
  pop.openers.push(b);
  return b;
}
// a slot on the strip: an LED (lit: on), its name and value
const setSlot = (pop, focus, props, lit, name, value) =>
  popOpener(pop, focus, el('button', { type: 'button', className: 'set-slot', ...props }, el('i', { className: `led${lit ? ' on' : ''}` }), el('span', { textContent: name }), value ?? ''));

// ---------- input trim
// Every strip but an app's: a Trim slot first in its well (its LED lit while trimmed, amber while the trimmed input peaks
// past −6 dBFS, red while the converter clips: ≥ −0.1 dBFS before the trim), opening the popover's trim slider over the
// live input meter (green, amber past −6 dBFS, red on a clip) and a mic's Auto level (the browser's own gain control:
// voice mode only, so it never rides music). While the interface clips, the slot says Clipping and its popover what to turn down.
const CLIP_SAY = "Your interface's input is clipping before the app: turn its gain knob down (or the mic level in your computer's sound settings).";
const trimText = (db) => (db ? `${db > 0 ? '+' : '−'}${Math.abs(db)} dB` : '0 dB');
function trimSettings(input, i, n, set) {
  const db = trimOf(input.trim),
    value = el('small', { textContent: trimText(db) });
  const slot = setSlot(set.pop, `Input ${n} trim`, { ariaLabel: `Input ${n} trim: ${trimText(db)}`, title: "Trim: the input's level, before everything else" }, !!db, 'Trim', value);
  const out = el('output', { className: 'ui-pill', value: trimText(db), ariaHidden: 'true' });
  const slider = el('input', {
    type: 'range',
    min: -24,
    max: 24,
    step: 0.5,
    value: db,
    ariaLabel: `Input ${n} trim`,
    ariaValueText: trimText(db),
    title: `Up for a quiet input, down for a hot one. Double-click: 0 dB${rtc.direct() ? '. Any trim takes this mic off Direct (a little delay).' : ''}`
  });
  slider.oninput = () => {
    rtc.setTrim(i, +slider.value);
    out.value = slider.ariaValueText = trimText(trimOf(slider.value));
    if (clipLine.hidden) value.textContent = out.value;
    slot.querySelector('.led').classList.toggle('on', !!trimOf(slider.value));
    saveInputs();
  };
  const clipLine = el('p', { className: 'strip-error', hidden: true, textContent: CLIP_SAY }); // in the popover, over the trim
  slider.onchange = () => {
    if (rtc.direct() !== rtc.micDirect) swapMic(() => rtc.restartMic()).then(renderMixer);
  }; // a lone mic off or back onto the direct path: once let go
  slider.ondblclick = () => {
    slider.value = 0;
    slider.oninput();
    slider.onchange();
  };
  const bar = el('div', { className: 'gate-level trim-level' }, el('i'), el('b'), slider); // the input meter under the slider
  const agc = !input.type && uiToggle({ checked: !rtc.stereo && input.agc !== false, disabled: rtc.stereo, ariaLabel: `Input ${n} auto level` });
  if (agc)
    agc.onchange = () =>
      changeInputs(() => {
        input.agc = agc.checked ? undefined : false;
      });
  const body = el(
    'div',
    { className: 'pop-body' },
    clipLine,
    el('div', { className: 'gate' }, bar, out),
    ...(agc ? [uiRow('Auto level', rtc.stereo ? 'Off in music mode: it would ride your playing' : 'Evens out how loud you talk, slowly', agc)] : [])
  );
  set.pop.insertBefore(body, set.pop.children[1]); // first, under its title
  set.slots.unshift(slot);
  const cover = bar.querySelector('b'),
    painted = {};
  meters.push({
    draw: (now) => {
      const part = rtc.part(input),
        l = part?.inLevel?.();
      if (!l) return;
      if (l.raw >= -0.1) {
        part.clipAt = now;
        if (now - clipSaid > 5000) {
          announce(CLIP_SAY);
          clipSaid = now;
        }
      }
      if (l.peak > -6) part.hotAt = now;
      const clip = now - (part.clipAt ?? -1e9) < 5000,
        hot = !clip && now - (part.hotAt ?? -1e9) < 1000;
      slot.classList.toggle('err', clip);
      slot.classList.toggle('warn', hot);
      if (clip === clipLine.hidden) {
        clipLine.hidden = !clip;
        value.textContent = clip ? 'Clipping' : trimText(trimOf(input.trim));
      } // the slot says it; its popover says what to do
      bar.classList.toggle('clip', clip);
      bar.classList.toggle('open', !clip && !hot); // green while it has headroom
      paintMeter(painted, 'drawn', Math.min(1, Math.max(0, (l.peak + 60) / 60)), (v) => {
        cover.style.transform = `scaleX(${1 - v})`;
      });
    }
  });
}

// Protect's gain reduction beside the master meter: the most of either bus's in the last 50 ms, 0 to 12 dB down
const grBar = {
  draw: () => {
    const gr = Math.min(0, ...[rtc.bus, rtc.gbus].map((b) => b?.gr ?? 0));
    paintMeter(grBar, 'drawn', Math.min(1, -gr / 12), (v) => {
      $('master-gr').querySelector('i').style.transform = `scaleY(${v})`;
    });
  }
};

mixerTab(localStorage.mixerTab); // the last view (after popOpen's declaration: it may clear it)
