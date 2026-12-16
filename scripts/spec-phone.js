// #785 (m1)'s phone check, run by web-e2e.js's spec group on A (a touch phone): the sheets keep clear of the status bar and
// the notch (What's new and Sign in under an iPhone 15's 59 px top inset; the bottom sheets and the call's ⋯ More beside a
// 59 px side notch on its side), and at 375 and 390 px every control the audit found under 44 px takes a finger: each is
// tapped with real touch events (CDP Input.dispatchTouchEvent) 21 px left, right, above and below its middle, and the tap
// must land on it (or its label). Shots at 375, 390, 430, 820 and 1180 px, dark and light. Leaves A as it found it.
module.exports = async ({ A, check, shot }) => {
  const size = (width, height) => A.cdp('Emulation.setDeviceMetricsOverride', { width, height, deviceScaleFactor: 2, mobile: true });
  const insets = (top, bottom, side) => A.cdp('Emulation.setSafeAreaInsetsOverride', { insets: { top, bottom, left: side, right: side } });
  const touch = (type, x, y) => A.cdp('Input.dispatchTouchEvent', { type, touchPoints: type === 'touchEnd' ? [] : [{ x, y }] });
  const SHUT = `document.querySelectorAll(':popover-open').forEach((p) => p.hidePopover()); document.querySelectorAll('dialog[open]').forEach((d) => d.close()); openDrawer(false); await wait(300);`;
  const theme = (th) => A.run(`document.documentElement.dataset.theme = document.documentElement.dataset.scheme = '${th}'`);
  if ((await insets(0, 0, 0)).error) return console.log('info  spec-phone: this Chrome has no Emulation.setSafeAreaInsetsOverride, not checked');
  const was = await A.run(`return { pill: $('whats-new-pill').hidden, tab: document.body.dataset.tab }`);

  // the shots: What's new open (a sheet on a phone, a card on a tablet) at each width, dark and light; an iPhone's insets upright
  const SIZES = [
    [375, 667, 20, 0],
    [390, 844, 59, 34],
    [430, 932, 59, 34],
    [820, 1180, 24, 20],
    [1180, 820, 24, 20]
  ];
  for (const [w, h, top, bottom] of SIZES) {
    await size(w, h);
    await insets(top, bottom, 0);
    await A.run(`$('whats-new-open').click(); for (let i = 0; i < 30 && !$('whats-new').open; i++) await wait(100);`);
    for (const th of ['dark', 'light']) {
      await theme(th);
      await shot(A, `spec-phone-whats-new-${w}-${th}.png`);
    }
    await A.run(SHUT);
  }
  await A.run(`applyTheme()`);

  // What's new and Sign in (a long one: its email form) upright on an iPhone 15: below the status bar
  await size(390, 844);
  await insets(59, 34, 0);
  const tops = await A.run(`const r = {};
    $('whats-new-open').click(); for (let i = 0; i < 30 && !$('whats-new').open; i++) await wait(100); await wait(300);
    r.whatsNew = Math.round($('whats-new').getBoundingClientRect().top); r.whatsNewX = Math.round($('whats-new').querySelector('.dialog-x').getBoundingClientRect().top); $('whats-new').close();
    openAccount(); await wait(300); r.signIn = Math.round($('account-dialog').getBoundingClientRect().top); $('account-dialog').close(); await wait(200); return r`);
  check("phone sheets (#785): What's new and Sign in open below an iPhone's 59 px status bar, their × too", tops.whatsNew >= 59 && tops.whatsNewX >= 59 && tops.signIn >= 59, JSON.stringify(tops));

  // on its side (iPhone 15: 59 px each side): the bell's bottom sheet and the call's ⋯ More keep their rows clear of the notch
  await size(844, 390);
  await insets(0, 21, 59);
  const side =
    await A.run(`const r = {}, clear = (m) => [...m.querySelectorAll('button')].filter((b) => b.checkVisibility()).every((b) => { const x = b.getBoundingClientRect(); return x.left >= 59 && x.right <= innerWidth - 59; });
    document.querySelector('.tabs [data-tab="chat"]').click(); await wait(200); $('notify-btn').click(); await wait(300);
    const m = document.querySelector('.jam-menu[role="menu"]:popover-open'); r.sheet = !!m && m.classList.contains('sheet') && clear(m); m?.hidePopover();
    const more = $('call-more'); more.querySelectorAll('button').forEach((b) => (b.style.display = 'flex')); more.showPopover(); await wait(300);
    r.more = clear(more); more.hidePopover(); more.querySelectorAll('button').forEach((b) => (b.style.display = '')); return r`);
  for (const th of ['dark', 'light']) {
    await theme(th);
    await A.run(`$('notify-btn').click(); await wait(300)`);
    await shot(A, `spec-phone-landscape-sheet-${th}.png`);
    await A.run(SHUT);
  }
  await A.run(`applyTheme()`);
  check("phone on its side (#785): the bell's bottom sheet and the call's ⋯ More keep their rows clear of a 59 px side notch", side.sheet && side.more, JSON.stringify(side));
  await insets(0, 0, 0);

  // real taps: a touchstart listener notes where each lands (and cancels it: no click, nothing opens or toggles)
  const SCREENS = [
    // a reaction on a message, What's new's pill and × (an author's name is inline text: 30 px, off the message's lines)
    [
      'chat',
      `document.querySelector('.tabs [data-tab="chat"]').click(); $('whats-new-pill').hidden = false; const li = [...$('messages').querySelectorAll('li[data-id]')].at(-1);
       li.querySelector('.reactions')?.remove(); li.querySelector('.msg-body, p').after(el('div', { className: 'reactions' }, el('button', { type: 'button', className: 'reaction', textContent: '👍 1' })));`,
      `#messages .reaction, #whats-new-pill button`
    ],
    ['people', `document.querySelector('.tabs [data-tab="people"]').click()`, `.members summary`],
    ['status', `openStatus()`, `#status-dialog button`],
    ['profile', `openProfile()`, `#profile-colors .swatch`],
    [
      'room settings',
      `$('settings-btn').click(); await null; const d = document.querySelector('.set-2p[open]'); d.classList.add('paged'); d.querySelectorAll('.set-section').forEach((s) => s.classList.add('shown'))`,
      `input.ui-switch, .mw-tile, .mw-row button`
    ],
    [
      'mentions',
      `$('mentions-btn').click(); await wait(300); $('search-results').replaceChildren(el('li', {}, el('button', { type: 'button', className: 'link search-go', textContent: '# general · bob · 5:29 PM' }), el('p', { textContent: '@ann look' })))`,
      `.search-go`
    ]
  ];
  const misses = {};
  await A.run(`window.specHits = []; window.specTap = (e) => { specHits.push(e.target); e.preventDefault(); }; addEventListener('touchstart', specTap, { capture: true, passive: false })`);
  try {
    for (const [w, h] of [
      [375, 667],
      [390, 844]
    ]) {
      await size(w, h);
      for (const [name, go, sel] of SCREENS) {
        const n = await A.run(
          `${go}; await wait(400); window.specEls = [...document.querySelectorAll('${sel}')].filter((e) => e.checkVisibility({ visibilityProperty: true, opacityProperty: true })); return specEls.length`
        );
        const bad = [];
        for (let i = 0; i < n; i++) {
          const pts = await A.run(`const e = specEls[${i}]; e.scrollIntoView({ block: 'center' }); await wait(50);
          const r = e.getBoundingClientRect(), x = r.left + r.width / 2, y = r.top + r.height / 2; specHits.length = 0; return [[x - 21, y], [x + 21, y], [x, y - 21], [x, y + 21]]`);
          for (const [x, y] of pts) {
            await touch('touchStart', x, y);
            await touch('touchEnd');
          }
          const miss = await A.run(`const e = specEls[${i}], r = e.getBoundingClientRect(), off = specHits.find((t) => ![e, ...(e.labels ?? [])].some((b) => b.contains(t)));
          return specHits.length === 4 && !off ? '' : (e.id || e.className || e.tagName) + ' ' + Math.round(r.width) + 'x' + Math.round(r.height) + ' (' + (off ? off.id || off.className || off.tagName : specHits.length + ' taps') + ')'`);
          if (miss) bad.push(miss);
        }
        if (!n) bad.push('none found');
        if (bad.length) misses[`${name} ${w}`] = [...new Set(bad)];
        await A.run(SHUT);
      }
    }
  } finally {
    // a throw mustn't leave A's touches cancelled for the groups after this one
    await A.run(`removeEventListener('touchstart', specTap, { capture: true }); $('whats-new-pill').hidden = ${was.pill}; [...$('messages').querySelectorAll('li[data-id]')].at(-1).querySelector('.reactions')?.remove();
    document.querySelector('.tabs [data-tab="${was.tab ?? 'chat'}"]')?.click()`);
    await size(390, 844);
  }
  check(
    "phone targets (#785): at 375 and 390 px a real tap 21 px off the middle still lands on a reaction, What's new's pill and ×, People's group headings, the status's emoji and clear, the profile's colours, Room settings' switches and magic words, and Mentions' Go to message",
    !Object.keys(misses).length,
    JSON.stringify(misses)
  );
};
