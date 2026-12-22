// The jam rules port's fixtures (#958): runs today's TypeScript (shared/rules.ts jamChange, renderer/jam-pass.ts's pure
// helpers) on seeded random and edge-case inputs and writes what it answered, so pf-core's Rust port (crates/pf-core/src/
// jam) must answer the same: the same song JSON or the same error text. Deterministic: run it again and nothing changes
// unless the rules did. CI (rewrite.yml, rust-lint) runs it and fails when the committed fixtures drift, so a rules change
// on main fails Next until it is ported.
//   node tools/jam-fixtures/gen.ts            (Node ≥ 23.6: it strips the types itself)
// JAM_SRC=<folder> reads shared/ and renderer/ from there instead (CI: main's, since `rewrite` doesn't carry main)
import { writeFileSync, mkdirSync } from 'node:fs';
import { pathToFileURL } from 'node:url';

const SRC = process.env.JAM_SRC ? pathToFileURL(process.env.JAM_SRC.replace(/\/?$/, '/')) : new URL('../../', import.meta.url);
const rules: any = await import(new URL('shared/rules.ts', SRC).href);
const pass: any = await import(new URL('renderer/jam-pass.ts', SRC).href);

const OUT = new URL('../../crates/pf-core/tests/fixtures/jam-rules/', import.meta.url);
const CASES = Number(process.env.JAM_CASES) || 3000;

// ---------- a seeded PRNG (mulberry32): the same fixtures on every machine
let seed = 0x5eed958;
const rnd = () => {
  seed |= 0;
  seed = (seed + 0x6d2b79f5) | 0;
  let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
  t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
};
const int = (lo: number, hi: number) => lo + Math.floor(rnd() * (hi - lo + 1));
const chance = (p: number) => rnd() < p;
const pick = <T>(a: T[]): T => a[Math.floor(rnd() * a.length)];
const clone = <T>(x: T): T => JSON.parse(JSON.stringify(x));

// crypto.randomUUID is the only randomness jamChange has ('new', 'dupsong'): a fixed id per case, kept in the fixture
let uuid = '';
Object.defineProperty(globalThis.crypto, 'randomUUID', { value: () => uuid, configurable: true });

const BEAT = 24000; // a beat at 120 BPM
const JUNK = [null, 'x', '', -1, 0, 1.5, -0.5, true, false, [], {}, 1e12, 2 ** 31, '3', [1], { a: 1 }];
const NAMES = [
  'Riff',
  'Verse 2',
  '  spaced  ',
  'tab\there',
  'bidi\u202ehidden\u202c',
  'ctl\u0000\u0007\u001fx',
  'emoji 🎸🥁',
  'ＦＵＬＬ',
  '\ufeffbom\ufeff',
  '\u00a0nbsp\u00a0',
  'x'.repeat(60),
  '🎸'.repeat(45),
  '',
  '   ',
  'line\nbreak',
  'crlf\r\nend\r',
  'é́ combining'
];
const TEXTS = [...NAMES, 'Chorus: C G Am F\nBridge\n', 'a'.repeat(4001), 'trailing   \n\n', 'x\u0085y', '\u2066iso\u2069'];
const MEMBERS = [
  { id: 1, name: 'ann', byKey: 'kann' },
  { id: 2, name: 'bob', byKey: 'kbob' },
  { id: 3, name: 'cy' }, // an app from before ownerKeys
  { id: 4, name: 'dee', byKey: 'kdee2', byKeys: ['kdee'] }, // an account replaced this install's key
  { id: 5, name: 'eve', byKey: 'keve', admin: true }
];
const SOUNDS = [{ kind: 'keys' }, { kind: 'bass' }, { kind: 'pad' }, { kind: 'drums' }, { kind: 'plugin', name: 'Diva', vendor: 'u-he', cid: 'ABCDEF0123456789', rt: true }];
const BAD_SOUNDS = [{ kind: 'kazoo' }, { kind: 'plugin', name: '', cid: 'ab' }, { kind: 'plugin', name: 'X', cid: 'zz' }, 'keys', null];
const EXTS = ['flac', 'wav', 'mp3', 'ogg', 'aif', 'aiff', 'exe', 'FLAC'];

