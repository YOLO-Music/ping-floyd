// TONE3000 check against a FAKE TONE3000 (never the real one): one muted app copy whose main.js answers
// https://www.tone3000.com from a local server (PF_TONE3000_BASE). Splash, sign-in window, callback, token exchange
// with PKCE, tone fetch with the Bearer token, the model download through main (redirected to another host, which gets no
// token; refused: a start off TONE3000, an http hop, over 10 MB), cancel, the authorize-URL guard, the window closing when
// the app reloads, sign-out.
// Usage: node scripts/tone3000-e2e.js   (part of npm run e2e; doesn't use port 7777)
const crypto = require('crypto');
const http = require('http');
const { launch, stop, page, check, sleep, failures } = require('./e2e');

const MODEL = '{"version":"0.5.4","architecture":"WaveNet","weights":[1,2,3]}';
let challenge = null; // from the last authorize request
let cancelNext = false;
let mic = null; // the sign-in page's microphone permission (granted would also hand it every device's name)
let filesAuth = 'not asked'; // the Authorization header that reached the other download host
const seen = [];

const fake = http.createServer(async (req, res) => {
  const url = new URL(req.url, 'http://x');
  let body = '';
  for await (const c of req) body += c;
  seen.push(`${req.method} ${url.pathname}`);
  const send = (status, data, headers = {}) => {
    res.writeHead(status, { 'Access-Control-Allow-Origin': '*', 'Access-Control-Allow-Headers': 'Authorization, Content-Type', ...headers });
    res.end(typeof data === 'string' ? data : JSON.stringify(data));
  };
  const authed = req.headers.authorization === 'Bearer a1';
  const q = url.searchParams;
  if (req.method === 'OPTIONS') return send(204, '');
  if (url.pathname === '/api/v1/oauth/authorize') {
    challenge = q.get('code_challenge');
    if (q.get('hold')) return send(200, '<p>the picker, waiting</p>', { 'Content-Type': 'text/html' });
    const ok = q.get('client_id')?.startsWith('t3k_pub_') && q.get('code_challenge_method') === 'S256' && q.get('prompt') === 'select_tone';
    const back = new URL(q.get('redirect_uri'));
    if (cancelNext) back.searchParams.set('canceled', 'true');
    else if (ok) { back.searchParams.set('code', 'c1'); back.searchParams.set('state', q.get('state')); back.searchParams.set('tone_id', '42'); }
    else back.searchParams.set('error', 'invalid_request');
    if (cancelNext || !ok) return send(302, '', { Location: back.href });
    // a page this time: it reports its mic permission, then leaves by script (main's will-navigate). It reads the permission,
    // not enumerateDevices(): --use-fake-ui-for-media-stream shows device names whatever the check handler says.
    return send(200, `<script>navigator.permissions.query({ name: 'microphone' }).then((p) => fetch('/mic', { method: 'POST', body: p.state }))
      .finally(() => { location.href = ${JSON.stringify(back.href)}; })</script>`, { 'Content-Type': 'text/html' });
  }
  if (url.pathname === '/mic') { mic = body; return send(204, ''); }
  // https://files.test (main maps it here): another host TONE3000 sends a download on to; it never gets the token
  if (url.pathname === '/files/m/8') { filesAuth = req.headers.authorization; return send(200, MODEL); }
  if (url.pathname === '/files/big') return send(200, 'x'.repeat(10e6 + 1));
  if (url.pathname === '/api/v1/oauth/token') {
    const f = new URLSearchParams(body);
    const pkce = crypto.createHash('sha256').update(f.get('code_verifier') ?? '').digest('base64url') === challenge;
    if (f.get('grant_type') !== 'authorization_code' || f.get('code') !== 'c1' || !pkce || !f.get('client_id') || !f.get('redirect_uri')) return send(400, { error: 'invalid_grant' });
    return send(200, { access_token: 'a1', refresh_token: 'r1', token_type: 'bearer', expires_in: 3600 });
  }
  if (!authed) return send(401, { error: 'Missing or invalid Authorization header' });
  if (url.pathname === '/api/v1/tones/42') {
    return send(200, { id: 42, title: 'Plexi Crunch', license: 'cc-by', url: 'https://www.tone3000.com/tones/42',
      user: { username: 'ampguy', display_name: null, avatar_url: 'https://example.com/a.png' } });
  }
  if (url.pathname === '/api/v1/models' && q.get('tone_id') === '42') {
    return send(200, { page: 1, total: 2, total_pages: 1, data: [
      { id: 7, name: 'Plexi Crunch (lite)', size: 'lite', model_url: 'https://www.tone3000.com/api/v1/models/7/download' },
      { id: 8, name: 'Plexi Crunch', size: 'standard', model_url: 'https://www.tone3000.com/api/v1/models/8/download' }] });
  }
  const moved = { 8: 'https://files.test/m/8', 9: `http://127.0.0.1:${fake.address().port}/files/m/8`, 10: 'https://files.test/big' };
  const id = url.pathname.match(/^\/api\/v1\/models\/(\d+)\/download$/)?.[1];
  if (moved[id]) return send(302, '', { Location: moved[id] });
  send(404, { error: 'not found' });
});

