#!/bin/sh
# Makes the self-signed code-signing certificate the mac release signs with (scripts/mac-sign.js), so every build has
# the same designated requirement and macOS keeps its microphone/camera/screen permissions across updates.
# The owner (or the coordinating session at the owner's OK) runs it by hand, once: never an agent inside a transcript.
# It pipes the two values straight into the GitHub environment "mac-signing" (deployment policy: branch main, tags v*;
# release.yml's build job reads it only for the mac on those refs) and prints only the certificate's SHA-1:
#   MAC_SIGN_P12       the certificate and its private key, a base64 .p12
#   MAC_SIGN_PASSWORD  the .p12's password
# Nothing is kept: the key lives only in the secret. A new certificate means one more permission prompt and a manual
# download for every Mac user, so don't regenerate it without need. Usage: sh scripts/mac-sign-cert.sh [common name]
# Needs gh logged in with admin on the repo, and the environment to exist. Works with macOS's LibreSSL and OpenSSL 3+.
set -eu
name="${1:-Ping Floyd Signing}"
dir="$(mktemp -d)"
trap 'rm -rf "$dir"' EXIT
pw="$(openssl rand -hex 24)"
cat > "$dir/cert.cnf" <<EOF
[req]
distinguished_name = dn
x509_extensions = ext
prompt = no
[dn]
CN = $name
[ext]
basicConstraints = critical, CA:false
keyUsage = critical, digitalSignature
extendedKeyUsage = critical, codeSigning
EOF
# 30 years: a renewed certificate is a new identity to macOS (one more prompt)
openssl req -x509 -newkey rsa:2048 -nodes -sha256 -days 10950 -config "$dir/cert.cnf" \
  -keyout "$dir/key.pem" -out "$dir/cert.pem" 2>/dev/null
# 3DES/SHA-1 p12: what `security import` reads, from OpenSSL 3+ and macOS's LibreSSL alike
# (the password through the environment: argv is visible to every user's ps)
PF_P12_PW="$pw" openssl pkcs12 -export -inkey "$dir/key.pem" -in "$dir/cert.pem" -name "$name" \
  -keypbe PBE-SHA1-3DES -certpbe PBE-SHA1-3DES -macalg sha1 -passout env:PF_P12_PW -out "$dir/sign.p12"
# stdin, never argv or stdout: neither value may reach a terminal, a log or a process list
base64 < "$dir/sign.p12" | tr -d '\n' | gh secret set MAC_SIGN_P12 --env mac-signing -R YOLO-Music/ping-floyd
printf %s "$pw" | gh secret set MAC_SIGN_PASSWORD --env mac-signing -R YOLO-Music/ping-floyd
printf 'Certificate SHA-1 (the identity codesign uses): '
openssl x509 -in "$dir/cert.pem" -noout -fingerprint -sha1 | sed 's/.*=//; s/://g'
