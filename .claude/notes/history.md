# History: decisions, measurements, bugs found

This is a chronological log of how the app got to where it is. Each entry says what was measured and why the code is the way it is. Dates are 2026-12-11 unless noted.

## Stack choice
- **Electron**, not Tauri. Tauri uses the system webview, and WKWebView/WebKitGTK have weak `getDisplayMedia` and screen-capture support. Electron's built-in Chromium WebRTC gives Opus, VP8/VP9/H264 and desktop capture on all three OSes.
- **"Electron = high latency because of layers"** (raised by a friend). Audio never passes through JS. WebRTC's native audio engine talks to CoreAudio/WASAPI directly. The latency comes from WebRTC's design for talking (adaptive jitter buffer, packetization), not from Electron.
- **Peer to peer over Tailscale** was the owner's choice. There's no hosting, port forwarding or TURN. Tailscale IPs are directly reachable, and a Google STUN server is included as a harmless fallback.

## Measurements
All of these come from two app copies on one Mac, driven over CDP, unless noted.
- **Voice connect time:** ~0.2–0.6 s.
- **Latency readout floor:** 31 ms (network ~0 plus jitter buffer ~20 ms plus a 10 ms packet). Over the internet, add half the ping.
- **10 ms Opus packets:** the sender went from ~50 to ~100 packets/s after adding `a=ptime:10` to the remote SDP.
- **Stereo:** the outbound Opus fmtp shows `stereo=1;sprop-stereo=1;maxaveragebitrate=510000`. Stereo-mode mic `getSettings()` gives channelCount 2, 48 kHz, all processing off.
- **Fake mic:** Chromium's fake mic is nearly silent (peak 0.004). Tests inject a 440 Hz oscillator via `replaceTrack` to measure real audio flow.

