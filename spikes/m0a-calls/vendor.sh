#!/bin/sh
# Copies libwebrtc 0.5.0 / webrtc-sys 0.4.0 from the cargo registry into vendor/ and applies patches/.
set -e
cd "$(dirname "$0")"
cargo fetch -q
R=$(ls -d "${CARGO_HOME:-$HOME/.cargo}"/registry/src/*/ | head -1)
rm -rf vendor && mkdir vendor
for c in webrtc-sys-0.4.0 libwebrtc-0.5.0; do cp -r "$R/$c" vendor/; patch -p1 -d "vendor/$c" < "patches/$c.diff"; done
