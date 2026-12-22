# Handoff: the rewrite moves to the Mac (2026-12-21)

You are the lead for Ping Floyd Next, the Rust rewrite, in a Claude Code session on the owner's Mac. The Windows session
stopped on purpose at a clean point: its work is merged into `rewrite`, or listed in the issues below. The owner needs
that PC back, so **no Windows builder is running, and you own every area**, not only the Mac parts.

## Start
1. `git fetch origin && git worktree add ../pf-next origin/rewrite`, and work from there. Leave whatever is in the main checkout alone.
2. Read, in this order:
   - this file
   - `rewrite-agents.md`: how the lead and the builders work
   - `rewrite-adr.md`: the decisions. It wins over every other note.
   - `.claude/skills/rewrite-task/SKILL.md`: what a builder does
3. Read the board, **#991**. It links the open work, one issue per area. `parity.md` lists every feature; an open box is not done.
4. Look at the newest Rewrite CI run (`gh run list --branch rewrite`). Fix a red one before anything else.
5. Build and test once (below) before you start builders, so you know what was broken before you.

The notes about today's app (`CLAUDE.md`, `architecture.md`, `mixer.md` and so on) describe the **Electron** app. Use them
for how a feature should behave, never as a map of the Rust code.

## What the owner wants
- **The order:** finish the open issues, run the function audit (#1125), take a last look at every screen (#1374), make a build for the owner to try.
- **A look close to Logic Pro** in the mixer and the jam room, with our own icons and words. "Logic" appears nowhere in the app.
- **It is a play-around app for a few friends.** No spell check and no more screen-reader work. Keep plain labels and keyboard use. Offer to cut polish nobody asked for; don't cut features on your own.
- **Decide open calls yourself,** then say what you decided. Ask only about money, secrets, org settings, releases, or deleting something you didn't make.
- **Short updates in plain words,** about every 30 minutes while work is running. The owner often reads them on a phone.
- **Pictures as you go.** Show visible changes in screenshots with made-up names only. The page is public, so look at every picture before adding it: https://claude.ai/artifact/VqohgTayW6e4jGQ2QfH956

## Rules that are easy to miss
- **At most 4 desktop builders and 1 web builder,** one area each, one PR per area. No watcher scripts, no auto-merge.
- **PRs into `rewrite` run no CI.** The builder's own checks are the gate; the lead merges at once with `gh pr merge N --merge`, tests the merged branch, and gets one review per PR. Findings go back to the builder that wrote it. CI runs after the merge: fix forward.
- **Never:** merge or push to `main`, release, start a production deploy, spend money (Cloudflare stays on the free plan), or send PRs, issues or forks to other repos.
- **Test copies run with `--mute-audio`** and bind 127.0.0.1 only. Ask before anything that plays through a real interface.
- **Licences:** only permissive ones in what ships (ADR-050).
- **`on-hold` issues are off limits.** `after-rewrite` ones are part of this work since 2026-12-21, in the order on the board (#991): one that replaces something unfinished is built once, the new way; the rest come after the port.
- **Keep the old app's folders as they are** on `rewrite`: `desktop/`, `renderer/`, `native/`, `scripts/`.

## Build and test on the Mac
Not run on a Mac by the Windows session. The commands are the ones CI's `rust-mac` and `package-mac` jobs use (`.github/workflows/rewrite.yml`).

```sh
rustup toolchain install          # the version comes from rust-toolchain.toml
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --no-fail-fast
cargo build -p pf-desktop -p pf-engine   # the app starts pf-engine from beside itself
ARCHS=aarch64 apps/desktop/packaging/mac/build.sh 0.0.1   # an installable build; needs vpk, see the script's header
```

- Without Xcode's Metal toolchain, add `--features gpui_platform/runtime_shaders` to the app's build.
- Give each builder its own `CARGO_TARGET_DIR`. The `D:/` and `E:/` paths in the notes are the owner's PC: use any folder outside the repo.
- GitHub's Mac runners are often busy, and `package-mac` was cancelled more than once for that alone. That is not a failure in the code.

## Now that there is a Mac
- **#1358** lists the checks only a real Mac can do. Do what you can yourself and leave the owner the ones that need ears, a real interface, System Settings or a friend.
- **macOS code written on Windows was only ever compiled by CI:** `pf-mac`, and the `cfg(target_os = "macos")` parts of `pf-audio-io`, `pf-capture` and `pf-desktop`. Run those parts for real first.

## What you can't do there
- **Windows-only code** (`pf-win`, WASAPI, ASIO) doesn't compile on a Mac. CI's `rust-windows` job checks it after each merge. Keep changes to it small.
- **Windows hands-on checks** stay on #959 for the owner's PC. That list is long: cut it down to what matters before you hand it over.

## The work that's left
One issue per area, one builder and one PR each. Every issue lists its rows, the files, and what done looks like.

| Order | Area | Issue | Notes |
|---|---|---|---|
| 1 | Engine and takes | #1396 | Opus. Its first item (two mics with the same name) comes before the mixer's |
| 1 | Jam room | #1400 | Findings of the review on #1398 first |
| 1 | Shell, chat and calls | #1399 | |
| 1 | Web app and phones | #1392 | |
| 2 | Mixer | #1395 | Starts once the first item of #1396 is merged |
| 3 | Function audit | #1125 | Each builder runs its own area's rows and posts one table |
| 3 | Look, last pass | #1374 | Every screen, dark and light, side by side |
| 3 | Real Mac checks | #1358 | |
| 4 | Hands-on checks | #959 | The owner's, on a finished build |

- **VST3 instruments** are #1387: the engine plays them (live, live keys and the bounce; `InsertSpec::Vst3 { instrument: true }` on a jam strip, `JamTrack::notes`, `Rack::render_notes`). The app's side is `views/jam/instrument.rs`; a song names its plug-in by VST3 class id, on either platform (`pf-core` `jam/instrument.rs`).
- **#1133 stays open** until the owner has tried the jam room.
- **Waiting on the owner:** the libwebrtc release (#983).
- **What was tested last** is on the board, #991, with the date and the commit.