// ---------- songs, grown by the rules themselves so every shape is one the room really makes
let blobs = 0,
  now = 1_700_000_000_000;
const tick = () => (now += int(1, 5000));

const trackOf = (song) => (song.tracks.length ? pick(song.tracks) : undefined);
const clipOf = (song) => {
  const all = song.tracks.flatMap((t) => t.clips.map((c) => [t, c]));
  return all.length ? pick(all) : [trackOf(song), undefined];
};
// a value that's usually right and sometimes not
const maybe = (good: any, p = 0.12) => (chance(p) ? pick(JUNK) : good);
const notes = (n = int(0, 12)) => {
  const o: number[] = [];
  for (let i = 0; i < n; i++) o.push(int(-200, 9000), int(1, 2000), int(0, 127), int(1, 127));
  if (chance(0.05)) o.push(1.5, 10, 60, 100); // not whole ticks
  if (chance(0.03)) o.push(0, 0, 60, 100); // no length
  return chance(0.05) ? o.slice(1) : o;
};
const placeNear = (c?) => {
  const start = c ? Math.max(0, c.start + int(-2, 2) * BEAT) : int(0, 16) * BEAT;
  return { start: maybe(start, 0.05), in: maybe(int(0, 3) * 1000, 0.05), length: maybe(int(1, 8) * BEAT, 0.05) };
};
const passes = (start: number, n = int(2, 4)) => Array.from({ length: n }, (_, i) => ({ start, in: i * 4 * BEAT, length: (i === n - 1 ? int(1, 4) : 4) * BEAT }));
const comp = (c) => {
  const lanes = c?.lanes?.length ?? 0;
  if (!lanes || chance(0.1)) return chance(0.5) ? null : pick(JUNK);
  const n = int(1, 4),
    o = [{ lane: int(0, lanes - 1), from: 0 }];
  for (let i = 1; i < n; i++) o.push({ lane: int(0, lanes - 1), from: o[i - 1].from + int(1, Math.max(1, Math.floor(c.length / n))) });
  if (chance(0.08)) o[0].from = 5;
  return o;
};

