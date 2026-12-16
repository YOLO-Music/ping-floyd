// Continuous deployment and release (cd.yml, deploy.yml, release.yml): their logic, tested by scripts/cd.test.js.
//   plan     cd.yml, after CI on a push to main: deploy that commit? release it (bump patch)? Writes deploy, release
//            and sha to $GITHUB_OUTPUT and the reasons to the job summary. Env: SHA (CI's commit; empty: main, a dry
//            run), CONCLUSION (CI's), AUTO_RELEASE (the repo variable), DRY_RUN.
//   changed  deploy.yml, before deploying REF: is anything newer than the live build? Skips when the live build already
//            has REF, or (CD=true) when nothing the Worker or the web app is built from changed since it. Writes deploy,
//            live and prs. A manual deploy (no REF) always deploys. Needs the full history (fetch-depth 0).
//   health   deploy.yml, after wrangler deploy: the app page is BUILD, /update/latest.yml redirects to the latest
//            release, and a join to a throwaway room is answered (welcome, or a private server's refusal). Exit 1:
//            deploy.yml rolls back.
//   prs      <from> <to>: the merged PRs between two commits ("#1 #2"), for the summaries.
//   issue    a failure: comments on the open issue labelled release-failure, or opens one. Env: TITLE, BODY.
// The live server is read over workers.dev (the zone's bot protection 403s GitHub's runners on ping.shittydev.com).
const fs = require('fs');
const { execFileSync } = require('child_process');
const { subdomain } = require('./wait-idle');

const BOT = 'ping-floyd-release[bot]';
const BOT_RELEASE = /^Release [0-9]+\.[0-9]+\.[0-9]+\s*$/;
// what the Worker and the web app (out/renderer) are built from; anything else (desktop, tests, docs, CI) needs no deploy
const DEPLOYED = /^(server\/|renderer\/|shared\/|build\/(renderer|rules)\.js$|vite\.config\.mjs$|package(-lock)?\.json$|scripts\/stamp-build\.js$)/;
const ZONE = 'https://ping.shittydev.com';

// sha: the commit CI tested; main: main's head now; fragments: changes/*.md in it; head: its author and message
function plan({ env, sha, main, fragments, head }) {
  const short = sha.slice(0, 7),
    why = [];
  let deploy = false,
    release = false;
  if (env.CONCLUSION !== 'success') why.push(`CI on main ${short} ended ${env.CONCLUSION || 'with no run'}: nothing deploys or releases until main is green.`);
  else if (main !== sha) why.push(`main moved on to ${main.slice(0, 7)}: its own CI run decides.`);
  else if (head.author === BOT && BOT_RELEASE.test(head.message)) why.push(`${short} is the release App's "${head.message.trim()}": release.yml deploys and releases it.`);
  else {
    deploy = true;
    why.push(`Deploy ${short} (deploy.yml skips it if nothing the server or the web app is built from changed since the live build).`);
    if (!fragments.length) why.push('No release: no changes/ fragments (nothing friends would notice).');
    else if (env.AUTO_RELEASE === 'off') why.push(`No release: automatic releases are paused (repo variable AUTO_RELEASE=off); ${fragments.length} fragment(s) wait for the Release button.`);
    else {
      release = true;
      why.push(`Release a patch: ${fragments.length} fragment(s) (${fragments.join(', ')}).`);
    }
  }
  if (env.DRY_RUN === 'true') return { deploy: false, release: false, sha, why: ['Dry run, nothing happens. It would:', ...why] };
  return { deploy, release, sha, why };
}

// live: the build the server runs now ('' unknown); ref: the commit to deploy; cd: skip when nothing deployed changed
function changed({ live, ref, cd, git }) {
  if (!ref) return { deploy: true, why: 'A manual deploy: always.' };
  if (!live) return { deploy: true, why: 'The live build is unknown: deploying.' };
  let files;
  try {
    if (git(['merge-base', '--is-ancestor', ref, live], 'ok')) return { deploy: false, why: `The live build ${live} already has ${ref.slice(0, 7)}: nothing newer to deploy.` };
    files = git(['diff', '--name-only', live, ref]).split('\n').filter(Boolean);
  } catch {
    return { deploy: true, why: `The live build ${live} isn't in main's history: deploying.` };
  }
  const deployed = files.filter((f) => DEPLOYED.test(f));
  if (cd && !deployed.length) return { deploy: false, why: `Nothing the server or the web app is built from changed since the live build ${live}: no deploy.` };
  return { deploy: true, why: `${deployed.length} deployed file(s) changed since the live build ${live}.` };
}

