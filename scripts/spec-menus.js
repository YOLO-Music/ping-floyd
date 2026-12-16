// #772 (b)'s spec check, run by web-e2e.js's spec group: opens every web menu on B (a 1280 px computer) by a pointer, dark
// and light, and fails if one is off the menu spec (menu.css): 200 to 320 px wide, padding 6, radius 8, 32 px rows (44 with a
// second line), a 16 px icon slot on every row, every label at one x, hints on the right, danger items in --danger-text, and
// nothing lit after a pointer open. Then the keys (a keyboard open lights the first item; ↓, type-ahead, → ← a submenu,
// Escape), a menu at the window's corner stays on screen, and a phone's (A) is a sheet with 44 px rows. Leaves both tabs as
// it found them.
module.exports = async ({ A, B, check, shot }) => {
  // in the page: the open menu m's measures; rows are its own items (not a submenu's)
  const MEASURE = `const measure = (m) => {
    const px = (v) => Math.round(parseFloat(v) * 2) / 2, cs = getComputedStyle(m), r = m.getBoundingClientRect();
    const probe = m.appendChild(Object.assign(document.createElement('span'), { style: 'color: var(--danger-text)' })), danger = getComputedStyle(probe).color; probe.remove();
    const rows = [...m.querySelectorAll('button')].filter((b) => b.closest('[role="menu"], .person-menu, .call-more') === m && !b.matches('.jam-swatch, .ui-info') && b.checkVisibility()).map((b) => {
      const ic = b.querySelector(':scope > .jam-menu-ic, :scope > .more-ic'), txt = b.querySelector(':scope > .jam-menu-txt, :scope > .more-txt'), after = getComputedStyle(b, '::after');
      const range = document.createRange(); range.selectNodeContents(b);
      return { text: b.textContent, two: b.classList.contains('two'), h: px(b.getBoundingClientRect().height), ic: px(ic ? ic.getBoundingClientRect().width : getComputedStyle(b, '::before').width),
        x: px((txt ?? range).getBoundingClientRect().left), hint: b.dataset.hint ? parseFloat(after.marginLeft) > 0 || b.scrollWidth >= b.clientWidth : null,
        danger: b.matches('.danger, .menu-danger') ? getComputedStyle(b).color === danger : null, lit: b === document.activeElement || getComputedStyle(b).backgroundColor !== 'rgba(0, 0, 0, 0)' };
    });
    return { chips: m.querySelectorAll(':scope > .menu-chips > .ui-chip').length, info: !!m.querySelector(':scope > .menu-chips > .ui-info'), w: px(r.width), pad: cs.paddingTop + ' ' + cs.paddingLeft, radius: cs.borderTopLeftRadius, inside: r.left >= 0 && r.top >= 0 && r.right <= innerWidth && r.bottom <= innerHeight, rows };
  };
  const aa = () => document.querySelector('#chat-form .rich-aa'); // the message box's Aa: its formatting bar has the ⋯
  const theMenu = () => document.querySelector('.jam-menu[role="menu"]:popover-open');
  const ann = () => [...document.querySelectorAll('.members li[data-id]')].find((li) => li.textContent.includes('ann')).querySelector('.row-btn');
  const annId = () => state.members.find((m) => m.name === 'ann').id;
  const rightClick = (b) => { const r = b.getBoundingClientRect(); b.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: r.left + 24, clientY: r.top + r.height / 2 })); return theMenu(); };
  const press = (b) => { b.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true })); b.dispatchEvent(new MouseEvent('click', { bubbles: true, detail: 1 })); return theMenu(); };
  const point = (b) => { const r = b.getBoundingClientRect(); return { x: r.left + 24, y: r.top + r.height / 2 }; };`;
  // [name, opens the menu and returns it (in the page), closes it]; voice member stands for a call tile's too (personItems(id, true))
  const MENUS = [
    ['member', `rightClick(ann())`],
    ['channel', `rightClick($('channels').querySelector('.channel'))`],
    ['message', `rightClick([...document.querySelectorAll('#messages li[data-id]')].reverse().find((x) => x.menu).querySelector('p'))`],
    ['room', `rightClick(document.querySelector('#rail-rooms [aria-current="true"]'))`],
    ['voice-channel', `rightClick($('voice-channel'))`],
    [
      'voice-member', // ann's connection made up (no call here): Direct, 40 ms, 0% loss
      `(window.specPeer = rtc.peers.get(annId()), window.specMs = state.latency.get(annId()), rtc.peers.set(annId(), { quality: { loss: 0, jitter: 0, path: 'Direct (host)', half: 0, buffer: 30 } }), state.latency.set(annId(), 40),
        openMenu(ann(), personItems(annId(), true), point(ann()), false), theMenu())`,
      `specPeer ? rtc.peers.set(annId(), specPeer) : rtc.peers.delete(annId()); specMs === undefined ? state.latency.delete(annId()) : state.latency.set(annId(), specMs); delete window.specPeer; delete window.specMs`
    ],
    [
      'song',
      `(jam.list.push({ id: 'spec', name: 'Demo', by: 'bob' }), openMenu($('add-jam'), songItems('spec'), point($('add-jam')), false), theMenu())`,
      `jam.list = jam.list.filter((x) => x.id !== 'spec')`
    ],
    ['bell', `press($('notify-btn'))`],
    ['status', `press($('me-pic'))`],
    ['composer-more', `(aa().ariaExpanded === 'false' && aa().click(), press($(aa().getAttribute('aria-controls')).querySelector('.ui-more')))`, `aa().ariaExpanded === 'true' && aa().click()`],
    ['person-more', `(openPerson(annId()), press($('person-more')))`, `$('person-dialog').close()`],
    // the jam menus (#772 h): a song is view-only on the web, so their items as jam-timeline.js and jam.js make them, on a made-up take
    ['jam-clip', `(openMenu($('add-jam'), clipItems({ id: 'spec', clips: [] }, { id: 'spec', by: 'ann', start: 0, length: 96000 }, $('add-jam')), point($('add-jam')), false), theMenu())`],
    [
      'jam-track',
      `(openMenu($('add-jam'), [{ text: 'Rename', icon: 'pencil', act() {} }, { text: 'Color…', icon: 'palette', act() {} }, '-', { text: 'Delete track', icon: 'trash-2', danger: true, act() {} }, '-', heightItem({ id: 'spec' })], point($('add-jam')), false), theMenu())`
    ],
    ['jam-add-track', `(openMenu($('add-jam'), addTrackItems(() => {}), point($('add-jam')), false), theMenu())`],
    ['jam-input', `(openMenu($('add-jam'), inputItems(null, () => {}), point($('add-jam')), false), theMenu())`],
    [
      'call-more',
      `($('call-more').querySelectorAll('button').forEach((b) => (b.style.display = 'flex')), $('call-more').showPopover(), $('call-more'))`,
      `$('call-more').hidePopover(); $('call-more').querySelectorAll('button').forEach((b) => (b.style.display = ''))`
    ]
  ];
  const bad = {};
  for (const [name, open, close = ''] of MENUS)
    for (const theme of ['dark', 'light']) {
      const got = await B.run(`${MEASURE} document.documentElement.dataset.theme = document.documentElement.dataset.scheme = '${theme}'; const m = ${open}; return m ? measure(m) : null`);
      await shot(B, `spec-menu-${name}-${theme}.png`);
      await B.run(`${MEASURE} theMenu()?.hidePopover(); ${close}`);
      const two = name === 'call-more', // its rows have a second line
        rows = got?.rows ?? [],
        why = [
          !got && 'not open',
          got && (got.w < 200 || got.w > 320) && `width ${got.w}`,
          /^(voice-)?member$/.test(name) && got?.w !== 240 && `width ${got?.w}, not 240`, // someone's menu (#772 (e))
          name === 'voice-member' && !(got?.chips === 3 && got.info) && `connection chips ${got?.chips}, ⓘ ${got?.info}`,
          got && got.pad !== '6px 6px' && `padding ${got.pad}`,
          got && got.radius !== '8px' && `radius ${got.radius}`,
          !rows.length && 'no rows',
          rows.some((r) => r.h !== (two || r.two ? 44 : 32)) && `rows ${rows.map((r) => r.h)}`,
          rows.some((r) => r.ic !== 16) && `icon slots ${rows.map((r) => r.ic)}`,
          new Set(rows.map((r) => r.x)).size > 1 && `label x ${[...new Set(rows.map((r) => r.x))]}`,
          rows.some((r) => r.hint === false) && 'a hint not on the right',
          rows.some((r) => r.danger === false) && 'a danger item not red',
          rows.some((r) => r.lit) && `lit: ${rows.filter((r) => r.lit).map((r) => r.text)}`
        ].filter(Boolean);
      if (why.length) bad[`${name} ${theme}`] = why.join('; ');
    }
  await B.run('applyTheme()');
  check(
    "menu spec (#772): every menu (member, channel, message, room, voice channel, voice member, song, bell, composer ⋯, person ⋯, the jam take, track, + Track and Input, call ⋯) dark and light: 200-320 px (someone's 240, with connection chips and an ⓘ in voice), padding 6, r 8, 32 px rows (44 two-line), a 16 px icon slot, one label x, hints right, danger red, nothing lit after a pointer open",
    !Object.keys(bad).length,
    JSON.stringify(bad)
  );

  // the keys: a keyboard open (Shift+F10) lights the first item; ↓ the next; a letter the next item starting with it;
  // Escape closes it back on the row. A submenu: → opens it on its first item, ← closes it back on its item
  const keys = await B.run(`${MEASURE} const key = (k, shiftKey = false) => document.activeElement.dispatchEvent(new KeyboardEvent('keydown', { key: k, shiftKey, bubbles: true, cancelable: true }));
    const row = $('channels').querySelector('.channel'), at = () => document.activeElement.textContent, r = {};
    row.focus(); key('F10', true); const m = theMenu(); r.first = document.activeElement === m?.querySelector('button') && at();
    key('ArrowDown'); r.down = at(); key('c'); r.typed = at(); key('Escape'); r.closed = !m.matches(':popover-open') && document.activeElement === row;
    openMenu(row, [{ text: 'One', act() {} }, { text: 'More', icon: 'plus', sub: [{ text: 'Inner', icon: 'check', act() {} }, { text: 'Outer', act() {} }] }], null, true);
    key('ArrowDown'); const more = document.activeElement; key('ArrowRight'); const sub = more.closest('[role="menu"]').querySelector('[role="menu"]:popover-open');
    r.sub = !!sub && at() === 'Inner' && more.ariaExpanded === 'true' && !!more.querySelector('.jam-menu-chev') && measure(sub).rows.every((x) => x.h === 32 && x.ic === 16);
    key('ArrowLeft'); r.back = !sub.matches(':popover-open') && document.activeElement === more && more.ariaExpanded === 'false'; key('Escape'); r.shut = !theMenu();
    openMenu(row, channelItems(state.channels[0]), { x: innerWidth - 4, y: innerHeight - 4 }, false); r.corner = measure(theMenu()).inside; theMenu().hidePopover();
    r.toggle = !!press($('notify-btn')) && !press($('notify-btn')); return r`);
  check(
    'menu keys (#772): Shift+F10 opens with the first item lit; ↓ and type-ahead move; Escape closes back on the row; → opens a submenu on its first item, ← closes it; a menu at the corner stays on screen; a second click on a ⋯ closes its menu',
    keys.first === 'Mark as read' && keys.down !== keys.first && keys.typed === 'Copy link' && keys.closed && keys.sub && keys.back && keys.shut && keys.corner && keys.toggle,
    JSON.stringify(keys)
  );
  const sheet = await A.run(
    `${MEASURE} openMenu(document.body, channelItems(state.channels[0]), null, false); const m = theMenu(), r = { sheet: m.classList.contains('sheet'), rows: measure(m).rows.map((x) => x.h) }; m.hidePopover(); return r`
  );
  check('menu spec (#772): a phone gets a bottom sheet with 44 px rows', sheet.sheet && sheet.rows.length && sheet.rows.every((h) => h === 44), JSON.stringify(sheet));
};
