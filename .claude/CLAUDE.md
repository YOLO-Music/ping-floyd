# Ping Floyd: project context for Claude

A small Discord-style desktop app for a handful of friends (musicians). It has peer-to-peer voice, screen/app share, an input mixer and text chat. It runs on Mac and Windows from one Electron codebase (Linux desktop builds were dropped by the owner: Linux uses the web app; CI still runs the app's e2e on Linux). It started on a Mac; the owner may continue on a Windows PC, so this file is the handoff. The detailed history of what was measured and why is in `.claude/notes/history.md`. Read it before changing networking or audio code.

## Notes map: read before you touch these files
Notes files are not loaded automatically. Before you change an area's files, read its notes file in `.claude/notes/` (the details, and the rules learned the hard way, moved there from this file unchanged by `scripts/split-docs.js`).
- New here, or a change that crosses areas: `.claude/notes/architecture.md` (the folder layout and what each file does) and `.claude/notes/data.md` (where data lives: storage keys, Durable Object tables, chat.json)
- Calls, voice, share sound, screen share, camera, Clip that, voice channels, ringing a friend (`renderer/rtc.ts`, `sdp.ts`, `voice.ts`, `clip.ts`, `clip-ring.ts`, `desktop/main.ts`'s share handler): `.claude/notes/voice-call.md`
- The mixer and its strips, Listen, noise suppression, scenes (`renderer/mixer.js`, `native-strip.js`, `presets.js`, `noise-gate.js`, `app-audio.js`, the mix in `mix.ts` and `native-mix.ts`): `.claude/notes/mixer.md`
- The native guitar engine, TONE3000, effects, WASAPI/ASIO, the guitar track (`native/`, `desktop/native-host.ts`, `renderer/native-pick.ts`, `desktop/fx-install.ts`): `.claude/notes/native.md`
- The jam room, playing together, scheduled jams, Drive (`renderer/jam*.js`, `together.ts`, `events.ts`, `clock.ts`, `mp3.ts`, `desktop/jam-files.ts`, `desktop/export-file.ts`, `server/drive.ts`, the jam parts of `server/worker.ts`, `desktop/host.ts` and pf-host): `.claude/notes/jam.md`
- Chat, files, riffs, emoji, people, status, profiles, admins, rooms (`rooms.ts`, `connect.ts`'s `savedRooms`, `boot.js`), notifications, soundboard (`renderer/chat*.ts`, `files.ts`, `riff.ts`, `emoji.ts`, `people.ts`, `profiles.ts`, `dms.ts`, `me.ts`, `admin.ts`, `alerts.ts`, `soundboard.ts`, `shared/rules.ts`): `.claude/notes/chat.md`
- Accounts and synced settings (`server/accounts.ts`, the account code in the page): `.claude/notes/accounts.md`
- Updates, deploys, CI, builds, mac signing and Info.plist, releases, dependencies (`.github/`, `package.json`'s `build`, `desktop/main.ts`'s updater, `scripts/changelog.js`, `scripts/mac-sign*`, `server/` deploys): `.claude/notes/release.md`
- The web app on phones, the room connection and reconnect, keybinds, zoom (`renderer/app.ts`, `connect.ts`, `index.html`, `shortcuts.ts`, `keys.ts`, `server/worker.ts`): `.claude/notes/web.md`
- The room protocol (both servers): `.claude/notes/protocol.md`
- Tests, e2e, type checking, latency scripts, testing on Windows or a Mac (`test/`, `*.test.js`, `scripts/e2e.js`, `web-e2e.js`, `e2e-lib.js`, `latency.js`, `monitor-latency.js`, `check-*.js`, `typecheck.js`): `.claude/notes/tests.md` (on a Mac also `mac-test-plan.md`, `mac-findings.md`)
- The Rust rewrite (being built on `rewrite`; carrying it on, from any computer: start with `.claude/notes/mac-handoff.md`): `.claude/notes/rewrite.md`, the ADRs `rewrite-adr.md`, parity `parity.md`
- What is verified and what isn't: `.claude/notes/status.md`; ideas not started: `.claude/notes/backlog.md`; why the rules exist: `.claude/notes/history.md`

## What the owner wants
- **Open source under MIT** (owner, 2026-12-14), except pf-host (`native/`, AGPL-3.0, its own program).
- High-quality voice, with an optional stereo/music mode. Low latency matters: they play guitar.
- Share a screen or a single app, with resolution/framerate options and the app's sound.
- Basic text channels.
- **Rooms on a small room server** (`server/`, Cloudflare Workers, the owner's account, at `ping.shittydev.com`), so friends need nothing but the app. Hosting inside the app over Tailscale/LAN still works (type an IP instead of a room name). Keep the server on Cloudflare's free plan: a flood then means downtime, never a bill.
- A simple install for friends: one installer per OS.
- Prefer the `gh` CLI for GitHub work. Repo: https://github.com/YOLO-Music/ping-floyd (old `awgibson/ping-floyd` URLs redirect).
- **Issues labelled `on-hold` are off limits** (owner, 2026-12-16): future work that needs internal discussion first. Never plan, build, claim or open PRs for one, and don't pick it from the backlog, until the owner removes the label.
- **On a Mac?** Start with `.claude/notes/mac-test-plan.md`: what to run and look at there (much was only tested on Windows).
- Never push to `main`: it requires pull requests (the "main protec" ruleset, 0 approvals). Work on a branch, open a PR. Merges go through the **merge queue**: once review findings are fixed, run `gh pr merge N --auto`; GitHub tests the PR on top of the queue (ci.yml runs on `merge_group`) and merges it. Only the release button pushes to main: its ping-floyd-release GitHub App is the ruleset's bypass actor. A ruleset PUT through the API must include `bypass_actors`, or the bypass is dropped and releases break. The queue tests the PR on top of main, so don't merge main into your branch unless it conflicts. The rules cover every PR (the Mac session's, Dependabot's): all go through the same queue.
- **Pull requests** start from `.github/pull_request_template.md`: what changed and why, then a checklist (a ponytail review, `npm test`, `npm run e2e` (with your own `PF_PORT_OFFSET` beside another run), a `changes/` fragment, no Beth in docs). Nothing to install (no git hooks).
- **Let CI do the lifting** (owner, 2026-12-15): locally run `npm test`, the server tests and at most the one e2e shard that covers your change; the full `npm run e2e:web` / `npm run e2e` suites are CI's job (web-e2e and e2e-linux run on every PR). Agents working in parallel never each run whole suites on the owner's PC. Exception: pf-host (CI never builds it): run its native checks locally.
- **Releases are continuous** (`cd.yml`, `.claude/notes/release.md`): each main commit CI passes deploys (health check, auto rollback); one with `changes/` fragments releases a patch (repo variable `AUTO_RELEASE=off` pauses). Minor/major: the owner's Actions > Release > *Run workflow* (agents never run it). **If a release fails, *Re-run failed jobs* on that run**, never a second release of the same version.

## Key rules (each was learned the hard way; see history.md)
- **Test copies must run with `--mute-audio`.** An unmuted test copy once blasted a test tone through the owner's speakers. `scripts/e2e.js` already does this. Keep it that way for anything you launch.
- **No third-party code whose license gives anyone a claim on the app** (owner, strict): no GPL/LGPL/AGPL/commercial code copied, ported, translated or read for the app's own code; e.g. the MP3 encoder was written without looking at LAME, shine or lamejs (LGPL). A standard's numeric tables are facts: enter or compute them and note the source. (pf-host is its own AGPLv3 program: see Native guitar engine.) MPL-2.0 is fine anywhere, shipped code too (owner, 2026-12-16): its copyleft covers only its own files, so it gives no claim on the app. `scripts/license-check.js` gates production dependencies and `BUNDLED` (dev packages vendored into the app, with their dependencies).
- Render untrusted text (chat, names) with `textContent`, never `innerHTML`.
- The app window only shows our own page (`renderer/index.html`, not any `file:` URL: a file dropped on the window would load, an .html one with `window.pingFloyd`; files.ts also cancels `dragover`/`drop`): `desktop/main.ts` refuses other navigation and popups (`will-navigate`, `will-redirect`, `setWindowOpenHandler`), because any page loaded there gets `window.pingFloyd`. The only popups allowed are the mixer's, the song's and a screen share's own windows (`about:blank` named `pf-mixer`, `pf-jam` or `pf-share`, `POPS` options in desktop/main.ts): they get no preload (no `window.pingFloyd`: checked in the e2e) and never a page of its own (its `will-navigate`/`will-redirect` are refused, its own `setWindowOpenHandler` sends http(s) links to the browser, as the TONE3000 and free-effects links in the mixer need), and desktop/main.ts closes it when the app page starts loading or on a real quit. To open a link for the user, send it to `shell.openExternal` from main, never by navigating (issue #5).
- **The relay must never crash on bad input.** It listens on every network the host is on, not only Tailscale. Every socket has an `error` listener (an oversized message used to kill the host), and hosting needs a non-empty password.
- **Beth easter egg** (owner's request, a running joke Beth loves; keep it a surprise: not in CHANGELOG.md or user docs): `BETH` in `renderer/beth.ts` (tested in test/host.test.js) matches "beth is gay" and variations; a **live** `chat` message (never history, search or pins) gets a rainbow (`li.beth`), and `bethParty` in effects.ts shows confetti (skipped with reduced motion) and a banner for 3 s, then removes them, plus `playCue('beth')`, a synthesized fanfare (not while deafened). At most every 10 s, not in a hidden tab. `web-e2e.js` checks it. Room admins add more phrases with `/ee` (`.claude/notes/chat.md`).
- A hosted room's chat is `chat.db` (SQLite, a row per change; `.claude/notes/data.md`). A corrupt one is kept as `chat.db.bad-<time>`, never overwritten; one that can't be opened refuses to host (#522).

### More rules, each in full in its notes file
- **Feature PRs never edit `CHANGELOG.md`**: each adds a `changes/<branch-or-topic>.md` fragment (plain words for the friends, never Beth); `scripts/changelog.js` writes the notes at release: `.claude/notes/release.md`.
- **Stacked PRs** use `gh stack`; each PR in the stack is queued on its own, bottom first: `.claude/notes/release.md`.
- **Password guessing:** 5 wrong passwords from one address lock it out for a minute; every per-address limit, lockout and ban keys on rules.js `lockoutKey` (a global IPv6 address by its /64): `.claude/notes/chat.md`.
- **Only the lower member id starts a call**; the other side answers the offer (and the watchdog): `.claude/notes/voice-call.md`.
- **SDP munge touches every Opus `a=fmtp` line, remote and local**: `.claude/notes/voice-call.md`.
- **Screen share uses `degradationPreference: 'maintain-resolution'`**: `.claude/notes/voice-call.md`.
- **macOS needs its Info.plist usage strings** (mic, camera, audio capture): `.claude/notes/release.md`.
- **Deploys go out right away** (a deploy restarts every room; seamless reconnect keeps calls up, older apps reload and redial): `.claude/notes/release.md`.
- **Never a path filter on required CI checks** (a filtered-out required check stays pending; `ci.yml`): `.claude/notes/release.md`.
- **`renderer/` is the public web root: never put a secret or token there** (the web app serves it as is): `.claude/notes/architecture.md`.
- **Account secrets** (the synced room passwords, admin keys and ownerKey are encrypted on the device; the key is never sent): `.claude/notes/accounts.md` and `.claude/notes/data.md`.

## Commands
```sh
npm install
npm start          # run the app (start twice to test both sides on one machine)
npm test           # unit tests
npm run typecheck  # tsc, no emit, every .js but scripts/typecheck.js's SKIP (see Type checking)
npm run e2e        # two muted copies, full call check (screen share needs screen-capture permission)
npm run e2e:web    # the web app at phone size in headless Chrome (needs Chrome, and npm install in server/)
npm run shots      # the README's screenshots (scripts/shots.js)
npm run latency    # measured one-way voice delay, voice and music mode (two muted copies)
npm run monitor-latency  # reported Listen (self-monitoring) latency per output and input (one muted copy)
npm run native:build     # pf-host (native/engine): Windows with VS 2022 Build Tools (C++), CMake and Ninja; macOS with the Xcode command line tools, CMake and Ninja (universal binary)
npm run dist       # installers into dist/: mac dmg (arm64 + x64), win exe (x64); no Linux desktop build
```
