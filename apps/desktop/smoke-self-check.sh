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
 {"do": "wait", "window": "mixer", "label": "Add a voice input", "gone": true},
 {"do": "tap", "window": "mixer", "label": "Output: Null (test)"},
 {"do": "wait", "window": "mixer", "label": "Hear friends on Null (test)", "on": true},
 {"do": "key", "window": "mixer", "key": "escape", "ignored": true},
 {"do": "wait", "window": "mixer", "label": "Hear friends on Null (test)", "gone": true},
 {"do": "tap", "window": "mixer", "label": "Input 1 device: Default mic"},
 {"do": "wait", "window": "mixer", "label": "Input 1: use Null (test)"},
 {"do": "key", "window": "mixer", "key": "escape", "ignored": true},
 {"do": "wait", "window": "mixer", "label": "Input 1: use Null (test)", "gone": true},
 {"do": "tap", "window": "mixer", "label": "Input 1 device: Default mic"},
 {"do": "wait", "window": "mixer", "label": "Input 1: use Null (test)"},
 {"do": "key", "window": "mixer", "key": "tab"},
 {"do": "key", "window": "mixer", "key": "enter", "ignored": true},
 {"do": "wait", "window": "mixer", "label": "Input 1: use Null (test)", "gone": true},
 {"do": "tap", "window": "mixer", "label": "Input 1 device: Null (test)"},
 {"do": "wait", "window": "mixer", "label": "Input 1: use Null (test)"},
 {"do": "key", "window": "mixer", "key": "escape", "ignored": true},
 {"do": "wait", "window": "mixer", "label": "Input 1: use Null (test)", "gone": true},
 {"do": "key", "window": "mixer", "key": "enter", "ignored": true},
 {"do": "wait", "window": "mixer", "label": "Input 1: use Null (test)"},
 {"do": "key", "window": "mixer", "key": "escape", "ignored": true},
 {"do": "wait", "window": "mixer", "label": "Input 1: use Null (test)", "gone": true},
 {"do": "tap", "window": "mixer", "label": "Input 1 device: Null (test)"},
 {"do": "wait", "window": "mixer", "label": "Input 1: use Null (test)"},
 {"do": "tap", "window": "mixer", "label": "Input 1 hear"},
 {"do": "wait", "window": "mixer", "label": "Input 1 hear", "on": true},
 {"do": "wait", "window": "mixer", "label": "Input 1: use Null (test)", "gone": true},
 {"do": "tap", "window": "mixer", "label": "Input 1 hear"},
 {"do": "tap", "window": "mixer", "label": "Input 1 device: Null (test)"},
 {"do": "wait", "window": "mixer", "label": "Input 1: use Null (test)"},
 {"do": "tap", "window": "mixer", "label": "Input 1 device: Null (test)"},
 {"do": "wait", "window": "mixer", "label": "Input 1: use Null (test)", "gone": true},
 {"do": "key", "key": "f13", "ignored": true},
 {"do": "drag", "window": "mixer", "label": "Input 1 level", "nth": 0, "by": [0, 60]},
 {"do": "wait", "window": "mixer", "label": "Input 1 level", "nth": 0, "value": "−44.0 dB"},
 {"do": "shot", "window": "mixer", "path": "$out/dragged.png"},
 {"do": "tap", "window": "mixer", "label": "Input 1 level", "nth": 0, "count": 2},
 {"do": "wait", "window": "mixer", "label": "Input 1 level", "nth": 0, "value": "0.0 dB"},
 {"do": "tap", "window": "mixer", "label": "Input 1 gate: off"},
 {"do": "wait", "window": "mixer", "label": "Input 1 noise suppression Strong"},
 {"do": "shot", "window": "mixer", "path": "$out/settings.png"},
 {"do": "tap", "window": "mixer", "label": "Input 1 mute"},
 {"do": "wait", "window": "mixer", "label": "Input 1 mute", "on": true},
 {"do": "wait", "window": "mixer", "label": "Input 1 noise suppression Strong", "gone": true},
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
# Each of these must FAIL, and say why: a tool that passes a broken app is worse than none.
# must_fail <name> <words of the failure> <steps>
home_for_fail=
must_fail() {
  echo "$3" >"$out/$1.json"
  code=0
  HOME="${home_for_fail:-$(mktemp -d)}" "$app" --mute-audio --open-mixer --server ws://127.0.0.1:9 --smoke "$out/$1.json" >"$out/$1.log" 2>&1 || code=$?
  grep '^smoke:' "$out/$1.log" | cut -c1-200
  [ "$code" = 1 ] && grep -q "^smoke: FAIL: .*$2" "$out/$1.log" || { echo "self-check FAILED: $1 should fail, see $out/$1.log"; exit 1; }
}
# a strip's name scrolled up under the header: it's in the tree, and on screen by its bounds, but not to be seen
# (a window too short for the strips, so the console scrolls)
short=$(mktemp -d)
mkdir -p "$short/Library/Application Support/Ping Floyd Next"
echo '{"mixerWindow":"{\"display\":\"x\",\"x\":0,\"y\":0,\"w\":680,\"h\":260,\"maximized\":false}"}' \
  >"$short/Library/Application Support/Ping Floyd Next/mixer.json"
hidden='{"do": "scroll", "window": "mixer", "label": "Input 1 settings: Voice", "by": [0, -60]}'
home_for_fail=$short
must_fail scrolled-out "out of sight" "[$hidden,
 {\"do\": \"tap\", \"window\": \"mixer\", \"label\": \"Input 1 settings: Voice\", \"for\": 500}, {\"do\": \"quit\"}]"
must_fail drag-to-hidden "out of sight" "[$hidden,
 {\"do\": \"drag\", \"window\": \"mixer\", \"label\": \"Friends\", \"to\": {\"label\": \"Input 1 settings: Voice\"}, \"for\": 500}, {\"do\": \"quit\"}]"
home_for_fail=
must_fail drag-off-window "ends outside" '[{"do": "drag", "window": "mixer", "label": "Input 1 pan", "by": [0, 5000]}, {"do": "quit"}]'
must_fail unknown-step "unknown step" '[{"do": "tpa"}, {"do": "quit"}]'
must_fail never-seen "never seen" '[{"do": "wait", "label": "Nope", "gone": true, "for": 300}, {"do": "quit"}]'
must_fail never-a-window "no window" '[{"do": "wait", "window": "mixr", "label": "x", "gone": true, "for": 300}, {"do": "quit"}]'
must_fail type-nowhere "tap a field first" '[{"do": "type", "window": "mixer", "text": "q", "at": 1500}, {"do": "quit"}]'
must_fail key-nowhere "nothing took f13" '[{"do": "key", "key": "f13", "at": 1500}, {"do": "quit"}]'
# a room step in a copy that can't join fails the run instead of hanging it
must_fail no-room "not in the room" '[{"do": "voice", "for": 2000}]'
echo "self-check passed; pictures in $out"
