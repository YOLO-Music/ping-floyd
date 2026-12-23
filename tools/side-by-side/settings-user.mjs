// User settings (#1622), each section in both apps. SECTIONS=a,b picks some; WIDE=0 for the one-column window's list and pages.
const all = { account: ['Profile', 'us-account-title'], sync: ['Account', 'us-sync-title'], notify: ['Notifications', 'us-notify-title'], sounds: ['Sounds', 'us-sounds-title'],
  keys: ['Keybinds', 'us-keys-title'], audio: ['Voice and audio', 'us-audio-title'], look: ['Appearance', 'us-look-title'], app: ['App', 'us-app-title'] };
const names = process.env.SECTIONS?.split(',') ?? Object.keys(all);
export default {
  async today(page, sleep) {
    await page.run(`$('#me-settings').click()`);
    await sleep(600);
    for (const n of names) {
      await page.run(`$('#user-settings .set-items button[data-for="${all[n][1]}"]').click()`);
      await sleep(400);
      await page.shot(n);
    }
  },
  next: [
    { do: 'tap', label: 'User settings' },
    { do: 'wait', label: 'Messages', at: 600 },
    ...names.flatMap((n) => [{ do: 'tap', label: all[n][0] }, { do: 'wait', label: 'Messages', at: 400 }, { do: 'shot', path: `SHOT/${n}.png` }])
  ]
};
