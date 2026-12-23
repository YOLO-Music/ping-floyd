// The invite-link toast, then the sound board in a call (#1622). Test copies are muted and use a fake microphone.
const shot = (name) => ({ do: 'shot', path: `SHOT/${name}.png` });
const wait = (ms) => ({ do: 'wait', label: 'Messages', at: ms });
export default {
  async today(page, sleep) {
    await page.run(`$$('button').find((b) => /^Invite people|^Copy invite/.test(b.getAttribute('aria-label') || b.title)).click()`);
    await sleep(700);
    await page.shot('toast');
    await page.run(`$$('dialog[open]').reverse().forEach((d) => d.close())`);
    await page.run(`$$('#voice-channels button, .voice-channel button, button').find((b) => /lounge/i.test(b.textContent)).click()`);
    await sleep(2500);
    await page.shot('call');
    await page.run(`$('#sound-btn').click()`);
    await sleep(800);
    await page.shot('board');
  },
  next: [
    { do: 'tap', label: 'Copy invite link' }, wait(700), shot('toast'),
    { do: 'tap', label: 'Join voice: lounge' }, { do: 'wait', label: 'Soundboard', at: 3500 }, shot('call'),
    { do: 'tap', label: 'Soundboard' }, { do: 'wait', label: 'Leave voice', at: 4600 }, shot('board')
  ]
};
