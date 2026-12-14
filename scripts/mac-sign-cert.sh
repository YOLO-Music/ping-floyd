#!/bin/sh
# Makes the self-signed code-signing certificate the mac release signs with (scripts/mac-sign.js), so every build has
# the same designated requirement and macOS keeps its microphone/camera/screen permissions across updates.
# Prints the two values to store as GitHub Actions secrets (Settings > Secrets and variables > Actions):
#   MAC_SIGN_P12       the certificate and its private key, a base64 .p12
#   MAC_SIGN_PASSWORD  the .p12's password
# Run it once and keep nothing else: the key lives only in the secret. A new certificate means one more permission
# prompt for every Mac user, so don't regenerate it without need. Usage: sh scripts/mac-sign-cert.sh [common name]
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
openssl pkcs12 -export -inkey "$dir/key.pem" -in "$dir/cert.pem" -name "$name" \
  -keypbe PBE-SHA1-3DES -certpbe PBE-SHA1-3DES -macalg sha1 -passout "pass:$pw" -out "$dir/sign.p12"
echo "MAC_SIGN_P12:"
base64 < "$dir/sign.p12" | tr -d '\n'
printf '\n\nMAC_SIGN_PASSWORD:\n%s\n\nCertificate SHA-1 (the identity codesign uses): ' "$pw"
openssl x509 -in "$dir/cert.pem" -noout -fingerprint -sha1 | sed 's/.*=//; s/://g'
