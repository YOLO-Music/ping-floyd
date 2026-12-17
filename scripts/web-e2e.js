// npm run e2e:web: the web app (phones). wrangler dev serves renderer/ and rooms; two headless Chrome tabs (fake mic,
// muted) at iPhone size open it, join, chat and talk. Tab A claims to be an iPhone (Speaker button, Web Audio path).
// Chrome: set CHROME if it isn't in the usual place. Screenshots: set SHOTS to a folder.
const path = require('path'),
  fs = require('fs'),
  os = require('os');
const { spawn, spawnSync } = require('child_process');
const ROOT = path.join(__dirname, '..');
const WebSocket = require(path.join(ROOT, 'node_modules', 'ws')); // a plain room member (the rooms group's carl)
const { sleep, until, check, failures, connect, TONE, LR_TONE, LR_HEARD, lrOk, PORTS, ports, runShards } = require('./e2e-lib');
require('../build/renderer').once(); // wrangler dev serves out/renderer (server/wrangler.toml): built from this checkout first
const CHROME =
  process.env.CHROME ?? { win32: 'C:/Program Files/Google/Chrome/Application/chrome.exe', darwin: '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome' }[process.platform] ?? 'google-chrome';
// PF_PORT_OFFSET=<n> shifts every port, so several runs (parallel agents) don't collide (unset: a free one, e2e-lib.js)
const [DISCORD, INSTANTS, KLIPY, WRANGLER, INSPECTOR, CHROME_A, CHROME_B, PREVIEW, WRANGLER_P, INSPECTOR_P] = ports('web');
const SITE = `http://127.0.0.1:${WRANGLER}`;
const SITE_P = `http://127.0.0.1:${WRANGLER_P}`; // the private group's server (ALLOWED_DISCORD: the fake Discord's user)
const SHOTS = process.env.SHOTS;
// B, the computer, has a mouse: headless Chrome has no pointing device ((pointer: none), so Share hid itself; CDP's
// setEmulatedMedia ignores pointer and hover), so its Chrome gets Blink's own settings: pointer fine (4), hover (2)
const MOUSE = '--blink-settings=primaryPointerType=4,availablePointerTypes=4,primaryHoverType=2,availableHoverTypes=2';
// Shards (as scripts/e2e.js): the checks are GROUPS of steps, in this order, each with its cost (seconds alone). npm run e2e:web
// runs E2E_SHARDS (default 4) shards at once, each its own node process with its own wrangler dev (port, state folder),
// Chrome pair and fake servers (PF_PORT_OFFSET 10 apart), the costliest group first onto the least loaded shard, then one
// PASS/FAIL list. E2E_SHARD=k/n runs shard k of n; E2E_SHARDS=1 runs everything in one process. A shard replays the steps a
// group starts from (joined; in the call) with its checks muted (`check.quiet`): another shard owns them.
// Measured on CI (the mean of 20 green runs' `info group` lines); runShards prints a fresh line to paste here.
const GROUPS = { chat: 112, rooms: 13, call: 23, phone: 2, jam1: 21, jam2: 33, tabs: 9, guitar: 36, mixer: 45, late: 60, signin: 56, status: 1 };
GROUPS.whatsnew = 2; // on its own line: many PRs edit the line above at once
GROUPS.private = 5;
GROUPS.spec = 27; // the design-system specs (#772): every scripts/spec-*.js, see the spec group below
const VOICE = ['call', 'phone', 'jam1', 'jam2', 'tabs', 'guitar', 'mixer', 'late']; // start in the call
const shardOf = (n) => {
  const names = Object.keys(GROUPS),
    load = Array(n).fill(0),
    out = {};
  for (const g of names.sort((a, b) => GROUPS[b] - GROUPS[a])) {
    const k = load.indexOf(Math.min(...load));
    out[g] = k;
    load[k] += GROUPS[g];
  }
  return out;
};
if (!process.env.E2E_SHARD && runShards(__filename, PORTS.web.step, 4, 'no page errors')) return;
const [shardK, shardN] = (process.env.E2E_SHARD ?? '1/1').split('/').map(Number);
const MINE = new Set(
  Object.entries(shardOf(shardN))
    .filter(([, k]) => k === shardK - 1)
    .map(([g]) => g)
);
const has = (g) => MINE.has(g);
let grp = '',
  grpT = 0;
const mine = (g) => {
  if (grp) console.log(`info  group ${grp} ${Math.round((Date.now() - grpT) / 1000)} s`);
  grp = has(g) ? g : '';
  grpT = Date.now();
  return has(g);
}; // the group's own time, for GROUPS
// a fake Discord for Sign in with Discord (scripts/fake-discord.js): its authorize page approves at once
const dcReady = require('./fake-discord.js')(DISCORD);
let dc;
const TINY_GIF = 'R0lGODlhAQABAIAAAP///wAAACH5BAEAAAAALAAAAAABAAEAAAICRAEAOw=='; // 1×1
// a 1×1 GIF of two frames (animated), picked with the paperclip in the page
const sendGif = `const b = Uint8Array.from(atob('R0lGODlhAQABAIAAAP///wAAACH/C05FVFNDQVBFMi4wAwEAAAAh+QQACgAAACwAAAAAAQABAAACAkQBACH5BAAKAAAALAAAAAABAAEAAAICRAEAOw=='), (c) => c.charCodeAt(0)); const dt = new DataTransfer();
  dt.items.add(new File([b], 'wave.gif', { type: 'image/gif' })); $('file-input').files = dt.files; $('file-input').dispatchEvent(new Event('change'))`;
// A fake KLIPY (Tenor-style v2 API) for the room server's GIF search; it records what was asked.
const klipyCalls = [];
const klipy = require('http')
  .createServer((req, res) => {
    const u = new URL(req.url, 'http://x');
    const q = u.searchParams.get('q') ?? '';
    klipyCalls.push(`${u.pathname} ${q}`);
    res.setHeader('Content-Type', 'application/json');
    res.end(
      JSON.stringify({
        results: Array.from({ length: 6 }, (_, i) => ({
          id: `${q || 'top'}${i}`,
          content_description: `${q || 'trending'} ${i}`,
          media_formats: {
            tinygif: { url: `https://static.klipy.com/ii/${q || 'top'}${i}/tiny.gif`, dims: [100, 100] },
            mediumgif: { url: `https://static.klipy.com/ii/${q || 'top'}${i}/medium.gif`, dims: [240, 180] }
          }
        }))
      })
    );
  })
  .listen(KLIPY, '127.0.0.1');
// A fake MyInstants for the soundboard search: its HTML (a top list, or results for "bruh"); records what was asked.
const instantsCalls = [];
const instant = (title, file) => `<div class="instant"><button class="small-button" onclick="play('/media/sounds/${file}.mp3', 'loader-1', '${file}')" type="button"></button>
  <a href="/en/instant/${file}/" class="instant-link link-secondary">${title}</a></div>`;
const instants = require('http')
  .createServer((req, res) => {
    instantsCalls.push(req.url);
    res.end(req.url.startsWith('/en/index/') ? ['vine-boom', 'airhorn', 'sad-trombone'].map((f) => instant(f.toUpperCase(), f)).join('') : instant('BRUH', 'bruh') + instant('Bruh 2', 'bruh2'));
  })
  .listen(INSTANTS, '127.0.0.1');
// A fake provider for link previews (the room server's PREVIEW_API: <host>/<path>): YouTube's oEmbed, a Tenor short
// link's redirect to its page with the GIF in og:image (#696), and a GIF site's page (#709); records what was asked.
const previewCalls = [];
const oembed = require('http')
  .createServer((req, res) => {
    previewCalls.push(req.url);
    if (req.url === '/tenor.com/r6CDmIVAKk2.gif') {
      res.writeHead(301, { Location: 'https://tenor.com/view/monkey-day-gif-15059456602677193618' });
      return res.end();
    }
    const page = (head) => {
      res.setHeader('Content-Type', 'text/html');
      res.end(head);
    };
    if (req.url.startsWith('/tenor.com/view/'))
      return page('<meta class="dynamic" property="og:title" content="Monkey Day GIF"><meta class="dynamic" property="og:image" content="https://media1.tenor.com/m/0P3v/monkey-day.gif">');
    if (req.url === '/imgur.com/gallery/cat') return page('<meta name="twitter:image" content="https://example.com/funny.gif">');
    res.setHeader('Content-Type', 'application/json');
    res.end(
      JSON.stringify({
        title: 'Bridge at 2:10 <b>',
        author_name: 'Some Band',
        provider_name: 'YouTube',
        type: 'video',
        thumbnail_url: 'https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg',
        thumbnail_width: 480,
        thumbnail_height: 360,
        html: '<iframe></iframe>'
      })
    );
  })
  .listen(PREVIEW, '127.0.0.1');
// silent MPEG-1 Layer III frames (128 kbps, 44.1 kHz: 26 ms each): ~1 s, and ~10 s for a riff still playing when Deafen is pressed
const silentMp3 = (frames) => Buffer.concat(Array.from({ length: frames }, () => Buffer.concat([Buffer.from([0xff, 0xfb, 0x90, 0x64]), Buffer.alloc(413)]))).toString('base64');
const SILENT_MP3 = silentMp3(40),
  LONG_MP3 = silentMp3(383);
// polls a tab until expr returns something truthy or time runs out (a busy machine delivers late; fixed sleeps flaked)
const waitFor = (t, expr, ms = 10000) => until(() => t.run(expr), ms);
// runs a step that reloads the page, then polls expr on the new page only: the old one can pass expr just before it goes
// (sign-in sets localStorage, then reloads), and the next step then ran in a page whose scripts hadn't loaded ($ is not defined)
const afterReload = async (t, step, expr, ms = 20000) => {
  await t.run(`window.e2eOld = true; ${step}`);
  return waitFor(t, `if (window.e2eOld || document.readyState !== 'complete') return null; ${expr}`, ms);
};

// the hosts the tabs answer themselves (CDP Fetch); statusChecks adds GitHub's and answers them with ghStub(url)
const FETCHED = [
  { urlPattern: 'https://static.klipy.com/*' },
  { urlPattern: 'https://media.giphy.com/*' },
  { urlPattern: 'https://example.com/*' },
  { urlPattern: 'https://encrypted-tbn0.gstatic.com/*' },
  { urlPattern: 'https://www.myinstants.com/*' },
  { urlPattern: '*/jam/blob/riff-fake*' },
  { urlPattern: 'https://i.ytimg.com/*' },
  { urlPattern: 'https://media1.tenor.com/*' }
];
let ghStub = null;

async function tab(port) {
  for (let i = 0; i < 60; i++) {
    try {
      const t = (await (await fetch(`http://127.0.0.1:${port}/json`)).json()).find((x) => x.type === 'page');
      if (t) {
        const c = await connect(t.webSocketDebuggerUrl, true),
          cdp = c.send,
          errors = [],
          urls = [];
        let cleared = 0; // when the page's JS last went (a reload)
        c.on((m) => {
          // GIF hosts aren't reachable from a test: answer them with a small GIF (MyInstants sounds: a silent MP3)
          const stub = m.method === 'Fetch.requestPaused' && ghStub?.(m.params.request.url); // the release dashboard's GitHub
          if (stub)
            cdp('Fetch.fulfillRequest', {
              requestId: m.params.requestId,
              responseCode: stub.status ?? 200,
              responseHeaders: Object.entries(stub.headers ?? {}).map(([name, value]) => ({ name, value: String(value) })),
              body: Buffer.from(stub.body).toString('base64')
            });
          else if (m.method === 'Fetch.requestPaused') {
            const mp3 = m.params.request.url.startsWith('https://www.myinstants.com/') || m.params.request.url.includes('/jam/blob/riff-fake'); // a made-up riff's audio
            const gone = m.params.request.url.startsWith('https://example.com/gone'); // a picture that's gone: 404
            cdp('Fetch.fulfillRequest', {
              requestId: m.params.requestId,
              responseCode: gone ? 404 : 200,
              responseHeaders: [{ name: 'Content-Type', value: mp3 ? 'audio/mpeg' : 'image/gif' }],
              body: gone ? '' : mp3 ? (m.params.request.url.includes('riff-fake-long') ? LONG_MP3 : SILENT_MP3) : TINY_GIF
            });
          }
          if (m.method === 'Runtime.executionContextsCleared') cleared = Date.now();
          if (m.method === 'Network.requestWillBeSent' || m.method === 'Network.webSocketCreated') urls.push(m.params.request?.url ?? m.params.url); // what reached a server (Network.enable)
          if (m.method === 'Runtime.exceptionThrown') errors.push(m.params.exceptionDetails.exception?.description ?? m.params.exceptionDetails.text);
        });
        const run = (expr) =>
          c.evaluate(expr).catch((e) => {
            throw Date.now() - cleared < 15000 ? new Error(`tab reloaded ${Date.now() - cleared} ms before this step: ${e.message}`) : e;
          });
        await cdp('Runtime.enable');
        await cdp('Emulation.setFocusEmulationEnabled', { enabled: true });
        await cdp('Fetch.enable', { patterns: FETCHED });
        return { cdp, run, errors, urls };
      }
    } catch {}
    await sleep(500);
  }
  throw new Error(`chrome on ${port} did not start`);
}
const shot = async (t, name) => {
  if (!SHOTS || check.quiet) return; // a muted replay saves nothing
  await sleep(250); // past the appear animations (240 ms at most)
  fs.writeFileSync(path.join(SHOTS, name), Buffer.from((await t.cdp('Page.captureScreenshot', { format: 'png' })).result.data, 'base64'));
};

// The release dashboard (status.html) at 390 px with GitHub and the deployed index.html answered by the tab: Live when
// the versions match and nothing runs, each section from the stubbed answers (API text as text, quiet and cancelled runs
// hidden), Deploying… and Publishing release… while a Release run is active, then the rate-limit message on a 403.
async function statusChecks(t) {
  const now = Date.now(),
    iso = (minsAgo) => new Date(now - minsAgo * 60e3).toISOString(),
    gh = 'https://github.com/YOLO-Music/ping-floyd';
  const cors = { 'Access-Control-Allow-Origin': '*', 'Access-Control-Expose-Headers': 'X-RateLimit-Remaining, X-RateLimit-Reset, X-RateLimit-Resource', 'Cache-Control': 'no-store' };
  const reset = Math.floor(now / 1000) + 1800,
    R = 'repos/YOLO-Music/ping-floyd/';
  const run = (id, title, status, conclusion, mins) => ({
    id,
    name: 'Release',
    display_title: title,
    status,
    conclusion,
    html_url: `${gh}/actions/runs/${id}`,
    run_started_at: iso(mins),
    updated_at: iso(mins - 1),
    head_branch: 'main'
  });
  const job = (name, status, conclusion = null) => ({ name, status, conclusion });
  const runs = [run(11, 'Release 0.2.40', 'completed', 'success', 150), run(12, 'Quiet merge', 'completed', 'success', 30), run(13, 'Cancelled one', 'completed', 'cancelled', 20)];
  const api = {
    [`${R}releases/latest`]: { tag_name: 'v0.2.40', html_url: `${gh}/releases/tag/v0.2.40`, published_at: iso(120), body: 'Fixed:\n- One thing.\n<b>not html</b>' },
    [`${R}actions/workflows/release.yml/runs`]: { workflow_runs: runs },
    [`${R}actions/workflows/deploy.yml/runs`]: { workflow_runs: [] },
    [`${R}actions/runs/11/jobs`]: {
      jobs: [job('version', 'completed', 'success'), job('build (windows-latest)', 'completed', 'success'), job('deploy / deploy', 'completed', 'success'), job('release', 'completed', 'success')]
    },
    [`${R}actions/runs/12/jobs`]: { jobs: [job('version', 'completed', 'success'), job('build (windows-latest)', 'completed', 'skipped'), job('release', 'completed', 'skipped')] },
    [`${R}contents/changes`]: [{ name: 'status-page.md', type: 'file', download_url: 'https://raw.githubusercontent.com/YOLO-Music/ping-floyd/main/changes/status-page.md' }],
    [`${R}pulls`]: [{ number: 7, title: 'A draft <i>thing</i>', draft: true, html_url: `${gh}/pull/7`, created_at: iso(60) }]
  };
  let limited = false;
  const web = '0.2.40';
  const asked = [];
  ghStub = (url) => {
    if (url === `${SITE}/`) return { headers: { 'Content-Type': 'text/html' }, body: `<meta name="version" content="${web}">\n<meta name="build" content="abc1234">` };
    if (url.startsWith('https://raw.githubusercontent.com/')) return { headers: { ...cors, 'Content-Type': 'text/plain' }, body: 'New:\n- A release page.' };
    if (!url.startsWith('https://api.github.com/')) return null;
    asked.push(new URL(url).pathname);
    if (limited)
      return { status: 403, headers: { ...cors, 'X-RateLimit-Remaining': 0, 'X-RateLimit-Reset': reset, 'Content-Type': 'application/json' }, body: '{"message":"API rate limit exceeded"}' };
    const data = api[new URL(url).pathname.slice(1)];
    return {
      status: data ? 200 : 404,
      headers: { ...cors, 'X-RateLimit-Remaining': 55, 'X-RateLimit-Reset': reset, 'X-RateLimit-Resource': 'core', 'Content-Type': 'application/json' },
      body: JSON.stringify(data ?? { message: 'Not Found' })
    };
  };
  const read = `const q = (s) => document.querySelector(s);
    return { live: q('#live .pill')?.textContent, facts: q('#live .facts')?.textContent, notes: q('#live .notes')?.textContent, bold: !!q('#live .notes b'),
      runs: [...document.querySelectorAll('#runs > li')].map((li) => li.textContent), next: q('#next').textContent, open: q('#open').textContent, italic: !!q('#open i'),
      updated: q('#updated').textContent, overflow: document.documentElement.scrollWidth }`;
  await t.cdp('Emulation.setDeviceMetricsOverride', { width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
  await t.cdp('Fetch.enable', {
    patterns: [...FETCHED, { urlPattern: 'https://api.github.com/*' }, { urlPattern: 'https://raw.githubusercontent.com/*' }, { urlPattern: `${SITE}/`, resourceType: 'Fetch' }]
  });
  await t.cdp('Page.navigate', { url: `${SITE}/status.html` });
  const got = await waitFor(t, `if (!document.querySelector('#open li a')) return null; ${read}`, 15000);
  await shot(t, 'web-13-status-phone.png');
  check(
    'release dashboard: Live when the web version matches the latest release and nothing runs; build, notes as text; fits 390 px',
    got?.live === 'Live' && /0\.2\.40 · build abc1234/.test(got.facts) && /v0\.2\.40 · 2 h ago/.test(got.facts) && got.notes.includes('<b>not html</b>') && !got.bold && got.overflow <= 390,
    JSON.stringify(got)
  );
  check(
    "release dashboard: the last release with its jobs (a merge's version check and a cancelled run hidden, no jobs call for the cancelled), the changes/ fragment, the draft PR as text",
    got?.runs.length === 1 &&
      /Release 0\.2\.40/.test(got.runs[0]) &&
      /✓ build Windows/.test(got.runs[0]) &&
      /✓ deploy/.test(got.runs[0]) &&
      !asked.some((p) => p.includes('/runs/13/')) &&
      /New/.test(got.next) &&
      /A release page\./.test(got.next) &&
      /Draft#7 A draft <i>thing<\/i>/.test(got.open) &&
      !got.italic &&
      /55 GitHub calls left/.test(got.updated),
    JSON.stringify({ got, asked })
  );
  // Deploying… / Publishing release… / Web is newer: the same states as test/status.test.js (headline)
  limited = true;
  await t.run(`Object.keys(sessionStorage).filter((k) => k.startsWith('gh:')).forEach((k) => sessionStorage.removeItem(k)); document.getElementById('refresh').click()`);
  const note = await waitFor(t, `const n = document.getElementById('note'); return !n.hidden && n.textContent`);
  check("release dashboard: GitHub's rate limit says when to try again", /^GitHub's rate limit is reached; try again at \d{1,2}:\d{2}/.test(note ?? ''), note);
  ghStub = null;
  await t.cdp('Fetch.enable', { patterns: FETCHED });
}

// wrangler dev on a storage folder kept for the run, so stopping and starting it is a room server restart (a deploy)
const PERSIST = fs.mkdtempSync(path.join(os.tmpdir(), 'pf-wd-'));
// (also the private group's own: another port and folder, more vars)
const startWrangler = (port = WRANGLER, inspector = INSPECTOR, persist = PERSIST, more = []) =>
  spawn(
    'npx',
    [
      'wrangler',
      'dev',
      '--port',
      String(port),
      '--inspector-port',
      String(inspector),
      '--ip',
      '127.0.0.1',
      '--persist-to',
      persist,
      '--var',
      'KLIPY_API_KEY:test',
      '--var',
      `KLIPY_API:http://127.0.0.1:${KLIPY}/v2`,
      '--var',
      `MYINSTANTS:http://127.0.0.1:${INSTANTS}`,
      '--var',
      `PREVIEW_API:http://127.0.0.1:${PREVIEW}`,
      '--var',
      'DISCORD_CLIENT_ID:dcid',
      '--var',
      'DISCORD_CLIENT_SECRET:dsecret',
      '--var',
      `DISCORD_AUTH:http://127.0.0.1:${DISCORD}/oauth2/authorize`,
      '--var',
      `DISCORD_API:http://127.0.0.1:${DISCORD}/api`,
      '--var',
      `DISCORD_REDIRECT:http://127.0.0.1:${port}/auth/discord`,
      '--var',
      'JOIN_LIMIT:30',
      '--var',
      'ACCOUNT_CALLS:120',
      ...more
    ], // both tabs join from 127.0.0.1: the signin group's reloads alone are ~12 joins in 20 s, LIMITS.join is 10 a minute (#409);
    // their account calls (sign-ins, syncs, each User settings open's Server access, #707) top the 60 a minute one address gets
    { cwd: path.join(ROOT, 'server'), shell: true, stdio: 'ignore', detached: process.platform !== 'win32' }
  ); // own group, to stop it whole
const stopWrangler = (w) => {
  if (process.platform === 'win32') spawnSync('taskkill', ['/pid', String(w.pid), '/t', '/f'], { stdio: 'ignore' });
  else
    try {
      process.kill(-w.pid);
    } catch {}
};
const siteUp = async (site = SITE) => {
  for (let i = 0; i < 120; i++) {
    try {
      if ((await fetch(site)).ok) return true;
    } catch {}
    await sleep(500);
  }
  return false;
};

(async () => {
  let wrangler = startWrangler(),
    st = '';
  // the private group's server, started now so it's up by then
  const privWrangler =
    has('private') && startWrangler(WRANGLER_P, INSPECTOR_P, fs.mkdtempSync(path.join(os.tmpdir(), 'pf-wd-')), ['--var', 'ALLOWED_DISCORD:nelly.nel,newbie', '--infer-origin-from-routes=false']); // its own origin: the identity's aud (#541) is the page's
  dc = await dcReady;
  const procs = [];
  try {
    if (!(await siteUp())) throw new Error('wrangler dev did not come up');
    for (const port of [CHROME_A, CHROME_B]) {
      procs.push(
        spawn(
          CHROME,
          [
            '--headless=new',
            `--remote-debugging-port=${port}`,
            `--user-data-dir=${fs.mkdtempSync(path.join(os.tmpdir(), 'pf-chrome-'))}`,
            '--use-fake-ui-for-media-stream',
            '--use-fake-device-for-media-stream',
            '--auto-select-desktop-capture-source=Entire screen',
            '--mute-audio',
            '--autoplay-policy=no-user-gesture-required',
            '--no-first-run',
            '--no-default-browser-check',
            ...(port === CHROME_B ? [MOUSE] : []),
            'about:blank'
          ],
          { stdio: 'ignore' }
        )
      );
    }
    const [A, B] = [await tab(CHROME_A), await tab(CHROME_B)];
    check.quiet = !has('chat'); // joining and its first checks belong to chat's shard
    const ON = `const on = (e) => { const r = e.getBoundingClientRect(); return e.checkVisibility({ visibilityProperty: true }) && r.width > 0 && r.left >= -1 && r.right <= innerWidth + 1 && r.top >= -1 && r.bottom <= innerHeight + 1; };
      const isOpen = () => document.body.classList.contains('drawer-open');`;
    const TAB = (tab) => `document.querySelector('.tabs [data-tab="${tab}"]').click();
      const seen = (id) => { const e = document.querySelector(id); const r = e.getBoundingClientRect(); return e.checkVisibility({ visibilityProperty: true }) && r.height > 0 && r.right > 0 && r.top >= 0 && r.bottom <= innerHeight + 1; };
      return { title: getComputedStyle(document.querySelector('.chat-head'), '::after').content,
        ...Object.fromEntries(['.tabs', '#menu-btn', '#channel-title', '#head-more', '#channels', '#messages', '#chat-form', '#call-grid', '#voice-bar', '#voice-head', '#mixer-btn', '.members'].map((id) => [id, seen(id)])) };`;
    for (const t of [A, B]) {
      // A: an iPhone 15-sized screen. B: a browser on a computer (can share a screen).
      if (t === A) {
        await t.cdp('Emulation.setDeviceMetricsOverride', { width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
        await t.cdp('Emulation.setTouchEmulationEnabled', { enabled: true });
      } else await t.cdp('Emulation.setDeviceMetricsOverride', { width: 1280, height: 800, deviceScaleFactor: 1, mobile: false });
      if (t === A)
        await t.cdp('Emulation.setUserAgentOverride', {
          userAgent: 'Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Mobile/15E148 Safari/604.1'
        });
      await t.cdp('Page.navigate', { url: SITE });
    }
    for (const t of [A, B]) await waitFor(t, `return document.readyState === 'complete' && !!$('connect-form')`);
    for (const t of [A, B]) await t.run(`localStorage.signinHinted = '1'`); // the one-time sign-in hint stays out of the other checks (hintChecks)
    // the join card, an open server (no ALLOWED_DISCORD) with Discord set up (the fake Discord), a fresh profile: the room fields
    // first, Sign in a quiet link (#694: Discord leads only on a private server: the private group)
    const vis = `const vis = (id) => !!$(id).getClientRects().length;`;
    const FIRST = `[...$('connect-form').querySelectorAll('button, input')].find((e) => e.getClientRects().length && !e.disabled)?.id`;
    for (const [t, size] of [
      [A, 'phone'],
      [B, 'computer']
    ]) {
      const card = await waitFor(
        t,
        `${vis} return acct.discordOn && { pick: $('connect').classList.contains('pick'), first: ${FIRST}, who: vis('who'), name: vis('name'), room: vis('address'), link: vis('account-open') }`
      );
      check(
        `join card (${size}), an open server with Discord, signed out: the room fields first, Sign in a quiet link; no Discord-first card`,
        card && !card.pick && !card.who && card.first === 'pic-btn' && card.name && card.room && card.link,
        JSON.stringify(card)
      );
    }
    await shot(A, 'web-1-connect-phone.png');
    // an older server, or none set up (acct.discordOn false): the card as before, the name first and Sign in as a link
    const off = await A.run(`${vis} acct.discordOn = false; paintAccount();
      const r = { pick: $('connect').classList.contains('pick'), who: vis('who'), name: vis('name'), room: vis('address'), link: vis('account-open'), text: $('account-open').textContent };
      acct.discordOn = acct.private = true; $('name').value = 'typ'; paintAccount(); r.typed = $('connect').classList.contains('pick'); // a name being typed: no flip to the Discord card
      $('name').value = ''; paintAccount(); document.body.classList.remove('web'); r.host = vis('host-btn'); document.body.classList.add('web'); acct.private = false; paintAccount(); return r`);
    check(
      'join card, Discord off: no Discord button, the name and room as before, Sign in a quiet link',
      !off.pick && !off.who && off.name && off.room && off.link && /optional/.test(off.text),
      JSON.stringify(off)
    );
    check("join card, a private server: a name already typed keeps the name card; the desktop's Host stays on the Discord card", !off.typed && off.host, JSON.stringify(off));
    const ui = await A.run(`return { web: document.body.classList.contains('web'), host: getComputedStyle($('host-btn')).display,
      share: getComputedStyle($('share-btn')).display, placeholder: $('address').placeholder, overflow: document.documentElement.scrollWidth }`);
    check('browser mode: web class, Host and Share hidden', ui.web && ui.host === 'none' && ui.share === 'none', JSON.stringify(ui));
    check('connect card fits a 390 px phone', ui.overflow <= 390, `page width ${ui.overflow}`);

    const ipError = await A.run(`$('name').value='ann'; $('password').value='pw'; $('address').value='100.64.0.5'; $('connect-form').requestSubmit(); return $('connect-error').textContent`);
    check('an IP address is refused with a clear message', /join by room name/.test(ipError), ipError);
    // a private server's refusal (server/accounts.ts isPrivate): signed in, one retry with a new identity and a 5 s wait;
    // refused again, the message, and on the web that Host needs the desktop app (identityFor and connect stubbed)
    const priv = await A.run(`const was = { connect, identityFor, account: localStorage.account, address: state.address }, calls = [];
      connect = (a) => calls.push('connect ' + a); identityFor = async (u, wait, fresh) => (calls.push(wait + ' ' + fresh), 'tok');
      localStorage.account = 'x'.repeat(43); state.address = 'devs';
      const no = { t: 'error', code: 'privateServer', msg: 'This server is private. Host your own room with Host in the desktop app.' };
      handle(no); await new Promise((r) => setTimeout(r, 50)); const retried = [...calls];
      handle(no); const r = { retried, after: calls.length, shown: $('connect-error').textContent };
      handle(no); stopRetry(); await new Promise((r) => setTimeout(r, 50)); r.cancelled = calls.slice(2); // Cancel or a new Join during the wait
      // an account from before #613 (Discord linked, no name kept: the identity says relink): Sign in with Discord, which
      // links (discordStart(true), which keeps the refused room filled in for after: sessionStorage.discordRejoin) and rejoins
      sessionStorage.accountIds = JSON.stringify({ [new URL(urlFor('devs')).origin]: { identity: 'tok', exp: Date.now() + 3e6, relink: true } });
      state.privateRetried = true; handle(no); r.relink = { text: $('connect-error').textContent, button: !$('relink').hidden };
      const ds = discordStart, oa = openAccount; let started; discordStart = (l) => (started = l); openAccount = () => {};
      $('address').value = ''; $('relink').click(); r.relink.started = started; r.relink.retry = $('address').value;
      discordStart = ds; openAccount = oa;
      sessionStorage.discordRejoin = JSON.stringify({ address: 'devs', password: 'pw', n: 0 }); r.relink.done = await discordDone({ linked: true, name: 'x' });
      r.relink.rejoined = calls.at(-1); delete sessionStorage.retry; delete sessionStorage.discordToast; r.relink.ids = sessionStorage.accountIds; acct.info = acct.linkedAs = null;
      delete localStorage.account; state.privateRetried = false; handle(no); r.out = calls.length; r.outShown = $('connect-error').textContent; r.outButton = !$('relink').hidden;
      connect = was.connect; identityFor = was.identityFor; state.address = was.address; if (was.account) localStorage.account = was.account;
      showConnectError(''); return r`);
    check(
      'a private server: signed in, one retry with a fresh identity (5 s) before the message, none after Cancel; signed out, the message at once; the web says Host needs the desktop app',
      JSON.stringify(priv.retried) === '["5000 true","connect devs"]' &&
        priv.after === 2 &&
        JSON.stringify(priv.cancelled) === '["5000 true"]' &&
        priv.out === 4 &&
        priv.shown === 'This server is private. Host your own room with Host in the desktop app. Host needs the desktop app.' &&
        priv.outShown === priv.shown &&
        !priv.outButton,
      JSON.stringify(priv)
    );
    check(
      'a private server, an account from before #613: "Sign in with Discord again to confirm your access" and its button, which links Discord and joins again after',
      priv.relink.text === 'Sign in with Discord again to confirm your access.' &&
        priv.relink.button &&
        priv.relink.started === true &&
        priv.relink.retry === 'devs' &&
        priv.relink.rejoined === 'connect devs' &&
        priv.relink.done === true &&
        priv.relink.ids === undefined,
      JSON.stringify(priv)
    );

    for (const [t, n, size] of [
      [A, 'ann', 'phone'],
      [B, 'bob', 'computer']
    ]) {
      await t.run(`localStorage.guest = '1'`); // as "Join a room another way" on a private server (the private group checks it)
      await shot(t, `web-1g-guest-${size}.png`);
      await t.run(`$('name').value='${n}'; $('password').value='pw'; $('address').value='webtest'; $('connect-form').requestSubmit();`);
      await waitFor(t, `return !$('app').hidden`);
    }
    const roomTitle = await B.run(`return [$('room-name').textContent, document.title]`);
    check('the sidebar header and window title show the room name', roomTitle[0] === 'webtest' && roomTitle[1] === 'webtest · Ping Floyd', JSON.stringify(roomTitle));
    check('both joined the room through the same server', (await A.run(`return !$('app').hidden`)) && (await B.run(`return !$('app').hidden`)));
    const joinedTabs = await A.run(`return { typing: document.body.classList.contains('typing-open'), tabs: getComputedStyle(document.querySelector('.tabs')).display }`);
    check('phone: joining leaves the message box unfocused, so the tabs show', !joinedTabs.typing && joinedTabs.tabs !== 'none', JSON.stringify(joinedTabs));
    await A.run(`$('chat-input').value = 'hello from a phone'; $('chat-form').requestSubmit();`);
    await waitFor(B, `return $('messages').textContent.includes('hello from a phone')`);
    const got = await B.run(`return [...document.querySelectorAll('#messages p')].map((p) => p.textContent).join('|')`);
    check('chat delivered', got.includes('hello from a phone'), got);
    check.quiet = false;
    if (mine('spec')) {
      // #772's spec checks: each scripts/spec-*.js exports async (ctx) => {}, run in name order first thing after joining (A a
      // 390 px phone, B a 1280 px computer, both in webtest); each leaves both tabs as it found them (size, theme, open
      // dialogs and menus): the next group runs on them. Later waves add files here, not lines
      check.quiet = false;
      const specs = fs
        .readdirSync(__dirname)
        .filter((f) => /^spec-.+\.js$/.test(f))
        .sort();
      console.log(`info  spec: ${specs.join(', ') || 'none yet'}`);
      for (const f of specs) await require(path.join(__dirname, f))({ A, B, check, shot, waitFor, until, sleep, ON, SHOTS });
    }
    if (mine('chat')) {
      check.quiet = false;
      // the Beth easter egg: a live "beths gay" throws the other tab a party (banner, confetti, a rainbow on the message), gone after 3 s
      await A.run(`$('chat-input').value = 'beths gay'; $('chat-form').requestSubmit();`);
      const party = await waitFor(
        B,
        `const b = document.querySelector('.beth-banner'); return b && { banner: b.textContent, bits: document.querySelectorAll('.beth-party i').length, rainbow: !!document.querySelector('#messages li.beth') }`
      );
      await sleep(3500);
      const partyGone = await B.run(`return !document.querySelector('.beth-party') && !!document.querySelector('#messages li.beth')`);
      check(
        '"beths gay" gets a party on the other tab, removed after 3 s',
        party?.banner.includes('BETH IS GAY') && party.bits > 0 && party.rainbow && partyGone,
        JSON.stringify({ party, partyGone })
      );
      await shot(B, 'web-0-computer.png');

      {
        // /ee (admins only; .claude/notes/chat.md): bob's is an unknown command, never sent; nobody gets it suggested; ann's
        // adds a phrase whose live message gets the same party (its rainbow: the banner waits out its 10 s); removed, none
        const lastNotice = `[...document.querySelectorAll('#messages li.notice')].at(-1)?.textContent`;
        const sent = (t, text) => t.run(`$('chat-input').value = ${JSON.stringify(text)}; $('chat-form').requestSubmit(); return ${lastNotice}`);
        const offer = `return { admin: amAdmin(), offered: suggestions('/e').some((s) => s.text.startsWith('/ee')) }`;
        const eeB = { ...(await B.run(offer)), said: await sent(B, '/ee add purple monkey') };
        const eeA = await A.run(offer);
        await sent(A, '/ee add Purple Monkey');
        await waitFor(B, `return state.ee?.includes('purple monkey')`);
        const rainbow = (text) =>
          `const li = [...document.querySelectorAll('#messages li[data-id]')].find((x) => x.textContent.includes('${text}')); return li && { on: li.classList.contains('beth') }`;
        await waitFor(B, `return !document.querySelector('.beth-party')`, 5000);
        await B.run(`bethAt = 0`); // skip the banner's 10 s wait: its text is the phrase (#734)
        await sent(A, 'a PURPLE   monkey!');
        const hit = await waitFor(B, rainbow('PURPLE   monkey!'));
        const eeBanner = await waitFor(B, `return document.querySelector('.beth-banner')?.textContent`);
        const listed = await waitFor(A, `const n = ${lastNotice}; return n?.startsWith('Added') && n`);
        const list = await sent(A, '/ee'); // said here, at once
        await sent(A, '/ee remove purple monkey');
        await waitFor(B, `return state.ee.length === 0`);
        await sent(A, 'purple monkey again');
        const miss = await waitFor(B, rainbow('purple monkey again'));
        const leaked = await Promise.all([A, B].map((t) => t.run(`return [...document.querySelectorAll('#messages li[data-id]')].some((x) => x.textContent.includes('/ee'))`)));
        check(
          "/ee: a non-admin's is an unknown command, never sent or suggested; an admin's phrase gets a live message the party, and is listed to them; removed, no party",
          !eeB.admin &&
            !eeB.offered &&
            eeB.said === 'Unknown command: /ee' &&
            eeA.admin &&
            !eeA.offered &&
            hit?.on &&
            eeBanner?.includes('PURPLE MONKEY') &&
            listed === 'Added "purple monkey".' &&
            list === 'Phrases: purple monkey' &&
            miss &&
            !miss.on &&
            !leaked.some(Boolean),
          JSON.stringify({ eeB, eeA, hit, eeBanner, listed, list, miss, leaked })
        );
        // out of the pictures (the README uses some of these tabs' chat)
        for (const t of [A, B])
          await t.run(`for (const x of document.querySelectorAll('#messages li.notice')) if (x.textContent.includes('/ee') || x.textContent.includes('purple monkey')) x.remove()`);
      }

      // code: Enter inside an open ``` fence doesn't send (a new line, like Discord); closed, it sends; friends see colors and Copy
      const fence = await A.run(`const t = $('chat-input'); const enter = () => t.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }));
      t.value = '\`\`\`py\\ndef f():'; enter(); const kept = t.value;
      t.value = '\`\`\`py\\ndef f():\\n    return 1  # one\\n\`\`\`'; enter(); return { kept, sent: t.value === '' }`);
      await waitFor(B, `return !!document.querySelector('#messages .code-block')`);
      const code = await B.run(`const b = [...document.querySelectorAll('#messages .code-block')].at(-1);
      return b && { lang: b.querySelector('.code-head span').textContent, copy: b.querySelector('.code-copy').getAttribute('aria-label'),
        toks: [...b.querySelectorAll('[class^="tok-"]')].map((s) => s.className + ':' + s.textContent).join(), wraps: getComputedStyle(b.querySelector('pre')).whiteSpace }`);
      check(
        'a ```py block: Enter inside the fence is a new line; friends see it colored, with its language and Copy',
        fence.kept.endsWith('def f():') &&
          fence.sent &&
          code?.lang === 'py' &&
          code.copy === 'Copy code' &&
          code.wraps === 'pre' &&
          code.toks === 'tok-keyword:def,tok-fn:f,tok-keyword:return,tok-number:1,tok-comment:# one',
        JSON.stringify({ fence, code })
      );
      // the message box in a narrow chat column (a small window, a big zoom): room to type, the buttons under it; once
      // wider, its height fits its one line again (it had grown to the narrow box's lines)
      const narrow = await B.run(`const t = $('chat-input'), f = $('chat-form'), wait = (ms) => new Promise((r) => setTimeout(r, ms)); t.value = '';
      f.style.width = '260px'; await wait(150); const r = { w: Math.round(t.getBoundingClientRect().width) };
      t.style.height = '400px'; f.style.width = ''; await wait(150); r.h = Math.round(t.getBoundingClientRect().height); return r`);
      check('the message box keeps room to type in a narrow chat column, its buttons under it; wider again, it is one line high', narrow.w >= 120 && narrow.h < 60, JSON.stringify(narrow));
      // #723 the rich box: Aa opens the bar; a selection and Ctrl/⌘ + B make it **bold**, drawn bold in the box (marks
      // dimmed) with B pressed; friends see it bold; Enter in a list adds an item, on an empty one ends it; ⌘K adds a link;
      // pasted HTML becomes markdown; the edit box has the same bar; on a phone the bar fits the screen
      const rich = await B.run(`const t = $('chat-input'), wait = (ms) => new Promise((r) => setTimeout(r, ms)), mod = MAC ? 'metaKey' : 'ctrlKey';
      const key = (k, o = {}) => t.dispatchEvent(new KeyboardEvent('keydown', { key: k, bubbles: true, cancelable: true, ...o }));
      const bar = document.querySelector('#chat-form > .rich-bar'), r = { closed: bar.hidden };
      document.querySelector('#chat-form .rich-aa').click(); r.open = !bar.hidden && document.querySelector('#chat-form .rich-aa').getAttribute('aria-expanded') === 'true';
      r.tools = [...bar.querySelectorAll(':scope > button:not([hidden])')].map((b) => b.getAttribute('aria-label')).join();
      t.focus(); t.value = 'make it loud'; t.setSelectionRange(8, 12); key('b', { [mod]: true });
      const b = t.parentNode.querySelector('.rich-mirror .md-bold');
      r.bold = { value: t.value, drawn: b?.textContent, weight: b && getComputedStyle(b).webkitTextStrokeWidth, marks: [...t.parentNode.querySelectorAll('.rich-mirror .md-mark')].map((m) => m.textContent).join(),
        pressed: bar.querySelector('[data-kind="bold"]').getAttribute('aria-pressed'), said: t.parentNode.querySelector('[role="status"]').textContent, clear: getComputedStyle(t).color };
      $('chat-form').requestSubmit();
      t.value = '- one'; t.setSelectionRange(5, 5); key('Enter'); r.list = [t.value]; document.execCommand('insertText', false, 'two'); key('Enter'); key('Enter'); r.list.push(t.value); r.tall = t.getBoundingClientRect().height;
      r.ul = bar.querySelector('[data-kind="ul"]').getAttribute('aria-pressed');
      $('chat-form').requestSubmit();
      t.value = 'docs'; t.select(); key('k', { [mod]: true }); await wait(300);
      const pop = document.querySelector('.rich-link:popover-open'); r.pop = !!pop && document.activeElement === pop.querySelector('[aria-label="Address"]');
      if (pop) { pop.querySelector('[aria-label="Address"]').value = 'example.com'; pop.querySelector('[aria-label="Address"]').dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true })); }
      await wait(100); r.link = t.value; r.back = document.activeElement === t; t.value = 'sent after a link'; $('chat-form').requestSubmit(); r.sends = t.value === '';
      t.value = ''; const dt = new DataTransfer(); dt.setData('text/html', '<meta charset="utf-8"><p>Hi <b>there</b> <a href="https://a.com/x">site</a></p><ul><li>x</li><li><i>y</i></li></ul><b style="font-weight:normal">plain</b>'); dt.setData('text/plain', 'Hi there site x y plain');
      t.dispatchEvent(new ClipboardEvent('paste', { clipboardData: dt, bubbles: true, cancelable: true })); r.paste = t.value; t.value = '';
      return r`);
      await waitFor(A, `return [...document.querySelectorAll('#messages li[data-id] .md-ul > div')].length >= 2`);
      const richSeen = await A.run(`const lis = [...document.querySelectorAll('#messages li[data-id]')];
      return { bold: lis.find((l) => l.textContent.includes('make it'))?.querySelector('b')?.textContent, list: [...lis.findLast((l) => l.querySelector('.md-ul')).querySelectorAll('.md-ul > div')].map((x) => x.textContent).join() }`);
      check(
        'the rich box (#723): Aa opens the bar; ⌘B bolds the selection, drawn bold in the box with B pressed; friends see it bold',
        rich.closed &&
          rich.open &&
          rich.tools === 'Bold,Italic,Underline,Strikethrough,Inline code,Link,Bulleted list,Numbered list,More formatting' &&
          rich.bold.value === 'make it **loud**' &&
          rich.bold.drawn === 'loud' &&
          parseFloat(rich.bold.weight) > 0 &&
          rich.bold.marks === '**,**' &&
          rich.bold.pressed === 'true' &&
          rich.bold.said === 'Bold' &&
          rich.bold.clear === 'rgba(0, 0, 0, 0)' &&
          richSeen.bold === 'loud',
        JSON.stringify({ rich, richSeen })
      );
      check(
        'the rich box: Enter in a list adds an item and ends it on an empty one (the box grows); ⌘K adds a link (the box still sends); pasted HTML is markdown',
        rich.list[0] === '- one\n- ' &&
          rich.tall > 60 &&
          rich.list[1] === '- one\n- two\n' &&
          richSeen.list === 'one,two' &&
          rich.pop &&
          rich.link === '[docs](https://example.com)' &&
          rich.back &&
          rich.sends &&
          rich.paste === 'Hi **there** [site](https://a.com/x)\n- x\n- *y*\nplain',
        JSON.stringify({ rich, richSeen })
      );
      if (SHOTS && !check.quiet) {
        // the bar and the live look, dark and light (#723's pictures)
        await B.run(`if (document.querySelector('#chat-form > .rich-bar').hidden) document.querySelector('#chat-form .rich-aa').click(); const t = $('chat-input'); t.focus();
        t.value = '# Set list\\n- **Comfortably Numb** in _B minor_\\n- __Time__, then ~~Money~~ \`capo 2\`\\n> ||encore|| [tabs](https://example.com)'; t.dispatchEvent(new Event('input')); t.setSelectionRange(20, 20);`);
        await B.run(`appendMessage({ id: 999998, from: 'shot', name: 'ann', ts: Date.now(), channel: 'general', text: $('chat-input').value })`); // drawn here only: how it reads
        await shot(B, 'web-rich-dark.png');
        await B.run(`localStorage.theme = 'light'; applyTheme();`);
        await shot(B, 'web-rich-light.png');
        await B.run(
          `$('messages').querySelector('li[data-id="999998"]')?.remove(); delete localStorage.theme; applyTheme(); $('chat-input').value = ''; $('chat-input').dispatchEvent(new Event('input'));`
        );
      }
      const richEdit =
        await B.run(`const wait = (ms) => new Promise((r) => setTimeout(r, ms)); const li = [...document.querySelectorAll('#messages li[data-id]')].findLast((l) => l.textContent.includes('make it'));
      li.dispatchEvent(new PointerEvent('pointerenter')); li.querySelector('.msg-tools [aria-label="Edit"]')?.click(); await wait(200);
      const box = li.querySelector('.edit-box'), r = { box: !!box, bar: [...(box?.parentNode.querySelectorAll('.rich-bar > button:not([hidden])') ?? [])].length, mirror: box?.parentNode.querySelector('.rich-mirror')?.textContent.trim() };
      box?.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true })); r.gone = !li.querySelector('.rich'); return r`);
      check(
        'the rich box: the edit box has the same bar and live look; Esc takes them away',
        richEdit.box && richEdit.bar === 9 && richEdit.mirror === 'make it **loud**' && richEdit.gone,
        JSON.stringify(richEdit)
      );
      const richPhone = await A.run(`const wait = (ms) => new Promise((r) => setTimeout(r, ms)); document.querySelector('#chat-form .rich-aa').click(); await wait(100);
      const bar = document.querySelector('#chat-form > .rich-bar'), b = bar.getBoundingClientRect(), box = $('chat-input').getBoundingClientRect(), aa = document.querySelector('#chat-form .rich-aa').getBoundingClientRect();
      const r = { shown: !bar.hidden, inside: b.left >= 0 && b.right <= innerWidth, above: b.bottom <= box.top + 1, aa: aa.width > 0 };
      document.querySelector('#chat-form .rich-aa').click(); r.closed = bar.hidden; return r`);
      check(
        'phone: Aa sits in the message box and opens the bar above it, inside the screen',
        richPhone.shown && richPhone.inside && richPhone.above && richPhone.aa && richPhone.closed,
        JSON.stringify(richPhone)
      );
      // a line with the date over the day's first message; back in a channel, "New" over the first message not seen there
      await B.run(`[...$('channels').querySelectorAll('.channel')].find((b) => b.textContent.startsWith('random')).click()`);
      await A.run(`$('chat-input').value = 'while you were away'; $('chat-form').requestSubmit();`);
      await waitFor(B, `return state.history.general.some((m) => m.text === 'while you were away')`);
      const lines = await B.run(`$('channels').querySelector('.channel').click(); const r = {}; const lis = [...$('messages').children];
      const d = lis.filter((li) => li.classList.contains('divider')), nl = document.querySelector('#messages .new-line'), t = lis.at(-1).querySelector('time');
      Object.assign(r, { days: d.filter((li) => !li.classList.contains('new-line')).map((li) => li.textContent), today: new Date().toLocaleDateString([], { dateStyle: 'long' }),
        plain: d.every((li) => !li.querySelector('p')), first: lis[1].classList.contains('divider'), start: lis[0].matches('.channel-start') && lis[0].querySelector('h2').textContent, hash: !!$('channels').querySelector('.channel > .icon use[href="#i-hash"]'), news: d.length - 1,
        newBefore: nl?.nextElementSibling?.querySelector('p')?.textContent, lastIsMsg: !!lis.at(-1).querySelector('p'), time: !!t?.dateTime && t.title.length > t.textContent.length });
      // a deleted message takes its date and New lines along when nothing of theirs follows (drawn alone, then put back)
      const box = $('messages'), only = el('li'); only.dataset.id = 999999; box.replaceChildren(...breaksBefore({ ts: Date.now() }, null, true), only);
      redraw({ id: 999999, deleted: true }); r.orphans = box.children.length; box.replaceChildren(...lis); return r`);
      check(
        "chat: the channel's top (Welcome to #general!) above its history, its row's # an icon; a date line over the day's first message; back in a channel, one New line over the first message not seen (no <p> in them; the last row a message; full date on the time); a deleted message takes its lone lines along",
        lines.start === 'Welcome to #general!' &&
          lines.hash &&
          lines.days.length === 1 &&
          lines.days[0] === lines.today &&
          lines.first &&
          lines.plain &&
          lines.news === 1 &&
          lines.newBefore === 'while you were away' &&
          lines.lastIsMsg &&
          lines.time &&
          lines.orphans === 0,
        JSON.stringify(lines)
      );
      // a reaction or edit redraws a message under the one above it, not the newest: Carol, Alice a, Bob, Alice c, Alice d
      const regroup = await B.run(`const box = $('messages'), was = [...box.children]; box.replaceChildren();
      const t = Date.now(), msg = (id, from, name) => ({ id, from, name, text: 'm' + id, ts: t + id, channel: state.channel });
      const ms = [msg(9001, 91, 'Carol'), msg(9002, 92, 'Alice'), msg(9003, 93, 'Bob'), msg(9004, 92, 'Alice'), msg(9005, 92, 'Alice')];
      ms.forEach((m) => appendMessage(m));
      const cont = () => [...box.children].map((li) => li.classList.contains('cont'));
      const r = { before: cont() };
      redraw({ ...ms[1], reactions: { '👍': [93] } }); r.afterA = cont();
      redraw({ ...ms[4], reactions: { '👍': [93] } }); r.afterE = cont();
      box.replaceChildren(...was); return r`);
      check(
        'chat: redrawing a message (a reaction) groups it under the message above it, not the newest; the one after it keeps its grouping',
        JSON.stringify(regroup.before) === '[false,false,false,false,true]' &&
          JSON.stringify(regroup.afterA) === '[false,false,false,false,true]' &&
          JSON.stringify(regroup.afterE) === '[false,false,false,false,true]',
        JSON.stringify(regroup)
      );
      // serving a file: a client whose data channel never opens frees its slot at the timer (even with the connection up); an open one is never cut
      const serve = await B.run(`const SP = window.RTCPeerConnection, ST = window.setTimeout, SS = rtc.sendSignal, timers = [], sent = [];
      class PC { constructor() { this.iceGatheringState = 'complete'; this.connectionState = 'connected'; } setRemoteDescription() {} async setLocalDescription() {} close() { this.closed = true; } addEventListener() {} }
      window.RTCPeerConnection = PC; rtc.sendSignal = (to, m) => sent.push(m.file);
      window.setTimeout = (f, ms, ...a) => (ms === 30000 ? (timers.push(f), 0) : ST(f, ms, ...a));
      sharedFiles.set('fx', { name: 'x.bin', size: 0, type: '', slice: () => new Blob([]) });
      try {
        serving.forEach((p) => p.close()); serving.clear();
        for (let i = 0; i < 7; i++) await serveFile(1, { want: 'fx', xfer: 'a' + i, description: {} });
        const mine = [...serving];
        const open = mine[0]; open.ondatachannel({ channel: { readyState: 'open', send() {}, onclose: null } }); // one real transfer
        await new Promise((r) => ST(r, 50));
        timers.forEach((f) => f());
        return { held: mine.length, left: serving.size, openLeft: serving.has(open), closed: mine.slice(1).every((p) => p.closed) };
      } finally { window.RTCPeerConnection = SP; window.setTimeout = ST; rtc.sendSignal = SS; serving.clear(); sharedFiles.delete('fx'); }`);
      check(
        'files: a transfer whose data channel never opens frees its slot at the 30 s timer; one that opened is kept',
        serve.held === 7 && serve.left === 1 && serve.openLeft && serve.closed,
        JSON.stringify(serve)
      );
      // an asker that says "ready" once its end is open gets nothing before it: sent at once from ondatachannel, the name line was sometimes lost (#412)
      const waits = await B.run(`const SP = window.RTCPeerConnection, SS = rtc.sendSignal;
      window.RTCPeerConnection = class { constructor() { this.iceGatheringState = 'complete'; } setRemoteDescription() {} async setLocalDescription() {} close() {} addEventListener() {} };
      rtc.sendSignal = () => {}; sharedFiles.set('fy', { name: 'y.bin', size: 0, type: '', slice: () => new Blob([]) });
      try {
        await serveFile(1, { want: 'fy', xfer: 'r', description: {}, ready: true });
        const sent = [], dc = { readyState: 'open', send: (x) => sent.push(x) }; [...serving].pop().ondatachannel({ channel: dc });
        await wait(20); const before = sent.length; dc.onmessage({ data: 'ready' }); await wait(20);
        return { before, first: sent[0] };
      } finally { window.RTCPeerConnection = SP; rtc.sendSignal = SS; serving.forEach((p) => p.close()); serving.clear(); sharedFiles.delete('fy'); }`);
      check(
        'files: the sender waits for the asker\'s "ready" (its end open) before sending anything, then sends the name line first',
        waits.before === 0 && JSON.parse(waits.first ?? '{}').name === 'y.bin',
        JSON.stringify(waits)
      );
      // Chrome now and then refuses a new connection's answer (as it does an offer): the sender answers with a fresh one, once
      // (it said "failed" at once: the asker's Download went wrong); refused twice, it says so
      const answer = await B.run(`const SP = window.RTCPeerConnection, SS = rtc.sendSignal;
      const tries = async (refusals) => { let made = 0; const sent = [];
        window.RTCPeerConnection = class { constructor() { this.n = made++; this.iceGatheringState = 'complete'; } setRemoteDescription() {} async setLocalDescription() { if (this.n < refusals) throw new Error('Fingerprint provided but no identity available'); } get localDescription() { return { type: 'answer' }; } close() {} addEventListener() {} };
        rtc.sendSignal = (to, m) => sent.push(m.file);
        await serveFile(1, { want: 'fz', xfer: 'x' + refusals, description: {} });
        return { made, sent, held: serving.size }; };
      sharedFiles.set('fz', { name: 'z.bin', size: 0, type: '', slice: () => new Blob([]) });
      try { serving.forEach((p) => p.close()); serving.clear(); const once = await tries(1); serving.clear(); return { once, twice: await tries(2) }; }
      finally { window.RTCPeerConnection = SP; rtc.sendSignal = SS; serving.clear(); sharedFiles.delete('fz'); }`);
      check(
        'files: the sender\'s answer refused once: a fresh connection answers (no error to the asker); refused twice: "failed", its slots freed',
        answer.once.made === 2 &&
          answer.once.sent.length === 1 &&
          answer.once.sent[0].description?.type === 'answer' &&
          answer.once.held === 1 &&
          answer.twice.made === 2 &&
          JSON.stringify(answer.twice.sent) === '[{"xfer":"x2","error":"failed"}]' &&
          answer.twice.held === 0,
        JSON.stringify(answer)
      );
      // scrolled up (a short list, so it scrolls): a message from someone else shows the pill; it jumps down and goes
      // (a frame between: a box that shrinks while at the bottom stays at the bottom)
      await B.run(`$('messages').style.maxHeight = '120px'; await wait(100); $('messages').scrollTop = 0; await wait(200)`);
      await A.run(`$('chat-input').value = 'jump check'; $('chat-form').requestSubmit();`);
      await waitFor(B, `return state.history.general.some((m) => m.text === 'jump check')`);
      const jump = await B.run(`const b = $('jump-btn'), box = $('messages');
      const r = { shown: b.checkVisibility(), text: b.textContent, label: b.hasAttribute('aria-label'), up: box.scrollTop < 10 };
      b.click(); await wait(1200); r.bottom = box.scrollHeight - box.scrollTop - box.clientHeight < 2; r.gone = b.hidden; r.focus = document.activeElement === $('chat-input');
      box.scrollTop = 0; await wait(200); r.older = b.checkVisibility() && b.textContent; box.scrollTop = box.scrollHeight; await wait(200); r.back = b.hidden;
      box.style.maxHeight = ''; return r`);
      check(
        'chat: scrolled up, a new message shows "1 new message" (its visible text is its name); the pill jumps to the bottom and goes; scrolled up with none new it says Jump to present',
        jump.shown && jump.text === '1 new message' && !jump.label && jump.up && jump.bottom && jump.gone && jump.focus && jump.older === 'Jump to present' && jump.back,
        JSON.stringify(jump)
      );
      // your own message shows at once, pending (the room's copy held back here), and the room's copy takes its place, matched
      // by its nonce; a refusal (its notice carries the nonce) marks it failed, Retry sends it again; said once, not per state (#461)
      const pend = await B.run(`const ws = state.ws, real = ws.send, held = []; ws.send = (t) => (JSON.parse(t).nonce ? held.push(t) : real.call(ws, t));
      const said = $('chat-said').textContent, copies = (t) => [...$('messages').children].filter((x) => x.textContent.includes(t)).length;
      $('chat-input').value = 'pending check'; $('chat-form').requestSubmit(); const li = $('messages').lastElementChild;
      const r = { pending: li.classList.contains('pending'), text: li.querySelector('p')?.textContent, tools: !!li.querySelector('.msg-tools'), nonce: !!JSON.parse(held[0]).nonce };
      real.call(ws, held.shift()); await until(() => !li.isConnected, 5000); const last = $('messages').lastElementChild;
      r.swapped = !last.classList.contains('pending') && last.querySelector('p')?.textContent === 'pending check' && !!last.dataset.id && copies('pending check') === 1;
      r.quiet = $('chat-said').textContent === said;
      $('chat-input').value = 'refused check'; $('chat-form').requestSubmit(); const f = $('messages').lastElementChild;
      handle({ t: 'notice', text: 'Slow down: too many messages at once.', nonce: JSON.parse(held.shift()).nonce });
      r.failed = f.classList.contains('failed') && f.querySelector('.send-failed')?.textContent; r.box = $('chat-input').value; r.said = $('chat-said').textContent;
      $('chat-input').value = 'late check'; $('chat-form').requestSubmit(); const late = $('messages').lastElementChild, frame = held.shift(); /* failed, then its copy comes anyway */
      handle({ t: 'notice', text: 'Slow down: too many messages at once.', nonce: JSON.parse(frame).nonce }); $('chat-input').value = ''; real.call(ws, frame);
      await until(() => !late.isConnected, 5000); r.late = copies('late check') === 1 && !$('messages').lastElementChild.classList.contains('failed');
      ws.send = real; f.querySelector('.send-retry').click(); await until(() => state.history.general.some((m) => m.text === 'refused check'), 5000); await wait(100);
      r.retried = !f.isConnected && !$('chat-input').value && copies('refused check') === 1 && !$('messages').lastElementChild.classList.contains('pending'); return r`);
      check(
        'chat: your message shows at once as pending (no tools yet), the room copy replaces it (one copy); a refusal marks it Not sent with Retry (the text back in the box), Retry sends it once; a copy that comes after it failed still replaces it; said once',
        pend.pending &&
          pend.text === 'pending check' &&
          !pend.tools &&
          pend.nonce &&
          pend.swapped &&
          pend.quiet &&
          pend.failed === 'Not sent. Retry' &&
          pend.box === 'refused check' &&
          pend.said === 'Your message was not sent.' &&
          pend.retried &&
          pend.late,
        JSON.stringify(pend)
      );
      // reduced motion: no animations (the message tools fade in otherwise: no rise, a sweep down the chat twitched)
      const tools = `return getComputedStyle(document.querySelector('#messages .msg-tools')).animationName`;
      // a dialog rises in over 240 ms and stays laid out while it fades out (140 ms), then is gone
      const dialogMotion = `const d = $('confirm-dialog'); d.showModal(); const r = { in: getComputedStyle(d).transitionDuration }; d.close();
      r.leaving = d.checkVisibility() && getComputedStyle(d).pointerEvents === 'none'; await new Promise((ok) => setTimeout(ok, 300)); r.gone = !d.checkVisibility(); return r`;
      const motion = { normal: await B.run(tools), dialogIn: await B.run(dialogMotion) };
      await B.cdp('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-reduced-motion', value: 'reduce' }] });
      motion.reduced = await B.run(tools);
      motion.dialog = await B.run(dialogMotion);
      await B.cdp('Emulation.setEmulatedMedia', { features: [] });
      check(
        'motion: a dialog comes in and goes out; reduced motion turns the animations and transitions off (message tools, dialogs)',
        motion.normal === 'pf-fade' &&
          motion.dialogIn.in === '0.24s' &&
          motion.dialogIn.leaving &&
          motion.dialogIn.gone &&
          motion.reduced === 'none' &&
          motion.dialog.in === '0s' &&
          !motion.dialog.leaving,
        JSON.stringify(motion)
      );
      // the phone: the Chat tab shows a dot for a message that came while on another tab, gone when back
      const dot = await A.run(`document.querySelector('.tabs [data-tab="people"]').click(); return document.querySelector('.tabs [data-tab="chat"]').classList.contains('unread')`);
      await B.run(`$('chat-input').value = '||secret|| for @ann'; $('chat-form').requestSubmit();`);
      await waitFor(A, `return !!document.querySelector('#messages .spoiler')`);
      const said = await A.run(`const sp = [...document.querySelectorAll('#messages .spoiler')].at(-1);
      return { said: $('chat-said').textContent, role: $('chat-said').getAttribute('role'), hid: sp.getAttribute('aria-label') + ',' + sp.firstChild.getAttribute('aria-hidden'),
        live: [...document.querySelectorAll('#messages, #jam-chat-list, #typing')].filter((x) => x.hasAttribute('aria-live')).map((x) => x.id).join() }`);
      said.row = await A.run(`const b = [...document.querySelectorAll('.members .row-btn')].find((x) => x.textContent.includes('bob')); b.focus(); renderMembers(); const f = document.activeElement;
      return [f !== b && f.matches('.members .row-btn') && f.textContent.includes('bob'), f.querySelector('.avatar')?.getAttribute('aria-hidden')].join()`);
      check(
        "screen readers: B's new message is said once in A's announcer (its spoiler not given away); the message lists aren't live regions",
        said.said === 'bob: spoiler for @ann' && said.role === 'status' && said.hid === 'Spoiler,true' && said.live === '',
        JSON.stringify(said)
      );
      check("screen readers: a member row is named without its avatar's letter, and keeps the focus when the roster redraws", said.row === 'true,true', JSON.stringify(said));
      const dotted = await A.run(`const tab = document.querySelector('.tabs [data-tab="chat"]'); const r = { dot: tab.classList.contains('unread'), title: document.title };
      const sp = [...document.querySelectorAll('#messages .spoiler')].at(-1); r.hidden = getComputedStyle(sp).color === 'rgba(0, 0, 0, 0)'; sp.click(); r.shown = sp.classList.contains('shown');
      const menuDot = () => getComputedStyle($('menu-btn'), '::after').content !== 'none'; renderDms(); r.menu = menuDot(); // renderDms (any roster change) used to clear it
      tab.click(); r.cleared = !tab.classList.contains('unread') && !menuDot() && document.title === 'webtest · Ping Floyd'; return r`);
      check(
        'phone: a dot on the Chat tab and on ☰ while away, cleared on return; a spoiler hides until tapped',
        !dot && dotted.dot && dotted.menu && dotted.title === '(1) webtest · Ping Floyd' && dotted.hidden && dotted.shown && dotted.cleared,
        JSON.stringify(dotted)
      );
      // search filters and the mentions inbox (bob's "secret" message @ann'd ann in #general)
      const find = async (q) => {
        await A.run(`$('search-input').value = ${JSON.stringify(q)}; window.__sr = null; runSearch(); await new Promise((r) => setTimeout(r, 1200));`);
        return A.run(`return [...$('search-results').querySelectorAll('li:not(.hint) p')].map((p) => p.textContent)`);
      };
      await A.run(`$('search-btn').click()`);
      const sf = {
        hit: await find('from:bob in:general secret'),
        none: await find('from:ann in:general secret'),
        chan: await find('in:random from:bob secret'),
        has: await find('has:link from:bob'),
        only: await find('from:BOB after:2020-01-01')
      };
      await A.run(`$('search-dialog').close(); $('mentions-btn').click(); await new Promise((r) => setTimeout(r, 1200));`);
      const inb =
        await A.run(`const li = [...$('search-results').querySelectorAll('li:not(.hint)')]; const r = { title: $('search-title').textContent, field: $('search-input').closest('.search-field').hidden, n: li.length, text: li[0]?.textContent, lit: li[0]?.classList.contains('unread-mention') };
      li[0]?.querySelector('.search-go').click(); await new Promise((r) => setTimeout(r, 300)); r.closed = !$('search-dialog').open; r.channel = state.channel;
      $('mentions-btn').click(); await new Promise((r) => setTimeout(r, 1200)); r.again = [...$('search-results').querySelectorAll('li:not(.hint)')].map((l) => l.classList.contains('unread-mention')); $('search-dialog').close(); return r`);
      check(
        'search filters (from:, in:, has:, after:) narrow the stored search; the mentions inbox lists @you, lights the new ones once, and a click jumps to the channel',
        sf.hit.length === 1 &&
          sf.hit[0].includes('secret') &&
          !sf.none.length &&
          !sf.chan.length &&
          !sf.has.length &&
          sf.only.length >= 1 &&
          inb.title === 'Mentions' &&
          inb.field &&
          inb.n >= 1 &&
          inb.text.includes('secret') &&
          inb.lit &&
          inb.closed &&
          inb.channel === 'general' &&
          inb.again.length === inb.n &&
          inb.again.every((x) => !x),
        JSON.stringify({ sf, inb })
      );
      // phones, like Discord's app: ☰ opens a drawer with the rooms rail and the channel list (as on a computer), inside the screen
      const drawer = await A.run(`${ON} document.querySelector('.tabs [data-tab="people"]').click();
      const r = { closed: !on($('drawer')) && !on($('rail')), menu: on($('menu-btn')) }; $('menu-btn').click(); await wait(400);
      r.open = isOpen() && ['rail', 'rail-add', 'drawer', 'room-name', 'channels', 'voice-channel'].filter((id) => !on($(id))).join() || 'all on screen';
      r.heads = [...document.querySelectorAll('#drawer h2')].filter(on).map((h) => h.firstChild.textContent.trim()).join();
      r.taps = [...document.querySelectorAll('#drawer .channel, #rail button')].every((b) => b.getBoundingClientRect().height >= 40);
      r.rail = $('rail').getBoundingClientRect().width; r.right = $('drawer').getBoundingClientRect().right; r.expanded = $('menu-btn').getAttribute('aria-expanded');
      r.room = $('room-name').textContent; r.label = document.querySelector('#rail-rooms .avatar').textContent; return r`);
      await shot(A, 'web-2d-drawer-phone.png');
      const picked = await A.run(`${ON} $('scrim').click(); await wait(400); const r = { scrim: !isOpen() && !on($('drawer')) && !on($('rail')) };
      $('menu-btn').click(); await wait(400); [...$('channels').querySelectorAll('.channel')].find((b) => b.textContent.startsWith('random')).click(); await wait(400);
      Object.assign(r, { closed: !isOpen() && !on($('drawer')), tab: document.body.dataset.tab, title: $('channel-title').textContent, box: on($('chat-form')) });
      $('menu-btn').click(); await wait(400); const g = $('channels').querySelector('.channel'); g.focus(); g.click(); await wait(400); r.back = $('channel-title').textContent; r.focus = document.activeElement === $('menu-btn'); return r`);
      check(
        "phone: ☰ opens the drawer: the rooms rail (72 px, round icons) and the channel list (Jams have their own tab, #649) like a computer's, inside the screen, tap targets ≥ 40 px",
        drawer.closed &&
          drawer.menu &&
          drawer.open === 'all on screen' &&
          drawer.heads === 'Text channels,Voice channels' &&
          drawer.taps &&
          drawer.rail === 72 &&
          drawer.right <= 390 - 48 &&
          drawer.expanded === 'true' &&
          drawer.room === 'webtest' &&
          drawer.label === 'W',
        JSON.stringify(drawer)
      );
      check(
        'phone: the scrim closes the drawer; picking a channel there closes it and shows that channel on the Chat tab; a keyboard pick leaves the focus on ☰ (the list redrew under it)',
        picked.scrim && picked.closed && picked.tab === 'chat' && picked.title === '# random' && picked.box && picked.back === '# general' && picked.focus,
        JSON.stringify(picked)
      );
      const esc = await A.run(`${ON} $('menu-btn').focus(); $('menu-btn').click(); await wait(400);
      return { first: document.activeElement === $('rail').querySelector('button'), inert: document.querySelector('.main').inert && document.querySelector('.tabs').inert, scrim: $('scrim').getAttribute('aria-hidden') }`);
      for (const type of ['keyDown', 'keyUp']) await A.cdp('Input.dispatchKeyEvent', { type, key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27 });
      Object.assign(
        esc,
        await A.run(`${ON} await wait(400); return { closed: !isOpen() && !on($('drawer')), back: document.activeElement === $('menu-btn'), live: !document.querySelector('.main').inert }`)
      );
      check(
        "phone: the drawer takes the focus (its first room) with what's behind it inert; Escape closes it, the focus back on ☰",
        esc.first && esc.inert && esc.scrim === 'true' && esc.closed && esc.back && esc.live,
        JSON.stringify(esc)
      );
      // keybinds (shortcuts.js), real keys: Ctrl/⌘ + K opens the quick switcher (a listbox), typing ranks, Enter goes there; Escape
      // closes it; Alt + ↑ is the previous channel
      const press = async (key, code, vk, modifiers = 0, text) => {
        await A.cdp('Input.dispatchKeyEvent', { type: 'keyDown', key, code, windowsVirtualKeyCode: vk, modifiers, ...(text && { text }) });
        await A.cdp('Input.dispatchKeyEvent', { type: 'keyUp', key, code, windowsVirtualKeyCode: vk, modifiers });
      };
      const MODK = process.platform === 'darwin' ? 4 : 2; // ⌘ : Ctrl
      await press('k', 'KeyK', 75, MODK);
      await sleep(200);
      const sw = await A.run(`return { open: $('switcher').open, focus: document.activeElement?.id, role: $('switcher-list').getAttribute('role'),
      kinds: [...new Set([...$('switcher-list').children].map((li) => li.lastChild.textContent))].join(), marks: [...$('switcher-list').children].every((li) => li.firstChild.matches('svg.icon, .avatar')) }`);
      await A.cdp('Input.insertText', { text: 'rand' });
      await sleep(100);
      Object.assign(
        sw,
        await A.run(`const li = $('switcher-list').firstElementChild; return { first: li?.querySelector('strong').textContent, selected: li?.getAttribute('aria-selected'),
      active: $('switcher-input').getAttribute('aria-activedescendant') === li?.id }`)
      );
      await press('Enter', 'Enter', 13, 0, '\r');
      await sleep(400);
      Object.assign(sw, await A.run(`return { closed: !$('switcher').open, title: $('channel-title').textContent }`));
      await press('k', 'KeyK', 75, MODK);
      await sleep(200);
      await press('Escape', 'Escape', 27);
      await sleep(200);
      sw.escaped = await A.run(`return !$('switcher').open`);
      await A.run(`document.activeElement?.blur()`);
      await press('ArrowUp', 'ArrowUp', 38, 1);
      await sleep(400);
      sw.up = await A.run(`return $('channel-title').textContent`);
      check(
        'keys: Ctrl/⌘ + K opens the quick switcher (focus in it, a listbox of channels, voice channels, songs, rooms), "rand" ranks #random first, Enter goes there, Escape closes; Alt + ↑ goes back to #general',
        sw.open &&
          sw.focus === 'switcher-input' &&
          sw.role === 'listbox' &&
          sw.marks &&
          /Text channel/.test(sw.kinds) &&
          /Voice channel/.test(sw.kinds) &&
          /Room/.test(sw.kinds) &&
          sw.first === 'random' &&
          sw.selected === 'true' &&
          sw.active &&
          sw.closed &&
          sw.title === '# random' &&
          sw.escaped &&
          sw.up === '# general',
        JSON.stringify(sw)
      );
      // a swipe right from the left edge opens it, a swipe left closes it (real touch events)
      const swipe = async (x0, x1) => {
        await A.cdp('Input.dispatchTouchEvent', { type: 'touchStart', touchPoints: [{ x: x0, y: 400 }] });
        for (let i = 1; i <= 5; i++) await A.cdp('Input.dispatchTouchEvent', { type: 'touchMove', touchPoints: [{ x: x0 + ((x1 - x0) * i) / 5, y: 400 }] });
        await A.cdp('Input.dispatchTouchEvent', { type: 'touchEnd', touchPoints: [] });
        await sleep(400);
        return A.run(`return document.body.classList.contains('drawer-open')`);
      };
      await A.run(`$('chat-input').focus()`); // the keyboard is up: the drawer must put it away (typing-open hides the tabs)
      const swiped = { middle: await swipe(150, 300), edge: await swipe(5, 160), typing: await A.run(`return document.body.classList.contains('typing-open')`), left: await swipe(300, 120) };
      check(
        'phone: a swipe right from the left edge opens the drawer (not from the middle) and puts the keyboard away, a swipe left closes it',
        !swiped.middle && swiped.edge && !swiped.typing && !swiped.left,
        JSON.stringify(swiped)
      );
      // chat keys (#276), real keys: Alt + Shift + ↓/↑ skip channels with nothing unread
      await A.run(`document.activeElement?.blur(); $('channels').querySelector('.channel').click(); unread.set('random', { n: 1, mentions: 0 }); renderChannels()`);
      await sleep(200);
      await press('ArrowDown', 'ArrowDown', 40, 9);
      await sleep(300);
      const qk = { down: await A.run(`return $('channel-title').textContent`) };
      await A.run(`unread.set('general', { n: 1, mentions: 0 }); renderChannels(); document.activeElement?.blur()`);
      await press('ArrowUp', 'ArrowUp', 38, 9);
      await sleep(300);
      qk.up = await A.run(`return $('channel-title').textContent`);
      check('keys: Alt + Shift + ↓ goes to the next unread channel and Alt + Shift + ↑ back', qk.down === '# random' && qk.up === '# general', JSON.stringify(qk));
      // ↑ recall (#533): ↑ brings your earlier messages back into the box (highlighted, said), Esc puts the draft back, Enter sends it as new,
      // ↓ past the newest gives back the empty box, → on an unchanged one edits it (Enter saves), typed-in → is just a caret key
      const key = async (k, code, vk, text) => {
        await press(k, code, vk, 0, text);
        await sleep(250);
      };
      const box = `const i = $('chat-input'), lis = [...document.querySelectorAll('#messages li[data-id]')], said = (t) => lis.filter((li) => li.querySelector(':scope > p')?.textContent === t).length;`;
      await A.run(`for (const t of ['qol one', 'qol edit me']) { $('chat-input').value = t; $('chat-form').requestSubmit(); await new Promise((r) => setTimeout(r, 600)); }
      const i = $('chat-input'); i.value = 'my draft'; i.dispatchEvent(new Event('input')); i.focus(); i.setSelectionRange(0, 0)`);
      await key('ArrowUp', 'ArrowUp', 38);
      await key('ArrowUp', 'ArrowUp', 38);
      const rc = {
        up2: await A.run(`${box} return { box: i.value, lit: document.querySelector('#messages li.recalled > p')?.textContent, said: $('chat-said').textContent, draft: draftsRead().general?.t }`)
      };
      await key('Escape', 'Escape', 27);
      rc.esc = await A.run(`${box} const r = { box: i.value, lit: !!document.querySelector('#messages li.recalled') }; i.value = ''; i.dispatchEvent(new Event('input')); return r`);
      await key('ArrowUp', 'ArrowUp', 38);
      await key('ArrowUp', 'ArrowUp', 38);
      await key('Enter', 'Enter', 13, '\r');
      await sleep(400);
      rc.sent = await A.run(`${box} return { box: i.value, ones: said('qol one'), last: lis.at(-1).querySelector(':scope > p')?.textContent, edits: !!document.querySelector('#messages .edit-box') }`);
      await key('ArrowUp', 'ArrowUp', 38);
      await key('ArrowDown', 'ArrowDown', 40);
      rc.down = await A.run(`${box} return { box: i.value, lit: !!document.querySelector('#messages li.recalled') }`);
      await key('ArrowUp', 'ArrowUp', 38);
      await key('ArrowRight', 'ArrowRight', 39);
      rc.edit =
        await A.run(`${box} const b = document.querySelector('#messages .edit-box'); const r = { box: i.value, edit: b?.value, mine: b?.closest('li') === lis.at(-1), bar: b && getComputedStyle(b.closest('li').querySelector('.msg-tools')).display };
      if (b) { b.value = 'qol one edited'; b.setSelectionRange(b.value.length, b.value.length); } return r`);
      await key('Enter', 'Enter', 13, '\r');
      await sleep(400);
      rc.saved = await A.run(`${box} return { last: lis.at(-1).querySelector(':scope > p')?.textContent, ones: said('qol one') }`);
      await A.run(`$('chat-input').focus()`);
      await key('ArrowUp', 'ArrowUp', 38);
      await A.cdp('Input.insertText', { text: 'x' });
      await key('ArrowRight', 'ArrowRight', 39);
      rc.typed = await A.run(`${box} const r = { box: i.value, edit: !!document.querySelector('#messages .edit-box') }; i.value = ''; i.dispatchEvent(new Event('input')); return r`);
      check(
        '↑ recall: ↑↑ brings back your second-newest message, highlighted and said, without touching the draft; Esc puts the draft back',
        rc.up2.box === 'qol one' &&
          rc.up2.lit === 'qol one' &&
          /^Recalled message 2 of \d+, press Right to edit$/.test(rc.up2.said) &&
          rc.up2.draft === 'my draft' &&
          rc.esc.box === 'my draft' &&
          !rc.esc.lit,
        JSON.stringify(rc)
      );
      check(
        '↑ recall: Enter sends it as a new message (the original unchanged); ↓ past the newest gives back the empty box',
        rc.sent.box === '' && rc.sent.ones === 2 && rc.sent.last === 'qol one' && !rc.sent.edits && rc.down.box === '' && !rc.down.lit,
        JSON.stringify(rc)
      );
      check(
        '↑ recall: → on it opens the editor on that message and Enter saves the edit; typed in, → is just a caret key',
        rc.edit.box === '' &&
          rc.edit.edit === 'qol one' &&
          rc.edit.mine &&
          rc.edit.bar === 'none' &&
          rc.saved.last === 'qol one edited' &&
          rc.saved.ones === 1 &&
          rc.typed.box === 'qol one editedx' &&
          !rc.typed.edit,
        JSON.stringify(rc)
      );
      // a message's tool: on its bar, else in its right-click menu (#660: the bar keeps the common ones, ⋯ More the rest)
      const PICK = (li, label) =>
        `${li}.dispatchEvent(new PointerEvent('pointerenter')); { const b = ${li}.querySelector('.msg-tools [aria-label="${label}"]'); if (b) b.click(); else { ${li}.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true }));
        [...document.querySelectorAll('.jam-menu[role="menu"] button')].find((x) => x.textContent === '${label}').click(); } }`;
      // copy a message's link (#278): the tool writes pf:<channel>/<id>; pasted in another channel it is a button quoting the message,
      // a click goes to that channel and flashes it; an id past what's loaded says so
      const link = await A.run(`const go = (n) => [...$('channels').querySelectorAll('.channel')].find((b) => b.textContent.startsWith(n)).click();
      const nap = (ms) => new Promise((r) => setTimeout(r, ms)); go('general'); let copied = null; navigator.clipboard.writeText = async (t) => { copied = t; };
      const li = [...document.querySelectorAll('#messages li[data-id]')].find((x) => x.textContent.includes('qol edit me')); ${PICK('li', 'Copy link')} await nap(100); const r = { copied, id: li.dataset.id };
      go('random'); $('chat-input').value = 'see ' + copied + ' and pf:general/999999'; $('chat-form').requestSubmit(); await nap(600);
      const buttons = [...$('messages').querySelectorAll('button.msg-link')]; r.shown = buttons.map((b) => b.textContent).join('|');
      buttons[0].click(); await nap(300); r.title = $('channel-title').textContent; r.flash = !!document.querySelector('#messages li.flash'); go('random'); await nap(200);
      [...$('messages').querySelectorAll('button.msg-link')].at(-1).click(); await nap(300); r.old = $('messages').lastElementChild.textContent; return r`);
      check(
        'chat: Copy link writes pf:<channel>/<id>; pasted, it shows as a button quoting the message, a click opens its channel and flashes it; a message not loaded says so',
        link.copied === `pf:general/${link.id}` &&
          /^# general › .*: qol edit me\|# general › a message$/.test(link.shown) &&
          link.title === '# general' &&
          link.flash &&
          /older than what's loaded/.test(link.old),
        JSON.stringify(link)
      );
      // mark as read / unread (#277): B posts two messages in #random while A is in #general; A's channel right-click menu has Mark as read
      // and the notification levels; Alt + click on a message and its Mark unread tool mark the open channel unread from there, until A leaves it
      await A.run(`[...$('channels').querySelectorAll('.channel')].find((b) => b.textContent.startsWith('general')).click()`);
      await B.run(`send({ t: 'chat', channel: 'random', text: 'qol unread 1' }); await new Promise((r) => setTimeout(r, 80)); send({ t: 'chat', channel: 'random', text: 'qol unread 2' })`);
      await waitFor(A, `return unread.get('random')?.n === 2`);
      const ur = await A.run(`const go = (n) => [...$('channels').querySelectorAll('.channel')].find((b) => b.textContent.startsWith(n)).click();
      const nap = (ms) => new Promise((r) => setTimeout(r, ms)); const btn = () => [...$('channels').querySelectorAll('.channel')].find((b) => b.textContent.startsWith('random'));
      const menu = (...path) => { btn().dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true })); const names = [...document.querySelectorAll('.jam-menu button')].map((b) => b.textContent).join('|');
        for (const item of path) [...document.querySelectorAll('.jam-menu button')].find((b) => b.textContent === item)?.click(); return names; }; // a submenu's items: its row first
      $('menu-btn').click(); await nap(400); /* the phone's drawer: a closed one can't take focus */ const r = { before: btn().classList.contains('unread') }; const probe = btn().appendChild(document.createElement('span')); probe.style.color = 'var(--hi-line)'; const look = getComputedStyle(btn()); r.look = +look.fontWeight >= 600 && look.color === getComputedStyle(probe).color && getComputedStyle(btn(), '::before').width === '4px'; probe.remove(); r.menu = menu('Mark as read'); r.focus = document.activeElement === btn(); r.read = !btn().classList.contains('unread') && !unread.has('random');
      menu('Notifications', 'Nothing'); r.level = levels.random; r.checked = (menu('Notifications'), [...document.querySelectorAll('.jam-menu button[aria-checked="true"]')].map((b) => b.textContent).join()); r.hint = [...document.querySelectorAll('.jam-menu button')].find((b) => b.textContent === 'Notifications').dataset.hint; document.querySelector('.jam-menu').hidePopover();
      delete levels.random; localStorage[levelsKey()] = JSON.stringify(levels); paintNotify(); paintUnread(); renderChannels();
      go('random'); await nap(200); const li = (t) => [...$('messages').querySelectorAll('li[data-id]')].find((x) => x.textContent.includes(t));
      li('qol unread 2').dispatchEvent(new MouseEvent('click', { bubbles: true, altKey: true })); await nap(200);
      r.alt = unread.get('random')?.n; r.newLine = !!$('messages').querySelector('.new-line'); r.stays = btn().classList.contains('unread');
      const first = li('qol unread 1'); ${PICK('first', 'Mark unread')} await nap(200); r.tool = unread.get('random')?.n;
      const box = $('messages'), scrolled = () => { box.scrollTop = box.scrollHeight; box.dispatchEvent(new Event('scroll')); }; box.style.maxHeight = '60px'; scrolled(); await nap(100);
      r.bar = !$('new-bar').hidden && $('new-text').textContent; $('new-jump').click(); await nap(700); r.jumped = $('new-bar').hidden && !!box.querySelector('.new-line');
      scrolled(); await nap(100); $('new-read').click(); await nap(100); r.barRead = $('new-bar').hidden && !box.querySelector('.new-line') && !unread.has('random'); box.style.maxHeight = '';
      const esc = (shiftKey) => document.body.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', shiftKey, bubbles: true, cancelable: true }));
      li('qol unread 2').dispatchEvent(new MouseEvent('click', { bubbles: true, altKey: true })); await nap(200); r.escBefore = unread.has('random'); esc(false); await nap(100); r.esc = !unread.has('random') && !box.querySelector('.new-line');
      go('general'); await nap(200); go('random'); await nap(200); r.left = !unread.has('random') && !btn().classList.contains('unread'); go('general'); await nap(200);
      unread.set('random', { n: 1, mentions: 0 }); renderChannels(); esc(true); r.shiftEsc = !unread.size && !btn().classList.contains('unread'); return r`);
      check(
        'chat: an unread channel is bold in the scheme\'s brightest text with its pill; right-click it for Mark as read and its notification level (Nothing checked); Alt + click on a message and the Mark unread tool mark it unread from there (New line, still unread while open, read once you leave); the "N new messages since" bar while the New line is above the view jumps to it and its Mark as read ends it; Esc marks the channel read, Shift+Esc the room',
        ur.before &&
          ur.look &&
          /^2 new messages since \d/.test(ur.bar) &&
          ur.jumped &&
          ur.barRead &&
          ur.escBefore &&
          ur.esc &&
          ur.shiftEsc &&
          ur.focus &&
          /^Mark as read\|Notifications\|Mute channel\|Copy link/.test(ur.menu) &&
          ur.read &&
          ur.level === 'none' &&
          ur.checked === 'Nothing' &&
          ur.hint === 'Nothing' &&
          ur.alt === 1 &&
          ur.newLine &&
          ur.stays &&
          ur.tool === 2 &&
          ur.left,
        JSON.stringify(ur)
      );
      // read state (#744): another device of ann's (her install's ownerKey here, so the same who; an account's devices share
      // it) reads #random, and the room server pushes it: ann's #random clears without her opening it
      await B.run(`send({ t: 'chat', channel: 'random', text: 'read elsewhere' })`);
      await waitFor(A, `return unread.get('random')?.n === 1`);
      const annKey = await A.run(`return (await roomKeys(state.address))[0]`),
        readTs = await A.run(`return state.history.random.at(-1).ts`);
      const dev = new WebSocket(`${SITE.replace(/^http/, 'ws')}/room/webtest`);
      await new Promise((r) => dev.once('open', r));
      const devSaid = (t) => new Promise((r) => dev.on('message', (d) => JSON.parse(d).t === t && r(JSON.parse(d))));
      dev.send(JSON.stringify({ t: 'join', name: 'ann-tablet', password: 'pw', ownerKey: annKey, v: 2 }));
      await devSaid('welcome');
      dev.send(JSON.stringify({ t: 'read', reads: { random: readTs } }));
      const synced = await waitFor(A, `return !unread.has('random') && !$('channels').querySelector('.channel.unread') && seen.random === ${readTs}`, 5000).catch(() => false);
      dev.close();
      await waitFor(A, `return state.members.length === 2`);
      check("read state (#744): ann's other device (the same who) reads #random and her #random clears (the room server pushes it)", !!synced, JSON.stringify({ synced }));
      // right-click menus (#659): B (a computer) right-clicks a person and its room, and Shift+F10 on a voice channel: each opens
      // (at the pointer for a click) with its items; Escape closes it and the focus is back where it was
      const menus =
        await B.run(`const open = (b, key) => { b.focus(); b.dispatchEvent(key ? new KeyboardEvent('keydown', { key: 'F10', shiftKey: true, bubbles: true }) : new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 40, clientY: 120 }));
        const m = document.querySelector('.jam-menu[role="menu"]'), r = { items: [...m.querySelectorAll('button')].map((x) => x.textContent).join('|'), open: m.matches(':popover-open'), inside: m.contains(document.activeElement),
          slider: !!m.querySelector('input.ui-fader'), left: Math.round(m.getBoundingClientRect().left) };
        document.activeElement.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true })); r.closed = !m.matches(':popover-open'); r.back = document.activeElement === b; return r; };
      const ann = [...document.querySelectorAll('.members li[data-id]')].find((li) => li.textContent.includes('ann')).querySelector('.row-btn');
      return { person: open(ann), voice: open($('voice-channel'), true), room: open(document.querySelector('#rail-rooms [aria-current="true"]')) }`);
      const shut = (r) => r?.open && r.inside && r.closed && r.back;
      check(
        'right-click menus: a person (Profile, Message, Mention, Copy name, their volume, Mute for me), a voice channel by Shift+F10 (Join voice, Copy link) and the room (… Copy invite, Leave, Forget) open with their items; Escape closes each and the focus comes back',
        /^Profile\|Message\|Mention\|Copy name\|Mute for me(\|Kick\|Ban)?$/.test(menus.person?.items) &&
          menus.person.slider &&
          menus.person.left === 40 &&
          /^Join voice\|Copy link(\|Delete channel)?$/.test(menus.voice?.items) &&
          /^Mark as read\|.*\|Copy invite\|Leave room\|Forget room$/.test(menus.room?.items) &&
          [menus.person, menus.voice, menus.room].every(shut),
        JSON.stringify(menus)
      );
      // messages: B (a computer) reacts and replies to the phone's message; the phone edits and pins it; B deletes its reply
      const LAST = `const li = [...document.querySelectorAll('#messages li[data-id]')].find((x) => x.textContent.includes('hello from a phone'));`;
      const HOVER = (li) => `${li}.dispatchEvent(new PointerEvent('pointerenter'));`; // the tools are built when shown
      const tool = (label) => PICK('li', label);
      await B.run(`${LAST} ${tool('React 👍')} ${tool('Reply')} $('chat-input').value = 'same here'; $('chat-form').requestSubmit();`);
      await waitFor(A, `${LAST} return !!li?.querySelector('.reaction') && !![...document.querySelectorAll('#messages li')].at(-1)?.querySelector('.reply-quote')`);
      // a thrown step reports FAIL and the run goes on
      const asFail = (e) => ({ error: e.message });
      const reacted = await A.run(
        `${LAST} const chip = li.querySelector('.reaction'); const reply = [...document.querySelectorAll('#messages li')].at(-1);
      const q = reply.querySelector('.reply-quote'); q?.click();
      return { chip: chip?.textContent, who: chip?.title, mine: chip?.getAttribute('aria-pressed'), quote: q?.textContent, flash: li.classList.contains('flash'),
        toggle: getComputedStyle(li.querySelector('.tools-toggle')).display, moreBtn: getComputedStyle($('head-more')).display, replyBar: $('reply-bar').hidden }`
      ).catch(asFail);
      check(
        'a reaction shows as a chip with who reacted; a reply quotes the message and jumps to it',
        reacted.chip === '👍 1' && reacted.who === 'bob' && reacted.mine === 'false' && reacted.quote === 'annhello from a phone' && reacted.flash && reacted.moreBtn !== 'none',
        JSON.stringify(reacted)
      );
      const SHEET = `document.querySelector('.jam-menu[role="menu"].sheet:popover-open:has(> .msg-reacts)')`; // the message sheet (#648, spec-actions.js)
      const touch = await A.run(
        `${LAST} li.querySelector('.tools-toggle').click(); const m = ${SHEET}; [...(m?.querySelectorAll(':scope > button') ?? [])].find((b) => b.textContent.trim() === 'Reply')?.click();
      const r = { sheet: !!m, closed: !${SHEET}, replying: !$('reply-bar').hidden };
      $('chat-input').focus(); r.typing = getComputedStyle(document.querySelector('.tabs')).display === 'none' && getComputedStyle($('voice-bar')).display === 'none';
      $('chat-input').blur(); r.back = getComputedStyle(document.querySelector('.tabs')).display !== 'none'; $('reply-cancel').click(); return r`
      ).catch(asFail);
      check(
        "phone: a message's ⋯ opens its action sheet and Reply there works and closes it; typing hides the tabs and voice bar",
        touch.sheet && touch.closed && touch.replying && touch.typing && touch.back,
        JSON.stringify(touch)
      );
      // phones: the ⋯ stays hidden; a long press opens the sheet, a tap doesn't (real touch: spec-actions.js)
      const longPress = await A.run(
        `${LAST} const t = li.querySelector('.tools-toggle'), p = li.querySelector('p');
      const down = (type) => p.dispatchEvent(new PointerEvent(type, { pointerType: 'touch', bubbles: true }));
      const r = { touch: matchMedia('(hover: none)').matches, before: getComputedStyle(t).opacity };
      down('pointerdown'); await wait(100); down('pointerup'); await wait(600); r.tap = !!${SHEET};
      down('pointerdown'); await wait(650); down('pointerup'); r.open = !!${SHEET}; r.bar = li.classList.contains('tools-open');
      ${SHEET}?.hidePopover(); return r`
      ).catch(asFail);
      check(
        "phone: a long press on a message opens its action sheet (a tap doesn't), not the inline bar; its ⋯ stays hidden",
        longPress.touch && longPress.before === '0' && !longPress.tap && longPress.open && !longPress.bar,
        JSON.stringify(longPress)
      );
      // forward: B forwards the phone's message to #random and to ann's DM (each a copy made by the room, saying who wrote it); the phone saves one for later
      const fwdOk = await B.run(
        `${LAST} ${tool('Forward')}
      const pick = (label) => [...document.querySelectorAll('#forward-list button')].find((b) => b.textContent === label);
      const r = { open: $('forward-dialog').open, labels: [...document.querySelectorAll('#forward-list button')].map((b) => b.textContent).join(' ') };
      pick('#random').click(); r.closed = !$('forward-dialog').open;
      const annId = state.members.find((m) => m.name === 'ann').id; dmOf(annId); ${tool('Forward')} r.dm = !!pick('@ann'); pick('@ann').click(); return r`
      ).catch(asFail);
      await waitFor(A, `return state.history.random?.some((m) => m.fwd) && [...dms.values()].some((c) => c.msgs.some((m) => m.fwd))`);
      const fwdSeen = await A.run(
        `const f = state.history.random.find((m) => m.fwd), d = [...dms.values()].flatMap((c) => c.msgs).find((m) => m.fwd);
      return { text: f.text, by: f.name, fwd: f.fwd.name + ' ' + f.fwd.channel, line: fwdLine(f.fwd).textContent, dmText: d.text, dmBy: d.name, dmFwd: d.fwd.name }`
      ).catch(asFail);
      check(
        'Forward: the picker lists channels and open DMs; the room makes the copy (same text, the forwarder as sender) saying who wrote it and where; the DM goes the DM way',
        fwdOk.open &&
          fwdOk.closed &&
          fwdOk.dm &&
          /#random/.test(fwdOk.labels) &&
          fwdSeen.text === 'hello from a phone' &&
          fwdSeen.by === 'bob' &&
          fwdSeen.fwd === 'ann general' &&
          fwdSeen.line === 'Forwarded from ann in #general' &&
          fwdSeen.dmText === 'hello from a phone' &&
          fwdSeen.dmBy === 'bob' &&
          fwdSeen.dmFwd === 'ann',
        JSON.stringify([fwdOk, fwdSeen])
      );
      const kept = await A.run(
        `${LAST} const wait = (ms) => new Promise((r) => setTimeout(r, ms)), list = () => JSON.parse(localStorage.saved ?? '[]');
      ${tool('Save for later')}
      const r = { one: list().length, row: list()[0] && [list()[0].channel, list()[0].id === Number(li.dataset.id), list()[0].snippet, 'text' in list()[0]].join('|') };
      r.toggled = li.menu().some((x) => x.text === 'Remove from Saved');
      $('saved-btn').click(); r.panel = $('saved-dialog').open && $('saved-list').textContent.includes('hello from a phone');
      const pick = document.querySelector('.saved-remind'), mine = () => list().find((s) => s.id === Number(li.dataset.id));
      localStorage.saved = JSON.stringify([{ room: 'r', channel: 'general', id: 4242, ts: 1, name: 'x', snippet: 'a sync put me first' }, ...list()]); // rows are found by id, not position
      pick.value = '60'; pick.dispatchEvent(new Event('change'));
      const at = mine().remindAt; r.other = !list()[0].remindAt; r.in1h = at > Date.now() + 3500000 && at < Date.now() + 3700000; r.when = /Reminder/.test($('saved-list').textContent);
      // due: a notification (a stubbed one) once, then marked
      const real = window.Notification, shown = [];
      window.Notification = class { static permission = 'granted'; constructor(t, o) { shown.push(t + ' | ' + o.body); } close() {} };
      localStorage.saved = JSON.stringify(list().map((s) => (s === mine() || s.id === Number(li.dataset.id) ? { ...s, remindAt: Date.now() - 1000 } : s))); remindDue(); remindDue();
      window.Notification = real; r.shown = shown; r.inApp = /Reminder: ann: hello from a phone/.test($('messages').lastElementChild.textContent); r.done = mine().done === 1;
      $('saved-list').querySelectorAll('.saved-row .btn-ghost')[1].click(); r.removed = list().length === 1 && list()[0].id === 4242; $('saved-dialog').close();
      // the cap: 50 rows, a 51st is refused
      localStorage.saved = JSON.stringify(Array.from({ length: 50 }, (_, i) => ({ room: 'r', channel: 'general', id: i + 1000, ts: 1, name: 'x', snippet: 'y' })));
      ${tool('Save for later')} r.capped = list().length === 50 && /holds 50/.test($('messages').lastElementChild.textContent);
      delete localStorage.saved; return r`
      ).catch(asFail);
      check(
        'Save for later: a bookmark tool keeps a ref and a short snippet (no more) in localStorage.saved, the Saved panel lists it with a reminder (in 1 h), a due reminder is a notification once, remove, capped at 50',
        kept.one === 1 &&
          kept.row === 'general|true|hello from a phone|false' &&
          kept.toggled &&
          kept.panel &&
          kept.in1h &&
          kept.other &&
          kept.when &&
          kept.inApp &&
          kept.shown?.length === 1 &&
          /Reminder/.test(kept.shown[0]) &&
          kept.done &&
          kept.removed &&
          kept.capped,
        JSON.stringify(kept)
      );
      // Android: the keyboard shrinks the page (interactive-widget); Back hides it but keeps the focus
      await A.run(`$('chat-input').focus()`);
      await A.cdp('Emulation.setDeviceMetricsOverride', { width: 390, height: 450, deviceScaleFactor: 2, mobile: true });
      await sleep(300);
      const kbUp = await A.run(`return document.body.classList.contains('typing-open') && $('app').style.height === visualViewport.height + 'px'`); // iPhone: the app fits the visible area (chat.js fitKeyboard)
      await A.cdp('Emulation.setDeviceMetricsOverride', { width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
      await sleep(300);
      const kbDown = await A.run(`return { focused: document.activeElement === $('chat-input'), typing: document.body.classList.contains('typing-open'), height: $('app').style.height }`);
      check(
        'phone: the keyboard up fits the app to the visible height; going away (the page grows back) brings back the tabs and voice bar and the full height',
        kbUp && !kbDown.focused && !kbDown.typing && kbDown.height === '',
        JSON.stringify({ kbUp, kbDown })
      );
      const edited = await A.run(`${LAST} ${tool('Edit')} const box = li.querySelector('.edit-box'); box.value = 'hello from a phone, edited';
      box.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter' })); await wait(600);
      ${LAST.replace('const li', 'const li2')} ${PICK('li2', 'Pin')} await wait(600);
      return { text: li2?.querySelector('p').textContent, edited: !!li2?.querySelector('.edited'), editable: !!li2?.querySelector('[aria-label="Edit"]') }`);
      check('your own message: Edit (inline, Enter saves) shows "(edited)"', edited.text === 'hello from a phone, edited' && edited.edited && edited.editable, JSON.stringify(edited));
      const pins =
        await B.run(`${LAST} ${HOVER('li')} const r = { edited: li?.querySelector('p').textContent, pinned: !!li?.querySelector('.pinned-mark'), noEdit: !li?.querySelector('[aria-label="Edit"]') };
      $('pins-btn').click(); await wait(600); r.list = [...$('pins-list').querySelectorAll('.pin-item')].map((b) => b.textContent);
      $('pins-dialog').close();
      const reply = [...document.querySelectorAll('#messages li[data-id]')].at(-1); ${PICK('reply', 'Delete')} $('confirm-yes').click();
      await wait(600); r.gone = !document.querySelector('.reply-quote'); return r`);
      check(
        'B sees the edit and the pin; the pin list shows it; B deletes its own reply',
        pins.edited === 'hello from a phone, edited' &&
          pins.pinned &&
          pins.noEdit &&
          pins.list.length === 1 &&
          pins.list[0].startsWith('ann') &&
          pins.list[0].endsWith('hello from a phone, edited') &&
          pins.gone,
        JSON.stringify(pins)
      );
      // a channel's topic (/topic by the admin: the header shows it, as text) and a poll (/poll: a card with bars; B votes, the phone sees it)
      await A.run(`$('chat-input').value = '/topic Setlist <b>for</b> Saturday'; $('chat-form').requestSubmit();`);
      const topic = await waitFor(B, `const t = $('channel-topic'); return t.textContent.includes('Saturday') && { text: t.textContent, bold: !!t.querySelector('b'), title: t.title }`);
      check('a channel topic shows in the header of everyone, as text', topic?.text === 'Setlist <b>for</b> Saturday' && !topic.bold && topic.title === topic.text, JSON.stringify(topic));
      await A.run(`$('chat-input').value = '/poll 2h Which song? | Creep | <i>Wonderwall</i>'; $('chat-form').requestSubmit();`);
      await waitFor(B, `return !!document.querySelector('#messages .poll')`);
      await B.run(`document.querySelectorAll('#messages .poll .poll-opt')[1].click()`);
      const poll = await waitFor(
        A,
        `const p = document.querySelector('#messages .poll'); const o = p?.querySelectorAll('.poll-opt'); return o?.[1].querySelector('.poll-bar').style.width === '100%' && { q: p.querySelector('.poll-q').textContent, opt: o[1].textContent, who: o[1].title, foot: p.querySelector('.poll-foot').textContent, italic: !!p.querySelector('i'), text: [...document.querySelectorAll('#messages li')].at(-1).querySelector(':scope > p')?.textContent ?? null }`
      );
      check(
        'a poll is a card with a bar per option; a vote from another member shows with who (text, not HTML), and the message text is hidden',
        poll?.q === 'Which song?' && poll.opt === '<i>Wonderwall</i>1' && poll.who === 'bob' && /^1 vote · closes /.test(poll.foot) && !poll.italic && poll.text === null,
        JSON.stringify(poll)
      );
      {
        // /babytalk (#683): a member is refused; the admin turns it on: a chip, everyone's picture a baby (the same one for
        // the same person on both tabs), B's message converted for both, chocolate milk as baby talk that still fires (#718),
        // another effect's phrase as typed; on again reshuffles the babies (#718); off brings it all back. The fanfare (#726):
        // turning it on or off live plays a banner, its cue and the avatars' ripple on every tab; on again and a join don't;
        // reduced motion gets a still banner, gone after 2 s
        const babySay = (t, text) => t.run(`$('chat-input').value = ${JSON.stringify(text)}; $('chat-form').requestSubmit();`);
        await babySay(B, '/babytalk');
        const refused = await waitFor(B, `return [...document.querySelectorAll('#messages li.notice')].some((li) => li.textContent === 'Only room admins can do that.')`);
        for (const t of [A, B]) await t.run(`window.__cues = []; window.__cueNow = playCue; playCue = (k) => __cues.push(k)`); // never a real sound
        await babySay(A, '/babytalk');
        const fanOn = await waitFor(
          B,
          `const p = document.querySelector('.baby-party'); return p && document.querySelector('.avatar.baby-pop') && { text: p.querySelector('.baby-banner').textContent, rattles: p.querySelectorAll('.baby-rattle').length, rain: p.querySelectorAll(':scope > i').length, through: getComputedStyle(p).pointerEvents, anim: getComputedStyle(p.querySelector('.baby-banner')).animationName, cues: __cues.join() }`
        );
        const babies = `const avs = [...document.querySelectorAll('.member-group li .avatar')]; return { chip: !$('babytalk-chip').hidden, on: document.body.classList.contains('babytalk'),
        svg: avs.length > 0 && avs.every((a) => getComputedStyle(a).backgroundImage.includes('data:image/svg')), who: Object.fromEntries(avs.map((a) => [a.closest('li')?.querySelector('.member-name')?.textContent, a.style.getPropertyValue('--baby')])) }`;
        const onB = await waitFor(B, `const r = (() => { ${babies} })(); return r.chip && r.svg && r`);
        const onA = (await waitFor(A, `const r = (() => { ${babies} })(); return r.chip && r.svg && r`)) ?? (await A.run(babies)); // its own ripple (up to 1.5 s) may end after B's
        for (const t of [A, B]) await t.run(`window.__cues = []`);
        await babySay(B, 'hello, I really want chocolate milk');
        const chocoA = await waitFor(A, `return !!document.querySelector('.choco') && __cues.join()`); // the effect fires under baby talk
        await waitFor(A, `return [...document.querySelectorAll('#messages li')].at(-1).textContent.includes('choccy miwkies')`);
        await shot(B, 'web-6g-babytalk.png'); // before the surprise below: it stays out of public pictures
        await babySay(B, 'beths so gay');
        const babyA = await waitFor(
          A,
          `const ps = [...document.querySelectorAll('#messages li')].slice(-2); return ps[1]?.textContent.includes('beths so gay') && { texts: ps.map((li) => li.querySelector(':scope > p')?.textContent), party: ps[1].classList.contains('beth') }`
        );
        const babyB = await B.run(`return [...document.querySelectorAll('#messages li')].at(-2).querySelector(':scope > p')?.textContent`);
        await babySay(A, '/babytalk on'); // on again: a new seed, new babies, the same on both tabs
        const againB = await waitFor(B, `const r = (() => { ${babies} })(); return JSON.stringify(r.who) !== ${JSON.stringify(JSON.stringify(onB.who))} && r`);
        const againA = await waitFor(A, `const r = (() => { ${babies} })(); return JSON.stringify(r.who) === ${JSON.stringify(JSON.stringify(againB?.who))} && r`);
        const onAgain = await B.run(`return __cues.filter((k) => k.startsWith('baby')).length`); // on again is no change: no fanfare
        // joining while it's on shows just the chip: no fanfare
        const babyCh = await B.run(`return state.channel`);
        const joined = await afterReload(B, 'location.reload()', `return state.joined && state.babytalk && !$('babytalk-chip').hidden && { party: !!document.querySelector('.baby-party') }`);
        await sleep(300);
        if (joined) joined.later = !!(await B.run(`return document.querySelector('.baby-party')`));
        await B.run(`showChannel(${JSON.stringify(babyCh)}); window.__cues = []; window.__cueNow = playCue; playCue = (k) => __cues.push(k)`);
        await A.cdp('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-reduced-motion', value: 'reduce' }] });
        await A.run(`window.__cues = []`);
        await babySay(A, '/babytalk off');
        const fanOff = await waitFor(
          B,
          `const p = document.querySelector('.baby-party'); return p?.textContent.includes('grown up') && { paci: !!p.querySelector('.baby-paci'), rain: p.querySelectorAll(':scope > i').length, cues: __cues.join() }`
        );
        const stillOff = await waitFor(
          A,
          `const p = document.querySelector('.baby-party'); return p && { anim: getComputedStyle(p.querySelector('.baby-banner')).animationName, paci: !!p.querySelector('.baby-paci'), cues: __cues.join() }`
        );
        await sleep(2300);
        const stillGone = await A.run(`return !document.querySelector('.baby-party')`);
        await A.cdp('Emulation.setEmulatedMedia', { features: [] });
        const offB = await waitFor(B, `const r = (() => { ${babies} })(); return !r.chip && !r.on && !r.svg && r`);
        await babySay(B, 'really');
        for (const t of [A, B]) await t.run(`playCue = __cueNow`);
        const plainText = await waitFor(A, `const p = [...document.querySelectorAll('#messages li')].at(-1).querySelector(':scope > p')?.textContent; return p === 'really' && p`);
        check(
          '/babytalk: refused for a member; the admin turns it on: a chip and babies for everyone (the same on both tabs), messages converted for both, effect phrases as typed; off: all back',
          refused &&
            onB?.on &&
            onA.chip &&
            onA.svg &&
            Object.keys(onA.who).length >= 2 &&
            JSON.stringify(onA.who) === JSON.stringify(onB.who) &&
            babyA?.texts[0] === 'hewwo, I weawwy want choccy miwkies uwu goo goo ga ga' &&
            !!againB &&
            !!againA &&
            babyB === babyA.texts[0] &&
            babyA.texts[1] === 'beths so gay' &&
            babyA.party &&
            chocoA === 'choco' &&
            !!offB &&
            plainText === 'really',
          JSON.stringify({ refused, onA, onB, babyA, babyB, chocoA, againA, againB, offB, plainText })
        );
        check(
          '/babytalk fanfare: on plays a banner with rattles, a rain, its cue and the avatars ripple, click-through; on again and a join do not; off plays the off banner with a pacifier; reduced motion: a still banner, gone after 2 s',
          fanOn?.text.includes('BABY TAWK ACTIVATED') &&
            fanOn.rattles === 2 &&
            fanOn.rain > 0 &&
            fanOn.through === 'none' &&
            fanOn.anim === 'baby-bounce' &&
            fanOn.cues === 'babyOn' &&
            onAgain === 0 &&
            joined?.party === false &&
            joined.later === false &&
            fanOff?.paci &&
            fanOff.rain === 0 &&
            fanOff.cues === 'babyOff' &&
            stillOff?.anim === 'none' &&
            !stillOff.paci &&
            stillOff.cues === 'babyOff' &&
            stillGone,
          JSON.stringify({ fanOn, onAgain, joined, fanOff, stillOff, stillGone })
        );
      }
      {
        // chocolate milk (#684): a live message brings the glass and the cue once, then the splatter (#718); a second within
        // 10 s doesn't; history (the channel drawn again) doesn't; reduced motion gets a still glass and still splats, gone
        // after 2 s; a message setting off two effects plays both at once, layered (#718)
        const chocoSay = (text) => A.run(`$('chat-input').value = ${JSON.stringify(text)}; $('chat-form').requestSubmit();`);
        await waitFor(B, `return !document.querySelector('.beth-party')`, 5000); // the party above is over
        await B.run(`chocoAt = 0; document.querySelectorAll('.choco').forEach((g) => g.remove()); window.__cues = []; window.__cueNow = playCue; playCue = (k) => __cues.push(k)`);
        await chocoSay('who wants Chocolate  Milk?');
        const live = await waitFor(
          B,
          `const g = document.querySelector('.choco'); return g && { cues: __cues.join(), anim: getComputedStyle(g).animationName, milk: !!g.querySelector('svg .choco-milk') }`
        );
        const splat = await waitFor(
          B,
          `const s = document.querySelector('.choco-splat'); return s && { bits: s.querySelectorAll('i').length, drips: s.querySelectorAll('i.drip').length, through: getComputedStyle(s).pointerEvents, anim: getComputedStyle(s.querySelector('i')).animationName }`,
          5000
        );
        await sleep(300); // mid-splat
        // the surprise's messages stay out of pictures (as the shots further down do)
        await B.run(`for (const x of document.querySelectorAll('#messages li[data-id]')) if (/beth/i.test(x.querySelector('p')?.textContent)) x.hidden = x.dataset.shotHidden = true;`);
        await shot(B, 'web-6h-chocolate-milk.png');
        await B.run(`for (const x of document.querySelectorAll('#messages li[data-shot-hidden]')) { x.hidden = false; delete x.dataset.shotHidden; }`);
        await chocoSay('more choco milk');
        await waitFor(B, `return [...document.querySelectorAll('#messages li')].at(-1).textContent.includes('more choco milk')`);
        const gone = await waitFor(B, `return !document.querySelector('.choco')`, 4000);
        await B.run(`showChannel('random'); showChannel('general')`);
        const again = await B.run(`return !document.querySelector('.choco') && __cues.join()`);
        await B.cdp('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-reduced-motion', value: 'reduce' }] });
        await B.run(`chocoAt = 0; document.querySelectorAll('.choco-splat').forEach((s) => s.remove())`); // the first one's splatter lasts 5.4 s: on a slow runner it's still there
        await chocoSay('chocolate-milk time');
        const still = await waitFor(
          B,
          `const g = document.querySelector('.choco'), s = [...document.querySelectorAll('.choco-splat')].at(-1); return g && s && { anim: getComputedStyle(g).animationName, milk: getComputedStyle(g.querySelector('.choco-milk')).animationName, splats: s.querySelectorAll('i').length, splat: getComputedStyle(s.querySelector('i')).animationName }`
        );
        await sleep(2300);
        const stillGone = await waitFor(B, `return !document.querySelector('.choco, .choco-splat') && __cues.join()`, 4000);
        await B.cdp('Emulation.setEmulatedMedia', { features: [] });
        // two effects in one message: both overlays at once, the glass over the rainbow party, and both cues
        await B.run(`chocoAt = 0; bethAt = 0; window.__cues = []`);
        await chocoSay('beths so gay, chocolate milk for everyone');
        const both = await waitFor(
          B,
          `const p = document.querySelector('.beth-party'), g = document.querySelector('.choco'); return p && g && { cues: __cues.join(), over: +getComputedStyle(g).zIndex > +getComputedStyle(p).zIndex }`
        );
        await B.run(`for (const x of document.querySelectorAll('#messages li[data-id]')) if (/beth/i.test(x.querySelector('p')?.textContent)) x.hidden = x.dataset.shotHidden = true;`); // out of later pictures
        // #735: an effect still in its 10 s window never blocks another in the same message; two fanfares at once play one
        // after the other (a stub records when each starts), else they sound as one
        await waitFor(B, `return !document.querySelector('.choco')`, 5000);
        await B.run(`chocoAt = 0; window.__cues = []`);
        await chocoSay('beths gay, more chocolate milk');
        const blocked = await waitFor(B, `return document.querySelector('.choco') && __cues.join()`);
        const gap = await B.run(`const real = fanfare, at = []; fanfare = (c, t) => at.push(t); __cueNow('beth'); __cueNow('choco'); fanfare = real; return at[1] - at[0]`);
        await B.run(`playCue = __cueNow`);
        check('chat effects (#735): one in its 10 s window never blocks the other; two fanfares at once play in turn', blocked === 'choco' && gap >= 1.2, JSON.stringify({ blocked, gap }));
        check(
          'chocolate milk: a live message brings the glass and its cue once, then a splatter; a second within 10 s and history do not; reduced motion: a still glass and still splats for 2 s; a message with two effects plays both, layered',
          live?.cues === 'choco' &&
            live.anim === 'choco-rise' &&
            live.milk &&
            splat?.bits > 6 &&
            splat.drips > 0 &&
            splat.through === 'none' &&
            splat.anim === 'choco-splat' &&
            !!gone &&
            again === 'choco' &&
            still?.anim === 'none' &&
            still.milk === 'none' &&
            still.splats > 0 &&
            still.splats <= 6 &&
            still.splat === 'none' &&
            stillGone === 'choco,choco' &&
            both?.cues === 'beth,choco' &&
            both.over,
          JSON.stringify({ live, splat, gone, again, still, stillGone, both })
        );
      }
      {
        // magic words (#721): a live word fires its overlay and its sound; bob (a member) has no Room settings and never
        // gets the list; ann (admin) sees it there and switches rain off, and then it doesn't fire; ann adds a custom word
        // (a style tile, an emoji from the picker, a sound) and bob's message sets it off; reduced motion gets still bits
        const say = (t, text) => t.run(`$('chat-input').value = ${JSON.stringify(text)}; $('chat-form').requestSubmit();`);
        const rows = `[...document.querySelectorAll('#set-magic .mw-row')]`;
        await waitFor(B, `return !document.querySelector('.beth-party, .choco, .choco-splat')`, 6000); // the effects above are over
        await B.run(`magicAt.clear(); window.__cues = []; window.__cueNow = playCue; playCue = (k) => __cues.push(k)`);
        await say(A, 'what a RAINY day');
        const rain = await waitFor(
          B,
          `const l = document.querySelector('.mw-rain'); return l && { drops: l.querySelectorAll('i.drop').length, wash: !!document.querySelector('.mw-wash[data-tone="grey"]'), anim: getComputedStyle(l.querySelector('i')).animationName, through: getComputedStyle(l).pointerEvents, cues: __cues.join() }`
        );
        await sleep(600);
        await shot(B, 'web-6i-magic-rain.png');
        if (SHOTS)
          for (const [text, sel, name] of [
            ['happy birthday bob!', '.mw-pop', 'birthday'],
            ['disco time', '.mw-lights', 'disco'],
            ['gg', '.mw-stamp', 'gg'],
            ['snow day', '.mw-settle', 'snow']
          ]) {
            await say(A, text);
            await waitFor(B, `return !!document.querySelector('${sel}')`);
            await sleep(1200);
            await shot(B, `web-6i-magic-${name}.png`);
          }
        const member = await B.run(`return { gear: $('settings-btn').hidden, magic: state.magic }`);
        await waitFor(A, `return !document.querySelector('.mw, .beth-party')`, 8000);
        await A.run(`$('settings-btn').click()`);
        const list = await waitFor(A, `const r = ${rows}; return r.length > 20 && { rows: r.length, rain: r.find((x) => x.textContent.includes('rainy')).querySelector('[role="switch"]').checked }`);
        await A.run(`$('set-magic').closest('section').scrollIntoView()`);
        await shot(A, 'web-6i-magic-settings.png');
        await A.run(`${rows}.find((x) => x.textContent.includes('rainy')).querySelector('[role="switch"]').click()`);
        const off = await waitFor(A, `return state.magic?.off.includes('rain') && ${rows}.find((x) => x.textContent.includes('rainy')).classList.contains('off')`);
        await waitFor(B, `return !document.querySelector('.mw')`, 8000);
        await B.run(`magicAt.clear(); __cues = []`);
        await say(A, 'rainy again');
        await waitFor(B, `return [...document.querySelectorAll('#messages li')].at(-1).textContent.includes('rainy again')`);
        await sleep(300);
        const quiet = await B.run(`return !document.querySelector('.mw') && !__cues.length`);
        // a custom word: + Add magic word, a word, the Burst tile, 🐒 from the emoji picker
        const tiles = await A.run(
          `document.querySelector('.mw-add').click(); const f = $('magic-fields'); f.querySelector('input[type="text"]').value = 'Purple Monkey'; f.querySelector('input[value="burst"]').click(); f.querySelector('.ui-picker').value = 'pop'; f.querySelector('.mw-pick').click(); return f.querySelectorAll('.mw-style .mw-mini').length`
        );
        await waitFor(A, `return !!document.querySelector('.emoji-pick')`);
        await A.run(
          `$('emoji-search').value = 'monkey'; $('emoji-search').dispatchEvent(new Event('input')); $('emoji-search').dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }))`
        );
        const chosen = await waitFor(A, `const c = [...document.querySelectorAll('#magic-fields .mw-chip')].map((x) => x.textContent); return c.length && !$('emoji-dialog').open && c.join()`);
        await shot(A, 'web-6i-magic-add.png');
        await A.run(`$('magic-form').requestSubmit()`);
        const saved = await waitFor(A, `return !$('magic-dialog').open && state.magic?.custom[0]?.word === 'purple monkey' && ${rows}.length`);
        await say(B, 'a PURPLE monkey, wow');
        const custom = await waitFor(B, `const l = document.querySelector('.mw-burst'); return l && { emoji: l.querySelector('i').textContent, cues: __cues.join(), magic: state.magic }`);
        await sleep(400);
        await shot(B, 'web-6i-magic-custom.png');
        await waitFor(B, `return !document.querySelector('.mw')`, 8000);
        await B.cdp('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-reduced-motion', value: 'reduce' }] });
        await B.run(`magicAt.clear()`);
        await say(A, 'pizza?');
        const still = await waitFor(
          B,
          `const l = document.querySelector('.mw-rain'); return l && { still: l.matches('.still.scatter'), bits: l.querySelectorAll('i').length, anim: getComputedStyle(l.querySelector('i')).animationName }`
        );
        await B.cdp('Emulation.setEmulatedMedia', { features: [] });
        await B.run(`playCue = __cueNow`);
        await A.run(`admin('magic', { op: 'remove', word: 'purple monkey' }); admin('magic', { op: 'all', on: true }); $('settings-dialog').close()`);
        check(
          'magic words: a live word fires its overlay and sound; a member has no Room settings and never gets the list; an admin switches one off there and it stops; a custom word (style tile, picked emoji) fires from a member; reduced motion: still bits',
          rain?.drops > 20 &&
            rain.wash &&
            rain.anim === 'mw-drop' &&
            rain.through === 'none' &&
            rain.cues === 'mw-rain' &&
            member.gear === true &&
            member.magic === null &&
            list?.rain === true &&
            !!off &&
            quiet === true &&
            tiles === 8 &&
            chosen === '🐒' &&
            saved > 20 &&
            custom?.emoji === '🐒' &&
            custom.cues === 'mw-pop' &&
            custom.magic === null &&
            still?.still &&
            still.bits > 0 &&
            still.bits <= 12 &&
            still.anim === 'mw-still',
          JSON.stringify({ rain, member, list, off, quiet, tiles, chosen, saved, custom, still })
        );
      }
      // emoji: the smiley's picker (loaded on first open, a search, Enter picks the first), any emoji as a reaction, :name: suggestions
      const picker = await B.run(
        `const wait = (f, end = Date.now() + 5000) => new Promise((r) => { const go = () => (f() || Date.now() > end ? r() : setTimeout(go, 50)); go(); });
      const t = $('chat-input'); t.value = 'hot  now'; t.focus(); t.setSelectionRange(4, 4); $('emoji-btn').click(); // typing, then the smiley
      const r = { open: $('emoji-dialog').open, before: typeof EMOJI }; await wait(() => document.querySelector('.emoji-pick'));
      r.count = document.querySelectorAll('.emoji-pick').length; $('emoji-search').value = 'fire'; $('emoji-search').dispatchEvent(new Event('input'));
      r.shown = [...document.querySelectorAll('.emoji-pick:not([hidden])')].map((b) => b.textContent).join('');
      $('emoji-search').dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true })); r.closed = !$('emoji-dialog').open; r.box = t.value;
      ${LAST} ${tool('Add reaction')} r.again = $('emoji-dialog').open && !$('emoji-search').value && !document.querySelector('.emoji-pick[hidden]');
      [...document.querySelectorAll('.emoji-pick')].find((b) => b.getAttribute('aria-label') === 'guitar').click();
      t.value = 'so funny :jo'; t.dispatchEvent(new Event('input')); await wait(() => !$('suggest').hidden);
      r.suggest = [...$('suggest').children].map((li) => li.textContent);
      t.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true })); r.chose = t.value; t.value = ''; t.dispatchEvent(new Event('input')); return r`
      ).catch(asFail);
      const guitar = await waitFor(A, `${LAST} return [...li.querySelectorAll('.reaction')].find((c) => c.textContent.startsWith('🎸'))?.textContent`);
      check(
        'emoji: the smiley loads the list once and opens a picker; a search and Enter put 🔥 at the cursor; Add reaction reacts with any emoji (🎸); ":jo" suggests 😂 and Enter puts it in',
        picker.open &&
          picker.before === 'undefined' &&
          picker.count > 1500 &&
          picker.shown.includes('🔥') &&
          !picker.shown.includes('😀') &&
          picker.closed &&
          picker.box === 'hot 🔥 now' &&
          picker.again &&
          guitar === '🎸 1' &&
          picker.suggest.some((s) => s.startsWith('😂')) &&
          /^so funny \p{RGI_Emoji} $/v.test(picker.chose),
        JSON.stringify({ picker, guitar })
      );
      // a room emoji: ann (the room's maker, an admin) adds a picture in Room settings; bob sees :red_blob: as it, picks it, reacts with it
      const added = await A.run(
        `const wait = (f, end = Date.now() + 5000) => new Promise((r) => { const go = () => (f() || Date.now() > end ? r() : setTimeout(go, 50)); go(); });
      const c = Object.assign(document.createElement('canvas'), { width: 200, height: 100 }), g = c.getContext('2d'); g.fillStyle = 'red'; g.fillRect(0, 0, 200, 100);
      const dt = new DataTransfer(); dt.items.add(new File([await new Promise((r) => c.toBlob(r, 'image/png'))], 'blob.png', { type: 'image/png' }));
      $('settings-btn').click(); $('set-emoji-file').files = dt.files; $('set-emoji-name').value = ':Red_Blob:'; $('set-emoji-form').requestSubmit();
      await wait(() => state.emoji?.length); await wait(() => $('set-emoji').textContent.includes(':red_blob:'));
      const r = { names: state.emoji.map((e) => e.name), pic: state.emoji[0]?.pic.slice(0, 22), size: state.emoji[0]?.pic.length, row: $('set-emoji').textContent, img: !!$('set-emoji').querySelector('img.emoji') };
      $('settings-dialog').close(); $('chat-input').value = 'look :red_blob: here'; $('chat-form').requestSubmit(); return r`
      ).catch(asFail);
      const roomEmoji = await B.run(
        `const wait = (f, end = Date.now() + 5000) => new Promise((r) => { const go = () => (f() || Date.now() > end ? r() : setTimeout(go, 50)); go(); });
      await wait(() => [...document.querySelectorAll('#messages li[data-id]')].some((x) => x.textContent.includes('look')));
      const li = [...document.querySelectorAll('#messages li[data-id]')].find((x) => x.textContent.includes('look')), img = li.querySelector('p img.emoji');
      const r = { alt: img?.alt, src: img?.src.slice(0, 22), text: li.querySelector('p').textContent };
      ${HOVER('li')} li.querySelector('.msg-tools [aria-label="Add reaction"]').click(); await wait(() => document.querySelector('#emoji-room .emoji-pick'));
      r.first = $('emoji-grid').querySelector('.emoji-group')?.textContent; document.querySelector('#emoji-room .emoji-pick[aria-label="red_blob"]')?.click();
      await wait(() => li.isConnected ? li.querySelector('.reaction') : document.querySelector('#messages .reaction img.emoji'));
      const chip = [...document.querySelectorAll('#messages li[data-id]')].find((x) => x.textContent.includes('look'))?.querySelector('.reaction');
      r.chip = chip && { img: chip.querySelector('img.emoji')?.alt, text: chip.textContent };
      const t = $('chat-input'); t.value = 'hey :red'; t.dispatchEvent(new Event('input')); await wait(() => !$('suggest').hidden);
      r.suggest = { help: $('suggest').querySelector('span')?.textContent, img: !!$('suggest').querySelector('img.emoji') }; t.value = ''; t.dispatchEvent(new Event('input')); return r`
      ).catch(asFail);
      check(
        'room emoji: an admin adds one in Room settings (a PNG ≤ 8 KB, the name lowercased); friends see :red_blob: as its picture, find it first in the picker, react with it and get it suggested',
        added.names?.[0] === 'red_blob' &&
          added.pic === 'data:image/png;base64,' &&
          added.size <= 8192 &&
          added.row.includes(':red_blob:') &&
          added.img &&
          roomEmoji.alt === ':red_blob:' &&
          roomEmoji.src === 'data:image/png;base64,' &&
          roomEmoji.text === 'look  here' &&
          roomEmoji.first === 'This room' &&
          roomEmoji.chip?.img === ':red_blob:' &&
          roomEmoji.chip.text === ' 1' &&
          roomEmoji.suggest.help === ':red_blob:' &&
          roomEmoji.suggest.img,
        JSON.stringify({ added, roomEmoji })
      );
      if (SHOTS) {
        // the chat at a computer's size, with a message's tools (a real hover) and someone typing
        await A.run(`$('chat-input').value = 'x'; $('chat-input').dispatchEvent(new Event('input')); $('chat-input').value = ''; typingSent = 0`);
        await waitFor(B, `return !!$('typing').textContent`);
        // the easter egg's test messages stay out of the pictures (the README uses this one)
        const at =
          await B.run(`for (const x of document.querySelectorAll('#messages li[data-id]')) if (/beth|purple monkey/i.test(x.querySelector('p')?.textContent)) x.hidden = x.dataset.shotHidden = true;
        const li = [...document.querySelectorAll('#messages li[data-id]')].find((x) => x.textContent.includes('hello from a phone'));
        li.scrollIntoView({ block: 'center' }); const b = li.getBoundingClientRect(); return { x: b.left + 300, y: b.top + 16 }`);
        await B.cdp('Input.dispatchMouseEvent', { type: 'mouseMoved', x: at.x, y: at.y });
        await sleep(400);
        await shot(B, 'web-0b-chat-computer.png');
        await B.run(`for (const x of document.querySelectorAll('#messages li[data-shot-hidden]')) { x.hidden = false; delete x.dataset.shotHidden; }`);
        await B.cdp('Input.dispatchMouseEvent', { type: 'mouseMoved', x: 1, y: 1 });
        // the right-click menus (#659), dark and light. A track's can't open in the web app (its songs are view-only): its items as menu.js trackItems makes them
        const ANN = `[...document.querySelectorAll('.members li[data-id]')].find((li) => li.textContent.includes('ann')).querySelector('.row-btn')`,
          annId = `state.members.find((m) => m.name === 'ann').id`;
        const MENUS = [
          ['person', ANN, `personItems(${annId})`],
          ['voice-member', ANN, `personItems(${annId}, true)`],
          ['voice-channel', `$('voice-channel')`, `voiceChannelItems(state.voiceChannels[0])`],
          ['text-channel', `$('channels').querySelector('.channel')`, `channelItems(state.channels[0])`],
          ['room', `document.querySelector('#rail-rooms [aria-current="true"]')`, `roomItems(roomId(state.address))`],
          ['message', `[...document.querySelectorAll('#messages li[data-id]')].reverse().find((x) => x.sender?.name === 'bob' && x.menu)`, `a.menu()`],
          ['song', `$('add-jam')`, `(jam.list.push({ id: 'shot', name: 'Demo', by: 'bob' }), songItems('shot'))`],
          [
            'track',
            `$('add-jam')`,
            `[{ text: 'Rename', icon: 'pencil', act() {} }, { text: 'Color…', icon: 'palette', act() {} }, '-', { text: 'Delete track', icon: 'trash-2', danger: true, act() {} }]`
          ]
        ];
        for (const [name, anchor, items] of MENUS)
          for (const theme of ['dark', 'light']) {
            await B.run(`document.documentElement.dataset.theme = document.documentElement.dataset.scheme = '${theme}'; const a = ${anchor}; a.scrollIntoView({ block: 'nearest' }); const r = a.getBoundingClientRect();
            openMenu(a, ${items}, { x: r.left + 24, y: r.top + r.height / 2 })`);
            await shot(B, `web-menu-${name}-${theme}.png`);
            await B.run(`document.querySelector('.jam-menu[role="menu"]').hidePopover(); jam.list = jam.list.filter((x) => x.id !== 'shot')`);
          }
        await B.run('applyTheme()');
      }
      check('the reply is gone for the phone too', await A.run(`return !document.querySelector('.reply-quote') && !$('messages').textContent.includes('same here')`));
      // Room settings on the phone: ann made the room, so she's its admin; the gear is on the People tab (no header on Chat)
      const setA = await A.run(`const r = {};
      const tab = (t) => document.querySelector('.tabs [data-tab="' + t + '"]').click();
      r.closed = !$('settings-btn').checkVisibility({ visibilityProperty: true }); $('menu-btn').click(); await wait(400); r.drawer = $('settings-btn').checkVisibility({ visibilityProperty: true });
      $('settings-btn').click(); const box = $('settings-dialog').getBoundingClientRect(); r.fits = box.left >= 0 && box.right <= 390;
      $('set-password').value = 'pw2'; $('set-password2').value = 'pw3'; $('set-password-form').requestSubmit(); r.mismatch = $('settings-status').textContent;
      $('set-password2').value = 'pw2'; $('set-password-form').requestSubmit(); await until(() => /Password changed/.test($('settings-status').textContent), 10000);
      r.status = $('settings-status').textContent; r.saved = savedRoom('webtest')?.password; r.cleared = !$('set-password').value; r.toast = $('acct-toast').matches(':popover-open') && $('acct-toast').textContent;
      $('set-password').value = $('set-password2').value = 'pw'; $('set-password-form').requestSubmit();
      await until(() => savedRoom('webtest')?.password === 'pw', 10000); r.back = savedRoom('webtest')?.password; $('set-unban').click(); /* saved once the room accepts it */ await until(() => /banned can join/.test($('settings-status').textContent), 10000); r.unban = $('settings-status').textContent;
      $('settings-dialog').close(); tab('chat'); return r`);
      check(
        'phone room settings: gear by the room name in the drawer, fits, password changed (confirm field) and saved with a Saved toast (#627), unban, replies shown',
        setA.closed &&
          setA.drawer &&
          setA.fits &&
          /match/.test(setA.mismatch) &&
          /Password changed/.test(setA.status) &&
          setA.saved === 'pw2' &&
          setA.toast === 'Password saved' &&
          setA.cleared &&
          setA.back === 'pw' &&
          /banned can join/.test(setA.unban),
        JSON.stringify(setA)
      );
      check('a member who is not admin sees no gear', await B.run(`return $('settings-btn').hidden`));
      // Room settings on the phone (sections as cards), and its × closes it
      await A.run(`$('settings-btn').click()`);
      await shot(A, 'web-11-room-settings-phone.png');
      check('Room settings: its × closes it', await A.run(`$('settings-close').click(); return !$('settings-dialog').open`));

      // a file: B (a computer) drops one in chat; the phone downloads it straight from B, byte for byte. Peer to peer, as
      // in a self-hosted room (no welcome.fileMax) until the Drive check below; files stored in the room: the end of this group
      const FILE_BYTES = 300 * 1024 + 7; // not a whole number of 16 KiB pieces
      await B.run(`window.fileMax = state.fileMax; state.fileMax = undefined; const bytes = new Uint8Array(${FILE_BYTES}).map((_, i) => (i * 31 + 7) & 255);
      const dt = new DataTransfer(); dt.items.add(new File([bytes], 'demo take.wav', { type: 'audio/wav' }));
      $('file-input').files = dt.files; $('file-input').dispatchEvent(new Event('change'))`);
      await sleep(700);
      const offer = await A.run(`const li = [...document.querySelectorAll('#messages li')].pop();
      // Chrome now and then refuses a download connection's own offer: the first one (data channel only, not a call's) is refused here, the retry must carry it
      const sld = RTCPeerConnection.prototype.setLocalDescription; window.refused = false; RTCPeerConnection.prototype.setLocalDescription = function (...a) { if (window.refused || this.getTransceivers().length) return sld.apply(this, a); window.refused = true; RTCPeerConnection.prototype.setLocalDescription = sld; return Promise.reject(new DOMException('Fingerprint provided but no identity available.', 'OperationError')); };
      window.saved = null; const mk = URL.createObjectURL; URL.createObjectURL = (x) => { window.blob = x; return mk(x); }; HTMLAnchorElement.prototype.click = function () { window.saved = { href: this.href, name: this.download }; };
      li.querySelector('.file-get')?.click(); const card = li.querySelector('.file-card'); window.fileStatus = card?.querySelector('.file-status'); // kept: a redraw draws the row again, its status line empty
      return { name: card?.querySelector('.file-name').textContent, size: card?.querySelector('.file-size').textContent, label: li.querySelector('.file-get')?.getAttribute('aria-label'), text: !!li.querySelector('p') }`);
      let saved = null;
      for (let i = 0; i < 30 && !saved; i++) {
        await sleep(300);
        saved = await A.run('return window.saved');
      }
      const same =
        saved &&
        (await A.run(`const b = new Uint8Array(await window.blob.arrayBuffer()); // (the CSP blocks fetching blob: links)
      return b.length === ${FILE_BYTES} && b.every((v, i) => v === ((i * 31 + 7) & 255))`));
      const ownCard = await B.run(
        `const card = [...document.querySelectorAll('#messages .file-card')].pop(); return { get: !!card?.querySelector('.file-get'), status: card?.querySelector('.file-status').textContent }`
      );
      const status = await A.run('return window.fileStatus?.textContent');
      await shot(B, 'web-2c-file-peer-to-peer.png'); // as before #642: no chip off the room server
      const refused = await A.run('return window.refused');
      check(
        'a file shared in chat is a card (name, size, Download; yours says it stays available) and downloads straight from the sender, byte for byte',
        offer.name === 'demo take.wav' &&
          offer.size === '308 KB' &&
          offer.label === 'Download demo take.wav' &&
          !offer.text &&
          !ownCard.get &&
          /^Stays available/.test(ownCard.status) &&
          status === 'Downloaded' &&
          saved?.name === 'demo take.wav' &&
          same &&
          refused,
        JSON.stringify({ offer, ownCard, status, saved: saved?.name, same, refused })
      );
      // a video: B records a short one from a canvas and shares it; its own card plays it at once, the phone's Play downloads it
      // into a Blob and plays it in the card (first frame shown)
      await B.run(`const c = Object.assign(document.createElement('canvas'), { width: 64, height: 48 }); const g = c.getContext('2d');
      const type = MediaRecorder.isTypeSupported('video/mp4') ? 'video/mp4' : 'video/webm'; const rec = new MediaRecorder(c.captureStream(30), { mimeType: type }); const parts = [];
      rec.ondataavailable = (e) => parts.push(e.data); rec.start(); let i = 0; const t = setInterval(() => { g.fillStyle = i++ % 2 ? '#f00' : '#00f'; g.fillRect(0, 0, 64, 48); }, 30);
      await new Promise((r) => setTimeout(r, 800)); const done = new Promise((r) => { rec.onstop = r; }); rec.stop(); await done; clearInterval(t);
      const dt = new DataTransfer(); dt.items.add(new File(parts, 'strum.mp4', { type: 'video/mp4' })); $('file-input').files = dt.files; $('file-input').dispatchEvent(new Event('change'))`);
      // the row found again each time: a redraw (a reaction, the New line) replaces it, and a kept row never gets the video
      const vid = await A.run(`const li = () => [...document.querySelectorAll('#messages li')].find((x) => x.querySelector('.file-name')?.textContent === 'strum.mp4');
      await until(() => li()?.querySelector('.file-play'), 5000); const before = !!li()?.querySelector('video');
      const play = li()?.querySelector('.file-play'); const label = play?.getAttribute('aria-label'); play?.click();
      await until(() => li()?.querySelector('video')?.readyState >= 2, 10000);
      const v = li()?.querySelector('video'); const playable = (size) => !!fileCard({ id: 999998, from: 424242, name: 'x', text: '📎 big.mp4 (' + size + ')\\n[file:0123456789abcdef]' }, '0123456789abcdef').querySelector('.file-play');
      return { before, label, blob: v?.src.startsWith('blob:'), w: v?.videoWidth, ready: v?.readyState, gone: !li()?.querySelector('.file-play'), get: !!li()?.querySelector('.file-get'), status: li()?.querySelector('.file-status')?.textContent, cap: [playable('150.0 MB'), playable('250.0 MB'), playable('1.20 GB')] }`);
      const ownVid = await B.run(
        `const v = [...document.querySelectorAll('#messages li')].pop().querySelector('video'); for (let i = 0; i < 25 && !(v?.readyState >= 2); i++) await new Promise((r) => setTimeout(r, 200)); return { blob: v?.src.startsWith('blob:'), w: v?.videoWidth }`
      );
      check(
        "a video file plays in its card: yours at once, a friend's Play downloads it into a Blob and shows its first frame (Download stays); over 200 MB only Download",
        !vid.before && vid.label === 'Play strum.mp4' && vid.blob && vid.w === 64 && vid.ready >= 2 && vid.gone && vid.get && ownVid.blob && ownVid.w === 64 && vid.cap.join() === 'true,false,false',
        JSON.stringify({ vid, ownVid })
      );
      // the room's Drive (no Google here: the room's answers stubbed): with one linked, your card offers Keep, which POSTs the
      // file to the room; a kept file whose sender has left downloads from the room's Drive
      const keepB = await B.run(`const m = state.history[state.channel].find((x) => x.text.startsWith('📎 demo take.wav')); const was = state.drive; const get = window.fetch; let asked;
      const none = !fileCard(m, m.text.match(FILE_TAG)[1]).querySelector('.file-keep');
      state.drive = { linked: true }; window.fetch = async (url, init) => { asked = { url, size: init.body.size, type: init.body.type }; return new Response('{}'); };
      const card = fileCard(m, m.text.match(FILE_TAG)[1]); const b = card.querySelector('.file-keep'); b?.click(); await new Promise((r) => setTimeout(r, 100));
      window.fetch = get; state.drive = was;
      return { none, label: b?.getAttribute('aria-label'), url: asked?.url.replace(/^.*\\/room\\/[^/]+/, '').replace(/key=.*/, 'key='), size: asked?.size, type: asked?.type, id: m.id, status: card.querySelector('.file-status').textContent }`);
      const fromDrive = await A.run(`const fb = fetchBlob; let asked; fetchBlob = async (c, asBlob) => { asked = asBlob && c.blob; return new Blob([new Uint8Array([1, 2, 3])]); };
      const card = fileCard({ id: 999999, from: 424242, name: 'gone', text: '📎 old.pdf (3 B)\\n[file:0123456789abcdef]', drive: 'drive-file-1234' }, '0123456789abcdef');
      window.saved = null; card.querySelector('.file-get').click(); await new Promise((r) => setTimeout(r, 100));
      const r = { asked, kept: card.querySelector('.file-status').textContent, saved: window.saved?.name, size: window.blob?.size };
      const there = state.members.find((x) => x.id !== state.me).id; asked = null; window.saved = null; /* its sender is here but their copy is gone (a reload): the Drive's */
      const c2 = fileCard({ id: 999997, from: there, name: 'bob', text: '📎 old2.pdf (3 B)\\n[file:fedcba9876543210]', drive: 'drive-file-5678' }, 'fedcba9876543210');
      c2.querySelector('.file-get').click(); for (let i = 0; i < 50 && !window.saved; i++) await new Promise((res) => setTimeout(res, 100)); fetchBlob = fb;
      return { ...r, fallback: asked, saved2: window.saved?.name }`);
      check(
        "the room's Drive: Keep shows on your file only with a Drive linked and POSTs it (no Content-Type) to the room; a kept file downloads from the Drive once its sender has left, or when their copy is gone",
        keepB.none &&
          keepB.label === "Keep demo take.wav in the room's Drive" &&
          keepB.url === `/jam/file/${keepB.id}?key=` &&
          keepB.size === FILE_BYTES &&
          keepB.type === '' &&
          /^Keeping/.test(keepB.status) &&
          fromDrive.asked === 'drive-file-1234' &&
          fromDrive.kept === 'Downloaded' &&
          fromDrive.saved === 'old.pdf' &&
          fromDrive.size === 3 &&
          fromDrive.fallback === 'drive-file-5678' &&
          fromDrive.saved2 === 'old2.pdf',
        JSON.stringify({ keepB, fromDrive })
      );
      await B.run('state.fileMax = window.fileMax'); // stored in the room from here (#642)
      // pasting a picture into the message box sends it like the paperclip; pasting text stays text
      const pasteIn = await B.run(`const c = Object.assign(document.createElement('canvas'), { width: 40, height: 30 }); c.getContext('2d').fillRect(0, 0, 40, 30);
      const png = await new Promise((r) => c.toBlob(r, 'image/png')); const dt = new DataTransfer(); dt.items.add(new File([png], 'image.png', { type: 'image/png' }));
      const ev = new ClipboardEvent('paste', { clipboardData: dt, cancelable: true }); $('chat-input').dispatchEvent(ev);
      const t = new DataTransfer(); t.setData('text/plain', 'hi'); t.items.add(new File([png], 'cells.png', { type: 'image/png' })); const plain = $('chat-input').dispatchEvent(new ClipboardEvent('paste', { clipboardData: t, cancelable: true }));
      return { cancelled: ev.defaultPrevented, plain }`);
      // its upload and the room's echo: a fixed 1 s ran out on a loaded runner (A's newest was still the Drive check's card)
      await waitFor(A, `return [...document.querySelectorAll('#messages li')].at(-1)?.textContent.includes('image.png')`);
      const pastedSeen = await A.run(`const li = [...document.querySelectorAll('#messages li')].at(-1);
      return { text: li.querySelector('.pic figcaption .file-name')?.textContent ?? '', size: li.querySelector('.pic figcaption .file-size')?.textContent, pic: !!li.querySelector('.pic img'),
        card: !!li.querySelector('.file-card'), get: li.querySelector('.pic .file-get')?.getAttribute('aria-label') ?? null }`);
      check(
        'pasting a picture sends it with a preview, the picture as the attachment (name and size its caption, Download on it, no file card); pasted text stays text',
        pasteIn.cancelled && pasteIn.plain && pastedSeen.text === 'image.png' && /B$/.test(pastedSeen.size) && pastedSeen.pic && !pastedSeen.card && pastedSeen.get === 'Download image.png',
        JSON.stringify({ pasteIn, pastedSeen })
      );
      // a picture dragged in from another app: the outline while it is over the window, then dropped it sends like the paperclip
      const dropIn = await B.run(`const c = Object.assign(document.createElement('canvas'), { width: 40, height: 30 }); c.getContext('2d').fillRect(0, 0, 40, 30);
      const png = await new Promise((r) => c.toBlob(r, 'image/png')); const dt = new DataTransfer(); dt.items.add(new File([png], 'dragged.png', { type: 'image/png' }));
      $('messages').dispatchEvent(new DragEvent('dragenter', { dataTransfer: dt, bubbles: true })); const outline = document.body.classList.contains('dropping');
      const ev = new DragEvent('drop', { dataTransfer: dt, bubbles: true, cancelable: true }); $('messages').dispatchEvent(ev);
      return { outline, cancelled: ev.defaultPrevented, after: document.body.classList.contains('dropping') }`);
      await sleep(1000);
      const droppedSeen = await A.run(
        `const li = [...document.querySelectorAll('#messages li')].at(-1); return { text: li.querySelector('.file-name')?.textContent ?? '', pic: !!li.querySelector('.pic img') }`
      );
      check(
        'a picture dragged onto the window shows the drop outline and sends with a preview',
        dropIn.outline && dropIn.cancelled && !dropIn.after && droppedSeen.text === 'dragged.png' && droppedSeen.pic,
        JSON.stringify({ dropIn, droppedSeen })
      );
      // a GIF from your photos goes as itself (under 75 KB), so it animates in chat: not a JPEG still of its first frame (#462)
      await B.run(sendGif);
      await sleep(1000);
      const gifSeen = await A.run(`const li = [...document.querySelectorAll('#messages li')].at(-1); const img = li.querySelector('.pic.gif img');
      return { src: img?.src.slice(0, 30), alt: img?.alt, name: li.querySelector('.pic figcaption .file-name')?.textContent }`);
      check(
        'a small GIF goes as itself (a GIF data: URL, so it animates), its name and Download its caption',
        gifSeen.src === 'data:image/gif;base64,R0lGODlh' && gifSeen.alt === 'GIF' && gifSeen.name === 'wave.gif',
        JSON.stringify(gifSeen)
      );

      // riffs (riff.js): made-up riff messages show the player, not their text; play loads the audio from the room (a
      // fake route here: a 1 s silent MP3, the second 10 s), one plays at a time, Deafen pauses it within 300 ms and
      // Mute or Undeafen doesn't (the button's own handler must have flipped the state first), a click on the waveform seeks
      const riffSeen = await B.run(`const peaks = Array.from({ length: 100 }, (_, i) => Math.round(Math.abs(Math.sin(i / 8)) * 100) / 100);
      const msg = (id, blob, length = 1) => ({ id, channel: state.channel, from: 999, name: 'zed', text: '🎸 Riff (0:' + String(length).padStart(2, '0') + ')', ts: Date.now(), riff: { blob, ext: 'mp3', size: 16680 * length, length, peaks } });
      handle({ t: 'chat', msg: msg(90001, 'riff-fake-1') }); handle({ t: 'chat', msg: msg(90002, 'riff-fake-long', 10) });
      const [r1, r2] = [...document.querySelectorAll('#messages .riff')].slice(-2);
      const drawn = (c) => c.getContext('2d').getImageData(0, 0, c.width, c.height).data.some((v, i) => i % 4 === 3 && v);
      const playing = () => [r1, r2].map((r) => r.querySelector('.riff-play').getAttribute('aria-label').startsWith('Pause'));
      const out = { text: r1.closest('li').querySelector('p')?.textContent ?? null, label: r1.querySelector('.riff-play').getAttribute('aria-label'),
        time: r1.querySelector('.riff-time').textContent, drawn: drawn(r1.querySelector('canvas')), slider: r1.querySelector('canvas').getAttribute('aria-valuetext') };
      r1.querySelector('.riff-play').click();
      out.played = await until(() => playing()[0] && riffNow.currentTime > 0, 5000);
      r2.querySelector('.riff-play').click();
      out.one = await until(() => playing()[1] && !playing()[0], 5000);
      $('deafen-btn').click(); out.deafPaused = await until(() => !playing()[1], 300);
      r2.querySelector('.riff-play').click(); await until(() => playing()[1], 5000); // played while deafened: Mute and Undeafen leave it playing
      $('mute-btn').click(); await new Promise((r) => setTimeout(r, 300)); out.mutePlays = playing()[1]; $('mute-btn').click();
      $('deafen-btn').click(); await new Promise((r) => setTimeout(r, 300)); out.undeafPlays = playing()[1];
      const c = r2.querySelector('canvas'), box = c.getBoundingClientRect();
      c.dispatchEvent(new MouseEvent('click', { clientX: box.left + box.width * 0.75, clientY: box.top + 5, bubbles: true }));
      await until(() => riffNow.currentTime > 0.5, 5000); out.seek = Math.round(riffNow.currentTime / riffNow.duration * 100) / 100;
      out.after = r2.querySelector('.riff-time').textContent;
      riffNow.pause(); // the 10 s one: not playing on into the next checks
      return out`);
      await shot(B, 'web-0c-riffs.png');
      const filePlayer = await A.run(`return !![...document.querySelectorAll('#messages li')].find((li) => li.textContent.includes('demo take.wav'))?.querySelector('.riff .riff-play')`);
      check(
        "a riff message shows its player (not its text); plays from the room, one at a time; Deafen pauses it, Mute doesn't; a click seeks; an audio file shared in chat gets the player too",
        riffSeen.text === null &&
          riffSeen.label === 'Play riff by zed' &&
          riffSeen.time === '0:00 / 0:01' &&
          riffSeen.drawn &&
          riffSeen.slider === '0:00 of 0:01' &&
          riffSeen.played &&
          riffSeen.one &&
          riffSeen.deafPaused &&
          riffSeen.mutePlays &&
          riffSeen.undeafPlays &&
          riffSeen.seek > 0.6 &&
          riffSeen.seek < 0.9 &&
          filePlayer,
        JSON.stringify({ riffSeen, filePlayer })
      );
      // the recorder (desktop only: here with main's MP3 encoder stubbed) on the page's engine: 2 s of the fake mic (one
      // channel: a mono source), released after Stop; Send asks the room for a ticket and posts the bytes, A gets the message
      const recd =
        await B.run(`window.pingFloyd = { jamFile: async (cmd, a) => { window.got = [cmd, a.channels.length, a.channels[0].length]; const mp3 = new Uint8Array(5000).fill(0xff); mp3.set([0xff, 0xfb, 0x90, 0x64]); return mp3; } }; // a frame header: the room checks it (audioOk)
      const box = $('messages'); box.scrollTop = box.scrollHeight; await wait(100); startRiff(); const started = await until(() => riff.rec?.node, 8000, 50); await wait(2000); stopRiff();
      await until(() => riff.take?.bytes, 15000, 50); const t = riff.take;
      return { started: !!started, got: window.got, length: t?.length, peaks: Array.isArray(t?.peaks) && t.peaks.length, held: rtc.holds.has('riff'), preview: !!$('riff-preview').querySelector('.riff'), pinned: box.scrollHeight - box.scrollTop - box.clientHeight < 2 }`);
      await shot(B, 'web-0d-riff-preview.png');
      recd.sent = await B.run(`sendRiff(); const sent = await until(() => !riff.take, 15000, 50); delete window.pingFloyd; return sent`);
      const posted = await waitFor(
        A,
        `const m = Object.values(state.history).flat().findLast((x) => x.riff && x.riff.size === 5000); return m && { text: m.text, length: m.riff.length, peaks: m.riff.peaks.length }`
      );
      check(
        'the riff recorder: 2 s of the mix (mono from a mono mic) into the preview (the chat kept at the bottom above its bar), the hold released; Send posts it through the room',
        recd.started &&
          recd.got?.[0] === 'riff' &&
          recd.got[1] === 1 &&
          Math.abs(recd.got[2] / 48000 - recd.length) < 0.01 &&
          recd.length > 1.8 &&
          recd.length < 2.6 &&
          recd.peaks === 100 &&
          !recd.held &&
          recd.preview &&
          recd.pinned &&
          recd.sent &&
          posted?.text === '🎸 Riff (0:02)' &&
          Math.abs(posted.length - recd.length) < 0.06 &&
          posted.peaks === 100,
        JSON.stringify({ recd, posted })
      );

      // GIFs: the picker (trending, then a search after a typing pause) sends a KLIPY link; friends see the GIF itself
      const pick = await A.run(`$('gif-btn').click(); await until(() => document.querySelector('.gif-pick'), 10000);
      const trending = document.querySelectorAll('.gif-pick').length;
      $('gif-search').value = 'cat'; $('gif-search').dispatchEvent(new Event('input'));
      await until(() => document.querySelector('.gif-pick img[src*="/cat0/"]'), 10000);
      const found = document.querySelectorAll('.gif-pick img[src*="/cat"]').length;
      return { trending, found, powered: $('gif-dialog').textContent.includes('Powered by KLIPY'), error: $('gif-error').textContent,
        overflow: $('gif-dialog').scrollWidth > $('gif-dialog').clientWidth }`);
      await shot(A, 'web-2b-gif-picker-phone.png');
      check(
        'GIF picker: trending, then search results after a pause, with KLIPY credit',
        pick.trending === 6 && pick.found === 6 && pick.powered && !pick.error && !pick.overflow,
        JSON.stringify(pick)
      );
      await A.run(`document.querySelector('.gif-pick').click()`);
      // until it arrives and loads (CDP Fetch answers it): a fixed 1.2 s flaked under load
      const seen =
        (await waitFor(
          B,
          `const li = [...document.querySelectorAll('#messages li')].at(-1); const img = li?.querySelector('.pic.gif img');
      return img?.complete && img.naturalWidth > 0 && { src: img.src, w: img.getAttribute('width'), h: img.getAttribute('height'), loaded: true, text: !!li.querySelector('p') }`
        )) || null;
      check(
        'a picked GIF arrives as the GIF (no link text), sized before it loads',
        seen?.src.startsWith('https://static.klipy.com/ii/cat0/medium.gif') && seen.w === '240' && seen.h === '180' && seen.loaded && !seen.text,
        JSON.stringify(seen)
      );
      check(
        'the picker closes after sending, and KLIPY was asked once per search',
        !(await A.run(`return $('gif-dialog').open`)) && klipyCalls.join() === '/v2/featured ,/v2/search cat',
        klipyCalls.join()
      );
      // bob says it; ann's view of it once she has it and each picture has loaded or failed (fixed sleeps read the one before)
      const say = async (text) => {
        await B.run(`$('chat-input').value = ${JSON.stringify(text)}; $('chat-form').requestSubmit();`);
        return (
          waitFor(
            A,
            `if (state.history[state.channel]?.at(-1)?.text !== ${JSON.stringify(text)}) return null;
        const li = [...document.querySelectorAll('#messages li')].at(-1); const imgs = [...li.querySelectorAll('.pic img')];
        if (!imgs.every((i) => i.complete) || li.querySelector('.pic.loading')) return null; // (a Tenor link: its GIF still being found)
        return { text: li.querySelector('p')?.textContent ?? null, imgs: imgs.map((i) => i.src), loaded: imgs.every((i) => i.complete && i.naturalWidth > 0),
          caption: li.querySelector('.pic figcaption')?.textContent ?? null, grid: !!li.querySelector('.pics.grid') }`
          ) ?? { imgs: [], text: null }
        );
      };
      const pasted = await say('lol https://giphy.com/gifs/funny-cat-JIX9t2j0ZTN9S');
      check(
        'a pasted Giphy page link shows its GIF under the text',
        pasted.imgs[0] === 'https://media.giphy.com/media/JIX9t2j0ZTN9S/giphy.gif' && pasted.loaded && /^lol /.test(pasted.text),
        JSON.stringify(pasted)
      );
      // any https image link shows (loaded from its own site); captioned with the site when the link is hidden
      const photo = await say('https://example.com/photo.jpg?size=large');
      check(
        'an image link from any https site shows the image, captioned with the site',
        photo.text === null && photo.imgs[0] === 'https://example.com/photo.jpg?size=large' && photo.loaded && photo.caption === 'example.com',
        JSON.stringify(photo)
      );
      const two = await say('look (https://example.com/a.png) and https://example.com/b.webp!');
      check(
        'text with two image links: the text, then both in a grid',
        two.text?.startsWith('look') && two.imgs.join() === 'https://example.com/a.png,https://example.com/b.webp' && two.grid && !two.caption,
        JSON.stringify(two)
      );
      const google = await say('https://encrypted-tbn0.gstatic.com/images?q=tbn:ANd9GcTpp8&s=10');
      check('a Google image-result link (no file extension) shows too', google.imgs.length === 1 && google.loaded && google.caption === 'encrypted-tbn0.gstatic.com', JSON.stringify(google));
      const page = await say('https://example.com/page');
      const plain = await say('http://example.com/x.png');
      const svg = await say('https://example.com/x.svg');
      check(
        'not images: a page link, http, SVG',
        [page, plain, svg].every((r) => !r.imgs.length && r.text),
        JSON.stringify([page, plain, svg].map((r) => r.text))
      );
      // a .gif link that doesn't load is asked about once (it may be a page with a GIF, #709), then the placeholder
      await say('https://example.com/gone.gif');
      await waitFor(A, `return !![...document.querySelectorAll('#messages li')].at(-1)?.querySelector('.pic-off')`);
      check('a .gif link that fails to load: the room server is asked whether its page has a GIF, then the placeholder', previewCalls.includes('/example.com/gone.gif'), JSON.stringify(previewCalls));
      await say('https://example.com/gone.png');
      await waitFor(A, `return !![...document.querySelectorAll('#messages li')].at(-1)?.querySelector('.pic-off')`); // its error event swaps in the placeholder
      const gone = await A.run(`const li = [...document.querySelectorAll('#messages li')].at(-1); const off = li.querySelector('.pic-off');
      return { off: off?.textContent, icon: !!off?.querySelector('use[href="#i-image-off"]'), img: !!li.querySelector('.pic img'), caption: !!li.querySelector('.pic figcaption'), text: li.querySelector('p')?.textContent }`);
      check(
        'a picture that fails to load: an image-off placeholder with its site, and its link text back',
        gone.off === 'example.com' && gone.icon && !gone.img && !gone.caption && gone.text === 'https://example.com/gone.png',
        JSON.stringify(gone)
      );
      const viewer = await A.run(`[...document.querySelectorAll('.pic img')].find((i) => i.src.includes('photo.jpg')).click();
      const r = { open: $('viewer').open, src: $('viewer-img').src, link: $('viewer-link').textContent }; $('viewer').click(); r.closed = !$('viewer').open; return r`);
      check(
        'tapping a picture opens it full size with its link, tapping again closes',
        viewer.open && viewer.src.includes('photo.jpg') && viewer.link === 'https://example.com/photo.jpg?size=large' && viewer.closed,
        JSON.stringify(viewer)
      );
      // #535: a click shows actual size, the wheel zooms around the pointer, 0 fits again, a right-click opens the link, Esc closes
      await A.run(`const c = document.createElement('canvas'); c.width = 1600; c.height = 1200; const g = c.getContext('2d'); g.fillStyle = '#3a7'; g.fillRect(0, 0, 1600, 1200);
      viewImage({ src: c.toDataURL('image/png'), link: 'https://example.com/big.png', gif: false })`);
      const zoom = await waitFor(
        A,
        `const img = $('viewer-img'), box = $('viewer'), w = () => img.getBoundingClientRect().width;
      if (!img.style.width) return null;
      const r = { fit: Math.round(w()) };
      const at = img.getBoundingClientRect(); img.dispatchEvent(new MouseEvent('click', { bubbles: true, clientX: at.left + at.width / 2, clientY: at.top + at.height / 2 }));
      r.actual = w() === img.naturalWidth;
      const x = 100, y = 300, before = img.getBoundingClientRect(), fx = (x - before.left) / before.width;
      const wheel = new WheelEvent('wheel', { deltaY: -200, clientX: x, clientY: y, bubbles: true, cancelable: true }); img.dispatchEvent(wheel);
      const after = img.getBoundingClientRect();
      r.grew = after.width > before.width && wheel.defaultPrevented; r.kept = Math.abs(after.left + fx * after.width - x) < 2;
      r.shown = $('viewer-zoom').textContent;
      box.dispatchEvent(new KeyboardEvent('keydown', { key: '0', bubbles: true })); r.refit = Math.round(w()) === r.fit && r.fit < innerWidth;
      const open = window.open; let opened = null; window.open = (u) => (opened = u);
      img.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true })); window.open = open; r.opened = opened;
      return r`
      );
      await shot(A, 'web-2c-picture-viewer-phone.png');
      await A.cdp('Input.dispatchKeyEvent', { type: 'keyDown', key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27 });
      await A.cdp('Input.dispatchKeyEvent', { type: 'keyUp', key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27 });
      const closed = await A.run(`return !$('viewer').open`);
      check(
        'picture viewer: a click shows actual size, the wheel zooms around the pointer, 0 fits again, a right-click opens its link, Esc closes',
        zoom?.actual && zoom.grew && zoom.kept && /^\d+%$/.test(zoom.shown) && zoom.refit && zoom.opened === 'https://example.com/big.png' && closed,
        JSON.stringify({ ...zoom, closed })
      );
      await shot(A, 'web-2c-gif-in-chat-phone.png');
      // a YouTube link: the room server fetches its oEmbed (the fake) and both see a card under the message, its thumbnail from i.ytimg.com
      await sleep(2000); // the room rations chat per address (LIMITS.message: 10 in 2 s) and both tabs are 127.0.0.1
      await B.run(`$('chat-input').value = 'the bridge https://youtu.be/dQw4w9WgXcQ?t=130'; $('chat-form').requestSubmit();`);
      const embed = await waitFor(
        A,
        `const li = [...document.querySelectorAll('#messages li')].at(-1); const c = li.querySelector('.embed:not([hidden])'); const img = c?.querySelector('img');
      return c && img?.complete && img.naturalWidth > 0 && { text: li.querySelector('p')?.textContent, href: c.getAttribute('href'), target: c.target, rel: c.rel, site: c.querySelector('.embed-site')?.textContent,
        author: c.querySelector('.embed-author')?.textContent, title: c.querySelector('.embed-title')?.textContent, img: img.src, referrer: img.referrerPolicy, bar: getComputedStyle(c).borderLeftColor,
        iframe: !!li.querySelector('iframe, embed, object'), fits: c.getBoundingClientRect().right <= innerWidth }`
      );
      check(
        'a YouTube link: an embed card (site, author, title as text, thumbnail, YouTube red bar) that opens the link in a new window, no player',
        embed?.text === 'the bridge https://youtu.be/dQw4w9WgXcQ?t=130' &&
          embed.href === 'https://youtu.be/dQw4w9WgXcQ?t=130' &&
          embed.target === '_blank' &&
          embed.rel === 'noopener noreferrer' &&
          embed.site === 'YouTube' &&
          embed.author === 'Some Band' &&
          embed.title === 'Bridge at 2:10 <b>' &&
          embed.img === 'https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg' &&
          embed.referrer === 'no-referrer' &&
          embed.bar === 'rgb(255, 0, 0)' &&
          !embed.iframe &&
          embed.fits &&
          previewCalls.some((u) => u.startsWith('/www.youtube.com/')) &&
          previewCalls
            .filter((u) => u.startsWith('/www.youtube.com/'))
            .every((u) => u === `/www.youtube.com/oembed?format=json&url=${encodeURIComponent('https://www.youtube.com/watch?v=dQw4w9WgXcQ')}`),
        JSON.stringify({ embed, previewCalls })
      );
      await shot(A, 'web-2d-link-preview-phone.png');
      // a Tenor short link is a redirect to a page, not a GIF: the room server reads the page, and both see the GIF from Tenor's media host
      await sleep(2000); // the room rations chat per address (LIMITS.message: 10 in 2 s) and both tabs are 127.0.0.1
      const tenor = await say('https://tenor.com/r6CDmIVAKk2.gif');
      check(
        'a pasted Tenor short link shows its GIF from media.tenor.com (the room server reads its page), not the link as an image',
        tenor.imgs.length === 1 && tenor.imgs[0] === 'https://media1.tenor.com/m/0P3v/monkey-day.gif' && tenor.loaded && tenor.text === null,
        JSON.stringify(tenor)
      );
      // a Tenor link the room server finds no GIF for (the fake's page has no og:image): the shimmer goes, the plain link stays
      const noGif = await say('https://tenor.com/nogif1.gif');
      check('a Tenor link with no GIF found stays a plain link', noGif.imgs.length === 0 && noGif.text === 'https://tenor.com/nogif1.gif', JSON.stringify(noGif));
      // a GIF site's page (#709): the room server finds the GIF on it; a link to any other page is never looked up
      const imgur = await say('lol https://imgur.com/gallery/cat');
      check(
        "a pasted link to a GIF site's page shows the GIF on that page (the room server reads it), under the text; other page links are never fetched",
        imgur.imgs[0] === 'https://example.com/funny.gif' && imgur.loaded && imgur.text === 'lol https://imgur.com/gallery/cat' && !previewCalls.some((u) => u.startsWith('/example.com/page')),
        JSON.stringify({ imgur, previewCalls })
      );

      // a file stored in the room (#642): B shares it (its card says how the upload goes), B leaves the room, and the phone
      // still downloads it from the room, byte for byte. B then comes back.
      const STORED = 200 * 1024 + 3;
      const upB = await B.run(`const bytes = new Uint8Array(${STORED}).map((_, i) => (i * 17 + 3) & 255); $('chat-input').value = '';
      const seen = new Set(); const mo = new MutationObserver(() => { const t = document.querySelector('#messages li.pending .file-status')?.textContent; if (t) seen.add(t); });
      mo.observe($('messages'), { subtree: true, childList: true, characterData: true });
      const dt = new DataTransfer(); dt.items.add(new File([bytes], 'setlist.pdf', { type: 'application/pdf' })); $('file-input').files = dt.files; $('file-input').dispatchEvent(new Event('change'));
      const li = () => [...document.querySelectorAll('#messages li:not(.pending)')].find((x) => x.querySelector('.file-name')?.textContent === 'setlist.pdf');
      await until(() => li(), 10000); mo.disconnect();
      return { seen: [...seen], chip: li()?.querySelector('.file-chip')?.textContent, get: !!li()?.querySelector('.file-get'), me: state.me }`);
      await waitFor(A, `return [...document.querySelectorAll('#messages .file-name')].some((x) => x.textContent === 'setlist.pdf')`);
      for (const theme of ['dark', 'light']) {
        await B.run(`document.documentElement.dataset.theme = document.documentElement.dataset.scheme = '${theme}'`);
        await shot(B, `web-2e-stored-file-${theme}.png`);
      }
      await B.run('applyTheme()');
      await B.run(`setTimeout(() => switchRoom('webtest-away', 'pw'))`); // B leaves webtest
      await waitFor(A, `return !state.members.some((m) => m.id === ${upB.me})`, 20000);
      const dlA =
        await A.run(`window.saved = null; const mk = URL.createObjectURL; URL.createObjectURL = (x) => { window.blob = x; return mk(x); }; HTMLAnchorElement.prototype.click = function () { window.saved = { name: this.download }; };
      const li = [...document.querySelectorAll('#messages li')].find((x) => x.querySelector('.file-name')?.textContent === 'setlist.pdf'); const status = li.querySelector('.file-status');
      li.querySelector('.file-get').click(); await until(() => window.saved, 10000);
      const b = new Uint8Array(await window.blob.arrayBuffer());
      return { name: window.saved?.name, same: b.length === ${STORED} && b.every((v, i) => v === ((i * 17 + 3) & 255)), status: status.textContent, chip: li.querySelector('.file-chip')?.textContent }`);
      await shot(A, 'web-2e-stored-file-phone.png');
      check(
        "a file stored in the room (#642): its sender's card shows the upload, then In the room; with the sender gone a friend downloads it from the room, byte for byte",
        upB.seen.some((t) => /^Uploading/.test(t)) && upB.chip === 'In the room' && upB.get && dlA.name === 'setlist.pdf' && dlA.same && dlA.status === 'Downloaded' && dlA.chip === 'In the room',
        JSON.stringify({ upB, dlA })
      );
      await waitFor(B, `return document.readyState === 'complete' && typeof state === 'object' && state.joined && roomId(state.address) === 'webtest-away'`, 20000);
      await B.run(`setTimeout(() => switchRoom('webtest', 'pw'))`);
      await waitFor(B, `return document.readyState === 'complete' && typeof state === 'object' && state.joined && roomId(state.address) === 'webtest'`, 20000);
      await B.run(`for (const k of Object.keys(localStorage)) if (k.includes('webtest-away')) localStorage.removeItem(k);
      localStorage.rooms = JSON.stringify(JSON.parse(localStorage.rooms).filter((r) => roomId(r.address) !== 'webtest-away')); renderRail()`);
      // refused by the room (over its 25 MB): the same file goes peer to peer, a notice says why, and its card says Direct
      await sleep(2500); // past the chat ration of the joins and messages just before (one address here)
      const big =
        await B.run(`const was = state.fileMax; state.fileMax = 2 ** 40; const dt = new DataTransfer(); dt.items.add(new File([new Uint8Array(25 * 2 ** 20 + 1)], 'live.wav', { type: 'audio/wav' }));
      $('file-input').files = dt.files; $('file-input').dispatchEvent(new Event('change'));
      const li = () => [...document.querySelectorAll('#messages li:not(.pending)')].find((x) => x.querySelector('.file-name')?.textContent === 'live.wav');
      await until(() => li(), 10000); const said = [...document.querySelectorAll('#messages li.notice')].map((x) => x.textContent).find((t) => t.startsWith('live.wav is shared straight'));
      state.fileMax = was; return { chip: li()?.querySelector('.file-chip')?.textContent, said, last: [...document.querySelectorAll('#messages li')].at(-1)?.textContent.slice(0, 80) }`);
      check(
        'a file the room refuses (over 25 MB) goes peer to peer instead: a notice says why, its card says Direct',
        big.chip === 'Direct' && /Files up to 25 MB/.test(big.said ?? ''),
        JSON.stringify(big)
      );
    } // chat
    if (mine('rooms')) {
      check.quiet = false;
      // the member list's groups (#610): dee, a socket from here with a signed identity, is Online; the tabs (no account)
      // are Guests; once dee leaves, an Offline group lists her, greyed, "Last seen today" on hover and for screen readers
      {
        const acct = (p, body) => fetch(`${SITE}${p}`, { method: 'POST', headers: { 'CF-Connecting-IP': '10.0.61.30' }, body: JSON.stringify(body) }).then((r) => r.json());
        const { token } = await acct('/account/signup', { user: 'dee610', password: 'correct horse' });
        const { identity } = await acct('/account/identity', { token, aud: 'ws://ping.shittydev.com' }); // the room's own origin under wrangler dev (room.test.js #541)
        const dee = new WebSocket(`${SITE.replace(/^http/, 'ws')}/room/webtest`);
        await new Promise((r) => dee.once('open', r));
        dee.send(JSON.stringify({ t: 'join', name: 'dee', password: 'pw', identity }));
        const groups = `const g = (id) => { const d = $(id).parentElement; return !d.hidden && { title: d.querySelector('h2').textContent, names: [...d.querySelectorAll('.member-name')].map((x) => x.textContent) }; };
        return { online: g('members'), guests: g('guests'), offline: g('offline') }`;
        const here = await waitFor(B, `const r = (() => { ${groups} })(); return r.online && r; `, 15000);
        check(
          'member list (#610): a signed-in member is under Online, members with no account under Guests, no Offline group yet',
          here?.online.title === 'Online — 1' &&
            here.online.names.join() === 'dee' &&
            here.guests.names.includes('bob') &&
            here.guests.title === `Guests — ${here.guests.names.length}` &&
            !here.offline,
          JSON.stringify(here)
        );
        dee.close();
        const gone = await waitFor(B, `const r = (() => { ${groups} })(); return r.offline && r`, 10000);
        const row =
          await B.run(`const li = $('offline').querySelector('li'), av = li.querySelector('.avatar'); return { title: li.title, desc: li.getAttribute('aria-description'), button: !!li.querySelector('button'),
          color: getComputedStyle(li).color, muted: getComputedStyle(document.documentElement).getPropertyValue('--muted').trim(), grey: getComputedStyle(av).filter, open: $('offline-group').open }`);
        const hex = (c) =>
          '#' +
          c
            .match(/\d+/g)
            .slice(0, 3)
            .map((n) => Number(n).toString(16).padStart(2, '0'))
            .join('');
        check(
          'member list (#610): a signed-in member who leaves moves to "Offline — 1", greyed, "Last seen today" on hover and in aria-description, not a button',
          !gone?.online &&
            gone?.offline.title === 'Offline — 1' &&
            gone.offline.names.join() === 'dee' &&
            row.title === 'Last seen today' &&
            row.desc === row.title &&
            !row.button &&
            hex(row.color) === row.muted &&
            row.grey.includes('grayscale') &&
            row.open,
          JSON.stringify({ gone, row })
        );
        const folded = await B.run(
          `const s = $('offline-group').querySelector('summary'); s.click(); const shut = !$('offline-group').open && !$('offline').checkVisibility(); s.click(); return { shut, back: $('offline-group').open }`
        );
        check('member list (#610): a group heading folds and unfolds its list', folded.shut && folded.back, JSON.stringify(folded));
        if (SHOTS) {
          await B.cdp('Emulation.setDeviceMetricsOverride', { width: 1440, height: 900, deviceScaleFactor: 1, mobile: false });
          await sleep(300);
          await shot(B, 'web-16-member-groups-1440.png');
          await B.cdp('Emulation.setDeviceMetricsOverride', { width: 1280, height: 800, deviceScaleFactor: 1, mobile: false });
          await waitFor(A, `return !$('offline-group').hidden`);
          await A.run(TAB('people'));
          await sleep(300);
          await shot(A, 'web-16b-member-groups-390.png');
          await A.run(TAB('chat'));
        }
      }
      // Invite links: B (in webtest) copies one; pasted in a Room box it fills the room and password; opened in the address
      // bar it joins and leaves no password in any URL sent, the address bar or history: with no name the card is filled in
      // (and offers the link to the desktop app), a tab already in a room switches, with a saved name it joins at once.
      // B ends back in webtest with its rooms as they were.
      const bRooms = await B.run('return localStorage.rooms');
      const CLIP = `window.copiedText = ''; navigator.clipboard.writeText = async (t) => { window.copiedText = t; };`;
      const inv = await B.run(`${CLIP} const shown = !$('invite-btn').hidden; $('invite-btn').click(); await new Promise((r) => setTimeout(r, 100));
      $('room-address').value = '${SITE}/#join=Paste-Me&pw=p%20w'; $('room-address').dispatchEvent(new Event('input'));
      return { shown, link: window.copiedText, paste: [$('room-address').value, $('room-password').value] }`);
      check(
        "Invite people copies the room's link, the password in its fragment; pasted in a Room box it fills the room and password",
        inv.shown && inv.link === `${SITE}/#join=webtest&pw=pw` && inv.paste.join() === 'paste-me,p w',
        JSON.stringify(inv)
      );
      await B.cdp('Network.enable');
      const pwSent = () => B.urls.filter((u) => /pw=|pw[34]\b/.test(u));
      const pwKept = async () => (await B.cdp('Page.getNavigationHistory')).result.entries.map((e) => e.url).filter((u) => /pw/.test(u));
      // Chrome keeps a page left for about:blank in its back/forward cache with its socket open (the room would keep a ghost
      // bob): closed first, as a tab that's gone
      const away = async () => {
        await B.run('const w = state.room; state.ws = null; w?.close()');
        await B.cdp('Page.navigate', { url: 'about:blank' });
        await sleep(300);
      };
      await B.run('delete localStorage.name');
      await away();
      await B.cdp('Page.navigate', { url: `${SITE}/#join=webtest-inv&pw=pw3` });
      const card = await waitFor(
        B,
        `return document.readyState === 'complete' && typeof state === 'object' && { href: location.href, address: $('address').value, password: $('password').value,
      app: !$('invite-app').hidden, card: !$('connect').hidden, joining: $('connect').classList.contains('joining') }`,
        15000
      );
      const app = await B.run(`${CLIP} $('invite-app').click(); await new Promise((r) => setTimeout(r, 100)); return window.copiedText`);
      check(
        'an invite opened with no name: the card filled in (not joining), Open in the desktop app copies the link, the fragment gone from the address bar',
        card?.href === `${SITE}/` && card.address === 'webtest-inv' && card.password === 'pw3' && card.app && card.card && !card.joining && app === `${SITE}/#join=webtest-inv&pw=pw3`,
        JSON.stringify({ card, app })
      );
      await B.run(`$('name').value = 'bob'; $('connect-form').requestSubmit()`);
      const first = await waitFor(B, `return !$('app').hidden && $('room-name').textContent`, 15000);
      await B.run(`location.hash = '#join=webtest-inv2&pw=pw4'`).catch(() => {}); // a link opened in this tab: a switch (a reload)
      await sleep(1500);
      const second = await waitFor(B, `return document.readyState === 'complete' && !$('app').hidden && state.me && $('room-name').textContent === 'webtest-inv2' && location.href`, 15000); // state.me: joined (the switch's shell names the room before its welcome)
      await away();
      // other rooms' unread: while B is away, carl posts in webtest-inv2 (a socket from here)
      const carl = new WebSocket(`${SITE.replace(/^http/, 'ws')}/room/webtest-inv2`),
        said = (t) => new Promise((r) => carl.on('message', (d) => JSON.parse(d).t === t && r()));
      await new Promise((r) => carl.once('open', r));
      carl.send(JSON.stringify({ t: 'join', name: 'carl', password: 'pw4' }));
      await said('welcome');
      carl.send(JSON.stringify({ t: 'chat', channel: 'general', text: 'news' }));
      await said('chat');
      carl.close();
      await B.cdp('Page.navigate', { url: `${SITE}/#join=webtest&pw=pw` });
      const back = await waitFor(
        B,
        `return document.readyState === 'complete' && typeof state === 'object' && !$('app').hidden && state.me && $('room-name').textContent === 'webtest' && location.href`,
        15000
      );
      const sent = pwSent(),
        kept = await pwKept(),
        roster = await waitFor(A, `const r = state.members.map((m) => m.name).join(); return r === 'ann,bob' && r`); // no bob left behind for later groups
      check(
        'invites: joined from the card, by a link in a tab already in a room, and at once with a saved name; no password in any URL sent, the address bar or history',
        first === 'webtest-inv' && second === `${SITE}/` && back === `${SITE}/` && B.urls.some((u) => u.endsWith('/room/webtest-inv2')) && !sent.length && !kept.length && roster,
        JSON.stringify({ first, second, back, sent, kept, roster })
      );
      // Room settings' Danger zone (#772): B makes webtest-del (its maker: admin) and deletes it; B's app is back at the join
      // card, says who deleted it, and forgets it (nothing rejoins and makes it again)
      await B.cdp('Page.navigate', { url: `${SITE}/#join=webtest-del&pw=pw5` });
      await waitFor(B, `return document.readyState === 'complete' && typeof state === 'object' && !$('app').hidden && state.me && $('room-name').textContent === 'webtest-del'`, 15000);
      if (SHOTS) {
        await B.run(`await wait(200); $('settings-btn').click(); await wait(300); $('settings-dialog').querySelector('.set-items button[data-for="set-danger-title"]').click()`);
        for (const theme of ['dark', 'light']) {
          await B.run(`${theme === 'light' ? "localStorage.theme = 'light'" : 'delete localStorage.theme'}; applyTheme()`);
          await shot(B, `web-772-danger-zone-${theme}.png`);
        }
        await B.run(`delete localStorage.theme; applyTheme(); $('settings-dialog').close()`);
      }
      const offered = await B.run(`$('settings-btn').click(); const r = !$('set-delete-row').hidden; $('set-delete').click(); $('confirm-yes').click(); return r`);
      const deleted = await waitFor(
        B,
        `return document.readyState === 'complete' && typeof state === 'object' && !$('connect').hidden && { error: $('connect-error').textContent, saved: !!savedRoom('webtest-del') }`,
        15000
      );
      check(
        'Room settings: an admin deletes the room; their app is back at the join card, says who did it, and forgets the room',
        offered && /bob deleted the room/.test(deleted?.error) && !deleted.saved,
        JSON.stringify({ offered, deleted })
      );
      await away();
      await B.cdp('Page.navigate', { url: `${SITE}/#join=webtest&pw=pw` });
      await waitFor(B, `return document.readyState === 'complete' && typeof state === 'object' && !$('app').hidden && state.me && $('room-name').textContent === 'webtest'`, 15000);
      // back in webtest, the other saved rooms are live (#543: B has a mouse, so a lite socket each, not the peek): a dot on
      // webtest-inv2 only, gone once seen; a stranger's peek is a bare 403
      const rail = `return Object.fromEntries([...document.querySelectorAll('#rail-rooms .rail-room')].map((b) => [b.getAttribute('aria-label'), b.classList.contains('unread') && b.getAttribute('aria-description')]))`;
      const dots = await waitFor(B, `const r = (() => { ${rail} })(); return r['webtest-inv2'] && { ...r, live: [...live.keys()].sort().join() === 'webtest-inv,webtest-inv2' }`, 10000);
      const peeks = B.urls.filter((u) => u.includes('/peek'));
      const seenNow = await B.run(`localStorage['seen:' + urlFor('webtest-inv2')] = JSON.stringify({ general: Date.now(), random: Date.now() }); renderRail(); ${rail}`);
      // signed in, the peek also brings what you read there and the mentions after it (#744; room.test.js checks the server's
      // side): the red count on the room's corner, only while it's still unread here
      const counted = await B.run(`const was = peeked.get('webtest-inv2'), now = Date.now(); localStorage['seen:' + urlFor('webtest-inv2')] = JSON.stringify({ general: now - 60e3 });
        peeked.set('webtest-inv2', { latest: { general: now }, reads: { general: now - 30e3 }, mentions: { general: 2 } }); renderRail();
        const b = () => document.querySelector('#rail-rooms [aria-label="webtest-inv2"]'), r = { count: b().querySelector('.rail-count')?.textContent, said: b().getAttribute('aria-description') };
        peeked.set('webtest-inv2', { ...peeked.get('webtest-inv2'), reads: { general: now } }); renderRail(); r.readThere = !b().classList.contains('unread') && !b().querySelector('.rail-count');
        peeked.set('webtest-inv2', was); localStorage['seen:' + urlFor('webtest-inv2')] = JSON.stringify({ general: now, random: now }); renderRail(); return r`);
      check(
        "other rooms' unread (#744): signed in, the peek's mentions show as the red count on the room's corner (said with it); read there on another device, no pill and no count",
        counted.count === '2' && counted.said === 'unread, 2 mentions' && counted.readThere,
        JSON.stringify(counted)
      );
      const stranger = await fetch(`${SITE}/room/webtest-inv2/peek`),
        strangerSays = [stranger.status, await stranger.text()];
      check(
        "other rooms' unread: a dot on a saved room with news (live: no peek, no password in any URL), none on the others, gone once seen; a stranger gets a bare 403",
        dots &&
          dots['webtest-inv2'] === 'unread' &&
          dots['webtest-inv'] === false &&
          dots.webtest === false &&
          !peeks.some((u) => u.includes('/room/webtest-inv2/peek')) &&
          dots.live &&
          !pwSent().length &&
          seenNow['webtest-inv2'] === false &&
          strangerSays.join() === '403,No.',
        JSON.stringify({ dots, peeks, seenNow, strangerSays })
      );
      // every saved room live on a computer (#543): carl's @mention in webtest-inv2 reaches B's rail with no reload and no
      // peek (the pill and the red count) and, with B's window in the background, a toast
      await B.run(`window.__lt = []; window.__N = Notification; window.__f = document.hasFocus; document.hasFocus = () => false; window.__page = performance.timeOrigin;
        window.Notification = class { static permission = 'granted'; constructor(t, o) { __lt.push(t + ' | ' + o.body); } close() {} };`);
      const urlsBefore = B.urls.length,
        carl2 = new WebSocket(`${SITE.replace(/^http/, 'ws')}/room/webtest-inv2`),
        said2 = (t) => new Promise((r) => carl2.on('message', (d) => JSON.parse(d).t === t && r()));
      await new Promise((r) => carl2.once('open', r));
      carl2.send(JSON.stringify({ t: 'join', name: 'carl', password: 'pw4' }));
      await said2('welcome');
      carl2.send(JSON.stringify({ t: 'chat', channel: 'general', text: '@bob live news' }));
      await said2('chat');
      const lived = await waitFor(
        B,
        `const b = document.querySelector('#rail-rooms [aria-label="webtest-inv2"]'); return b.classList.contains('unread') && b.querySelector('.rail-count')?.textContent === '1' &&
        { said: b.getAttribute('aria-description'), samePage: performance.timeOrigin === window.__page, toasts: window.__lt.join() }`,
        10000
      );
      carl2.close();
      await B.run(`window.Notification = __N; document.hasFocus = __f; localStorage['seen:' + urlFor('webtest-inv2')] = JSON.stringify({ general: Date.now(), random: Date.now() }); renderRail()`);
      const peeked2 = B.urls.slice(urlsBefore).filter((u) => u.includes('/peek'));
      check(
        "every saved room live on a computer (#543): a background room's @mention raises its pill and red count and a toast, with no reload and no peek",
        lived?.said === 'unread, 1 mention' && lived.samePage && lived.toasts === 'carl in webtest-inv2 · #general | @bob live news' && !peeked2.length,
        JSON.stringify({ lived, peeked2 })
      );
      // switching rooms from the rail (#484): the app stays up, never the join card, with a "Connecting to …" pill until the
      // welcome; then that room's chat (carl's news) and nothing of the room left (B's line in webtest); and back again (B's line, no news)
      const only = `only-in-webtest-${Date.now()}`;
      await B.run(`$('chat-input').value = '${only}'; $('chat-form').requestSubmit()`);
      await waitFor(B, `return Object.values(state.history).flat().some((m) => m.text === '${only}')`, 5000);
      await B.cdp('Page.enable'); // for the new-document script (off again after: it holds alert() open)
      const watch = await B.cdp('Page.addScriptToEvaluateOnNewDocument', {
        source: `{ window.switchSeen = { card: false, pill: '' }; const mo = new MutationObserver(() => { const c = document.getElementById('connect'), p = document.getElementById('reconnecting');
        if (c?.getClientRects().length) switchSeen.card = true; if (p && !p.hidden) switchSeen.pill ||= p.textContent;
        if (typeof state === 'object' && state.me) mo.disconnect(); }); mo.observe(document, { subtree: true, childList: true, attributes: true }); }`
      });
      const railTo = (room) =>
        afterReload(
          B,
          `document.querySelector('#rail-rooms .rail-room[aria-label="${room}"]').click()`,
          `return typeof state === 'object' && state.me && $('room-name').textContent === '${room}' && { ...window.switchSeen,
          pillAfter: !$('reconnecting').hidden, card: window.switchSeen.card || !$('connect').hidden, news: Object.values(state.history).flat().some((m) => m.text === 'news'),
          mine: Object.values(state.history).flat().some((m) => m.text === '${only}') || $('messages').textContent.includes('${only}') }`
        );
      const there = await railTo('webtest-inv2'),
        home = await railTo('webtest');
      await B.cdp('Page.removeScriptToEvaluateOnNewDocument', { identifier: watch.result.identifier });
      await B.cdp('Page.disable');
      check(
        'switching rooms from the rail: the app stays up with a "Connecting to …" pill, never the join card; the new room\'s chat shows and none of the old room\'s; and back',
        there &&
          !there.card &&
          there.pill === 'Connecting to webtest-inv2…' &&
          !there.pillAfter &&
          there.news &&
          !there.mine &&
          home &&
          !home.card &&
          home.pill === 'Connecting to webtest…' &&
          home.mine &&
          !home.news,
        JSON.stringify({ there, home })
      );
      await B.run(`localStorage.rooms = ${JSON.stringify(bRooms)}; renderRail(); renderRooms()`); // as the later groups expect

      // An open room (#483): ann (admin) turns on Room settings' switch (after its "are you sure?"); a join with no password
      // gets in; off again, it's refused. The switch shows the room's word, not the click
      const joinBlank = async () => {
        const w = new WebSocket(`${SITE.replace(/^http/, 'ws')}/room/webtest`),
          got = new Promise((r) => w.on('message', (d) => ['welcome', 'error'].includes(JSON.parse(d).t) && r(JSON.parse(d))));
        await new Promise((r) => w.once('open', r));
        w.send(JSON.stringify({ t: 'join', name: 'dora', password: '' }));
        const m = await got;
        w.close();
        return m.t === 'welcome' ? `open:${m.open}` : m.msg;
      };
      const flip = (on) =>
        A.run(`$('settings-btn').click(); const box = $('set-open'), r = { was: box.checked, label: box.labels[0].textContent.trim(), role: box.getAttribute('role'), hint: $('set-open-hint').textContent };
        box.click(); r.held = box.checked === r.was; r.asked = $('confirm-dialog').open; if (r.asked) $('confirm-yes').click();
        await until(() => box.checked === ${on} && state.open === ${on}, 10000); r.now = box.checked; box.scrollIntoView({ block: 'center' }); return r`);
      const shut = () => A.run(`$('settings-dialog').close()`);
      const opened = await flip(true);
      await shot(A, 'web-11c-open-room-phone.png');
      await shut();
      const inOpen = await joinBlank(),
        closed = await flip(false);
      await shut();
      const inClosed = await joinBlank();
      check(
        'an open room: an admin turns on "Anyone can join without a password" (asked first; the switch waits for the room), a join with none gets in; off again, it is refused',
        !opened.was &&
          opened.role === 'switch' &&
          opened.label === 'Anyone can join without a password' &&
          /admin key/.test(opened.hint) &&
          opened.held &&
          opened.asked &&
          opened.now &&
          inOpen === 'open:true' &&
          closed.was &&
          !closed.asked &&
          !closed.now &&
          inClosed === 'Wrong password',
        JSON.stringify({ opened, inOpen, closed, inClosed })
      );

      // Scheduled jams: B schedules one in the dialog (markup in the title stays text), A (admin) sees it and says Going, B's
      // .ics has it in UTC with the title escaped; one 10 min + 2 s away reminds B (going) and not A; B deletes its own
      const evB = await B.run(`$('events-btn').click(); await wait(100); const empty = !$('events-empty').hidden;
      $('event-title').value = 'Thursday, <b>jam</b>'; $('event-voice').value = 'lounge'; const picked = $('event-when').value; $('event-form').requestSubmit();
      for (let i = 0; i < 50 && !$('events-list').children.length; i++) await wait(100);
      return { empty, picked, open: $('events-dialog').open, text: $('events-list').textContent, bold: !!$('events-list').querySelector('b'), title: $('event-title').value }`);
      await shot(B, 'web-15-scheduled-jams-computer.png');
      await waitFor(A, 'return scheduled.length === 1');
      const evA = await A.run(`$('events-btn').click(); await wait(100); const li = $('events-list').firstElementChild, going = li.querySelector('[aria-pressed]');
      const r = { text: li.textContent, was: going.getAttribute('aria-pressed'), del: !!li.querySelector('.danger') }; going.click(); return r`);
      await shot(A, 'web-15b-scheduled-jams-phone.png');
      const goingB = await waitFor(B, `return $('events-list').textContent.includes('Going: bob, ann') && $('events-list').querySelector('[aria-pressed]').getAttribute('aria-pressed')`);
      await B.cdp('Browser.setDownloadBehavior', { behavior: 'deny' }); // the .ics is read from its Blob, never saved
      const ics = await B.run(`const make = URL.createObjectURL; let blob; URL.createObjectURL = (b) => { blob = b; return make.call(URL, b); };
      $('events-list').querySelector('.event-buttons .btn-ghost').click(); URL.createObjectURL = make;
      return { text: await blob.text(), type: blob.type, start: new Date(scheduled[0].when).toISOString().replace(/[-:]|\\.\\d+/g, '') }`);
      check(
        'scheduled jams: scheduled from the dialog (at the next hour, in lounge), shown to the other as text with Going; B going by making it, A by a tap; the maker or an admin may delete',
        evB.empty &&
          /^\d{4}-\d\d-\d\dT\d\d:00$/.test(evB.picked) &&
          evB.open &&
          !evB.bold &&
          evB.title === '' &&
          evB.text.includes('Thursday, <b>jam</b>') &&
          evB.text.includes('lounge') &&
          evA.text.includes('Going: bob') &&
          evA.was === 'false' &&
          evA.del &&
          goingB === 'true',
        JSON.stringify({ evB, evA, goingB })
      );
      check(
        'scheduled jams: Add to calendar is an .ics with the start in UTC and the title escaped',
        ics.type === 'text/calendar' &&
          /^BEGIN:VCALENDAR\r\n/.test(ics.text) &&
          ics.text.includes(`\r\nDTSTART:${ics.start}\r\n`) &&
          ics.text.includes('\r\nSUMMARY:Thursday\\, <b>jam</b>\r\n') &&
          ics.text.includes('LOCATION:Ping Floyd: webtest\\, lounge') &&
          ics.text.endsWith('END:VCALENDAR\r\n'),
        JSON.stringify(ics)
      );
      await B.run(`send({ t: 'event', do: 'add', title: 'Soon', when: Date.now() + 10 * 60e3 + 1500 })`);
      const reminded = await waitFor(B, `return [...document.querySelectorAll('#messages .notice')].map((li) => li.textContent).find((t) => t.startsWith('Soon starts'))`, 8000);
      const notA = await A.run(`return [...document.querySelectorAll('#messages .notice')].some((li) => li.textContent.startsWith('Soon starts'))`);
      const left = await B.run(`for (const li of [...$('events-list').children]) { li.querySelector('.danger').click(); await wait(100); $('confirm-yes').click(); await wait(400); }
      $('events-dialog').close(); return scheduled.length`);
      const leftA = await waitFor(A, `$('events-dialog').close(); return scheduled.length === 0 && 'none'`);
      check(
        'scheduled jams: a reminder 10 minutes before for those going (not the others); the maker deletes them for everyone',
        reminded === 'Soon starts in 10 min.' && !notA && left === 0 && leftA === 'none',
        JSON.stringify({ reminded, notA, left, leftA })
      );
    } // rooms
    if (VOICE.some(has)) {
      check.quiet = !has('call');
      const join = await A.run(`${ON} document.querySelector('.tabs [data-tab="voice"]').click();
      return { hint: on($('voice-hint')), title: getComputedStyle(document.querySelector('.chat-head'), '::after').content,
        cards: [...$('voice-cards').children].map((li) => [li.querySelector('.voice-card-name').textContent, on(li.querySelector('.join')) && li.getBoundingClientRect().height >= 56]) }`);
      await shot(A, 'web-2a-voice-tab-before-joining.png');
      check(
        'Voice tab before joining: a card per voice channel with Join',
        join.hint && join.title === '"Voice"' && join.cards[0]?.[0] === 'Lounge' && join.cards.every(([, ok]) => ok),
        JSON.stringify(join)
      );
      const preview = await A.run(`${ON} $('menu-btn').click(); await wait(400); $('voice-channel').click(); await wait(100); const card = $('voice-cards').querySelector('.picked');
      return { tab: document.body.dataset.tab, open: isOpen(), inVoice: state.inVoice || state.joiningVoice, picked: card?.querySelector('.voice-card-name').textContent, focus: document.activeElement === card?.querySelector('.join') }`);
      check(
        'phone: a voice channel tapped in the drawer only previews it (the Voice tab, its card picked, Join focused), no join',
        preview.tab === 'voice' && !preview.open && !preview.inVoice && preview.picked === 'Lounge' && preview.focus,
        JSON.stringify(preview)
      );
      await A.run(`$('voice-cards').querySelector('.picked .join').click()`);
      await B.run(`$('voice-channel').click()`);
      const t0 = Date.now();
      st = '';
      while (Date.now() - t0 < 15000 && st !== 'connected') {
        st = await A.run(`return [...rtc.peers.values()].map((p) => p.pc.connectionState).join()`);
        await sleep(200);
      }
      check('voice connects', st === 'connected', `${Date.now() - t0} ms`);
      const inCall = await A.run(`return { tab: document.body.dataset.tab, open: document.body.classList.contains('drawer-open'), hint: $('voice-hint').checkVisibility() }`);
      check('phone: Join on the card joins it and the Voice tab shows the call', inCall.tab === 'voice' && !inCall.open && !inCall.hint, JSON.stringify(inCall));
      if (!has('call')) await A.run(TONE); // as the call group leaves it
      check.quiet = false;
    }
    if (mine('call')) {
      check.quiet = false;
      // a profile picture: A picks a (wide, red) picture; it's cropped to 128 px and B sees it in the list and on A's tile
      await A.run(`const c = Object.assign(document.createElement('canvas'), { width: 300, height: 200 }); const g = c.getContext('2d');
      g.fillStyle = '#e33'; g.fillRect(0, 0, 300, 200); const blob = await new Promise((r) => c.toBlob(r, 'image/png'));
      const dt = new DataTransfer(); dt.items.add(new File([blob], 'me.png', { type: 'image/png' }));
      $('pic-file').files = dt.files; $('pic-file').dispatchEvent(new Event('change'))`);
      // decoded, cropped, encoded, written by the room and sent on: a fixed 700 ms wait failed once on a loaded machine
      await waitFor(B, `return state.pics.has(state.members.find((m) => m.name === 'ann')?.id) && !!document.querySelector('#call-grid .ptile img')`);
      const pic = await B.run(`const ann = state.members.find((m) => m.name === 'ann');
      const img = [...document.querySelectorAll('.members li')].find((li) => li.textContent.startsWith('ann'))?.querySelector('img');
      const size = img && await new Promise((r) => { const i = new Image(); i.onload = () => r(i.width + 'x' + i.height); i.src = img.src; });
      return { list: img?.src.slice(0, 23), size, tile: !!document.querySelector('#call-grid .ptile img') }`);
      const own = await A.run(`return { me: !!$('me-pic').querySelector('img'), saved: (localStorage.pic ?? '').length }`);
      check(
        'a profile picture reaches the room: cropped to 128 px, in the list and on the call tile',
        pic.list === 'data:image/jpeg;base64,' && pic.size === '128x128' && pic.tile && own.me && own.saved > 0,
        JSON.stringify({ ...pic, ...own })
      );
      // a little profile: ann's own picture opens her Profile dialog; she picks a name color, font and about me, and
      // a chat font only she sees. bob sees her picture beside her message, her name in that color and font, her card.
      const mine = await A.run(`openProfile(); const r = { open: $('profile-dialog').open, colors: document.getElementsByName('name-color').length };
      document.querySelector('input[name="name-color"][value="teal"]').click();
      $('profile-font').value = 'mono'; $('profile-about').value = 'Bass, mostly.'; $('chat-font').value = 'serif';
      $('profile-dialog').dispatchEvent(new Event('input'));
      const box = $('profile-dialog').getBoundingClientRect(); r.fits = box.left >= 0 && box.right <= 390;
      r.chatFont = getComputedStyle($('messages')).fontFamily; $('profile-dialog').close();
      $('chat-input').value = 'profile check'; $('chat-form').requestSubmit(); return r`);
      await sleep(1000);
      const card = await B.run(`const li = [...document.querySelectorAll('#messages li')].filter((l) => l.querySelector('p')?.textContent === 'profile check').at(-1);
      const who = li.querySelector('strong'); const r = { pic: li.querySelector('.msg-avatar img')?.src.slice(0, 23), color: getComputedStyle(who).color,
        font: getComputedStyle(who).fontFamily, chatFont: getComputedStyle($('messages')).fontFamily };
      const tabNow = document.body.dataset.tab, viewNow = document.body.dataset.view; document.querySelector('.tabs [data-tab="people"]').click();
      if (viewNow === 'call') setView('chat'); // a computer's call view has no member list
      const row = [...document.querySelectorAll('.members li')].find((x) => x.querySelector('.member-name')?.textContent === 'ann');
      r.row = !!row && row.querySelector('.member-name').getClientRects().length === 1 && row.getBoundingClientRect().height < 60 && getComputedStyle(row.querySelector('.member-name')).fontFamily === r.font;
      document.querySelector('.tabs [data-tab="' + tabNow + '"]').click(); if (viewNow === 'call') setView('call');
      who.click(); r.about = $('person-dialog').open && $('person-about').textContent; r.cardColor = getComputedStyle($('person-name')).color;
      $('person-dialog').close(); return r`);
      check(
        'a profile: picture beside the message, name in its color (teal) and font for others, about me on the card; chat font only for its owner',
        mine.open &&
          mine.colors === 13 &&
          mine.fits &&
          /Georgia/.test(mine.chatFont) &&
          card.pic === 'data:image/jpeg;base64,' &&
          card.color === 'rgb(45, 212, 191)' &&
          /monospace/.test(card.font) &&
          card.row &&
          card.about === 'Bass, mostly.' &&
          card.cardColor === 'rgb(45, 212, 191)' &&
          !/Georgia/.test(card.chatFont),
        JSON.stringify({ ...mine, ...card })
      );
      // statuses (#743, people.js): ann picks Idle and a custom status (🎸 from the emoji picker, then the words) in her status
      // dialog (her picture); bob sees the moon dot and the line in the member list and on her card. A guest's are kept for
      // the session only. Invisible: bob lists her under Offline, greyed, saying nothing. Do Not Disturb (the existing one,
      // its switch on too) silences bob's @mention, which made a sound while Online. Clear after: past its time (faked),
      // the custom status and Do Not Disturb are gone. Then idle on its own after a faked 10 minutes, back on a key press.
      const annStatus = `[...document.querySelectorAll('.members li')].find((x) => x.querySelector('.member-name')?.textContent === 'ann')`;
      // the status menu (#772 j) from her picture: its items by their names (a submenu's after its row)
      const MENU = (...path) =>
        `openStatus(); ${path.map((t) => `await wait(200); [...document.querySelectorAll('.jam-menu[role="menu"]:popover-open button')].find((b) => (b.getAttribute('aria-label') ?? b.textContent).startsWith(${JSON.stringify(t)})).click();`).join(' ')}`;
      await A.run(`${MENU('Idle')} editStatus(); $('status-emoji').click(); await until(() => document.querySelector('#emoji-all .emoji-pick[data-code="guitar"]'), 10000);
      document.querySelector('#emoji-all .emoji-pick[data-code="guitar"]').click(); $('status-text').value = '  practising <b>loud</b> '; $('status-text').dispatchEvent(new Event('change'))`);
      const st = {
        set: await waitFor(
          B,
          `const li = ${annStatus}; return li?.querySelector('.member-status').textContent === '🎸 practising <b>loud</b>' && li.querySelector('.avatar').dataset.presence === 'idle' && !li.closest('#offline')`
        )
      };
      st.own = await A.run(
        `const r = { text: $('me-status').textContent, dot: $('me-pic').dataset.presence, session: sessionStorage.presence, kept: localStorage.presence ?? null, open: $('status-dialog').open }; $('status-dialog').close(); return r`
      );
      st.card = await B.run(
        `openPerson(state.members.find((m) => m.name === 'ann').id); const r = { text: $('person-status').textContent, dot: $('person-avatar').dataset.presence }; $('person-dialog').close(); return r`
      );
      await A.run(MENU('Invisible'));
      st.invisible = await waitFor(
        B,
        `const li = ${annStatus}; return li?.closest('#offline') && li.classList.contains('offline') && li.querySelector('.avatar').dataset.presence === 'offline' && li.querySelector('.member-status').textContent === '' && !$('offline-group').hidden`
      );
      const loud = async (text) => {
        await A.run(`window.__cues = []; window.__cueNow = playCue; playCue = (k) => __cues.push(k); document.hasFocus = () => false; pingAt = 0`);
        await B.run(`send({ t: 'chat', channel: 'general', text: '@ann ${text}' })`);
        await waitFor(A, `return state.history.general?.some((m) => m.text === '@ann ${text}')`);
        await sleep(300);
        return A.run(`const c = __cues.join(); playCue = __cueNow; delete document.hasFocus; return c`);
      };
      await A.run(MENU('Online'));
      st.online = await loud('online, a sound');
      await A.run(`${MENU('Do Not Disturb', 'For 1 hour')} await wait(200); return !document.querySelector('.jam-menu[role="menu"]:popover-open')`);
      st.dnd = {
        cues: await loud('dnd, no sound'),
        ...(await A.run(`const r = { dnd: localStorage.dnd, sw: $('dnd-btn').getAttribute('aria-pressed'), until: Math.round((localStorage.presenceUntil - Date.now()) / 60000), bell: getComputedStyle($('notify-btn'), '::after').content };
          openStatus(); const row = [...document.querySelectorAll('.jam-menu[role="menu"]:popover-open button')].find((b) => b.ariaLabel === 'Do Not Disturb'); r.row = row?.querySelector('small')?.textContent; r.checked = row?.ariaChecked;
          document.querySelector('.jam-menu[role="menu"]:popover-open').hidePopover(); return r`))
      };
      st.dnd.seen = await waitFor(B, `return ${annStatus}?.querySelector('.avatar').dataset.presence === 'dnd'`);
      // Clear after: 30 minutes on the custom status, then both past their time
      st.clear = await A.run(`editStatus(); const c = [...$('status-custom').querySelectorAll('.ui-picker')].pop(); c.value = '30m'; c.dispatchEvent(new Event('change')); $('status-dialog').close();
      const r = Math.round((sessionStorage.statusUntil - Date.now()) / 60000); sessionStorage.statusUntil = localStorage.presenceUntil = String(Date.now() - 1); await statusTick(); return { mins: r, dnd: localStorage.dnd ?? null, text: sessionStorage.statusText ?? null }`);
      st.cleared = await waitFor(B, `const li = ${annStatus}; return li?.querySelector('.member-status').textContent === '' && li.querySelector('.avatar').dataset.presence === 'online'`);
      if (!st.cleared)
        st.saw = await B.run(
          `const li = ${annStatus}; return [li?.querySelector('.member-status').textContent, li?.querySelector('.avatar').dataset.presence, JSON.stringify(state.members.find((m) => m.name === 'ann'))]`
        );
      await A.run(`lastInput = 0; await statusTick()`);
      st.idle = await waitFor(B, `return ${annStatus}?.querySelector('.avatar').dataset.presence === 'idle'`);
      await A.run(`dispatchEvent(new KeyboardEvent('keydown', { key: 'Shift' }))`);
      st.back = await waitFor(B, `return ${annStatus}?.querySelector('.avatar').dataset.presence === 'online'`);
      check(
        'statuses (#743, the menu from your picture #772 j): Idle and 🎸 "practising" as typed: the moon dot and the line for bob (list and card), in her row; kept for the session (a guest); Invisible: under Offline, greyed, no line; Do Not Disturb silences a mention (a sound while Online) and turns its switch on; Clear after (30 min, 1 h) expires both; idle on its own, back on a key; Do Not Disturb ▸ For 1 hour from the menu: its row says Until …, checked, and the bell gets a red dot (#654)',
        st.set &&
          /^🎸 practising <b>loud<\/b>/.test(st.own.text) &&
          st.own.dot === 'idle' &&
          st.own.session === 'idle' &&
          st.own.kept === null &&
          st.own.open &&
          st.card.text === '🎸 practising <b>loud</b>' &&
          st.card.dot === 'idle' &&
          st.invisible &&
          st.online === 'message' &&
          st.dnd.cues === '' &&
          st.dnd.dnd === '1' &&
          st.dnd.sw === 'true' &&
          st.dnd.until === 60 &&
          st.dnd.bell === '""' &&
          /^Until /.test(st.dnd.row ?? '') &&
          st.dnd.checked === 'true' &&
          st.dnd.seen &&
          st.clear.mins === 30 &&
          st.clear.dnd === null &&
          st.clear.text === null &&
          st.cleared &&
          st.idle &&
          st.back,
        JSON.stringify(st)
      );
      if (SHOTS) {
        // the picker, the member list with all four dots (three made-up friends, drawn here only) and the user panel; dark and light
        await B.run(`setCustom('writing the bridge', '🎹', 'never')`);
        await waitFor(B, `return state.members.find((m) => m.id === state.me)?.emoji === '🎹'`); // its roster first: a later one would drop the made-up friends
        const view = await B.run(`const v = document.body.dataset.view; setView('chat'); const ann = state.members.find((m) => m.name === 'ann');
        state.members.push(...[['cat', 'idle', '🎸', 'practising'], ['dan', 'dnd', '🎧', 'mixing, back at 9'], ['eve', 'invisible']].map(([name, presence, emoji, status], i) => ({ ...ann, id: 900 + i, name, who: 'a:shot' + i, presence, emoji, status, voice: false, admin: false })));
        renderMembers(); return v`);
        for (const theme of ['dark', 'light']) {
          await B.run(`${theme === 'light' ? "localStorage.theme = 'light'" : 'delete localStorage.theme'}; applyTheme(); openStatus()`);
          await sleep(400);
          await shot(B, `web-status-menu-${theme}.png`);
          await B.run(`document.querySelector('.jam-menu[role="menu"]:popover-open')?.hidePopover()`);
          await sleep(200);
          await shot(B, `web-status-members-${theme}.png`);
        }
        await B.run(`delete localStorage.theme; applyTheme(); state.members = state.members.filter((m) => m.id < 900); renderMembers(); setCustom('', '', 'never'); setView(${JSON.stringify(view)})`);
      }
      // a newer deploy while in a call: a "tap to reload" button, not a reload (the served page says build "dev")
      const stale = await A.run(`document.querySelector('meta[name="build"]').content = 'old1'; await checkBuild();
      const r = { shown: !$('web-update').hidden, inCall: state.inVoice, box: $('web-update').getBoundingClientRect().width };
      $('web-update').hidden = true; document.querySelector('meta[name="build"]').content = 'dev'; return r`);
      check('web app: a new deploy during a call shows "tap to reload" (no reload mid-call)', stale.shown && stale.inCall && stale.box > 0 && stale.box <= 390, JSON.stringify(stale));
      // Check for updates by hand (app.ts checkUpdate): the live page is this build ("dev" here), then a newer one in a call
      const byHand = await A.run(`const b = document.querySelector('#user-settings .check-update'); b.click(); const r = { checking: b.textContent };
      await until(() => b.textContent !== 'Checking…', 5000); r.same = b.textContent;
      document.querySelector('meta[name="build"]').content = 'old1'; b.click(); await until(() => !$('web-update').hidden, 5000);
      r.newer = !$('web-update').hidden; r.after = b.textContent; $('web-update').hidden = true; document.querySelector('meta[name="build"]').content = 'dev'; return r`);
      check(
        "web app: Check for updates says Checking…, then You're up to date; a newer deploy in a call brings tap to reload",
        byHand.checking === 'Checking…' && byHand.same === "You're up to date" && byHand.newer && byHand.after === 'Check for updates',
        JSON.stringify(byHand)
      );
      await A.run(TONE);
      await waitFor(
        B,
        `let e = 0; for (const p of rtc.peers.values()) (await p.pc.getStats()).forEach((r) => { if (r.type === 'inbound-rtp' && r.kind === 'audio') e += r.totalAudioEnergy; }); return e > 0.1`,
        8000
      ); // polled; the check below still reads the energy
      const energy = await B.run(
        `let e = 0; for (const p of rtc.peers.values()) (await p.pc.getStats()).forEach((r) => { if (r.type === 'inbound-rtp' && r.kind === 'audio') e += r.totalAudioEnergy; }); return e`
      );
      check('voice audio arrives', energy > 0.1, `energy ${energy.toFixed(2)}`);
      await A.run(LR_TONE);
      let lr; // listened for until both sides carry their tone: on a loaded Mac A's new tone took longer than one fixed 2.5 s wait (#333)
      for (const end = Date.now() + 15000; !lrOk((lr = await B.run(LR_HEARD('ann')))) && Date.now() < end;); // each listen is 2 s
      check('stereo arrives as stereo: B hears 1 kHz left and 2 kHz right', lrOk(lr), `${lr?.join(' / ')} Hz`);
      await A.run(TONE);
      // Seamless reconnect: the room server restarts mid-call (as a deploy: every socket goes, the storage stays). Calls are
      // peer to peer: no reload, the same RTCPeerConnection stays connected and B keeps hearing A; "Reconnecting…" shows,
      // both come back under their own ids, and chat works after.
      const BIN = `let e = 0; for (const p of rtc.peers.values()) (await p.pc.getStats()).forEach((r) => { if (r.type === 'inbound-rtp' && r.kind === 'audio') e += r.totalAudioEnergy; }); return e`;
      for (const t of [A, B])
        await t.run(`window.pageMark = 1; window.pcWas = [...rtc.peers.values()][0]?.pc; window.idWas = state.me;
      new MutationObserver(() => { if (!$('reconnecting').hidden) window.sawReconnecting = true; }).observe($('reconnecting'), { attributes: true })`);
      const e0 = await B.run(BIN);
      stopWrangler(wrangler);
      await waitFor(B, `return state.reconnecting > 0`, 15000);
      await sleep(1500);
      const eGap = await B.run(BIN);
      wrangler = startWrangler();
      if (!(await siteUp())) throw new Error('wrangler dev did not come back up');
      const backBoth = `return !state.reconnecting && state.rawMembers?.filter((m) => m.voice).length === 2 && state.ghosts?.size === 0`;
      await waitFor(A, backBoth, 60000);
      await waitFor(B, backBoth, 60000);
      const back = {};
      for (const [t, k] of [
        [A, 'A'],
        [B, 'B']
      ])
        back[k] = await t.run(`const pc = [...rtc.peers.values()][0]?.pc;
      return { mark: window.pageMark, samePc: !!pc && pc === window.pcWas, state: pc?.connectionState, peers: rtc.peers.size, sameId: state.me === window.idWas,
        saw: !!window.sawReconnecting, banner: !$('reconnecting').hidden, inVoice: state.inVoice }`);
      await sleep(1000);
      const eAfter = await B.run(BIN);
      await A.run(`$('chat-input').value = 'said after the restart'; $('chat-form').requestSubmit()`);
      const chatBack = await waitFor(B, `return $('messages').textContent.includes('said after the restart')`);
      check(
        'room server restart mid-call: no reload, the same peer connection stays connected, B hears A through it, "Reconnecting…" shown then gone, same ids, chat works after',
        ['A', 'B'].every((k) => back[k].mark === 1 && back[k].samePc && back[k].state === 'connected' && back[k].peers === 1 && back[k].sameId && back[k].saw && !back[k].banner && back[k].inVoice) &&
          eGap > e0 &&
          eAfter > eGap &&
          chatBack,
        JSON.stringify({ back, e0, eGap, eAfter, chatBack })
      );
      // a blip of B's alone (A stays), then B's deliberate Leave: A hangs up at once (ghosts are only for a socket that drops)
      await B.run(`state.ws.close()`);
      await waitFor(B, `return state.reconnecting > 0`, 5000);
      await waitFor(A, backBoth, 30000);
      await waitFor(B, backBoth, 30000);
      await B.run(`$('leave-btn').click()`);
      await sleep(800);
      const hungUp = await A.run(
        `return { peers: rtc.peers.size, ghosts: state.ghosts?.size, bob: state.members.find((m) => m.name === 'bob')?.voice, raw: state.rawMembers.find((m) => m.name === 'bob')?.voice }`
      );
      check('after a reconnect, a deliberate Leave hangs up at once for the others', hungUp.peers === 0, JSON.stringify(hungUp));
      const slept = await waitFor(B, `return rtc.actx?.state === 'suspended'`, 3000); // nothing holds the mix: the engine stops (rtc.stopMic)
      await B.run(`$('voice-channel').click()`);
      const rejoined = await waitFor(A, `return [...rtc.peers.values()].some((p) => p.pc.connectionState === 'connected')`, 15000);
      check('and joining voice again connects', !!rejoined);
      const woke = await waitFor(B, `return rtc.actx?.state === 'running'`, 3000);
      check('the audio engine sleeps after Leave (nothing holds the mix) and runs again on rejoining', !!slept && !!woke, JSON.stringify({ slept, woke }));
      // playing together (together.js): each tab's room clock agrees with the room (on localhost the room's Date.now() is
      // ours) and with the other's; a click A starts reaches B, which schedules each beat at the same room time as A
      await waitFor(A, 'return together.synced');
      await waitFor(B, 'return together.synced');
      const clockAt = (t) => t.run('return { off: +(roomNow() - Date.now()).toFixed(1), rtt: +together.clock.rtt.toFixed(1) }');
      const [ca, cb] = [await clockAt(A), await clockAt(B)];
      check('room clock: each tab within 20 ms of the room and of the other', Math.abs(ca.off) < 20 && Math.abs(cb.off) < 20 && Math.abs(ca.off - cb.off) < 20, JSON.stringify({ ca, cb }));
      await A.run("send({ t: 'click', bpm: 150, beats: 3, at: Math.round(roomNow() + 400) })");
      const beatsOf = (t) => waitFor(t, 'return together.heard.length >= 3 && { click: together.click, heard: together.heard }', 5000);
      const [ka, kb] = [await beatsOf(A), await beatsOf(B)];
      const inTime =
        kb &&
        ka &&
        kb.heard.slice(0, 2).every((h) => {
          const o = ka.heard.find((x) => x.beat === h.beat);
          return o && o.room === h.room && Math.abs(o.local - h.local) < 20 && h.ahead > 0;
        });
      check(
        "click for everyone: the room relays A's click to B, which schedules its beats at the same room times, ahead of time",
        inTime && kb.click.id === ka.click.id && kb.heard[0].room === kb.click.at,
        JSON.stringify({ a: ka?.heard.slice(0, 2), b: kb?.heard.slice(0, 2) })
      );
      await B.run("send({ t: 'click' })"); // anyone stops it
      check('click for everyone: anyone stops it for all', !!(await waitFor(A, 'return !together.click', 3000)));
      // call states: a call not up yet (its connectionState faked) dims their tile and row, "Connecting…" in amber; up again, it clears
      const conn = await B.run(`const p = [...rtc.peers.values()][0], t = voiceTiles.get(p.id), row = voiceRows.get(p.id);
      const look = () => ({ tile: t.tile.classList.contains('connecting'), row: row.li.classList.contains('connecting'), status: $('voice-state').textContent,
        amber: getComputedStyle($('voice-state').parentNode).color === 'rgb(242, 179, 61)', label: getComputedStyle(t.tile.querySelector('figcaption'), '::after').content });
      Object.defineProperty(p.pc, 'connectionState', { value: 'connecting', configurable: true }); rtc.onPeerState(p.id, 'connecting'); const on = look();
      delete p.pc.connectionState; rtc.onPeerState(p.id, p.pc.connectionState); return { on, off: look() }`);
      check(
        'call states: a friend not connected yet is dimmed with "Connecting…" and the status line says Connecting… in amber; connected, both clear',
        conn.on.tile &&
          conn.on.row &&
          conn.on.status === 'Connecting…' &&
          conn.on.amber &&
          conn.on.label === '"Connecting…"' &&
          !conn.off.tile &&
          !conn.off.row &&
          conn.off.status === 'Voice connected',
        JSON.stringify(conn)
      );
      // connection bars (sdp.js qualityOf) from the latency poll: on a friend's tile and row, the numbers in the tooltip; none on yours
      const bars = await waitFor(
        B,
        `const id = state.members.find((m) => m.name === 'ann')?.id, t = voiceTiles.get(id), r = voiceRows.get(id);
      return t && !t.bars.hidden && { q: t.bars.dataset.q, title: t.bars.title, row: !r.bars.hidden && r.bars.title === t.bars.title, ms: r.latency.title === t.bars.title, own: voiceTiles.get(state.me).bars.hidden }`,
        10000
      );
      check(
        "connection bars: a friend's tile and row show 1–3 bars; the bars' and the ms's tooltip say Direct (host) and split the delay into RTT/2 + buffer (#747), with loss and jitter; none on your own",
        bars &&
          /^[123]$/.test(bars.q) &&
          /^Connection (good|so-so|bad): Direct \(host\) · \d+ ms \(RTT\/2 \d+ \+ buffer \d+ \+ packet 10\) · \d+\.\d% loss · \d+ ms jitter$/.test(bars.title) &&
          bars.row &&
          bars.ms &&
          bars.own,
        JSON.stringify(bars)
      );
      // mute and deafen badges (rules.js micOf): bob's own tile shows his at once; ann sees them on his tile and his row; off, they go
      const micOf = (sel) => `const x = [...document.querySelectorAll('${sel}')].find((e) => /bob/.test(e.textContent))?.querySelector('.mic-badge'); return x && (x.hidden ? 'none' : x.ariaLabel)`;
      const micAnn = (want) =>
        waitFor(A, `const t = (() => { ${micOf('#call-grid .ptile')} })(), r = (() => { ${micOf('#voice-members li')} })(); return t === '${want}' && r === '${want}' && t`, 5000);
      const micOwn = await B.run(`$('mute-btn').click(); const r = (() => { ${micOf('#call-grid .ptile')} })(); return r`);
      const micMuted = await micAnn('Muted');
      await B.run(`$('deafen-btn').click()`);
      const micDeaf = await micAnn('Deafened');
      await B.run(`$('deafen-btn').click(); $('mute-btn').click()`);
      check(
        'mute and deafen: your own tile shows it at once; friends see it on your tile and row; off, it goes',
        micOwn === 'Muted' && micMuted && micDeaf && (await micAnn('none')),
        JSON.stringify({ micOwn, micMuted, micDeaf })
      );
      // Clip that (clip.js: desktop only, but its buffer runs in a browser): bob turns it on, ann sees "● clip buffer on" on
      // his tile; once the roster shows it the rings start (none before), and 2.5 s later Clip that holds his mix's ring and ann's received voice (the tone), lined up, the tone heard;
      // off, the badge goes
      const clipBadge = (on) =>
        waitFor(
          A,
          `const t = [...document.querySelectorAll('#call-grid .ptile')].find((x) => /bob/.test(x.textContent));
      const b = t?.querySelector('.clip-badge'); return !!b && b.hidden === ${!on} && (b.hidden || b.textContent)`,
          5000
        );
      await B.run("$('clip-pop').showPopover(); await clipOn(); return clip.on");
      const clipOnBadge = await clipBadge(true);
      await waitFor(B, 'return clip.rings.size === 2', 5000);
      await sleep(2500);
      const grab = await B.run(`$('clip-len').value = '30'; await clipThat(); const g = clip.grab;
      return g && { length: g.length, rings: clip.rings.size, parts: g.parts.map((p) => ({ name: p.name, n: p.pcm.length, peak: p.pcm.reduce((m, v) => Math.max(m, Math.abs(v)), 0) })) }`);
      await B.run("clipOff(); clip.grab = null; $('clip-pop').hidePopover()");
      const ann = grab?.parts.find((p) => p.name === 'ann');
      check(
        "clip buffer: ann sees \"● clip buffer on\" on bob's tile; Clip that holds bob's mix and ann's voice, ~2.5 s, lined up, ann's tone in it; off, the badge goes",
        clipOnBadge === '● clip buffer on' &&
          grab?.rings === 2 &&
          grab.length > 2 * 48000 &&
          grab.length < 4 * 48000 &&
          grab.parts.every((p) => p.n === grab.length) &&
          ann?.peak > 1000 &&
          (await clipBadge(false)),
        JSON.stringify({ clipOnBadge, grab })
      );
      // consent: a room server that never shows the flag (an older one; here bob's socket drops it) gets no rings, and the
      // buffer turns itself off with a reason
      const unshown = await B.run(`const ws = state.ws, real = ws.send; ws.send = (s) => (s !== 'ping' && JSON.parse(s).t === 'clip' ? undefined : real.call(ws, s)); // the 30 s 'ping' isn't JSON
      $('clip-pop').showPopover(); await clipOn(); let rings = 0; const t0 = Date.now();
      while (clip.on && Date.now() - t0 < 8000) { rings = Math.max(rings, clip.rings.size); await wait(100); }
      delete ws.send; const r = { on: clip.on, rings, ms: Date.now() - t0, status: $('clip-status').textContent }; $('clip-pop').hidePopover(); return r`);
      check(
        "clip buffer: a room that doesn't show it to friends gets no rings, and it turns itself off after ~5 s, saying why",
        !unshown.on && unshown.rings === 0 && unshown.ms > 4000 && /can't show the clip buffer/.test(unshown.status),
        JSON.stringify(unshown)
      );
    } // call
    if (mine('phone')) {
      check.quiet = false;
      // A is the "iPhone" (user agent only: desktop Chrome can't play a WebRTC stream through Web Audio alone, so the
      // sound itself is checked on B's normal path and must be heard on a real iPhone)
      const ios = await A.run(`const remote = () => [...state.media.values()].find((x) => x.peerId !== state.me);
      const m = remote(); const r = { iphone, button: !$('speaker-btn').hidden, webAudio: !!m.gain, audioElements: $('audio-sink').children.length, ctx: rtc.actx.state };
      $('deafen-btn').click(); r.deaf = m.gain.gain.value; $('deafen-btn').click(); r.undeaf = m.gain.gain.value;
      const mb = $('mute-btn'), said = () => [mb.getAttribute('aria-label'), mb.getAttribute('aria-pressed'), mb.title].join();
      mb.click(); r.mute = said(); mb.click(); r.unmute = said();
      $('speaker-btn').click(); r.earpiece = { el: !!remote().el, gain: !!remote().gain, audioElements: $('audio-sink').children.length, saved: localStorage.speaker };
      $('speaker-btn').click(); r.back = { gain: !!remote().gain, audioElements: $('audio-sink').children.length, checked: $('speaker-btn').getAttribute('aria-checked') };
      return r`);
      console.log('info  iPhone', JSON.stringify(ios));
      check('Mute keeps its name ("Mute") after a click: aria-pressed and the tooltip change', ios.mute === 'Mute,true,Unmute' && ios.unmute === 'Mute,false,Mute', JSON.stringify(ios));
      check('iPhone: Speaker button shown, friends play through Web Audio (loudspeaker)', ios.iphone && ios.button && ios.webAudio && ios.audioElements === 0 && ios.ctx === 'running');
      check('iPhone: Deafen silences it, and undeafen restores it', ios.deaf === 0 && ios.undeaf === 1);
      check('iPhone: Speaker off switches to <audio> (earpiece) and is saved', ios.earpiece.el && !ios.earpiece.gain && ios.earpiece.audioElements === 1 && ios.earpiece.saved === 'off');
      check('iPhone: Speaker on again goes back to Web Audio', ios.back.gain && ios.back.audioElements === 0 && ios.back.checked === 'true');
      check('other phones: no Speaker button, <audio> as before', await B.run(`return $('speaker-btn').hidden && $('audio-sink').children.length >= 1`));
      // soundboard: the phone opens it from the voice bar, searches the fake MyInstants, previews, adds; a tap plays it for both
      await B.run(`const play = HTMLMediaElement.prototype.play; window.sounds = [];
      HTMLMediaElement.prototype.play = function () { if (this.src.startsWith('https://www.myinstants.com/')) sounds.push(this.src); return play.call(this); }`);
      const sb = await A.run(`document.querySelector('.tabs [data-tab="voice"]').click();
      const row = [...$('voice-bar').querySelectorAll('.buttons button')].filter((b) => getComputedStyle(b).display !== 'none').map((b) => b.getBoundingClientRect());
      const r = { oneRow: row.every((x) => Math.abs(x.top - row[0].top) < 1), right: Math.max(...row.map((x) => x.right)), label: $('sound-btn').getAttribute('aria-label') };
      $('sound-btn').click(); await until(() => $('sound-results').querySelector('li button'), 5000);
      r.open = $('sound-dialog').open; r.tab = $('sound-tab-add').getAttribute('aria-selected') + !$('sound-add-view').hidden; r.top = [...$('sound-results').querySelectorAll('li span')].map((s) => s.textContent);
      r.empty = $('sound-board').textContent; r.credit = $('sound-dialog').textContent.includes('Sounds from MyInstants');
      $('sound-search').value = 'bruh'; $('sound-search').dispatchEvent(new Event('input'));
      await until(() => $('sound-results').textContent.includes('Bruh 2'), 5000);
      r.found = [...$('sound-results').querySelectorAll('li span')].map((s) => s.textContent);
      $('sound-results').querySelector('[aria-label^="Preview BRUH"]').click(); r.preview = [...playing].map((a) => a.src); r.previewing = $('sound-results').querySelector('[aria-label^="Preview BRUH"]').textContent; r.stopShown = !$('sound-stop').hidden;
      $('sound-stop').click(); r.stopped = playing.size; r.stopHidden = $('sound-stop').hidden;
      $('sound-results').querySelector('[aria-label="Add BRUH to the board"]').click();
      await until(() => document.querySelector('#sound-board .sound-play'), 5000);
      r.board = [...document.querySelectorAll('#sound-board .sound-play')].map((b) => b.textContent);
      r.added = $('sound-results').querySelector('[aria-label="Add BRUH to the board"]').textContent;
      r.overflow = $('sound-dialog').scrollWidth > $('sound-dialog').clientWidth;
      $('sound-tab-board').click(); const tile = document.querySelector('#sound-board .sound-play'); r.boardTab = !$('sound-board-view').hidden && $('sound-add-view').hidden;
      r.tile = tile.getBoundingClientRect().height >= 48 && getComputedStyle(document.querySelector('#sound-board .sound-remove')).display === 'none';
      return r`);
      await shot(A, 'web-5b-soundboard-phone.png');
      check(
        'soundboard: a voice-bar button (still one row on a phone) opens it, on Add sounds while the board is empty; MyInstants top list, search, preview (■ while playing) and Stop (only while playing)',
        sb.oneRow &&
          sb.right <= 390 &&
          sb.label === 'Soundboard' &&
          sb.open &&
          sb.tab === 'truetrue' &&
          sb.top.join() === 'VINE-BOOM,AIRHORN,SAD-TROMBONE' &&
          /No sounds yet/.test(sb.empty) &&
          sb.credit &&
          sb.found.join() === 'BRUH,Bruh 2' &&
          sb.preview.join() === 'https://www.myinstants.com/media/sounds/bruh.mp3' &&
          sb.stopped === 0 &&
          sb.previewing === '■' &&
          sb.stopShown &&
          sb.stopHidden,
        JSON.stringify(sb)
      );
      check(
        'soundboard: Add puts the sound on the board (a tile, no remove button until Edit), for everyone',
        sb.board.join() === 'BRUH' && sb.added === '✓ Added' && !sb.overflow && sb.boardTab && sb.tile && (await B.run(`return state.board.map((s) => s.name).join()`)) === 'BRUH',
        JSON.stringify(sb)
      );
      await A.run(`document.querySelector('#sound-board .sound-play').click()`);
      await sleep(800);
      const heard = await B.run(`return { sounds, chat: [...document.querySelectorAll('#messages li')].some((li) => /BRUH|played/.test(li.textContent)) }`);
      check(
        'soundboard: a tap plays it from MyInstants for everyone in the voice channel, and nothing shows in chat',
        heard.sounds.join() === 'https://www.myinstants.com/media/sounds/bruh.mp3' && !heard.chat,
        JSON.stringify(heard)
      );
      const edit = await B.run(`$('sound-btn').click(); const r = { tab: $('sound-tab-board').getAttribute('aria-selected') }; $('sound-edit').click();
      const x = document.querySelector('#sound-board .sound-remove'); r.shown = getComputedStyle(x).display !== 'none'; r.label = $('sound-edit').textContent; x.click(); return r`);
      await waitFor(A, `return !state.board.length`, 4000);
      await sleep(100); // the removal reaches A (was one 700 ms wait; flaked once under shard load)
      const after = await A.run(`const r = { board: state.board.length, buttons: document.querySelectorAll('#sound-board .sound-play').length,
      add: $('sound-results').querySelector('[aria-label="Add BRUH to the board"]').textContent }; $('sound-dialog').close(); return r`);
      await B.run(`$('sound-dialog').close()`);
      check(
        "soundboard: anyone can remove a sound with Edit (bob removes ann's)",
        edit.tab === 'true' && edit.shown && edit.label === 'Done' && after.board === 0 && after.buttons === 0 && after.add === '+ Add',
        JSON.stringify({ edit, after })
      );
      check('soundboard: MyInstants was asked once per search', instantsCalls.join() === '/en/index/us/,/en/search/?name=bruh', instantsCalls.join());
    } // phone
    if (mine('jam1')) {
      check.quiet = false;
      // jam room, web side: view and listen only. A song with an imported track is made through the protocol (the web app
      // has no record/import controls; the desktop e2e records); the phone opens it, sees the waveform and plays it.
      const jamMade = await B.run(`send({ t: 'jam', do: 'new', name: 'Web jam', bpm: 100 });
      await until(() => jam.song, 4000);
      const rate = 48000, n = rate * 2, wav = new DataView(new ArrayBuffer(44 + n * 2)); // a 2 s 16-bit mono WAV drone
      [[0, 'RIFF'], [8, 'WAVE'], [12, 'fmt '], [36, 'data']].forEach(([o, t]) => [...t].forEach((ch, k) => wav.setUint8(o + k, ch.charCodeAt(0))));
      [[4, 36 + n * 2, 4], [16, 16, 4], [20, 1, 2], [22, 1, 2], [24, rate, 4], [28, rate * 2, 4], [32, 2, 2], [34, 16, 2], [40, n * 2, 4]].forEach(([o, v, w]) => (w === 4 ? wav.setUint32(o, v, true) : wav.setUint16(o, v, true)));
      for (let i = 0; i < n; i++) wav.setInt16(44 + i * 2, Math.sin(i / 20) * 16000, true);
      const bytes = new Uint8Array(wav.buffer);
      const blob = await upload(jam.song.id, { name: 'Drone', ext: 'wav', size: bytes.length, start: 0, in: 0, length: n }, { bytes });
      await until(() => jam.song.tracks.length, 4000);
      send({ t: 'jam', do: 'edit', song: jam.song.id, text: 'Verse: Am F\\nChorus: C G' }); // song notes (the phone reads them)
      return { open: $('jam-dialog').open, blob: jam.song.tracks[0]?.clips[0]?.blob === blob, rec: $('jam-rec').checkVisibility() ? 'shown' : 'none', imp: $('jam-import').closest('label').checkVisibility(), exp: $('jam-export').checkVisibility(), pop: $('jam-popout').checkVisibility(),
        punch: $('jam-punch').checkVisibility() || (jam.punch.on = true, paintPunch(), [$('jam-punch-band').checkVisibility(), jam.punch.on = false, paintPunch()][0]), note: getComputedStyle(document.querySelector('.jam-note')).display,
        mix: [$('jam-mode-mix').checkVisibility(), $('jam-mode-mix').disabled, /desktop app/.test($('jam-view').title), ($('jam-dialog').dispatchEvent(new KeyboardEvent('keydown', { key: 'x', bubbles: true })), $('jam-mode-mix').getAttribute('aria-pressed'))].join() }`);
      await shot(B, 'web-10-jam-computer.png');
      check(
        'jam (web): a browser on a computer has no Record, import, Export, pop-out or Punch controls (nor the punch brace, even with Punch on), only "record in the desktop app"; the Jam / Mix switch shows Mix disabled, its tooltip saying why (X does nothing)',
        jamMade.open &&
          jamMade.blob &&
          jamMade.rec === 'none' &&
          jamMade.imp === false &&
          jamMade.exp === false &&
          jamMade.pop === false &&
          jamMade.punch === false &&
          jamMade.note !== 'none' &&
          jamMade.mix === 'true,true,true,false',
        JSON.stringify(jamMade)
      );
      // a file dropped on the song in the web app (view only): nothing imported, nothing sent to chat, a word in the status line
      const webDrop =
        await B.run(`const chat = document.querySelectorAll('#messages li').length, shared = sharedFiles.size, lane = document.querySelector('#jam-rows .jam-lane'), q = lane.getBoundingClientRect();
      const dt = new DataTransfer(); dt.items.add(new File([new Uint8Array(100)], 'take.wav')); const ev = new DragEvent('drop', { dataTransfer: dt, clientX: q.left + 50, clientY: q.top + 20, bubbles: true, cancelable: true });
      lane.dispatchEvent(ev); await wait(500);
      const r = { cancelled: ev.defaultPrevented, status: $('jam-status').textContent, tracks: jam.song.tracks.length, chat: document.querySelectorAll('#messages li').length - chat, shared: sharedFiles.size - shared }; jamStatus(''); return r`);
      check(
        'jam (web): a file dropped on the song imports nothing and goes nowhere near chat ("Import files in the desktop app.")',
        webDrop.cancelled && /desktop app/.test(webDrop.status) && webDrop.tracks === 1 && webDrop.chat === 0 && webDrop.shared === 0,
        JSON.stringify(webDrop)
      );
      // a take over the room's 50 MB with no Drive linked (pf-host takes aren't stopped at it): the room would refuse every
      // upload, so the pending bar offers Save to a file (the bar is desktop-only; its words and button are the same page code)
      const bigTake = await B.run(`const was = jam.pending; jam.pending = [{ take: 'big', ext: 'flac', size: JAM_FILE_MAX + 1 }]; paintPending();
      const r = { up: $('jam-pending-up').textContent, text: $('jam-pending-text').textContent }, drive = state.drive;
      handle({ t: 'drive', linked: true }); r.linked = $('jam-pending-up').textContent; state.drive = drive; // the room's Drive status repaints the bar
      jam.pending = [{ take: 'small', ext: 'flac', size: 1000 }]; paintPending(); r.small = $('jam-pending-up').textContent;
      jam.pending = was; paintPending(); return r`);
      check(
        "jam: a pending take over the room's 50 MB (no Drive) offers Save to a file, not an upload the room refuses; Upload again once a Drive is linked; a smaller one uploads",
        bigTake.up === 'Save to a file' && /over the room's 50 MB/.test(bigTake.text) && bigTake.linked === 'Upload your last take' && bigTake.small === 'Upload your last take',
        JSON.stringify(bigTake)
      );
      const jamA =
        await A.run(`const b = document.querySelector('#jams .jam-song'); const r = { listed: b?.textContent, dot: b?.classList.contains('unread'), badge: $('jams-head').textContent.includes('experimental'), plus: getComputedStyle($('add-jam')).display };
      b.click(); await until(() => jam.peaks.size, 5000);
      const shown = [...$('jam-dialog').querySelectorAll('button, input, select')].filter((e) => e.checkVisibility());
      Object.assign(r, { open: $('jam-dialog').open, rows: document.querySelectorAll('#jam-rows .jam-row').length, peaks: jam.peaks.size, readOnly: $('jam-name').readOnly && $('jam-bpm').readOnly && $('jam-beats').readOnly && $('jam-notes').readOnly, notes: $('jam-notes').value,
        dotAfter: document.querySelector('#jams .jam-song').classList.contains('unread'), drawer: document.body.classList.contains('drawer-open'), note: $('jam-dialog').textContent.includes('record in the desktop app'),
        noArm: !document.querySelector('#jam-rows :is(.jam-tog.r, .jam-route), .jam-late') && !$('jam-rec-why').textContent, // recording (its routing, its warning) is desktop-only
        controls: shown.map((e) => e.getAttribute('aria-label') ?? e.textContent).join(), mixLocked: shown.filter((e) => /^(Volume|Pan|Mono|Mute) /.test(e.getAttribute('aria-label'))).every((e) => e.disabled) });
      const head = document.querySelector('#jam-rows .jam-head-cell').getBoundingClientRect(), play = $('jam-play').getBoundingClientRect();
      r.fits = document.documentElement.scrollWidth <= 390 && head.right <= 391 && play.bottom < innerHeight && $('jam-dialog').getBoundingClientRect().width <= 390;
      $('jam-play').click(); await wait(800);
      r.playing = !!jam.playing && jam.playing.sources.length >= 1 && jam.ctx.state === 'running' && nowPos() > 0.3 * 48000; r.label = $('jam-play').getAttribute('aria-label');
      return r`);
      await shot(A, 'web-10-jam-phone.png');
      // #302: on a phone the zoom keys float over the tracks' corner (their place on a computer, the ruler's corner, is hidden there)
      const phoneZoom = await A.run(`const z = document.querySelector('.jam-zoom'), q = z.getBoundingClientRect(), b = $('jam-tracks').getBoundingClientRect();
      return { fixed: getComputedStyle(z).position === 'fixed', shown: z.checkVisibility(), inside: q.right <= b.right && q.bottom <= b.bottom && q.right > b.right - 40 && q.bottom > b.bottom - 120 }`);
      check("jam on a phone: zoom − + float over the tracks' bottom-right corner", phoneZoom.fixed && phoneZoom.shown && phoneZoom.inside, JSON.stringify(phoneZoom));
      // Export's mixdown (jam-export.js; the button is desktop-only, the offline mix is the same page code): the drone at unity,
      // the whole song and a window from its middle, sample for sample; a stem of another track is silence
      const mixed =
        await A.run(`const drone = (i) => Math.round(Math.sin(i / 20) * 16000) / 32768, err = (ch, from) => ch.reduce((m, c) => c.reduce((m, v, i) => Math.max(m, Math.abs(v - drone(from + i))), m), 0);
      const all = await mixdown({ from: 0, to: songEnd() }), part = await mixdown({ from: 24000, to: 48000 }), none = await mixdown({ from: 0, to: 4800, only: 'nope' });
      return { len: all[0].length, end: songEnd(), all: err(all, 0), part: [part[0].length, err(part, 24000)], none: peakOf(none) }`);
      check(
        'jam export: the offline mixdown plays the song as Web Audio does (sample-exact over the song and a window), a stem only its track',
        mixed.len === 96000 && mixed.end === 96000 && mixed.all < 1e-4 && mixed.part[0] === 24000 && mixed.part[1] < 1e-4 && mixed.none === 0,
        JSON.stringify(mixed)
      );
      const norm = await A.run(`const ch = await mixdown({ from: 0, to: songEnd() }), was = normalize(ch); return { was, db: 20 * Math.log10(peakOf(ch)), quiet: normalize([new Float32Array(8)]) }`);
      check("jam export: Normalize puts the mixdown's peak at −1 dBFS (silence stays silence)", norm.was > 0 && Math.abs(norm.db + 1) < 1e-4 && norm.quiet === 0, JSON.stringify(norm));
      const paused = await A.run(`$('jam-play').click(); const r = { stopped: !jam.playing, at: jam.pos }; $('jam-close').click(); r.closed = !$('jam-dialog').open; return r`);
      check(
        'jam (phone): the experimental Jams list (no +) shows the song with a dot; it opens read-only (the mix shown, locked, no track R or input routing; its notes in ⚙, line breaks kept), fitting 390 px, with its waveform; Play plays the mix, Stop stops',
        jamA.notes === 'Verse: Am F\nChorus: C G' &&
          jamA.listed?.includes('Web jam') &&
          jamA.dot &&
          jamA.badge &&
          jamA.plus === 'none' &&
          jamA.open &&
          jamA.rows === 1 &&
          jamA.peaks === 1 &&
          jamA.readOnly &&
          !jamA.dotAfter &&
          !jamA.drawer &&
          jamA.note &&
          !/Record|Delete|Import|\+ Track/.test(jamA.controls) &&
          jamA.noArm &&
          jamA.mixLocked &&
          jamA.fits &&
          jamA.playing &&
          jamA.label === 'Stop' &&
          paused.stopped &&
          paused.at > 0.3 * 48000 &&
          paused.closed,
        JSON.stringify({ jamA, paused })
      );
      // #581: closing the song suspended its context, so the next Play waits on resume(). Play then Stop in that wait stops
      // (the second press used to play it again), and a Play cut short by closing the song leaves nothing playing (no tick)
      const quick = await A.run(`await openSong(jam.list.find((s) => s.name === 'Web jam').id); await until(() => $('jam-dialog').open && jam.song, 5000);
      await jam.ctx.suspend(); const r = { suspended: jam.ctx.state }; /* as the close left it (openSong may resume it for a click) */ $('jam-play').click(); $('jam-play').click(); await wait(400); r.twice = [!!jam.playing, !!jam.starting, $('jam-play').getAttribute('aria-label')];
      await jam.ctx.suspend(); $('jam-play').click(); $('jam-close').click(); await wait(400); r.closed = [!!jam.playing, !!jam.starting, $('jam-dialog').open]; return r`);
      check(
        "jam: Play then Stop while the song's audio starts stays stopped; closing the song then leaves nothing playing",
        quick.suspended === 'suspended' && quick.twice.join() === 'false,false,Play' && quick.closed.join() === 'false,false,false',
        JSON.stringify(quick)
      );
      // markers (rules.js 'marker', through the room server; the web app only views them): drawn under the ruler at their
      // beat, junk refused; a click jumps there and its Share in chat posts a link that opens the song at that bar for ann
      const marks = await B.run(`if (!$('jam-dialog').open) await openSong(jam.list.find((s) => s.name === 'Web jam').id);
      await until(() => jam.song, 4000);
      send({ t: 'jam', do: 'marker', song: jam.song.id, at: 8, name: 'Chorus' }); send({ t: 'jam', do: 'marker', song: jam.song.id, at: 2.5 });
      await until(() => jam.song.markers?.length && /whole beat/.test($('jam-status').textContent), 4000);
      const m = document.querySelector('#jam-markers .jam-marker'), x = m && m.getBoundingClientRect().left - $('jam-ruler').getBoundingClientRect().left;
      const r = { markers: JSON.stringify(jam.song.markers.map(({ at, name }) => ({ at, name }))), status: $('jam-status').textContent, name: m?.textContent, x: Math.round(x), want: Math.round(px(8 * beat())), shown: !!m?.checkVisibility() };
      m.click(); r.pos = jam.pos === 8 * beat(); r.pop = document.querySelector('.jam-mark-pop')?.matches(':popover-open');
      r.items = [...document.querySelectorAll('.jam-mark-pop button')].map((b) => b.textContent).join(); r.ro = document.querySelector('.jam-mark-pop input')?.readOnly;
      const ch = state.channel, had = state.history[ch].length;
      [...document.querySelectorAll('.jam-mark-pop button')].find((b) => b.textContent === 'Share in chat').click();
      await until(() => state.history[ch].length !== had, 4000);
      Object.assign(r, { ch, text: state.history[ch].at(-1)?.text, closed: !document.querySelector('.jam-mark-pop').matches(':popover-open') });
      seek(0); jamStatus(''); return r`);
      const jamId = await B.run(`return jam.song.id`);
      const linked = await A.run(`const ch = ${JSON.stringify(marks.ch)};
      if (state.channel !== ch) [...$('channels').querySelectorAll('.channel')].find((b) => b.textContent.startsWith(ch)).click();
      let b; await until(() => b = [...document.querySelectorAll('#messages .jam-link')].at(-1), 5000);
      const r = { label: b?.textContent, text: b?.closest('li')?.textContent };
      b.click(); await until(() => jam.song && jam.pos, 5000);
      Object.assign(r, { open: $('jam-dialog').open, song: jam.song?.id, bar: jam.pos / bar() + 1, markers: document.querySelectorAll('#jam-markers .jam-marker').length });
      $('jam-close').click(); return r`);
      check(
        'jam markers: one sent to the room server is drawn under the ruler at its beat, junk refused ("whole beat"); a click jumps there and opens its popover (read-only: Share in chat only); Share posts a jam: link that ann sees as "Open at bar 3" and that opens the song at bar 3',
        marks.markers === '[{"at":8,"name":"Chorus"}]' &&
          /whole beat/.test(marks.status) &&
          marks.name === 'Chorus' &&
          Math.abs(marks.x - marks.want) <= 1 &&
          marks.shown &&
          marks.pos &&
          marks.pop &&
          marks.items === 'Share in chat' &&
          marks.ro &&
          marks.text === `📍 Chorus in “Web jam” jam:${jamId}@3` &&
          marks.closed &&
          linked.label === '♫ Open at bar 3' &&
          /📍 Chorus in “Web jam”/.test(linked.text) &&
          linked.open &&
          linked.song === jamId &&
          linked.bar === 3 &&
          linked.markers === 1,
        JSON.stringify({ marks, linked })
      );
      // song notes (#708, rules.js 'comment'; anyone, phones too): bob drags a cycle over bar 2 and presses N, writes a note
      // pinging ann; ann (phone) sees its flag, the count and the list entry, clicks it (the playhead jumps there, the note
      // opens) and replies; bob sees the reply and resolves it; ann's count goes and the flag fades
      await shot(B, 'web-10c-song-notes-before-computer.png');
      const noteAdd = await B.run(`jam.loop = { ...jam.loop, on: true, from: 2, to: 3 }; loopChanged(); seek(0);
      $('jam-dialog').dispatchEvent(new KeyboardEvent('keydown', { key: 'n', bubbles: true }));
      const pop = document.querySelector('.jam-note-pop'), r = { open: pop.matches(':popover-open'), place: pop.querySelector('.jam-note-place')?.textContent };
      pop.querySelector('textarea').value = 'drums too busy here @ann';
      [...pop.querySelectorAll('button')].find((b) => b.textContent === 'Add note').click();
      await until(() => jam.song.comments?.length, 5000); await wait(200);
      const n = jam.song.comments[0], flag = document.querySelector('#jam-flags .jam-flag'), x = flag.getBoundingClientRect(), ruler = $('jam-ruler').getBoundingClientRect();
      Object.assign(r, { note: [n.at, n.len, n.text, n.by], bar: bar(), flagX: Math.round(x.left + x.width / 2 - ruler.left), want: Math.round(px(bar())), bands: document.querySelectorAll('#jam-rows .jam-band').length, count: $('jam-pins-count').textContent });
      jam.loop = { ...jam.loop, on: false }; loopChanged(); return r`);
      await shot(B, 'web-10c-song-notes-computer.png');
      const noteSeen =
        await A.run(`await openSong(jam.list.find((s) => s.name === 'Web jam').id); await until(() => jam.song?.comments?.length && document.querySelector('#jam-flags .jam-flag'), 5000);
      const r = { flags: document.querySelectorAll('#jam-flags .jam-flag').length, count: $('jam-pins-count').textContent, btn: $('jam-pins-btn').checkVisibility() };
      $('jam-pins-btn').click(); await wait(100);
      const items = [...document.querySelectorAll('#jam-pins-list .jam-pin')];
      Object.assign(r, { panel: !$('jam-pins').hidden, items: items.map((b) => b.querySelector('.jam-pin-text').textContent), place: items[0]?.querySelector('.jam-pin-place').textContent });
      items[0].click(); await wait(200);
      const pop = document.querySelector('.jam-note-pop');
      Object.assign(r, { pos: jam.pos === bar(), popped: pop.matches(':popover-open'), shown: pop.querySelector('.jam-note-text')?.textContent, me: !!pop.querySelector('.mention.me'), edit: [...pop.querySelectorAll('button')].some((b) => b.textContent === 'Edit'), admin: amAdmin() });
      const reply = pop.querySelector('textarea'); reply.value = 'on it';
      reply.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
      await until(() => jam.song.comments[0].replies?.length, 5000); await wait(200);
      r.replies = [...pop.querySelectorAll('.jam-note-line')].length; return r`);
      await shot(A, 'web-10c-song-notes-phone.png');
      await B.run(`await until(() => jam.song.comments[0].replies?.length, 5000); $('jam-pins-btn').click(); document.querySelector('#jam-flags .jam-flag').click(); await wait(100)`);
      await shot(B, 'web-10c-song-notes-open-computer.png');
      await B.run(`localStorage.theme = 'light'; applyTheme(); await wait(100)`);
      await shot(B, 'web-10c-song-notes-open-light-computer.png');
      const noteDone = await B.run(`delete localStorage.theme; applyTheme(); $('jam-pins-back').click();
      if (!document.querySelector('.jam-note-pop').matches(':popover-open')) document.querySelector('#jam-flags .jam-flag').click();
      const pop = document.querySelector('.jam-note-pop'), r = { reply: [...pop.querySelectorAll('.jam-note-text')].map((x) => x.textContent).join('|') };
      [...pop.querySelectorAll('button')].find((b) => b.textContent === 'Resolve').click();
      await until(() => jam.song.comments[0].done, 5000); pop.hidePopover(); return r`);
      const noteAfter = await A.run(`await until(() => jam.song.comments[0].done, 5000); await wait(100);
      $('jam-pins-btn').click(); const r = { count: $('jam-pins-count').hidden, faded: document.querySelector('#jam-flags .jam-flag').classList.contains('done'), open: document.querySelectorAll('#jam-pins-list .jam-pin').length };
      document.querySelector('.jam-note-pop').hidePopover(); $('jam-pins').querySelector('input:checked').focus();
      $('jam-dialog').dispatchEvent(new Event('cancel', { cancelable: true })); r.esc = $('jam-pins').hidden && $('jam-dialog').open; // Escape: the panel goes, not the song
      $('jam-close').click(); return r`);
      check(
        'song notes: N over the cycle adds a range note (flag at its start, bands over the lanes, count 1); the phone sees the flag and the Notes list, a click jumps the playhead there and opens it (its @mention lit, Edit only for its writer or an admin); a reply reaches the writer, who resolves it: the count goes, the flag fades, Open lists none',
        noteAdd.open &&
          /^New note · Bar 2 /.test(noteAdd.place) &&
          noteAdd.note.join() === `${noteAdd.bar},${noteAdd.bar},drums too busy here @ann,bob` &&
          Math.abs(noteAdd.flagX - noteAdd.want) <= 1 &&
          noteAdd.bands === 1 &&
          noteAdd.count === '1' &&
          noteSeen.flags === 1 &&
          noteSeen.count === '1' &&
          noteSeen.btn &&
          noteSeen.panel &&
          noteSeen.items.join() === 'drums too busy here @ann' &&
          /^Bar 2 /.test(noteSeen.place) &&
          noteSeen.pos &&
          noteSeen.popped &&
          noteSeen.shown === 'drums too busy here @ann' &&
          noteSeen.me &&
          noteSeen.edit === noteSeen.admin &&
          noteSeen.replies === 2 &&
          noteDone.reply === 'drums too busy here @ann|on it' &&
          noteAfter.count &&
          noteAfter.faded &&
          noteAfter.open === 0 &&
          noteAfter.esc,
        JSON.stringify({ noteAdd, noteSeen, noteDone, noteAfter })
      );
      // the track order, a song edit (rules.js 'order'): bob's bad order is refused with a notice; moveTrack (the grip's path)
      // puts Keys first while bob plays it (Web Audio: the same play, no restart), and ann's song opens in that order (read-only: no grips); Keys deleted again after
      const ordered = await B.run(`send({ t: 'jam', do: 'addtrack', song: jam.song.id, name: 'Keys' }); await until(() => jam.song.tracks.length === 2, 5000);
      const [, keys] = jam.song.tracks, r = {};
      send({ t: 'jam', do: 'order', song: jam.song.id, tracks: [keys.id, keys.id] }); await until(() => /changed meanwhile/.test($('jam-status').textContent), 5000); r.refused = $('jam-status').textContent;
      $('jam-play').click(); await until(() => jam.playing, 5000); const playing = jam.playing;
      moveTrack(keys, 0); r.said = $('jam-status').textContent; await until(() => jam.song.tracks[0].id === keys.id, 5000); await wait(300);
      r.kept = !!playing && jam.playing === playing; $('jam-play').click(); r.stopped = !jam.playing;
      r.order = jam.song.tracks.map((t) => t.name).join(); r.rows = [...document.querySelectorAll('#jam-rows .jam-label')].map((x) => x.value).join(); return r`);
      const orderSeen = await A.run(`document.querySelector('#jams .jam-song').click(); await until(() => jam.song?.tracks.length === 2, 5000);
      const r = { rows: [...document.querySelectorAll('#jam-rows .jam-label')].map((x) => x.value).join(), grips: document.querySelectorAll('#jam-rows .jam-grip').length }; $('jam-close').click(); return r`);
      await B.run(`send({ t: 'jam', do: 'deltrack', song: jam.song.id, track: jam.song.tracks[0].id }); await until(() => jam.song.tracks.length === 1, 5000);`);
      check(
        'jam track order: a bad order is refused with a notice; a move mid-play keeps playing (no restart) and reaches the other tab in that order (no grips read-only)',
        /changed meanwhile/.test(ordered.refused) &&
          /moved to place 1 of 2/.test(ordered.said) &&
          ordered.kept &&
          ordered.stopped &&
          ordered.order === 'Keys,Drone' &&
          ordered.rows === 'Keys,Drone' &&
          orderSeen.rows === 'Keys,Drone' &&
          orderSeen.grips === 0,
        JSON.stringify({ ordered, orderSeen })
      );
      // Web Audio mixes like pf-host: pan a balance (centre unity), mono (L + R) / 2 at unity (not 3 dB down), a clip's fades
      const mixRule = await A.run(`const render = async (stereo, pan) => {
        const ctx = new OfflineAudioContext(2, 128, 48000), buf = new AudioBuffer({ numberOfChannels: 2, length: 128, sampleRate: 48000 });
        buf.getChannelData(0).fill(0.5); buf.getChannelData(1).fill(0.25);
        const c = trackChain(ctx, ctx.destination), src = new AudioBufferSourceNode(ctx, { buffer: buf });
        c.gain.channelCount = stereo ? 2 : 1; [c.l.gain.value, c.r.gain.value] = balance(pan);
        src.connect(c.gain); src.start();
        const out = await ctx.startRendering(); return [out.getChannelData(0)[64], out.getChannelData(1)[64]];
      };
      const fade = async (from) => { // a clip of 1.0 at gain 0.5, fading 32 in and 64 out, from song sample \`from\`
        const ctx = new OfflineAudioContext(1, 128, 48000), buf = new AudioBuffer({ length: 128, sampleRate: 48000 }), c = { start: 0, length: 128, gain: 0.5, fadeIn: 32, fadeOut: 64 };
        buf.getChannelData(0).fill(1);
        const src = new AudioBufferSourceNode(ctx, { buffer: buf });
        src.connect(clipGain(ctx, c, from, 0)).connect(ctx.destination); src.start();
        const out = (await ctx.startRendering()).getChannelData(0);
        return Math.max(...Array.from({ length: 128 - from }, (_, k) => Math.abs(out[from + k] - levelAt(c, from + k))));
      };
      return { stereo: await render(true, 0), mono: await render(false, 0), right: await render(false, 0.5), left: await render(true, -1), fade: [await fade(0), await fade(16), await fade(80)] }`);
      const near = (a, b) => a.every((v, i) => Math.abs(v - b[i]) < 1e-6);
      check(
        "jam (web): Web Audio mixes as pf-host does: mono is (L + R) / 2 at unity, pan a balance; a clip's fades match pf-host's to the sample (also from mid-fade)",
        near(mixRule.stereo, [0.5, 0.25]) && near(mixRule.mono, [0.375, 0.375]) && near(mixRule.right, [0.1875, 0.375]) && near(mixRule.left, [0.5, 0]) && mixRule.fade.every((e) => e < 1e-6),
        JSON.stringify(mixRule)
      );
      // a track's EQ is song data (#515): set in its popover (mixer.js eqControls) it reaches the other member, lights their EQ
      // toggle and shapes the track's chain there (rtc.js eqNodes: playback's and the export's); junk is refused, flat removes it
      const eqSet = await A.run(`document.querySelector('#jams .jam-song').click(); await until(() => jam.song?.tracks.length && document.querySelector('#jam-rows .jam-tog.eq'), 5000);
        const t = jam.song.tracks[0], q = (l) => document.querySelector(\`[aria-label="\${l}"]\`);
        openEq(document.querySelector('#jam-rows .jam-tog.eq'), t); await wait(100);
        const r = { focus: document.activeElement?.getAttribute('aria-label'), name: t.name }, s = q(\`EQ of \${t.name}: low\`);
        s.value = 6; s.dispatchEvent(new Event('input')); s.dispatchEvent(new Event('change'));
        await until(() => jam.song.tracks[0].eq?.low === 6, 5000); r.saved = jam.song.tracks[0].eq; eqPop.hidePopover(); $('jam-close').click(); return r`);
      const eqSeen = await B.run(`await until(() => jam.song?.tracks[0]?.eq?.low === 6, 5000); renderSong(); const t = jam.song.tracks[0];
        const ctx = new OfflineAudioContext(2, 128, 48000), c = trackChain(ctx, ctx.destination); eqApply(c.eq, t.eq, (p, v) => (p.value = v));
        const f = new Float32Array([40, 1000]), m = new Float32Array(2), ph = new Float32Array(2), db = [0, 0];
        for (const n of c.eq) { n.getFrequencyResponse(f, m, ph); m.forEach((x, k) => (db[k] += 20 * Math.log10(x))); }
        const r = { db: db.map((x) => +x.toFixed(2)), lit: document.querySelector('#jam-rows .jam-tog.eq')?.getAttribute('aria-pressed') };
        send({ t: 'jam', do: 'track', song: jam.song.id, track: t.id, eq: 'loud' }); await until(() => /EQ/.test($('jam-status').textContent), 5000); r.refused = $('jam-status').textContent;
        send({ t: 'jam', do: 'track', song: jam.song.id, track: t.id, eq: { low: 0 } }); await until(() => !jam.song.tracks[0].eq, 5000); r.flat = !jam.song.tracks[0].eq; return r`);
      check(
        "jam: a track's EQ is the song's: set in its popover it reaches the other member, lights their EQ toggle and lifts the track's lows there (a 120 Hz shelf, mids untouched); junk refused; flat is none",
        eqSet.focus === `EQ of ${eqSet.name}: high-pass` &&
          JSON.stringify(eqSet.saved) === JSON.stringify({ low: 6, mid: 0, freq: 1000, high: 0, hp: 0 }) &&
          eqSeen.db[0] > 5 &&
          Math.abs(eqSeen.db[1]) < 0.1 &&
          eqSeen.lit === 'true' &&
          /EQ/.test(eqSeen.refused) &&
          eqSeen.flat,
        JSON.stringify({ eqSet, eqSeen })
      );
      // the record lock reaches the web app: a banner, and Record stays off
      await A.run(`$('jams').querySelector('.jam-song').click()`);
      await waitFor(A, `return !!jam.song`); // its doc in: the banner is drawn with it
      await B.run(`send({ t: 'jam', do: 'lock', song: jam.song.id, tracks: [], takes: 1 })`);
      const lockRead = `return { banner: $('jam-lock').textContent, rec: document.querySelector('#jams .jam-rec-dot')?.textContent, lock: recorders(), open: jam.openId, list: jam.list.map((s) => s.id) }`;
      const lockSeen = (await waitFor(A, `if (!$('jam-lock').textContent || !document.querySelector('#jams .jam-rec-dot')) return null; ${lockRead}`)) ?? (await A.run(lockRead));
      await B.run(`send({ t: 'jam', do: 'unlock' })`);
      await waitFor(A, `return !$('jam-lock').textContent`);
      const unlocked = await A.run(`const r = { banner: $('jam-lock').textContent }; $('jam-close').click(); return r`);
      // a play for everyone that lands while the song's close event is still to come (it clears jam.openId): the song opens
      // again and plays, not ended by that event (CI flaked on it: "B's play never echoed")
      await A.run(`$('jams').querySelector('.jam-song').click()`);
      await waitFor(A, 'return !!jam.song');
      const bobId = await B.run('return state.me');
      await A.run(`$('jam-close').click(); gotPlay({ t: 'play', song: jam.openId, from: 0, at: Math.round(roomNow() + 500), id: ${bobId} })`);
      const closing =
        (await waitFor(A, `return together.joined && jamPlaying() && $('jam-dialog').open && !!jam.openId && rtc.playsFor === 'all'`)) ||
        (await A.run(`return { joined: together.joined, playing: jamPlaying(), play: !!together.play, open: jam.openId, dialog: $('jam-dialog').open, playsFor: rtc.playsFor }`));
      await A.run(`endTogether(); $('jam-close').click()`);
      check("jam: a play for everyone arriving as the song closes opens it again and plays (its close event doesn't end it)", closing === true, JSON.stringify(closing));
      check(
        'jam (phone): while someone records (a track lock), the song shows "<name> is recording: the tempo and the meter wait" and the list a REC mark; it goes when they stop',
        /is recording: the tempo and the meter wait for the take/.test(lockSeen.banner) && lockSeen.rec === 'REC' && lockSeen.lock[0]?.recTracks?.length === 0 && unlocked.banner === '',
        JSON.stringify({ lockSeen, unlocked })
      );
      // the Song plays for Everyone (together.js): B picks it in the jam bar and presses Play; A (the web app, jam closed) follows
      // the shared play, its Plays for Everyone meanwhile; B's Stop stops it for both, and A's pick goes back to Just me
      const shared = await B.run(`const pick = $('jam-plays-for'), r = { voice: [state.inVoice], options: [...pick.options].map((o) => o.value + (o.disabled ? '-' : '')).join() };
      pick.value = 'all'; pick.dispatchEvent(new Event('change')); r.picked = rtc.playsFor; $('jam-play').click(); return r`);
      await waitFor(A, `return together.joined && jamPlaying()`, 15000);
      shared.a = await A.run(
        `return { joined: together.joined, playing: jamPlaying(), play: !!together.play, inVoice: state.inVoice, open: jam.openId, list: jam.list.length, playsFor: rtc.playsFor, send: rtc.trackSend }`
      );
      await B.run(`$('jam-play').click()`);
      shared.after = await waitFor(A, `return !together.play && !jamPlaying() && rtc.playsFor`, 5000);
      // B's Stop ends B's play too only when the room relays it back (as for A): A can get there first (CI flaked: "all,all,true")
      const bRead = `return [rtc.playsFor, $('jam-plays-for').value, !!together.play].join()`;
      shared.b = (await waitFor(B, `return !together.play && (() => { ${bRead} })()`, 5000)) || (await B.run(bRead));
      await A.run(`$('jam-dialog').open && $('jam-close').click()`);
      // a pick never outlives the channel: Into the call, Leave: Just me, no track send; picked again out of voice, joining resets it too
      const leftPick = await B.run(`setPlaysFor('call'); $('leave-btn').click(); return [rtc.playsFor, rtc.trackSend].join()`);
      const rejoinedPick = await B.run(`setPlaysFor('call'); $('voice-channel').click(); await until(() => state.inVoice, 10000); return [state.inVoice, rtc.playsFor, rtc.trackSend].join()`);
      await waitFor(A, `return [...rtc.peers.values()].some((p) => p.pc.connectionState === 'connected')`, 15000);
      check(
        "jam: the Song's Plays for goes back to Just me (no track send) on Leave and on joining voice",
        leftPick === 'me,false' && rejoinedPick === 'true,me,false',
        JSON.stringify({ leftPick, rejoinedPick })
      );
      check(
        'jam: the Song plays for Everyone: picked in the jam bar (Into the call disabled without a Low latency input), Play starts it on a web listener (Everyone meanwhile, no track send); Stop stops it for all and the listener goes back to Just me',
        shared.options === 'me,call-,all' &&
          shared.picked === 'all' &&
          shared.a.joined &&
          shared.a.playing &&
          shared.a.playsFor === 'all' &&
          shared.a.send === false &&
          shared.after === 'me' &&
          shared.b === 'all,all,false',
        JSON.stringify(shared)
      );
      // the song's jam voice (voice.js jamVoiceSong): a voice channel inside the song. ann joins it from the song's header: her
      // call with bob (in Lounge) ends, bob's Jams list shows her under the song; bob joins: they talk in there; Leave jam voice
      // takes ann back to Lounge (alone there); a song played for everyone in the jam voice reaches her when she comes back
      // (the room kept it); deleting the song drops both out of voice
      const jv = await B.run('return `jam:${jam.song.id}`');
      const myVoice = (t) => t.run('return state.rawMembers.find((m) => m.id === state.me)?.voice');
      const talking = (t, n) => waitFor(t, `return rtc.peers.size === ${n} && [...rtc.peers.values()].every((p) => p.pc.connectionState === 'connected')`, 15000);
      const jvStart = { a: await myVoice(A), b: await myVoice(B) };
      // jam notifications (#630): both "in the background" with Notification a recorder; bob gets "ann started jamming", ann nothing for her own
      const jamStub = `window.__jt = []; window.__jN = window.Notification; window.__jf = document.hasFocus; document.hasFocus = () => false;
      window.Notification = class { static permission = 'granted'; constructor(t) { __jt.push(t); } close() {} };`;
      await A.run(jamStub);
      await B.run(jamStub);
      const jvLabel = await A.run(`$('jams').querySelector('.jam-song').click(); await wait(300); const t = $('jam-voice').textContent; $('jam-voice').click(); return t`);
      const annIn = await waitFor(
        A,
        `return state.rawMembers.find((m) => m.id === state.me)?.voice === '${jv}' && rtc.peers.size === 0
      && { label: $('jam-voice').textContent, pressed: $('jam-voice').getAttribute('aria-pressed'), title: $('call-title').textContent }`
      );
      const bobSees = await waitFor(
        B,
        `const i = $('jams').querySelector('.jam-voice-item'); return i && /ann/.test(i.nextElementSibling?.textContent) && rtc.peers.size === 0
      && { item: i.textContent, who: i.nextElementSibling.textContent, label: $('jam-voice').textContent }`
      );
      const jamToast = { b: await waitFor(B, `return __jt.find((t) => /jamming/.test(t))`), a: await A.run(`return __jt.filter((t) => /jamming/.test(t))`) };
      const jamUnstub = `window.Notification = __jN; document.hasFocus = __jf;`;
      await A.run(jamUnstub);
      await B.run(jamUnstub);
      check(
        'jam notifications: ann joining the jam voice gives bob (in the background) "ann started jamming on Web jam"; ann gets none for her own',
        jamToast.b === 'ann started jamming on Web jam' && jamToast.a.length === 0,
        JSON.stringify(jamToast)
      );
      await B.run(`$('jam-voice').click()`);
      const inside = (await talking(A, 1)) && (await talking(B, 1)) && (await myVoice(B)) === jv;
      check(
        "jam voice: ann joins the song's jam voice from its header (her Lounge call with bob ends), bob sees her under the song and joins: they talk only in there",
        jvStart.a === 'lounge' &&
          jvStart.b === 'lounge' &&
          jvLabel === 'Join jam voice' &&
          annIn?.label === 'Leave jam voice' &&
          annIn.pressed === 'true' &&
          /Web jam/.test(annIn.title) &&
          bobSees?.item === 'Jam voice' &&
          /^Join jam voice · 1 here$/.test(bobSees.label) &&
          inside,
        JSON.stringify({ jvStart, jvLabel, annIn, bobSees, inside })
      );
      await A.run(`$('jam-voice').click()`); // Leave jam voice: back to Lounge, where nobody is now
      const backOut = await waitFor(A, `return state.rawMembers.find((m) => m.id === state.me)?.voice === 'lounge' && rtc.peers.size === 0 && $('jam-voice').textContent`);
      await B.run("send({ t: 'play', song: jam.song.id, from: 0, at: Math.round(roomNow() + 500), loop: { from: 1, to: 3 } })"); // what the desktop\'s Play sends in a jam voice
      await waitFor(B, 'return together.joined');
      await sleep(1500);
      await A.run(`$('jam-voice').click()`); // a latecomer: the room hands her the song playing, she starts where bob is
      const late = await waitFor(A, `return together.joined && !!jam.playing && { song: together.play.song === jam.openId }`);
      await sleep(500); // started (300 ms ahead)
      if (late) late.pos = await A.run('return nowPos()');
      const bobPos = await B.run('return nowPos()');
      const backIn = (await talking(A, 1)) && (await talking(B, 1));
      check(
        'jam voice: Leave jam voice goes back to Lounge; a latecomer gets the song bob plays for the jam voice and joins it in step; back in there they talk',
        /^Join jam voice/.test(backOut) && late?.song && Math.abs(late.pos - bobPos) < 0.1 * 48000 && backIn,
        JSON.stringify({ backOut, late, bobPos, backIn })
      );
      // one metronome (together.js): while the song plays for everyone Click for everyone is refused; in the jam voice the click
      // is the song's tempo and meter (its fields locked), and follows a change to the song
      const refused = await A.run(`$('together-bpm').value = 150; sendClick(); await wait(500);
      return { click: together.click, status: $('together-status').textContent, go: $('together-go').disabled }`);
      await B.run(`send({ t: 'play' })`);
      await waitFor(A, 'return !together.play');
      await A.run('sendClick()');
      const songClick = await waitFor(B, `return together.click?.bpm === 100 && together.click.beats === 4 && $('together-bpm').disabled && together.click`);
      await B.run(`send({ t: 'jam', do: 'edit', song: jam.song.id, bpm: 110 })`);
      const followed = await waitFor(B, 'return together.click?.bpm === 110 && together.click');
      await A.run(`send({ t: 'click' })`);
      check(
        "one metronome: Click for everyone is refused while a song plays for everyone; in a jam voice it is the song's tempo and follows a change to it",
        !refused.click && /playing for everyone/.test(refused.status) && refused.go && !!songClick && !!followed && (await waitFor(B, 'return !together.click')),
        JSON.stringify({ refused, songClick, followed })
      );
      // the song's own chat (chat.js song chat, channel jam:<song>): ann (the phone) opens the song and posts from its Chat panel,
      // bob sees the dot in the Jams list and the count on Chat, opens the panel and reads it, replies, ann reacts, bob shares a
      // spot into it; the panel takes the phone's song view with a back button; reopening the song brings its history
      await A.run('document.hasFocus = () => true');
      await B.run('document.hasFocus = () => true'); // headless tabs: read only once looked at
      const sc = await A.run(`$('jam-dialog').close(); $('jams').querySelector('.jam-song').click();
      await until(() => !(!jam.song || !songChats.has('${jv}')), 5000);
      $('jam-chat-btn').click(); await wait(200);
      const p = $('jam-chat').getBoundingClientRect(), d = $('jam-dialog').getBoundingClientRect();
      const r = { got: songChats.has('${jv}'), label: $('jam-chat-btn').textContent, pressed: $('jam-chat-btn').getAttribute('aria-pressed'), placeholder: $('jam-chat-input').placeholder,
        note: $('jam-chat').querySelector('#jam-chat-note').hidden, fills: p.left <= d.left + 1 && p.width >= d.width - 1 && p.top <= d.top + 1 && p.bottom >= d.bottom - 1 && d.width <= 390,
        back: $('jam-chat-back').checkVisibility(), bell: $('jam-chat-bell').getAttribute('aria-label') ?? $('jam-chat-bell').title };
      $('jam-chat-input').value = 'that bridge needs a fill'; $('jam-chat-input').dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }));
      await until(() => $('jam-chat-list').textContent.includes('bridge'), 5000);
      r.drawn = $('jam-chat-list').textContent.includes('bridge'); r.cleared = $('jam-chat-input').value === ''; r.main = $('messages').textContent.includes('that bridge needs a fill'); return r`); // the whole text: the link preview check posts 'the bridge …' in #general
      await shot(A, 'web-10k-jam-chat-phone.png');
      const bobDot = await waitFor(
        B,
        `const s = $('jams').querySelector('.jam-song'); return s?.querySelector('.jam-chat-dot') && !$('jam-chat-count').hidden
      && { count: $('jam-chat-count').textContent, title: $('jam-chat-btn').title, channels: state.channels.join() }`
      );
      const bobRead = await B.run(`$('jam-chat-btn').click(); await wait(300);
      return { text: [...$('jam-chat-list').querySelectorAll('li p')].map((p) => p.textContent).join('|'), count: $('jam-chat-count').hidden, dot: !!$('jams').querySelector('.jam-chat-dot'), unread: unread.has('${jv}') }`);
      check(
        'song chat: ann opens the song and posts from its Chat (Enter sends; not in the channel), bob sees a dot on the song and a count on Chat, opens it and reads it (the count and dot go)',
        sc.got &&
          /^Chat/.test(sc.label) &&
          sc.pressed === 'true' &&
          sc.placeholder === 'Message Web jam' &&
          sc.note &&
          sc.drawn &&
          sc.cleared &&
          !sc.main &&
          bobDot?.count === '1' &&
          !bobDot.channels.includes('jam:') &&
          bobRead.text === 'that bridge needs a fill' &&
          bobRead.count &&
          !bobRead.dot &&
          !bobRead.unread,
        JSON.stringify({ sc, bobDot, bobRead })
      );
      // a song chat @mention while away: a toast and a count on the song in the Jams list, like a channel; muted: neither, the dot stays
      const smute = await B.run(`const c = '${jv}', shown = [], N = window.Notification, f = document.hasFocus; toastAt.clear();
      window.Notification = class { static permission = 'granted'; constructor(t) { shown.push(t); } close() {} }; document.hasFocus = () => false;
      const msg = (text) => ({ from: 9999, name: 'zed', text, channel: c, ts: Date.now() }), badge = () => $('jams').querySelector('.jam-song .badge')?.textContent ?? null;
      noteChat(msg('@everyone fill it')); const r = { toasts: shown.length, badge: badge() };
      localStorage[roomMuteKey() + ':' + c] = '0'; toastAt.clear(); noteChat(msg('@everyone again'));
      r.muted = { toasts: shown.length, badge: badge(), dot: !!$('jams').querySelector('.jam-chat-dot') };
      delete localStorage[roomMuteKey() + ':' + c]; window.Notification = N; document.hasFocus = f; unread.delete(c); paintUnread(); return r`);
      check(
        'song chat: an @mention while away notifies and counts on the song in the Jams list; the song chat muted, no notification and no unread look (#744)',
        smute.toasts === 1 && smute.badge === '1' && smute.muted.toasts === 1 && smute.muted.badge === null && !smute.muted.dot,
        JSON.stringify(smute)
      );
      check(
        "song chat at 390 px: the panel takes the song's view, with a back button and its own bell (All messages by default)",
        sc.fills && sc.back && /All messages/.test(sc.bell),
        JSON.stringify(sc)
      );
      const replied = await B.run(`startReply(state.history['${jv}'].at(-1)); const bar = !$('jam-chat-reply').hidden && $('jam-chat-reply-name').textContent;
      $('jam-chat-input').value = 'on it'; $('jam-chat-form').requestSubmit(); return { bar, gone: $('jam-chat-reply').hidden }`);
      const annReply = await waitFor(
        A,
        `const li = [...$('jam-chat-list').children].find((x) => x.textContent.includes('on it')); return li?.querySelector('.reply-quote') && { quote: li.querySelector('.reply-quote').textContent, id: Number(li.dataset.id) }`
      );
      if (annReply) await A.run(`send({ t: 'react', channel: '${jv}', id: ${annReply.id}, emoji: '🔥' })`);
      const bobReact = await waitFor(B, `return $('jam-chat-list').querySelector('.reactions')?.textContent`);
      check(
        "song chat: bob replies from the panel's reply bar, ann sees the quote, ann's reaction shows on bob's panel",
        replied.bar === 'ann' && replied.gone && /bridge/.test(annReply?.quote) && /🔥/.test(bobReact),
        JSON.stringify({ replied, annReply, bobReact })
      );
      const spot = await B.run(`shareSpot(2); return $('jam-status').textContent`);
      const annSpot = await waitFor(A, `return $('jam-chat-list').querySelector('.jam-link')?.textContent`);
      await sleep(300);
      await shot(B, 'web-10j-jam-chat-computer.png');
      // reopened as a device that never saw this chat (no seen, nothing live this session): its history comes, none of it unread
      const reopened = await B.run(`openSongChat(false); $('jam-dialog').close(); delete seen['${jv}']; firstLive.delete('${jv}'); unread.delete('${jv}'); paintUnread(); state.history['${jv}'] = [];
      const title = document.title; $('jams').querySelector('.jam-song').click();
      await until(() => (state.history['${jv}']?.length ?? 0) >= 3, 5000);
      await wait(200);
      const r = { n: state.history['${jv}'].length, unread: unread.has('${jv}'), count: $('jam-chat-count').hidden, dot: !!$('jams').querySelector('.jam-chat-dot'), title: document.title === title, seen: seen['${jv}'] === state.history['${jv}'].at(-1).ts };
      $('jam-chat-btn').click(); await wait(200);
      return { ...r, panel: !$('jam-chat').hidden, items: $('jam-chat-list').querySelectorAll('li[data-id]').length }`);
      const backBtn = await A.run(`$('jam-chat-back').click(); return { hidden: $('jam-chat').hidden, focus: document.activeElement === $('jam-chat-btn') }`);
      check(
        "song chat: Share this spot posts to the song's chat while its panel is open; reopening the song brings its history (none unread on a device that never saw it: no count, dot or title change); the phone's back button closes the panel",
        /song's chat/.test(spot) &&
          !!annSpot &&
          reopened.n === 3 &&
          !reopened.unread &&
          reopened.count &&
          !reopened.dot &&
          reopened.title &&
          reopened.seen &&
          reopened.panel &&
          reopened.items === 3 &&
          backBtn.hidden &&
          backBtn.focus,
        JSON.stringify({ spot, annSpot, reopened, backBtn })
      );
      // a search hit on an old song chat message, a picture below it (its size unknown till it loads): the song and its chat open
      // on that message, and it stays in view once the picture loads (the history coming and the picture don't pull to the bottom)
      await A.run(`const say = (text) => send({ t: 'chat', channel: '${jv}', text });
      say('the old take was better'); await wait(300); say('https://example.com/pic-old.gif'); await wait(300);
      for (let i = 0; i < 8; i++) { say(Array.from({ length: 6 }, (_, j) => \`filler \${i}.\${j}\`).join(String.fromCharCode(10))); await wait(300); }`);
      await waitFor(B, `return state.history['${jv}']?.length >= 13`);
      const found = await B.run(`$('jam-dialog').close(); await wait(100);
      $('search-btn').click(); $('search-input').value = 'old take'; runSearch();
      await until(() => $('search-results').querySelector('.search-go'), 5000);
      const go = $('search-results').querySelector('.search-go'), label = go?.textContent; go?.click();
      const list = $('jam-chat-list'), pic = () => list.querySelector('img[src*="pic-old"]');
      await until(() => pic()?.naturalWidth && jam.song && songChatAt === 0, 5000);
      await wait(300);
      const li = [...list.children].find((x) => x.textContent.includes('old take was better')), a = li?.getBoundingClientRect(), b = list.getBoundingClientRect();
      return { label, panel: !$('jam-chat').hidden, closed: !$('search-dialog').open, loaded: !!pic()?.naturalWidth, inView: !!a && a.top >= b.top - 1 && a.bottom <= b.bottom + 1,
        flash: !!li?.classList.contains('flash'), bottom: atBottom(list) }`);
      check(
        'song chat: a search hit opens the song on that message, which stays in view after a picture below it loads (not pulled to the bottom)',
        /^♫ Web jam/.test(found.label) && found.panel && found.closed && found.loaded && found.inView && found.flash && !found.bottom,
        JSON.stringify(found)
      );
      // a song chat in its jam voice, the window not focused: its bell on Only @mentions, neither ann's own message (sent
      // just after coming back from idle: a roster) nor bob's without an @mention makes a sound on ann's app. Then bob as
      // ann's other device (one account, #560; the bell on All messages): her own message from there makes none either.
      const quiet = await A.run(`window.__cues = []; window.__cueNow = playCue; playCue = (k) => __cues.push(k); document.hasFocus = () => false;
      levels['${jv}'] = 'mentions'; pingAt = 0; idle = true; sendStatus(); await wait(500);
      dispatchEvent(new KeyboardEvent('keydown', { key: 'a' })); send({ t: 'chat', channel: '${jv}', text: 'mine, no sound' }); await wait(1500);
      return { voice: state.voice, level: levelOf('${jv}'), idle }`);
      await B.run(`send({ t: 'chat', channel: '${jv}', text: 'not for ann' })`);
      quiet.got = await waitFor(A, `return state.history['${jv}'].some((m) => m.text === 'not for ann')`);
      await sleep(1500);
      quiet.cues = await A.run(`const c = __cues.join(); levels['${jv}'] = 'all'; pingAt = 0; state.members.forEach((m) => (m.who = 'a:e2e-one-account')); return c`);
      await B.run(`send({ t: 'chat', channel: '${jv}', text: 'from my other device' })`);
      quiet.other = await waitFor(A, `return state.history['${jv}'].some((m) => m.text === 'from my other device')`);
      await sleep(500);
      quiet.otherCues = await A.run(`const c = __cues.join(); playCue = __cueNow; document.hasFocus = () => true; delete levels['${jv}']; return c`);
      check(
        "song chat on Only @mentions: no sound for your own message (just back from idle) or another's without an @mention; none for your own from your other device",
        quiet.voice === jv && quiet.level === 'mentions' && !quiet.idle && quiet.got && quiet.cues === '' && quiet.other && quiet.otherCues === '',
        JSON.stringify(quiet)
      );
      await B.run(`send({ t: 'jam', do: 'delsong', song: jam.song.id }); await wait(600)`);
      await B.run(`send({ t: 'chat', channel: '${jv}', text: 'still there?' })`);
      await sleep(600);
      const chatGone = {
        a: await A.run(`return !('${jv}' in state.history) && !unread.has('${jv}')`),
        b: await B.run(`return state.history['${jv}'] === undefined && !$('jams').querySelector('.jam-chat-dot')`)
      };
      check('song chat: deleting the song deletes its chat (forgotten in each app; a message to it is dropped by the room)', chatGone.a && chatGone.b, JSON.stringify(chatGone));
      await A.run('delete document.hasFocus');
      await B.run('delete document.hasFocus');
      check(
        "jam: deleting the song closes it for its maker and empties everyone's list; nothing went to chat (but a spot shared on purpose)",
        (await B.run(`return !$('jam-dialog').open && !jam.list.length`)) &&
          (await A.run(`return !jam.list.length && ![...document.querySelectorAll('#messages li:not(.notice)')].some((li) => /jam/i.test(li.textContent) && !li.querySelector('.jam-link'))`))
      );
      const dropped = { a: await waitFor(A, "return !state.inVoice && $('messages').textContent.includes('left its jam voice')"), b: await waitFor(B, 'return !state.inVoice') };
      check('jam voice: deleting the song drops everyone in its jam voice out of voice, saying why', dropped.a && dropped.b, JSON.stringify(dropped));
      await A.run(`$('voice-channel').click(); if (!state.inVoice) $('voice-cards').querySelector('.picked .join').click()`);
      await B.run(`$('voice-channel').click()`);
      check('and both are back in Lounge together', (await talking(A, 1)) && (await talking(B, 1)));
    } // jam1
    if (mine('jam2')) {
      check.quiet = false;
      // the timeline at a computer's size with a made-up song (no audio: made-up waveform peaks): track colors (own and by
      // name), regions (one faded in and out, one at −6 dB), a loop take's passes, a muted track, the cycle, a selection; then zoom, the brace, selection, lazy waveforms
      await B.cdp('Emulation.setDeviceMetricsOverride', { width: 1440, height: 900, deviceScaleFactor: 1, mobile: false });
      await B.run(`const R = 48000, bpm = 96, bar = R * 60 / bpm * 4;
      const peaks = (n, f) => Float32Array.from({ length: n }, (_, i) => Math.abs(Math.sin(i / f)) * (0.25 + 0.7 * Math.abs(Math.sin(i / (f * 9)))) * (0.75 + 0.25 * Math.sin(i * 1.7)));
      const clip = (id, start, bars, more = {}) => { jam.peaks.set('b' + id, peaks(Math.ceil(bars * bar / 240) + 1, 2 + (id % 4))); return { id, blob: 'b' + id, ext: 'wav', by: 'ann', size: 1, ts: 0, start: Math.round(start * bar), in: 0, length: Math.round(bars * bar), ...more }; };
      const track = (id, name, by, clips, more = {}) => ({ id, name, by, gain: 1, pan: 0, stereo: true, mute: false, clips, ...more });
      const pass = (k) => ({ in: Math.round(k * 2 * bar), start: Math.round(4 * bar), length: Math.round(2 * bar) });
      window.shotSong = { id: 'shot', name: 'Sunday groove', bpm, beats: 4, by: 'bob', ts: 0, changed: 1, next: 99, tracks: [
        track('t1', 'Drums', 'bob', [clip(1, 0, 16)], { color: 0 }),
        track('t2', 'Bass', 'ann', [clip(2, 0, 7.5), clip(3, 8, 8, { fadeIn: Math.round(bar), fadeOut: Math.round(bar / 2) })], { color: 6 }),
        track('t3', 'Rhythm guitar', 'bob', [clip(4, 4, 2, { in: Math.round(4 * bar), lanes: [pass(0), pass(1), pass(2)], lane: 2,
          comp: [{ lane: 2, from: 0 }, { lane: 0, from: bar / 2 }, { lane: 1, from: bar }, { lane: 2, from: 1.5 * bar }] }), clip(5, 8, 4)]),
        track('t4', 'Lead', 'cat', [clip(6, 10, 5.5), clip(9, 60, 64)], { pan: -0.3, color: 9 }),
        track('t5', 'Keys', 'dan', [clip(7, 2, 10)], { mute: true }),
        track('t6', 'Vocals', 'eve', [clip(8, 6, 9, { gain: 0.5 })], { color: 2 })] };
      jam.peaks.set('b4', peaks(Math.ceil(6 * bar / 240) + 1, 3)); // the loop take's file: its three passes
      await openSong('shot', shotSong); jam.loop = { on: true, from: 5, to: 9 }; loopChanged(); select(shotSong.tracks[2].clips[1], false);
      jam.pos = 6.5 * bar; paintHead();`);
      await sleep(500);
      await shot(B, 'web-10b-jam-timeline-computer.png');
      // #643 transfers in place: Bass's second region still downloading (no waveform yet, 40% of its file in), your take on
      // its way up onto Vocals (60%) and one queued onto a new track: the region's shimmer and label, the headers' rings, the
      // ghosts, the chip and its list; all gone once done. Nothing in the status line.
      const xfer = await B.run(`const pk = jam.peaks.get('b3'); jam.peaks.delete('b3'); jam.loading.set('b3', 0.4);
        jam.sending.set('x1', { song: 'shot', track: 't6', start: 0, length: 48000 * 5, p: 0.6, wait: false });
        jam.sending.set('x2', { song: 'shot', track: undefined, start: 240000, length: 48000 * 5, p: null, wait: true });
        paintTransfers(); await wait(100);
        const row = (id) => document.querySelector('#jam-rows .jam-row[data-id="' + id + '"]'), box = row('t2').querySelectorAll('.jam-clip')[1];
        const r = { loading: box.classList.contains('loading'), label: box.getAttribute('aria-label'), ring: row('t2').querySelector('.jam-busy:not([hidden])')?.title,
          up: row('t6').querySelector('.jam-fly')?.getAttribute('aria-label'), upRing: row('t6').querySelector('.jam-busy:not([hidden])')?.title,
          wait: document.querySelector('#jam-rows > .jam-drop-new .jam-fly')?.getAttribute('aria-label'), chip: $('jam-loading').hidden ? '' : $('jam-loading').textContent,
          rings: document.querySelectorAll('#jam-rows .jam-busy:not([hidden])').length, status: $('jam-status').textContent };
        $('jam-loading').click(); r.list = [...menu.querySelectorAll('button')].map((b) => b.textContent.trim() + ' ' + (b.dataset.hint ?? '')); menu.hidePopover();
        window.xferUndo = () => { jam.peaks.set('b3', pk); jam.loading.delete('b3'); jam.sending.clear(); paintTransfers(); }; return r`);
      await shot(B, 'web-10m-jam-transfers-computer.png');
      await B.run(`localStorage.theme = 'light'; applyTheme(); await wait(100)`);
      await shot(B, 'web-10m-jam-transfers-light-computer.png');
      const xferDone = await B.run(`delete localStorage.theme; applyTheme(); xferUndo(); await wait(50);
        return [document.querySelectorAll('#jam-rows :is(.jam-clip.loading, .jam-fly, .jam-busy:not([hidden])), #jam-rows > .jam-drop-new').length, $('jam-loading').hidden, document.querySelectorAll('#jam-rows .jam-clip')[2].getAttribute('aria-label')]`);
      check(
        "jam transfers in place (#643): a region still downloading shimmers and says how far in its label, its header has a ring; your take uploading is a ghost on its track (its header's ring says so), a queued one waits on a New track row; a chip counts the takes still loading and lists them; nothing in the status line; all gone once done",
        xfer.loading &&
          /, downloading, 40%$/.test(xfer.label) &&
          xfer.ring === 'Downloading a take, 40%' &&
          xfer.up === 'Your take, uploading, 60%' &&
          xfer.upRing === 'Uploading your take, 60%' &&
          xfer.wait === 'Your take, waiting to upload' &&
          xfer.chip === '1 take still loading' &&
          xfer.rings === 2 &&
          xfer.list?.length === 1 &&
          /^Bass · ann/.test(xfer.list[0]) &&
          /40%$/.test(xfer.list[0]) &&
          !xfer.status &&
          xferDone[0] === 0 &&
          xferDone[1] === true &&
          !/downloading/.test(xferDone[2]),
        JSON.stringify({ xfer, xferDone })
      );
      // #745 track heights: S M L XL (the segments beside − +) size every row, head and lane alike, and the waveforms redraw
      // at the new height; at each no two of a head's controls cross or leave it; a track's bottom edge dragged sizes only it,
      // a double-click puts it back; Shift+Z fits every track in the window; Alt + wheel steps a size; they come back when the
      // song opens again
      const hRead = `const rows = () => [...document.querySelectorAll('#jam-rows > .jam-row')], seg = (k) => document.querySelector('.jam-heights input[value="' + k + '"]');
      const hs = () => rows().map((x) => Math.round(x.querySelector('.jam-lane').getBoundingClientRect().height) + '/' + Math.round(x.querySelector('.jam-head-cell').getBoundingClientRect().height)).join();
      const cross = (a, b) => a.left < b.right - 0.5 && b.left < a.right - 0.5 && a.top < b.bottom - 0.5 && b.top < a.bottom - 0.5;
      const overlap = () => rows().flatMap((x) => { const h = x.querySelector('.jam-head-cell').getBoundingClientRect(), r = [...x.querySelectorAll('.jam-head-cell :is(input, button, [role="slider"], .jam-in)')].filter((y) => y.checkVisibility()).map((y) => [y.getAttribute('aria-label') || y.className, y.getBoundingClientRect()]);
        return r.flatMap(([n, a], i) => [...(a.left < h.left - 0.5 || a.right > h.right + 0.5 || a.top < h.top - 0.5 || a.bottom > h.bottom + 0.5 ? [n + ' out'] : []), ...r.slice(i + 1).filter(([, b]) => cross(a, b)).map(([m]) => n + '/' + m)]); });
      const canvas = () => document.querySelector('#jam-rows .jam-clip canvas');`;
      const hSizes = {};
      for (const k of ['S', 'M', 'L', 'XL']) {
        hSizes[k] = await B.run(`${hRead} seg('${k}').click(); await new Promise((res) => setTimeout(res, 150)); const c = canvas();
        return { rows: hs(), drawn: c.height === Math.round(c.offsetHeight * devicePixelRatio) && c.offsetHeight > 0, overlap: overlap() }`);
        await shot(B, `web-10k-jam-height-${k}.png`);
      }
      const hEdit = await B.run(`${hRead} seg('M').click(); const g = rows()[1].querySelector('.jam-head-cell .jam-hgrip').getBoundingClientRect();
      const box = (s) => document.querySelector(s).getBoundingClientRect(), c = box('.jam-corner'), z = [box('.jam-heights'), box('#jam-zoom-out'), box('#jam-zoom-in')];
      return { x: g.left + 40, y: g.top + 1, corner: z.every((a, i) => a.left >= c.left && a.right <= c.right && z.slice(i + 1).every((b) => !cross(a, b))) }`);
      const hMouse = (type, y, clickCount = 1) => B.cdp('Input.dispatchMouseEvent', { type, x: hEdit.x, y, button: 'left', buttons: type === 'mouseReleased' ? 0 : 1, clickCount });
      await hMouse('mousePressed', hEdit.y);
      for (const dy of [20, 60, 70]) await hMouse('mouseMoved', hEdit.y + dy);
      await hMouse('mouseReleased', hEdit.y + 70);
      hEdit.dragged = await B.run(`${hRead} return hs()`);
      await hMouse('mousePressed', hEdit.y + 70);
      await hMouse('mouseReleased', hEdit.y + 70);
      await hMouse('mousePressed', hEdit.y + 70, 2);
      await hMouse('mouseReleased', hEdit.y + 70, 2);
      Object.assign(
        hEdit,
        await B.run(`${hRead} const r = { reset: hs() }; seg('XL').click(); $('jam-ruler-canvas').dispatchEvent(new KeyboardEvent('keydown', { key: 'Z', shiftKey: true, bubbles: true }));
        const box = $('jam-tracks').getBoundingClientRect(); r.fit = document.querySelector('.jam-heights').value; r.fits = rows().every((x) => x.getBoundingClientRect().bottom <= box.bottom);
        const at = rows()[0].querySelector('.jam-lane').getBoundingClientRect(); return { ...r, x: at.left + 200, y: at.top + 20 }`)
      );
      await B.cdp('Input.dispatchMouseEvent', { type: 'mouseWheel', x: hEdit.x, y: hEdit.y, deltaX: 0, deltaY: -100, modifiers: 1 });
      Object.assign(
        hEdit,
        await B.run(`${hRead} const r = { wheel: document.querySelector('.jam-heights').value }; seg('S').click(); rows()[2].querySelector('.jam-lane .jam-hgrip').dispatchEvent(new PointerEvent('pointerdown', { button: 0, clientY: 0, bubbles: true }));
        window.dispatchEvent(new PointerEvent('pointermove', { clientY: 100 })); window.dispatchEvent(new PointerEvent('pointerup', {}));
        closeSong(); await openSong('shot', shotSong); await new Promise((res) => setTimeout(res, 200)); r.reopened = [document.querySelector('.jam-heights').value, hs()].join(' '); seg('S').click(); r.same = hs(); seg('L').click(); r.preset = hs();
        localStorage.removeItem(Object.keys(localStorage).find((k) => k.startsWith('jamH:') && k.endsWith(':shot'))); jam.hFor = null; renderSong(); r.back = hs();
        jam.loop = { on: true, from: 5, to: 9 }; loopChanged(); select(shotSong.tracks[2].clips[1], false); jam.pos = 6.5 * bar(); paintHead(); return r`)
      );
      const hWant = (h) => Array(6).fill(`${h}/${h}`).join();
      check(
        'jam track heights (#745): S M L XL (beside − + in the ruler corner, apart) size every row (lanes and heads), the waveforms redraw, no head control overlaps; a dragged edge sizes one track, a double-click resets it, and S M L XL (even the one already picked) size it again with the rest; Shift+Z fits them all; Alt + wheel steps; they come back on reopening',
        hEdit.corner &&
          ['S', 'M', 'L', 'XL'].every((k) => hSizes[k].rows === hWant({ S: 56, M: 96, L: 150, XL: 215 }[k]) && hSizes[k].drawn && !hSizes[k].overlap.length) &&
          hEdit.dragged === ['96/96', '166/166', ...Array(4).fill('96/96')].join() &&
          hEdit.reset === hWant(96) &&
          hEdit.same === hWant(56) && // S again, after one track was dragged: that track goes back to S too
          hEdit.preset === hWant(150) &&
          hEdit.fit !== 'XL' &&
          hEdit.fits &&
          hEdit.wheel === ['S', 'M', 'L', 'XL'][['S', 'M', 'L', 'XL'].indexOf(hEdit.fit) + 1] &&
          hEdit.reopened === `S ${['56/56', '56/56', '156/156', '56/56', '56/56', '56/56'].join()}` &&
          hEdit.back === hWant(96),
        JSON.stringify({ hSizes, hEdit })
      );
      // the pan dial: on the made-up song's Lead (-30%) it reads out and is disabled (read-only here); a live one (the desktop's wiring, on a stand-in track) answers real keys, a double-click and a drag
      const panHead = await B.run(`const k = [...document.querySelectorAll('#jam-rows .jam-pan')][3]; k.focus();
      return { role: k.getAttribute('role'), label: k.getAttribute('aria-label'), now: k.getAttribute('aria-valuenow'), min: k.getAttribute('aria-valuemin'), max: k.getAttribute('aria-valuemax'), text: k.getAttribute('aria-valuetext'), off: k.getAttribute('aria-disabled'), all: document.querySelectorAll('#jam-rows .jam-pan').length === shotSong.tracks.length, noSlider: !document.querySelector('#jam-rows input.jam-pan') }`);
      check(
        'jam: each track header has a pan dial (role slider, Pan of <name>, -100…100, valuetext), disabled in the read-only web app',
        panHead.role === 'slider' &&
          panHead.label === 'Pan of Lead' &&
          panHead.now === '-30' &&
          panHead.min === '-100' &&
          panHead.max === '100' &&
          panHead.text === '30% left' &&
          panHead.off === 'true' &&
          panHead.all &&
          panHead.noSlider,
        JSON.stringify(panHead)
      );
      await shot(B, 'web-10j-jam-pan-dial-computer.png'); // the dial on the header, focused: its value beside it
      const live = await B.run(`window.kt = { pan: 0 }; window.kd = { live: 0, done: [] };
      const host = el('div', { id: 'knob-test', style: 'position: fixed; left: 700px; top: 300px; z-index: 99; --c: #5865f2' }, knob('jam-pan', -100, 100, 0, 'Pan of Test', (v) => panText(v / 100), (v) => { kt.pan = v / 100; kd.live++; }, (v) => kd.done.push(v), false));
      $('jam-dialog').append(host); const k = host.firstChild; k.focus(); const r = k.getBoundingClientRect(); return { x: r.left + r.width / 2, y: r.top + r.height / 2 }`);
      const kkey = async (key, code, vk, modifiers = 0) => {
        for (const type of ['keyDown', 'keyUp']) await B.cdp('Input.dispatchKeyEvent', { type, key, code, windowsVirtualKeyCode: vk, modifiers });
      };
      const kread = () => B.run(`const k = document.querySelector('#knob-test .jam-pan'); return [k.getAttribute('aria-valuenow'), k.getAttribute('aria-valuetext'), kt.pan * 100].join('|')`);
      // the ruler is the playhead's slider: → a beat, Shift + → a bar, Home the start (the made-up song: 4 beats, at bar 7 beat 3)
      const rulerRead = () => B.run(`const r = $('jam-ruler-canvas'); return [r.getAttribute('aria-valuetext'), Math.round(jam.pos / beat())].join('|')`);
      const rk = [await B.run(`const r = $('jam-ruler-canvas'); r.focus(); return [r.getAttribute('role'), r.tabIndex, r.getAttribute('aria-label'), r.getAttribute('aria-valuetext')].join('|')`)];
      await kkey('ArrowRight', 'ArrowRight', 39);
      rk.push(await rulerRead());
      await kkey('ArrowRight', 'ArrowRight', 39, 8);
      rk.push(await rulerRead());
      await kkey('ArrowLeft', 'ArrowLeft', 37);
      rk.push(await rulerRead());
      await kkey('Home', 'Home', 36);
      rk.push(await rulerRead());
      await B.run(`jam.pos = 6.5 * bar(); paintHead(); $('knob-test').firstChild.focus()`);
      check(
        "jam: the ruler is the playhead's slider: focused, → a beat, Shift + → a bar, ← a beat, Home the start; said as bar and beat",
        rk.join() === 'slider|0|Playhead|bar 7, beat 3,bar 7, beat 4|27,bar 8, beat 1|28,bar 7, beat 4|27,bar 1, beat 1|0',
        JSON.stringify(rk)
      );
      const ks = [];
      await kkey('ArrowUp', 'ArrowUp', 38);
      ks.push(await kread());
      await kkey('ArrowLeft', 'ArrowLeft', 37);
      await kkey('ArrowLeft', 'ArrowLeft', 37);
      await kkey('ArrowDown', 'ArrowDown', 40, 8);
      ks.push(await kread()); // 5, then 0, -5 and Shift: -1
      await kkey('PageUp', 'PageUp', 33);
      ks.push(await kread());
      await kkey('Home', 'Home', 36);
      ks.push(await kread());
      await kkey('End', 'End', 35);
      ks.push(await kread());
      const mouse = (type, y, clickCount = 0) => B.cdp('Input.dispatchMouseEvent', { type, x: live.x, y, button: 'left', buttons: type === 'mouseReleased' ? 0 : 1, clickCount });
      await mouse('mousePressed', live.y, 2);
      await mouse('mouseReleased', live.y, 2);
      ks.push(await kread()); // double-click: centre
      await mouse('mousePressed', live.y, 1);
      await mouse('mouseMoved', live.y - 25);
      await mouse('mouseMoved', live.y - 50);
      await mouse('mouseReleased', live.y - 50, 1);
      ks.push(await kread()); // up 50 px: right
      await B.cdp('Input.dispatchMouseEvent', { type: 'mouseWheel', x: live.x, y: live.y, deltaX: 0, deltaY: -100 });
      ks.push(await kread()); // a notch up while focused: +5
      await B.cdp('Input.dispatchMouseEvent', { type: 'mouseWheel', x: live.x, y: live.y, deltaX: 0, deltaY: 0 }); // no direction: nothing
      await sleep(450); // the wheel's edit is sent once, after it stops
      const done = await B.run('return kd.done.join()');
      check(
        'jam: the pan dial answers arrows, Page keys, Home/End, a double-click (centre), a drag and a wheel notch, in t.pan and aria-valuenow',
        ks.join(' ') === '5|5% right|5 -6|6% left|-6 19|19% right|19 -100|100% left|-100 100|100% right|100 0|Centre|0 70|70% right|70 75|75% right|75' && done.endsWith(',0,70,75'),
        ks.join(' ') + ' done=' + done
      );
      await B.run(`document.getElementById('knob-test').remove()`);
      await B.run(`document.body.classList.remove('web'); $('jam-settings').click()`);
      await sleep(300);
      await shot(B, 'web-10c-jam-desktop-controls-computer.png'); // the desktop-only parts shown (disabled here: this is the web app)
      if (SHOTS) {
        // a region's Gain… and fades (the desktop's ⋯ menu; here it sends nothing: read-only)
        await B.run(`$('jam-settings-pop').hidePopover(); const t = shotSong.tracks[5]; openEdit(document.querySelector('[data-f="clip-8"]'), t, t.clips[0], 'gain')`);
        await sleep(300);
        await shot(B, 'web-10e-jam-gain-computer.png');
        await B.run(`document.querySelector('.jam-edit').hidePopover()`);
      }
      // the control bar on one row and the timeline filling the window (the desktop's parts shown), at the song window's sizes:
      // a big screen, its default 1200×760, its 720×420 minimum, and tall
      await B.run(`$('jam-settings-pop').hidePopover()`);
      const fits = {};
      // the bar's left side (Play, Plays for, Record, its arms and reason) ends before the LCD starts
      const LCD_CLEAR = `const leftOfLcd = () => Math.max(...[...document.querySelectorAll('.jam-tp-left > *, .jam-recbox > *')].filter((e) => e.checkVisibility()).map((e) => e.getBoundingClientRect().right))
      <= document.querySelector('.jam-lcd').getBoundingClientRect().left + 0.5;`;
      for (const [w, h, name] of [
        [1440, 900, 'web-10g-jam-bar-1440.png'],
        [1200, 760, 'web-10g-jam-bar-1200.png'],
        [720, 420, 'web-10g-jam-bar-720.png'],
        [1200, 1300, 'web-10h-jam-tall.png']
      ]) {
        await B.cdp('Emulation.setDeviceMetricsOverride', { width: w, height: h, deviceScaleFactor: 1, mobile: false });
        await sleep(300);
        fits[`${w}x${h}`] =
          await B.run(`${LCD_CLEAR} const bar = document.querySelector('.jam-transport').getBoundingClientRect(), box = $('jam-tracks').getBoundingClientRect(), d = $('jam-dialog').getBoundingClientRect();
        const parts = [...document.querySelectorAll('.jam-transport :is(button, input)')].filter((e) => e.checkVisibility()).map((e) => e.getBoundingClientRect());
        const rows = [...document.querySelectorAll('#jam-tracks > *')].filter((e) => e.checkVisibility()), last = rows.at(-1).getBoundingClientRect();
        // one row: every control inside the bar and on screen, all of them side by side (each overlaps every other's height)
        return { oneRow: parts.every((p) => p.top >= bar.top && p.bottom <= bar.bottom && p.left >= 0 && p.right <= innerWidth) && Math.max(...parts.map((p) => p.top)) < Math.min(...parts.map((p) => p.bottom)),
          apart: leftOfLcd(), // Record (and Plays for, the arms) never over the LCD: it once sat on TIME
          filled: Math.abs(box.bottom - d.bottom) <= 1 && Math.abs(d.bottom - innerHeight) <= 1 && last.bottom >= box.top + $('jam-tracks').clientHeight - 1, height: Math.round(bar.height),
          // each track header within its lane's height, its name whole (it once shared a row with M S R: "alice's tra…")
          heads: [...document.querySelectorAll('#jam-rows .jam-row')].every((r) => r.querySelector('.jam-head-cell').offsetHeight <= r.querySelector('.jam-lane').offsetHeight + 1),
          names: [...document.querySelectorAll('#jam-rows .jam-label')].every((l) => l.scrollWidth <= l.clientWidth) }`);
        await shot(B, name);
      }
      // at 720 px with the LCD saying count-in: still one row, every control on screen
      await B.cdp('Emulation.setDeviceMetricsOverride', { width: 720, height: 420, deviceScaleFactor: 1, mobile: false });
      await sleep(300);
      const arms = await B.run(`const was = $('jam-bar').textContent; $('jam-bar').textContent = 'count-in';
      const bar = document.querySelector('.jam-transport').getBoundingClientRect(), parts = [...document.querySelectorAll('.jam-transport :is(button, input)')].filter((e) => e.checkVisibility()).map((e) => e.getBoundingClientRect());
      ${LCD_CLEAR} const r = { apart: leftOfLcd(), n: parts.length, onScreen: parts.every((p) => p.left >= 0 && p.right <= innerWidth && p.top >= bar.top && p.bottom <= bar.bottom), oneRow: Math.max(...parts.map((p) => p.top)) < Math.min(...parts.map((p) => p.bottom)), height: Math.round(bar.height) };
      $('jam-bar').textContent = was; return r`);
      await B.cdp('Emulation.setDeviceMetricsOverride', { width: 1440, height: 900, deviceScaleFactor: 1, mobile: false });
      await sleep(300);
      check(
        'jam control bar: one row (every control inside it, on screen, Record clear of the LCD) at 1440, 1200 and 720 px wide; the timeline fills the window to its bottom at every size, short or tall; at 720 px with count-in still one row, every control (⚙ too) on screen',
        Object.values(fits).every((f) => f.oneRow && f.filled && f.apart) && arms.onScreen && arms.oneRow && arms.apart && arms.n >= 10,
        JSON.stringify({ fits, arms })
      );
      check(
        'jam track headers: no taller than their lanes, each name whole (M S R beside the volume, not beside the name) at 1440, 1200, 720 and 1200×1300',
        Object.values(fits).every((f) => f.heads && f.names),
        JSON.stringify(fits)
      );
      // a track's R input meter (#669; desktop: here the app's own boxes on two headers): bob's mic strip fed a known tone
      // (−6 dBFS) and a stand-in Low latency strip fed faked pf-host levels (−12) both move, and pf-host at full scale lights
      // the clip lamp; then both silent (the tone stopped, the fake mic's fader down): No signal after 3 s. A browser strip
      // holds the whole mix ('arm') while its meter shows
      const inMeters = await B.run(`const mic = rtc.inputs[0], g = { key: 'fake-ll', type: 'guitar', name: 'Guitar', color: 'purple' }, was = rtc.part, nat = rtc.strip({ input: g, native: {} });
      rtc.part = (x) => (x === g ? nat : was.call(rtc, x)); window.partWas = was;
      const subs = document.querySelectorAll('#jam-rows .jam-sub'); subs[0].append(inMeterBox(mic)); subs[1].append(inMeterBox(g));
      const osc = (window.inOsc = new OscillatorNode(rtc.actx)), half = new GainNode(rtc.actx, { gain: 0.5 }); osc.connect(half).connect(rtc.part(mic).gain); osc.start();
      nativeState.levels = { 'fake-ll': { peak: -12, rms: -15 } }; jam.meter ||= setInterval(inMeter, 50);
      window.readIn = () => [...document.querySelectorAll('#jam-rows .jam-in')].map((m) => [Math.round(+m.style.getPropertyValue('--lv') * 100) / 100, m.classList.contains('clip'), m.classList.contains('quiet'), [...m.children].filter((c) => c.textContent && c.checkVisibility()).map((c) => c.textContent).join('|')]);
      await wait(500); const r = { moving: readIn(), names: ['← ' + stripName(mic), '← Guitar'], arm: rtc.holds.has('arm') };
      nativeState.levels['fake-ll'].peak = 0; await wait(150); r.clip = readIn()[1][1]; nativeState.levels['fake-ll'].peak = -12; return r`);
      const themeShots = async (name) => {
        for (const theme of ['dark', 'light']) {
          await B.run(`document.documentElement.dataset.theme = document.documentElement.dataset.scheme = '${theme}'`);
          await shot(B, `web-10k-jam-in-meter-${name}-${theme}.png`);
        }
        await B.run('applyTheme()');
      };
      await themeShots('moving');
      Object.assign(
        inMeters,
        await B.run(
          `inOsc.stop(); rtc.part(rtc.inputs[0]).gain.gain.value = 0; nativeState.levels = {}; await wait(1000); const early = readIn(); await wait(2600); return { early, silent: readIn() }`
        )
      );
      await themeShots('no-signal');
      inMeters.after =
        await B.run(`rtc.part(rtc.inputs[0]).set(); delete window.inOsc; delete window.readIn; document.querySelectorAll('#jam-rows .jam-in').forEach((m) => m.remove()); await wait(200);
      const r = { arm: rtc.holds.has('arm'), timer: jam.meter }; rtc.part = window.partWas; delete window.partWas; return r`);
      check(
        "jam: a routed track's input meter moves for a browser strip (a −6 dBFS tone) and a Low latency one (faked pf-host levels), lights its clip lamp at full scale, reads No signal after 3 s of silence (not before), and holds the mix only while a browser strip's shows",
        inMeters.moving.every(([lv, , quiet]) => lv >= 0.75 && !quiet) &&
          inMeters.moving.every((m, k) => m[3] === inMeters.names[k]) &&
          inMeters.arm &&
          inMeters.clip &&
          inMeters.early.every(([, , quiet]) => !quiet) &&
          inMeters.silent.every(([lv, , quiet, text]) => lv === 0 && quiet && text === 'No signal') &&
          !inMeters.after.arm &&
          !inMeters.after.timer,
        JSON.stringify(inMeters)
      );
      await B.run(`document.body.classList.add('web')`);
      const tl = await B.run(`const box = $('jam-tracks'), ruler = $('jam-ruler'), r = {}, view = box.clientWidth - HEAD_W, at = (x) => (box.scrollLeft + x) / jam.pps;
      r.ruler = $('jam-ruler-canvas').getBoundingClientRect().width === view;
      const boxes = [...document.querySelectorAll('#jam-rows .jam-clip')], far = boxes.find((b) => b.wave.c.id === 9);
      r.lazy = boxes.filter((b) => b.wave.c.id !== 9).every((b) => b.drawn) && !far.drawn; // the region at bar 61 is out of view: not drawn
      // Ctrl + wheel zooms around the pointer: the time under it stays put
      const x = 400, t0 = at(x), pps = jam.pps, wheel = new WheelEvent('wheel', { deltaY: -300, ctrlKey: true, clientX: box.getBoundingClientRect().left + HEAD_W + x, cancelable: true, bubbles: true });
      box.dispatchEvent(wheel);
      r.zoom = { more: jam.pps > pps, kept: Math.abs(at(x) - t0) * jam.pps < 1.5, prevented: wheel.defaultPrevented };
      // the far region now: in view only around the view (a slice narrower than the region)
      far.scrollIntoView({ inline: 'center' }); box.dispatchEvent(new Event('scroll')); await wait(200);
      r.slice = !!far.drawn && far.wave.canvas.getBoundingClientRect().width < far.getBoundingClientRect().width && far.wave.canvas.getBoundingClientRect().width > 0;
      // playing, the view turns the page with the playhead, but not once you scrolled away from it
      box.scrollLeft = 0; jam.headAt = undefined; followHead(40 * bar()); const turned = box.scrollLeft > 0; box.scrollLeft = 0; followHead(41 * bar()); r.follow = turned && box.scrollLeft === 0;
      box.scrollLeft = 0; zoomTo(40); await wait(100);
      // drag the cycle brace's right end two bars on (whole bars), then draw a new one along the ruler's top
      const ev = (type, el, x, y, more = {}) => el.dispatchEvent(new PointerEvent(type, { clientX: x, clientY: y, button: 0, pointerId: 1, bubbles: true, ...more }));
      const band = $('jam-loop-band').getBoundingClientRect(), b = px(bar()), top = ruler.getBoundingClientRect().top + 8;
      ev('pointerdown', $('jam-loop-band'), band.right - 3, top); ev('pointermove', ruler, band.right - 3 + 2 * b, top); ev('pointerup', ruler, band.right - 3 + 2 * b, top);
      r.resized = [jam.loop.from, jam.loop.to, $('jam-loop-to').value, jam.loop.on].join();
      const rl = ruler.getBoundingClientRect().left;
      ev('pointerdown', $('jam-ruler-canvas'), rl + 0.5 * b, top); ev('pointermove', ruler, rl + 2.5 * b, top); ev('pointerup', ruler, rl + 2.5 * b, top);
      r.drawn = [jam.loop.from, jam.loop.to, $('jam-loop-from').value, jam.loop.on].join();
      ev('pointerdown', $('jam-loop-band'), rl + 1.5 * b, top); ev('pointerup', ruler, rl + 1.5 * b, top); r.toggled = jam.loop.on;
      // read-only (the web app), a tap on a take moves the playhead there; selection (the desktop's click, Shift-click) shows, and an empty lane clears it
      const clipEl = (id) => boxes.find((x) => x.wave.c.id === id), mid = (el) => { const q = el.getBoundingClientRect(); return [q.left + 10, q.top + 30]; };
      const [tx, ty] = mid(clipEl(1)); ev('pointerdown', clipEl(1), tx, ty); ev('pointerup', clipEl(1), tx, ty);
      r.tap = Math.abs(jam.pos - ((tx - clipEl(1).closest('.jam-lane').getBoundingClientRect().left) / jam.pps) * 48000) < 480;
      select(shotSong.tracks[0].clips[0], false); select(shotSong.tracks[1].clips[0], true);
      r.sel = [...jam.sel].join() + '|' + document.querySelectorAll('#jam-rows .jam-clip.sel').length;
      const lane = clipEl(8).closest('.jam-lane'), lr = lane.getBoundingClientRect();
      ev('pointerdown', lane, lr.left + 2, lr.top + 40); r.cleared = jam.sel.size === 0 && !document.querySelector('#jam-rows .jam-clip.sel');
      select(shotSong.tracks[0].clips[0], false); const fill = $('jam-fill').querySelector('.jam-lane'), fq = fill.getBoundingClientRect(), pos0 = jam.pos;
      fill.dispatchEvent(new MouseEvent('click', { clientX: fq.left + 300, clientY: fq.top + 20, bubbles: true })); // a click (a phone's swipe there only scrolls)
      r.fill = jam.sel.size === 0 && jam.pos !== pos0 && Math.abs(jam.pos - (300 / jam.pps) * 48000) < 480;
      await openSong('shot2', { ...shotSong, id: 'shot2', tracks: [] }); r.empty = $('jam-rows').textContent; return r`);
      await sleep(300);
      await shot(B, 'web-10d-jam-empty-computer.png');
      const emptyDrop = await B.run(`// the desktop's drop path, called directly (the web app shows no ghost: it can't import)
      const card = document.querySelector('.jam-empty-card'), box = $('jam-tracks'), x = box.getBoundingClientRect().left + HEAD_W - box.scrollLeft + px(2 * bar() + 0.3 * beat()), y = card.getBoundingClientRect().top + 60;
      const over = () => { const dt = new DataTransfer(); dt.items.add(new File([new Uint8Array(8)], 'take.wav')); const e = new DragEvent('dragover', { dataTransfer: dt, clientX: x, clientY: y, bubbles: true, cancelable: true }); card.dispatchEvent(e); dropGhost(e); return e; };
      over(); const e = over(), g = document.querySelector('.jam-drop-ghost'), row = document.querySelector('.jam-drop-new');
      const r = { start: dropPlace(e).start / bar(), under: !!row && row.getBoundingClientRect().top >= card.getBoundingClientRect().bottom - 1, ghost: Number(g?.style.getPropertyValue('--x')) * 48000 / bar() };
      dropGhost(); return r`);
      check(
        'jam: a file dragged over an empty song at bar 3 shows its ghost row under the drop zone and lands at bar 3',
        emptyDrop.start === 2 && emptyDrop.ghost === 2 && emptyDrop.under,
        JSON.stringify(emptyDrop)
      );
      const emptyPh = await B.run(`return !$('jam-ph').checkVisibility()`); // the empty song (above): no line across its card
      // #302 at a computer's size: zoom − + sit in the ruler's corner (never over regions); the status line is a toast over the
      // tracks (the timeline doesn't move); a region that lands animates once (not those the song opened with, not again when its
      // row is made again); a take folder fades in when opened, not when its row is made again
      const polish = await B.run(`await openSong('shot', shotSong); await new Promise((res) => setTimeout(res, 200)); const box = $('jam-tracks'), r = {}, bar = 120000;
      const z = document.querySelector('.jam-zoom').getBoundingClientRect(), corner = document.querySelector('.jam-corner').getBoundingClientRect();
      r.zoom = z.left >= corner.left && z.right <= corner.right && z.top >= corner.top && z.bottom <= corner.bottom;
      r.none = !document.querySelector('#jam-rows .jam-clipw.new');
      const top = box.getBoundingClientRect().top; jamStatus('“Keys” moved to place 2 of 6.'); const q = $('jam-status').getBoundingClientRect(), b = box.getBoundingClientRect();
      r.toast = box.getBoundingClientRect().top === top && q.top > b.top && q.bottom < b.bottom && q.height > 0 && getComputedStyle($('jam-status')).pointerEvents === 'none'; // clicks go through to the regions jamStatus('');
      const t = shotSong.tracks[4], fresh = { id: 50, blob: 'b2', ext: 'wav', by: 'dan', size: 1, ts: 0, start: 13 * bar, in: 0, length: 2 * bar };
      t.clips.push(fresh); renderSong(); r.landed = [...document.querySelectorAll('#jam-rows .jam-clipw.new [data-f]')].map((x) => x.dataset.f).join();
      t.mute = !t.mute; renderSong(); r.once = !document.querySelector('#jam-rows .jam-clipw.new'); t.mute = !t.mute; t.clips.pop(); renderSong();
      t.clips.push({ ...fresh, id: 51, blob: 'b7', start: 16 * bar }); renderSong(); r.split = !document.querySelector('#jam-rows .jam-clipw.new'); t.clips.pop(); renderSong(); // a split's part: its file plays in the track already
      const row = () => document.querySelector('#jam-rows .jam-row[data-id="t3"]'); row().querySelector('.jam-fold').click();
      r.fold = !!row().querySelector('.jam-takes.new'); const t3 = shotSong.tracks[2]; t3.mute = true; renderSong(); r.foldOnce = !!row().querySelector('.jam-takes:not(.new)');
      t3.mute = false; row().querySelector('.jam-fold').click(); return r`);
      check(
        "jam polish: zoom − + in the ruler's corner; the status line is a toast over the tracks (they don't move); a region that lands animates once (not the song's own, not again when its row is made again, not a split's part); a take folder fades in only when opened",
        polish.zoom && polish.none && polish.toast && polish.landed === 'clip-50' && polish.once && polish.split && polish.fold && polish.foldOnce,
        JSON.stringify(polish)
      );
      // the playhead (#301) over a long made-up song (12 tracks × 120 regions): ~2 s of frames as jam-play.js's frame() paints
      // them (paintHead, followHead); CDP's style recalc and layout counts and times over them. It once set --ph on #jam-tracks
      // every frame, which every lane inherited: a restyle of the whole timeline per frame. Now one element moves by a transform.
      await B.run(`const bar = 48000 * 2; jam.peaks.set('long', Float32Array.from({ length: 801 }, (_, i) => Math.abs(Math.sin(i / 3))));
      const tracks = Array.from({ length: 12 }, (_, t) => ({ id: 'L' + t, name: 'Track ' + (t + 1), by: 'bob', gain: 1, pan: 0, stereo: true, mute: false,
        clips: Array.from({ length: 120 }, (_, k) => ({ id: 1000 + t * 120 + k, blob: 'long', ext: 'wav', by: 'bob', size: 1, ts: 0, start: k * 2 * bar, in: 0, length: 1.5 * bar })) }));
      await openSong('long', { id: 'long', name: 'Long song', bpm: 120, beats: 4, by: 'bob', ts: 0, changed: 1, next: 9999, tracks }); $('jam-tracks').scrollLeft = 0; jam.pos = 0;`);
      await sleep(500);
      await B.cdp('Performance.enable');
      const perf = async () => Object.fromEntries((await B.cdp('Performance.getMetrics')).result.metrics.map((x) => [x.name, x.value]));
      const p0 = await perf();
      const ran =
        await B.run(`let n = 0; const t0 = performance.now(); jam.headAt = undefined; jam.pos = Math.round((($('jam-tracks').clientWidth - HEAD_W - 30) / jam.pps) * 48000); // near the view's right edge: it turns the page
      await new Promise((done) => { const f = () => { jam.pos += 800; paintHead(); followHead(jam.pos); n++; if (performance.now() - t0 < 2000) requestAnimationFrame(f); else done(); }; requestAnimationFrame(f); });
      const box = $('jam-tracks'), lane = document.querySelector('#jam-rows .jam-lane').getBoundingClientRect(), x = lane.left + px(jam.pos);
      const at = (e) => { if (!e) return false; const q = e.getBoundingClientRect(); return Math.abs(q.left + q.width / 2 - x) < 1.5; };
      const w = document.querySelector('#jam-rows .jam-clipw'); w.querySelector('.jam-clip').focus({ preventScroll: true }); const over = +getComputedStyle(w).zIndex < +getComputedStyle($('jam-ph').parentNode).zIndex; // a focused region stays under the line
      return { n, moved: box.scrollLeft > 0, noVar: !box.style.getPropertyValue('--ph'), line: at($('jam-ph')), top: at($('jam-ph-top')), over }`);
      const p1 = await perf(),
        per = (k) => (p1[k] - p0[k]) / ran.n;
      const playhead = {
        frames: ran.n,
        styles: +per('RecalcStyleCount').toFixed(2),
        layouts: +per('LayoutCount').toFixed(2),
        styleMs: +(per('RecalcStyleDuration') * 1000).toFixed(3),
        layoutMs: +(per('LayoutDuration') * 1000).toFixed(3)
      };
      console.log('info  playhead per frame, 12 × 120 regions', JSON.stringify(playhead));
      check(
        'jam playhead: one element moved by a transform (no --ph on #jam-tracks), in step with the lanes and the ruler while it plays and the view follows, over a focused region, none on an empty song; over a long song a frame restyles in under 4 ms (21 ms with --ph on a Mac, 0.15 with the transform)',
        ran.moved && ran.noVar && ran.line && ran.top && ran.over && emptyPh && playhead.styleMs < 4,
        JSON.stringify({ ...ran, emptyPh, ...playhead })
      );
      // a take folder (read-only here): ▸ opens the loop take's passes as lanes under it, newest on top, each drawn, the comp lit
      const folder = await B.run(`await openSong('shot', shotSong); $('jam-tracks').scrollLeft = 0; await wait(300);
      const c = shotSong.tracks[2].clips[0], row = () => document.querySelector('#jam-rows .jam-row[data-id="t3"]'), r = {}, h0 = row().querySelector('.jam-lane').offsetHeight;
      r.closed = [row().querySelector('.jam-fold').textContent, row().querySelector('.jam-fold').getAttribute('aria-expanded'), !row().querySelector('.jam-take')].join();
      row().querySelector('.jam-fold').focus(); row().querySelector('.jam-fold').click(); await wait(300);
      const takes = [...row().querySelectorAll('.jam-take')];
      r.open = row().querySelector('.jam-fold').getAttribute('aria-expanded') === 'true' && row().querySelector('.jam-lane').offsetHeight >= h0 + 3 * 24;
      r.order = takes.map((x) => x.dataset.lane).join();
      r.drawn = takes.every((x) => x.drawn && x.wave.canvas.width > 0) && document.activeElement === row().querySelector('.jam-fold');
      r.lit = takes.map((x) => [...x.querySelectorAll('.jam-comp')].map((s) => s.style.getPropertyValue('--a') + '-' + s.style.getPropertyValue('--b')).join('/')).join('|');
      r.name = row().querySelector('.jam-clip-name').textContent;
      r.pressed = takes.map((x) => x.getAttribute('aria-pressed')).join();
      // read-only: a swipe or a header click changes nothing
      const lane = takes[2], q = lane.getBoundingClientRect(), ev = (type, x) => lane.dispatchEvent(new PointerEvent(type, { clientX: x, clientY: q.top + 12, button: 0, pointerId: 1, bubbles: true }));
      ev('pointerdown', q.left + 5); ev('pointermove', q.left + 80); ev('pointerup', q.left + 80); lane.querySelector('.jam-take-head').click();
      r.ro = !jam.undo.length && !jam.editWait && JSON.stringify(jam.song.tracks[2].clips[0].comp) === JSON.stringify(c.comp)
        && [...lane.querySelectorAll('.jam-comp')].length === 1 && takes.every((x) => x.getAttribute('aria-disabled') === 'true');
      return r`);
      await sleep(200);
      await shot(B, 'web-10f-jam-take-folder-computer.png');
      Object.assign(
        folder,
        await B.run(`const row = document.querySelector('#jam-rows .jam-row[data-id="t3"]'); row.querySelector('.jam-fold').click();
      const now = document.querySelector('#jam-rows .jam-row[data-id="t3"]'); return { collapsed: !now.querySelector('.jam-take') && now.querySelector('.jam-fold').getAttribute('aria-expanded') === 'false' && !!jam.song.tracks[2].clips[0].comp }`)
      );
      check(
        'jam take folder: ▸ "3 takes" opens the loop take\'s passes as lanes under it (newest on top), each with its waveform, the comp lit on each (read-only on the web: a swipe or a header changes nothing); closing keeps the comp',
        folder.closed === '▸ 3 takes,false,true' &&
          folder.open &&
          folder.order === '2,1,0' &&
          folder.drawn &&
          folder.lit === '0-1.25/3.75-5|2.5-3.75|1.25-2.5' &&
          folder.name === 'Rhythm guitar · Comp' &&
          folder.pressed === 'false,false,false' &&
          folder.ro &&
          folder.collapsed,
        JSON.stringify(folder)
      );
      // a take recorded over that folder (rules.js intoFolder): every lane names its file, the new one from another file plays
      const overFolder = await B.run(`const c = shotSong.tracks[2].clips[0], own = (l) => ({ ...l, blob: 'b4', ext: 'wav', size: 1, by: 'bob' });
      jam.peaks.set('b4x', Float32Array.from({ length: Math.ceil(c.length / 240) + 1 }, () => 0.8));
      const over = { ...c, lanes: [...c.lanes.map(own), { start: c.start, in: 0, length: c.length, blob: 'b4x', ext: 'wav', size: 1, by: 'cat' }], lane: 3, comp: undefined, blob: 'b4x', in: 0 };
      await openSong('shot3', { ...shotSong, id: 'shot3', tracks: shotSong.tracks.map((t, i) => (i === 2 ? { ...t, clips: [over, t.clips[1]] } : t)) });
      await wait(300);
      const row = () => document.querySelector('#jam-rows .jam-row[data-id="t3"]');
      if (row().querySelector('.jam-fold').getAttribute('aria-expanded') !== 'true') { row().querySelector('.jam-fold').click(); await wait(300); }
      const takes = [...row().querySelectorAll('.jam-take')];
      return { n: takes.length, top: takes[0]?.getAttribute('aria-label'), drawn: takes.every((x) => x.drawn && x.wave.canvas.width > 0), noDel: !row().querySelector('.jam-take-del'), pressed: takes[0]?.getAttribute('aria-pressed') }`);
      check(
        'jam take folder with a take recorded over it: each lane drawn from its own file, the new one playing and named by its recorder, read-only (no delete on the web)',
        overFolder.n === 4 && overFolder.top === 'Take 4 of 4 by cat, playing' && overFolder.drawn && overFolder.noDel && overFolder.pressed === 'true',
        JSON.stringify(overFolder)
      );
      // an instrument track (read-only here): its MIDI regions drawn as notes, one not bounced yet, one bounced but out of date
      const midi = await B.run(`const R = 48000, bpm = 96, bar = R * 60 / bpm * 4, beat = [];
      for (let i = 0; i < 16; i++) beat.push(i * 240, 200, [36, 42, 38, 42][i % 4], 70 + (i % 4) * 15);
      const clips = [{ id: 1, by: 'bob', ts: 0, start: 0, in: 0, length: Math.round(2 * bar), notes: beat, v: 1, stale: true },
        { id: 2, by: 'bob', ts: 0, start: Math.round(3 * bar), in: 24000, length: Math.round(bar), notes: [0, 1920, 60, 90, 0, 1920, 64, 90, 0, 1920, 67, 90], v: 3, stale: true, blob: 'bm', ext: 'flac', size: 1, end: 24000 + Math.round(bar) }];
      await openSong('shotmidi', { id: 'shotmidi', name: 'Groove', bpm, beats: 4, by: 'bob', ts: 0, changed: 1, next: 9,
        tracks: [{ id: 'm1', name: 'Groove', by: 'bob', gain: 1, pan: 0, stereo: true, mute: false, sound: { kind: 'drums' }, clips }] });
      $('jam-tracks').scrollLeft = 0; await wait(400);
      const boxes = [...document.querySelectorAll('#jam-rows .jam-clip')];
      const lit = (b) => { const cv = b.wave.canvas, d = cv.width && cv.getContext('2d').getImageData(0, 0, cv.width, cv.height).data; let n = 0; for (let i = 3; d && i < d.length; i += 4) if (d[i]) n++; return n; };
      return { labels: boxes.map((b) => b.getAttribute('aria-label')), names: boxes.map((b) => b.querySelector('.jam-clip-name').textContent), lit: boxes.map(lit),
        stale: boxes.map((b) => b.classList.contains('stale')), who: document.querySelector('#jam-rows .jam-who').textContent, noR: !document.querySelector('#jam-rows .jam-tog.r'), playable: playable(jam.song)[0].length }`);
      await sleep(200);
      await shot(B, 'web-10i-jam-midi-computer.png');
      check(
        'jam instrument track (read-only on the web): MIDI regions drawn as their notes, "Not bounced yet" and "Out of date" said and striped; the header names the sound, no R; only the bounced one plays',
        midi.labels.join('|') === 'MIDI region by bob, 16 notes, 5.0 s, not bounced yet|MIDI region by bob, 3 notes, 2.5 s, out of date' &&
          midi.names.join('|') === 'Groove · Not bounced yet|Groove · Out of date' &&
          midi.lit.every((n) => n > 50) &&
          midi.stale.join() === 'true,true' &&
          midi.who === 'Drums · bob' &&
          midi.noR &&
          midi.playable === 1,
        JSON.stringify(midi)
      );
      // importMid checks the room's limits before it sends anything, and paces what it sends (send stubbed: the page is read-only)
      const midImport = await B.run(`const sent = [], ws = state.ws;
      ws.send = (s) => { const m = s === 'ping' ? {} : JSON.parse(s); if (m.t === 'jam') sent.push([performance.now(), m]); };
      const file = (parts) => new File([writeMid(parts, 96, 4)], 'big.mid');
      const part = (n) => ({ notes: Array.from({ length: n }, (_, i) => [i * 120, 100, 60 + (i % 12), 90]).flat() });
      const tryIt = async (f) => { try { await importMid(f); return ''; } catch (e) { return e.message; } };
      try {
        const tracks = await tryIt(file(Array.from({ length: 17 }, () => part(4))));
        const notes = await tryIt(file([part(4090), part(4090)]));
        const none = sent.length, ok = await tryIt(file([part(8), part(8)]));
        const n = sent.length, gap = n === 2 ? Math.round(sent[1][0] - sent[0][0]) : -1, kinds = sent.map(([, m]) => m.do + ':' + m.sound?.kind).join();
        const keep = jam.song, going = tryIt(file([part(8), part(8), part(8)])); // the song switched after the first part
        await wait(200);
        jam.song = { ...keep, id: 'elsewhere' };
        const stopped = await going;
        jam.song = keep;
        return { tracks, notes, none, ok, n: n - none, gap, kinds, stopped, sentBefore: sent.length - n, status: $('jam-status').textContent };
      } finally { delete ws.send; }`);
      check(
        "jam MIDI import: a 17-part file and one past the song's notes are refused before anything is sent; a 2-part file sends a track each, paced under the edit limit; a song switched midway stops the rest and says so",
        /17 parts: this song has room for 15 more tracks/.test(midImport.tracks) &&
          /8180 notes: this song has room for 8173 more/.test(midImport.notes) &&
          midImport.none === 0 &&
          midImport.ok === '' &&
          midImport.n === 2 &&
          midImport.gap >= 450 &&
          midImport.kinds === 'midi:keys,midi:keys' &&
          midImport.stopped === '' &&
          midImport.sentBefore === 1 &&
          midImport.status === 'Import stopped: 1 of 3 parts arrived.',
        JSON.stringify(midImport)
      );
      await B.run(`$('jam-close').click()`);
      // a MIDI bounce (jam.js; pf-host's render and main's files stubbed, the room real): bob's own two edits make one render
      // of the newest notes once they rest 1.5 s, "Bouncing…" on its header, uploaded as the region's bounce; ann (no pf-host)
      // says whose app it waits for meanwhile; then the room has it fresh and both play it
      const bounceSong = await B.run(`send({ t: 'jam', do: 'new', name: 'Bounce', bpm: 120 });
      await until(() => jam.song?.name === 'Bounce', 4000);
      return jam.song?.name === 'Bounce' && jam.song.id`);
      await A.run(`await openSong(${JSON.stringify(bounceSong)}); await until(() => jam.song, 4000);`);
      const [bounced, bounceA] = await Promise.all([
        B.run(`const sleep = wait, R = 48000, n = 24000 + R, renders = [], nat = rtc.nativeOk;
      let slow = 300, failNext = false;
      const wav = new DataView(new ArrayBuffer(44 + n * 2)); // what the render "wrote": 16-bit mono
      [[0, 'RIFF'], [8, 'WAVE'], [12, 'fmt '], [36, 'data']].forEach(([o, t]) => [...t].forEach((ch, k) => wav.setUint8(o + k, ch.charCodeAt(0))));
      [[4, 36 + n * 2, 4], [16, 16, 4], [20, 1, 2], [22, 1, 2], [24, R, 4], [28, R * 2, 4], [32, 2, 2], [34, 16, 2], [40, n * 2, 4]].forEach(([o, v, w]) => (w === 4 ? wav.setUint32(o, v, true) : wav.setUint16(o, v, true)));
      const bytes = new Uint8Array(wav.buffer), stub = { native: { call: async (cmd, a) => {
        if (cmd !== 'jam.render') throw new Error(cmd);
        renders.push({ at: performance.now(), header: document.querySelector('#jam-rows .jam-bounce')?.textContent, notes: a.notes, length: a.length, sound: a.sound });
        const fail = failNext;
        failNext = false;
        setTimeout(() => gotJamEngine(fail ? { event: 'render.error', render: a.render, error: 'boom' }
          : { event: 'render.done', render: a.render, ext: 'wav', size: bytes.byteLength, end: n, pre: 24000, tail: 0, peak: 0.5 }), slow);
        return {};
      } }, jamFile: async (cmd) => (cmd === 'get' ? bytes : {}) };
      window.pingFloyd = new Proxy(stub, { get: (o, k) => o[k] ?? (() => {}) }); // the desktop's bridge, for the bounce only
      rtc.nativeOk = true;
      try {
        const t0 = performance.now();
        await pfModules.find((m) => m.jam && m.sleep).sleep(-(2 ** 32) + 60000); // jam.ts's (a module now, not on window): setTimeout wraps this to 60 s; the first bounce's wait is ~-Date.now()
        const negWait = Math.round(performance.now() - t0);
        send({ t: 'jam', do: 'midi', song: jam.song.id, name: 'Keys', sound: { kind: 'keys' }, start: 0, length: R, notes: [0, 480, 60, 100] });
        for (let i = 0; i < 40 && !jam.song.tracks[0]?.clips.length; i++) await sleep(100);
        const t = jam.song.tracks[0], c = t.clips[0];
        await sleep(500);
        send({ t: 'jam', do: 'clip', song: jam.song.id, track: t.id, clip: c.id, notes: [0, 960, 64, 100] });
        const sent = performance.now(), now = () => jam.song.tracks[0].clips[0];
        for (let i = 0; i < 100 && (now().stale || !now().blob); i++) await sleep(100);
        await sleep(300);
        const first = { renders: renders.map(({ at, ...r }) => ({ ...r, rested: Math.round(at - sent) })), v: now().v, stale: !!now().stale, blob: !!now().blob, in: now().in, end: now().end,
          playable: playable(jam.song)[0].map((x) => x.length).join(), header: !!document.querySelector('#jam-rows .jam-bounce'), name: document.querySelector('#jam-rows .jam-clip-name')?.textContent };
        for (let i = 0; i < 150 && !window.bounceSeen; i++) await sleep(100); // ann has read the fresh bounce: the next edit makes it wait again
        const edit = (key) => send({ t: 'jam', do: 'clip', song: jam.song.id, track: t.id, clip: c.id, notes: [0, 480, key, 100] });
        // an edit while it renders: that render is dropped (not uploaded), the newest notes render next and land fresh
        jam.lastBounce = 0; // the 12 s between bounce uploads: not waited out here
        slow = 1500;
        edit(67);
        for (let i = 0; i < 50 && renders.length < 2; i++) await sleep(100);
        edit(69);
        for (let i = 0; i < 100 && (renders.length < 3 || now().stale || !now().blob); i++) await sleep(100);
        await sleep(300);
        const during = { renders: renders.length - 1, notes: renders.slice(1).map((r) => r.notes[2]).join(), v: now().v, fresh: !now().stale && !!now().blob };
        // a failed render: Retry on the track, which renders it again
        jam.lastBounce = 0;
        slow = 300;
        failNext = true;
        edit(72);
        let retry;
        for (let i = 0; i < 60 && !(retry = document.querySelector('#jam-rows .jam-bounce.failed')); i++) await sleep(100);
        const failed = { renders: renders.length - 3, label: retry?.getAttribute('aria-label'), text: retry?.textContent };
        retry?.click();
        const head = () => document.querySelector('#jam-rows .jam-bounce')?.textContent;
        for (let i = 0; i < 60 && (renders.length < 5 || now().stale || !now().blob || head()); i++) await sleep(100);
        const retried = { renders: renders.length - 3, v: now().v, fresh: !now().stale && !!now().blob, header: head() ?? '', state: [...jam.bounceState.values()].join() };
        return { ...first, negWait, during, failed, retried };
      } finally { delete window.pingFloyd; delete window.bounceSeen; rtc.nativeOk = nat; }`),
        // until the bounce is fresh and its header redrawn; bob's next edit waits for this (it made the header wait again: #251)
        A.run(
          `let waited = '';
      for (let i = 0; i < 150; i++) {
        const name = document.querySelector('#jam-rows .jam-clip-name')?.textContent ?? '', c = jam.song?.tracks[0]?.clips[0];
        if (/Waiting/.test(name)) waited = name;
        if (c?.blob && !c.stale && !/Waiting/.test(name)) break;
        await wait(100);
      }
      return { waited, after: document.querySelector('#jam-rows .jam-clip-name')?.textContent, playable: playable(jam.song)[0]?.length }`
        ).finally(() => B.run('window.bounceSeen = true'))
      ]);
      await B.run(`send({ t: 'jam', do: 'delsong', song: ${JSON.stringify(bounceSong)} })`);
      await sleep(500);
      check(
        'jam MIDI bounce: a negative wait is none (not wrapped to weeks); your own edits, once they rest 1.5 s, render once (the newest notes, in samples) with "Bouncing…" on the track, upload as its bounce and play for everyone; a friend\'s app says whose app it waits for',
        bounced.negWait < 1000 &&
          bounced.renders.length === 1 &&
          bounced.renders[0].rested >= 1400 &&
          bounced.renders[0].header === 'Bouncing…' &&
          JSON.stringify(bounced.renders[0].notes) === '[0,48000,64,100]' &&
          bounced.renders[0].length === 48000 &&
          bounced.renders[0].sound?.kind === 'keys' &&
          bounced.v === 2 &&
          !bounced.stale &&
          bounced.blob &&
          bounced.in === 24000 &&
          bounced.end === 72000 &&
          bounced.playable === '48000' &&
          !bounced.header &&
          bounced.name === 'Keys' &&
          bounceA.waited === "Keys · Waiting for bob's app to bounce" &&
          bounceA.after === 'Keys' &&
          bounceA.playable === 1,
        JSON.stringify({ bounced, bounceA })
      );
      check(
        'jam MIDI bounce: an edit during a render drops that render and renders the newest notes, which land fresh; a failed render shows Retry on the track, which renders it again',
        bounced.during.renders === 2 &&
          bounced.during.notes === '67,69' &&
          bounced.during.v === 4 &&
          bounced.during.fresh &&
          bounced.failed.renders === 1 &&
          bounced.failed.text === 'Retry bounce' &&
          bounced.failed.label === 'Bounce failed: boom. Bounce Keys again' &&
          bounced.retried.renders === 2 &&
          bounced.retried.v === 5 &&
          bounced.retried.fresh &&
          bounced.retried.header === '',
        JSON.stringify(bounced)
      );
      await B.cdp('Emulation.setDeviceMetricsOverride', { width: 1280, height: 800, deviceScaleFactor: 1, mobile: false });
      check(
        'jam timeline: the ruler is one view-wide canvas; only regions in view get waveforms (a wide one only around the view); Ctrl + wheel zooms around the pointer; the view follows the playhead unless scrolled away; the cycle brace resizes, draws and toggles by whole bars; a tap on a take seeks (read-only); selection shows and an empty lane clears it, and so does a click on the empty row under the tracks (which seeks); an empty song says what to do',
        tl.ruler &&
          tl.lazy &&
          tl.zoom.more &&
          tl.zoom.kept &&
          tl.zoom.prevented &&
          tl.slice &&
          tl.resized === '5,11,10,true' &&
          tl.drawn === '1,4,1,true' &&
          tl.toggled === false &&
          tl.follow &&
          tl.tap &&
          tl.sel === '1,2|2' &&
          tl.cleared &&
          tl.fill &&
          /Nothing recorded yet/.test(tl.empty),
        JSON.stringify(tl)
      );
      const wake = await A.run(`return { api: 'wakeLock' in navigator, held: !!wakeLock && !wakeLock.released }`);
      console.log('info  wake lock', JSON.stringify(wake), '(headless Chrome may refuse it; a phone is the real test)');
    } // jam2
    if (mine('tabs')) {
      check.quiet = false;
      // phone tabs: each shows its own parts, all inside the 844 px screen; the call controls stay on every tab
      const chat = await A.run(TAB('chat'));
      await shot(A, 'web-2-chat-tab.png');
      check(
        'Chat tab: ☰, the channel and ⋯ on top, messages, message box and call controls; no channel list (in the drawer), no call',
        chat['.tabs'] &&
          chat['#menu-btn'] &&
          chat['#channel-title'] &&
          chat['#head-more'] &&
          !chat['#channels'] &&
          chat['#messages'] &&
          chat['#chat-form'] &&
          chat['#voice-bar'] &&
          !chat['#call-grid'] &&
          !chat['.members'],
        JSON.stringify(chat)
      );
      const voice = await A.run(TAB('voice'));
      await shot(A, 'web-3-voice-tab.png');
      check(
        'Voice tab: ☰ and the voice channel on top (no status row), the grid of who is in voice, controls and Mixer; no chat',
        voice['#menu-btn'] &&
          voice.title === '"Lounge"' &&
          !voice['#voice-head'] &&
          !voice['#channel-title'] &&
          !voice['#head-more'] &&
          voice['#call-grid'] &&
          voice['#voice-bar'] &&
          voice['#mixer-btn'] &&
          !voice['#messages'] &&
          !voice['#chat-form'],
        JSON.stringify(voice)
      );
      const people = await A.run(TAB('people'));
      await shot(A, 'web-4-people-tab.png');
      check(
        'People tab: ☰ and "People" on top, the member list',
        people['#menu-btn'] && people.title === '"People"' && people['.members'] && !people['#messages'] && !people['#call-grid'],
        JSON.stringify(people)
      );
      // the grid: a tile per person (an initial, no sliders); tap someone for their volume, only for you
      const grid = await A.run(`const tiles = [...$('call-grid').children]; const tileOf = (n) => voiceTiles.get(state.members.find((m) => m.name === n).id).tile;
      const bob = tileOf('bob'); const me = tileOf('ann');
      const tb = [...$('call-grid').children].map((e) => e.getBoundingClientRect()), gb = $('call-grid').getBoundingClientRect(); const fits = tb.every((x, i) => x.top >= gb.top - 1 && x.bottom <= gb.bottom + 1 && tb.every((y, j) => i >= j || x.right <= y.left + 1 || y.right <= x.left + 1 || x.bottom <= y.top + 1 || y.bottom <= x.top + 1));
      const r = { tiles: tiles.length, fits, initial: bob.querySelector('.avatar').textContent,
        sliders: $('call-grid').querySelectorAll('input').length, meTappable: me.classList.contains('tappable') };
      bob.click(); r.open = $('ears-pop').open; r.name = $('ears-name').textContent; r.card = $('person-dialog').open;
      const q = (l) => $('ears-chans').querySelector(\`[aria-label="\${l}"]\`), vol = q("bob's voice volume");
      r.instrument = !!q("bob's instrument volume"); // none: he sends no instrument yet
      const el = [...state.media.values()].find((m) => nameOf(m.peerId) === 'bob' && (m.el || m.gain));
      vol.value = -8; vol.dispatchEvent(new Event('input'));
      r.gain = (el.gain?.gain ?? el.el).value ?? el.el.volume; r.out = vol.parentNode.querySelector('output').textContent;
      q("Mute bob's voice").click(); r.badge = !bob.querySelector('.muted-badge').hidden; r.muted = (el.gain?.gain.value ?? el.el.volume) === 0;
      q("Mute bob's voice").click(); vol.value = 0; vol.dispatchEvent(new Event('input'));
      r.restored = (el.gain?.gain.value ?? el.el.volume) === 1; r.saved = JSON.parse(localStorage.people).bob;
      await new Promise((ok) => setTimeout(ok, 300)); // past its rise animation
      const b = $('ears-pop').getBoundingClientRect(); r.onScreen = b.left >= 0 && b.right <= innerWidth + 1 && b.top >= 0 && b.bottom <= innerHeight + 1;
      $('ears-profile').click(); const f = $('person-vol').querySelector('input'); r.profile = !$('ears-pop').open && $('person-dialog').open && $('person-name').textContent === 'bob' && !$('person-vol').hidden && f.value === '0';
      f.value = -6; f.dispatchEvent(new Event('input')); r.cardVol = JSON.parse(localStorage.people).bob.volume.toFixed(2); f.value = 0; f.dispatchEvent(new Event('input'));
      $('person-more').click(); [...document.querySelectorAll('.jam-menu[role="menu"]:popover-open button')].find((b) => b.textContent === 'Voice and instrument').click(); r.back = $('ears-pop').open && !$('person-dialog').open && $('ears-name').textContent === 'bob'; $('ears-pop').close(); openPerson(el.peerId); return r`);
      // ann is admin: her card's ⋯ (the shared menu, in the card) ends with a Moderation group: Make admin, Kick and Ban
      const menu =
        await A.run(`const r = { even: $('person-more').offsetHeight === $('person-dm').offsetHeight }; $('person-more').click(); const m = document.querySelector('.jam-menu[role="menu"]:popover-open');
      r.open = !!m && $('person-dialog').contains(m); r.items = m ? [...m.querySelectorAll('.jam-menu-h, button')].map((b) => b.textContent).join() : ''; return r`);
      await shot(A, 'web-12f-person-admin-menu-phone.png');
      // Kick asks first, like Ban; No keeps bob and his card
      menu.kick =
        await A.run(`[...document.querySelectorAll('.jam-menu[role="menu"]:popover-open button')].find((b) => b.textContent === 'Kick').click(); const r = { asked: $('confirm-dialog').open && $('confirm-text').textContent };
      $('confirm-dialog').close(); await new Promise((ok) => setTimeout(ok, 300)); r.kept = $('person-dialog').open && state.members.some((m) => m.name === 'bob'); return r`);
      await A.run(`await new Promise((r) => { $('person-dialog').addEventListener('close', r, { once: true }); $('person-dialog').close(); })`);
      check(
        "the person card: an admin's ⋯ (as tall as Message) is the shared menu, ending with Moderation: Make admin, Kick and Ban; Kick asks first",
        menu.even && menu.open && menu.items.endsWith('Moderation,Make admin,Kick,Ban…') && /^Kick bob\?/.test(menu.kick.asked) && menu.kick.kept,
        JSON.stringify(menu)
      );
      check(
        'Voice tab grid: a tile per person (initials, no sliders); tapping a friend opens their quick popover (Voice; no Instrument while they send none), on screen, only for you; Profile opens the card, its row fader sets the volume, and its ⋯ Voice and instrument the popover again',
        grid.tiles === 2 &&
          grid.fits &&
          grid.initial === 'B' &&
          !grid.sliders &&
          !grid.meTappable &&
          grid.open &&
          grid.name === 'bob' &&
          !grid.card &&
          !grid.instrument &&
          Math.abs(grid.gain - 10 ** (-8 / 20)) < 1e-6 &&
          grid.out === '−8.0 dB' &&
          grid.badge &&
          grid.muted &&
          grid.restored &&
          grid.saved.volume === 1 &&
          grid.onScreen &&
          grid.profile &&
          grid.cardVol === '0.50' &&
          grid.back,
        JSON.stringify(grid)
      );
      // #582 safe areas (viewport-fit=cover; Chrome's override stands in for an iPhone's notch and home bar): on its side the
      // app, the rail and the tabs keep clear of the side notch (the tabs a row shorter); upright, a card keeps between the
      // status bar and the home bar, and the song's top bar below the status bar
      const insets = (top, bottom, side) => A.cdp('Emulation.setSafeAreaInsetsOverride', { insets: { top, bottom, left: side, right: side } });
      if ((await insets(0, 21, 47)).error) console.log('info  safe areas: this Chrome has no Emulation.setSafeAreaInsetsOverride, not checked');
      else {
        await A.cdp('Emulation.setDeviceMetricsOverride', { width: 844, height: 390, deviceScaleFactor: 2, mobile: true });
        const side = await A.run(`document.querySelector('.tabs [data-tab="chat"]').click(); await wait(200); const r = (e) => e.getBoundingClientRect();
        const s = { menu: r($('menu-btn')).left, form: [r($('chat-form')).left, innerWidth - r($('chat-form')).right], tab: r(document.querySelector('.tabs button')).height };
        $('menu-btn').click(); await wait(400); s.rail = r(document.querySelector('.rail button')).left; s.drawer = r($('drawer')).left; openDrawer(false); return s`);
        await shot(A, 'web-3s-safe-areas-landscape.png');
        await insets(47, 34, 0);
        await A.cdp('Emulation.setDeviceMetricsOverride', { width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
        const up = await A.run(`await wait(200); $('settings-btn').click(); await wait(300); const d = $('settings-dialog'), nav = d.querySelector('.set-nav');
        const b = { top: $('settings-title').getBoundingClientRect().top, bottom: innerHeight - nav.getBoundingClientRect().bottom + parseFloat(getComputedStyle(nav).paddingBottom) }; d.close(); // full screen: its title and list clear them
        return { top: b.top, bottom: b.bottom, jam: getComputedStyle($('jam-dialog')).paddingTop }`);
        await insets(0, 0, 0);
        check(
          'phone safe areas: on its side ☰, the message box, the rail and the drawer clear a 47 px side notch, the tabs a row (44 px, not 53); upright, the title and list of Room settings clear the status bar and home bar, the song below the status bar',
          side.menu >= 47 && side.form.every((x) => x >= 47) && side.tab >= 44 && side.tab < 50 && side.rail >= 47 && side.drawer >= 119 && up.top >= 47 && up.bottom >= 34 && up.jam === '47px',
          JSON.stringify({ side, up })
        );
      }
      // #633's phone audit: every control a finger aims at takes a 44 x 44 tap at 390 px (hit-tested 21 px left, right, above
      // and below its middle, as elementFromPoint rounds: a switch keeps its 40 x 24 look, a checkbox's label is its target, the
      // call's voice bar is sized with the call screen), the bell's menu is a bottom sheet, and the colors the audit found under
      // WCAG AA (4.5:1 for text) pass in both themes
      const SMALL = `const small = [], top = [...document.querySelectorAll(':popover-open')].at(-1) ?? [...document.querySelectorAll('dialog[open]')].at(-1) ?? document.body;
        for (const e of top.querySelectorAll('button, input:not([type=hidden]), select, [role=tab]')) {
          if (!e.checkVisibility({ visibilityProperty: true, opacityProperty: true }) || e.closest('[inert], #messages, #voice-bar')) continue;
          if (top !== document.body) e.scrollIntoView({ block: 'center' });
          const box = (e.type === 'checkbox' && e.labels?.[0]) || e, r = box.getBoundingClientRect(); if (!r.width || r.top < 0 || r.bottom > innerHeight) continue;
          const at = (dx, dy) => document.elementFromPoint(Math.min(innerWidth - 1, Math.max(0, r.left + r.width / 2 + dx)), Math.min(innerHeight - 1, Math.max(0, r.top + r.height / 2 + dy)));
          let miss;
          const ok = [[-21, 0], [21, 0], [0, -21], [0, 21]].every(([dx, dy]) => { const h = at(dx, dy); if (!(h && box.contains(h))) miss = h ? h.id || h.className || h.tagName : 'none'; return !miss; });
          if (!ok) small.push((e.id || e.className) + ' ' + Math.round(r.width) + 'x' + Math.round(r.height) + ' (' + miss + ')');
        } return small;`;
      const targets = {};
      const shut = `document.querySelectorAll(':popover-open').forEach((p) => p.hidePopover()); [...document.querySelectorAll('dialog[open]')].forEach((d) => d.close()); openDrawer(false); await wait(300);`;
      for (const [k, go] of [
        ['chat', `document.querySelector('.tabs [data-tab="chat"]').click()`],
        ['voice', `document.querySelector('.tabs [data-tab="voice"]').click()`],
        ['people', `document.querySelector('.tabs [data-tab="people"]').click()`],
        ['drawer', `openDrawer(true)`],
        ['bell', `document.querySelector('.tabs [data-tab="chat"]').click(); $('notify-btn').click()`],
        ['user settings', `$('me-settings').click()`],
        ['room settings', `$('settings-btn').click()`],
        ...['me-settings', 'settings-btn'].map((b) => [
          `${b} pages`,
          `$('${b}').click(); await null; const d = document.querySelector('.set-2p[open]'); d.classList.add('paged'); d.querySelectorAll('.set-section').forEach((s) => s.classList.add('shown'))`
        ]) // every section's page at once
      ]) {
        targets[k] = await A.run(`${go}; await wait(400); ${SMALL}`);
        if (k === 'bell')
          targets.sheet = await A.run(
            `const m = document.querySelector('.jam-menu:popover-open'), r = m?.getBoundingClientRect(); return !!r && Math.round(r.left) === 0 && Math.round(r.right) === innerWidth && Math.round(r.bottom) === innerHeight`
          );
        await A.run(shut);
      }
      check(
        "phone targets (#633): at 390 px every control on Chat, Voice, People, the drawer, the bell's menu (a bottom sheet) and User and Room settings (their lists and every page) takes a 44 x 44 tap",
        targets.sheet && Object.values(targets).every((v) => v === true || v.length === 0),
        JSON.stringify(targets)
      );
      const colors = {};
      for (const th of ['dark', 'light'])
        colors[th] = await A.run(`localStorage.theme = '${th}'; applyTheme(); await wait(300); // past the buttons' color transition
        const rgba = (c) => { const n = c.match(/[\\d.]+/g).map(Number), k = c.startsWith('color(') ? 255 : 1; return [n[0] * k, n[1] * k, n[2] * k, n[3] ?? 1]; };
        const under = (n) => { const ls = []; for (let e = n; e; e = e.parentElement) { const b = rgba(getComputedStyle(e).backgroundColor); if (b[3] > 0) { ls.push(b); if (b[3] === 1) break; } }
          return ls.reverse().reduce((c, l) => c.map((v, i) => v * (1 - l[3]) + l[i] * l[3]), [255, 255, 255]); };
        const lum = (c) => c.map((v) => v / 255).map((v) => (v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4)).reduce((s, v, i) => s + v * [0.2126, 0.7152, 0.0722][i], 0);
        const of = (n) => { const [a, b] = [lum(rgba(getComputedStyle(n).color).slice(0, 3)), lum(under(n))].sort((x, y) => y - x); return Math.round(((a + 0.05) / (b + 0.05)) * 100) / 100; };
        const msg = $('messages').appendChild(el('li', { className: 'mentioned' }, el('time', { textContent: '5:29 PM' }),
          el('div', { className: 'code-block' }, el('pre', {}, el('code', {}, el('span', { className: 'tok-keyword', textContent: 'const' }), el('span', { className: 'tok-fn', textContent: 'f' }))))));
        const card = $('voice-cards').appendChild(el('li', { className: 'voice-card' }, el('button', { className: 'join', textContent: 'Join' })));
        const hint = $('us-toast-hint'), was = hint.hidden; hint.hidden = false;
        const r = { join: of(card.firstChild), gif: of($('gif-btn')), slash: of($('cmd-btn')), blocked: of(hint), time: of(msg.querySelector('time')), keyword: of(msg.querySelector('.tok-keyword')), fn: of(msg.querySelector('.tok-fn')) };
        msg.remove(); card.remove(); hint.hidden = was; return r`);
      await A.run(`delete localStorage.theme; applyTheme()`);
      check(
        "phone contrast (#633), Dark and Light: a voice card's Join, the message box's GIF and /, Notifications are blocked, a time on a message that mentions you and code's keyword and function colors are 4.5:1 or more",
        Object.values(colors).every((r) => Object.values(r).every((v) => v >= 4.5)),
        JSON.stringify(colors)
      );
    } // tabs
    if (mine('guitar')) {
      check.quiet = false;
      // a friend's guitar on its own track (desktop: pf-host's PCM on rtc.gbus; here B fakes one: a tone on a bus of its own,
      // labelled 'guitar' before it's offered): A (the iPhone path, Web Audio) plays it apart from B's voice, with its own
      // volume and mute, and Mute friends' instruments; an unlabelled second audio track (what an older app sees) plays as a voice
      const IN = `const e = {}; for (const p of rtc.peers.values()) (await p.pc.getStats()).forEach((r) => { if (r.type === 'inbound-rtp' && r.kind === 'audio') e[r.trackIdentifier] = r.totalAudioEnergy; });`;
      const sent = await B.run(`await rtc.audio().resume(); const g = rtc.makeBus(), o = window.fakeOsc = new OscillatorNode(rtc.actx, { frequency: 220 }); o.connect(g.gain); o.start();
      rtc.gbus = g; rtc.guitar = g.dest.stream; rtc.nat = { stop() {} }; rtc.trackSend = true; rtc.applyMicOn(); rtc.peers.forEach((p) => rtc.addGuitar(p)); // rtc.nat: pf-host's PCM, faked, with the Song into the call (the track sends only while it carries something: rtc.guitarOn)
      return { id: rtc.guitar.id, senders: [...rtc.peers.values()].filter((p) => p.guitarSender?.track === rtc.guitar.getAudioTracks()[0]).length }`);
      // Audio quality: each choice's encoder ceiling on B's voice (speech: a lone mic) and guitar senders, picked in the
      // User settings' select (saved per device); music on the voice track (a DAW strip with a guitar's
      // stereo, or Stereo by hand) and Max everything; the packet-loss hint from made-up polls, gone on a new choice
      const quality = await B.run(`const p = [...rtc.peers.values()][0], rate = (s) => s.getParameters().encodings[0]?.maxBitrate, r = { start: rtc.quality };
      for (const q of ['high', 'saver', 'max']) { const s = $('us-quality'); s.value = q; s.dispatchEvent(new Event('change')); await wait(300);
        r[q] = [rate(p.micSender), rate(p.guitarSender), $('us-quality').value, localStorage.audioQuality].join(); }
      const music = async (q) => { rtc.setQuality(q); await wait(300); return rate(p.micSender); };
      Object.assign(rtc, { stereo: true, guitarStereo: true }); rtc.inputs[0].music = true; r.music = [await music('max'), await music('high')].join(); // a DAW strip: music on the voice track
      delete rtc.inputs[0].music; r.guitarOnly = await music('max'); rtc.guitarStereo = false; r.byHand = await music('max'); rtc.stereo = false; // a guitar's stereo alone is still speech; Stereo by hand is music
      $('us-max-all').click(); r.maxAll = [await music('max'), $('us-max-all').getAttribute('aria-pressed'), localStorage.audioMaxAll].join(); $('us-max-all').click(); r.maxAllOff = await music('max');
      p.up = Array(5).fill({ lost: 0.2 }); showUpload(); r.hint = $('quality-hint').hidden ? '' : $('quality-hint').textContent;
      r.mirror = !$('us-quality-hint').hidden; rtc.setQuality('max'); showUpload(); r.cleared = $('quality-hint').hidden; return r`);
      check(
        "audio quality: Max by default; High, Data saver and Max set each sender's maxBitrate (voice, instrument), the picker and the saved choice follow; speech 128 on Max, music on the voice track 510 (High 320), Max everything 510; the packet-loss hint suggests the next step",
        quality.start === 'max' &&
          quality.high === '96000,320000,high,high' &&
          quality.saver === '64000,128000,saver,saver' &&
          quality.max === '128000,510000,max,max' &&
          quality.music === '510000,320000' &&
          quality.guitarOnly === 128000 &&
          quality.byHand === 510000 &&
          quality.maxAll === '510000,true,on' &&
          quality.maxAllOff === 128000 &&
          quality.hint === 'Audio to friends is losing packets: try High.' &&
          quality.mirror &&
          quality.cleared,
        JSON.stringify(quality)
      );
      // Fixed bitrate (cbr=1 in mungeOpus): over 10 s each sender sends its chosen rate, the fake mic's beeps and a sine alike;
      // muted, both send nothing (tune: enc.active), and unmuting resumes on the same connection with no new offer
      const fixed = await B.run(`await wait(1000); const p = [...rtc.peers.values()][0], senders = { voice: p.micSender, guitar: p.guitarSender };
      const mid = (s) => p.pc.getTransceivers().find((t) => t.sender === s)?.mid ?? null;
      const sent = async () => { const o = {}; (await p.pc.getStats()).forEach((s) => { if (s.type === 'outbound-rtp' && s.kind === 'audio') o[s.mid] = s; }); return o; };
      const kbps = (x, y) => (x && y ? Math.round(((y.bytesSent - x.bytesSent) * 8) / (y.timestamp - x.timestamp)) : null);
      const want = Object.fromEntries(Object.entries(senders).map(([k, s]) => [k, s.getParameters().encodings[0].maxBitrate / 1000]));
      const a = await sent(); await wait(10000); const b = await sent(), r = {};
      for (const [k, s] of Object.entries(senders)) r[k] = { kbps: kbps(a[mid(s)], b[mid(s)]), want: want[k] };
      const pc = p.pc, sdp = pc.localDescription.sdp; toggleMute(); await wait(1000); const c = await sent(); await wait(2000); const d = await sent();
      for (const [k, s] of Object.entries(senders)) r[k].muted = kbps(c[mid(s)], d[mid(s)]);
      toggleMute(); await wait(1000); const e = await sent(); await wait(2000); const f = await sent();
      for (const [k, s] of Object.entries(senders)) r[k].back = kbps(e[mid(s)], f[mid(s)]);
      r.same = p.pc === pc && pc.connectionState === 'connected' && pc.localDescription.sdp === sdp;
      // the last Low latency strip removed (a rebuild without pf-host's PCM): its track stays, silent, and sends nothing
      await rtc.restartMic(); await wait(1000); const g = await sent(); await wait(2000); const h = await sent();
      r.removed = { kbps: kbps(g[mid(p.guitarSender)], h[mid(p.guitarSender)]), on: rtc.guitar.getAudioTracks()[0].enabled, voice: kbps(g[mid(p.micSender)], h[mid(p.micSender)]), same: pc.localDescription.sdp === sdp };
      rtc.nat = { stop() {} }; rtc.applyMicOn(); // the fake back, for the checks below
      return r`);
      const nearRate = (x, want) => want > 0 && x != null && Math.abs(x - want) <= want * 0.1;
      check(
        'fixed bitrate: the voice and guitar senders each send their chosen rate (±10%) over 10 s',
        nearRate(fixed.voice.kbps, fixed.voice.want) && nearRate(fixed.guitar.kbps, fixed.guitar.want),
        JSON.stringify(fixed)
      );
      check(
        'fixed bitrate: muted sends nothing (no padded silence), unmuted sends the chosen rate again, no renegotiation',
        fixed.same && [fixed.voice, fixed.guitar].every((x) => x.muted != null && x.muted < 2 && nearRate(x.back, x.want)),
        JSON.stringify(fixed)
      );
      check(
        'guitar track: with no Low latency strip left its sender sends nothing (the voice goes on, no renegotiation)',
        fixed.removed.kbps != null && fixed.removed.kbps < 2 && !fixed.removed.on && nearRate(fixed.removed.voice, fixed.voice.want) && fixed.removed.same,
        JSON.stringify(fixed.removed)
      );
      // which mixes need the guitar track (rtc.guitarOn): a sent Low latency strip on the guitar bus, or the Song into the call;
      // a vocal with amp None (pf-host's voice bus: rack.voice), Send off or Mute leave it off. Made-up native parts (only
      // guitarOn reads them), re-tuned by applyGuitar as a Send, Mute, amp or Plays for change does
      const need = await B.run(`const p = [...rtc.peers.values()][0], t = rtc.guitar.getAudioTracks()[0], parts = rtc.mixParts, sdp = p.pc.localDescription.sdp, r = {};
      const strip = (input, voice) => ({ native: { rack: { voice } }, input });
      const mix = async (k, ps, song) => { rtc.mixParts = ps; rtc.trackSend = song; rtc.applyGuitar(); await wait(200); r[k] = [t.enabled, p.guitarSender.getParameters().encodings[0].active].join(); };
      await mix('vocal', [strip({ vocal: true }, true)], false); await mix('song', [strip({ vocal: true }, true)], true);
      await mix('amp', [strip({ vocal: true }, false)], false); await mix('sendOff', [strip({ send: false }, false)], false);
      await mix('muted', [strip({ muted: true }, false)], false); await mix('guitar', [strip({ vocal: true }, true), strip({}, false)], false);
      rtc.mixParts = parts; rtc.trackSend = true; rtc.applyGuitar(); r.same = p.pc.localDescription.sdp === sdp; return r`);
      check(
        'guitar track: off for a vocal-only mix (amp None), a Send off or muted strip; on for a sent guitar, a vocal with an amp, or the Song into the call (no renegotiation)',
        need.vocal === 'false,false' &&
          need.song === 'true,true' &&
          need.amp === 'true,true' &&
          need.sendOff === 'false,false' &&
          need.muted === 'false,false' &&
          need.guitar === 'true,true' &&
          need.same,
        JSON.stringify(need)
      );
      const GTR = `${IN} await until(() => [...state.media.values()].some((m) => m.guitar), 8000);
      const all = [...state.media.values()], g = all.find((m) => m.guitar), v = all.find((m) => m.peerId === g?.peerId && !m.guitar && !m.tile && !m.camera);
      const en = (m) => e[m?.stream.getAudioTracks()[0]?.id] ?? 0, val = (m) => +(m.gain?.gain.value ?? (m.el.muted ? 0 : m.el.volume)).toFixed(3);`;
      // the clip buffer's rings take the guitar track too: bob's own ring his mix and his guitar, ann's ring of bob his voice and guitar
      await Promise.all([A, B].map((t) => t.run('await clipOn(); return clip.on')));
      const ringOf = (t, who) => waitFor(t, `const r = clip.rings.get(${who}); return r?.srcs.size === 2 && [...r.srcs.keys()].map((k) => k.id)`, 6000);
      const rings = { bob: await ringOf(B, 'state.me'), ann: await ringOf(A, "state.members.find((m) => m.name === 'bob')?.id") };
      rings.guitar = await B.run('return rtc.guitar.getAudioTracks()[0].id');
      rings.annHasGuitar = await A.run(`${GTR} return !!clip.rings.get(g?.peerId)?.srcs.has(g?.stream.getAudioTracks()[0])`);
      await Promise.all([A, B].map((t) => t.run('clipOff()')));
      check(
        "clip buffer with a guitar track: your ring takes your mix and your guitar, a friend's ring their voice and their guitar",
        rings.bob?.length === 2 && rings.bob.includes(rings.guitar) && rings.ann?.length === 2 && rings.annHasGuitar,
        JSON.stringify(rings)
      );
      const gtr = await A.run(`${GTR} const r = { kind: rtc.remoteKinds.get(g?.stream.id), id: g?.stream.id, webAudio: !!g?.gain, voice: !!v, ring: !!g?.stopLevel };
      openEars(g.peerId, voiceTiles.get(g.peerId).tile); const q = (l) => $('ears-chans').querySelector(\`[aria-label="\${l}"]\`);
      const vol = q("bob's instrument volume"), t = q("Mute bob's instrument"); r.row = !!vol && !!q("bob's voice volume");
      vol.value = -8; vol.dispatchEvent(new Event('input')); r.vol = [val(g), val(v), vol.parentNode.querySelector('output').textContent].join();
      t.click(); r.mute = [val(g), val(v), t.getAttribute('aria-label'), t.getAttribute('aria-pressed'), person('bob').guitarMuted].join(); t.click();
      vol.value = 0; vol.dispatchEvent(new Event('input')); r.back = [val(g), val(v)].join();
      $('mixer-guitars-off').click(); r.off = [val(g), val(v), localStorage.guitarsOff, $('mixer-guitars-off').getAttribute('aria-pressed'), vol.closest('.ear-ch').classList.contains('off')].join();
      $('mixer-guitars-off').click(); r.on = [val(g), val(v), localStorage.guitarsOff].join();
      // each fader changes only its own stream, by what is heard: an analyser after each gain (A plays them on Web Audio; desktop
      // Chrome gives Web Audio a received stream only while an element plays it too: muted ones here); the meters read each stream
      const els = [g, v].map((m) => { const a = new Audio(); a.muted = true; a.srcObject = m.stream; a.play(); return a; });
      const ans = [g, v].map((m) => { const a = new AnalyserNode(rtc.actx, { fftSize: 2048 }); m.gain.connect(a); return a; }), buf = new Float32Array(2048);
      const energy = async () => { const e = [0, 0]; for (let k = 0; k < 60; k++) { ans.forEach((a, i) => { a.getFloatTimeDomainData(buf); e[i] += buf.reduce((s, x) => s + x * x, 0); }); await wait(25); } return e.map((x) => +x.toFixed(4)); };
      const set = async (l, n) => { const s = q(l); s.value = n; s.dispatchEvent(new Event('input')); await wait(150); }; // past the analyser's window
      await wait(500); r.both = await energy(); // [guitar, voice]
      // the ring reads his voice's meter: a steady tone into it (the fake mic's short beeps fall between watchLevel's 10 ms reads every 100 ms by luck of phase)
      const tone = new OscillatorNode(rtc.actx, { frequency: 440 }), half = new GainNode(rtc.actx, { gain: 0.5 }); tone.connect(half).connect(v.meter); tone.start();
      r.speaking = false; for (let k = 0; k < 40 && !r.speaking; k++) { r.speaking = state.speaking.has(v.peerId); await wait(50); }
      tone.stop(); half.disconnect();
      await set("bob's voice volume", -60); r.voiceOff = await energy(); await set("bob's voice volume", 0);
      await set("bob's instrument volume", -60); r.guitarOff = await energy(); await set("bob's instrument volume", 0);
      const top = earPop.chans.map(() => -100); for (let k = 0; k < 60; k++) { earPop.chans.forEach((c, i) => { top[i] = Math.max(top[i], c.meter.level().peak); }); await wait(25); } r.meters = top.map((x) => x > -60).join(); // the voice beeps: its loudest over 1.5 s
      await new Promise((ok) => { requestAnimationFrame(() => requestAnimationFrame(ok)); setTimeout(ok, 500); }); r.drawn = [...$('ears-chans').querySelectorAll('.ear-meter b')].map((b) => b.style.transform).join() + '|' + earPop.chans.map((c) => c.node.isConnected).join() + '|' + document.visibilityState;
      const b = $('ears-pop').getBoundingClientRect(); r.onScreen = b.left >= 0 && b.right <= innerWidth + 1 && b.top >= 0 && b.bottom <= innerHeight + 1;
      window.unEars = () => { els.forEach((a) => { a.pause(); a.srcObject = null; }); ans.forEach((a) => a.disconnect()); $('ears-pop').close(); }; return r`);
      await sleep(300);
      await shot(A, 'web-3b-ears-pop-phone.png');
      Object.assign(
        gtr,
        await A.run(`${GTR} unEars(); const r = {};
      const d = rtc.actx.createMediaStreamDestination(), o = window.oldOsc = new OscillatorNode(rtc.actx, { frequency: 330 }); o.connect(d); o.start();
      r.old = d.stream.id; rtc.peers.forEach((p) => { p.old = p.pc.addTrack(d.stream.getAudioTracks()[0], d.stream); });
      $('speaker-btn').click(); return r`)
      ); // the earpiece: <audio>, which desktop Chrome plays (and counts energy for); Web Audio alone it doesn't
      const g0 = await A.run(`${GTR} return { el: g?.el?.tagName, guitar: en(g) }`);
      await sleep(1500);
      gtr.earpiece = await A.run(`${GTR} const r = { el: g?.el?.tagName, energy: en(g) - ${g0.guitar} }; $('speaker-btn').click(); return r`);
      gtr.speaker = await A.run(`const g = [...state.media.values()].find((m) => m.guitar); return { webAudio: !!g?.gain, gain: g?.gain?.gain.value }`);
      const old = await B.run(`const id = ${JSON.stringify(gtr.old)}; await until(() => state.media.has(id), 8000); const m = state.media.get(id);
      return { el: m?.el?.tagName, guitar: !!m?.guitar, tile: !!m?.tile, ring: !!m?.stopLevel, volume: m?.el.volume, muted: m?.el.muted }`);
      await A.run(`rtc.peers.forEach((p) => { stopSenders(p.pc, [p.old]); delete p.old; }); oldOsc.stop()`);
      await B.run(
        `rtc.peers.forEach((p) => { stopSenders(p.pc, [p.guitarSender]); p.guitarSender = null; }); fakeOsc.stop(); rtc.guitar.getTracks().forEach((t) => t.stop()); rtc.gbus = rtc.guitar = rtc.nat = null; rtc.trackSend = false`
      );
      // your own speaking light (watchLevel on rtc.micMeter(): one analyser per sent track) from a steady tone as the mic (the fake
      // mic's short beeps fall between its 10 ms reads), on the direct path and on a 2-input mix: on, then off within ~300 ms of Mute;
      // the tile's ring (its class, toggled without a renderVoice) with it; silence keeps it on ~300 ms (no flicker between words)
      const speak = await B.run(`const real = rtc.openInput, o = new OscillatorNode(rtc.actx, { frequency: 440 }), td = rtc.actx.createMediaStreamDestination(); o.connect(td); o.start();
      rtc.openInput = async () => new MediaStream([td.stream.getAudioTracks()[0].clone()]);
      const lit = async (want) => { const t0 = performance.now(); for (let k = 0; k < 300; k++) { if (state.speaking.has(state.me) === want && voiceTiles.get(state.me)?.tile.classList.contains('speaking') === want) return Math.round(performance.now() - t0); await wait(10); } return null; };
      const round = async () => { const r = { direct: rtc.micDirect, on: await lit(true) }; toggleMute(); r.off = await lit(false); toggleMute(); r.back = await lit(true); return r; };
      const ends = () => rtc.mixParts.forEach((p) => p.stream?.getTracks().forEach((t) => t.stop())); // an ended track is reopened (a rebuild keeps live devices)
      ends(); await changeInputs(() => {}); const r = { direct: await round() };
      await changeInputs(() => rtc.inputs.push({ id: '', gain: 1, muted: false })); r.mix = await round();
      o.disconnect(); r.quiet = await lit(false); o.connect(td);
      await changeInputs(() => rtc.inputs.pop()); rtc.openInput = real; ends(); await changeInputs(() => {}); o.stop(); r.after = rtc.micDirect; return r`);
      const lights = (x) => x && x.on != null && x.off != null && x.off <= 300 && x.back != null;
      check(
        'your speaking light: on from your mic and off within ~300 ms of Mute, on the direct path and on a 2-input mix; the tile ring with it; held ~300 ms through silence',
        speak.direct.direct && lights(speak.direct) && !speak.mix.direct && lights(speak.mix) && speak.after && speak.quiet >= 150 && speak.quiet <= 800,
        JSON.stringify(speak)
      );
      check(
        "guitar track: B sends it on its own sender, labelled; A (iPhone: Web Audio) gets it as a guitar stream beside B's voice, energy on it, no speaking ring",
        sent.senders === 1 &&
          gtr.id === sent.id &&
          gtr.kind === 'guitar' &&
          gtr.webAudio &&
          gtr.voice &&
          !gtr.ring &&
          gtr.earpiece.el === 'AUDIO' &&
          gtr.earpiece.energy > 0.01 &&
          gtr.speaker.webAudio &&
          gtr.speaker.gain === 1,
        JSON.stringify({ sent, g0, gtr })
      );
      check(
        "guitar track: its own Instrument fader and mute in the quick popover (on screen at 390 px), and Mute friends' instruments (the mixer; the popover shows it off), leave B's voice alone",
        gtr.row && gtr.vol === '0.398,1,−8.0 dB' && gtr.mute === "0,1,Mute bob's instrument,true,true" && gtr.back === '1,1' && gtr.off === '0,1,on,true,true' && gtr.on === '1,1,off' && gtr.onScreen,
        JSON.stringify(gtr)
      );
      check(
        "My ears: each friend's fader changes only its own stream (energy after each gain: voice to 0 leaves the guitar, instrument to 0 leaves the voice); both meters read their stream; his speaking ring lights from his voice's meter",
        gtr.both[0] > 0.1 &&
          gtr.both[1] > 0 &&
          gtr.voiceOff[1] === 0 &&
          gtr.voiceOff[0] > gtr.both[0] / 2 &&
          gtr.guitarOff[0] === 0 &&
          gtr.guitarOff[1] > 0 &&
          gtr.meters === 'true,true' &&
          gtr.speaking &&
          /^scaleX\(.*scaleX\(/.test(gtr.drawn),
        JSON.stringify({ both: gtr.both, voiceOff: gtr.voiceOff, guitarOff: gtr.guitarOff, meters: gtr.meters, drawn: gtr.drawn, speaking: gtr.speaking })
      );
      // the popover on a computer: beside the tile it came from, on screen, no dark page over the call
      await B.run(`setView('call')`);
      await sleep(300);
      const earsPc = await B.run(`const m = state.members.find((x) => x.name === 'ann'), t = voiceTiles.get(m.id).tile; openEars(m.id, t);
      const b = $('ears-pop').getBoundingClientRect(), tb = t.getBoundingClientRect();
      return { open: $('ears-pop').open, anchored: $('ears-pop').classList.contains('anchored'), onScreen: b.left >= 0 && b.right <= innerWidth && b.top >= 0 && b.bottom <= innerHeight,
        near: b.top >= tb.bottom || b.bottom <= tb.top || (b.top >= tb.top && b.bottom <= tb.bottom), voice: !!$('ears-chans').querySelector('[aria-label="ann\\'s voice volume"]'),
        backdrop: getComputedStyle($('ears-pop'), '::backdrop').backgroundColor }`);
      await sleep(300);
      await shot(B, 'web-3g-ears-pop-computer.png');
      await B.run(`$('ears-pop').close()`);
      check(
        'the quick popover on a computer: anchored by the tile, on screen, no dimmed page',
        earsPc.open && earsPc.anchored && earsPc.onScreen && earsPc.near && earsPc.voice && earsPc.backdrop === 'rgba(0, 0, 0, 0)',
        JSON.stringify(earsPc)
      );
      check(
        "an unlabelled second audio track (an older app's view of a guitar track) plays as a voice",
        old.el === 'AUDIO' && !old.guitar && !old.tile && old.ring && old.volume === 1 && !old.muted,
        JSON.stringify(old)
      );
    } // guitar
    if (mine('mixer')) {
      check.quiet = false;
      await A.run(TAB('voice'));
      await A.run(`$('mixer-btn').click()`);
      await sleep(500);
      const addApp = await A.run(`return [...document.querySelectorAll('#strips .strip.add')].map((b) => b.textContent).join('|') + ($('strips').querySelector('.lamp.low') ? '|low latency' : '')`);
      // My ears: a compact strip per friend in the call (bob), with the output and Mute instr.; its Voice fader is bob's volume; its Deafen the call's
      const earsMix = await A.run(`const s = [...$('ears-list').querySelectorAll('.ear-strip')], v = $('ears-list').querySelector('[aria-label="bob\\'s voice volume"]');
      const m = [...state.media.values()].find((x) => nameOf(x.peerId) === 'bob' && x.meter && !x.guitar), val = () => m.gain?.gain.value ?? m.el.volume;
      const r = { strips: s.map((x) => x.getAttribute('aria-label')).join(), output: !!$('output-device').closest('.ears'), instrOff: !!$('mixer-guitars-off').closest('.ears'), meters: ears.chans.length,
        strip: !!(s[0]?.matches('.strip') && v?.matches('.fader-row') && s[0].querySelector('.ear-ch .ear-meter')), lamp: s[0]?.querySelector('.lamp.ear-mute')?.getAttribute('aria-label'),
        name: [$('strips').querySelector('[aria-label="Input 1 name"]').placeholder, !!$('strips').querySelector('section[aria-label="Input 1"]').style.getPropertyValue('--strip-color')].join() };
      v.value = -10.5; v.dispatchEvent(new Event('input')); r.vol = val(); v.value = 0; v.dispatchEvent(new Event('input')); r.back = val();
      $('ears-deafen').click(); r.deafen = [state.deafened, $('ears-deafen').getAttribute('aria-pressed'), val()].join(); $('ears-deafen').click(); r.undeafen = [state.deafened, val()].join(); return r`);
      check(
        "My ears in the mixer on a phone (#650): bob's row (Voice: his volume, the quick popover's row fader and meter, its Mute), the Output and Mute instr. there, its Deafen the call's (it wins over his fader); an unnamed input says what it is (Voice) and has a color",
        earsMix.strip &&
          earsMix.lamp === "Mute bob's voice" &&
          earsMix.name === 'Voice,true' &&
          earsMix.strips === 'bob' &&
          earsMix.output &&
          earsMix.instrOff &&
          earsMix.meters === 1 &&
          Math.abs(earsMix.vol - 10 ** (-10.5 / 20)) < 1e-6 &&
          earsMix.back === 1 &&
          earsMix.deafen === 'true,true,0' &&
          earsMix.undeafen === 'false,1',
        JSON.stringify(earsMix)
      );
      check('mixer has no Add app and no Low latency switch in the browser (no native engine)', !/Add app|Add guitar|low latency/.test(addApp), addApp);
      // #650: on a phone the mixer is a list of cards: each input's name, device, one Adjust, a row fader with its level
      // under it, then Send, Hear and Mute; every control at least 44 px tall (the fader is #772's row: 40 px to touch);
      // a card's fader sets the same gain a computer's strip does; To call and Scenes give way to the top bar's ⋯
      const cards = await A.run(`await changeInputs(() => rtc.inputs.push({ id: '', gain: 1, muted: false })); await wait(200);
        const s = [...$('strips').querySelectorAll('.strip:not(.add)')], f = $('strips').querySelector('[aria-label="Input 1 level"]');
        const small = [...$('mixer').querySelectorAll('#mixer-inputs :is(button, select, input), .mixer-head button')].filter((c) => c.checkVisibility() && !c.matches('.ui-fader'))
          .map((c) => [c.getAttribute('aria-label') ?? c.textContent, Math.round(c.getBoundingClientRect().height)]).filter(([, h]) => h < 44);
        f.value = -6; f.dispatchEvent(new Event('input'));
        return { cards: $('mixer').classList.contains('cards'), n: s.length, row: f.matches('.fader-row'), meter: !!s[0].querySelector('.ear-meter'), adjust: !!s[0].querySelector('[aria-label^="Input 1 adjust"]'),
          lamps: [...s[0].querySelectorAll('.lamps .lamp')].filter((b) => b.checkVisibility()).map((b) => b.textContent).join(), small, gain: +rtc.inputs[0].gain.toFixed(3),
          master: $('mixer').querySelector('.master').checkVisibility(), more: $('mixer-more').checkVisibility() && !$('scenes-open').checkVisibility() }`);
      check(
        'phone mixer (#650): a card per input (a row fader with its level under it, one Adjust, Send, Hear, Mute), every control 44 px tall or more, its fader the same gain as a computer strip; Scenes and To call in the ⋯',
        cards.cards && cards.n === 2 && cards.row && cards.meter && cards.adjust && cards.lamps === 'Send,Hear,Mute' && !cards.small.length && cards.gain === 0.501 && !cards.master && cards.more,
        JSON.stringify(cards)
      );
      // the cards are Svelte (mixer-card.svelte, S7): a finger's tap (touch events, not a click()) reaches their handlers
      const tap = async (label) => {
        const b = await A.run(
          `const b = $('strips').querySelector('[aria-label="${label}"]'); b.scrollIntoView({ block: 'center' }); await wait(100); const r = b.getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 }`
        );
        await A.cdp('Input.dispatchTouchEvent', { type: 'touchStart', touchPoints: [b] });
        await A.cdp('Input.dispatchTouchEvent', { type: 'touchEnd', touchPoints: [] });
        await sleep(300);
      };
      const pressed = () => A.run(`return [rtc.inputs[1].listen, $('strips').querySelector('[aria-label="Input 2 hear"]').getAttribute('aria-pressed')].join()`);
      await tap('Input 2 hear');
      const touch = { on: await pressed() };
      await tap('Input 2 hear');
      touch.off = await pressed();
      await tap('Input 1 adjust: trim, noise, gate, EQ and pan');
      touch.adjust = await A.run(`const p = $('strips').querySelector('section[aria-label="Input 1"] .strip-pop'), open = p.matches(':popover-open, .open'); p.hidePopover(); return open`);
      check(
        "phone mixer cards (Svelte) answer a finger: a tap on Hear turns it on and off, a tap on Adjust opens the input's settings",
        touch.on === 'true,true' && touch.off === 'false,false' && touch.adjust,
        JSON.stringify(touch)
      );
      if (SHOTS) {
        const theme = (t) => A.run(`document.documentElement.dataset.theme = document.documentElement.dataset.scheme = '${t}'; await wait(400)`);
        for (const [w, h] of [
          [375, 812],
          [390, 844],
          [430, 932],
          [844, 390]
        ])
          for (const t of ['dark', 'light']) {
            await A.cdp('Emulation.setDeviceMetricsOverride', { width: w, height: h, deviceScaleFactor: 2, mobile: true });
            await theme(t);
            await A.run(`mixerTab('inputs'); await wait(300)`);
            await shot(A, `web-650-inputs-${w}-${t}.png`);
            await A.run(`mixerTab('friends'); await wait(300)`);
            await shot(A, `web-650-friends-${w}-${t}.png`);
          }
        await A.cdp('Emulation.setDeviceMetricsOverride', { width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
        await A.run(`delete document.documentElement.dataset.theme; delete document.documentElement.dataset.scheme; mixerTab('inputs'); await wait(300)`);
      }
      await A.run(`await changeInputs(() => rtc.inputs.splice(1)); rtc.setGain(0, 1); saveInputs(); renderMixer()`);
      await shot(A, 'web-5-mixer.png');
      if (SHOTS) {
        await A.run(`mixerTab('friends')`);
        await sleep(400);
        await shot(A, 'web-5k-mixer-friends-phone.png');
        await A.run(`mixerTab('inputs')`);
      } // the Friends view on a phone: bob's strip
      // Add input asks what it's for, the guess focused: Enter adds it (a mic: Voice). No Instrument (no pf-host here); DAW / Music
      // only once a virtual cable is listed (here a made-up BlackHole, picked as the guess)
      const chooser = await A.run(`const d = $('add-dialog'), keys = () => [...d.querySelectorAll('[data-preset]')].map((b) => b.dataset.preset).join();
      $('strips').querySelector('[aria-label="Add input to the mix"]').click();
      return { open: d.open, keys: keys(), focused: document.activeElement?.dataset.preset, inputs: rtc.inputs.length }`);
      await shot(A, 'web-5b-add-input.png');
      await A.cdp('Input.dispatchKeyEvent', { type: 'keyDown', key: 'Enter', code: 'Enter', windowsVirtualKeyCode: 13, text: '\r' });
      await A.cdp('Input.dispatchKeyEvent', { type: 'keyUp', key: 'Enter', code: 'Enter', windowsVirtualKeyCode: 13 });
      Object.assign(
        chooser,
        await A.run(`const d = $('add-dialog'), x = rtc.inputs.at(-1), r = { closed: !d.open, added: rtc.inputs.length, ns: x.ns, type: x.type };
      await changeInputs(() => rtc.inputs.pop()); const devices = state.devices;
      state.devices = [{ kind: 'audioinput', deviceId: 'bh', groupId: 'bh', label: 'BlackHole 2ch' }, ...devices]; renderMixer();
      $('strips').querySelector('[aria-label="Add input to the mix"]').click(); r.withCable = [...d.querySelectorAll('[data-preset]')].map((b) => b.dataset.preset).join();
      r.guess = d.querySelector('[autofocus]')?.dataset.preset; d.querySelector('button[value="cancel"]').click(); r.cancelled = !d.open && rtc.inputs.length === r.added - 1;
      state.devices = devices; renderMixer(); return r`)
      );
      check(
        'add input: a chooser with the guess focused, Enter adds a Voice input; no Instrument in the browser, DAW / Music once a virtual cable is listed',
        chooser.open &&
          chooser.keys === 'voice,vocal' &&
          chooser.focused === 'voice' &&
          chooser.closed &&
          chooser.added === chooser.inputs + 1 &&
          chooser.ns === 'standard' &&
          !chooser.type &&
          chooser.withCable === 'voice,vocal,daw' &&
          chooser.guess === 'daw' &&
          chooser.cancelled,
        JSON.stringify(chooser)
      );
      // A strip added or removed in place (the persistent bus): A's first input a 330 Hz tone (sent direct, then taken into the
      // mix as a clone of its track), the added ones silent and muted, opens counted. Adding opens only the new device and
      // keeps the first strip's part; once mixed the bus and the sent track stay (no replaceTrack): the bus's level never drops
      // (sampled every 10 ms) and B's energy holds across the add and a removal.
      const BUS = `const sent = () => [...rtc.peers.values()][0].micSender.track;
      const watch = () => { const bus = rtc.bus?.gain, a = new AnalyserNode(rtc.actx, { fftSize: 1024 }), b = new Float32Array(1024); bus?.connect(a);
        let min = 1, on = true; const t0 = performance.now(); // a new analyser reads zeros at first
        (async () => { while (on) { a.getFloatTimeDomainData(b); let p = 0; for (const v of b) p = Math.max(p, Math.abs(v)); if (performance.now() - t0 > 100) min = Math.min(min, p); await wait(10); } })();
        return () => { on = false; bus?.disconnect(a); return bus ? +min.toFixed(3) : null; }; };
      const step = async (edit) => { const mic = rtc.mic, first = rtc.part(rtc.inputs[0]), stop = watch(); await wait(200); window.opens = 0; const t = performance.now();
        edit(); await rtc.restartMic(); const r = { ms: Math.round(performance.now() - t), opens, sameTrack: rtc.mic === mic && sent() === mic.getAudioTracks()[0], firstKept: rtc.part(rtc.inputs[0]) === first,
          order: rtc.mixParts.every((p, k) => p.input === rtc.inputs[k]) }; await wait(300); r.min = stop(); return r; };`;
      const bus = {
        second:
          await A.run(`${BUS} window.realOpen = rtc.openInput; window.opens = 0; window.busTone = new OscillatorNode(rtc.actx, { frequency: 330 }); const td = rtc.actx.createMediaStreamDestination(); busTone.connect(td); busTone.start();
    rtc.openInput = async (x) => { opens++; return x === rtc.inputs[0] ? new MediaStream([td.stream.getAudioTracks()[0].clone()]) : rtc.actx.createMediaStreamDestination().stream; };
      rtc.part(rtc.inputs[0]).stream.getTracks().forEach((t) => t.stop()); await rtc.restartMic(); /* an ended track is reopened: the tone now */ await wait(300); const lone = rtc.micDirect, r = await step(() => rtc.inputs.push({ id: '', gain: 1, muted: true })); return { lone, ...r }`)
      };
      const energyB = () =>
        B.run(`let e = 0; for (const p of rtc.peers.values()) (await p.pc.getStats()).forEach((r) => { if (r.type === 'inbound-rtp' && r.kind === 'audio') e += r.totalAudioEnergy; }); return e`);
      const across = async (code) => {
        const e0 = await energyB();
        const [r] = await Promise.all([A.run(`${BUS} ${code}`), sleep(1500)]);
        return { ...r, energy: +((await energyB()) - e0).toFixed(4) };
      };
      bus.base = await across('await wait(1);');
      bus.third = await across(`return step(() => rtc.inputs.push({ id: '', gain: 1, muted: true }))`);
      bus.removed = await across(`return step(() => rtc.inputs.splice(1, 1))`);
      // reordered (tone, silent): input 1 dragged by its grip (real touches) past input 2, then ← on its grip, then Enter on it
      // and Enter on its menu's Move right (real keys): each saved in that order, the focus kept on the moved strip, said; no device opens and no
      // rebuild (the parts, bus and sent track stay; no gap on the bus), B's energy holds
      bus.reorder = { e0: await energyB(), t0: Date.now() };
      await A.run(`${BUS} window.said = []; new MutationObserver(() => said.push($('mixer-status').textContent)).observe($('mixer-status'), { childList: true, characterData: true, subtree: true }); // every announcement: the hot fake mic's clipping line may take the live region's text
      window.moved = { mic: rtc.mic, parts: rtc.mixParts, inputs: [...rtc.inputs], track: sent(), stop: watch(), builds: 0, rm: rtc.restartMic }; window.opens = 0;
      rtc.restartMic = (...x) => { moved.builds++; return moved.rm.apply(rtc, x); }; renderMixer();`);
      const grip = await A.run(`const r = (s) => $('strips').querySelector(s).getBoundingClientRect(), g = r('[aria-label="Move input 1"]'), s2 = r('section[aria-label="Input 2"]');
      return { x: g.x + g.width / 2, y: g.y + g.height / 2, to: s2.bottom - 12 }`); // cards (#650): down the page
      await A.cdp('Input.dispatchTouchEvent', { type: 'touchStart', touchPoints: [{ x: grip.x, y: grip.y }] });
      for (let i = 1; i <= 5; i++) {
        await A.cdp('Input.dispatchTouchEvent', { type: 'touchMove', touchPoints: [{ x: grip.x, y: grip.y + ((grip.to - grip.y) * i) / 5 }] });
        if (i === 2) await shot(A, 'web-drag-1-lifted-phone.png'); // a frame sequence of the drag (#634)
      }
      bus.reorder.mid = await A.run(
        `await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))); return { ghost: !!document.querySelector('.drag-ghost.strip:popover-open'), gap: [...$('strips').children].find((s) => s.input === moved.inputs[1])?.style.translate, dragging: !!$('strips').querySelector('.strip.dragging'), color: moved.inputs.map((x) => [...$('strips').children].find((s) => s.input === x)?.style.getPropertyValue('--strip-color')).join() }`
      );
      await shot(A, 'web-drag-2-gap-phone.png');
      await A.cdp('Input.dispatchTouchEvent', { type: 'touchEnd', touchPoints: [] });
      await sleep(200);
      await shot(A, 'web-drag-3-landed-phone.png');
      const ORDER = `const [a, b] = moved.inputs, saved = JSON.parse(localStorage.inputs).map((x) => !!x.muted).join(), at = (x) => rtc.inputs.indexOf(x);
      return { order: [at(a), at(b)].join(), saved, focus: document.activeElement?.getAttribute('aria-label'), said: said.splice(0).join('|'), color: [a, b].map((x) => [...$('strips').children].find((s) => s.input === x)?.style.getPropertyValue('--strip-color')).join() }`;
      bus.reorder.dragged = await A.run(ORDER);
      await A.run(`$('strips').querySelector('[aria-label="Move input 2"]').focus()`);
      for (const type of ['keyDown', 'keyUp']) await A.cdp('Input.dispatchKeyEvent', { type, key: 'ArrowUp', code: 'ArrowUp', windowsVirtualKeyCode: 38 });
      await sleep(200);
      bus.reorder.left = await A.run(ORDER);
      const enter = async () => {
        for (const type of ['keyDown', 'keyUp']) await A.cdp('Input.dispatchKeyEvent', { type, key: 'Enter', code: 'Enter', windowsVirtualKeyCode: 13, ...(type === 'keyDown' && { text: '\r' }) });
        await sleep(200);
      };
      await enter();
      bus.reorder.menu = await A.run(`return [...document.querySelectorAll('.jam-menu:popover-open button')].map((b) => b.textContent).join() + '|' + document.activeElement?.textContent`);
      await enter();
      bus.reorder.alt = await A.run(ORDER);
      await sleep(Math.max(0, 1500 - (Date.now() - bus.reorder.t0)));
      Object.assign(
        bus.reorder,
        await A.run(`${BUS} moveInput(moved.inputs[0], 0); rtc.restartMic = moved.rm;
      return { opens, builds: moved.builds, same: rtc.mic === moved.mic && rtc.mixParts === moved.parts && sent() === moved.track, min: moved.stop() }`)
      );
      bus.reorder.energy = +((await energyB()) - bus.reorder.e0).toFixed(4);
      const ro = bus.reorder;
      check(
        "mixer cards reordered on a phone: dragged by the grip (touch: a lifted copy, the other card slid aside to the gap), ↑ on the grip and its menu (Enter: only Move down, focused) move it; each saved in that order, focus kept on the moved strip, said; no device opens, no rebuild, the bus and sent track stay, B's energy holds",
        ro.mid.ghost &&
          /px/.test(ro.mid.gap) &&
          ro.mid.dragging &&
          ro.dragged.order === '1,0' &&
          ro.dragged.saved === 'true,false' &&
          /moved to place 2 of 2/.test(ro.dragged.said) &&
          ro.dragged.color === ro.mid.color && // each strip keeps its color through a move (it was by place)
          ro.left.color === ro.mid.color &&
          ro.left.order === '0,1' &&
          ro.left.saved === 'false,true' &&
          ro.left.focus === 'Move input 1' &&
          /place 1 of 2/.test(ro.left.said) &&
          ro.menu === 'Move down|Move down' &&
          ro.alt.order === '1,0' &&
          ro.alt.focus === 'Move input 2' &&
          ro.opens === 0 &&
          ro.builds === 0 &&
          ro.same &&
          ro.min > 0.1 &&
          ro.energy > bus.base.energy * 0.8,
        JSON.stringify(ro)
      );
      // (#722's sideways scroll to the phone's edge went with the console on phones: cards stack down the page, #650)
      // an app joining a lone mic (here none: the browser has no Add app, so a silent strip in error) takes the mic into the
      // mix with a send, on its kept device; removed, direct again; a Low latency strip in error (no pf-host) beside it builds
      bus.app = await A.run(`rtc.inputs.splice(1); await rtc.restartMic(); window.opens = 0; rtc.inputs.push({ app: 'Nope', gain: 1 }); await rtc.restartMic(); renderMixer();
      const p = rtc.part(rtc.inputs[0]); return { opens, send: !!p.send, live: p.stream?.getAudioTracks()[0]?.readyState, app: !!rtc.part(rtc.inputs[1])?.error }`);
      bus.appOn = await across('await wait(1);');
      bus.noApp = await A.run(`rtc.inputs.pop(); await rtc.restartMic(); renderMixer(); return { direct: rtc.micDirect, live: rtc.mic.getAudioTracks()[0].readyState }`);
      bus.appOff = await across('await wait(1);');
      bus.broken = await A.run(`${BUS} rtc.inputs.push({ type: 'guitar', key: 'broken', native: {}, gain: 1 });
      const built = await Promise.race([rtc.restartMic().then(() => true, (e) => e.message), wait(8000).then(() => 'timeout')]); renderMixer();
      const g = rtc.part(rtc.inputs[1]); return { built, error: !!g?.error, level: g?.level().rms, send: !!rtc.part(rtc.inputs[0])?.send }`);
      bus.brokenOn = await across('await wait(1);');
      await A.run(`busTone.stop(); rtc.inputs.splice(1); rtc.openInput = realOpen; rtc.mixParts.forEach((p) => p.stream?.getTracks().forEach((t) => t.stop())); await rtc.restartMic(); renderMixer()`);
      console.log(
        `      add a second input (lone direct mic → mix): ${bus.second.ms} ms, ${bus.second.opens} open(s); a third: ${bus.third.ms} ms, ${bus.third.opens}; remove one: ${bus.removed.ms} ms, ${bus.removed.opens}`
      );
      check(
        'a strip added or removed in place: only the new device opens, the first strip, the bus and the sent track stay (no gap on the bus, energy at B holds); mixParts in inputs order',
        bus.second.lone &&
          bus.second.opens === 1 &&
          bus.second.order &&
          bus.third.opens === 1 &&
          bus.removed.opens === 0 &&
          [bus.third, bus.removed].every((s) => s.sameTrack && s.firstKept && s.order && s.min > 0.1 && s.energy > bus.base.energy * 0.8),
        JSON.stringify(bus)
      );
      check(
        'an app joining a lone mic: the mic goes into the mix with a send on its kept device, B hears it; the app gone, direct and heard; a Low latency strip in error beside it: the mix builds, the mic heard',
        bus.app.opens === 0 &&
          bus.app.send &&
          bus.app.live === 'live' &&
          bus.app.app &&
          bus.noApp.direct &&
          bus.noApp.live === 'live' &&
          bus.broken.built === true &&
          bus.broken.error &&
          bus.broken.level === -100 &&
          bus.broken.send &&
          [bus.appOn, bus.appOff, bus.brokenOn].every((s) => s.energy > bus.base.energy * 0.8),
        JSON.stringify(bus)
      );
      // the Trim slot (first in a mic's well): its popover's slider over the input meter; a trim takes the lone mic off the
      // direct path (its trim node at the gain, the input level the raw peak + the trim), 0 puts it back; a converter clip
      // (stubbed: the fake mic never clips) turns the slot red, saying Clipping, and its popover says what to turn down
      const trim = await A.run(`const q = (l) => $('strips').querySelector(\`[aria-label="\${l}"]\`);
      const set = async (db) => { const s = q('Input 1 trim'); s.value = db; s.dispatchEvent(new Event('input')); s.dispatchEvent(new Event('change')); await wait(50); await rtc.rebuilding; await wait(200); };
      renderMixer(); const quiet = !/clipping/i.test($('mixer-status').textContent); // a plain render says no clip (the popover's hidden line isn't announced)
      const slot = $('strips').querySelector('.set-slot'), r = { quiet, label: slot.getAttribute('aria-label'), direct: rtc.micDirect }; slot.click(); await wait(150);
      r.focus = document.activeElement?.getAttribute('aria-label'); r.meter = !!q('Input 1 trim')?.closest('.gate')?.querySelector('.trim-level'); r.agc = q('Input 1 auto level')?.checked;
      await set(6);
      const p = rtc.part(rtc.inputs[0]); Object.assign(r, { saved: rtc.inputs[0].trim, mixed: !rtc.micDirect, gain: p.trim?.gain.value, says: $('strips').querySelector('.set-slot').textContent, level: p.inLevel() });
      const heard = [], mo = new MutationObserver(() => heard.push($('mixer-status').textContent)); mo.observe($('mixer-status'), { childList: true, characterData: true, subtree: true });
      clipSaid = 0; const real = p.inLevel; p.inLevel = () => ({ raw: 0, peak: 6 }); await wait(200); mo.disconnect(); // clipSaid: one clip said per 5 s, a meter's too
      r.clipLine = [...$('strips').querySelectorAll('.strip-pop .strip-error')].some((x) => !x.hidden && /clipping before the app/.test(x.textContent)) && $('strips').querySelector('.set-slot').textContent === 'TrimClipping'; r.red = $('strips').querySelector('.set-slot').classList.contains('err'); const adj = q('Input 1 adjust: trim, noise, gate, EQ and pan'); r.card = [adj?.textContent, adj?.classList.contains('err')].join(); // a phone's card says it too (#650)
      r.said = heard.filter((t) => /clipping before the app/.test(t)).length; $('strips').querySelector('.strip-pop.open')?.hidePopover(); p.inLevel = real;
      await set(0); Object.assign(r, { back: rtc.micDirect, unset: rtc.inputs[0].trim }); return r`);
      check(
        "a strip's Trim: its slot opens the trim over the input meter (Auto level on in voice mode); +6 dB leaves the direct path at that gain, the input level follows; a converter clip turns it red saying Clipping, what to do in its popover and said once (a plain render says nothing of it); 0 dB is direct again",
        trim.quiet &&
          trim.said === 1 &&
          trim.label === 'Input 1 trim: 0 dB' &&
          trim.direct &&
          trim.focus === 'Input 1 trim' &&
          trim.meter &&
          trim.agc &&
          trim.saved === 6 &&
          trim.mixed &&
          Math.abs(trim.gain - 1.995) < 0.01 &&
          trim.says === 'Trim+6 dB' &&
          (trim.level.raw > -100 ? trim.level.peak === trim.level.raw + 6 : trim.level.peak === -100) &&
          trim.clipLine &&
          trim.red &&
          trim.card === 'AdjustClipping,true' &&
          trim.back &&
          trim.unset === undefined,
        JSON.stringify(trim)
      );
      // the EQ slot (after the Gate): its popover's high-pass and bands move the strip's BiquadFilterNodes (their response:
      // pf-host's built-in EQ's bands), live; a band off flat takes the lone mic off Direct, saved and read back as at launch
      // (noiseSaved); a double-click puts a band back at 0 dB, and all flat is Direct again
      const eq = await A.run(`const q = (l) => $('strips').querySelector(\`[aria-label="\${l}"]\`), r = {};
      const settle = async () => { await wait(50); await rtc.rebuilding; await wait(250); };
      const slide = async (l, v) => { const s = q(l); s.value = v; s.dispatchEvent(new Event('input')); s.dispatchEvent(new Event('change')); await settle(); };
      const resp = () => { const f = new Float32Array([30, 60, 1000, 10000]), m = new Float32Array(4), ph = new Float32Array(4), db = [0, 0, 0, 0];
        for (const n of rtc.part(rtc.inputs[0])?.eq ?? []) { n.getFrequencyResponse(f, m, ph); m.forEach((x, k) => (db[k] += 20 * Math.log10(x))); } return db.map((x) => +x.toFixed(2)); };
      renderMixer(); Object.assign(r, { direct: rtc.micDirect, off: !!q('Input 1 EQ: off') }); q('Input 1 EQ: off').click(); await wait(150); r.focus = document.activeElement?.getAttribute('aria-label');
      await slide('Input 1 EQ low', 6); Object.assign(r, { mixed: !rtc.micDirect, low: resp(), says: q('Input 1 EQ: on')?.textContent, open: !!$('strips').querySelector('.strip-pop.open') });
      await slide('Input 1 EQ mid', 6); r.mid = resp();
      await slide('Input 1 EQ mid freq', 24); r.freq = [q('Input 1 EQ mid freq').getAttribute('aria-valuetext'), rtc.part(rtc.inputs[0]).eq[2].frequency.value];
      await slide('Input 1 EQ mid freq', 14); await slide('Input 1 EQ high', 6); r.high = resp();
      const hp = q('Input 1 EQ high-pass'); hp.value = '80'; hp.dispatchEvent(new Event('change')); await settle(); r.hp = resp();
      r.launch = noiseSaved(JSON.parse(localStorage.inputs)[0]).eq;
      for (const l of ['low', 'mid', 'high']) { q('Input 1 EQ ' + l).dispatchEvent(new MouseEvent('dblclick', { bubbles: true })); await settle(); }
      q('Input 1 EQ high-pass').value = '0'; q('Input 1 EQ high-pass').dispatchEvent(new Event('change')); await settle();
      Object.assign(r, { back: rtc.micDirect, flat: !!q('Input 1 EQ: off') }); $('strips').querySelector('.strip-pop.open')?.hidePopover(); return r`);
      const near = (x, v, d = 0.3) => Math.abs(x - v) < d;
      check(
        "a strip's EQ: its slot opens the high-pass and the bands; Low, Mid (at 1 kHz, its steps to 10 kHz), High +6 dB and an 80 Hz high-pass shape the strip's response, live; off flat leaves the direct path, saved and read back as at launch; double-clicks and Off are flat and direct again",
        eq.direct &&
          eq.off &&
          eq.focus === 'Input 1 EQ high-pass' &&
          eq.mixed &&
          eq.says === 'EQOn' &&
          eq.open &&
          eq.low[0] > 5 &&
          eq.low[1] > 4 &&
          near(eq.low[2], 0) &&
          near(eq.low[3], 0) &&
          near(eq.mid[2], 6) &&
          eq.freq[0] === '10 kHz' &&
          Math.abs(eq.freq[1] - 10000) < 1 &&
          eq.high[3] > 5 &&
          near(eq.high[2], eq.mid[2], 0.6) &&
          eq.hp[0] < eq.high[0] - 10 &&
          JSON.stringify(eq.launch) === JSON.stringify({ low: 6, mid: 6, freq: 1000, high: 6, hp: 80 }) &&
          eq.back &&
          eq.flat,
        JSON.stringify(eq)
      );
      // the pan dial (every strip, right above the dB pill): a lone mic (a mono tone, as voice mode captures it) turned hard
      // left by its keys leaves the direct path once let go, saved and read back as at launch (noiseSaved); a double-click
      // centres it, direct again. Mixed (a second, muted input): centre is both sides alike, hard left the call bus's right
      // side silent and the left as loud, centre again alike; the dials line up across the strips at 390 px
      const pan = await A.run(`const q = (l) => $('strips').querySelector(\`[aria-label="\${l}"]\`), r = {};
      const realOpen = rtc.openInput, o = new OscillatorNode(rtc.actx, { frequency: 330 }), td = new MediaStreamAudioDestinationNode(rtc.actx, { channelCount: 1 }); o.connect(td); o.start();
      rtc.openInput = async () => new MediaStream([td.stream.getAudioTracks()[0].clone()]);
      const reopen = async () => { rtc.mixParts.forEach((p) => p.stream?.getTracks().forEach((t) => t.stop())); await rtc.restartMic(); renderMixer(); await wait(200); };
      const open = async () => { if (!q('Input 1 pan').checkVisibility()) { q('Input 1 adjust: trim, noise, gate, EQ and pan').click(); await wait(150); } }; // a phone's card (#650): the pan is in its Adjust
      const key = async (k) => { await open(); q('Input 1 pan').focus(); document.activeElement.dispatchEvent(new KeyboardEvent('keydown', { key: k, bubbles: true })); await wait(400); /* a key's edit lands 300 ms after the last */ await rtc.rebuilding; await wait(200); };
      const dbl = async () => { q('Input 1 pan').dispatchEvent(new MouseEvent('dblclick', { bubbles: true })); await wait(50); await rtc.rebuilding; await wait(200); };
      const lr = async () => { await wait(300); const sp = new ChannelSplitterNode(rtc.actx, { numberOfOutputs: 2 }); rtc.bus.out.connect(sp);
        const an = [0, 1].map((c) => { const a = new AnalyserNode(rtc.actx, { fftSize: 2048 }); sp.connect(a, c); return a; }); await wait(150);
        const v = an.map((a) => { const b = new Float32Array(2048); a.getFloatTimeDomainData(b); let s = 0; for (const x of b) s += x * x; return +(10 * Math.log10(s / 2048 || 1e-12)).toFixed(1); });
        rtc.bus.out.disconnect(sp); return v; };
      await reopen(); const d = q('Input 1 pan');
      Object.assign(r, { direct: rtc.micDirect, role: d.getAttribute('role'), text: d.getAttribute('aria-valuetext'), inAdjust: !!d.closest('.strip-pop') });
      await key('Home');
      Object.assign(r, { left: q('Input 1 pan').getAttribute('aria-valuetext'), shows: q('Input 1 pan').closest('.pan-zone').textContent, mixed: !rtc.micDirect, saved: JSON.parse(localStorage.inputs)[0].pan, launch: noiseSaved(JSON.parse(localStorage.inputs)[0]).pan, focus: document.activeElement?.getAttribute('aria-label') });
      r.loneLR = await lr();
      await dbl(); Object.assign(r, { centred: q('Input 1 pan').getAttribute('aria-valuetext'), back: rtc.micDirect, unset: JSON.parse(localStorage.inputs)[0].pan });
      await changeInputs(() => rtc.inputs.push({ id: '', gain: 1, muted: true })); await reopen();
      r.centre = await lr(); await key('Home'); r.hardLeft = await lr(); await dbl(); r.again = await lr();
      o.stop(); rtc.openInput = realOpen; await changeInputs(() => rtc.inputs.splice(1)); await reopen(); r.end = rtc.micDirect; return r`);
      const alike = (x) => Math.abs(x[0] - x[1]) < 0.5 && x[0] > -40;
      check(
        "a phone card's pan dial (#650): in its Adjust settings, a slider saying Centre; hard left by its keys takes a lone mic off the direct path, saved and read back as at launch, focus kept; a double-click centres it, direct again",
        pan.direct &&
          pan.role === 'slider' &&
          pan.text === 'Centre' &&
          pan.inAdjust &&
          pan.left === '100% left' &&
          /L100/.test(pan.shows) &&
          pan.mixed &&
          pan.saved === -1 &&
          pan.launch === -1 &&
          pan.focus === 'Input 1 pan' &&
          pan.loneLR[1] < -100 &&
          pan.loneLR[0] > -40 &&
          pan.centred === 'Centre' &&
          pan.back &&
          pan.unset === undefined &&
          pan.end,
        JSON.stringify(pan)
      );
      check(
        "a strip's pan on the call bus: a mono input at centre on both sides alike; hard left the right side silent, the left as loud (a balance); centre again alike",
        alike(pan.centre) && pan.hardLeft[1] < -100 && Math.abs(pan.hardLeft[0] - pan.centre[0]) < 0.5 && alike(pan.again) && Math.abs(pan.again[0] - pan.centre[0]) < 0.5,
        JSON.stringify(pan)
      );
      // Protect from clipping: an offline render of the worklet in the browser's own Web Audio (+12 dBFS held at the
      // ceiling, no lag: the quiet part bit-exact, sample for sample); a mixed call bus has it, posting its gain reduction;
      // its lamp is on by default, saved when turned off and on
      const prot = await A.run(`const ctx = new OfflineAudioContext(2, 48000, 48000);
      await ctx.audioWorklet.addModule(workletUrl('protect.js'));
      const buf = ctx.createBuffer(2, 48000, 48000), x = buf.getChannelData(0), y = buf.getChannelData(1);
      for (let k = 0; k < 48000; k++) { x[k] = (k < 24000 ? 0.45 : 4) * Math.sin(2 * Math.PI * 440 * k / 48000); y[k] = -x[k]; }
      const src = new AudioBufferSourceNode(ctx, { buffer: buf }); src.connect(new AudioWorkletNode(ctx, 'protect', { processorOptions: { ceiling: 0.5 } })).connect(ctx.destination); src.start(0);
      const out = await ctx.startRendering(), L = out.getChannelData(0), R = out.getChannelData(1);
      const r = { exact: L.subarray(0, 24000).every((v, k) => v === x[k]) && R.subarray(0, 24000).every((v, k) => v === y[k]), peak: Math.max(...L.subarray(24000).map(Math.abs)) };
      rtc.inputs[0].trim = 1; await rtc.restartMic(); await wait(300); // mixed: the call bus
      Object.assign(r, { limit: rtc.bus?.limit instanceof AudioWorkletNode, gr: rtc.bus?.gr, pressed: $('protect').getAttribute('aria-pressed') });
      $('protect').click(); Object.assign(r, { off: !rtc.protect && localStorage.protect === 'off' && $('protect').getAttribute('aria-pressed') === 'false' });
      $('protect').click(); r.on = rtc.protect && localStorage.protect === 'on';
      delete rtc.inputs[0].trim; await rtc.restartMic(); r.direct = rtc.micDirect; return r`);
      check(
        'Protect from clipping: an offline render holds +12 dBFS at the ceiling with no lag (the quiet part bit-exact); a mixed call bus has it, on by default, its lamp saved',
        prot.exact && prot.peak <= 0.5 + 1e-7 && prot.limit && prot.gr <= 0 && prot.pressed === 'true' && prot.off && prot.on && prot.direct,
        JSON.stringify(prot)
      );
      // Scenes and strip presets (scenes.js): a two-strip mix saved as a scene from the master strip's Scenes; everything
      // changed (one strip, other settings, Protect off); loading it asks once (that mix isn't saved) and brings every
      // field back in one rebuild. Input 1's settings saved as a strip preset and loaded onto input 2: its processing, its
      // own source, name and fader. A scene with a device that's gone (kept: the mixer's missing-device path), one found by
      // its name on a new id, and a Low latency strip (left out here: no pf-host, and said)
      const scn = await A.run(`const q = (l) => $('strips').querySelector(\`[aria-label="\${l}"]\`), r = {};
      const yes = async () => { await wait(100); const open = $('confirm-dialog').open; if (open) $('confirm-yes').click(); return open; };
      localStorage.scenes = '[]'; localStorage.stripPresets = '[]';
      const mic = state.devices.find((d) => d.kind === 'audioinput' && !['default', 'communications'].includes(d.deviceId)) ?? { deviceId: '', label: '' };
      await changeInputs(() => rtc.inputs.splice(0, rtc.inputs.length, { id: mic.deviceId, gain: 0.5, muted: false, send: false, name: 'Vox', color: 'teal', trim: 4, pan: -0.6, ns: 'off', gate: true, threshold: -42, agc: false },
        { id: '', gain: 1.5, muted: true, name: 'Room', pan: 0.25 }));
      const want = JSON.stringify(sceneInputs(rtc.inputs));
      $('scenes-open').click(); $('scene-name').value = 'Gig'; $('scene-save').click(); await until(() => /Saved/.test($('scenes-status').textContent));
      Object.assign(r, { open: $('scenes-dialog').open, saved: savedScenes().map((x) => x.name).join(), listed: $('scene-list').textContent.includes('Gig') });
      await changeInputs(() => rtc.inputs.splice(0, rtc.inputs.length, { id: '', gain: 1, muted: false, ns: 'strong' })); $('protect').click();
      let builds = 0; const real = rtc.restartMic; rtc.restartMic = function (...a) { builds++; return real.apply(this, a); };
      [...$('scene-list').querySelectorAll('button.preset')].find((b) => b.textContent.includes('Gig')).click();
      r.asked = await yes(); await until(() => /Loaded/.test($('scenes-status').textContent)); await rtc.rebuilding;
      rtc.restartMic = real;
      r.dials = [q('Input 1 pan')?.getAttribute('aria-valuetext'), q('Input 2 pan')?.getAttribute('aria-valuetext')].join();
      Object.assign(r, { back: JSON.stringify(sceneInputs(rtc.inputs)) === want, now: JSON.stringify(sceneInputs(rtc.inputs)), want, protect: rtc.protect, builds, status: $('scenes-status').textContent, parts: rtc.mixParts.length });
      $('scenes-dialog').close(); renderMixer();
      q('Input 1 preset name').value = 'Vox chain'; q('Input 1 save as preset').click(); await until(() => savedPresets().length);
      r.preset = savedPresets().map((x) => x.name).join(); // presets are in the ⋯ menu of the strip's settings (#639)
      $('strips').querySelector('section[aria-label="Input 2"] .set-slot').click(); await wait(100); q('Input 2 more').click(); await wait(100);
      const items = [...document.querySelectorAll('.jam-menu:popover-open [role="menuitem"]')]; r.offered = items.map((b) => b.textContent).join('|');
      r.kept = !!$('strips').querySelector('.strip-pop:popover-open'); // the settings stay open under their ⋯ menu
      items.find((b) => b.getAttribute('aria-label') === 'Vox chain, Load preset').click();
      await until(() => rtc.inputs[1].gate); await rtc.rebuilding; const x = rtc.inputs[1];
      r.onto = [x.id, x.name, x.gain, x.muted, x.ns, x.gate, x.threshold, x.trim, x.agc, rtc.inputs[0].name].join();
      localStorage.scenes = JSON.stringify([...savedScenes(), { id: crypto.randomUUID(), name: 'Away', inputs: [{ id: 'gone-device', label: 'Nowhere Mic', gain: 1 },
        { id: 'old-id', label: mic.label, gain: 1, name: 'Found' }, { id: '', type: 'guitar', key: 'k1', gain: 1, name: 'Gtr', native: { type: 'ASIO', device: 'X' } }] }]);
      $('scenes-open').click(); [...$('scene-list').querySelectorAll('button.preset')].find((b) => b.textContent.includes('Away')).click();
      r.askedAgain = await yes(); await until(() => /Loaded "Away"/.test($('scenes-status').textContent)); await rtc.rebuilding;
      Object.assign(r, { away: rtc.inputs.map((i) => i.id).join(), awayStatus: $('scenes-status').textContent, mic: !!rtc.mic });
      // loaded twice at once (arrowing through a select): one load; and no question right after a clean load (scene.last)
      let again = 0; const real2 = rtc.restartMic; rtc.restartMic = function (...a) { again++; return real2.apply(this, a); };
      const awayId = savedScenes().find((s) => s.name === 'Away').id; await Promise.all([loadScene(awayId), loadScene(awayId)]); rtc.restartMic = real2;
      Object.assign(r, { again, quiet: !$('confirm-dialog').open });
      $('scenes-dialog').close(); localStorage.scenes = '[]'; localStorage.stripPresets = '[]';
      await changeInputs(() => rtc.inputs.splice(0, rtc.inputs.length, { id: '', gain: 1, muted: false })); return { ...r, micId: mic.deviceId }`);
      check(
        'scenes: saved from the master strip, everything changed, loaded back (asked once over an unsaved mix) in one rebuild, Protect and the pans (on the dials) too',
        scn.open &&
          scn.saved === 'Gig' &&
          scn.listed &&
          scn.asked &&
          scn.back &&
          scn.protect &&
          scn.builds === 1 &&
          scn.status === 'Loaded "Gig".' &&
          scn.parts === 2 &&
          scn.dials === '60% left,25% right',
        JSON.stringify(scn)
      );
      check(
        "strip presets: input 1's settings saved and loaded onto input 2 (its processing; its own source, name, fader and Mute kept)",
        scn.preset === 'Vox chain' && scn.offered === 'Vox chain|Save as preset…|Manage presets…|Reset strip' && scn.kept && scn.onto === ',Room,1.5,true,off,true,-42,4,false,Vox',
        JSON.stringify(scn)
      );
      check(
        'a scene with a missing device keeps it (the missing-device path), finds another by its name, leaves a Low latency strip out and says so; the mix builds; loaded twice at once: one load, not asked right after a load',
        scn.askedAgain && scn.again === 1 && scn.quiet && scn.away === `gone-device,${scn.micId}` && /Left out \(not on this device\): Gtr\./.test(scn.awayStatus) && scn.mic,
        JSON.stringify(scn)
      );
      // a strip's settings: its Noise slot opens a popover on screen (390 px) with focus on the suppression pick; a render (a
      // gate turned on: the mix rebuilt) keeps it open with focus on the gate; a real Escape closes it back on the slot
      const sets = await A.run(`const q = (l) => $('strips').querySelector(\`[aria-label="\${l}"]\`), pop = () => $('strips').querySelector('.strip-pop');
      const slot = $('strips').querySelectorAll('.set-slot')[1], r = { label: slot.getAttribute('aria-label'), was: pop().matches(':popover-open') }; slot.click(); await wait(150); // [0] is Trim
      const b = pop().getBoundingClientRect(); Object.assign(r, { open: pop().matches(':popover-open'), expanded: slot.getAttribute('aria-expanded'), focus: document.activeElement?.getAttribute('aria-label'),
        onScreen: b.left >= 0 && b.right <= innerWidth && b.top >= 0 && b.bottom <= innerHeight, seen: q('Input 1 noise suppression').checkVisibility() });
      const first = pop(); q('Input 1 noise gate').focus(); q('Input 1 noise gate').click(); await rtc.rebuilding; await wait(150);
      Object.assign(r, { remade: pop() !== first, kept: pop().matches(':popover-open'), keptFocus: document.activeElement?.getAttribute('aria-label'), threshold: !!q('Input 1 gate threshold')?.checkVisibility(),
        slotSays: $('strips').querySelectorAll('.set-slot')[2].textContent });
      // the slider reaches the live gate at once (the e2e reads it right after the input event), and back
      const s = q('Input 1 gate threshold'), live = () => rtc.part(rtc.inputs[0])?.gate?.parameters.get('threshold').value;
      s.value = 0; s.dispatchEvent(new Event('input')); r.top = live(); s.value = -50; s.dispatchEvent(new Event('input')); r.low = live(); return r`);
      if (SHOTS) await shot(A, 'web-5e-mixer-settings-phone.png');
      await A.cdp('Input.dispatchKeyEvent', { type: 'keyDown', key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27 });
      await A.cdp('Input.dispatchKeyEvent', { type: 'keyUp', key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27 });
      await sleep(200);
      Object.assign(
        sets,
        await A.run(`const pop = $('strips').querySelector('.strip-pop'), r = { closed: !pop.matches(':popover-open'), mixer: $('mixer').open, back: document.activeElement?.getAttribute('aria-label'),
      collapsed: $('strips').querySelectorAll('.set-slot')[1].getAttribute('aria-expanded'), noise: !$('noise') };
      rtc.inputs[0].gate = false; await changeInputs(() => {});
      const pb = $('strips').querySelector('[aria-label^="Input 1 peak"]'), pr = pb?.getBoundingClientRect();
      r.peak = $('mixer').matches('.cards') ? !!pb && !pb.checkVisibility() : !!pr && pb.checkVisibility() && pr.right <= innerWidth; // a phone's card (#650) has no peak readout
      $('mixer-close').click(); r.xClosed = !$('mixer').open; return r`)
      );
      check(
        "a strip's settings: its slot opens a popover on screen (focus on the control), a render keeps it open with focus, its gate slider sets the live gate at once, Escape closes it back on the slot; no row under the console; the dialog's × closes it",
        !sets.was &&
          sets.open &&
          sets.expanded === 'true' &&
          sets.focus === 'Input 1 noise suppression' &&
          sets.onScreen &&
          sets.seen &&
          sets.remade &&
          sets.kept &&
          sets.keptFocus === 'Input 1 noise gate' &&
          sets.threshold &&
          /^Gate-?\d+ dB$/.test(sets.slotSays) &&
          sets.top === 0 &&
          sets.low === -50 &&
          sets.closed &&
          sets.mixer &&
          sets.back === "Input 1: Web Audio, how it's sent" && // a phone's card (#650): back on what shows (its slot is hidden there)
          sets.collapsed === 'false' &&
          sets.noise &&
          sets.xClosed &&
          sets.peak,
        JSON.stringify(sets)
      );
      // the DAW numbers (a computer, two inputs): a peak readout fed by the fake mic, a render keeps it, a click resets it, the 0 dB number sits on the 0 tick, short faders drop numbers that would touch, every strip's meter lines up
      await B.cdp('Emulation.setDeviceMetricsOverride', { width: 1280, height: 800, deviceScaleFactor: 1, mobile: false });
      const dbn = await B.run(`$('mixer-btn').click(); await wait(600);
      await changeInputs(() => rtc.inputs.push({ id: '', gain: 1, muted: false })); await wait(600);
      const pk = () => $('strips').querySelector('[aria-label^="Input 1 peak"]'), num = (t) => (t.includes('∞') ? -Infinity : parseFloat(t.replace('−', '-')));
      let seen = false; for (let i = 0; i < 60 && !seen; i++) { seen = num(pk().textContent) > -60; if (!seen) await wait(100); }
      pk().focus(); const r = { seen, text: pk().textContent, label: pk().getAttribute('aria-label'), master: $('master-pk').textContent };
      const m = meters.find((x) => x.pk === pk()); peakNum(m, 3); r.hot = pk().textContent === '+3.0' && pk().classList.contains('hot'); renderMixer(); r.kept = pk().textContent === '+3.0'; pk().click(); r.cleared = m.pkHold.max === -100; await wait(150); r.afterClick = pk().textContent; r.reset = pk().textContent !== '+3.0' && !pk().classList.contains('hot');
      const real = m.level, T = 1e9, at = (db, t) => { m.level = () => ({ peak: db, rms: db }); drawMeter(m, T + t, 30); return m.peak.style.transform; }; // the 1 s peak line follows a peak, holds, then falls back
      r.line = [at(-6, 0), at(-30, 500), at(-30, 1100)].join(); m.level = real;
      const y = (db) => (1 - Math.min(1, Math.max(0, (db + 60) / (60 + m.max)))) * 100, got = r.line.match(/[\\d.]+/g).map(Number); r.lineOk = [y(-6), y(-6), y(-30)].every((v, i) => Math.abs(v - got[i]) < 0.01); // on the fader's scale (m.max); the style rounds m.hold = 0; m.holdAt = 0;
      const slot = $('strips').querySelector('.fader-slot'), fr =slot.querySelector('.fader-strip').getBoundingClientRect(), zr = slot.querySelector('.fader-scale span.zero').getBoundingClientRect();
      const fh = fr.height, tick = fr.top + 7 + (fh - 14) / 66 * 6 + 0.5;
      Object.assign(r, { fh, off: Math.abs(zr.top + zr.height / 2 - tick), hidden: slot.querySelector('.fader-scale').getAttribute('aria-hidden'), shown: [...slot.querySelectorAll('.fader-scale span')].filter((s) => s.checkVisibility()).length });
      const rows = [...$('strips').querySelectorAll('.strip[aria-label^=Input]')].map((st) => [st.querySelector('.peak'), st.querySelector('.strip-body')].map((b) => Math.round(b.getBoundingClientRect().top)).join());
      r.aligned = rows.length === 2 && new Set(rows).size === 1;
      const mi = $('strips').querySelector('.strip-body .meter i').getBoundingClientRect(), top = m.max; // the meter's 0 dBFS (drawMeter's level for a 0 dB peak) on the fader's 0 line
      Object.assign(r, { top, meterOff: Math.abs(mi.bottom - mi.height * 60 / (60 + top) - (tick - 0.5)), lamps: [...$('strips').querySelector('.lamps').children].map((b) => b.textContent).join() });
      return r`);
      await B.cdp('Emulation.setDeviceMetricsOverride', { width: 1280, height: 520, deviceScaleFactor: 1, mobile: false });
      await sleep(500);
      Object.assign(
        dbn,
        await B.run(`const v = [...$('strips').querySelector('.fader-slot').querySelectorAll('.fader-scale span')].filter((s) => s.checkVisibility()).map((s) => s.getBoundingClientRect()).sort((a, b) => a.top - b.top);
      return { shortShown: v.length, shortApart: v.every((b, i) => !i || b.top - v[i - 1].top >= 10), shortFh: $('strips').querySelector('.fader-strip').getBoundingClientRect().height }`)
      );
      await B.run(`await changeInputs(() => rtc.inputs.splice(1)); $('mixer').close()`);
      await B.cdp('Emulation.setDeviceMetricsOverride', { width: 1280, height: 800, deviceScaleFactor: 1, mobile: false });
      check(
        "mixer numbers: a peak readout shows the fake mic's level (label says reset), a click resets it, the 0 dB number sits within 2 px of the 0 tick and the meter's 0 dBFS within 1 px, numbers are decorative, the readout and meter line up across strips, lamps M S R (Mute Solo Hear; Send is the strip's output)",
        dbn.top === 6 &&
          dbn.meterOff <= 1 &&
          dbn.lamps === 'Mute,Solo,Hear' &&
          dbn.seen &&
          /^Input 1 peak: .+ dB, reset$/.test(dbn.label) &&
          dbn.hot &&
          dbn.kept &&
          dbn.cleared &&
          dbn.lineOk &&
          dbn.reset &&
          dbn.off <= 2 &&
          dbn.hidden === 'true' &&
          dbn.shown >= 5 &&
          dbn.aligned &&
          /\d|∞/.test(dbn.master),
        JSON.stringify(dbn)
      );
      check(
        'mixer numbers: a short window keeps the fader at 240 px with all its numbers, apart (the lane scrolls)',
        dbn.shortFh === 240 && dbn.shortShown === dbn.shown && dbn.shortApart,
        JSON.stringify(dbn)
      );
      // the Friends view in the dialog (#646: it collapsed to ~75 px): as tall as Inputs, its Output row and first friend's strip
      // (down to its Mute lamps) whole on screen; again when the mixer opens on Friends (the tab kept)
      const fr = {};
      for (const [w, h] of [
        [1440, 900],
        [390, 844]
      ]) {
        await B.cdp('Emulation.setDeviceMetricsOverride', { width: w, height: h, deviceScaleFactor: 1, mobile: false });
        fr[w] = await B.run(`const H = () => Math.round($('mixer').getBoundingClientRect().height), r = {}, seen = () => {
          const p = $('mixer-friends').getBoundingClientRect(), s = $('ears-list').querySelector('.ear-strip'), whole = (e) => { const b = e?.getBoundingClientRect(); return !!b?.height && b.top >= Math.max(0, p.top) - 0.5 && b.bottom <= Math.min(innerHeight, p.bottom) + 0.5 && b.left >= Math.max(0, p.left) - 0.5 && b.right <= Math.min(innerWidth, p.right) + 0.5; };
          return [H(), whole($('mixer-friends').querySelector('.ears-bar')), !!s && [s, ...s.querySelectorAll('.lamp')].every(whole)].join(); };
        $('mixer-btn').click(); await wait(600); r.inputs = H(); mixerTab('friends'); await wait(300); r.friends = seen(); $('mixer').close();
        $('mixer-btn').click(); await wait(600); r.reopened = seen(); mixerTab('inputs'); $('mixer').close(); return r`);
        await B.run(`mixerTab('friends'); $('mixer-btn').click(); await wait(600)`);
        await shot(B, `web-5m-mixer-friends-${w}.png`);
        await B.run(`mixerTab('inputs'); $('mixer').close()`);
      }
      // resized while on Friends: the height follows the window (as tall as Inputs at the new size), the friend still whole
      await B.cdp('Emulation.setDeviceMetricsOverride', { width: 1440, height: 900, deviceScaleFactor: 1, mobile: false });
      await B.run(`mixerTab('friends'); $('mixer-btn').click(); await wait(600)`);
      await B.cdp('Emulation.setDeviceMetricsOverride', { width: 1280, height: 560, deviceScaleFactor: 1, mobile: false });
      fr.resized =
        await B.run(`await wait(300); const H = () => Math.round($('mixer').getBoundingClientRect().height), p = $('mixer-friends').getBoundingClientRect(), s = $('ears-list').querySelector('.ear-strip');
        const whole = (e) => { const b = e?.getBoundingClientRect(); return !!b?.height && b.top >= Math.max(0, p.top) - 0.5 && b.bottom <= Math.min(innerHeight, p.bottom) + 0.5; };
        const friends = H(), ok = !!s && [s, ...s.querySelectorAll('.lamp')].every(whole); mixerTab('inputs'); await wait(300); const inputs = H(); $('mixer').close();
        return { inputs, friends: [friends, ok].join() }`);
      fr.resized.reopened = fr.resized.friends;
      await B.cdp('Emulation.setDeviceMetricsOverride', { width: 1280, height: 800, deviceScaleFactor: 1, mobile: false });
      check(
        "mixer Friends view at 1440×900 and 390×844, and resized while open on it: as tall as Inputs, the first friend's strip whole on screen (the Output row too where checked), also when it opens on Friends",
        Object.entries(fr).every(([k, x]) => x.friends === (k === 'resized' ? `${x.inputs},true` : `${x.inputs},true,true`) && x.reopened === x.friends),
        JSON.stringify(fr)
      );
      // #891: every zone stays inside its strip (no child's right edge past the strip's), with a long device name and a long
      // input name, at 1280 and 1920 (Low latency's ? and DRY need pf-host and the desktop: the PR's shots); the jam Console's strips (an audio track, a MIDI track and
      // a friend's; web has no Mix, so its rows are made as the Console makes them) the mixer's width, M S R in the same
      // three cells (an empty one for no R), and a cut name's hover tip whole inside the window at its right edge
      const OVER = `const box = (e) => e.getBoundingClientRect(), over = (strips) => strips.flatMap((s) => [...s.querySelectorAll('*')].filter((c) => c.checkVisibility() && box(c).width > 0 && box(c).right > box(s).right + 0.5)
        .map((c) => (s.ariaLabel || '') + ': ' + (c.ariaLabel || c.className || c.tagName) + ' +' + Math.round(box(c).right - box(s).right)));`;
      const inside = {};
      for (const [w, h] of [
        [1280, 800],
        [1920, 1080]
      ]) {
        await B.cdp('Emulation.setDeviceMetricsOverride', { width: w, height: h, deviceScaleFactor: 1, mobile: false });
        inside[w] = await B.run(`${OVER} await changeInputs(() => rtc.inputs.push({ id: '', gain: 1, muted: false, name: 'Backing vocals, left mic' }));
          $('mixer-btn').click(); await wait(600); window.was891 = state.devices; state.devices = state.devices.map((d) => (d.kind === 'audioinput' ? { kind: d.kind, deviceId: d.deviceId, groupId: d.groupId, label: 'SteelSeries Sonar - Microphone (very long) ' + d.label } : d)); renderMixer(); await wait(200); // after the mixer's own device refresh
          const ss = [...$('strips').querySelectorAll(':scope > .strip.cs')];
          return { mixer: over([...ss, $('mixer').querySelector('.master')]), width: [...new Set(ss.map((s) => Math.round(box(s).width)))].join(), n: ss.length, device: ss[0]?.querySelector('.tape')?.title }`);
        await shot(B, `web-5n-strips-inside-mixer-${w}.png`);
        Object.assign(
          inside[w],
          await B.run(`${OVER} $('mixer').close(); await changeInputs(() => rtc.inputs.splice(1)); state.devices = was891;
          const track = (id, name, by, more = {}) => ({ id, name, by, gain: 1, pan: 0, stereo: true, mute: false, clips: [], ...more }), me = nameOf(state.me);
          const song = { id: 's891', name: 'Console', bpm: 100, beats: 4, by: me, ts: 0, changed: 1, next: 99, tracks: [track('t1', 'My guitar', me), track('t2', 'Synth pad with a long name', me, { sound: { kind: 'keys' } }),
            track('t3', "ann's very long track name here", 'ann'), ...Array.from({ length: 20 }, (_, k) => track('x' + k, 'Another track number ' + k, 'ann'))] };
          await openSong('s891', song); jam.console = true; $('jam-dialog').classList.add('console', 'mixing');
          $('jam-rows').replaceChildren(...song.tracks.map((t, i) => trackRow(t, i, t.by !== me, ''))); await wait(300);
          const js = [...$('jam-rows').querySelectorAll(':scope > .strip.jam-strip')], cells = (s) => [...s.querySelector('.lamps').children].map((c) => Math.round(box(c).left - box(s).left) + ':' + Math.round(box(c).width)).join(' ');
          const r = { jam: over(js), jamWidth: [...new Set(js.map((s) => Math.round(box(s).width)))].join(), cells: [...new Set(js.map(cells))].join(' | '), lampTops: new Set(js.map((s) => Math.round(box(s.querySelector('.lamps')).top))).size };
          $('jam-tracks').scrollLeft = 1e6; await wait(100);
          const name = js.filter((s) => box(s).right <= innerWidth).at(-1).querySelector('.strip-name'); name.dispatchEvent(new PointerEvent('pointerenter')); await wait(600);
          const tip = document.querySelector('.ui-hover-tip'); r.tip = !!tip?.matches(':popover-open') && box(tip).left >= 0 && box(tip).right <= innerWidth && tip.textContent.startsWith(name.textContent) && /Made by ann/.test(tip.textContent); return r`)
        );
        await shot(B, `web-5n-strips-inside-jam-${w}.png`);
        await B.run(`document.querySelector('.ui-hover-tip')?.hidePopover(); jam.console = false; $('jam-dialog').classList.remove('console', 'mixing'); closeSong()`);
      }
      await B.cdp('Emulation.setDeviceMetricsOverride', { width: 1280, height: 800, deviceScaleFactor: 1, mobile: false });
      check(
        "strips (#891) at 1280 and 1920: nothing runs out of a mixer strip (a long device name is cut, the whole in its tooltip) nor To call; the jam Console's strips are the mixer's width, nothing runs out, M S R in the same three cells on every track (an empty one without R), a cut name's tip whole inside the window",
        Object.values(inside).every(
          (x) =>
            !x.mixer.length &&
            x.width === '84' &&
            x.n === 2 &&
            /^SteelSeries Sonar - Microphone \(very long\)/.test(x.device) &&
            !x.jam.length &&
            x.jamWidth === x.width &&
            !x.cells.includes('|') &&
            x.cells.split(' ').length === 3 &&
            x.lampTops === 1 &&
            x.tip
        ),
        JSON.stringify(inside)
      );
      if (SHOTS) {
        // the mixer at a computer's size (a normal 1280×800: it fits, no scrolling), then with a made-up Low latency strip (no pf-host here) to see the rack's look
        await B.cdp('Emulation.setDeviceMetricsOverride', { width: 1280, height: 800, deviceScaleFactor: 1, mobile: false });
        await B.run(`$('mixer-btn').click()`);
        await sleep(800);
        await shot(B, 'web-5c-mixer-computer.png');
        await B.run(`localStorage.theme = 'light'; applyTheme();`);
        await shot(B, 'web-5c-mixer-computer-light.png');
        await B.run(`delete localStorage.theme; applyTheme();`);
        await B.run(`const input = { id: '', type: 'guitar', key: 'shot', name: 'Guitar', color: 'purple', listen: true, gain: 1, native: { device: 'Focusrite USB ASIO' } };
        const fx = (slot, name, bypass) => ({ slot, name, bypass, hasEditor: true }), was = { part: rtc.part, ns: { ...nativeState } };
        const rack = { inputNames: ['In 1', 'In 2'], outputNames: ['Out 1', 'Out 2'], inputs: [0], outputs: [0, 1], ampOn: true, pre: [fx(1, 'Compressor')], post: [fx(2, 'Chorus', true), fx(3, 'Dragonfly Hall Reverb')] };
        Object.assign(nativeState, { devices: [{ name: 'Focusrite USB ASIO', type: 'ASIO' }], dropAt: -1e9, track: { loaded: true, name: 'Backing track.wav', loop: true, pos: 12, dur: 184, volume: 0.8, syncMs: 9.3 } });
        window.pingFloyd = { native: { call: async () => ({}) } }; rtc.nativeOk = true; const bad = { id: '', type: 'guitar', key: 'shot2', name: 'Bass', color: 'teal', gain: 1, native: { device: 'Focusrite USB ASIO' } }; rtc.inputs.push(input, bad); // and one whose device failed: its red line
        rtc.part = (x) => (x === input ? { native: { rack, path: 'ASIO', buffer: 64, roundTripMs: 5.3 } } : x === bad ? { error: "Couldn't open Focusrite USB ASIO: the device is in use by another app." } : was.part.call(rtc, x));
        renderMixer();
        window.unfake = () => { delete window.pingFloyd; rtc.inputs.splice(-2); rtc.part = was.part; rtc.nativeOk = false; for (const k in nativeState) delete nativeState[k]; Object.assign(nativeState, was.ns); };`);
        await sleep(300);
        await shot(B, 'web-5d-mixer-low-latency-computer.png');
        // the README's mixer: the same without the failed strip
        await B.run(`[...$('strips').children].find((x) => x.querySelector('.strip-alert')).style.display = 'none'`);
        await sleep(300);
        await shot(B, 'web-5h-mixer-readme-computer.png');
        await B.run(`for (const x of $('strips').children) x.style.display = ''`);
        await B.run(`$('strips').querySelector('[aria-label="Input 2 low latency settings"]').click()`);
        await sleep(300);
        await shot(B, 'web-5f-mixer-low-latency-settings-computer.png');
        // the mixer as its own window (desktop's pop-out, emulated: body.mixer-window with the node alone on the page), resizable:
        // at the window's minimum size, its default (main.js POPS, less a title bar) and maximized, the faders follow the height and the lane scrolls
        await B.run(`window.dockAt = [$('mixer').parentNode, $('mixer').nextSibling]; popOpen = null; $('mixer').querySelector('.strip-pop:popover-open')?.hidePopover(); $('mixer').close();
        document.body.append($('mixer')); for (const c of document.body.children) if (c !== $('mixer')) { c.dataset.was = c.style.display; c.style.display = 'none'; }
        document.body.classList.add('mixer-window'); $('mixer').show(); renderMixer(); nextMeters();`);
        for (const [w, h, size] of [
          [640, 520, 'min'],
          [900, 670, 'default'],
          [1920, 1040, 'max']
        ]) {
          await B.cdp('Emulation.setDeviceMetricsOverride', { width: w, height: h, deviceScaleFactor: 1, mobile: false });
          await sleep(500);
          await shot(B, `web-5g-mixer-window-${size}.png`);
          if (size === 'max') {
            await B.run(`localStorage.theme = 'light'; applyTheme();`);
            await shot(B, 'web-5g-mixer-window-max-light.png');
            await B.run(`delete localStorage.theme; applyTheme();`);
          }
          if (size === 'min') {
            // the pan dials don't break fitFaders or the lamps: every strip's dial, fader and lamps level, the faders at least 80 px
            const fit =
              await B.run(`const all = (sel) => [...$('strips').querySelectorAll(\`:scope > .strip:not(.add) \${sel}\`)], tops = (sel) => new Set(all(sel).map((e) => Math.round(e.getBoundingClientRect().top))).size;
            return { zones: tops('.pan-zone'), faders: tops('.strip-body'), lamps: tops('.lamps'), fh: parseFloat(getComputedStyle($('mixer')).getPropertyValue('--fh')),
              strips: all('').map((s) => [Math.round(s.clientHeight), s.scrollHeight, Math.round(s.querySelector('.lamps').getBoundingClientRect().top)].join('/')).join(' ') }`);
            check(
              'the mixer window at its minimum: the pan dials, faders and lamps line up on every strip (the window scrolls), faders their 240 px',
              fit.zones === 1 && fit.faders === 1 && fit.lamps === 1 && fit.fh === 240,
              JSON.stringify(fit)
            );
          }
        }
        // the owner's case (a ~940 px window, two mic strips, both clipping, a friend in your call): the Inputs view whole, with no
        // scroll bar anywhere and nothing cut off, the clip said on the Trim slot (not a paragraph); ← → (real keys) to Friends,
        // which alone draws its meters, and back; the view kept
        await B.run(`unfake(); window.unfake = () => {}; await changeInputs(() => rtc.inputs.push({ id: '', gain: 1, muted: false }));
        for (const x of rtc.inputs) { const p = rtc.part(x); if (p) Object.assign(p, { realIn: p.inLevel, inLevel: () => ({ raw: 0, peak: 0 }) }); }`);
        await B.cdp('Emulation.setDeviceMetricsOverride', { width: 940, height: 670, deviceScaleFactor: 1, mobile: false });
        await sleep(600);
        const VIEW = `const scrolls = [...$('mixer').querySelectorAll('*')].filter((e) => e.checkVisibility() && ((e.scrollHeight > e.clientHeight + 1 && /auto|scroll/.test(getComputedStyle(e).overflowY)) || (e.scrollWidth > e.clientWidth + 1 && /auto|scroll/.test(getComputedStyle(e).overflowX))));
        const box = (e) => e.getBoundingClientRect(), lane = box($('mixer').querySelector('.console')), all = [...$('strips').querySelectorAll(':scope > .strip'), $('mixer').querySelector('.master')];
        return { scrolls: scrolls.map((e) => e.id || e.className).join(), cut: all.filter((x) => box(x).bottom > lane.bottom + 0.5 || box(x).right > innerWidth + 0.5 || box(x.lastElementChild).bottom > box(x).bottom + 0.5).map((x) => x.ariaLabel).join(),
          lamps: new Set(all.filter((x) => !x.matches('.add')).map((x) => Math.round(box(x.querySelector('.lamps')).top))).size, fh: $('strips').querySelector('.fader-strip')?.getBoundingClientRect().height,
          selected: [...$('mixer').querySelectorAll('[role="tab"]')].map((t) => t.ariaSelected).join(), focus: document.activeElement?.id, kept: localStorage.mixerTab,
          shown: ['mixer-inputs', 'mixer-friends'].map((id) => !$(id).hidden).join() };`;
        const view = {
          inputs: await B.run(
            `${VIEW.replace(
              'return {',
              `const slots = [...$('strips').querySelectorAll('.set-slot')].filter((x) => /^Trim/.test(x.textContent)).map((x) => x.textContent + (x.classList.contains('err') ? '!' : '')).join();
        const lines = [...$('strips').querySelectorAll('.strip-alert')].filter((x) => x.checkVisibility()).length; return { slots, lines,`
            )}`
          )
        };
        await shot(B, 'web-5i-mixer-window-two-mics.png');
        const key = async (k, code) => {
          for (const type of ['keyDown', 'keyUp']) await B.cdp('Input.dispatchKeyEvent', { type, key: k, code: k, windowsVirtualKeyCode: code });
          await sleep(300);
        };
        const DRAWN = `const real = drawMeter, n = { strips: 0, ears: 0 }; drawMeter = (m, ...a) => { n[meters.includes(m) ? 'strips' : 'ears']++; return real(m, ...a); }; await new Promise((r) => setTimeout(r, 400)); drawMeter = real;`;
        await B.run(`$('mixer-tab-inputs').focus()`);
        await key('ArrowRight', 39);
        view.friends = await B.run(`${DRAWN} ${VIEW.replace('return {', "return { n, friends: [...$('ears-list').querySelectorAll('.ear-strip')].map((x) => x.ariaLabel).join(),")}`);
        await shot(B, 'web-5j-mixer-window-friends.png');
        await key('ArrowLeft', 37);
        view.back = await B.run(`${DRAWN} ${VIEW.replace('return {', 'return { n,')}`);
        check(
          'mixer views: Inputs and Friends tabs (← → with real keys, focus on the tab, the view kept); only the shown view draws its meters; at 940×670 (the default window) two clipping mic strips and To call fit whole (no scroll bar, nothing cut off, lamps level), the Trim slot says Clipping with no paragraph; Friends lists the friend',
          view.inputs.scrolls === '' &&
            view.inputs.cut === '' &&
            view.inputs.lamps === 1 &&
            view.inputs.fh === 240 &&
            view.inputs.slots === 'TrimClipping!,TrimClipping!' &&
            view.inputs.lines === 0 &&
            view.inputs.selected === 'true,false' &&
            view.inputs.shown === 'true,false' &&
            view.friends.selected === 'false,true' &&
            view.friends.focus === 'mixer-tab-friends' &&
            view.friends.kept === 'friends' &&
            view.friends.shown === 'false,true' &&
            view.friends.scrolls === '' &&
            view.friends.n.strips === 0 &&
            view.friends.n.ears > 0 &&
            /ann/.test(view.friends.friends) &&
            view.back.selected === 'true,false' &&
            view.back.focus === 'mixer-tab-inputs' &&
            view.back.kept === 'inputs' &&
            view.back.n.ears === 0 &&
            view.back.n.strips > 0,
          JSON.stringify(view)
        );
        await B.run(`for (const x of rtc.inputs) { const p = rtc.part(x); if (p?.realIn) p.inLevel = p.realIn; } await changeInputs(() => rtc.inputs.splice(1))`);
        await B.run(`$('mixer').close(); document.body.classList.remove('mixer-window'); for (const c of document.body.children) if ('was' in c.dataset) { c.style.display = c.dataset.was; delete c.dataset.was; }
        dockAt[0].insertBefore($('mixer'), dockAt[1]);`);
        await B.run(`$('mixer').close()`);
        // the dialogs at a computer's size: a person's card, the soundboard, your profile, keyboard shortcuts, the quick switcher
        for (const [open, name, close] of [
          [`openPerson(state.members.find((m) => m.name === 'ann').id)`, 'web-12a-person-card-computer.png', 'person-dialog'],
          [`$('sound-btn').click()`, 'web-12b-soundboard-computer.png', 'sound-dialog'],
          [`openProfile()`, 'web-12c-profile-computer.png', 'profile-dialog'],
          [`openKeys()`, 'web-12d-keyboard-shortcuts-computer.png', 'keys-dialog'],
          [`openSwitcher(); $('switcher-input').value = 'r'; renderSwitcher()`, 'web-12e-switcher-computer.png', 'switcher']
        ]) {
          await B.run(open);
          await sleep(300);
          await shot(B, name);
          await B.run(`$('${close}').close()`);
        }
        await B.cdp('Emulation.setDeviceMetricsOverride', { width: 1280, height: 800, deviceScaleFactor: 1, mobile: false });
      }
    } // mixer
    if (mine('late')) {
      check.quiet = false;
      if (!has('tabs')) {
        await A.run(TAB('chat'));
        await A.run(TAB('voice'));
      } // the tabs group reads what is unread (the DM check below clears only its own)
      if (!has('tabs')) await A.run(`setPerson('bob', { volume: 1 })`); // what the tabs group leaves: ann's saved volume for bob, which rename moves

      // a computer in a call, like Discord desktop: one set of call controls (ids kept), moved. The call view: a dock at the bottom
      // of the call, the tiles above it, the sidebar's voice panel only its status. The chat view: the panel's status with Mixer and
      // Leave, Share and the rest under it, Mute and Deafen by your name; no dock.
      const ids = (box) => `[...${box}.querySelectorAll('button')].filter((b) => b.checkVisibility()).map((b) => b.id || b.getAttribute('aria-label'))`;
      const dock = {
        call: await B.run(`setView('call'); await wait(300);
      const box = (e) => e.getBoundingClientRect(), btns = [...document.querySelectorAll('#call .call-dock button')].filter((b) => b.checkVisibility()), c = box($('call'));
      return { ids: ${ids("document.querySelector('#call .call-dock')")}.join(), oneRow: btns.every((b) => Math.abs(box(b).top - box(btns[0]).top) < 1),
        inside: btns.every((b) => box(b).bottom <= c.bottom && box(b).left >= c.left && box(b).right <= c.right),
        above: [...$('call-grid').children].every((t) => box(t).bottom <= box(btns[0]).top), panel: ${ids("$('voice-bar')")}.join(), title: $('call-title').textContent }`)
      };
      const sh = (await B.run(`return $('share-btn').hidden`)) ? '' : 'share-btn,'; // not where the browser can't share
      await shot(B, 'web-3c-call-dock-computer.png');
      // the app at 150% zoom (a 1280 px window is 853 CSS px: a 301 px main column): the dock wraps under the tiles, never over them;
      // with a share up too (a stand-in tile on #stage), the share, then the strip of tiles, then the dock
      await B.cdp('Emulation.setDeviceMetricsOverride', { width: 853, height: 533, deviceScaleFactor: 1, mobile: false });
      const FLOW = `const box = (e) => e.getBoundingClientRect(), d = box(document.querySelector('#call .call-dock')), g = box($('call-grid')), c = box($('call'));
      const apart = (a, b) => a.bottom <= b.top + 0.5 || b.bottom <= a.top + 0.5 || a.right <= b.left + 0.5 || b.right <= a.left + 0.5;
      return { below: d.top >= g.bottom - 0.5, clear: [...$('call-grid').children].every((t) => apart(box(t), d)), inside: d.bottom <= c.bottom + 0.5 && d.left >= c.left - 0.5 && d.right <= c.right + 0.5,
        rows: new Set([...document.querySelectorAll('#call .call-dock button')].filter((b) => b.checkVisibility()).map((b) => Math.round(box(b).top))).size,
        stage: $('stage').hidden ? null : box($('stage')).bottom <= g.top + 0.5 }`;
      dock.narrow = await B.run(
        `await wait(400); const call = $('call').getBoundingClientRect().width, members = getComputedStyle(document.querySelector('.members')).display; return { ...(() => { ${FLOW} })(), call, members }`
      );
      await shot(B, 'web-3e-call-dock-narrow.png');
      dock.sharing = await B.run(`const fig = el('figure', { className: 'tile' }, el('video')); $('stage').append(fig); $('stage').hidden = false; showCall();
      await wait(400); const r = (() => { ${FLOW} })(); fig.remove(); $('stage').hidden = true; showCall(); return r`);
      await B.cdp('Emulation.setDeviceMetricsOverride', { width: 1280, height: 800, deviceScaleFactor: 1, mobile: false });
      check(
        'the dock at 150% zoom: no member list in the call view (the call ~520 px, not 301), the dock under the tiles, none covered; sharing: the share, the strip, then the dock',
        dock.narrow.below &&
          dock.narrow.clear &&
          dock.narrow.inside &&
          dock.narrow.call > 480 &&
          dock.narrow.members === 'none' &&
          dock.narrow.stage === null &&
          dock.sharing.below &&
          dock.sharing.clear &&
          dock.sharing.inside &&
          dock.sharing.stage === true,
        JSON.stringify({ narrow: dock.narrow, sharing: dock.sharing })
      );
      dock.chat = await B.run(`setView('chat'); await wait(300);
      return { me: ${ids("$('me-settings').parentNode")}.join(), head: ${ids("$('voice-head')")}.join(), row: ${ids("$('voice-bar').querySelector('.buttons')")}.join(),
        dock: !!document.querySelector('.call-dock'), status: $('me-status').textContent }`);
      await shot(B, 'web-3d-voice-panel-computer.png');
      await B.run(`setView('call')`);
      check(
        'computer in a call: the call view docks the controls at the bottom of the call (one row, the tiles above it); the chat view puts Mute and Deafen by your name, Mixer and Leave by the status',
        dock.call.ids === `mute-btn,deafen-btn,camera-btn,${sh}sound-btn,mixer-btn,leave-btn` &&
          dock.call.oneRow &&
          dock.call.inside &&
          dock.call.above &&
          dock.call.panel === '' &&
          dock.call.title === 'Lounge' &&
          dock.chat.me === 'me-pic,me-name,mute-btn,deafen-btn,me-settings' &&
          dock.chat.head === 'mixer-btn,leave-btn' &&
          dock.chat.row === `camera-btn,${sh}sound-btn` &&
          !dock.chat.dock &&
          dock.chat.status === 'In Lounge',
        JSON.stringify(dock)
      );
      // the dock's own tooltips (its label, no native title, which came a second late); out of the dock the title is back; a muted button reads on the dock
      const tips = await B.run(`const m = $('mute-btn'); const r = { dock: !m.title && getComputedStyle(m, '::after').content === '"Mute"' };
      m.style.transition = 'none'; r.raised = getComputedStyle(m).backgroundColor; m.click(); r.muted = getComputedStyle(m).backgroundColor; r.ink = getComputedStyle(m).color; m.style.transition = ''; r.label = getComputedStyle(m, '::after').content; m.click();
      setView('chat'); r.chat = m.title; r.mixer = $('mixer-btn').title; setView('call'); r.back = !m.title; return r`);
      check(
        'the dock: styled tooltips from the label (no native title), the title back out of the dock; muted is a red fill',
        tips.dock &&
          tips.label === '"Unmute"' &&
          tips.chat === 'Mute' &&
          tips.back &&
          tips.mixer === 'Mixer: inputs, instruments, output' &&
          tips.muted !== tips.raised &&
          tips.ink === 'rgb(255, 255, 255)',
        JSON.stringify(tips)
      );
      // User settings (the gear by your name): Do Not Disturb, the keyboard shortcuts, the profile, Zoom (desktop) and the version in one place
      const us = await B.run(`$('me-settings').click(); const d = $('user-settings');
      const r = { open: d.open, has: ['dnd-btn', 'keys-open', 'zoom', 'us-profile', 'us-rename'].every((id) => d.contains($(id))), version: d.querySelector('.version').textContent, fits: d.getBoundingClientRect().bottom <= innerHeight };
      const me = () => $('me-pic').dataset.presence + ' · ' + $('me-status').textContent; $('dnd-btn').click(); r.dnd = me(); $('dnd-btn').click(); r.off = me();
      $('keys-open').click(); r.keys = $('keys-dialog').open && !d.open; $('keys-dialog').close();
      $('me-settings').click(); $('us-profile').click(); r.profile = $('profile-dialog').open && !d.open; $('profile-dialog').close();
      $('me-settings').click(); return r`);
      await shot(B, 'web-4b-user-settings-computer.png');
      await B.run(`$('user-settings').close()`);
      check(
        'User settings: one dialog from the gear with Do Not Disturb (the dot on your picture says it, #743), keyboard shortcuts, profile, rename, Zoom and the version',
        us.open && us.has && /^v/.test(us.version) && us.fits && us.dnd === 'dnd · In Lounge' && us.off === 'online · In Lounge' && us.keys && us.profile,
        JSON.stringify(us)
      );
      // Theme (User settings > Appearance, theme.js): Dark by default, even on a light OS; each card of the gallery applies
      // its theme at once and is saved (its own tokens: --bg and the rest; data-scheme; names in Light's darker colors;
      // Aubergine's purple rail with a light chat and a light settings dialog); Follow system follows the OS live; a picked
      // accent overrides the theme's, kept at 4.5:1 (kept after a launch: below). SHOTS: every theme, its chat and gallery.
      const themeSet = (t, v) => t.run(`document.querySelector('#us-themes input[value="${v}"]').click()`);
      const themeOf = (t) =>
        t.run(`const n = el('span'); paintName(n, { color: 'teal' }); const ch = $('channels').appendChild(el('li', { className: 'channel' })), chan = getComputedStyle(ch).color; ch.remove(); const s = getComputedStyle(document.documentElement), tok = (k) => s.getPropertyValue(k).trim();
      return { theme: document.documentElement.dataset.theme, scheme: document.documentElement.dataset.scheme, bg: getComputedStyle(document.body).backgroundColor, tokens: ['--bg', '--bg-2', '--well', '--line', '--accent'].map(tok).join(),
      rail: getComputedStyle($('rail')).backgroundColor, side: getComputedStyle(document.querySelector('.sidebar')).backgroundColor, box: getComputedStyle(document.querySelector('.composer')).backgroundColor, head: getComputedStyle($('channel-title')).color, chan, dialog: getComputedStyle($('user-settings')).backgroundColor, key: localStorage.theme ?? null, meta: document.querySelector('meta[name="theme-color"]').content,
      teal: n.style.color, checked: document.querySelector('#us-themes input:checked')?.value, cards: document.querySelectorAll('#us-themes .theme-card').length }`);
      await B.cdp('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-color-scheme', value: 'light' }] }); // a light OS
      const th = { dark: await themeOf(B) };
      for (const t of ['dark', 'slate', 'blurple', 'midnight', 'aubergine', 'contrast', 'light']) {
        await themeSet(B, t);
        th[t] = await themeOf(B);
        await B.run(`setView('chat')`);
        await shot(B, `web-15-theme-${t}-chat-computer.png`);
        await B.run(`$('me-settings').click(); await null; document.querySelector('#user-settings [data-for="us-look-title"]').click()`);
        await shot(B, `web-15-theme-${t}-settings-computer.png`);
        await B.run(`$('user-settings').close(); setView('call')`);
      }
      // contrast in Light (WCAG: text 4.5:1): each text's color against the backgrounds under it, composited
      const lightContrast = await B.run(`const rgba = (c) => { const n = c.match(/[\\d.]+/g).map(Number), k = c.startsWith('color(') ? 255 : 1; return [n[0] * k, n[1] * k, n[2] * k, n[3] ?? 1]; };
      const under = (n) => { const ls = []; for (let e = n; e; e = e.parentElement) { const b = rgba(getComputedStyle(e).backgroundColor); if (b[3] > 0) { ls.push(b); if (b[3] === 1) break; } }
        return ls.reverse().reduce((c, l) => c.map((v, i) => v * (1 - l[3]) + l[i] * l[3]), [255, 255, 255]); };
      const lum = (c) => c.map((v) => v / 255).map((v) => (v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4)).reduce((s, v, i) => s + v * [0.2126, 0.7152, 0.0722][i], 0);
      const ratio = (fg, bg) => { const [a, b] = [lum(fg), lum(bg)].sort((x, y) => y - x); return Math.round((a + 0.05) / (b + 0.05) * 10) / 10; };
      const of = (n) => ratio(rgba(getComputedStyle(n).color).slice(0, 3), under(n));
      const link = $('messages').appendChild(el('a', { href: '#', textContent: 'a link' })), note = $('jam-tracks').parentNode.appendChild(el('p', { className: 'jam-status', textContent: 'note' }));
      const num = document.body.appendChild(el('div', { className: 'strip' }, el('span', { className: 'strip-num', textContent: '1' }))); num.style.setProperty('--strip-color', '#f23f43');
      const r = { status: of(document.querySelector('.voice-status')), you: of(document.querySelector('.ptile .you-tag')), delay: of(document.querySelector('.ptile .latency')), link: of(link),
        jamNote: of(note), nums: Object.values(STRIP_COLORS).map((c) => ratio(rgba(getComputedStyle(num.firstChild).color).slice(0, 3), rgbOf(c))) };
      link.remove(); note.remove(); num.remove(); return r`);
      check(
        'theme: Light keeps text at 4.5:1 or more (Voice connected, the call chip\'s "you" and delay, a chat link, a jam note, the strip numbers on every color)',
        Object.values(lightContrast)
          .flat()
          .every((v) => v >= 4.5),
        JSON.stringify(lightContrast)
      );
      await B.run(`$('me-settings').click(); await null; document.querySelector('#user-settings [data-for="us-look-title"]').click()`);
      await shot(B, 'web-15a-light-user-settings-computer.png');
      await B.run(`$('user-settings').close()`);
      await shot(B, 'web-15b-light-call-computer.png');
      await B.run(`setView('chat')`);
      await shot(B, 'web-15c-light-chat-computer.png');
      await B.run(`setView('call')`);
      await themeSet(A, 'light');
      await shot(A, 'web-15d-light-phone.png');
      await themeSet(A, 'dark');
      await themeSet(B, 'system');
      th.sysLight = await themeOf(B);
      await B.cdp('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-color-scheme', value: 'dark' }] });
      th.sysDark = await B.run(`await wait(100); return document.documentElement.dataset.theme`);
      await B.cdp('Emulation.setEmulatedMedia', { features: [] });
      await themeSet(B, 'dark');
      // the accent: Amber (too light for white text) is darkened for buttons, kept for links on Dark; Theme default undoes it
      th.accent = await B.run(`const tok = (k) => getComputedStyle(document.documentElement).getPropertyValue(k).trim();
      document.querySelector('#us-accents input[value="#f59e0b"]').click(); const r = { key: localStorage.accent, accent: tok('--accent'), link: tok('--link'), bg: tok('--bg') };
      r.button = contrastOf('#ffffff', r.accent); r.linkOn = contrastOf(r.link, r.bg);
      document.querySelector('#us-accents input[value=""]').click(); r.after = { key: localStorage.accent ?? null, accent: tok('--accent'), link: tok('--link') }; return r`);
      th.back = await themeOf(B);
      const looks = ['dark', 'slate', 'blurple', 'midnight', 'aubergine', 'contrast', 'light'].map((t) => th[t].tokens);
      check(
        'theme: Dark is the default (no saved value, even on a light OS); each of the 8 cards applies its theme at once and is saved, with its own tokens; Blurple: Discord’s rail, sidebar, chat, message box, accent, headers and channel names; Aubergine: a purple rail, a light chat and dialog; Follow system follows the OS',
        th.dark.theme === 'dark' &&
          th.dark.scheme === 'dark' &&
          th.dark.key === null &&
          th.dark.checked === 'dark' &&
          th.dark.cards === 8 &&
          th.dark.bg === 'rgb(49, 51, 56)' &&
          th.dark.teal === 'rgb(45, 212, 191)' &&
          new Set(looks).size === looks.length &&
          ['slate', 'blurple', 'midnight', 'aubergine', 'contrast', 'light'].every((t) => th[t].theme === t && th[t].key === t && th[t].checked === t) &&
          th.midnight.bg === 'rgb(0, 0, 0)' &&
          th.blurple.bg === 'rgb(49, 51, 56)' &&
          th.blurple.rail === 'rgb(30, 31, 34)' &&
          th.blurple.side === 'rgb(43, 45, 49)' &&
          th.blurple.box === 'rgb(56, 58, 64)' &&
          th.blurple.head === 'rgb(242, 243, 245)' &&
          th.blurple.chan === 'rgb(147, 150, 159)' &&
          th.dark.head === 'rgb(219, 222, 225)' &&
          th.blurple.tokens.endsWith('#5865f2') &&
          th.contrast.scheme === 'dark' &&
          th.aubergine.scheme === 'light' &&
          th.aubergine.bg === 'rgb(255, 255, 255)' &&
          th.aubergine.rail === 'rgb(53, 13, 54)' &&
          th.aubergine.dialog === th.light.dialog &&
          th.light.scheme === 'light' &&
          th.light.bg === 'rgb(255, 255, 255)' &&
          th.light.meta === '#e3e5e8' &&
          th.light.teal === 'rgb(15, 118, 110)' &&
          th.sysLight.theme === 'light' &&
          th.sysLight.key === 'system' &&
          th.sysLight.checked === 'system' &&
          th.sysDark === 'dark' &&
          th.back.theme === 'dark' &&
          th.back.key === null &&
          th.back.meta === '#1e1f22',
        JSON.stringify(th)
      );
      check(
        "theme: a picked accent overrides the theme's, darkened for white button text and kept readable as a link (4.5:1); Theme default goes back",
        th.accent.key === '#f59e0b' &&
          th.accent.accent !== '#5865f2' &&
          th.accent.button >= 4.5 &&
          th.accent.linkOn >= 4.5 &&
          th.accent.after.key === null &&
          th.accent.after.accent === '#5865f2' &&
          th.accent.after.link === '#00a8fc',
        JSON.stringify(th.accent)
      );
      // User settings > Notifications (Discord's list): the Message sound switch off means no cue; a channel muted for 15 minutes
      // gets no toast and its unread shows a dot, not a number; "until I turn it back on" is kept (checked after the reload below)
      const nset = await B.run(`$('me-settings').click(); const d = $('user-settings');
      const vis = (id) => getComputedStyle($(id).closest('.us-row')).display !== 'none'; // its row: on a computer only one section shows at a time
      const r = { rows: ['us-toast', 'us-test-toast', 'us-snd-msg', 'us-snd-join', 'us-snd-board', 'us-song-pick', 'us-jam-voice', 'us-jam-song', 'us-jam-take'].every(vis), desktopOnly: !vis('us-badge') && !vis('us-flash'),
        jam: ['us-jam-voice', 'us-jam-song', 'us-jam-take'].map((id) => $(id).getAttribute('aria-pressed')).join(),
        labels: [...d.querySelectorAll('.us-sw')].every((b) => b.getAttribute('aria-label') && b.getAttribute('aria-pressed') === String(!b.disabled && b.id !== 'us-jam-take')), song: $('us-song').value,
        blocked: Notification.permission !== 'denied' || ($('us-toast').disabled && !$('us-toast-hint').hidden) }; // headless Chrome denies them
      document.querySelector('#user-settings [data-for="us-notify-title"]').click(); return r`);
      await shot(B, 'web-4c-notifications-computer.png');
      await B.run(`$('user-settings').close()`);
      await A.run(`$('me-settings').click(); await null; document.querySelector('#user-settings [data-for="us-notify-title"]').click()`); // a phone: the list, then its page
      await shot(A, 'web-4d-notifications-phone.png');
      await A.run(`$('user-settings').close()`);
      const nsound = await B.run(`window.__cues = []; window.__toasts = []; window.__cueNow = playCue; playCue = (k) => __cues.push(k);
      window.__N = window.Notification; window.Notification = class { static permission = 'granted'; constructor(t) { __toasts.push(t); } close() {} };
      window.__focus = document.hasFocus; document.hasFocus = () => false; // away
      const msg = (text) => ({ from: 9999, name: 'zed', text, channel: 'general', ts: Date.now() });
      const ping = (k) => { pingAt = 0; raise(msg('@everyone ' + k), { level: 'all', here: false, title: 't', tag: 'tag-' + k + Math.random(), open() {} }); };
      ping('on'); const on = __cues.length;
      $('me-settings').click(); $('us-snd-msg').click(); const off = $('us-snd-msg').getAttribute('aria-pressed') + localStorage.msgSound;
      ping('off'); const after = __cues.length; $('us-snd-msg').click(); $('user-settings').close();
      return { on, off, after, back: localStorage.msgSound ?? null }`);
      check(
        'User settings: every Notifications row (the badge and taskbar rows only on desktop; jamming and new songs on, new takes off) with aria-label and aria-pressed (Desktop notifications off and disabled while blocked); Message sound off plays no cue, on again does',
        nset.rows &&
          nset.desktopOnly &&
          nset.jam === 'true,true,false' &&
          nset.labels &&
          nset.blocked &&
          nset.song === 'all' &&
          nsound.on === 1 &&
          nsound.off === 'falseoff' &&
          nsound.after === 1 &&
          nsound.back === null,
        JSON.stringify({ nset, nsound })
      );
      const nmute = await B.run(`const msg = (text) => ({ from: 9999, name: 'zed', text, channel: 'general', ts: Date.now() });
      const row = () => [...$('channels').querySelectorAll('.channel')].find((b) => b.textContent.startsWith('general'));
      const pick = (...path) => { $('notify-btn').click(); for (const t of path) [...document.querySelectorAll('.jam-menu button')].find((b) => b.textContent === t).click(); }; // a submenu's items: its row first
      $('notify-btn').click(); const segs = () => [...document.querySelectorAll('.jam-menu .menu-seg input')];
      const items = () => segs().map((i) => i.parentNode.textContent + ':' + i.checked).join();
      const bell = { popup: $('notify-btn').getAttribute('aria-haspopup'), pressed: $('notify-btn').hasAttribute('aria-pressed'), chevron: !!document.getElementById('notify-more'), before: items() };
      segs()[2].click(); bell.open = !!document.querySelector('.jam-menu:popover-open'); document.querySelector('.jam-menu').hidePopover(); bell.level = levels.general; bell.label = $('notify-btn').getAttribute('aria-label'); $('notify-btn').click(); bell.after = items(); document.querySelector('.jam-menu').hidePopover();
      delete levels.general; localStorage[levelsKey()] = JSON.stringify(levels); paintNotify();
      __toasts.length = 0; unread.clear(); noteChat(msg('@everyone one'));
      const open = { toasts: __toasts.length, badge: row().querySelector('.badge')?.textContent ?? null, bell: $('notify-btn').getAttribute('aria-label') };
      unread.clear(); pick('Mute channel', '15 minutes'); const at = +localStorage[roomMuteKey() + ':general'];
      noteChat(msg('@everyone two'));
      const muted = { toasts: __toasts.length, badge: row().querySelector('.badge')?.textContent ?? null, dot: row().classList.contains('unread'), dim: row().classList.contains('muted'),
        bell: $('notify-btn').getAttribute('aria-label'), mins: Math.round((at - Date.now()) / 60000) };
      localStorage[roomMuteKey() + ':general'] = String(Date.now() - 1); // it ended: no timer, checked when used
      unread.clear(); toastAt.clear(); noteChat(msg('@everyone three'));
      const ended = { toasts: __toasts.length, badge: row().querySelector('.badge')?.textContent ?? null };
      unread.clear(); pick('Mute channel', 'Until I turn it back on'); const forever = localStorage[roomMuteKey() + ':general'];
      const rk = 'notifyRoom:' + urlFor(state.address); localStorage[rk] = 'none'; const roomNone = levelOf('general'); levels.general = 'all'; const own = levelOf('general');
      delete levels.general; delete localStorage[rk]; const plain = levelOf('general'); // the channel's own level, then the room's default, then the old global one
      return { bell, open, muted, ended, forever, roomNone, own, plain }`);
      check(
        "the bell opens its menu (no chevron beside it): the channel's three levels as segments, the one picked checked (the menu stays open) and shown on the bell",
        nmute.bell.popup === 'menu' &&
          !nmute.bell.pressed &&
          !nmute.bell.chevron &&
          nmute.bell.before === 'All:false,@mentions:true,Nothing:false' &&
          nmute.bell.open &&
          nmute.bell.level === 'none' &&
          /: Nothing$/.test(nmute.bell.label) &&
          nmute.bell.after === 'All:false,@mentions:false,Nothing:true',
        JSON.stringify(nmute.bell)
      );
      check(
        'mute a channel 15 minutes: no toast and it never looks unread (no number, no pill: #744); once the time passes it counts again; "until I turn it back on" is stored as 0',
        nmute.open.toasts === 1 &&
          nmute.open.badge === '1' &&
          nmute.muted.toasts === 1 &&
          nmute.muted.badge === null &&
          !nmute.muted.dot &&
          nmute.muted.dim &&
          /Muted/.test(nmute.muted.bell) &&
          nmute.muted.mins >= 14 &&
          nmute.muted.mins <= 15 &&
          nmute.ended.toasts === 2 &&
          nmute.ended.badge === '1' &&
          nmute.forever === '0' &&
          nmute.roomNone === 'none' &&
          nmute.own === 'all' &&
          nmute.plain === 'mentions',
        JSON.stringify(nmute)
      );
      // mute, deafen and leave blips (playCue stubbed above): the toggles each cue, deafened only its own, the User settings switch silences them
      const mcue = await B.run(`const was = [state.inVoice, state.muted, state.deafened]; state.inVoice = true; state.muted = false; state.deafened = false;
      __cues.length = 0; toggleMute(); toggleMute(); $('deafen-btn').click(); toggleMute(); $('deafen-btn').click();
      stateCue('disconnect'); state.deafened = true; stateCue('disconnect'); stateCue('mute'); state.deafened = false; // the leave cue, then none while deafened
      const on = __cues.join(); __cues.length = 0; $('me-settings').click(); $('us-snd-mute').click(); const sw = $('us-snd-mute').getAttribute('aria-pressed') + localStorage.soundMute;
      toggleMute(); $('deafen-btn').click(); $('deafen-btn').click(); toggleMute(); const off = __cues.length;
      $('us-snd-mute').click(); $('user-settings').close(); [state.inVoice, state.muted, state.deafened] = was; applyMicState(); return { on, sw, off, back: localStorage.soundMute ?? null }`);
      check(
        'mute, unmute, deafen and undeafen each play a cue, and so does leaving (none for either while deafened, bar Deafen itself); the Mute, deafen and leave switch off silences them',
        mcue.on === 'mute,unmute,deafen,undeafen,disconnect' && mcue.sw === 'falseoff' && mcue.off === 0 && mcue.back === null,
        JSON.stringify(mcue)
      );
      await B.run(`playCue = __cueNow; window.Notification = __N; document.hasFocus = __focus; unread.clear(); renderChannels(); paintUnread()`);
      // the message sound's choices: Uh-oh by default, Classic, a Custom file (on this device only, in IndexedDB)
      const msnd = await B.run(`$('me-settings').click();
      const r = { opts: [...$('us-snd-kind').options].map((x) => x.value + ':' + x.textContent).join(), def: $('us-snd-kind').value, stored: localStorage.msgSoundKind ?? null };
      $('user-settings').close();
      window.__st = { osc: 0, buf: 0 }; const so = OscillatorNode.prototype.start, sb = AudioBufferSourceNode.prototype.start; // what a cue starts
      OscillatorNode.prototype.start = function (...a) { __st.osc++; return so.apply(this, a); };
      AudioBufferSourceNode.prototype.start = function (...a) { __st.buf++; return sb.apply(this, a); };
      window.__focus3 = document.hasFocus; document.hasFocus = () => false; pingAt = 0; delete localStorage[roomMuteKey() + ':general']; return r`);
      await sleep(2500); // past the chat's burst limit
      await A.run(`$('chat-input').value = '@everyone uh-oh please'; $('chat-form').requestSubmit();`);
      for (let i = 0; i < 40 && !(await B.run(`return __st.osc`)); i++) await sleep(100);
      Object.assign(
        msnd,
        await B.run(`const r = { msg: { ...__st } }; __st.osc = 0; __st.buf = 0;
      $('us-snd-kind').value = 'classic'; $('us-snd-kind').dispatchEvent(new Event('change')); $('us-snd-play').click(); r.classic = { kind: localStorage.msgSoundKind, ...__st }; __st.osc = 0;
      $('us-snd-kind').value = 'uhoh'; $('us-snd-kind').dispatchEvent(new Event('change')); $('us-snd-play').click(); r.uhoh = { kind: localStorage.msgSoundKind ?? null, ...__st };
      document.hasFocus = __focus3; return r`)
      );
      check(
        'message sound: the choices are Uh-oh, Classic, Custom file…; Uh-oh is the default; a message from the other tab plays it (2 syllables of 2 oscillators); Classic is 2 blips; the ▶ plays the choice',
        msnd.opts === 'uhoh:Uh-oh,classic:Classic,custom:Custom file…' &&
          msnd.def === 'uhoh' &&
          msnd.stored === null &&
          msnd.msg.osc === 4 &&
          msnd.msg.buf === 0 &&
          msnd.classic.kind === 'classic' &&
          msnd.classic.osc === 2 &&
          msnd.uhoh.kind === null &&
          msnd.uhoh.osc === 4,
        JSON.stringify(msnd)
      );
      // Uh-oh rendered offline: under -12 dBFS, about 350 ms; saved for listening when UHOH_WAV names a file
      const uh = await B.run(`const ctx = new OfflineAudioContext(1, 48000 * 0.6, 48000); uhoh(ctx, 0.05, ctx.destination);
      const d = (await ctx.startRendering()).getChannelData(0); let peak = 0, last = 0;
      for (let i = 0; i < d.length; i++) { const a = Math.abs(d[i]); if (a > peak) peak = a; if (a > 0.002) last = i; }
      const n = d.length, w = new DataView(new ArrayBuffer(44 + n * 2)); const s = (o, t) => [...t].forEach((c, i) => w.setUint8(o + i, c.charCodeAt(0)));
      s(0, 'RIFF'); w.setUint32(4, 36 + n * 2, true); s(8, 'WAVEfmt '); w.setUint32(16, 16, true); w.setUint16(20, 1, true); w.setUint16(22, 1, true); w.setUint32(24, 48000, true); w.setUint32(28, 96000, true); w.setUint16(32, 2, true); w.setUint16(34, 16, true); s(36, 'data'); w.setUint32(40, n * 2, true);
      for (let i = 0; i < n; i++) w.setInt16(44 + i * 2, Math.round(d[i] * 32767), true);
      let bin = ''; const u = new Uint8Array(w.buffer); for (let i = 0; i < u.length; i++) bin += String.fromCharCode(u[i]);
      return { peak, ms: last / 48 - 50, b64: btoa(bin) }`);
      if (process.env.UHOH_WAV) fs.writeFileSync(process.env.UHOH_WAV, Buffer.from(uh.b64, 'base64'));
      check('Uh-oh rendered offline: peak under -12 dBFS, about 350 ms', uh.peak > 0.05 && uh.peak < 0.251 && uh.ms > 280 && uh.ms < 420, `peak ${uh.peak} ms ${uh.ms}`);
      // Custom: a file over 200 KB and one over 3 s are refused; a tiny WAV is kept in IndexedDB (not localStorage) and played
      const cust =
        await B.run(`const wavOf = (sec, rate = 8000) => { const n = Math.round(sec * rate), b = new DataView(new ArrayBuffer(44 + n * 2)); const w = (o, t) => [...t].forEach((c, i) => b.setUint8(o + i, c.charCodeAt(0)));
        w(0, 'RIFF'); b.setUint32(4, 36 + n * 2, true); w(8, 'WAVEfmt '); b.setUint32(16, 16, true); b.setUint16(20, 1, true); b.setUint16(22, 1, true); b.setUint32(24, rate, true); b.setUint32(28, rate * 2, true); b.setUint16(32, 2, true); b.setUint16(34, 16, true); w(36, 'data'); b.setUint32(40, n * 2, true);
        for (let i = 0; i < n; i++) b.setInt16(44 + i * 2, Math.sin(i / 8) * 8000, true); return b.buffer; };
      const give = async (buf, name) => { const dt = new DataTransfer(); dt.items.add(new File([buf], name, { type: 'audio/wav' })); $('us-snd-file').files = dt.files; $('us-snd-file').dispatchEvent(new Event('change')); await wait(800); };
      const r = {}; document.hasFocus = () => false;
      await give(new ArrayBuffer(250 * 1024), 'big.wav'); r.big = { err: $('us-snd-err').textContent, kind: localStorage.msgSoundKind ?? null, has: !!(await soundGet()) };
      await give(wavOf(4), 'long.wav'); r.long = { err: $('us-snd-err').textContent, kind: localStorage.msgSoundKind ?? null, has: !!(await soundGet()) };
      await give(wavOf(0.3), 'tiny.wav'); const rec = await soundGet();
      r.ok = { err: $('us-snd-err').textContent, kind: localStorage.msgSoundKind, name: rec?.name, bytes: rec?.bytes.byteLength, select: $('us-snd-kind').value, local: JSON.stringify(localStorage).includes('RIFF') };
      __st.buf = 0; __st.osc = 0; $('us-snd-play').click(); await wait(300); r.played = { ...__st }; document.hasFocus = __focus3; localStorage[roomMuteKey() + ':general'] = '0'; return r`);
      check(
        'custom sound: over 200 KB and over 3 s are refused with a message and keep the choice; a tiny WAV is stored in IndexedDB (never localStorage) and plays',
        /200 KB/.test(cust.big.err) &&
          cust.big.kind === null &&
          !cust.big.has &&
          /3 seconds/.test(cust.long.err) &&
          cust.long.kind === null &&
          !cust.long.has &&
          cust.ok.err === '' &&
          cust.ok.kind === 'custom' &&
          cust.ok.name === 'tiny.wav' &&
          cust.ok.bytes === 44 + 4800 &&
          cust.ok.select === 'custom' &&
          !cust.ok.local &&
          cust.played.buf === 1 &&
          cust.played.osc === 0,
        JSON.stringify(cust)
      );
      // menus and dialogs by the keyboard (real keys): Enter on your picture opens your status menu (#772 j) with its first item
      // focused, Escape closes it back on the picture; S (type-ahead) and Enter take "Set a custom status": its dialog opens with
      // focus on its × (the ring shown), Escape closes it and focus goes back to the picture, the × closes it too; a real
      // click on the picture opens the menu with nothing lit, a real click on the item the dialog with focus on the × and no ring
      const keyB = async (key, code, vk) => {
        for (const type of ['keyDown', 'keyUp'])
          await B.cdp('Input.dispatchKeyEvent', {
            type,
            key,
            code,
            windowsVirtualKeyCode: vk,
            ...(type === 'keyDown' && key === 'Enter' && { text: '\r' }),
            ...(key.length === 1 && type === 'keyDown' && { text: key })
          });
      };
      const MENU_OPEN = `document.querySelector('.jam-menu[role="menu"]:popover-open')`;
      await B.run(`setCustom('', '', 'never'); $('me-pic').focus()`);
      await keyB('Enter', 'Enter', 13);
      await sleep(300);
      const dk = await B.run(`const m = ${MENU_OPEN}; return { menu: !!m && m.anchor === $('me-pic'), lit: !!m && document.activeElement === m.querySelector('button') }`);
      await keyB('Escape', 'Escape', 27);
      await sleep(200);
      Object.assign(dk, await B.run(`return { menuClosed: !${MENU_OPEN}, menuBack: document.activeElement?.id }`));
      await keyB('Enter', 'Enter', 13);
      await sleep(300);
      await keyB('s', 'KeyS', 83);
      await keyB('Enter', 'Enter', 13);
      await sleep(300);
      Object.assign(
        dk,
        await B.run(`return { open: $('status-dialog').open, first: document.activeElement?.classList.contains('dialog-x'), ring: getComputedStyle(document.activeElement).outlineStyle !== 'none' }`)
      );
      await keyB('Escape', 'Escape', 27);
      await sleep(200);
      Object.assign(
        dk,
        await B.run(
          `const r = { closed: !$('status-dialog').open, back: document.activeElement?.id }; editStatus(); $('status-dialog').querySelector('.dialog-x').click(); r.x = !$('status-dialog').open; return r`
        )
      );
      const realClick = async (expr) => {
        const at = await B.run(`const b = (${expr}).getBoundingClientRect(); return { x: b.x + b.width / 2, y: b.y + b.height / 2 }`);
        for (const type of ['mousePressed', 'mouseReleased']) await B.cdp('Input.dispatchMouseEvent', { type, x: at.x, y: at.y, button: 'left', clickCount: 1 });
        await sleep(300);
      };
      await realClick(`$('me-pic')`);
      dk.unlit = await B.run(
        `const m = ${MENU_OPEN}; return !!m && ![...m.querySelectorAll('button')].some((b) => b === document.activeElement || getComputedStyle(b).backgroundColor !== 'rgba(0, 0, 0, 0)')`
      );
      await realClick(`[...${MENU_OPEN}.querySelectorAll('button')].find((b) => b.textContent.startsWith('Set a custom status'))`);
      Object.assign(
        dk,
        await B.run(
          `const r = { clicked: $('status-dialog').open && document.activeElement?.classList.contains('dialog-x'), clickRing: getComputedStyle(document.activeElement).outlineStyle !== 'none' }; $('status-dialog').close(); return r`
        )
      );
      check(
        'menus and dialogs by keyboard: Enter on your picture opens the status menu on its first item, Escape back on the picture; S and Enter open the custom status dialog on its × (ring shown), Escape closes back on the picture, the × closes; a click opens the menu unlit, a click on its item the dialog on the × (no ring)',
        dk.menu && dk.lit && dk.menuClosed && dk.menuBack === 'me-pic' && dk.open && dk.first && dk.ring && dk.closed && dk.back === 'me-pic' && dk.x && dk.unlit && dk.clicked && !dk.clickRing,
        JSON.stringify(dk)
      );
      // the Online list by keyboard: Tab from its heading reaches a member (a button in the row), Enter opens their card
      await B.run(`setView('chat'); const h = document.querySelector('.member-group:not([hidden]) h2'); h.tabIndex = -1; h.focus()`); // the call view has no member list; guests here (#610): the first group shown
      const tabbed = [];
      for (let i = 0; i < 3 && !tabbed.includes('ann'); i++) {
        await keyB('Tab', 'Tab', 9);
        tabbed.push(await B.run(`return document.activeElement.closest('.members li')?.querySelector('.member-name').textContent ?? document.activeElement.id`));
      }
      await keyB('Enter', 'Enter', 13);
      await sleep(300);
      const memberCard = await B.run(
        `const r = { open: $('person-dialog').open, name: $('person-name').textContent }; $('person-dialog').close(); document.querySelector('.member-group h2[tabindex]')?.removeAttribute('tabindex'); return r`
      );
      check(
        'keyboard: Tab reaches a member in the Online list, Enter opens their card',
        tabbed.includes('ann') && memberCard.open && memberCard.name === 'ann',
        JSON.stringify({ tabbed, ...memberCard })
      );
      // and the mouse anywhere on the row: its right edge (past the tags) opens the card too
      const edge = await B.run(
        `const li = [...document.querySelectorAll('.members li')].find((x) => x.querySelector('.member-name').textContent === 'ann'), r = li.getBoundingClientRect(); return { x: r.right - 2, y: r.top + r.height / 2 }`
      );
      for (const type of ['mousePressed', 'mouseReleased']) await B.cdp('Input.dispatchMouseEvent', { type, x: edge.x, y: edge.y, button: 'left', clickCount: 1 });
      await sleep(300);
      const edgeCard = await B.run(`const r = { open: $('person-dialog').open, name: $('person-name').textContent }; $('person-dialog').close(); setView('call'); return r`);
      check("mouse: a click at a member row's right edge (past its tags) opens their card", edgeCard.open && edgeCard.name === 'ann', JSON.stringify({ edge, ...edgeCard }));
      // a browser on a computer shares a screen through the browser's own picker (auto-accepted by the test flags)
      const share = await B.run(`const r = { button: !$('share-btn').hidden };
      $('share-btn').click(); r.dialog = $('share-dialog').open;
      r.thumbnails = getComputedStyle($('sources')).display !== 'none'; r.goLive = !$('share-start').disabled;
      return r`);
      await shot(B, 'web-6-share-dialog-computer.png');
      await B.run(`$('share-start').click()`);
      await sleep(3000);
      Object.assign(
        share,
        await B.run(
          `return { sharing: !!rtc.share, error: $('share-error').textContent, label: $('share-btn').dataset.title, pressed: $('share-btn').getAttribute('aria-pressed'), icon: $('share-btn').querySelector('use').getAttribute('href') }`
        )
      );
      check(
        'browser on a computer: Share → browser picker → live (its icon still the screen)',
        share.button && share.dialog && !share.thumbnails && share.goLive && share.sharing && share.label === 'Stop sharing' && share.pressed === 'true' && share.icon === '#i-screen-share',
        JSON.stringify(share)
      );
      // Watch (like Discord's Go Live): the phone gets a card, not the share; bob's share sender sends it nothing (stats: bytes
      // stop) until ann clicks Watch, and again after Stop watching; bob's tile lists who watches
      const shareBytes = `let n = 0; for (const p of rtc.peers.values()) for (const s of p.shareSenders) if (s.track?.kind === 'video') (await s.getStats()).forEach((r) => { if (r.type === 'outbound-rtp') n += r.bytesSent; }); return n`;
      const flow = async () => {
        const a = await B.run(shareBytes);
        await sleep(1500);
        return (await B.run(shareBytes)) - a;
      };
      const watchers = () => B.run(`return document.querySelector('#stage .watchers')?.textContent`);
      const watchBtn = `document.querySelector('#stage [aria-label="Watch stream"]').click()`;
      const w = {
        card: await waitFor(
          A,
          `const t = document.querySelector('#stage .tile.unwatched'); return t && getComputedStyle(t.querySelector('.watch-card')).display !== 'none' && getComputedStyle(t.querySelector('video')).display === 'none' && t.querySelector('.watch-card p').textContent`
        )
      };
      await sleep(500); // ann's {watch: false} reaches bob
      w.idle = await flow();
      w.nobody = await watchers();
      await A.run(watchBtn);
      let frames = 0;
      for (let i = 0; i < 20 && !frames; i++) {
        await sleep(500);
        frames = await A.run(`const v = document.querySelector('#stage video'); return v ? v.getVideoPlaybackQuality().totalVideoFrames : 0`);
      }
      check('the phone sees the shared screen', frames > 0, `${frames} frames`);
      w.on = await flow();
      w.list = await watchers();
      await A.run(`[...document.querySelectorAll('#stage .share-sound button')].find((b) => b.textContent === 'Stop watching').click()`);
      await sleep(500);
      w.stopped = await flow();
      w.after = await watchers();
      w.cardBack = await A.run(`return !!document.querySelector('#stage .tile.unwatched') && document.querySelector('#stage video').paused`); // paused: an older sharer's sound stays off
      await A.run(watchBtn);
      await sleep(500);
      w.again = await flow();
      check(
        'watch: a card until Watch; bob sends nothing to a friend not watching, sends once watched, stops on Stop watching and resumes; his tile lists who watches',
        w.card === 'bob is sharing their screen' &&
          w.idle < 3000 &&
          w.on > 20000 &&
          w.stopped < 3000 &&
          w.again > 20000 &&
          w.cardBack &&
          w.nobody === ' · Nobody watching' &&
          w.list === ' · Watching: ann' &&
          w.after === ' · Nobody watching',
        JSON.stringify(w)
      );
      // LIVE on the sharer's voice row (ours too); on a computer in the chat view it opens the call
      const liveA = await A.run(`return [...document.querySelectorAll('#voice-members li')].find((li) => /bob/.test(li.textContent))?.querySelector('.live-pill')?.hidden === false`);
      const liveB = await B.run(
        `setView('chat'); const p = voiceRows.get(state.me).live; const r = { shown: !p.hidden, chat: document.body.dataset.view }; p.click(); r.view = document.body.dataset.view; return r`
      );
      check(
        "LIVE on the sharer's voice row for everyone; clicking it in the chat view opens the call",
        liveA && liveB.shown && liveB.chat === 'chat' && liveB.view === 'call',
        JSON.stringify({ liveA, liveB })
      );
      await B.run(`$('share-btn').click()`);
      await sleep(1000);
      check(
        'stop sharing removes the tile on the phone, and LIVE',
        await A.run(`return !document.querySelector('#stage video') && !document.querySelector('#voice-members .live-pill:not([hidden])')`)
      );
      // tile motion (voice.js renderVoice): a leaving tile fades in place; back within 150 ms it stays (the same node); gone after
      const motion = await B.run(`const all = state.members, ann = all.find((m) => m.name === 'ann'), tile = voiceTiles.get(ann.id).tile;
      const r = {}; const drop = () => { state.members = all.filter((m) => m !== ann); renderVoice(); };
      drop(); r.leaving = tile.classList.contains('leaving') && tile.isConnected;
      state.members = all; renderVoice(); r.back = voiceTiles.get(ann.id)?.tile === tile && !tile.classList.contains('leaving');
      drop(); await new Promise((res) => setTimeout(res, 250)); r.gone = !tile.isConnected && !voiceTiles.has(ann.id);
      state.members = all; renderVoice(); r.again = !!voiceTiles.get(ann.id)?.tile.isConnected; return r`);
      check('a leaving tile fades out in place, stays if they come back at once, then goes', motion.leaving && motion.back && motion.gone && motion.again, JSON.stringify(motion));
      // camera: B (a computer) picks a device in the dialog; A (the phone) picks front/back, then flips
      // cameras show in the person's tile in the call grid (by name)
      const tileFrames = (t, name) =>
        t.run(`const m = state.members.find((x) => x.name === ${JSON.stringify(name)}); const v = m && voiceTiles.get(m.id);
      return v && v.tile.classList.contains('has-video') ? { frames: v.video.getVideoPlaybackQuality().totalVideoFrames, w: v.video.videoWidth, camera: true, grid: !$('call-grid').hidden } : null`);
      const waitFrames = async (t, name) => {
        let r = null;
        for (let i = 0; i < 30 && !(r?.frames > 0); i++) {
          await sleep(500);
          r = await tileFrames(t, name);
        }
        return r;
      };
      const camB = await B.run(`$('camera-btn').click(); await until(() => !$('camera-start').disabled, 4000);
      return { dialog: $('camera-dialog').open, options: [...$('camera-device').options].map((o) => o.text), preview: !!$('camera-preview').srcObject, error: $('camera-error').textContent }`);
      await sleep(500); // let the preview paint
      camB.starting = await B.run(`return $('camera-preview').classList.contains('starting')`); // "Starting camera…" gone with the first frame
      await shot(B, 'web-7-camera-dialog-computer.png');
      check('computer: Camera opens a dialog with a preview and the device list', camB.dialog && camB.preview && camB.options.length >= 1 && !camB.error && !camB.starting, JSON.stringify(camB));
      await B.run(`$('camera-start').click()`);
      const sentB = await B.run(
        `return { on: !!rtc.camera, label: $('camera-btn').dataset.title, dialog: $('camera-dialog').open, own: voiceTiles.get(state.me)?.tile.classList.contains('has-video'), mirror: voiceTiles.get(state.me)?.tile.classList.contains('mirror'), grid: !$('call-grid').hidden, saved: localStorage.camera }`
      );
      check(
        'computer: Turn on sends the camera, shown (mirrored) in your own tile; the grid appears above the chat',
        sentB.on && sentB.label === 'Stop camera' && !sentB.dialog && sentB.own && sentB.mirror && sentB.grid,
        JSON.stringify(sentB)
      );
      const seenOnA = await waitFrames(A, 'bob');
      check(
        "the phone sees bob's camera in his tile (a camera, not a screen share)",
        seenOnA?.frames > 0 && seenOnA.camera && (await A.run(`return !document.querySelector('#stage video')`)),
        JSON.stringify(seenOnA)
      );

      const camA = await A.run(`$('mixer').close(); $('camera-btn').click(); await until(() => !$('camera-start').disabled, 4000);
      const r = { options: [...$('camera-device').options].map((o) => o.text), error: $('camera-error').textContent }; $('camera-start').click();
      r.on = !!rtc.camera; r.flip = !voiceTiles.get(state.me)?.flip.hidden; return r`);
      check('phone: Camera offers Front / Back and goes live with a Flip button', camA.on && camA.flip && camA.options.join() === 'Front,Back' && !camA.error, JSON.stringify(camA));
      const seenOnB = await waitFrames(B, 'ann');
      check("the computer sees ann's camera in her tile", seenOnB?.frames > 0, JSON.stringify(seenOnB));
      const stage = await A.run(`document.querySelector('.tabs [data-tab="voice"]').click(); const g = $('call-grid').getBoundingClientRect();
      return { videos: $('call-grid').querySelectorAll('.ptile.has-video').length, overflow: document.documentElement.scrollWidth,
        fits: (() => { const tb = [...$('call-grid').children].map((e) => e.getBoundingClientRect()), gb = $('call-grid').getBoundingClientRect(); const fits = tb.every((x, i) => x.top >= gb.top - 1 && x.bottom <= gb.bottom + 1 && tb.every((y, j) => i >= j || x.right <= y.left + 1 || y.right <= x.left + 1 || x.bottom <= y.top + 1 || y.bottom <= x.top + 1)); return fits; })(), onScreen: g.bottom <= $('voice-bar').getBoundingClientRect().top + 1 }`);
      await sleep(1000);
      await shot(A, 'web-8-cameras-phone.png');
      check(
        'phone Voice tab: both cameras in the grid, fitted without overlap, above the call controls',
        stage.videos === 2 && stage.overflow <= 390 && stage.fits && stage.onScreen,
        JSON.stringify(stage)
      );
      const flip = await A.run(`const before = rtc.camera.stream.getVideoTracks()[0]; const id = rtc.camera.stream.id;
      await flipCamera(voiceTiles.get(state.me).flip);
      const after = rtc.camera?.stream.getVideoTracks()[0];
      return { newTrack: !!after && after !== before, oldStopped: before.readyState === 'ended', sameStream: rtc.camera?.stream.id === id,
        senders: [...rtc.peers.values()].every((p) => p.cameraSenders.every((s) => s.track === after)), saved: JSON.parse(localStorage.camera).facing }`);
      check(
        'phone: Flip swaps the camera without renegotiating (same stream, senders on the new track)',
        flip.newTrack && flip.oldStopped && flip.sameStream && flip.senders && flip.saved === 'environment',
        JSON.stringify(flip)
      );
      const f0 = (await tileFrames(B, 'ann'))?.frames ?? 0;
      await sleep(1500);
      const f1 = (await tileFrames(B, 'ann'))?.frames ?? 0;
      check('the computer keeps getting frames after the flip, same tile', f1 > f0, `${f0} → ${f1} frames`);
      const camSender = await B.run(`const p = [...rtc.peers.values()][0]; const s = p.cameraSenders[0]; const e = s.getParameters().encodings[0];
      let out = null; (await s.getStats()).forEach((r) => { if (r.type === 'outbound-rtp') out = r; });
      return { maxBitrate: e.maxBitrate, maxFramerate: e.maxFramerate, sent: out ? out.frameWidth + 'x' + out.frameHeight + ' @' + out.framesPerSecond : null }`);
      console.log('info  camera sender', JSON.stringify(camSender));
      check(
        'camera sender is capped (bitrate, at most 30 fps)',
        camSender.maxBitrate >= 3e5 && camSender.maxBitrate <= 3e6 && camSender.maxFramerate > 0 && camSender.maxFramerate <= 30,
        JSON.stringify(camSender)
      );
      await B.run(`$('camera-btn').click()`);
      await sleep(1500);
      check(
        'Stop camera: his tile goes back to his initial on the phone',
        !(await tileFrames(A, 'bob')) && (await B.run(`return !rtc.camera && $('camera-btn').getAttribute('aria-label') === 'Camera'`))
      );
      await A.run(`$('mixer').close(); $('leave-btn').click()`);
      await sleep(1500);
      check("leaving stops the phone's camera and its tile goes away for others", !(await A.run(`return !!rtc.camera`)) && !(await tileFrames(B, 'ann')));
      check('iPhone: leaving cleans up', await A.run(`return state.media.size === 0`));
      check('leave works', await A.run(`return $('voice-bar').hidden && !state.inVoice`));
      // ring a friend into voice: bob (in Lounge) rings ann from her card; she gets the ring with its tone, and Join puts her in his channel
      const dndWas = await A.run(`const was = localStorage.dnd ?? null; delete localStorage.dnd; openPerson(state.members.find((m) => m.name === 'bob').id);
      const r = { was, own: $('person-ring').hidden }; $('person-dialog').close(); return r`);
      await waitFor(B, `return state.members.find((m) => m.name === 'ann')?.voice === false`); // her leave's roster
      const rang = await B.run(`openPerson(state.members.find((m) => m.name === 'ann').id); const r = { button: !$('person-ring').hidden }; $('person-ring').click();
      await new Promise((ok) => setTimeout(ok, 300)); r.notice = $('messages').lastChild?.textContent; return r`);
      const ring = await waitFor(A, `return $('ring-dialog').open && ringing && { text: $('ring-text').textContent, tone: ringing.tone instanceof GainNode, channel: ringing.channel }`);
      check(
        'ring: Ring on the card while in voice (not on yours out of voice); the friend gets the ring dialog and the ringtone scheduled',
        dndWas.own && rang.button && /Ringing ann/.test(rang.notice) && ring?.tone && ring.channel === 'lounge' && /^bob is ringing you: join them in Lounge\?$/.test(ring.text),
        JSON.stringify({ dndWas, rang, ring })
      );
      await A.run(`$('ring-join').click()`);
      const joined = await waitFor(A, `return state.inVoice && { voice: state.voice, closed: !$('ring-dialog').open && !ringing }`);
      check("ring: Join puts her in the caller's voice channel and stops the ring", joined?.voice === 'lounge' && joined.closed, JSON.stringify(joined));
      await A.run(`$('leave-btn').click()`);
      await sleep(1500);
      const declined = await A.run(`const bob = state.members.find((m) => m.name === 'bob'), ring = () => handle({ t: 'ring', from: bob.id, channel: bob.voice });
      ring(); const r = { open: $('ring-dialog').open, tone: ringing?.tone instanceof GainNode }; $('ring-decline').click(); r.stopped = !ringing && !$('ring-dialog').open;
      localStorage.dnd = '1'; ring(); r.dnd = { open: $('ring-dialog').open, tone: ringing?.tone ?? null };
      $('ring-dialog').dispatchEvent(new Event('cancel')); r.dnd.stopped = !ringing && !$('ring-dialog').open;
      if (${JSON.stringify(dndWas.was)} === null) delete localStorage.dnd; else localStorage.dnd = ${JSON.stringify(dndWas.was)}; return r`);
      check(
        'ring: Decline stops it; with Do Not Disturb it shows without a sound, and Escape stops it',
        declined.open && declined.tone && declined.stopped && declined.dnd.open && declined.dnd.tone === null && declined.dnd.stopped,
        JSON.stringify(declined)
      );
      // direct messages (live only): B opens one from ann's person card; ann, on the Voice tab, gets dots
      const dmSent = await B.run(`openPerson(state.members.find((m) => m.name === 'ann').id); $('person-dm').click();
      $('chat-input').value = 'psst https://example.com/dm'; $('chat-form').requestSubmit(); await wait(700);
      const row = document.querySelector('#dms .dm-row'), x = row.querySelector('.dm-x').getBoundingClientRect(), b = row.querySelector('.dm').getBoundingClientRect();
      return { title: $('channel-title').textContent, texts: [...$('messages').children].map((li) => li.textContent), gif: $('gif-btn').hidden, start: $('messages').firstChild.querySelector('h2')?.textContent,
        avatar: !!row.querySelector('.dm .avatar'), xInside: x.left >= b.left && x.right <= b.right && x.top >= b.top - 1 && x.bottom <= b.bottom + 1 }`);
      check(
        "DM: Message on a person opens @ann, its top (her picture and name) says DMs aren't saved, shows the sent copy; the DM row has her picture and its × inside the row",
        dmSent.title === '@ann' &&
          dmSent.start === 'ann' &&
          dmSent.avatar &&
          dmSent.xInside &&
          /aren't saved/.test(dmSent.texts[0]) &&
          dmSent.texts.at(-1).endsWith('psst https://example.com/dm') &&
          dmSent.gif,
        JSON.stringify(dmSent)
      );
      const dmGot =
        await A.run(`${ON} const chatTab = document.querySelector('.tabs [data-tab="chat"]'); const r = { said: $('chat-said').textContent, tabDot: chatTab.classList.contains('unread'), menuDot: getComputedStyle($('menu-btn'), '::after').content !== 'none', pill: document.querySelector('#dms .dm.unread .dm-name')?.textContent };
      $('menu-btn').click(); await wait(400); const b = document.querySelector('#dms .dm').getBoundingClientRect(); r.inDrawer = on(document.querySelector('#dms .dm'));
      document.querySelector('#dms .dm').click(); await wait(400);
      return Object.assign(r, { closed: !isOpen(), tab: document.body.dataset.tab, title: $('channel-title').textContent, last: $('messages').lastChild.textContent, link: $('messages').lastChild.querySelector('a')?.target,
        read: !chatTab.classList.contains('unread') && !document.querySelector('#dms .unread'), onScreen: b.right <= 390 && b.bottom <= innerHeight })`);
      await shot(A, 'web-9-dm-phone.png');
      check(
        'DM: the phone gets a dot on the Chat tab, ☰ and @bob (in the drawer); opening it closes the drawer, shows the message and clears them; screen readers: A\'s announcer says "DM from bob: …"',
        dmGot.said === 'DM from bob: psst https://example.com/dm' &&
          dmGot.tabDot &&
          dmGot.menuDot &&
          dmGot.inDrawer &&
          dmGot.closed &&
          dmGot.tab === 'chat' &&
          dmGot.pill === 'bob' &&
          dmGot.title === '@bob' &&
          dmGot.last.endsWith('psst https://example.com/dm') &&
          dmGot.link === '_blank' &&
          dmGot.read &&
          dmGot.onScreen,
        JSON.stringify(dmGot)
      );
      // a GIF in a DM: the paperclip shows there and picks GIFs only; it arrives as its picture (#462)
      const dmGifSent = await B.run(`const r = { clip: !$('file-btn').hidden, accept: $('file-input').accept }; ${sendGif}; return r`);
      await sleep(1000);
      const dmGif = await A.run(`return $('messages').lastChild.querySelector('.pic.gif img')?.src.slice(0, 30)`);
      check(
        'DM: the paperclip sends a small GIF, which arrives as its picture',
        dmGifSent.clip && dmGifSent.accept === 'image/gif' && dmGif === 'data:image/gif;base64,R0lGODlh',
        JSON.stringify({ dmGifSent, dmGif })
      );
      // /nick (#712): everyone gets it suggested; alone it says how and sends nothing; a taken name gets the room's notice; a free one renames
      const nickSay = async (text) => {
        await B.run(`$('chat-input').value = ${JSON.stringify(text)}; $('chat-form').requestSubmit();`);
        await sleep(500);
        return B.run(`return $('messages').lastChild.textContent`);
      };
      const nick = {
        offered: await B.run(`return !amAdmin() && suggestions('/ni').some((s) => s.label === '/nick <name>')`),
        bare: await nickSay('/nick'),
        taken: await nickSay('/nick ANN'),
        free: await nickSay('/nick robert'),
        roster: await A.run(`return state.members.map((m) => m.name)`)
      };
      check(
        '/nick: suggested to a member; alone a usage notice; a taken name refused; a free one renames for everyone',
        nick.offered && nick.bare === 'Type /nick <name>' && nick.taken === 'Someone here is already called ANN.' && nick.free === 'bob is now robert.' && nick.roster.includes('robert'),
        JSON.stringify(nick)
      );
      await sleep(5000); // one rename per 5 s (LIMITS.rename, per address: both tabs are 127.0.0.1)
      // rename: robert (/nick above) clicks his name; everyone follows, and ann's saved volume for him moves to the new name
      await B.run(`$('me-name').click(); $('rename-input').value = 'bobby'; $('rename-input').dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter' }))`);
      await sleep(700);
      const renamed = {
        B: await B.run(`return { me: $('me-name').textContent, field: $('name').value, saved: localStorage.name }`),
        A: await A.run(
          `return { names: state.members.map((m) => m.name), title: $('channel-title').textContent, notice: $('messages').lastChild.textContent, people: Object.keys(JSON.parse(localStorage.people)) }`
        )
      };
      check(
        "rename: robert is bobby everywhere, kept for his reconnects; ann's volume for him follows",
        renamed.B.me === 'bobby' &&
          renamed.B.field === 'bobby' &&
          renamed.B.saved === 'bobby' &&
          renamed.A.names.includes('bobby') &&
          renamed.A.title === '@bobby' &&
          renamed.A.notice === 'robert is now bobby.' &&
          renamed.A.people.includes('bobby') &&
          !renamed.A.people.includes('bob'),
        JSON.stringify(renamed)
      );

      // voice channels (bob is still in Lounge; ann made the room, so she's its admin): each is a "tap to join" button on
      // the phone's Voice tab; a different channel doesn't connect, the same one does
      await A.run(`admin('newvoice', { name: 'Jam' })`);
      await sleep(500);
      const tabs = await A.run(`${ON} $('menu-btn').click(); await wait(400);
      return { list: [...document.querySelectorAll('#voice-channels .voice-channel')].map((b) => [b.textContent, on(b) && b.getBoundingClientRect().height >= 40]),
        who: [...document.querySelectorAll('#voice-channels .voice-members li')].filter(on).map((li) => li.textContent).join() }`);
      await shot(A, 'web-9b-drawer-voice-channels.png');
      check(
        "phone drawer: each voice channel listed (like a computer's sidebar), with who is in it",
        tabs.list.length === 2 && tabs.list.every(([, shown]) => shown) && tabs.list[1][0] === 'Jam' && tabs.who === 'Bbobby',
        JSON.stringify(tabs)
      );
      await A.run(`[...document.querySelectorAll('.voice-channel')].find((b) => b.textContent === 'Jam').click(); if (!state.inVoice) $('voice-cards').querySelector('.picked .join').click()`);
      await sleep(2000);
      const apart = { ann: await A.run(`return rtc.peers.size`), bob: await B.run(`return rtc.peers.size`), lounge: await A.run(`return $('voice-channels').textContent`) };
      check("different voice channels don't connect; the list shows who is in Lounge", apart.ann === 0 && apart.bob === 0 && /Lounge.*bob.*Jam/s.test(apart.lounge), JSON.stringify(apart));
      await B.run(`[...document.querySelectorAll('.voice-channel')].find((b) => b.textContent === 'Jam').click()`);
      const t2 = Date.now();
      st = '';
      while (Date.now() - t2 < 15000 && st !== 'connected') {
        st = await A.run(`return [...rtc.peers.values()].map((p) => p.pc.connectionState).join()`);
        await sleep(200);
      }
      check('switching into the same channel connects', st === 'connected', `${Date.now() - t2} ms`);
      await A.run(`$('leave-btn').click()`); // B stays in the call: the room switcher below asks before leaving it

      // room switcher: B (a computer, still in voice) has a rail of its rooms; "+" joins another without the join screen.
      // Switching reloads the page, so the clicks run in a setTimeout (the evaluate returns first).
      const where = (t) =>
        t.run(`return { joined: !$('app').hidden, room: state.address, voice: state.inVoice, rail: getComputedStyle($('rail')).display !== 'none',
      rooms: [...document.querySelectorAll('#rail-rooms button')].map((b) => b.getAttribute('aria-label') + (b.getAttribute('aria-current') === 'true' ? '*' : '')).join(),
      labels: [...document.querySelectorAll('#rail-rooms .avatar')].map((a) => a.textContent).join() }`);
      const railB = await where(B);
      const asked = await B.run(`$('rail-add').click();
      $('room-address').value = 'webtest2'; $('room-password').value = 'pw2'; $('room-form').requestSubmit(); const q = $('confirm-dialog').open ? $('confirm-text').textContent : ''; $('confirm-dialog').close(); return { q, room: state.address, open: $('room-dialog').open, enterJoins: $('room-form').querySelector('button:not([type="button"])')?.value === 'join' }`);
      check(
        'computer: a rail of your rooms (this one current); joining another during a call asks first; Enter means Join',
        railB.rail && railB.rooms === 'webtest*' && /leave the call in webtest/.test(asked.q) && asked.room === 'webtest' && asked.open && asked.enterJoins,
        JSON.stringify({ railB, asked })
      );
      await B.run(`setTimeout(() => { $('room-form').requestSubmit(); $('confirm-yes').click(); })`);
      await waitFor(
        B,
        `return document.readyState === 'complete' && !$('app').hidden && state.address === 'webtest2' && document.querySelector('#rail-rooms [aria-current="true"]')?.getAttribute('aria-label') === 'webtest2'`
      ); // the reload, the join and the rail (drawn on the welcome), polled
      const movedB = await where(B);
      check(
        'Join another room: lands joined in it, out of the call, both rooms in the rail (labelled W and W2)',
        movedB.joined && movedB.room === 'webtest2' && !movedB.voice && movedB.rooms === 'webtest,webtest2*' && movedB.labels === 'W,W2',
        JSON.stringify(movedB)
      );
      const left = await A.run(`return { last: $('messages').lastChild.textContent, disabled: $('chat-input').disabled }`);
      check('DM: when bobby leaves (for another room), the conversation says so and its message box is off', left.last === 'bobby left.' && left.disabled, JSON.stringify(left));
      await B.run(`setTimeout(() => document.querySelector('#rail-rooms [aria-label="webtest"]').click())`);
      await waitFor(
        B,
        `return document.readyState === 'complete' && !$('app').hidden && state.address === 'webtest' && document.querySelector('#rail-rooms [aria-current="true"]')?.getAttribute('aria-label') === 'webtest'`
      ); // the reload, the join and the rail (drawn on the welcome), polled
      const backB = await where(B);
      check('clicking a room in the rail switches to it (the rail keeps its order)', backB.joined && backB.room === 'webtest' && backB.rooms === 'webtest*,webtest2', JSON.stringify(backB));
      // mid-take (a stand-in jam.rec: the web app can't record; the jam room loaded first, as a real take has it, #853), a switch or Leave asks to stop the take first and doesn't
      // reload; an unsent riff and a take still uploading are named in the question
      const midTake = await B.run(`window.stay = 1; const q = () => { const t = $('confirm-dialog').open ? $('confirm-text').textContent : ''; $('confirm-dialog').close(); return t; };
      await loadRoom(); jam.rec = { state: 'recording' }; switchRoom('webtest2', 'pw2'); const r = { sw: q() }; $('leave-room').click(); r.leave = q(); jam.rec = null;
      riff.take = {}; switchRoom('webtest2', 'pw2'); r.riff = q(); riff.take = null;
      jam.uploading.add('t'); switchRoom('webtest2', 'pw2'); r.up = q(); jam.uploading.delete('t');
      await wait(500); return { ...r, stay: window.stay === 1, room: state.address }`);
      check(
        'switching or leaving a room mid-take asks to stop the take first (no reload); an unsent riff or a take still uploading is named before a switch',
        /^Stop recording\?/.test(midTake.sw) &&
          /^Stop recording\?/.test(midTake.leave) &&
          /Your unsent riff will be lost/.test(midTake.riff) &&
          /Your take is still uploading/.test(midTake.up) &&
          midTake.stay &&
          midTake.room === 'webtest',
        JSON.stringify(midTake)
      );
      // a half-typed message (and its channel) survives a reload (a new web version); a "Slow down" refusal keeps the text
      await B.run(`[...$('channels').querySelectorAll('.channel')].find((b) => b.textContent.startsWith('random')).click();
      const t = $('chat-input'); t.value = 'half typed'; t.dispatchEvent(new Event('input')); window.stale = true; setTimeout(reloadForUpdate)`);
      const draft = await waitFor(B, `if (window.stale || $('app').hidden) return null; return { text: $('chat-input').value, channel: state.channel }`, 15000);
      const slow = await B.run(`const t = $('chat-input'); for (let i = 1; i <= 12; i++) { t.value = 'burst ' + i; $('chat-form').requestSubmit(); }
      await until(() => t.value, 5000); const r = t.value; t.value = ''; t.dispatchEvent(new Event('input')); return r`);
      check(
        'chat: a half-typed message and its channel survive a reload; a "Slow down" refusal puts the text back',
        draft?.text === 'half typed' && draft.channel === 'random' && slow === 'burst 12',
        JSON.stringify({ draft, slow })
      );
      // a draft per channel (#281): kept across switches, marked in the list, stored per room, none older than 7 days, never synced
      const drafts = await B.run(`const go = (n) => [...$('channels').querySelectorAll('.channel')].find((b) => b.textContent.startsWith(n)).click();
      const type = (t) => { $('chat-input').value = t; $('chat-input').dispatchEvent(new Event('input')); };
      go('general'); type('in general'); go('random'); type('in random'); const r = { random: $('chat-input').value }; go('general'); r.general = $('chat-input').value;
      r.marked = [...$('channels').querySelectorAll('.channel.draft')].map((b) => b.textContent).join();
      const key = Object.keys(localStorage).find((k) => k.startsWith('drafts:')); const d = JSON.parse(localStorage[key]); r.stored = Object.keys(d).sort().join(); r.keys = !!key && !isSynced(key) && !Object.keys(sessionStorage).some((k) => k.startsWith('draft')); // the old per-tab draft is gone (other features keep their own keys there)
      d.general.at = Date.now() - 8 * 864e5; localStorage[key] = JSON.stringify(d); go('random'); go('general'); r.old = $('chat-input').value; r.oldMarked = $('channels').querySelectorAll('.channel.draft').length;
      go('random'); $('chat-form').requestSubmit(); r.sent = localStorage[key] ?? null; return r`);
      check(
        'chat: each channel keeps its own draft (marked in the list, stored per room, not synced); one past 7 days is dropped; sending clears it',
        drafts.random === 'in random' &&
          drafts.general === 'in general' &&
          drafts.marked === 'general,random' &&
          drafts.stored === 'general,random' &&
          drafts.keys &&
          drafts.old === '' &&
          drafts.oldMarked === 1 &&
          drafts.sent === null,
        JSON.stringify(drafts)
      );
      const keptMute = await B.run(`const r = { stored: localStorage[roomMuteKey() + ':general'], muted: isMuted('general'), bell: $('notify-btn').getAttribute('aria-label') };
      state.channel = 'general'; paintNotify(); r.bell = $('notify-btn').getAttribute('aria-label');
      $('notify-btn').click(); [...document.querySelectorAll('.jam-menu button')].find((b) => b.textContent === 'Unmute channel').click();
      r.after = localStorage[roomMuteKey() + ':general'] ?? null; r.stillMuted = isMuted('general'); return r`);
      check(
        '"until I turn it back on" survives a reload (stored 0, the bell says Muted); Unmute in the bell menu clears it',
        keptMute.stored === '0' && keptMute.muted && /Muted/.test(keptMute.bell) && keptMute.after === null && !keptMute.stillMuted,
        JSON.stringify(keptMute)
      );
      // a wrong saved password only matters to someone with no access (#544): bobby made webtest2, so it has an admin key
      // and a grant. For these checks the key is put aside (back after them) and the grants removed (a socket here, with it)
      const key2 = await B.run(`const k = keyFor('webtest2'), v = localStorage[k]; delete localStorage[k]; return v`);
      const keeper = new WebSocket(`${SITE.replace(/^http/, 'ws')}/room/webtest2`),
        keeperGot = (t) => new Promise((r) => keeper.on('message', (d) => JSON.parse(d).t === t && r(JSON.parse(d))));
      await new Promise((r) => keeper.once('open', r));
      keeper.send(JSON.stringify({ t: 'join', name: 'keeper', password: 'pw2', key: key2 })); // no ownerKey: no grant of its own
      await keeperGot('welcome');
      keeper.send(JSON.stringify({ t: 'admin', do: 'access' }));
      for (const g of (await keeperGot('access')).grants) {
        keeper.send(JSON.stringify({ t: 'admin', do: 'revoke', who: g.who }));
        await keeperGot('notice');
      }
      keeper.close();
      await B.run(`const r = JSON.parse(localStorage.rooms); r.find((x) => x.address === 'webtest2').password = 'nope'; localStorage.rooms = JSON.stringify(r);
      setTimeout(() => document.querySelector('#rail-rooms [aria-label="webtest2"]').click())`);
      await waitFor(B, `return document.readyState === 'complete' && !/^(|Connecting…)$/.test($('connect-error').textContent)`); // the reload and the room's answer, polled
      const failed = await B.run(
        `return { app: !$('app').hidden, card: getComputedStyle($('connect')).display !== 'none' && !$('connect').hidden, pill: !$('reconnecting').hidden, error: $('connect-error').textContent, address: $('address').value, retry: !!sessionStorage.retry }`
      );
      check(
        'a switch with a wrong saved password lands on the join screen with the error and that room',
        !failed.app && failed.card && !failed.pill && failed.error === 'Wrong password' && failed.address === 'webtest2' && !failed.retry,
        JSON.stringify(failed)
      );
      // phones: the same rail, in the drawer
      const rowA = await A.run(`${ON} const hiddenClosed = !on($('rail')); $('menu-btn').click(); await wait(400);
      const b = document.querySelector('#rail-rooms [aria-current="true"]');
      return { hiddenClosed, current: b?.getAttribute('aria-label'), onScreen: on($('rail')) && !!b && on(b), add: on($('rail-add')), overflow: document.documentElement.scrollWidth }`);
      check('phone: your rooms and "+" in the drawer\'s rail', rowA.hiddenClosed && rowA.current === 'webtest' && rowA.onScreen && rowA.add && rowA.overflow <= 390, JSON.stringify(rowA));
      await A.run(`setTimeout(() => { $('rail-add').click(); $('room-address').value = 'webtest2'; $('room-password').value = 'pw2'; $('room-form').requestSubmit(); })`);
      await waitFor(A, `return document.readyState === 'complete' && !$('app').hidden && state.address === 'webtest2'`);
      await sleep(300); // the reload and the join, polled (the rail draws on the welcome)
      const movedA = await where(A);
      check('phone: Join another room lands joined in it', movedA.joined && movedA.room === 'webtest2' && movedA.rooms === 'webtest,webtest2*', JSON.stringify(movedA));
      // launch (a reload): the last saved room opens by itself, the join form never showing; a rejection shows the form
      const relaunch = async (t) => {
        await t.run('window.stale = true');
        await t.cdp('Page.reload');
        let r = null,
          flashed = false;
        for (const end = Date.now() + 15000; Date.now() < end; await sleep(50)) {
          r = await t
            .run(
              `if (window.stale) return null; return { form: $('name').getClientRects().length > 0, joined: !$('app').hidden, error: $('connect-error').textContent,
          room: state.address ?? '', address: $('address').value, password: $('password').value, retry: !!sessionStorage.retry, rooms: $('recent-list').children.length }`
            )
            .catch(() => null);
          if (!r) continue;
          flashed ||= r.form;
          if (r.joined || (r.form && r.error !== 'Connecting…')) break;
        }
        return { ...r, flashed };
      };
      const bad = await relaunch(B); // bobby's last room is webtest2, saved with the wrong password above
      check(
        'launch: a wrong saved password shows the join screen with the error, fields filled, no retrying',
        !bad.joined && bad.form && bad.error === 'Wrong password' && bad.address === 'webtest2' && bad.password === 'nope' && !bad.retry && bad.rooms > 0,
        JSON.stringify(bad)
      );
      await B.run(`$('address').value = 'webtest'; $('password').value = 'pw'; $('connect-form').requestSubmit()`);
      await waitFor(B, `return !$('app').hidden`);
      if (key2) await B.run(`localStorage[keyFor('webtest2')] = ${JSON.stringify(key2)}`); // bobby's admin key back (put aside above)
      await B.run(`localStorage.theme = 'midnight'; localStorage.accent = '#14b8a6'`); // the saved theme and accent, set from <head> before the first paint (theme.js)
      const again = await relaunch(B);
      check('launch: lands back in the last room, the join form never shown', again.joined && again.room === 'webtest' && !again.flashed && !again.retry, JSON.stringify(again));
      const kept = await B.run(
        `const s = getComputedStyle(document.documentElement), r = { theme: document.documentElement.dataset.theme, head: !!document.head.querySelector('script[src^="theme.js"]'), bg: s.getPropertyValue('--bg').trim(),
        accent: document.documentElement.style.getPropertyValue('--accent') }; delete localStorage.theme; delete localStorage.accent; applyTheme(); return r`
      );
      check(
        'theme: the saved Midnight and accent are set again by a script in <head> after a launch',
        kept.theme === 'midnight' && kept.head && kept.bg === '#000000' && /^#[0-9a-f]{6}$/.test(kept.accent),
        JSON.stringify(kept)
      );
      // the custom message sound survives the reload (IndexedDB) and plays; a synced custom with no file is Uh-oh
      const custAgain = await B.run(`await wait(500); const r = { kind: localStorage.msgSoundKind, has: soundHas, select: (paintSwitches(), $('us-snd-kind').value) };
      window.__st = { osc: 0, buf: 0 }; const sb = AudioBufferSourceNode.prototype.start; AudioBufferSourceNode.prototype.start = function (...a) { __st.buf++; return sb.apply(this, a); };
      playCue('message'); await wait(800); r.buf = __st.buf;
      indexedDB.deleteDatabase('pf-sound'); soundHas = false; customBuf = null; r.fallback = msgSoundKind(localStorage.msgSoundKind, soundHas); delete localStorage.msgSoundKind; return r`);
      check(
        'custom message sound: still chosen and played after a reload; without the file it falls back to Uh-oh',
        custAgain.kind === 'custom' && custAgain.has && custAgain.select === 'custom' && custAgain.buf === 1 && custAgain.fallback === 'uhoh',
        JSON.stringify(custAgain)
      );
      const forgot = await B.run(`const b = document.querySelector('#rail-rooms [aria-label="webtest2"]');
      b.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 30, clientY: 200 })); const items = [...document.querySelectorAll('.jam-menu[role="menu"] button')];
      const menu = items.map((x) => x.textContent).join('|'); items.find((x) => x.textContent === 'Forget room').click(); const q = $('confirm-dialog').open && $('confirm-text').textContent; $('confirm-yes').click();
      return { menu, q, rooms: [...document.querySelectorAll('#rail-rooms button')].map((x) => x.getAttribute('aria-label')).join(), saved: JSON.parse(localStorage.rooms).map((r) => r.address).join(), joined: !$('app').hidden }`);
      check(
        "in the app: right-click a room in the rail for its menu (another room's: no Leave); Forget room asks first",
        /^Mark as read\|Notifications\|Mute room\|Copy invite\|Forget room$/.test(forgot.menu) &&
          /^Forget webtest2\?/.test(forgot.q) &&
          forgot.rooms === 'webtest' &&
          forgot.saved === 'webtest' &&
          forgot.joined,
        JSON.stringify(forgot)
      );
      await B.run(`setTimeout(() => { $('leave-room').click(); $('confirm-yes').click(); })`);
      await waitFor(B, `return $('app').hidden && $('name').getClientRects().length > 0`);
      const stay = await relaunch(B);
      check(
        'Leave this room: the join screen, and no auto-join for the rest of the session',
        !stay.joined && stay.form && !stay.retry && stay.address === 'webtest' && stay.rooms > 0,
        JSON.stringify(stay)
      );
      // Cancel during a launch's auto-join: the form, nothing retrying, and no auto-join on the next reload
      await B.run('delete sessionStorage.left');
      await B.cdp('Page.enable'); // for the new-document script
      const {
        result: { identifier }
      } = await B.cdp('Page.addScriptToEvaluateOnNewDocument', {
        source: `const W = WebSocket; window.WebSocket = function (url) { window.WebSocket = W; queueMicrotask(() => { // right after boot.js starts the join
      window.cancelled = { joining: $('connect').classList.contains('joining') }; $('connect-cancel').click(); Object.assign(window.cancelled, { retry: !!sessionStorage.retry, focus: document.activeElement.id }); }); return new W(url); }`
      });
      const cancelled = await relaunch(B);
      await B.cdp('Page.removeScriptToEvaluateOnNewDocument', { identifier });
      cancelled.at = await B.run('return window.cancelled');
      const later = await relaunch(B);
      check(
        'Cancel while the last room opens: the join screen (focus on the room field), no retrying, and no auto-join on the next reload',
        cancelled.at?.joining && !cancelled.at.retry && cancelled.at.focus === 'address' && !cancelled.joined && cancelled.form && !later.joined && later.form && !later.retry,
        JSON.stringify({ cancelled, later })
      );
      // the join screen's Your rooms: a row each with the rail's letter icon and an x to forget it; Room before its password
      const recent = await B.run(`saveRooms([...savedRooms(), { address: 'movie-night-3', password: '' }, { address: 'band2', password: 'x' }]);
      const rows = [...$('recent-list').children];
      return { shown: !$('recent').hidden, rows: rows.map((li) => li.querySelector('.avatar').textContent + ':' + li.querySelector('.recent-name').textContent).join(),
        forget: rows.map((li) => li.querySelector('button[aria-label^="Forget"] use')?.getAttribute('href') + ' ' + li.querySelector('button[aria-label^="Forget"]').getAttribute('aria-label')).join(),
        fields: [...$('connect-form').querySelectorAll('input:not([type="file"])')].map((i) => i.id).join() }`);
      await shot(B, 'web-1b-rooms-computer.png');
      if (SHOTS) {
        // what only the desktop app shows: Host, an update ready; then the joining state (status and Cancel)
        await B.run(`document.body.classList.remove('web'); renderUpdate({ current: '0.3.0', state: 'ready', next: '0.3.1' })`);
        await shot(B, 'web-1d-join-desktop-computer.png');
        await B.run(`$('connect').classList.add('joining'); showConnectError('Connecting…')`);
        await shot(B, 'web-1e-joining-computer.png');
        await B.run(
          `$('connect').classList.remove('joining'); showConnectError(''); document.body.classList.add('web'); renderUpdate({ current: document.querySelector('meta[name="version"]')?.content ?? 'dev' })`
        );
      }
      await B.cdp('Emulation.setDeviceMetricsOverride', { width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
      await sleep(300);
      recent.phone = await B.run(`return { overflow: document.documentElement.scrollWidth, row: Math.round($('recent-list').querySelector('.recent-go').getBoundingClientRect().height) }`);
      await shot(B, 'web-1c-rooms-phone.png');
      await B.cdp('Emulation.setDeviceMetricsOverride', { width: 1280, height: 800, deviceScaleFactor: 1, mobile: false });
      recent.forgot = await B.run(`$('address').value = 'band2'; $('password').value = 'x'; $('recent-list').querySelector('[aria-label="Forget band2"]').click();
      return { rooms: savedRooms().map((r) => r.address).join(), password: $('password').value, rows: $('recent-list').children.length }`);
      check(
        "join screen: Your rooms as rows with the rail's icon and an x (forgets it and its password); Room before Room password; fits a phone with 44 px rows",
        recent.shown &&
          recent.rows === 'W:webtest,MN3:movie-night-3,B2:band2' &&
          recent.forget === '#i-x Forget webtest,#i-x Forget movie-night-3,#i-x Forget band2' &&
          recent.fields === 'name,address,password' &&
          recent.phone.overflow <= 390 &&
          recent.phone.row >= 44 &&
          recent.forgot.rooms === 'webtest,movie-night-3' &&
          recent.forgot.password === '' &&
          recent.forgot.rows === 2,
        JSON.stringify(recent)
      );
    } // late
    if (mine('signin')) {
      check.quiet = false;
      if (!has('late')) {
        await A.run(`saveRoom('webtest2', 'pw2')`);
        await B.run(`saveRoom('movie-night-3', '')`);
      } // the rooms the late group leaves saved

      // the one-time sign-in hint (account.js signinHint): a returning guest (a name saved before the page loaded) gets a
      // corner card after the launch's auto-join, focus left alone; Not now ends it for good; a fresh profile never sees it
      const hintBack = async (T, pre) => {
        await T.run(`${pre}; location.reload()`);
        await sleep(1500);
        return waitFor(T, `return document.readyState === 'complete' && !$('app').hidden && state.me && true`, 20000);
      };
      const hintOf = (T) =>
        T.run(`const h = $('signin-hint'), r = h.getBoundingClientRect(), tabs = document.querySelector('.tabs')?.getBoundingClientRect();
      return { shown: !h.hidden && r.height > 0, label: h.getAttribute('aria-label'), focus: h.contains(document.activeElement), modal: !!document.querySelector('dialog[open]'),
        inside: r.left >= 0 && r.right <= innerWidth && r.bottom <= innerHeight, aboveTabs: !tabs?.height || r.bottom <= tabs.top + 1, tall: Math.min(...[...h.querySelectorAll('button')].map((b) => b.getBoundingClientRect().height)) }`);
      for (const [T, size] of [
        [B, 'computer'],
        [A, 'phone']
      ]) {
        await hintBack(T, `delete localStorage.signinHinted; delete sessionStorage.left`); // B left its room above (no auto-join this session)
        await waitFor(T, `return !$('signin-hint').hidden`, 5000); // the card comes just after the join (flaked read at once, on a busy machine and before sharding)
        const h = await hintOf(T);
        check(
          `sign-in hint (${size}): a returning guest gets the card after joining, labelled, not modal, focus left alone, on screen${size === 'phone' ? ' above the tabs, 44 px buttons' : ''}`,
          h.shown && h.label && !h.focus && !h.modal && h.inside && (size === 'computer' || (h.aboveTabs && h.tall >= 44)),
          JSON.stringify(h)
        );
        await shot(T, `web-14k-signin-hint-${size}.png`);
      }
      await A.run(`$('signin-hint-no').click()`);
      await hintBack(A, '');
      const hintGone = await A.run(`return { flag: localStorage.signinHinted, shown: !$('signin-hint').hidden }`);
      check('sign-in hint: Not now hides it for good (after a reload too)', hintGone.flag === '1' && !hintGone.shown, JSON.stringify(hintGone));
      // your own message after a reload (a new member id): still yours to edit (the welcome's mine, by the install's ownerKey)
      const typo = await A.run(`$('chat-input').value = 'tpyo before reload'; $('chat-form').requestSubmit();
      const find = () => state.history[state.channel]?.find((m) => m.text === 'tpyo before reload');
      for (let i = 0; i < 30 && !find(); i++) await new Promise((r) => setTimeout(r, 100));
      return { me: state.me, id: find()?.id, channel: state.channel }`);
      await hintBack(A, '');
      const fixed = await A.run(`const c = ${JSON.stringify(typo.channel)}, id = ${Number(typo.id)}, now = () => state.history[c]?.find((m) => m.id === id);
      if (state.channel !== c) openChannel(c);
      await new Promise((r) => setTimeout(r, 300));
      const li = document.querySelector('#messages li[data-id="' + id + '"]'); li?.dispatchEvent(new PointerEvent('pointerenter'));
      const edit = li?.querySelector('.msg-tools [aria-label="Edit"]'), r = { me: state.me, mine: !!state.mine?.has(id), edit: !!edit };
      edit?.click(); const box = li?.querySelector('.edit-box');
      if (box) { box.value = 'typo fixed after reload'; box.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter' })); }
      for (let i = 0; i < 30 && now()?.text !== 'typo fixed after reload'; i++) await new Promise((res) => setTimeout(res, 100));
      return { ...r, text: now()?.text, edited: !!now()?.edited }`);
      check(
        'after a reload (a new member id) your own earlier message still offers Edit, and the edit goes through',
        typo.id && fixed.me !== typo.me && fixed.mine && fixed.edit && fixed.text === 'typo fixed after reload' && fixed.edited,
        JSON.stringify({ typo, fixed })
      );
      const hintGo = await B.run(
        `$('signin-hint-go').click(); const r = { open: $('account-dialog').open, flag: localStorage.signinHinted, shown: !$('signin-hint').hidden }; $('account-dialog').close(); return r`
      );
      check('sign-in hint: Sign in opens the account dialog and ends the hint', hintGo.open && hintGo.flag === '1' && !hintGo.shown, JSON.stringify(hintGo));
      // a fresh profile (no name when the page loaded): the join screen's link is enough
      const bWas = await B.run(`return { name: localStorage.name, room: localStorage.address }`);
      await B.run(`sessionStorage.left = 1; delete localStorage.signinHinted; delete localStorage.name; location.reload()`);
      await sleep(2000);
      await waitFor(B, `return document.readyState === 'complete' && !$('connect').classList.contains('joining') && true`, 15000);
      await B.run(
        `$('name').value = ${JSON.stringify(bWas.name)}; $('address').value = ${JSON.stringify(bWas.room)}; $('password').value = savedRooms().find((r) => r.address === ${JSON.stringify(bWas.room)})?.password ?? 'pw'; $('connect-form').requestSubmit()`
      );
      await waitFor(B, `return !$('app').hidden && state.me && true`, 15000);
      const fresh = await B.run(`const r = { shown: !$('signin-hint').hidden, name: localStorage.name }; localStorage.signinHinted = '1'; return r`);
      check('sign-in hint: never on a fresh profile (no saved name at launch)', !fresh.shown, JSON.stringify(fresh));
      // the sign-in surfaces, both tabs guests here (SHOTS: web-14a–h; a computer, then a phone): the form with Continue with
      // Discord first (the fake Discord is on), its fields and links, focus on the username; then each state
      for (const [T, size, [inS, upS, codeS, waitS]] of [
        [B, 'computer', ['a', 'c', 'e', 'g']],
        [A, 'phone', ['b', 'd', 'f', 'h']]
      ]) {
        const form = await T.run(`openAccount(); await until(() => acct.discordOn, 5000);
        const d = $('account-dialog'), r = d.getBoundingClientRect(), vis = (id) => !$(id).hidden && $(id).getBoundingClientRect().height > 0;
        const order = [...d.querySelectorAll('#acct-discord, .acct-or, #acct-user, #acct-pass, #acct-go')].map((e) => e.id || e.className);
        return { title: $('account-title').textContent, discord: vis('acct-discord'), label: $('acct-discord').textContent.trim(), or: vis('acct-discord-box'),
          note: getComputedStyle(d.querySelector('.acct-note')).display, focus: document.activeElement?.id, order: order.join(), width: Math.round(r.width), vw: innerWidth,
          go: Math.round($('acct-go').getBoundingClientRect().height), dc: Math.round($('acct-discord').getBoundingClientRect().height), forgot: vis('acct-forgot'), passHint: vis('acct-pass-hint') }`);
        check(
          `account dialog (${size}): one title, Continue with Discord first, then "or", labels over the fields, the full-width primary; focus on the username; Forgot as a link`,
          form.title === 'Sign in to Ping Floyd' &&
            form.discord &&
            form.label === 'Continue with Discord' &&
            form.note === 'none' &&
            form.focus === 'acct-user' &&
            form.order === 'acct-discord,acct-or,acct-user,acct-pass,acct-go' &&
            form.forgot &&
            !form.passHint &&
            form.go >= 44 &&
            form.dc >= 44 &&
            (size === 'phone' ? form.width === form.vw : form.width <= 400),
          JSON.stringify(form)
        );
        await shot(T, `web-14${inS}-signin-${size}.png`);
        const up = await T.run(
          `$('acct-switch').click(); return { title: $('account-title').textContent, hint: $('acct-pass-hint').textContent, user: !$('acct-user-hint').hidden, link: $('acct-switch').textContent, focus: document.activeElement?.id }`
        );
        check(
          `account dialog (${size}): Create an account switches the title, shows the rules under the fields, and "Sign in" to go back`,
          up.title === 'Create your account' && /At least 10 characters/.test(up.hint) && up.user && up.link === 'Sign in' && up.focus === 'acct-user',
          JSON.stringify(up)
        );
        await shot(T, `web-14${upS}-signup-${size}.png`);
        await T.run(`showRecovery('K7QF-M2XP-9HTR-WD4N-3BCE')`);
        const code = await T.run(
          `return { title: $('account-title').textContent, mono: /mono/i.test(getComputedStyle($('acct-recovery')).fontFamily), warn: !!document.querySelector('.acct-warn'), focus: document.activeElement?.id }`
        );
        check(
          `account dialog (${size}): the recovery code in a monospace block with its warning, Copy and I saved it (focused)`,
          code.title === 'Your recovery code' && code.mono && code.warn && code.focus === 'acct-saved',
          JSON.stringify(code)
        );
        await shot(T, `web-14${codeS}-recovery-${size}.png`);
        await T.run(`$('acct-code-view').hidden = true; $('acct-recovery').textContent = ''; acct.flow = 'shot-only'; paintAccount()`); // the wait, as desktop shows it (no polling here)
        const wait = await T.run(`return { title: $('account-title').textContent, card: !$('acct-wait').hidden && $('acct-form').hidden, spin: !!$('acct-wait').querySelector('.spinner') }`);
        check(`account dialog (${size}): waiting for the browser is a calm card with a spinner and Cancel`, wait.title === 'Continue in your browser' && wait.card && wait.spin, JSON.stringify(wait));
        await shot(T, `web-14${waitS}-discord-wait-${size}.png`);
        await T.run(`$('acct-wait-cancel').click(); acct.mode = 'in'; paintAccount(); $('account-dialog').close()`);
      }
      // optional accounts (account.js, server/accounts.ts), the two tabs as two devices: A signs up from User settings (a
      // recovery code shown once), changes its name color and saves a room; B, a guest with rooms of its own, signs in from
      // the join screen and gets them (its own rooms kept); signed out again, B stays as it was and joins as a guest
      const up = await A.run(`const guest = !localStorage.account; $('me-settings').click(); $('us-sync').click();
      $('acct-switch').click(); $('acct-user').value = 'ann-acct'; $('acct-pass').value = 'ann password 1'; $('acct-form').requestSubmit();
      await until(() => !$('acct-code-view').hidden, 10000);
      const r = { guest, code: $('acct-recovery').textContent, token: /^[\\w-]{43}$/.test(localStorage.account ?? ''),
        keys: Object.keys(localStorage).filter((k) => /account/i.test(k)).sort().join() };
      $('acct-saved').click(); r.after = $('acct-recovery').textContent; r.status = $('us-sync-status').textContent;
      $('account-dialog').close();
      openProfile(); document.querySelector('input[name="name-color"][value="teal"]').click(); $('profile-dialog').close();
      saveRoom('synced-room', 'pw9!'); localStorage['adminKey:wss://e2e.test/room/vault'] = 'e2e-admin-key-1';
      localStorage.scenes = JSON.stringify([{ id: crypto.randomUUID(), name: 'Ann gig', at: 1, inputs: [{ id: '', gain: 1 }] }]);
      localStorage.presetsGone = '["00000000-0000-4000-8000-000000000001"]'; return r`); // deleted on A: B's copy mustn't come back
      check(
        'account: sign up from User settings (a guest until then), the recovery code shown once, only the token, the sync key and sync stamps kept',
        up.guest &&
          /^([A-HJ-NP-Z2-9]{4}-){4}[A-HJ-NP-Z2-9]{4}$/.test(up.code) &&
          up.token &&
          up.keys === 'account,accountKey,accountKsalt,accountSync' &&
          up.after === '' &&
          /ann-acct/.test(up.status),
        JSON.stringify(up)
      );
      const pushed = await waitFor(
        A,
        `const s = JSON.parse(localStorage.accountSync); return s.profile?.[1] === syncHash(localStorage.profile) && s.rooms?.[1] === syncHash(localStorage.rooms) && s.scenes?.[1] === syncHash(localStorage.scenes) && s['adminKey:wss://e2e.test/room/vault'] && !Object.values(s).some((x) => x[2]) && s`,
        15000
      );
      check('account: a change goes up by itself (stamped, then sent)', !!pushed, JSON.stringify(pushed && Object.keys(pushed)));
      // what the server holds: the room passwords, admin keys and jam key only as ciphertext. The password has a "!" so it
      // can't turn up inside base64url ciphertext by chance ("pw9" did, in 2 CI runs: #397)
      const held = await (await fetch(`${SITE}/account/settings`, { method: 'POST', body: JSON.stringify({ token: await A.run('return localStorage.account'), enc: 'v1' }) })).json();
      const heldText = JSON.stringify(held.settings ?? {});
      check(
        'account: the server holds the rooms, admin keys and jam key encrypted (no room password or key in plain text)',
        ['rooms', 'ownerKey', 'adminKey:wss://e2e.test/room/vault'].every((k) => /^\{"enc":"v1","iv":"[\w-]{16}","ct":"[\w-]+"\}$/.test(held.settings?.[k]?.v ?? '')) &&
          !/pw9!|e2e-admin-key-1|synced-room/.test(heldText) &&
          !heldText.includes(await A.run('return localStorage.ownerKey')) &&
          /teal/.test(heldText),
        heldText.slice(0, 400)
      );
      const guestB = await B.run(`return { rooms: savedRooms().map((r) => r.address).join(), color: myProfile().color ?? '', link: $('account-open').textContent, key: localStorage.ownerKey }`);
      // B's own scenes: one the account lacks (kept, united after A's) and one A deleted (gone)
      await B.run(
        `localStorage.scenes = JSON.stringify([{ id: '00000000-0000-4000-8000-000000000001', name: 'Deleted', inputs: [{ id: '' }] }, { id: '00000000-0000-4000-8000-000000000002', name: 'Bob mix', inputs: [{ id: '' }] }])`
      );
      // the join card's Sign in with a username: the dialog's sign-in form, focus on the username
      const byUser = await B.run(`$('who-user').click(); return { open: $('account-dialog').open, title: $('account-title').textContent, focus: document.activeElement.id }`);
      check(
        'join card: Sign in with a username opens the sign-in form, focus on the username',
        byUser.open && byUser.title === 'Sign in to Ping Floyd' && byUser.focus === 'acct-user',
        JSON.stringify(byUser)
      );
      await B.run(`$('acct-user').value = 'ann-acct'; $('acct-pass').value = 'ann password 1'; $('acct-form').requestSubmit()`);
      // B has rooms the account hasn't: asked before they go up (yes here)
      const addAsk = await waitFor(B, `return $('confirm-dialog').open && $('confirm-text').textContent`);
      await B.run(`$('confirm-yes').click()`);
      const synced = await waitFor(
        B,
        `if (!localStorage.account || myProfile().color !== 'teal' || document.readyState !== 'complete' || !/ann-acct/.test($('account-open').textContent)) return null; // after its reload
      return { rooms: savedRooms().map((r) => r.address).join(), name: localStorage.name, link: $('account-open').textContent, key: localStorage.ownerKey, old: localStorage.ownerKeysOld, scenes: savedScenes().map((s) => s.name).join(), pw: savedRooms().find((r) => r.address === 'synced-room')?.password, admin: localStorage['adminKey:wss://e2e.test/room/vault'] }`,
        20000
      );
      check("account: the other device opens the encrypted secrets: the room's password and the admin key", synced?.pw === 'pw9!' && synced?.admin === 'e2e-admin-key-1', JSON.stringify(synced));
      check("account: scenes are united on sign-in (the account's first, then this device's), minus the ones deleted elsewhere", synced?.scenes === 'Ann gig,Bob mix', JSON.stringify(synced));
      const keyA = await A.run('return localStorage.ownerKey');
      check(
        "account: signing in on another device asks before adding its rooms, then brings the name color, the name and the rooms (its own kept), the account's jam key (its own kept as an older one), the link says who",
        /^Add this device's rooms and admin keys to this account\?/.test(addAsk) &&
          synced?.key === keyA &&
          JSON.parse(synced?.old ?? '[]')[0] === guestB.key &&
          /movie-night-3/.test(guestB.rooms) &&
          guestB.color !== 'teal' &&
          /optional/.test(guestB.link) &&
          synced &&
          /synced-room/.test(synced.rooms) &&
          /webtest2/.test(synced.rooms) &&
          /movie-night-3/.test(synced.rooms) &&
          synced.name === (await A.run('return localStorage.name')) &&
          /ann-acct/.test(synced.link),
        JSON.stringify({ addAsk, guestB, synced })
      );
      // signed in, the join card says who you are: your picture and name, Signed in as … · Manage and Sign out; no Discord
      // choice (SHOTS: the card itself, shown over the room for the picture, at both sizes)
      await waitFor(B, `return !$('app').hidden && state.me && true`, 15000); // back in its room after the sign-in's reload
      const signedCard = await B.run(`${vis} $('app').hidden = true; $('connect').hidden = false;
      return { who: vis('who'), pick: $('connect').classList.contains('pick'), name: $('name').value, pic: vis('pic-btn'), line: $('account-open').textContent, out: vis('who-out'), room: vis('address') }`);
      check(
        'signed in: the join card shows your picture and name, "Signed in as" the account with Manage and Sign out, the room fields; no Discord choice',
        !signedCard.who && !signedCard.pick && signedCard.name && signedCard.pic && /^Signed in as ann-acct · Manage$/.test(signedCard.line) && signedCard.out && signedCard.room,
        JSON.stringify(signedCard)
      );
      await shot(B, 'web-1h-signed-in-computer.png');
      if (SHOTS) {
        await B.cdp('Emulation.setDeviceMetricsOverride', { width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
        await sleep(300);
        await shot(B, 'web-1h-signed-in-phone.png');
        await B.cdp('Emulation.setDeviceMetricsOverride', { width: 1280, height: 800, deviceScaleFactor: 1, mobile: false });
        await sleep(300);
      }
      await B.run(`$('connect').hidden = true; $('app').hidden = false`);
      const devices = await B.run(`openAccount(); await until(() => $('acct-devices').children.length >= 2, 5000);
      const r = { rows: [...$('acct-devices').children].map((li) => li.textContent).join(' | '), signedIn: !$('acct-in').hidden };
      $('acct-signout').click(); await until(() => $('confirm-dialog').open, 5000);
      r.ask = $('confirm-text').textContent; return r`);
      await afterReload(B, `$('confirm-dialog').querySelector('button[value="cancel"]').click()`, 'return true'); // keep them; then the join screen (#674)
      await sleep(2000); // long enough for a launch's auto-join to show
      const startB = await B.run(`const r = { app: $('app').hidden, connect: !$('connect').hidden, joining: $('connect').classList.contains('joining'), ws: !!state.ws, me: state.me ?? null };
      document.querySelectorAll('dialog[open]').forEach((d) => d.close()); r.closed = $('app').hidden && !$('connect').hidden && !state.ws; return r`);
      check(
        'Sign out goes back to the join screen: the room hidden, nothing auto-joins, and closing every dialog leaves no way in without joining',
        startB.app && startB.connect && !startB.joining && !startB.ws && !startB.me && startB.closed,
        JSON.stringify(startB)
      );
      Object.assign(
        devices,
        await B.run(
          `openAccount(); const r = { out: !localStorage.account && !localStorage.accountSync, kept: myProfile().color, rooms: savedRooms().length, form: !$('acct-form').hidden }; $('account-dialog').close(); return r`
        )
      );
      check(
        "account: the devices list (this one and the other), Sign out asks about the rooms and keys, and No keeps this device's settings",
        devices.ask?.startsWith('Also remove your rooms, admin keys and jam key from this device?') &&
          devices.rooms > 0 &&
          devices.signedIn &&
          /This device/.test(devices.rows) &&
          /Last used/.test(devices.rows) &&
          devices.out &&
          devices.kept === 'teal' &&
          devices.form,
        JSON.stringify(devices)
      );
      // a sign-in whose settings call fails leaves the device signed out (signed in with no stamps, the next launch would
      // push every local value over the account's)
      const half = await B.run(`const f = window.fetch; window.fetch = (u, o) => (String(u).endsWith('/account/settings') ? Promise.reject(new TypeError('offline')) : f(u, o));
      try {
        openAccount(); $('acct-user').value = 'ann-acct'; $('acct-pass').value = 'ann password 1'; $('acct-form').requestSubmit();
        await until(() => $('acct-error').textContent, 10000);
      } finally { window.fetch = f; }
      const r = { error: $('acct-error').textContent, account: !!localStorage.account, key: !!localStorage.accountKey, form: !$('acct-form').hidden, rooms: savedRooms().length };
      $('account-dialog').close(); return r`);
      check(
        'account: a sign-in whose settings never come down leaves the device signed out, saying to sign in again',
        /sign in again/.test(half.error) && !half.account && !half.key && half.form && half.rooms > 0,
        JSON.stringify(half)
      );
      // as bob, its own name: the account's (ann) is A's, and names are unique in a room
      const guestJoin =
        await B.run(`const s = WebSocket.prototype.send; WebSocket.prototype.send = function (d) { if (String(d).includes('"t":"join"')) window.lastJoin = JSON.parse(d); return s.call(this, d); };
      const me0 = state.me; $('name').value = 'bob'; $('password').value = 'pw'; connect('webtest'); await until(() => window.lastJoin && state.me && state.me !== me0 && !$('app').hidden, 10000);
      return { joined: !$('app').hidden, account: 'account' in (window.lastJoin ?? {}), name: window.lastJoin?.name, old: window.lastJoin?.ownerKeysOld }`);
      check(
        'account: signed out, it joins as a guest, its older jam key in the join (what it made stays its own)',
        guestJoin.joined && !guestJoin.account && !!guestJoin.name && guestJoin.old?.[0] === guestB.key,
        JSON.stringify(guestJoin)
      );
      // A signs out and says yes: its rooms, admin keys and jam key leave this device; the rest stays
      const aKeys = await A.run(`return Object.fromEntries(Object.entries(localStorage).filter(([k]) => k.startsWith('adminKey:')).sort())`); // sorted: localStorage's order isn't stable
      await A.run(`openAccount(); $('acct-signout').click(); await until(() => $('confirm-dialog').open, 5000)`);
      await afterReload(A, `$('confirm-yes').click()`, 'return true');
      const outA = await A.run(
        `return { account: !!localStorage.account, rooms: localStorage.rooms ?? null, owner: localStorage.ownerKey ?? null, admin: Object.keys(localStorage).filter((k) => k.startsWith('adminKey:')).length, color: myProfile().color }`
      );
      check(
        'account: Sign out, yes: rooms, admin keys and the jam key go from this device, its profile stays',
        !outA.account && outA.rooms === null && outA.owner === null && outA.admin === 0 && outA.color === 'teal',
        JSON.stringify(outA)
      );
      // Sign in with Discord on the web (the fake Discord approves at once): A, a guest, goes to its authorize page and back to
      // /auth/discord, then /?discord=1 (the proof in a cookie), and ends signed in as a new account, Discord-only: no sync key, so its rooms
      // stay on this tab until a passphrase is typed (then they go up encrypted)
      const nelly = { ...dc.user }; // the fake Discord's user for A
      await A.run(`Object.assign(localStorage, ${JSON.stringify(aKeys)}); saveRoom('kept-here', 'pw-local')`); // a guest who is admin of rooms, only on this device
      // no room filled in: the dialog is what's checked here (with one, it would land in the room: the private group, #692)
      await A.run(`$('address').value = ''; openAccount(); await until(() => !$('acct-discord-box').hidden, 5000); $('acct-discord').click()`);
      const dIn = await waitFor(
        A,
        `return document.readyState === 'complete' && localStorage.account && $('account-dialog').open && acct.info
      && { user: sessionStorage.accountUser, url: location.search, key: !!localStorage.accountKey, title: $('account-title').textContent, phrase: !$('acct-phrase-form').hidden,
        dc: $('acct-dc-status').textContent, link: $('acct-link').textContent, unlink: $('acct-link').disabled, setPass: $('acct-pass-title').textContent, cur: $('acct-cur-row').hidden }`,
        20000
      );
      check(
        "Discord: a guest's Continue with Discord goes through Discord and back, signed in as a new account (no ?discord left in the address)",
        dIn?.user === 'nelly.nel' && dIn.url === '' && dIn.title === 'Account' && dc.asked.includes('GET /oauth2/authorize') && dc.asked.includes('POST /api/oauth2/token'),
        JSON.stringify({ dIn, asked: dc.asked })
      );
      check(
        'Discord-only account: Linked (Unlink off until a password), Set a password without a current one, and the passphrase offered (no sync key here)',
        dIn && !dIn.key && dIn.phrase && /^Linked/.test(dIn.dc) && dIn.link === 'Unlink' && dIn.unlink && dIn.setPass === 'Set a password' && dIn.cur,
        JSON.stringify(dIn)
      );
      const keysOf = (T) => T.run(`return Object.fromEntries(Object.entries(localStorage).filter(([k]) => k.startsWith('adminKey:')).sort())`);
      check(
        "Discord: the guest's admin keys and rooms stay on the device after signing in",
        JSON.stringify(await keysOf(A)) === JSON.stringify(aKeys) && Object.keys(aKeys).length > 0 && (await A.run(`return savedRooms().some((r) => r.address === 'kept-here')`)),
        JSON.stringify(aKeys)
      );
      // signing out of a Discord-only account without a passphrase: nothing of this is in the account, so nothing is removed
      await afterReload(A, `$('acct-signout').click()`, 'return true'); // nothing held: no question, straight to the join screen
      const keptOut = { keys: await keysOf(A), account: await A.run('return !!localStorage.account'), room: await A.run(`return savedRooms().some((r) => r.address === 'kept-here')`) };
      check(
        'Sign out (Discord-only, no passphrase): admin keys and rooms only on this device stay',
        !keptOut.account && keptOut.room && JSON.stringify(keptOut.keys) === JSON.stringify(aKeys),
        JSON.stringify(keptOut)
      );
      // an open server: the join card's quiet Sign in link, then the dialog's Continue with Discord (#694)
      const quietLink = await A.run(`return { who: !$('who').hidden, link: !$('acct-line').hidden && $('account-open').textContent }`);
      await A.run(`$('address').value = ''; $('account-open').click(); await until(() => !$('acct-discord-box').hidden, 5000); $('acct-discord').click()`);
      await waitFor(A, `return document.readyState === 'complete' && localStorage.account && acct.info && true`, 20000);
      check(
        "join card, an open server: a remembered guest's quiet Sign in link signs in through Discord",
        !quietLink.who && /^Sign in/.test(quietLink.link || '') && (await A.run('return !!localStorage.account')),
        JSON.stringify(quietLink)
      );
      check(
        'Discord: signing in again finds the same account, keys still here',
        (await A.run('return sessionStorage.accountUser')) === 'nelly.nel' && JSON.stringify(await keysOf(A)) === JSON.stringify(aKeys)
      );
      const aTok = await A.run('return localStorage.account');
      const doc = async () => (await (await fetch(`${SITE}/account/settings`, { method: 'POST', body: JSON.stringify({ token: aTok, enc: 'v1' }) })).json()).settings ?? {};
      await waitFor(A, `const s = JSON.parse(localStorage.accountSync ?? '{}'); return s.name && !Object.values(s).some((x) => x[2])`, 15000);
      await sleep(4000); // a scan and a send: rooms would have gone by now
      const heldBefore = await doc();
      check(
        'Discord-only, no passphrase: the settings sync, the rooms and keys stay on the device',
        !!heldBefore.name && !heldBefore.rooms && !Object.keys(heldBefore).some((k) => k.startsWith('adminKey:')),
        JSON.stringify(Object.keys(heldBefore))
      );
      await A.run(`$('acct-phrase').value = 'a long passphrase'; $('acct-phrase-form').requestSubmit()`);
      await waitFor(A, `return localStorage.accountKey && $('acct-phrase-form').hidden`, 15000);
      const heldAfter = (await waitFor(A, `const s = JSON.parse(localStorage.accountSync ?? '{}'); return s.rooms && !s.rooms[2] && true`, 15000)) && (await doc());
      check(
        'Protect saved room passwords: the passphrase makes the key, and the rooms go up encrypted',
        /^\{"enc":"v1"/.test(heldAfter?.rooms?.v ?? '') && !JSON.stringify(heldAfter).includes('pw-local'),
        JSON.stringify(heldAfter?.rooms)
      );
      // User settings → Account on the phone (SHOTS web-14j): back in a room first
      await A.run(`$('account-dialog').close(); $('password').value = 'pw'; connect('webtest')`);
      await waitFor(A, `return !$('app').hidden && state.me`, 15000);
      // #675: the Discord sign-in (back from Discord: a new page) says so once the room's welcome arrives, and only once
      const dcToast = await A.run(
        `return { toast: $('acct-toast').matches(':popover-open') && $('acct-toast').textContent, mark: !$('me-discord').hidden, kept: sessionStorage.discordToast ?? null }`
      );
      await shot(A, 'web-14m-discord-signed-in-toast-phone.png');
      check(
        'Discord sign-in: back from Discord (a new page), a toast at the welcome says "Signed in with Discord as" the account, the Discord mark by your name; shown once',
        dcToast.toast === 'Signed in with Discord as nelly.nel' && dcToast.mark && dcToast.kept === null,
        JSON.stringify(dcToast)
      );
      const usA = await A.run(`$('me-settings').click(); $('us-sync').scrollIntoView({ block: 'center' }); return $('us-sync-status').textContent + ' | ' + $('us-sync').textContent`);
      check('User settings → Account says who is signed in, with Manage', /Signed in as nelly\.nel/.test(usA) && /Manage$/.test(usA), usA);
      check('a guest admin who signed in with Discord is still admin in the room', await A.run('return amAdmin()'));
      await A.run(`$('us-sync').click(); await until(() => acct.info, 5000);`); // Manage: the account dialog
      await shot(A, 'web-14j-user-settings-account-phone.png');
      await A.run(`$('account-dialog').close()`);

      // Link and Unlink from the account dialog: B signs up (a password), links a Discord account another account has
      // (refused), then its own, then unlinks
      await B.run(`openAccount(); $('acct-switch').click(); $('acct-user').value = 'bob-acct'; $('acct-pass').value = 'bob password 1'; $('acct-form').requestSubmit();
      await until(() => !$('acct-code-view').hidden, 10000); $('acct-saved').click()`);
      await waitFor(B, `return document.readyState === 'complete' && localStorage.account && acct.info && !$('acct-discord-row').hidden`, 20000);
      const linkB = async () => {
        await B.run(`if (!$('account-dialog').open) openAccount(); await until(() => acct.info, 5000); $('acct-link').click()`);
        return waitFor(
          B,
          // the dialog stays open, unless B was on the join screen with its room filled in: then it closes and B joins (#692)
          `return document.readyState === 'complete' && !acct.flow && acct.info && (acct.linkedAs || $('acct-dc-error').textContent)
        && { status: $('acct-dc-status').textContent, error: $('acct-dc-error').textContent, link: $('acct-link').textContent, url: location.search, discord: acct.info.discord }`,
          20000
        );
      };
      const taken = await linkB(); // the fake Discord's user is still A's
      check(
        'Link Discord: refused when another account has that Discord user',
        taken?.error === 'That Discord account is already linked to another Ping Floyd account.' && taken.link === 'Link Discord' && !taken.discord,
        JSON.stringify(taken)
      );
      dc.user = { id: '424242424242424242', username: 'Bobby' };
      const linkedB = await linkB();
      check(
        'Link Discord: linked, its Discord name shown once, Unlink offered',
        linkedB?.status === 'Linked as Bobby' && linkedB.link === 'Unlink' && linkedB.discord && linkedB.url === '',
        JSON.stringify(linkedB)
      );
      // #675: back from Discord, B rejoins its room: the welcome says the link worked, once
      const linkToast = await B.run(`await until(() => $('acct-toast').textContent, 5000); return { text: $('acct-toast').textContent, kept: sessionStorage.discordToast ?? null }`);
      check('Link Discord: "Discord linked: Bobby" at the welcome, once', linkToast.text === 'Discord linked: Bobby' && linkToast.kept === null, JSON.stringify(linkToast));
      const unlinked = await B.run(`$('acct-link').click(); await until(() => $('confirm-dialog').open, 5000); $('confirm-yes').click();
      await until(() => !acct.info.discord, 5000); return { status: $('acct-dc-status').textContent, link: $('acct-link').textContent }`);
      check('Unlink Discord (it has a password): Not linked, Link Discord again', /^Not linked/.test(unlinked.status) && unlinked.link === 'Link Discord', JSON.stringify(unlinked));
      // User settings → Account at a computer's size (SHOTS web-14i)
      await B.run(`$('account-dialog').close(); $('password').value = 'pw'; if ($('app').hidden) connect('webtest')`);
      await waitFor(B, `return !$('app').hidden && state.me`, 15000);
      const linkShown = await B.run(`sessionStorage.discordToast = '["Discord linked: ","Bobby"]'; signedToast(); await wait(300);
      return { toast: $('acct-toast').matches(':popover-open') && $('acct-toast').textContent, mark: !$('me-discord').hidden && $('me-discord').getBoundingClientRect().left > $('me-name').getBoundingClientRect().left }`);
      await shot(B, 'web-14n-discord-linked-toast-computer.png');
      check("the toast over the room at a computer's size, the Discord mark beside your name", linkShown.toast === 'Discord linked: Bobby' && linkShown.mark, JSON.stringify(linkShown));
      await B.run(`$('acct-toast').hidePopover(); $('me-discord').hidden = true`);
      await B.run(`$('me-settings').click(); $('us-sync').scrollIntoView({ block: 'center' })`);
      await B.run(`$('us-sync').click(); await until(() => acct.info, 5000);`);
      await shot(B, 'web-14i-user-settings-account-computer.png');
      await B.run(`$('account-dialog').close()`);
      const bKey = 'adminKey:wss://e2e.test/room/b-room';
      await B.run(`localStorage['${bKey}'] = 'b-admin-key-1'`);
      await waitFor(B, `return document.readyState === 'complete' && JSON.parse(localStorage.accountSync ?? '{}')['${bKey}'] && !JSON.parse(localStorage.accountSync)['${bKey}'][2] && true`, 15000);
      const ask = await B.run(`openAccount(); $('acct-signout').click(); await until(() => $('confirm-dialog').open, 5000); return $('confirm-text').textContent`);
      await afterReload(B, `$('confirm-yes').click()`, 'return true');
      const removed = { ask, ...(await B.run(`return { key: localStorage['${bKey}'] ?? null, account: !!localStorage.account }`)) };
      check(
        'Sign out, Remove them (password account): an admin key the account holds goes from the device',
        !removed.account && removed.key === null && /^Also remove/.test(removed.ask),
        JSON.stringify(removed)
      );
      await afterReload(
        B,
        `openAccount(); acct.mode = 'in'; paintAccount(); $('acct-user').value = 'bob-acct'; $('acct-pass').value = 'bob password 1'; $('acct-form').requestSubmit()`,
        `return localStorage.account && localStorage['${bKey}'] === 'b-admin-key-1' && true`
      ); // the key back changes a setting: the page reloads
      check('… and signing in again brings it back', (await B.run(`return localStorage['${bKey}']`)) === 'b-admin-key-1');
      // a fresh device: B signs out (Remove them), signs in with A's Discord, has none of A's keys until the passphrase
      await B.run(`$('account-dialog').close(); openAccount(); $('acct-signout').click(); await until(() => $('confirm-dialog').open, 5000)`);
      await afterReload(B, `$('confirm-yes').click()`, 'return true');
      const aWeb = Object.keys(aKeys).find((k) => k.endsWith('/room/webtest')) ?? Object.keys(aKeys)[0];
      await B.run(`delete localStorage['${aWeb}']`); // as on a device that never had it
      dc.user = nelly;
      await B.run(`$('address').value = ''; openAccount(); await until(() => !$('acct-discord-box').hidden, 5000); $('acct-discord').click()`);
      await waitFor(B, `return document.readyState === 'complete' && localStorage.account && acct.info && !$('acct-phrase-form').hidden && true`, 20000);
      const before2 = await B.run(
        `return { user: sessionStorage.accountUser, key: localStorage['${aWeb}'] ?? null, info: acct.info, form: !$('acct-phrase-form').hidden, open: $('account-dialog').open }`
      );
      check("a second device signed in with Discord: none of the account's secrets until the passphrase", before2.user === 'nelly.nel' && before2.key === null, JSON.stringify(before2));
      await afterReload(B, `$('acct-phrase').value = 'a long passphrase'; $('acct-phrase-form').requestSubmit()`, `return localStorage['${aWeb}'] && true`); // the key it brings: a reload
      const brought = await B.run(
        `return { key: localStorage['${aWeb}'] === ${JSON.stringify(aKeys[aWeb] ?? null)}, error: $('acct-phrase-error').textContent, form: !$('acct-phrase-form').hidden, info: acct.info, synced: !!localStorage.accountKey, inError: $('acct-in-error').textContent }`
      );
      check('… the passphrase brings the admin key from the first device', brought.key, `${aWeb} ${JSON.stringify(brought)}`);
    } // signin
    if (mine('whatsnew')) {
      quiet = false;
      // What's new's wiring (its decisions: renderer/whats-new.ts, test/whats-new.test.js): the test page is a dev build
      // (<meta name="version" content="dev">), so the run sets appVersion back and calls noteVersion with a release, as the
      // deploy's stamp does at load. A phone (A at 390 px), then a computer.
      const notes = JSON.parse(fs.readFileSync(path.join(ROOT, 'renderer', 'whats-new.json'), 'utf8'));
      const [now, prev, old] = notes.map((n) => n.version);
      await waitFor(A, `return !$('app').hidden && state.me && true`, 20000);
      const RUN = (v, last) => `appVersion = null; ${last ? `localStorage.lastVersion = '${last}'` : 'delete localStorage.lastVersion'}; noteVersion('${v}');`;
      const PILL = `${ON} const p = $('whats-new-pill'), r = p.getBoundingClientRect();
      return { shown: !p.hidden, on: !p.hidden && on(p) && p.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2)), text: $('whats-new-open').textContent, x: $('whats-new-x').getAttribute('aria-label'), last: localStorage.lastVersion ?? null, modal: !!document.querySelector('dialog[open]') }`;
      const pill = await A.run(`${RUN(now, old)} ${PILL}`);
      check(
        "what's new: after a version change, a quiet pill (by your name; on a phone under the top bar), no dialog, on screen and on top at 390 px, with a labelled x",
        pill.shown && pill.on && pill.text === `Updated to ${now} · What's new` && pill.x && !pill.modal && pill.last === old,
        JSON.stringify(pill)
      );
      await shot(A, 'web-15a-whats-new-pill-phone.png');
      const opened = await A.run(`$('whats-new-open').click(); for (let i = 0; i < 30 && !$('whats-new').open; i++) await new Promise((r) => setTimeout(r, 100));
      await new Promise((res) => setTimeout(res, 300)); const d = $('whats-new'), r = d.getBoundingClientRect(), lis = [...d.querySelectorAll('li')];
      return { open: d.open, title: $('whats-new-title').textContent, rels: d.querySelectorAll('.whats-new-rel h3').length, items: lis.length, text: lis.every((li) => !li.children.length && li.textContent.trim()),
        inside: r.left >= 0 && r.right <= innerWidth + 1 && r.top >= 0 && r.bottom <= innerHeight + 1, pill: !$('whats-new-pill').hidden, last: localStorage.lastVersion }`);
      check(
        "what's new: the pill opens the notes as text, on screen; the pill is gone and the version stored",
        opened.open && opened.title === "What's new" && opened.rels > 0 && opened.items > 0 && opened.text && opened.inside && !opened.pill && opened.last === now,
        JSON.stringify(opened)
      );
      await shot(A, 'web-15b-whats-new-phone.png');
      await A.run(`$('whats-new').querySelector('.dialog-x').click()`);
      // one message can't stop a room loading (#765): links to pf:toString/1 and pf:constructor/2 (channels looked up by a name
      // someone chose) are drawn after the reload below; they found Object.prototype's and threw in the welcome
      await A.run(
        `send({ t: 'chat', channel: 'general', text: 'see pf:toString/1 and pf:constructor/2' }); await until(() => state.history.general?.some((m) => m.text.startsWith('see pf:toString')), 5000)`
      );
      await afterReload(A, `sessionStorage.removeItem('left'); location.reload()`, `return !$('app').hidden && state.me && true`);
      const proto = await A.run(`[...$('channels').querySelectorAll('.channel')].find((b) => b.textContent.startsWith('general')).click(); await wait(300);
      const li = [...$('messages').querySelectorAll('li[data-id]')].find((x) => x.textContent.includes('# toString ›'));
      return [...(li?.querySelectorAll('button.msg-link') ?? [])].map((b) => b.textContent).join('|')`);
      check(
        'chat: a message linking pf:toString/1 and pf:constructor/2 still loads, with the room, after a reload (#765)',
        proto === '# toString › a message|# constructor › a message',
        JSON.stringify(proto)
      );
      if (SHOTS) {
        // the computer's size
        await A.cdp('Emulation.setDeviceMetricsOverride', { width: 1280, height: 800, deviceScaleFactor: 1, mobile: false });
        await A.run(`${RUN(now, prev)}`);
        await shot(A, 'web-15c-whats-new-pill-computer.png');
        await A.run(`$('whats-new-open').click(); for (let i = 0; i < 30 && !$('whats-new').open; i++) await new Promise((r) => setTimeout(r, 100))`);
        await shot(A, 'web-15d-whats-new-computer.png');
        await A.run(`$('whats-new').close()`);
        await A.cdp('Emulation.setDeviceMetricsOverride', { width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
      }
    } // whatsnew
    if (mine('status')) {
      check.quiet = false;
      await statusChecks(A);
    }
    if (mine('private')) {
      // #692: a private server (its own wrangler dev, ALLOWED_DISCORD the fake Discord's user; another origin, so a clean
      // profile): whichever way Sign in with Discord starts from a refused join, Discord's confirmation lands you in that room
      check.quiet = false;
      if (!(await siteUp(SITE_P))) throw new Error('the private wrangler dev did not come up');
      const nelly = { ...dc.user, discriminator: '0' };
      dc.user = nelly;
      await afterReload(B, `location.href = '${SITE_P}'`, `return !!$('connect-form') && true`);
      await B.run(`localStorage.signinHinted = '1'`);
      // #694: signed out, Sign in with Discord leads: first in tab order, the largest control, the rest folded away
      const PRIV_CARD = `const vis = (id) => !!$(id).getClientRects().length, all = [...$('connect-form').querySelectorAll('button, input')].filter((e) => e.getClientRects().length && !e.disabled),
        area = (e) => e.getBoundingClientRect().width * e.getBoundingClientRect().height;
        return acct.private && { pick: $('connect').classList.contains('pick'), first: all[0]?.id, largest: all.reduce((a, b) => (area(b) > area(a) ? b : a)).id,
          bg: getComputedStyle($('who-discord')).backgroundColor, label: $('who-discord').textContent.trim(), note: $('who').querySelector('.who-note').textContent,
          name: vis('name'), room: vis('address'), other: vis('who-guest') && $('who-guest').textContent }`;
      const lead = await waitFor(B, PRIV_CARD);
      check(
        'a private server, signed out: Sign in with Discord (blurple) leads, first in tab order and the largest; the room fields fold under "Join a room another way"',
        lead?.pick &&
          lead.first === 'who-discord' &&
          lead.largest === 'who-discord' &&
          lead.bg === 'rgb(88, 101, 242)' &&
          lead.label === 'Sign in with Discord' &&
          /invited members/.test(lead.note) &&
          !lead.name &&
          !lead.room &&
          lead.other === 'Join a room another way',
        JSON.stringify(lead)
      );
      for (const theme of ['dark', 'light']) {
        await B.run(`document.documentElement.dataset.theme = document.documentElement.dataset.scheme = '${theme}'`);
        await shot(B, `web-1f-discord-first-computer-${theme}.png`);
      }
      await B.cdp('Emulation.setDeviceMetricsOverride', { width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
      await shot(B, 'web-1f-discord-first-phone-light.png');
      await B.run(`document.documentElement.dataset.theme = 'dark'`);
      await shot(B, 'web-1f-discord-first-phone-dark.png');
      await B.cdp('Emulation.setDeviceMetricsOverride', { width: 1280, height: 800, deviceScaleFactor: 1, mobile: false });
      await B.run('applyTheme()');
      // a Discord user not on the list: the "not on this server's list" card naming them, with Host; nothing stored
      dc.user = { id: '7000000000000001', username: 'stranger', discriminator: '0' };
      await B.run(`$('who-discord').click()`);
      const notListed = await waitFor(
        B,
        `return document.readyState === 'complete' && !$('not-listed').hidden && { text: $('not-listed').textContent.replace(/\\s+/g, ' ').trim(), account: !!localStorage.account, dialog: $('account-dialog').open, host: $('not-listed-host').textContent }`,
        20000
      );
      check(
        'a private server: a Discord user not on the list gets the "not on this server\'s list" card naming them, with Host a room; nothing stored',
        /^You're not on this server's list\. Ask an admin to add stranger, or host your own room\./.test(notListed?.text ?? '') &&
          !notListed.account &&
          !notListed.dialog &&
          /Host a room/.test(notListed.host),
        JSON.stringify(notListed)
      );
      await B.run(`document.body.classList.remove('web')`); // the desktop's Host button, for the picture
      await shot(B, 'web-1o-not-listed-computer.png');
      await B.run(`document.body.classList.add('web')`);
      dc.user = nelly;
      const other = await B.run(`$('who-guest').click(); return { pick: $('connect').classList.contains('pick'), focus: document.activeElement.id, flag: localStorage.guest, lead: !$('who').hidden }`);
      check(
        'a private server: "Join a room another way" unfolds the room fields (remembered), Discord still on top',
        !other.pick && other.focus === 'name' && other.flag === '1' && other.lead,
        JSON.stringify(other)
      );
      const LANDED = `return document.readyState === 'complete' && !$('app').hidden && state.me && { room: state.address, dialog: $('account-dialog').open, account: !!localStorage.account,
        toast: $('acct-toast').matches(':popover-open') && $('acct-toast').textContent, retry: sessionStorage.retry ?? null, left: sessionStorage.left ?? null }`;
      const refused = `return $('connect-error').textContent.startsWith('This server is private') && $('connect-error').textContent`;
      // a guest joins, is refused, and signs in with Discord from the join card (the room still filled in)
      await B.run(`$('name').value = 'bob'; $('address').value = 'devs'; $('password').value = 'pw'; $('connect-form').requestSubmit()`);
      const guestNo = await waitFor(B, refused, 10000);
      await B.run(`$('who-discord').click()`);
      const guestIn = await waitFor(B, LANDED, 20000);
      check(
        'a private server: a guest refused, then Sign in with Discord from the join card, lands in that room (no join card), with the signed-in toast',
        !!guestNo && guestIn?.room === 'devs' && guestIn.account && !guestIn.dialog && guestIn.toast === 'Signed in with Discord as nelly.nel',
        JSON.stringify({ guestNo, guestIn })
      );
      // an account from before #613: Discord linked, no name kept (a sign-in under a non-unique Discord name keeps none), so the
      // join says "Sign in with Discord again"; that button links, keeps the name, and lands in the room
      await afterReload(B, `forgetAccount(); toStart()`, `return !!$('connect-form') && true`);
      dc.user = { ...nelly, discriminator: '1234' };
      await B.run(`$('address').value = ''; $('who-discord').click()`); // no room filled in: signed in, the dialog stays
      await waitFor(B, `return document.readyState === 'complete' && localStorage.account && acct.info && $('account-dialog').open && true`, 20000);
      dc.user = nelly;
      await B.run(`$('account-dialog').close(); $('address').value = 'devs'; $('password').value = 'pw'; $('connect-form').requestSubmit()`);
      const oldNo = await waitFor(B, `return !$('relink').hidden && $('connect-error').textContent`, 15000);
      await B.run(`$('relink').click()`);
      const oldIn = await waitFor(B, LANDED, 20000);
      check(
        'a private server: an older account, "Sign in with Discord again", links and lands in the room, with the linked toast',
        oldNo === 'Sign in with Discord again to confirm your access.' && oldIn?.room === 'devs' && !oldIn.dialog && /^Discord linked/.test(oldIn.toast || ''),
        JSON.stringify({ oldNo, oldIn })
      );
      // an ordinary Sign in with Discord from the join card with the room filled in, after leaving it: that room too
      await afterReload(B, `forgetAccount(); toStart()`, `return !!$('connect-form') && true`);
      await B.run(`$('address').value = 'devs'; $('password').value = 'pw'; $('who-discord').click()`);
      const plainIn = await waitFor(B, LANDED, 20000);
      check(
        'a private server: Sign in with Discord from the join card with a room filled in lands in it',
        plainIn?.room === 'devs' && !plainIn.dialog && plainIn.toast === 'Signed in with Discord as nelly.nel',
        JSON.stringify(plainIn)
      );
      // room admin follows the account (#749): B made devs signed in (its admin); A, a fresh profile on this origin signed in
      // to the same account (Discord-only: no sync key, so no admin keys come down), is admin there too: both see the gear
      await afterReload(A, `location.href = '${SITE_P}'`, `return !!$('connect-form') && true`);
      await A.run(`localStorage.signinHinted = '1'; $('name').value = 'bob'; $('address').value = 'devs'; $('password').value = 'pw'; $('who-discord').click()`);
      const KEYS = `Object.keys(localStorage).some((k) => k.startsWith('adminKey:'))`;
      const adminA = await waitFor(
        A,
        `return document.readyState === 'complete' && state.me && !$('settings-btn').hidden && { room: state.address, account: !!localStorage.account, key: ${KEYS} }`,
        20000
      );
      const adminB = await B.run(`return { gear: !$('settings-btn').hidden, key: ${KEYS} }`);
      check(
        "room admin follows the account (#749): a second device signed in to the room admin's account, with no admin key, sees the room settings gear too",
        adminA?.room === 'devs' && adminA.account && !adminA.key && adminB.gear,
        JSON.stringify({ adminA, adminB })
      );
      // Server access in User settings (#707): B (nelly, a built-in name, so allowed) follows the account window's Server
      // access row to User settings' page: the built-in names listed; a name added shows, Remove takes it away
      const ACCESS = `return { shown: $('us-access').classList.contains('shown') && $('us-access').checkVisibility(), dialog: $('user-settings').open, account: $('account-dialog').open,
        item: !!$('user-settings').querySelector('.set-items [data-for="us-access-title"]:not([hidden])'), relink: !$('us-relink-row').hidden,
        names: [...$('acct-access-list').children].map((li) => li.firstElementChild.firstChild.textContent + ':' + li.querySelector('small').textContent) }`;
      await B.run(`openAccount(); await until(() => !$('acct-access-row').hidden, 10000)`);
      await shot(B, 'web-14s-account-access-row-computer.png');
      await B.run(`$('acct-access-open').click(); await until(() => $('acct-access-list').children.length, 10000)`);
      const access = { opened: await B.run(ACCESS) };
      for (const theme of ['dark', 'light']) {
        await B.run(`document.documentElement.dataset.theme = document.documentElement.dataset.scheme = '${theme}'`);
        await shot(B, `web-14s-server-access-computer-${theme}.png`);
      }
      await B.run('applyTheme()');
      access.added = await B.run(
        `$('acct-access-name').value = 'New.Friend'; $('acct-access').requestSubmit(); await until(() => $('acct-access-list').textContent.includes('new.friend'), 10000); ${ACCESS}`
      );
      access.removed = await B.run(
        `$('acct-access-list').querySelector('[aria-label="Remove new.friend"]').click(); await until(() => !$('acct-access-list').textContent.includes('new.friend'), 10000); ${ACCESS}`
      );
      await B.run(`$('user-settings').close()`);
      check(
        "Server access (#707): the account window's row opens User settings at Server access (in its list); the built-in names show, a name added shows (Added by you), Remove takes it away",
        access.opened.shown &&
          access.opened.dialog &&
          !access.opened.account &&
          access.opened.item &&
          !access.opened.relink &&
          access.opened.names.includes(`${nelly.username.toLowerCase()}:Built in`) &&
          access.added.names.some((n) => /^new\.friend:Added by /.test(n)) &&
          !access.removed.names.some((n) => n.startsWith('new.friend')),
        JSON.stringify(access)
      );
      // the Saved toast (#627) over Room settings, for the shots (the chat group checks it): the same password again
      await B.run(
        `$('settings-btn').click(); await until(() => $('settings-dialog').open, 5000); $('settings-dialog').querySelector('.set-items [data-for="set-password-title"]').click(); $('set-password').value = $('set-password2').value = 'pw'; $('set-password-form').requestSubmit(); await until(() => $('acct-toast').matches(':popover-open'), 10000)`
      );
      for (const theme of ['dark', 'light']) {
        await B.run(`document.documentElement.dataset.theme = document.documentElement.dataset.scheme = '${theme}'`);
        await shot(B, `web-14t-saved-toast-computer-${theme}.png`);
      }
      await B.run(`applyTheme(); $('settings-dialog').close()`);
      // your own message from your other device isn't unread (#765): A and B are one account here (the same a: who). B posts in
      // #general while A shows #random: A's #general isn't bold or counted, and opening it shows no New line
      const GO = (n) => `[...$('channels').querySelectorAll('.channel')].find((b) => b.textContent.startsWith('${n}')).click()`;
      await A.run(`${GO('random')}; await wait(200)`);
      await B.run(`send({ t: 'chat', channel: 'general', text: 'from my other device' })`);
      const own = await waitFor(
        A,
        `return state.history.general?.some((m) => m.text === 'from my other device') && (await wait(300), true) && { same: state.members.filter((m) => m.who?.startsWith('a:') && m.who === state.members.find((x) => x.id === state.me)?.who).length === 2,
        unread: unread.has('general'), bold: $('channels').querySelector('.channel.unread')?.textContent ?? null, title: document.title }`
      );
      own.newLine = await A.run(`${GO('general')}; await wait(300); return !!$('messages').querySelector('.new-line')`);
      check(
        'unread (#765): your own message from your other device (one account) leaves the channel read: not bold, no (1) in the title, no New line',
        own?.same && !own.unread && !own.bold && !/^\(\d+\)/.test(own.title) && !own.newLine,
        JSON.stringify(own)
      );
      // a newcomer with no name yet (the Discord-first card: the name field folded away), the room filled in as an invite
      // does: a new Discord account, named by Discord, lands in that room
      const NAMELESS = `forgetAccount(); localStorage.removeItem('name'); localStorage.removeItem('guest'); toStart()`;
      await afterReload(B, NAMELESS, `return acct.private && !!$('connect-form') && true`); // .pick waits for the server's private flag
      dc.user = { id: '7000000000000002', username: 'newbie', discriminator: '0' };
      const fresh = await B.run(`$('address').value = 'devs'; $('password').value = 'pw'; return { pick: $('connect').classList.contains('pick'), name: $('name').value }`);
      await B.run(`$('who-discord').click()`);
      const newIn = await waitFor(B, LANDED, 20000);
      const newName = await B.run(`return localStorage.name`);
      check(
        'a private server: a newcomer with no name, the room filled in, signs in with Discord and lands in it under their Discord name',
        fresh.pick && !fresh.name && newIn?.room === 'devs' && !newIn.dialog && newIn.toast === 'Signed in with Discord as newbie' && newName === 'newbie',
        JSON.stringify({ fresh, newIn, newName })
      );
      // the same on another device of an existing account: its synced settings reload the page, and boot.js joins under its name
      await afterReload(B, NAMELESS, `return acct.private && !!$('connect-form') && true`);
      dc.user = nelly;
      await B.run(`$('address').value = 'devs'; $('password').value = 'pw'; $('who-discord').click()`);
      const backIn = await waitFor(B, LANDED, 20000);
      const backName = await B.run(`return localStorage.name`);
      check(
        'a private server: no name on this device, an existing Discord account: the sign-in reloads with its settings and lands in the room under its name',
        backIn?.room === 'devs' && !backIn.dialog && backIn.toast === 'Signed in with Discord as nelly.nel' && backName === 'bob',
        JSON.stringify({ backIn, backName })
      );
    }
    mine('end');
    check.quiet = false;
    const errs = [...A.errors, ...B.errors];
    check('no page errors', !errs.length, errs.join(' / '));
  } catch (e) {
    check.quiet = false;
    check('run', false, e.message); // a replay that threw is no muted pass
    if (process.env.E2E_DEBUG) console.log(e.stack);
  } finally {
    procs.forEach((p) => p.kill());
    klipy.close();
    instants.close();
    oembed.close();
    dc?.server.close();
    stopWrangler(wrangler);
    if (privWrangler) stopWrangler(privWrangler);
    await sleep(1500);
  }
  console.log(failures() ? `${failures()} check(s) failed` : 'all checks passed');
  process.exit(failures() ? 1 : 0);
})();
