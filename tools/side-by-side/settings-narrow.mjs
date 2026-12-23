// User settings in a window under 900 px (#1622): the list, then sections as pages. Run with --size 800x700.
export default {
  async today(page, sleep) {
    await page.run(`$('#me-settings').click()`);
    await sleep(600);
    await page.shot('list');
    for (const [name, id] of [['look', 'us-look-title'], ['notify', 'us-notify-title']]) {
      await page.run(`$('#user-settings .set-items button[data-for="${id}"]').click()`);
      await sleep(400);
      await page.shot(name);
      await page.run(`$('#user-settings .set-back').click()`);
      await sleep(300);
    }
    await page.run(`const s = $('#user-settings .set-search'); s.focus(); s.value = 'sound'; s.dispatchEvent(new Event('input', { bubbles: true }));`);
    await sleep(300);
    await page.shot('search');
  },
  next: [
    { do: 'tap', label: 'User settings' },
    { do: 'wait', label: 'Messages', at: 600 },
    { do: 'shot', path: 'SHOT/list.png' },
    { do: 'tap', label: 'Appearance' },
    { do: 'wait', label: 'Messages', at: 400 },
    { do: 'shot', path: 'SHOT/look.png' },
    { do: 'tap', label: 'Back to all settings' },
    { do: 'wait', label: 'Messages', at: 300 },
    { do: 'tap', label: 'Notifications' },
    { do: 'wait', label: 'Messages', at: 400 },
    { do: 'shot', path: 'SHOT/notify.png' },
    { do: 'tap', label: 'Back to all settings' },
    { do: 'wait', label: 'Messages', at: 300 },
    { do: 'tap', label: 'Search settings' },
    { do: 'type', text: 'sound' },
    { do: 'wait', label: 'Messages', at: 300 },
    { do: 'shot', path: 'SHOT/search.png' }
  ]
};
