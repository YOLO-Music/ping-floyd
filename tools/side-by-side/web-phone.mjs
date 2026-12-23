// The web apps on a phone (#1622): the chat, the drawer, the Voice and People tabs and a friend's card.
//   node tools/side-by-side/web.mjs tools/side-by-side/web-phone.mjs --size 390x844 --out <dir>
import base from './people-room.mjs';

const states = async (page, sleep) => {
  await sleep(500);
  await page.shot('chat');
  await page.tap('.menu-btn');
  await sleep(500);
  await page.shot('drawer');
  for (const type of ['touchStart', 'touchEnd']) await page.cdp('Input.dispatchTouchEvent', { type, touchPoints: type === 'touchEnd' ? [] : [{ x: 375, y: 420 }] }); // the scrim
  await sleep(700);
  await page.tap('.tabs button', 'Voice');
  await page.shot('voice');
  await page.tap('.tabs button', 'People');
  await page.shot('people');
  await page.tap(page.app === 'next' ? '.person' : '.members li.tappable, #people li.tappable', 'Jo');
  await sleep(500);
  await page.shot('card');
};
export default { saved: base.saved, room: base.room, today: states, next: states };
