# The rewrite's team: one main session and its subagents

How the rewrite (`rewrite-adr.md`) gets built from **a single Claude Code session window**: the main session ("the lead") plans and integrates, and subagents build. **The gate still holds:** none of this starts until the owner's go on #869.

The pieces:
- **`.claude/agents/rewrite-builder.md`:** a subagent that turns one issue into one PR into `rewrite`. It follows the skill below.
- **`.claude/agents/rewrite-reviewer.md`:** a subagent that gives one review per PR against the ADRs.
- **`.claude/skills/rewrite-task/SKILL.md`:** the builder's procedure, from start to PR to report.
- **General Rust help** is in the rust-skills plugin where it's installed (`/plugin install rust-skills@rust-skills` from the `actionbook/rust-skills` marketplace). Builders load `unsafe-checker`, `m07-concurrency` or `m10-performance` when their task needs them. The ADRs win over any plugin advice.

## 1. State lives on GitHub, not in the conversation
The lead's session runs for days and gets compacted, so nothing it needs may exist only in its context.
- **The work.** Issues labelled `rewrite`: one per task, each naming its ADRs, its parity rows, the files it **owns**, what it depends on, and its "done when". A `wave:N` label sets the order, and `rewrite:wip` marks a task with a builder on it.
- **Progress.** PRs into `rewrite`, and the ticks in `parity.md`.
- **Decisions.** Owner decisions go on #869, then into `rewrite-adr.md` by PR.
- **After a compaction, or in a new window,** the lead rebuilds its picture with three commands:

  ```
  gh issue list -l rewrite --state open
  gh pr list --base rewrite
  git log --oneline -20 origin/rewrite
  ```

## 2. The lead's loop
1. **Pick the wave.** Choose open `rewrite` issues whose dependencies have merged **or have an open PR to stack on**. Run **at most 6 builders at once on the Windows PC** (16 threads, 32 GB; measured 4% CPU with 5 running, since most of their time is waiting on CI; owner, 2026-12-16) and about 4 on the Mac. Builders still run only their own crates' checks, never the whole suite. No two running issues may own the same files. Two tasks that need the same file run one after the other.
   - **Don't wait on a merge: stack** (owner, 2026-12-16: merging was the bottleneck). A builder whose dependency is an open PR branches from that PR's branch and opens its PR with `--base` set to that branch (`gh stack`, `.claude/notes/release.md`). When the lower PR merges, GitHub retargets the upper one to `rewrite`. If the lower PR changes after review, the upper builder merges it in. **No auto-merge while a PR's base is another PR's branch**: it would merge into that branch, not `rewrite`. Queue auto-merge only after the retarget (branch auto-delete is on, so the retarget happens by itself).
   - **CI per PR is the fast set:** rust-lint, rust-windows, rust-wasm and proto-types are required (Linux and Windows runners, which are plentiful). rust-mac still runs on every PR but doesn't block: macOS runners are scarce, and Mac-only code is built on the real Mac by the Mac session before it's pushed. The installer builds (package-mac, package-windows) run after each merge into `rewrite` and on demand. `rewrite` isn't main and ships to nobody yet, so a red non-required job is fixed forward at once rather than gating merges (owner, 2026-12-16). A red one on `rewrite` is fixed forward at once, like any red `rewrite`.
