# Mac test plan (for a person or a Claude agent on a Mac)

Most of Ping Floyd is built and tested on a Windows PC. The owner wants **Mac and Windows equally good**, and many
things have never been tried on a real Mac. This file is what to run and what to look at there. Read
`.claude/CLAUDE.md` first: it has the rules, and every feature's details.

Written 2026-12-14 for the 0.2.41 batch. Until they merge, two items live in open PRs: the jam control bar (#136, branch
`ui-jam`) and the vocal strip (#131, branch `vocal-aux`). Test `main` after the 0.2.41 release, or check those branches out.

## Rules (strict, from the owner)
- **Every app copy you launch for testing runs with `--mute-audio`** (`npm run e2e` already does). An unmuted copy once
  blasted a test tone through the owner's speakers. Hand testing the real app (`npm start`, the installed app) is fine:
  that is a person listening on purpose.
- Never push to `main`: a branch, a PR, `gh pr merge`. Fixes get a ponytail review (`ponytail:ponytail-review`) before merge.
- No GPL/LGPL/AGPL/commercial code. Lucide icons only. Untrusted text through `textContent`.
- Don't sign in to the real TONE3000 from tests. Signing in by hand inside the plug-in, with your own account, is fine.
- Don't mention the Beth easter egg in CHANGELOG.md or user docs.

## Setup
```sh
xcode-select --install          # once
brew install node@22 cmake ninja gh   # once (Node 22+; macOS ships none)
# Google Chrome in /Applications (or set CHROME=<path>) for npm run e2e:web
git clone https://github.com/awgibson/ping-floyd && cd ping-floyd
npm ci && (cd server && npm ci)
npm run native:build            # pf-host, the native guitar engine (universal binary, ~1–2 min cold)
```
The first `npm start` asks for the microphone; allow it (System Settings > Privacy & Security > Microphone). Screen
recording permission is asked on the first share.

## 1. Automated, in this order
| Command | Expect | Notes |
|---|---|---|
| `npm test` | all pass; the TONE3000, effects and editor subtests skip until those are installed (run it again after section 4 with `PF_EDITOR_TEST=1`) | `.github/workflows/native-mac.yml` runs this on a GitHub Mac too |
| `cd server && npm test` | all pass | |
| `npm run e2e` | `all checks passed` and ~146 | Two muted copies on the null audio device. One run at a time (port 7777). Takes ~10 min. The first run brings camera and Screen Recording prompts (for Electron or your terminal): allow them and run again. |
| `SHOTS=/tmp/pf-shots npm run e2e:web` | all pass but maybe "Share → browser picker → live" (headless Chrome reports no fine pointer) | Look at the screenshots in `/tmp/pf-shots` |
| `npm run perf` | compare with Windows: startup ~520 ms; CPU in a call ~15 %, call + mixer open ~14 % | Write the numbers down |
| `npm run latency`, `npm run monitor-latency` | voice one-way ~40 ms floor | never run on a Mac (known Mac numbers: the latency readout's floor ~31 ms; a Quad Cortex at 3.8 ms round trip at 64 frames) |

A failure: note the exact check name and output, and whether it fails twice.

## 2. By hand: look and feel (the UI redesign, December 2026)
Use `npm start` (or the release's dmg). For a second person in the room: a second `npm start` on the same Mac (headphones;
only the packaged app is single-instance), a second Mac, or the web app (https://ping.shittydev.com) in a browser tab. Compare with Discord or Logic where it helps.
- **Scrollbars:** the Mac keeps its own thin auto-hiding scrollbars everywhere (chat, member list, mixer strips, jam
  timeline, dialogs), also in the popped-out mixer and song windows (`<html class="mac">`). No permanent grey bars.
- **Join screen:** saved rooms as rows with letter icons; × forgets; Room before password; "Or host a server on this computer".
- **Sidebar and voice:** in a call, the call view has a dock under the tiles (Mute, Deafen, Share, Camera, Soundboard,
  Click, Clip, Mixer, red Leave). At 125 % and 150 % zoom (User settings > Zoom, or ⌘ + / ⌘ −) it wraps under the
  tiles and never covers them. The chat view: Mute/Deafen by your name, Mixer and Leave by "Voice connected".
- **User settings** (the gear by your name): profile, name, Do Not Disturb switch, keyboard shortcuts, zoom. Escape
  and clicking outside close it.
- **Dialogs:** every dialog has a title and × top right, buttons on the right. The person card (click a friend):
  colour band, volume, guitar row, latency graph, the admin ⋯ menu.
- **Chat:** files as cards (icon, name, size, Download); audio files and riffs play in the card; a broken image shows
  an "image off" placeholder; code blocks have a copy icon.
- **Mixer** (its own window): each strip carries its settings (Noise, Gate, In 1/In 2; on Low latency strips the
  buffer slot, Hear on, Powered by TONE3000); a slot opens a popover. **Resize the mixer window** small (480×380),
  default and full screen: faders grow and shrink, strips line up, the rack shows whole when there's room, the popover
  follows its strip. No settings section under the strips, no footer.
- **Jam room** (Jams > a song, then the pop-out button in its header): the control bar is one row (Logic-like: ⏮, Play,
  Play for everyone, round Record, LCD in the middle, Loop/Punch/Click/Snap icons, ⚙). **Resize the song window**: at
  its smallest (720×420) nothing is cut off; tall, the empty row under the tracks fills the window.
- **Keyboard (⌘, not Ctrl):** ⌘K quick switcher, ⌘/ shortcuts, ⌘Z / ⌘⇧Z undo/redo in the jam room, ⌘ + wheel zoom
  in the timeline, Tab through the dock and dialogs with visible focus rings. Check that no Ctrl-only shortcut is
  needed anywhere.
- Fonts, emoji and icons render crisply (Retina); nothing overlaps at the default window size on a 13" MacBook.

## 3. By hand: Mac-only behaviour that was never tried on a real Mac
- **Window close and the Dock:** the red close button hides the window and voice keeps going; clicking the Dock icon
  shows it again; ⌘Q quits. Menu bar icon menu: Open Ping Floyd, Mute/Unmute, Deafen/Undeafen, Restart to update (only when one is ready),
  Close button quits the app, Start with the computer (packaged app only), Quit Ping Floyd.
- **Start with the computer** (in the installed app): turn it on, log out and in. Expected: starts hidden. Known risk: macOS 13+ may not set
  `wasOpenedAtLogin`, so it may open visible.
- **Unread badge and attention:** a message in another channel while the window is in the background: the Dock badge
  (a number for mentions/DMs, • otherwise) and a bounce for a mention or DM; a notification banner.
- **Global hotkeys** (User settings > Keyboard shortcuts): set ⌘⇧M / ⌘⇧D; they work from another app.
- **Microphone and camera prompts** in the packaged app (first use), Continuity Camera as a camera.
- **Screen share with sound** (the packaged app, not `npm start`: the dev Electron.app likely lacks
  `NSAudioCaptureUsageDescription`, which makes the sound a silent track): share the screen or a window with "Include computer sound": friends hear it. Expected
  on Mac: they also hear themselves (Electron's loopback can't exclude our own process); note how bad it is.
- **Self-update** (`mac-update.js`, from 0.2.35 on): install an older release's dmg (0.2.35 or later, e.g. 0.2.40) into
  /Applications, open it, wait for "Restart to update" (checks every 30 min, or relaunch), restart. Expect the new
  version, no Gatekeeper prompt, mic permission kept, Dock icon fine, and `codesign --verify --deep --strict` passing on
  the installed app. Closing the window out of voice with an update ready restarts into it. As a standard (non-admin)
  user with an app an admin installed, and for a copy run from the dmg: expect the **Download** button with a reason
  (e.g. "Ping Floyd's folder isn't writable…"), not an in-app swap.
- **First install:** the dmg needs right-click > Open (or Open Anyway) once: confirm that's the only prompt.

## 4. Audio on real hardware (the most valuable part)
Needs an audio interface (any class-compliant USB interface) and a guitar or a mic; headphones on. **Set the interface
to 48,000 Hz in Audio MIDI Setup first**: pf-host runs at 48 kHz only (the vocal strip refuses other
rates). pf-host reads the input through the app's microphone permission: with it off, joining voice says how to allow it.
- **Mixer > Add input > your interface > Low latency on:** pf-host opens it through CoreAudio. The latency line
  (e.g. "You hear yourself 5.3 ms late"; expect under 10 ms at 64/128 frames), buffer 64/128/256, no dropouts (the slot's light stays green, not amber).
  Hear yourself through the interface's outputs ("Hear on").
- **Effects:** + in the rack lists installed VST3s (`~/Library/Audio/Plug-Ins/VST3` and `/Library/Audio/Plug-Ins/VST3`; VST3 only:
  AU-only effects are not listed); add one, bypass it, move it.
  "Install free effects" (Dragonfly Reverb, BYOD, ChowTapeModel, Surge XT Effects) installs without running their
  installers. A plug-in downloaded with a browser (quarantined) loads too.
- **TONE3000:** install its VST3 (https://www.tone3000.com/plugin/download), pick it as the amp, open its window, sign
  in with your own account, load a capture. "Powered by TONE3000" shows. The VST3 is found, or its AU (`TONE3000.component`) if only that is
  installed; its window opens in front of Ping Floyd; pf-host shows no Dock icon; the capture is still loaded after
  quitting and reopening.
- **In a call with a friend:** they hear your guitar on its own track (their person card has a Guitar volume/mute);
  Send off keeps it private; the backing track (the TRACK slot's + on the first guitar strip: Load a backing track) plays to you and, with its Send
  on, to friends.
- **Vocal mic beside the guitar** (once the vocal-strip PR #131, branch `vocal-aux`, is merged): a second device (e.g. the
  built-in mic or a USB mic) as a vocal strip next to the interface: no drift or crackle over 10 minutes.
- **Jam room recording:** record a loop on a guitar strip with count-in; the take lands in time (play it against the
  click). Record with two strips armed. With a friend, both record at once on different tracks (track locks): each
  sees the other's REC on that track only. Export (WAV 24, MP3) opens a save dialog as a sheet; drag a region out to
  Finder and to a DAW (Logic/GarageBand); drag a WAV from Finder onto a track.
- **Clip that** (✂ in the call): turn the buffer on, play, Clip that, Save as a jam song: a track per person; a
  friend's received audio is in it (never checked on a Mac).
- **Latency numbers:** `npm run monitor-latency` per output device, and the mixer's latency line for each buffer
  size. Write them down: the scripts have never been run on a Mac.

## 5. Reporting
- Write findings to `.claude/notes/mac-findings.md` on a branch `mac-findings-<date>`: each item as **what you did,
  what you expected, what happened**, screenshots in `.claude/notes/mac-shots/` (small PNGs), the macOS version, Mac
  model (Apple silicon or Intel), interface and plug-ins used. Open a PR with it (`gh pr create`).
- Fixes found along the way: one PR per fix, each with a ponytail review, `npm test`, and `npm run e2e` before merge.
- Record any measured numbers in `.claude/notes/history.md` (as the Windows ones are) and keep `.claude/CLAUDE.md`'s
  "Not verified" notes true (remove what you verified, with the date and "Mac").
