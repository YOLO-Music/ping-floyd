// The web apps' chat effects (#1622): a bot says each word, both pages get the same seeded Math.random just before, and
// every animation is held at the same moments, so the pictures can be compared bit for bit. anims.json lists what plays.
//   node tools/side-by-side/web.mjs tools/side-by-side/web-magic.mjs --out <dir>
import fs from 'node:fs';
import path from 'node:path';

// word, the moments (ms) to hold at, and how long until it is gone
const FX = { pizza: ['pizza night?', [700], 5200], gg: ['gg', [700], 5200], party: ["let's party", [700], 5200], fire: ['fire', [900], 5200], love: ['love', [900], 5200], snow: ['snow', [1500], 7800], boo: ['boo', [900], 5200], storm: ['storm', [500], 5200], sun: ['sunny', [900], 5200], rainbow: ['rainbow', [1200], 5200], choco: ['chocolate milk', [300, 1500, 2700, 3400], 6000] };
const list = (process.env.FX ?? Object.keys(FX).join()).split(',');

const states = (app) => async (page, sleep, bots, say) => {
  const anims = {};
  await sleep(500);
  for (const name of list) {
    const [text, at, gone] = FX[name];
    await page.run(`let s = 1; Math.random = () => (s = (s * 16807) % 2147483647) / 2147483647;`);
    await say(bots.robin, text);
    await page.until(`return !!$('.mw, .beth-party, .choco')`);
    let was = 0;
    for (const t of at) {
      // chocolate milk's splats come on a timer at 2.4 s: wait in real time past it, then hold each animation where it
      // would be that long after the word
      if (t > 2400 && was <= 2400) await sleep(2500);
      await page.run(`for (const a of document.getAnimations()) { a.pause(); a.currentTime = a.effect.target?.closest('.choco-splat') ? ${t} - 2400 : ${t}; }`);
      await sleep(300); // a held frame needs a paint
      anims[`${name}@${t}`] = await page.anims();
      await page.shot(`${name}-${t}`);
      was = t;
    }
    await sleep(gone);
    await page.run(`for (const a of document.getAnimations()) a.finish?.call && a.effect.getTiming().iterations !== Infinity && a.finish(); document.querySelectorAll('.mw, .beth-party, .choco, .choco-splat').forEach((e) => e.remove());`);
  }
  fs.writeFileSync(path.join(process.env.OUT, `anims-${app}.json`), JSON.stringify(anims, null, 1));
};
export default { today: states('today'), next: states('next') };
