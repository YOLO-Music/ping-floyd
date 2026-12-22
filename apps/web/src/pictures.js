// Pictures cross from pf-wasm once (#1602, its pictures.rs): the chat, people and room view models carry short keys, put
// back to data URLs here before anything on the page sees them.
const each = {
  chat(v, put) {
    for (const c of [...v.channels, ...v.songs]) for (const m of [...c.messages, ...c.pins]) put(m.image, 'src');
    for (const d of v.dms) for (const m of d.messages) put(m.image, 'src');
    for (const e of v.emoji) put(e, 'pic');
    for (const s of v.stickers ?? []) put(s, 'pic');
  },
  people(v, put) {
    for (const p of [...v.members, ...v.offline]) put(p, 'pic');
  },
  room: (v, put) => put(v, 'pic')
};

/** One per core: `(kind, vm, added)` swaps `vm`'s keys in place. `added`: the `[key, url]` pairs it brought. What its
 * kind's last view model doesn't use is let go, as pf-wasm does. */
export function pictureShelf() {
  const held = {};
  return (kind, vm, added) => {
    const was = held[kind],
      now = (held[kind] = new Map()),
      fresh = new Map(added);
    each[kind](vm, (o, field) => {
      const key = o?.[field];
      if (key == null) return;
      const url = now.get(key) ?? fresh.get(key) ?? was?.get(key);
      now.set(key, url);
      o[field] = url;
    });
    return now.size;
  };
}
