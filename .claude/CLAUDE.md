# Ping Floyd: project context for Claude

A small Discord-style desktop app for a handful of friends (musicians). It has peer-to-peer voice, screen/app share, an input mixer and text chat. It runs on Mac, Windows and Linux from one Electron codebase. It started on a Mac; the owner may continue on a Windows PC, so this file is the handoff. The detailed history of what was measured and why is in `.claude/notes/history.md`. Read it before changing networking or audio code.

## What the owner wants
- High-quality voice, with an optional stereo/music mode. Low latency matters: they play guitar.
- Share a screen or a single app, with resolution/framerate options and the app's sound.
- Basic text channels.
- **Rooms on a small room server** (`server/`, Cloudflare Workers, the owner's account, at `ping.shittydev.com`), so friends need nothing but the app. Hosting inside the app over Tailscale/LAN still works (type an IP instead of a room name). Keep the server on Cloudflare's free plan: a flood then means downtime, never a bill.
- A simple install for friends: one installer per OS.
- Prefer the `gh` CLI for GitHub work. Repo: https://github.com/awgibson/ping-floyd (private).
- Commit and push straight to `main` for now (the owner's choice while the repo is private). Branch protection needs GitHub Pro on a private repo; the owner may turn it on later, and then changes go through pull requests.

## Architecture (read these files first)
| File | Role |
|---|---|
| `main.js` | Electron main. Screen-share handler (`setDisplayMediaRequestHandler`: the picked source plus `audio: 'loopback'` on Win/mac; Linux is video only). IPC `list-sources`, `pick-source`, `start-host`. Update check on launch (`checkForUpdates`). Asks for mic access on mac. Removes the app menu on Win/Linux (its hidden shortcuts, e.g. Ctrl+R reload, dropped calls); mac keeps it for Cmd+C/V. |
| `preload.js` | Exposes `window.pingFloyd.{listSources, pickSource, startHost, setZoom, cameraAccess, listApps, startAppAudio, onUpdate, installUpdate}`. Nothing else. |
| `host.js` | `ws` relay on port **7777**, run inside the hosting user's app. Password check, roster, WebRTC signaling relay, chat history (`chat.json` in userData). Media never goes through it. Optional `host` bind address: tests pass `127.0.0.1` so Windows Firewall doesn't prompt or add rules. |
| `renderer/rtc.js` | WebRTC mesh: one `RTCPeerConnection` per voice member. Mic/mixer, screen share, camera, bitrate tuning, latency estimate, watchdog. |
| `renderer/app-audio.js` | AudioWorklet for the mixer's **Add app**: plays 16-bit stereo 48 kHz PCM chunks (from `loopback-capture` in main, via IPC) with a 20 ms target buffer; drops backlog past 100 ms. Unit-tested in `host.test.js`. |
| `renderer/sdp.js` | `mungeOpus`: stereo=1, 510 kbps, FEC, `a=ptime:10` on **every** Opus line of the remote SDP. |
| `renderer/app.js` | UI: connect screen, chat, members, voice controls, the mixer dialog (console strips with meters), share picker, remote media tiles. |
| `renderer/index.html`, `style.css` | Plain HTML/CSS. No framework or bundler. Discord-like dark theme; the mixer is styled as a hardware console with "console tape" device pickers. Call controls (voice bar, per-person mute, camera Flip) are icon buttons: a Lucide SVG sprite (ISC, `<symbol id="i-…">`) at the top of index.html, set with `setIcon`/`setToggle` in app.js. The `aria-label`/`title` is the button's name (tests read `aria-label`, not text); to add an icon, copy its paths from `lucide-static` into the sprite. |
| `server/worker.js` | Room server: a Worker routes `/room/<name>` to one Durable Object per room. Same messages as `host.js`. Members live in WebSocket attachments (hibernation: sleeps between messages, `ping` auto-answered with `pong`). Chat and password-lockout in the room's SQLite. First join sets the room password (hash). Serves `/update/<file>` (app updates, `GITHUB_TOKEN` secret, set). Sends Cloudflare TURN logins in `welcome.iceServers` when the `TURN_KEY_ID`/`TURN_KEY_API_TOKEN` secrets exist (none yet). Also serves the **web app**: `[assets] directory = "../renderer"` in wrangler.toml, so `https://ping.shittydev.com/` is the desktop app's own pages (static files are free; `/room` and `/update` match no file and reach the Worker). Tests: `cd server && npm test` (local workerd). Deploy: the release workflow's `deploy` job after each release (or `npx wrangler deploy` by hand). |
| `host.test.js` | `npm test`: relay/password/history, oversized-message, password-change, broken-history-file and SDP munge tests. |
| `scripts/e2e.js` | `npm run e2e`: launches 2 **muted** app copies with fake devices and drives them over CDP. Checks join, chat, zoom, mixer "Add input" device choice, voice connect time, audio energy, stereo fmtp, latency readout, screen share, leave. |
| `scripts/web-e2e.js` | `npm run e2e:web`: `wrangler dev` plus two headless Chrome tabs (fake mic, muted) at 390×844, one claiming to be an iPhone. Checks the browser-only UI, join, chat, voice, the iPhone Speaker/Deafen paths, each phone tab (its parts visible and on screen), the mixer, leave and page errors. `SHOTS=<folder>` saves screenshots. |
| `scripts/linux-docker/` | Runs the Linux AppImage in Ubuntu 24.04 (Docker + Xvfb) and makes a real call to it (`start.sh`, then `node scripts/linux-docker/call.js`). |

## Key rules (each was learned the hard way; see history.md)
- **Only the lower member id starts a call** (`syncPeers` creates peers only for `id > myId`). The other side creates its end when the offer arrives (`handleSignal`). When both sides started at once, the yielding side sometimes never gathered ICE candidates on a fresh launch, and the call hung. Don't "simplify" this back.
- **Watchdog:** if a call isn't `connected` in 10 s, the starter calls `resetPeer` (sends `{reset}`, rebuilds); the other side just closes and waits. `restartIce()` can't revive an end with zero candidates.
- **SDP munge must touch every Opus `a=fmtp` line.** Mic and share audio are BUNDLEd, and mismatched params fail negotiation with "BUNDLE codec collision".
- **Screen share uses `degradationPreference: 'maintain-resolution'`.** Other modes started at ~417×269 and climbed back very slowly. Keep VP8 (the default). Preferring H.264 made VideoToolbox stall for ~7 s and then fall back to software.
- **Mixer:** one input is sent **direct** (no Web Audio, no added delay). Two or more are summed in Web Audio (`GainNode` per input, then `MediaStreamDestination`, stereo) with a post-fader `AnalyserNode` per strip for the meters.
- **macOS needs** `NSMicrophoneUsageDescription`, `NSCameraUsageDescription`, `NSAudioCaptureUsageDescription` (without it, shared system audio is silently a dead track) and `NSLocalNetworkUsageDescription` in Info.plist (set in `package.json` → `build.mac.extendInfo`).
- **Test copies must run with `--mute-audio`.** An unmuted test copy once blasted a test tone through the owner's speakers. `scripts/e2e.js` already does this. Keep it that way for anything you launch.
- Render untrusted text (chat, names) with `textContent`, never `innerHTML`.
- The app window only shows our own `file:` page: `main.js` refuses other navigation and popups (`will-navigate`, `will-redirect`, `setWindowOpenHandler`), because any page loaded there gets `window.pingFloyd`. To open a link for the user, send it to `shell.openExternal` from main, never by navigating (issue #5).
- **`renderer/` also runs in a plain browser** (the web app for phones): there `window.pingFloyd` is missing, `desktop` in app.js is false, `body.web` hides `.desktop-only` (Host, zoom, the share picker's thumbnails) and shows `.web-only`, Add app is left out, **Share screen** shows only where `getDisplayMedia` exists and the pointer is fine (computers, not phones; `startShare` then skips `pickSource`/`openApp` and the browser's own picker, with its *Share audio* box, opens on Go live), and the room server is the page's own origin (so `wrangler dev` works). Call `window.pingFloyd` only with `?.` or behind `desktop`. An https page can't open `ws://`, so the browser refuses IP addresses. Phones keep the screen on in a call (Wake Lock) because phone browsers may cut the mic when asleep. Layout for phones (≤700 px wide, or a touch screen ≤500 px tall): one `@media` block in style.css. A tab bar (`.tabs`: Chat, Voice, People; `body[data-tab]` from app.js) shows one section at a time; `.sidebar`, `.main` and `.me-panel` are `display: contents` there, so their parts are ordered with `order` in one flex column, and the voice bar (icons: Mute, Deafen, Camera, Speaker, Mixer on the Voice tab, Leave; one row) stays at the bottom of every tab during a call (`body.in-voice`, which also makes Lounge a green "tap to join" button before joining). Desktop never shows the tabs. **iPhone speaker:** WebKit plays `<audio>` from the earpiece while the mic is open (WebKit bug 230902) but Web Audio from the loudspeaker, so on iPhone/iPad (`iphone` in app.js) friends' voices go `MediaStreamSource → GainNode → actx.destination` and the **Speaker** button (saved in localStorage) switches back to `<audio>` for the earpiece; Deafen sets that gain to 0. Android Chrome can't choose an output (no `setSinkId`, crbug 41276355) and already uses the loudspeaker. Desktop Chrome plays a WebRTC stream through Web Audio only if a media element plays it too, so this path can only be heard on a real iPhone. The audio engine is resumed inside the Lounge tap and on every tap (browsers keep sound started outside a tap silent).
- **The relay must never crash on bad input.** It listens on every network the host is on, not only Tailscale. Every socket has an `error` listener (an oversized message used to kill the host), and hosting needs a non-empty password.
- **Windows lists one mic three times**: `default`, `communications` and its own name, all with the same `groupId`. "Add input" skips hardware already in the mix by `groupId`.
- **Share sound** (`Include computer sound`, on by default): on Windows it comes from `loopback-capture` as *all sound except Ping Floyd's process tree* (`startShare` → `openApp(null)`), so friends don't hear themselves. Elsewhere it falls back to Electron's `loopback`, which can't exclude our own process (echo on mac).
- **Add app (Windows 11):** main lists windowed processes (PowerShell `Get-Process`), captures one with `loopback-capture` (optional dependency, process-tree WASAPI loopback, build 20348+) and sends chunks over IPC. Inputs save the process *name*, resolved to a PID at start. A failed app becomes a silent strip showing the error; it must never block joining voice. Live inputs get a `DelayNode` of max(0, 30 ms − output latency − input latency) while an app is in the mix: the app is captured before your speakers, so the paths nearly cancel.
- **Listen / Solo / Mute:** Listen and Solo only feed `rtc.monitor` (your default output); Mute only affects the friends mix. Solo taps before the fader (PFL) and overrides Listen while any strip is soloed. Neither is restored on launch: Listen on speakers would feed back.
- **Camera** (`startCamera`/`switchCamera`/`stopCamera` in rtc.js, the camera dialog in app.js): its own sender per peer (`peer.cameraSenders`), so it runs alongside a screen share; `tune` caps it at ~0.05 bits/pixel/frame (≤3 Mbps) and ≤30 fps. Receivers can't tell a camera from a screen by the track, so the sender signals `{ label: { stream, kind: 'camera' } }` **before** adding the track; it goes over the same socket as the offer, so it arrives first. `handleSignal` stores it in `rtc.remoteKinds` even with no peer yet (the starter's label precedes the peer). Unlabelled video is a screen (older versions). The dialog's preview stream is the one sent (the camera opens once). Switching cameras uses `replaceTrack` on the same `MediaStream` (no renegotiation, friends keep the tile), and stops the old camera first: phones open one camera at a time; a failed switch reopens the previous one. Phones (web, `pointer: coarse`) choose Front/Back by `facingMode` (iPhones list several back lenses); computers choose by `deviceId`. Your own front camera is mirrored locally only. macOS: `NSCameraUsageDescription` in Info.plist and `cameraAccess` (main's `askForMediaAccess('camera')`), asked on first use, not at launch.
- **Images and GIFs in chat:** a chat message stays plain text; `imagesIn` in app.js shows up to 4 pictures for https links that are images: a GIF-service link (KLIPY `static.klipy.com/ii/…`; a Giphy page link `giphy.com/gifs/name-ID` becomes `media.giphy.com/media/ID/giphy.gif`) or any URL whose path ends in .png/.jpg/.jpeg/.gif/.webp/.avif. Not http, not SVG. Nothing is stored: each viewer's app loads the image from that site (`referrerPolicy: no-referrer`; CSP `img-src 'self' data: https:`), which is the owner's choice (the site sees who loads it). A message that is only image links shows only the pictures, captioned with the site unless it's a GIF service; 2+ pictures are a grid; a failed picture falls back to the link text. `?ww=&hh=` on a link reserves its size (the picker adds them). Tap a picture: the `#viewer` dialog shows it fit to the window with its link to copy. The **GIF** button's picker searches **KLIPY** (Giphy's API is paid now; Google shut the Tenor API on 2026-06-30): the app sends `{t:'gifs', q}` over the room socket, the room server (`searchGifs` in worker.js, KLIPY's Tenor-style `v2/search` and `v2/featured`) answers `{t:'gifs', q, results:[{title, preview, url, w, h}]}` or `{error}`. The key is the Worker secret `KLIPY_API_KEY` (set 2026-12-12 in the Cloudflare dashboard, like `GITHUB_TOKEN`; deploys keep secrets), so the key never ships in the app or the repo, and only room members can search. A test key allows ~100 searches/hour in total, so the room caches results 30 min (in memory), allows 10 searches a minute per member, and the app waits 600 ms after typing and caches per session. `host.js` answers searches with an error (no key there); pasted links still show. Tests point `KLIPY_API` at a fake (server test, and web e2e with `wrangler dev --var`); the web e2e answers the GIF hosts through CDP `Fetch`.
- **Mix rebuilds are queued** (`restartMic` chains `rebuildMic`): an older rebuild finishing last would put a stale mix on air.
- **Password guessing:** 5 wrong passwords from one address lock it out for a minute (`host.js`). The relay stays on every network on purpose: LAN friends and the Docker test join by LAN IP.
- **Updates:** `electron-updater` with a generic feed at `https://ping.shittydev.com/update` (`build.publish` in package.json, `UPDATES` in main.js). The repo is private, so the room server (`update()` in `server/worker.js`) holds a read-only `GITHUB_TOKEN` secret and redirects `/update/<file>` to that file of the latest release. Never put a token in the app. Windows/Linux check on launch and every 6 h, download in the background, and install on quit or from the green **Restart to update** button (`quitAndInstall(true, true)`: silent, then relaunch). main.js keeps one `update` state (`current` version, `state` downloading/ready/available, `next`, `percent`) and pushes it to the page (`onUpdate` in preload); `renderUpdate` in app.js draws it on the connect card and in the sidebar footer, because someone who can't connect needs the update most. The update button is `type="button"`: the connect card is a form. The mac app is ad-hoc signed, which Squirrel.Mac refuses, so mac reads `latest.yml` (Windows') and shows a **Download** button that opens the new dmg (`install-update` opens a URL main.js built, never one from the page). CI uploads `dist/latest*.yml` with the installers. Differential downloads always fall back to a full download (the old blockmap is in an older release). Verified on Windows (2026-12-12): a 0.2.1 build found, downloaded and sha512-verified 0.2.2 from a local feed that redirects like the room server.
- **Your own mix (per person):** each other member in the voice list gets Mute and a 0–100% slider, local only, saved in `localStorage.people` by **name** (ids change every join). `applyVolume(m)` is the one place that sets what you hear of a stream: Deafen or that person's mute → 0, else their volume, on `<audio>`/`<video>` (`volume`, `muted`) or the iPhone `GainNode`; it covers their screen-share sound too. Voice rows are kept in `voiceRows` and only re-inserted when the list changes: `renderVoice` runs several times a second while people talk, and rebuilding would break a slider mid-drag. No boost above 100%: `<audio>.volume` stops at 1, and moving desktop playback into Web Audio would add delay.
- **Zoom** is `webFrame.setZoomFactor` from the renderer (select + Ctrl/Cmd `=` `-` `0`), saved in localStorage. The keydown handler calls `preventDefault` so the mac menu's zoom doesn't step twice.
- **Room vs address** (`urlFor` in app.js): text with a dot or colon is a host address (`ws://ip:7777`); otherwise it's a room at `wss://ping.shittydev.com/room/<lowercased name>`; a full `ws://` URL is used as is (tests).
- **Reconnect:** a dropped connection saves `{address, password, voice}` in `sessionStorage`, reloads, rejoins (and rejoins voice); failures retry after 1, 2, 4 … 60 s. A rejection (`error`) or a manual Join/Host stops retrying. The app pings every 30 s.
- **The room server must answer a close** (`webSocketClose` calls `ws.close`); without it the app waited ~10 s before reconnecting.
- `chat.json` is written to a `.tmp` file and renamed into place. An unreadable file is kept as `chat.json.bad`, never overwritten.

