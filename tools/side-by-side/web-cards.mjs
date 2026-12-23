// The web apps: chat-cards.mjs's room (CARDS=polls|links), then a hovered message, a reply being typed and the emoji picker.
//   CARDS=links node tools/side-by-side/web.mjs tools/side-by-side/web-cards.mjs --out <dir>
import base from './chat-cards.mjs';

const states = (app) => async (page, sleep) => {
  const li = app === 'today' ? '#messages li[data-id]' : '.messages li.msg';
  await page.shot('room');
  await page.hover(`${li} time`);
  await page.shot('hover');
  await page.tap(app === 'today' ? '#chat-input' : '.composer textarea');
  await page.cdp('Input.insertText', { text: 'see you @Jo, **bring** the capo :gui' });
  await sleep(500);
  await page.shot('typing');
  await page.run(`const i = $(${JSON.stringify(app === 'today' ? '#chat-input' : '.composer textarea')}); i.value = ''; i.dispatchEvent(new Event('input', { bubbles: true }))`);
  await page.tap(app === 'today' ? '#emoji-btn' : '[aria-label="Emoji"]');
  await sleep(500);
  await page.shot('emoji');
};

export default { vars: base.vars, room: base.room, today: states('today'), next: states('next') };
