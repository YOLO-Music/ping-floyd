// build.mac.sign: electron-builder's own signing (@electron/osx-sign: every binary inside out, pf-host too), but with the
// release's self-signed certificate when CSC_LINK gave one (electron-builder imports it into a temp keychain, opts.keychain),
// else ad-hoc as before (forks, local builds). A certificate keeps the designated requirement the same from build to build
// (identifier + certificate leaf, not the ad-hoc cdhash), so macOS keeps the mic/camera/screen permissions across updates.
// The certificate: scripts/mac-sign-cert.sh. Untrusted, so electron-builder's own lookup (find-identity -v) skips it.
'use strict';
const { execFileSync } = require('child_process');
const { signAsync } = require('@electron/osx-sign');

module.exports = async (opts) => {
  if (!opts.keychain) return signAsync(opts);
  const out = execFileSync('/usr/bin/security', ['find-identity', '-p', 'codesigning', opts.keychain], { encoding: 'utf8' });
  const sha1 = out.match(/\) ([0-9A-F]{40}) "/)?.[1];
  if (!sha1) throw new Error(`no code-signing identity in CSC_LINK's certificate:\n${out}`); // never ship ad-hoc by mistake
  return signAsync({ ...opts, identity: sha1 });
};
