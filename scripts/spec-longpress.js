// #785's check, run by web-e2e.js's spec group: a long press with real touch events (CDP Input.dispatchTouchEvent; an
// in-page PointerEvent is untrusted and skips a popover's light dismiss, so it never showed the fault) on A, the 390 px
// phone, on a channel, a room and a member. The sheet opens while the finger is down, is still open 400 ms after the finger
// lifts, and a tap on its backdrop closes it and does nothing else. Leaves A on the Chat tab with the drawer closed.
module.exports = async ({ A, check, sleep, shot, SHOTS }) => {
  const TAB = (tab) => `document.querySelector('.tabs [data-tab="${tab}"]').click()`; // a tab also closes the drawer
  const TARGETS = [
    ['channel', `$('menu-btn').click()`, `$('channels').querySelector('.channel')`],
    ['room', `$('menu-btn').click()`, `document.querySelector('#rail-rooms [aria-current="true"]')`],
    ['member', TAB('people'), `[...document.querySelectorAll('.members li[data-id]')].find((li) => li.textContent.includes('bob'))`]
  ];
  const open = () => A.run(`return !!document.querySelector('.jam-menu[role="menu"]:popover-open')`);
  const touch = async (x, y, hold) => {
    await A.cdp('Input.dispatchTouchEvent', { type: 'touchStart', touchPoints: [{ x, y }] });
    await sleep(hold);
    const held = await open();
    await A.cdp('Input.dispatchTouchEvent', { type: 'touchEnd', touchPoints: [] });
    await sleep(400);
    return held;
  };
  const got = {};
  for (const [name, show, target, theme] of [...TARGETS, ...(SHOTS ? ['dark', 'light'].map((t) => [...TARGETS[0], t]) : [])]) {
    if (theme) await A.run(`document.documentElement.dataset.theme = document.documentElement.dataset.scheme = '${theme}'`);
    await A.run(show);
    await sleep(400); // the drawer slides in
    const { x, y } = await A.run(`const r = (${target}).getBoundingClientRect(); return { x: r.left + r.width / 2, y: r.top + r.height / 2 }`);
    const held = await touch(x, y, 700);
    const lifted = await open();
    if (theme) await shot(A, `spec-longpress-${theme}.png`); // the PR's shots: after the finger lifted
    await touch(195, 40, 50); // a tap on the backdrop, above the sheet
    if (!theme) got[name] = { held, lifted, tapClosed: !(await open()), through: await A.run(`return !!document.querySelector('dialog[open]')`) }; // the tap only closed it
    await A.run(`document.querySelector('.jam-menu[role="menu"]:popover-open')?.hidePopover(); document.querySelectorAll('dialog[open]').forEach((d) => d.close()); ${TAB('chat')}`);
    await sleep(300);
  }
  await A.run('applyTheme()');
  check(
    'phone: a long press (real touch) opens the menu, it stays open after the finger lifts, and a tap on the backdrop only closes it (#785)',
    Object.values(got).every((g) => g.held && g.lifted && g.tapClosed && !g.through),
    JSON.stringify(got)
  );
};
