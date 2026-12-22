#!/usr/bin/env bash
# shellcheck disable=SC2086 # $archs splits into words on purpose
# Packs Ping Floyd Next for Mac (ADR-003, ADR-015): a universal .app, ad-hoc signed by vpk, and a DMG of it.
# Usage: apps/desktop/packaging/mac/build.sh <version> [extra cargo build args]
#   ARCHS=aarch64 for a quick one-arch local build. Without Xcode's Metal toolchain, pass
#   --features gpui_platform/runtime_shaders (CI's runners have the toolchain).
# Needs: the rustup targets for each arch, vpk (`dotnet tool install -g vpk`) and cargo-about (../notices.sh).
# Output: target/pkg-mac/
# With MAC_SIGN_P12 (base64 .p12 from scripts/mac-sign-cert.sh) and MAC_SIGN_PASSWORD, it signs with today's self-signed
# "Ping Floyd Signing" certificate: one designated requirement for every build, so macOS keeps the mic/camera/screen
# grants across updates, and the app takes only updates signed alike (src/update/velopack.rs). Without them: ad-hoc.
set -euo pipefail
version=${1:?usage: build.sh <version, e.g. 0.0.1> [cargo args]}; shift
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../../../.." && pwd)
out=$root/target/pkg-mac built=${CARGO_TARGET_DIR:-target}
# vpk takes this half-made .app as it is: what isn't a program must be in Resources, or an update breaks the signature
bundle=$out/in/PingFloydNext.app
rm -rf "$out" && mkdir -p "$out/dmg" "$bundle/Contents/MacOS" "$bundle/Contents/Resources"
# The key reaches no child process (cargo's build scripts, vpk): unexported, only `security` gets it.
p12=${MAC_SIGN_P12:-} p12pw=${MAC_SIGN_PASSWORD:-}
unset MAC_SIGN_P12 MAC_SIGN_PASSWORD
cd "$root"

archs=${ARCHS:-aarch64 x86_64}
bins=() engines=() triples=()
for arch in $archs; do
  cargo build --release --locked -p pf-desktop --target "$arch-apple-darwin" "$@"
  # The audio engine's own process (#947), beside the app in Contents/MacOS: its child, so macOS counts its mic use
  # as the app's (NSMicrophoneUsageDescription), and vpk signs it with the app's identity and entitlements.
  cargo build --release --locked -p pf-engine --target "$arch-apple-darwin"
  bins+=("$built/$arch-apple-darwin/release/pf-desktop")
  engines+=("$built/$arch-apple-darwin/release/pf-engine")
  case $arch in aarch64) triples+=(mac-arm64-release) ;; x86_64) triples+=(mac-x64-release) ;; esac
done
lipo -create -output "$bundle/Contents/MacOS/pf-desktop" "${bins[@]}"
lipo -create -output "$bundle/Contents/MacOS/pf-engine" "${engines[@]}"
sed "s/VERSION/$version/g" "$here/Info.plist" > "$bundle/Contents/Info.plist"
"$here/../notices.sh" "$bundle/Contents/Resources/THIRD-PARTY-NOTICES.txt" "${triples[@]}"

# The certificate goes into a temp keychain of our own, kept off the search list.
identity=- keychain=()
if [ -n "$p12" ]; then
  kc=$out/sign.keychain-db kcpw=$(openssl rand -hex 16)
  # create-keychain adds it to the search list: put the list back at once, so nothing else ever finds the key
  searched=() # bash 3.2: no mapfile
  while IFS= read -r k; do k=${k#*\"}; searched+=("${k%\"}"); done < <(security list-keychains -d user)
  security create-keychain -p "$kcpw" "$kc"
  security list-keychains -d user -s ${searched[@]+"${searched[@]}"}
  trap 'rm -f "$out/sign.p12"; security delete-keychain "$kc" 2>/dev/null || true' EXIT
  security set-keychain-settings "$kc" # no auto-lock mid-build
  security unlock-keychain -p "$kcpw" "$kc"
  printf %s "$p12" | base64 --decode > "$out/sign.p12"
  security import "$out/sign.p12" -k "$kc" -P "$p12pw" -T /usr/bin/codesign >/dev/null
  rm "$out/sign.p12"
  security set-key-partition-list -S apple-tool:,apple: -s -k "$kcpw" "$kc" >/dev/null # codesign without a prompt
  # the SHA-1, not the name: the certificate is untrusted, so a lookup by name (find-identity -v) skips it
  identity=$(security find-identity -p codesigning "$kc" | sed -nE 's/.*\) ([0-9A-F]{40}) ".*/\1/p' | head -1)
  [ -n "$identity" ] || { echo "no code-signing identity in MAC_SIGN_P12: never ship ad-hoc by mistake" >&2; exit 1; }
  keychain=(--keychain "$kc")
fi

# Identity "-" is ad-hoc (codesign -s -). Either way the hardened runtime, as today's app; vpk signs its UpdateMac helper
# and the whole .app (--deep), so helpers inside get the same identity. The bundle id comes from Info.plist.
vpk pack --packId PingFloydNext --packVersion "$version" --packTitle "Ping Floyd Next" \
  --mainExe pf-desktop --signAppIdentity "$identity" ${keychain[@]+"${keychain[@]}"} \
  --signEntitlements "$here/next.entitlements" --noInst --packDir "$bundle" --outputDir "$out/releases"

# The DMG holds the same .app vpk packed (with its updater inside), plus an Applications link to drag onto.
ditto -x -k "$out/releases/PingFloydNext-osx-Portable.zip" "$out/dmg"
ln -s /Applications "$out/dmg/Applications"
hdiutil create -volname "Ping Floyd Next" -srcfolder "$out/dmg" -format UDZO -ov "$out/PingFloydNext-$version.dmg"

# Self-check: signed and sealed, Next's own id, every arch of both executables, the mic and plug-in entitlements on
# each and never DYLD variables, and the engine starting from inside the bundle.
app="$out/dmg/Ping Floyd Next.app"
codesign --verify --deep --strict "$app"
[ "$(plutil -extract CFBundleIdentifier raw "$app/Contents/Info.plist")" = app.pingfloyd.next ]
for exe in pf-desktop pf-engine; do
  lipo "$app/Contents/MacOS/$exe" -verify_arch ${archs//aarch64/arm64}
done
for code in "$app" "$app/Contents/MacOS/pf-engine"; do # the engine opens the device and loads plug-ins: same rights
  ents=$(codesign -d --entitlements - --xml "$code" 2>/dev/null)
  grep -q device.audio-input <<<"$ents"
  grep -q disable-library-validation <<<"$ents"
  if grep -q allow-dyld <<<"$ents"; then echo "DYLD variables must stay blocked" >&2; exit 1; fi
  if [ "$identity" != - ]; then grep -q 'certificate leaf = H"' <<<"$(codesign -d -r- "$code" 2>&1)"; fi
done
# The third-party notices (#983), in the DMG's app and the update package alike.
grep -q '^FFmpeg (LGPL' "$app/Contents/Resources/THIRD-PARTY-NOTICES.txt"
grep -q 'Resources/THIRD-PARTY-NOTICES.txt' <<<"$(unzip -Z1 "$out/releases/"*-full.nupkg)"
# It starts from the bundle: no arguments is a usage error, not a crash or a missing library.
started=$("$app/Contents/MacOS/pf-engine" 2>&1 || true)
grep -q -- '--shm is required' <<<"$started" || { echo "pf-engine didn't start: $started" >&2; exit 1; }
echo "ok: $out/PingFloydNext-$version.dmg"
