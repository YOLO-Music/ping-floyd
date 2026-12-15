## What changed and why


## Checklist
- [ ] Ponytail review of the diff (`/ponytail-review`), its findings fixed or answered here
- [ ] `npm test` passes
- [ ] The e2e shard that covers this change passes locally (its own `PF_PORT_OFFSET=<n>` beside another run, e.g. 2000 + n × 100); the full suites are CI's (web-e2e, e2e-linux). pf-host changes: its native checks locally (CI never builds it)
- [ ] Added a `changes/<branch>.md` fragment in plain words for friends (a few `- ` lines, optionally under a first line `New:`, `Better:` or `Fixed:`; none if friends won't notice the change); never mention Beth. CHANGELOG.md untouched: the release writes it from the fragments
- [ ] No Beth in docs: the easter egg stays out of CHANGELOG.md, the README and other user docs

Merging: `gh pr merge N --auto` joins the merge queue, which tests the PR on top of main, so don't merge main into the branch unless it conflicts.

<!-- Dev scripts (scripts/*.sh, each with --help; macOS and Git Bash):
- wt.sh add|rm|ls|link|stamp <name>: a worktree ~/pf-<name> sharing the main checkout's node_modules (and pf-host build once stamped); rm refuses unpushed work
- land.sh <pr> [--wait] [--dry]: push, queue `gh pr merge --auto --merge` (no main merge unless it conflicts)
- integ.sh <name> <pr>... [--e2e] [--web] [--push] [--comment]: several PRs merged and tested together, with a report
- release.sh patch|minor|major [--dry]: dispatch release.yml once, only from a green main with changes/ fragments
- release-verify.sh <version>: a published release's files, sha512s and (on a Mac) its dmgs' signatures, read-only
- mac-auto.sh [outdir] [--dry]: the Mac test plan's automated part with logs and a summary
-->
