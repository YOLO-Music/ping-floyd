// release.yml: signs each update feed file (latest*.yml) into <file>.sig with FEED_SIGN_KEY (feed-sig.js), then checks
// the signature with the public key pinned in the app, so a release never ships a feed its apps would refuse.
// Without the secret: a warning while no key is pinned (nothing checks yet), an error once one is (every app would
// refuse the release). Usage: FEED_SIGN_KEY=<base64 PKCS#8> node scripts/feed-sign.js <latest*.yml>...
'use strict';
const fs = require('fs');
const { FEED_KEY, sign, verify } = require('../feed-sig');

const key = process.env.FEED_SIGN_KEY, files = process.argv.slice(2);
if (!files.length) throw new Error('no feed files');
if (!key) {
  if (FEED_KEY) { console.log('::error::No FEED_SIGN_KEY secret, but feed-sig.js pins a key: every app would refuse this release.'); process.exit(1); }
  console.log('::warning::No FEED_SIGN_KEY secret: the update feed is unsigned (apps check it once feed-sig.js pins a key).');
  process.exit(0);
}
for (const f of files) {
  const bytes = fs.readFileSync(f), sig = sign(bytes, key);
  if (FEED_KEY && !verify(bytes, sig)) { console.log(`::error::FEED_SIGN_KEY doesn't match the key pinned in feed-sig.js (${f}).`); process.exit(1); }
  fs.writeFileSync(`${f}.sig`, `${sig}\n`);
  console.log(`signed ${f}`);
}
