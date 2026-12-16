// The room's song as jam-pass reads it (shared/rules.ts jamChange shapes it): timeline samples (48 kHz) throughout
type Span = { start: number; end: number };
type Pass = { start: number; in: number; length: number };
type Comp = { lane: number; from: number }[];
// a take folder's lane (a pass), or a clip itself where a lane has no file of its own
type Lane = Pass & { blob?: string; ext?: string; by?: string; drive?: boolean; dry?: { key: string }; dryTake?: string };
type Clip = Lane & {
  id: number;
  gain?: number;
  fadeIn?: number;
  fadeOut?: number;
  tail?: number;
  end?: number;
  v?: number;
  stale?: boolean;
  lanes?: Lane[];
  lane?: number;
  comp?: Comp | null;
  notes?: number[];
};
type Song = { id: number; tracks: { id: number; clips: Clip[] }[] };
// what playable() gives a player for each piece
type Played = { blob: string; ext?: string; start: number; in: number; length: number; gain: number; fadeIn: number; fadeOut: number; dryTake?: string };
// an undo entry (editStep)
type Edit = {
  kind: 'clip' | 'split' | 'join';
  track: number;
  clip: number;
  before?: Record<string, any>;
  after?: Record<string, any>;
  at?: number;
  whole?: { start: number; length: number };
  part?: number;
};
// the arm state: each strip's track (Input) and the armed tracks
type Arm<S = unknown> = { routes: Map<S, number>; armed: Set<number> };

// A take's place on the timeline from pf-host's take.done passes ({start, in, length} each; one file): a loop take keeps
// every pass as a lane and plays the last full one at first (a first pass punched in mid-loop and a last one cut short by
// Stop are shorter). { place, lanes?, lane? }, or { place: undefined } with no passes (stopped during the count-in).
// punch {start, end} (timeline samples): each pass cut to it (what was played outside it stays in the file, unplayed);
// a pass that misses it goes.
// Whether a punched take ends itself at the punch-out: not when the punch overlaps a running loop (then every pass is a
// retake of it, until Stop). punch, loop: {start, end}; loop null while Loop is off.
const punchEnds = (punch: Span, loop: Span | null) => !loop || punch.end <= loop.start || punch.start >= loop.end;
// Where a play from `pos` wraps at the loop (samples; Infinity: it plays on): only from before the loop's end, as pf-host.
// A take wraps by where it starts (`take`), not its pre-roll: a punch past the loop plays on through a pre-roll inside it.
const loopUntil = (loop: Span | null | undefined, pos: number, take = pos) => (loop && Math.max(pos, take) < loop.end ? loop.end : Infinity);
function takePlace(passes: unknown, punch?: Span | null): { place?: Pass; lanes?: Pass[]; lane?: number } {
  const cut = (p: Pass): Pass => {
    if (!punch) return p;
    const a = Math.max(p.start, punch.start),
      b = Math.min(p.start + p.length, punch.end);
    return { start: a, in: p.in + a - p.start, length: b - a };
  };
  const all = (Array.isArray(passes) ? passes : []).map((p: Pass) => cut({ start: p.start, in: p.in, length: p.length })).filter((p) => p.length > 0);
  if (all.length < 2) return { place: all[0] };
  const longest = Math.max(...all.map((p) => p.length)),
    lane = all.findLastIndex((p) => p.length === longest);
  return { place: all[lane], lanes: all, lane };
}

