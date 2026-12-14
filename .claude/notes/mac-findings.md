# Mac findings (2026-12-13 / 14)

Apple Silicon MacBook Pro, macOS 27.2. Interface: a Neural DSP Quad Cortex over USB (48 kHz). Plug-ins installed:
TONE3000, Neural DSP Archetypes, IK TONEX, Fractal Cab-Lab 4, Sonnox, Toontrack, GetGood Drums, ML Sound Lab and
others. Also VB-Cable and an Aggregate Device (VB-Cable only). Built-in mic at 44.1 kHz.

Each item: what was done, what was expected, what happened. Numbers also in history.md.

## 1. Automated
- **`npm test` (main, 2026-12-14):** expected all pass. 129 pass, 1 skip (editors; with `PF_EDITOR_TEST=1` they pass too).
  Two notes:
  - `npm test` uses a fixed port (17777) and `npm run e2e` uses 7777, so two runs at once in different worktrees fail
    each other (`EADDRINUSE`, then `chat.json` ENOENT in 9 host tests). One run at a time per machine, or
    `PF_PORT_OFFSET` for `npm test`.
  - Under load (an e2e in parallel), `console: a strip's plug-in latency delays the track…` timed out once on
    `remove` with a real installed VST3 (15 s); alone it passed 2 of 2.
- **`cd server && npm test`:** 41 pass.
- **`PF_NATIVE_NULL=1 npm run e2e` (main):** 146/146 before #144. After #144, one check failed on every Mac run:
  the reconnect's "mixer's own window open". Cause: an app bug, fixed in #154 (below). With it: 147/147. Voice
  connects in 312–436 ms; screen share (fake capture) 1920×1080 @ 20 fps; camera (fake) passes (access was already
  granted).
- **`npm run e2e:web`:** 135/135 (on #144's branch), "Share → browser picker → live" passed here too.
- **`npm run perf` (main 50ec2dc, the machine otherwise idle):** startup median 505 ms (Windows ~520); CPU at rest
  0.2–0.3 %; in a call 22.7 % (Windows ~15 %); call + mixer open 45.3 % (Windows ~14 %), renderer task time 87 ms/s
  vs 25 ms/s without the mixer. The meters are capped at 30 fps on any refresh rate (`drawMeters`), so the 120 Hz
  screen isn't it; likely the Retina display (3456×2234, 2× scale: 4× the pixels per composite of the mixer
  window). Not looked into: worth a look (e.g. perf with `--force-device-scale-factor=1`, or drawing the meters on
  one canvas).

