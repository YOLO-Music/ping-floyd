# Status

Moved from `.claude/CLAUDE.md` by `scripts/docs-split.js`, text unchanged. Read the map in CLAUDE.md for which notes cover which files.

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
- 2026-12-13: `npm test`, the editors and `PF_NATIVE_NULL=1 npm run e2e` (58/58) on a real Mac; the 0.2.33 dmg's signature; 0.2.32 offering the 0.2.33 Download.
- 2026-12-13: a Quad Cortex over USB with the native engine (CoreAudio, 3.8 ms round trip at 64 frames, no dropouts), mic access through the app, and the owner playing through TONE3000 into a call.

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

Camera verified (2026-12-12, Linux cloud session, fake devices): `npm run e2e` under Xvfb (dialog through `cameraAccess`, arrives labelled "alice's camera", Stop removes the tile) and `npm run e2e:web` (computer picks a device; phone-sized tab picks Front/Back, goes live, Flip swaps tracks without renegotiating and frames keep arriving; two camera tiles side by side at 390 px;
Stop and Leave clean up).
In that session's headless Chrome on Linux, `(pointer: fine)` is false, so the web e2e's share-button check fails there (environment, not the app).

GIFs verified (2026-12-12, Linux cloud session) against a fake KLIPY: server test (members only, no-key error, results trimmed, cache, rate limit) and `npm run e2e:web` (picker trending + search, a picked GIF arrives as the GIF with its size, a pasted Giphy page link shows its GIF, other image hosts stay text).

**Not verified yet:**
- GIF search against the real KLIPY API (needs the `KLIPY_API_KEY` secret and a release), and real KLIPY/Giphy images loading in the desktop app and phones.
- Camera with real hardware: a webcam on Mac/Windows/Linux, the mac camera prompt in the packaged app, Continuity Camera, and iPhone/Android front/back and Flip on real phones.
- TURN (no key created yet), and rooms across two real home networks.
- A real Cloudflare deploy during a call with seamless reconnect (the web e2e restarts `wrangler dev` mid-call; history.md once saw a deploy keep hibernated sockets, the owner's friends saw deploys drop calls).
- A Windows ↔ Linux/Mac call (this PC had no Docker or WSL).
- Windows shared sound by ear, including the expected echo of friends' voices.
- Mixer **Add app** with real sound: listing apps and starting a capture (Apple Music) work, also in the packaged app; system capture minus a process delivers steady 10 ms chunks. No app was playing during testing, so a single app's sound arriving was not seen.
- The live-input sync delay (`liveDelay`) against a real cable measurement.
- A call over real Tailscale between two homes.
- The packaged Ping Floyd app's first launch since the call-start fix (it was waiting on a macOS mic permission click).
- Linux on a real Wayland desktop (the PipeWire portal picker).
- Self-update on Linux (AppImage), and clicking the mac Download button (it shows and its URL resolves: history.md, first real-Mac session).
- The mac in-app updater for an /Applications owned by an admin and a standard user. Verified on a real Mac (2026-12-14, Mac, the live feed): 0.2.39 → 0.2.40 staged ~9 s after launch, Restart to update relaunched in ~2 s, a plain quit swapped without relaunching, no quarantine, signature valid, mic permission kept (`granted`); the Dock icon after the swap not looked at.
- The web app on real phones (iPhone Safari, Android Chrome), including voice with the screen locked, the home-screen install, and the iPhone loudspeaker fix (the owner heard friends only from the earpiece on iPhone Safari before it). Verified only in headless Chrome at 390×844 (2026-12-12): join, chat, voice with audio, mixer, leave, no page errors.
