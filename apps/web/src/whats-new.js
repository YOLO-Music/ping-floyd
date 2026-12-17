// What's new (today's whats-new.ts, for a deploy that has a stamp and no version): which of the two the pill should do.
/** At launch: this build against the last one whose notes you have seen. 'pill' after an update, 'store' to remember it
 * quietly (a first visit here), '' for nothing (a dev build, the same build). */
export function launchNote(build, last) {
  if (!build || build === 'dev' || last === build) return '';
  return last ? 'pill' : 'store';
}
