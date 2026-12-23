// Dialogs over the room (#1622): the keyboard shortcuts sheet, What's new, a confirm, the notification menu, the events
// and sound board dialogs. Run with --theme light (or any) to check colours.
const shot = (name) => ({ do: 'shot', path: `SHOT/${name}.png` });
const wait = (ms) => ({ do: 'wait', label: 'Messages', at: ms });
export default {
  async today(page, sleep) {
    const names = await page.run(`return [...document.querySelectorAll('button[aria-label]')].filter((b) => b.offsetHeight).map((b) => b.getAttribute('aria-label')).join(' | ')`);
    console.log('today buttons:', names);
    await page.run(`$('#me-settings').click()`);
    await sleep(500);
    await page.run(`$('#user-settings .set-items button[data-for="us-keys-title"]').click()`);
    await sleep(200);
    await page.run(`$('#user-settings .set-section.shown .us-row button').click()`);
    await sleep(700);
    await page.shot('keys');
    await page.run(`$$('dialog[open]').reverse().forEach((d) => d.close())`);
    await sleep(400);
    await page.run(`$('#me-settings').click()`);
    await sleep(500);
    await page.run(`$('#user-settings .set-nav-foot button.link').click()`);
    await sleep(700);
    await page.shot('news');
    await page.run(`$$('dialog[open]').reverse().forEach((d) => d.close())`);
    await sleep(400);
    await page.run(`$$('button').find((b) => /^Scheduled jams/.test(b.getAttribute('aria-label') || b.title)).click()`);
    await sleep(700);
    await page.shot('events');
    await page.run(`$$('dialog[open]').reverse().forEach((d) => d.close())`);
    await sleep(400);
    await page.run(`$$('button').find((b) => /^Leave this room/.test(b.getAttribute('aria-label') || b.title)).click()`);
    await sleep(700);
    await page.shot('confirm');
    await page.run(`$$('dialog[open]').reverse().forEach((d) => d.close())`);
    await sleep(400);
    await page.run(`$$('button').find((b) => /^Notifications/.test(b.getAttribute('aria-label') || b.title)).click()`);
    await sleep(700);
    await page.shot('bell');
  },
  next: [
    { do: 'tap', label: 'User settings' }, wait(500),
    { do: 'tap', label: 'Keybinds' }, wait(300),
    { do: 'tap', label: 'Open keyboard shortcuts' }, wait(700), shot('keys'),
    { do: 'key', key: 'escape' }, wait(400),
    { do: 'tap', label: 'User settings' }, wait(500),
    { do: 'tap', label: "What's new" }, wait(700), shot('news'),
    { do: 'key', key: 'escape' }, wait(400),
    { do: 'tap', label: 'Scheduled jams' }, wait(700), shot('events'),
    { do: 'key', key: 'escape' }, wait(400),
    { do: 'tap', label: 'Leave this room' }, wait(700), shot('confirm'),
    { do: 'key', key: 'escape' }, wait(400),
    { do: 'tap', label: 'Notifications: Only @mentions' }, wait(700), shot('bell')
  ]
};
