#!/usr/bin/env bash
# Installs Ping Floyd Next on a Mac (#964), beside today's Ping Floyd, which it never touches:
#   curl -fsSL https://raw.githubusercontent.com/YOLO-Music/ping-floyd/rewrite/apps/desktop/packaging/install.sh | bash
# It downloads the newest next-v* release's app from our GitHub Releases, checks its SHA-256 against the release's
# SHA256SUMS-osx.txt and its signature against our "Ping Floyd Signing" certificate, then puts "Ping Floyd Next.app" in
# /Applications (~/Applications when that isn't writable). curl sets no quarantine flag, so Gatekeeper doesn't ask.
# Never sudo. Test hooks (install-test.sh): PF_NEXT_BASE (a release folder URL; skips the GitHub lookup),
# PF_NEXT_DEST (the Applications folder), PF_NEXT_CERT (the certificate's SHA-1).
set -euo pipefail

# All in a function run on the last line, so a download cut short runs nothing.
main() {
  local repo=YOLO-Music/ping-floyd name="Ping Floyd Next.app" zip=PingFloydNext-osx-Portable.zip sums=SHA256SUMS-osx.txt
  # The "Ping Floyd Signing" certificate's SHA-1 (.claude/notes/release.md, Mac signing): never an identifier alone
  local req="identifier \"app.pingfloyd.next\" and certificate leaf = H\"${PF_NEXT_CERT:-E3F242593AE31005D8A0F210F215C3E2E82AD404}\""
  local base=${PF_NEXT_BASE:-} proto='=https' tag='' app dest want have keep
  [ "$(uname -s)" = Darwin ] || fail "this installer is for macOS. On Windows, see apps/desktop/README.md."
  [ "$(id -u)" != 0 ] || fail "run it without sudo: it installs for you, and Next has to update itself."

  if [ -z "$base" ]; then
    # Newest first; drafts are hidden. shortcut: only the 100 newest releases, fine while Next ships often; #888's own feed when not
    tag=$(curl -fsSL --proto =https "https://api.github.com/repos/$repo/releases?per_page=100" |
      grep -oE '"tag_name": *"next-v[0-9][0-9.]*"' | head -1 | cut -d'"' -f4) || true
    [ -n "$tag" ] || fail "couldn't find a Ping Floyd Next release on GitHub. Check your internet and try again."
    base=https://github.com/$repo/releases/download/$tag
  else
    proto='=http,https'
  fi

  # globals, not locals: the EXIT trap runs after main returns
  work=$(mktemp -d) stage=''
  trap 'rm -rf "$work" ${stage:+"$stage"}' EXIT
  echo "Downloading Ping Floyd Next${tag:+ ${tag#next-v}}..."
  curl -fsSL --proto "$proto" -o "$work/$sums" "$base/$sums" || fail "couldn't download $sums from $base."
  curl -fL --proto "$proto" --progress-bar -o "$work/$zip" "$base/$zip" || fail "couldn't download $zip from $base."

  want=$(awk -v f="$zip" '{ n = $2; sub(/^\*/, "", n) } n == f { print tolower($1); exit }' "$work/$sums")
  [[ $want =~ ^[0-9a-f]{64}$ ]] || fail "the release's $sums has no SHA-256 for $zip."
  have=$(shasum -a 256 "$work/$zip" | cut -d' ' -f1)
  [ "$have" = "$want" ] || fail "the download doesn't match the release's checksum. It's damaged or was tampered with."

  mkdir "$work/x"
  ditto -x -k "$work/$zip" "$work/x" || fail "couldn't unpack $zip."
  app=$work/x/$name
  if [ -L "$app" ] || [ ! -d "$app" ]; then fail "$zip has no \"$name\" in it."; fi
  verify "$app" "$req"

  dest=${PF_NEXT_DEST:-}
  if [ -z "$dest" ]; then
    if [ -w /Applications ]; then dest=/Applications; else dest=$HOME/Applications; fi
  fi
  mkdir -p "$dest" || fail "couldn't make $dest."
  # macOS lets a running app be moved, and the old copy is deleted below: never from under a call
  if pgrep -f "$dest/$name/Contents/MacOS/" >/dev/null; then fail "Ping Floyd Next is open. Quit it and run this again."; fi
  # Staged beside the target, so the swap is two renames on one volume and a failure leaves the old app (or nothing)
  stage=$(mktemp -d "$dest/.pf-next-install.XXXXXX") || fail "can't write to $dest."
  ditto "$app" "$stage/$name" || fail "couldn't copy the app into $dest."
  verify "$stage/$name" "$req"
  if [ -e "$dest/$name" ] || [ -L "$dest/$name" ]; then
    mv "$dest/$name" "$stage/old.app" || fail "couldn't replace $dest/$name: check who owns it."
  fi
  if ! mv "$stage/$name" "$dest/$name"; then
    if [ -e "$stage/old.app" ] && ! mv "$stage/old.app" "$dest/$name"; then
      keep=$stage stage='' # the trap must not delete the only copy
      fail "couldn't move the app into $dest, nor put the old one back: it's at $keep/old.app."
    fi
    fail "couldn't move the app into $dest."
  fi
  echo "Installed Ping Floyd Next${tag:+ ${tag#next-v}} in $dest. Open it from there: it updates itself from now on."
}

verify() {
  local log
  if ! log=$(codesign --verify --deep --strict -R="$2" "$1" 2>&1); then
    fail "the app isn't signed by Ping Floyd's certificate. (codesign: ${log##*$'\n'})"
  fi
}

fail() {
  printf '\nPing Floyd Next was not installed: %s\n' "$*" >&2
  exit 1
}

main "$@"
