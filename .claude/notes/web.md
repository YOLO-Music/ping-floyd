# The web app, the room connection and the app shell

Moved from `.claude/CLAUDE.md` by `scripts/docs-split.js`; long lines since split one sentence per line by `scripts/docs-wrap.js`. Read the map in CLAUDE.md for which notes cover which files.

## Key rules (from CLAUDE.md)
- **`renderer/` also runs in a plain browser** (the web app for phones): there `window.pingFloyd` is missing, `desktop` in app.js is false, `body.web` hides `.desktop-only` (Host, zoom, the share picker's thumbnails) and shows `.web-only`, Add app is left out, **Share screen** shows only where `getDisplayMedia` exists and the pointer is fine (computers, not phones;
  `startShare` then skips `pickSource`/`openApp` and the browser's own picker, with its *Share audio* box, opens on Go live), and the room server is the page's own origin (so `wrangler dev` works).
  Call `window.pingFloyd` only with `?.` or behind `desktop`.
  An https page can't open `ws://`, so the browser refuses IP addresses.
  Phones keep the screen on in a call (Wake Lock) because phone browsers may cut the mic when asleep.
  Layout for phones (≤700 px wide, or a touch screen ≤500 px tall): the `@media` blocks in style.css, like Discord's mobile app.
  A tab bar (`.tabs`: Chat, Voice, People; `body[data-tab]` from app.js) shows one section at a time;
  `.chat-head` is the top bar on every tab: ☰ (`#menu-btn`, a red dot while the Chat tab has one), then the channel on Chat (with pins, bell, search) or "Voice"/"People". ☰ or a swipe right from the left 24 px (touch events) opens the **drawer** (`body.drawer-open`, `openDrawer`): the rail (72 px) and `#drawer` (the sidebar's room name and gear, text channels, DMs,
  voice channels with who's in each), styled as on a computer, sliding in over a scrim; the scrim, a swipe left or a pick closes it (`showTab`: a text channel or DM shows Chat; a voice channel joins and shows Voice).
  The Voice tab outside a call shows a hint whose button opens the drawer.
  On computers `#drawer` is the sidebar's scroll box (the lists scroll between the sticky room header and `.me-panel`, which stays reachable at any zoom).
  `.sidebar`, `.main` and `.me-panel` are `display: contents` on phones, so their parts are ordered with `order` in one flex column, and the voice bar (icons: Mute, Deafen, Camera, Speaker, Mixer on the Voice tab, Leave; one row) stays at the bottom of every tab during a call (`body.in-voice`).
  Desktop never shows the tabs, ☰ or the drawer.
  Chrome took the swipe as Back and left the page (the web e2e's swipe check flaked) until `overscroll-behavior-x: none` on `:root`. iPhone Safari may take the edge swipe as Back (not tried on a phone): ☰ always works.
  While the message box has focus on a phone (`body.typing-open`), the tabs and voice bar hide to make room for the keyboard, and `interactive-widget=resizes-content` in the viewport meta makes Android shrink the page to above the keyboard.
  Message tools aren't rebuilt on a touch `pointerenter` (a tap fires one: Reply took two taps).
  On touch screens a long press on a message opens its tools (chat.js: one `pointerdown` listener on the list, a 350 ms timer only while a finger is down, before Android starts its text selection at ~400 ms; a touch `contextmenu`, Android's long press, opens them too); its ⋯ (`.tools-toggle`) shows only while they're open (to close them;
  also on a touch laptop) or focused from a keyboard, so phones have no column of dots.
  **iPhone speaker:** WebKit plays `<audio>` from the earpiece while the mic is open (WebKit bug 230902) but Web Audio from the loudspeaker, so on iPhone/iPad (`iphone` in app.js) friends' voices go `MediaStreamSource → GainNode → actx.destination` and the **Speaker** button (saved in localStorage) switches back to `<audio>` for the earpiece; Deafen sets that gain to 0.
  Android Chrome can't choose an output (no `setSinkId`, crbug 41276355): Android picks earpiece or loudspeaker, and a Samsung friend reported no loudspeaker (2026-12-12, not diagnosed: earpiece?
  Bluetooth? call volume vs media volume?).
  A page can't force it.
  Desktop Chrome plays a WebRTC stream through Web Audio only if a media element plays it too, so this path can only be heard on a real iPhone.
  The audio engine is resumed inside the voice channel tap and on every tap (browsers keep sound started outside a tap silent).
- **The web app stays on the deployed version:** Cloudflare serves the static files `max-age=0, must-revalidate`, but phones restore old tabs (and once mixed a new index.html with an old style.css/app.js: no GIFs, GIF button under the message box).
  The deploy job stamps `<meta name="version">` with the release (shown in the web app where the desktop app shows its version) and `<meta name="build" content="dev">` with the commit and adds `?v=<commit>` to the style and script links (sed in deploy.yml, also on status.html), so a page always loads its own files;
  AudioWorklet modules (and RNNoise's wasm) get the same `?v=` from `workletUrl` in rtc.js, which reads that meta (`dev`: none).
  `checkBuild` in app.js (web only; skipped when the build is `dev`) fetches `/` with `cache: 'no-store'` when the tab becomes visible, on a back/forward-cache restore and every 5 min; on a new build it reloads and rejoins (via `sessionStorage.retry`), or shows the green **New version. Tap to reload** button (`#web-update`) during a call or while a password is typed.
  That fetch needs `connect-src 'self'` in the CSP.
- **Keybinds** (`renderer/shortcuts.js`, pure helpers in `renderer/keys.js`: `comboOf` (a keydown as an Electron accelerator from `e.code`, ⌘ on a Mac and Ctrl elsewhere as `CommandOrControl`), `globalOk`, `MAC_TAKEN`, `comboText`, `fuzzy`/`rank`, `midiEvent`/`midiAction`;
  `keys.test.js`): `appKeys` on the page and on the mixer's and the song's own windows (`popOut`), in the capture phase: **Ctrl/⌘ + K** the quick switcher (`#switcher`: a combobox and listbox over what the sidebar and rail list: text channels, DMs, voice channels, songs, rooms;
  Enter clicks that button, so a voice channel joins and a room switches (during a take anything but a song only asks to stop recording, `closeSong`: no reload or voice move mid-take);
  a modal covering the sidebar closes first, the docked song by `closeSong`), **Alt + ↑ ↓** the previous/next text channel or DM (not in a non-empty text field or under a modal), **Ctrl/⌘ + /** the **Keyboard shortcuts** dialog (`#keys-dialog`, also User settings' Keybinds row, `#keys-open`): the list, the global hotkeys (desktop; click, press keys, Esc or Tab cancels; × is none;
  a modifier besides Shift, or F13–F24 alone; main's status shown), push-to-talk and the MIDI pedal.
  From a popped window Ctrl/⌘ + K and / show the app's window first.
  **Push-to-talk** (`localStorage.pttKey`, off by default): while you're muted (not deafened, not a jam take's mute) holding it unmutes, any key-up or the window's blur mutes again (and clears `jam.recMuted`, as `toggleMute`: a take's end won't unmute you); a key without Ctrl/Alt/⌘ is ignored in text fields.
  Global push-to-talk is out: `globalShortcut` has no key-up, and the libraries that hook keys (uiohook-napi bundles libuiohook, GPL/LGPL) are out by the licence rule; it needs our own hook (gap analysis #14).
  **MIDI pedal** (desktop, Web MIDI, started at launch when a device is saved, else when the dialog opens): one input by name (`localStorage.midi` = `{device, binds: {<name>: {action: 'n<ch>:<note>' | 'c<ch>:<cc>'}}}`), Learn takes the next press (note on, or CC ≥ 64) for Mute on/off (clicks `#mute-btn`), Push-to-talk (hold: down to note off or CC < 64; a key-up doesn't end it;
  `listenMidi`, on a device unplugged or changed, ends a held one), Song Play/Stop and Record (`#jam-play`/`#jam-rec` while a song is open); it keeps working in the background (renderer backgrounding is off).
  Tests: `keyChecks` in the e2e, the web e2e's Ctrl + K/Alt + ↑ check.
  Not tried: a real pedal, real global keys on Windows/mac (a mac may ask for Accessibility for some keys), the e2e's `keyChecks` in a full run.
- **Zoom** is `webFrame.setZoomFactor` from the renderer (User settings' select `#zoom` + Ctrl/Cmd `=` `-` `0`, `zoomKeys`, also on the mixer's and the song's own windows), saved in localStorage; preload's `setZoom` also sends `zoom` to main, which zooms those windows (zoom isn't shared between windows). The mac menu has no View menu, so no zoom of its own (main.js).
- **Room vs address** (`urlFor` in app.js): text with a dot or colon is a host address (`ws://ip:7777`); otherwise it's a room at `wss://ping.shittydev.com/room/<lowercased name>`; a full `ws://` URL is used as is (tests).
- **Reconnect (seamless):** voice is peer to peer, so a dropped room socket (a room server restart or deploy, a network blip) only pauses chat and signaling.
  `ws.onclose` while joined reconnects **in the same page** (1, 2, 4 … 60 s; `state.reconnecting`, the `#reconnecting` "Reconnecting…" pill; `send` and the message box wait for `online()`) and joins with `resume: {id, secret}`: every `welcome` carries a new `resume` secret, both servers keep its SHA-256 per id (worker: the `resumes` table, so a restarted room still knows it, the newest 500 ids;
  host.js: in memory, so a host that quit knows none) and give that id back for it with `resumed: true` in the welcome (rules.js `resumeOf`; a wrong secret, junk or a kicked id gets a new id; `nextId` stays above it); the app takes the welcome as a reconnect only with `resumed` and its own id, else it reloads (a restarted host may hand out the same id anew).
  An old socket of that id the room hasn't seen close yet is dropped quietly and hands its `voice`, click, clip flag and record lock to the new one (friends never see it leave voice).
  Peer connections, the mix, Listen, the mixer's and song's windows and pf-host stay.
  The `welcome` runs again (idempotent: chat history, channels, pictures and profiles merged with friends not back yet, the clock re-synced, no focus steal), then `resumed()` re-sends what the room forgot: a take's record lock (`jam.rec.lockMsg`, before voice), `voice` with our running click (`clickNow`: on its grid, the bar nearest now;
  the servers keep it as the channel's only when nobody else is in it yet, `clickBack`; `gotClick` ignores the same click on its grid), the clip flag (`clipAgain`: the room must show it again within 5 s or the buffer stops), and asks for the open song again.
  **Ghosts** (`ghosted` in app.js): after our reconnect everyone, and any friend in our call who drops out of the roster while our call with them is still `connected`, stay as they were until back (in the room, and in voice again if they were), their call drops, or `GHOST_MS` (20 s);
  never someone kicked or banned (both servers name them in that roster's `gone`) nor someone whose name is back under another id (a reload: names are unique in a room), and our own ghost goes if we left or switched voice meanwhile;
  signals are taken only from the sender as the raw roster has it (`state.rawMembers`), never a ghost: calls, tiles, cues, DMs and badges don't flicker, and `syncPeers` keeps those peers; when all are back, an offer made meanwhile is sent again.
  Leaving (quit, leave or switch rooms, an update reload) sends `voice: false` on `pagehide`, so friends hang up at once.
  DMs reopen when their person is back under the same id.
  Play for everyone needs no server and keeps playing.
  **Fallback, the old reload:** an older server (no `resume` in its welcome) or a refused resume (a new id) saves `{address, password, voice, muted, deafened, listen, mixer, song}` in `sessionStorage` (`saveRetry`), reloads and rejoins (voice as muted and deafened as before (not a jam take's mute), Listen on the same strips); so do a room switch, being removed, a web app update and launch.
  Failures retry after 1, 2, 4 … 60 s; a rejection (`error`) or a manual Join/Host stops retrying.
  The app pings every 30 s.
  Tests: host.test.js and room.test.js (resume and `resumed`, a takeover keeping voice, click and (room) clip, junk, a kicked id refused and its `gone`, a leave right after a resume, a real workerd restart on kept storage), web e2e (wrangler dev restarted mid-call; then B's own blip and a Leave hanging up at once), e2e (the fallback reload keeping Mute, Deafen, Listen and the mixer;
  then a socket closed by the page and a Leave right after it).
- **The room server must answer a close** (`webSocketClose` calls `ws.close`); without it the app waited ~10 s before reconnecting.
