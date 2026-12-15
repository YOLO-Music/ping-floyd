// A fake Discord for tests (server/accounts.test.js, scripts/web-e2e.js): OAuth2 authorize (approves at once: back to the
// redirect with a code), the token endpoint (client id and secret, the code once, redirect_uri, PKCE S256) and users/@me.
// Client id 'dcid', secret 'dsecret'. d.user is who signs in (change it between flows); d.asked what was asked.
const http = require('http');
const { createHash, randomBytes } = require('crypto');

module.exports = function fakeDiscord(port = 0) {
  const d = { user: { id: '80351110224678912', username: 'Nelly.Nel' }, codes: new Map(), tokens: new Map(), asked: [] };
  // what Discord's consent screen does on "Authorize": a one-time code bound to the challenge and redirect it was given
  d.approve = (authorizeUrl) => {
    const q = new URL(authorizeUrl).searchParams,
      code = randomBytes(8).toString('hex');
    d.codes.set(code, { challenge: q.get('code_challenge'), method: q.get('code_challenge_method'), redirect: q.get('redirect_uri'), user: { ...d.user } });
    return code;
  };
  d.server = http.createServer(async (req, res) => {
    const u = new URL(req.url, 'http://x');
    let body = '';
    for await (const c of req) body += c;
    const json = (status, o) => {
      res.writeHead(status, { 'Content-Type': 'application/json' });
      res.end(JSON.stringify(o));
    };
    d.asked.push(`${req.method} ${u.pathname}`);
    if (u.pathname === '/oauth2/authorize') {
      const q = u.searchParams;
      res.writeHead(302, { Location: `${q.get('redirect_uri')}?code=${d.approve(`http://x${req.url}`)}&state=${encodeURIComponent(q.get('state'))}` });
      return res.end();
    }
    if (u.pathname === '/api/oauth2/token' && req.method === 'POST') {
      const f = new URLSearchParams(body),
        c = d.codes.get(f.get('code'));
      d.codes.delete(f.get('code'));
      if (f.get('client_id') !== 'dcid' || f.get('client_secret') !== 'dsecret') return json(401, { error: 'invalid_client' });
      const pkce =
        c?.method === 'S256' &&
        createHash('sha256')
          .update(f.get('code_verifier') ?? '')
          .digest('base64url') === c.challenge;
      if (!c || !pkce || f.get('grant_type') !== 'authorization_code' || f.get('redirect_uri') !== c.redirect) return json(400, { error: 'invalid_grant' });
      const t = randomBytes(12).toString('hex');
      d.tokens.set(t, c.user);
      return json(200, { access_token: t, token_type: 'Bearer', expires_in: 604800, refresh_token: 'refresh-secret', scope: 'identify' });
    }
    if (u.pathname === '/api/users/@me') {
      const who = d.tokens.get(String(req.headers.authorization).replace('Bearer ', ''));
      return who ? json(200, { ...who, discriminator: '0', global_name: 'Nelly', avatar: null }) : json(401, { message: '401: Unauthorized', code: 0 });
    }
    json(404, { message: '404: Not Found' });
  });
  return new Promise((r) =>
    d.server.listen(port, '127.0.0.1', () => {
      d.url = `http://127.0.0.1:${d.server.address().port}`;
      r(d);
    })
  );
};
