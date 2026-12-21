// dB for your own mix of a friend (no boost: 0 dB is as they send it). The fader's floor is silence.
// shortcut: the floor is -60 dB; finer cuts need a wider scale
export const FLOOR = -60;
export const toDb = (v) => (v <= 0 ? FLOOR : Math.max(FLOOR, 20 * Math.log10(v)));
export const toVol = (db) => (db <= FLOOR ? 0 : Math.min(1, 10 ** (db / 20)));
export const dbText = (v) => (v <= 0 ? '-inf dB' : `${toDb(v).toFixed(1)} dB`);
