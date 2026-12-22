#!/bin/sh
# Re-makes webrtc-sys/, libwebrtc/ and webrtc-sys-build/ here: LiveKit's published crates (Apache-2.0) from crates.io,
# with patches/ applied (ADR-014, #983). Run it after bumping the versions below (and `libwebrtc = "=…"` in
# crates/pf-rtc), then commit the result: the workspace's [patch.crates-io] points at these folders.
# Every file a patch changes says so in a "Modified by Ping Floyd" line (Apache-2.0 §4(b)); the crates ship without
# the licence text, so LICENSE is copied into each (§4(a)).
# Our patches stay in our repo (owner: no PRs, issues or forks on other projects).
set -e
cd "$(dirname "$0")"
SYS=webrtc-sys-0.4.0
LIB=libwebrtc-0.5.0
BUILD=webrtc-sys-build-0.3.22
rm -rf webrtc-sys libwebrtc webrtc-sys-build .changeset "$SYS" "$LIB" "$BUILD"
for c in "$SYS" "$LIB" "$BUILD"; do curl -sSfL "https://static.crates.io/crates/${c%-*}/$c.crate" | tar xz; done
mv "$SYS" webrtc-sys
mv "$LIB" libwebrtc
mv "$BUILD" webrtc-sys-build
for p in patches/*.patch; do patch -p1 --no-backup-if-mismatch < "$p"; done
for c in webrtc-sys libwebrtc webrtc-sys-build; do cp LICENSE "$c/LICENSE"; done
