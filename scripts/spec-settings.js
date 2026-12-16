// #772 (i)'s spec check, run by web-e2e.js's spec group: Settings, two panes. On B (1280 px; bob is made an admin for it):
// User settings and Room settings have a section list grouped You and the room's name; each item shows its section alone,
// ↑ ↓ Home End move through the list, a room item opens Room settings at its section (and back), the gear opens Room
// settings at its first. On A (390 px): no list, one scroll, the headings stick under the header. In both dialogs no native
// <select> or file input shows; the audio quality picker sets the select its code reads. Dark and light shots. Leaves A
// and B as they were (bob not an admin and without its admin key, dialogs closed, Dark).
module.exports = async ({ A, B, check, shot, waitFor }) => {
  const HELP = `const nav = (d) => [...$(d).querySelectorAll('.set-nav button')], go = (d, id) => { const b = $(d).querySelector('.set-nav [data-for="' + id + '"]'); if (b) b.click(); else $(id).scrollIntoView(); };
    const shown = (d) => [...$(d).querySelectorAll('.set-section')].filter((s) => s.checkVisibility()).map((s) => s.getAttribute('aria-labelledby'));
    const native = (d) => [...$(d).querySelectorAll('select, input[type="file"]')].filter((x) => x.checkVisibility()).map((x) => x.id);
    const shut = () => document.querySelectorAll('dialog[open]').forEach((d) => d.close());`;
  const theme = (t, x) => t.run(`document.documentElement.dataset.theme = document.documentElement.dataset.scheme = '${x}'`);
  const bob = await B.run(`return state.me`);
  const keys = `Object.keys(localStorage).filter((k) => k.startsWith('adminKey:'))`,
    bobKeys = await B.run(`return ${keys}`); // the room gives bob an admin key: removed after, or account sync later carries it
  const annAdmin = await A.run(`const r = amAdmin(); admin('admin', { id: ${JSON.stringify(bob)} }); return r`);
  const bobAdmin = await waitFor(B, `return !$('settings-btn').hidden`);
  check('settings (#772 i): bob is made an admin for this check', annAdmin && bobAdmin, JSON.stringify({ annAdmin, bobAdmin }));

  // shots first: Voice and audio, Room emoji (a computer), then the phone's one scroll
  for (const t of ['dark', 'light']) {
    await theme(B, t);
    await theme(A, t);
    await B.run(`${HELP} $('me-settings').click(); await null; go('user-settings', 'us-audio-title')`);
    await shot(B, `spec-settings-user-${t}.png`);
    await B.run(`${HELP} shut(); $('settings-btn').click(); await null; go('settings-dialog', 'set-emoji-title')`);
    await shot(B, `spec-settings-room-${t}.png`);
    await B.run(`${HELP} shut()`);
    await A.run(`$('me-settings').click(); await null; const d = $('user-settings'); d.scrollTop = $('us-notify-title').closest('section').offsetTop + 120`);
    await shot(A, `spec-settings-user-phone-${t}.png`);
    await A.run(`${HELP} shut(); $('settings-btn').click(); await null; const d = $('settings-dialog'); d.scrollTop = $('set-emoji-title').closest('section').offsetTop - 40`);
    await shot(A, `spec-settings-room-phone-${t}.png`);
    await A.run(`${HELP} shut()`);
  }
  await theme(B, 'dark');
  await theme(A, 'dark');

  // the list: grouped, each item shows its section alone, the keyboard moves through it
  const wide = await B.run(`${HELP} const r = { each: [], native: [] };
    $('me-settings').click(); await null; r.groups = [...$('user-settings').querySelectorAll('.set-nav h3')].map((h) => h.textContent).join('|'); r.room = $('room-name').textContent;
    r.first = shown('user-settings').join();
    for (const d of ['user-settings', 'settings-dialog']) {
      if (!$(d).open) { shut(); $(d === 'user-settings' ? 'me-settings' : 'settings-btn').click(); await null; }
      if (d === 'settings-dialog') r.roomFirst = shown(d).join();
      for (const b of nav(d).filter((b) => !b.hidden && $(d).contains($(b.dataset.for)))) {
        b.click(); const s = shown(d);
        r.each.push(s.length === 1 && s[0] === b.dataset.for && b.getAttribute('aria-current') === 'page');
        r.native.push(...native(d));
      }
    }
    shut(); $('me-settings').click(); await null; const items = nav('user-settings').filter((b) => !b.hidden), key = (k) => document.activeElement.dispatchEvent(new KeyboardEvent('keydown', { key: k, bubbles: true }));
    items[0].focus(); key('ArrowDown'); r.down = document.activeElement === items[1]; key('End'); r.end = document.activeElement === items.at(-1); key('Home'); r.home = document.activeElement === items[0]; key('ArrowUp'); r.up = document.activeElement === items[0];
    r.roving = items.filter((b) => b.tabIndex === 0).length;
    items.find((b) => b.dataset.for === 'set-emoji-title').click(); await null; r.cross = !$('user-settings').open && $('settings-dialog').open && shown('settings-dialog').join() === 'set-emoji-title';
    nav('settings-dialog').find((b) => b.dataset.for === 'us-audio-title').click(); await null; r.back = !$('settings-dialog').open && $('user-settings').open && shown('user-settings').join() === 'us-audio-title';
    r.focus = document.activeElement?.dataset.for;
    shut(); return r`);
  check(
    "settings (#772 i): at 1280 px User and Room settings have a section list (You, and the room's name for an admin); each item shows its section alone; ↑ ↓ Home End move through it; a room item opens Room settings at its section and back; the gear opens at its first",
    wide.groups === `You|${wide.room}` &&
      wide.first === 'us-account-title' &&
      wide.roomFirst === 'set-text-title' &&
      wide.each.length >= 15 &&
      wide.each.every(Boolean) &&
      wide.down &&
      wide.end &&
      wide.home &&
      wide.up &&
      wide.roving === 1 &&
      wide.cross &&
      wide.back &&
      wide.focus === 'us-audio-title',
    JSON.stringify(wide)
  );

  // the phone: one scroll with sticky headings, no list
  const phone = await A.run(`${HELP} const r = {};
    for (const [d, btn, h] of [['user-settings', 'me-settings', 'us-notify-title'], ['settings-dialog', 'settings-btn', 'set-magic-title']]) {
      shut(); $(btn).click(); await new Promise((r) => setTimeout(r, 500)); const dlg = $(d), head = dlg.querySelector('.settings-head'), sec = $(h).closest('section');
      dlg.scrollTop = sec.offsetTop + 60;
      r[d] = { list: dlg.querySelector('.set-nav')?.checkVisibility() ?? false, sections: shown(d).length, native: native(d), stuck: Math.round(sec.firstElementChild.getBoundingClientRect().top - head.getBoundingClientRect().bottom), inside: sec.getBoundingClientRect().bottom > head.getBoundingClientRect().bottom + 40 };
    }
    shut(); return r`);
  check(
    'settings (#772 i): at 390 px both are one scroll (no list, every section), a scrolled-past heading sticks under the header, and no native <select> or file input shows',
    ['user-settings', 'settings-dialog'].every((d) => !phone[d].list && phone[d].sections > 3 && !phone[d].native.length && phone[d].inside && Math.abs(phone[d].stuck) <= 2) && !wide.native.length,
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
