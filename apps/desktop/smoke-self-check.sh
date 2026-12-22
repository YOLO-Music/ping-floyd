#!/bin/sh
# The smoke input steps' self-check (views/drive.rs): a real muted copy with its own data folder, the null device and
# no server. Taps, types, presses keys, drags, scrolls, and checks that a covered target fails.
#   apps/desktop/smoke-self-check.sh [folder for the pictures]
set -eu
cd "$(dirname "$0")/../.."
cargo build -p pf-engine -p pf-desktop --features pf-desktop/smoke
app="${CARGO_TARGET_DIR:-$PWD/target}/debug/pf-desktop"
out="${1:-$(mktemp -d)}"
mkdir -p "$out"
home=$(mktemp -d) # a fresh data folder each run
cat >"$out/steps.json" <<JSON
[
 {"do": "tap", "label": "Your name"},
 {"do": "type", "text": "Sam Rivers"},
 {"do": "key", "key": "backspace"},
 {"do": "wait", "label": "Your name", "value": "Sam River"},
 {"do": "key", "key": "cmd-a"},
 {"do": "type", "text": "Alex"},
 {"do": "wait", "label": "Your name", "value": "Alex"},
 {"do": "tap", "label": "Your name", "offset": [2, 10]},
 {"do": "tap", "label": "Your name", "offset": [200, 10], "mods": "shift"},
 {"do": "type", "text": "Kim"},
 {"do": "wait", "label": "Your name", "value": "Kim"},
 {"do": "tap", "window": "mixer", "label": "Input 1 mute"},
 {"do": "wait", "window": "mixer", "label": "Input 1 mute", "on": true},
 {"do": "wait", "window": "mixer", "label": "Input 1 level", "nth": 0, "disabled": true},
 {"do": "tap", "window": "mixer", "label": "Add input"},
 {"do": "tap", "window": "mixer", "label": "Add a voice input"},
 {"do": "drag", "window": "mixer", "label": "Input 1 level", "nth": 0, "by": [0, 60]},
 {"do": "wait", "window": "mixer", "label": "Input 1 level", "nth": 0, "value": "−43.5 dB"},
 {"do": "shot", "window": "mixer", "path": "$out/dragged.png"},
 {"do": "tap", "window": "mixer", "label": "Input 1 level", "nth": 0, "count": 2},
 {"do": "wait", "window": "mixer", "label": "Input 1 level", "nth": 0, "value": "0.0 dB"},
 {"do": "tap", "window": "mixer", "label": "Input 1 gate: off"},
 {"do": "scroll", "window": "mixer", "label": "Input 1 gate: off", "by": [0, -900]},
 {"do": "tap", "window": "mixer", "label": "Input 1 mute"},
 {"do": "wait", "window": "mixer", "label": "Input 1 mute", "on": true},
 {"do": "shot", "window": "mixer", "path": "$out/mixer.png"},
 {"do": "tap", "label": "Settings"},
 {"do": "shot", "path": "$out/main.png"},
 {"do": "tap", "label": "Join", "for": 500},
 {"do": "quit"}
]
JSON
# the last tap is under Settings: the run must stop there, and say why
code=0
HOME="$home" "$app" --mute-audio --open-mixer --server ws://127.0.0.1:9 --smoke "$out/steps.json" >"$out/log" 2>&1 || code=$?
grep '^smoke:' "$out/log"
[ "$code" = 1 ] && grep -q '^smoke: FAIL: step .*"Join" is covered' "$out/log" || { echo "self-check FAILED, see $out/log"; exit 1; }
# a room step in a copy that can't join fails the run instead of hanging it
echo '[{"do": "voice", "for": 2000}]' >"$out/room.json"
code=0
HOME="$home" "$app" --mute-audio --server ws://127.0.0.1:9 --smoke "$out/room.json" >"$out/room.log" 2>&1 || code=$?
grep '^smoke:' "$out/room.log"
[ "$code" = 1 ] && grep -q '^smoke: FAIL: step 1 .*not in the room' "$out/room.log" || { echo "self-check FAILED, see $out/room.log"; exit 1; }
echo "self-check passed; pictures in $out"