// a msg for `op` on songs (sane: mostly right; else junk-heavy)
function msgFor(op: string, songs: any[], sane: boolean): any {
  const p = sane ? 0.04 : 0.15;
  const song = songs.length ? pick(songs) : undefined;
  const base = { do: op, song: chance(sane ? 0.01 : 0.05) ? 'gone' : song?.id };
  if (!song) return base;
  let [t, c] = clipOf(song);
  // the ops that need a take folder, or a split's two halves, mostly get one when the song has one
  const all = song.tracks.flatMap((x) => x.clips.map((y) => [x, y]));
  const folders = all.filter(([, y]) => y.lanes?.length > 1),
    halves = all.filter(([x, y]) => x.clips.some((z) => z.start === y.start + y.length));
  if (['dellane', 'clip'].includes(op) && folders.length && chance(0.7)) [t, c] = pick(folders);
  if (op === 'join' && halves.length && chance(0.8)) [t, c] = pick(halves);
  const tr = t ?? trackOf(song);
  const tid = chance(p) ? 999 : tr?.id;
  const cid = chance(p) ? 999 : c?.id;
  switch (op) {
    case 'new':
      return { do: 'new', ...(chance(0.8) && { name: pick(NAMES) }), ...(chance(0.5) && { bpm: maybe(pick([90, 120, 29, 301, 133.6, 30, 300]), p) }), ...(chance(0.5) && { beats: maybe(int(0, 13), p) }) };
    case 'edit':
      return {
        ...base,
        ...(chance(0.4) && { name: pick(NAMES) }),
        ...(chance(0.4) && { bpm: maybe(pick([60, 90, 120, 140, 29, 301, 99.5]), p) }),
        ...(chance(0.3) && { beats: maybe(int(0, 13), p) }),
        ...(chance(0.3) && { text: pick(TEXTS) })
      };
    case 'dupsong':
    case 'delsong':
      return base;
    case 'addtrack':
      return { ...base, ...(chance(0.6) && { name: pick(NAMES) }), ...(chance(0.3) && { sound: chance(0.8) ? pick(SOUNDS) : pick(BAD_SOUNDS) }) };
    case 'track':
      return {
        ...base,
        track: tid,
        ...(chance(0.3) && { name: pick(NAMES) }),
        ...(chance(0.3) && { gain: maybe(pick([0, 0.5, 1, 2, 3, -1]), p) }),
        ...(chance(0.3) && { pan: maybe(pick([-1, -0.25, 0, 0.7, 2]), p) }),
        ...(chance(0.2) && { stereo: maybe(chance(0.5), p) }),
        ...(chance(0.2) && { mute: maybe(chance(0.5), p) }),
        ...(chance(0.2) && { color: maybe(int(-1, 12), p) }),
        ...(chance(0.15) && {
          eq: chance(0.8) ? { low: pick([0, 3, -12.3, 20, 0.26]), mid: pick([0, -4.75]), freq: pick([1000, 39, 25000, 440.4]), high: pick([0, 6]), hp: pick([0, 80, 120, 100]) } : pick(JUNK)
        }),
        ...(chance(0.15) && { sound: chance(0.8) ? pick(SOUNDS) : pick(BAD_SOUNDS) })
      };
    case 'deltrack':
      return { ...base, track: tid };
    case 'midi': {
      const onTrack = chance(0.6);
      const it = song.tracks.find((x) => x.sound);
      return {
        ...base,
        ...(onTrack && { track: chance(0.7) && it ? it.id : tid }),
        start: maybe(int(0, 16) * BEAT, p),
        length: maybe(int(1, 8) * BEAT, p),
        ...(chance(0.5) && { name: pick(NAMES) }),
        ...(chance(0.95) && { notes: chance(0.9) ? notes() : pick(JUNK) }),
        ...(!onTrack && { sound: chance(0.85) ? pick(SOUNDS) : pick(BAD_SOUNDS) })
      };
    }
    case 'order': {
      const ids = song.tracks.map((x) => x.id);
      for (let i = ids.length - 1; i > 0; i--) {
        const j = int(0, i);
        [ids[i], ids[j]] = [ids[j], ids[i]];
      }
      if (chance(p)) ids.push(ids[0]);
      if (chance(p)) ids.pop();
      return { ...base, tracks: chance(p / 2) ? pick(JUNK) : ids };
    }
    case 'clip': {
      const m: any = { ...base, track: tid, clip: cid };
      const kind = int(0, 9);
      if (kind <= 2) m.start = maybe(Math.max(0, (c?.start ?? 0) + int(-3, 3) * BEAT + (chance(0.2) ? int(-100, 100) : 0)), p);
      else if (kind <= 4) {
        if (chance(0.6)) m.in = maybe(Math.max(0, (c?.in ?? 0) + int(-2, 2) * 1000), p);
        if (chance(0.7)) m.length = maybe(Math.max(1, (c?.length ?? BEAT) + int(-2, 2) * 6000), p);
        if (chance(0.5)) m.start = maybe(Math.max(0, (c?.start ?? 0) + int(-1, 1) * 1000), p);
      } else if (kind === 5) m.lane = maybe(int(0, Math.max(0, (c?.lanes?.length ?? 1) - 1) + (chance(0.1) ? 1 : 0)), p);
      else if (kind === 6) m.comp = comp(c);
      else if (kind === 7) {
        if (chance(0.6)) m.gain = maybe(pick([0, 0.5, 1, 4, 5, 2.25]), p);
        if (chance(0.5)) m.fadeIn = maybe(pick([0, 480, 12000, BEAT * 20, 1.5]), p);
        if (chance(0.5)) m.fadeOut = maybe(pick([0, 480, 6000, BEAT * 20]), p);
      } else if (kind === 8) m.notes = chance(0.9) ? notes() : pick(JUNK);
      else {
        // several at once (an undo sends a whole entry)
        m.lane = int(0, Math.max(0, (c?.lanes?.length ?? 1) - 1));
        m.start = c?.start ?? 0;
        m.in = c?.in ?? 0;
        m.length = c?.length ?? BEAT;
        if (chance(0.5)) m.comp = comp(c);
      }
      return m;
    }
    case 'split':
      return { ...base, track: tid, clip: cid, at: maybe(c ? c.start + int(-1, Math.max(1, Math.floor(c.length / 6000))) * 6000 : 0, p) };
    case 'join': {
      const other = tr?.clips.find((x) => c && x.start === c.start + c.length) ?? (tr ? pick(tr.clips.length ? tr.clips : [{ id: 999 }]) : { id: 999 });
      return { ...base, track: tid, clip: cid, with: chance(p) ? 999 : other.id };
    }
    case 'delclip':
      return { ...base, track: tid, clip: cid };
    case 'dellane':
      return { ...base, track: tid, clip: cid, lane: maybe(int(0, Math.max(0, (c?.lanes?.length ?? 1) - 1)), p) };
    case 'marker': {
      const ms = song.markers ?? [];
      const m = ms.length && chance(0.6) ? pick(ms) : null;
      return {
        ...base,
        ...(m && { marker: chance(p) ? 999 : m.id }),
        ...(chance(m ? 0.5 : 0.95) && { at: maybe(int(0, 64), p) }),
        ...(chance(0.6) && { name: pick(NAMES) }),
        ...(m && chance(0.25) && { del: chance(0.9) ? true : 'yes' })
      };
    }
    case 'comment': {
      const all = song.comments ?? [];
      const n = all.length && chance(0.6) ? pick(all) : null;
      if (!n)
        return {
          ...base,
          text: chance(0.9) ? pick(TEXTS) : pick(JUNK),
          at: maybe(int(0, 40) * 6000, p),
          ...(chance(0.3) && { len: maybe(int(0, 4) * 6000, p) }),
          ...(chance(0.3) && { track: tid }),
          ...(chance(0.3) && c && { track: tr.id, clip: cid }),
          ...(chance(0.2) && { color: maybe(int(-1, 12), p) })
        };
      const head = { ...base, comment: chance(p) ? 999 : n.id };
      const k = int(0, 6);
      if (k === 0) return { ...head, reply: chance(0.9) ? pick(TEXTS) : pick(JUNK) };
      if (k === 1) return { ...head, done: chance(0.5) };
      if (k === 2) return { ...head, del: true };
      if (k === 3) return { ...head, text: pick(TEXTS) };
      if (k === 4) return { ...head, color: chance(0.3) ? null : maybe(int(-1, 12), p) };
      if (k === 6) return { ...head, at: maybe(int(0, 40) * 6000, p), ...(chance(0.3) && { text: pick(TEXTS) }) }; // a move
      return { ...head, ...(chance(0.5) && { text: pick(TEXTS) }), ...(chance(0.5) && { color: null }) };
    }
    case 'lock':
      return {
        ...base,
        ...(chance(0.85) && { tracks: chance(0.9) ? song.tracks.filter(() => chance(0.5)).map((x) => x.id) : pick(JUNK) }),
        ...(chance(0.6) && { takes: maybe(int(0, 17), p) })
      };
    case 'unlock':
      return { do: 'unlock' };
    case 'upload': {
      const kind = int(0, 9);
      const m: any = { ...base, size: maybe(pick([1, 1000, 2 ** 20, 30 * 2 ** 20, 60 * 2 ** 20, 0, 1.5]), p / 2), ext: chance(0.95) ? pick(EXTS.slice(0, 6)) : pick(EXTS), name: pick(NAMES) };
      if (kind <= 1) {
        // a MIDI region's bounce
        const mc = song.tracks.flatMap((x) => x.clips.filter((y) => y.notes).map((y) => [x, y]))[0];
        return { ...m, track: mc?.[0].id ?? tid, bounce: mc?.[1].id ?? cid, ext: pick(['flac', 'wav', 'mp3']), pre: maybe(int(0, 2) * 48000, p), tail: maybe(int(0, 3) * 48000, p), end: maybe(int(1, 10) * BEAT, p), v: maybe(mc?.[1].v ?? 1, p) };
      }
      if (kind === 2) return { ...m, track: tid, clip: cid, ...(chance(0.3) && c?.lanes && { blob: pick(c.lanes).blob ?? c.blob }) };
      Object.assign(m, placeNear(c));
      if (chance(0.6)) m.track = tid;
      if (kind >= 6) {
        m.lanes = chance(0.95) ? passes(m.start === null ? 0 : m.start) : pick(JUNK);
        if (chance(0.5)) m.lane = maybe(int(0, 3), p);
      }
      if (kind >= 8 && c) Object.assign(m, { track: tr.id, into: cid });
      if (chance(0.15)) m.dry = chance(0.8) ? { key: `dry-${int(1, 3)}` } : { key: 'bad key!' };
      return m;
    }
    default:
      return { ...base, track: tid, clip: cid };
  }
}

