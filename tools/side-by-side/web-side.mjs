// The web apps' sidebar, member list, a person's card, your status menu and a call (#1622), in people-room.mjs's room.
//   node tools/side-by-side/web.mjs tools/side-by-side/web-side.mjs --out <dir>
import base from './people-room.mjs';

const states = (app) => async (page, sleep) => {
  const next = app === 'next';
  const member = next ? '.members .person' : '.members li.tappable';
  await sleep(500);
  await page.shot('room');
  await page.hover(next ? '.sidebar .chan' : '#channels .channel', 'gear');
  await page.shot('hover-channel');
  await page.tap(member, 'Jo');
  await sleep(500);
  await page.shot('card');
  await page.key('Escape');
  await page.tap(member, 'Alex');
  await sleep(500);
  await page.shot('card-me');
  await page.key('Escape');
  await page.tap(next ? '.voice-chan' : '.voice-channel', 'Lounge');
  if (next) await page.tap('.join-voice'); // Next previews the channel first
  await sleep(2500);
  await page.move(640, 400);
  await page.shot('call');
  if (next) await page.tap('.sidebar .chan', 'general');
  else await page.tap('#channels .channel', 'general');
  await sleep(600);
  await page.shot('chat-in-call');
};
export default { saved: base.saved, room: base.room, today: states('today'), next: states('next') };