// ---------- takes the page records (a browser strip: Web Audio, jam.js startWeb)
// pf-host's take.done passes (pf-host.cpp punchOut's clip) for a file the page recorded: take sample k was recorded with
// the playhead at at + k (wrapping at the loop's end) and answers what was played `latency` samples earlier; the file's
// first `head` samples come before the record point (the count-in: kept in the file, unplayed). loop {start, end} or null.
function passesOf({ at, recorded, latency, loop, head = 0 }: { at: number; recorded: number; latency: number; loop: Span | null; head?: number }) {
  const looped = !!loop && loop.end > loop.start && at < loop.end,
    len = looped ? loop.end - loop.start : 0,
    start = at - latency;
  const passes: Pass[] = [],
    pass = (from: number, s: number, to: number) => {
      from += head;
      to += head;
      if (from < 0) {
        s -= from;
        from = 0;
      } // a negative adjust (or a file that began late): a pass can begin before the file
      if (to > from) passes.push({ in: from, start: s, length: to - from });
    };
  const in0 = Math.max(0, (looped && at >= loop.start ? loop.start : 0) - start);
  let b = looped ? loop.end - at + latency : recorded; // the first wrap, in take samples
  pass(in0, start + in0, Math.min(b, recorded));
  for (; b < recorded; b += len) pass(b, loop!.start, Math.min(b + len, recorded));
  if (passes.length > 1 && passes.at(-1)!.length < 12000) passes.pop(); // a last pass under 0.25 s
  return passes;
}
// pf-host's clock against this page's (performance.now, ms), from its playhead as seen here: events [{t, pos}] in arrival
// order (jam events, command answers). Each arrives after pf-host read it, so the least delayed one bounds it: the
// offset c with playhead(t) = (t − c) × 48 is min(t − u / 48) over the events that arrived in [from, to] (ms), u the
// unwrapped playhead (pos jumps back by the loop's length at each wrap: counted from the time between events). null: none.
function pfOffset(events: { t: number; pos: number }[], loop: Span | null, from = -Infinity, to = Infinity) {
  const len = loop && loop.end > loop.start ? loop.end - loop.start : 0;
  let c: number | null = null,
    prev: { t: number; u: number } | null = null;
  for (const e of events) {
    const k: number = len && prev ? Math.max(0, Math.round((prev.u + (e.t - prev.t) * 48 - e.pos) / len)) : 0;
    prev = { t: e.t, u: e.pos + k * len };
    if (e.t >= from && e.t <= to) c = Math.min(c ?? Infinity, e.t - prev.u / 48);
  }
  return c;
}
// A browser take's WAV rate when pf-host's clock ran apart from the page's: `frames` recorded (the page's 48 kHz) over
// `samples` of pf-host's timeline. Only for takes over a minute (the offsets' ~1 ms jitter is then under 20 ppm) and up
// to ±500 ppm (real clocks are ~±100 ppm); else 48000. shortcut: whole Hz (~21 ppm, 5 ms in 4 min).
function fileRate(frames: number, samples: number) {
  const r = (48000 * frames) / samples;
  return frames < 60 * 48000 || !(Math.abs(r / 48000 - 1) <= 5e-4) ? 48000 : Math.round(r);
}

// What a song plays, per track (song.tracks' order): plain clips {blob, ext, start, in, length, gain, fadeIn, fadeOut}
// for pf-host's jam.load and Web Audio alike. A clip's optional gain (linear, 1) and fades (samples) pass through; a comp
// ({lane, from}: from relative to the clip's start) becomes a sub-clip per segment, each from its lane's pass (clamped to
// what the pass recorded), its seams overlapping SEAM samples (5 ms) with linear crossfades that sum to 1.
// At most PIECES in all (pf-host's jam.load refuses more; racing uploads can pass rules.js's cap by one): the rest is left out.
// shortcut: the clip's own fades go on the first and last segment only (cut to their length); upgrade if comps get fades.
// A take folder's retake lane plays its own file (lane blob/ext: rules.js intoFolder), others the clip's.
// A MIDI region plays its bounce (none yet: nothing), its decay too: length + tail, cut at the file's end (a stale one
// plays its old bounce).
// dry (Mix, #478): the ids of the clips you flipped to Dry. Their pieces name their pass's dry take (dryTake: rules.js
// dry.key), which plays where this computer has it (desktop/jam-files.js dryOr), else the piece's own file.
const SEAM = 240,
  PIECES = 512;
