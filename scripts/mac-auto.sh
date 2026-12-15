#!/usr/bin/env bash
# The automated part of .claude/notes/mac-test-plan.md §1, in its order, with logs and a summary. `--help`.
set -euo pipefail

usage() {
  cat <<'EOF'
Usage: scripts/mac-auto.sh [outdir] [--dry]

Runs, in order, from the repo root, each step's output in <outdir>/<n>-<step>.log (default outdir:
$TMPDIR/pf-mac-auto-<time>), going on after a failure, then writes <outdir>/summary.md (a table: step, result,
time, the log's last line) and exits 1 if any failed:
  npm test; cd server && npm test; PF_NATIVE_NULL=1 npm run e2e; SHOTS=<outdir>/shots npm run e2e:web;
  npm run perf; npm run latency; npm run monitor-latency
One run at a time (e2e hosts on port 7777 + PF_PORT_OFFSET). Takes ~20 min; allow the camera and Screen
Recording prompts on the first run. --dry prints the commands and runs nothing.
EOF
}

out='' dry=''
for a in "$@"; do
  case $a in
    -h|--help) usage; exit 0 ;;
    --dry) dry=1 ;;
    -*) echo "mac-auto: unknown option $a" >&2; exit 2 ;;
    *) out=$a ;;
  esac
done
t=${TMPDIR:-/tmp}
out=${out:-${t%/}/pf-mac-auto-$(date +%Y%m%d-%H%M%S)}
root=$(git rev-parse --show-toplevel)

STEPS=(
  "npm-test|npm test"
  "server-test|cd server && npm test"
  "e2e|PF_NATIVE_NULL=1 npm run e2e"
  "e2e-web|SHOTS='$out/shots' npm run e2e:web"
  "perf|npm run perf"
  "latency|npm run latency"
  "monitor-latency|npm run monitor-latency"
)

if [ -n "$dry" ]; then
  echo "would run in $root (logs in $out):"
  for s in "${STEPS[@]}"; do echo "  ${s#*|}"; done
  exit 0
fi

mkdir -p "$out/shots"
sum=$out/summary.md
{ echo "## Mac automated tests ($(date '+%Y-%m-%d %H:%M'), $(git -C "$root" rev-parse --short HEAD), $(sw_vers -productVersion 2>/dev/null || uname -s) $(uname -m))"
  echo; echo "| # | Step | Result | Time | Last line |"; echo "|---|---|---|---|---|"; } >"$sum"
n=0 failed=0
for s in "${STEPS[@]}"; do
  n=$((n + 1)); name=${s%%|*}; cmd=${s#*|}; log=$out/$n-$name.log
  echo "[$n/${#STEPS[@]}] $cmd"
  start=$SECONDS
  if (cd "$root" && bash -c "$cmd") >"$log" 2>&1; then res=pass; else res="**fail** (exit $?)"; failed=$((failed + 1)); fi
  last=$(grep -v '^[[:space:]]*$' "$log" | tail -1 | tr '|' '/' | cut -c1-120 || true)
  echo "| $n | \`$cmd\` | $res | $((SECONDS - start)) s | $last |" >>"$sum"
  echo "      $res: $last"
done
echo; cat "$sum"
[ "$failed" = 0 ]