### Screen share
- First version: software VP8 at `maintain-framerate` showed **417×269** at 55 fps. The limiter was "bandwidth": the low starting bandwidth estimate picked a small resolution, and scaling back up was very slow.
- Preferring H.264: VideoToolbox (the Mac's hardware encoder) produced **no frames for ~7 s**, then fell back to OpenH264 at 1251×807. Reverted.
- `balanced`: same as `maintain-framerate`, 417×269. **`maintain-resolution`: 1670×1078 at ~45–58 fps.** Adopted.

## Bugs found by testing, and fixes
1. **BUNDLE codec collision.** The munge only edited the first Opus fmtp. Once shared audio added a second audio m-line, `setRemoteDescription` failed and the call never connected. Fix: a global regex, so every Opus line gets identical params. A unit test covers two audio sections.
2. **Input device switch ignored.** `deviceId: {ideal}` lost to the `channelCount` preference. Fix: `{exact}` plus a fallback to the default device on `OverconstrainedError` (unplugged device).
3. **First call after launch hung (about half the time).** Symptom: the polite side's peer connection stayed in `gathering` with **0 local candidates** forever; `restartIce()` didn't help; new connections in the same process gathered fine. First blamed on the macOS Local Network permission (the prompt shows on first launch), but it reproduced in dev builds too. The trigger was both sides creating offers at once (perfect-negotiation glare) on a fresh process: the rolled-back side never gathered. Fix: **only the lower id starts a call**, plus a 10 s watchdog that rebuilds both ends from the starter side. Result: 4 of 4 fresh launches connected in ~0.5 s; 6 of 6 simultaneous rejoins in 0.2–0.4 s; a forced reset reconnects in 0.1 s.
4. **Shared system audio was a dead track in dev.** That's expected: the dev Electron binary lacks `NSAudioCaptureUsageDescription`. The packaged app has it, and shared audio arrived with rising energy when a system sound played.
5. **Mixer dialog horizontal scrollbar.** The hidden stereo checkbox inherited the global `input { width: 100% }` and wasn't anchored. Fix: `.lamp { position: relative }` plus an inset input.
6. **Empty share-source list crashed `startShare`.** Seen in the x86_64 Linux container. Fix: the share dialog now explains instead.

## Linux test notes (scripts/linux-docker)
- Docker ran through Colima on the Mac (`brew install colima docker`; `colima start --vm-type vz --vz-rosetta`). Stop it with `colima stop`.
- **x86_64 AppImage under Rosetta:** binfmt doesn't match the AppImage magic in ELF bytes 8–10. `run.sh` blanks them in the container copy. The app runs, but X11 screen capture fails ("Failed to initialize pixel buffer": shared memory under emulation), so the share-source list is empty. That's an emulation artifact.
- **arm64 AppImage natively:** screen capture works (only "Entire screen", since there's no window manager to list windows). The arm64 AppImage launcher needs `libz.so` (`zlib1g-dev`).
- **Cross-platform call, Mac host ↔ Linux:**
  - chat both ways
  - voice both ways, energy ~3, connected in 0.2 s
  - latency readout ~49 ms through the VM network
  - Linux → Mac share at 1920×1080
  - Mac → Linux share at 1280×720

## Owner feedback to remember
- Keep test audio muted. An unmuted test copy played a loud tone through their speakers.
- They wanted a mixer for multiple inputs (mic + guitar interface + DAW via virtual cable) that looks good. Done as a console-style dialog.
- The name went Huddle → (Lag Zeppelin) → **Ping Floyd**. They like funny puns.

## Windows bring-up (Windows 11 x64)
- Fresh PC: no Node. Installed Node LTS via winget. `npm install`, `npm test`, `npm run e2e` and `npm run dist` (NSIS exe) all worked unchanged. Voice connects in ~0.9 s. Screen share is 1920×1080 at ~20 fps on a mostly still desktop: Windows screen capture only sends frames when something on the screen changes.
- **Mixer "Add input" picked the same mic again.** Windows lists `default`, `communications` and the real device for one mic, all with one `groupId`. The old code only skipped `default`, so it added `communications`, the default mic, a second time (+6 dB). Fix: skip by `groupId`. e2e covers it with a Windows-style device list.
- **Share sound echo (found by reading, not by ear).** Windows loopback captures the whole speaker mix, including friends' voices played by Ping Floyd, so they'd hear themselves. Electron offers no exclude-own-process option. Fix: an `Include computer sound` checkbox, off by default.
- **Firewall:** each test run that listened on all interfaces made Windows add Allow rules (Private + Public) for `node.exe`, `electron.exe` and `Ping Floyd.exe`. The unit tests now bind `127.0.0.1`.
- **Hidden menu:** Win/Linux hide the menu bar, but Electron's default menu shortcuts still fired (Ctrl+R reloaded the page and dropped the call). The menu is now removed off mac. Copy/paste still works (checked with CDP key events).
- A force-killed test copy (`proc.kill()` = TerminateProcess) doesn't flush localStorage. Close the window normally when testing persistence.
- Added zoom (select + Ctrl/Cmd `=` `-` `0`), an app icon (`build/icon.png`) and `author` in package.json.

## Mixer: apps, Listen/Solo/Mute, audit fixes
- **Add app** uses `loopback-capture` (MIT, Rust N-API, prebuilt win32-x64/linux-x64; optional dependency so mac installs skip it). electron-builder unpacks its `.node` from the asar automatically; the packaged app lists apps. Capture delivers 480-frame (10 ms) chunks, median gap 10.0 ms, p99 10.6 ms.
- During testing no app was playing (per-app capture of every windowed app gave 0 chunks; the system mix had constant signal from the audio engine, likely SteelSeries Sonar). An inaudible test WAV (20 Hz at −84 dBFS via `Media.SoundPlayer` in a hidden PowerShell) produced nothing capturable, probably because it never played.
- **Sync:** the app is captured before your speakers, so its ~30 ms path (10 ms capture + 20 ms worklet buffer) mostly cancels against speaker + input latency. Live inputs get the leftover. `outputLatency` reads 0 until audio has played, so `baseLatency + 10 ms` stands in.
- Audit fixes: Listen no longer restored (speaker feedback at launch), rebuilds queued, password lockout, PowerShell result cached between rebuilds (a rebuild with an app strip measured 7–12 ms; PowerShell itself was not timed), share sound excludes Ping Floyd on Windows (on by default now).

## 2026-12-11: room server on Cloudflare (drops the Tailscale requirement)
- Owner wanted something less annoying than Tailscale. Chose a Cloudflare Worker + Durable Objects on their domain (ping.shittydev.com) over a quick tunnel (testing-only, new URL each time, still needs TURN) and port forwarding (CGNAT).
- TURN pricing (Cloudflare pages + the owner's dashboard, Dec 2026): 1,000 GB/month free shared by TURN/SFU, then $0.05/GB egress; STUN free. Built without TURN; add the secrets only if a pair of friends can't connect.
- Owner asked about making friends type the server URL to stop abuse: declined. The URL leaks anyway (traffic, DNS, cert logs). Protection is the free plan (cap, no bill), the room password + lockout, and TURN logins only after a correct password.
- Owner keeps the GitHub repo private.
- Measured live: voice ~1 s; reconnect ~0.2 s after the server answered closes (was ~10 s: Chromium waited for the close frame). A deploy did not drop hibernated sockets.

## 2026-12-13: live latency for jamming (`npm run latency`)
- **Method:** `scripts/latency.js` runs two muted copies (fresh call per mode, host.js on its own port). A's fake mic plays a WAV of 20 ms 1 kHz bursts every 500 ms (`--use-file-for-fake-audio-capture`, so the mic is a real capture track sent direct); "mix" sends Web Audio bursts instead (the mixer's path). Both pages find each burst start with the same detector (MediaStreamSource → AnalyserNode, sample position in the window, `getOutputTimestamp` → `performance.timeOrigin`), so the detector cancels; clock skew between the copies measured 0.0–0.2 ms. It measures A's sent track to B's received track; sound cards at both ends are extra. Results move ±5–8 ms from call to call (playout phase), so compare several runs.
- **Measured (Windows 11, Electron 45 / Chromium 142), mic path, 14 calls:** 32–52 ms one-way, median ~44; voice 42–47, music 32–52 (the spread is per call, not per mode). Jitter buffer 30–40 ms average with NetEq's target at 20 ms. Mix path the same range (36–51). The app's estimate (rtt/2 + jitter buffer + 10) read 40–50 ms: mean error +2 ms, within ±9 ms except one call at +12 (it can't see the per-call playout phase). Kept as is. Before and after this branch are the same code path for audio, so the same numbers (final run: voice 44, music 52 ms mic; 36/47 ms mix).
- **Why ~40 ms is the floor:** NetEq's target is (1 + histogram bucket) × 20 ms (`underrun_optimizer.cc`, `kBucketSizeMs = 20`), so never under 20 ms, and playout floats up to target + max arrival delay + 20 ms before it speeds up (`decision_logic.cc`): ~30 ms average even on localhost. Add a 10 ms Opus frame and capture/playout 10 ms chunks.
- **Tried, no change, not shipped** (music mode, 2 runs each; jitter buffer stayed 30.0 ms, target 20.0, one-way inside the run-to-run spread): `jitterBufferTarget = 0` on every receiver (42/47 ms vs base 45/38). It and `playoutDelayHint` set NetEq's *base minimum* (`delay_constraints.cc`: `max(target, minimum)`); they can only add delay. Sender `contentHint = 'music'` plus `priority`/`networkPriority = 'high'` (46/32 ms): WebRTC's Opus ignores contentHint (a TODO; stereo already picks the `kAudio` application), and priority only matters when the uplink is congested (not testable on one machine). From the source, not measured: `usedtx` is off unless `usedtx=1`, `cbr` doesn't change delay, `minptime`/`maxptime` are read only by the audio network adaptor (off), and 10 ms is the shortest Opus frame WebRTC sends (`kOpusSupportedFrameLengths`). FEC stays on.
- **Emulated bad network** (`LOSS=3 JITTER=30`: A drops 3% of encoded frames and holds each up to 30 ms, in order): music 77–88 ms one-way, jitter buffer 58–67 ms (target 40), 2.7–3.3% concealed; voice (one run) 67–78 ms, jitter buffer 53–56 ms, 3.4–4.1% concealed. `--force-fieldtrials=WebRTC-Audio-NetEqDelayManagerConfig/quantile:0.9/` (desktop-only, would hit voice too): no change (target 40, 78–88 ms). Not shipped. The estimate read ~10 ms low there because the emulated delay happens before packets leave, where RTT can't see it.
- **Switching to music mode mid-call** did not raise the jitter buffer (10 s and 60 s after: 43–51 ms, target 20).
- **Result:** no setting in reach (receiver, sender, SDP, field trial) lowers Chromium's one-way delay; voice and music mode measure the same. Shipped only the measurement and a jam tip in the person dialog past 50 ms (the estimate's floor on one machine is ~40). For tighter timing, a dedicated tool (SonoBus/Jamulus/JackTrip) is still the answer.

## 2026-12-13: jam audio, our own low-latency path (experimental, branch `jam-audio`)
- **Idea:** skip NetEq. In music mode, the mix goes as raw 16-bit stereo PCM, one packet per 128 frames (2.67 ms), over a negotiated `{ordered: false, maxRetransmits: 0}` data channel on each call, into our own jitter buffer in an AudioWorklet (`jam-audio.js`). Sender: a worklet in the mixer's AudioContext fed by the strips' faders, `port.postMessage` to the page, `send` on each channel. Receiver: `onmessage` → the player worklet's port, in its own `'interactive'` AudioContext.
- **Measured (Windows 11, Electron 45, two muted copies, `MODES=jam npm run latency`), no loss:** mic to B's player 2.4–22.0 ms, median 12.4 (11 calls); WebRTC in the same session 37.5–48.1 (music mic 39–46, mix 44–48; voice 37.5/47.4). The mic number carries ±10 ms of phase between AudioContexts (the 2–3 ms calls are below the buffer itself), so `tap` measures from the mixer node the sender reads, in the sender's own context: 10.2–11.7 ms (4 calls). Player buffer 6.9–8.4 ms average with its target at 2.7 ms; 0 underruns, losses or drops in 10 of 11 calls (1 underrun and 2 drops in one).
- **Where the ~11 ms goes:** buffer ~8 + packet 2.7, so the two worklet hops, the page and SCTP add ≤1 ms together. The limit is Chromium's 10 ms render callback on Windows (`baseLatency` 0.01): the sender's worklet runs ~4 quanta back to back every 10 ms, so packets leave in bursts, and the player pulls ~4 quanta at once, so the buffer rides a ~10 ms sawtooth. `latencyHint: 0` (`baseLatency` 2.7 ms on this PC) for the player measured far worse (90–160 ms, underruns): not used. 256-frame packets: 19.9–21.3 ms, buffer 15 ms: worse.
- **Emulated bad network** (A's `RTCDataChannel.send` patched like the RTP frames; in-order delays queue more at 375 packets/s: ~21 ms mean vs ~17 ms for RTP at 30 ms): `LOSS=3 JITTER=30`: jam 32–49 ms (median 42, 7 measurements), buffer 20–21 ms, 2.1–3.2% of packets concealed (repeat at half level, no FEC: audible crackle), 0–2 underruns per 10 s; WebRTC music 72–88 ms. `LOSS=3` alone: jam 15.7–16.5 ms. `JITTER=30` alone: 41.5–42.4 ms, one underrun per 10 s.
- **Cost:** jam payload 1.55 Mbps; A's whole upload 2.06 Mbps vs 0.28 in music mode, so ~1.8 Mbps per friend each way (SCTP/DTLS/UDP ~15% on top). CPU, all of one copy's processes (CDP `SystemInfo.getProcessInfo`): 26–31% of one core vs 14–18% in music mode (the WebRTC audio keeps running as the fallback).
- **Not available:** `SharedArrayBuffer` (the `file:` page isn't cross-origin isolated); not needed, the hops are ≤1 ms.
- **Opus (not built):** WebCodecs Opus in Electron 45 takes `frameDuration: 2500` and `application: 'lowdelay'`: encode 0.1–0.2 ms, decode ~0, 81 bytes per 2.5 ms (≈260 kbps at 256k), one frame (2.5 ms) of codec delay (`'audio'`: 5 ms). It would cut the bandwidth ~6× for ~3–5 ms more delay (plus re-framing 120 ↔ 128).
- **Not measured:** sound cards (the player's AudioContext vs the `<audio>` path WebRTC uses), two computers (clock drift: the player sheds a packet when it stays a packet deeper than its target), real networks.
