// A friend's delay (today's rtc.ts): pure, so the tests check it.

/** The delay a round trip means, in ms. */
export const delayOf = (rtt, smoothest) => Math.ceil(rtt / 2) + (smoothest ? 60 : 0) + 10;
/** 3 good, 2 so-so, 1 bad. */
export const bars = (ms) => (ms > 150 ? 1 : ms > 80 ? 2 : 3);
/** The 2-minute average (the jam tip's measure). */
export const average = (log) => (log.length ? log.reduce((a, s) => a + s.ms, 0) / log.length : 0);
