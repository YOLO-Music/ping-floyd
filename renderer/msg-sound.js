// The message sound's choices: "Uh-oh" (ours, synthesized: no recording), "Classic" (soundboard.js's two blips) and a
// file the person picks (kept on this device only, in IndexedDB). Dual-format: the page and host.test.js use it.
const MSG_FILE_MAX = 200 * 1024; // bytes of a custom sound
const MSG_SEC_MAX = 3; // seconds of it, once decoded
const MSG_KINDS = ['uhoh', 'classic', 'custom'];
// A refusal's words for a picked file, or '' when it is fine
function msgSoundError(size, seconds) {
  if (size > MSG_FILE_MAX) return `That file is ${Math.ceil(size / 1024)} KB: pick one under ${MSG_FILE_MAX / 1024} KB.`;
  if (!(seconds > 0) || seconds > MSG_SEC_MAX) return `That sound is ${Number.isFinite(seconds) ? seconds.toFixed(1) : '?'} s: pick one of ${MSG_SEC_MAX} seconds or less.`;
  return '';
}
// The kind to play: a synced "custom" on a device without the file (or anything unknown) is Uh-oh
function msgSoundKind(stored, hasFile) {
  if (stored === 'classic') return 'classic';
  return stored === 'custom' && hasFile ? 'custom' : 'uhoh';
}
// "Uh-oh", ~350 ms, our own design: two voice-like blips (a falling fourth), each a pair of detuned saws through a
// formant bandpass ("uh" then a rounder "oh"), a soft attack and a quick pitch dip. Peak stays under -12 dBFS.
function uhoh(ctx, t, out = ctx.destination) {
  const master = new GainNode(ctx, { gain: 0.33 });
  master.connect(out);
  [
    { at: 0, f: 480, form: 900, len: 0.15 },
    { at: 0.19, f: 360, form: 560, len: 0.16 }
  ].forEach(({ at, f, form, len }) => {
    const s = t + at;
    const g = new GainNode(ctx, { gain: 0 });
    g.gain.setValueAtTime(0, s);
    g.gain.linearRampToValueAtTime(1, s + 0.025); // soft attack
    g.gain.setValueAtTime(1, s + len * 0.55);
    g.gain.exponentialRampToValueAtTime(0.001, s + len);
    const bp = new BiquadFilterNode(ctx, { type: 'bandpass', frequency: form, Q: 4 });
    bp.frequency.setValueAtTime(form * 1.15, s); // the formant closes as the vowel does
    bp.frequency.exponentialRampToValueAtTime(form * 0.85, s + len);
    bp.connect(g).connect(master);
    for (const detune of [-7, 7]) {
      const o = new OscillatorNode(ctx, { type: 'sawtooth', frequency: f, detune });
      o.frequency.setValueAtTime(f * 1.07, s); // the quick dip
      o.frequency.exponentialRampToValueAtTime(f * 0.95, s + 0.09);
      o.connect(bp);
      o.start(s);
      o.stop(s + len + 0.02);
    }
  });
}
// S4's global bridge: the e2e scripts' page.evaluate and theme.js (a classic script) reach these as globals (shrink it)
Object.entries({ msgSoundKind: { get: () => msgSoundKind }, uhoh: { get: () => uhoh } }).forEach(
  ([k, d]) => Object.hasOwn(globalThis, k) || Object.defineProperty(globalThis, k, { ...d, configurable: true })
);
export { msgSoundKind, MSG_FILE_MAX, msgSoundError, uhoh, MSG_SEC_MAX, MSG_KINDS };
