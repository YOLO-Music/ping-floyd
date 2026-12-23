// What a call does to you from outside (#1622): a friend's ring, a share behind its Watch card with LIVE on their row,
// a folded group, a muted channel and your own row with a custom status.
const at = (ms) => ({ do: 'wait', label: 'Messages', at: ms });
const shot = (name) => [at(900), { do: 'shot', path: `SHOT/${name}.png` }];

// rings Alex from voice once they are in the room
async function ring(robin, sleep, next = false) {
  // for Next: skip the queued rosters until today's page has left the room
  if (next) for (let m; (m = await robin.next('members', 60000)) && m.members.some((x) => x.name === 'Alex'); );
  for (let m; (m = await robin.next('members', 60000)); ) {
    const alex = m.members.find((x) => x.name === 'Alex');
    if (!alex) continue;
    await sleep(1500);
    return robin.send({ t: 'ring', to: alex.id });
  }
}

// today's share tile as call-media.ts addTile and watchCard build it (a bot has no media), and LIVE on the sharer's row
const FAKE_SHARE = `const el = (t, c, ...k) => { const e = document.createElement(t); e.className = c; e.append(...k); return e; };
  const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg'); svg.setAttribute('class', 'icon');
  const use = document.createElementNS('http://www.w3.org/2000/svg', 'use'); use.setAttribute('href', '#i-external-link'); svg.append(use);
  const tile = el('figure', 'tile unwatched', el('video', ''), el('figcaption', '', "Robin's screen"), el('button', 'share-pop', svg),
    el('div', 'watch-card', el('p', '', 'Robin is sharing their screen'), el('button', '', 'Watch')));
  $('#stage').append(tile); $('#stage').hidden = false; $('#call').hidden = false; $('#call').classList.add('sharing');
  document.body.dataset.view = 'call';
  setInterval(() => { for (const b of $$('.voice-members li .live-pill')) b.hidden = false; }, 50);`; // the 2 s poll hides it again

export default {
  async room({ robin, sam }, sleep, say) {
    await say(robin, 'Hello');
    await say(sam, 'Hi');
    await robin.send({ t: 'voice', joined: true, channel: 'lounge' });
  },
  async today(page, sleep, { robin }) {
    const rect = (s, text = '') =>
      page.run(`const e = $$(${JSON.stringify(s)}).find((x) => (x.textContent + x.ariaLabel + x.title).includes(${JSON.stringify(text)})); if (!e) return null; const r = e.getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]`);
    const click = async (s, text, button = 'left') => {
      const p = await rect(s, text);
      if (!p) return console.log('today: nothing for', s, text);
      await page.click(...p, button);
      await sleep(600);
    };
    await ring(robin, sleep);
    await page.until(`return $('#ring-dialog').open`);
    await sleep(700);
    await page.shot('ring');
    await click('#ring-decline');
    await click('#guests-title', '');
    await page.shot('folded');
    await click('#guests-title', '');
    await click('#channels .channel', 'random', 'right');
    await click('button, [role="menuitem"]', 'Mute channel');
    await page.shot('menu-hover');
    await click('button, [role="menuitem"]', 'Until I turn it back on');
    await page.move(640, 400);
    await sleep(500);
    await page.shot('muted-channel');
    await click('#me-pic');
    await page.run(`$$('button').find((b) => b.textContent.includes('custom status')).click()`);
    await sleep(700);
    await page.run(`$('#status-text').value = 'Writing a very long bridge'; $('#status-text').dispatchEvent(new Event('change')); $('#status-dialog').close()`);
    await sleep(900);
    await page.move(640, 400);
    await page.shot('me-status');
    await page.run(`$('#voice-channel').click()`);
    await sleep(1500);
    await page.run(FAKE_SHARE);
    await sleep(700);
    await page.shot('share');
    await page.run(`$('#stage .tile').classList.remove('unwatched')`);
    await sleep(700);
    await page.shot('watched');
    ring(robin, sleep, true);
  },
  next: [
    { do: 'wait', label: 'Decline', for: 15000 },
    ...shot('ring'),
    { do: 'tap', label: 'Decline' },
    { do: 'tap', label: 'Guests — 4' },
    ...shot('folded'),
    { do: 'tap', label: 'Guests — 4' },
    { do: 'tap', label: '# random', button: 'right' },
    at(600),
    { do: 'tap', label: 'Mute channel' },
    ...shot('menu-hover'),
    { do: 'tap', label: 'Until I turn it back on' },
    { do: 'wait', label: '# random, muted' },
    ...shot('muted-channel'),
    { do: 'tap', label: 'Your status' },
    at(600),
    { do: 'tap', label: 'Set a custom status' },
    { do: 'wait', label: 'Custom status', at: 900 },
    { do: 'tap', label: 'Custom status' },
    { do: 'type', text: 'Writing a very long bridge' },
    { do: 'key', key: 'enter' },
    at(400),
    { do: 'key', key: 'escape' },
    ...shot('me-status'),
    { do: 'tap', label: 'Join voice: lounge' },
    { do: 'wait', label: 'Call controls', at: 2500 },
    { do: 'share', who: 'Robin', watch: false },
    { do: 'wait', label: 'Call controls', at: 3500 },
    { do: 'shot', path: 'SHOT/share.png' },
    { do: 'share', who: 'Robin', watch: true },
    { do: 'wait', label: 'Call controls', at: 1500 },
    { do: 'shot', path: 'SHOT/watched.png' }
  ]
};
