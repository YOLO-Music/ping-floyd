# Mac test plan (for a person or a Claude agent on a Mac)

Most of Ping Floyd is built and tested on a Windows PC. The owner wants **Mac and Windows equally good**, and many
things have never been tried on a real Mac. This file is what to run and what to look at there. Read
`.claude/CLAUDE.md` first: it has the rules, and a map to each area's notes.

Written 2026-12-14 for the 0.2.41 batch and updated for 0.3.0. Test the 0.3.0 release (or `origin/integ67`, the release candidate).

## Rules (strict, from the owner)
- **Every app copy you launch for testing runs with `--mute-audio`** (`npm run e2e` already does). An unmuted copy once
  blasted a test tone through the owner's speakers. Hand testing the real app (`npm start`, the installed app) is fine:
  that is a person listening on purpose.
- Never push to `main`: a branch, a PR, `gh pr merge`. Fixes get a ponytail review (`ponytail:ponytail-review`) before merge.
- No GPL/LGPL/AGPL/commercial code. Lucide icons only. Untrusted text through `textContent`.
- Don't sign in to the real TONE3000 from tests. Signing in by hand inside the plug-in, with your own account, is fine.
- Don't mention the hidden easter egg in CHANGELOG.md or user docs.

## Setup
```sh
xcode-select --install          # once
brew install node@22 cmake ninja gh   # once (Node 22+; macOS ships none)
# Google Chrome in /Applications (or set CHROME=<path>) for npm run e2e:web
git clone https://github.com/YOLO-Music/ping-floyd && cd ping-floyd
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
- **Self-update** (`desktop/mac-update.js`, from 0.2.35 on): install an older release's dmg (0.2.35 or later, e.g. 0.2.40) into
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
- **Vocal mic beside the guitar**: a second device (e.g. the
  built-in mic or a USB mic) as a vocal strip next to the interface: no drift or crackle over 10 minutes.
- **Jam room recording:** record a loop on a guitar strip with count-in; the take lands in time (play it against the
  click). Record with two strips armed. With a friend, both record at once on different tracks (track locks): each
  sees the other's REC on that track only. Export (WAV 24, MP3) opens a save dialog as a sheet; drag a region out to
  Finder and to a DAW (Logic/GarageBand); drag a WAV from Finder onto a track.
- **Browser takes sync themselves (#538), after release:** a take over 22 s from a strip without Low latency.
  MacBook speakers and the built-in mic in Music mode: clap on the click, zoom in: within ~2 ms, and the status line and
  ⚙ say "Synced to what your mic heard". Closed headphones: "Your mic didn't hear the song", placed by the Recording
  offset. Voice mode (echo cancellation) on Web Audio playback: expect "didn't hear". A Bluetooth output isn't supported
  for recording: opening a song says so once.
- **Clip that** (✂ in the call): turn the buffer on, play, Clip that, Save as a jam song: a track per person; a
  friend's received audio is in it (never checked on a Mac).
- **Latency numbers:** `npm run monitor-latency` per output device, and the mixer's latency line for each buffer
  size. Write them down: the scripts have never been run on a Mac.

## 5. 0.2.42 / 0.3.0 features to check on a real Mac
Test `main` after the 0.2.42 release (or `origin/integ62`). Interface at 48 kHz, headphones, a friend in the call (a second
copy, a second Mac or the web app). **RISKY** = new, touches audio or timing, or a suspected bug: spend time there and note exact numbers.

### In 0.2.42
- **Audio quality and fixed bitrate:** friend on the other end; set Max, then High, then Data saver (Settings). Pass: the
  friend hears each setting for the whole call (no sag or dulling over minutes); in `chrome://webrtc-internals`-style stats or the
  latency graph, the send rate stays at the picked rate. Mute your mic: the send drops to ~0 kbps, unmute and it returns. **RISKY**
- **Protect from clipping** (mixer master strip, on by default): play a hot guitar (or shout) into the call. Pass: the GR bar
  moves on peaks, the friend hears no distortion, and ordinary playing and talking show no pumping or dulling. Turn Protect
  off and the same peak clips for them. **RISKY**
- **Input trim:** every strip has Trim and an input meter (amber when hot). With a real interface turn its gain up until it
  clips: the strip warns the converter is clipping; turn the interface knob down and the warning clears. Auto level off per mic sticks.
- **Song strip / Plays for:** a jam song's strip: Just me (only you hear it), Into the call (friends hear it, "In sync (+N ms)"),
  Everyone (the song plays for all). Pass: each hears exactly who they should and nobody gets it twice.
