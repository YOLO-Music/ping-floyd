#!/usr/bin/env bash
# Packs Ping Floyd Next for Windows (ADR-003, ADR-015): Velopack's Setup and update package, not signed. Run in Git Bash.
# Usage: apps/desktop/packaging/win/build.sh <version, e.g. 0.0.1>
#   PF_NEXT_SERVER=wss://next.shittydev.com for a build that opens on the test site instead of the real server.
# Needs vpk (`dotnet tool install -g vpk --version <the velopack crate's>`), or VPK="dotnet <folder>/vpk.dll",
# and cargo-about (../notices.sh).
# Output: target/pkg-win/releases/, with PingFloydNext-win-Setup.exe and SHA256SUMS-win.txt (install.ps1 checks it).
set -euo pipefail
version=${1:?usage: build.sh <version, e.g. 0.0.1>}
here=$(cd "$(dirname "$0")" && pwd)
cd "$here/../../../.."
out=target/pkg-win built=${CARGO_TARGET_DIR:-target}/release
rm -rf "$out" && mkdir -p "$out/bin"
cargo build --release --locked -p pf-desktop -p pf-engine
# vpk packs a whole folder, so give it just the app and its audio engine (found beside it)
cp "$built/pf-desktop.exe" "$built/pf-engine.exe" "$out/bin/"
"$here/../notices.sh" "$out/bin/THIRD-PARTY-NOTICES.txt" win-x64-release
# shellcheck disable=SC2086 # VPK may be two words
${VPK:-vpk} pack --packId PingFloydNext --packVersion "$version" --runtime win-x64 --packTitle "Ping Floyd Next" \
  --mainExe pf-desktop.exe --icon "$here/icon.ico" --packDir "$out/bin" --outputDir "$out/releases"
# the glob expands before the redirect makes the list, so the list leaves itself out
cd "$out/releases" && sha256sum -- * > SHA256SUMS-win.txt
