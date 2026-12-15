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
3. **First call after launch hung (about half the time).**
   Symptom: the polite side's peer connection stayed in `gathering` with **0 local candidates** forever; `restartIce()` didn't help; new connections in the same process gathered fine.
   First blamed on the macOS Local Network permission (the prompt shows on first launch), but it reproduced in dev builds too.
   The trigger was both sides creating offers at once (perfect-negotiation glare) on a fresh process: the rolled-back side never gathered.
   Fix: **only the lower id starts a call**, plus a 10 s watchdog that rebuilds both ends from the starter side.
   Result: 4 of 4 fresh launches connected in ~0.5 s; 6 of 6 simultaneous rejoins in 0.2–0.4 s; a forced reset reconnects in 0.1 s.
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
- Owner kept the GitHub repo private (made public 2026-12-13).
- Measured live: voice ~1 s; reconnect ~0.2 s after the server answered closes (was ~10 s: Chromium waited for the close frame). A deploy did not drop hibernated sockets.

## 2026-12-13: live latency for jamming (`npm run latency`)
- **Method:** `scripts/latency.js` runs two muted copies (fresh call per mode, host.js on its own port).
  A's fake mic plays a WAV of 20 ms 1 kHz bursts every 500 ms (`--use-file-for-fake-audio-capture`, so the mic is a real capture track sent direct); "mix" sends Web Audio bursts instead (the mixer's path).
  Both pages find each burst start with the same detector (MediaStreamSource → AnalyserNode, sample position in the window, `getOutputTimestamp` → `performance.timeOrigin`), so the detector cancels; clock skew between the copies measured 0.0–0.2 ms.
  It measures A's sent track to B's received track; sound cards at both ends are extra.
  Results move ±5–8 ms from call to call (playout phase), so compare several runs.
- **Measured (Windows 11, Electron 45 / Chromium 142), mic path, 14 calls:** 32–52 ms one-way, median ~44; voice 42–47, music 32–52 (the spread is per call, not per mode).
  Jitter buffer 30–40 ms average with NetEq's target at 20 ms.
  Mix path the same range (36–51).
  The app's estimate (rtt/2 + jitter buffer + 10) read 40–50 ms: mean error +2 ms, within ±9 ms except one call at +12 (it can't see the per-call playout phase).
  Kept as is.
  Before and after this branch are the same code path for audio, so the same numbers (final run: voice 44, music 52 ms mic; 36/47 ms mix).
- **Why ~40 ms is the floor:** NetEq's target is (1 + histogram bucket) × 20 ms (`underrun_optimizer.cc`, `kBucketSizeMs = 20`), so never under 20 ms, and playout floats up to target + max arrival delay + 20 ms before it speeds up (`decision_logic.cc`): ~30 ms average even on localhost. Add a 10 ms Opus frame and capture/playout 10 ms chunks.
- **Tried, no change, not shipped** (music mode, 2 runs each; jitter buffer stayed 30.0 ms, target 20.0, one-way inside the run-to-run spread): `jitterBufferTarget = 0` on every receiver (42/47 ms vs base 45/38).
  It and `playoutDelayHint` set NetEq's *base minimum* (`delay_constraints.cc`: `max(target, minimum)`); they can only add delay.
  Sender `contentHint = 'music'` plus `priority`/`networkPriority = 'high'` (46/32 ms): WebRTC's Opus ignores contentHint (a TODO; stereo already picks the `kAudio` application), and priority only matters when the uplink is congested (not testable on one machine).
  From the source, not measured: `usedtx` is off unless `usedtx=1`, `cbr` doesn't change delay, `minptime`/`maxptime` are read only by the audio network adaptor (off), and 10 ms is the shortest Opus frame WebRTC sends (`kOpusSupportedFrameLengths`).
  FEC stays on.
- **Emulated bad network** (`LOSS=3 JITTER=30`: A drops 3% of encoded frames and holds each up to 30 ms, in order): music 77–88 ms one-way, jitter buffer 58–67 ms (target 40), 2.7–3.3% concealed; voice (one run) 67–78 ms, jitter buffer 53–56 ms, 3.4–4.1% concealed.
  `--force-fieldtrials=WebRTC-Audio-NetEqDelayManagerConfig/quantile:0.9/` (desktop-only, would hit voice too): no change (target 40, 78–88 ms).
  Not shipped.
  The estimate read ~10 ms low there because the emulated delay happens before packets leave, where RTT can't see it.
