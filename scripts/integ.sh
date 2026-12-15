#!/usr/bin/env bash
# Merge several PRs onto origin/main in a scratch worktree and test them together. `scripts/integ.sh --help`.
set -euo pipefail

usage() {
  cat <<'EOF'
Usage: scripts/integ.sh <name> <pr>... [--e2e] [--web] [--push] [--comment] [--out <dir>] [--dry]

Makes a scratch worktree ~/pf-integ-<name> (detached, from origin/main; scripts/wt.sh), merges each PR's head
branch with --no-ff in the order given, and stops at the first conflict with the PR number and files (it
never resolves one). Then `npm test`, and with --e2e `npm run e2e`, with --web `npm run e2e:web` (set your
own PF_PORT_OFFSET beside another run). Writes <out>/report.md (default out: $TMPDIR/pf-integ-<name>): each
PR's sha, each step's pass/fail counts and FAIL lines; logs beside it.
--push     push the result as branch integ-<name> (never main, never --force)
--comment  post the report as a comment on each PR
--dry      change nothing: print the PRs' heads and the commands
Remove the worktree after with: scripts/wt.sh rm integ-<name>
EOF
}

die() { echo "integ: $*" >&2; exit 1; }
name='' prs='' e2e='' web='' push='' comment='' dry='' out=''
while [ $# -gt 0 ]; do
  case $1 in
    -h|--help) usage; exit 0 ;;
    --e2e) e2e=1 ;; --web) web=1 ;; --push) push=1 ;; --comment) comment=1 ;; --dry) dry=1 ;;
    --out) out=${2:?--out needs a dir}; shift ;;
    -*) die "unknown option $1" ;;
    *) if [ -z "$name" ]; then name=$1; else prs="$prs $1"; fi ;;
  esac
  shift
done
[ -n "$name" ] && [ -n "$prs" ] || { usage >&2; exit 2; }
case $name in *[!A-Za-z0-9._-]*) die "name: letters, digits, . _ - only" ;; esac
here=$(cd "$(dirname "$0")" && pwd)
wt=${PF_WT_DIR:-$HOME}/pf-integ-$name
out=${out:-$(t=${TMPDIR:-/tmp}; echo "${t%/}")/pf-integ-$name}
report=$out/report.md

if [ -n "$dry" ]; then
  echo "would run: scripts/wt.sh add integ-$name --detach   ($wt)"
  for pr in $prs; do
    echo "would merge #$pr: $(gh pr view "$pr" --json headRefName,headRefOid --jq '"\(.headRefName) at \(.headRefOid[0:7])"') (git merge --no-ff)"
  done
  echo "would run: npm test${e2e:+; npm run e2e}${web:+; npm run e2e:web}   (logs and report in $out)"
  [ -z "$push" ] || echo "would run: git push origin HEAD:refs/heads/integ-$name"
  [ -z "$comment" ] || echo "would run: gh pr comment <each pr> --body-file $report"
  exit 0
fi

mkdir -p "$out"
"$here/wt.sh" add "integ-$name" --detach >/dev/null
{ echo "## Integration: $name"; echo; echo "On origin/main $(git -C "$wt" rev-parse --short HEAD)."; echo; echo "| PR | Branch | Head |"; echo "|---|---|---|"; } >"$report"
for pr in $prs; do
  IFS=$'\t' read -r head oid < <(gh pr view "$pr" --json headRefName,headRefOid --jq '[.headRefName, .headRefOid] | @tsv')
  git -C "$wt" fetch -q origin "$head"
  echo "| #$pr | $head | ${oid:0:7} |" >>"$report"
  if ! git -C "$wt" merge -q --no-ff --no-edit -m "integ: #$pr $head" "$oid"; then
    { echo; echo "**#$pr ($head) conflicts** with what came before it in:"; git -C "$wt" diff --name-only --diff-filter=U | sed 's/^/- /'; } >>"$report"
    git -C "$wt" merge --abort
    cat "$report"; die "#$pr conflicts; nothing tested ($report). scripts/wt.sh rm integ-$name when done"
  fi
done
"$here/wt.sh" link "integ-$name" >/dev/null # a merged lockfile change gets its own npm ci

{ echo; echo "| Step | Result | Pass | Fail |"; echo "|---|---|---|---|"; } >>"$report"
fails=''
step() { # step <label> <cmd...>
  local label=$1 log code pass fail; shift
  log=$out/${label// /-}.log
  echo "running $label (log: $log)"
  if (cd "$wt" && "$@") >"$log" 2>&1; then code=0; else code=$?; fi
  # node --test summary (ℹ pass N / # pass N) else the e2e's PASS/FAIL lines
  pass=$(sed -nE 's/^(ℹ|#) pass ([0-9]+)$/\2/p' "$log" | tail -1)
  fail=$(sed -nE 's/^(ℹ|#) fail ([0-9]+)$/\2/p' "$log" | tail -1)
  [ -n "$pass" ] || pass=$(grep -c '^PASS' "$log" || true)
  [ -n "$fail" ] || fail=$(grep -c '^FAIL' "$log" || true)
  echo "| $label | $([ "$code" = 0 ] && echo pass || echo "**fail** (exit $code)") | $pass | $fail |" >>"$report"
  if [ "$code" != 0 ]; then fails="$fails$label"$'\n'; fi
  grep -E '^(FAIL|not ok)|✖' "$log" | head -40 >"$log.fails" || true
}
step "npm test" npm test
[ -z "$e2e" ] || step "npm run e2e" npm run e2e
[ -z "$web" ] || step "npm run e2e:web" npm run e2e:web
for f in "$out"/*.log.fails; do
  if [ -s "$f" ]; then { echo; echo "FAIL lines from $(basename "$f" .log.fails):"; echo '```'; cat "$f"; echo '```'; } >>"$report"; fi
done

if [ -n "$push" ]; then git -C "$wt" push origin "HEAD:refs/heads/integ-$name"; { echo; echo "Pushed as \`integ-$name\`."; } >>"$report"; fi
if [ -n "$comment" ]; then for pr in $prs; do gh pr comment "$pr" --body-file "$report"; done; fi
cat "$report"
[ -z "$fails" ] || exit 1
