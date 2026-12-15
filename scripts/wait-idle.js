// deploy.yml's "Wait until nobody is in voice" (only a manual Deploy with deploy_now off): polls the room server's /busy
// every minute until no one is in voice, up to 320 tries (~5.5 h), and fails after 5 unanswered tries in a row instead
// of hanging. /busy over the Worker's workers.dev address (workers_dev in wrangler.toml): the zone's bot protection
// answers GitHub's runners 403 at ping.shittydev.com. The account's subdomain comes from the API with the deploy token
// (masked in the log); ping.shittydev.com if that lookup fails, or if workers.dev doesn't answer yet (the first deploy
// turns it on). Env: CLOUDFLARE_API_TOKEN, CLOUDFLARE_ACCOUNT_ID. Exit 0: nobody in voice.
// Usage: node scripts/wait-idle.js
const FALLBACK = 'https://ping.shittydev.com/busy';
const TRIES = 320, MAX_FAILS = 5, EVERY = 60_000, TIMEOUT = 20_000;

// curl without -L: a redirect is an answer; -f: 400 and up is a failure
const get = (fetch, url, headers) => fetch(url, { headers, redirect: 'manual', signal: AbortSignal.timeout(TIMEOUT) });

async function subdomain(fetch, env) {
  try {
    const res = await get(fetch, `https://api.cloudflare.com/client/v4/accounts/${env.CLOUDFLARE_ACCOUNT_ID}/workers/subdomain`,
      { Authorization: `Bearer ${env.CLOUDFLARE_API_TOKEN}` });
    if (res.status >= 400) return null;
    const sub = JSON.parse(await res.text())?.result?.subdomain;
    return sub === null || sub === undefined || sub === false ? null : String(sub); // jq -e: null and false fail
  } catch { return null; }
}

// jq -r .inVoice: the raw value, 'null' when missing, nothing for an empty body; a body that isn't JSON throws
function inVoice(body) {
  if (!body.trim()) return '';
  const v = JSON.parse(body).inVoice;
  return v === undefined || v === null ? 'null' : typeof v === 'string' ? v : JSON.stringify(v);
}

async function waitIdle({ fetch, sleep, env, log }) {
  let busy = FALLBACK;
  const sub = await subdomain(fetch, env);
  if (sub !== null) {
    log(`::add-mask::${sub}`);
    busy = `https://ping-floyd.${sub}.workers.dev/busy`;
    let code = '000'; // curl's code when nothing answered
    try { code = String((await get(fetch, busy)).status); } catch {}
    if (code !== '200') {
      log(`::warning::workers.dev answered /busy ${code} (not deployed there yet?); polling ping.shittydev.com/busy (Cloudflare may answer it 403).`);
      busy = FALLBACK;
    }
  } else {
    log(`::warning::Couldn't look up the workers.dev subdomain; polling ${busy} (Cloudflare may answer it 403).`);
  }
  log(`Polling ${busy}`);
  // /busy unreachable means we can't tell who is in voice: stop, don't wait 5 h
  let fails = 0;
  for (let i = 0; i < TRIES; i++) {
    let body = null;
    try {
      const res = await get(fetch, busy);
      if (res.status < 400) body = await res.text();
    } catch {}
    if (body !== null) {
      fails = 0;
      const n = inVoice(body); // throws on a body that isn't JSON: the step fails, as jq's error did
      if (n === '0') return 0;
      log(`In voice: ${n}. Checking again in a minute.`);
    } else if (++fails >= MAX_FAILS) {
      log("::error::/busy didn't answer 5 times in a row (Cloudflare may be blocking GitHub's runners), so it can't tell who is in voice. Run the Deploy workflow with deploy_now, or later.");
      return 1;
    }
    await sleep(EVERY);
  }
  log('::error::People were in voice the whole time. Run the Deploy workflow later, or with deploy_now.');
  return 1;
}

module.exports = { waitIdle };

if (require.main === module) {
  const sleep = ms => new Promise(r => setTimeout(r, ms));
  waitIdle({ fetch, sleep, env: process.env, log: console.log })
    .then(code => process.exit(code), e => { console.error(e.message); process.exit(1); });
}
