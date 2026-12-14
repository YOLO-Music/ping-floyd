// A take's place on the timeline from pf-host's take.done passes ({start, in, length} each; one file): a loop take keeps
// every pass as a lane and plays the last full one at first (a first pass punched in mid-loop and a last one cut short by
// Stop are shorter). { place, lanes?, lane? }, or { place: undefined } with no passes (stopped during the count-in).
function takePlace(passes) {
  const all = (Array.isArray(passes) ? passes : []).map((p) => ({ start: p.start, in: p.in, length: p.length }));
  if (all.length < 2) return { place: all[0] };
  const longest = Math.max(...all.map((p) => p.length)), lane = all.findLastIndex((p) => p.length === longest);
  return { place: all[lane], lanes: all, lane };
}

// What a song plays, per track (song.tracks' order): plain clips {blob, ext, start, in, length, gain, fadeIn, fadeOut}
// for pf-host's jam.load and Web Audio alike. A clip's optional gain (linear, 1) and fades (samples) pass through; a comp
// ({lane, from}: from relative to the clip's start) becomes a sub-clip per segment, each from its lane's pass (clamped to
// what the pass recorded), its seams overlapping SEAM samples (5 ms) with linear crossfades that sum to 1.
// At most PIECES in all (pf-host's jam.load refuses more; racing uploads can pass rules.js's cap by one): the rest is left out.
// shortcut: the clip's own fades go on the first and last segment only (cut to their length); upgrade if comps get fades.
const SEAM = 240, PIECES = 512;
function playable(song) {
  let left = PIECES;
  return (song?.tracks ?? []).map((t) => (t.clips ?? []).flatMap((c) => {
    const plain = (start, at, length, fadeIn, fadeOut) => {
      fadeIn = Math.max(0, Math.min(fadeIn, length));
      return { blob: c.blob, ext: c.ext, start, in: at, length, gain: c.gain ?? 1, fadeIn, fadeOut: Math.max(0, Math.min(fadeOut, length - fadeIn)) };
    };
    const comp = Array.isArray(c.comp) && Array.isArray(c.lanes) ? c.comp : [];
    if (!comp.length) return [plain(c.start, c.in, c.length, c.fadeIn ?? 0, c.fadeOut ?? 0)];
    const end = c.start + c.length;
    // each segment's window on the timeline, and the pass it plays (a missing lane: the clip's own window)
    const segs = comp.map((s, i) => ({ from: c.start + s.from, to: i + 1 < comp.length ? c.start + comp[i + 1].from : end, src: c.lanes[s.lane] ?? c }));
    const out = [];
    // each seam widened by half a seam into both neighbours, at most half the shorter one (never three pieces at once)
    const half = (i) => Math.floor(Math.min(SEAM, segs[i - 1].to - segs[i - 1].from, segs[i].to - segs[i].from) / 2); // seam before segs[i]
    segs.forEach((s, i) => {
      // then cut to the clip and to what the pass recorded
      const a = Math.max(i ? s.from - half(i) : s.from, s.src.start, c.start), b = Math.min(i + 1 < segs.length ? s.to + half(i + 1) : s.to, s.src.start + s.src.length, end);
      if (b > a) out.push({ ...plain(a, s.src.in + (a - s.src.start), b - a, 0, 0), first: i === 0, last: i + 1 === segs.length });
    });
    // fades where neighbours overlap: the same samples fade one out and the next in (constant sum)
    for (let i = 1; i < out.length; i++) {
      const p = out[i - 1], q = out[i], n = p.start + p.length - q.start;
      if (n > 0) { p.fadeOut = n; q.fadeIn = n; }
    }
    // the clip's own fades, where they don't reach a seam's (the seam wins: its sum stays the gain)
    if (out[0]?.first) out[0].fadeIn = Math.min(Math.max(out[0].fadeIn, c.fadeIn ?? 0), out[0].length - out[0].fadeOut);
    const z = out.at(-1);
    if (z?.last) z.fadeOut = Math.min(Math.max(z.fadeOut, c.fadeOut ?? 0), z.length - z.fadeIn);
    return out.map(({ first, last, ...x }) => plain(x.start, x.in, x.length, x.fadeIn, x.fadeOut));
  })).map((clips) => { const kept = clips.slice(0, Math.max(0, left)); left -= kept.length; return kept; });
}

// A clip's level (gain × its fades) at timeline sample s: pf-host's render() computes the same per sample
const clipLevel = (c, s) => { const u = s - c.start, r = c.start + c.length - s; return c.gain * (u < c.fadeIn ? u / c.fadeIn : 1) * (r < c.fadeOut ? r / c.fadeOut : 1); };
const levelAt = (c, s) => (s >= c.start && s < c.start + c.length ? clipLevel(c, s) : 0);
// Its level from timeline sample `from` on, as [sample, level] points with straight lines between (a Web Audio gain's
// setValueAtTime, then linearRampToValueAtTime to each): exact, since playable's fades never overlap
function levelPoints(c, from) {
  const a = Math.max(from, c.start), end = c.start + c.length;
  const at = [a, c.start + c.fadeIn, end - c.fadeOut, end].filter((s, i) => !i || s > a);
  return [...new Set(at)].map((s) => [s, clipLevel(c, s)]);
}

if (typeof module !== 'undefined') module.exports = { takePlace, playable, levelAt, levelPoints, SEAM, PIECES };