const OPS = ['new', 'edit', 'dupsong', 'addtrack', 'track', 'deltrack', 'midi', 'order', 'clip', 'split', 'join', 'delclip', 'dellane', 'marker', 'comment', 'delsong', 'upload', 'lock', 'unlock', 'open', 'bogus'];
// the walk that grows songs: what a session does, weighted
const GROW = ['addtrack', 'addtrack', 'upload', 'upload', 'upload', 'upload', 'midi', 'clip', 'clip', 'clip', 'split', 'join', 'track', 'marker', 'comment', 'comment', 'edit', 'delclip', 'dellane', 'order'];

function grow(steps: number) {
  let songs: any[] = [];
  const states: any[][] = [];
  for (let i = 0; i < steps; i++) {
    const me = pick(MEMBERS);
    const op = !songs.length || (songs.length < 2 && chance(0.03)) ? 'new' : chance(0.02) ? 'dupsong' : pick(GROW);
    uuid = `00000000-0000-4000-8000-${String(++blobs).padStart(12, '0')}`;
    const msg = msgFor(op, songs, true);
    const r: any = rules.jamChange(songs, msg, me, { now: tick() });
    if (r.upload) {
      if (chance(0.15)) continue; // a ticket whose bytes never came
      const blob = `b${++blobs}`;
      const a: any = rules.jamAdd(songs, r.upload, blob, me, { now: tick() });
      if (a.song) songs = songs.map((s) => (s.id === a.song.id ? a.song : s));
    } else if (r.song) songs = songs.some((s) => s.id === r.song.id) ? songs.map((s) => (s.id === r.song.id ? r.song : s)) : [...songs, r.song];
    else if (r.removed) songs = songs.filter((s) => s.id !== r.removed);
    if (chance(0.5)) states.push(clone(songs));
  }
  return states;
}

