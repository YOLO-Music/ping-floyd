// A take's place on the timeline from pf-host's take.done passes ({start, in, length} each; one file): a loop take keeps
// every pass as a lane and plays the last full one at first (a first pass punched in mid-loop and a last one cut short by
// Stop are shorter). { place, lanes?, lane? }, or { place: undefined } with no passes (stopped during the count-in).
function takePlace(passes) {
  const all = (Array.isArray(passes) ? passes : []).map((p) => ({ start: p.start, in: p.in, length: p.length }));
  if (all.length < 2) return { place: all[0] };
  const longest = Math.max(...all.map((p) => p.length)), lane = all.findLastIndex((p) => p.length === longest);
  return { place: all[lane], lanes: all, lane };
}

if (typeof module !== 'undefined') module.exports = { takePlace };
