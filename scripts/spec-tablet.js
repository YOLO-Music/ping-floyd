// #785 (m4)'s tablet check, run by web-e2e.js's spec group on A as an iPad (820 x 1180 upright and 1180 x 820 on its side,
// touch, mobile): the computer's layout, but every control takes a finger on the main screen and in User and Room
// settings, Status and Scheduled jams (a real tap, CDP Input.dispatchTouchEvent, 20 px left, right, above and below its
// middle lands on it or its label; text fields count by their size; the message box under 900 px is #587's); every text
// field is 16 px or more (iPad Safari zooms in on less); the message box stays above an iPad keyboard (the visual
// viewport shrunk to 708, as Safari does: typing-open and chat-send.ts fitKeyboard); and the song's hover-only controls
// (a track's EQ and stereo, a take's ×) show without a hover. Shots at 375, 390, 430, 820 and 1180 px, dark and light.
// Leaves A as it found it (a 390 px phone).
module.exports = async ({ A, check, shot }) => {
  const size = (width, height) => A.cdp('Emulation.setDeviceMetricsOverride', { width, height, deviceScaleFactor: 2, mobile: true });
  const touch = (type, x, y) => A.cdp('Input.dispatchTouchEvent', { type, touchPoints: type === 'touchEnd' ? [] : [{ x, y }] });
  const SHUT = `document.querySelectorAll(':popover-open').forEach((p) => p.hidePopover()); document.querySelectorAll('dialog[open]').forEach((d) => d.close()); await wait(300);`;
  const theme = (th) => A.run(`document.documentElement.dataset.theme = document.documentElement.dataset.scheme = '${th}'`);
  const pages = (b) =>
    `$('${b}').click(); await null; const d = document.querySelector('.set-2p[open]'); d.classList.add('paged'); d.querySelectorAll('.set-section').forEach((s) => s.classList.add('shown'))`;
  const SCREENS = [
    ['main', ``, `body > .app`],
    ['user settings', pages('me-settings'), `.set-2p[open]`],
    ['room settings', pages('settings-btn'), `.set-2p[open]`],
    ['status', `openStatus()`, `#status-dialog`],
    ['scheduled jams', `$('events-btn').click()`, `#events-dialog`]
  ];
  const CONTROLS = `button, input[type=checkbox], input[type=radio], select, summary, [role=tab], [role=button]`; // text fields: their size below
  const FIELDS = `input:not([type=hidden], [type=checkbox], [type=radio], [type=range], [type=color], [type=file]), select, textarea`;
  const misses = {},
    small = {};
  for (const th of ['dark', 'light']) {
    for (const [w, h] of [
      [375, 667],
      [390, 844],
      [430, 932],
      [820, 1180],
      [1180, 820]
    ]) {
      await size(w, h);
      await theme(th);
      await A.run(`await wait(200)`);
      await shot(A, `spec-tablet-${w}-${th}.png`);
    }
  }
  await A.run(`applyTheme()`);
  await A.run(`window.specHits = []; window.specTap = (e) => { specHits.push(e.target); e.preventDefault(); }; addEventListener('touchstart', specTap, { capture: true, passive: false })`);
  try {
    for (const [w, h] of [
      [820, 1180],
      [1180, 820]
    ]) {
      await size(w, h);
      for (const [name, go, root] of SCREENS) {
        const n = await A.run(`${go}; await wait(400); const top = document.querySelector('${root}');
          window.specEls = top ? [...top.querySelectorAll('${CONTROLS}')].filter((e) => !e.closest('#messages, [inert], .rich-mirror') && !(innerWidth < 900 && e.closest('.composer')) && !e.disabled && e.checkVisibility({ visibilityProperty: true, opacityProperty: true }) && e.getBoundingClientRect().width) : [];
          return specEls.length`);
        const bad = [];
        for (let i = 0; i < n; i++) {
          const pts = await A.run(`const e = specEls[${i}]; e.scrollIntoView({ block: 'center', inline: 'nearest', behavior: 'instant' }); await wait(30);
            const r = e.getBoundingClientRect(), x = Math.round(r.left + r.width / 2), y = Math.round(r.top + r.height / 2); specHits.length = 0; // 20 px: a scrolled list (Settings at 1180) hit-tests a pixel off its rects
            return r.top < 0 || r.bottom > innerHeight ? [] : [[x - 20, y], [x + 20, y], [x, y - 20], [x, y + 20]].map(([a, b]) => [Math.min(innerWidth - 1, Math.max(0, a)), Math.min(innerHeight - 1, Math.max(0, b))])`);
          for (const [x, y] of pts) {
            await touch('touchStart', x, y);
            await touch('touchEnd');
          }
          const miss =
            await A.run(`const e = specEls[${i}], r = e.getBoundingClientRect(), offs = specHits.map((t, k) => ([e, ...(e.labels ?? []), e.closest('label, summary')].some((b) => b?.contains(t)) ? -1 : k)).filter((k) => k >= 0), off = specHits[offs[0]];
            return specHits.length === ${pts.length} && !off ? '' : (e.id || e.className || e.tagName) + ' ' + Math.round(r.width) + 'x' + Math.round(r.height) + ' (' + (off ? (off.id || off.className || off.tagName) + ' at ' + offs + (e.tagName === 'BUTTON' && !e.id ? ' ' + e.textContent.trim() + ' ' + Math.round(r.top) + '/' + off.textContent?.trim() + ' ' + Math.round(off.getBoundingClientRect().top) : '') : specHits.length + ' taps') + ')'`);
          if (miss) bad.push(miss);
        }
        if (bad.length) misses[`${name} ${w}`] = [...new Set(bad)];
        const fs = await A.run(
          `const top = document.querySelector('${root}'); return top ? [...top.querySelectorAll('${FIELDS}')].filter((e) => e.checkVisibility()).filter((e) => parseFloat(getComputedStyle(e).fontSize) < 16).map((e) => (e.id || e.className || e.tagName) + ' ' + getComputedStyle(e).fontSize) : []`
        );
        if (fs.length) small[`${name} ${w}`] = fs;
        await A.run(SHUT);
      }
    }
  } finally {
    await A.run(`removeEventListener('touchstart', specTap, { capture: true })`);
  }
  check(
    '#785 tablet targets: on an iPad (820 and 1180 px, touch) a real tap 20 px off the middle lands on every control of the main screen, User and Room settings, Status and Scheduled jams',
    !Object.keys(misses).length,
    JSON.stringify(misses)
  );
  check('#785 tablet fields: on an iPad every text field there is 16 px or more (iPad Safari zooms in on less)', !Object.keys(small).length, JSON.stringify(small));

  // the keyboard: Safari shrinks only the visual viewport (to 708 upright); the message box stays above it
  await size(820, 1180);
  const kb = await A.run(`const vv = visualViewport; Object.defineProperty(vv, 'height', { get: () => 708, configurable: true });
    $('chat-input').focus(); vv.dispatchEvent(new Event('resize')); await wait(300);
    const r = { typing: document.body.classList.contains('typing-open'), bottom: Math.round($('chat-form').getBoundingClientRect().bottom) };
    $('chat-input').blur(); delete vv.height; vv.dispatchEvent(new Event('resize')); await wait(200); r.after = $('app').style.height; return r`);
  check(
    '#785 tablet keyboard: on an iPad the message box stays above the keyboard (typing-open, the app the visible 708 px), and back after',
    kb.typing && kb.bottom <= 708 && kb.after === '',
    JSON.stringify(kb)
  );

  // the song's hover-only controls: shown on a touch screen (no hover there)
  const jamHover =
    await A.run(`const cell = document.body.appendChild(el('div', { className: 'jam-head-cell' }, el('div', { className: 'jam-more' }))), take = document.body.appendChild(el('div', { className: 'jam-take' }, el('span', { className: 'jam-take-del' })));
    const r = { more: getComputedStyle(cell.firstChild).opacity, del: getComputedStyle(take.firstChild).opacity }; cell.remove(); take.remove(); return r`);
  check("#785 tablet song: a track's EQ and stereo/mono and a take's × show without a hover on a touch screen", jamHover.more === '1' && jamHover.del === '1', JSON.stringify(jamHover));
  // fields with their own size (the song's notes and tempo) are 16 px too; the settings' switches keep their 40 x 24 look
  const own = await A.run(`const f = [['jam-notes', 'textarea'], ['jam-note-pop', 'textarea'], ['jam-lcd', 'input']].map(([c, t]) => document.body.appendChild(el('div', { className: c }, el(t))));
    const r = { fields: f.map((d) => getComputedStyle(d.firstChild).fontSize), dnd: getComputedStyle(document.querySelector('.us-dnd')).height }; f.forEach((d) => d.remove()); return r`);
  check(
    "#785 tablet: the song's notes and tempo are 16 px on a touch screen, and the settings' switches keep their 24 px look",
    own.fields.every((x) => x === '16px') && own.dnd === '24px',
    JSON.stringify(own)
  );
  await size(390, 844);
};
