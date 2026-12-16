// What's new (app.js noteVersion, openWhatsNew): which notes to offer and show. Pure (no DOM, no storage), so
// test/whats-new.test.js checks it with fixed version lists instead of the whats-new.json each release rewrites.

const newer = (a: string, b: string) => a.localeCompare(b, 'en', { numeric: true }) > 0; // 0.10.0 after 0.9.0
// At launch: this build's version v ('dev' in a dev build) against last (the version whose notes you've seen) and named
// (you have a name: not a first install). 'pill' after an update (or for a friend from before the pill came, no last),
// 'store' to remember v quietly (a first install, a rollback), '' for nothing (a dev build, the same version)
function launchNote(v: string, last: string | null | undefined, named: boolean) {
  if (v === 'dev' || last === v) return '';
  return (last ? newer(v, last) : named) ? 'pill' : 'store';
}
// The releases to show from all (newest first): none newer than this build (mine; '' in a dev build: all of them), and
// from the pill only those since the version you came from (from); the newest one if that leaves none
function notesSince<N extends { version: string }>(all: N[], mine: string | null, from?: string | null) {
  const have = all.filter((n) => !mine || !newer(n.version, mine)),
    since = have.filter((n) => !from || newer(n.version, from));
  return since.length ? since : have.slice(0, 1);
}

export { newer, launchNote, notesSince };
