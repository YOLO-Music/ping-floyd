const test = require('node:test');
const assert = require('node:assert');
const { waitIdle } = require('./wait-idle');

const API = 'https://api.cloudflare.com/client/v4/accounts/acct/workers/subdomain';
const DEV = 'https://ping-floyd.secret-sub.workers.dev/busy';
const ZONE = 'https://ping.shittydev.com/busy';
const res = (status, body = '') => ({ status, text: async () => body });

// answers: url -> a list of responses taken in turn (the last repeats); an Error is a network failure
async function run(answers) {
  const asked = [],
    logs = [],
    slept = [];
  const fetch = async (url, opts) => {
    asked.push(url);
    if (url === API) assert.strictEqual(opts.headers.Authorization, 'Bearer tok');
    assert.strictEqual(opts.redirect, 'manual');
    const list = answers[url] || [new Error('no route')];
    const a = list.length > 1 ? list.shift() : list[0];
    if (a instanceof Error) throw a;
    return a;
  };
  const code = await waitIdle({
    fetch,
    sleep: async (ms) => {
      slept.push(ms);
    },
    env: { CLOUDFLARE_API_TOKEN: 'tok', CLOUDFLARE_ACCOUNT_ID: 'acct' },
    log: (l) => logs.push(l)
  });
  return { code, asked, logs, slept };
}
const sub = res(200, '{"result":{"subdomain":"secret-sub"}}');

test('workers.dev: the subdomain masked first, then polled each minute until nobody is in voice', async () => {
  const r = await run({ [API]: [sub], [DEV]: [res(200, '{"inVoice":2}'), res(200, '{"inVoice":2}'), res(200, '{"inVoice":1}'), res(200, '{"inVoice":0}')] });
  assert.strictEqual(r.code, 0);
  assert.deepStrictEqual(r.logs, ['::add-mask::secret-sub', `Polling ${DEV}`, 'In voice: 2. Checking again in a minute.', 'In voice: 1. Checking again in a minute.']);
  assert.deepStrictEqual(r.asked, [API, DEV, DEV, DEV, DEV]); // the probe is the first poll's answer list too
  assert.deepStrictEqual(r.slept, [60000, 60000]);
  assert.ok(
    r.logs.slice(1).every((l) => !l.includes('secret-sub') || l.startsWith('Polling')),
    'only the masked line and the URL name it'
  );
});

test('fallbacks: a failed lookup, or workers.dev not answering 200, polls ping.shittydev.com', async () => {
  for (const [api, why] of [
    [[res(403)], 'lookup 403'],
    [[new Error('timeout')], 'lookup timeout'],
    [[res(200, '{"result":{"subdomain":null}}')], 'null'],
    [[res(200, 'oops')], 'not JSON']
  ]) {
    const r = await run({ [API]: api, [ZONE]: [res(200, '{"inVoice":0}')] });
    assert.strictEqual(r.code, 0, why);
    assert.deepStrictEqual(r.logs, [`::warning::Couldn't look up the workers.dev subdomain; polling ${ZONE} (Cloudflare may answer it 403).`, `Polling ${ZONE}`], why);
  }
  for (const [probe, code] of [
    [res(404), '404'],
    [res(302), '302'],
    [new Error('refused'), '000']
  ]) {
    const r = await run({ [API]: [sub], [DEV]: [probe], [ZONE]: [res(200, '{"inVoice":0}')] });
    assert.strictEqual(r.code, 0);
    assert.deepStrictEqual(r.logs, [
      '::add-mask::secret-sub',
      `::warning::workers.dev answered /busy ${code} (not deployed there yet?); polling ping.shittydev.com/busy (Cloudflare may answer it 403).`,
      `Polling ${ZONE}`
    ]);
  }
});

test('5 unanswered tries in a row fail; an answer in between resets the count', async () => {
  const bad = [res(403), new Error('t'), res(500), res(403)];
  const r = await run({ [API]: [res(401)], [ZONE]: [...bad, res(200, '{"inVoice":1}'), ...bad, res(503)] });
  assert.strictEqual(r.code, 1);
  assert.strictEqual(r.asked.length, 1 + 10);
  assert.strictEqual(r.slept.length, 9); // no sleep after the 5th failure
  assert.strictEqual(
    r.logs.at(-1),
    "::error::/busy didn't answer 5 times in a row (Cloudflare may be blocking GitHub's runners), so it can't tell who is in voice. Run the Deploy workflow with deploy_now, or later."
  );
});

test('busy the whole time: 320 tries, then fails', async () => {
  const r = await run({ [API]: [sub], [DEV]: [res(200, '{"inVoice":3}')] });
  assert.strictEqual(r.code, 1);
  assert.strictEqual(r.slept.length, 320);
  assert.strictEqual(r.logs.at(-1), '::error::People were in voice the whole time. Run the Deploy workflow later, or with deploy_now.');
});

test("jq's reading of /busy: only 0 is idle", async () => {
  const r = await run({ [API]: [sub], [DEV]: [res(200, '{"inVoice":0}'), res(200, '{}'), res(200, '{"inVoice":"0"}')] });
  assert.strictEqual(r.code, 0); // the string "0" is 0 to jq -r too
  assert.deepStrictEqual(r.logs.slice(2), ['In voice: null. Checking again in a minute.']);
});

test('a 200 that is not JSON (a challenge page, an empty body) is one of the 5 failures, not the end', async () => {
  const page = res(200, '<html>Just a moment...</html>');
  const r = await run({ [API]: [sub], [DEV]: [res(200, '{"inVoice":0}'), page, res(200, ''), page, res(200, '{"inVoice":0}')] });
  assert.strictEqual(r.code, 0); // 3 failures, then an answer
  assert.deepStrictEqual([r.slept.length, r.logs.length], [3, 2]);
  const f = await run({ [API]: [sub], [DEV]: [res(200, '{"inVoice":0}'), page] });
  assert.strictEqual(f.code, 1);
  assert.strictEqual(f.slept.length, 4);
  assert.match(f.logs.at(-1), /^::error::\/busy didn't answer 5 times in a row/);
});
