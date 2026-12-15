# Voice, calls, screen share and camera

Moved from `.claude/CLAUDE.md` by `scripts/docs-split.js`; long lines since split one sentence per line by `scripts/docs-wrap.js`. Read the map in CLAUDE.md for which notes cover which files.

## Key rules (from CLAUDE.md)
- **Only the lower member id starts a call** (`syncPeers` creates peers only for `id > myId`). The other side creates its end when the offer arrives (`handleSignal`). When both sides started at once, the yielding side sometimes never gathered ICE candidates on a fresh launch, and the call hung. Don't "simplify" this back.
- **Watchdog:** if a call isn't `connected` in 10 s, the starter calls `resetPeer` (sends `{reset}`, rebuilds); the other side just closes and waits. `restartIce()` can't revive an end with zero candidates.
- **SDP munge must touch every Opus `a=fmtp` line, remote and local** (the local one is what makes a listener decode stereo; a browser that refuses an edited local SDP falls back to the plain one, in mono). Mic and share audio are BUNDLEd, and mismatched params fail negotiation with "BUNDLE codec collision".
- **Screen share uses `degradationPreference: 'maintain-resolution'`.** Other modes started at ~417×269 and climbed back very slowly. Keep VP8 (the default). Preferring H.264 made VideoToolbox stall for ~7 s and then fall back to software.
- **Share sound** (`Include computer sound`, on by default): on Windows it comes from `loopback-capture` as *all sound except Ping Floyd's process tree* (`startShare` → `openApp(null)`), so friends don't hear themselves.
  Elsewhere it falls back to Electron's `loopback`, which can't exclude our own process (echo on mac).
  That `getDisplayMedia` asks for `echoCancellation`/`noiseSuppression`/`autoGainControl: false`: without them Chromium runs the computer sound through voice processing (mono). macOS without System Audio Recording permission (Privacy & Security → Screen & System Audio Recording) gives no prompt and hands over the track already `ended` (Electron has no status call for it:
  `getMediaAccessStatus('screen')` is screen only): `startShare` drops an ended track, and the share dialog's Go live posts a `notice` saying where to allow it when no sound is live after 1 s.
- **Camera** (`startCamera`/`switchCamera`/`stopCamera` in rtc.js, the camera dialog in voice.js): its own sender per peer (`peer.cameraSenders`), so it runs alongside a screen share; `tune` caps it at ~0.05 bits/pixel/frame (≤3 Mbps) and ≤30 fps.
  Receivers can't tell a camera from a screen by the track, so the sender signals `{ label: { stream, kind: 'camera' } }` **before** adding the track; it goes over the same socket as the offer, so it arrives first.
  `handleSignal` stores it in `rtc.remoteKinds` even with no peer yet (the starter's label precedes the peer).
  Unlabelled video is a screen (older versions).
  The guitar track is labelled the same way (`kind: 'guitar'`; see Guitar track in [native.md](native.md)).
  The dialog's preview stream is the one sent (the camera opens once).
  Previews open one at a time (`cameraQueue`): changing camera or resolution while one was still opening opened the webcam twice at once, a likely cause of "Timeout starting video source" (`AbortError`) on a Logitech BRIO (Windows, 2026-12-12, not confirmed).
  Switching cameras uses `replaceTrack` on the same `MediaStream` (no renegotiation, friends keep the tile), and stops the old camera first: phones open one camera at a time; a failed switch reopens the previous one.
  Phones (web, `pointer: coarse`) choose Front/Back by `facingMode` (iPhones list several back lenses); computers choose by `deviceId`.
  Your own front camera is mirrored locally only.
  Each camera shows in its person's tile in the call grid. macOS: `NSCameraUsageDescription` in Info.plist and `cameraAccess` (main's `askForMediaAccess('camera')`), asked on first use, not at launch.