2. **Interfaces first.** Before a wave fans out over a shared API (a platform trait, a view model, a `pf-proto` type), the lead lands that API alone, in one small PR, first. Builders never change a shared API on their own: they report the need, and the lead sequences it.
3. **Launch.** Start each builder with the Agent tool:
   - `subagent_type: rewrite-builder`, `isolation: worktree`, `run_in_background: true`.
   - The brief is short: the issue number and anything not already in the issue.
   - **Model:** Opus 5.6 (`claude-opus-5-6`) for audio, real-time code, FFI and C++, plug-ins, WebRTC and hard merges; Sonnet 5.6 (`claude-sonnet-5-6`, the builder's default) for the core, protocol, UI, web, tests and tooling. The versions are pinned in `.claude/agents/*.md`: update them there and here when a new one ships.
   - Label the issue `rewrite:wip`.
4. **While they run,** the lead doesn't poll. It writes the next wave's issues, answers builders' questions (SendMessage to that builder), and keeps the branch healthy (step 7).
5. **When a builder reports** (the format is in the skill), the lead sets auto-merge on the PR (`gh pr merge N --auto --merge`) and starts one `rewrite-reviewer` on it (Opus 5.6, background), in parallel. `rewrite` merges on green, without waiting for the review (owner, 2026-12-16: speed).
6. **When the review is back:**
   - Findings to fix go to **the same builder** through SendMessage, so it keeps its context. That's one fix round, as a follow-up PR if the first has already merged.
   - The lead files the builder's follow-ups as `rewrite` issues, removes `rewrite:wip` and closes the issue by hand (`Closes #N` only works on the default branch).
   - **Keep the builder's worktree until its review is back and fixed:** a builder whose worktree is deleted can't be resumed, so its fix round needs a fresh builder that lacks its context. Delete the worktree and branch only after that.
   - **No review loops:** a second round only for a real bug. Nits become issues.
6a. **Monitor every open PR into `rewrite` and fix it** (owner, 2026-12-16). The lead owns getting every PR merged, the Mac session's too, not just launching them. Keep a background watcher running while any PR is open: `gh pr list --base rewrite` with each PR's mergeable state and red or pending required checks. Act on each red one at once, without waiting to be asked:
   - **Conflict, or a check red from something `rewrite` changed** (e.g. `cannot update the lock file ... --locked` after two PRs both touched `Cargo.lock`): `gh pr update-branch N`. If that conflicts, the PR's builder merges `origin/rewrite`, or the lead does if the builder has finished.
   - **Code failure:** send the failing job's log lines to the PR's builder (resume it with SendMessage). If it has finished and the fix is small, the lead fixes it on the branch.
   - **Flaky runner:** `gh run rerun <run> --failed` once; a second failure is a real bug.
   - **Green with auto-merge off:** turn auto-merge on.
   - Report merges and anything stuck to the owner in a line or two; don't make them ask.
7. **Keep `rewrite` healthy.**
   - Merge `main` into `rewrite` at least weekly, and whenever a server or protocol PR lands.
   - Fix a red `rewrite` before starting anything new.
   - Merge conflicts are the lead's job, or an Opus 5.6 builder's for big ones.

## 3. Builds on one machine
- **Separate build folders, shared compiles.** Each worktree has its own `target/`, and `sccache` (a build-only tool) shares compiled dependencies between them: set `RUSTC_WRAPPER=sccache` once in the user's environment. Never point two worktrees at one `CARGO_TARGET_DIR`, because cargo's lock would make them wait on each other.
- **Big downloads once.** The libwebrtc prebuilt is downloaded once per machine, outside the repo (rewrite-adr.md ADR-014).
- **Local checks stay small.** Builders run fmt, clippy and the tests of the crates they touched. Full CI (every target, the web e2e, the installers) is CI's job.
- **Test copies run with `--mute-audio`.** Nothing plays through speakers, ever.

## 4. What only the owner does
- **Decisions:** the go, anything an ADR marks as the owner's call, and the merge decision after the comparison (ADR-004).
- **Checks that need ears, eyes or hardware:** latency by ear, a real interface, Logic-likeness screenshots, and a call with a friend. The lead gathers these into one batch per wave and asks in one message, never one question at a time.
- **The other OS.** The single session runs on one machine. The other OS gets its checks from CI's runner for that OS, plus the owner when hardware matters.

## 5. Scale and cost
- **Four builders is the ceiling.** It's not a target: small waves are fine.
- **Workflows only when the owner asks.** A wave of many near-identical tasks (porting 40 parity rows of one screen) may use the Workflow tool, but only when the owner asks for a workflow in their own words.
- **Clean up after every wave:** worktrees, branches, background processes.
