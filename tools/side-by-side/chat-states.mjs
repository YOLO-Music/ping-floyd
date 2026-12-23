// The chat's states (#1622): typing, spoiler, chat fonts, scrolled up (jump pill), the new-messages bar and New line.
// FONT=serif|mono|readable picks the chat font.
let sam;
const burst = async () => {
  for (let i = 1; i <= 6; i++) await sam.send({ t: 'chat', channel: 'general', text: `new one ${i}` });
};
const typing = () => {
  const t = setInterval(() => sam.send({ t: 'typing', channel: 'general' }), 1500);
  t.unref();
  return t;
};
export default {
  font: process.env.FONT,
  async room(bots, sleep, say) {
    sam = bots.sam;
    for (let i = 1; i <= 8; i++) await say(i % 2 ? bots.robin : bots.jo, `message ${i}:\nthe quick brown fox\njumps over\nthe lazy dog`);
    await say(bots.jo, 'the set ends with ||a surprise encore|| tonight, `capo 2`, **bold** and _slanted_');
  },
  async today(page, sleep) {
    const t = typing();
    await sleep(1800);
    await page.shot('room');
    await page.run(`$('#messages .spoiler')?.click()`);
    await sleep(300);
    await page.shot('spoiler');
    await page.run(`$('#messages').scrollTop = 0`);
    await sleep(600);
    await page.shot('up');
    clearInterval(t);
    await page.run(`$('#messages').scrollTop = 1e9; $$('#channels button').find((b) => b.textContent.includes('random')).click()`);
    await sleep(500);
    await burst();
    await sleep(800);
    await page.run(`$$('#channels button').find((b) => b.textContent.includes('general')).click()`);
    await sleep(900);
    await page.shot('new');
  },
  get next() {
    // Next starts now: typing goes on through its first shots; the new messages come while it is in #random.
    // side.mjs also reads this before the room is made (no `sam` yet): arm nothing then
    if (sam) {
      const t = typing();
      setTimeout(async () => {
        clearInterval(t);
        await burst();
      }, 14000).unref();
    }
    return [
      { do: 'shot', path: 'SHOT/room.png' },
      // no step reveals the spoiler: Next's has no accessibility label to tap
      { do: 'scroll', label: 'Messages', by: [0, 5000] }, { do: 'wait', label: 'Messages', at: 800 }, { do: 'shot', path: 'SHOT/up.png' },
      { do: 'scroll', label: 'Messages', by: [0, -5000] }, { do: 'tap', label: '# random' },
      { do: 'wait', label: 'Messages', at: 16000 }, { do: 'tap', label: '# general, unread' }, { do: 'wait', label: 'Messages', at: 900 }, { do: 'shot', path: 'SHOT/new.png' }
    ];
  }
};
