// Motion (#1622): the same moments of each way in and out, held in both apps. Pictures are <name>-<ms>.png.
// CASE=call: a call's (a new tile, speaking, the dock's tooltip, the volume popover); else what opens over the room.
const call = process.env.CASE === 'call';
const mod = process.platform === 'win32' ? 'ctrl' : 'cmd';
const at = (label, ms) => ({ do: 'wait', label, at: ms, for: 25000 });
const frames = (name, times, ...act) => [{ do: 'hold' }, ...act, { do: 'frames', path: `SHOT/${name}`, at: times }, at(call ? 'Call controls' : 'demo, this room', 500)];
const IN = [0, 40, 80, 160]; // t-2
const DLG = [0, 60, 120, 240]; // t-3
const OUT = [0, 40, 80, 120]; // t-out, t-1
const RING = [0, 30, 80, 200];

// once Alex is in the room again, as someone new (Next): `later` after a moment
async function whenNext(robin, sleep, before, voice, later) {
  let who;
  for (let m; !who && (m = await robin.next('members', 90000)); ) {
    who = m.members.find((x) => x.name === 'Alex' && x.id !== before && (!voice || x.voice));
  }
  if (!who) return console.log('today: Next never came');
  await sleep(8000); // Next's first steps wait for it
  await later(who);
}

export default {
  async room({ robin, sam }, sleep, say) {
    await say(robin, 'Hello');
    await say(sam, 'Hi');
    await robin.send({ t: 'voice', joined: true, channel: 'lounge' });
  },
  async today(page, sleep, { robin, sam }) {
    const rect = (s, text = '') =>
      page.run(`const e = $$(${JSON.stringify(s)}).find((x) => (x.textContent + x.ariaLabel + x.title).includes(${JSON.stringify(text)})); if (!e) return null; const r = e.getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]`);
    const click = async (s, text) => {
      const p = await rect(s, text);
      if (!p) return console.log('today: nothing for', s, text);
      await page.click(...p);
    };
    const hover = async (s, text) => page.move(...(await rect(s, text)));
    const escape = async () => {
      for (const type of ['keyDown', 'keyUp']) await page.cdp('Input.dispatchKeyEvent', { type, key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27 });
    };
    const rest = async () => {
      await page.move(640, 400);
      await sleep(700);
    };
    const ring = async () => {
      const m = await robin.next('members', 1000).catch(() => null);
      let alex = m?.members.find((x) => x.name === 'Alex');
      for (let n; (n = await robin.next('members', 100).catch(() => null)); ) alex = n.members.find((x) => x.name === 'Alex') ?? alex;
      return alex;
    };
    if (!call) {
      const mod = process.platform === 'darwin' ? 4 : 2;
      await page.run(`document.activeElement.blur()`); // in the message box, Cmd+K is "add a link"
      await page.frames('switcher', DLG, async () => {
        for (const type of ['keyDown', 'keyUp']) await page.cdp('Input.dispatchKeyEvent', { type, key: 'k', code: 'KeyK', windowsVirtualKeyCode: 75, modifiers: mod });
      });
      await escape();
      await rest();
      await page.frames('status-menu', IN, () => click('#me-pic'));
      await page.frames('status-menu-out', OUT, escape);
      await rest();
      await page.frames('card', DLG, () => click('#app li.tappable .row-btn', 'Sam Rivers'));
      await page.frames('card-out', OUT, escape);
      await rest();
      await page.frames('fold', OUT, () => click('#guests-title'));
      await click('#guests-title');
      await rest();
      await page.frames('add-hover', OUT, () => hover('.rail-add'));
      await rest();
      const who = await ring();
      await page.frames('ring', DLG, async () => {
        await robin.send({ t: 'ring', to: who.id });
        await page.until(`return $('#ring-dialog').open`);
      });
      await page.frames('ring-out', OUT, () => click('#ring-decline'));
      await rest();
      whenNext(robin, sleep, who.id, false, (alex) => robin.send({ t: 'ring', to: alex.id })).catch(() => {});
      return;
    }
    const before = (await ring())?.id;
    await page.run(`$('#voice-channel').click()`);
    await sleep(2500);
    await rest();
    await page.frames('tile', DLG, async () => {
      await sam.send({ t: 'voice', joined: true, channel: 'lounge' });
      await page.until(`return $$('.ptile').length === 3`);
    });
    await rest();
    const mark = (on) => () => page.run(`for (const e of $$('.ptile, .voice-members li')) if (e.textContent.includes('Sam')) e.classList.toggle('speaking', ${on})`);
    await page.frames('speak-in', RING, mark(true));
    await sleep(400);
    await page.frames('speak-out', DLG, mark(false));
    await rest();
    await page.frames('tooltip', [300, 340, 390, 480], () => hover('#mute-btn'));
    await rest();
    await page.frames('ears', DLG, () => click('.ptile', 'Sam'));
    await page.frames('ears-out', OUT, escape);
    await sam.send({ t: 'voice', joined: false });
    await click('#leave-btn');
    await sleep(800);
    whenNext(robin, sleep, before, true, () => sam.send({ t: 'voice', joined: true, channel: 'lounge' })).catch(() => {});
  },
  next: call
    ? [
        { do: 'tap', label: 'Join voice: lounge' },
        at('Call controls', 3000),
        { do: 'hold' },
        { do: 'wait', label: 'Sam Rivers: volume, mute', nth: 1, for: 30000 },
        { do: 'frames', path: 'SHOT/tile', at: DLG },
        at('Call controls', 1500),
        ...frames('speak-in', RING, { do: 'speak', who: ['Sam Rivers'] }),
        ...frames('speak-out', DLG, { do: 'speak', who: [] }),
        // gpui's wait for a tooltip is its own, so this one's times count from when it shows
        { do: 'hold' },
        { do: 'hover', label: 'Mute' },
        at('Call controls', 900),
        { do: 'frames', path: 'SHOT/tooltip', at: [0, 40, 90, 180] },
        { do: 'hover', label: 'Call controls' },
        at('Call controls', 600),
        ...frames('ears', DLG, { do: 'tap', label: 'Sam Rivers: volume, mute', nth: 1 }),
        ...frames('ears-out', OUT, { do: 'key', key: 'escape' })
      ]
    : [
        { do: 'hold' },
        { do: 'wait', label: 'Decline', for: 30000 },
        { do: 'frames', path: 'SHOT/ring', at: DLG },
        ...frames('ring-out', OUT, { do: 'tap', label: 'Decline' }),
        ...frames('switcher', DLG, { do: 'key', key: `${mod}-k` }),
        { do: 'key', key: 'escape' },
        at('demo, this room', 500),
        ...frames('status-menu', IN, { do: 'tap', label: 'Your status' }),
        ...frames('status-menu-out', OUT, { do: 'key', key: 'escape' }),
        ...frames('card', DLG, { do: 'tap', label: 'Sam Rivers' }),
        ...frames('card-out', OUT, { do: 'key', key: 'escape' }),
        ...frames('fold', OUT, { do: 'tap', label: 'Guests — 4' }),
        { do: 'tap', label: 'Guests — 4' },
        at('demo, this room', 500),
        ...frames('add-hover', OUT, { do: 'hover', label: 'Join another room' })
      ]
};
