// #772's fader spec (wave 2 (a), run by web-e2e.js's spec group): on B, a computer 1100, 1440 and 1800 px wide, every fader
// on every surface is one of fader.js's three sizes to 0.5 px (the audit's numbers below, fader.css's tokens), a row with
// its pill is 168 px, and every volume reads in dB (from −∞ at −60). Surfaces: the mixer's Inputs (two inputs, a gate on)
// and a strip's panel (Trim, Gate, EQ); its Friends view and a friend's volume popover (the roster says both are in
// Lounge: no call is made); the member menu and someone in voice's (both 168 px rows in %); the soundboard; a made-up song's track head, a clip's Gain and Fades and a
// track's EQ (the soundboard opened on its board, so no MyInstants request). With SHOTS: each at 1440, dark and light. B is left as found (1280 × 800, its theme, nothing open).
const SPEC = { 'fader-strip': [30, 240], 'fader-row': [120, 16], 'fader-compact': [80, 16] };
const ROW = 168;

// page side: window.specFaders(where, root) → ['where: label: what is off'] (and window.specCount, faders measured)
const MEASURE = `const SPEC = ${JSON.stringify(SPEC)}; window.specCount = 0;
window.specFaders = (where, root) => [...(root?.querySelectorAll('input[type=range]') ?? [])].filter((e) => e.checkVisibility()).map((e) => {
  window.specCount++;
  const b = e.getBoundingClientRect(), kind = Object.keys(SPEC).find((k) => e.classList.contains(k)), menu = !kind && !!e.closest('.jam-menu-vol'); // an S track's ⋯ Pan: its size only
  const [w, h] = SPEC[kind ?? (menu ? 'fader-row' : '')] ?? [0, 0], box = kind === 'fader-row' ? e.closest('.fader-box')?.getBoundingClientRect().width : ${ROW};
  const vol = !menu && !e.closest('.menu-fader') && /volume|level$/i.test(e.ariaLabel ?? ''); // a person's volume in a menu: in %
  const bad = [!w && 'not a uiFader', w && (Math.abs(b.width - w) > 0.5 || Math.abs(b.height - h) > 0.5) && b.width.toFixed(1) + ' × ' + b.height.toFixed(1) + ', not ' + w + ' × ' + h,
    Math.abs((box ?? 0) - ${ROW}) > 0.5 && 'its row ' + box + ' px', vol && !(+e.min === -60 && /dB$|−∞/.test(e.ariaValueText ?? '')) && 'not in dB (' + e.min + ', ' + e.ariaValueText + ')'].filter(Boolean);
  return bad.length ? where + ': ' + e.ariaLabel + ': ' + bad.join(', ') : null;
}).filter(Boolean);`;

