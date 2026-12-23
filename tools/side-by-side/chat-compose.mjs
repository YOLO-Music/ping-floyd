// The message box and what opens over the chat: typed, several lines, reply bar, formatting bar, suggestions, hover
// toolbar, tooltip, context menu (#1622). CASE=box (default) | hover picks the screens.
const which = process.env.CASE ?? 'box';
let last;
const shot = (name) => [{ do: 'key', key: 'f19', ignored: true }, { do: 'wait', label: 'Messages', at: 700 }, { do: 'shot', path: `SHOT/${name}.png` }];
const clear = [{ do: 'key', key: 'cmd-a' }, { do: 'key', key: 'backspace' }, { do: 'key', key: 'escape', ignored: true }];
const type = (text) => [{ do: 'tap', label: 'Message' }, { do: 'type', text }];
export default {
  async room({ robin, sam, jo }, sleep, say) {
    await say(robin, 'Rehearsal moved to **8 pm**, bring the _new_ strings');
    last = await say(sam, 'On it, see you all there');
    await say(jo, 'I can bring the small amp too, it fits in the car');
  },
  async today(page, sleep) {
    const set = async (v) => {
      await page.run(`const i = $('#chat-input'); i.focus(); i.value = ${JSON.stringify(v)}; i.dispatchEvent(new Event('input', { bubbles: true })); i.setSelectionRange(i.value.length, i.value.length)`);
      await sleep(400);
    };
    const key = async (k, code, vk) => {
      for (const type of ['keyDown', 'keyUp']) await page.cdp('Input.dispatchKeyEvent', { type, key: k, code, windowsVirtualKeyCode: vk });
    };
    const mid = (sel, i = 0) => page.run(`const b = $$(${JSON.stringify(sel)})[${i}].getBoundingClientRect(); return [b.x + b.width / 2, b.y + b.height / 2]`);
    if (which === 'box') {
      await set('');
      await page.shot('focused');
      await set('A few words typed into the box');
      await page.shot('typed');
      await set('first line\nsecond line\nthird line with **bold** and `code`');
      await page.shot('lines');
      await set('');
      await page.run(`$('.rich-aa').click()`);
      await sleep(400);
      await page.shot('format');
      await page.run(`$('.rich-aa').click()`);
      await set('hello @');
      await page.shot('at');
      await set(':gui');
      await page.shot('colon');
      await set('/');
      await page.shot('slash');
      await set('');
      await page.move(...(await mid('#messages li[data-id] > p', 1)));
      await sleep(300);
      await page.run(`$$('#messages li[data-id]')[1].querySelector('[title^="Reply"], [aria-label^="Reply"]').click()`);
      await sleep(500);
      await page.shot('reply');
    } else {
      await page.move(...(await mid('#messages li[data-id] > p', 1)));
      await sleep(600);
      await page.shot('hover');
      await page.move(...(await mid('#messages li[data-id]:nth-last-child(2) .msg-tools button, #messages li[data-id]:nth-last-child(2) [class*=tools] button', 3)));
      await sleep(900);
      await page.shot('tooltip');
      await page.move(5, 400);
      const [x, y] = await mid('#messages li[data-id] > p', 1);
      await page.click(x, y, 'right');
      await sleep(600);
      await page.shot('menu');
    }
  },
  get next() {
    const row = 'Sam Rivers: On it, see you all there';
    if (which === 'box')
      return [
        { do: 'tap', label: 'Message' }, ...shot('focused'),
        ...type('A few words typed into the box'), ...shot('typed'), ...clear,
        ...type('first line'), { do: 'key', key: 'shift-enter' }, { do: 'type', text: 'second line' }, { do: 'key', key: 'shift-enter' }, { do: 'type', text: 'third line with **bold** and `code`' }, ...shot('lines'), ...clear,
        { do: 'tap', label: 'Formatting' }, ...shot('format'), { do: 'tap', label: 'Formatting', nth: 1 },
        ...type('hello @'), ...shot('at'), ...clear,
        ...type(':gui'), ...shot('colon'), ...clear,
        ...type('/'), ...shot('slash'), ...clear,
        { do: 'hover', label: row }, { do: 'tap', label: 'Reply (R)' }, ...shot('reply')
      ];
    return [
      { do: 'hover', label: row }, { do: 'wait', label: 'Messages', at: 700 }, { do: 'shot', path: 'SHOT/hover.png' },
      { do: 'hover', label: 'Reply (R)' }, { do: 'wait', label: 'Messages', at: 900 }, { do: 'shot', path: 'SHOT/tooltip.png' },
      { do: 'tap', label: row, button: 'right' }, ...shot('menu')
    ];
  }
};
