// feed-sig.js (the update feed's signature, #252), scripts/feed-sign.js and scripts/feed-sign-key.sh, with throwaway keys
const test = require('node:test');
const assert = require('node:assert');
const fs = require('fs');
const os = require('os');
const path = require('path');
const crypto = require('crypto');
const { execFileSync } = require('child_process');
const sig = require('./feed-sig');

const pair = () => {
  const { privateKey, publicKey } = crypto.generateKeyPairSync('ed25519');
  return { priv: privateKey.export({ type: 'pkcs8', format: 'der' }).toString('base64'), pub: publicKey.export({ type: 'spki', format: 'der' }).toString('base64') };
};
const YML = Buffer.from('version: 0.4.0\nfiles:\n  - url: PingFloyd-0.4.0-win-x64.exe\n    sha512: AAA=\n    size: 3\npath: PingFloyd-0.4.0-win-x64.exe\nsha512: AAA=\n');

test('verify: good, tampered feed, tampered signature, wrong key, junk', () => {
  const k = pair(), other = pair(), s = sig.sign(YML, k.priv);
  assert.ok(sig.verify(YML, s, k.pub));
  assert.ok(sig.verify(YML, `${s}\n`, k.pub)); // the .sig file ends with a newline
  assert.ok(!sig.verify(Buffer.from(YML.toString().replace('AAA=', 'BBB=')), s, k.pub));
  const bad = Buffer.from(s, 'base64'); bad[0] ^= 1;
  assert.ok(!sig.verify(YML, bad.toString('base64'), k.pub));
  assert.ok(!sig.verify(YML, s, other.pub));
  assert.ok(!sig.verify(YML, '', k.pub) && !sig.verify(YML, '<html>Not Found</html>', k.pub) && !sig.verify(YML, s.slice(0, 40), k.pub));
  assert.ok(!sig.verify(YML, s, 'not a key') && !sig.verify(YML, s, ''));
});

test('fetchSigned: enforced only with a key; a missing or bad .sig is unsigned', async () => {
  const k = pair();
  let files = { '/latest.yml': YML, '/latest.yml.sig': sig.sign(YML, k.priv) };
  const asked = [];
  const get = async (u) => {
    asked.push(u);
    const body = files[u];
    return body == null ? new Response('Not Found', { status: 404 }) : new Response(body);
  };
  assert.deepStrictEqual(await sig.fetchSigned(get, '/latest.yml', k.pub), { text: YML.toString(), signed: true });
  assert.deepStrictEqual(asked, ['/latest.yml', '/latest.yml.sig']);
  asked.length = 0;
  assert.strictEqual((await sig.fetchSigned(get, '/latest.yml', '')).signed, true); // no key pinned: not enforced
  assert.deepStrictEqual(asked, ['/latest.yml']); // the .sig isn't even asked for
  // the app's default: the pinned key, so no key pinned (today) = not enforced, a pinned one = enforced
  asked.length = 0;
  files = { '/latest.yml': YML };
  assert.strictEqual((await sig.fetchSigned(get, '/latest.yml')).signed, !sig.FEED_KEY);
  assert.strictEqual((await sig.fetchSigned(get, '/latest.yml', k.pub)).signed, false); // a release without .sig
  files = { '/latest.yml': Buffer.from(YML.toString().replace('AAA=', 'BBB=')), '/latest.yml.sig': sig.sign(YML, k.priv) };
  assert.strictEqual((await sig.fetchSigned(get, '/latest.yml', k.pub)).signed, false);
  const down = async (u) => (u.endsWith('.sig') ? Promise.reject(new Error('offline')) : new Response(YML));
  assert.strictEqual((await sig.fetchSigned(down, '/latest.yml', k.pub)).signed, false);
  await assert.rejects(sig.fetchSigned(async () => new Response('', { status: 404 }), '/latest.yml', k.pub), /HTTP 404/);
});

test('listed: the signed feed lists the download for that version', () => {
  assert.ok(sig.listed(YML, '0.4.0', 'AAA='));
  assert.ok(!sig.listed(YML, '0.4.0', 'BBB=')); // another installer
  assert.ok(!sig.listed(YML, '0.4.1', 'AAA=')); // another version's feed (an old signed one replayed)
  assert.ok(!sig.listed('', '0.4.0', 'AAA='));
});

test('scripts/feed-sign.js: signs each file, checked against the pinned key; no secret is a warning', () => {
  const k = pair(), dir = fs.mkdtempSync(path.join(os.tmpdir(), 'pf-feedsign-'));
  try {
    const f = path.join(dir, 'latest-mac.yml');
    fs.writeFileSync(f, YML);
    const run = (env) => execFileSync(process.execPath, [path.join(__dirname, 'scripts', 'feed-sign.js'), f], { env: { ...process.env, ...env }, encoding: 'utf8' });
    if (!sig.FEED_KEY) {
      assert.match(run({ FEED_SIGN_KEY: '' }), /warning::No FEED_SIGN_KEY/);
      assert.ok(!fs.existsSync(`${f}.sig`));
      assert.match(run({ FEED_SIGN_KEY: k.priv }), /signed/);
      assert.ok(sig.verify(YML, fs.readFileSync(`${f}.sig`, 'utf8'), k.pub));
    } else { // pinned: any other key and no key both fail the release
      const fails = (env) => { try { run(env); } catch (e) { return e.stdout; } return 'exit 0'; };
      assert.match(fails({ FEED_SIGN_KEY: '' }), /error::No FEED_SIGN_KEY secret, but feed-sig.js pins a key/);
      assert.match(fails({ FEED_SIGN_KEY: k.priv }), /error::FEED_SIGN_KEY doesn't match/);
      assert.ok(!fs.existsSync(`${f}.sig`));
    }
  } finally { fs.rmSync(dir, { recursive: true, force: true }); }
});

test('scripts/feed-sign-key.sh: the private key only to gh (mac-signing), the public key printed', { skip: process.platform === 'win32' }, () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'pf-feedkey-'));
  try {
    // gh's stand-in: keeps what the script would upload, and checks it targets FEED_SIGN_KEY in mac-signing
    fs.writeFileSync(path.join(dir, 'gh'), '#!/bin/sh\n[ "$*" = "secret set FEED_SIGN_KEY --env mac-signing -R YOLO-Music/ping-floyd" ] || exit 1\ncat > "$PF_GH_OUT"\n', { mode: 0o755 });
    const out = execFileSync('sh', [path.join(__dirname, 'scripts', 'feed-sign-key.sh')],
      { env: { ...process.env, PATH: `${dir}:${process.env.PATH}`, PF_GH_OUT: path.join(dir, 'secret') }, encoding: 'utf8' });
    const pub = out.match(/^Public key \(FEED_KEY in feed-sig\.js\): (\S+)$/m)?.[1];
    const priv = fs.readFileSync(path.join(dir, 'secret'), 'utf8');
    assert.ok(pub && priv && !out.includes(priv));
    assert.ok(sig.verify(YML, sig.sign(YML, priv), pub)); // the pair matches
  } finally { fs.rmSync(dir, { recursive: true, force: true }); }
});
