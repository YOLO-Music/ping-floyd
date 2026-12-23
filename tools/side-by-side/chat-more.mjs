// A room emoji, the picture viewer and a direct message (#1622).
const PIC = 'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8DwHwAFBQIAX8jx0gAAAABJRU5ErkJggg==';
let sam;
export default {
  async room({ robin, jo, ...bots }, sleep, say) {
    sam = bots.sam;
    await robin.send({ t: 'emoji', do: 'add', name: 'riff', pic: PIC });
    await sleep(500);
    await say(jo, 'that was :riff: tonight');
    await say(jo, ':riff: :riff:');
  },
  async today(page, sleep) {
    const jpeg = await page.run(`const c = Object.assign(document.createElement('canvas'), { width: 480, height: 270 }), g = c.getContext('2d');
      const f = g.createLinearGradient(0, 0, 480, 270); f.addColorStop(0, '#0ea5e9'); f.addColorStop(1, '#7c3aed'); g.fillStyle = f; g.fillRect(0, 0, 480, 270);
      return c.toDataURL('image/jpeg');`);
    await sam.send({ t: 'chat', channel: 'general', text: '📎 stage.jpg (12 KB)', image: jpeg, w: 480, h: 270 });
    await sleep(1500);
    await page.shot('room');
    await page.run(`$$('#messages img').at(-1).click()`);
    await sleep(900);
    await page.shot('viewer');
    await page.run(`$('#viewer').close()`);
    // a direct message, from the message menu
    await page.run(`const p = $$('#messages li[data-id] p')[0], r = p.getBoundingClientRect(); p.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: r.x + 40, clientY: r.y + 8 }));
      await new Promise((r) => setTimeout(r, 300)); $$('button').find((b) => b.textContent.startsWith('Message Jo') && b.offsetHeight).click()`);
    await sleep(700);
    await page.run(`const i = $('#chat-input'); i.focus(); document.execCommand('insertText', false, 'see you at eight'); i.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }))`);
    await sleep(900);
    await page.shot('dm');
  },
  next: [
    { do: 'wait', label: 'Messages', at: 1500 }, { do: 'shot', path: 'SHOT/room.png' },
    { do: 'tap', label: 'stage.jpg' }, { do: 'wait', label: 'Messages', at: 900 }, { do: 'shot', path: 'SHOT/viewer.png' },
    { do: 'tap', label: 'Close' }, { do: 'wait', label: 'Messages', at: 500 },
    { do: 'tap', label: 'Jo: that was :riff: tonight', button: 'right' }, { do: 'wait', label: 'Messages', at: 500 }, { do: 'tap', label: 'Message Jo' },
    { do: 'wait', label: 'Message', at: 700 }, { do: 'tap', label: 'Message' }, { do: 'type', text: 'see you at eight' }, { do: 'key', key: 'enter' },
    { do: 'wait', label: 'Message', at: 900 }, { do: 'shot', path: 'SHOT/dm.png' }
  ]
};
