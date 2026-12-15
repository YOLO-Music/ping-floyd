# Updates, deploys, CI, builds, signing and releases

Moved from `.claude/CLAUDE.md` by `scripts/docs-split.js`; long lines since split one sentence per line by `scripts/docs-wrap.js`. Read the map in CLAUDE.md for which notes cover which files.

## Architecture (from CLAUDE.md)
- `.github/workflows/ci.yml`: Every PR and every push to main (but docs-only `.md` pushes; never a path filter on PRs: a filtered-out required check stays pending): `scripts/license-check.js` (every production dependency in both lockfiles has a permissive SPDX license: no GPL/LGPL/AGPL/SSPL/BUSL, a missing or unknown one fails; nothing installed, it reads the lockfiles' `license` fields;
  add a license to its `OK` list only if it is permissive), `npm audit --omit=dev --audit-level=high` (root and server; dev tools aren't gated), `npm test` (no pf-host: those parts skip),
  `node scripts/check-docs.js` (here, not in `npm test`, which the release build runs too: a doc nit mustn't stop a release), `scripts/mp3-check.js` (Electron's binary installed for it, under `xvfb-run`), the server tests, `node --check` on every tracked .js.
  Ubuntu, Node 22.
  Every workflow has least `permissions` (release.yml: `contents: write` only on its release job; its version job pushes with the deploy key).

## Key rules (from CLAUDE.md)
- **macOS needs** `NSMicrophoneUsageDescription`, `NSCameraUsageDescription`, `NSAudioCaptureUsageDescription` (without it, shared system audio is silently a dead track) and `NSLocalNetworkUsageDescription` in Info.plist (set in `package.json` → `build.mac.extendInfo`).
- **Updates:** `electron-updater` with a generic feed at `https://ping.shittydev.com/update` (`build.publish` in package.json, `UPDATES` in main.js).
  The room server (`fetch` in `server/worker.js`) redirects `/update/<file>` (a plain file name, else 404) to `https://github.com/awgibson/ping-floyd/releases/latest/download/<file>`, no token or API call; GitHub redirects on to the asset, or 404s a file the release lacks (checked 2026-12-13 for `latest*.yml` and the installers; releases have no blockmaps, so that 404 means a full download).
  "Latest" is the newest published release that isn't a draft or pre-release, as before.
  Installed apps (0.2.x) use this URL, so keep the route.
  Until the repo went public (2026-12-13) it looked the release up with a `GITHUB_TOKEN` Worker secret; that secret is unused now and can be deleted in the Cloudflare dashboard (Workers > ping-floyd > Settings > Variables and Secrets).
  Never put a token in the app.
  Windows/Linux (and mac's link) check on launch and every 30 min (was 6 h: the owner waited for an update that was out), download in the background, and install on quit or from the green **Restart to update** button (`quitAndInstall(true, true)`: silent, then relaunch). main.js keeps one `update` state (`current` version, `state` downloading/ready/available, `next`,
  `percent`) and pushes it to the page (`onUpdate` in preload); `renderUpdate` in app.js draws it on the connect card and in the sidebar footer (the version: in User settings' App row), because someone who can't connect needs the update most.
  The update button is `type="button"`: the connect card is a form.
  **macOS** (`mac-update.js`, since 0.2.35): the app isn't Developer ID signed (ad-hoc, or self-signed: see Mac signing below), which Squirrel.Mac refuses, and a dmg the browser downloads is quarantined, so Gatekeeper blocked each new version until the owner cleared it.
  So main reads `latest-mac.yml` (`parseFeed`: the dmg named `PingFloyd-<v>-mac-<process.arch>.dmg`, its sha512 and size), and only for a newer x.y.z (`newer`: never a downgrade) downloads it itself with `net.fetch` (no quarantine) into `userData/update`, refusing more bytes than the size and then a size or sha512 mismatch, with the same downloading/percent/ready states.
  It attaches the dmg (`hdiutil -nobrowse -readonly`), `ditto`s the app to `<app's folder>/.pf-update/<name>.app` (same volume), detaches, removes any quarantine, and checks the copy (`codesign --verify --deep --strict`, and when the running app is certificate-signed `-R=` its own designated requirement (`signer`), `CFBundleShortVersionString` = the yml version,
  `Contents/Resources/pf-host` executable); every failure detaches with `-force` and deletes the work folder and the staging.
  On quit with an update ready (`will-quit`, after pf-host is told to stop), a detached `/bin/sh -c SWAP` (paths as `$1…`, never in the script) waits for our pid, renames the app to `.pf-update/old.app`, the staged one into place, checks its signature again and, after **Restart to update**, relaunches it with `open … --args` and our own arguments (a failed `open` keeps the new app);
  once it moves bundles it ignores HUP/INT/TERM.
  Any failure puts the old bundle back (and relaunches it after Restart; a failed rollback logs where the old app is) and writes the version to `userData/pf-update.failed`, so that version is offered as the Download button instead of failing on every quit.
  Its log: `userData/pf-update.log`.
  A download with no new bytes for 60 s is abandoned (`download.js`, shared with fx-install.js; main passes `net.fetch`, the system proxy, to both and to drive-upload.js).
  When the feed isn't newer, leftovers (work folder, `.pf-update`) are deleted.
  A copy that can't replace itself (App Translocation, run from the dmg, a folder it can't write) or whose update failed gets the old **Download** button with a short `reason` under it (`install-update` opens a URL main.js built, never one from the page); a failed version isn't retried until the next launch.
  `PF_UPDATE_FEED` (only an `http://127.0.0.1:<port>/` URL) points a test copy at a local feed.
  Tests: `mac-update.test.js` (feed parsing, arch, refused and stalled downloads, cleanup, the swap script with fake `codesign`/`open`: the wait, the success layout, a failed `open`, rollback, a failed rollback), and `scripts/mac-update-e2e.js` in `native-mac.yml` (an installed copy updates from a local feed to a 99.0.0 build, relaunches as it, no quarantine, signature valid;
  a staged app spoiled before the swap rolls back; first, with two throwaway certificates from `mac-sign-cert.sh` (a fake `gh`) in a temp keychain, a small app signed with one takes an update signed with it and refuses an ad-hoc one and one signed with the other: run it alone, without arguments, on any Mac in ~30 s; it restores the keychain search list).
  0.2.34 and older still only have the Download button: one last manual update brings the updater.
  The first install still needs *Open Anyway* (right-click → Open) once.
  **Mac signing** (0.2.40 → 0.2.41 lost the owner's mic permission, 2026-12-14): macOS keys a mic/camera/screen grant (TCC) to the app's designated requirement, and an ad-hoc build's is its own cdhash, so every update was a new app and asked again.
  Releases are signed with a **self-signed certificate** instead (no Apple account): `sh scripts/mac-sign-cert.sh` makes it once and pipes `MAC_SIGN_P12` (base64 .p12) and `MAC_SIGN_PASSWORD` straight into `gh secret set --env mac-signing`, printing only the SHA-1 (the key lives only there; the owner, or the coordinating session at the owner's OK, runs it by hand, never an agent in a transcript).
  The `mac-signing` environment (deployment policy: branch `main`, tags `v*`; made 2026-12-14, SHA-1 `E3F242593AE31005D8A0F210F215C3E2E82AD404`) is taken only by release.yml's macos-26 build on main or a v* tag, so no other branch's run can read the key;
  release.yml passes them to electron-builder as `CSC_LINK`/`CSC_KEY_PASSWORD` on the mac only (a temp keychain), and `build.mac.sign` (`scripts/mac-sign.js`) signs every binary, pf-host too, through `@electron/osx-sign` with the certificate's SHA-1 (electron-builder's own lookup skips untrusted certificates),
  so every build's requirement is `identifier "app.pingfloyd.desktop" and certificate leaf = H"<sha1>"`.
  Never an identifier-only requirement: any app could claim it.
  Without the secret (forks, local builds, native-mac.yml) it is ad-hoc as before, with a warning in the release.
  Gatekeeper rejects both (not notarized), so the first install still needs Open Anyway.
  A certificate-signed app takes only an update signed by the same certificate (`stage`; `signer` returns null only for an ad-hoc `cdhash H"` requirement and throws on anything else, so a failed `codesign -d` never skips the check); an ad-hoc one takes any valid one, so the first certificate-signed build installs in the app and asks for the mic once more, then never.
  A new certificate means one more prompt and a manual download on every Mac: don't lose or replace the secret.
  Hardened runtime stays off (no notarization; Electron would need JIT entitlements).
  Checked on a Mac (2026-12-14): codesign signs with the untrusted identity by its SHA-1, `--verify --deep --strict` passes, two different builds get the same requirement and satisfy each other's, an ad-hoc build fails it, `spctl` rejects as with ad-hoc, the app and pf-host start; macOS keeping the grant across two such builds wasn't clicked through yet.
  CI uploads `dist/latest*.yml` with the installers.
  Differential downloads always fall back to a full download (the old blockmap is in an older release).
  Verified on Windows (2026-12-12): a 0.2.1 build found, downloaded and sha512-verified 0.2.2 from a local feed that redirects like the room server.
- **Deploys go out right away** (owner, 2026-12-14: "I don't care if anyone is in voice"): a `wrangler deploy` restarts every room; seamless reconnect (#144, see Reconnect in [web.md](web.md)) keeps calls up across it in apps that have it (older apps reload and redial).
  Release deploys pass `deploy_now: true`, and the Deploy workflow's manual run (`deploy.yml`, Run workflow) defaults `deploy_now` to true.
  Only a manual run with `deploy_now` off still waits for an empty voice channel (the "Wait until nobody is in voice" step, kept for that): `/busy` on the room server answers `{inVoice}` across all rooms: rooms note themselves in a registry Durable Object (`idFromName('registry!')`, not a valid room name) on each voice join, and `/busy` asks each noted room (`voiceCount` RPC),
  forgetting empty ones.
  The wait polls it every minute for up to ~5.5 h, over the Worker's **workers.dev** address (`workers_dev = true` in wrangler.toml; `https://ping-floyd.<subdomain>.workers.dev/busy`, the subdomain looked up with the deploy token and masked in the log), because the zone's bot protection answers GitHub's runners 403 at ping.shittydev.com;
  if the lookup fails, or workers.dev doesn't answer /busy 200, it polls ping.shittydev.com, and it fails after 5 unanswered tries in a row instead of hanging.
  On workers.dev the Worker answers only `/busy` (everything else of its own is 404 `Not here.`; the static files are served there too, harmless); ping.shittydev.com stays the address everyone uses (Drive's OAuth redirect is fixed to it).
  Once every friend's app has seamless reconnect and a real deploy during a call is confirmed not to drop it, the wait step, `/busy`, the registry DO and the voice-join registry writes could go.

## Commands (from CLAUDE.md)
Artifacts are named `PingFloyd-<version>-<os>-<arch>.<ext>`.
Builds have no certificate, so Gatekeeper and SmartScreen warn; the README explains how to get past that.
The mac release is signed with the **self-signed certificate** from the `mac-signing` environment (see Mac signing under Updates; `build.mac.identity: "-"` and ad-hoc without it, `hardenedRuntime: false`): fully unsigned builds (0.2.0) had a broken Electron signature after electron-builder edited Info.plist, so Apple Silicon Macs called them "damaged" and *Open Anyway* didn't work.
CI runs `codesign --verify --deep --strict` on the mac apps (and runs each shipped pf-host with `--scan`) and, with the secret, fails a build whose requirement lacks `certificate leaf = H"`.
**Lean installers** (`build` in package.json): only English locales ship (`electronLanguages: ["en"]`: en-US and en-GB;
other system languages fall back to en-US, so their dates read US-style and a new install’s spellchecker starts in English), the NSIS payload is solid LZMA2 with a 64 MB dictionary (`nsis.differentialPackage: false`: the 1 MB non-solid default only serves blockmap updates, which releases don’t ship), dmgs are bzip2 (`dmg.format: UDBZ`), and `files` leaves out source maps, type files,
js-yaml’s browser builds and CLI (and argparse, its only user) and loopback-capture’s Rust sources (never a platform-level `files` (`win.files`): it packed the whole repo, the JUCE build included, into Windows’ app.asar, 118 MB).
Kept on purpose: swiftshader (GPU fallback), d3dcompiler/dxcompiler, ffmpeg, LICENSES.chromium.html.
Linux stays gzip (xz would slow every AppImage launch).

**Dependencies and actions:** `.github/dependabot.yml` opens weekly grouped update PRs (root npm production and development minor/patch, server/, GitHub Actions; at most 5 open; majors alone: an Electron major needs `npm run e2e` before merging).
Every `uses:` is pinned to a full commit SHA with its version as a comment (`actions/checkout@<sha> # v7.0.1`); Dependabot updates both.
Pin a new action the same way (`gh api repos/<owner>/<action>/commits/<tag> --jq .sha`).
No Renovate (AGPL).

## Backlog / ideas discussed (from CLAUDE.md)
- Releases: **`gh workflow run release.yml -f bump=patch`** (or Actions > Release > Run workflow; minor/major too) does it all, unattended: `.github/workflows/release.yml`'s `version` job checks out main with the write deploy key (`ssh-key: secrets.RELEASE_DEPLOY_KEY`, a secret of the `release` environment only, whose deployment branches are main only;
  the job takes that environment only for a button release, `environment: ${{ … && 'release' || '' }}`: an empty name is no environment, checked with a throwaway run; deploy keys are bypass actors of the "main protec" ruleset, id 29374731;
  GitHub refuses the Actions app as a bypass actor on a personal repo), runs `npm version --ignore-scripts`, `node scripts/changelog.js` (the notes from `changes/` fragments: see Release notes in [CLAUDE.md](../CLAUDE.md); nothing to release fails here, before any push), commits "Release x.y.z" as github-actions[bot] and pushes it to main over SSH (a deploy key's push starts CI there;
  if main moved meanwhile the push fails: run it again), then `build` (all installers, from `needs.version.outputs.sha`), `deploy` (`deploy.yml` with `deploy_now: true`: the server tests and `wrangler deploy`, secrets `CLOUDFLARE_API_TOKEN`, `CLOUDFLARE_ACCOUNT_ID`;
  it needs no tag: the web app's version stamp comes from package.json at that commit) and last `release` (the GitHub release and its `v<version>` tag, notes from CHANGELOG.md plus "Live on ping.shittydev.com and the desktop update feed since <UTC time>.").
  Release goes last so a published release is live everywhere: the owner watches the repo's releases (Watch > Custom > Releases) and GitHub's email is the "it's live" notification; a failed deploy publishes nothing (Actions emails the failure), and installed apps update (the room server's /update redirects to the latest release) only once the server is live.
  The button's push starts release.yml again (`on: push`): the workflow-level `release` concurrency group (cancel-in-progress false) queues it until the button's run ends, and its version job skips a push whose head commit is github-actions[bot]'s `Release x.y.z` anyway, so a failed button run isn't released twice beside its re-run.
  Still works: a push to main that changes package.json's version from the commit before it (`github.event.before`, fetched at depth 1;
  a push that didn't change it never releases, so after a failed button run a later PR's push can't release an untested commit) to one with no `v<version>` tag (a merged PR that ran `npm version patch --no-git-tag-version` and `node scripts/changelog.js`), or a pushed `v*` tag.
  *Run workflow* with **none** only builds.
  Deploy on its own: **Actions > Deploy > Run workflow** (deploy_now on by default; it queues behind a running deploy, while a release's deploy cancels a running manual one: `cancel-in-progress` only with a `ref`), from the release tag, not main (main may hold unreleased changes): `gh workflow run deploy.yml --ref v0.2.41`.
  The Windows and macOS build jobs build pf-host first (`.github/actions/pf-host`, shared with `native-mac.yml`: `ilammy/msvc-dev-cmd` on Windows, then `npm run native:build`; `build.cmd` skips vcvars64 when `cl` is already on PATH;
  the finished binary is cached by a hash of `native-monitor/engine/*` (pf-host.cpp, CMakeLists.txt, the build scripts), so a release that doesn't touch the engine skips the build;
  otherwise the CMake build dir with JUCE and its incremental LTO state is restored (CMakeLists.txt: MSVC `/LTCG:INCREMENTAL` keeps `pf-host.iobj`, clang ThinLTO a `build/out/lto-cache`, so the link re-optimizes only what changed: JUCE's full LTO spent ~90% of a rebuild there), keyed by the compiler (MSVC's `VCToolsVersion`, `clang --version`:
  LTO objects only link with their own compiler) and `CMakeLists.txt` hash) and fail before electron-builder if it's missing (electron-builder only warns about a missing extraResources file).
  The mac build runs on **`macos-26`** (what `macos-latest` was on 2026-12-14; `macos-15` jobs sat unacquired while it got runners; pinned, also `native-mac.yml`: a new image's Xcode would rebuild everything mid-release; bump it on purpose), Electron's and electron-builder's downloads are cached by their versions, and every job has a `timeout-minutes`.
  **`rerun-unacquired.yml`** re-runs a Release or Native engine (macOS) run whose job GitHub cancelled with "The job was not acquired by Runner…" (macOS arm64 capacity; that annotation only, so a run you cancel isn't re-run), at most twice, with *Re-run failed jobs* (its skipped deploy and release run too, with the first attempt's version outputs: no second bump), so a release finishes unattended;
  it runs from main's copy (`workflow_run`).
  Not done: running `npm run e2e` in CI.
