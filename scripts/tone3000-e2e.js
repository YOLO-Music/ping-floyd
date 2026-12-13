// TONE3000 check against a FAKE TONE3000 (never the real one): one muted app copy whose main.js answers
// https://www.tone3000.com from a local server (PF_TONE3000_BASE). Splash, sign-in window, callback, token exchange
// with PKCE, tone and model fetch with the Bearer token, cancel, the authorize-URL guard, sign-out.
// Usage: node scripts/tone3000-e2e.js   (part of npm run e2e; doesn't use port 7777)
const crypto = require('crypto');
const http = require('http');
const { launch, stop, page, check, failures } = require('./e2e');

const MODEL = '{"version":"0.5.4","architecture":"WaveNet","weights":[1,2,3]}';
let challenge = null; // from the last authorize request
let cancelNext = false;
let mic = null; // the sign-in page's microphone permission (granted would also hand it every device's name)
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
  if (url.pathname === '/api/v1/models/8/download') return send(200, MODEL);
  send(404, { error: 'not found' });
});

(async () => {
  await new Promise((r) => fake.listen(0, '127.0.0.1', r));
  process.env.PF_TONE3000_BASE = `http://127.0.0.1:${fake.address().port}`;
  const proc = launch(9431);
  try {
    const A = await page(9431);
    check('window.tone3000 exists in the desktop app, signed out', await A(`return typeof tone3000?.pick === 'function' && !tone3000.signedIn()`));

    const splash = await A(`window.t3k = tone3000.pick().then((v) => ({ v }), (e) => ({ e: e.message }));
      await new Promise((r) => setTimeout(r, 300));
      const d = $('t3k-dialog'); const r = { open: d.open, logo: d.querySelector('img').naturalWidth > 0, link: d.querySelector('a').href, text: $('t3k-text').textContent };
      $('t3k-continue').click(); return r`);
    check('the partnership splash comes first: logo, text, Powered by TONE3000 link', splash.open && splash.logo && splash.link === 'https://www.tone3000.com/' && /free TONE3000 account/.test(splash.text), JSON.stringify(splash));

    const got = await A(`return await window.t3k`);
    const meta = got.v?.meta;
    check('pick() signs in through the window, swaps the code with PKCE and downloads the standard model',
      got.v?.model === MODEL && got.v.ir === null, JSON.stringify(got).slice(0, 300));
    check('pick() meta: title, creator (username when no display name), license, url, model name',
      meta?.toneId === 42 && meta.title === 'Plexi Crunch' && meta.creator === 'ampguy' && meta.avatar === 'https://example.com/a.png'
      && meta.license === 'cc-by' && meta.url === 'https://www.tone3000.com/tones/42' && meta.modelName === 'Plexi Crunch' && meta.source === 'tone3000', JSON.stringify(meta));
    check('the sign-in window\'s permission checks say denied (no device names for TONE3000)', mic === 'denied', mic);
    check('tokens saved, signed in', await A(`return tone3000.signedIn() && JSON.parse(localStorage.tone3000).refresh_token === 'r1'`));

    cancelNext = true;
    const canceled = await A(`const v = await tone3000.pick(); return { v, splash: $('t3k-dialog').open }`);
    check('signed in: no splash; TONE3000\'s close button gives null', canceled.v === null && !canceled.splash, JSON.stringify(canceled));

    const refused = await A(`return [await pingFloyd.tone3000SignIn('https://evil.example/api/v1/oauth/authorize?x'),
      await pingFloyd.tone3000SignIn('https://www.tone3000.com.evil.example/api/v1/oauth/authorize?x')]`);
    check('main opens only TONE3000\'s authorize address', refused.every((r) => r.error), JSON.stringify(refused));

    check('sign out forgets the tokens', await A(`tone3000.signOut(); return !tone3000.signedIn() && !localStorage.tone3000`));
  } catch (e) {
    check('tone3000 e2e ran', false, `${e.message} (requests: ${seen.join(', ')})`);
  } finally {
    await stop(proc);
    fake.close();
  }
  process.exit(failures() ? 1 : 0);
})();