(async () => {
  await new Promise((r) => fake.listen(0, '127.0.0.1', r));
  process.env.PF_TONE3000_BASE = `http://127.0.0.1:${fake.address().port}`;
  const proc = launch(9431);
  try {
    const A = await page(9431);
    await sleep(1000); // page() can connect before the scripts ran (a cold start failed on "tone3000 is not defined")
    check('window.tone3000 exists in the desktop app, signed out', await A(`return typeof tone3000?.pick === 'function' && !tone3000.signedIn()`));

    const splash = await A(`window.t3k = tone3000.pick().then((v) => ({ v }), (e) => ({ e: e.message }));
      await new Promise((r) => setTimeout(r, 300));
      const d = $('t3k-dialog'); const r = { open: d.open, logo: d.querySelector('img').naturalWidth > 0, link: d.querySelector('a').href, text: $('t3k-text').textContent, focus: document.activeElement?.id };
      $('t3k-continue').click(); return r`);
    check('the partnership splash comes first: logo, text, Powered by TONE3000 link; focus on Sign in, not the link', splash.open && splash.logo && splash.link === 'https://www.tone3000.com/' && /free TONE3000 account/.test(splash.text) && splash.focus === 't3k-continue', JSON.stringify(splash));

    const got = await A(`return await window.t3k`);
    const meta = got.v?.meta;
    check('pick() signs in through the window, swaps the code with PKCE and downloads the standard model',
      got.v?.model === MODEL && got.v.ir === null, JSON.stringify(got).slice(0, 300));
    check('pick() meta: title, creator (username when no display name), license, url, model name',
      meta?.toneId === 42 && meta.title === 'Plexi Crunch' && meta.creator === 'ampguy' && meta.avatar === 'https://example.com/a.png'
      && meta.license === 'cc-by' && meta.url === 'https://www.tone3000.com/tones/42' && meta.modelName === 'Plexi Crunch' && meta.source === 'tone3000', JSON.stringify(meta));
    check('the model comes through main from the host TONE3000 redirects it to, which never gets the token', filesAuth === undefined, String(filesAuth));
    const dl = await A(`const r = []; for (const u of ['https://files.test/m/8', 'https://www.tone3000.com/api/v1/models/9/download', 'https://www.tone3000.com/api/v1/models/10/download'])
      r.push(await pingFloyd.tone3000Download(u, 'a1').then(() => 'downloaded', (e) => e.message)); return r`);
    check('main\'s download refuses a start off www.tone3000.com, an http redirect and over 10 MB',
      /refused.*files\.test/.test(dl[0]) && /refused.*http:\/\/127/.test(dl[1]) && /over 10 MB/.test(dl[2]), JSON.stringify(dl));
    check('the sign-in window\'s permission checks say denied (no device names for TONE3000)', mic === 'denied', mic);
    check('tokens saved, signed in', await A(`return tone3000.signedIn() && JSON.parse(localStorage.tone3000).refresh_token === 'r1'`));

    cancelNext = true;
    const canceled = await A(`const v = await tone3000.pick(); return { v, splash: $('t3k-dialog').open }`);
    check('signed in: no splash; TONE3000\'s close button gives null', canceled.v === null && !canceled.splash, JSON.stringify(canceled));

    const refused = await A(`return [await pingFloyd.tone3000SignIn('https://evil.example/api/v1/oauth/authorize?x'),
      await pingFloyd.tone3000SignIn('https://www.tone3000.com.evil.example/api/v1/oauth/authorize?x')]`);
    check('main opens only TONE3000\'s authorize address', refused.every((r) => r.error), JSON.stringify(refused));

    const pages = async () => (await (await fetch('http://127.0.0.1:9431/json')).json()).filter((t) => t.type === 'page').length;
    await A(`pingFloyd.tone3000SignIn('https://www.tone3000.com/api/v1/oauth/authorize?hold=1'); return 1`);
    await sleep(1500);
    const open = await pages();
    await A(`setTimeout(() => location.reload()); return 1`);
    await sleep(2000);
    check('the TONE3000 window closes when the app window reloads (a reconnect)', open === 2 && (await pages()) === 1, `${open} page(s) before`);
    check('sign out forgets the tokens', await A(`tone3000.signOut(); return !tone3000.signedIn() && !localStorage.tone3000`));
  } catch (e) {
    check('tone3000 e2e ran', false, `${e.message} (requests: ${seen.join(', ')})`);
  } finally {
    await stop(proc);
    fake.close();
  }
  process.exit(failures() ? 1 : 0);
})();
