// TONE3000 (tone3000.com): free NAM amp captures. Desktop app only: window.tone3000.pick() shows TONE3000's own picker
// (main.js tone3000SignIn: a sandboxed window), then downloads the picked tone's model with the user's own token.
// OAuth with PKCE and the publishable key only (no secret). API terms: each user signs in with their own account, models
// are downloaded only when the user picks one, the catalog is never cached, creator and license are shown with the tone.
(() => {
  const BASE = 'https://www.tone3000.com';
  const API = `${BASE}/api/v1`;
  const CLIENT_ID = 't3k_pub_0HSTl-iX8RxwyI0IJnQ9wxOxIWvXMRHk'; // public by design
  const REDIRECT = 'http://127.0.0.1:47877/tone3000/callback'; // registered; main.js catches it before it loads

  const b64url = (bytes) => btoa(String.fromCharCode(...new Uint8Array(bytes))).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
  const random = (n) => b64url(crypto.getRandomValues(new Uint8Array(n)));
  const challengeOf = async (verifier) => b64url(await crypto.subtle.digest('SHA-256', new TextEncoder().encode(verifier)));

  // TONE3000's Select flow: sign in if needed, then its own tone picker (NAM A2 amps and amp+cab captures)
  const authorizeUrl = (challenge, state) => `${API}/oauth/authorize?${new URLSearchParams({
    client_id: CLIENT_ID, redirect_uri: REDIRECT, response_type: 'code', code_challenge: challenge, code_challenge_method: 'S256',
    state, prompt: 'select_tone', gears: 'amp_amp-cab', format: 'nam', architecture: '2', menubar: 'true',
  })}`;

  // main's answer -> { code, toneId }, or null when the user closed the picker
  function callbackResult(r, state) {
    if (r?.canceled) return null;
    if (r?.error) throw new Error(r.error === 'access_denied' ? 'TONE3000 sign-in was canceled.' : `TONE3000 sign-in failed: ${r.error_description || r.error}.`);
    if (r?.state !== state) throw new Error('TONE3000 sign-in failed: the answer was for another sign-in.');
    if (!r.code || !/^\d+$/.test(r.tone_id ?? '')) throw new Error('TONE3000 sign-in failed: no tone was picked.');
    return { code: r.code, toneId: r.tone_id };
  }

  if (typeof module !== 'undefined') module.exports = { challengeOf, authorizeUrl, callbackResult, REDIRECT };
  if (!globalThis.window?.pingFloyd?.tone3000SignIn) return;

  const saved = () => { try { return JSON.parse(localStorage.tone3000); } catch { return null; } };
  const signedIn = () => !!saved()?.refresh_token;
  function signOut() {
    localStorage.removeItem('tone3000');
    window.pingFloyd.tone3000SignOut?.().catch(() => {});
  }

  const net = (url, init) => fetch(url, init).catch(() => { throw new Error('TONE3000 is unreachable.'); });

  // code or refresh token -> saved tokens (the refresh token rotates: always keep the newest)
  async function token(params) {
    const res = await net(`${API}/oauth/token`, { method: 'POST', body: new URLSearchParams({ ...params, client_id: CLIENT_ID }) });
    const t = await res.json().catch(() => ({}));
    if (t.error === 'invalid_grant') { signOut(); throw new Error('Your TONE3000 sign-in expired. Pick a tone to sign in again.'); }
    if (!res.ok || !t.access_token) throw new Error(`TONE3000 sign-in failed: ${t.error_description || t.error || res.status}.`);
    localStorage.tone3000 = JSON.stringify({ access_token: t.access_token, refresh_token: t.refresh_token });
  }

  // GET with the user's token (to TONE3000 only); an expired token is refreshed once. A model file comes through main
  // (file; main.js tone3000Download): TONE3000 may serve it from another host, which this page's CSP doesn't allow.
  async function get(url, file, retried) {
    const t = saved();
    const res = file ? await window.pingFloyd.tone3000Download(url, t?.access_token).catch((e) => { throw new Error(`Couldn't download the model: ${e.message}.`); })
      : await net(url, { headers: url.startsWith(`${BASE}/`) ? { Authorization: `Bearer ${t?.access_token}` } : {} });
    if (res.status === 401 && !retried && t?.refresh_token) { await token({ grant_type: 'refresh_token', refresh_token: t.refresh_token }); return get(url, file, true); }
    if (!res.ok) throw new Error(`TONE3000 answered ${res.status} for ${new URL(url).pathname}.`);
    return res;
  }

  // The partnership splash (#t3k-dialog) before the first sign-in: true on Continue
  const splash = () => new Promise((resolve) => {
    const d = document.getElementById('t3k-dialog');
    document.getElementById('t3k-continue').onclick = () => resolve(true); // before the form closes the dialog
    d.addEventListener('close', () => resolve(false), { once: true });
    d.showModal();
  });

  // -> { model: NAM file text, ir: null, meta }, or null if the user backed out
  async function pick() {
    if (!signedIn() && !(await splash())) return null;
    const verifier = random(32);
    const state = random(16);
    const got = callbackResult(await window.pingFloyd.tone3000SignIn(authorizeUrl(await challengeOf(verifier), state)), state);
    if (!got) return null;
    await token({ grant_type: 'authorization_code', code: got.code, code_verifier: verifier, redirect_uri: REDIRECT });
    const tone = await (await get(`${API}/tones/${got.toneId}`)).json();
    const models = (await (await get(`${API}/models?tone_id=${got.toneId}&architecture=2&page_size=100`)).json()).data ?? [];
    // shortcut: the picker returns a tone, not a model; takes its first full-size model. A model chooser is the upgrade.
    const m = models.find((x) => x.size === 'standard') ?? models[0];
    if (!m?.model_url) throw new Error(`"${tone.title}" has no NAM model Ping Floyd can play.`);
    const model = (await get(m.model_url, true)).text;
    const user = tone.user ?? {};
    return {
      model,
      ir: null, // a tone has one format and the picker asks for NAM; amp+cab captures already include the cab
      meta: { toneId: Number(got.toneId), title: tone.title, creator: user.display_name || user.username, avatar: user.avatar_url ?? null,
        license: tone.license, url: tone.url, modelName: m.name, gear: tone.gear, source: 'tone3000' }, // gear: amp, amp-cab, pedal…
    };
  }

  window.tone3000 = { pick, signedIn, signOut };
})();