## 2. Look and feel
A muted desktop copy (CDP screenshots and measurements) and the web e2e's 54 `SHOTS`, checked against section 2's list.
This Mac has *Show scroll bars: Always*, so every native scrollbar is permanent here: the auto-hiding ones weren't seen.
- **Fine:** `<html class="mac">` in the main window and both pop-outs (native scrollbars, not the app's grey ones); the join
  screen; the call dock under the tiles, wrapping at 125/150 % and never over them; User settings; dialogs (title,
  × top right, buttons right); the person card; file cards, players, the image placeholder, code copy; the mixer at its
  default size and maximised (faders 291 / 440 px, lamps lined up with the master, the popover following its strip);
  ⌘K and ⌘/ (Meta, not only Ctrl); Tab focus rings in the dock and dialogs; nothing overlapping at 1280×800 (a 13"
  MacBook's default window) at 100 and 125 %.
- **Fixed (PRs below):**
  - at 150 % zoom Mute, Deafen and the gear were under the window: the sidebar didn't scroll (#159);
  - the mixer's own window at its minimum (480×380 outer = a 348 px page under the mac title bar) cut every strip's
    Solo/Mute row and set the master's lamps 37 px above the strips' (#164: minimum 440);
  - the mic wells' 0.28 px overflow (whole-pixel rounding in `fitFaders`) showed a scrollbar at the default size,
    cutting "Standard" to "Stan…" (#164), and the web mixer scrolled 3 px sideways (#164);
  - the jam control bar wrapped to two rows under ~800 px with R arms (#160), track names cut with no ellipsis, the
    clip popover's plain sliders, the zoom box over the empty song's card (#160);
  - letter icons: white on yellow/teal/orange/green/red/pink was 1.9–3.8:1, now dark ink there (≥ 4.6:1); Keyboard
    shortcuts' extra 20 px gap; the × on unset keys; the person card's Guitar value out of line; the chat not kept at
    the bottom when the riff bar opens (#161); the host's Copy link 4 px off (#159).
- **Left (taste or tiny):** "Message #general" wraps in the message box at 150 %; the default name colour and "silver"
  look alike in the profile; Add input's DAW / Music option is narrower (its ?); 4+ R arms still wrap the jam bar.

## 3. Mac-only behaviour
- **Release dmg (0.2.33):** expected a valid ad-hoc signature. `codesign --verify --deep --strict` passes,
  `Contents/Resources/pf-host` universal and signed, the mic usage string present.
- **The old Download button (0.2.32):** expected "Download Ping Floyd 0.2.33". It shows, and its URL
  (`/update/PingFloyd-0.2.33-mac-arm64.dmg`, and x64) resolves to the release asset. Not clicked.
- **In-app update (0.2.39 → 0.2.40, the live feed, /Applications owned by the user):** expected a background download,
  Restart to update, no Gatekeeper prompt. It staged 0.2.40 in `/Applications/.pf-update` ~9 s after launch;
  **Restart to update** relaunched 0.2.40 in ~2 s; a plain ⌘Q swapped without relaunching (by design); the installed
  app has no quarantine and passes `codesign --verify --deep --strict`; the staging folder is gone; mic permission
  kept (`getMediaAccessStatus('microphone')` = `granted`). Not tried: an admin-owned /Applications, a standard user.
- **First install:** a dmg downloaded by a browser carries quarantine (`spctl` rejects the ad-hoc app); the README's
  `xattr -cr` (or Open Anyway) clears it once. Expected, needs notarization (a paid Developer ID) to go away.
- **Microphone through pf-host:** expected pf-host (a child of the app) to get real input through Ping Floyd's
  permission. In the 0.2.33 app: `micAccess` true, the Quad Cortex opened, pf-host's input peak −83.5 dBFS (its noise
  floor, not the exact zeros a denied mic gives).
- **Debugging a running packaged app:** `kill -USR1 <main pid>` opens Node's inspector on 127.0.0.1:9229 (our builds
  leave that fuse on); `webContents.executeJavaScript` then reads the page. Close it with `require('inspector').close()`.

## 4. Audio on real hardware
- **Quad Cortex (CoreAudio):** listed with 8 in / 8 out and its own names (Dry Input 1/2, Wet Signal L/R, From Grid
  5–8; XLR/TRS outs, To Grid 5–8). Round trip 3.8 ms at 64 frames, 6.5 ms at 128. 0 dropouts over 3 minutes;
  Hear yourself off keeps every output at exact zeros. Noise floors: Wet L/R ≈ −83 dBFS, Dry 1/2 ≈ −87 dBFS.
- **The owner playing through TONE3000 into a call:** worked. The "Friends hear" meter didn't move at first: the
  master Mute was on (its meter reads the sent track, which Mute disables). Not a bug, but easy to misread.
- **CPU (null device, 64 frames):** pf-host alone 2.9 %; with TONE3000 loaded (no capture) 22 %, which is TONE3000's
  own 16 realtime "DSP Worker" threads (~1 % each, woken every block). pf-host's own processing: 0.02 ms of each
  1.33 ms block.
- **Plug-in scan:** lists the installed VST3s. ML Drums prints a bare path on stdout while scanned; the scan skips
  non-JSON lines.
- **Vocal strip's aux device (#131, on its branch):**
  - VB-Cable and the Aggregate Device as the aux, 10 min each: 0 underruns/overruns, ratio within ±0.02 %, fill at the
    base target, outputs exact zeros.
  - The built-in mic as the aux, 10 min: a real signal (−51…−58 dBFS rms). The first minute had 4 underruns and
    ~0.5 s of silence; the margin grew, then shrank back over ~5 min with one 64-sample gap per shrink; steady and
    gap-free from minute 6. One +12.1 dBFS peak (the aux bus isn't clamped).
  - **Found:** on macOS, opening a device not at 48 kHz set its rate for every app (JUCE's CoreAudio open) and left
    it there. Fixed for the aux in #150 (refuses with how to fix it); the main device still switches.
  - The null-aux unit test failed 1 of 3 full runs under load (ratio pinned at the 0.1 % steer limit).

## Fixes made
- #145: the jam bar's round Record button's dot sat ~6 px high (its hidden label was a second grid row). Merged.
- #150 (into #131's branch): the aux refuses a non-48 kHz device on macOS instead of switching its rate.
- #154: closing and quickly reopening the mixer's (or song's) own window reused the closing window, which then closed
  the mixer. Closed: the other session merged the same fix to main first (64e82de, c4bb4cc); with it, 147/147 here.
- #159, #160, #161, #164: the look-and-feel fixes in section 2.

## Not done here
- `npm run latency` and `monitor-latency`; the jam room recording, Clip that and screen share with sound on real
  hardware; Start with the computer, the Dock badge and bounce, global hotkeys; Continuity Camera; an admin-owned
  /Applications or a standard user for the updater.
