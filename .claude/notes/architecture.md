# Architecture

Moved from `.claude/CLAUDE.md` by `scripts/docs-split.js`; long lines since split one sentence per line by `scripts/docs-wrap.js`. Read the map in CLAUDE.md for which notes cover which files.

## Architecture (read these files first)
- `main.js`: Electron main.
  Screen-share handler (`setDisplayMediaRequestHandler`: the picked source plus `audio: 'loopback'` on Win/mac; Linux is video only).
  IPC `list-sources`, `pick-source`, `start-host`, `daws` (`runningDaws`: the DAWs running, asked only when `#daw-help` opens; a child process, `Get-Process` windowed processes on Windows, `ps -axo comm=` elsewhere, one ask at a time; answers only names from native-pick.js's fixed `DAWS` list, never the process list; takes no arguments), `mic-access` (mac: false when the app's mic access is off;
  `joinVoice` then says how to allow it, since Electron records silence instead of failing), `native-available`/`native-call`/`native-pcm`/`fx-install` and `jam-file` are registered from `native-host.js` and `jam-files.js` (rows below).
  Audio PCM (Add app's capture, pf-host's call bus) goes on a `MessageChannelMain` port per stream (`start-app-audio` per capture key, closed by `stop-app-audio`; `native-pcm` per mix, kept across pf-host restarts, dropped on its `close`), posted to the page as `pcm-port`; all closed on `did-start-loading`.
  Never `webContents.send` per chunk: the page's main thread must stay off the audio path (a UI stall starved the worklet).
  Update check on launch (`checkForUpdates`).
  Asks for mic access on mac.
  Removes the app menu on Win/Linux (its hidden shortcuts, e.g.
  Ctrl+R reload, dropped calls); mac gets a menu of roles only (`appMenu`, `fileMenu`, `editMenu`, `windowMenu`: Cmd+C/V/X/A/Z in text fields, Cmd+W closes the window it's in (the main one hides, as its red button;
  the mixer's or the song's docks), Cmd+Q/H/M), a View menu with only Full Screen (Ctrl+Cmd+F), no reload, DevTools or zoom items (Cmd+R reloaded mid-call, Option+Cmd+I opened DevTools, its zoom changed the page's zoom behind `zoomKeys` and the saved one).
  A page's keydown with `preventDefault` (the jam timeline's Cmd+Z, `zoomKeys`, `appKeys`) keeps the key from the menu: Chromium gives the page first refusal.
  **Tray** (like Discord, `// ---------- tray`): the window's X hides it (`close` handler; voice, the mix, pf-host, app sound and shares go on; the mixer's own window is hidden with it, the mix running on, and shown again by `showWindow`;
  **Linux minimizes** instead: no reliable tray there) unless `quitting` (set in `before-quit`: tray Quit, Cmd+Q, `quitAndInstall`, the mac update's `app.quit`) or the tray's **Close button quits the app** checkbox is on (`userData/tray.json` `closeQuits`; `hinted`: the one-time Windows balloon "still running in the tray"; `mixer`, `jam`: the mixer's and the song's windows' last bounds).
  An update installs only on a real quit, so with one ready (`update.state === 'ready'`) and not in voice (`tray-state` `inVoice`, sent on join/leave), X restarts into it (`restartToUpdate`, the footer button's path); in voice X still hides.
  The tray icon (`renderer/icon-512.png` at 16 + 32 px; full colour, not a template image on mac: the unread dot needs colour, and it reads on dark and light menu bars) left-click shows the window (Windows; on mac a left click opens the menu and Electron also emits `click` on mouse-down, so mac doesn't listen to it: the window stays in the tray while you Mute or Quit);
  its menu: Open Ping Floyd, Mute/Unmute and Deafen/Undeafen (main sends `tray` `mute`/`deafen`, the page clicks its own buttons; `applyMicState` sends `tray-state` back for the labels), Restart to update (while one is ready;
  `setUpdate` rebuilds the menu), the checkbox, **Start with the computer** (packaged Windows/mac only: `setLoginItemSettings` with `LOGIN` = `args: ['--hidden']`, `name: 'Ping Floyd'` (the Run key's value; `build/installer.nsh`, the NSIS `include`, deletes it and its StartupApproved twin on uninstall, not on an update);
  a launch with `--hidden`, or mac's `wasOpenedAtLogin`, creates the window hidden, `startHidden`; macOS 13+'s login items may not set `wasOpenedAtLogin`, so a mac may open visible at login), Quit Ping Floyd.
  **Unread badge** (`// ---------- unread badge and attention`): the page's `badge {count, dot, image}` (`setBadge`, values clamped; on did-start-loading back to none) sets Windows' taskbar overlay (the page draws the PNG on a canvas, `badgeImage` in chat.js;
  only a `data:image/png;base64,` under 20 KB), mac's Dock badge (the number, or `•`), Linux `setBadgeCount`, and the tray icon (`trayIcons.dot`: a red dot drawn into the bitmap, `dotted`) and tooltip; `attention` flashes the taskbar button (`flashFrame`, off on `focus`) or bounces the Dock (`informational`).
  Test copies (`--mute-audio`) answer `alert-test` with the last `{count, dot, flashes}`. mac: the Dock icon (`activate`) shows it.
  Timers keep pace while hidden through the `disable-background-timer-throttling`/`disable-renderer-backgrounding` switches, not `backgroundThrottling: false` (that keeps the page "visible", so chat would count as read); `window.focus()` can't show a hidden window, so a clicked chat notification calls `showWindow` (`show-window`).
  **Global hotkeys** (`// ---------- global hotkeys`): Mute, Deafen and Clip that (`clip`) from any app through `globalShortcut` (`setHotkeys`, at launch from `prefs.keys` in tray.json; **none by default** (opt-in, like Discord: any combo takes a key from Teams, VS Code, Firefox…; the dialog suggests Ctrl/⌘ + Shift + M and D); a press sends `tray` `mute`/`deafen`, the tray's path);
  the page's `keys` IPC sets them (each `globalOk` from renderer/keys.js, or null) and answers `{keys, status}` (status per action: '' registered, else why: another app has it, or on mac one of keys.js's `MAC_TAKEN`, macOS's own combos (⌘Space, ⌘⇧3, ⌃←…), never registered: `register` says yes for them but Spotlight etc. get the key); unregistered on `will-quit`.
  Test copies (`--mute-audio`, `TEST_COPY`) register no OS keys (the owner's stay theirs) and count as registered, and never open the browser (`external`, `install-update`: the e2e's popup checks once left ~70 tabs in the owner's Chrome); `keys(undefined, action)` runs what a press runs there (the e2e's hook).
  **Right-click menu** (`textMenu`, on every webContents through `web-contents-created`, so the mixer's and the song's windows too): up to 5 spelling fixes and Add to dictionary for a misspelled word (Electron's spellchecker, on by default: the OS's on Windows/mac, Hunspell on Linux), then Cut/Copy/Paste/Select all in a text field, Copy on selected text, nothing elsewhere;
  a page's own `contextmenu` with `preventDefault` (the rail, the jam timeline, a touch long press) wins.
  Test copies don't open it: `alert-test` answers its items as `menu` (role or label).
  No permission handler: Electron grants all, and Electron 45 names every Web MIDI request `midiSysex`, so a handler couldn't refuse only SysEx (the page never asks for it: `sysexEnabled` false).
  Packaged copies take the single-instance lock (keyed by userData: a second launch shows the first; dev's `npm start` twice and the e2e skip it).
  Tested on Windows with a muted copy and a real `WM_CLOSE`;
  on mac (2026-12-14, a muted copy in voice with the mixer open, driven through main's inspector on a locked screen: no real clicks) X (`win.close()`) hid both windows with the call still sending, the Dock's `activate` (also after ⌘H) showed both, the tray's Mute/Deafen toggled the page and the labels, the checkbox made X quit and was saved,
  and a quit Apple Event (⌘Q's path) quit in ~0.1 s with pf-host and every helper gone; not tried on Linux.
- `native-host.js`: The native guitar engine's supervisor, split from main.js (main calls its `ipc()` in `whenReady`; it requires nothing of main's): IPC `native-available`, `native-call` (`nativeRun`: every page command checked here), `native-pcm`, `fx-install`;
  the pf-host process (`nativeStart`/`nativeCmd`/`nativeLine`, crash restarts in `nativeExit`, `nativeStop` on `will-quit`), strips, racks and mixes (`stripsSet`, `rackApply`, `userData/racks`), scenes' and strip presets' racks (`presetRun`, `userData/presets`), the plug-in scan (`scanPlugins`, `userData/plugins.json`), the jam room's pf-host commands (`jamRun`) and its takes (`takeDone`,
  `strand`).
  See Native guitar engine in [native.md](native.md).
- `jam-files.js`: The jam room's files on disk, split from main.js: the `jam-file` IPC (`jamFiles`: has/get/put/rec/take/keep/drop/move/forget/pending/drive/export/exportDir/reveal/riff/saveTake/dragFile/drag;
  errors through export-file.js `fileError`), `renameRetry`, Export (`jamExport`), drag out (`dragFile`, `startDrag`, `clearDrags`, `pruneDragged`), browser takes (`recTake`, `recsGone`), and the id/path checks native-host.js uses (`cached`, `takeFile`, `jamInt`/`jamNum`/`jamBool`). main.js calls `setup({native, strand, NATIVE_TEST, win, pops})` in `whenReady` (native-host.js's state passed in:
  no circular require).
  See Jam room in [jam.md](jam.md).
- `preload.js`: Exposes `window.pingFloyd.{listSources, pickSource, startHost, setZoom, cameraAccess, micAccess, listApps, daws, startAppAudio, onUpdate, installUpdate, onTray, trayState, keys, showWindow, badge, attention, alertTest (tests only), focusPop, native: {available, call, onEvent, pcm, installFx}, jamFile}`.
  Nothing else.
  It also passes main's `pcm-port` MessagePorts on to the page (`window.postMessage({pcmPort: key}, '*', ports)`: contextBridge can't carry a port), which moves each into its worklet (`rtc.pcmInto`).
- `native-monitor/`: The **native guitar engine** (desktop: Windows and macOS; Linux has none, like the web app): `engine/pf-host.cpp` (JUCE 9, CMake; the built-in effects in `engine/pf-fx.h`;
  `npm run native:build`: `build.cmd` on Windows, `build.sh` on macOS), a helper process that runs a rack of VST3 plug-ins (effects, the TONE3000 amp) in the ASIO or WASAPI (Windows) or CoreAudio (macOS) callback; `pf-host --scan` lists the installed effects and instruments; `render` bounces MIDI offline (its built-in synth `engine/pf-synth.h`).
  `pf-host.test.js` (in `npm test`, skipped when not built) drives its protocol on the null device (on Windows it also checks the WASAPI types are listed; it never opens a real device) (the built-in effects always: a 110 Hz +6 dB EQ band within ±0.5 dB, a compressor 12 dB over at 4:1 coming out 9 dB down ±1, a delay echo exactly its time later, a reverb tail decaying past −60 dB;
  the other rack parts use any installed VST3 effect, else skip).
  `LICENSE.md`: AGPLv3.
  The spike's measuring tools were removed (git history has them; history.md).
  `.github/workflows/native-mac.yml` builds and tests it on macOS (see the native engine rule).
- `host.js`: `ws` relay on port **7777**, run inside the hosting user's app.
  Password check, roster, WebRTC signaling relay, chat history (`chat.json` in userData; saved async, one write at a time with changes coalesced, so a busy room never blocks main; `flush()` on `will-quit`).
  Friends' chat, message changes, jam edits, voice, the clip buffer, song opens (their chat history: `LIMITS.open`, per member; the song always comes), signals (per member) and searches (`SEARCH_PER_MINUTE`) have the room server's limits (`LIMITS` in rules.js; `forget` drops a member's counts and every one past a minute old when it leaves); the host's own app (loopback and admin) has none.
  It answers the app's `ping` with `pong` (the room server auto-answers it) and drops a socket silent for 75 s or not joined after 10 s (`sweep`).
  A `chat.json.quit` that parses (flush's rename failed at quit) replaces chat.json at the next start.
  Media never goes through it.
  Optional `host` bind address: tests pass `127.0.0.1` so Windows Firewall doesn't prompt or add rules; the app's Host button does the same in test copies (`--mute-audio`), since every worktree's dev electron.exe prompted anew.
- `renderer/rtc.js`: WebRTC mesh: one `RTCPeerConnection` per voice member. Mic/mixer, screen share, camera, bitrate tuning, latency estimate, watchdog.
- `renderer/app-audio.js`: AudioWorklet for the mixer's **Add app**: plays 16-bit stereo 48 kHz PCM chunks (from `loopback-capture` in main; pf-host's call bus as float32, `processorOptions: {float: true}`), which arrive on main's MessagePort moved into it (`{pcm: port}` on the node's port;
  `'close'` closes it), never through the page's main thread (it posts `'dry'` when it runs dry: the e2e's stall check), with a 20 ms target buffer, held there against clock drift by steering the read rate (±0.2% max, cubic Hermite interpolation); drops backlog past 100 ms (a stall), waits for 20 ms again after running dry.
  Unit-tested in `host.test.js` (incl. ±0.1% drift for 2 simulated minutes).
- `renderer/jam.js`, `jam-timeline.js`, `jam-play.js`, `jam-export.js`: The jam room (experimental): a shared timeline per song (tracks, clips, loop lanes, per-track mix), the transport (pf-host or Web Audio), recording any strip with the record lock (Low latency strips in pf-host, the others from the browser: `renderer/jam-rec.js`, an AudioWorklet); web: view and listen.
  `jam.js`: the state (`jam`, consts, helpers like `heldBy`), the list, open/close, socket messages, files, recording, upload, move to Drive; `jam-timeline.js`: `renderSong`, track headers, regions (clips), waveforms, drag, selection, editing (trim, fades, gain, split/join, undo), take folders and swipe comping, the ruler and cycle brace, zoom;
  `jam-play.js`: the transport (`nowPos`, play/stop/seek, loop), pf-host sync, Web Audio; `jam-export.js`: Export (`mixdown`, the popover).
  Loaded in that order (jam.js first: its state is used at load; the others only in callbacks).
  `drive-upload.js` (main): a take to the room's Google Drive.
- `renderer/sdp.js`: `mungeOpus`: stereo=1, 510 kbps, FEC, `cbr=1`, `a=ptime:10` on **every** Opus line of both SDPs (remote, and ours via `rtc.setLocal`: Chrome decodes Opus in stereo only when its own local SDP says `stereo=1`; without it every friend heard us in mono, measured); also `QUALITY` (each Audio quality choice's rates) and `struggling` (the upload hint).
- `renderer/mp3.js`: Our own MP3 encoder for the jam room's Export (main runs it in a worker thread: `export-file.js`): `encodeMp3(channels, 44100|48000, 128|192|256|320, onProgress)` → a whole CBR .mp3 (Info frame first) as a Uint8Array; dual-format, no DOM (Worker-ready).
  Long blocks only, no psychoacoustic model (flat noise), M/S per frame, bit reservoir; Huffman and window tables are the standard's, transcribed from the public-domain PDMP3.
  Decoder delay 1057 samples.
  `mp3.test.js` (structure, in `npm test`); `node scripts/mp3-check.js` (also in CI, under `xvfb-run`) decodes with Chromium in a muted Electron (SNR ~79 dB on a 1 kHz sine at 192k, delay, length, channel order) and times 4 min of stereo (~3 s).
- `renderer/app.js`: The page's core: `$`, `state`, phone tabs and drawer, zoom, updates, connect and `handle` (the socket message switch), the room switcher, the icon helpers and Mute/Deafen state (`setIcon`, `toggleMute`, `applyMicState`), `el` (the DOM helper), the pop-out windows (`popOut`/`dock`: the mixer's and the song's).
- `renderer/mixer.js`, `native-strip.js`: The mixer, split from app.js.
  `mixer.js`: inputs and output (`fillDevices`, `changeInputs`), Add input's presets (`choosePreset`), the console strips (`renderMixer`) and their meters (`drawMeters`), its own window (`popMixer`), noise suppression (`micSettings`), each strip's settings popover (`stripPop`, `setSlot`);
  `native-strip.js`: the native guitar engine's UI (`nativeState`, `listNative`, `useNative`, the Low latency settings `nativeSettings`/`nativeRow` (the popover's body), the channel strip `nativeTop`, the backing track, the effects dialog, TONE3000, free effects). native-strip.js loads first: mixer.js restores the saved inputs at load with its `guitarSaved`.
- `renderer/admin.js`, `chat.js`, `files.js`, `riff.js`, `people.js`, `voice.js`, `soundboard.js`, `clip.js`, `shortcuts.js`, `boot.js`: The rest of the UI, split from app.js along its `// ---------- <section>` markers (classic scripts sharing one global scope, no modules).
  `admin.js`: admin commands, room settings; `chat.js`: text chat, images and GIFs, chat extras, message tools; `files.js`: files in chat; `riff.js`: riffs (recording, the inline audio player; its capture worklet `riff-rec.js`); `people.js`: members, profile pictures, profiles, the person dialog, direct messages, rename, User settings;
  `voice.js`: joining voice, voice channels, the voice bar and where the call controls sit (`placeVoice`), per-person volume, the call grid, remote media and the stage, screen share, camera; `soundboard.js`: join/leave cues, Beth, the soundboard; `shortcuts.js`: keybinds (see Keybinds in [web.md](web.md)); `together.js`: playing together (see Playing together in [jam.md](jam.md));
  `clip.js`: Clip that (see Clip that in [voice-call.md](voice-call.md);
  its ring and helpers `clip-ring.js`, loaded both as a page script and as the AudioWorklet module); `boot.js`: the launch auto-join (resume), loaded last so every script is in place before a `welcome`.
  `scenes.js`: mixer scenes and strip presets (see Scenes and strip presets in [mixer.md](mixer.md)). index.html's order: sdp, rtc, highlight, native-pick, keys, beth, alerts, clock, app, native-strip, mixer, presets, scenes, admin, chat, files, riff, people, voice, soundboard, jam-pass, smf, jam, jam-timeline, jam-play, jam-export, together, clip-ring, clip, shortcuts, sync, account, boot.
  Code that runs at load may use only earlier files (callbacks anything); `scripts/check-scripts.js` catches syntax errors and clashing declarations (functions too), not load order.
- `renderer/index.html`, `style.css`: Plain HTML/CSS.
  No framework or bundler.
  Discord-like dark theme.
  Shared layer tokens in `:root` (`--well`, `--panel`, `--surface`, `--raised`, `--line`, `--line-2`);
  the mixer is flat cards: each strip has a color bar on top, a head (`.strip-head`: the numbered color dot `.swatch` with an invisible `select` over it, the name, its own × beside it, never over the name: a misclick removes the strip and its saved rack), a source pill (`select.tape`), Low latency, the rack (a well of slots: a mic's In 1 / In 2 / both pick in music mode, Noise and Gate,
  a Low latency strip's buffer slot first, then IN, its inserts, AMP, TRACK and ON, the monitor pair), a red line for what needs doing (`.strip-alert`), the dB pill, meter + fader (`--fh` tall, 6 dB ticks from the fader's `max`), and a 2×2 lamp grid (`.lamps`; lamps tint their `--lc` color when `aria-pressed`, on text ≥ 5:1); everything under the faders is alike on every strip so they line up.
  The jam room's transport and track keys use the same tokens and lamp look.
  Call controls (voice bar, per-person mute, camera Flip) and the sidebar's icons (the voice channels' and the call title's speaker, the members' crown and speaker, + and ×; no emoji) are icon buttons: a Lucide SVG sprite (ISC, `<symbol id="i-…">`) at the top of index.html, set with `setIcon`/`setToggle` in app.js.
  The `aria-label`/`title` is the button's name (tests read `aria-label`, not text); to add an icon, copy its paths from `lucide-static` into the sprite.
  **Dialogs** (all but `#mixer`, `#jam-dialog` and the mixer's nested ones) are one system: class `dlg` on the `.card` (24 px padding, `--r-lg`; the `// ---------- dialogs: one system` section of style.css), a header row `.dialog-head` (the `h2`, an optional `.dialog-sub` line, then `.dialog-x`: a Lucide x, `type="button"` so Enter in a field never takes it for the form's submit;
  admin.js closes the dialog for every `.dialog-x` outside the mixer and the song), buttons right-aligned with the primary last (Cancel secondary, destructive `.danger`), no Done/Close buttons where the × does it, empty `.error` lines collapsed, search boxes as `.search-field` (an icon inside).
  The native `<dialog>` gives Escape, focus on the first control (the ×) and focus back to the opener.
  Settings-like dialogs (Room settings, Keyboard shortcuts, Your profile) are `.settings-dialog` (a sticky `.settings-head`) of `.set-section` cards styled without the dialog's class, so a section can move into another dialog (a combined user settings).
  Sliders there are `input.slider`, their fill set by `fillSlider` (people.js) wherever the value changes.
- `server/worker.js`: Room server: a Worker routes `/room/<name>` to one Durable Object per room.
  `/account/*` goes to `server/accounts.js` (optional accounts: see Accounts in [accounts.md](accounts.md)).
  Same messages as `host.js`.
  Members live in WebSocket attachments (hibernation: sleeps between messages, `ping` auto-answered with `pong`).
  Chat and password-lockout in the room's SQLite.
  First join sets the room password (hash).
  Serves `/update/<file>` (app updates: a redirect to the latest GitHub release).
  Sends Cloudflare TURN logins in `welcome.iceServers` when the `TURN_KEY_ID`/`TURN_KEY_API_TOKEN` secrets exist (none yet).
  Also serves the **web app**: `[assets] directory = "../renderer"` in wrangler.toml, so `https://ping.shittydev.com/` is the desktop app's own pages (static files are free; `/room` and `/update` match no file and reach the Worker).
  Tests: `cd server && npm test` (local workerd).
  Deploy: the release workflow's `deploy` job after each release, or Actions > Deploy > Run workflow (or `npx wrangler deploy` by hand).
- `renderer/status.html`, `status.js`, `status-lib.js`, `status.css`: The **release dashboard** for the owner, web only: `https://ping.shittydev.com/status` (Cloudflare's assets redirect `/status.html` and `/status/` there, so its relative links resolve at the root), served as a static file like the web app (nothing in worker.js).
  Never linked from the app; the desktop app can't navigate to it (main.js allows only index.html) and doesn't ship it (`!renderer/status*` in `build.files`).
  Four `.set-section` cards on style.css's tokens: **Release pipeline** is read first (the last 3 Release runs that did something and the last 2 manual Deploy runs, each job's state; `quiet` hides a cancelled run without asking its jobs, and a successful one whose jobs but `version` were all skipped: a merge's version check;
  a running or failed run always shows), then **Live now** (the deployed version and build read from `/`'s meta tags next to the latest GitHub release's tag, age and notes as text;
  `headline`: release.yml deploys before it publishes the release, so while a Release or Deploy run is active it says amber **Deploying…** (the web still the old version) or **Publishing release…** (the web already newer); green **Live** when the versions match and nothing runs; **Web is newer** only for a manual deploy with nothing running;
  `releases/latest` is asked again after 2 min while a run is active), **Coming next** (the `changes/*.md` fragments on main, their text from raw.githubusercontent.com, grouped as scripts/changelog.js groups them (`fragmentOf`);
  a release deletes them and git keeps no empty folder, so without `changes/` it lists the PRs merged since the latest release by the search API), **In progress** (open PRs, draft state, age; no per-PR checks).
  Data from GitHub's **public** REST API, no token (never put one there): 60 calls an hour per address, so answers are kept in sessionStorage (`gh:<path>`), running things are asked again after 2 min and the rest after 10, finished runs' jobs never, a timed refresh (every 2 min,
  only while the tab is visible) asks at most `allowance()` calls (the hour's remaining calls spread over the refreshes left, 5 kept for **Refresh**), and a 403/429 with no calls left says "GitHub's rate limit is reached; try again at HH:MM" from `x-ratelimit-reset`.
  Its own meta CSP (`script-src 'self'` (no inline script), `base-uri 'none'`, `form-action 'none'`, `connect-src 'self' https://api.github.com https://raw.githubusercontent.com`); index.html's CSP is its own meta tag, and `_headers` (frame-ancestors) applies to both.
  API text only through `textContent`, links only to `https://github.com/`.
  The pure parts (`liveState`, `headline`, `ago`, `took`, `metaOf`, `fragmentOf`, `quiet`, `jobName`, `allowance`) are in the dual-format `status-lib.js`, tested by `status.test.js` (in `npm test`);
  the web e2e's `statusChecks` loads it at 390 px with GitHub and `/` answered through CDP `Fetch` (Live with nothing running, each section, API text as text, the quiet and cancelled runs hidden (no jobs call for the cancelled one), Deploying…, Publishing release…, Web is newer, the rate-limit message on a 403; `SHOTS`: `web-13-status-phone.png`, `web-13b-status-publishing-phone.png`).
- `export-file.js`: The jam room's Export in main (no Electron; `export-file.test.js` in `npm test`): `checkAudio` (the page's format and channels at the trust boundary), `encode` (one `worker_threads` worker per file, so main's thread, which forwards pf-host's call PCM, never encodes: clamp to ±1, then `wavBytes` (44-byte header, 24-bit, or 16-bit with TPDF dither) or `renderer/mp3.js`;
  the worker is eval code (it can't read the asar), the buffers moved both ways, progress messages), `safeName`, `writeNew` (never overwrites: " (2)"), `dragTarget` (a region dragged out: its own uuid folder).
  See Jam room in [jam.md](jam.md).

**Shared code:** helpers both the page and Node use are dual-format files in `renderer/` (`sdp.js`, `highlight.js`, `native-pick.js`, `keys.js` (keybinds' pure helpers, `keys.test.js`), `alerts.js` (`alertOf`, `badgeOf`: what a message does, see Notifications in [chat.md](chat.md)), `clock.js` (`clockOf`, `beatFrom`: see Playing together in [jam.md](jam.md)),
`presets.js` (scenes and strip presets: what they keep,
`sceneOf`/`presetOf`/`inputOf` (the checks), `recallScene`/`presetOnto`/`deviceFor` (the mapping); `presets.test.js`; server/accounts.js imports it too), `sync.js` (which settings follow an account: `SYNC_KEYS`, `isSynced`, `roomsUnion`, `syncHash`, and the secrets' encryption `isSecret`, `syncKey`, `sealValue`, `openValue`, `sealedOf`; `sync.test.js`;
server/accounts.js imports it too: one copy), `smf.js` (`parseMid`/`writeMid`: our own Standard MIDI File reader and writer, from the public SMF 1.0 spec;
`smf.test.js` builds its fixtures byte by byte), `jam-pass.js` (also the jam editing helpers `trimmed`, `clipEdit`, `editStep`, `stepSent`, `remapPart`, and the comp helpers `swipeComp`, `sourceAt`): plain scripts that set `module.exports` when it exists); server rules live in `rules.js` (both servers, native-host.js and jam-files.js; the page keeps its own copies, checked by `shared.test.js`).
`renderer/` is the public web root: never put a secret there.
