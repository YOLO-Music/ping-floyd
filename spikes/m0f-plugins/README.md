# Spike M0f: VST3 hosting from Rust (Windows)

Throwaway (issue #885, ADR-090). Its own Cargo workspace; never merged.

```
cargo run                      # scan both VST3 folders, then prove every effect found (TONE3000 first)
cargo run -- <bundle.vst3>...  # prove only these
```

Each proof: load the module, make the component and its controller, connect them, activate stereo 48 kHz / 128,
run `process()` for 4 s on a second thread paced like a device callback (each block inside `assert_no_alloc`, a
110 Hz sine in, a parameter change in the first block), open the editor in a window of our own on the main thread
while that runs (a BMP of it in `%TEMP%\m0f-plugins`), save component + controller state, restore it into a second
instance and compare. No audio device is opened: buffers are in memory only.

**Binding route:** the `vst3` crate 0.3.0 (coupler-rs, MIT OR Apache-2.0; its one dependency `com-scrape-types` is
MIT OR Apache-2.0): raw bindings generated from the VST3 SDK 3.8 headers (MIT since 3.8.0) and published as source,
so the build needs no SDK and no libclang. Everything above the raw COM calls is ours (`src/com.rs`: host context,
IMessage/IAttributeList, IBStream, component handler, plug frame, preallocated parameter changes).
