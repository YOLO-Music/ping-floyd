// Polls, reactions, pictures, files, audio, riffs, link previews, replies, forwards and pins (#1622).
// CARDS=polls (default) | media | links picks the screen.
import http from 'node:http';
const which = process.env.CARDS ?? 'polls';
// the room's link previews come from here, not from the sites
const fake = http.createServer((q, r) => {
  r.setHeader('content-type', 'application/json');
  r.end(JSON.stringify({ title: 'Harbour Lights (live at the Tin Shed)', author_name: 'The Ferrymen', thumbnail_url: 'https://i.ytimg.com/vi/dQw4w9WgXcQ/mqdefault.jpg', thumbnail_width: 320, thumbnail_height: 180 }));
});
await new Promise((r) => fake.listen(0, '127.0.0.1', r));
fake.unref();
const port = Number(process.argv[process.argv.indexOf('--port') + 1]) || 9900;

// an upload as the app makes it: a ticket, then the bytes over HTTP
const upload = async (c, ask, bytes) => {
  await c.send({ t: 'jam', req: 1, channel: 'general', size: bytes.length, ...ask });
  const got = await c.next('jamTicket', 4000);
  if (!got?.ticket) throw new Error(`no ticket for ${ask.do}: ${got?.error}`);
  await fetch(`http://127.0.0.1:${port}/room/demo/jam/${got.ticket}`, { method: 'POST', body: bytes });
};
const mp3 = () => {
  const b = Buffer.alloc(48000);
  b.set([0xff, 0xfb, 0x90, 0x64]);
  return b;
};

export default {
  vars: [`PREVIEW_API:http://127.0.0.1:${fake.address().port}`],
  async room({ robin, sam, jo }, sleep, say) {
    const react = async (c, id, emoji) => (await c.send({ t: 'react', channel: 'general', id, emoji }), sleep(80));
    const vote = (c, id, option) => c.send({ t: 'vote', channel: 'general', id, option });
    if (which === 'polls') {
      const closed = await say(robin, 'x', { poll: { question: 'Where was the last one?', options: ['Tin Shed', 'The Crown'], hours: 0.0005 } });
      await vote(jo, closed.id, 0);
      const open = await say(sam, 'x', { poll: { question: 'Which song first?', options: ['Harbour lights', 'Slow fade', 'A very long option that goes on about the encore and the lights and the smoke machine'] } });
      await vote(robin, open.id, 0);
      await vote(jo, open.id, 0);
      await vote(sam, open.id, 1);
      const m = await say(robin, 'React to this one');
      for (const e of ['👍', '❤️', '😂', '🔥']) await react(sam, m.id, e);
      await react(jo, m.id, '👍');
      await react(robin, m.id, '🔥');
      await sleep(1900); // the first poll closes
    } else if (which === 'links') {
      const m = await say(sam, 'https://www.youtube.com/watch?v=dQw4w9WgXcQ');
      await say(jo, 'that take is the one', { reply: { id: m.id, name: 'Sam Rivers', text: m.text } });
      await say(robin, 'and a reply with a long quote', { reply: { id: m.id, name: 'Sam Rivers', text: 'the quick brown fox jumps over the lazy dog and keeps on running all the way down to the sea and back' } });
      await sam.send({ t: 'pin', channel: 'general', id: m.id, pinned: true });
      await sleep(200);
      await robin.send({ t: 'forward', channel: 'general', src: { channel: 'general', id: m.id } });
      await sleep(200);
    } else await say(robin, 'the takes from last night');
  },
  async today(page, sleep, { sam, jo }) {
    if (which === 'media') {
      const jpeg = await page.run(`const c = Object.assign(document.createElement('canvas'), { width: 480, height: 270 }), g = c.getContext('2d');
        const f = g.createLinearGradient(0, 0, 480, 270); f.addColorStop(0, '#0ea5e9'); f.addColorStop(1, '#7c3aed'); g.fillStyle = f; g.fillRect(0, 0, 480, 270);
        g.fillStyle = '#fde68a'; g.beginPath(); g.arc(360, 80, 40, 0, 7); g.fill(); return c.toDataURL('image/jpeg');`);
      await sam.send({ t: 'chat', channel: 'general', text: '📎 stage.jpg (12 KB)', image: jpeg, w: 480, h: 270 });
      await sleep(400);
      await upload(jo, { do: 'file', text: '📎 setlist.pdf (48 KB)\n[file:abc12345]' }, Buffer.alloc(48000));
      await sleep(300);
      await upload(jo, { do: 'file', text: '📎 rough-mix.mp3 (48 KB)\n[file:def45678]' }, mp3());
      await sleep(300);
      await upload(sam, { do: 'riff', length: 5, peaks: Array.from({ length: 60 }, (_, i) => Math.abs(Math.sin(i / 4)) * 0.9) }, mp3());
      await sleep(1500);
    }
    if (which === 'polls') {
      // yours: a vote and a reaction
      await page.run(`$$('#messages .poll').at(-1).querySelector('button').click(); await new Promise((r) => setTimeout(r, 300)); $$('#messages .reaction').at(0).click();`);
      await sleep(600);
      await page.run(`document.activeElement.blur()`);
    }
    await sleep(1500);
    if (process.env.GEOM) console.log(await page.run(`return $$(${JSON.stringify(process.env.GEOM)}).map((e) => { const r = e.getBoundingClientRect(), c = getComputedStyle(e);
      return e.localName + '.' + e.className + ' ' + [r.x, r.y, r.width, r.height].map((v) => Math.round(v * 100) / 100).join(' ') + ' m ' + c.margin + ' p ' + c.padding + ' b ' + c.borderWidth + ' f ' + c.fontSize + '/' + c.lineHeight; }).join('\\n')`));
    await page.shot(which);
  },
  next: [{ do: 'wait', label: 'Messages', at: 2000 }, { do: 'shot', path: `SHOT/${which}.png` }]
};
