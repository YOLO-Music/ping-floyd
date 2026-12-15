#!/usr/bin/env bash
# Start a release once, and only from a green main. `scripts/release.sh --help`.
set -euo pipefail

usage() {
  cat <<'EOF'
Usage: scripts/release.sh patch|minor|major [--dry]

Refuses unless ci.yml's latest run on main's HEAD succeeded and main has changes/ fragments, or when a release
was already dispatched for that HEAD (recorded in .git/pf-release-dispatched, and any workflow_dispatch run of
release.yml on it). Then `gh workflow run release.yml -f bump=<bump>` and `gh run watch`. On a failure it
prints `gh run rerun <id> --failed` and stops: re-run the failed jobs, never dispatch again (that would bump
past the pushed version).
--dry  check everything, dispatch nothing.
EOF
}

die() { echo "release: $*" >&2; exit 1; }
bump='' dry=''
for a in "$@"; do
  case $a in
    -h|--help) usage; exit 0 ;;
    patch|minor|major) bump=$a ;;
    --dry) dry=1 ;;
    *) die "unknown argument $a" ;;
  esac
done
[ -n "$bump" ] || { usage >&2; exit 2; }

git fetch -q origin
head=$(git rev-parse origin/main)
echo "main is at ${head:0:7}: $(git log -1 --format=%s "$head")"

record="$(git rev-parse --path-format=absolute --git-common-dir)/pf-release-dispatched"
if grep -q "^$head " "$record" 2>/dev/null; then
  die "already dispatched for ${head:0:7}: $(grep "^$head " "$record")
  If Actions shows no release.yml run for it (the dispatch itself failed), delete those lines from $record and re-run."
fi
prior=$(gh run list -w release.yml -e workflow_dispatch -L 20 --json databaseId,headSha,status,conclusion \
  --jq ".[] | select(.headSha == \"$head\") | \"\(.databaseId) \(.status) \(.conclusion)\"")
[ -z "$prior" ] || die "release.yml was already dispatched on ${head:0:7} (run $prior): gh run rerun <id> --failed, never again"

ci=$(gh run list -w ci.yml -b main -c "$head" -L 1 --json databaseId,status,conclusion --jq '.[0] | select(.) | "\(.status) \(.conclusion) \(.databaseId)"')
[ -n "$ci" ] || die "no ci.yml run on ${head:0:7} yet"
read -r status conclusion ci_id <<<"$ci"
[ "$status" = completed ] || die "ci.yml run $ci_id on ${head:0:7} is $status: wait for it"
[ "$conclusion" = success ] || die "ci.yml run $ci_id on ${head:0:7} ended $conclusion"
echo "ci.yml run $ci_id: success"

frags=$(git ls-tree --name-only "$head" changes/ | grep -c '\.md$' || true)
[ "$frags" -gt 0 ] || die "no changes/*.md fragments on main: nothing to release"
echo "$frags changes/ fragment(s)"

if [ -n "$dry" ]; then echo "would run: gh workflow run release.yml -f bump=$bump, then gh run watch"; exit 0; fi

git fetch -q origin # main may have moved during the checks: --ref main would release a commit nobody checked
[ "$(git rev-parse origin/main)" = "$head" ] || die "main moved past ${head:0:7} during the checks: run again"
since=$(date -u +%Y-%m-%dT%H:%M:%SZ)
echo "$head $bump pending $since" >>"$record" # before the dispatch: a crash after it must not allow a second
gh workflow run release.yml --ref main -f "bump=$bump"
id=''
for _ in $(seq 30); do
  sleep 4
  id=$(gh run list -w release.yml -e workflow_dispatch -L 5 --json databaseId,headSha,createdAt \
    --jq "[.[] | select(.headSha == \"$head\" and .createdAt >= \"$since\")][0].databaseId // empty")
  [ -z "$id" ] || break
done
[ -n "$id" ] || die "dispatched, but no run showed up within 2 min: look in Actions (don't dispatch again)"
echo "$head $bump run $id $since" >>"$record"
echo "release run $id: $(gh run view "$id" --json url --jq .url)"
if gh run watch "$id" --exit-status; then
  echo "released: $(gh release view --json tagName,url --jq '"\(.tagName) \(.url)"')"
else
  echo "release run $id failed. Re-run its failed jobs (never dispatch again):" >&2
  echo "  gh run rerun $id --failed" >&2
  exit 1
fi
