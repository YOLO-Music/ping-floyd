#!/usr/bin/env bash
# Check a published release's files, feeds and (on a Mac) its dmgs, read-only. `scripts/release-verify.sh --help`.
set -euo pipefail

usage() {
  cat <<'EOF'
Usage: scripts/release-verify.sh <version>      e.g. 0.3.0

Downloads release v<version> into a temp dir (deleted after) and checks: every installer package.json's build
config names (PingFloyd-<v>-<os>-<arch>.<ext>, from the tag's package.json) and every latest*.yml are there;
each yml's files match their sha512 (base64) and size, and its .sig verifies with the key the tag pins
(feed-sig.js; none pinned: a note). On a Mac, per dmg (attached read-only, never
installed): codesign --verify --deep --strict; the requirement has a `certificate leaf = H"…"` equal to the
previous release's same dmg; Info.plist has the mic, camera, audio capture and local network usage strings and
CFBundleShortVersionString = <version>; Contents/Resources/pf-host --scan ends with done (x64 through Rosetta
when it is installed). Exit 1 if any check fails.
EOF
}

case ${1:-} in -h|--help|'') usage; [ -n "${1:-}" ]; exit ;; esac
v=${1#v}
repo=$(gh repo view --json nameWithOwner --jq .nameWithOwner) # gh's default repo, as the other scripts use
dir=$(mktemp -d)
cleanup() {
  local m
  for m in "$dir"/mnt-*; do
    if [ -d "$m" ]; then hdiutil detach -quiet "$m" 2>/dev/null || hdiutil detach -quiet -force "$m" 2>/dev/null || true; fi
  done
  rm -rf "$dir"
}
trap cleanup EXIT
fails=0
ok() { echo "ok    $*"; }
bad() { echo "FAIL  $*"; fails=$((fails + 1)); }
note() { echo "note  $*"; }

echo "v$v: downloading into $dir"
gh release download "v$v" -R "$repo" -D "$dir/rel"
git fetch -q origin tag "v$v" 2>/dev/null || true

# The names electron-builder gives each target (AppImage says x86_64 for x64), and each OS's feed.
# shellcheck disable=SC2016 # ${version} etc. are electron-builder's template, not the shell's
expected=$(git show "v$v:package.json" | node -e '
  const b = JSON.parse(require("fs").readFileSync(0, "utf8")).build, v = process.argv[1];
  const ext = { dmg: "dmg", nsis: "exe", AppImage: "AppImage", zip: "zip", deb: "deb" };
  const feed = { mac: "latest-mac.yml", win: "latest.yml", linux: "latest-linux.yml" };
  for (const os of Object.keys(feed)) for (const t of b[os]?.target ?? []) {
    for (const a of t.arch) console.log(b.artifactName.replace("${version}", v).replace("${os}", os)
      .replace("${arch}", t.target === "AppImage" && a === "x64" ? "x86_64" : a).replace("${ext}", ext[t.target]));
    console.log(feed[os]);
  }' "$v" | sort -u)
for f in $expected; do
  if [ -f "$dir/rel/$f" ]; then ok "present: $f"; else bad "missing: $f"; fi
done

sha512() { openssl dgst -sha512 -binary "$1" | base64 | tr -d '\n'; }
for y in "$dir"/rel/latest*.yml; do
  while read -r url sum size; do
    f=$dir/rel/$url
    if [ ! -f "$f" ]; then bad "$(basename "$y") lists $url, not in the release"; continue; fi
    have=$(wc -c <"$f" | tr -d ' ')
    if [ "$have" = "$size" ]; then ok "$(basename "$y"): $url size $size"; else bad "$(basename "$y"): $url size $have, yml says $size"; fi
    if [ "$(sha512 "$f")" = "$sum" ]; then ok "$(basename "$y"): $url sha512"; else bad "$(basename "$y"): $url sha512 differs"; fi
  done < <(awk '/^  - url: /{u=$3} /^    sha512: /{s=$2} /^    size: /{print u, s, $2}' "$y")
done

# the signed feed (#252): each latest*.yml.sig against the public key the tag pins (feed-sig.js FEED_KEY)
key=$(git show "v$v:feed-sig.js" 2>/dev/null | sed -n "s/^const FEED_KEY = '\(.*\)';$/\1/p" || true)
for y in "$dir"/rel/latest*.yml; do
  if [ -z "$key" ]; then note "$(basename "$y"): v$v pins no feed key, signature not checked"; continue; fi
  # shellcheck disable=SC2016
  if [ -f "$y.sig" ] && node -e 'const c = require("crypto"), fs = require("fs"), [k, f] = process.argv.slice(1);
    process.exit(c.verify(null, fs.readFileSync(f), c.createPublicKey({ key: Buffer.from(k, "base64"), format: "der", type: "spki" }),
      Buffer.from(fs.readFileSync(`${f}.sig`, "utf8").trim(), "base64")) ? 0 : 1)' "$key" "$y"
  then ok "$(basename "$y").sig verifies"; else bad "$(basename "$y").sig missing or doesn't verify"; fi
done

if [ "$(uname)" != Darwin ]; then note "not a Mac: dmg checks skipped"; else
  prev=$(gh release list -R "$repo" --exclude-drafts --exclude-pre-releases -L 50 --json tagName,publishedAt \
    --jq "sort_by(.publishedAt) | reverse | (map(.tagName) | index(\"v$v\")) as \$i | if \$i then .[\$i + 1].tagName // empty else empty end")
  rosetta=''; if [ "$(uname -m)" = x86_64 ] || arch -x86_64 /usr/bin/true 2>/dev/null; then rosetta=1; fi
  attach() { mkdir -p "$2"; hdiutil attach -quiet -readonly -nobrowse -noautoopen -mountpoint "$2" "$1"; }
  detach() { hdiutil detach -quiet "$1" || hdiutil detach -quiet -force "$1"; }
  leaf() { codesign -d -r- "$1" 2>&1 | grep -oE 'certificate leaf = H"[0-9a-fA-F]+"' || true; }
  for dmg in "$dir"/rel/*.dmg; do
    d=$(basename "$dmg"); a=${d%.dmg}; a=${a##*-}
    mnt=$dir/mnt-$a
    attach "$dmg" "$mnt"
    app=$(echo "$mnt"/*.app)
    if codesign --verify --deep --strict "$app" 2>"$dir/cs"; then ok "$d: codesign --verify --deep --strict"; else bad "$d: codesign: $(cat "$dir/cs")"; fi
    l=$(leaf "$app")
    if [ -n "$l" ]; then ok "$d: $l"; else bad "$d: no certificate leaf in its requirement (ad-hoc?)"; fi
    if [ -z "$prev" ]; then note "$d: no earlier release to compare the leaf with"
    else
      gh release download "$prev" -R "$repo" -D "$dir/prev" -p "*-mac-$a.dmg"
      pm=$dir/mnt-prev-$a; attach "$dir"/prev/*-mac-"$a".dmg "$pm"
      pl=$(leaf "$(echo "$pm"/*.app)"); detach "$pm"; rm -f "$dir"/prev/*-mac-"$a".dmg
      if [ -z "$pl" ]; then note "$d: $prev's dmg has no certificate leaf (ad-hoc): nothing to match"
      elif [ "$pl" = "$l" ]; then ok "$d: same leaf as $prev"
      else bad "$d: leaf differs from $prev's ($pl): every Mac would ask for the mic again"
      fi
    fi
    plist=$app/Contents/Info.plist
    for k in NSMicrophoneUsageDescription NSCameraUsageDescription NSAudioCaptureUsageDescription NSLocalNetworkUsageDescription; do
      s=$(/usr/libexec/PlistBuddy -c "Print :$k" "$plist" 2>/dev/null || true)
      if [ -n "$s" ]; then ok "$d: $k"; else bad "$d: $k missing"; fi
    done
    sv=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$plist")
    if [ "$sv" = "$v" ]; then ok "$d: CFBundleShortVersionString $sv"; else bad "$d: CFBundleShortVersionString $sv, not $v"; fi
    if [ "$a" = x64 ] && [ -z "$rosetta" ]; then note "$d: no Rosetta: pf-host --scan skipped"
    else
      last=$(perl -e 'alarm 120; exec @ARGV' "$app/Contents/Resources/pf-host" --scan 2>/dev/null | tail -1 || true)
      if grep -q '"done"' <<<"$last"; then ok "$d: pf-host --scan ends with $last"; else bad "$d: pf-host --scan ended with: ${last:-nothing}"; fi
    fi
    detach "$mnt"
  done
fi

echo; if [ "$fails" = 0 ]; then echo "v$v: all checks passed"; else echo "v$v: $fails check(s) failed"; exit 1; fi
