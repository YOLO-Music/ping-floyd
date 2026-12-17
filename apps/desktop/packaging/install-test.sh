#!/usr/bin/env bash
# shellcheck disable=SC2016,SC2034 # check() evals its tests, single-quoted on purpose
# End-to-end test of install.sh (#964) on a Mac, against fake local releases: never GitHub, never /Applications.
# Two throwaway certificates in a temp keychain (the search list is put back), a tiny "Ping Floyd Next.app" signed with
# each and ad-hoc, served by a local HTTP server, installed into a temp folder. Run it alone: bash install-test.sh
set -Eeuo pipefail
failed='' # the last failing command; checks fail on purpose, so it's printed only if the test dies
trap 'failed="line $LINENO: $BASH_COMMAND"' ERR
here=$(cd "$(dirname "$0")" && pwd)
tmp=$(mktemp -d)
kc=$tmp/test.keychain-db kcpw=$(openssl rand -hex 16) server='' fails=0
searchlist=() # one keychain path per line, quotes stripped: paths can have spaces
while IFS= read -r line; do line=${line#*\"}; searchlist+=("${line%\"}"); done < <(security list-keychains -d user)
cleanup() {
  rc=$?
  [ "$rc" = 0 ] || [ -z "$failed" ] || echo "install-test: died at $failed" >&2
  [ -z "$server" ] || kill "$server" 2>/dev/null || true
  security list-keychains -d user -s "${searchlist[@]}"
  security delete-keychain "$kc" 2>/dev/null || true
  rm -rf "$tmp"
}
trap cleanup EXIT

security create-keychain -p "$kcpw" "$kc"
security set-keychain-settings "$kc"
security unlock-keychain -p "$kcpw" "$kc"
cert() { # name -> imports a self-signed code-signing certificate, prints its SHA-1
  printf '[req]\ndistinguished_name=dn\nx509_extensions=ext\nprompt=no\n[dn]\nCN=%s\n[ext]\nbasicConstraints=critical,CA:false\nkeyUsage=critical,digitalSignature\nextendedKeyUsage=critical,codeSigning\n' "$1" >"$tmp/$1.cnf"
  openssl req -x509 -newkey rsa:2048 -nodes -sha256 -days 1 -config "$tmp/$1.cnf" -keyout "$tmp/$1.key" -out "$tmp/$1.pem" 2>/dev/null
  openssl pkcs12 -export -inkey "$tmp/$1.key" -in "$tmp/$1.pem" -keypbe PBE-SHA1-3DES -certpbe PBE-SHA1-3DES -macalg sha1 \
    -passout pass:t -out "$tmp/$1.p12"
  security import "$tmp/$1.p12" -k "$kc" -P t -T /usr/bin/codesign >/dev/null
  openssl x509 -in "$tmp/$1.pem" -noout -fingerprint -sha1 | sed 's/.*=//; s/://g'
}
ours=$(cert "PF Test Ours") other=$(cert "PF Test Other")
security set-key-partition-list -S apple-tool:,apple: -s -k "$kcpw" "$kc" >/dev/null
# a CI runner's codesign finds the key only on the search list; this Mac's stays as it is (cleanup restores it)
[ -z "${CI:-}" ] || security list-keychains -d user -s "$kc" "${searchlist[@]}"

release() { # folder identity -> a release folder with the app signed by identity, zipped, and its checksum list
  local app="$tmp/build/$1/Ping Floyd Next.app"
  mkdir -p "$app/Contents/MacOS" "$tmp/www/$1"
  sed 's/VERSION/0.0.1/g' "$here/mac/Info.plist" >"$app/Contents/Info.plist"
  cp /bin/sleep "$app/Contents/MacOS/pf-desktop" # a stand-in that can stay open
  codesign -f -s "$2" --keychain "$kc" "$app"
  ditto -c -k --keepParent "$app" "$tmp/www/$1/PingFloydNext-osx-Portable.zip"
  (cd "$tmp/www/$1" && shasum -a 256 -- * >SHA256SUMS-osx.txt)
}
release good "$ours"
release other "$other"
release adhoc -
cp -R "$tmp/www/good" "$tmp/www/tampered"
echo 'tampered' >>"$tmp/www/tampered/PingFloydNext-osx-Portable.zip"

port=$((20000 + RANDOM % 20000))
python3 -m http.server "$port" --bind 127.0.0.1 --directory "$tmp/www" >/dev/null 2>&1 &
server=$!
disown
for _ in $(seq 50); do curl -fs -o /dev/null "http://127.0.0.1:$port/" && break; sleep 0.1; done

install() { # folder dest -> install.sh's output; its status in $status
  status=0
  out=$(PF_NEXT_BASE="http://127.0.0.1:$port/$1" PF_NEXT_DEST="$2" PF_NEXT_CERT="$ours" bash "$here/install.sh" 2>&1) || status=$?
}
check() { if eval "$2"; then echo "ok: $1"; else echo "FAIL: $1"$'\n'"$out"; fails=$((fails + 1)); fi; }
app="Ping Floyd Next.app"

install good "$tmp/Apps"
check "a release signed with our certificate installs" \
  '[ $status = 0 ] && codesign --verify --deep --strict "$tmp/Apps/$app" && [ "$(ls -A "$tmp/Apps")" = "$app" ]'
check "with no quarantine flag" '[ -d "$tmp/Apps/$app" ] && ! xattr -r "$tmp/Apps/$app" | grep -q quarantine'
install good "$tmp/Apps"
check "installing again replaces it and leaves nothing behind" '[ $status = 0 ] && [ "$(ls -A "$tmp/Apps")" = "$app" ]'

for bad in tampered:checksum other:signed adhoc:signed; do
  install "${bad%%:*}" "$tmp/Refused"
  check "${bad%%:*} release is refused, nothing installed" \
    '[ $status = 1 ] && grep -q "not installed:.*${bad#*:}" <<<"$out" && [ -z "$(ls -A "$tmp/Refused" 2>/dev/null)" ]'
done
install other "$tmp/Apps"
check "a refused update leaves the installed app alone" \
  '[ $status = 1 ] && codesign --verify -R="certificate leaf = H\"$ours\"" "$tmp/Apps/$app" && [ "$(ls -A "$tmp/Apps")" = "$app" ]'
"$tmp/Apps/$app/Contents/MacOS/pf-desktop" 30 &
running=$!
disown
install good "$tmp/Apps"
kill "$running"
check "an open Next isn't replaced" '[ $status = 1 ] && grep -q "is open. Quit it" <<<"$out" && [ "$(ls -A "$tmp/Apps")" = "$app" ]'
install missing "$tmp/Refused"
check "a missing release fails in plain words" '[ $status = 1 ] && grep -q "not installed: couldn.t download" <<<"$out"'

[ "$fails" = 0 ] && echo "all passed"
