# Ping Floyd Next: architecture decision record

**Status:** accepted, being built on `rewrite` since the owner's go on 2026-12-16 (#869).

**What this file is:** how to build the rewrite, written so any agent on any Windows or Mac computer can pick up a task and build it the same way as every other agent. It sits beside three other files:
- [rewrite.md](rewrite.md): what and why. The stack, the per-target table, the setup from zero, milestones M0–M13, and the comparison in its section 6.
- [parity.md](parity.md): every user-visible feature, one checkbox each. Next is done when every row is ticked or struck by the owner.
- the protocol notes (protocol.md, PR #874): every message the two room servers speak.

Where this file and rewrite.md disagree, this file wins, because it is newer and folds in the research on #869. A decision changes only by a PR that edits its ADR here (status, date, why), never silently in code.

Each decision below has the same parts. **Decision**: what we do. **Why**. **Alternatives** we rejected. **Consequences**: what it costs or forces. **Check**: how CI or a person proves it holds.

---

## Part 1: Scope

### ADR-001: Lift and shift, plus two changes on purpose
**Decision.** Next does exactly what today's app does, for every row in parity.md, on Windows and Mac (desktop) and in the browser (web). It speaks the same protocol, uses the same server, keeps the same data, and has the same screens and flows. Two things change on purpose, from day one:
1. **Logic-style channel strips** (ADR-030): any plug-in in any insert slot, drag to reorder, any VST3 or AU amp.
2. **A Logic Pro-like jam room** (ADR-031): same pane positions, same pop-ups, same key commands where the action exists.

Nothing else is added. Today's UI layout and theme carry over everywhere else.

**Why.** The owner switches to Next as soon as it's written and liked ("maybe even tomorrow"). It must be a drop-in for the friends, faster, with nothing missing.

**Alternatives.** A redesign alongside the rewrite: rejected, because two changes at once make the comparison meaningless and parity unprovable.

**Owner's changes to the scope (2026-12-21).** This is an app for a few friends, so effort goes to what they'd notice: features, sound, lost work, privacy and crashes.
- **Added:** #1346 in the jam room (inserts on the track header, dragging a track out, a stereo mixdown).
- **Cut:** spell check (#1152), and screen-reader work beyond basic names and roles on controls: no new spoken announcements, tests or polish. What works stays. Keyboard use stays in full.

**Consequences.** Any other idea beyond parity goes to the backlog (`backlog.md`), not into Next. When a feature lands on main while the rewrite runs, its parity row lands in the same PR, and Next gets it too.

**Check.** The parity checklist. The merge needs every row ticked or struck.

### ADR-002: Phones keep the web app; native phone apps are not in this rewrite
**Decision.** iPhone and Android keep using the web app, which becomes Svelte 5 over the WebAssembly core (ADR-012). The native SwiftUI and Compose apps from rewrite.md are a separate project with their own ADR after the merge.

**Why.** They would be new scope (ADR-001), and the owner's platforms are desktop first (Windows and Mac equally), web second.

**Consequences.**
- `pf-ffi` (UniFFI) and `apps/ios`, `apps/android` are not created now.
- The core still keeps its API free of desktop-only types (ADR-020), so the phone apps can come later without a refactor.
- CI has three targets: Windows, Mac and web.

---

## Part 2: Branch, binaries and the comparison

### ADR-003: One `rewrite` branch; Next installs beside today's app
**Decision.**
- **The branch.** One long-lived branch, `rewrite`, made from main at the go. Every rewrite PR targets `rewrite` and gets one review. CI runs after each merge, not on the PR (changed 2026-12-17 by the owner: the CI queue was the bottleneck; builders run the checks locally first). An admin (not an agent) gives `rewrite` a ruleset like main's. Main is merged into `rewrite` at least weekly and whenever a protocol or server PR lands.
- **The old app stays.** Its folders (`desktop/`, `renderer/`, `native/`, `scripts/`) stay untouched on `rewrite` until the merge, so both apps build from the same commit.
- **Next is its own app.**
  - **Name and id:** "Ping Floyd Next", app id `app.pingfloyd.next`.
  - **Its own settings folder:** `%APPDATA%\Ping Floyd Next`, or `~/Library/Application Support/Ping Floyd Next`.
  - **Link scheme:** `pingfloyd-next://`.
  - **Updates:** a Velopack feed on GitHub Releases, tags `next-v0.N.M`, marked as pre-releases.
  - **Installed beside today's app:** both run at once and join the same rooms.
- **The web build** of Next is served by a second Worker on its own subdomain, with its own Room and Accounts Durable Objects and its own Discord application (`next-test-site.md`, #1599), so new server work is tried there without touching the live site. Until 2026-12 it bound the main Worker's Accounts with `script_name` (spike M0e).

**Why.** The owner wants real side-by-side comparisons of the two binaries, on the same machine, on the same day, in the same room.

**Alternatives.**
- A separate repo: rejected, because it loses the shared server, the protocol and the history.
- Small PRs straight to main behind flags: rejected, because two apps from one tree on main means two release trains.

**Consequences.**
- **Merge conflicts are confined to `server/`.** Rewrite PRs never edit the old app's folders.
- **Synced data (ADR-040) must stay readable by today's app** until the merge, because both apps share accounts.

**Check.**
- CI on `rewrite` builds both apps.
- A Next install never touches today's settings folder: a test checks for any write outside `Ping Floyd Next`.

### ADR-004: The comparison harness decides the merge
**Decision.** `tools/bench` (a Rust binary in the workspace) runs both binaries on the same machine with the same script. It produces one Markdown table per machine, with the median and p95 of 20 runs for every metric in rewrite.md section 6:
- cold and warm start;
- memory and CPU, idle and in a call;
- input-to-paint, and frame times while scrolling;
- the monitor round trip at 64, 128 and 256 frames;
- dropouts under UI stress, and CPU per effects strip;
- mouth-to-ear;
- install size.

**How it measures the old app:**
- The bench drives it with its existing scripts: `npm run latency`, `npm run monitor-latency`, and Chrome tracing over CDP.
- One tiny PR to main adds a `--bench-log <file>` switch, so the old app writes the same timestamps Next does: first interactive frame, joined, and in-call. It's the only change the rewrite makes to the old app before the merge.

**Merge rule** (the owner decides):
- Next wins or ties every row.
- It clearly wins start time, memory and input latency.
- It has **no audio regression**.
- The table is posted on #869.

**Consequences.**
- **Next has `--bench-log` and `--mute-audio` from the skeleton on.** Test copies run muted, as today.
- **CPU per strip uses the same plug-ins in both apps.** The table's "CPU per effects strip" row runs TONE3000 plus the same free effects in both, so it compares hosts, not plug-ins.

---

## Part 3: The stack

### ADR-010: One Rust core, GPUI on desktop
**Decision.**
- **The core is Rust.** Session, protocol, state, sync, audio, calls and the room host all live in Rust crates.
- **Desktop is GPUI** (Zed's UI framework), pinned to one exact git revision in `Cargo.lock`. It's updated only by a PR that does nothing else.

**Why.** GPUI is GPU-drawn with no DOM, which matches the goal of the fastest start, the lowest memory and the lowest input-to-paint. Discord's Rust desktop rebuild is the reference.

**Where GPUI lives now.** GPUI has its own repo, `zed-industries/gpui`; it's no longer a crate inside the Zed repo. IME composition is implemented on both our platforms (checked in its source, 2026-12-16):
- **Windows:** `WM_IME_COMPOSITION` through `ImmGetCompositionStringW`.
- **Mac:** `setMarkedText:selectedRange:replacementRange:`.
- **Both** feed the `InputHandler` trait's `replace_and_mark_text_in_range`.

Spike M0c still has to show it working, and must also cover screen readers.

**Alternatives.**
- **iced:** MIT, stable releases; we lose the Zed/Discord track record.
- **Slint:** its royalty-free licence costs nothing; it has a declarative UI language.
- **Tauri:** still a webview, so start time and memory gain less.
- **Dioxus:** webview or its own renderer; its native renderer is younger.

iced is the fallback if spike M0c fails.

**M0c result (2026-12-16): GPUI stays.** IME, windows, drag and a 5,000-row list pass on Windows and Mac (#869). Rules it taught:
- **Accessibility is ours to wire** (since 2026-12-21 only basic names and roles, see ADR-001): a slider needs a `SetValue` handler, a list item needs `aria_selected`, and a `uniform_list` without roles exposes nothing to screen readers on either OS (#892).
- **Windows not in front are capped at 30 fps** unless `inactive_frame_interval: None` is set. The mixer pop-out and its meters set it.
- **GPUI crashes when a Mac IME caller passes a NULL `actualRange`.** Patch or report it upstream before shipping.

**Consequences.** Only one shipped app outside Zed is known, and GPUI has no API stability promise (research on #869). So:
- pin the revision;
- keep GPUI code in `apps/desktop` only, and no other crate may depend on `gpui` (ADR-020);
- the core's view models are plain Rust, so a UI swap means rewriting one crate.

**Check.** CI fails if any crate other than `pf-desktop` depends on `gpui` (a `cargo-deny` ban with a wrapper exception).

### ADR-011: The server stays TypeScript; `pf-proto` is the protocol's source of truth
**Decision.**
- **The server doesn't change language.** The Worker and its Durable Objects (`server/`) stay TypeScript.
- **The protocol is defined once, in Rust.** `crates/pf-proto` holds every message as a Rust type, and `ts-rs` generates the TypeScript types into `server/` (a `gen` folder) and `apps/web/src/gen/`, both checked into git.
- **Both sides test against the same files.** Golden JSON fixtures in `crates/pf-proto/fixtures/` are parsed by the Rust tests and by the server's tests.
- **The rules aren't generated.** `shared/rules.ts` (limits, validators) stays the server's. `pf-proto` re-implements the client-side copies, and shared fixtures keep the two equal, as `shared.test.js` does today.

**Why.** The server isn't on the audio or UI hot path, and moving it to workers-rs risks the free plan's 10 ms CPU limit and the Worker size cap.

**Consequences.**
- **Protocol changes land on main first.** A protocol change is a PR to main (server plus protocol.md (#874)), merged into `rewrite`, then implemented in `pf-proto`.
- **Next never sends anything today's app or today's server would reject.**

**Check.**
- CI regenerates the TypeScript types and fails on a diff.
- The fixture suite runs on both sides.
- The headless Rust client passes the room tests against `wrangler dev`.

### ADR-012: Web is Svelte 5 over the core compiled to WebAssembly
**Decision.** `apps/web` is Svelte 5 + Vite. The browser-safe crates (`pf-proto`, `pf-core`'s session, jam model and view models) compile to `wasm32-unknown-unknown` as `pf-wasm` through `wasm-bindgen`. WebRTC, audio and storage use the browser's own APIs, behind the same traits as on desktop (ADR-021).

**Why.** Small output with no virtual DOM. The DOM is best on phones (keyboards, scrolling, accessibility). And today's mixer is already Svelte.

**Consequences.**
- **The core only reaches the platform through traits.** Anything it needs from the OS (time, storage, sockets, audio) is a trait with a native and a web implementation (ADR-021).
- **The web keeps today's limits:** no device buffer choice, no ASIO, no plug-ins, no field trials.

### ADR-013: The audio engine runs in-process, on direct platform backends
**Decision.**
- **One engine in the app's own process.** `pf-audio` runs on real-time threads it owns. There's no pf-host helper process and no IPC hop.
- **Backends** (`pf-audio-io`):
  - Windows: ASIO, plus WASAPI exclusive or IAudioClient3 low-latency shared mode, through the `windows` crate, with the audio threads joining MMCSS "Pro Audio". **ASIO is the low-latency path for interfaces:** spike M0a found that IAudioClient3 on the owner's Focusrite offers only a fixed 480-frame period, so shared-mode WASAPI can't reach 128 frames there;
  - Mac: the CoreAudio HAL (AUHAL) through `objc2-core-audio`, with worker threads joining the device's audio workgroup.
- **The fallback** for devices those don't open is cpal (0.18 or later; master is 0.19) with its `realtime` feature (`audio_thread_priority` is MPL-2.0, allowed by ADR-050). M0a found cpal ignores `BufferSize::Fixed(128)` on WASAPI and missed 2–13 periods per 10 s run, so it stays a fallback only. That feature uses `audio_thread_priority`, which on Windows calls `AvSetMmThreadCharacteristicsW("Audio")` (MMCSS, checked in source 2026-12-16), and it also covers Android and Linux. It does nothing on Mac and never joins audio workgroups, so Mac keeps the direct path.
- **Sample rate and buffers:** the engine runs at 48 kHz, with buffers of 64, 128 or 256 frames (1.3, 2.7 and 5.3 ms) chosen by the user, as today. A 44.1 kHz device or a second clock goes through `rubato`'s async resampler, steered by how full the buffer is.

**Why.** Audio performance is the top criterion. Today's best path, pf-host, is already in-process with the driver; Next keeps that and removes the hop to the call.

**Alternatives.**
- **cpal for everything:** it doesn't join audio workgroups on Mac, and it hides the WASAPI exclusive and IAudioClient3 choices the low-latency path needs. It stays the fallback.
- **Keeping pf-host linked in:** JUCE under the AGPL option would make the whole app AGPL, and a JUCE commercial licence costs money. So pf-host is ported, not linked.

**Consequences.**
- **ASIO SDK licence.** Steinberg's ASIO SDK (proprietary or GPLv3) isn't used: `pf-audio-io` binds the driver's COM interface itself, clean-room, from its ABI facts and public descriptions (#933; sources in `windows/asio/ffi.rs`).
- **The bar to clear.** pf-host's protocol tests and today's latency numbers become the bar the engine must meet.

**Check.** The monitor round trip at 64, 128 and 256 frames is at least as good as pf-host's on the same interface (ADR-004). Next measures it itself (#934): `Request::Measure` sends a −6 dBFS click on an output and finds it on an input, counted in frames on the device's own clock (driver hints play no part; VB-Cable reports 0), and `bench --round-trip --engine <exe> --device <backend>:<id>` prints the table. Only on a loopback cable, never speakers.

### ADR-014: Calls use LiveKit's `libwebrtc` crate, pinned, with two small patches
**Decision.**
- **The crate and its version.** `pf-rtc` uses LiveKit's `libwebrtc` crate for plain peer-to-peer PeerConnections with our own signalling over the room socket. No LiveKit server, and no `livekit` crate. The version is pinned exactly (0.5.x at the time of writing; it went 0.3 → 0.5 in weeks), and each bump is its own PR.
- **The engine feeds the call; WebRTC never opens a device.** It pushes sound into a `NativeAudioSource` per sent track (voice, guitar) in direct mode (`queue_size_ms = 0`), which takes **exactly 10 ms frames** (480 samples at 48 kHz). The engine re-blocks its 64/128/256-frame callbacks through a FIFO. Friends' audio is pulled back into the engine's mix, so the call shares the interface, buffer and clock with the guitar.
- **Echo cancellation runs in the engine, not in WebRTC.** `NativeAudioSource` skips the voice engine's audio processing, so the source's `echo_cancellation` option does nothing (M0a: echo −19.5 dB with it, −19.6 dB without). Voice mode runs AEC3 through the crate's standalone APM, with our output as the reference (M0a: 43 dB ERLE offline, 57 µs per 10 ms in stereo). Music mode turns it off.
- **`capture_frame` never runs in the audio callback.** It takes a mutex and runs the send path (M0a: 8.5 µs mean, up to 430 µs). The callback pushes into a lock-free ring; a call thread pops 10 ms frames and calls `capture_frame`.
- **Opus settings.** Today's SDP munging carries over: every Opus `a=fmtp` line gets stereo, bitrate, FEC and ptime.
- **Two patches, not a shim.** Spike M0a (2026-12-16) found that a separate `cxx` shim can't reach either knob: the factory builds its field trials privately in its constructor, and every libwebrtc handle is `pub(crate)`. So `pf-rtc` uses the crates with two small patches, vendored under `third_party/livekit/` and wired in with `[patch.crates-io]`:
  - `webrtc-sys`: `set_field_trials` (an arbitrary field-trials string), 78 lines;
  - `libwebrtc`: a public `RtpReceiver::set_jitter_buffer_minimum_delay`, 27 lines.

  The patches come from branch `spike/m0a-calls` (`spikes/m0a-calls/patches/v2-*.patch`: thread-safe field trials, and the minimum delay as `Option<Duration>`). **They stay in our repo: we never send code to other projects** (owner, 2026-12-16). Each libwebrtc bump re-applies them. `pf-rtc-shim` is dropped from ADR-020.
- **`zero_playout_delay` does nothing for audio.** It sets `WebRTC-ForcePlayoutDelay`, which only video reads (M0a: a 26.0 ms jitter buffer with and without it). Audio delay is set with the minimum-delay patch and field trials.
- **The static CRT on Windows.** LiveKit's prebuilt is built `/MT`, so the whole workspace links with `+crt-static` (`.cargo/config.toml`), and any C++ we compile uses `/MT`.
- **Prebuilt libwebrtc** comes from LiveKit's releases (for example `webrtc-a6e4448`). They cover Windows, Mac, Android (arm, arm64, x64) and iOS (device arm64, simulator arm64; no x64 simulator), so the later phone apps have binaries too. Each archive we build with is pinned by SHA-256 in our patched `webrtc-sys-build` (#983): a different one fails the build before anything in it is unpacked. The pins are trust on first use (LiveKit's release as of 2026-12-22), and `LK_CUSTOM_WEBRTC` skips them. These builds contain FFmpeg, ADR-050's one named exception.

**Why.** It's the most complete Rust WebRTC that uses Google's real stack (NetEq, AEC3, Opus) and interoperates with Chromium, which is what today's app and the web app run.

**Alternatives.** `webrtc-rs` (a pure Rust port): no NetEq or AEC3 parity with Chromium, so call quality and latency could differ from today's.

**Consequences.**
- **The 10 ms framing is a floor both apps share.** Browser WebRTC frames audio in 10 ms too, so the mouth-to-ear gain has to come from elsewhere: the device buffer, no browser audio path, and jitter-buffer control. Spike M0a measures the re-blocking cost before any target is promised.
- **AEC3 placement is settled** (above). M5 still checks it with real speech, a real mic and speakers: tones and zero-delay noise gave only 5–10 dB in the call loop.
- **Received audio is paced by the synthetic audio device's 10 ms timer, and `NativeAudioStream` allocates per frame.** M5 moves it onto the engine clock with an SPSC sink plus `rubato` drift steering, never on the callback thread.

**Check.** Next and today's app call each other both ways, and mouth-to-ear (`npm run latency` method, ported) is no worse, and the target is ≥ 10 ms better.

### ADR-015: Packaging, updates and signing
**Decision.**
- **Packaging and updates:** Velopack (`vpk`), which also gives delta updates. Windows gets an installer; Mac gets a `.app` in a DMG, universal (arm64 + x86_64).
- **Signing, as today:**
  - **Windows:** unsigned, so SmartScreen warns.
  - **Mac:** ad-hoc signed.

  Buying a certificate or the Apple program is the owner's call.
- **macOS usage strings:** mic, camera, audio capture and local network, as today.

**Check.** CI builds both installers on every PR into `rewrite`.

---

## Part 4: Structure

### ADR-020: The workspace, its crates, and who may depend on whom
```
Cargo.toml              the workspace (beside the old app until the merge)
rust-toolchain.toml     one pinned stable Rust (edition 2024)
deny.toml               licences, bans, sources (ADR-050)
crates/
  pf-proto      protocol types and fixtures; ts-rs export. No I/O.
  pf-core       session (join, resume, ghosts, reconnect), state store, view models,
                jam model, settings (SQLite), sync, the platform traits (ADR-021)
  pf-audio      the real-time engine: graph, strips, insert chains, meters, recorder,
                player, click, clip ring, re-blocking for WebRTC. No OS calls.
  pf-audio-io   device backends: ASIO, WASAPI, CoreAudio, cpal fallback (unsafe allowed)
  pf-dsp        our own DSP: gate, EQ, compressor, reverb, RNNoise (nnnoiseless),
                the MP3 encoder (written fresh), resampling glue. Pure Rust.
  pf-plugins    VST3 and AU hosting: scan, load, process, state, editors (unsafe allowed)
  pf-engine     the audio engine's own process (bin `pf-engine`: device, strips, plug-ins,
                editors) and its client for the app: pipe, shared memory, supervisor
                (#947; unsafe allowed in its `os` module only)
  pf-rtc        calls: peers, SDP munge, tracks, NativeAudioSource bridge, AEC3
  pf-capture    screen and app capture, WASAPI process loopback, ScreenCaptureKit, MIDI
  pf-relay      the LAN/Tailscale room host (today desktop/host.ts)
  pf-wasm       wasm-bindgen exports for the web
apps/
  desktop/      crate pf-desktop: GPUI, the only crate that may use gpui
  web/          Svelte 5 + Vite over pf-wasm
tools/
  bench/        the comparison harness (ADR-004)
server/         TypeScript Worker, unchanged; imports the generated types
```

**Dependency rule.** Arrows point the only way allowed:
- `pf-desktop` → anything below it;
- `pf-wasm` → `pf-core`, `pf-proto`, and `pf-rtc` for its platform-free SDP munge only (Decided, web calls: the browser sends the same SDP as desktop, from one copy of the code);
- `pf-core` → `pf-proto`, `pf-files`, and the traits it defines (Decided, #1007: the jam export mixes and encodes through `pf-files`, which is pure and builds for wasm);
- `pf-rtc` → `pf-audio`, `pf-proto`;
- `pf-audio` → `pf-dsp`, and `pf-plugins` (through a trait);
- `pf-audio-io` → `pf-audio`, `pf-plugins` → nothing of ours;
- `pf-engine` → `pf-audio`, `pf-audio-io`, `pf-plugins` (it's where they meet, in their own process);
- `pf-proto`, `pf-dsp`, `pf-files` → nothing of ours.

No cycles. **`pf-core` never depends on audio-io, plugins, rtc or capture.** It talks to them through traits that `pf-desktop` wires up, so the core compiles to wasm.

**Why.** Each UI is a thin renderer, the core is testable headless, and the real-time code is isolated from everything that allocates.

**Check.** A CI step (`cargo metadata` plus a 20-line script in `tools/`) fails on an edge the rule doesn't allow.

### ADR-021: Platform traits, not `cfg` scattered through the core
**Decision.** The core declares small traits for what it needs from the outside: `Clock`, `Storage`, `Socket`, `Http`, `AudioEngine` (commands in, meters and events out), `Calls`, `Capture`, `Notifier`, `Tray`, `Hotkeys`.
- **Desktop** implements them in `pf-desktop` with the native crates.
- **Web** implements them in `pf-wasm` with browser APIs.
- **Tests** use in-memory fakes (`pf-core/src/testing/`).

`#[cfg(target_os = …)]` is allowed only inside `pf-audio-io`, `pf-plugins`, `pf-capture`, `pf-engine` and `pf-desktop`.

**Why.** It keeps one core for every target and testable without devices. It's also how the phone apps can be added later (ADR-002).

### ADR-022: Inside a crate
- **Module layout.**
  - `lib.rs` only declares modules and re-exports the public API. A module is a file (`session.rs`); it becomes a folder (`session/mod.rs` plus children) only once it passes ~600 lines.
  - Name modules by what they own (`session`, `voice`, `jam::timeline`), never `utils`, `helpers`, `common` or `misc`. A helper lives next to its only caller, or in the module that owns the data it works on.
- **Visibility.** Items are private by default, `pub(crate)` when other modules need them, and `pub` only for the crate's API. Every `pub` item gets a `///` doc line saying what it's for.
- **Naming.** Follow Rust API guidelines: `snake_case` functions and modules, `CamelCase` types, `SCREAMING_SNAKE` constants.
  - Name things the way the product does: a `Strip`, an `Insert`, a `Take`, a `Region`, a `Song`, a `Room`, a `Member`. Same words as parity.md, the notes files and the UI.
  - Conversions are `from_*`, `to_*` and `into_*`. A constructor that can fail is `try_new`.
- **No classes.** Rust has none. Data is structs and enums; behaviour is `impl` blocks; shared behaviour is traits. No inheritance-style trait hierarchies: a trait exists only when there are two implementations (a real one and a fake counts).
- **File size.** Prefer files under ~600 lines and functions under ~60.
- **Comments.** Comment the why the code can't show, in one line, as today's code does. Don't restate the code.

### ADR-023: Types
- **Ids are newtypes:** `MemberId(u32)`, `RoomName(String)`, `StripId`, `SongId`, `TakeId`, `BlobKey`. A raw `u32` or `String` id never crosses a module boundary.
- **Make invalid states unrepresentable.** Use enums with data instead of a struct with optional fields plus a flag. For example:
  - `Voice::Out | Voice::In { channel: VoiceChannel }`, not `in_voice: bool, channel: Option<…>`;
  - an insert slot is `Option<Insert>`, and an insert's bypass state is part of `Insert`.
- **Untrusted input is its own type.** Messages from the socket and from peers parse into `pf-proto` types, whose constructors validate limits (lengths, counts, ranges) once, at the boundary. No code past the parser re-checks them, and none uses unvalidated input. That's today's `Untrusted` rule (PR #458), made a type.
- **Units in names or types.** Use `Db(f32)`, `Frames(u32)` and `Samples(u64)`, or `_ms`, `_db`, `_frames` suffixes. Never a bare `f32` gain whose unit is a guess.
- **Serde.** Every persisted or sent type derives `serde`. Field names follow today's JSON exactly (`#[serde(rename = …)]` where Rust naming differs), so files and messages stay compatible (ADR-040).

### ADR-024: Errors
- **Libraries use `thiserror`.** Each crate has one `Error` enum in `error.rs` (several only when a module truly needs its own). Variants describe what happened (`DeviceGone`, `PluginCrashed { name }`), not where.
- **Binaries and tools use `anyhow`** (`pf-desktop`'s `main`, `tools/bench`), adding context at each `?` with `.context("loading racks")`.
- **No `unwrap` and no `expect` outside tests** (clippy `unwrap_used`/`expect_used` = deny). The one exception is a provably impossible case, with `expect("why this can't fail")` and `#[allow]` plus a comment.
- **Panics.**
  - **At FFI boundaries:** a panic never crosses one. Every callback from C or C++ (audio callbacks, plug-in host callbacks, libwebrtc observers) runs inside `std::panic::catch_unwind`.
  - **On the audio thread:** a caught panic outputs silence, marks the engine faulted, and the supervisor restarts it with the last state, as `native-host.ts` restarts pf-host today (3 crashes a minute: give up and say so).
- **The supervisor restarts a process** (#947): the engine is its own process, `pf-engine` (ADR-030 "How it runs"), so a plug-in or driver that aborts or segfaults takes down only it. The supervisor lives in the app (`pf_engine::Client`): it spawns the engine, polls it every 20 ms, and when it exits by itself restarts it after 200 ms and sends the full state again (device, strips with their racks and bypass, mixes, monitor), which the app holds. More than 3 crashes in a minute: it gives up and says so (`Notice::GaveUp`), as pf-host's supervisor does, until the app opens a device again. The call stays up throughout: its ring in shared memory outlives the engine, and the call bus resumes in it. The state it resends includes each plug-in's own: the engine reads every plug-in's state on its main thread every 2 s and sends the ones that changed (`EngineEvent::State`, base64), so a restart keeps a knob turned in an editor (#979).
- **A hang is a crash** (#967 review): the engine's main thread bumps a heartbeat in shared memory every tick (and from a timer inside an editor's modal loop), and the device callback counts its blocks. No heartbeat for 2 s (20 s while it loads a plug-in, opens a device or starts), or an audio thread stuck 2 s inside a plug-in's insert: the supervisor kills it and treats it as a crash, blame included. On Windows each engine is in a job that kills it when the app's handle closes, so an app that dies never leaves an engine holding the interface; elsewhere the engine quits when its stdin ends, and exits 3 s later if its main thread hasn't.
- **A device that goes** (`pf_audio_io::policy::Stopped`, polled beside `stats()`) is closed. A driver reset reopens at once in the engine; unplugged, a rate moved off 48 kHz or a driver failure send `EngineEvent::Ended` with what the strip says, and it stays closed (a restart too) until the app opens it again (#1027, as today's app). `Request::OpenInput` picks the device as today's app does (`policy::device_for`, `must_share`, `open_windows_audio`, `open_failed`); a `Close` or another open sent while one blocks cancels it.
- **Crash marker:** each plug-in instance gets an id; the engine sets an atomic in shared memory to it around each call into its insert (`running`, the audio thread) and while the main thread loads it (`loading`), and keeps `last-plugins.json` (every instance it holds: where it sits in the app's layout, or on its way out) in its state folder, rewritten whole through a rename before each change. After a crash the supervisor reads both, `loading` first (the main thread loads while the audio thread runs the others), and zeroes the markers: a plug-in named at two crashes within a minute at the same slot gets that slot bypassed for the restart (a bypassed slot isn't loaded at all), if it still holds that plug-in, and the UI names it and offers to turn it back on. A crash with nothing marked (a driver) blames nothing. Every value read from shared memory is untrusted: positions are saturated to the ring and wrap, an unknown id names nothing.
- **Errors the user sees** reach the UI as data, not text built in a UI: a view model field `problem: Option<Problem>` (what's wrong and what to do, the same wording rules as today's messages).

### ADR-025: Threads, async and who owns state
Four kinds of thread, and nothing else:
1. **The UI thread** (GPUI's main thread, or the browser's). It renders view models and sends `Command`s. It never blocks or does I/O. Plug-in editor windows live here, because the OS requires it.
2. **The core.** One `tokio` runtime, multi-threaded with 2 worker threads, owns sockets, HTTP, files, SQLite (through `spawn_blocking`) and timers. **State has one owner:** the `Store` task in `pf-core`. Every change goes through it as a message, and it publishes new view models. No `Mutex` around app state. There is one `Store` per connected room: `rooms.rs` holds the one on screen and, during a call elsewhere, the call's (#484), and decides which of them each command and view model belongs to; a member id means nothing outside its room.
3. **Real-time audio threads,** owned by `pf-audio-io` and driven by the device callback (ADR-032 has the rules).
4. **libwebrtc's own threads,** reached only through `pf-rtc`.

**Channels between them:**
- UI → core: `tokio::sync::mpsc` of `Command`.
- Core → UI: a `tokio::sync::watch` per view model (UI reads the latest value), plus an `mpsc` for one-off events (a toast).
- Core ↔ audio: `rtrb` single-producer, single-consumer ring buffers (commands in, events out) plus atomics for meters.
- Audio ↔ WebRTC: the re-blocking FIFO, also lock-free.

**Async rules.**
- **Never hold a lock across `.await`.** In fact, avoid locks: send a message to the owner instead.
- **No `block_on` inside the runtime.**
- **CPU-heavy work goes to `spawn_blocking` or `rayon`:** MP3 encoding, waveform peaks, export. That's today's worker-thread rule.

**Why.** Today's hardest bugs were races between rebuilds, reconnects and the audio path. One owner per piece of state and message passing make those races impossible to write.

### ADR-026: The core ↔ UI contract
**Decision.**
- **The UI only sends commands.** It sends a `Command` (an enum: `JoinRoom { … }`, `SetFader { strip, db }`, `MoveInsert { from, to }` …) and never calls core functions that change state.
- **The core publishes one view model per screen area:** `RoomVm`, `ChatVm`, `VoiceVm`, `MixerVm`, `JamVm`, `SettingsVm`, and so on. These are plain structs: labels, lists, enabled states, `problem`, and a revision number. Lists carry stable ids, so the UI can diff them.
- **A view model holds everything a UI needs to draw.** The UI computes nothing a test should check: no business logic, no formatting of numbers or times, no deciding what's enabled.
- **Fast-changing values skip the view models.** Meters, the playhead and waveforms come through their own low-rate feeds: 30 Hz meters from atomics, the playhead from the engine clock, and waveforms as shared `Arc<[f32]>` peaks. They're never pushed through the view models.

**Why.** Logic gets tested headless in Rust, each UI stays thin, and the same API serves `pf-wasm` now and UniFFI later.

**Check.**
- `pf-core` tests drive commands and assert on view models.
- The ported e2e checks (parity.md "Tests") run against the headless core where they don't need pixels, and against the app where they do.

### ADR-027: One library of controls, and one way to do each job
**Decision (2026-12-21).** ADR-020 to 026 say how the crates and the core are laid out, but nothing said how the UI is. #641 decided it for today's app (switch, segments, picker, setting row, card, chip, slider with a value); that carries over to Next.
- **Desktop:** `apps/desktop/src/widgets/` is the library. **Web:** shared Svelte components in `apps/web/src/ui/`, with `controls.css`. Each control has its look, keyboard, focus, disabled state (with its reason) and screen-reader name in that one place, and knows nothing about rooms, songs or audio.
- **Whole interactions are controls too:** pick one from a list (search past 8 rows, groups, the current one marked), rename in place, ask before deleting, chip, knob, badge, status line, empty and loading states.
- **A view only arranges controls** and sends commands. If a control is missing, it's added to the library first.
- **The same job works the same way on every screen,** on desktop, in a pop-out and on the web, except where touch or the browser forces a difference.
- **Colours, sizes and spacing** come from `palette.rs` and the library, never from numbers in a view.

**Why.** Screens built in parallel shared the small parts and each made the larger ones: picking an audio device worked five ways (#1450).

**Check.** A test fails when a view or the mixer builds its own clickable control (a short list of exceptions, such as the timeline's own drawing). `depcheck` fails on a source file over 1,000 lines without its tests; ADR-022's ~600 stays the aim.

---

## Part 5: The two changes

### ADR-030: Channel strips with free insert slots (Logic-style)
**Decision.**
- **Slots.** A strip has an ordered chain of **15 insert slots**, Logic's count. Today's limit is 6 + amp + 6 = 13.
- **What goes in a slot.** Any slot holds any plug-in: an amp (TONE3000, or any other VST3 or AU amp), an effect, or one of our built-in effects (`pf-dsp`). "Amp" is not a slot type; it's just a plug-in.
- **Moving and copying.** Drag a slot within a strip to reorder. Drag it to another strip to move it, or Alt/Option-drag to copy it (its state copied with get/set state).
- **Each slot** has bypass, open editor, replace, remove, and a menu with the same actions for keyboard users.
- **Signal flow per strip:** input → trim → the 15 inserts in order → fader → pan → sends (friends, monitor) and Listen, Solo, Mute. Everything after the inserts works as today.
- **Latency compensation:** each strip's chain reports its latency. The engine delays the other strips' call path to match the slowest (today: no per-strip compensation in the call; the jam room already compensates).
- **A track group's rack** (#672) is a strip too (`InputSpec::Bus`): the members with racks (`InputSpec::JamInto`) go into its stem's bus, the jam player mixes the rest into that stem, and it runs after them in the same callback. Each stem is read ahead by its own rack's latency plus the group's. No group rack, no second pass.
- **TONE3000** stays as today: users install the official plug-in themselves, it's never bundled, it handles NAM and its tone library itself, and the "Powered by TONE3000" credit shows on any slot that holds it.
- **No NAM inside the app** (owner, 2026-12-16): TONE3000 already handles NAM and its library, so the app doesn't embed NeuralAmpModelerCore. That's the owner's choice, not a licence block: MPL-2.0 Eigen would be allowed now (ADR-050). Phones and the web have no amp today either, so nothing regresses.

**How it runs.** The engine is its own process, `pf-engine` (owner, 2026-12-16, #947; this replaces in-process plug-ins), like today's pf-host: it owns the device (WASAPI, ASIO, CoreAudio), every strip, the insert chains, meters, Listen and the jam room's audio I/O. The app keeps the UI, the network, `pf-core` and `pf-rtc`, and drives it through `pf_engine::Client`: requests on the child's stdin, events on a pipe of their own (an inherited handle or descriptor named by `--events`; each message a `u32` length and JSON, refused past 64 MB on either side), audio and meters in shared memory (ADR-032). Never stdout: plug-ins print there, so stdout and stderr go to `engine.log` in the state folder, read all the time and kept up to 1 MB a run. A `Strips` change carries every strip whose rack is unchanged (pf-audio's `carrying`): its plug-ins keep running, editor and state and all; only new slots load. Slots move over the pipe too (`Reorder`, `Move`), and a plug-in that asks to be set up again (a latency or bus change) has its slot held silent until its processor is back, then is activated again into a new insert, so its new latency reaches the strip's compensation and its bypass delay. A mic strip's gate (`StripSpec::gate`) and Protect (`Request::Protect`) are the engine's too: the gate's threshold and on/off move live (`Request::Gate`), and a restart resends both. Requests that load nothing (mix, monitor, gate, Protect, bypass) also run from a timer, which Windows fires inside the modal loops an editor's window drag or file dialog runs. A plug-in or driver crash restarts only the engine (ADR-024); the call stays up. Hearing yourself never leaves the engine (input → inserts → output in one callback), so the process adds no monitor latency; the call bus crosses one shared-memory ring, written in the same callback.
- **Editors** are windows of the engine's own, as pf-host's were: the app sends "open the editor of strip S, slot N" and the engine's main thread (which also loads the plug-ins, as the SDK wants) runs their messages.
- **On Mac** `pf-engine` is a helper binary inside the app bundle (`Contents/MacOS`), so the app's `NSMicrophoneUsageDescription` covers it as TCC's responsible process, as pf-host's was. It is an accessory app (no Dock icon): its main-thread tick runs AppKit's events for at most 5 ms, so VST3 (`NSView`) and AU editors draw and take input. Debug builds count a plug-in's allocations in `process` through libmalloc's `malloc_logger`; patching the default zone's function table sees nothing on macOS 15+ (xzone's fast path skips it).

The chain is a fixed array of 15 `Option<SlotRef>` in the audio graph, allocated before the stream starts.
- **Reordering.** A reorder or move builds the new order off-thread (the plug-in instances are moved, not recreated, so their state and their editors stay). It's sent as a new 15-entry order over the command ring and applied at the next block boundary, with a 5 ms crossfade to avoid a click.
- **Loading.** A plug-in is created, initialised and has its state restored on the UI thread, as the VST3 SDK's threading rules require (1–52 ms per plug-in in spike M0f), never on the audio thread. Only its ready processor is handed to the audio thread.
- **Scanning** runs out of process, as pf-host's does: a plug-in that crashes or hangs the scan is skipped and can't take the app down.
- **Freeing.** A removed processor goes back to a normal thread to be dropped, and its instance is released on the UI thread. Nothing is freed on the audio thread.

**Migration.** Today's racks (`racks/<key>.json`: pre effects, amp, post effects) convert losslessly: inserts = pre…, amp (unless "None (hardware amp)"), post…. Scenes and presets that hold racks convert the same way. While both apps share an account (ADR-040), Next keeps writing synced racks in today's pre/amp/post shape whenever a chain fits it: at most one amp-like slot, and ≤ 6 slots on each side of it. A chain that doesn't fit is saved under a Next-only key, and today's app keeps the last chain it could read.

**Check.**
- Unit tests for the order logic and the migration (every saved rack in the test fixtures round-trips).
- An offline render: reordering two built-in effects changes the output exactly as the reversed order would, with no discontinuity above the crossfade's.
- `assert_no_alloc` around reorders.
- A UI test: drag, Alt-drag and keyboard move.

### ADR-031: The jam room laid out like Logic Pro's main window
**Decision.** The jam room's window copies Logic Pro's main window layout and behaviour. It does not copy Apple's artwork, icons or name: we use our own Lucide icons, our theme, and our own words.
- **Control bar** (top): transport (rewind, forward, stop, play, record, cycle), the position display (bars and beats, and time), tempo, key and signature, count-in, metronome, and buttons that toggle the panes below.
- **Inspector** (left, `I`): region parameters, track parameters, and two channel strips: the selected track's, and where it goes (the master or friends).
- **Tracks area** (centre): track headers on the left (name, mute, solo, record, input monitor, its colour), the ruler with the cycle area on top, and regions, takes and comping as today.
- **Mixer** (bottom pane, `X`): every track's channel strip with the inserts from ADR-030, sends, pan, fader and meters, in track order. It's the same component as the mixer window and resizes by dragging its top edge.
- **Editors** (bottom pane, `E` / `P`): the audio region editor (trim, fades, gain, split) and the piano roll for MIDI regions (today's MIDI bounce data).
- **Right side:** notes (song notes, #708) and the browser for adding files. They're toggled like Logic's.
- **Key commands:**
  - **Logic's defaults win inside the jam room where the action exists:** Space play/stop, R record, C cycle, X mixer, E editor, I inspector, K metronome, Cmd/Ctrl+T split at the playhead, Return go to the start, the comma and full-stop keys move by a bar.
  - **Where today's app uses a different key, the Logic key wins in the jam room,** and the PR that builds it lists each change in its parity rows.
  - **Each key is checked against Logic's current key command list** before it ships.
- **Panes remember** their open state and size per user, locally, as today's popped windows do.
- **Pop-outs from today stay possible:** the mixer and the song in their own windows.

**Why.** The owner and the friends use Logic, so the jam room should need no learning.

**Consequences.**
- **The core owns the layout.** `JamVm` has a layout model (open panes, sizes, the focused area) that the core owns, so the web build, a read-only jam room on phones (as today), shows the same state in its smaller layout.
- **A trademark rule.** Nothing in the UI, docs or store text says "Logic". Describe it as "a DAW-style layout".

**Check.** A screenshot set at 1440×900 and 1920×1080 with each pane open, compared side by side with Logic by the owner (a human check), plus UI tests for every key command.

### ADR-032: Real-time rules for every audio thread
- **Forbidden in the audio callback:**
  - allocating or freeing;
  - taking a lock (`Mutex`, `RwLock`, a `std` channel);
  - file, socket or console I/O;
  - logging (use the event ring);
  - a syscall that can block;
  - `Arc` drops that could free.
- **Allowed:** atomics, `rtrb`, pre-allocated buffers, and calling plug-ins (which are trusted to follow the same rules; a plug-in that blocks shows up in the dropout counter).
- **Enforcement.** Every callback body runs inside `assert_no_alloc` in debug and test builds, and the CI tests run debug builds of the engine.
- **Graph changes are prepared off-thread and swapped by message.** The old graph goes back through a "garbage" ring to a normal thread, which drops it.
- **Between the engine process and the app** (#947): one shared block, mapped by both (a Windows file mapping; `shm_open` + `mmap` on Mac), made by the app so it outlives an engine restart. It holds only atomics: three single-producer, single-consumer rings of interleaved stereo at 48 kHz (engine → app: the call bus (the voice track) and the instrument track (every Low latency strip, `StripSpec::instrument`, its own WebRTC track that each friend turns up or down on its own), written by the device callback right after the engine renders the block; app → engine: friends' received audio, mixed onto the monitor pair in the same callback, for an ASIO or exclusive device only the engine can open; a backlog past 100 ms is dropped to 20 ms, and a new engine starts each ring empty), the meters (with Protect's gain reduction, for the master's amber bar), the crash marker and the heartbeats. Each side treats the other's values as untrusted (a plug-in can scribble): positions wrap and are saturated to the ring, so garbage is garbage audio, never a panic. Samples go in as bits through relaxed stores, published by a release store of the write position; a full ring drops the block and counts it. The callback never touches the pipe, a lock, the allocator or a syscall; an `assert_no_alloc` test runs it with the shared-memory writer. Control (requests, events) goes over the pipe, on normal threads only.
- **A NaN guard (±64) on every strip and bus,** and the monitor output clamped to ±1, as pf-host does today.
- **Thread priority.** Windows: MMCSS "Pro Audio". Mac: join the device's audio workgroup (`os_workgroup`). The cpal fallback uses its `realtime` feature.
  - **The exception: ASIO.** The driver owns its callback thread and sets that thread's priority itself, so the ASIO backend joins nothing. Joining MMCSS from inside `bufferSwitch` would be a syscall that can block, on a thread the driver may keep after `ASIOStop`.

---

## Part 6: Data, licences and quality

### ADR-040: Data compatibility and the switch
**Decision.**
- **Everything a friend has carries across without a manual step.**
- **Synced data** (account sync: settings, rooms, profiles, keybinds, scenes and presets) **uses today's formats unchanged.** Next reads and writes the same keys and JSON shapes, so both apps share an account safely during testing. The one exception is ADR-030's Next-only key.
- **Local-only data** (`userData`: `racks/`, `tray.json`, hotkeys, `jam-cache/`, `takes/`, `chat.db` when hosting) is imported read-only from today's settings folder on Next's first launch. Next never writes there.
- **localStorage.** Data that only lives in today's app's localStorage and isn't synced (guests without an account) is exported by today's last Electron release: it writes `next-import.json` into its userData on its final launch, which Next reads.
- **Songs and takes** stay on the room server and Drive in today's song format; "a song made in either app opens in the other" (rewrite.md M9).

**Check.**
- Import tests run on a fixture copy of a real settings folder (anonymised) on both OSes.
- The parity rows for settings tick only when the value survives the switch.

### ADR-050: Licences, the same rule as today
**Decision.**
- **Shipped code** (production dependencies and anything bundled) is permissive, or MPL-2.0: MIT, BSD, ISC, Apache-2.0, Zlib, Unicode, BSL-1.0, CC0, public domain, or MPL-2.0. MPL is fine anywhere, shipped code too (owner, 2026-12-16), because its copyleft covers only its own files.
- **Not allowed:** GPL, LGPL, AGPL, SSPL, BUSL, or commercial licences. No such code is copied, ported, translated or read for the app's own code.
- **`deny.toml`** fails CI on any other licence, an unknown licence, a duplicate major version of a heavy crate, or a git source not on the allow list (GPUI's revision and the libwebrtc prebuilt fetch).
- **One named exception (#983, 2026-12-22):** FFmpeg (LGPL 2.1 or later, no GPL parts) inside LiveKit's prebuilt libwebrtc, until our own H.264-free build replaces it. It covers that library only; `deny.toml` and the rule above are unchanged. The packaged app ships its notice, the LGPL 2.1 text and where its source is (`apps/desktop/packaging/notices.sh`).
- **Specific exclusions:**
  - `vst3-sys` (GPLv3) is banned; VST3 bindings come from Steinberg's MIT SDK (since 3.8.0) or a permissively licensed crate.
  - JUCE is not used.
  - The ASIO SDK isn't used: our own clean-room bindings (ADR-013, #933).
  - TONE3000 isn't bundled.
- **The VST trademark.** "VST" may describe compatibility but never appears in our product name.

**Check.** `cargo deny check` runs on every PR into `rewrite`, beside today's `scripts/license-check.js` for the web app's npm dependencies.

### ADR-051: Lints, formatting, toolchain
- **The toolchain.** `rust-toolchain.toml` pins one stable Rust version, edition 2024. It's bumped by its own PR.
- **Formatting:** `rustfmt` with defaults (`max_width = 120` is the only setting).
- **Lints,** set once in the workspace `Cargo.toml` `[workspace.lints]`, which every crate inherits:
  - `rust`: `unsafe_code = "deny"` (the FFI crates `pf-audio-io`, `pf-plugins`, `pf-rtc`, `pf-capture`, `pf-mac` (AppKit and ServiceManagement: the Dock, permissions, the login item) override it to `allow`; `pf-engine` only in its `os` module: shared memory and the editor windows' messages), `missing_docs = "warn"` for `pub` items, `unused_must_use = "deny"`;
  - `clippy`: `all = "deny"`, `unwrap_used`, `expect_used`, `undocumented_unsafe_blocks`, `todo`, `dbg_macro`, `print_stdout` = deny, plus `pedantic = "warn"` with the noisy ones allowed in one list.
- **`unsafe`.** Every `unsafe` block has a `// SAFETY:` comment saying why it holds. Each C/C++ library gets exactly one wrapper crate, which exposes a safe API; nothing else touches its raw pointers.

**Check.**
- `cargo fmt --check` and `cargo clippy --workspace --all-targets -- -D warnings` on every PR.
- Miri runs on the safe wrappers' pure-Rust parts.
- AddressSanitizer on the FFI crates' tests (Linux runner, nightly, a separate non-required job).

### ADR-052: Tests
- **Unit tests:** in the same file, `#[cfg(test)] mod tests`.
- **Integration tests:** `crates/<crate>/tests/*.rs`.
- **Protocol conformance:** `pf-proto` fixtures on both sides (ADR-011). A headless Rust client runs ported room tests against `wrangler dev`.
- **Audio:** offline renders through the engine with a null device, compared to golden files within a tolerance, the way `pf-host.test.js` and `mp3-check.js` do today. They cover the click, the recorder, the insert chains, the re-blocking FIFO, and resampling with drift. Plus the allocation checks (ADR-032).
- **UI:** GPUI's test harness drives the views for the checks in parity.md that need pixels or real keys. The web keeps a headless-Chrome e2e in the style of `scripts/web-e2e.js`.
- **Every parity row names the test that covers it in Next,** replacing today's test name in the row.
- **Agents run unit tests and one shard locally; the full suites are CI's,** as today.
- **Test copies run with `--mute-audio`** and never play through speakers.

### ADR-053: Logging, diagnostics, crashes
- **Logging:** `tracing` everywhere, with `tracing-subscriber` writing a rotating file log (`logs/` in Next's settings folder, 5 × 5 MB) and stderr in dev.
- **What's never logged:** secrets, passwords, account tokens, chat text, or file contents. Ids and sizes only.
- **The audio thread** never logs; it posts events (dropouts, a faulted plug-in) to the event ring, and the core logs them.
- **Crashes.** A crash writes a minidump-free text report (the panic message, its backtrace, the version) beside the logs. Nothing is uploaded anywhere.

---

## Part 7: Getting started and order of work

### ADR-090: Spikes first; each ends with a written result on #869
- **M0a: calls.** Using LiveKit's `libwebrtc` 0.5 in a throwaway binary:
  - a peer-to-peer audio call to Chrome, both ways, with our own signalling;
  - audio fed through `NativeAudioSource` from a 128-frame callback, re-blocked to 10 ms, with that cost measured;
  - AEC3 checked with app-fed audio;
  - the jitter-buffer minimum delay and an arbitrary field-trials string set through a minimal `cxx` shim, compared against the crate's own `zero_playout_delay` option.
- **M0c: GPUI on Windows and Mac.**
  - Japanese, Chinese and emoji input through the IME (the code exists; prove it behaves).
  - Narrator and VoiceOver reach and operate a button, a slider and a list.
  - Many small windows (the mixer pop-out, editors).
  - Drag and drop between two lists (ADR-030).
  - A 5,000-row scrolling list at 60 fps.
- **M0e: the second Worker.** A throwaway second Worker on the free account, binding the main Worker's Durable Objects with `script_name`.
- **M0f: plug-ins.** VST3 hosting from Rust: scan, load TONE3000, process in a callback, save and restore state, and open its editor in its own window. AU on Mac.

The phone spike (M0b) and the UniFFI spike (M0d) are dropped with the phone apps (ADR-002).

**Fallbacks:**
- **M0a:** used, 2026-12-16: the two vendored patches (ADR-014).
- **M0c:** iced (ADR-010).
- **M0e:** a path on the main Worker.
- **M0f:** our own thin bindings generated from the MIT SDK.

### ADR-091: How agents take work
**One session runs the team.** A lead (the main session) runs up to 4 `rewrite-builder` subagents and one `rewrite-reviewer` per PR. GitHub holds every piece of state. The full playbook is [rewrite-agents.md](rewrite-agents.md), and the builder's procedure is `.claude/skills/rewrite-task/SKILL.md`.

- **Every task is a GitHub issue labelled `rewrite`,** made from the milestones in rewrite.md section 5 (as revised here). Each names its ADRs, its parity rows, and its "done when".
- **One PR per feature area, into `rewrite`** (changed 2026-12-16 by the owner: many small PRs were mostly overhead). It may cover several issues, is still small enough to review in one sitting, and ticks its parity rows. The lead closes the issues.
- **Before coding,** an agent reads this file, rewrite.md and the parity rows it touches.
- **An agent that finds a decision here wrong** opens a PR against this file first. Code follows the merged decision.
- **Work that can run in parallel** is marked so on the issues, for example by screen once `pf-core`'s view-model API for it exists, or the strips and effects beside the calls.

### The first PRs at the go (in order; the spikes run in parallel)
1. **The skeleton:**
   - the workspace with every crate from ADR-020 (empty but building), `rust-toolchain.toml`, `deny.toml` and the workspace lints;
   - CI for Windows, Mac and web;
   - Next's name, ids, settings folder, `--mute-audio` and `--bench-log`;
   - a "hello" GPUI window;
   - Velopack packages that install beside today's app.
2. **`pf-proto`:** every message from protocol.md (#874), with fixtures and the ts-rs export, plus the server's CI checking the generated types.
3. **The old app's `--bench-log`** (the one PR to main), and the bench's baseline table posted on #869 (rewrite.md M1).
4. **`pf-core`'s session:** join, welcome, resume, reconnect, chat and presence. Headless, against `wrangler dev`.
5. **`pf-audio` and `pf-audio-io`:** devices, strips, insert chains (ADR-030), meters and Listen, measured against pf-host.

From there, rewrite.md's milestones M5–M12 in order: calls, the desktop UI, the mixer and plug-ins, share and camera, the jam room (ADR-031), everything else, the web, then the comparison.
