#!/usr/bin/env bash
# shellcheck disable=SC2015 # ok/no always succeed, so A && ok || no is safe here
# Self-test for scripts/wt.sh in a throwaway git repo (no network, no gh): `bash scripts/wt.test.sh`.
set -euo pipefail
[ "${1:-}" != --help ] || { echo "Usage: scripts/wt.test.sh   (self-test of wt.sh in a temp repo)"; exit 0; }

WT=$(cd "$(dirname "$0")" && pwd)/wt.sh
T=$(mktemp -d); trap 'rm -rf "$T"' EXIT
export PF_WT_DIR=$T GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@t GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@t
fails=0
ok() { echo "ok    $*"; }
no() { echo "FAIL  $*"; fails=$((fails + 1)); }
refuses() { # refuses <what> <cmd...>: must exit non-zero
  local what=$1; shift
  if "$@" >"$T/out" 2>&1; then no "$what (it ran)"; cat "$T/out"; else ok "$what: $(tail -1 "$T/out")"; fi
}

git init -q --bare "$T/origin.git"
git clone -q "$T/origin.git" "$T/main" 2>/dev/null
cd "$T/main"
git checkout -q -b main
printf 'node_modules/\nnative-monitor/engine/build/\n' >.gitignore
echo '{}' >package-lock.json; mkdir -p server native-monitor/engine; echo '{}' >server/package-lock.json
echo src >native-monitor/engine/pf-host.cpp
git add -A; git commit -qm init; git push -q origin main
mkdir -p node_modules/dep server/node_modules native-monitor/engine/build/out
echo keep >node_modules/dep/index.js; echo bin >native-monitor/engine/build/out/pf-host

# add: links, no pf-host build until stamped
"$WT" add one >"$T/out" 2>&1 || { cat "$T/out"; exit 1; }
[ -L "$T/pf-one/node_modules" ] && [ -f "$T/pf-one/node_modules/dep/index.js" ] && ok "add links node_modules" || no "add links node_modules"
[ -L "$T/pf-one/server/node_modules" ] && ok "add links server/node_modules" || no "add links server/node_modules"
[ ! -e "$T/pf-one/native-monitor/engine/build" ] && grep -q 'build pf-host here' "$T/out" && ok "unstamped build not linked" || no "unstamped build not linked"
[ -z "$(git -C "$T/pf-one" status --porcelain)" ] && ok "links don't show in git status" || no "links show in git status"

# stamp, then link picks the build up; a changed engine doesn't
"$WT" stamp >/dev/null
"$WT" link one >/dev/null
[ -L "$T/pf-one/native-monitor/engine/build" ] && ok "stamped build linked" || no "stamped build linked"
git -C "$T/pf-one" checkout -q -b eng-change 2>/dev/null; echo changed >>"$T/pf-one/native-monitor/engine/pf-host.cpp"
git -C "$T/pf-one" commit -qam eng
"$WT" link one >"$T/out"
[ ! -e "$T/pf-one/native-monitor/engine/build" ] && grep -q 'build pf-host here' "$T/out" && ok "other engine sources: build not linked" || no "other engine sources: build not linked"
git -C "$T/pf-one" checkout -q one; git -C "$T/pf-one" branch -q -D eng-change; "$WT" link one >/dev/null

# ls
"$WT" ls >"$T/out" 2>&1
grep -q "pf-one	one	-	links ok" "$T/out" && ok "ls: $(grep pf-one "$T/out")" || { no "ls"; cat "$T/out"; }

# rm refusals
echo dirty >"$T/pf-one/new.txt"
refuses "rm refuses uncommitted changes" "$WT" rm one
git -C "$T/pf-one" add new.txt; git -C "$T/pf-one" commit -qm wip
refuses "rm refuses an unpushed, unmerged branch" "$WT" rm one
git -C "$T/pf-one" push -q origin one 2>/dev/null
echo more >>"$T/pf-one/new.txt"; git -C "$T/pf-one" commit -qam more
refuses "rm refuses commits ahead of the upstream" "$WT" rm one
git -C "$T/pf-one" push -q origin one 2>/dev/null

# rm: pushed branch goes; the links' targets survive
"$WT" rm one >"$T/out" 2>&1 || { no "rm a pushed branch"; cat "$T/out"; }
[ ! -e "$T/pf-one" ] && ok "rm removed the worktree" || no "rm removed the worktree"
[ -f "$T/main/node_modules/dep/index.js" ] && [ -d "$T/main/server/node_modules" ] && [ -f "$T/main/native-monitor/engine/build/out/pf-host" ] && ok "link targets survive rm" || no "link targets survive rm"
git show-ref -q --verify refs/heads/one && no "branch one deleted" || ok "branch one deleted (-d)"

# a lockfile that differs gets its own npm ci (stubbed), not a link; a merged branch needs no upstream
git checkout -q -b lock; echo '{"x":1}' >package-lock.json; git commit -qam lock; git push -q origin lock 2>/dev/null; git checkout -q main
mkdir -p "$T/bin"; printf '#!/bin/sh\nmkdir -p node_modules; echo "npm $*" >node_modules/ran\n' >"$T/bin/npm"; chmod +x "$T/bin/npm"
PATH="$T/bin:$PATH" "$WT" add two --base origin/lock >/dev/null 2>&1
[ -d "$T/pf-two/node_modules" ] && [ ! -L "$T/pf-two/node_modules" ] && [ -f "$T/pf-two/node_modules/ran" ] && ok "differing lockfile: npm ci, no link" || no "differing lockfile: npm ci, no link"
[ -L "$T/pf-two/server/node_modules" ] && ok "same server lockfile: linked" || no "same server lockfile: linked"
git merge -q --no-edit lock; git push -q origin main 2>/dev/null; git branch -q --unset-upstream two 2>/dev/null || true
"$WT" rm two >"$T/out" 2>&1 && ok "rm a merged branch without upstream" || { no "rm a merged branch"; cat "$T/out"; }

# detached
"$WT" add three --detach >/dev/null 2>&1
grep -q "pf-three	(detached)" <<<"$("$WT" ls 2>/dev/null)" && ok "ls shows a detached worktree" || no "ls shows a detached worktree"
"$WT" rm three >/dev/null 2>&1 && [ ! -e "$T/pf-three" ] && ok "rm a detached worktree" || no "rm a detached worktree"
mkdir "$T/pf-four"; refuses "add refuses an existing path" "$WT" add four

echo; [ $fails -eq 0 ] && echo "all wt.sh checks passed" || { echo "$fails wt.sh check(s) failed"; exit 1; }
