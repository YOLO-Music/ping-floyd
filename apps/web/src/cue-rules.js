// What decides which cue plays (pure: the tests check these, never a sound).

/** The cue a change of (muted, deafened) asks for; Deafen wins over Mute when both change. */
export function stateCue(was, now) {
  if (now.deafened !== was.deafened) return now.deafened ? 'deafen' : 'undeafen';
  if (now.muted !== was.muted) return now.muted ? 'mute' : 'unmute';
  return null;
}

/** Whether a blip plays: the switch is on, and never while deafened (Deafen's own blip excepted). */
export const blipAllowed = (kind, deafened, on) => on && (!deafened || kind === 'deafen');

/** Who joined and who left between two lists of ids. */
export const diffVoice = (before, after) => ({
  joined: after.filter((i) => !before.includes(i)),
  left: before.filter((i) => !after.includes(i))
});
