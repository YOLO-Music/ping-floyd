// The release dashboard (status.html, web only): what's live, the release pipeline, what's coming and what's in progress,
// from GitHub's public API (no token: the repo is public) and the deployed index.html's version meta. GitHub allows 60
// unauthenticated calls an hour per address, so every answer is kept in sessionStorage, a timed refresh asks only for
// what is stale and only as much as allowance() leaves (status-lib.js), and nothing is asked while the tab is hidden.
const REPO = 'awgibson/ping-floyd';
const API = `https://api.github.com/repos/${REPO}/`;
const RAW = `https://raw.githubusercontent.com/${REPO}/`; // the fragments' text: not the API, so not its budget
const EVERY = 2 * 60e3, HOT = 2 * 60e3, COLD = 10 * 60e3; // the timer; how stale running things and the rest may get
const $ = (id) => document.getElementById(id);

// DOM from data: text only ever as textContent (API text is untrusted)
function el(tag, props = {}, ...kids) {
  const n = Object.assign(document.createElement(tag), props);
  n.append(...kids.flat().filter((k) => k != null && k !== false));
  return n;
}
const link = (url, text) => /^https:\/\/github\.com\//.test(String(url)) ? el('a', { href: url, textContent: text, rel: 'noopener' }) : el('span', { textContent: text });
const pill = (cls, text) => el('span', { className: `pill ${cls}`, textContent: text });

const load = (k) => { try { return JSON.parse(sessionStorage[k] ?? 'null'); } catch { return null; } };
const save = (k, v) => { try { sessionStorage[k] = JSON.stringify(v); } catch {} }; // full: the next refresh asks again
let rate = load('gh:rate'); // {remaining, reset} from the last answer's headers
let budget = 0, cap = Infinity, limited = 0, problems = [];

// an answer (an API path, or a whole URL), from the cache while younger than ttl (Refresh: 30 s at most) or while
// there's no budget left, else asked (404: null). free: not GitHub's API, so not its budget.
async function get(path, ttl, free) {
  const key = `gh:${path}`, c = load(key);
  if (c && (Date.now() - c.at < (ttl === Infinity ? ttl : Math.min(ttl, cap)) || (!free && budget <= 0))) return c.data;
  if (!free && budget <= 0) return undefined;
  if (!free) budget--;
  try {
    const url = path.startsWith('https://') ? path : API + path;
    const res = await fetch(url, url.startsWith('https://api.github.com/') ? { headers: { Accept: 'application/vnd.github+json' } } : {});
    const left = res.headers.get('x-ratelimit-remaining'), reset = Number(res.headers.get('x-ratelimit-reset'));
    if (!free && left !== null && res.headers.get('x-ratelimit-resource') !== 'search') save('gh:rate', rate = { remaining: Number(left), reset });
    if ((res.status === 403 || res.status === 429) && left === '0') { limited = reset; budget = 0; return c?.data; }
    if (!res.ok && res.status !== 404) throw new Error(`GitHub answered ${res.status} for ${path.split('?')[0]}.`);
    const data = res.status === 404 ? null : free ? await res.text() : await res.json();
    save(key, { at: Date.now(), data });
    return data;
  } catch (e) {
    problems.push(e.message.startsWith('GitHub') ? e.message : `Couldn't reach GitHub (${e.message}).`);
    return c?.data;
  }
}

const STATE = { success: ['ok', '✓'], failure: ['bad', '✗'], cancelled: ['off', '⊘'], skipped: ['off', '–'], timed_out: ['bad', '✗'] };
const stateOf = (x) => x.status === 'completed' ? (STATE[x.conclusion] ?? ['off', x.conclusion ?? '?']) : ['run', x.status === 'in_progress' ? '…' : '◷'];

async function liveNow(rel) {
  let html = '';
  try { html = await (await fetch('/', { cache: 'no-store' })).text(); } catch {}
  const web = metaOf(html, 'version'), build = metaOf(html, 'build');
  const s = liveState(web, rel?.tag_name);
  const box = $('live');
  box.replaceChildren(
    el('div', { className: 'live-row' },
      { live: pill('ok', 'Live'), deploying: pill('run', 'Deploying…'), ahead: pill('off', 'Web is newer') }[s] ?? pill('off', web === 'dev' ? 'Dev build' : 'Unknown')),
    el('dl', { className: 'facts' },
      el('dt', { textContent: 'Web app' }),
      el('dd', {}, web ?? '?', build && build !== 'dev' ? [' · build ', /^[0-9a-f]{7,40}$/.test(build) ? link(`https://github.com/${REPO}/commit/${build}`, build) : build] : null),
      el('dt', { textContent: 'Latest release' }),
      el('dd', {}, rel ? [link(rel.html_url, rel.tag_name), ` · ${ago(rel.published_at)}`] : rel === null ? 'none yet' : 'not loaded yet')),
    rel?.body ? el('div', { className: 'notes', textContent: rel.body.trim() }) : null);
}

