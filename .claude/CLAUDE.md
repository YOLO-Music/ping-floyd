# Ping Floyd: project context for Claude

A small Discord-style desktop app for a handful of friends (musicians).
It has peer-to-peer voice, screen/app share, an input mixer and text chat.
It is a Windows and Mac desktop app (one Electron codebase) plus the web app; the owner dropped Linux desktop (2026-12-15, issue #236).
It started on a Mac; the owner may continue on a Windows PC, so this file is the handoff.
The detailed history of what was measured and why is in `.claude/notes/history.md`.
Read it before changing networking or audio code.

## Notes map: read before you touch these files
Notes files are not loaded automatically. Before you change an area's files, read its notes file in `.claude/notes/` (the details, and the rules learned the hard way).
- New here, or a change that crosses areas: `.claude/notes/architecture.md` (what each file does) and `.claude/notes/data.md` (where data lives: storage keys, Durable Object tables, chat.json)
- Calls, voice, share sound, screen share, camera, Clip that, voice channels (`renderer/rtc.js`, `sdp.js`, `voice.js`, `clip.js`, `clip-ring.js`, `main.js`'s share handler): `.claude/notes/voice-call.md`
- The mixer and its strips, Listen, noise suppression, scenes (`renderer/mixer.js`, `native-strip.js`, `presets.js`, `noise-gate.js`, `app-audio.js`, the mix in `rtc.js`): `.claude/notes/mixer.md`
- The native guitar engine, TONE3000, effects, WASAPI/ASIO, the guitar track (`native-monitor/`, `native-host.js`, `renderer/native-pick.js`, `fx-install.js`): `.claude/notes/native.md`
- The jam room, playing together, Drive (`renderer/jam*.js`, `together.js`, `clock.js`, `mp3.js`, `jam-files.js`, `export-file.js`, `server/drive.js`, the jam parts of `server/worker.js`, `host.js` and pf-host): `.claude/notes/jam.md`
- Chat, files, riffs, people, profiles, admins, rooms (`app.js`'s room switcher and `savedRooms`, `boot.js`), notifications, soundboard (`renderer/chat.js`, `files.js`, `riff.js`, `people.js`, `admin.js`, `alerts.js`, `soundboard.js`, `rules.js`): `.claude/notes/chat.md`
- Accounts and synced settings (`server/accounts.js`, the account code in the page): `.claude/notes/accounts.md`
- Updates, deploys, CI, builds, mac signing and Info.plist, releases, dependencies (`.github/`, `package.json`'s `build`, `main.js`'s updater, `scripts/changelog.js`, `scripts/mac-sign*`, `server/` deploys): `.claude/notes/release.md`
- The web app on phones, the room connection and reconnect, keybinds, zoom (`renderer/app.js`, `index.html`, `shortcuts.js`, `keys.js`, `server/worker.js`): `.claude/notes/web.md`
- Tests, e2e, latency scripts, testing on Windows or a Mac (`*.test.js`, `scripts/e2e.js`, `web-e2e.js`, `latency.js`, `monitor-latency.js`, `check-*.js`, `e2e-list.js`): `.claude/notes/tests.md` (on a Mac also `mac-test-plan.md`, `mac-findings.md`)
- What is verified and what isn't: `.claude/notes/status.md`; ideas not started: `.claude/notes/backlog.md`; why the rules exist: `.claude/notes/history.md`

## What the owner wants
- **Open source under MIT** (owner, 2026-12-14), except pf-host (`native-monitor/`, AGPL-3.0, its own program).
- High-quality voice, with an optional stereo/music mode. Low latency matters: they play guitar.
- Share a screen or a single app, with resolution/framerate options and the app's sound.
- Basic text channels.
- **Rooms on a small room server** (`server/`, Cloudflare Workers, the owner's account, at `ping.shittydev.com`), so friends need nothing but the app. Hosting inside the app over Tailscale/LAN still works (type an IP instead of a room name). Keep the server on Cloudflare's free plan: a flood then means downtime, never a bill.
- A simple install for friends: one installer per OS.
- Prefer the `gh` CLI for GitHub work. Repo: https://github.com/awgibson/ping-floyd (public since 2026-12-13).
- **On a Mac?** Start with `.claude/notes/mac-test-plan.md`: what to run and look at there (much was only tested on Windows).
- Never push to `main`: it requires pull requests (the "main protec" ruleset, 0 approvals). Work on a branch, open a PR and merge it with `gh pr merge`.
- main's required checks are `test`, `web-e2e` and `e2e-linux` (CI's Linux e2e, a test runner only); auto-merge and delete-branch-on-merge are on (owner, 2026-12-15).
- **Pull requests** start from `.github/pull_request_template.md`: what changed and why, then a checklist (a ponytail review, `npm test`, `npm run e2e` (with your own `PF_PORT_OFFSET` beside another run), a `changes/` fragment, no Beth in docs). Nothing to install (no git hooks).
- **Release notes live in `CHANGELOG.md`** (plain words for the friends, newest first), but **feature PRs never edit it** (parallel PRs would conflict): each PR adds a fragment `changes/<branch-or-topic>.md`, one or a few plain-words `- ` lines for the friends, optionally under a first line `New:`, `Better:` or `Fixed:` (no fragment if friends won't notice the change; never mention Beth).
  At release `scripts/changelog.js` (no dependencies; `scripts/changelog.test.js` in `npm test`) turns `## Unreleased` (if any, hand-written) plus every fragment into `## <version> (<date>)` grouped under **New** / **Better** / **Fixed**, deletes the fragments, and fails with "Nothing to release: …" when there are none, or "Release notes mention Beth: keep the surprise." when a note says beth;
  release.yml posts that section as the GitHub release notes.
- **To release:** `gh workflow run release.yml -f bump=patch` (or Actions > Release > Run workflow; minor/major too).
  It bumps, writes the notes, pushes "Release x.y.z" to main, builds, deploys and publishes the release, unattended: no PR, no manual deploy (see Releases in [release.md](notes/release.md)).
  **If build, deploy or release fails after the push, use *Re-run failed jobs* on that run. Never click the button again** (it would bump past the pushed version).

## Key rules (each was learned the hard way; see history.md)
- **Test copies must run with `--mute-audio`.** An unmuted test copy once blasted a test tone through the owner's speakers. `scripts/e2e.js` already does this. Keep it that way for anything you launch.
- **No third-party code whose license gives anyone a claim on the app** (owner, strict): no GPL/LGPL/AGPL/commercial code copied, ported, translated or read for the app's own code; e.g. the MP3 encoder was written without looking at LAME, shine or lamejs (LGPL).
  A standard's numeric tables are facts: enter or compute them and note the source.
  (pf-host is its own AGPLv3 program: see Native guitar engine in [native.md](notes/native.md).)
- **Never change** message shapes, Durable Object tables and storage keys, `chat.json`'s format, localStorage/sessionStorage keys, the userData layout, the `/update/<file>` route or `appId`: installed apps and older friends depend on them (issue #231).
- Render untrusted text (chat, names) with `textContent`, never `innerHTML`.
- The app window only shows our own page (`renderer/index.html`, not any `file:` URL: a file dropped on the window would load, an .html one with `window.pingFloyd`; files.js also cancels `dragover`/`drop`): `main.js` refuses other navigation and popups (`will-navigate`, `will-redirect`, `setWindowOpenHandler`), because any page loaded there gets `window.pingFloyd`.
  The only popups allowed are the mixer's and the song's own windows (`about:blank` named `pf-mixer` or `pf-jam`, `POPS` options in main.js): they get no preload (no `window.pingFloyd`: checked in the e2e) and never a page of its own (its `will-navigate`/`will-redirect` are refused, its own `setWindowOpenHandler` sends http(s) links to the browser,
  as the TONE3000 and free-effects links in the mixer need), and main.js closes it when the app page starts loading or on a real quit.
  To open a link for the user, send it to `shell.openExternal` from main, never by navigating (issue #5).
- **The relay must never crash on bad input.** It listens on every network the host is on, not only Tailscale. Every socket has an `error` listener (an oversized message used to kill the host), and hosting needs a non-empty password.
- **Password guessing:** 5 wrong passwords from one address lock it out for a minute (`host.js`; the room server keys IPv6 on its /64, `server/ip.js`, since one line gets 2^64 addresses).
  GIF searches are rationed per address too, not per member id (a stranger can open many sockets), and GIF, sound and chat searches each 60 an hour per room (`LIMITS.roomSearch`).
  Joins: 10 a minute per address and room (`LIMITS.join`; a valid resume is never counted; host.js not for loopback).
  The room server lets at most 16 sockets per address wait without joining (429 past that; tagged with the address, `getWebSockets(ip)`); one that hasn't joined within 10 s is closed when its address opens another (no timer: it would keep the room awake), and the idle alarm counts only members, closing the rest.
  Every `limited()` map drops its stalest keys past 5,000 (`LIMIT_KEYS`).
  Both servers' `fails` rows keep `until` = the lockout's or window's end, else when last touched, and 1 write in 50 sweeps rows past it by an hour (`sweepFails` in server/ip.js; `SWEEP_ODDS`/`FAILS_KEEP_MS` vars in tests).
  Signals that set up a call are only taken from members in your voice channel, and only while the roster has you there too (anyone else could otherwise get your mic with an offer), and only an offer creates our end of a call.
  Chat history is trimmed after 1 message in 50, by chance (a global every-50th could be dodged by timing messages so the 50th lands in another channel; an index on `(channel, n)`; the picture-preview trim has its own partial index `chat_images`): each trim reads ~1,000 rows and the free plan counts rows read per day.
  The relay stays on every network on purpose: LAN friends and the Docker test join by LAN IP.
- **Beth easter egg** (owner's request; keep it a surprise: never in CHANGELOG.md, the README or user docs): how it works is in [chat.md](notes/chat.md).
- `chat.json` is written to a `.tmp` file and renamed into place. An unreadable file is kept as `chat.json.bad`, never overwritten.

### More rules, each in full in its notes file
- **Only the lower member id starts a call**; the other side answers the offer (and the watchdog): `.claude/notes/voice-call.md`.
- **SDP munge touches every Opus `a=fmtp` line, remote and local**: `.claude/notes/voice-call.md`.
- **Screen share uses `degradationPreference: 'maintain-resolution'`**: `.claude/notes/voice-call.md`.
- **macOS needs its Info.plist usage strings** (mic, camera, audio capture): `.claude/notes/release.md`.
- **Deploys go out right away** (a deploy restarts every room; seamless reconnect keeps calls up, older apps reload and redial): `.claude/notes/release.md`.
- **Never a path filter on required CI checks** (a filtered-out required check stays pending; `ci.yml`): `.claude/notes/release.md`.
- **`renderer/` is the public web root: never put a secret or token there**: `.claude/notes/architecture.md`.
- **Account secrets** (the synced room passwords, admin keys and ownerKey are encrypted on the device; the key is never sent): `.claude/notes/accounts.md` and `.claude/notes/data.md`.

## Commands
```sh
npm install
npm start          # run the app (start twice to test both sides on one machine)
npm test           # unit tests
npm run e2e        # two muted copies, full call check (screen share needs screen-capture permission)
npm run e2e:web    # the web app at phone size in headless Chrome (needs Chrome, and npm install in server/)
node scripts/e2e-list.js  # every e2e check by name, grouped by file and function
npm run shots      # the README's screenshots: runs the web e2e with SHOTS, copies its picks (scripts/shots.js PICK) to docs/screenshots
npm run latency    # measured one-way voice delay, voice and music mode (two muted copies)
npm run monitor-latency  # reported Listen (self-monitoring) latency per output and input (one muted copy)
npm run native:build     # pf-host (native-monitor/engine): Windows with VS 2022 Build Tools (C++), CMake and Ninja; macOS with the Xcode command line tools, CMake and Ninja (universal binary)
npm run dist       # installers into dist/: mac dmg (arm64 + x64), win exe (x64)
```