## Commands
```sh
npm install
npm start          # run the app (start twice to test both sides on one machine)
npm test           # unit tests
npm run e2e        # two muted copies, full call check (screen share needs screen-capture permission)
npm run e2e:web    # the web app at phone size in headless Chrome (needs Chrome, and npm install in server/)
npm run dist       # installers into dist/: mac dmg (arm64 + x64), win exe (x64), linux AppImage (x86_64)
```
Artifacts are named `PingFloyd-<version>-<os>-<arch>.<ext>`. Builds have no certificate, so Gatekeeper and SmartScreen warn; the README explains how to get past that. The mac app is **ad-hoc signed** (`build.mac.identity: "-"`, `hardenedRuntime: false`): fully unsigned builds (0.2.0) had a broken Electron signature after electron-builder edited Info.plist, so Apple Silicon Macs called them "damaged" and *Open Anyway* didn't work. CI runs `codesign --verify --deep --strict` on the mac apps.

## On Windows (if you're continuing there)
- Install Node 22+ (`winget install OpenJS.NodeJS.LTS`) and git, then `npm install`. Electron downloads its binary on first `npm start`. npm 11 may list blocked install scripts: `electron-winstaller` is intentionally denied (we build NSIS, not Squirrel).
- `npm run dist` on Windows builds the `.exe` natively (verified; uses `build/icon.png`).
- Expect a Windows Firewall prompt the first time someone clicks **Host** (port 7777). `npm run e2e` triggers one for the dev `electron.exe` too (it hosts through the UI).
- Shared app/system audio uses WASAPI loopback (`audio: 'loopback'`): the track is created and its RTP arrives (verified); sound content not checked by ear. Loopback tracks are labelled "Fake audio" by Electron even without fake-device flags.
- `npm run e2e` passes on Windows 11 as is.
- The Linux docker test needs Docker Desktop. The `.sh` scripts need Git Bash or WSL.

