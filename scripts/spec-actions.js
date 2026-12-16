// #648's check, run by web-e2e.js's spec group on A (a touch phone): a long press with real touch events (CDP
// Input.dispatchTouchEvent) on a message opens its action sheet, still open after the finger lifts: the six quick reactions
// and ＋ on top (48 px), then a named row per action (52 px) in #648's order; a tap on 👍 reacts, a tap on Reply starts a
// reply, and Escape or a swipe down closes it with the focus back in the message. Shots at 375, 390, 430, 820 and
// 1180 px (on a tablet a long press opens the bar as before), dark and light. Leaves A as it found it (390 px, Chat).
module.exports = async ({ A, check, shot, sleep }) => {
  const size = (width, height) => A.cdp('Emulation.setDeviceMetricsOverride', { width, height, deviceScaleFactor: 2, mobile: true });
  const touch = async (x, y, hold) => {
    await A.cdp('Input.dispatchTouchEvent', { type: 'touchStart', touchPoints: [{ x, y }] });
    await sleep(hold);
    await A.cdp('Input.dispatchTouchEvent', { type: 'touchEnd', touchPoints: [] });
    await sleep(400);
  };
  const SHEET = `document.querySelector('.jam-menu[role="menu"].sheet:popover-open:has(> .msg-reacts)')`;
  const LI = `[...$('messages').querySelectorAll('li[data-id]')].findLast((li) => li.textContent.includes('sheet check'))`;
  const middle = (sel) => A.run(`const e = ${sel}; e.scrollIntoView({ block: 'center' }); const r = e.getBoundingClientRect(); return { x: r.left + r.width / 2, y: r.top + r.height / 2 }`);
  const press = async () => {
    const { x, y } = await middle(`(${LI}).querySelector(':scope > p')`);
    await touch(x, y, 700);
  };
  const tap = async (sel) => {
    const { x, y } = await middle(sel);
    await touch(x, y, 50);
  };
  const SHUT = `document.querySelectorAll(':popover-open').forEach((p) => p.hidePopover()); document.querySelectorAll('.tools-open').forEach((li) => li.classList.remove('tools-open')); await wait(200);`;

  await A.run(`document.querySelector('.tabs [data-tab="chat"]').click(); $('chat-input').value = 'sheet check'; $('chat-input').dispatchEvent(new Event('input'));
    $('chat-form').requestSubmit(); for (let i = 0; i < 50 && !(${LI}); i++) await wait(100); $('chat-input').blur()`);

  // the shots: each width, dark and light, after a long press
  for (const [w, h] of [
    [375, 667],
    [430, 932],
    [820, 1180],
    [1180, 820],
    [390, 844]
  ]) {
    await size(w, h);
    await sleep(300);
    await press();
    for (const th of ['dark', 'light']) {
      await A.run(`document.documentElement.dataset.theme = document.documentElement.dataset.scheme = '${th}'`);
      await shot(A, `spec-actions-${w}-${th}.png`);
    }
    await A.run(SHUT);
  }
  await A.run('applyTheme()');

  // 390 px: the sheet, its sizes and order
  await press();
  const s = await A.run(`const m = ${SHEET}; if (!m) return null; const hs = (q) => [...m.querySelectorAll(q)].map((b) => Math.round(b.getBoundingClientRect().height));
    return { reacts: [...m.querySelectorAll('.msg-reacts button')].map((b) => b.ariaLabel), reactH: hs('.msg-reacts button'), rows: [...m.querySelectorAll(':scope > button')].map((b) => b.textContent.trim()), rowH: hs(':scope > button'),
      bottom: Math.round(innerHeight - m.getBoundingClientRect().bottom), picked: !!(${LI}).querySelector('.reaction') }`);
  const ORDER = ['Reply', 'Copy text', 'Copy link', 'Mark unread', 'Pin', 'Forward', 'Save for later', 'Edit', 'Delete'];
  check(
    "phone message actions (#648): a long press (real touch) opens the bottom sheet, still open after the finger lifts (which picks nothing under it): six reactions and ＋ at 48 px, then #648's rows at 52 px",
    s &&
      s.reacts.length === 7 &&
      s.reacts.at(-1) === 'Add reaction' &&
      s.reactH.every((x) => x >= 48) &&
      s.rowH.every((x) => x >= 52) &&
      s.bottom === 0 &&
      !s.picked &&
      ORDER.every((t, i) => s.rows[i] === t),
    JSON.stringify(s)
  );

  // 👍 from it reacts; Reply from it starts a reply; Escape closes it, the focus back in the message
  await tap(`${SHEET}.querySelector('.msg-reacts button')`);
  const reacted = await A.run(
    `for (let i = 0; i < 30 && !(${LI}).querySelector('.reaction'); i++) await wait(100); return { closed: !(${SHEET}), chip: (${LI}).querySelector('.reaction')?.textContent.trim() }`
  );
  await press();
  await tap(`[...(${SHEET}).querySelectorAll(':scope > button')].find((b) => b.textContent.trim() === 'Reply')`);
  const replied = await A.run(
    `const r = { closed: !(${SHEET}), bar: !$('reply-bar').hidden, to: $('reply-name').textContent }; $('reply-cancel').click(); $('chat-input').blur(); await wait(200); return r`
  );
  await press();
  const opened = await A.run(`return !!(${SHEET})`);
  await A.cdp('Input.dispatchKeyEvent', { type: 'keyDown', key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27 });
  await A.cdp('Input.dispatchKeyEvent', { type: 'keyUp', key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27 });
  await sleep(200);
  const esc = await A.run(`return { opened: ${opened}, closed: !(${SHEET}), focus: document.activeElement.closest('li[data-id]') === (${LI}) }`);
  check(
    'phone message actions (#648): 👍 in the sheet reacts, Reply in it starts a reply, and Escape closes it with the focus back in the message (real taps)',
    reacted.closed && reacted.chip?.startsWith('👍') && replied.closed && replied.bar && !!replied.to && esc.opened && esc.closed && esc.focus,
    JSON.stringify({ reacted, replied, esc })
  );

  // a swipe down on the sheet closes it (real touch: down 150 px from its reactions)
  await press();
  const top = await middle(`${SHEET}.querySelector('.msg-reacts')`);
  await A.cdp('Input.dispatchTouchEvent', { type: 'touchStart', touchPoints: [{ x: top.x, y: top.y }] });
  for (let d = 30; d <= 150; d += 30) await A.cdp('Input.dispatchTouchEvent', { type: 'touchMove', touchPoints: [{ x: top.x, y: top.y + d }] });
  await A.cdp('Input.dispatchTouchEvent', { type: 'touchEnd', touchPoints: [] });
  await sleep(300);
  const swiped = await A.run(`return { closed: !(${SHEET}), focus: document.activeElement.closest('li[data-id]') === (${LI}) }`);
  check('phone message actions (#648): a swipe down (real touch) closes the sheet, the focus back in the message', swiped.closed && swiped.focus, JSON.stringify(swiped));
  await A.run(SHUT);
};
