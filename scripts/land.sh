#!/usr/bin/env bash
# Bring a PR up to date with main and queue it to merge once its required checks pass. `scripts/land.sh --help`.
set -euo pipefail

usage() {
  cat <<'EOF'
Usage: scripts/land.sh <pr> [--wait] [--dry]

Checks the PR is open, not a draft, based on main and from this repo. In its worktree (found by `git worktree
list`, else a temporary one from scripts/wt.sh) it merges origin/main with --no-edit; on a conflict it stops
and lists the files (resolve them there, or `git merge --abort`). Then it pushes the branch (never main, never
--force) and runs `gh pr merge --auto --merge --match-head-commit <sha>`: GitHub merges only once the required
checks are green, and deletes the branch. Last it prints the PR body's unticked checklist boxes.
--wait  also watch `gh pr checks --watch` and report how it ended.
--dry   change nothing: print what it would do (the merge's conflicts come from `git merge-tree`).
EOF
}

die() { echo "land: $*" >&2; exit 1; }
pr='' wait='' dry=''
for a in "$@"; do
  case $a in
    -h|--help) usage; exit 0 ;;
    --wait) wait=1 ;;
    --dry) dry=1 ;;
    [0-9]*) pr=$a ;;
    *) die "unknown argument $a" ;;
  esac
done
[ -n "$pr" ] || { usage >&2; exit 2; }
run() { if [ -n "$dry" ]; then echo "would run: $*"; else "$@"; fi; }
here=$(cd "$(dirname "$0")" && pwd)

IFS=$'\t' read -r state draft base head cross oid < <(gh pr view "$pr" \
  --json state,isDraft,baseRefName,headRefName,isCrossRepository,headRefOid \
  --jq '[.state, .isDraft, .baseRefName, .headRefName, .isCrossRepository, .headRefOid] | @tsv')
[ "$state" = OPEN ] || die "#$pr is $state"
[ "$draft" = false ] || die "#$pr is a draft"
[ "$base" = main ] || die "#$pr is based on $base, not main"
[ "$cross" = false ] || die "#$pr comes from a fork: can't push its branch"
[ "$head" != main ] || die "#$pr's head is main"
echo "#$pr: $head at ${oid:0:7}"

git fetch -q origin
wt=$(git worktree list --porcelain | awk -v b="branch refs/heads/$head" '/^worktree /{w=substr($0,10)} $0==b{print w}')
temp=''
if [ -z "$wt" ]; then
  temp=1; wt=${PF_WT_DIR:-$HOME}/pf-${head//\//-}
  if [ -n "$dry" ]; then echo "would run: scripts/wt.sh add $head --base origin/$head"
  else "$here/wt.sh" add "$head" --base "origin/$head" >/dev/null
  fi
fi
echo "worktree: $wt${temp:+ (temporary)}"
# never merge in the main checkout: it may be running tests or the app
[ "$(cd "$wt" 2>/dev/null && pwd -P)" != "$(cd "$(git rev-parse --path-format=absolute --git-common-dir)/.." && pwd -P)" ] ||
  die "#$pr's branch $head is checked out in the main checkout ($wt): switch that back to main and re-run"
if [ -d "$wt" ]; then
  [ -z "$(git -C "$wt" status --porcelain)" ] || die "$wt has uncommitted changes"
  at=$(git -C "$wt" rev-parse HEAD)
  [ "$at" = "$oid" ] || die "$wt is at ${at:0:7} but #$pr's head is ${oid:0:7}: pull or push there first"
fi

if git merge-base --is-ancestor origin/main "$oid"; then
  echo "already up to date with origin/main"; sha=$oid
elif [ -n "$dry" ]; then
  if files=$(git merge-tree --write-tree --name-only "$oid" origin/main); then
    echo "would run: git -C $wt merge --no-edit origin/main  (merges cleanly)"
    echo "would run: git -C $wt push origin HEAD:refs/heads/$head"
  else
    echo "merging origin/main would conflict in:"; tail -n +2 <<<"$files" | sed '/^$/,$d; s/^/  /'
    exit 1
  fi
  sha='<the merge>'
else
  if ! git -C "$wt" merge --no-edit origin/main; then
    echo "conflicts in $wt (resolve and commit there, or git -C $wt merge --abort):" >&2
    git -C "$wt" diff --name-only --diff-filter=U | sed 's/^/  /' >&2
    exit 1
  fi
  sha=$(git -C "$wt" rev-parse HEAD)
  git -C "$wt" push origin "HEAD:refs/heads/$head"
fi

run gh pr merge "$pr" --auto --merge --match-head-commit "$sha"
if [ -n "$temp" ] && [ -z "$dry" ]; then "$here/wt.sh" rm "$head" >/dev/null && echo "removed the temporary worktree"; fi

if [ -n "$wait" ]; then
  if [ -n "$dry" ]; then echo "would run: gh pr checks $pr --watch"
  else
    sleep 10 # the push's checks take a moment to register
    if gh pr checks "$pr" --watch; then echo "checks passed"; else echo "checks failed: auto-merge waits (re-run the failed jobs, or push a fix)"; fi
    echo "#$pr is $(gh pr view "$pr" --json state --jq .state) (auto-merge lands a few seconds after the last check)"
  fi
fi

boxes=$(gh pr view "$pr" --json body --jq .body | tr -d '\r' | grep -E '^[[:space:]]*[-*] \[ \]' || true)
if [ -n "$boxes" ]; then echo "unticked in the PR body:"; echo "$boxes"; fi
