// The update feed's signature (#252). The installers' sha512s come from latest*.yml, served through the room server's
// /update redirect, so whoever holds the Cloudflare token could point it at their own feed and installer. release.yml
// signs every latest*.yml (scripts/feed-sign.js: Ed25519 over the exact bytes, a base64 latest*.yml.sig beside it) with
// FEED_SIGN_KEY, a secret of the mac-signing environment only; the app checks it with the public key pinned below
// (main.js: mac before parseFeed, Windows/Linux before installing electron-updater's download).
'use strict';
const crypto = require('crypto');

// base64 SPKI DER, printed by scripts/feed-sign-key.sh. Empty: no key made yet, so feeds aren't checked (an app built
// before the key exists keeps updating); once pinned, a feed without a good signature is refused.
const FEED_KEY = '';

const keyOf = (b64) => crypto.createPublicKey({ key: Buffer.from(b64, 'base64'), format: 'der', type: 'spki' });

// bytes signed by key's private half? sig: the .sig file's text. Never throws.
function verify(bytes, sig, key = FEED_KEY) {
  try {
    const s = Buffer.from(String(sig).trim(), 'base64');
    return s.length === 64 && crypto.verify(null, bytes, keyOf(key), s);
  } catch { return false; }
}

// privB64: base64 PKCS#8 DER (the FEED_SIGN_KEY secret). The .sig file's text.
const sign = (bytes, privB64) => crypto.sign(null, bytes,
  crypto.createPrivateKey({ key: Buffer.from(privB64, 'base64'), format: 'der', type: 'pkcs8' })).toString('base64');

// A feed file's text and whether it may be trusted: with no key pinned always (not enforced); with one, only when
// url + '.sig' verifies. A failed fetch of the file itself throws, as before.
async function fetchSigned(get, url, key = FEED_KEY) {
  const res = await get(url);
  if (!res.ok) throw new Error(`update feed: HTTP ${res.status}`);
  const bytes = Buffer.from(await res.arrayBuffer());
  if (!key) return { text: bytes.toString('utf8'), signed: true };
  const sig = await get(`${url}.sig`).then((r) => (r.ok ? r.text() : ''), () => '');
  return { text: bytes.toString('utf8'), signed: verify(bytes, sig, key) };
}

// Does feed text (electron-builder's latest*.yml) list a file with this sha512 (base64) for this version?
const listed = (text, version, sha512) => String(text).match(/^version: *['"]?(\d+\.\d+\.\d+)['"]? *$/m)?.[1] === version
  && [...String(text).matchAll(/^ *-? *sha512: *(\S+) *$/gm)].some(([, h]) => h === sha512);

module.exports = { FEED_KEY, verify, sign, fetchSigned, listed };