- **Switching to music mode mid-call** did not raise the jitter buffer (10 s and 60 s after: 43–51 ms, target 20).
- **Result:** no setting in reach (receiver, sender, SDP, field trial) lowers Chromium's one-way delay; voice and music mode measure the same. Shipped only the measurement and a jam tip in the person dialog past 50 ms (the estimate's floor on one machine is ~40). For tighter timing, a dedicated tool (SonoBus/Jamulus/JackTrip) is still the answer.

## 2026-12-13: hearing yourself (Listen) on Windows (`npm run monitor-latency`)
- **Goal:** the guitar's Listen path under ~15 ms round trip. The owner saw `outputLatency` + input ≈ 42–47 ms (default output SteelSeries Sonar Gaming, a virtual device at 96 kHz).
- **What can be measured here:** every copy runs `--mute-audio` (project rule), so no cable or loopback round trip (Voicemeeter/Stereo Mix would need real sound).
  Muted Chromium still opens the real device: the reports differ per device and match the owner's unmuted numbers, so they are the device's, but they leave out the converters and whatever a virtual device (Sonar, Voicemeeter) adds after its endpoint.
  `scripts/monitor-latency.js` prints them: per output `baseLatency`, `outputLatency` at the start and after N s, `playbackStats` underruns and the context clock's speed against wall time; per input `track.stats` capture latency (`getSettings().latency` is always 10 ms here: a constant).
