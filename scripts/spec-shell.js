// #649's phone shell check, run by web-e2e.js's spec group on A (a touch phone), with real touch taps (CDP
// Input.dispatchTouchEvent): at 360 and 430 px four bottom tabs (Chat, Voice, Jams, People), each switched by a tap; the
// top bar is ☰, the channel (on one line) and Search and ⋯, each 44 x 44; ⋯ opens a bottom sheet whose 44 px rows reach
// Pinned messages, Mentions, Saved messages and the bell's sheet; the Jams tab lists the songs (a tap opens one) under
// Scheduled jams, and the drawer no longer has them. Shots at 375, 390, 430, 820 and 1180 px, dark and light. Leaves A as
// it found it (its tab, its song list, the size).
module.exports = async ({ A, check, shot }) => {
  const size = (width, height) => A.cdp('Emulation.setDeviceMetricsOverride', { width, height, deviceScaleFactor: 2, mobile: true });
  const tap = async (x, y) => {
    await A.cdp('Input.dispatchTouchEvent', { type: 'touchStart', touchPoints: [{ x, y }] });
    await A.cdp('Input.dispatchTouchEvent', { type: 'touchEnd', touchPoints: [] });
    await A.run(`await wait(350)`); // the menus' and tabs' own transitions
  };
  const at = (expr) => A.run(`const e = ${expr}; if (!e) return null; const r = e.getBoundingClientRect(); return [r.left + r.width / 2, r.top + r.height / 2]`);
  const tapOn = async (expr) => {
    const p = await at(expr);
    if (p) await tap(...p);
    return !!p;
  };
  const tabBtn = (t) => `document.querySelector('.tabs [data-tab="${t}"]')`;
  const theme = (th) => A.run(`document.documentElement.dataset.theme = document.documentElement.dataset.scheme = '${th}'`);
  const SHUT = `document.querySelectorAll(':popover-open').forEach((p) => p.hidePopover()); document.querySelectorAll('dialog[open]').forEach((d) => d.close()); openDrawer(false); await wait(300);`;
  // a made-up song in the list (the room's own list is put back at the end); its tap is caught before it opens
  const was = await A.run(
    `const r = { tab: document.body.dataset.tab, list: jam.list }; handle({ t: 'jams', jams: [...jam.list, { id: 'spec-shell', name: 'Spec song', by: 'bob', bpm: 120, trackCount: 2, changed: 0 }] }); return r`
  );
  try {
    // the shots: Chat at each width; at 390 px also the Jams tab, the ⋯ sheet and the drawer
    for (const [w, h] of [
      [375, 667],
      [390, 844],
      [430, 932],
      [820, 1180],
      [1180, 820]
    ]) {
      await size(w, h);
      for (const th of ['dark', 'light']) {
        await theme(th);
        await A.run(`${tabBtn('chat')}.click(); await wait(200)`);
        await shot(A, `spec-shell-chat-${w}-${th}.png`);
        if (w !== 390) continue;
        await A.run(`${tabBtn('jams')}?.click(); await wait(200)`);
        await shot(A, `spec-shell-jams-${w}-${th}.png`);
        await A.run(`${tabBtn('chat')}.click(); ($('head-more') ?? $('notify-btn')).click(); await wait(300)`);
        await shot(A, `spec-shell-more-${w}-${th}.png`);
        await A.run(`${SHUT} openDrawer(true); await wait(400)`);
        await shot(A, `spec-shell-drawer-${w}-${th}.png`);
        await A.run(SHUT);
      }
    }
    await A.run(`applyTheme()`);

    const got = {};
    for (const [w, h] of [
      [360, 780],
      [430, 932]
    ]) {
      await size(w, h);
      await A.run(`await wait(300)`); // the new size laid out before the first tap
      const r = (got[w] = {});
      // the four tabs, each by a tap
      r.tabs = await A.run(`return [...document.querySelectorAll('.tabs button')].filter((b) => b.checkVisibility()).map((b) => b.textContent).join()`);
      r.tapped = [];
      for (const t of ['voice', 'jams', 'people', 'chat']) if ((await tapOn(tabBtn(t))) && (await A.run(`return document.body.dataset.tab`)) === t) r.tapped.push(t);
      // the top bar: ☰, the channel on one line, Search and ⋯, each 44 x 44; the rest behind ⋯
      r.bar = await A.run(`const shown = [...document.querySelector('.chat-head').querySelectorAll('button')].filter((b) => b.checkVisibility());
        const t = $('channel-title');
        return { ids: shown.map((b) => b.id).join(), sizes: shown.every((b) => { const q = b.getBoundingClientRect(); return q.width >= 44 && q.height >= 44; }), oneLine: (() => { const g = document.createRange(); g.selectNodeContents(t); return new Set([...g.getClientRects()].map((q) => Math.round(q.top))).size === 1; })() }`);
      // ⋯ by a tap: a sheet with 44 px rows; its Notifications row (a tap) opens the bell's sheet
      await tapOn(`$('head-more')`);
      r.more = await A.run(`const m = document.querySelector('.jam-menu[role="menu"]:popover-open'), rows = [...(m?.querySelectorAll('button') ?? [])];
        return { sheet: !!m?.classList.contains('sheet'), rows: rows.map((b) => b.textContent).join(), tall: rows.length > 0 && rows.every((b) => b.getBoundingClientRect().height >= 44) }`);
      await tapOn(`[...document.querySelectorAll('.jam-menu[role="menu"]:popover-open button')].find((b) => b.textContent.startsWith('Notifications'))`);
      r.bell = await A.run(`const m = document.querySelector('.jam-menu[role="menu"]:popover-open'); return !!m?.classList.contains('sheet') && !!m.querySelector('.menu-seg')`);
      await A.run(SHUT);
      // the Jams tab: Scheduled jams, then the songs; a tap on one reaches its button (caught there: openSong is the jam group's)
      await tapOn(tabBtn('jams'));
      r.jams = await A.run(`const s = [...document.querySelectorAll('#jams .jam-song')].find((b) => b.textContent.includes('Spec song'));
        return { song: !!s && s.checkVisibility() && !!s.closest('.jams-tab'), events: $('jams-events')?.checkVisibility() ?? false, flask: document.querySelector('.jams-tab .ui-chip')?.textContent ?? '', dot: (() => { const d = $('jams').appendChild(el('span', { className: 'jam-chat-dot' })), on = getComputedStyle(document.querySelector('.tabs [data-tab="jams"] span'), '::after').content !== 'none'; d.remove(); return on; })(), more: $('head-more').checkVisibility() }`);
      await A.run(`window.specClick = (e) => { window.specHit = e.target; e.stopPropagation(); e.preventDefault(); }; addEventListener('click', specClick, true)`);
      await tapOn(`[...document.querySelectorAll('#jams .jam-song')].find((b) => b.textContent.includes('Spec song'))`);
      r.opens = await A.run(`removeEventListener('click', specClick, true); return !!window.specHit?.closest('.jam-song')?.textContent.includes('Spec song')`);
      // the drawer keeps the rooms and channels: no Jams there
      r.drawer = await A.run(
        `openDrawer(true); await wait(400); const d = $('drawer'), r = { channels: $('channels').checkVisibility(), jams: !!d.querySelector('#jams') || $('jams-head').checkVisibility() }; openDrawer(false); await wait(300); return r`
      );
    }
    check(
      '#649 phone shell: at 360 and 430 px four tabs (Chat, Voice, Jams, People), each switched by a real tap; the top bar ☰, the channel on one line, Search and ⋯, each 44 x 44',
      Object.values(got).every((r) => r.tabs === 'Chat,Voice,Jams,People' && r.tapped.length === 4 && r.bar.ids === 'menu-btn,search-btn,head-more' && r.bar.sizes && r.bar.oneLine),
      JSON.stringify(Object.fromEntries(Object.entries(got).map(([w, r]) => [w, { tabs: r.tabs, tapped: r.tapped, bar: r.bar }])))
    );
    check(
      "#649 phone ⋯: a tap opens a bottom sheet with 44 px rows (Pinned messages, Mentions, Saved messages, Notifications); its Notifications row opens the bell's sheet",
      Object.values(got).every((r) => r.more.sheet && r.more.tall && r.more.rows.startsWith('Pinned messages,Mentions,Saved messages,Notifications') && r.bell),
      JSON.stringify(Object.fromEntries(Object.entries(got).map(([w, r]) => [w, { more: r.more, bell: r.bell }])))
    );
    check(
      '#649 Jams tab: no ⋯ on top, a dot on the tab while a song chat is unread, Scheduled jams, the songs (marked Experimental) and a tap on one reaches it; the drawer has the channels and no Jams',
      Object.values(got).every((r) => r.jams.song && r.jams.events && r.jams.flask === 'Experimental' && !r.jams.more && r.jams.dot && r.opens && r.drawer.channels && !r.drawer.jams),
      JSON.stringify(Object.fromEntries(Object.entries(got).map(([w, r]) => [w, { jams: r.jams, opens: r.opens, drawer: r.drawer }])))
    );
  } finally {
    await A.run(`${SHUT} handle({ t: 'jams', jams: ${JSON.stringify(was.list)} }); ${tabBtn(was.tab ?? 'chat')}.click(); applyTheme()`);
    await size(390, 844);
  }
};
