// The web apps' join screen, your status menu, right-click menus, the calendar and every Settings section (#1622), in
// people-room.mjs's room.
//   node tools/side-by-side/web.mjs tools/side-by-side/web-menus.mjs --out <dir>
import base from './people-room.mjs';

const states = (app) => async (page, sleep) => {
  const next = app === 'next';
  const member = next ? '.members .person' : '.members li.tappable';
  const chan = next ? '.sidebar .chan' : '#channels .channel';
  const open = async (name, sel, text = '', button) => {
    await page.tap(sel, text, button);
    await sleep(500);
    await page.shot(name);
    await page.key('Escape');
  };
  await sleep(500);
  if (!next) await open('status-menu', '#me-pic'); // Next's computer layout has no status menu yet
  await open('menu-channel', chan, 'random', 'right');
  await open('menu-member', member, 'Jo', 'right');
  await open('calendar', '[aria-label="Scheduled jams"]');
  await page.tap(next ? '.me-row [aria-label="Settings"]' : '#me-settings');
  await sleep(600);
  const sections = await page.run(`return $$('dialog[open] .set-nav button').filter((b) => b.getClientRects().length).map((b) => b.textContent.trim())`);
  console.log(app, 'sections:', sections.join(' | '));
  for (const [i, s] of sections.entries()) {
    await page.tap('dialog[open] .set-nav button', s);
    await sleep(400);
    await page.shot(`settings-${i}`);
  }
};
const join = async (page, sleep) => {
  await sleep(500);
  await page.shot('join');
};
export default { saved: base.saved, room: base.room, before: { today: join, next: join }, today: states('today'), next: states('next') };
