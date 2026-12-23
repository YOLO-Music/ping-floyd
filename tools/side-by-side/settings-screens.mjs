// The other dialogs and popovers (#1622): Edit profile, the status dialog, Join another room, Scheduled jams with a jam
// in it, the open Audio quality picker and the theme's info popover.
const shot = (name) => ({ do: 'shot', path: `SHOT/${name}.png` });
const wait = (ms) => ({ do: 'wait', label: 'Messages', at: ms });
const esc = { do: 'key', key: 'escape' };
export default {
  async room(bots, sleep, say) {
    await say(bots.robin, 'Rehearsal moved to **8 pm**');
    await bots.robin.send({ t: 'event', do: 'add', title: 'Thursday jam', when: Date.now() + 26 * 3600e3, voice: 'lounge' });
  },
  async today(page, sleep) {
    const closeAll = async () => {
      await page.run(`$$('[popover]:popover-open').forEach((p) => p.hidePopover()); $$('dialog[open]').reverse().forEach((d) => d.close())`);
      await sleep(400);
    };
    const settings = async (id) => {
      await page.run(`$('#me-settings').click()`);
      await sleep(400);
      if (id) await page.run(`$('#user-settings .set-items button[data-for="${id}"]').click()`);
      await sleep(300);
    };
    await settings();
    await page.run(`$('#us-profile').click()`);
    await sleep(700);
    await page.shot('profile');
    await closeAll();
    await settings();
    await page.run(`$('#us-status').click()`);
    await sleep(700);
    await page.shot('status');
    await closeAll();
    await page.run(`$('#rail-add').click()`);
    await sleep(700);
    await page.shot('join');
    await closeAll();
    await page.run(`$('#events-btn').click()`);
    await sleep(700);
    await page.shot('events');
    await closeAll();
    await settings('us-audio-title');
    await page.run(`$('#user-settings .set-section.shown button.ui-picker').click()`);
    await sleep(600);
    await page.shot('picker');
    await closeAll();
    await settings('us-look-title');
    await page.run(`$('#user-settings .set-section.shown button.ui-info').click()`);
    await sleep(600);
    await page.shot('info');
  },
  next: [
    { do: 'tap', label: 'User settings' }, wait(500),
    { do: 'tap', label: 'Edit profile' }, wait(700), shot('profile'), esc, wait(400),
    { do: 'tap', label: 'User settings' }, wait(500),
    { do: 'tap', label: 'Set status' }, wait(700), shot('status'), esc, wait(400),
    { do: 'tap', label: 'Join another room' }, wait(700), shot('join'), esc, wait(400),
    { do: 'tap', label: 'Scheduled jams' }, wait(700), shot('events'), esc, wait(400),
    { do: 'tap', label: 'User settings' }, wait(500),
    { do: 'tap', label: 'Voice and audio' }, wait(400),
    { do: 'tap', label: 'Audio quality: Max' }, wait(600), shot('picker'), esc, wait(300),
    { do: 'tap', label: 'Appearance' }, wait(400),
    { do: 'tap', label: 'About this', nth: 0 }, wait(600), shot('info')
  ]
};
