# The rewrite's team: one main session and its subagents

How the rewrite (`rewrite-adr.md`) gets built from **a single Claude Code session window**: the main session ("the lead") plans and integrates, and subagents build.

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
1. **Pick the wave.** Choose open `rewrite` issues whose dependencies have merged. Run **at most 4 builders on the Windows PC and 4 on the Mac**, one whole feature area each (owner, 2026-12-17: more of them conflicted on shared files and starved each other's builds). Bigger PRs beat many small ones. No two running issues may own the same files. Two tasks that need the same file run one after the other.
   - **PRs into `rewrite` run no CI** (owner, 2026-12-17). The builder's local checks (the skill's step 4) are the gate, and Rewrite CI runs after each push to `rewrite`: fix forward at once when it's red.
2. **Interfaces first.** Before a wave fans out over a shared API (a platform trait, a view model, a `pf-proto` type), the lead lands that API alone, in one small PR, first. Builders never change a shared API on their own: they report the need, and the lead sequences it.
3. **Launch.** Start each builder with the Agent tool:
   - `subagent_type: rewrite-builder`, `isolation: worktree`, `run_in_background: true`.
   - The brief is short: the issue numbers of its area, which files other builders are in, and anything not already in the issues.
   - **Model:** Opus 5.6 (`claude-opus-5-6`) for audio, real-time code, FFI and C++, plug-ins, WebRTC and hard merges; Sonnet 5.6 (`claude-sonnet-5-6`, the builder's default) for the core, protocol, UI, web, tests and tooling. The versions are pinned in `.claude/agents/*.md`: update them there and here when a new one ships.
   - Label the issue `rewrite:wip`.
4. **While they run,** the lead doesn't poll. It writes the next wave's issues, answers builders' questions (SendMessage to that builder), and keeps the branch healthy (step 7).
5. **When a builder reports** (the format is in the skill), the lead merges the PR at once if its checks passed and it merges cleanly: `gh pr merge N --merge --delete-branch`. If `rewrite` moved but there is no conflict, nothing is re-run. Then start one `rewrite-reviewer` on it (Opus 5.6, background) if it touches audio, `unsafe`, security or stored formats; merging doesn't wait for the review.
6. **When the review is back:**
   - Findings to fix go to **the same builder** through SendMessage, so it keeps its context. That's one fix round, as a follow-up PR if the first has already merged.
   - The lead files the builder's follow-ups as `rewrite` issues, removes `rewrite:wip` and closes the issue by hand (`Closes #N` only works on the default branch).
   - **Keep the builder's worktree until its review is back and fixed:** a builder whose worktree is deleted can't be resumed, so its fix round needs a fresh builder that lacks its context. Delete the worktree and branch only after that.
   - **No review loops:** a second round only for a real bug. Nits become issues.
   - On a conflict, the PR's builder merges `origin/rewrite` and re-runs its checks. No watcher scripts and no auto-merge (owner, 2026-12-17).
7. **Keep `rewrite` healthy.**
   - Merge `main` into `rewrite` at least weekly, and whenever a server or protocol PR lands.
   - Fix a red `rewrite` before starting anything new.
   - Merge conflicts are the lead's job, or an Opus 5.6 builder's for big ones.

## 3. Builds on one machine
- **Separate build folders, shared compiles.** Each builder sets its own `CARGO_TARGET_DIR` (on the owner's PC `D:/pf-target/<branch>`), and `sccache` shares compiled dependencies between them. Two worktrees on one target dir would wait on cargo's lock.
- **Big downloads once.** The libwebrtc prebuilt is downloaded once per machine, outside the repo (rewrite-adr.md ADR-014).
- **Local checks** are the skill's step 4. The old app's web e2e and the installers are CI's job.
- **Test copies run with `--mute-audio`.** Nothing plays through speakers, ever.

## 4. What only the owner does
- **Decisions:** the go, anything an ADR marks as the owner's call, and the merge decision after the comparison (ADR-004).
- **Checks that need ears, eyes or hardware:** latency by ear, a real interface, Logic-likeness screenshots, and a call with a friend. The lead gathers these into one batch per wave and asks in one message, never one question at a time.
- **The other OS.** The single session runs on one machine. The other OS gets its checks from CI's runner for that OS, plus the owner when hardware matters.

## 5. Scale and cost
- **Workflows only when the owner asks.** A wave of many near-identical tasks (porting 40 parity rows of one screen) may use the Workflow tool, but only when the owner asks for a workflow in their own words.
- **Clean up after every merge:** the worktree, its target dir, the branch, background processes.
