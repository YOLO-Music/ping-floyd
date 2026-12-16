# Spike M0a: calls with LiveKit's `libwebrtc` (#883)

Throwaway. Never merged. The result is on #869.

## Build (Windows, Git Bash)
```
export LK_CUSTOM_WEBRTC="$LOCALAPPDATA/pf-rewrite-cache/livekit-webrtc-a6e4448/win-x64-release"   # unzipped webrtc-win-x64-release.zip
cargo build --release                                          # stock crates
./vendor.sh && cargo build --release --features patched --config patched.toml   # with patches/
```
`.cargo/config.toml` sets `+crt-static`: the prebuilt is `/MT`.

## Run
- `m0a-calls bench`: the re-blocking cost at 64, 128 and 256 frames.
- `m0a-calls aec`: AEC3 offline, using the crate's standalone APM.
- `m0a-calls caps [--trials S]`: the audio send codecs (shows that a field trial took effect).
- `node run.mjs [--noise-only] [--secs N] [--block 64|128|256] [--echo [--apm|--src-aec]] [--zero-playout] [--min-delay-ms N] [--trials S]`: a call with headless Chrome running with `--mute-audio`. Chrome sends 880 Hz plus noise; Rust sends 440 Hz from a simulated audio callback. Logs go to `results/`.
- `audio-jitter/`: cpal against direct WASAPI callback jitter. It renders silence only.
