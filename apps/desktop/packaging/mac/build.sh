#!/usr/bin/env bash
# shellcheck disable=SC2086 # $archs splits into words on purpose
# Packs Ping Floyd Next for Mac (ADR-003, ADR-015): a universal .app, ad-hoc signed by vpk, and a DMG of it.
# Usage: apps/desktop/packaging/mac/build.sh <version> [extra cargo build args]
#   ARCHS=aarch64 for a quick one-arch local build. Without Xcode's Metal toolchain, pass
#   --features gpui_platform/runtime_shaders (CI's runners have the toolchain).
# Needs: the rustup targets for each arch, and vpk (`dotnet tool install -g vpk`). Output: target/pkg-mac/
# With MAC_SIGN_P12 (base64 .p12 from scripts/mac-sign-cert.sh) and MAC_SIGN_PASSWORD, it signs with today's self-signed
# "Ping Floyd Signing" certificate: one designated requirement for every build, so macOS keeps the mic/camera/screen
# grants across updates, and the app takes only updates signed alike (src/update/velopack.rs). Without them: ad-hoc.
set -euo pipefail
version=${1:?usage: build.sh <version, e.g. 0.0.1> [cargo args]}; shift
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../../../.." && pwd)
out=$root/target/pkg-mac
rm -rf "$out" && mkdir -p "$out/bin" "$out/dmg"
cd "$root"

archs=${ARCHS:-aarch64 x86_64}
bins=()
for arch in $archs; do
  cargo build --release --locked -p pf-desktop --target "$arch-apple-darwin" "$@"
  bins+=("target/$arch-apple-darwin/release/pf-desktop")
done
lipo -create -output "$out/bin/pf-desktop" "${bins[@]}"
sed "s/VERSION/$version/g" "$here/Info.plist" > "$out/Info.plist"

# The certificate goes into a temp keychain of our own, never the search list (as electron-builder does for today's app).
identity=- keychain=()
if [ -n "${MAC_SIGN_P12:-}" ]; then
  kc=$out/sign.keychain-db kcpw=$(openssl rand -hex 16)
  security create-keychain -p "$kcpw" "$kc"
  trap 'rm -f "$out/sign.p12"; security delete-keychain "$kc" 2>/dev/null || true' EXIT
  security set-keychain-settings "$kc" # no auto-lock mid-build
  security unlock-keychain -p "$kcpw" "$kc"
  base64 --decode <<<"$MAC_SIGN_P12" > "$out/sign.p12"
  security import "$out/sign.p12" -k "$kc" -P "$MAC_SIGN_PASSWORD" -T /usr/bin/codesign >/dev/null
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
  --plist "$out/Info.plist" --mainExe pf-desktop --signAppIdentity "$identity" ${keychain[@]+"${keychain[@]}"} \
  --signEntitlements "$here/next.entitlements" --noInst --packDir "$out/bin" --outputDir "$out/releases"

# The DMG holds the same .app vpk packed (with its updater inside), plus an Applications link to drag onto.
ditto -x -k "$out/releases/PingFloydNext-osx-Portable.zip" "$out/dmg"
ln -s /Applications "$out/dmg/Applications"
hdiutil create -volname "Ping Floyd Next" -srcfolder "$out/dmg" -format UDZO -ov "$out/PingFloydNext-$version.dmg"

# Self-check: signed and sealed, Next's own id, every arch, the mic/camera entitlements and never DYLD variables.
app="$out/dmg/Ping Floyd Next.app"
codesign --verify --deep --strict "$app"
[ "$(plutil -extract CFBundleIdentifier raw "$app/Contents/Info.plist")" = app.pingfloyd.next ]
lipo "$app/Contents/MacOS/pf-desktop" -verify_arch ${archs//aarch64/arm64}
ents=$(codesign -d --entitlements - --xml "$app" 2>/dev/null)
grep -q device.audio-input <<<"$ents"
if grep -q allow-dyld <<<"$ents"; then echo "DYLD variables must stay blocked" >&2; exit 1; fi
if [ "$identity" != - ]; then grep -q 'certificate leaf = H"' <<<"$(codesign -d -r- "$app" 2>&1)"; fi
echo "ok: $out/PingFloydNext-$version.dmg"