- **My ears:** the mixer's My ears side (and click a friend's tile or name): each friend has Voice and Instrument faders, a
  mute each, a live level; also your output, Instruments off, Deafen.
  **RISKY: the Voice fader must change the voice and not the guitar.** The friend talks while playing: pull Voice down, the
  voice drops and the guitar stays; pull Instrument down, the reverse. Repeat after the friend rejoins, after you rejoin,
  with two friends, and while dragging fast. Any swap is a bug (suspected race): note the order of steps.
- **Jam voice:** open a song, Join jam voice. Pass: friends in it hear you; Play starts the song for everyone; a friend joining
  late hears it from where it is; your takes are heard live. **RISKY**
  **One metronome:** Click for everyone waits while a song plays for everyone, and in a jam voice follows the song's tempo. Pass: never two clicks.
- **Markers:** double-click the strip under the bar numbers (or M) to add; drag, name, click to jump. Share this spot into
  chat: the link opens the song at that bar for the friend.
- **Jam extras:** song notes (gear menu) save and show for the friend; Duplicate song makes an independent copy; an armed
  track shows an input meter that moves with your playing before the take; Export with normalize to -1 dBFS peaks at -1 (check in a DAW).
- **Built-in Reverb/Delay/EQ/Compressor** (top of the + list on a Low latency strip): add each, click its name for sliders.
  Pass: no zipper noise or clicks while dragging sliders (use a sustained note), bypass and unbypass are clean (no pop, no
  tail cut or doubled), settings survive quitting and reopening the app. **RISKY**
- **DAW hookup on Mac:** install BlackHole or Loopback, route the DAW's output to it, Add input > that device. Pass: the DAW's
  signal check says it hears signal, friends hear the DAW, stereo stays stereo (pan something hard left: the friend hears left only).
- **Optional accounts:** sign up on the web (https://ping.shittydev.com), sign in on the Mac app: settings arrive; change one
  on the Mac, it shows on the web; sign out keeps guest use working; a guest join still works untouched.
- **Vocal strips on a 44.1 kHz built-in mic** (never tried on a real Mac) **RISKY**: (a) with the built-in mic at 44.1 kHz, add it as a vocal strip and
  record a take into a jam song: it lands in time and at the right pitch (not sped up or down). (b) Mid-take, change that
  device's rate in Audio MIDI Setup (or from another app): expect a clear message or a clean recovery, no crash, no wrong-speed audio. (c) Unplug a USB mic (or
  switch the input) during a call and during a take: the strip shows it gone, the call survives, plugging it back in recovers.
- **Status page:** https://ping.shittydev.com/status shows the live version.

### Also in 0.3.0 (these were "coming"; they now ship)
- **MIDI files and instrument tracks, with auto-bounce:** + Track > Keys/Bass/Pad/Drums, or drop a .mid in. It plays through the
  synth on the right notes and tempo; edit a part and "Bouncing..." shows on the track, then a friend (even on the web) hears it.
  Drag a region out as .mid and open it in GarageBand or Logic: same notes, timing, tempo. No stuck notes on stop or loop. **RISKY**
- **Drag-reorder strips and tracks:** reorder mixer strips and jam tracks by dragging (or the arrow keys / Move up, Move down);
  order persists after restart. **RISKY: reordering mid-song must NOT restart playback** (no jump, no gap, click and position keep
  going; a friend hears no hiccup).
- **Scenes and strip presets:** save a scene and a strip preset, change things, recall: levels, effects and settings return.
  A plug-in's state (e.g. a TONE3000 capture, an effect's knobs) is restored too, after quitting and reopening. **RISKY**
- **Pan dials:** on a mixer strip and on a jam track. Drag up or down, double-click centres. Pan a strip hard left: the friend
  hears left only, and your own ears too. Pan survives a restart and a scene recall.
- **Meter numbers and peak readouts:** dB numbers on each fader scale, a peak number above each meter; clicking it resets it.
  Play a loud note: the peak holds and matches the meter. Check they stay sharp on Retina and when the mixer is resized.
- **Tuner removed:** there is no tuner button anywhere (mixer, strips, settings) and no leftover empty space where it was.

