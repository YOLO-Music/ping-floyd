//! ADR-003 check: the app writes nothing outside its own settings folder.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};
use std::{fs, io};

/// Every file and empty folder under `dir`, as paths.
fn leaves(dir: &Path, out: &mut Vec<std::path::PathBuf>) -> io::Result<()> {
    let mut empty = true;
    for e in fs::read_dir(dir)? {
        empty = false;
        let p = e?.path();
        if p.is_dir() { leaves(&p, out)? } else { out.push(p) }
    }
    if empty {
        out.push(dir.to_path_buf());
    }
    Ok(())
}

#[test]
fn writes_only_inside_its_settings_folder() {
    let tmp = std::env::temp_dir().join(format!("pf-next-it-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let (appdata, local, home) = (tmp.join("appdata"), tmp.join("local"), tmp.join("home"));
    for d in [&appdata, &local, &home] {
        fs::create_dir_all(d).unwrap();
    }
    let bench = tmp.join("bench.txt"); // outside the roots: the caller picks where it goes
    let mut child = Command::new(env!("CARGO_BIN_EXE_pf-desktop"))
        .args(["--mute-audio", "--exit-after-first-frame", "--bench-log"])
        .arg(&bench)
        .env("APPDATA", &appdata)
        .env("LOCALAPPDATA", &local)
        .env("HOME", &home)
        .spawn()
        .unwrap();
    let t = Instant::now();
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break s;
        }
        assert!(t.elapsed() < Duration::from_secs(60), "the app never exited");
        std::thread::sleep(Duration::from_millis(100));
    };
    assert!(status.success(), "app exited with {status}");
    assert!(
        fs::read_to_string(&bench)
            .unwrap()
            .starts_with("first interactive frame")
    );
    let mut found = Vec::new();
    for root in [&appdata, &local, &home] {
        leaves(root, &mut found).unwrap();
    }
    found.retain(|p| ![&appdata, &local, &home].contains(&p));
    assert!(!found.is_empty(), "the app wrote no settings folder");
    for p in &found {
        assert!(
            p.components().any(|c| c.as_os_str() == "Ping Floyd Next"),
            "wrote outside its folder: {}",
            p.display()
        );
    }
    // the audio engine finishes after the app has gone (its pipe closes) and may still be writing its log
    let _ = fs::remove_dir_all(&tmp);
}
