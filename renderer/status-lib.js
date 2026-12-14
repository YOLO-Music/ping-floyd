// The release dashboard's pure helpers (no DOM): status.html loads it before status.js, status.test.js requires it.

// "v0.2.40" or "0.2.40" -> [0, 2, 40]; anything else (dev, junk) -> null
const versionOf = (v) => { const m = /^v?(\d+)\.(\d+)\.(\d+)$/.exec(String(v ?? '').trim()); return m ? m.slice(1).map(Number) : null; };
// the web app against the latest release: 'live' (same), 'deploying' (the release is newer), 'ahead' (the web is newer:
// a manual deploy), 'unknown' (either is missing or not x.y.z, e.g. a dev build)
function liveState(web, release) {
  const a = versionOf(web), b = versionOf(release);
  if (!a || !b) return 'unknown';
  const d = a.map((n, i) => n - b[i]).find((n) => n) ?? 0;
  return d === 0 ? 'live' : d < 0 ? 'deploying' : 'ahead';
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

// a changes/<branch>.md fragment: an optional first line "New:", "Better:" or "Fixed:" (text after it is a line too),
// then one to three plain lines, "- " or "* " bullets or not. -> {kind, lines}
function fragmentOf(text) {
  const lines = String(text ?? '').split(/\r?\n/).map((l) => l.trim()).filter(Boolean);
  const m = /^(New|Better|Fixed):\s*(.*)$/i.exec(lines[0] ?? '');
  if (m) lines.splice(0, 1, ...(m[2] ? [m[2]] : []));
  const kind = m ? m[1][0].toUpperCase() + m[1].slice(1).toLowerCase() : '';
  return { kind, lines: lines.map((l) => l.replace(/^[-*]\s+/, '')).filter(Boolean) };
}

// Release runs on every push to main, but only a version bump builds: a run that finished in under a minute was that
// check alone. shortcut: by its length, not its jobs (a jobs call each); if release.yml's quick path grows past a minute, read the jobs.
const quiet = (run) => run.status === 'completed' && run.conclusion === 'success' && Date.parse(run.updated_at) - Date.parse(run.run_started_at) < 60000;

// a job's name, short: "build (windows-latest)" -> "build Windows", "deploy / deploy" -> "deploy"
function jobName(name) {
  const os = { windows: 'Windows', macos: 'Mac', ubuntu: 'Linux' };
  return String(name).replace(/^(.+) \/ \1$/, '$1').replace(/\((windows|macos|ubuntu)[^)]*\)/, (_, o) => os[o]).trim();
}

// how many GitHub calls a timed refresh may make: what's left of the hour's budget (60 unauthenticated, per address,
// shared with every tab and device there), spread over the refreshes until it resets, keeping a few for Refresh
function allowance(rate, now, every) {
  if (!rate) return Infinity; // nothing asked yet
  if (now >= rate.reset * 1000) return Infinity; // a new hour
  const ticks = Math.max(1, Math.ceil((rate.reset * 1000 - now) / every));
  return Math.max(0, Math.floor((rate.remaining - 5) / ticks));
}

if (typeof module !== 'undefined') module.exports = { versionOf, liveState, ago, took, metaOf, fragmentOf, quiet, jobName, allowance };
