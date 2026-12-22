# The Rust rewrite ("Ping Floyd Next"): handoff

**Started:** the owner said go on 2026-12-16 (#869), and the work is on `rewrite`. This file is the original plan. To carry the work on, start with `mac-handoff.md`.

This file is self-contained: an agent on any Windows or Mac computer, with no access to earlier sessions, can follow it. Where it came from: issue #869. That issue holds the research comments ("Plan", "Follow-up: the options ranked on performance alone", "Stack decision") and the owner's notes that follow them ("Decided", "Locked in", "Gate"). Read #869 for the sources behind each claim. Anything marked **unverified** below has no published measurement; we measure or spike it ourselves.

**Read `.claude/notes/rewrite-adr.md` too: the architecture decision record wins wherever it and this file disagree.** What it changed (2026-12-16):
- **Scope:** lift and shift (every row of `parity.md`), plus two changes on purpose: Logic-style channel strips (15 insert slots, any plug-in or VST3/AU amp in any slot, drag to reorder) and a Logic Pro-like jam room.
- **Phones:** keep the web app (Svelte 5 over the WebAssembly core). Native SwiftUI and Compose apps are a separate project with their own ADR after the merge, so the phone spikes are dropped.
- **No NAM inside the app:** TONE3000 (a plug-in) handles amp captures.
- **The audio engine:** runs in the app's own process (no helper process). cpal 0.18+ with its `realtime` feature (MMCSS) is the fallback backend.
- **Corrections, checked in source:**
  - LiveKit's libwebrtc prebuilts cover iOS and Android.
  - GPUI now lives in its own repo (zed-industries/gpui) and implements IME on Windows and Mac.
  - The safe libwebrtc API has no jitter-buffer setter, so the C++ shim stays.
- **The comparison:** `tools/bench` runs both apps' binaries with the same script.

## 1. Why, and what is locked

The goal is an app that feels and sounds as fast as possible, the way Discord's Rust rebuild ("Phoenix": GPUI on desktop, native phone UIs, one shared Rust core) does. **Audio performance is the top criterion**: the friends are guitarists. Effort isn't weighed, because agents do most of the building.

**Locked in on #869:**
- **Core:** one Rust core with the audio, calls, the room protocol, state and sync.
- **UIs:** GPUI on Windows and Mac, SwiftUI on iPhone, Jetpack Compose on Android, and Svelte 5 on the web, over the core compiled to WebAssembly.
- **Audio:** a real-time Rust engine, independent of every UI, on ASIO/WASAPI, CoreAudio and Oboe, feeding WebRTC itself.
- **pf-host:** ported into Rust.
- **Server:** stays TypeScript.

### Per target

| | Windows | Mac | iPhone | Android | Web |
|---|---|---|---|---|---|
| App language | Rust | Rust | Swift UI over the Rust core | Kotlin UI over the Rust core | TypeScript UI over the core in WebAssembly |
| UI toolkit | GPUI | GPUI | SwiftUI | Jetpack Compose | Svelte 5 |
| Binding to the core | direct | direct | UniFFI (Swift) | UniFFI (Kotlin) | wasm-bindgen |
| Audio I/O | ASIO (Steinberg SDK) and WASAPI (exclusive, or IAudioClient3 low-latency shared) via the `windows` crate; MMCSS "Pro Audio" threads | CoreAudio HAL (AUHAL) via `objc2-core-audio`; worker threads join the device's audio workgroup | CoreAudio RemoteIO plus AVAudioSession, 64–128 frame buffers; audio workgroup | Oboe (C++, via `cxx`): LowLatency performance mode, Exclusive sharing, AAudio underneath | AudioWorklet running the same DSP compiled to WebAssembly |
| WebRTC | libwebrtc via LiveKit's `libwebrtc` crate | same | same | same | the browser's own |
| Screen and app share | Windows Graphics Capture; WASAPI process loopback for one app's sound (`wasapi` crate) | ScreenCaptureKit with app audio (`screencapturekit` crate) | later: ReplayKit broadcast extension | later: MediaProjection | getDisplayMedia (computers only) |
| MIDI | `midir` | `midir` | later | later | Web MIDI where the browser has it |
| Packaging and updates | Velopack installer, delta auto-updates | `.app` + DMG, Velopack updates | Xcode archive → TestFlight | Gradle + `cargo-ndk` → signed APK, or Play internal testing | static files served by Cloudflare |
| Signing | as today: no certificate, so SmartScreen warns. A certificate costs money: the owner's call | as today: ad-hoc. Notarizing needs the $99/yr Apple program: the owner's call | needs the Apple program for TestFlight: the owner's call | our own keystore (free); Play's $25 is optional: the owner's call | none |

### Audio: the design that every other choice serves
- **One engine (`pf-audio`) on dedicated real-time threads.** It never runs on a UI thread. The UI sends parameter changes through lock-free queues (`rtrb`) and reads meters from atomics, so a busy or frozen UI can't cause a dropout.
- **Real-time rules:** no allocation, no lock, and no file or network I/O on an audio thread. Every buffer is allocated before the stream starts. `assert_no_alloc` enforces this in tests and debug builds. Rust has no garbage collector.
- **Buffer sizes:** 64, 128 or 256 frames at 48 kHz (1.3, 2.7 or 5.3 ms), chosen by the user, as pf-host does today.
- **Direct platform bindings on Mac and iPhone,** for the low-latency path: cpal has no audio workgroups there. On Windows and Android, cpal 0.18 is now a candidate: its `realtime` feature gives MMCSS threads, and on Android it has used AAudio directly (not Oboe) since 0.16, with the low-latency mode and buffer tuning. Spike (a) and M1 decide cpal or direct bindings there by measurement. cpal stays a fallback for unusual devices either way.
- **WebRTC never opens a device.** libwebrtc runs in its *synthetic* audio device mode. The engine pushes 10 ms frames for each sent track (voice, guitar) through the crate's native audio source (`NativeAudioSource`: each frame exactly 10 ms with `queue_size_ms = 0`, so 64/128-frame callbacks are re-blocked through a FIFO, up to about 10 ms of send-side buffering, as in the browser; the mouth-to-ear gain therefore has to come from the device buffer, skipping the browser's audio path and the jitter buffer), and pulls friends' audio back into its own mix. So the call shares the interface, the buffer size and the clock with the guitar.
- **Echo cancellation:** voice mode runs libwebrtc's AEC3 (the crate wraps its audio processing module), using our output as the reference. Music mode turns it off, since the setup is an interface plus headphones.
- **Opus and jitter buffer:** keep today's SDP munging (every Opus `a=fmtp` line, remote and local: stereo, bitrate, FEC, ptime). Natively we also set receiver playout-delay targets and use libwebrtc field trials, which the web app can't reach. Research so far (#869): the only playout knob reachable from Rust is a per-receiver **minimum** delay, and only in the unsafe `webrtc-sys` layer; no maximum, NetEq tuning or field-trials API was found. So plan on our own small C++ shim (`cxx`) for those calls. The floor: WebRTC frames audio in 10 ms chunks.
- **Resampling and drift:** the engine runs at 48 kHz. A 44.1 kHz device, or an input and output on two clocks, goes through `rubato`'s async resampler, steered by how full the buffer is. Network drift is the jitter buffer's job.
- **Effects and the amp:**
  - Our own DSP crates: gate, EQ, compressor, reverb, RNNoise via `nnnoiseless`, and the MP3 encoder (written fresh, as today's was).
  - NAM amp captures through NeuralAmpModelerCore (C++, MIT, real-time safe; it bundles Eigen, MPL-2.0, which the licence rule allows) via `cxx`, so `.nam` files load on every platform, phones included.
  - VST3 plug-ins (Steinberg's VST 3 SDK, MIT since 3.8) and AU on Mac, hosted in-process for the lowest latency. A per-plug-in "run separately" option can come later. Plug-in editors open in their own OS windows, as today.
- **The web can:** the same DSP in an AudioWorklet (128-frame blocks), takes (#868), and calls through the browser's WebRTC with SDP munging. **The web can't:** choose the device buffer, ASIO or exclusive mode, real-time thread priority, plug-ins, or WebRTC field trials. Hearing yourself through effects stays at browser latency (65–85 ms measured on Windows, see `.claude/notes/mixer.md`), so the web app points players to the interface's direct monitor.

### pf-host is ported, not linked
pf-host (`native/engine/pf-host.cpp`) is built on JUCE 9 under JUCE's AGPL option. Linking it into the new app would put the whole app under AGPL, or need a paid JUCE licence. Porting avoids both. A port is also faster: the engine, the call path and the plug-ins share one process and one callback, with no IPC hop. And it is simpler: one engine on every platform, phones included.

For ASIO, `pf-audio-io` has its own clean-room bindings (#933): Steinberg's SDK is proprietary or GPLv3, so it is never used, committed or read for them.

pf-host's protocol tests and today's latency numbers become the bar the engine must meet.

### The server stays TypeScript
The Worker (`server/worker.ts`, Durable Objects) is not on the audio or UI hot path. Moving it to Rust (workers-rs) would only add risk under the free plan's limits (10 ms CPU per request, a worker size cap). **One protocol definition:** the Rust `pf-proto` crate is the source of truth, `ts-rs` generates the TypeScript types the Worker and the Svelte UI import, and shared JSON fixtures check both sides in CI. The LAN/Tailscale room host (today `desktop/host.ts`) moves into Rust as `pf-relay` and keeps passing the parity tests that `server/parity.test.js` runs today.

### The web: Svelte 5 over the WebAssembly core
Svelte compiles to small JavaScript with no virtual DOM. It reuses the Svelte work from the refactor (S5–S8), and DOM UIs behave best in phone browsers (keyboard, scrolling, accessibility). The core's `pf-proto`, `pf-core` and jam model compile to WebAssembly (`pf-wasm`). WebRTC and audio use browser APIs. Leptos (Rust, MIT) is the fallback if zero TypeScript is ever wanted.

## 2. Process
- **Branch:** one long-lived `rewrite` branch, made only after the go. Work lands through PRs into `rewrite`, each reviewed and each with its own CI. Give `rewrite` a ruleset like main's (pull requests required). An admin does that, not an agent. Merge main into `rewrite` regularly, so server and protocol changes flow in.
- **main keeps shipping** the current app (fixes, the continuous web deploys) the whole time. The old folders stay untouched on `rewrite` until the merge.
- **"Ping Floyd Next":**
  - Its own name and app id (`app.pingfloyd.next` on every platform), its own settings folder, link scheme `pingfloyd-next://`, and update channel (Velopack feed on GitHub Releases, tags like `next-v0.1.0`, marked as pre-releases). It installs **beside** the current app, and both can run at once.
  - It joins **the same rooms** over the same protocol, so the apps can call each other during testing.
  - The Next web build is served by a second Worker (for example `ping-floyd-next` on its own subdomain). That Worker binds the existing Room and Accounts Durable Objects from the main Worker by script name, so rooms are shared. Check that this binding works on the free plan before relying on it.
- **Order:** desktop parity first (Windows and Mac), then the web. Then the measured comparison (section 6) decides the merge. Then comes live testing with friends, both apps installed. Then the merge: one PR from `rewrite` into main and one release. The last Electron release points users to the new app, the server is unchanged, and settings come across through account sync. **Phones come after the merge;** the owner picks which goes first.
- **Carry these rules over** (each is in `.claude/CLAUDE.md` or its notes file):
  - Test copies run muted: Next needs a mute switch, the equivalent of `--mute-audio`.
  - The relay never crashes on bad input, and hosting needs a password.
  - Untrusted text (chat, names) is never rendered as markup.
  - No third-party code whose licence claims the app: GPL, LGPL and AGPL code is never copied, ported or read for the app's own code. Permissive production dependencies only.
  - The lower member id starts a call.
  - Screen share keeps resolution.
  - macOS usage strings for the mic, camera and audio capture.
  - Account secrets are encrypted on the device.
  - No path filter on required CI checks.
  - Feature PRs add a `changes/` fragment, never CHANGELOG.md edits.

## 3. Setup from zero

The same Rust toolchain on both systems: install **rustup** from https://rustup.rs, then use stable Rust. iPhone builds need a Mac; everything else builds on either system. Node 22.18+ is still needed for the web UI, the server and today's app.

### Windows
1. **Visual Studio 2022 Build Tools** with *Desktop development with C++* (MSVC, Windows SDK). **CMake** and **Ninja**. These are the same tools pf-host needs today.
2. **LLVM** (`winget install LLVM.LLVM`), with `LIBCLANG_PATH` pointing at its `bin`. bindgen-based crates need it.
3. **Rust targets:** `rustup target add wasm32-unknown-unknown aarch64-linux-android x86_64-linux-android`.
4. **ASIO:** nothing to install. `pf-audio-io` has its own clean-room bindings (#933); never download, commit or read Steinberg's ASIO SDK for them.
5. **Android:** Android Studio (it brings a JDK), then the SDK and a current NDK from its SDK Manager. Set `ANDROID_HOME` and `ANDROID_NDK_HOME`, then `cargo install cargo-ndk`.
6. **Web:** install `wasm-bindgen-cli` at the same version as the `wasm-bindgen` crate in `Cargo.lock`, plus binaryen's `wasm-opt` for size.
7. **Packaging:** Velopack's `vpk` CLI (see Velopack's docs for the current install command).

### Mac
1. **Xcode** from the App Store, then `xcode-select --install` and `sudo xcodebuild -license accept`. Also `brew install cmake ninja`.
2. **Rust targets:** `rustup target add aarch64-apple-darwin x86_64-apple-darwin aarch64-apple-ios aarch64-apple-ios-sim wasm32-unknown-unknown aarch64-linux-android x86_64-linux-android`.
3. **Android, web and packaging:** as on Windows (steps 5–7). With Homebrew's rustup, `cargo install` puts `wasm-bindgen` in `~/.cargo/bin`, which isn't on PATH: add it, or set `WASM_BINDGEN` to it.
4. **On a phone:** in Xcode, sign with a Personal Team for free 7-day installs; TestFlight needs the Apple program. On Android, turn on Developer options and then USB debugging.

### Build and run each target
- **Desktop:** `cargo run -p pf-desktop` (Windows or Mac). For an installer, run `apps/desktop/packaging/win/build.sh 0.0.1` (Git Bash) or `apps/desktop/packaging/mac/build.sh 0.0.1`; with `PF_NEXT_SERVER=wss://next.shittydev.com` before it, the app opens on the test site. Each script's header says what it needs.
- **iPhone (Mac only):** build `pf-ffi` for `aarch64-apple-ios` and `aarch64-apple-ios-sim`. Combine them into an xcframework (`xcodebuild -create-xcframework`), generate the Swift bindings with UniFFI's bindgen, open `apps/ios` in Xcode and run on the phone.
- **Android:** `cargo ndk -t arm64-v8a -t x86_64 -o apps/android/app/src/main/jniLibs build --release -p pf-ffi`, then generate the Kotlin bindings with UniFFI. Then, in `apps/android`, run `./gradlew installDebug` with the phone plugged in.
- **Web:** build `pf-wasm` for `wasm32-unknown-unknown` and run `wasm-bindgen --target web` into `apps/web`. Then start the room server (`cd server && npx wrangler dev`) and `npm run dev` in `apps/web`.
- **Server:** unchanged: `cd server && npx wrangler dev`, and its tests with `npm test` there.

## 4. Repo layout on `rewrite`, and CI

```
Cargo.toml          workspace (the old app's files stay beside it until the merge)
crates/
  pf-proto      room protocol types; ts-rs exports them for server/ and apps/web
  pf-core       session, resume, ghosts, reconnect, store, view models, jam model, settings (SQLite)
  pf-audio      real-time engine: graph, strips, Listen, meters, recorder, player, click
  pf-audio-io   device backends: CoreAudio (Mac, iPhone), WASAPI + ASIO, Oboe, worklet glue
  pf-dsp        gate, EQ, compressor, reverb, RNNoise, NAM (NeuralAmpModelerCore via cxx), MP3
  pf-plugins    VST3 + AU hosting (desktop)
  pf-rtc        libwebrtc: peers, SDP munge, tracks, the synthetic audio device bridge, AEC3
  pf-capture    ScreenCaptureKit, Windows Graphics Capture, WASAPI process loopback, MIDI (midir)
  pf-relay      the LAN/Tailscale room host
  pf-ffi        UniFFI exports (Swift, Kotlin)
  pf-wasm       wasm-bindgen exports (web)
apps/
  desktop/      GPUI app, crate pf-desktop (Windows, Mac)
  ios/          Xcode project, SwiftUI
  android/      Gradle project, Compose
  web/          Svelte 5 + Vite
tools/bench/    the comparison harness (section 6)
server/         the Worker: TypeScript, unchanged; imports the generated types
```

The core owns the **view models** (lists, labels, enabled states, errors), so each UI is a thin renderer. Audio and video never cross into a UI: audio stays on the engine's threads, and video goes straight to native surfaces.

**CI (a workflow on `rewrite`, running on every PR into it; no path filters on required checks):**
- **Rust:** fmt, clippy and tests on Ubuntu, including offline-render audio tests, the real-time allocation checks, and the proto ↔ TypeScript fixtures run against `wrangler dev`.
- **Windows:** an MSVC build plus a Velopack package. **Mac:** a universal build (arm64 + x86_64) plus a DMG.
- **iPhone:** the Rust static library to an xcframework, then `xcodebuild`, unsigned on PRs. **Android:** `cargo-ndk` (arm64-v8a, x86_64), then Gradle.
- **Web:** a wasm32 build, Vite, and a headless-Chrome web e2e in the style of `scripts/web-e2e.js`.
- **Build time:** cache Rust builds and use prebuilt libwebrtc. Whether LiveKit's prebuilt libwebrtc covers iOS and Android is **unverified**; if it doesn't, build it once per version and cache it.
- **Releases from `rewrite`:** pre-release Next builds on GitHub Releases. main's release workflow is untouched.

## 5. Milestones (in order)

Each milestone lists what proves it's done, and what can run in parallel across agents. Every PR into `rewrite` keeps CI green on all five targets.

0. **Settle the unknowns (spikes; all parallel):**
   - (a) LiveKit's `libwebrtc` crate making a plain peer-to-peer call (no LiveKit server) with a Chromium peer, both ways, with the synthetic audio device; AEC3 with `NativeAudioSource` capture; the cost of re-blocking 64/128-frame callbacks into 10 ms frames; and cpal 0.18 (`realtime`) vs direct WASAPI on Windows;
   - (b) the same crate building and running on iPhone and Android;
   - (c) GPUI text input with IME (Japanese, emoji picker), accessibility (VoiceOver and Narrator reach the controls), and many small windows;
   - (d) UniFFI round trips from Swift and Kotlin;
   - (e) a throwaway second Worker on the free account binding the main Worker's Durable Objects with `script_name` (needed for the Next web build's own Worker).

   **Done when** each spike has a written result on #869. Any spike that fails switches to its fallback (section 7) before M1.
1. **Baseline:** run the whole comparison (section 6) on today's app and post the numbers. *Parallel with M2.*
2. **Skeleton:** the workspace, CI building a "hello" app for all 5 targets with libwebrtc linked, `pf-proto` with ts-rs, and Next's name, ids, settings folder and update channel. **Done when** all five CI jobs pass and Next installs beside the current app on Windows and Mac.
3. **Core session** (`pf-proto`, `pf-core`): join, welcome, chat, channels, DMs, presence, voice state, resume and ghosts, lite join, and the lockout responses. **Done when** a headless Rust client passes ports of the room tests against `wrangler dev`, and sits in a room with today's app, each seeing the other's messages. *Parallel with M4.*
4. **Audio engine on desktop:** ASIO, WASAPI and CoreAudio backends, real-time threads, strips, Listen, meters, recorder. **Done when** the monitor round trip at 64, 128 and 256 frames is at least as good as pf-host's on the same interface (Windows ASIO, Mac CoreAudio), there are 0 dropouts at 128 in the UI stress test, and the allocation checks are clean.
5. **Calls** (`pf-rtc`): voice and guitar tracks (labelled as today), SDP munge, lower id offers, the watchdog, AEC3 in voice mode, quality settings. **Done when** Next and today's app call each other both ways, and mouth-to-ear is at least as good as today's (`npm run latency` method).
6. **GPUI desktop UI:** rooms, chat, DMs, voice channels and call screen, people, profiles, settings, keybinds, quick switcher, notifications, tray. **Done when** every item in the matching notes files (section 8) works, and input-to-paint meets section 6. *Parallel by screen once the view-model API from M3 is stable.*
7. **Mixer, effects, NAM and plug-ins:** scenes and presets compatible with today's saved ones, TONE3000's VST3 loading, and NAM files. **Done when** CPU per strip is no worse than pf-host's and there are 0 dropouts at 128 with 4 strips. *Parallel with M8.*
8. **Share and camera:** screen, window and single-app share with sound, camera, resolution and framerate options, pop-out windows. **Done when** it matches `.claude/notes/voice-call.md`.
9. **Jam room:** timeline, tracks, takes, punch, loop, comps, editing, bounce, export (MP3, stems), Drive, together and scheduled jams, all on today's song format. **Done when** it matches `.claude/notes/jam.md`, and a song made in either app opens in the other.
10. **Everything else for parity:** soundboard, ~~Clip that~~ (cut by the owner, 2026-12-17; #869), riffs, emoji, admin tools, accounts and sync, the LAN host (`pf-relay`), global hotkeys and push-to-talk, the MIDI pedal, the overlay, the updater. **Done when** the parity checklist (section 8) is complete for desktop. *Items run in parallel.*
11. **Web:** Svelte 5 over `pf-wasm`. **Done when** it matches today's web app (`.claude/notes/web.md`) and passes the ported web e2e.
12. **Comparison run, then the owner's merge decision, then live testing, then the merge.**
13. **Phones (after the merge):** the owner picks the first platform, and the other follows on the same core. #868's takes are built natively, through the interface.

## 6. The comparison (both apps, same machines, same method)

Use the owner's Mac, a Windows PC with an audio interface, and after the merge an iPhone and an Android phone (compared against today's web app in the phone browser). Run each test 20 times and report the median and the 95th percentile. The harness lives in `tools/bench/`; today's app is measured by `npm run bench` (`scripts/bench.js`, which `tools/bench` calls), with its existing scripts where they exist (`scripts/latency.js`, `scripts/monitor-latency.js`).

| Metric | How | Pass |
|---|---|---|
| Cold start | reboot, or flush the file cache (`purge` on Mac); launch to the room view's first interactive frame, logged by each app. Phones: `am start -W` or Macrobenchmark; XCTest's launch metric | ≤ ⅓ of today, under 1 s |
| Warm start | relaunch at once, same method | ≤ ⅓ of today |
| Memory, idle and in a call (4 people, 1 screen share) | private memory of the whole process tree (Windows Get-Process, Mac `footprint`). Phones: `dumpsys meminfo`, the Xcode memory gauge | ≤ ½ of today |
| CPU in a call (10 min) | average and p95 CPU of the process tree. Phones: the platform profilers | ≤ 60% of today |
| Input-to-paint | timestamp a synthetic key or click until the presented frame (Chrome tracing's event latency for today's app, GPUI's frame callback for Next); spot-check with a 240 fps camera | p50 ≤ 16 ms, p95 ≤ 33 ms, and better than today |
| Frame times scrolling chat (5,000 messages, a fling) | Chrome tracing vs GPUI's frame log. Phones: `gfxinfo framestats`, Instruments hitches | no frame over 16.7 ms at p99 |
| Round-trip latency at 64 / 128 / 256 frames | a loopback cable from the interface's output to its input; play an impulse and measure the delay (today: `npm run monitor-latency` on a Low latency strip) | equal to pf-host or better at every size |
| Dropouts under UI stress | engine at 64 frames, 4 strips with NAM and reverb, while a script scrolls chat, opens and closes the mixer and resizes windows for 10 min; count callback overruns plus OS glitch reports | 0 at 128; ≤ 1 per 10 min at 64 |
| CPU per strip with effects | offline: 60 s through gate+EQ+compressor, NAM (standard size) and reverb; % of real time on one thread at 48 kHz | ≤ pf-host |
| Mouth-to-ear in a call | `npm run latency` (voice and music mode) for today's app, the same harness ported for Next; spot-check with hardware (one recorder takes a click into A's interface and B's output) | median ≥ 10 ms lower, no more jitter |
| Install size | installer bytes and installed bytes per OS | ≤ ⅓ of today |
| Battery (phones) | a 30-min call, screen on and screen off; Battery Historian or batterystats, the Xcode Energy Organizer | ≥ 25% less drain than today's web app |

### Today's baseline: `npm run bench`

`scripts/bench.js` measures today's app on the rows it can reach without hardware: cold and warm start, joining and the call connecting (timed by the app's own `--bench-log <file>` lines, `first interactive frame unix_ms=<n>`, `joined unix_ms=<n>` and `in-call unix_ms=<n>`, as Next writes them), private memory and CPU idle and in a two-copy voice call (10 min), input-to-paint and frame times over a 5,000-message chat, install size, mouth-to-ear (`npm run latency`) and the reported Listen latency (`npm run monitor-latency`, outputs only). Every copy is muted with fake devices. It writes `bench/results/<os>-<date>.json` (machine, OS, commit); commit that file in a PR. Details: `.claude/notes/tests.md`. Not covered yet: 4 people with a screen share (it runs two copies, voice only), the cable round trip, dropouts and CPU per strip (they need the interface and pf-host's own counters).

On a **Mac** (Xcode command line tools, CMake, Ninja), from the checkout:

```sh
npm ci && npm run native:build
CSC_IDENTITY_AUTO_DISCOVERY=false npm run dist -- --mac dmg --arm64 --publish never   # the installer, for the install size
sudo purge && npm run bench   # purge empties the file cache: the first launch is the cold start
```

On **Windows** (PowerShell, VS 2022 Build Tools, CMake, Ninja), right after a reboot (the first launch is the cold start), nothing else running:

```powershell
git pull; npm ci; npm run native:build; npm run dist
npm run bench   # ~15 min; bench\results\windows-<date>.json
```

A shorter try sets `CALL_SECS=60` (`$env:CALL_SECS=60` in PowerShell). The Mac's first baseline is in `bench/results/`.

**Merge rule:** Next wins or ties on every row, clearly wins start, memory and input latency, and has **no audio regression**. The owner decides.

## 7. Risks and fallbacks

| Risk | Fallback |
|---|---|
| GPUI is pre-1.0: API churn; accessibility and IME **unverified** (spike 0c) | pin a revision (Zed and Discord run forks); else iced (MIT) or Slint (its royalty-free licence costs nothing) |
| LiveKit's `libwebrtc` without a LiveKit server, or missing jitter-buffer and field-trial knobs (spike 0a) | it wraps the standard PeerConnection API; add missing calls in our own `cxx` shim over libwebrtc |
| libwebrtc on iPhone and Android (spike 0b) | LiveKit's prebuilt binaries if they cover our targets, else build and cache them per version |
| A real-time bug (an allocation or a lock slips onto an audio thread) | `assert_no_alloc` in CI tests, and the UI stress dropout test as a required check |
| Oboe and AAudio behave differently by phone maker | Oboe's built-in workarounds, per-device buffer presets, testing on the friends' actual phones |
| NAM too heavy on phones | smaller NAM model sizes on phones; an amp-plus-cabinet IR chain as a last resort |
| VST3 editors inside GPUI | open editors as their own OS windows (as today) |
| UniFFI overhead on hot UI paths (no published benchmark) | send coarse view-model diffs, not per-item calls; a hand-written C API for the hot path |
| The second Worker can't bind the main Worker's Durable Objects on the free plan | serve the Next web build from a path on the main Worker instead (a main PR) |

## 8. The parity checklist: where every current feature is written down

Before claiming parity, build the checklist from these sources. Every behaviour they describe either works in Next or is consciously dropped by the owner.
- `.claude/CLAUDE.md`: what the owner wants and the key rules.
- `.claude/notes/architecture.md`: every file and what it does (a map of features).
- `.claude/notes/voice-call.md`: calls, voice, audio quality, share sound, screen share, camera, Clip that, voice channels, ringing.
- `.claude/notes/mixer.md`: the mixer, strips, Listen, noise suppression, scenes, devices.
- `.claude/notes/native.md`: pf-host, the guitar track, TONE3000, effects, WASAPI and ASIO.
- `.claude/notes/jam.md`: the jam room, songs, takes, editing, together and scheduled jams, Drive, export.
- `.claude/notes/chat.md`: chat, files, riffs, emoji, people, status, profiles, admins, rooms, notifications, soundboard, password lockouts.
- `.claude/notes/accounts.md` and `.claude/notes/data.md`: accounts, synced settings, storage keys, Durable Object tables, what is encrypted.
- `.claude/notes/web.md`: the web app on phones, reconnect and resume, keybinds, zoom.
- `.claude/notes/release.md`: updates, deploys, builds, signing, Info.plist strings.
- `.claude/notes/tests.md`, `scripts/e2e.js` and `scripts/web-e2e.js`: what the e2e suites check. Port every check to Next.
- `.claude/notes/status.md`: what is verified on which platform. `.claude/notes/backlog.md`: ideas not started (not parity).
- Open issues on GitHub (`gh issue list -R YOLO-Music/ping-floyd`): features in flight on main while the rewrite runs. Issues labelled `on-hold` stay off limits.
