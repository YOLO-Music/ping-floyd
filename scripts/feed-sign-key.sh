#!/bin/sh
# Makes the Ed25519 key pair that signs the update feed (#252, feed-sig.js). The owner (or the coordinating session at
# the owner's OK) runs it by hand, once: never an agent inside a transcript. It pipes the private key (base64 PKCS#8)
# straight into FEED_SIGN_KEY of the GitHub environment "mac-signing" (deployment policy: branch main, tags v*; only
# release.yml's release job takes it there) and prints only the public key, to paste into FEED_KEY in feed-sig.js.
# Nothing is kept: the key lives only in the secret. Losing it (or making a new one) means every installed app refuses
# updates until one manual reinstall from GitHub, so don't run it again without need. Needs node, and gh logged in
# with admin on the repo. Usage: sh scripts/feed-sign-key.sh
set -eu
dir="$(mktemp -d)"
trap 'rm -rf "$dir"' EXIT
umask 077
# the private key to a file only we can read, never argv or stdout; the public one to stdout
node -e '
const { generateKeyPairSync } = require("crypto");
const { privateKey, publicKey } = generateKeyPairSync("ed25519");
require("fs").writeFileSync(process.argv[1], privateKey.export({ type: "pkcs8", format: "der" }).toString("base64"));
process.stdout.write(publicKey.export({ type: "spki", format: "der" }).toString("base64"));
' "$dir/key" > "$dir/pub"
gh secret set FEED_SIGN_KEY --env mac-signing -R YOLO-Music/ping-floyd < "$dir/key"
printf 'Public key (FEED_KEY in feed-sig.js): %s\n' "$(cat "$dir/pub")"
