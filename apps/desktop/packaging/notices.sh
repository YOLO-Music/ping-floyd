#!/usr/bin/env bash
# Writes the third-party notices the packaged app ships (#983), after the release build whose libwebrtc it names.
# Usage: notices.sh <output file> <libwebrtc triple>...   (mac-arm64-release, mac-x64-release, win-x64-release)
# Needs: cargo install cargo-about --version 0.9.3 --locked --features cli
set -euo pipefail
out=${1:?usage: notices.sh <output file> <libwebrtc triple>...}; shift
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../../.." && pwd)
target=${CARGO_TARGET_DIR:-$root/target}
sys_build=$root/third_party/livekit/webrtc-sys-build/src/lib.rs
die() { echo "notices: $*" >&2; exit 1; }
rule() { printf '\n===============================================================================\n%s\n===============================================================================\n\n' "$1"; }

# FFmpeg's revision is for this LiveKit build only: its workflow (2026-12-02) built webrtc-sdk/webrtc m150_release at
# a6e44487fb2a, whose DEPS pins this commit. A new WEBRTC_TAG needs it established again.
tag=webrtc-a6e4448
ffmpeg=ad41607c61898cf7150e0fb20fe4bbabd44922a3
grep -q "WEBRTC_TAG: &str = \"$tag\"" "$sys_build" || die "WEBRTC_TAG moved from $tag: update the FFmpeg source here"

# the list covers every platform's crates, and the build fetched only this one's (cargo-about runs offline)
cargo fetch --locked --manifest-path "$root/Cargo.toml" >&2

licences=() # each target's libwebrtc LICENSE.md, from the very copy that was linked
for triple in "$@"; do
  if [ -n "${LK_CUSTOM_WEBRTC:-}" ]; then
    f=$LK_CUSTOM_WEBRTC/LICENSE.md
    ! grep -q '^# ffmpeg' "$f" || die "a custom libwebrtc with FFmpeg: its source isn't known here"
  else
    pin=$(sed -nE "s/.*\(\"$triple\", \"([0-9a-f]{16}).*/\1/p" "$sys_build")
    [ -n "$pin" ] || die "no pin for $triple"
    f=$(find "$target" -path "*/livekit/$triple-$tag-$pin/$triple/LICENSE.md" -print 2>/dev/null | sed -n 1p)
  fi
  [ -f "$f" ] || die "no libwebrtc LICENSE.md for $triple under $target (build first)"
  licences+=("$f")
done

{
  echo "Ping Floyd: third-party notices"
  echo
  echo "Ping Floyd's own source and build instructions: https://github.com/YOLO-Music/ping-floyd (branch rewrite)."
  echo "The app includes the Rust standard library (MIT or Apache-2.0) and the software listed below."

  if grep -q '^# ffmpeg' "${licences[@]}"; then
    rule "FFmpeg (LGPL 2.1 or later)"
    cat <<TEXT
This software uses libraries from the FFmpeg project (https://ffmpeg.org) under the GNU Lesser General Public License,
version 2.1 or later. They are part of the libwebrtc library built by LiveKit, which is linked into the app. FFmpeg is
configured without its GPL, version 3 and non-free parts. The full LGPL 2.1 text is in the FFmpeg entry of libwebrtc's
licence list below (that list is FFmpeg's whole set of licence files, so it also prints texts that don't apply here).

Exact source, with Chromium's build configuration (chromium/config/):
  https://chromium.googlesource.com/chromium/third_party/ffmpeg.git/+/$ffmpeg
  https://chromium.googlesource.com/chromium/third_party/ffmpeg.git/+archive/$ffmpeg.tar.gz
How libwebrtc was built from it:
  https://github.com/livekit/rust-sdks/tree/$tag/webrtc-sys/libwebrtc
  https://github.com/webrtc-sdk/webrtc/tree/a6e44487fb2a1bf9d6e741fe25cb21d21d478215

You may modify the app for your own use and reverse engineer it to debug such changes. To relink it with a changed
FFmpeg, build libwebrtc with the scripts above and build the app with LK_CUSTOM_WEBRTC set to the result.
TEXT
  fi

  i=0
  for triple in "$@"; do
    rule "libwebrtc ($triple) and what it contains"
    cat "${licences[$i]}"
    i=$((i + 1))
  done

  rule "Lucide icons"
  cat "$root/apps/desktop/assets/icons/LICENSE"
  rule "VST 3 SDK"
  cat "$here/notices/vst3-sdk.txt"
  rule "SQLite"
  echo "SQLite, built into the libsqlite3-sys crate, is in the public domain (https://sqlite.org/copyright.html)."

  # C code with further licence files inside its crate
  for name in aws-lc-sys ring; do
    # a Windows checkout has CRLF
    versions=$(tr -d '\r' < "$root/Cargo.lock" | awk -v n="name = \"$name\"" '$0 == n { getline; gsub(/"/, "", $3); print $3 }')
    [ -n "$versions" ] || die "no $name in Cargo.lock"
    for version in $versions; do
      for dir in "${CARGO_HOME:-$HOME/.cargo}"/registry/src/*/"$name-$version"; do
        [ -d "$dir" ] || die "$name $version isn't in the cargo registry"
        find "$dir" -maxdepth 3 \( -iname 'LICENSE*' -o -iname 'NOTICE*' \) | sort | while IFS= read -r f; do
          rule "$name $version: ${f#"$dir/"}"
          cat "$f"
        done
      done
    done
  done

  rule "Rust crates"
  cargo about generate --offline --locked --fail -c "$here/notices/about.toml" \
    -m "$root/apps/desktop/Cargo.toml" "$here/notices/about.hbs"
} > "$out"

# what must never be missing
if grep -q '^# ffmpeg' "${licences[@]}"; then
  grep -q 'Version 2.1, February 1999' "$out" || die "no LGPL 2.1 text"
fi
grep -q 'used by:' "$out" || die "no Rust crates listed"
echo "notices: $out ($(wc -l < "$out") lines)"
