#!/usr/bin/env bash
# Worktrees for parallel PRs, sharing the main checkout's installs. `scripts/wt.sh --help`.
set -euo pipefail

# What a worktree borrows from the main checkout (symlinks), each next to the package-lock.json that decides it.
LINKS="node_modules server/node_modules"
STAMP=.pf-src-tree # in the pf-host build dir: `git rev-parse HEAD:<engine dir>` of the sources it was built from

usage() {
  cat <<'EOF'
Usage: scripts/wt.sh add <name> [--base <ref>] [--detach]
       scripts/wt.sh rm <name>
       scripts/wt.sh ls
       scripts/wt.sh link <name>
       scripts/wt.sh stamp

add    fetch, then `git worktree add ~/pf-<name> -b <name> <ref>` (default origin/main; an existing local branch
       <name> is checked out instead; --detach: no branch). Links node_modules and server/node_modules from the
       main checkout, or runs `npm ci` there when the worktree's package-lock.json differs. Links the pf-host build
       only when its stamp matches this worktree's engine sources; else says "build pf-host here".
rm     refuses on uncommitted changes, or on commits not pushed on a branch not merged into origin/main. Removes
       the links (never their targets), `git worktree remove` (no --force), `git branch -d` (never -D).
ls     every worktree: branch, its PR (gh), links ok or not.
link   redo add's links for an existing worktree (after a merge changed a lockfile).
stamp  after `npm run native:build` in this checkout: mark its pf-host build as built from HEAD's engine sources.

PF_WT_DIR: where worktrees go (default $HOME). To rebuild pf-host in a worktree, remove its build link first.
EOF
}

die() { echo "wt: $*" >&2; exit 1; }
export MSYS=winsymlinks:nativestrict # Git Bash: a real symlink or an error, never a silent copy

main_root() { (cd "$(git rev-parse --path-format=absolute --git-common-dir)/.." && pwd -P); }
wt_path() { echo "${PF_WT_DIR:-$HOME}/pf-${1//\//-}"; }
engine_dir() { # survives the native-monitor/ -> native/ rename
  local d
  for d in native/engine native-monitor/engine; do [ -d "$1/$d" ] && { echo "$d"; return; }; done
  return 1
}

# Untracked symlinks would show in `git status` (`node_modules/` in .gitignore matches only directories).
exclude_links() {
  local ex l
  ex="$(git rev-parse --path-format=absolute --git-common-dir)/info/exclude"
  mkdir -p "$(dirname "$ex")"; touch "$ex"
  for l in $LINKS native/engine/build native-monitor/engine/build; do
    grep -qxF "/$l" "$ex" || echo "/$l" >>"$ex"
  done
}

link_one() { # link_one <target> <link>
  local target=$1 p=$2
  if [ -L "$p" ]; then rm "$p"; elif [ -e "$p" ]; then echo "  $p exists (not a link): kept"; return; fi
  ln -s "$target" "$p" || die "can't symlink $p (Windows: turn on Developer Mode)"
  echo "  linked $p"
}

do_link() {
  local wt main l dir eng meng want have
  wt=$(wt_path "$1"); main=$(main_root)
  [ -d "$wt" ] || die "no worktree at $wt"
  [ "$wt" != "$main" ] || die "that is the main checkout"
  exclude_links
  for l in $LINKS; do
    dir=$(dirname "$l")
    if cmp -s "$wt/$dir/package-lock.json" "$main/$dir/package-lock.json"; then
      link_one "$main/$l" "$wt/$l"
    else
      if [ -L "$wt/$l" ]; then rm "$wt/$l"; fi
      echo "  $dir/package-lock.json differs from the main checkout: npm ci in $wt/$dir"
      (cd "$wt/$dir" && npm ci --no-audit --no-fund)
    fi
  done
  eng=$(engine_dir "$wt") || { echo "  no engine dir: pf-host skipped"; return 0; }
  meng=$(engine_dir "$main") || meng=$eng
  want=$(git -C "$wt" rev-parse "HEAD:$eng")
  have=$(cat "$main/$meng/build/$STAMP" 2>/dev/null || true)
  if [ "$want" = "$have" ]; then
    link_one "$main/$meng/build" "$wt/$eng/build"
  else
    if [ -L "$wt/$eng/build" ]; then rm "$wt/$eng/build"; fi
    echo "  build pf-host here (the main checkout's build is ${have:+from other sources}${have:-not stamped}): npm run native:build && scripts/wt.sh stamp"
  fi
}