// ---------- the songs table: every song once, cases name them by index
const songTable: any[] = [],
  songIndex = new Map<string, number>();
const songRef = (s) => {
  const k = JSON.stringify(s);
  if (!songIndex.has(k)) {
    songIndex.set(k, songTable.length);
    songTable.push(s);
  }
  return songIndex.get(k)!;
};

const states = [[], ...Array.from({ length: 16 }, (_, i) => grow(30 + 5 * i)).flat()];
const cases: any[] = [];
const locksFor = (songs, me) => {
  if (!songs.length || chance(0.75)) return [];
  const s = pick(songs),
    other = pick(MEMBERS.filter((m) => m.id !== me.id));
  const k = int(0, 3);
  if (k === 0) return [{ id: other.id, name: other.name, song: s.id, tracks: null, takes: 0 }]; // an older app's whole-song lock
  if (k === 1) return [{ id: me.id, name: me.name, song: s.id, tracks: s.tracks.slice(0, 1).map((t) => t.id), takes: 1 }]; // my own
  return [{ id: other.id, name: other.name, song: s.id, tracks: s.tracks.filter(() => chance(0.5)).map((t) => t.id), takes: int(1, 3) }];
};
const capsFor = () => {
  const k = int(0, 9);
  if (k === 0) return { roomMax: 3 * 2 ** 20, memberMax: 2 * 2 ** 20 };
  if (k === 1) return { drive: true, driveMax: 40 * 2 ** 20 };
  if (k === 2) return { riffs: [{ blob: 'riff1', size: 60 * 2 ** 20, by: 'ann' }] };
  return {};
};