## Status (as of 2026-12-11)
Verified on macOS (Apple Silicon), by measurement:
- Chat, password, and history surviving a host restart.
- Voice connects in ~0.2–0.5 s, including both joining at once on a fresh launch.
- Stereo Opus at 510 kbps with 10 ms packets (~100 pkt/s).
- Real built-in mic audio arrives at the other side.
- Latency readout: ~31 ms floor on one machine.
- Shared system audio arrives (packaged app).
- Screen share at 1670×1078, ~58 fps.
- Input mixer: summing, faders, per-input mute, stereo, removal; output device routing (VB-Cable).
- First launch of the packaged app.

Verified on Windows 11 (x64), by measurement:
- `npm test` and `npm run e2e` pass: voice connects in ~0.9 s, stereo 510 kbps, screen share 1920×1080.
- The packaged app (`dist/win-unpacked`) hosts a dev copy: chat, voice both ways, share, share without sound.
- Zoom shortcuts step once each and persist across a restart; Ctrl+R no longer reloads; copy/paste works without the menu.

Verified on Linux (Ubuntu 24.04 in Docker, arm64 native and x86_64 under Rosetta):
- The AppImage installs and runs.
- A Mac ↔ Linux call: chat both ways, voice both ways.
- Linux → Mac screen share (1920×1080), Mac → Linux screen share.

