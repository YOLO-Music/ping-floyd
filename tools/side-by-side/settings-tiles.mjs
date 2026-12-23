// The Add magic word dialog's style tiles a while in (#1622): they keep looping in both apps. Real time, not held.
import room from './settings-magic.mjs';
const later = [3000, 9000, 9400, 15000];
export default {
  room: room.room,
  async today(page, sleep) {
    await page.until(`return !$('#settings-btn').hidden`);
    await sleep(3500);
    await page.run(`$('#settings-btn').click()`);
    await sleep(500);
    await page.run(`$('#settings-dialog .set-items button[data-for="set-magic-title"]').click()`);
    await sleep(500);
    await page.run(`$('#set-magic .mw-add').click()`);
    let was = 0;
    for (const ms of later) {
      await sleep(ms - was);
      was = ms;
      await page.shot(`t${ms}`);
    }
  },
  next: [
    ...room.next.slice(0, 7),
    ...later.flatMap((ms, i) => [
      { do: 'wait', label: 'Messages', at: ms - (later[i - 1] ?? 0) },
      { do: 'shot', path: `SHOT/t${ms}.png` }
    ])
  ]
};
