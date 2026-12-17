#!/bin/sh
# Re-makes webrtc-sys/ and libwebrtc/ here: LiveKit's published crates (Apache-2.0) from crates.io, with
# patches/ applied (ADR-014). Run it after bumping the versions below (and `libwebrtc = "=…"` in crates/pf-rtc),
# then commit the result: the workspace's [patch.crates-io] points at these folders.
# Our patches stay in our repo (owner: no PRs, issues or forks on other projects).
set -e
cd "$(dirname "$0")"
SYS=webrtc-sys-0.4.0
LIB=libwebrtc-0.5.0
rm -rf webrtc-sys libwebrtc .changeset "$SYS" "$LIB"
for c in "$SYS" "$LIB"; do curl -sSfL "https://static.crates.io/crates/${c%-*}/$c.crate" | tar xz; done
mv "$SYS" webrtc-sys
mv "$LIB" libwebrtc
for p in patches/*.patch; do patch -p1 --no-backup-if-mismatch < "$p"; done
rm -rf .changeset # upstream's release notes, carried in the patches
