//! Windows UI Automation check of every widget: role, name, value and working actions.
//! Needs a desktop session, so it's `#[ignore]` (CI runners are headless):
//! `cargo test -p pf-desktop --test uia -- --ignored` (builds the demo itself)
#![cfg(windows)]
#![allow(clippy::unwrap_used, missing_docs)]
use std::process::{Command, Stdio};
use std::time::Duration;

#[test]
#[ignore = "needs an interactive Windows desktop"]
fn every_widget_is_reachable_through_uia() {
    let built = Command::new(env!("CARGO"))
        .args(["build", "-q", "-p", "pf-desktop", "--example", "widgets_demo"])
        .status()
        .unwrap();
    assert!(built.success());
    let target = std::env::var_os("CARGO_TARGET_DIR").map_or_else(
        || std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target"),
        Into::into,
    );
    let exe = target.join("debug/examples/widgets_demo.exe");
    let mut demo = Command::new(&exe)
        .arg("--mute-audio")
        .stderr(Stdio::null())
        .spawn()
        .unwrap_or_else(|e| panic!("{e}: {exe:?}"));
    std::thread::sleep(Duration::from_secs(6)); // first frame
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/src/widgets/uia-check.ps1");
    let out = Command::new("powershell")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", script])
        .output()
        .unwrap();
    demo.kill().ok();
    demo.wait().ok();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "UIA check failed:\n{text}");
}
