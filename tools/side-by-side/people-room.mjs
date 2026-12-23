// People and the sidebar (#1622): the rail with other rooms, every kind of member row, custom statuses, name fonts,
// landscape and portrait pictures, unread and mentioned channels, then the hovers.
const t = 1;
const saved = ['demo', 'band-2', 'movie-night-3'].map((address) => ({ address, password: 'pw-side', t }));
const hover = (label, name) => [{ do: 'hover', label }, { do: 'wait', label: 'Messages', at: 1200 }, { do: 'shot', path: `SHOT/${name}.png` }];
let others;

export default {
  saved: process.env.NOSAVED ? undefined : saved,
  async room({ robin, sam, jo, join }, sleep, say) {
    await say(robin, 'Hello');
    // a second room with a picture (its first member is its admin), and a third with letters
    const band = await join('Robin', [], 'band-2');
    const movie = await join('Robin', [], 'movie-night-3');
    others = { band, movie };
    for (const [name, profile, status] of [
      ['Mona', { font: 'mono', color: 'sky' }, { status: 'a very long custom status that has to be cut off somewhere', emoji: '🔥' }],
      ['Serafina Longname-Winterbottom', { font: 'serif', color: 'gold' }],
      ['Rhea', { font: 'rounded', color: 'pink' }, { emoji: '🎧' }],
      ['Nico', { font: 'narrow', color: 'teal' }, { status: 'Tuning' }],
      ['Pat', { color: 'orange' }],
      ['Lee', {}],
      ['Ghost', {}, { presence: 'invisible' }]
    ]) await join(name, [...(Object.keys(profile).length ? [{ t: 'profile', profile }] : []), ...(status ? [{ t: 'status', ...status }] : [])]);
    await robin.send({ t: 'admin', do: 'newchannel', name: 'gear' });
    await robin.send({ t: 'admin', do: 'newchannel', name: 'set-lists' });
    await robin.send({ t: 'admin', do: 'newvoice', name: 'practice' });
    await jo.send({ t: 'voice', joined: true, channel: 'lounge' });
    await jo.send({ t: 'mic', muted: true, deafened: false });
    await sam.send({ t: 'voice', joined: true, channel: 'lounge' });
    await sam.send({ t: 'mic', muted: true, deafened: true });
  },
  async today(page, sleep, { robin, join }) {
    // pictures that aren't square, and the other room's own picture
    const jpeg = (w, h) => page.run(`const c = Object.assign(document.createElement('canvas'), { width: ${w}, height: ${h} }), g = c.getContext('2d');
      g.fillStyle = '#0e7490'; g.fillRect(0, 0, ${w}, ${h}); g.fillStyle = '#fde68a'; g.beginPath(); g.arc(${w / 2}, ${h / 2}, ${Math.min(w, h) / 3}, 0, 7); g.fill();
      g.strokeStyle = '#000'; g.lineWidth = 6; g.strokeRect(0, 0, ${w}, ${h}); return c.toDataURL('image/jpeg');`);
    for (const [name, w, h] of [['Wide', 128, 72], ['Tall', 72, 128]]) await (await join(name, [], 'demo', `10.0.0.${w}`)).send({ t: 'avatar', pic: await jpeg(w, h) });
    const png = await page.run(`const c = Object.assign(document.createElement('canvas'), { width: 96, height: 96 }), g = c.getContext('2d');
      g.fillStyle = '#b91c1c'; g.fillRect(0, 0, 96, 96); g.fillStyle = '#fff'; g.fillRect(24, 24, 48, 48); return c.toDataURL('image/png');`);
    await others.band.send({ t: 'admin', do: 'roompic', pic: png });
    // news in the other rooms, and in a channel here, for whichever app is connected
    const talk = () => {
      others.band.send({ t: 'chat', channel: 'general', text: 'band news' });
      others.movie.send({ t: 'chat', channel: 'general', text: '@Alex the film is on' });
      robin.send({ t: 'chat', channel: 'gear', text: '@Alex your pedal' });
      robin.send({ t: 'chat', channel: 'set-lists', text: 'new order' });
    };
    await sleep(2500);
    talk();
    await sleep(1500);
    // a computer's web page has no live connection to other rooms (the desktop app has): their pill and count by hand
    await page.run(`for (const [room, n] of [['band-2', 0], ['movie-night-3', 1]]) { const b = $(\`.rail-room[aria-label="\${room}"]\`); if (!b) continue; b.classList.add('unread'); if (n) b.append(Object.assign(document.createElement('span'), { className: 'rail-count', textContent: n })); }`);
    await sleep(300);
    await page.shot('room');
    const at = (s) => page.run(`const e = $$(${JSON.stringify(s.split('~')[0])}).find((x) => x.textContent.includes(${JSON.stringify(s.split('~')[1] ?? '')})); if (!e) throw new Error(${JSON.stringify(s)}); const r = e.getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]`);
    for (const [name, sel] of [
      ...(process.env.NOSAVED ? [] : [['hover-rail', '.rail-room[aria-label="band-2"]']]),
      ['hover-member', '#app li.tappable~Jo'],
      ['hover-channel', '#channels .channel~gear'],
      ['hover-me', '#me-pic'],
      ['hover-name', '#me-name'],
      ['hover-add', '#rail-add']
    ]) {
      await page.move(...(await at(sel)));
      await sleep(1200);
      await page.shot(name);
    }
    setInterval(talk, 2500).unref(); // Next's turn
  },
  next: [
    { do: 'wait', label: 'Messages', at: 4000 },
    { do: 'shot', path: 'SHOT/room.png' },
    ...(process.env.NOSAVED ? [] : hover('band-2, new messages', 'hover-rail')),
    ...hover('Jo', 'hover-member'),
    ...hover('# gear, 2 mentioning you', 'hover-channel'),
    ...hover('Your status', 'hover-me'),
    ...hover('Alex: change your name', 'hover-name'),
    ...hover('Join another room', 'hover-add')
  ]
};
