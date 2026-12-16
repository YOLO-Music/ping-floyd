// #772 (i)'s spec check, run by web-e2e.js's spec group (bob made an admin for it): Settings. On B (1280 px): User and Room
// settings fill the window; their section list is grouped (User settings, App settings, the room's name, People), each item
// shows its section alone, a room item opens Room settings at its section (and back); the keyboard: ↑ from the first item
// to the search, typing finds settings in both dialogs, ↓ and Enter take one (its section shows, its control focused),
// Escape clears the search and only then closes. The bell's Notification settings is a deep link to Notifications. On A
// (390 px): the list first, an item opens its page, Back returns to the list; the deep link opens the page. In both no
// native <select> or file input shows; the audio quality picker sets the select its code reads. Dark and light shots.
// Leaves A and B as they were (bob not an admin and without its admin key, dialogs closed, Dark).
module.exports = async ({ A, B, check, shot, waitFor }) => {
  const HELP = `const nav = (d) => [...$(d).querySelectorAll('.set-items button')], go = (d, id) => $(d).querySelector('.set-items [data-for="' + id + '"]').click();
    const shown = (d) => [...$(d).querySelectorAll('.set-section')].filter((s) => s.checkVisibility()).map((s) => s.getAttribute('aria-labelledby'));
    const native = (d) => [...$(d).querySelectorAll('select, input[type="file"]')].filter((x) => x.checkVisibility()).map((x) => x.id);
    const find = (d, q) => { const b = $(d).querySelector('.set-search'); b.value = q; b.dispatchEvent(new Event('input')); return nav(d); };
    const bellItem = () => { $('notify-btn').dispatchEvent(new PointerEvent('pointerdown', { bubbles: true })); $('notify-btn').click(); return [...document.querySelectorAll('.jam-menu[role="menu"] button')].find((b) => b.textContent === 'Notification settings'); };
    const shut = () => { document.querySelector('.jam-menu:popover-open')?.hidePopover(); document.querySelectorAll('dialog[open]').forEach((d) => d.close()); };`;
  const theme = (t, x) => t.run(`document.documentElement.dataset.theme = document.documentElement.dataset.scheme = '${x}'`);
  const press = async (T, key, code, vk, text) => {
    for (const type of ['keyDown', 'keyUp']) await T.cdp('Input.dispatchKeyEvent', { type, key, code, windowsVirtualKeyCode: vk, ...(type === 'keyDown' && text && { text }) });
  };
  const bob = await B.run(`return state.me`);
  const keys = `Object.keys(localStorage).filter((k) => k.startsWith('adminKey:'))`,
    bobKeys = await B.run(`return ${keys}`); // the room gives bob an admin key: removed after, or account sync later carries it
  const annAdmin = await A.run(`const r = amAdmin(); admin('admin', { id: ${JSON.stringify(bob)} }); return r`);
  const bobAdmin = await waitFor(B, `return !$('settings-btn').hidden`);
  check('settings (#772 i): bob is made an admin for this check', annAdmin && bobAdmin, JSON.stringify({ annAdmin, bobAdmin }));

  // shots first: Voice and audio, a search, the Danger zone (a computer), then the phone's list and a page
  for (const t of ['dark', 'light']) {
    await theme(B, t);
    await theme(A, t);
    await B.run(`${HELP} $('me-settings').click(); await null; go('user-settings', 'us-audio-title')`);
    await shot(B, `spec-settings-user-${t}.png`);
    await B.run(`${HELP} find('user-settings', 'sound')`);
    await shot(B, `spec-settings-search-${t}.png`);
    await B.run(`${HELP} find('user-settings', ''); shut(); $('settings-btn').click(); await null; go('settings-dialog', 'set-danger-title')`);
    await shot(B, `spec-settings-room-${t}.png`);
    await B.run(`${HELP} shut()`);
    await A.run(`$('me-settings').click()`);
    await shot(A, `spec-settings-user-phone-${t}.png`);
    await A.run(`${HELP} go('user-settings', 'us-notify-title')`);
    await shot(A, `spec-settings-user-phone-page-${t}.png`);
    await A.run(`${HELP} shut(); $('settings-btn').click()`);
    await shot(A, `spec-settings-room-phone-${t}.png`);
    await A.run(`${HELP} shut()`);
  }
  await theme(B, 'dark');
  await theme(A, 'dark');

  // the list: full window, grouped, each item shows its section alone, a room item opens Room settings there and back
  const wide = await B.run(`${HELP} const r = { each: [], native: [] };
    $('me-settings').click(); await null; const rect = $('user-settings').getBoundingClientRect(); r.full = rect.width === innerWidth && rect.height === innerHeight;
    r.groups = [...$('user-settings').querySelectorAll('.set-items h3')].map((h) => h.textContent).join('|'); r.room = $('room-name').textContent;
    r.first = shown('user-settings').join(); r.foot = $('user-settings').querySelector('.set-nav-foot').textContent;
    for (const d of ['user-settings', 'settings-dialog']) {
      if (!$(d).open) { shut(); $(d === 'user-settings' ? 'me-settings' : 'settings-btn').click(); await null; }
      if (d === 'settings-dialog') r.roomFirst = shown(d).join();
      for (const id of nav(d).filter((b) => !b.hidden && $(d).contains($(b.dataset.for))).map((b) => b.dataset.for)) {
        go(d, id); const s = shown(d);
        r.each.push(s.length === 1 && s[0] === id && $(d).querySelector('[aria-current="page"]')?.dataset.for === id);
        r.native.push(...native(d));
      }
    }
    shut(); $('me-settings').click(); await null; const items = nav('user-settings').filter((b) => !b.hidden);
    r.roving = items.filter((b) => b.tabIndex === 0).length;
    go('user-settings', 'set-emoji-title'); await null; r.cross = !$('user-settings').open && $('settings-dialog').open && shown('settings-dialog').join() === 'set-emoji-title';
    go('settings-dialog', 'us-audio-title'); await null; r.back = !$('settings-dialog').open && $('user-settings').open && shown('user-settings').join() === 'us-audio-title';
    r.focus = document.activeElement?.dataset.for;
    shut(); return r`);
  check(
    "settings (#772 i): at 1280 px User and Room settings fill the window; the list is grouped User settings, App settings, the room's name, People, with the version under it; each item shows its section alone; a room item opens Room settings at its section and back",
    wide.full &&
      wide.groups === `User settings|App settings|${wide.room}|People` &&
      /^Ping Floyd v.+ · What's new$/.test(wide.foot) &&
      wide.first === 'us-account-title' &&
      wide.roomFirst === 'set-text-title' &&
      wide.each.length >= 17 &&
      wide.each.every(Boolean) &&
      wide.roving === 1 &&
      wide.cross &&
      wide.back &&
      wide.focus === 'us-audio-title',
    JSON.stringify(wide)
  );

  // the keyboard, real keys: ↓ End Home in the list, ↑ to the search, type, ↓ to a hit, Enter: its section, its control
  // focused; a hit in the other dialog; Escape clears a search, then closes
  const act = (s) => B.run(`${HELP} const a = document.activeElement; return { id: a?.id, for: a?.dataset.for, cls: a?.className, open: $('user-settings').open, ${s ?? ''} }`);
  await B.run(`$('me-settings').click()`);
  const k = { start: await act() };
  await press(B, 'ArrowDown', 'ArrowDown', 40);
  k.down = await act();
  await press(B, 'End', 'End', 35);
  k.end = await act();
  await press(B, 'Home', 'Home', 36);
  await press(B, 'ArrowUp', 'ArrowUp', 38);
  k.search = await act();
  await B.cdp('Input.insertText', { text: 'soundboard' });
  k.hits = await act(`hits: nav('user-settings').map((b) => b.textContent).join('|')`);
  await press(B, 'ArrowDown', 'ArrowDown', 40);
  await press(B, 'Enter', 'Enter', 13, '\r');
  k.took = await act(
    `shown: shown('user-settings').join(), box: $('user-settings').querySelector('.set-search').value, inView: (() => { const r = $('us-snd-board').getBoundingClientRect(); return r.top >= 0 && r.bottom <= innerHeight; })()`
  );
  await B.run(`$('user-settings').querySelector('.set-search').focus()`);
  await B.cdp('Input.insertText', { text: 'zzqx' });
  k.none = await act(`found: $('user-settings').querySelector('.set-found').checkVisibility() && $('user-settings').querySelector('.set-found').textContent`);
  await press(B, 'Escape', 'Escape', 27);
  k.esc1 = await act(`box: $('user-settings').querySelector('.set-search').value, items: nav('user-settings').length`);
  await press(B, 'Escape', 'Escape', 27);
  k.esc2 = await act();
  await B.run(`$('settings-btn').click(); await null; $('settings-dialog').querySelector('.set-search').focus()`);
  await B.cdp('Input.insertText', { text: 'max everything' });
  await press(B, 'Enter', 'Enter', 13, '\r');
  await B.run(`await null`);
  k.other = await act(`room: $('settings-dialog').open, shown: shown('user-settings').join()`);
  await B.run(`${HELP} shut()`);
  check(
    'settings (#627): the keyboard: ↓ End Home move through the list, ↑ from the first item is the search; typing finds a setting, ↓ and Enter show its section with it in view and its control focused; nothing found says so; Escape clears the search, then closes; a hit in Room settings opens User settings there',
    k.start.for === 'us-account-title' &&
      k.down.for === 'us-sync-title' &&
      k.end.for === 'set-danger-title' && // bob is an admin: the room's sections end the list
      k.search.cls === 'set-search' &&
      k.hits.hits === 'Soundboard sounds from friendsSounds' &&
      k.took.id === 'us-snd-board' &&
      k.took.shown === 'us-sounds-title' &&
      k.took.box === '' &&
      k.took.inView &&
      k.none.found === 'No setting matches' &&
      k.esc1.box === '' &&
      k.esc1.open &&
      k.esc1.items > 9 &&
      !k.esc2.open &&
      k.other.id === 'us-max-all' &&
      !k.other.room &&
      k.other.shown === 'us-audio-title',
    JSON.stringify(k)
  );

  // the deep link: the bell's Notification settings opens User settings at Notifications (a phone: its page)
  const deep = await B.run(
    `${HELP} bellItem().click(); await null; const r = { open: $('user-settings').open, shown: shown('user-settings').join(), focus: document.activeElement?.dataset.for }; shut(); return r`
  );
  const deepA = await A.run(
    `${HELP} bellItem().click(); await null; const r = { shown: shown('user-settings').join(), list: $('user-settings').querySelector('.set-nav').checkVisibility(), focus: document.activeElement?.className }; shut(); return r`
  );
  check(
    "settings (#627): the bell's Notification settings is a deep link: User settings open at Notifications (on a phone its page, Back focused)",
    deep.open && deep.shown === 'us-notify-title' && deep.focus === 'us-notify-title' && deepA.shown === 'us-notify-title' && !deepA.list && /set-back/.test(deepA.focus),
    JSON.stringify({ deep, deepA })
  );

  // the phone: full screen, the list first; an item opens its page, Back returns to the list (focus on that item)
  const phone = await A.run(`${HELP} const r = { native: [] };
    for (const [d, btn] of [['user-settings', 'me-settings'], ['settings-dialog', 'settings-btn']]) {
      shut(); $(btn).click(); await null; const dlg = $(d), list = () => dlg.querySelector('.set-nav').checkVisibility(), rect = dlg.getBoundingClientRect();
      const q = (r[d] = { full: rect.width === innerWidth && rect.height === innerHeight, list: list(), sections: shown(d).length, pages: [] });
      for (const b of nav(d).filter((b) => !b.hidden && dlg.contains($(b.dataset.for)))) {
        const id = b.dataset.for; b.click();
        q.pages.push(!list() && shown(d).join() === id && document.activeElement?.classList.contains('set-back'));
        r.native.push(...native(d));
        document.activeElement.click(); // Back
        q.back = list() && !shown(d).length && document.activeElement?.dataset.for === id;
        if (!q.back) break;
      }
    }
    shut(); return r`);
  check(
    'settings (#627): at 390 px both fill the screen and open at the list; each item opens its section as a page (Back focused); Back returns to the list on that item; no native <select> or file input shows',
    ['user-settings', 'settings-dialog'].every((d) => phone[d].full && phone[d].list && !phone[d].sections && phone[d].pages.length > 7 && phone[d].pages.every(Boolean) && phone[d].back) &&
      !phone.native.length &&
      !wide.native.length,
    JSON.stringify({ phone, native: wide.native })
  );

  // the audio quality picker: its pick is the select's value (the code that reads it), and the select's value shows on it
  const pick = await B.run(`$('me-settings').click(); const p = $('us-quality-pick'), r = {}; p.click(); r.open = !!document.querySelector('.ui-picker-pop:popover-open');
    [...document.querySelectorAll('.ui-picker-pop:popover-open .ui-opt')].find((o) => o.textContent.startsWith('High')).click();
    r.value = $('us-quality').value; r.rtc = rtc.quality; r.shows = p.textContent; $('us-quality').value = 'max'; $('us-quality').onchange({ target: $('us-quality') }); r.back = p.textContent; r.rtcBack = rtc.quality;
    $('user-settings').close(); return r`);
  check(
    "settings (#772 i): the audio quality picker sets the select (rtc's quality) and shows the select's value when code sets it",
    pick.open && pick.value === 'high' && pick.rtc === 'high' && /^High/.test(pick.shows) && /^Max/.test(pick.back) && pick.rtcBack === 'max',
    JSON.stringify(pick)
  );

  await A.run(`admin('unadmin', { id: ${JSON.stringify(bob)} })`);
  await waitFor(B, `return $('settings-btn').hidden`);
  await B.run(`${keys}.filter((k) => !${JSON.stringify(bobKeys)}.includes(k)).forEach((k) => localStorage.removeItem(k))`);
};
