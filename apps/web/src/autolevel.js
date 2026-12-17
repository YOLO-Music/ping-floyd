// Auto level, as the desktop's mic strip (#1244): rides the gain so the voice sits near -20 dBFS, between -12 and +24 dB,
// up at 3 dB a second and down at 12 dB a second, and holds while the input is quieter than -45 dBFS (a pause, not a
// whisper to lift). Pure: the page's timer feeds it the input's level and applies what it answers.
export const AUTO = { target: -20, min: -12, max: 24, up: 3, down: 12, hold: -45 };

/** The gain (dB) after `dt` seconds, given the gain now and the input's level before the gain, in dBFS. */
export function ride(gain, inDb, dt) {
  if (!(inDb >= AUTO.hold)) return gain; // quiet, or no level at all
  const err = AUTO.target - (inDb + gain); // positive: too quiet
  const next = err > 0 ? gain + Math.min(err, AUTO.up * dt) : gain - Math.min(-err, AUTO.down * dt);
  return Math.max(AUTO.min, Math.min(AUTO.max, next));
}
