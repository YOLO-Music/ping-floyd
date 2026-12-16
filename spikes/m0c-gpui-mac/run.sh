#!/bin/sh
# Spike M0c (Mac): build and run every check; results land in results/. Silent: no sound is played.
# Needs an unlocked Mac with the display awake: GPUI paints only on display-link ticks.
set -e
cd "$(dirname "$0")"
swift screenstate.swift | tee results/screen-state.txt
grep -q 'locked: 1\|asleep: true' results/screen-state.txt && { echo "Screen locked or display asleep: unlock first."; exit 1; }
cargo build --release
for m in ime a11y windows drag scroll; do
  echo "== $m"; ./target/release/m0c $m > results/$m.txt 2>&1 || true; grep RESULT results/$m.txt || echo "$m: no result line"
done
M0C_NOANIM=1 ./target/release/m0c windows > results/windows-noanim.txt 2>&1 || true