function playable(song: { tracks: { clips: Clip[] }[] } | null | undefined, dry?: Set<number>): Played[][] {
  let left = PIECES;
  return (song?.tracks ?? [])
    .map((t) =>
      (t.clips ?? []).flatMap((c): Played[] => {
        if (!c.blob) return [];
        if (c.tail) c = { ...c, length: Math.max(1, Math.min(c.length + c.tail, (c.end ?? Infinity) - c.in)) };
        const dk = dry?.has(c.id) && ((f: Lane) => f.dryTake ?? (f.blob ? f : c).dry?.key); // a lane without a file of its own plays the clip's
        const plain = (start: number, at: number, length: number, fadeIn: number, fadeOut: number, f: Lane = c): Played => {
          fadeIn = Math.max(0, Math.min(fadeIn, length));
          const out = { blob: (f.blob ?? c.blob)!, ext: f.ext ?? c.ext, start, in: at, length, gain: c.gain ?? 1, fadeIn, fadeOut: Math.max(0, Math.min(fadeOut, length - fadeIn)) };
          return dk && dk(f) ? { ...out, dryTake: dk(f) } : out;
        };
        const comp = Array.isArray(c.comp) && Array.isArray(c.lanes) ? c.comp : [];
        if (!comp.length) return [plain(c.start, c.in, c.length, c.fadeIn ?? 0, c.fadeOut ?? 0)];
        const end = c.start + c.length;
        // each segment's window on the timeline, and the pass it plays (a missing lane: the clip's own window)
        const segs = comp.map((s, i): { from: number; to: number; src: Lane } => ({ from: c.start + s.from, to: i + 1 < comp.length ? c.start + comp[i + 1].from : end, src: c.lanes![s.lane] ?? c }));
        const out: (Played & { first: boolean; last: boolean })[] = [];
        // each seam widened by half a seam into both neighbours, at most half the shorter one (never three pieces at once)
        const half = (i: number) => Math.floor(Math.min(SEAM, segs[i - 1].to - segs[i - 1].from, segs[i].to - segs[i].from) / 2); // seam before segs[i]
        segs.forEach((s, i) => {
          // then cut to the clip and to what the pass recorded
          const a = Math.max(i ? s.from - half(i) : s.from, s.src.start, c.start),
            b = Math.min(i + 1 < segs.length ? s.to + half(i + 1) : s.to, s.src.start + s.src.length, end);
          if (b > a) out.push({ ...plain(a, s.src.in + (a - s.src.start), b - a, 0, 0, s.src), first: i === 0, last: i + 1 === segs.length });
        });
        // fades where neighbours overlap: the same samples fade one out and the next in (constant sum)
        for (let i = 1; i < out.length; i++) {
          const p = out[i - 1],
            q = out[i],
            n = p.start + p.length - q.start;
          if (n > 0) {
            p.fadeOut = n;
            q.fadeIn = n;
          }
        }
        // the clip's own fades, where they don't reach a seam's (the seam wins: its sum stays the gain)
        if (out[0]?.first) out[0].fadeIn = Math.min(Math.max(out[0].fadeIn, c.fadeIn ?? 0), out[0].length - out[0].fadeOut);
        const z = out.at(-1);
        if (z?.last) z.fadeOut = Math.min(Math.max(z.fadeOut, c.fadeOut ?? 0), z.length - z.fadeIn);
        return out.map(({ first, last, ...x }) => plain(x.start, x.in, x.length, x.fadeIn, x.fadeOut, x));
      })
    )
    .map((clips: Played[]) => {
      const kept = clips.slice(0, Math.max(0, left));
      left -= kept.length;
      return kept;
    });
}

// A clip's level (gain × its fades) at timeline sample s: pf-host's render() computes the same per sample
const clipLevel = (c: Played, s: number) => {
  const u = s - c.start,
    r = c.start + c.length - s;
  return c.gain * (u < c.fadeIn ? u / c.fadeIn : 1) * (r < c.fadeOut ? r / c.fadeOut : 1);
};
const levelAt = (c: Played, s: number) => (s >= c.start && s < c.start + c.length ? clipLevel(c, s) : 0);
// Its level from timeline sample `from` on, as [sample, level] points with straight lines between (a Web Audio gain's
// setValueAtTime, then linearRampToValueAtTime to each): exact, since playable's fades never overlap
function levelPoints(c: Played, from: number) {
  const a = Math.max(from, c.start),
    end = c.start + c.length;
  const at = [a, c.start + c.fadeIn, end - c.fadeOut, end].filter((s, i) => !i || s > a);
  return [...new Set(at)].map((s) => [s, clipLevel(c, s)]);
}

// A file dropped on the timeline (jam.js): x px right of where the lanes start, at pps px a second, as a 48 kHz sample;
// with snap on the nearest beat (beat: samples), as a move snaps
function dropStart(x: number, pps: number, beat: number, snap: boolean) {
  const at = Math.max(0, (x / pps) * 48000);
  return Math.round(snap ? Math.round(at / beat) * beat : at);
}

