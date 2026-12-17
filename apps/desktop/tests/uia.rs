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

/// A free local port.
fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// The app joins its saved last room on a local `wrangler dev`, and UIA sees the lists and the message box.
#[test]
#[ignore = "needs an interactive Windows desktop and `npm ci` in server/"]
#[allow(clippy::too_many_lines)] // one script: wrangler, the app, UIA, clean-up
fn the_room_view_exposes_the_message_list_and_box() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let built = Command::new(env!("CARGO"))
        .args(["build", "-q", "-p", "pf-desktop", "--bin", "pf-desktop"])
        .status()
        .unwrap();
    assert!(built.success());
    let target = std::env::var_os("CARGO_TARGET_DIR").map_or_else(|| root.join("target"), Into::into);
    // wrangler.toml serves ../out/renderer, which must exist (an empty page will do)
    std::fs::create_dir_all(root.join("out/renderer")).unwrap();
    let tmp = std::env::temp_dir().join(format!("pf-uia-shell-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let port = free_port();
    let mut wrangler = Command::new("cmd")
        .args([
            "/C",
            "npx",
            "wrangler",
            "dev",
            "--ip",
            "127.0.0.1",
            "--port",
            &port.to_string(),
        ])
        .args(["--inspector-port", &free_port().to_string(), "--persist-to"])
        .arg(tmp.join("wrangler"))
        .current_dir(root.join("server"))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let up = (0..120).any(|_| {
        std::thread::sleep(Duration::from_millis(500));
        std::net::TcpStream::connect(("127.0.0.1", port)).is_ok()
    });
    // the settings folder the app reads: a name and one saved room
    let appdata = tmp.join("appdata");
    let settings = appdata.join("Ping Floyd Next");
    std::fs::create_dir_all(&settings).unwrap();
    std::fs::write(settings.join("name.txt"), "Ann").unwrap();
    std::fs::write(
        settings.join("rooms.json"),
        r#"[{"address":"uiashell","password":"pw","t":1}]"#,
    )
    .unwrap();
    let mut app = Command::new(target.join("debug/pf-desktop.exe"))
        .args([
            "--mute-audio",
            "--fake-update",
            "ready",
            "--server",
            &format!("ws://127.0.0.1:{port}"),
        ])
        .env("APPDATA", &appdata)
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let out = if up {
        let script = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/uia-shell.ps1");
        Some(
            Command::new("powershell")
                .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", script])
                .output()
                .unwrap(),
        )
    } else {
        None
    };
    app.kill().ok();
    app.wait().ok();
    // again with nothing saved: the join screen must show the same update box
    let bare = tmp.join("bare");
    std::fs::create_dir_all(&bare).unwrap();
    let mut app2 = Command::new(target.join("debug/pf-desktop.exe"))
        .args(["--mute-audio", "--fake-update", "ready"])
        .env("APPDATA", &bare)
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/uia-shell.ps1");
    let join = Command::new("powershell")
        .args([
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
            script,
            "-Mode",
            "join",
        ])
        .output()
        .unwrap();
    app2.kill().ok();
    app2.wait().ok();
    // `cmd` starts node: kill the whole tree
    Command::new("taskkill")
        .args(["/F", "/T", "/PID", &wrangler.id().to_string()])
        .output()
        .ok();
    wrangler.wait().ok();
    let _ = std::fs::remove_dir_all(&tmp);
    let out = out.expect("wrangler dev did not come up");
    let jtext = String::from_utf8_lossy(&join.stdout);
    assert!(join.status.success(), "UIA join-screen check failed:\n{jtext}");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "UIA shell check failed:\n{text}");
}
