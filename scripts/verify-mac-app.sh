#!/bin/bash
# Checks each built mac app (release.yml's build and native-mac.yml's dmgs): the signature verifies (deep, strict) and
# its designated requirement prints, pf-host is in it, executable and signed, with CERT=true (release.yml: the
# MAC_SIGN_P12 secret is set) the requirement names the certificate (a silent ad-hoc build would be refused by every
# certificate-signed install), build.electronFuses flipped (RunAsNode and --inspect off: desktop/debug-switch.js leaves --inspect to the fuse), and pf-host --scan runs the shipped
# (thinned, stripped) binary itself, the x64 one through Rosetta, within 120 s.
# Usage: bash scripts/verify-mac-app.sh dist/mac*/*.app
set -o pipefail # as the steps' own shell (bash -eo pipefail): a pf-host that fails after "done" fails here
for app in "$@"; do
  codesign --verify --deep --strict --verbose=2 "$app" \
    && codesign -d -r- "$app" \
    && test -x "$app/Contents/Resources/pf-host" \
    && codesign -dv "$app/Contents/Resources/pf-host" 2>&1 | grep -E 'Signature|Identifier' \
    && { [ "$CERT" != true ] || codesign -d -r- "$app" 2>&1 | grep -q 'certificate leaf = H"'; } \
    && npx @electron/fuses read --app "$app" | grep -cE '(RunAsNode|EnableNodeCliInspectArguments) is Disabled' | grep -qx 2 \
    && perl -e 'alarm 120; exec @ARGV' "$app/Contents/Resources/pf-host" --scan | grep '"done"' >/dev/null \
    || { echo "::error::$app failed the signature, fuses or pf-host check"; exit 1; }
done
