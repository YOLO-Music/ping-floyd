# Tests and test sessions

Moved from `.claude/CLAUDE.md` by `scripts/docs-split.js`; long lines since split one sentence per line by `scripts/docs-wrap.js`. Read the map in CLAUDE.md for which notes cover which files.

## Architecture (from CLAUDE.md)
- `host.test.js`: `npm test`: relay/password/history, oversized-message, password-change, broken-history-file and SDP munge tests.
- **Which checks exist:** `node scripts/e2e-list.js` prints every `check(…)` name in scripts/e2e.js and scripts/web-e2e.js, grouped by file and by the function it is in (`voiceChecks`, `jamChecks`, …).
  It reads the scripts' text, so it needs no Electron or Chrome.
  The names are the inventory: this file says how the suites run, not what each check does.
- `scripts/e2e.js`: `npm run e2e`: launches 2 **muted** app copies with fake devices and drives them over CDP.
  **Shards** (`runShard`, `runAll`): the checks are split into groups (`groups` in `runShard`), each with its start (`need`: who is in voice; `voiceAs` joins or leaves) and its `cost` (seconds alone on the Windows PC);
  `shardOf` puts the costliest first onto the least loaded shard, and a shard runs its groups in order on its own pair of copies.
  `npm run e2e` runs `E2E_SHARDS` (default 3, at most 6) shards at once, each a node process with `PF_PORT_OFFSET` = yours + 2 × (k − 1) (its Host port 7777 + that, its debugging ports 9401/9402 + that, its own userData, backing track and export folder), prints their PASS/FAIL lines as they come, then `shard k/n: N checks, S s` and one `all checks passed` / `N check(s) failed` and the exit code;
  `E2E_SHARD=k/n` runs only shard k; `E2E_SHARDS=1` is one run in one process.
  ~330 s serial on the Windows PC, ~130 s in 3 shards (the jam group alone sets it).
  A test copy (`--mute-audio`, `TEST_COPY`) hosts on `hostPort(PF_PORT_OFFSET)` (host.js; 7777 + the offset) and passes it to its page as `?pfPort=` (app.js's `PORT`); a real app reads no env and always hosts on 7777 (host.test.js).
  `until(f, ms)` polls a condition instead of a fixed sleep.
  A muted copy, or `PF_NATIVE_NULL=1`, gives pf-host only its null device (native-host.js `NATIVE_TEST`): the native checks never touch a real interface; `nativeChecks` and the jam recording checks skip when pf-host isn't built.
  Every Add input click presses the chooser's focused guess.
  The spell-check menu check types "wrld" (mac's multilingual checker accepts "helo"); Linux's menu has no Add to dictionary.
  Synthetic `DragEvent`s go to the lane as it is now: a row is made again when its track changes, and a detached lane's events reach no handler.
  The real OS drag is by hand.
  A `select` is `width: 100%` by default: Plays for once pushed Record out of the jam bar (`jamPopChecks` checks Record still beside it).
  The page-stall check counts the worklet's `'dry'`s against stalls: a path through the page's thread runs dry once per stall, while a loaded machine alone starves the worklet's ~10 ms of slack now and then.
  **Before trusting or doubting a check, run `node scripts/e2e-unrun.js` (#234)**: it reads the latest CI logs and lists the checks that never passed.
  **In CI** on every PR that isn't docs- or engine-only (`native-monitor/engine/`) and on pushes to main (ci.yml `e2e-linux`): ubuntu-24.04 under `xvfb-run` (1920×1080), `kernel.apparmor_restrict_unprivileged_userns=0` for Chromium's sandbox, one retry (an attempt's FAILs become warnings), the logs and `SHOTS` as the `e2e-linux` artifact, 2 shards (`E2E_SHARDS: 2`: 4 copies on its 4 cores);
  pf-host isn't built there, so the native and jam recording checks skip.
  No PulseAudio there: with a null sink as the default output, the mixer's own-window meters read a frozen level (peak −100, RMS fixed) and that check failed 3 runs of 3; without it every check passes (not looked into: Linux is only CI's test runner, issue #236).
- `scripts/web-e2e.js`: `npm run e2e:web`: `wrangler dev` plus two headless Chrome tabs (fake mic, muted) at 390×844, one claiming to be an iPhone (A), the other a computer (B).
  It checks the browser-only UI with real keys over CDP, and what needs the room server: a restart mid-call (`wrangler dev` stopped and started on its kept storage), then optional accounts, the two tabs as two devices (see Accounts in [accounts.md](accounts.md)).
  What the web app can't do itself is made up or stubbed: a guitar track faked on `rtc.makeBus()`, a made-up song and Low latency strip (no pf-host), riffs from a fake blob route (CDP `Fetch`), main's encoder and pf-host's render stubbed; reduced motion through CDP `Emulation.setEmulatedMedia`.
  `SHOTS=<folder>` saves screenshots (`web-<n>-<what>-<size>.png`) at the phone's and a computer's size, each after the 200 ms appear animations; `npm run shots` copies its picks to docs/screenshots.
  `PF_PORT_OFFSET=<n>` (also read by `host.test.js`) shifts its ports so parallel runs don't collide; `npm run e2e` shifts the same way (its shards take the offset + 0, 2, 4…), so give each parallel run its own offset (agents: 2000 + n × 100).
  B (the computer) is launched with `--blink-settings` for a fine pointer and hover: headless Chrome has no pointing device (`(pointer: none)`), so Share hid itself; CDP's `Emulation.setEmulatedMedia` ignores `pointer`/`hover`.
  **In CI** (ci.yml `web-e2e`, ubuntu-24.04, the image's Chrome, no Electron: its `TONE` is a copy of e2e.js's, keep them alike) on every PR that isn't docs- or engine-only, with its log and `SHOTS` as the `web-e2e` artifact.
- `scripts/latency.js`: `npm run latency`: measured one-way voice delay (A's sent track to B's received track) in voice and music mode, two muted copies, own host port; `LOSS`/`JITTER` emulate a bad network. See history.md (2026-12-13).
- `scripts/monitor-latency.js`: `npm run monitor-latency`: what Chromium reports for hearing yourself, one muted copy: per output (`SINKS=<regex>`, default the system default) `baseLatency`/`outputLatency` over `SECS`, underruns and clock speed with `latencyHint` `'interactive'` and `0`; per input `track.stats` capture latency. Extra args are Chromium switches. Not a cable measurement.
- `shared.test.js`, `scripts/check-scripts.js`, `scripts/check-e2e.js`: In `npm test`: the renderer's copies of server limits (jam.js `TRACKS`, `CLIPS`, `LANES`, `NOTES`, `SONG_NOTES`, `PPQ`, `SOUNDS`, smf.js `SMF_PPQ`/`SMF_NOTES`, `JAM_FILE_MAX`, `JAM_EXTS`; people.js `NAME_COLORS`/`NAME_FONTS` keys, chat.js `REACTIONS`) equal rules.js's;
  index.html's scripts compiled as one script in load order (syntax errors, a top-level `let`/`const`/`class` declared in two files, and a top-level `function` declared in two: the browser lets the later one win silently, which broke riffs once).
  `scripts/check-e2e.js` (`check-e2e.test.js`, in `npm test`) compiles every template literal e2e.js and web-e2e.js pass to `A`/`B`/`X`/`Y`/`run` (holes as placeholders) and flags a raw `\(`, `\)`, `\.`, `\'`, `\[`, `\]`, `\d`, `\s`, `\w`, `\b` in one: a template drops that backslash (a SyntaxError or a wrong regex in the page); write `\\` there.

## On Windows (if you're continuing there)
- Install Node 22+ (`winget install OpenJS.NodeJS.LTS`) and git, then `npm install`. Electron downloads its binary on first `npm start`. npm 11 may list blocked install scripts: `electron-winstaller` is intentionally denied (we build NSIS, not Squirrel).
- `npm run dist` on Windows builds the `.exe` natively (verified; uses `build/icon.png`).
- Expect a Windows Firewall prompt the first time someone clicks **Host** (port 7777). `npm run e2e` triggers one for the dev `electron.exe` too (it hosts through the UI).
- Shared app/system audio uses WASAPI loopback (`audio: 'loopback'`): the track is created and its RTP arrives (verified); sound content not checked by ear. Loopback tracks are labelled "Fake audio" by Electron even without fake-device flags.
- `npm run e2e` passes on Windows 11 as is.
- The `.sh` scripts need Git Bash or WSL.

## On a Mac (a testing session)
CI builds and tests the Mac app on GitHub's Macs, but only with the null device. A session on a real Mac is for what CI can't do: real CoreAudio hardware, permission prompts, installing, updating. Changes still go through a branch and a PR (main requires PRs). Leave the jam branches (`jam-engine`, `jam-app`) alone unless asked: they are being built on Windows.
- **Setup:** `xcode-select --install`, Node 22+, `brew install cmake ninja`, then `npm install` and `npm run native:build` (universal pf-host, ~1–2 min cold).
- **Automated (no hardware):** `npm test` (pf-host's protocol on the null device) and `PF_NATIVE_NULL=1 npm run e2e` (two muted copies; its camera checks skip only when `CI` is set, so expect the camera prompt).
- **With the owner and their interface** (Claude can't hear: the owner plays and says what they hear; read pf-host's `stats` and the strip's latency line). Keep the monitor low. Never play test tones through the speakers.
  1. Install the released dmg: right-click → *Open* works (self-signed: Gatekeeper rejects it as it did ad-hoc builds); `codesign --verify --deep --strict` on the app.
  2. The mic prompt appears once, for Ping Floyd. pf-host gets real input (not silence) through the app's permission, since it is a child process.
  3. Add guitar: the interface is listed (CoreAudio, 48 kHz; set it in Audio MIDI Setup if not), input/monitor channels by name, Hear yourself, the latency line (expect < 10 ms at 64/128 frames), no dropouts.
  4. TONE3000: VST3 found (or its AU fallback); its window opens in front of the app; no Dock icon for pf-host; sign-in inside the plug-in works; state survives a restart.
  5. Effects: `--scan` lists installed VST3s; add, bypass, reorder, Rescan. A backing track plays, loops and seeks; Plays for Into the call shows "In sync (+N ms)".
  6. A friend (or the Windows PC in the same room) hears the guitar in stereo.
  7. Quad Cortex over USB: listed, its input pairs by name.
  8. Update (from 0.2.35 on): with the previous release installed in /Applications, the newer one downloads with progress, **Restart to update** swaps it in and relaunches it without any Gatekeeper prompt (`xattr -l` shows no quarantine), and quitting instead installs it too; a copy run from the dmg shows the Download button with its reason.
- Write what was found (with numbers) in `history.md`, fix by PR, and update the Status list in [status.md](status.md).