Release button verified (2026-12-12): *Run workflow* with patch committed "Release 0.2.6", built all three systems, released, and the `deploy` job put the web app live; two headless Chrome tabs at phone size then joined, chatted and talked through https://ping.shittydev.com.

Self-update verified on Windows 11 by the owner (2026-12-12), installed app, live room-server feed: 0.2.3 downloaded 0.2.4 at launch and installed it on quit; 0.2.4 showed the download progress and the green Restart button, which installed 0.2.5 and relaunched into it.

Verified against the live room server (2026-12-11), two muted Windows copies: join by room name, chat, voice in ~1 s, a dropped connection rejoins room and voice in ~0.2 s. A deploy (even with a changed var) did not disconnect anyone over 60 s, and chat history survived it.

Camera verified (2026-12-12, Linux cloud session, fake devices): `npm run e2e` under Xvfb (dialog through `cameraAccess`, arrives labelled "alice's camera", Stop removes the tile) and `npm run e2e:web` (computer picks a device; phone-sized tab picks Front/Back, goes live, Flip swaps tracks without renegotiating and frames keep arriving; two camera tiles side by side at 390 px; Stop and Leave clean up). In that session's headless Chrome on Linux, `(pointer: fine)` is false, so the web e2e's share-button check fails there (environment, not the app).

