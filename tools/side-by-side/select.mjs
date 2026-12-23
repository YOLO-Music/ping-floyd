// Selected text in the messages, the message box and a field, and the keyboard's ring (#1622): the highlight differs by OS.
let sam;
const jo = 'Jo: I can bring the small amp too, it fits in the car';
const mod = process.platform === 'win32' ? 'ctrl' : 'cmd';
const shot = (name) => [{ do: 'key', key: 'f19', ignored: true }, { do: 'shot', path: `SHOT/${name}.png` }];
export default {
  async room({ robin, sam: s, jo: j }, sleep, say) {
    await say(robin, 'Rehearsal moved to **8 pm**, bring the _new_ strings');
    const link = await say(s, 'On it! See https://example.com/setlist ||secret plan|| `code` @Jo');
    sam = `Sam Rivers: ${link.text}`;
    await s.send({ t: 'react', channel: 'general', id: link.id, emoji: '👍' });
    await say(j, 'I can bring the small amp too, it fits in the car', { reply: { id: link.id, name: 'Sam Rivers', text: link.text } });
  },
  async today(page, sleep) {
    const at = (i) => page.run(`const b = $$('#messages li[data-id] > p')[${i}].getBoundingClientRect(); return [b.x, b.y]`);
    const [a, b] = [await at(1), await at(2)];
    const ev = (type, x, y) => page.cdp('Input.dispatchMouseEvent', { type, x, y, button: 'left', buttons: type === 'mouseReleased' ? 0 : 1, clickCount: 1 });
    await ev('mousePressed', a[0] + 2, a[1] + 10);
    await ev('mouseMoved', b[0] + 200, b[1] + 12);
    await ev('mouseReleased', b[0] + 200, b[1] + 12);
    await sleep(300);
    await page.shot('drag');
    await page.run(`getSelection().removeAllRanges(); $('#chat-input').focus(); $('.rich-aa').click(); const i = $('#chat-input'); i.value = '> quoted and ||hidden|| [link](https://example.com) and words'; i.dispatchEvent(new Event('input', { bubbles: true })); i.setSelectionRange(2, 18);`);
    await sleep(400);
    await page.shot('compose');
    await page.run(`const i = $('#chat-input'); i.value = ''; i.dispatchEvent(new Event('input', { bubbles: true })); i.blur(); $('.rich-aa').click();`);
    for (const type of ['keyDown', 'keyUp']) await page.cdp('Input.dispatchKeyEvent', { type, key: 'Tab', code: 'Tab', windowsVirtualKeyCode: 9 });
    await page.run(`$('#messages .reaction').focus({ focusVisible: true })`);
    await sleep(300);
    await page.shot('ring');
    await page.run(`$('#me-pic').click()`);
    await sleep(500);
    await page.run(`$$('button').find((b) => b.textContent.includes('custom status')).click()`);
    await sleep(600);
    await page.run(`const i = $$('dialog[open] input').find((x) => x.offsetHeight); i.value = 'Restringing all night'; i.focus(); i.select();`);
    await sleep(300);
    await page.shot('field');
  },
  // read after `room`, which names Sam's row
  get next() {
    return [
      { do: 'drag', label: sam, offset: [74, 38], to: { label: jo, offset: [272, 56] } },
      ...shot('drag'),
      { do: 'tap', label: 'Message' },
      { do: 'tap', label: 'Formatting' },
      { do: 'tap', label: 'Message' },
      { do: 'type', text: '> quoted and ||hidden|| [link](https://example.com) and words' },
      { do: 'key', key: `${mod}-a` },
      ...shot('compose'),
      { do: 'key', key: 'backspace' },
      { do: 'tap', label: 'Formatting', nth: 1 },
      { do: 'key', key: 'shift-tab' },
      { do: 'key', key: 'shift-tab' },
      ...shot('ring'),
      { do: 'tap', label: 'Your status' },
      { do: 'wait', label: 'Messages', at: 600 },
      { do: 'tap', label: 'Set a custom status' },
      { do: 'wait', label: 'Messages', at: 800 },
      { do: 'tap', label: 'Custom status' },
      { do: 'type', text: 'Restringing all night' },
      { do: 'key', key: `${mod}-a` },
      ...shot('field')
    ];
  }
};
