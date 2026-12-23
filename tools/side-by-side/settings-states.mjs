// Hover, keyboard focus and error states (#1622): in User settings and Join another room.
const shot = (name) => ({ do: 'shot', path: `SHOT/${name}.png` });
const wait = (ms) => ({ do: 'wait', label: 'Messages', at: ms });
export default {
  async today(page, sleep) {
    await page.run(`$('#me-settings').click()`);
    await sleep(600);
    await page.hover('#user-settings .set-items button[data-for="us-sounds-title"]');
    await page.shot('hover-nav');
    await page.hover('#us-profile');
    await page.shot('hover-button');
    await page.hover('#user-settings .settings-head .dialog-x');
    await page.shot('hover-close');
    await page.run(`$('#us-profile').focus({ focusVisible: true })`);
    await sleep(400);
    await page.shot('focus-button');
    await page.run(`$('#user-settings .set-items button[data-for="us-notify-title"]').click()`);
    await sleep(400);
    await page.run(`$('#user-settings .set-section.shown .us-dnd').focus({ focusVisible: true })`);
    await sleep(400);
    await page.shot('focus-switch');
    await page.run(`$('#user-settings').close()`);
    await sleep(400);
    await page.run(`$('#rail-add').click()`);
    await sleep(500);
    await page.hover('#room-form .dialog-buttons button[value="join"]');
    await page.shot('hover-primary');
    await page.run(`$('#room-address').value = 'no/such room!'; $('#room-form .dialog-buttons button[value="join"]').click()`);
    await sleep(600);
    await page.shot('error');
  },
  next: [
    { do: 'tap', label: 'User settings' }, wait(600),
    { do: 'hover', label: 'Sounds' }, wait(400), shot('hover-nav'),
    { do: 'hover', label: 'Edit profile' }, wait(400), shot('hover-button'),
    { do: 'hover', label: 'Close settings' }, wait(400), shot('hover-close'),
    // the keyboard: tapping the section's item, then Tab to the first button
    { do: 'key', key: 'escape' }, wait(400), { do: 'tap', label: 'User settings' }, wait(600),
    { do: 'key', key: 'tab' }, wait(400), shot('focus-button'),
    // a fresh opening each time: a tapped item takes no focus here, so Tab starts from the page
    { do: 'key', key: 'escape' }, wait(400), { do: 'tap', label: 'User settings' }, wait(600),
    { do: 'tap', label: 'Notifications' }, wait(400), { do: 'key', key: 'tab' }, wait(400), shot('focus-switch'),
    { do: 'key', key: 'escape' }, wait(400),
    { do: 'tap', label: 'Join another room' }, wait(500),
    { do: 'hover', label: 'Join' }, wait(400), shot('hover-primary'),
    { do: 'type', text: 'no/such room!' }, { do: 'tap', label: 'Join' }, wait(600), shot('error')
  ]
};
