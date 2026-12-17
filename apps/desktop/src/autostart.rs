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
fn reg(args: &[&str]) -> Result<(), String> {
    use std::os::windows::process::CommandExt as _;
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
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            let cmd = format!("\"{}\" {HIDDEN}", exe.display());
            reg(&["add", RUN, "/v", NAME, "/t", "REG_SZ", "/d", &cmd, "/f"])?;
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

/// Names (or forgets) the app for Windows toasts: an unpackaged app's `AppUserModelID` needs a display name under HKCU
/// before its notifications show. Removed by the uninstaller (`remove`).
pub fn toast_name(on: bool) {
    #[cfg(windows)]
    {
        let key = format!(r"HKCU\Software\Classes\AppUserModelId\{}", crate::APP_ID);
        let _ = if on {
            reg(&["add", &key, "/v", "DisplayName", "/d", crate::APP_NAME, "/f"])
        } else {
            reg(&["delete", &key, "/f"])
        };
    }
    #[cfg(not(windows))]
    let _ = on;
}

/// Removes the Run value and its `StartupApproved` twin; nothing there is fine. Run by the uninstaller (not on an update).
pub fn remove() {
    #[cfg(windows)]
    {
        let _ = reg(&["delete", RUN, "/v", NAME, "/f"]);
        let _ = reg(&["delete", APPROVED, "/v", NAME, "/f"]);
        toast_name(false);
    }
}
