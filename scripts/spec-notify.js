// #772 (d)'s spec check, run by web-e2e.js's spec group on B (a 1280 px computer): the notification menus. A channel's and
// a room's right-click menus have Notifications ▸ (showing the level on the right) and Mute ▸; both set and clear; the
// bell's segments match the channel menu's level; a muted channel shows an amber bell-off in the header and a dimmed row;
// the bell, channel and room menus (and their submenus) are under 320 px tall. Dark and light shots. Leaves B as it found it.
module.exports = async ({ B, check, shot }) => {
  const HELP = `const theMenu = () => document.querySelector('.jam-menu[role="menu"]:popover-open');
    const c = state.channel, row = () => $('channels').querySelectorAll('.channel')[state.channels.indexOf(c)], room = () => document.querySelector('#rail-rooms [aria-current="true"]');
    const rightClick = (b) => { theMenu()?.hidePopover(); const r = b.getBoundingClientRect(); b.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: r.left + 24, clientY: r.top + r.height / 2 })); return theMenu(); };
    const bell = $('notify-btn'), openBell = () => { theMenu()?.hidePopover(); bell.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true })); bell.click(); return theMenu(); }; // a pointer's press: a click just after another on the bell would close it
    const item = (t) => [...document.querySelectorAll('.jam-menu[role="menu"] button')].find((b) => b.textContent === t);
    const go = (...path) => path.forEach((t) => item(t).dispatchEvent(new MouseEvent('click', { bubbles: true, detail: 1 }))); // a submenu's items: its row first
    const checked = () => [...document.querySelectorAll('.jam-menu[role="menu"] [aria-checked="true"]')].map((b) => b.textContent).join();
    const seg = () => [...theMenu().querySelectorAll('.menu-seg input')].find((i) => i.checked)?.parentNode.textContent;
    const icon = () => bell.querySelector('use')?.getAttribute('href');
    const tall = () => Math.max(...[...document.querySelectorAll('.jam-menu[role="menu"]:popover-open')].map((m) => m.getBoundingClientRect().height));`;
  const theme = (t) => B.run(`document.documentElement.dataset.theme = document.documentElement.dataset.scheme = '${t}'`);
  const keys = `const url = urlFor(state.address), keys = [levelsKey(), 'notifyRoom:' + url, roomMuteKey() + ':' + state.channel, roomMuteKey()];`;
  await B.run(`${keys} window.__notifySaved = keys.map((k) => [k, localStorage[k]])`);

  // the channel menu: Notifications ▸ shows and sets the level; the bell's segments say the same, and set it back
  const lv = await B.run(`${HELP} const r = {};
    r.menu = [...rightClick(row()).querySelectorAll(':scope > button')].map((b) => b.textContent).join('|'); go('Notifications'); r.sub = checked(); r.h = tall(); go('All messages');
    r.stored = levels[c]; rightClick(row()); r.hint = item('Notifications').dataset.hint; theMenu().hidePopover();
    openBell(); r.seg = seg(); r.bellH = tall(); r.rows = [...theMenu().querySelectorAll(':scope > button')].map((b) => b.textContent).join('|');
    theMenu().querySelectorAll('.menu-seg input')[1].click(); r.open = !!theMenu(); theMenu().hidePopover();
    rightClick(row()); r.hint2 = item('Notifications').dataset.hint; go('Notifications'); r.sub2 = checked(); theMenu().hidePopover(); return r`);
  check(
    "notifications (#772 d): a channel's menu has Notifications ▸ showing its level and Mute channel ▸; the level set there is the bell's segment, and a segment (the bell stays open) is the menu's",
    /^Mark as read\|Notifications\|Mute channel\|Copy link/.test(lv.menu) &&
      lv.stored === 'all' &&
      lv.hint === 'All' &&
      lv.seg === 'All' &&
      lv.rows === 'Mute channel|This room|Notification settings' &&
      lv.open &&
      lv.hint2 === '@mentions' &&
      lv.sub2 === 'Only @mentions',
    JSON.stringify(lv)
  );

  // shots: the bell, the channel menu with Notifications ▸ open, the room menu with Mute room ▸ open
  for (const t of ['dark', 'light']) {
    await theme(t);
    await B.run(`${HELP} openBell()`);
    await shot(B, `spec-notify-bell-${t}.png`);
    await B.run(`${HELP} rightClick(row()); go('Notifications')`);
    await shot(B, `spec-notify-channel-${t}.png`);
    await B.run(`${HELP} rightClick(room()); go('Mute room')`);
    await shot(B, `spec-notify-room-${t}.png`);
    await B.run(`${HELP} theMenu()?.hidePopover()`);
  }

  // Mute channel ▸ 1 hour: an amber bell-off in the header, the row dimmed; Unmute channel shows when it ends and clears it
  // (after 23:00 the hour ends tomorrow, so the time carries a weekday: "until Thu 12:15 AM")
  const mu = await B.run(`${HELP} const r = {};
    rightClick(row()); go('Mute channel'); r.subH = tall(); go('1 hour');
    r.muted = { icon: icon(), amber: bell.classList.contains('bell-muted') && ((bell.style.transition = 'none'), getComputedStyle(bell).color !== getComputedStyle($('search-btn')).color), dim: row().classList.contains('muted'), label: bell.getAttribute('aria-label') };
    openBell(); r.bellHint = item('Unmute channel')?.dataset.hint; theMenu().hidePopover();
    rightClick(row()); r.hint = item('Unmute channel')?.dataset.hint; return r`);
  for (const t of ['dark', 'light']) {
    await theme(t);
    await shot(B, `spec-notify-muted-${t}.png`);
  }
  const un = await B.run(
    `${HELP} const r = {}; bell.style.transition = ''; go('Unmute channel'); r.cleared = !isMuted(c) && icon() !== '#i-bell-off' && !bell.classList.contains('bell-muted') && !row().classList.contains('muted'); return r`
  );
  check(
    'notifications (#772 d): Mute channel ▸ 1 hour shows an amber bell-off in the header and dims the row; the menus then offer Unmute channel with when it ends; it clears',
    mu.muted.icon === '#i-bell-off' &&
      mu.muted.amber &&
      mu.muted.dim &&
      /Muted until (?:[A-Z][a-z]+ )?\d/.test(mu.muted.label) &&
      /^until (?:[A-Z][a-z]+ )?\d/.test(mu.hint) &&
      mu.bellHint === mu.hint &&
      un.cleared,
    JSON.stringify({ mu, un })
  );

  // the room's menu: Notifications ▸ sets its default (the channel follows it without its own); Mute room ▸ mutes every channel
  const rm = await B.run(`${HELP} const r = {}; delete levels[c];
    r.menu = [...rightClick(room()).querySelectorAll(':scope > button')].map((b) => b.textContent).join('|'); r.h = tall(); go('Notifications', 'Nothing');
    r.level = levelOf(c); rightClick(room()); r.hint = item('Notifications').dataset.hint; go('Mute room', '15 minutes');
    r.muted = isMuted(c) && icon() === '#i-bell-off'; openBell(); r.bellRoom = item('This room').dataset.hint; theMenu().hidePopover();
    rightClick(room()); go('Unmute room'); r.cleared = !isMuted(c); return r`);
  check(
    "notifications (#772 d): a room's menu has Notifications ▸ (its default: a channel without its own follows it) and Mute room ▸, set and cleared; the bell's This room row shows it",
    /^Mark as read\|Notifications\|Mute room\|/.test(rm.menu) && rm.level === 'none' && rm.hint === 'Nothing' && rm.muted && rm.bellRoom === 'Muted' && rm.cleared,
    JSON.stringify(rm)
  );
  check(
    'notifications (#772 d): the bell, channel and room menus and their submenus are under 320 px tall',
    [lv.h, lv.bellH, mu.subH, rm.h].every((h) => h > 0 && h < 320),
    JSON.stringify({ channelSub: lv.h, bell: lv.bellH, muteSub: mu.subH, room: rm.h })
  );

  await B.run(`${keys} for (const [k, v] of window.__notifySaved) v === undefined ? delete localStorage[k] : (localStorage[k] = v);
    levels = JSON.parse(localStorage[levelsKey()] ?? '{}'); delete window.__notifySaved; paintNotify(); renderChannels(); renderRail(); paintUnread(); applyTheme()`);
};
