// What's new (today's whats-new.ts, for a deploy that has a stamp and no version): which of the two the pill should do.
/** At launch: this build against the last one whose notes you have seen. 'pill' after an update, 'store' to remember it
 * quietly (a first visit here), '' for nothing (a dev build, the same build). */
/** The deploy's version stamp; '' for a dev build. */
export const version = () => {
  const v = document.querySelector('meta[name="version"]')?.content;
  return v && v !== 'dev' ? v : '';
};
/** The releases since the one you came from, newest first; at least the newest. */
export function notesSince(all, from) {
  const since = all.filter((n) => from && n.version.localeCompare(from, undefined, { numeric: true }) > 0);
  return since.length ? since : all.slice(0, 1);
}
export function launchNote(build, last) {
  if (!build || build === 'dev' || last === build) return '';
  return last ? 'pill' : 'store';
}