- **Measured (Windows 11, Electron 45 = Chromium 156.0.8078.129, 48 kHz context):**

  | Output | `'interactive'` (the app's) | `latencyHint: 0` |
  |---|---|---|
  | Sonar Gaming (default, 96 kHz) | base 10, output 46–48 ms, steady | base 2.67, output 9–11 ms at first, **climbs ~3 ms/s to ~105 ms** within 30 s (clock 0.35% fast) |
  | Sonar Chat | 41–42 | output to **3.4 s** in 10 s: the context clock runs **1.33×** (would wreck what we send) |
  | Voicemeeter In 1 (48 kHz) | 44–45 | 9–12, steady, but **26–62 underruns per 10–30 s** (clicks) |
  | Focusrite (Speakers, WDM, 48 kHz) | 51–57 | base stays 10, output 62–70 (worse), 3–4 underruns |
  | Arctis Nova Pro (USB) | 42 | 42 (no change) |

  Inputs (`track.stats`, echo cancellation off): Focusrite Analogue 1+2 12–23 ms (avg ~15–20), BRIO 12, Arctis 10. Echo cancellation on/off and `latency: 0` in the constraints changed nothing.
- **Why (Chromium source, 156):** on Windows a numeric `latencyHint` gets either exactly the driver's minimum period (IAudioClient3 `InitializeSharedAudioStream`, only when the requested size ≤ the minimum) or a multiple of the default 10 ms period (`audio_latency.cc` `GetExactBufferSize`, `audio_low_latency_output_win.cc`).
  So `0.003`/`0.005` measured the same as `'interactive'`; only `0` (or anything ≤ 128 frames) changes anything, and only on drivers that report a smaller period (here only the virtual devices; Focusrite's and Arctis's drivers don't).
  Capture never uses IAudioClient3: shared mode, the device's 10 ms period, 100 ms buffer (`audio_low_latency_input_win.cc`); raw capture mode is already chosen automatically when the device supports it (no flag).
  Mic → Web Audio adds a FIFO of up to one output buffer (`webaudio_media_stream_audio_sink.cc`).
- **Switches tried (launch flags on a muted copy, default output, `'interactive'`):** `--audio-buffer-size=128/256/480`: Sonar 41–43 ms (vs 47; it's global: every stream and capture, 16 underruns/30 s at 128), Focusrite unsteady 39–72 ms, Arctis unchanged.
  `--disable-features=AudioServiceOutOfProcess`: no change (47).
  `--enable-exclusive-audio` (on an unused Voicemeeter input only, to not lock a device anyone listens to): output 128 ms; it also makes *every* output stream exclusive, so friends' voices and the monitor can't share a device.
  There is no `--audio-render-thread-priority` and no "WASAPI raw"/"AudioLowLatency"/"WinAudioLowLatency" feature in 156 (WASAPI threads already use MMCSS "Pro Audio"; `AudioWorkletThreadRealtimePriority` is on by default).
- **Sample rate:** a 96 kHz context on the 96 kHz Sonar device read 41–42 ms against 46–48 at 48 kHz, so resampling costs ~5 ms. NAM's A2 models need 48 kHz, so the fix is the device's format (Sound settings → device → Advanced → 48000 Hz), not the context.
- **Tried and dropped:** a silent 1 s trial at launch that would turn on `latencyHint: 0` only if it ran clean (no underruns, clock speed within 2%, average under 30 ms).
  It passed on Sonar Gaming, whose latency then climbs past the default within 15 s; catching that needs a ~10 s trial per device, and no output on this PC kept a hint-0 stream clean.
  Not shipped: the app stays `'interactive'`, no switches.
- **Result:** the browser path here is ~15–20 ms in + up to ~10 ms FIFO + 42–57 ms out ≈ 65–85 ms real round trip (plus whatever Sonar adds), and nothing in Chromium gets it under ~30 ms even on a driver with clean 128-frame periods (output ~10–15, capture stuck at 10 ms periods + FIFO).
  Under ~15 ms on Windows needs ASIO or WASAPI exclusive in native code; see the PR for the native helper outline and cost, and the zero-code option (NAM's own standalone app on ASIO for hearing yourself, Listen off, the Guitar strip with the same .nam for friends).
- **Mac/Linux (from Chromium 156 source, not measured):** mac input 128 frames, output 256 frames for `'interactive'` (128 with hint 0; Chromium's own comment warns CoreAudio underruns at 128) plus device latency and safety offset: ~10–20 ms round trip expected.
  Linux PulseAudio (PipeWire's pulse server too): output 512 frames with `tlength` 3× = 32 ms, input `fragsize` 1024 frames = 21 ms; hint 0 does nothing (no minimum reported): ~55–75 ms expected.
  Levers there: `PULSE_LATENCY_MSEC` (libpulse overrides the stream's buffer sizes), `--audio-buffer-size=256` (both directions), PipeWire `pw-metadata -n settings 0 clock.force-quantum 128`.
  Run `npm run monitor-latency` on those systems to get the numbers.

## 2026-12-13: native guitar engine spike (branch `native-monitor`, `native-monitor/`)
- The tools named below (`nam-node.mjs`, `monitor.mjs`, `bench.mjs`, `ipc-bench.js`, their `package.json`) were removed on `native-engine` after phase 1; git history keeps them (last in e471957).
- **No-compile route (prebuilt npm audio + the vendored NAM wasm in Node):** the wasm runs in plain Node with a 3-line AudioWorkletGlobalScope shim (`nam-node.mjs`): per 128 frames A1 standard 0.34 ms (13% of the block), A2 0.055 ms (2%), a 2048-tap cab FIR 0.13 ms.
  `audify` 1.10.1 (RtAudio 6.0.1, N-API prebuilds with ASIO+WASAPI+DS) opens Focusrite USB ASIO, but every block hops to the JS thread and back: at 64 frames a third of the callbacks played silence, at 128 one in nine (`monitor.mjs`, output written as zeros).
  RtAudio's WASAPI is shared mode at the device's 10 ms period.
  Dead end for ≤ 10 ms: processing must run in the driver callback, i.e. native code.
- **pf-host (JUCE 9.0.7, `engine/`):** hosts the official TONE3000 plug-in (VST3 0.0.12, MIT, installed from tone3000.com) in the ASIO callback; its factory presets are VST3 programs, its editor opens in our window.
  Focusrite USB ASIO, driver-reported round trip (ASIOGetLatencies, not a cable): 16 frames 4.9 ms (45 xruns/8 s), 32 frames 5.5 ms (23 xruns/8 s), **64 frames 7.9 ms, 0 xruns in 30 s with the editor open**, 128 frames 14.5 ms (Focusrite adds ~5 buffers of safety).
  Plug-in cost at 64 frames 0.07–0.12 ms average per 1.33 ms block, max ~1.3 ms (that peak is why 32 and 16 drop out).
  WASAPI shared and IAudioClient3 on the Focusrite: 480-frame periods, 20 ms reported, so Windows needs ASIO.
- **Feed to the call:** pf-host writes the processed stereo as 16-bit 48 kHz PCM on stdout in 10 ms chunks; `electron-feed.js` sends them like main.js sends loopback-capture chunks into the unchanged `renderer/app-audio.js` worklet: 984 chunks in 9.8 s, arrival p99 13 ms (inside its 20 ms target), worklet output = the plug-in's level.
  A MessagePort from a utilityProcess to a page costs 0.22 ms p50 / 0.37 ms p99 (`ipc-bench.js`).
- **Safety in all runs:** interface outputs were written as exact zeros (`OUT_GAIN = 0`), Electron muted. No real round trip was measured: no inaudible loop exists here (the Voicemeeter strips route to real outputs). Verify with a cable (out → in, monitors down) and a free tool like RTL Utility.

## 2026-12-13: native guitar engine, phase 1 (branch `native-engine`)
- **pf-host became a long-running helper** (JSON lines on stdin/stderr, PCM on stdout; CLAUDE.md "Native guitar engine"). `electron-feed.js` is gone: main.js does its job now, into the same `app-audio.js` worklet.
- **Focusrite USB ASIO, TONE3000 plug-in loaded (default state), outputs exact zeros (monitor off), tone as input:** 64 frames 7.9 ms reported round trip, 0 dropouts over 5 s, plug-in 0.007 ms average per block; 128 frames 14.5 ms. Same figures as the spike. Driver-reported (ASIOGetLatencies), not a cable measurement.
- **Null device** (tests): ~750 callbacks/s at 64 frames, 0 feed drops; through Electron the strip's tone reaches the friend (energy +0.24 in 1.5 s at +18 dB) and comes back ~2.5 s after pf-host is killed, the call still connected.
- **Editor at 150% (5120×2160):** the window (1560×978 physical) fits the plug-in's drawing with no clipping, with or without overriding `getDesktopScaleFactor`, so no scale code was added. The spike's "drew larger than its window" wasn't reproduced; if it comes back, note the display setup.
- Not tried: a real listen (the owner's first try), a cable round trip, a hot-unplugged interface, the packaged app's `resources/pf-host.exe`.

## 2026-12-13: the owner's first native try, and the Guitar strip made obvious (branch `native-engine`)
- **What they saw:** the Guitar strip on In-app with the WDM "Analogue 1 + 2 (Focusrite USB Audio)", the strip's Mute lit (friends heard nothing), a tone from the web picker, "≈ 81 ms late: laggy" and the "too late" tip. They didn't know how to send their sound, hear themselves, or why TONE3000 didn't look like the plug-in.
- **Why it was muted** (their dev profile's saved `localStorage.inputs`, in order): Add guitar put the new strip on the first unused mic, the Logitech BRIO webcam, and defaulted it to the first ASIO driver, "ASIO Stadium", not the Focusrite.
  Its Mute then went on with nothing else changed (most likely a click on the lamp: the webcam's room sound through an amp is noise; no code path sets it), and stayed on when the interface became the Focusrite and the engine In-app.
  The cause was that a Mute survives device and engine changes, and the strip only showed it on a small lamp.
  Fixed: a strip made Guitar or Native is unmuted, the driver follows the Windows device name (`asioFor`), and a muted guitar's row says so.
- **Engine default:** the saved data couldn't tell "picked In-app" from "never picked" (In-app deleted `engine`), so old strips stay In-app with a Switch to Native line; from now `app` and `auto` are saved.
- Screenshots of both rows at 100% and 150% (null device, muted copy) were looked at; not tried with the real interface or plug-in window.

## 2026-12-13: native guitar engine on macOS (branch `mac-native`, `.github/workflows/native-mac.yml`)
- **Linux was started and dropped** (owner's call): the friend uses a Mac. Linux keeps no native engine (no JACK/ALSA, no Linux plug-in paths); guitar there is like the web app.
- **Build:** `juce_add_gui_app` can't make a plain executable on macOS (JUCE copies PkgInfo into `$<TARGET_BUNDLE_CONTENT_DIR>`, an error once `MACOSX_BUNDLE` is off), so macOS uses `juce_add_console_app`: still a JUCEApplication with windows.
  Universal arm64 + x86_64, `minos 12.0` (lipo/otool in CI).
  App::open shadowed POSIX `open` for /dev/null (`::open`): pf-host had never been compiled off Windows.
- **macOS runner, real plug-ins** (TONE3000 0.0.12 universal .pkg from its GitHub release, ChowDSP BYOD 1.3.0, Dragonfly Reverb 3.2.10, all from their releases): pf-host loads TONE3000's VST3 and its AU (`TONE3000.component`), BYOD and Dragonfly Hall: each with a state round trip, PCM flowing through it and its editor opening.
  Screenshot: TONE3000's editor in front with traffic lights lit, no Dock icon for pf-host (accessory), Finder keeps the menu bar.
- **Packaging:** electron-builder's ad-hoc signing signs `Contents/Resources/pf-host` itself (`Signature=adhoc`, `Identifier=pf-host-<hash>`), and `codesign --verify --deep --strict` passes on both apps. The dmgs are the run's `mac-dmgs` artifact.
- **Desktop e2e on the runner** (`PF_NATIVE_NULL`): every native check passes (the null device into the mix and to the friend, Hear yourself, state saved, pf-host killed and restarted, Voice closes it).
  Not native: "voice connects fast" (3.1 s on the runner) and "screen share arrives" (5 fps) fail there, and the run then waits forever on macOS's camera prompt (`askForMediaAccess('camera')`; nobody clicks it on a runner), so CI cuts it at 4 min.
- **Windows after the change:** `npm test` (real TONE3000 load) and `npm run e2e` pass, all native checks included.
- **After merging the rack (#55):** the rack, `--scan` (VST3 only on macOS, no AU effects), editors and the backing track build unchanged for macOS;
  on the runner the scan finds BYOD and Dragonfly, the rack test (add, move, bypass, state, remove) and both editors pass, and the e2e's native guitar, rack and backing-track checks all pass (its "noise gate at the top: silence arrives" failed there once, energy 0.034, not native), as do Windows `npm test` and `npm run e2e` (58 checks, rack and backing track included).
- **Microphone (not tried on a real Mac):** pf-host is spawned by the app, so macOS should treat Ping Floyd as the responsible process: the app's `NSMicrophoneUsageDescription` and the access main.js asks for at launch cover it.
  If CoreAudio input reads silence on a real Mac, check *Privacy & Security → Microphone* for Ping Floyd first.
  Not tried either: a real interface or Quad Cortex, its rates (pf-host refuses anything but 48 kHz), the editor's keyboard input by hand, Intel Macs.

## 2026-12-13: first real-Mac session (Apple Silicon, macOS 27.2; "On a Mac" checklist, no interface plugged in)
- **Setup:** `brew install cmake ninja`, `npm install`, `npm run native:build`: universal pf-host (`x86_64 arm64`) in 85 s cold.
- **Automated:** `npm test` 36 pass, 1 skip (editors); with `PF_EDITOR_TEST=1` the editor test passes too (TONE3000 and an effect). `PF_NATIVE_NULL=1 npm run e2e`: all 58 checks pass, including camera (no `CI`; access was already granted), voice connects in 436 ms, switching channels 113 ms, screen share 1920×1080 @ 20 fps (fake capture).
- **Real plug-ins on this Mac:** `--scan` lists the installed VST3s (Neural DSP, IK TONEX, Fractal Cab-Lab, Sonnox…). ML Drums prints a bare path to stdout during the scan; `scanOnce` skips non-JSON lines, so the scan is unaffected. The e2e's rack checks used Cab-Lab 4.
- **Release 0.2.33 dmg (arm64):** `Signature=adhoc`, `codesign --verify --deep --strict` passes, `Contents/Resources/pf-host` is universal and verifies, `NSMicrophoneUsageDescription` present.
- **Update (checklist step 8):** the 0.2.32 app (run from a copy, muted, its own `--user-data-dir`) shows **Download Ping Floyd 0.2.33**; the URL main.js builds (`/update/PingFloyd-0.2.33-mac-arm64.dmg`, and `-x64`) redirects to the release asset (200). The button wasn't clicked (it opens the browser).
- **CPU (null device, 64 frames):** pf-host alone 2.9%. With TONE3000 loaded (no model) 22%: its own 16 "TONE3000 DSP Worker" threads at realtime priority, ~1% each, wake every block; our process time is 0.02 ms avg / 0.3 ms max per 1.33 ms block. A 128-frame buffer should halve the wakeups; nothing to change on our side.
- **Quad Cortex over USB (checklist step 7), no playing:** CoreAudio lists "Quad Cortex" (8 in, 8 out, 48 kHz) with its own channel names: Dry Input 1/2, Wet Signal L/R, From Grid 5–8; outputs XLR Output 1/L, 2/R, TRS Output 3/L, 4/R, To Grid 5–8.
  Round trip 3.8 ms at 64 frames, 6.5 ms at 128; 0 dropouts over 3 minutes; Hear yourself off kept every output at exact zeros.
  Noise floors: Wet L/R ≈ -83 dBFS, Dry 1/2 ≈ -87 dBFS (different per pair, so routing reaches the real channels).
- **Mic permission through the app (step 2):** the 0.2.33 app (a copy, `--disable-audio-output` instead of `--mute-audio`, which would force the null device) gets `micAccess` true, lists the QC, opens it, loads TONE3000 and routes Wet L/R; pf-host's `inPeak` (now `levels` `in` per strip) is -83.5 dBFS (the QC's noise, not the exact zeros a denied mic gives), 100 PCM chunks/s reach the page.
  The PCM itself is all zeros: the noise after the amp (≈ -106 dBFS) is below 16-bit's last bit.
  A guitar signal by ear is still to do.
- **With the owner playing (the 0.2.33 app, normal launch):** "Friends hear" didn't move: the master Mute was on (the outgoing track disabled; the meter taps that track, so it reads silence).
  The guitar itself reached the page at ≈ -14 dBFS peaks.
  Off, it worked.
  Then the owner went through the remaining steps (TONE3000, effects, backing track, a friend hearing it, installing) and reported "it works"; no numbers were taken.
- **Debugging a running packaged app without a restart:** `kill -USR1 <main pid>` opens Node's inspector on localhost:9229 (the fuse is on in our builds); from there `webContents.executeJavaScript` reads the page (`rtc`). Close it after with `require('inspector').close()`.
- **Not done (needs the owner):** a muted copy only lists the null device (`NATIVE_TEST`), so the real devices need an unmuted copy (above). Still to do with the owner playing: steps 3–6 by ear (Hear yourself, TONE3000's window and sign-in, effects, a friend hearing it). CoreAudio lists MacBook Pro Microphone/Speakers, VB-Cable and an Aggregate Device here.

## 2026-12-14: Mac test plan (Apple Silicon, macOS 27.2; `.claude/notes/mac-findings.md` has the whole report)
- **Automated:** `npm test` 129 pass, 1 skip; server 41; `PF_NATIVE_NULL=1 npm run e2e` 146/146 on main, then one check failed every run after #144 (seamless reconnect): closing the mixer's own window and reopening it at once reused the still-closing window (`window.open` by name), whose `pagehide` then closed the mixer.
  Fixed on main (dock() clears the window's name; a late pagehide acts only for the current window): 147/147.
  Web e2e 135/135.
  `npm test` and `npm run e2e` use fixed ports (17777, 7777): two at once in two worktrees fail each other.
- **In-app update (mac-update.js) on a real Mac, the live feed:** 0.2.39 staged 0.2.40 ~9 s after launch; Restart to update relaunched it in ~2 s; a plain ⌘Q swapped without relaunching; no quarantine, signature valid, `.pf-update` gone, mic permission kept. The first install still needs `xattr -cr` or Open Anyway (a browser's dmg is quarantined).
- **Vocal strip's aux (#131) on CoreAudio:** VB-Cable and an Aggregate Device 10 min each, 0 underruns, ratio ±0.02 %. The built-in mic (44.1 kHz) was switched to 48 kHz for every app by JUCE's open and left there; #150 refuses it instead. At 48 kHz it settled after ~5 min (4 underruns in the first minute, then one 64-sample gap per margin shrink).
- **`npm run perf`:** startup 505 ms (Windows ~520); a call 22.7 % CPU (Windows ~15 %); call + mixer open 45.3 % (Windows ~14 %). Meters are capped at 30 fps, so likely the Retina 2× compositing of the mixer window; not looked into.
- **Look and feel (section 2):** 14 findings from a muted copy and the web shots; fixed in #159 (the sidebar scrolls: Mute/Deafen/gear were off screen at 150 %), #160 (the jam bar on one row at 720 px with 3 R arms), #161 (letter icons ≥ 4.6:1 by dark ink on light colours, dialog details, chat kept at the bottom above the riff bar), #164 (the mixer window's minimum 440 outer;
  `fitFaders` measures fractional heights: a 0.28 px overflow showed a scrollbar in every mic well).

## 2026-12-14: fixed audio bitrate (branch `fixed-bitrate`, on `audio-quality`)
- **Owner:** "I don't want bitrate to auto adjust."
  **Method:** two muted copies (Electron 45 / Chromium 142, Windows 11), all media through a UDP proxy in Node on localhost (each page's ICE candidates rewritten to the proxy's port, `--force-webrtc-ip-handling-policy=default_public_interface_only`), which drops, delays (in order) or rate-caps A's packets (serialized at the cap, a 200 ms drop-tail queue).
  A sends 0.3 white noise on its voice sender (Opus's worst case: VBR spends the whole ceiling on it).
  Every 500 ms for 60 s: A's audio `outbound-rtp` bytes (payload) → kbps, `targetBitrate`, the nominated pair's `availableOutgoingBitrate`; B's concealment.
  `npm run latency`'s `LOSS`/`JITTER` can't be used for this: it drops encoded frames before packetization, so no sequence gap, no `fractionLost`, nothing the congestion control sees.
- **Before (VBR, as shipped), 5 s averages:** clean: steady at the ceiling (510; speech 129 at 128).
  5% loss + 30 ms jitter: 510 → 367 over 60 s (one run of two stayed at 510), speech 128 → 106.
  Capped at 300 kbps (510 asked): 456 → 362, B concealed 29%; speech 128 over 150 kbps: 124 → 104, 11%.
  `targetBitrate` read 510 throughout, and the estimate never went under the audio rate plus overhead (545–585 kbps for 510, ~165–175 for 128, even at 30–40% drops): the allocator gives audio its whole `maxBitrate` first, so the bandwidth estimate never cut audio;
  the drift is Opus's VBR, most likely following the loss rate WebRTC reports to the encoder (smoothed, hence the slow slide), and the sound.
  With a 2.5 Mbps video beside it on a 500 kbps cap, the 510 track wandered 390–492.
- **`cbr=1` (shipped):** every run held the rate: 510 or 128 in every 5 s average (±2), clean, lossy, capped, with or without video. Capped, that costs more concealment, since packets queue and drop instead: 300 kbps cap 38% (VBR 29%), 150 kbps cap with 128 16% (VBR 11%).
- **Audio out of transport-cc** (the audio m-lines' `transport-wide-cc` extmap and `transport-cc`/`goog-remb` feedback removed in `mungeOpus`; tried alone and with cbr): with VBR it drifted just the same (510 → 360 at 5% loss), so the drift is the encoder;
  with cbr it added nothing for audio, and a 2.5 Mbps video added after the call started at the 300 kbps initial estimate and took ~25 s to reach 2.5 Mbps (with audio in transport-cc: within 5 s, the audio having raised the estimate already).
  Video BWE otherwise worked (a 1.5 Mbps cap: video ~820 kbps vs ~700).
  Not shipped.
- **Field trials** (`--force-fieldtrials`, desktop only, can't reach the web app): in Electron 45's binary `WebRTC-Audio-Allocation`, `-ABWENoTWCC`, `-PriorityBitrate`, `-OpusBitrateMultipliers`, `-AdaptivePtime` exist; `-SendSideBwe`, `-BitrateAdaptation`, `-NetworkAdaptation` don't. None needed. JS has no `minBitrate`.
- **Latency** (`npm run latency`, 4 calls each, before and after alternated): one-way mean 38.5 ms before (28.9–44.7), 39.5 after (27.3–49.6): no change (difference 1.0 ± 1.8 ms; the spread is per call, as before).
- **Muted (review of #180):** with `cbr=1` a disabled track still sent its full rate (510 kbps muted; VBR sent 2), so `tune` sets the voice and guitar senders' `active` from the track's `enabled` and `applyMicOn` re-tunes every peer.
  After: 0 kbps muted (speech 128 and music 510, 10 s each); on unmute the first packet reached B within ~50 ms of the click (a poll over CDP, so an upper bound), then 513 kbps (510) over the next 2 s, 0 lost, the same `RTCPeerConnection` connected and stable, local SDP unchanged, no `negotiationneeded`.
  The send-side estimate fell to 300 kbps while muted; the audio still came back at its full rate at once.
  Merged with #174 (`rtc.setLocal` munges our own SDP too), so `cbr=1` is in both SDPs.
