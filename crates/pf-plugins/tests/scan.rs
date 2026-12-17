//! The scan through the real `pf-plugin-scan` binary.
#![allow(clippy::unwrap_used)]

use std::process::Command;
use std::time::Duration;

use pf_plugins::{Error, find_bundles, scan_bundle, vst3_dirs};

fn scanner() -> Command {
    Command::new(env!("CARGO_BIN_EXE_pf-plugin-scan"))
}

/// CI-safe: a bundle with no binary in it fails its scan, and the caller goes on.
#[test]
fn a_fake_bundle_fails_its_scan_without_hurting_the_caller() {
    let d = std::env::temp_dir().join(format!("pf-plugins-fake-{}", std::process::id()));
    std::fs::create_dir_all(d.join("Fake.vst3")).unwrap();
    let r = scan_bundle(scanner(), &d.join("Fake.vst3"), Duration::from_secs(10));
    assert!(matches!(r, Err(Error::ScanFailed { .. })), "{r:?}");
    let _ = std::fs::remove_dir_all(&d);
}

/// Needs real plug-ins (CI runners have none): every installed bundle scans out of process, TONE3000 among them.
#[test]
#[ignore = "needs installed VST3 plug-ins"]
fn installed_bundles_scan_out_of_process() {
    let bundles = find_bundles(&vst3_dirs());
    let mut names = Vec::new();
    for b in &bundles {
        match scan_bundle(scanner(), b, Duration::from_secs(30)) {
            Ok(found) => names.extend(
                found
                    .into_iter()
                    .map(|p| format!("{} ({}, {})", p.name, p.vendor, p.categories)),
            ),
            Err(e) => eprintln!("skipped: {e}"),
        }
    }
    eprintln!("{} bundles: {}", bundles.len(), names.join("; "));
    assert!(names.iter().any(|n| n.contains("TONE3000")), "TONE3000 not found");
}