// `git log --merges --format=%s` -> '#12 #9' (oldest first)
const prs = (log) =>
  [...log.matchAll(/^Merge pull request (#\d+)/gm)]
    .map((m) => m[1])
    .reverse()
    .join(' ');

const pageBuild = (html) => html.match(/<meta name="build" content="([^"]*)">/)?.[1] ?? '';

// a join to the room at url; resolves on a welcome or a private server's refusal (both mean the room answered)
function join(WebSocket, url, ms = 10_000) {
  return new Promise((resolve, reject) => {
    let ws;
    const done = (err) => {
      clearTimeout(timer);
      if (ws) ws.onclose = ws.onerror = ws.onmessage = null;
      try {
        ws?.close();
      } catch {}
      err ? reject(err) : resolve();
    };
    const timer = setTimeout(() => done(new Error(`no welcome in ${ms / 1000} s`)), ms);
    ws = new WebSocket(url);
    ws.onopen = () => ws.send(JSON.stringify({ t: 'join', name: 'ci-health', password: crypto.randomUUID() }));
    ws.onmessage = ({ data }) => {
      let m;
      try {
        m = JSON.parse(data);
      } catch {
        return; // 'pong'
      }
      if (m.t === 'welcome' || (m.t === 'error' && m.code === 'privateServer')) done();
      else if (m.t === 'error') done(new Error(`refused: ${m.msg}`));
    };
    ws.onerror = () => done(new Error('the WebSocket failed'));
    ws.onclose = (e) => done(new Error(`closed (${e?.code}) before a welcome`));
  });
}

// each check tried until it passes, up to `tries` times `every` ms apart (a deploy takes a few seconds to reach every edge)
async function health({ fetch, WebSocket, base, build, sleep, log, tries = 12, every = 10_000 }) {
  const get = (p) => fetch(base + p, { redirect: 'manual', signal: AbortSignal.timeout(20_000) });
  const checks = [
    [
      `the app page is build ${build}`,
      async () => {
        const res = await get('/');
        const b = res.status === 200 ? pageBuild(await res.text()) : '';
        if (b !== build) throw new Error(res.status === 200 ? `it is build ${b || '(none)'}` : `HTTP ${res.status}`);
      }
    ],
    [
      '/update/latest.yml redirects to the latest release',
      async () => {
        const res = await get('/update/latest.yml');
        if (res.status !== 302 || !/\/releases\/latest\/download\/latest\.yml$/.test(res.headers.get('location') || '')) throw new Error(`HTTP ${res.status}`);
      }
    ],
    ['a join to a throwaway room is answered', () => join(WebSocket, `${base.replace(/^http/, 'ws')}/room/ci-health-${crypto.randomUUID().slice(0, 8)}`)]
  ];
  let failed = 0;
  for (const [name, check] of checks) {
    for (let i = 1; ; i++) {
      try {
        await check();
        log(`PASS  ${name}`);
        break;
      } catch (e) {
        if (i >= tries) {
          log(`::error::FAIL  ${name}: ${e.message}`);
          failed++;
          break;
        }
        await sleep(every);
      }
    }
  }
  return failed ? 1 : 0;
}

// the live server's address: workers.dev (masked: it skips the zone's bot protection), else the zone
async function liveBase({ fetch, env, log }) {
  const sub = await subdomain(fetch, env);
  if (sub === null) {
    log(`::warning::Couldn't look up the workers.dev subdomain; using ${ZONE} (Cloudflare may answer GitHub's runners 403).`);
    return ZONE;
  }
  log(`::add-mask::${sub}`);
  return `https://ping-floyd.${sub}.workers.dev`;
}

function issue({ exec, repo, title, body }) {
  try {
    exec('gh', ['label', 'create', 'release-failure', '-R', repo, '--color', 'B60205', '--description', 'An automatic deploy or release failed (scripts/cd.js)']);
  } catch {} // already there
  const open = exec('gh', ['issue', 'list', '-R', repo, '-l', 'release-failure', '--state', 'open', '--json', 'number', '--jq', '.[0].number // empty']).trim();
  if (open) exec('gh', ['issue', 'comment', open, '-R', repo, '--body', `**${title}**\n\n${body}`]);
  else exec('gh', ['issue', 'create', '-R', repo, '-l', 'release-failure', '--title', title, '--body', body]);
  return open;
}

module.exports = { plan, changed, prs, health, join, pageBuild, issue, DEPLOYED };

if (require.main === module) {
  const env = process.env;
  const sh = (cmd, args) => execFileSync(cmd, args, { encoding: 'utf8', stdio: ['ignore', 'pipe', 'inherit'] });
  const git = (args, ok) => {
    if (!ok) return sh('git', args);
    try {
      execFileSync('git', args, { stdio: 'ignore' });
      return true;
    } catch (e) {
      if (e.status === 1) return false; // --is-ancestor: no
      throw e;
    }
  };
  const out = (o) =>
    env.GITHUB_OUTPUT &&
    fs.appendFileSync(
      env.GITHUB_OUTPUT,
      Object.entries(o)
        .map(([k, v]) => `${k}=${v}\n`)
        .join('')
    );
  const summary = (lines) => env.GITHUB_STEP_SUMMARY && fs.appendFileSync(env.GITHUB_STEP_SUMMARY, lines.join('\n') + '\n');
  const log = console.log;
  const fetchLive = async (base) => {
    try {
      const res = await fetch(`${base}/`, { signal: AbortSignal.timeout(20_000) });
      return res.status === 200 ? pageBuild(await res.text()) : '';
    } catch {
      return '';
    }
  };
  const run = {
    async plan() {
      const main = sh('git', ['ls-remote', 'origin', 'refs/heads/main']).split('\t')[0];
      const sha = env.SHA || main;
      git(['fetch', '-q', '--depth=1', 'origin', sha]);
      const fragments = git(['ls-tree', '--name-only', sha, 'changes/'])
        .split('\n')
        .filter((f) => f.endsWith('.md'))
        .map((f) => f.slice(8));
      const [author, ...message] = git(['log', '-1', '--format=%an%n%B', sha]).split('\n');
      const r = plan({ env, sha, main, fragments, head: { author, message: message.join('\n') } });
      r.why.forEach((l) => log(l));
      summary(['### Continuous deployment', '', ...r.why.map((l) => `- ${l}`)]);
      out({ deploy: r.deploy, release: r.release, sha: r.sha });
      return 0;
    },
    async changed() {
      const live = await fetchLive(await liveBase({ fetch, env, log }));
      const r = changed({ live, ref: env.REF, cd: env.CD === 'true', git });
      log(r.why);
      let merged = '';
      try {
        if (live && r.deploy) merged = prs(git(['log', '--merges', '--format=%s', `${live}..HEAD`]));
      } catch {} // a live build outside this history
      out({ deploy: r.deploy, live, prs: merged });
      if (!r.deploy) summary([`### Deploy skipped`, '', r.why]);
      return 0;
    },
    async health() {
      const base = await liveBase({ fetch, env, log });
      return health({ fetch, WebSocket, base, build: env.BUILD, sleep: (ms) => new Promise((r) => setTimeout(r, ms)), log });
    },
    async prs() {
      log(prs(git(['log', '--merges', '--format=%s', `${process.argv[3]}..${process.argv[4]}`])));
      return 0;
    },
    async issue() {
      const n = issue({ exec: sh, repo: env.GITHUB_REPOSITORY, title: env.TITLE, body: env.BODY });
      log(n ? `Commented on #${n}.` : 'Opened an issue labelled release-failure.');
      return 0;
    }
  };
  const cmd = run[process.argv[2]];
  if (!cmd) {
    console.error('Usage: node scripts/cd.js plan|changed|health|prs <from> <to>|issue');
    process.exit(2);
  }
  cmd().then(
    (code) => process.exit(code),
    (e) => {
      console.error(e.message);
      process.exit(1);
    }
  );
}