// A MIDI region's tick t (PPQ 480 a beat, from its start) in 48 kHz samples at bpm (rules.js ticksOf is the inverse)
const tickSamples = (bpm: number, t: number) => Math.round((t * 6000) / bpm);
// the notes a MIDI region plays: those starting in its window [0, length), each cut at its end (a trim hides the rest)
function notesHeard(c: Clip, bpm: number) {
  const L = Math.round((c.length * bpm) / 6000),
    n = c.notes ?? [],
    o: number[] = [];
  for (let i = 0; i < n.length; i += 4) if (n[i] >= 0 && n[i] < L) o.push(n[i], Math.min(n[i + 1], L - n[i]), n[i + 2], n[i + 3]);
  return o;
}
// What pf-host's render plays for a MIDI region: notesHeard in samples from its start, [on, length, key, velocity, …]
function renderNotes(c: Clip, bpm: number) {
  const n = notesHeard(c, bpm),
    o: number[] = [];
  for (let i = 0; i < n.length; i += 4) {
    const on = tickSamples(bpm, n[i]);
    o.push(on, tickSamples(bpm, n[i] + n[i + 1]) - on, n[i + 2], n[i + 3]); // a tick is ≥ 20 samples (300 BPM)
  }
  return o;
}
// The MIDI regions a change made due for a bounce (jam.js bounceSoon): new or changed since `was` (its v), and out of
// date (stale) or never bounced. A change that only bounced one, moved it, or changed its gain makes none due.
function bounceDue(was: Song | null | undefined, song: Song | null | undefined) {
  if (!was || was.id !== song?.id) return [];
  const v = new Map(was.tracks.flatMap((t) => t.clips.map((c) => [c.id, c.v])));
  return song!.tracks.flatMap((t) => t.clips.filter((c) => c.notes && (c.stale || !c.blob) && v.get(c.id) !== c.v).map((c) => c.id));
}

// ---------- editing (jam-timeline.js)
// A clip's window with one edge dragged to timeline sample `to`: {start, in, length}. The left edge moves start and in
// together. Bounded by what was recorded: a loop take's playing pass (past it the file holds the next pass, out of time),
// else the file as far as the room knows it (rules.js endOf); never before the song, never shorter than `min`.
function trimmed(c: Clip, edge: 'start' | 'end', to: number, min = 480): Pass {
  const lane = c.lanes?.[c.lane ?? -1],
    end = c.start + c.length;
  min = Math.min(min, c.length);
  const lo = c.notes ? -Infinity : lane ? Math.min(c.in, lane.in) : 0;
  // a MIDI region renders anew: any length, and its start may go back past its bounce (rules.js clamps in at 0)
  const hi = c.notes ? Infinity : lane ? Math.max(c.in + c.length, lane.in + lane.length) : (c.end ?? c.in + c.length);
  if (edge === 'start') {
    const start = Math.round(Math.min(end - min, Math.max(to, 0, c.start - (c.in - lo))));
    return { start, in: c.in + start - c.start, length: end - start };
  }
  return { start: c.start, in: c.in, length: Math.round(Math.max(min, Math.min(to - c.start, hi - c.in))) };
}
// Undo and redo of your own edits. An entry is a clip edit {kind: 'clip', track, clip, before, after} (the fields sent,
// as they read: gain 1 and fades 0 when unset; a trimmed comp's comp too, since a trim cuts it), or {kind: 'split' |
// 'join', track, clip, at, whole: {start, length}, part?} (clip: the first part, at: where the second starts, part: the
// second's id when last joined). editStep(song, entry, 'undo' | 'redo') is the message that takes it that way, or null
// when the take changed under it since (someone else's edit is never undone).
const fieldsOf = (c: Record<string, any>, keys: string[]): Record<string, any> => Object.fromEntries(keys.map((k) => [k, c[k] ?? (k === 'gain' ? 1 : k === 'comp' ? null : k === 'notes' ? [] : 0)]));
function clipEdit(t: { id: number }, c: Clip, change: Record<string, any>, was: Partial<Clip> = c): Edit {
  const keys = Object.keys(change),
    before = fieldsOf(was, keys);
  if ('lane' in change) Object.assign(before, fieldsOf(was, ['start', 'in', 'length'])); // a pick may cut or shift a trimmed window
  if (was.comp && ('in' in change || 'length' in change || 'lane' in change)) before.comp = was.comp; // the room cuts or clears it
  return { kind: 'clip', track: t.id, clip: c.id, before, after: fieldsOf(change, keys) };
}
// one take folder (rules.js join refuses parts whose lanes differ: a retake in one half only would lose its file)
const sameLanes = (a: Clip, b: Clip) => JSON.stringify(a.lanes ?? null) === JSON.stringify(b.lanes ?? null);
function editStep(song: Song | null | undefined, e: Edit, dir: 'undo' | 'redo'): Record<string, any> | null {
  const t = song?.tracks.find((x) => x.id === e.track),
    c = t?.clips.find((x) => x.id === e.clip);
  if (!c) return null;
  const is = (want: Record<string, any>) => Object.keys(want).every((k) => JSON.stringify(fieldsOf(c, [k])[k]) === JSON.stringify(want[k])); // a comp too
  const head = { do: 'clip', track: e.track, clip: e.clip };
  if (e.kind === 'clip') {
    const [from, to] = dir === 'undo' ? [e.after!, e.before!] : [e.before!, e.after!];
    return is(from) ? { ...head, ...to } : null;
  }
  if ((e.kind === 'split') === (dir === 'redo')) return is(e.whole!) ? { ...head, do: 'split', at: e.at } : null;
  // the second part: the same file, right after it on the timeline and in the file (its id is the room's to give), with
  // no fade at the seam and the same gain (a join would drop someone else's fades there)
  const b =
    c.start === e.whole!.start &&
    c.start + c.length === e.at &&
    !c.fadeOut &&
    t!.clips.find((x) => x !== c && x.blob === c.blob && x.start === e.at && x.in === c.in + c.length && !x.fadeIn && (x.gain ?? 1) === (c.gain ?? 1) && sameLanes(x, c));
  return b ? { ...head, do: 'join', with: b.id } : null;
}
// Sending a step: a join remembers the part it removes; a split that brings one back gets a new id for it from the room,
// so it gives what remapPart needs to find that part in the reply ({part, track, clip, at}), else null
function stepSent(e: Edit, msg: Record<string, any>) {
  if (msg.do === 'join') e.part = msg.with;
  return msg.do === 'split' && e.part !== undefined ? { part: e.part, track: e.track, clip: e.clip, at: e.at } : null;
}
// Entries (in any of the stacks) naming the old part name the new one: true once that part is in the song
function remapPart(song: Song | null | undefined, r: { part: number; track: number; clip: number; at: number }, stacks: Edit[][]) {
  const t = song?.tracks.find((x) => x.id === r.track),
    c = t?.clips.find((x) => x.id === r.clip);
  const b = c && t!.clips.find((x) => x !== c && x.blob === c.blob && x.start === r.at);
  if (!b) return false;
  for (const e of stacks.flat()) if (e.clip === r.part) e.clip = b.id;
  return true;
}

