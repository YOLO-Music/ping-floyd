// The call (#1622): N people in voice (N=1,2,3,5, default 3): tiles, speaking ring, muted, deafened, the sidebar's rows,
// the dock and its menu, the volume popover.
const n = Number(process.env.N ?? 3);
const at = (ms) => ({ do: 'wait', label: 'Call controls', at: ms });
const shot = (name) => [at(700), { do: 'shot', path: `SHOT/${name}.png` }];
const esc = { do: 'key', key: 'escape' };
const hovered = (label, name, nth) => [{ do: 'hover', label, ...(nth !== undefined && { nth }) }, at(1200), { do: 'shot', path: `SHOT/${name}.png` }];

export default {
  async room({ robin, sam, jo, join }, sleep, say) {
    await say(robin, 'Hello');
    const people = [[jo, true, false], [sam, true, true], [robin, false, false]];
    for (const name of ['Pat', 'Lee'].slice(0, Math.max(0, n - 4))) people.push([await join(name, [], 'demo', `10.0.1.${people.length}`), false, false]);
    for (const [c, muted, deafened] of people.slice(0, n - 1)) {
      await c.send({ t: 'voice', joined: true, channel: 'lounge' });
      if (muted || deafened) await c.send({ t: 'mic', muted, deafened });
    }
  },
  async today(page, sleep) {
    const rect = (s, text = '') =>
      page.run(`const e = $$(${JSON.stringify(s)}).find((x) => (x.textContent + x.ariaLabel + x.title).includes(${JSON.stringify(text)})); if (!e) return null; const r = e.getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]`);
    const hover = async (name, s, text) => {
      const p = await rect(s, text);
      if (!p) return console.log('today: nothing for', name);
      await page.move(...p);
      await sleep(1200);
      await page.shot(name);
      await page.move(640, 400);
    };
    const click = async (name, s, text) => {
      const p = await rect(s, text);
      if (!p) return console.log('today: nothing for', name);
      await page.click(...p);
      await sleep(900);
      await page.shot(name);
      for (const type of ['keyDown', 'keyUp']) await page.cdp('Input.dispatchKeyEvent', { type, key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27 });
      await sleep(500);
    };
    await page.run(`$('#voice-channel').click()`);
    await page.until(`return $$('.ptile').length >= ${n}`);
    await sleep(2500);
    await page.move(640, 400);
    await page.shot('call');
    await page.run(`for (const e of $$('.ptile, .voice-members li')) if (e.textContent.includes('Jo')) e.classList.add('speaking')`);
    await sleep(500);
    await page.shot('speaking');
    await page.run(`for (const e of $$('.speaking')) e.classList.remove('speaking')`);
    if (n === 3) {
      await hover('hover-tile', '.ptile', 'Sam');
      await hover('hover-row', '.voice-members li', 'Sam');
      await hover('hover-mute', '#mute-btn');
      await hover('hover-leave', '#leave-btn');
      await click('ears', '.ptile', 'Sam');
      await click('more', '#more-btn');
      await page.run(`$('#mute-btn').click()`);
      await sleep(900);
      await page.shot('muted');
      await page.run(`$('#mute-btn').click()`);
    }
    await page.run(`$('#leave-btn').click()`);
    await sleep(800);
  },
  next: [
    { do: 'tap', label: 'Join voice: lounge' },
    at(3000),
    ...shot('call'),
    { do: 'speak', who: ['Jo'] },
    ...shot('speaking'),
    { do: 'speak', who: [] },
    ...(n === 3
      ? [
          ...hovered('Sam Rivers: volume, mute', 'hover-tile', 1),
          ...hovered('Sam Rivers: volume, mute', 'hover-row', 0),
          ...hovered('Mute', 'hover-mute'),
          ...hovered('Leave voice', 'hover-leave'),
          { do: 'tap', label: 'Sam Rivers: volume, mute', nth: 1 },
          ...shot('ears'),
          esc,
          { do: 'tap', label: 'More' },
          ...shot('more'),
          esc,
          { do: 'tap', label: 'Mute' },
          ...shot('muted')
        ]
      : [])
  ]
};
