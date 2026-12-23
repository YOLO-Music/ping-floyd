// The chat's dialogs: emoji, GIF, search, pins, saved, forward, mentions (#1622). CASE=a (default) | b.
const which = process.env.CASE ?? 'a';
const row = 'Sam Rivers: @Alex bring the capo and the **new** strings';
const shot = (name) => [{ do: 'wait', label: 'Messages', at: 900 }, { do: 'shot', path: `SHOT/${name}.png` }];
const esc = [{ do: 'key', key: 'escape' }, { do: 'wait', label: 'Messages', at: 500 }];
export default {
  async room({ robin, sam, jo }, sleep, say) {
    await say(robin, 'Rehearsal moved to **8 pm**, bring the _new_ strings');
    const m = await say(sam, '@Alex bring the capo and the **new** strings');
    await say(jo, 'I can bring the small amp too, it fits in the car');
    await sam.send({ t: 'pin', channel: 'general', id: m.id, pinned: true });
    await robin.send({ t: 'react', channel: 'general', id: m.id, emoji: '👍' });
  },
  async today(page, sleep) {
    const esc = async () => {
      for (const type of ['keyDown', 'keyUp']) await page.cdp('Input.dispatchKeyEvent', { type, key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27 });
      await page.run(`for (const d of $$('dialog[open]')) d.close(); for (const p of $$(':popover-open')) p.hidePopover()`);
      await sleep(400);
    };
    const open = async (name, js) => {
      await page.run(js);
      await sleep(900);
      await page.shot(name);
      await esc();
    };
    const menu = (label) => `const li = $$('#messages li[data-id]')[1], r = li.querySelector('p').getBoundingClientRect(); li.querySelector('p').dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: r.x + 40, clientY: r.y + 8 })); await new Promise((r) => setTimeout(r, 300)); $$('button').find((b) => b.textContent.startsWith('${label}') && b.offsetHeight).click()`;
    if (which === 'a') {
      await open('emoji', `$('#emoji-btn').click()`);
      await open('gif', `$('#gif-btn').click()`);
      await open('search', `$('#search-btn').click(); await new Promise((r) => setTimeout(r, 200)); const i = $$('dialog[open] input').find((x) => x.offsetHeight); i.value = 'strings'; i.dispatchEvent(new Event('input', { bubbles: true }))`);
    } else {
      await open('pins', `$('#pins-btn').click()`);
      await open('mentions', `$('#mentions-btn').click()`);
      await page.run(menu('Save for later'));
      await sleep(400);
      await open('saved', `$('#saved-btn').click()`);
      await open('forward', menu('Forward'));
    }
  },
  get next() {
    if (which === 'a')
      return [
        { do: 'tap', label: 'Emoji' }, ...shot('emoji'), ...esc,
        { do: 'tap', label: 'GIF' }, ...shot('gif'), ...esc,
        { do: 'tap', label: 'Search' }, { do: 'wait', label: 'Messages', at: 500 }, { do: 'type', text: 'strings' }, { do: 'key', key: 'enter', ignored: true }, ...shot('search')
      ];
    return [
      { do: 'tap', label: 'Pinned messages' }, ...shot('pins'), ...esc,
      { do: 'tap', label: 'Mentions' }, ...shot('mentions'), ...esc,
      { do: 'tap', label: row, button: 'right' }, { do: 'wait', label: 'Messages', at: 500 }, { do: 'tap', label: 'Save for later' },
      { do: 'wait', label: 'Messages', at: 500 }, { do: 'tap', label: 'Saved' }, ...shot('saved'), ...esc,
      { do: 'tap', label: row, button: 'right' }, { do: 'wait', label: 'Messages', at: 500 }, { do: 'tap', label: 'Forward' }, ...shot('forward')
    ];
  }
};