// ---------- take folders (jam-timeline.js): Quick Swipe Comping, as Logic's
// A loop take's comp after a swipe over its lane k from timeline sample x0 to x1 (either way): that range, its edges on
// `grid` (samples from the song's start: a beat with Snap, 10 ms without, 1 with Alt) and cut to what the pass recorded,
// plays lane k; neighbours on one lane merge. null: it all plays the take's own lane (no comp); undefined: more than
// COMP pieces (the room refuses it: rules.js JAM.COMP). A swipe over nothing gives the comp as it is.
const COMP = 32;
function swipeComp(c: Clip, k: number, x0: number, x1: number, grid = 1): Comp | null | undefined {
  const l = c.lanes?.[k],
    on = (x: number) => Math.round(Math.round(x / grid) * grid) - c.start;
  const base: Comp = c.comp?.length ? c.comp : [{ lane: c.lane ?? 0, from: 0 }];
  const a = l && Math.max(on(Math.min(x0, x1)), 0, l.start - c.start),
    b = l && Math.min(on(Math.max(x0, x1)), c.length, l.start + l.length - c.start);
  if (!l || b! <= a!) return c.comp?.length ? c.comp : null;
  const at = (x: number) => base.findLast((s) => s.from <= x)!.lane;
  const all = [...base.filter((s) => s.from < a!), { lane: k, from: a! }, ...(b! < c.length ? [{ lane: at(b!), from: b! }] : []), ...base.filter((s) => s.from > b!)];
  const out = all.reduce((o: Comp, s) => (o.at(-1)?.lane === s.lane ? o : [...o, s]), []);
  if (out.length > COMP) return undefined;
  return out.length === 1 && out[0].lane === c.lane ? null : out;
}
// The file under clip sample u (from its start), for drawing: blob, file sample = u + off, recorded in [lo, hi) (a comp's
// segment: its pass, in its own file for a retake; else the clip's own window)
function sourceAt(c: Clip, u: number) {
  const s = Array.isArray(c.comp) && c.lanes ? c.comp.findLast((x) => x.from <= u) : null,
    l = s && c.lanes![s.lane];
  return l ? { blob: l.blob ?? c.blob, off: l.in - l.start + c.start, lo: l.in, hi: l.in + l.length } : { blob: c.blob, off: c.in, lo: c.in, hi: c.in + c.length };
}
// Every file a clip plays, one per blob ({blob, ext, by, start, drive}: downloads, the cache, waveforms, moves): its
// window's, and a take folder's retake lanes' own (rules.js filesOf)
const filesOf = (c: Clip): { blob: string; ext?: string; by?: string; start: number; drive: boolean }[] => [
  ...new Map(
    [c, ...(c.lanes ?? [])]
      .filter((x) => x.blob)
      .map((x): [string, { blob: string; ext?: string; by?: string; start: number; drive: boolean }] => [x.blob!, { blob: x.blob!, ext: x.ext, by: x.by ?? c.by, start: x.start, drive: !!x.drive }])
  ).values()
];
// Each track's Input (jam.routes: strip -> track id): `key` onto `track` (key null: the track has none; track null: the
// strip feeds none). A track takes one strip and a strip feeds one track: the one there before loses it.
function routeStrip<S>(routes: Map<S, number>, key: S | null, track: number | null | undefined) {
  const out = new Map([...routes].filter(([k, t]) => k !== key && t !== track));
  if (key != null && track != null) out.set(key, track);
  return out;
}
// The one arm state (#719): a track's Input and its R ({ routes, armed: the armed track ids }), set together. A track
// without an Input is never armed, so one that loses its strip to another track is disarmed too.
function setInput<S>({ routes, armed }: Arm<S>, key: S | null, track: number | null | undefined, arm?: boolean): Arm<S> {
  const out = routeStrip(routes, key, track),
    fed = new Set(out.values());
  return { routes: out, armed: new Set([...armed, track].filter((t): t is number => t != null && fed.has(t) && (t !== track || !!arm))) };
}
// What a take records: [strip, track id] for each armed track's Input that can record (strips) on a track still in the
// song (tracks); none armed: [fallback, undefined], onto a new track (none: nothing)
function takePlan<S>({ routes, armed }: Arm<S>, strips: S[], tracks: number[], fallback?: S | null): [S, number | undefined][] {
  const on = [...routes].filter(([k, t]) => armed.has(t) && strips.includes(k) && tracks.includes(t));
  return on.length ? on : fallback ? [[fallback, undefined]] : [];
}

