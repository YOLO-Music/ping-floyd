// Names in each profile font and colour, a chat of one line each, then a room notice (#1622).
const WHO = [['Serena Vale', 'serif', 'red'], ['Monty Gray', 'mono', 'gold'], ['Rory Quill', 'rounded', 'sky'], ['Hattie Page', 'hand', 'pink'], ['Nico Ferro', 'narrow', 'lime'], ['Orla Teal', undefined, 'teal'], ['Vic Silver', 'serif', 'silver']];
export default {
  async room({ join }, sleep, say) {
    for (const [name, font, color] of WHO) {
      const c = await join(name, [{ t: 'profile', profile: { font, color } }]);
      await say(c, `gqyj from ${name}`);
      await sleep(100);
    }
  },
  async today(page) {
    console.log(await page.run(`return $$('#messages > li[data-id]').map((e) => { const s = e.querySelector('strong'), r = e.getBoundingClientRect(), n = s.getBoundingClientRect(), c = getComputedStyle(s);
      return [s.textContent, r.height, 'name', n.y - r.y, n.width, n.height, c.fontFamily.slice(0, 20), c.fontSizeAdjust, 'p', e.querySelector('p').getBoundingClientRect().y - r.y].join(' '); }).join('\\n')`));
    await page.shot('room');
  }
};
