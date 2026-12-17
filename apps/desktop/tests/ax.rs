//! macOS accessibility check of every widget, the Mac half of `tests/uia.rs`: `src/widgets/ax-check.swift`
//! runs inside the demo, reads its `NSAccessibility` tree (what `VoiceOver` reads) and operates each widget.
//! Needs an unlocked Mac with the display awake (GPUI draws, and builds the tree, only on display frames),
//! so it's `#[ignore]`: `cargo test -p pf-desktop --test ax -- --ignored`, adding
//! `--features gpui_platform/runtime_shaders` on a Mac without the Metal toolchain.
#![cfg(target_os = "macos")]
#![allow(clippy::unwrap_used, missing_docs)]
use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[test]
#[ignore = "needs an unlocked Mac with the display awake"]
fn every_widget_is_reachable_through_ax() {
    // runtime_shaders: builds without the Metal toolchain; a test doesn't mind compiling shaders at launch
    let built = Command::new(env!("CARGO"))
        .args(["build", "-q", "-p", "pf-desktop", "--example", "widgets_demo"])
        .args(["--features", "gpui_platform/runtime_shaders"])
        .status()
        .unwrap();
    assert!(built.success());
    let target = std::env::var_os("CARGO_TARGET_DIR").map_or_else(
        || std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target"),
        Into::into,
    );
    let dylib = target.join("debug/ax-check.dylib");
    let compiled = Command::new("swiftc")
        .args([
            "-emit-library",
            "-Xlinker",
            "-init",
            "-Xlinker",
            "_ax_check_start",
            "-o",
        ])
        .arg(&dylib)
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/src/widgets/ax-check.swift"))
        .status()
        .unwrap();
    assert!(compiled.success());
    let exe = target.join("debug/examples/widgets_demo");
    let mut demo = Command::new(&exe)
        .arg("--mute-audio")
        .env("DYLD_INSERT_LIBRARIES", &dylib)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap_or_else(|e| panic!("{e}: {exe:?}"));
    // the check exits the demo when it's done
    let start = Instant::now();
    let status = loop {
        if let Some(s) = demo.try_wait().unwrap() {
            break Some(s);
        }
        if start.elapsed() > Duration::from_secs(60) {
            demo.kill().ok();
            demo.wait().ok();
            break None;
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    let mut text = String::new();
    demo.stdout.take().unwrap().read_to_string(&mut text).unwrap();
    assert!(status.is_some_and(|s| s.success()), "AX check failed:\n{text}");
}
