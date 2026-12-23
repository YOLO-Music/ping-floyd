// Magic words as a real message sets them off: Alex sends each word in the room, a picture 0.9 s later. Bits land at
// random, so compare what plays and how big, how many and where it is, not each bit's place.
//   node tools/side-by-side/side.mjs tools/side-by-side/magic.mjs
const words = { pizza: 'pizza night?', gg: 'gg', party: "let's party", beth: 'beth is gay' };
const AT = 900;
export default {
  async today(page, sleep) {
    for (const [name, text] of Object.entries(words)) {
      await page.run(`const i = $('#chat-input'); i.focus(); document.execCommand('insertText', false, ${JSON.stringify(text)}); i.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }));`);
      await page.until(`return !!$('.mw, .beth-party')`);
      await sleep(AT);
      await page.shot(name);
      await sleep(5000);
    }
  },
  // `at` counts from the launch: past side.mjs's own steps
  next: Object.entries(words).flatMap(([name, text], i) => [
    { do: 'chat', text, at: 7000 + i * 6000 },
    { do: 'shot', path: `SHOT/${name}.png`, at: 7000 + i * 6000 + AT }
  ])
};
