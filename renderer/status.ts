// The release dashboard (status.html, web only): what's live, the release pipeline, what's coming and what's in progress,
// from GitHub's public API (no token: the repo is public) and the deployed index.html's version meta. GitHub allows 60
// unauthenticated calls an hour per address, so every answer is kept in sessionStorage, a timed refresh asks only for
// what is stale and only as much as allowance() leaves (status-lib.js), and nothing is asked while the tab is hidden.
import './status-lib.js';
import { metaOf, headline, ago, quiet, took, jobName, fragmentOf, allowance } from './status-lib.js';
const REPO = 'YOLO-Music/ping-floyd';
const API = `https://api.github.com/repos/${REPO}/`;
const RAW = `https://raw.githubusercontent.com/${REPO}/`; // the fragments' text: not the API, so not its budget
const EVERY = 2 * 60e3,
  HOT = 2 * 60e3,
  COLD = 10 * 60e3; // the timer; how stale running things and the rest may get
const $ = (id: string) => document.getElementById(id)!; // status.html's own ids (check-scripts.js ids)

// DOM from data: text only ever as textContent (API text is untrusted)
type Kid = Node | string | null | false | undefined | Kid[];
function el<K extends keyof HTMLElementTagNameMap>(tag: K, props: Partial<HTMLElementTagNameMap[K]> = {}, ...kids: Kid[]) {
  const n = Object.assign(document.createElement(tag), props);
  n.append(...(kids.flat(Infinity as 1) as (Node | string | null | false | undefined)[]).filter((k): k is Node | string => k != null && k !== false));
  return n;
}
const link = (url: unknown, text: string) => (/^https:\/\/github\.com\//.test(String(url)) ? el('a', { href: String(url), textContent: text, rel: 'noopener' }) : el('span', { textContent: text }));
const pill = (cls: string, text: string) => el('span', { className: `pill ${cls}`, textContent: text });

const load = (k: string) => {
  try {
    return JSON.parse(sessionStorage[k] ?? 'null');
  } catch {
    return null;
  }
};
const save = (k: string, v: unknown) => {
  try {
    sessionStorage[k] = JSON.stringify(v);
  } catch {}
}; // full: the next refresh asks again
let rate: { remaining: number; reset: number } | null = load('gh:rate'); // {remaining, reset} from the last answer's headers
let budget = 0,
  cap = Infinity,
  limited = 0,
  problems: string[] = [];

// an answer (an API path, or a whole URL), from the cache while younger than ttl (Refresh: 30 s at most) or while
// there's no budget left, else asked (404: null). free: not GitHub's API, so not its budget.
// GitHub's JSON (untrusted: read field by field, shown as text) or a fragment's text; undefined: not asked (no budget)
async function get(path: string, ttl: number, free?: boolean): Promise<any> {
  const key = `gh:${path}`,
    c = load(key);
  if (c && (Date.now() - c.at < (ttl === Infinity ? ttl : Math.min(ttl, cap)) || (!free && budget <= 0))) return c.data;
  if (!free && budget <= 0) return undefined;
  if (!free) budget--;
  try {
    const url = path.startsWith('https://') ? path : API + path;
    const res = await fetch(url, url.startsWith('https://api.github.com/') ? { headers: { Accept: 'application/vnd.github+json' } } : {});
    const left = res.headers.get('x-ratelimit-remaining'),
      reset = Number(res.headers.get('x-ratelimit-reset'));
    if (!free && left !== null && res.headers.get('x-ratelimit-resource') !== 'search') save('gh:rate', (rate = { remaining: Number(left), reset }));
    if ((res.status === 403 || res.status === 429) && left === '0') {
      limited = reset;
      budget = 0;
      return c?.data;
    }
    if (!res.ok && res.status !== 404) throw new Error(`GitHub answered ${res.status} for ${path.split('?')[0]}.`);
    const data = res.status === 404 ? null : free ? await res.text() : await res.json();
    save(key, { at: Date.now(), data });
    return data;
  } catch (e) {
    const m = e instanceof Error ? e.message : String(e);
    problems.push(m.startsWith('GitHub') ? m : `Couldn't reach GitHub (${m}).`);
    return c?.data;
  }
}

const STATE: Record<string, [string, string]> = { success: ['ok', '✓'], failure: ['bad', '✗'], cancelled: ['off', '⊘'], skipped: ['off', '–'], timed_out: ['bad', '✗'] };
type Run = { status: string; conclusion: string | null };
const stateOf = (x: Run): [string, string] => (x.status === 'completed' ? (STATE[x.conclusion ?? ''] ?? ['off', x.conclusion ?? '?']) : ['run', x.status === 'in_progress' ? '…' : '◷']);

async function liveNow(rel: any, active: boolean) {
  let html = '';
  try {
    html = await (await fetch('/', { cache: 'no-store' })).text();
  } catch {}
  const web = metaOf(html, 'version'),
    build = metaOf(html, 'build');
  const s = headline(web, rel?.tag_name, active);
  const box = $('live');
  const pills: Record<string, HTMLElement> = { live: pill('ok', 'Live'), deploying: pill('run', 'Deploying…'), publishing: pill('run', 'Publishing release…'), ahead: pill('off', 'Web is newer') };
  box.replaceChildren(
    el('div', { className: 'live-row' }, pills[s] ?? pill('off', web === 'dev' ? 'Dev build' : 'Unknown')),
    el(
      'dl',
      { className: 'facts' },
      el('dt', { textContent: 'Web app' }),
      el('dd', {}, web ?? '?', build && build !== 'dev' ? [' · build ', /^[0-9a-f]{7,40}$/.test(build) ? link(`https://github.com/${REPO}/commit/${build}`, build) : build] : null),
      el('dt', { textContent: 'Latest release' }),
      el('dd', {}, rel ? [link(rel.html_url, rel.tag_name), ` · ${ago(rel.published_at)}`] : rel === null ? 'none yet' : 'not loaded yet')
    ),
    ...(rel?.body ? [el('div', { className: 'notes', textContent: rel.body.trim() })] : [])
  );
}

// the last 3 Release runs that did something and the last 2 manual Deploys, each with its jobs -> whether one is running
async function pipeline() {
  const ok = (r: any) => Number.isSafeInteger(r.id);
  const release: any[] = ((await get('actions/workflows/release.yml/runs?per_page=10', HOT))?.workflow_runs ?? []).filter(ok);
  const deploys: any[] = ((await get('actions/workflows/deploy.yml/runs?per_page=2', COLD))?.workflow_runs ?? []).filter(ok);
  const rows: HTMLElement[] = [],
    shown = new Map<string, number>(); // workflow -> runs shown
  let active = false;
  for (const r of [...release, ...deploys]) {
    const kind = release.includes(r) ? 'release' : 'deploy';
    if ((shown.get(kind) ?? 0) >= (kind === 'release' ? 3 : 2) || quiet(r)) continue; // cancelled: no jobs call
    const path = `actions/runs/${r.id}/jobs`;
    const done = r.status === 'completed' && load(`gh:${path}`)?.data?.jobs?.every((j: Run) => j.status === 'completed');
    const jobs = (await get(path, done ? Infinity : HOT))?.jobs;
    // a finished run whose jobs aren't known yet (no budget) is most likely a merge's version check: shown once they are
    if (r.status === 'completed' && (!Array.isArray(jobs) || quiet(r, jobs))) continue;
    shown.set(kind, (shown.get(kind) ?? 0) + 1);
    active ||= r.status !== 'completed';
    const [cls, mark] = stateOf(r);
    rows.push(
      el(
        'li',
        { className: 'run' },
        el('div', { className: 'run-head' }, pill(cls, mark), link(r.html_url, `${r.name}: ${r.display_title}`)),
        el('div', { className: 'sub', textContent: `${ago(r.run_started_at)}${r.status === 'completed' ? ` · took ${took(r.run_started_at, r.updated_at)}` : ''} · ${r.head_branch}` }),
        jobs?.length
          ? el(
              'ul',
              { className: 'jobs' },
              jobs.map((j: Run & { name: string }) => {
                const [c, m] = stateOf(j);
                return el('li', { className: `job ${c}`, title: j.conclusion ?? j.status, textContent: `${m} ${jobName(j.name)}` });
              })
            )
          : null
      )
    );
  }
  $('runs').replaceChildren(...(rows.length ? rows : [el('li', { className: 'sub', textContent: release.length ? 'No releases or deploys lately.' : 'No runs loaded yet.' })]));
  return active;
}

async function comingNext(rel: any) {
  const list = await get('contents/changes?ref=main', COLD);
  const box = $('next');
  if (Array.isArray(list)) {
    // the changes/ fragments: what the next release's notes are made of
    const files = list.filter((f: any) => f.type === 'file' && /\.md$/i.test(f.name) && !/^readme\.md$/i.test(f.name) && String(f.download_url).startsWith(RAW)).slice(0, 40);
    const items: HTMLElement[] = [];
    for (const f of files) {
      const text = await get(f.download_url, COLD, true);
      if (text == null) continue;
      items.push(
        el(
          'li',
          { className: 'frag' },
          fragmentOf(text)
            .map(([kind, lines]) => [
              kind ? pill(kind.toLowerCase(), kind) : null,
              el(
                'ul',
                {},
                lines.map((l) => el('li', { textContent: l }))
              )
            ])
            .flat(),
          el('div', { className: 'sub', textContent: f.name.replace(/\.md$/i, '') })
        )
      );
    }
    box.replaceChildren(items.length ? el('ul', { className: 'list' }, items) : el('p', { className: 'sub', textContent: 'Nothing waiting: everything merged is released.' }));
    return;
  }
  if (list === undefined || !rel?.published_at) {
    box.replaceChildren(el('p', { className: 'sub', textContent: 'Not loaded yet.' }));
    return;
  }
  // no changes/ folder (a release deletes the fragments; git keeps no empty folder): the PRs merged since the release
  const q = encodeURIComponent(`repo:${REPO} is:pr is:merged merged:>${rel.published_at}`);
  const found = await get(`https://api.github.com/search/issues?q=${q}&sort=updated&per_page=30`, COLD);
  const prs: any[] = found?.items ?? [];
  box.replaceChildren(
    el('p', { className: 'sub', textContent: `No release notes waiting in changes/. Pull requests merged since ${rel.tag_name}:` }),
    prs.length
      ? el(
          'ul',
          { className: 'list' },
          prs.map((p) => el('li', {}, link(p.html_url, `#${p.number} ${p.title}`), el('span', { className: 'sub', textContent: ` · ${ago(p.closed_at)}` })))
        )
      : el('p', { className: 'sub', textContent: found ? 'None yet.' : 'Not loaded yet.' })
  );
}

async function inProgress() {
  const prs = await get('pulls?state=open&per_page=30', COLD);
  $('open').replaceChildren(
    ...(Array.isArray(prs) && prs.length
      ? prs.map((p: any) => el('li', {}, p.draft ? pill('off', 'Draft') : null, link(p.html_url, `#${p.number} ${p.title}`), el('span', { className: 'sub', textContent: ` · ${ago(p.created_at)}` })))
      : [el('li', { className: 'sub', textContent: prs ? 'No open pull requests.' : 'Not loaded yet.' })])
  );
}

let running: Promise<void> | null = null;
function refresh(force: boolean) {
  return (running ??= (async () => {
    budget = force ? Infinity : allowance(rate, Date.now(), EVERY);
    cap = force ? 30e3 : Infinity;
    problems = [];
    limited = 0;
    // the pipeline first: while a run is active the release may appear any minute (release.yml publishes it after deploy)
    const active = await pipeline();
    const rel = await get('releases/latest', active ? HOT : COLD);
    await liveNow(rel, active);
    await comingNext(rel);
    await inProgress();
    const hhmm = (t: number) => new Date(t).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
    const note = limited ? `GitHub's rate limit is reached; try again at ${hhmm(limited * 1000)}.` : (problems[0] ?? '');
    $('note').textContent = note;
    $('note').hidden = !note;
    $('updated').textContent = `Updated ${hhmm(Date.now())}${rate ? ` · ${rate.remaining} GitHub calls left this hour` : ''}`;
  })().finally(() => {
    running = null;
  }));
}

$('refresh').addEventListener('click', () => refresh(true));
setInterval(() => {
  if (!document.hidden) refresh(false);
}, EVERY);
document.addEventListener('visibilitychange', () => {
  if (!document.hidden) refresh(false);
});
refresh(false);
