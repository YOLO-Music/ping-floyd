// What opens over the room about people and channels (#1622): a person's card (online, idle with a picture), your status
// menu and status dialog, the right-click menus of a channel, a voice channel, a room and a member, the quick switcher.
const at = (ms) => ({ do: 'wait', label: 'Messages', at: ms });
const shot = (name) => [at(800), { do: 'shot', path: `SHOT/${name}.png` }];
const esc = [{ do: 'key', key: 'escape' }, at(400)];
const mod = process.platform === 'win32' ? 'ctrl' : 'cmd';

export default {
  async room({ robin, sam }, sleep, say) {
    await say(robin, 'Hello');
    await say(sam, 'Hi');
  },
  async today(page, sleep) {
    const rect = (s, text = '') =>
      page.run(`const e = $$(${JSON.stringify(s)}).find((x) => (x.textContent + x.ariaLabel + x.title).includes(${JSON.stringify(text)})); if (!e) return null; const r = e.getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]`);
    const key = async (k, code, vk, modifiers = 0) => {
      for (const type of ['keyDown', 'keyUp']) await page.cdp('Input.dispatchKeyEvent', { type, key: k, code, windowsVirtualKeyCode: vk, modifiers });
    };
    const open = async (name, s, text, button = 'left') => {
      const p = await rect(s, text);
      if (!p) return console.log('today: nothing for', name);
      await page.click(...p, button);
      await sleep(900);
      await page.shot(name);
      await key('Escape', 'Escape', 27);
      await sleep(500);
    };
    await open('card', '#app li.tappable .row-btn', 'Sam Rivers');
    await open('card-pic', '#app li.tappable .row-btn', 'Robin');
    await open('status-menu', '#me-pic');
    await page.run(`$('#me-pic').click()`);
    await sleep(500);
    await page.run(`$$('button').find((b) => b.textContent.includes('custom status'))?.click()`);
    await sleep(900);
    await page.shot('status-dialog');
    await key('Escape', 'Escape', 27);
    await sleep(500);
    await open('menu-channel', '#channels .channel', 'random', 'right');
    await open('menu-voice', '#voice-channel', '', 'right');
    await open('menu-room', '.rail-room', 'demo', 'right');
    await open('menu-member', '#app li.tappable .row-btn', 'Jo', 'right');
    await key('k', 'KeyK', 75, process.platform === 'darwin' ? 4 : 2);
    await sleep(800);
    await page.shot('switcher');
  },
  next: [
    { do: 'tap', label: 'Sam Rivers' },
    ...shot('card'),
    ...esc,
    { do: 'tap', label: 'Robin' },
    ...shot('card-pic'),
    ...esc,
    { do: 'tap', label: 'Your status' },
    ...shot('status-menu'),
    { do: 'tap', label: 'Set a custom status' },
    ...shot('status-dialog'),
    ...esc,
    { do: 'tap', label: '# random', button: 'right' },
    ...shot('menu-channel'),
    ...esc,
    { do: 'tap', label: 'Join voice: lounge', button: 'right' },
    ...shot('menu-voice'),
    ...esc,
    { do: 'tap', label: 'demo, this room', button: 'right' },
    ...shot('menu-room'),
    ...esc,
    { do: 'tap', label: 'Jo', button: 'right' },
    ...shot('menu-member'),
    ...esc,
    { do: 'key', key: `${mod}-k` },
    ...shot('switcher')
  ]
};