function changeCase(songs: any[], msg: any, me: any, opts: any) {
  uuid = `00000000-0000-4000-8000-${String(cases.length + 1).padStart(12, '0')}`;
  const input = clone({ songs, msg, me, opts });
  const out: any = clone(rules.jamChange(songs, msg, me, opts));
  if (out.song) out.song = songRef(out.song);
  const target = songs.find((s) => s.id === msg.song);
  cases.push({
    fn: 'jamChange',
    songs: input.songs.map(songRef),
    msg: input.msg,
    me: input.me,
    opts: input.opts,
    uuid,
    ...(target && { mine: rules.jamSongFor(target, me).mine }),
    out
  });
}

// a hand-written few: the edges the walk rarely reaches
const S = states.filter((s) => s.length).at(-1)!;
const T = S[0];
changeCase([], { do: 'new' }, MEMBERS[0], { now: 1 });
changeCase(S, { do: 'edit', song: T.id, bpm: 30 }, MEMBERS[1], { now: 2 });
changeCase(S, { do: 'edit', song: T.id, bpm: 300, beats: 12, name: '  x  ', text: '' }, MEMBERS[1], { now: 3 });
changeCase(S, { do: 'clip', song: T.id }, MEMBERS[0], { now: 4 });
changeCase(S, { do: 'lock', song: T.id }, MEMBERS[0], { now: 5, locks: [{ id: 2, name: 'bob', song: T.id, tracks: [], takes: 1 }] });
changeCase(S, { do: 'order', song: T.id, tracks: T.tracks.map((t) => t.id).reverse() }, MEMBERS[2], { now: 6 });
changeCase(Array.from({ length: 20 }, (_, i) => ({ ...T, id: `s${i}` })), { do: 'new' }, MEMBERS[0], { now: 7 });

const withClips = states.filter((s) => s.length && s.every((x) => x.tracks.some((t) => t.clips.length)));
const ON_CLIPS = ['clip', 'split', 'join', 'delclip', 'dellane', 'comment', 'upload'];
for (let i = cases.length; i < CASES; i++) {
  const op = i % 3 === 0 ? OPS[(i / 3) % OPS.length] : pick(OPS);
  const songs = ON_CLIPS.includes(op) && chance(0.85) ? pick(withClips) : pick(states);
  const me = pick(MEMBERS);
  const msg = msgFor(op, songs, chance(0.5));
  const opts = { now: tick(), locks: locksFor(songs, me), ...capsFor() };
  changeCase(songs, msg, me, opts);
}
// joins of a split's halves and takes out of folders: rare in a random walk, common in a session
for (const s of withClips.flat())
  for (const t of s.tracks)
    for (const a of t.clips) {
      const b = t.clips.find((x) => x.start === a.start + a.length);
      if (b && chance(0.5)) changeCase([s], { do: 'join', song: s.id, track: t.id, clip: chance(0.5) ? a.id : b.id, with: chance(0.5) ? b.id : a.id }, pick(MEMBERS), { now: tick() });
      if (a.lanes?.length > 1 && chance(0.3)) changeCase([s], { do: 'dellane', song: s.id, track: t.id, clip: a.id, lane: int(0, a.lanes.length - 1) }, pick([MEMBERS[4], ...MEMBERS]), { now: tick() });
    }
// a batch of edits, all or none (the small server PR on main, #958): only once the rules have it
const batch = (rules as any).jamBatch;
if (batch)
  for (let i = 0; i < 200; i++) {
    const songs = pick(states.filter((s) => s.length));
    const me = pick(MEMBERS),
      song = pick(songs);
    const ops = Array.from({ length: chance(0.05) ? 17 : int(1, 5) }, () => {
      const m = msgFor(pick(['clip', 'clip', 'split', 'delclip', 'track', 'marker', 'comment', chance(0.1) ? 'upload' : 'clip']), [song], true);
      if (!chance(0.05)) delete m.song; // kept: the batch's song (fine) or another one (refused)
      if (chance(0.03)) m.song = 'another';
      return chance(0.03) ? pick([{ do: 'lock' }, { do: 'batch', ops: [] }, { do: 'delsong' }, null, [], { do: 7 }]) : m;
    });
    const msg = { do: 'batch', song: song.id, ops: chance(0.03) ? pick([[], null, 'x']) : ops };
    uuid = '';
    const input = clone({ songs, msg, me });
    const out: any = clone(batch(songs, msg, me, { now: tick() }));
    if (out.song) out.song = songRef(out.song);
    cases.push({ fn: 'jamBatch', songs: input.songs.map(songRef), msg: input.msg, me: input.me, opts: { now }, out });
  }