async function pipeline() {
  const runs = [
    ...((await get('actions/workflows/release.yml/runs?per_page=10', HOT))?.workflow_runs ?? []).filter((r) => !quiet(r)).slice(0, 3),
    ...((await get('actions/workflows/deploy.yml/runs?per_page=2', COLD))?.workflow_runs ?? []),
  ].filter((r) => Number.isSafeInteger(r.id));
  const rows = [];
  for (const r of runs) {
    const path = `actions/runs/${r.id}/jobs`;
    const done = r.status === 'completed' && load(`gh:${path}`)?.data?.jobs?.every((j) => j.status === 'completed');
    const jobs = (await get(path, done ? Infinity : HOT))?.jobs ?? [];
    const [cls, mark] = stateOf(r);
    rows.push(el('li', { className: 'run' },
      el('div', { className: 'run-head' }, pill(cls, mark), link(r.html_url, `${r.name}: ${r.display_title}`)),
      el('div', { className: 'sub', textContent: `${ago(r.run_started_at)}${r.status === 'completed' ? ` · took ${took(r.run_started_at, r.updated_at)}` : ''} · ${r.head_branch}` }),
      jobs.length ? el('ul', { className: 'jobs' }, jobs.map((j) => { const [c, m] = stateOf(j); return el('li', { className: `job ${c}`, title: j.conclusion ?? j.status, textContent: `${m} ${jobName(j.name)}` }); })) : null));
  }
  $('runs').replaceChildren(...(rows.length ? rows : [el('li', { className: 'sub', textContent: 'No runs loaded yet.' })]));
}

async function comingNext(rel) {
  const list = await get('contents/changes?ref=main', COLD);
  const box = $('next');
  if (Array.isArray(list)) { // the changes/ fragments: what the next release's notes are made of
    const files = list.filter((f) => f.type === 'file' && /\.md$/i.test(f.name) && !/^readme\.md$/i.test(f.name) && String(f.download_url).startsWith(RAW)).slice(0, 40);
    const items = [];
    for (const f of files) {
      const text = await get(f.download_url, COLD, true);
      if (text == null) continue;
      const { kind, lines } = fragmentOf(text);
      items.push(el('li', { className: 'frag' }, kind ? pill(kind.toLowerCase(), kind) : null,
        el('ul', {}, lines.map((l) => el('li', { textContent: l }))), el('div', { className: 'sub', textContent: f.name.replace(/\.md$/i, '') })));
    }
    box.replaceChildren(items.length ? el('ul', { className: 'list' }, items) : el('p', { className: 'sub', textContent: 'Nothing waiting: everything merged is released.' }));
    return;
  }
  if (list === undefined || !rel?.published_at) { box.replaceChildren(el('p', { className: 'sub', textContent: 'Not loaded yet.' })); return; }
  // no changes/ folder: the pull requests merged since the latest release
  const q = encodeURIComponent(`repo:${REPO} is:pr is:merged merged:>${rel.published_at}`);
  const found = await get(`https://api.github.com/search/issues?q=${q}&sort=updated&per_page=30`, COLD);
  const prs = found?.items ?? [];
  box.replaceChildren(el('p', { className: 'sub', textContent: `Pull requests merged since ${rel.tag_name}:` }),
    prs.length ? el('ul', { className: 'list' }, prs.map((p) => el('li', {}, link(p.html_url, `#${p.number} ${p.title}`), el('span', { className: 'sub', textContent: ` · ${ago(p.closed_at)}` }))))
      : el('p', { className: 'sub', textContent: found ? 'None yet.' : 'Not loaded yet.' }));
}

async function inProgress() {
  const prs = await get('pulls?state=open&per_page=30', COLD);
  $('open').replaceChildren(...(Array.isArray(prs) && prs.length ? prs.map((p) => el('li', {},
    p.draft ? pill('off', 'Draft') : null, link(p.html_url, `#${p.number} ${p.title}`), el('span', { className: 'sub', textContent: ` · ${ago(p.created_at)}` })))
    : [el('li', { className: 'sub', textContent: prs ? 'No open pull requests.' : 'Not loaded yet.' })]));
}

let running = null;
function refresh(force) {
  return running ??= (async () => {
    budget = force ? Infinity : allowance(rate, Date.now(), EVERY);
    cap = force ? 30e3 : Infinity;
    problems = []; limited = 0;
    const rel = await get('releases/latest', COLD);
    await liveNow(rel); // first: the page's own answer, and the one most looked at
    await pipeline(); await comingNext(rel); await inProgress();
    const hhmm = (t) => new Date(t).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
    const note = limited ? `GitHub's rate limit is reached; try again at ${hhmm(limited * 1000)}.` : problems[0] ?? '';
    $('note').textContent = note; $('note').hidden = !note;
    $('updated').textContent = `Updated ${hhmm(Date.now())}${rate ? ` · ${rate.remaining} GitHub calls left this hour` : ''}`;
  })().finally(() => { running = null; });
}

$('refresh').addEventListener('click', () => refresh(true));
setInterval(() => { if (!document.hidden) refresh(false); }, EVERY);
document.addEventListener('visibilitychange', () => { if (!document.hidden) refresh(false); });
refresh(false);