do_add() {
  local name=$1 base=origin/main detach='' wt
  shift
  while [ $# -gt 0 ]; do
    case $1 in
      --base) base=${2:?--base needs a ref}; shift 2 ;;
      --detach) detach=1; shift ;;
      *) die "unknown option $1" ;;
    esac
  done
  wt=$(wt_path "$name")
  [ ! -e "$wt" ] || die "$wt already exists"
  git fetch -q origin
  if [ -n "$detach" ]; then git worktree add --detach "$wt" "$base"
  elif git show-ref -q --verify "refs/heads/$name"; then git worktree add "$wt" "$name"
  else git worktree add --no-track "$wt" -b "$name" "$base" # no upstream: push sets its own
  fi
  do_link "$name"
  echo "$wt"
}

wt_branch() { git -C "$1" symbolic-ref -q --short HEAD || true; }

do_rm() {
  local wt main br l eng up ahead
  wt=$(wt_path "$1"); main=$(main_root)
  [ -d "$wt" ] || die "no worktree at $wt"
  [ "$wt" != "$main" ] || die "won't remove the main checkout"
  [ -z "$(git -C "$wt" status --porcelain)" ] || die "$wt has uncommitted changes: commit, stash or discard them first"
  br=$(wt_branch "$wt")
  if [ -n "$br" ]; then
    git fetch -q origin
    if ! git merge-base --is-ancestor "$br" origin/main; then
      up=$(git for-each-ref --format='%(upstream:short)' "refs/heads/$br")
      if [ -z "$up" ] && git show-ref -q --verify "refs/remotes/origin/$br"; then
        up=origin/$br; git branch -q --set-upstream-to="$up" "$br" # so `branch -d` sees it pushed
      fi
      [ -n "$up" ] || die "$br isn't merged into origin/main and was never pushed: push it first"
      ahead=$(git rev-list "$up..$br") # its own line: a failed rev-list must stop here, not read as "nothing ahead"
      [ -z "$ahead" ] || die "$br has commits not pushed to $up: push them first"
    fi
  fi
  eng=$(engine_dir "$wt" || true)
  for l in $LINKS ${eng:+$eng/build}; do
    if [ -L "$wt/$l" ]; then rm "$wt/$l"; fi # the link only: never rm -r, never a trailing slash
  done
  git worktree remove "$wt"
  # -d can refuse a branch merged into origin/main but not the local main: the worktree is gone either way
  if [ -n "$br" ]; then git branch -d "$br" || echo "kept the branch $br: git branch -D $br once you're sure" >&2; fi
  echo "removed $wt"
}

do_ls() {
  local line wt br pr links l eng
  git worktree list --porcelain | while IFS= read -r line; do
    case $line in worktree\ *) wt=${line#worktree } ;; *) continue ;; esac
    br=$(wt_branch "$wt")
    pr=-
    if [ -n "$br" ]; then
      pr=$(gh pr list --head "$br" --state all --json number,state --jq '.[0] | select(.) | "#\(.number) \(.state)"' 2>/dev/null || true)
      pr=${pr:--}
    fi
    links=ok
    eng=$(engine_dir "$wt" || true)
    for l in $LINKS ${eng:+$eng/build}; do
      if [ -L "$wt/$l" ] && [ ! -e "$wt/$l" ]; then links="broken $l"
      elif [ ! -e "$wt/$l" ] && [ "$l" != "$eng/build" ]; then links="missing $l"
      fi
    done
    printf '%s\t%s\t%s\tlinks %s\n' "$wt" "${br:-(detached)}" "$pr" "$links"
  done
}

do_stamp() {
  local root eng
  root=$(git rev-parse --show-toplevel)
  eng=$(engine_dir "$root") || die "no engine dir"
  [ -d "$root/$eng/build" ] || die "no $eng/build: npm run native:build first"
  [ -z "$(git -C "$root" status --porcelain -- "$eng")" ] || die "$eng has uncommitted changes: the stamp would lie"
  git -C "$root" rev-parse "HEAD:$eng" >"$root/$eng/build/$STAMP"
  echo "stamped $eng/build ($(cat "$root/$eng/build/$STAMP"))"
}

case ${1:-} in
  add) [ $# -ge 2 ] || die "add needs a name"; shift; do_add "$@" ;;
  rm) [ $# -eq 2 ] || die "rm needs a name"; do_rm "$2" ;;
  ls) do_ls ;;
  link) [ $# -eq 2 ] || die "link needs a name"; do_link "$2" ;;
  stamp) do_stamp ;;
  -h|--help) usage ;;
  *) usage >&2; exit 2 ;;
esac