// a list of notes sent with the version it was made on (#676): refused once the notes moved on. Fixed, no dice: the walk above stays
{
  const step = (s: any[], msg: any) => (rules.jamChange(s, msg, MEMBERS[0], { now: 1 }) as any).song;
  let midi = step([], { do: 'new' });
  midi = step([midi], { do: 'midi', song: midi.id, start: 0, length: 96000, notes: [0, 480, 60, 100], sound: { kind: 'keys' } });
  const t = midi.tracks[0],
    c = t.clips[0];
  for (const ifv of [1, 2, '1', null]) changeCase([midi], { do: 'clip', song: midi.id, track: t.id, clip: c.id, notes: [480, 240, 62, 90], ifv }, MEMBERS[0], { now: 8 });
  // and a region with an uploaded dry take keeps it
  const dry = { ...midi, tracks: [{ ...t, clips: [{ ...c, dry: { key: 'k1', blob: 'd1', ext: 'flac', size: 10 } }] }] };
  changeCase([dry], { do: 'clip', song: midi.id, track: t.id, clip: c.id, notes: [480, 240, 62, 90], ifv: 1 }, MEMBERS[0], { now: 8 });
}

// ---------- jam-pass's helpers
const allClips = states.flat().flatMap((s) => s.tracks.flatMap((t) => t.clips.map((c) => ({ s, t, c }))));
const passCases: any[] = [];
const P = (fn: string, args: any[], out: any) => passCases.push({ fn, args: clone(args), ...(out !== undefined && { out: clone(out) }) });
for (let i = 0; i < 300; i++) {
  const s = pick(pick(states.filter((x) => x.length)));
  const dry = s.tracks.flatMap((t) => t.clips.filter(() => chance(0.2)).map((c) => c.id));
  const useDry = chance(0.5);
  P('playable', [songRef(s), useDry ? dry : []], pass.playable(clone(s), useDry ? new Set(dry) : undefined));
}
const swipes = allClips.filter((x) => x.c.lanes);
for (let i = 0; i < 300 && swipes.length; i++) {
  const { c } = pick(swipes);
  const k = int(0, c.lanes.length) - (chance(0.1) ? 0 : 0),
    x0 = c.start + int(-1, Math.ceil(c.length / 6000)) * 6000,
    x1 = c.start + int(-1, Math.ceil(c.length / 6000)) * 6000 + int(-500, 500),
    grid = pick([1, 480, 6000, BEAT]);
  P('swipeComp', [c, k, x0, x1, grid], pass.swipeComp(clone(c), k, x0, x1, grid));
  const u = int(-10, c.length + 10);
  P('sourceAt', [c, u], pass.sourceAt(clone(c), u));
}
for (let i = 0; i < 200; i++) {
  const ps = Array.from({ length: int(0, 4) }, () => ({ start: int(0, 20) * 6000, in: int(0, 20) * 6000, length: int(-1, 10) * 6000 }));
  const punch = chance(0.5) ? { start: int(0, 20) * 6000, end: int(0, 30) * 6000 } : chance(0.5) ? null : undefined;
  P('takePlace', [ps, punch ?? null], pass.takePlace(ps, punch));
  const loop = chance(0.6) ? { start: int(0, 8) * 6000, end: int(0, 16) * 6000 } : null;
  const a = { at: int(0, 20) * 6000, recorded: int(0, 400) * 1000, latency: int(-200, 2000), loop, head: int(0, 2) * 6000 };
  P('passesOf', [a], pass.passesOf(a));
}
for (let i = 0; i < 300 && allClips.length; i++) {
  const { s, t, c } = pick(allClips);
  const edge = chance(0.5) ? 'start' : 'end',
    to = c.start + int(-4, 4) * 6000 + (edge === 'end' ? c.length : 0) + int(-300, 300),
    min = pick([480, 1, 100000]);
  P('trimmed', [c, edge, to, min], pass.trimmed(clone(c), edge, to, min));
  const bpm = pick([60, 120, 133, 300]);
  P('notesHeard', [c, bpm], pass.notesHeard(clone(c), bpm));
  P('renderNotes', [c, bpm], pass.renderNotes(clone(c), bpm));
  P('filesOf', [c], pass.filesOf(clone(c)));
  // undo: an entry for a change, then each way on the song as it is and as the room made it
  const change = pick([{ start: c.start + BEAT }, { gain: 0.5 }, { fadeIn: 480, fadeOut: 0 }, { in: c.in, length: Math.max(1, c.length - 6000) }, { lane: 0 }, { comp: null }, { notes: [] }]);
  const e = pass.clipEdit(t, clone(c), clone(change));
  P('clipEdit', [t.id, c, change], e);
  const after: any = rules.jamChange([s], { do: 'clip', song: s.id, track: t.id, clip: c.id, ...change }, MEMBERS[0], { now: 1 });
  const song2 = after.song ?? s;
  for (const [song, dir] of [
    [s, 'undo'],
    [s, 'redo'],
    [song2, 'undo'],
    [song2, 'redo']
  ] as const)
    P('editStep', [songRef(song), e, dir], pass.editStep(clone(song), clone(e), dir) ?? null);
}
// split and join entries, each way
for (let i = 0; i < 200 && allClips.length; i++) {
  const { s, t, c } = pick(allClips);
  const at = c.start + int(1, Math.max(1, Math.floor(c.length / 6000) - 1)) * 6000;
  const r: any = rules.jamChange([s], { do: 'split', song: s.id, track: t.id, clip: c.id, at }, MEMBERS[0], { now: 1 });
  const e: any = { kind: pick(['split', 'join']), track: t.id, clip: c.id, at, whole: { start: c.start, length: c.length }, ...(chance(0.3) && { part: 999 }) };
  for (const song of [s, r.song ?? s]) for (const dir of ['undo', 'redo'] as const) P('editStep', [songRef(song), e, dir], pass.editStep(clone(song), clone(e), dir) ?? null);
  if (r.song) {
    const stacks = [[{ ...e, clip: 999 }, { ...e }], [{ ...e, clip: 7 }]];
    const rr = { part: 999, track: t.id, clip: c.id, at };
    const st = clone(stacks);
    const ok = pass.remapPart(clone(r.song), rr, st);
    P('remapPart', [songRef(r.song), rr, stacks], { ok, stacks: st });
  }
}
for (let i = 0; i < 120; i++) {
  const bpm = pick([30, 60, 120, 133, 300]),
    tk = int(-5000, 50000);
  P('tickSamples', [bpm, tk], pass.tickSamples(bpm, tk));
  const x = int(-50, 3000) + rnd(),
    pps = pick([10, 100, 133.3]),
    beat = pick([BEAT, 18000, 12345]),
    snap = chance(0.5);
  P('dropStart', [x, pps, beat, snap], pass.dropStart(x, pps, beat, snap));
}
// bounces due between consecutive states
for (let i = 0; i + 1 < states.length && i < 600; i++) {
  const a = states[i][0],
    b = states[i + 1][0];
  if (a && b) P('bounceDue', [songRef(a), songRef(b)], pass.bounceDue(clone(a), clone(b)));
}

mkdirSync(OUT, { recursive: true });
const write = (name: string, v: any) => writeFileSync(new URL(name, OUT), JSON.stringify(v) + '\n');
write('songs.json', songTable);
write('change.json', cases);
write('pass.json', passCases);
console.log(`${cases.length} change cases, ${passCases.length} helper cases, ${songTable.length} songs`);
