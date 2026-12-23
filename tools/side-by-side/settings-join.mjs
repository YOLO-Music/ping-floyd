// The join screen and the account window over it (#1622), before anyone types.
const shot = (name) => ({ do: 'shot', path: `SHOT/${name}.png` });
export default {
  before: {
    async today(page, sleep) {
      await page.run(`localStorage.removeItem('name'); $('#name').value = ''; $('#address').value = ''; document.activeElement.blur()`);
      await sleep(400);
      await page.shot('join');
      await page.run(`$('#connect-form').requestSubmit()`);
      await sleep(400);
      await page.shot('join-error');
      const opened = await page.run(`const b = $$('#connect-form button').find((b) => /sign in/i.test(b.textContent)); b?.click(); return !!b`);
      if (opened) {
        await sleep(700);
        await page.shot('account');
        await page.run(`$('#account-dialog').close()`);
      }
      await sleep(400);
    },
    next: [
      { do: 'wait', label: 'Your name', at: 600 },
      shot('join'),
      { do: 'tap', label: 'Join' },
      { do: 'wait', label: 'Your name', at: 400 },
      shot('join-error'),
      { do: 'tap', label: 'Sign in · optional, keeps your settings on every device' },
      { do: 'wait', label: 'Your name', at: 700 },
      shot('account'),
      { do: 'key', key: 'escape' },
      { do: 'wait', label: 'Your name', at: 400 }
    ]
  },
  async today() {},
  next: []
};