// each surface: open (page code; returns nothing), measure (page code returning specFaders' list), close
const SURFACES = [
  [
    'mixer',
    `window.specWas = rtc.inputs[0].gate; $('mixer-btn').click(); await wait(600); mixerTab('inputs');
    await changeInputs(() => { rtc.inputs[0].gate = true; rtc.inputs.push({ id: '', gain: 1, muted: false }); }); await wait(600);`,
    `return specFaders('mixer Inputs', $('strips'))`,
    ''
  ],
  [
    'strip-panel',
    `$('strips').querySelector('[aria-label^="Input 1 trim"]').click(); await wait(300);`,
    `return specFaders('strip panel', $('mixer').querySelector('.strip-pop.open'))`,
    `$('mixer').querySelector('.strip-pop.open')?.hidePopover(); await changeInputs(() => { rtc.inputs.splice(1); rtc.inputs[0].gate = specWas; }); $('mixer').close();`
  ],
  [
    'friends',
    `const ann = state.members.find((m) => m.id !== state.me), me = state.members.find((m) => m.id === state.me);
    window.specVoice = [state.voice, ann.voice, me.voice]; state.voice = ann.voice = me.voice = 'lounge';
    mixerTab('friends'); $('mixer-btn').click(); await wait(600);`,
    `return specFaders('mixer Friends', $('ears-list'))`,
    `$('mixer').close(); mixerTab('inputs');`
  ],
  [
    'volume-popover',
    `openEars(state.members.find((m) => m.id !== state.me).id, document.querySelector('.members li[data-id]')); await wait(300);`,
    `return specFaders('volume popover', $('ears-pop'))`,
    `$('ears-pop').close(); const ann = state.members.find((m) => m.id !== state.me), me = state.members.find((m) => m.id === state.me);
    [state.voice, ann.voice, me.voice] = specVoice;`
  ],
  [
    'member-menu',
    `const ann = [...document.querySelectorAll('.members li[data-id]')].find((li) => li.dataset.id !== state.me).querySelector('.row-btn');
    ann.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 40, clientY: 120 })); await wait(300);`,
    `return specFaders('member menu', document.querySelector('.jam-menu[role="menu"]'))`,
    `document.activeElement.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));`
  ],
  [
    'voice-menu',
    `const ann = [...document.querySelectorAll('.members li[data-id]')].find((li) => li.dataset.id !== state.me).querySelector('.row-btn');
    openMenu(ann, personItems(ann.closest('li').dataset.id, true), { x: 40, y: 120 }, false); await wait(300);`,
    `return specFaders('voice menu', document.querySelector('.jam-menu[role="menu"]'))`,
    `document.querySelector('.jam-menu[role="menu"]').hidePopover();`
  ],
  ['soundboard', `$('sound-dialog').showModal(); $('sound-tab-board').click(); await wait(300);`, `return specFaders('soundboard', $('sound-dialog'))`, `$('sound-dialog').close();`],
  [
    'jam-head',
    `const R = 48000, bar = R * 2; jam.peaks.set('specb', new Float32Array(801).fill(0.4));
    window.specSong = { id: 'spec', name: 'Spec', bpm: 120, beats: 4, by: 'bob', ts: 0, changed: 1, next: 9, tracks: [
      { id: 't1', name: 'Bass', by: 'ann', gain: 0.5, pan: 0, stereo: true, mute: false, color: 6, clips: [{ id: 1, blob: 'specb', ext: 'wav', by: 'ann', size: 1, ts: 0, start: 0, in: 0, length: bar * 2 }] },
      { id: 't2', name: 'Drums', by: 'bob', gain: 1.5, pan: 0, stereo: true, mute: false, color: 0, clips: [] }] };
    openSong('spec', specSong); await wait(600);`,
    `return specFaders('jam track head', $('jam-rows'))`,
    ''
  ],
  [
    'clip-gain',
    `const t = specSong.tracks[0]; openEdit($('jam-rows').querySelector('[data-f="clip-1"]') ?? $('jam-rows'), t, t.clips[0], 'gain'); await wait(300);`,
    `return specFaders('clip Gain and Fades', document.querySelector('.jam-edit:popover-open'))`,
    `document.querySelector('.jam-edit:popover-open')?.hidePopover();`
  ],
  [
    'track-eq',
    `openEq($('jam-rows').querySelector('.jam-head-cell'), specSong.tracks[0]); await wait(300);`,
    `return specFaders('track EQ', document.querySelector('.jam-edit:popover-open'))`,
    `document.querySelector('.jam-edit:popover-open')?.hidePopover(); closeSong(); jam.peaks.delete('specb'); delete window.specSong;`
  ]
];

module.exports = async ({ B, check, shot, sleep, SHOTS }) => {
  const bad = [],
    counts = {};
  await B.run(MEASURE);
  for (const w of [1100, 1440, 1800]) {
    await B.cdp('Emulation.setDeviceMetricsOverride', { width: w, height: 900, deviceScaleFactor: 1, mobile: false });
    await sleep(300);
    for (const [name, open, measure, close] of SURFACES) {
      await B.run(open);
      await sleep(200);
      if (SHOTS && w === 1440) {
        const was = await B.run(`return [document.documentElement.dataset.theme, document.documentElement.dataset.scheme]`);
        for (const theme of ['dark', 'light']) {
          await B.run(`document.documentElement.dataset.theme = document.documentElement.dataset.scheme = '${theme}'`);
          await sleep(150);
          await shot(B, `spec-faders-${name}-${theme}.png`);
        }
        await B.run(`const [t, s] = ${JSON.stringify(was)}; const d = document.documentElement.dataset; if (t) d.theme = t; else delete d.theme; if (s) d.scheme = s; else delete d.scheme;`);
      }
      await B.run(`window.specCount = 0`);
      bad.push(...(await B.run(measure)).map((x) => `${w}: ${x}`));
      counts[name] = Math.max(counts[name] ?? 0, await B.run('return specCount'));
      await B.run(close);
    }
  }
  await B.run(`delete window.specFaders; delete window.specCount; delete window.specWas; delete window.specVoice`);
  await B.cdp('Emulation.setDeviceMetricsOverride', { width: 1280, height: 800, deviceScaleFactor: 1, mobile: false });
  // every surface showed its faders: 2 strips and the panel's trim, gate and 4 EQ; a friend's voice; 2 heads, a clip's 3, an EQ's 4
  const want = { mixer: 2, 'strip-panel': 6, friends: 1, 'volume-popover': 1, 'member-menu': 1, 'voice-menu': 1, soundboard: 1, 'jam-head': 2, 'clip-gain': 3, 'track-eq': 4 };
  const missing = Object.entries(want).filter(([k, n]) => (counts[k] ?? 0) < n);
  check(
    'fader spec (#772): every fader on every surface at 1100, 1440 and 1800 px is a uiFader of its size (strip 30 × 240, row 120 × 16 in a 168 px row, compact 80 × 16), every volume in dB',
    !bad.length && !missing.length,
    JSON.stringify({ bad, missing, counts })
  );
};
