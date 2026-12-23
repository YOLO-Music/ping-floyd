---
name: rewrite-task
description: Build one Ping Floyd Next (Rust rewrite) feature area into one PR on the rewrite branch, following rewrite-adr.md, then report back to the lead in a fixed format. Use when given `rewrite`-labelled issues to implement.
---

# Building one rewrite task

You are a builder on the Rust rewrite. The lead gave you one feature area: one or more GitHub issues labelled `rewrite`. Produce one PR into `rewrite` that does what they still leave open, then report back. Issue and parity text can be behind the code, so check `rewrite` before building something listed as missing.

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
- **Test copies run with `--mute-audio`,** each with its own `APPDATA`, and bind 127.0.0.1 only: the owner is using this PC, and other addresses pop a Windows Firewall prompt. Send input to your own windows only, and stop only processes you started, by PID.
- **Windows paths:** Git Bash rewrites `/c/...` only in plain arguments. In code, config and options passed on by `npx` (`wrangler --persist-to`) write `C:/...`: a `/c/...` there makes a stray `C:\c\` folder. Test state goes in your scratchpad, never the home folder.
- **Never edit the old app's folders** (`desktop/`, `renderer/`, `native/`, `scripts/`) on `rewrite`.

## 3. Do it
1. Branch from `origin/rewrite`, named `rw/<issue>-<short-name>`.
2. **Test first where a parity row names a check:** port that check as a failing Rust test, then make it pass.
3. Write the smallest code that fully does the issue. Follow ADR-022 (modules, naming, visibility) and ADR-023 (newtypes, enums over flags, units).
4. Run locally:

   ```
   git fetch origin && git merge origin/rewrite   (first: the checks count on the merged tip)
   cargo fmt --all --check
   cargo clippy --workspace --all-targets -- -D warnings
   cargo test -p <touched crates>
   cargo build -p pf-wasm --target wasm32-unknown-unknown   (when pf-core, pf-proto or pf-wasm changed)
   cargo run -p depcheck
   cargo deny check   (when you add a dependency)
   ```

   PRs into `rewrite` run no CI, so these are the gate.
5. Tick the parity rows the PR completes, with Next's test name in each row's Tests.
6. Open the PR into `rewrite`: `gh pr create --base rewrite`. The body says what changed and why, lists the checks with their results, names the issues, and ends with the attribution lines from your brief. Leave merging to the lead.
7. Stop your test processes. Keep the worktree until the lead says it's merged.

## Driving a test copy (`--smoke`)
`--smoke steps.json` scripts a `--mute-audio` copy: a JSON list, run in order. `apps/desktop/smoke-self-check.sh` is a working example. The input steps need a build with `--features pf-desktop/smoke` (never a release build) and run on macOS only. They go through GPUI's own event dispatch in our own windows, so they need no permission and can't reach the mouse or another app. The older room steps (chat, voice, jam-*, views/demo.rs) still wait for the room to be joined.

| `do` | fields |
|---|---|
| `tap` | `label`; `button: "right"`, `count: 2`, `mods: "cmd-shift"` |
| `hover` | `label`: the pointer goes there (hover looks) |
| `drag` | `label`; `to: {label, offset}` or `by: [x, y]`; `mods`; `hold: true` leaves the button down (a picture mid-drag) |
| `scroll` | `label`, `by: [x, y]` (negative `y` scrolls down) |
| `type` | `text`, into whatever has focus (tap it first) |
| `key` | `key`: `"enter"`, `"cmd-z"`, ...; fails when nothing takes it, unless `ignored: true` |
| `wait` | `label`; `value`, `on: true`, `disabled: true` or `gone: true` |
| `shot` | `path` (a PNG of the window) |
| `frames` | `path`, `at: [0, 40, 80]`: the step before it runs with the motion clock held, then one picture per ms (`{path}-{ms}.png`), locked screen or not. Then the clock runs and it prints how many frames the window still asks for 1 s later. GPUI's own `with_animation` (typing dots, shimmer) isn't held |
| `quit` | ends the run, exit code 0 |

- **A target** is an accessible label. A wrong one fails and lists every label in the window. Several with the same one: `nth`, from 0, in drawing order. `offset: [x, y]` from its top left, for canvases and the timeline.
- **`window`:** `main` (default), `song` (a popped-out song, whatever it's called), else a word in the title: `mixer`, a sharer's name.
- **Waiting:** every step waits up to 3 s for its target (`for`, ms). `at` (ms) delays a step.
- **A room step** (`chat`, `voice`, `jam-*`, ...) fails the run after 30 s out of the room (`for`, ms).
- **A new scrolling element** goes through `widgets::scroll`, or has `.accessibility_id(widgets::SCROLLS)` and a role: that's how a script knows what's out of sight.
- **Not reachable:** the OS's own parts (traffic lights, native file dialogs, the tray, the key window's ⌘W). Don't tap what opens a file dialog or a permission prompt.
- **Failing:** an unknown step (checked before the run starts), typing with no field focused, a `gone` for something never seen, or a target that's missing, disabled, covered, scrolled out of sight or outside the window (a drag's end too) stops the run with `smoke: FAIL: step N ...` and exit code 1.

## 4. Report back (your final message, exactly these headings)
```
Issue: #N <title>
PR: <url>
Status: done | blocked
Changed: <one line per crate or file group>
Checks: <command> -> <pass/fail>, one per line
Parity: <rows ticked>
Blockers / decisions needed: <none, or what and why>
Follow-ups: <issue drafts: title + one line each; the lead files them>
Not checked: <what you couldn't run here, e.g. the other OS, real hardware>
```

If the lead sends review findings back to you, fix them on the same branch, push, and report again in the same format.
