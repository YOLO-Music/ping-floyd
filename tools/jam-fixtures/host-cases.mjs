// Records every jamChange/jamBatch call today's host.test.js jam tests make, as fixtures the Rust port must match
// (#958: "ported host.test.js jam cases pass"). Run in a checkout of main with its node_modules:
//   JAM_OUT=<rewrite>/crates/pf-core/tests/fixtures/jam-rules node --import <this file> --test \
//     --test-name-pattern="jam|song notes|song chat" test/host.test.js
// It rewrites shared/rules.ts as it loads (the two exports wrapped), so the tests run unchanged. Only outermost calls
// are kept (a batch's own ops are inside it), and only those whose inputs are plain JSON.
import { registerHooks } from 'node:module';
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';

const FNS = ['jamChange', 'jamBatch'];
registerHooks({
  load(url, ctx, next) {
    const r = next(url, ctx);
    if (!url.endsWith('/shared/rules.ts')) return r;
    let src = String(r.source);
    for (const f of FNS) {
      // declared `function f(` and exported in a list, or `export function f(`: the export goes to the wrapper either way
      const exported = src.includes(`export function ${f}(`);
      src = src.replace(new RegExp(`^(export )?function ${f}\\(`, 'm'), `function ${f}$(`);
      src += `\n${exported ? 'export ' : ''}function ${f}(...a) { return globalThis.__jamRec ? globalThis.__jamRec('${f}', ${f}$, a) : ${f}$(...a); }\n`;
    }
    return { ...r, source: src };
  }
});

const json = (x) => JSON.parse(JSON.stringify(x ?? null));
const cases = [];
let depth = 0;
globalThis.__jamRec = (fn, f, a) => {
  if (depth) return f(...a);
  // the clock it would read, made explicit so the case replays (rules.ts defaults `now` to Date.now())
  a = [a[0], a[1], a[2], { ...(a[3] ?? {}), now: a[3]?.now ?? Date.now() }, ...a.slice(4)];
  let input;
  try {
    input = json(a);
  } catch {
    return f(...a);
  }
  const real = globalThis.crypto.randomUUID.bind(globalThis.crypto);
  const ids = [];
  Object.defineProperty(globalThis.crypto, 'randomUUID', { value: () => (ids.push(real()), ids.at(-1)), configurable: true });
  depth++;
  try {
    const out = f(...a);
    if (ids.length <= 1) cases.push({ fn, songs: input[0], msg: input[1], me: input[2], opts: input[3] ?? {}, uuid: ids[0] ?? '', out: json(out) });
    return out;
  } finally {
    depth--;
    Object.defineProperty(globalThis.crypto, 'randomUUID', { value: real, configurable: true });
  }
};

process.on('exit', () => {
  const songs = [],
    index = new Map();
  const ref = (s) => {
    const k = JSON.stringify(s);
    if (!index.has(k)) index.set(k, songs.push(s) - 1);
    return index.get(k);
  };
  const out = cases.map((c) => ({ ...c, songs: c.songs.map(ref), out: c.out?.song ? { ...c.out, song: ref(c.out.song) } : c.out }));
  const dir = process.env.JAM_OUT ?? '.';
  writeFileSync(join(dir, 'host-songs.json'), JSON.stringify(songs) + '\n');
  writeFileSync(join(dir, 'host.json'), JSON.stringify(out) + '\n');
  console.error(`${out.length} host.test.js jam cases, ${songs.length} songs`);
});
