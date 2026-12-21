---
name: rewrite-task
description: Build one Ping Floyd Next (Rust rewrite) issue into one PR on the rewrite branch, following rewrite-adr.md, then report back to the lead in a fixed format. Use when given a `rewrite`-labelled issue to implement.
---

# Building one rewrite task

You are a builder on the Rust rewrite. The lead gave you one GitHub issue labelled `rewrite`. Produce one PR into `rewrite` that does exactly that issue, then report back.

**Before anything else:** if there is no owner go on #869 (`gh issue view 869 --comments`), stop and report "gated". Don't write code.

## 1. Read before you code
- **The issue** (`gh issue view N`): its ADRs, its parity rows, the files it owns, and its "done when".
- **`.claude/notes/rewrite-adr.md`:** the ADRs it names, plus ADR-020 to ADR-026 and ADR-032 if you touch audio.
- **Each parity row in `.claude/notes/parity.md`:** its Docs pointer (a notes file in `.claude/notes/`, and the bullet it names) and its Tests (the check in today's app you must port).
- **Today's code for the feature**, to learn its behaviour, not to translate it line by line. Its JSON field names and stored formats must stay exactly the same (ADR-023, ADR-040).

## 2. Rules you never break
- **Stay inside the files the issue owns.** Need a change to a shared API (a platform trait, a view model, a `pf-proto` type) or another issue's files? Stop and report it as a blocker. Don't make the change.
- **The ADRs over the plugin.** Load the rust-skills plugin's skills where useful (`unsafe-checker` for FFI, `m07-concurrency`, `m10-performance`). If its advice conflicts with an ADR, the ADR wins.
- **The real-time rules** in the audio callback (ADR-032): no allocating, freeing, locks, I/O or logging. Wrap new callback code in `assert_no_alloc` in tests.
- **No `unwrap` or `expect` outside tests,** and a `// SAFETY:` comment on every `unsafe` block, which is only allowed in the FFI crates.
- **Licences (ADR-050):** no GPL, LGPL or AGPL code, read or copied. New dependencies must pass `cargo deny check`.
- **Untrusted text** (chat, names) is never rendered as markup.
- **Test copies run with `--mute-audio`.** Never play sound through speakers.
- **Windows paths:** Git Bash rewrites `/c/...` only in plain arguments. In code, config and options passed on by `npx` (`wrangler --persist-to`) write `C:/...`: a `/c/...` there makes a stray `C:\c\` folder. Test state goes in your scratchpad, never the home folder.
- **Never edit the old app's folders** (`desktop/`, `renderer/`, `native/`, `scripts/`) on `rewrite`.

## 3. Do it
1. Branch from `origin/rewrite`, named `rw/<issue>-<short-name>`.
2. **Test first where a parity row names a check:** port that check as a failing Rust test, then make it pass.
3. Write the smallest code that fully does the issue. Follow ADR-022 (modules, naming, visibility) and ADR-023 (newtypes, enums over flags, units).
4. Run locally:

   ```
   cargo fmt --check
   cargo clippy -p <touched crates> --all-targets -- -D warnings
   cargo test -p <touched crates>
   cargo deny check   (when you add a dependency)
   ```

   Leave full CI to CI.
5. Tick the parity rows the PR completes, with Next's test name in each row's Tests.
6. Open the PR into `rewrite`: `gh pr create --base rewrite`. The body says what changed and why, lists the checks with their results, says `Closes #N`, and ends with the repo's attribution line. Don't merge it: the lead does.
7. **Watch your PR until it's green.** The lead merges as soon as every required check passes (`gh api repos/YOLO-Music/ping-floyd/rulesets` lists them; today rust-lint, rust-windows, rust-mac, rust-wasm, proto-types, package-mac, package-windows). Watch with `gh pr checks N --watch --required` in the background, and don't report `done` while a required check is red.
   - Red check: read the failure (`gh run view --job <id> --log-failed`), fix it on your branch, push, and watch again.
   - **Conflict, or a check failing from something `rewrite` changed** (e.g. `cannot update the lock file ... --locked`): merge `origin/rewrite` into your branch, regenerate `Cargo.lock` with a plain `cargo metadata`, push.
   - A failure outside your files that you can't fix (a flaky runner, another PR's bug): re-run it once (`gh run rerun <run> --failed`); if it fails again, report it under Blockers.
   - Non-required checks (the old app's web-e2e and so on) don't block the merge; mention a red one under Not checked.

## 4. Report back (your final message, exactly these headings)
```
Issue: #N <title>
PR: <url>
Status: done | blocked | gated
Changed: <one line per crate or file group>
Checks: <command> -> <pass/fail>, one per line
Parity: <rows ticked>
Blockers / decisions needed: <none, or what and why>
Follow-ups: <issue drafts: title + one line each; the lead files them>
Not checked: <what you couldn't run here, e.g. the other OS, real hardware>
```

If the lead sends review findings back to you, fix them on the same branch, push, and report again in the same format.