GIFs verified (2026-12-12, Linux cloud session) against a fake KLIPY: server test (members only, no-key error, results trimmed, cache, rate limit) and `npm run e2e:web` (picker trending + search, a picked GIF arrives as the GIF with its size, a pasted Giphy page link shows its GIF, other image hosts stay text).

**Not verified yet:**
- GIF search against the real KLIPY API (needs the `KLIPY_API_KEY` secret and a release), and real KLIPY/Giphy images loading in the desktop app and phones.
- Camera with real hardware: a webcam on Mac/Windows/Linux, the mac camera prompt in the packaged app, Continuity Camera, and iPhone/Android front/back and Flip on real phones.
- TURN (no key created yet), and rooms across two real home networks.
- A room server restart that actually drops sockets (deploys didn't); the app path is the same as the tested client-side drop.
- A Windows ↔ Linux/Mac call (this PC had no Docker or WSL).
- Windows shared sound by ear, including the expected echo of friends' voices.
- Mixer **Add app** with real sound: listing apps and starting a capture (Apple Music) work, also in the packaged app; system capture minus a process delivers steady 10 ms chunks. No app was playing during testing, so a single app's sound arriving was not seen.
- The live-input sync delay (`liveDelay`) against a real cable measurement.
- A call over real Tailscale between two homes.
- The packaged Ping Floyd app's first launch since the call-start fix (it was waiting on a macOS mic permission click).
- Linux on a real Wayland desktop (the PipeWire portal picker).
- Self-update on Linux (AppImage) and the mac Download button.
- The web app on real phones (iPhone Safari, Android Chrome), including voice with the screen locked, the home-screen install, and the iPhone loudspeaker fix (the owner heard friends only from the earpiece on iPhone Safari before it). Verified only in headless Chrome at 390×844 (2026-12-12): join, chat, voice with audio, mixer, leave, no page errors.

## Backlog / ideas discussed (not started)
- Releases: `.github/workflows/release.yml` builds all installers and publishes a GitHub Release when the owner clicks *Run workflow* with patch/minor/major (the `version` job runs `npm version`, commits "Release x.y.z" to main as github-actions and pushes; that push starts no new run, so this run builds and releases that commit via `needs.version.outputs.sha`); then the `deploy` job runs the server tests and `wrangler deploy` (secrets `CLOUDFLARE_API_TOKEN`, `CLOUDFLARE_ACCOUNT_ID`), or when a push to `main` carries a `package.json` version with no `v<version>` tag yet (the release creates the tag), or when a `v*` tag is pushed. Claude's sessions can push to `main` but not push tags, so bumping the version on `main` is how a session releases. Private repo: friends need collaborator access. Not done: running `npm run e2e` in CI.
- Code signing (removes OS warnings). Optional Cloudflare rate-limiting rule on ping.shittydev.com (dashboard; wrangler's login can't). LiveKit SFU past ~4 viewers (mesh upload scales per viewer).
- Jamming: WebRTC voice can't get under ~25 ms one-way (jitter buffer, packetization). For playing in time, the recommendation is SonoBus/JackTrip/Jamulus alongside the app. A friend suggested delaying everyone to the longest path. That's possible via `RTCRtpReceiver.jitterBufferTarget`, but it only aligns remote players with each other and doesn't remove lag; NINJAM-style one-bar delay is the musical version.
- Push-to-talk, Linux shared audio.
- Name: "Ping Floyd" parodies a band name. Fine privately; rename before any public release.