// ---------- track heights (#745; jam-timeline.js): S M L XL for every track, or a track's own height (its bottom edge
// dragged), kept per song on this device. A head's layout is the biggest size its height reaches (under M: S's two lines).
const HEIGHTS: Record<string, number> = { S: 56, M: 96, L: 150, XL: 215 };
const SIZES = Object.keys(HEIGHTS);
const clampHeight = (h: unknown) => Math.round(Math.min(2 * HEIGHTS.XL, Math.max(HEIGHTS.S, Number(h) || HEIGHTS.M)));
const heightSize = (h: number) => ['XL', 'L', 'M'].find((k) => h >= HEIGHTS[k]) ?? 'S';
// A song's saved heights (localStorage's text; missing or bad: the default size) -> { all: a size, tracks: { id: px } }
function heightsOf(text: string | null | undefined, fallback?: string) {
  let v: any = null;
  try {
    v = JSON.parse(text ?? 'null');
  } catch {}
  const tracks: Record<string, number> = {};
  for (const [id, h] of Object.entries(v?.tracks ?? {})) if (Number.isFinite(h)) tracks[id] = clampHeight(h);
  return { all: HEIGHTS[v?.all] ? (v.all as string) : fallback && HEIGHTS[fallback] ? fallback : 'M', tracks };
}
// Fit all tracks: the biggest size at which n tracks (and their 1 px borders) fit in room px; S when none does
const fitSize = (n: number, room: number) => ['XL', 'L', 'M'].find((k) => n * (HEIGHTS[k] + 1) <= room) ?? 'S';

export type { Span, Pass, Clip, Song, Played, Edit, Arm };
export {
  HEIGHTS,
  SIZES,
  clampHeight,
  heightSize,
  heightsOf,
  fitSize,
  filesOf,
  bounceDue,
  setInput,
  punchEnds,
  pfOffset,
  fileRate,
  passesOf,
  takePlace,
  renderNotes,
  tickSamples,
  dropStart,
  notesHeard,
  trimmed,
  clipEdit,
  COMP,
  swipeComp,
  editStep,
  stepSent,
  remapPart,
  sameLanes,
  sourceAt,
  loopUntil,
  takePlan,
  playable,
  levelPoints,
  routeStrip,
  levelAt,
  SEAM,
  PIECES
};
