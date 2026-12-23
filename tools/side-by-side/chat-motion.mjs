// The chat's motion, held at the same moments in both (#1622): a message arriving, its menu, the emoji dialog
// opening and closing, typing dots.
const AT = [0, 60, 120, 180];
const row = 'Robin: Rehearsal moved to 8 pm';
let sam;
export default {
  async room(bots, sleep, say) {
    sam = bots.sam;
    await say(bots.robin, 'Rehearsal moved to 8 pm');
  },
  async today(page, sleep) {
    await page.frames('arrive', AT, () => page.run(`const i = $('#chat-input'); i.focus(); document.execCommand('insertText', false, 'on my way'); i.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true })); await new Promise((r) => setTimeout(r, 600))`));
    await sleep(500);
    await page.frames('menu', AT, () => page.run(`const p = $$('#messages li[data-id] p')[0], r = p.getBoundingClientRect(); p.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: r.x + 40, clientY: r.y + 8 }))`));
    for (const type of ['keyDown', 'keyUp']) await page.cdp('Input.dispatchKeyEvent', { type, key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27 });
    await sleep(500);
    await page.frames('dialog', AT, () => page.run(`$('#emoji-btn').click()`));
    await sleep(500);
    await page.frames('closing', [0, 70, 120], () => page.run(`$('#emoji-dialog').close()`));
    await sleep(500);
    await sam.send({ t: 'typing', channel: 'general' });
    await sleep(500);
    await page.frames('typing', [0, 150, 300, 450]);
  },
  next: [
    { do: 'chat', text: 'on my way' }, { do: 'frames', path: 'SHOT/arrive', at: AT },
    { do: 'wait', label: 'Messages', at: 800 },
    { do: 'tap', label: row, button: 'right' }, { do: 'frames', path: 'SHOT/menu', at: AT },
    { do: 'key', key: 'escape' }, { do: 'wait', label: 'Messages', at: 500 },
    { do: 'tap', label: 'Emoji' }, { do: 'frames', path: 'SHOT/dialog', at: AT },
    { do: 'wait', label: 'Messages', at: 500 },
    { do: 'key', key: 'escape' }, { do: 'frames', path: 'SHOT/closing', at: [0, 70, 120] }
  ]
};