## 6. 0.3.0 features to check on a real Mac
Test the 0.3.0 release. Headphones, a friend in the call (a second copy, a second Mac or the web app). Each item needs its PR merged into the release; check the release notes. **RISKY** = touches security, signing or timing.
- **Song chat** (#208): open a jam song, press Chat. Pass: a message to a friend who has the same song open arrives there and
  not in the room's channels; the other song's chat stays separate; a message sent with the song window popped out arrives too;
  a friend who joins late sees the history. Text with markup shows as plain text.
- **Notification settings** (Discord-style): User settings > Notifications. With the window in the background, check each:
  - pop-ups: a mention and a DM show a macOS banner; a message in a channel set to Nothing does not; clicking the banner shows Ping Floyd.
  - Dock badge: a number for mentions and DMs, a dot for other unread; it clears when you read; Do Not Disturb keeps the badge but no banner, sound or bounce.
  - sounds: the message sound plays when another channel gets a message, not while that channel is on screen, not when deafened. The
    default is "Uh-oh"; switch to Classic (the old blips) and to Custom (pick your own audio file; a bad or huge file is refused politely). Each one plays, and the choice survives a restart.
  - song chats notify for every message unless you change it (User settings > Notifications > Song chats, or the bell in the song's chat).
  - mute: a muted channel makes no banner, sound or bounce. Check that macOS Focus modes and System Settings > Notifications still win.
- **One-time sign-in hint:** as a guest, join a room: a small card says sign-in is here. Not now hides it and it stays hidden after a restart; signing in also removes it.
- **Sign in with Discord** (**RISKY**): Sign in with Discord opens the *system browser* (Safari or Chrome), not a window
  inside the app. Pass: after allowing in Discord the app comes back signed in with no stuck "waiting" screen; cancelling in the browser
  leaves the app usable and retry works; the same Discord account on a second computer lands in the same account; the app never shows a
  Discord token anywhere.
- **Account encryption round trip, two devices** (**RISKY**): device A (the Mac) signs up and saves a room with its password, makes
  a room admin key, then signs out. Device B (a second Mac or the web app) signs in with the same account: its saved rooms join with no
  password typed, the admin key still works. Then change the account password on B and sign in on the Mac again: rooms still join. Sign in with a
  wrong password: refused, nothing saved. The secrets are locked with Argon2id, so sign-in may take a second or two but shouldn't freeze the app. Recovery code: set a new password with it, and the saved rooms must still open (or say plainly what was lost).
  Pass: after sign-out no saved room password is left readable in the app's storage.
- **Mac stable signing:** see the mic-permission item below; `codesign -dv --verbose=4` should show a real, stable identity, not ad-hoc.
- **Smaller installer** (#188): install the 0.3.0 dmg (arm64, and x64 if you have an Intel Mac) over 0.2.x and on a clean user. Pass: the
  app launches, the UI has all its text (no missing language files), sound works, the mixer and a Low latency strip open pf-host, the
  jam room exports a WAV and an MP3, and the dmg is about 16 MB smaller than 0.2.41's. Check *Ping Floyd > About* shows 0.3.0.
- **Mic permission kept across an update** (#197, **RISKY**): the very first 0.3.0 install may ask for the microphone once more. After that:
  in 0.3.0, allow the mic; then update to the next build (a later release, or a build from this branch with a higher version served from
  `PF_UPDATE_FEED`) and relaunch. Pass: no new microphone prompt, System Settings > Privacy & Security > Microphone still lists Ping Floyd
  on, joining voice has sound at once. Also camera and Screen Recording permissions survive. `codesign -dv --verbose=4 /Applications/"Ping Floyd.app"`
  shows the same signing identity before and after (not ad-hoc). The first install still needs Open Anyway: confirm that is the only prompt.
- **Mic drift fix** (#187, **RISKY**): a Vocal strip on the built-in mic (or any second device) next to the interface, 20 minutes of playing.
  Pass: the jam take or the call keeps the mic and the guitar in time (clap, then compare the start and the end of a long take); the
  vocal strip's fill (the `steer` stat in pf-host's `stats`) stays near 1.0 with no steady pin at its ±0.1% limit. A pause (sleep the Mac
  for 10 s, or unplug and replug the mic) and the strip comes back in time rather than slowly sliding.

## 7. Reporting
- Write findings to `.claude/notes/mac-findings.md` on a branch `mac-findings-<date>`: each item as **what you did,
  what you expected, what happened**, screenshots in `.claude/notes/mac-shots/` (small PNGs), the macOS version, Mac
  model (Apple silicon or Intel), interface and plug-ins used. Open a PR with it (`gh pr create`).
- Fixes found along the way: one PR per fix, each with a ponytail review, `npm test`, and `npm run e2e` before merge.
- Record any measured numbers in `.claude/notes/history.md` (as the Windows ones are) and keep `.claude/notes/status.md`'s
  "Not verified" notes true (remove what you verified, with the date and "Mac").
