//! Start with the computer: a Run-key value on Windows that launches Next hidden in the tray. The uninstaller removes it (and its
//! `StartupApproved` twin, which Windows writes when the user toggles it in Settings) through Velopack's before-uninstall hook.
//! The Mac's login item is the Mac half (#960's session).

/// The Run key's value name (today's app uses "Ping Floyd"; Next has its own).
pub const NAME: &str = "Ping Floyd Next";
/// The flag that starts the app hidden in the tray.
pub const HIDDEN: &str = "--hidden";

#[cfg(windows)]
const RUN: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
#[cfg(windows)]
const APPROVED: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";

#[cfg(windows)]
use std::os::windows::process::CommandExt as _;

#[cfg(windows)]
fn reg(args: &[&str]) -> Result<(), String> {
    let out = std::process::Command::new("reg")
        .args(args)
        .creation_flags(0x0800_0000) // no console window
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

/// Turns Start with the computer on or off.
pub fn set(on: bool) -> Result<(), String> {
    #[cfg(windows)]
    {
        if on {
            let cmd = run_command(&std::env::current_exe().map_err(|e| e.to_string())?);
            reg(&run_add(&cmd))?;
            // a stale "disabled" from Settings would keep it off
            let _ = reg(&["delete", APPROVED, "/v", NAME, "/f"]);
            Ok(())
        } else {
            remove();
            Ok(())
        }
    }
    #[cfg(not(windows))]
    {
        let _ = on;
        Err("not available on this system yet".into())
    }
}

/// Rewrites the Run value when it points somewhere else than this exe, so a moved or reinstalled app still starts with
/// the computer. Velopack keeps `current\<exe>` in place across updates, so normally nothing is written. Does nothing
/// when Start with the computer is off (no value). Windows only.
pub fn refresh() {
    #[cfg(windows)]
    {
        let Ok(exe) = std::env::current_exe() else { return };
        let cmd = run_command(&exe);
        let Ok(out) = std::process::Command::new("reg")
            .args(["query", RUN, "/v", NAME])
            .creation_flags(0x0800_0000)
            .output()
        else {
            return;
        };
        let have = String::from_utf8_lossy(&out.stdout);
        if out.status.success() && !have.contains(&cmd) {
            let _ = reg(&run_add(&cmd));
        }
    }
}

/// `reg`'s arguments that start the app with the computer. Pure, as [`run_deletes`], so a test can check them without
/// touching the registry.
#[cfg(windows)]
fn run_add(cmd: &str) -> [&str; 9] {
    ["add", RUN, "/v", NAME, "/t", "REG_SZ", "/d", cmd, "/f"]
}

/// `reg`'s arguments that take it away again, and what Settings wrote about it.
#[cfg(windows)]
fn run_deletes() -> [[&'static str; 5]; 2] {
    [RUN, APPROVED].map(|key| ["delete", key, "/v", NAME, "/f"])
}

#[cfg(windows)]
fn run_command(exe: &std::path::Path) -> String {
    format!("\"{}\" {HIDDEN}", exe.display())
}

/// Names (or forgets) the app for Windows toasts: an unpackaged app's `AppUserModelID` needs a display name, and an
/// `IconUri` for the toast's app icon, under HKCU before its notifications show. Removed by the uninstaller (`remove`).
pub fn toast_name(on: bool) {
    #[cfg(windows)]
    {
        let key = format!(r"HKCU\Software\Classes\AppUserModelId\{}", crate::APP_ID);
        let _ = if on {
            let named = reg(&["add", &key, "/v", "DisplayName", "/d", crate::APP_NAME, "/f"]);
            // the png lives beside the settings: the install folder changes with each update
            if let Some(icon) = toast_icon() {
                let _ = reg(&["add", &key, "/v", "IconUri", "/d", &icon.display().to_string(), "/f"]);
            }
            named
        } else {
            reg(&["delete", &key, "/f"])
        };
    }
    #[cfg(not(windows))]
    let _ = on;
}

/// The app icon as a file (toasts want a path), written once under the settings folder.
#[cfg(windows)]
fn toast_icon() -> Option<std::path::PathBuf> {
    let png = include_bytes!("../../../build/icon.png");
    let path = crate::prepare_settings(&crate::settings_base()?)
        .ok()?
        .join("toast-icon.png");
    if std::fs::read(&path).ok().as_deref() != Some(png.as_slice()) {
        std::fs::write(&path, png).ok()?;
    }
    Some(path)
}

/// Removes the Run value and its `StartupApproved` twin; nothing there is fine. Run by the uninstaller (not on an update).
pub fn remove() {
    #[cfg(windows)]
    {
        for args in run_deletes() {
            let _ = reg(&args);
        }
        toast_name(false);
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn the_uninstaller_deletes_the_very_value_start_with_the_computer_writes() {
        let add = run_add("cmd");
        assert_eq!(add[..4], ["add", RUN, "/v", "Ping Floyd Next"]);
        let [run, approved] = run_deletes();
        assert_eq!(run, ["delete", add[1], add[2], add[3], "/f"]);
        assert_eq!(approved, ["delete", APPROVED, "/v", NAME, "/f"]);
        // whole paths: a slip here would delete another app's value
        assert_eq!(RUN, r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run");
        assert_eq!(
            APPROVED,
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run"
        );
        // and an update keeps it: only the uninstall hook removes anything
        let main = include_str!("main.rs");
        assert_eq!(main.matches("autostart::remove").count(), 1);
        let (_, uninstall) = main.split_once("on_before_uninstall_fast_callback").unwrap();
        assert!(uninstall.contains("autostart::remove"));
    }
}