- **Clip that** (`renderer/clip.js`, `renderer/clip-ring.js`; owner's gap analysis #3; desktop only: ✂ `#clipbuf-btn` in the voice bar, `.desktop-only`, opens `#clip-pop`): the **clip buffer** is off by default and per call (not saved; leaving voice turns it off, and both servers drop the flag when `voice` goes false).
  On (`clipOn`), the app keeps the last 2–5 minutes (`clip-minutes`, saved as `clipMinutes`, fixed while on) of the call **in memory only**: one `clip-ring` AudioWorklet node per stream on `rtc.actx` (pulled by a silent gain to the destination), a ring of 16-bit mono 48 kHz ((L + R) / 2, clamped): 5.76 MB a minute a stream, at most `CLIP_STREAMS` = 6 (you + 5 friends;
  a 7th is said once and left out), so ≤ 5 min × 6 ≈ 173 MB; the popover says the MB.
  A ring per person, fed by every track of theirs summed at its input (`r.srcs`: a Map track → `{clone, src}`, each a **clone**, never the track itself: see Riffs in [chat.md](chat.md);
  each clone's `enabled` follows its track, so Mute/Deafen and a direct mic's Send off are silence here as for friends): **yours** is your mix (`rtc.mic`) and your guitar track (`rtc.guitar`, see Guitar track in [native.md](native.md)), **each friend's** every audio-only `state.media` stream of theirs but a share's (their voice and their guitar; raw, before your volume/mute for them).
  `clipSync` runs every second, on each roster, from `applyMicState` and after `swapMic`: a new track moves a ring's source (your mix swapping direct ↔ mixed keeps the ring), a friend who leaves takes their ring (shortcut).
  **Consent:** `{t:'clip', on}` (only while in voice; junk or a repeat ignored) puts `clip: true` in the roster (worker: the attachment; host.js: the member) while the member is in voice, and every app shows **● clip buffer on** on that person's call tile and **●** in the sidebar row (`clipBadge` in voice.js, web too); it goes with leaving voice or the room.
  Both servers also send a `notice` (rules.js `clipNotice`) to the others in that voice channel when it turns on, so older apps without the badge are told.
  **The app records nothing until the roster shows its own `clip`** (`clip.shown`): `clipOn` sends the flag first; not shown within `CLIP_CONFIRM_MS` = 5 s (a server that ignores it) turns the buffer off with "This room's server can't show the clip buffer to friends, so it stays off.", and a roster that drops it later stops it.
  **Clip that** (`#clip-btn`, also the global hotkey `clip`: main's press clicks `#clip-btn`; with the popover shut it says so in chat) asks every ring for its last 30 s / 1 min / 2 min / all (`clip-len`, saved as `clipLen`); each answers from `process()` in pieces of `PIECE` = 24,000 samples, one per quantum, read before that quantum's write (`ringRead`; `{end, total, at, pcm}`, moved;
  `end` the context frame after its newest sample as asked), so the audio thread that renders the call never copies 28.8 MB at once; the page puts them together (5 s timeout per ring), and `clipAlign` cuts them to one window ending at the earliest `end`, padding a shorter stream (a late joiner) with silence at the start, so every track starts at the same instant as you heard it;
  a stream silent the whole clip is left out.
  The clip waits in the popover (who, how long) until **Save as a jam song**, **Make it a riff** or **Discard**.
  **Song:** `{t:'jam', do:'new', name: 'Clip HH:MM'}`; jam.js `gotJamSong` hands its `created` reply to `clipMade` instead of opening it; then per person a WAV 16 (`wav16`, a 44-byte header on the ring's samples: no encoding) is put in the cache under `clip-<uuid>`, uploaded with jam.js `upload` (`{name: <person>, ext: 'wav', start: 0, in: 0, length}`: a new track named after them;
  the jam caps, the upload ration and a linked Drive all apply as for an import) and renamed to its blob.
  Refused up front without a linked Drive when the WAVs together pass the per-name cap (`JAM_MEMBER_MAX` in jam.js, = rules.js `JAM.MEMBER_MAX`, checked by shared.test.js): "Too big for the room: pick a shorter clip.".
  A failure deletes the half-made song (`delsong`) and keeps the clip (a retry makes another song).
  **Riff:** everyone summed at unity (as received: not your volume or mute for them; the encoder clamps), the last ≤ 60 s, through riff.js `makeRiff` (also the riff recorder's tail: MP3 192 in main's worker) into `#riff-bar` of the current text channel (the view switches to chat), then the riff bar's own Send/Discard.
  Main's thread does only copies and the riff's sum; the rings run on the audio thread.
  Tests: host.test.js (`ringPut`/`ringRead` wrap and order, the worklet itself in a `vm` (a whole-ring answer in pieces while it keeps recording equals the ring as asked; transfers emulated with `structuredClone`), `clipAlign` with rings asked a block apart and a late joiner, `wav16`'s header;
  host.js's roster flag and notice), room.test.js (the roster flag: only in voice, junk ignored, the channel's notice, cleared by leaving voice and the room; the worst-case attachment with `clip`), web e2e (the badge and a real grab: both streams heard, lined up; with a guitar track each ring holds two sources, the guitar among them;
  a socket that drops `clip`: no rings, off after ~5 s with the reason), e2e `clipChecks` (also: your ring holds your guitar track when you have one).
  Not verified: by ear, the memory on a real 5-minute buffer, a friend's received audio on a Mac.
- **Audio quality** (owner, 2026-12-14: "options for their audio quality, Max by default"; `QUALITY`, `micRate` and `struggling` in sdp.js, unit-tested in host.test.js): a choice per device (`rtc.quality`, `localStorage.audioQuality`, loaded in voice.js;
  not synced: uplinks differ), picked in the mixer's master strip (`#audio-quality`) or User settings' Voice and audio (`#us-quality`, desktop: that section is; the web app picks in the mixer).
  `tune` sets only each sender's `maxBitrate`, **by what's in the stream** (owner: never per strip, never by the network; it changes only when the strips change, never from stats): the voice track carrying speech, or music (`musicOnMic`: music mode with a DAW or app strip, or Stereo by hand, not just a guitar's `guitarStereo`), and the instrument track.
  **Max** (default): speech 128 kbps (already sounds like the original), music and instruments 510; **High**: 96, 320, 320; **Data saver**: 64, 128, 128 (the pickers' options say so); shared app audio stays 256.
  **Max everything** (User settings, `#us-max-all`, `rtc.maxAll`, `localStorage.audioMaxAll`, off by default): speech at the music rate too (510 on Max).
  The SDP asks stereo on every Opus line (BUNDLE: no per-track mono), so a mono voice still costs the stereo rate; echo cancelling and noise suppression stay the user's.
  **The rate is fixed** (owner, 2026-12-14: "I don't want bitrate to auto adjust"): `mungeOpus` asks `cbr=1` on every Opus line of both SDPs (remote, and ours via `rtc.setLocal`), so each track sends exactly its `maxBitrate` (measured over 60 s at 128 and 510 kbps, clean, 5% loss with 30 ms jitter, and a capped uplink: every 5 s average within ±2 kbps of it).
  Before, Opus's VBR was the only thing that moved it: it spends what the sound needs, and slid down under loss (510 to ~360 kbps over 60 s at 5% loss; 128 to ~105), in no run from the bandwidth estimate: the allocator gives audio its whole `maxBitrate` first (the estimate never went under the audio rate plus overhead, 545–585 kbps for 510, even on 300 kbps links).
  So taking audio out of transport-cc (tried: it also held the rate) changed nothing for audio and made a share or camera start at 300 kbps and take ~25 s to reach 2.5 Mbps (with audio in, ~5 s); not shipped.
  No field trial is used (they can't reach the web app; `WebRTC-Audio-Allocation`, `-ABWENoTWCC`, `-PriorityBitrate` exist in Electron 45's Chromium, `-SendSideBwe`, `-BitrateAdaptation`, `-NetworkAdaptation` don't; JS has no `minBitrate`).
  **The cost:** on an uplink that can't carry the rate, packets queue and drop instead of the sound getting duller: a 510 kbps track over a 300 kbps link concealed 38% at the friend (VBR, drifted down to ~360: 29%), 128 over 150 kbps 16% (VBR, at ~105: 11%).
  And silence or a quiet mic costs the full rate too (VBR sent the fake mic's beeps at ~93 of 128): each friend gets a steady voice + instrument stream (Max with a guitar: ~1.1 Mbps each with packet overhead, so 4 friends ~4.5 Mbps up).
  **Muted sends nothing:** CBR pads a disabled track's silence to the full rate (measured: 510 kbps muted, VBR 2), so `tune` sets the voice and guitar senders' `encodings[0].active` from their track's `enabled` and `applyMicOn` re-tunes every peer (Mute, Deafen, a jam take's mute, a direct mic's Send off).
  No renegotiation: unmuting resumes on the same connection at the full rate within ~50 ms (harness; the web e2e checks muted < 2 kbps and the rate back).
  A muted friend's delay in the sidebar keeps its last value (no packets, `latency()` returns null).
  Older apps (before this) likely pad their muted silence once our SDP asks them for `cbr=1` (not measured).
  The picker (High, Data saver) and the packet-loss hint are how someone on a weak line deals with it.
  In-band FEC doesn't change the payload rate under CBR (Opus spends it inside the same budget; at 510 Opus is CELT-only, where it has no FEC at all).
  Latency unchanged (`npm run latency`, see Voice delay).
  Web e2e: each sender's sent rate within ±10% of its `maxBitrate` over 10 s, nothing while muted.
  Bitrate harness (not in the repo): two muted copies through a UDP proxy on localhost that drops, delays or rate-caps A's packets (the RTCP and transport-cc see it, unlike `npm run latency`'s `LOSS`, which drops encoded frames before they get sequence numbers, so nothing reports loss).
  Never switches by itself: `latency()` keeps each peer's last 5 polls (`peer.up`: `remote-inbound-rtp` audio `fractionLost`; loss only: a bandwidth estimate false-positived on a silent guitar track), and when any friend's 5 (10 s) each lost over 5%, `showUpload` shows "Audio to friends is losing packets: try High."
  (or Data saver) under both pickers (`#quality-hint`, `#us-quality-hint`; cleared out of voice).
  The loss may be on their side, hence "try".
  Threshold picked, not measured on a real weak line.
  Web e2e: each choice's `maxBitrate` on the voice (speech) and guitar senders, music on the voice track (Max 510, High 320; a guitar's stereo alone stays speech; Stereo by hand is music), Max everything (510), both pickers, the saved choice, the hint.
- **Voice delay:** WebRTC in Chromium has a floor of ~40 ms one-way between two copies on one computer, sound cards not included (`npm run latency`), the same in voice and music mode: NetEq's jitter buffer target never goes under 20 ms and playout floats ~10 ms above it.
  `jitterBufferTarget`/`playoutDelayHint` only *raise* NetEq's minimum; `usedtx`, `cbr`, `minptime`/`maxptime`, an audio `contentHint` and sender priority measured no gain or do nothing in WebRTC's source.
  (`cbr=1` is on now for a fixed rate, not for delay: see Audio quality; one-way measured the same before and after.)
  Don't add them as "latency fixes": measure with `npm run latency` first.
  The estimate (rtt/2 + jitter buffer + 10 ms) matched the measurement (mean +2 ms, within ±9 ms but for one call at +12).
- **Share sound** has its own volume and mute per person (`shareVolume`/`shareMuted` in `people`, the controls from `shareSound` on each remote share tile); `applyVolume` uses them for media with a `tile`, the voice ones otherwise. Deafen wins over both.
- **Who's in voice (like Discord):** `renderVoice` keeps two views, both cached per member (`voiceRows`, `voiceTiles`) and only re-inserted when the list changes (it runs several times a second while people talk): a compact sidebar list (name, delay, a muted-for-you badge;
  computers) and the **call grid** `#call-grid`: one tile per person, their camera filling it when on (`object-fit: cover`), else a colored initial (`colorOf(name)`), a green ring while they talk (`state.speaking`), your own tile with the camera Flip.
  The grid and `#stage` (screen shares) sit in one **call area** `#call`, like Discord: with no share, `fitGrid` picks the column count that gives the biggest tiles with all in view (`--ar`: 16:9 on computers, square on phones; a `ResizeObserver` refits);
  while someone shares (`.call.sharing`), the share fills the area (`object-fit: contain`, never cropped or scrolled) and the tiles become a strip under it (beside it on a sideways phone).
  Rows are `max-content`: the tiles clip (`overflow: hidden`), so `auto` rows shrank under them and tiles overlapped (0.2.15).
  Phones show the call on the Voice tab (only a share, 34dvh, on the Chat tab); computers, like Discord, show the call **or** the chat in the main column, not stacked (`body[data-view]`: `setView('call')` on joining voice and on Lounge while in voice, `setView('chat')` on a text channel and on leaving; the CSS is the phone media query negated).
  `phoneLayout` mirrors the CSS media query.
  **Call controls, like Discord desktop** (`placeVoice` in voice.js, from `setView` and a `phoneLayout` change): one set of buttons, moved, never copied (ids and labels kept, so tests find each once).
  Phones: index.html's order, one row in `#voice-bar`.
  A computer in voice, the call view: `#voice-bar .buttons` moves into `#call` as a floating **dock** (`.call-dock`: 44 px round buttons on a `--panel` pill, Leave set apart; in `#call`'s column flow under the grid or the share strip, never over them: on a narrow window or zoom it wraps and the grid's ResizeObserver refits the tiles above it;
  `#call` stays shown while the dock is there), and the sidebar's voice panel is only its status (signal icon, Voice connected, channel / room).
  The chat view: Mixer and Leave go beside that status (`#voice-head`), Share, Camera, Soundboard, Click and Clip stay in the panel's row, and Mute and Deafen go into your row by the gear (`.me-row`), as in Discord's user panel.
  Out of voice everything is back in the hidden voice bar.
  Moving a node drops its focus (only Leave's own click moves the focused button).
  **Your row** (`.me-row`): picture (Your profile), name (rename) with a status line under it (`#me-status`: Do Not Disturb, In <channel>), the mixer out of voice (desktop), Mute and Deafen in voice (chat view), and the gear **User settings** (`#user-settings`, people.js `// user settings`; `closedby="any"`;
  a `.dlg` settings dialog, its × closed by admin.js's `.dialog-x` loop): one `.set-section` card per section, rows `.us-row`, My account (Edit profile opens `#profile-dialog`, Change your name), Notifications (Do Not Disturb), Keybinds (`#keys-open` opens `#keys-dialog`), Voice and audio (desktop: opens the mixer), Appearance (desktop: Zoom), App (the version;
  the tray's Close button quits the app and Start with the computer stay in the tray menu: no IPC for them).
  Call tiles are tinted with their person's color at 12% (`--tc`, set only when it changes), their name chip says "you" on yours, and the call area is `--well`.
  Full screen goes through `fullScreen(video)`: iPhone Safari only has `webkitEnterFullscreen`.
  **Cameras live only in the grid** (`state.media` entries `{camera: true, stream, peerId}`, ours under `local-camera`); `#stage` is screen shares only.
- **Your own mix (per person), My ears** (owner: "if I send a voice and guitar, can someone click on me and independently adjust?"; `// ---------- my ears` in voice.js): each friend's **Voice** (`volume`, `muted`: Mute for me) and **Instrument** (`guitarVolume`, `guitarMuted`;
  shown while they send an instrument track) are a fader each (`earChannel`: label, %, an icon mute lamp, an `input.slider` with `fillSlider`, under it a hairline meter of what they send, before your fader: one `AnalyserNode` per received audio stream, `m.meter`, made in `onRemoteStream` on its one source, which `watchLevel`'s speaking light reads too;
  drawn by mixer.js `drawMeter`'s sideways `h` kind).
  Two places: the mixer's **My ears** strip (`renderEars`: a compact strip per friend in your call, their picture, styled name and color bar, rebuilt only when who, their picture or their instrument changes, or on `renderMixer`) and a quick popover, `#ears-pop` (a small `.dlg` with their color on top, `closedby="any"`): a call tile or a voice row opens it (`openEars(id, from)`;
  anyone in voice, so you can set them before you join), on a computer beside what was clicked with no dimmed page (`.anchored`, `placeEars`), on a phone a sheet from the bottom; its **Profile** opens the card.
  Their Instrument fader dims while their Mute for me or Mute instr. silences it anyway.
  Clicking their name (members, chat) opens `#person-dialog`, a profile card (a band in their name color or avatar color, `--band`; the picture over its edge, name, delay, about me), then one row of actions: an admin's ⋯ (`#person-more`, a popover `#person-menu` with Make admin, Kick and Ban;
  it closes after a pick and with the card), Full screen when their camera is on, **Volume** while they are in any voice channel (`#person-ears`: the popover; its meters stay empty until you share their call), **Mute for me**, and **Message** (primary).
  Local only, saved in `localStorage.people` by **name** (ids change every join).
  `applyVolume(m)` is the one place that sets what you hear of a stream: Deafen or that person's mute → 0, else their volume, on `<audio>`/`<video>` (`volume`, `muted`) or the iPhone `GainNode`; it covers their screen-share sound too (cameras carry no sound).
  No boost above 100%: `<audio>.volume` stops at 1, and moving desktop playback into Web Audio would add delay.
  The dialog also graphs their delay over the last 2 minutes (`state.latencyLog`, a sample every 2 s from the latency poll; `drawGraph`): hover or drag on it for one sample's value and age, otherwise it shows low/avg/high.
  When the graph's 2-min average passes 50 ms it shows a jam tip (wired, pause uploads, same region): ~40 ms is the floor on one network, so the tip only shows when the network adds to it.
- **Voice channels** (`// ---------- voice channels` in voice.js, `voiceOf` in rules.js): up to 10 per room (`['lounge']` at first); admins `/newvoice` and `/deletevoice` (its people drop out of voice).
  The roster's `voice` is a channel name or false; older apps send `joined: true` without a channel and get the first one, and an older host's `voice: true` reads as the first.
  Calls only within one channel (`sameVoice`).
  Switching hangs up (`syncPeers([])`) and dials once a roster has you in the new channel; a roster that still has you elsewhere (quick switching back and forth) hangs up too, so the next one redials fresh instead of keeping ends the others closed.
  Stored in worker storage `voiceChannels` and in host.js's chat.json under `"!voice"` (a text channel name can't start with `!`); pushed as `{t:'voiceChannels'}` and `welcome.voiceChannels`.
  **A song's jam voice** (owner: "like a sub channel inside the jam room … you can optionally join"; one per song; voice.js `jamVoiceSong`/`voiceThere`/`leaveJamVoice`, jam.js `jamVoiceItem`/`paintJamVoice`): the channel `jam:<song id>`, made on demand: `voiceOf(msg, voiceChannels, songIds)` takes it while that song is in the room, never stored in `voiceChannels` (a channel name has no `:`;
  `MAX_VOICE` and `/newvoice` untouched); calls, clicks and plays stay inside it like any channel.
  The song's header has **Join jam voice · N here** / **Leave jam voice** (`#jam-voice`, web too; Leave goes back to the channel you came from, `state.voiceBack`, else out of voice); the Jams list shows **Jam voice** under the song with who's in it while anyone is (a click opens the song).
  In it the song is shared: desktop's Play is Play for everyone, a latecomer gets the song playing (see Playing together in [jam.md](jam.md)), and a take is heard live (no take mute; switching or joining voice mid-take runs `recMute` again, so a take that leaves its jam voice is muted).
  Both relays drop a play of another song there.
  A shared play that reaches the song's end ends for each app (`endTogether`), and its starter sends the stop, so the room keeps no dead play for latecomers.
  Closing the song keeps you in it.
  Deleting the song drops everyone in it out of voice (both servers on `delsong`; each app on the list, "The song was deleted, so you left its jam voice.").
  An older server ignores the join: after 5 s with no roster there the app goes back, "This room's server doesn't have jam voice yet."; older apps show its members in no channel.
  Not done (mixer-daw-model.md §2.2): Stereo on while there.
  Tests: host.test.js and room.test.js (`jam voice: …`: only a song in the room, junk refused, never stored, the kept play, another song's play dropped, delete drops), web e2e (join from the header, the list item, calls only inside, Leave back to Lounge, a latecomer joining the play in step, delete drops both), e2e `togetherChecks` (written, not run: both join from the header,
  its Play is everyone's) and `jamChecks` (a take there heard live; switched to Lounge mid-take, muted).
- **Join/leave sounds** (`playCue` in soundboard.js): a knock when someone else joins your voice channel, a door shutting when someone leaves; only while you're in voice and not deafened. Synthesized (`thump`: a decaying sine plus band-passed noise) in their own AudioContext with `setSinkId` to your chosen output, so no sound files (and no licenses).
