#!/usr/bin/env bash
# shellcheck disable=SC2086 # $archs splits into words on purpose
# Packs Ping Floyd Next for Mac (ADR-003, ADR-015): a universal .app, ad-hoc signed by vpk, and a DMG of it.
# Usage: apps/desktop/packaging/mac/build.sh <version> [extra cargo build args]
#   ARCHS=aarch64 for a quick one-arch local build. Without Xcode's Metal toolchain, pass
#   --features gpui_platform/runtime_shaders (CI's runners have the toolchain).
# Needs: the rustup targets for each arch, and vpk (`dotnet tool install -g vpk`). Output: target/pkg-mac/
set -euo pipefail
version=${1:?usage: build.sh <version, e.g. 0.0.1> [cargo args]}; shift
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../../../.." && pwd)
out=$root/target/pkg-mac
rm -rf "$out" && mkdir -p "$out/bin" "$out/dmg"
cd "$root"

archs=${ARCHS:-aarch64 x86_64}
bins=() engines=()
for arch in $archs; do
  cargo build --release --locked -p pf-desktop --target "$arch-apple-darwin" "$@"
  # The audio engine's own process (#947), beside the app in Contents/MacOS: its child, so macOS counts its mic use
  # as the app's (NSMicrophoneUsageDescription), and vpk signs it with the app's identity and entitlements.
  cargo build --release --locked -p pf-engine --target "$arch-apple-darwin"
  bins+=("target/$arch-apple-darwin/release/pf-desktop")
  engines+=("target/$arch-apple-darwin/release/pf-engine")
done
lipo -create -output "$out/bin/pf-desktop" "${bins[@]}"
lipo -create -output "$out/bin/pf-engine" "${engines[@]}"
sed "s/VERSION/$version/g" "$here/Info.plist" > "$out/Info.plist"

# Identity "-" is ad-hoc (codesign -s -), with the hardened runtime, as today's app. The bundle id comes from Info.plist.
vpk pack --packId PingFloydNext --packVersion "$version" --packTitle "Ping Floyd Next" \
  --plist "$out/Info.plist" --mainExe pf-desktop --signAppIdentity - --signEntitlements "$here/next.entitlements" \
  --noInst --packDir "$out/bin" --outputDir "$out/releases"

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
done
# It starts from the bundle: no arguments is a usage error, not a crash or a missing library.
started=$("$app/Contents/MacOS/pf-engine" 2>&1 || true)
grep -q -- '--shm is required' <<<"$started" || { echo "pf-engine didn't start: $started" >&2; exit 1; }
echo "ok: $out/PingFloydNext-$version.dmg"
