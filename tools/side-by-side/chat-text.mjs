// Every kind of text a message can hold (#1622): headings, quotes, lists, code, mentions, spoilers, links, big emoji, edited.
const L = 'I can bring the small amp too, it fits in the car and is a lot easier to carry up those stairs than the big one was last time, so say if you want it';
export default {
  async room({ robin, sam, jo }, sleep, say) {
    const pause = () => sleep(120);
    await say(robin, '# Set list\n## Friday\n### Encore\nplain words under it'); await pause();
    await say(sam, '> bring the capo\n> and the strings\nwill do'); await pause();
    await say(jo, '- harbour lights\n- slow fade\n  - second half\n1. tune\n2. play'); await pause();
    await say(robin, '```js\nconst set = ["harbour", "fade"];\n// encore\n```\nand `inline code` here'); await pause();
    await say(sam, '@Alex can you ask @Jo and @"Sam Rivers" about ||the secret song|| https://example.com/setlist [the doc](https://example.com)'); await pause();
    await say(jo, '🎸🔥🎉'); await pause();
    await say(robin, L + ' **bold** _italic_ ~~gone~~ __under__'); await pause();
    const m = await say(sam, 'this gets fixed');
    await sam.send({ t: 'edit', channel: 'general', id: m.id, text: 'this got fixed 🎶' });
    await say(sam, 'and a grouped row under it 👍'); await pause();
  }
};
