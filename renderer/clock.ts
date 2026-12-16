// The room clock (dual-format: the page and host.test.js). Each {t:'time'} round trip is a sample: c (sent, our clock),
// s (the room server's Date.now()), r (answered, our clock). The answer is taken as made halfway, so the offset to add to
// our clock is s − (c + r) / 2, wrong by at most rtt / 2 (the uncertainty shown as "in sync ±N ms"). The quickest round
// trip wins: it waited least in any queue.
function clockOf(samples: Iterable<{ c: number; s: number; r: number }>) {
  let best: { offset: number; rtt: number } | null = null;
  for (const { c, s, r } of samples) if (r >= c && (!best || r - c < best.rtt)) best = { offset: s - (c + r) / 2, rtt: r - c };
  return best;
}
// A click started at room time `at` (beat 0, the bar's first) at `bpm`: its first beat at or after room time `t`
function beatFrom(at: number, bpm: number, t: number) {
  const period = 60000 / bpm,
    n = Math.max(0, Math.ceil((t - at) / period - 1e-9));
  return { n, time: at + n * period, period };
}
export { clockOf, beatFrom };
