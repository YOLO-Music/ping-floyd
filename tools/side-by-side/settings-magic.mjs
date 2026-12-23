// The magic word dialog (#1622): Add, then Edit "earthquake" (Shake picked), with its looping tiles at set moments.
import room, { promote, words } from './settings-room.mjs';
const at = [0, 110, 225, 700, 1500];
export default {
  async room(bots, sleep, say) {
    promote(bots);
    await say(bots.robin, 'Rehearsal moved to **8 pm**');
    await words(bots.robin);
  },
  async today(page, sleep) {
    await page.until(`return !$('#settings-btn').hidden`);
    await sleep(3500);
    await page.run(`$('#settings-btn').click()`);
    await sleep(500);
    await page.run(`$('#settings-dialog .set-items button[data-for="set-magic-title"]').click()`);
    await sleep(500);
    await page.run(`$('#set-magic .mw-add').click()`);
    await sleep(700);
    await page.shot('add');
    await page.run(`$('#magic-cancel').click()`);
    await sleep(400);
    await page.run(`$('#set-magic button[aria-label="More for earthquake"]').click()`);
    await sleep(300);
    await page.shot('menu');
    await page.run(`$$('.jam-menu button, [role=menuitem]').find((b) => b.textContent.trim() === 'Edit').click()`);
    await sleep(700);
    await page.frames('edit', at);
  },
  next: [
    { do: 'wait', label: 'Room settings', for: 8000 },
    { do: 'wait', label: 'Messages', at: 3500 },
    { do: 'tap', label: 'Room settings' },
    { do: 'wait', label: 'Messages', at: 500 },
    { do: 'tap', label: 'Magic words' },
    { do: 'wait', label: 'Messages', at: 500 },
    { do: 'tap', label: 'Add magic word' },
    { do: 'wait', label: 'Messages', at: 700 },
    { do: 'shot', path: 'SHOT/add.png' },
    { do: 'key', key: 'escape' },
    { do: 'wait', label: 'Messages', at: 400 },
    { do: 'tap', label: 'More for earthquake' },
    { do: 'wait', label: 'Messages', at: 300 },
    { do: 'shot', path: 'SHOT/menu.png' },
    { do: 'tap', label: 'Edit' },
    { do: 'wait', label: 'Messages', at: 700 },
    { do: 'frames', path: 'SHOT/edit', at }
  ]
};
