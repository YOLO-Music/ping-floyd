// The release dashboard's pure helpers (no DOM): status.html loads it before status.js, status.test.js requires it.

// "v0.2.40" or "0.2.40" -> [0, 2, 40]; anything else (dev, junk) -> null
const versionOf = (v) => {
  const m = /^v?(\d+)\.(\d+)\.(\d+)$/.exec(String(v ?? '').trim());
  return m ? m.slice(1).map(Number) : null;
};
// the web app against the latest release: 'live' (same), 'deploying' (the release is newer), 'ahead' (the web is newer:
// a manual deploy), 'unknown' (either is missing or not x.y.z, e.g. a dev build)
function liveState(web, release) {
  const a = versionOf(web),
    b = versionOf(release);
  if (!a || !b) return 'unknown';
  const d = a.map((n, i) => n - b[i]).find((n) => n) ?? 0;
  return d === 0 ? 'live' : d < 0 ? 'deploying' : 'ahead';
}

// the headline: release.yml deploys first and publishes the GitHub release last, so while a Release (or Deploy) run
// is active the web is either still the old version ('deploying') or already the new one ('publishing'); 'ahead'
// with nothing running is a manual deploy of something newer than the latest release
function headline(web, release, active) {
  const s = liveState(web, release);
  if (s === 'unknown') return s;
  if (s === 'ahead') return active ? 'publishing' : 'ahead';
  return active ? 'deploying' : s;
}

// how long ago an ISO time was, short: "just now", "5 min ago", "2 h ago", "3 d ago"
function ago(iso, now = Date.now()) {
  const s = Math.max(0, (now - Date.parse(iso)) / 1000);
  if (!Number.isFinite(s)) return '';
  if (s < 60) return 'just now';
  if (s < 3600) return `${Math.floor(s / 60)} min ago`;
  if (s < 86400) return `${Math.floor(s / 3600)} h ago`;
  return `${Math.floor(s / 86400)} d ago`;
}

// a run's length or a job's: "45 s", "12 min", "1 h 5 min"
function took(from, to) {
  const s = Math.round((Date.parse(to) - Date.parse(from)) / 1000);
  if (!(s >= 0)) return '';
  if (s < 60) return `${s} s`;
  const m = Math.round(s / 60);
  return m < 60 ? `${m} min` : `${Math.floor(m / 60)} h ${m % 60} min`;
}

// a meta tag's content from an HTML page's text (the deploy stamps version and build into index.html)
const metaOf = (html, name) => new RegExp(`<meta name="${name}" content="([^"]*)"`).exec(String(html))?.[1] ?? null;

// a changes/<branch>.md fragment, read as scripts/changelog.js reads it: a line "New", "Better" or "Fixed" (a colon or
// "## " allowed) starts that group, every other line is a bullet ("- " or "* " or not). -> [[kind, lines], …], '' = no group
function fragmentOf(text) {
  const groups = [];
  for (const raw of String(text ?? '').split(/\r?\n/)) {
    const line = raw.trim(),
      m = /^(?:#+\s*)?(new|better|fixed):?$/i.exec(line);
    if (m) groups.push([m[1][0].toUpperCase() + m[1].slice(1).toLowerCase(), []]);
    else if (line) (groups.at(-1) ?? groups[groups.push(['', []]) - 1])[1].push(line.replace(/^[-*]\s+/, ''));
  }
  return groups.filter(([, lines]) => lines.length);
}

// Release runs on every push to main, but only a version bump builds: a run that was cancelled, or finished with every
// job but `version` skipped, did nothing worth showing. A running or failed one always shows (its jobs may not exist yet).
const quiet = (run, jobs) =>
  run.conclusion === 'cancelled' || (run.status === 'completed' && run.conclusion === 'success' && Array.isArray(jobs) && jobs.every((j) => j.name === 'version' || j.conclusion === 'skipped'));

// a job's name, short: "build (windows-latest)" -> "build Windows", "deploy / deploy" -> "deploy"
function jobName(name) {
  const os = { windows: 'Windows', macos: 'Mac', ubuntu: 'Linux' };
  return String(name)
    .replace(/^(.+) \/ \1$/, '$1')
    .replace(/\((windows|macos|ubuntu)[^)]*\)/, (_, o) => os[o])
    .trim();
}

// how many GitHub calls a timed refresh may make: what's left of the hour's budget (60 unauthenticated, per address,
// shared with every tab and device there), spread over the refreshes until it resets, keeping a few for Refresh
function allowance(rate, now, every) {
  if (!rate) return Infinity; // nothing asked yet
  if (now >= rate.reset * 1000) return Infinity; // a new hour
  const ticks = Math.max(1, Math.ceil((rate.reset * 1000 - now) / every));
  return Math.max(0, Math.floor((rate.remaining - 5) / ticks));
}

// S4's global bridge: the e2e scripts' page.evaluate and theme.js (a classic script) reach these as globals (shrink it)
Object.entries({ quiet: { get: () => quiet }, took: { get: () => took }, headline: { get: () => headline }, ago: { get: () => ago } }).forEach(
  ([k, d]) => Object.hasOwn(globalThis, k) || Object.defineProperty(globalThis, k, { ...d, configurable: true })
);
export { metaOf, headline, ago, quiet, took, jobName, fragmentOf, allowance, versionOf, liveState };
