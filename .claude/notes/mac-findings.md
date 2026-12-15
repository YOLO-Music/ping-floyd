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

## 5. 0.2.41 and later (2026-12-14, evening; main 02033cf … 6d8419d)
- **Release 0.2.41's mac files:** latest-mac.yml's sizes and sha512s match both dmgs (and GitHub's digests);
  `ping.shittydev.com/update/latest-mac.yml` serves the same file; both apps verify (ad-hoc), arm64/x86_64 main
  binaries, universal pf-host (`--scan`: 15 plug-ins, also its x86_64 half under Rosetta), the four usage strings, and
  each copy starts (v0.2.41, `native.available()`, pf-host up, no console errors).
- **In-app update 0.2.40 → 0.2.41 (the owner's app):** Restart to update swapped and relaunched in ~2 s, signature
  valid, no quarantine, `.pf-update` gone. **Found:** the mic permission went from granted to not-determined: an
  ad-hoc app's designated requirement is its cdhash, so TCC sees every build as a new app. Fixed by #197 (a
  self-signed certificate in `MAC_SIGN_P12`, made 2026-12-14, SHA-1 B7F69835…D19A25A): one last prompt on the first
  signed update, then kept. Not yet confirmed by a click on two signed builds.
- **Latency** (`npm run latency`, loaded machine): one-way voice 38–54 ms on the mic path, 33–42 ms on the mix path,
  the same range as Windows; the estimate within ~±12 ms. On a Mac the fake mic is silent unless the audio service's
  sandbox is off (latency.js now adds `--disable-features=AudioServiceSandbox` on darwin).
  `monitor-latency`: MacBook speakers base 5.3 / output 27 ms (`'interactive'`), VB-Cable and the Aggregate 5.3 / 11;
  **`latencyHint: 0` is clean on CoreAudio** (128 frames: 2.7 / 22 and 2.7 / 5 ms, 0 underruns, clock within 0.02 %
  over 30 s), unlike Windows' virtual devices: a possible 5–6 ms for hearing yourself on a Mac, not adopted (30 s
  only). Capture: the built-in mic reports ~54 ms (it runs at 44.1 kHz), VB-Cable and the Aggregate ~3 ms.
- **Scrollbars, "Show scroll bars: When scrolling"** (set for the dev app only): every scroll area is an overlay (no
  gutter, nothing narrowed, gone ~2.5 s after scrolling); with Always each has its 15 px gutter. The mixer's `--sb`
  follows.
- **Dock badge** (screen locked, read through main's inspector): `•` for a plain message, `1` for an @mention with a
  bounce request and a toast, `2` after a DM; reading clears it. The bounce and toasts weren't seen (locked screen;
  the dev Electron isn't in Notification Center).
- **Global hotkeys:** set, rebound, cleared, a press toggles Mute/Deafen (out of voice too), a clash between the
  app's own two keys is caught. **Found:** a combo macOS owns (⌘Space, ⇧⌘3) registered "fine". Fixed by #190.
  Real key presses from another app weren't tried (the terminal has no Accessibility permission).
- **App menu:** Electron's default menu kept ⌘R (reload: dropped the call), ⌥⌘I and a zoom of its own. Fixed by #192
  (roles only; View keeps Full Screen).
- **Tray / window / Dock:** the red button hides both windows with the call going on; the Dock brings them back; the
  tray menu's Mute/Deafen and "Close button quits the app" work; ⌘Q in voice quits cleanly (pf-host too).
  **Found:** a left click on the menu bar icon also emitted `click`, bringing the window back while opening the menu.
  Fixed by #193. The icon is full colour (the unread dot needs it), legible on dark and light bars.
- **Start with the computer** (the installed app, restored after): registers an SMAppService login item and macOS
  posts "Ping Floyd will open automatically when you log in". `--hidden` is dropped (that item type has no
  arguments), so a login start relies on `wasOpenedAtLogin`: may open visible. A real login wasn't tried.
- **Screen share with computer sound:** **found:** without "System Audio Recording" permission macOS hands over an
  already-ended track (no prompt), so friends got nothing and the sharer wasn't told; and the sound went through the
  voice processing (mono, echo-cancelled). Fixed by #198 (a notice with where to allow it; processing off).
- **Camera** (the built-in camera, ~21 s on): 480p/720p/1080p at 30 fps, quick changes open the camera once, sending
  and switching keep the friend's tile, Stop releases it. Continuity Camera and a second camera: none here.
- **Vocal strips and stereo:** L 330 / R 440 Hz arrive apart (≥ 65 dB) on the voice and the guitar track; a vocal
  with amp None is on the voice track only, an amp moves it to the guitar track and back; per-person guitar/voice
  controls each touch only their track.
- **Jam recording on a real CoreAudio device (VB-Cable, 64 samples):** 0 dropouts over ~9 min, two inputs in one take
  from the same sample, the R menu routing, a browser strip's amber warning. VB-Cable reports 0 latency, so its takes
  land ~62 ms late until the ⚙ Recording offset is set (then −0.7 ms). **Found:** Record in a never-played song started
  from pf-host's last playhead, not the clicked bar: fixed by #201.
- **Tuner** (pf-host's YIN): exact on the null device's 110/220 Hz, E4 +2 cents for 330 Hz, ~17 readings/s, ~1 %
  CPU per tuner. At the mixer window's minimum the tuner opened out of sight: fixed by #195.
- **Jam top bar:** the desktop-only "Plays for" select took the global `select { width: 100% }` and pushed the
  Record button out of view: fixed by #207.

- **Mixer CPU** (`npm run perf`; the earlier 45 % didn't reproduce on a calmer machine: voice 9 %, mixer open
  15–18 %, ~1.8× the call as before): the meters are the whole cost (meters off ≈ the call; a second window and
  `--force-device-scale-factor=1` cost nothing measurable: macOS composites in WindowServer). Their 30 fps cap still
  woke a full frame at 120 Hz (`requestAnimationFrame` every vsync, 3 of 4 dropped). #210 waits 25 ms, then asks for
  a frame: −2…5 points, −9…12 ms/s of main thread, the same rate. Side note, not looked into: after the mixer is
  opened and closed, the call's audio threads stay a few ms/s busier.

## Reported by friends, not reproduced
- **2026-12-14, a friend (probably on a Mac; 0.2.41):** "recording voice worked, but once you recorded it, you couldn't
  play back anything till you left the app and loaded it again." Not reproduced here (two muted copies, in and out of
  voice, mic and Low latency strips, pending and finished uploads, second takes: Play always played). Best guess: the
  song's Web Audio context (`jam.ctx`) failed (an output that went away, e.g. a Bluetooth headset switching to its
  call profile when the mic opened) and stayed failed. #203 makes the next Play start a fresh context after an
  `error`. Unconfirmed: ask what they used (headset, Play friends through) if it happens again.

## Not done here
- A real login (Start with the computer); a real click on the menu bar icon and real ⌘ keys (no Accessibility for the
  terminal); the Dock bounce and toasts seen by eye; Continuity Camera; an admin-owned /Applications or a standard
  user for the updater; the TCC grant kept across two certificate-signed builds (needs a click).
