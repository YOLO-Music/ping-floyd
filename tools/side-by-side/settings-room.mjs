// Room settings as an admin (#1622): Robin (first in, the admin) promotes every Alex that joins, in both apps.
// SECTIONS=a,b picks some. Magic words get two words of their own, so the list, chips and dialog show.
const all = {
  room: ['Name and picture', 'set-look-title'], channels: ['Text channels', 'set-text-title'], voice: ['Voice channels', 'set-voice-title'],
  emoji: ['Room emoji', 'set-emoji-title'], stickers: ['Stickers', 'set-stickers-title'], magic: ['Magic words', 'set-magic-title'],
  storage: ['Jam storage', 'set-drive-title'], members: ['Members', 'set-members-title'], who: ['Who can join', 'set-open-title'],
  password: ['Password', 'set-password-title'], bans: ['Bans', 'set-bans-title'], danger: ['Danger zone', 'set-danger-title']
};
export const promote = (bots) =>
  bots.robin.ws.addEventListener('message', ({ data }) => {
    if (data[0] !== '{') return;
    const m = JSON.parse(data);
    for (const x of m.t === 'members' ? m.members : []) if (x.name === 'Alex' && !x.admin) bots.robin.send({ t: 'admin', do: 'admin', id: x.id });
  });
export const words = async (robin) => {
  await robin.send({ t: 'admin', do: 'magic', op: 'save', word: 'purple monkey', style: 'rain', emoji: ['🐒', '🍌'], sound: 'pop' });
  await robin.send({ t: 'admin', do: 'magic', op: 'save', word: 'earthquake', style: 'shake', emoji: ['🎸'], sound: '' });
};
const names = process.env.SECTIONS?.split(',') ?? Object.keys(all);
export default {
  async room(bots, sleep, say) {
    promote(bots);
    await say(bots.robin, 'Rehearsal moved to **8 pm**');
    await words(bots.robin);
  },
  async today(page, sleep) {
    await page.until(`return !$('#settings-btn').hidden`);
    await sleep(3500); // the "is now an admin" notice goes
    await page.run(`$('#settings-btn').click()`);
    await sleep(700);
    for (const n of names) {
      const has = await page.run(`const b = $('#settings-dialog .set-items button[data-for="${all[n][1]}"]'); b?.click(); return !!b`);
      if (!has) {
        console.log('today has no section', n, await page.run(`return $$('#settings-dialog .set-items button').map((b) => b.dataset.for + ':' + b.textContent).join(' ')`));
        continue;
      }
      await sleep(500);
      await page.shot(n);
    }
  },
  next: [
    { do: 'wait', label: 'Room settings', for: 8000 },
    { do: 'wait', label: 'Messages', at: 3500 },
    { do: 'tap', label: 'Room settings' },
    { do: 'wait', label: 'Messages', at: 700 },
    ...names.flatMap((n) => [
      ...(['members', 'who', 'password', 'bans', 'danger'].includes(n) ? [{ do: 'scroll', label: 'Magic words', by: [0, -400] }] : []), // the list is taller than the window
      { do: 'tap', label: all[n][0] }, { do: 'wait', label: 'Messages', at: 500 }, { do: 'shot', path: `SHOT/${n}.png` }])
  ]
};
