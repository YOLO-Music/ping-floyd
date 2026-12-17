//! The `pingfloyd://` link the Discord sign-in page opens (server/accounts.ts `discordDonePage`):
//! `pingfloyd://discord?proof=NNNNNN` and nothing else. The link comes from any app or page on the machine: untrusted.
//! The proof alone is useless: only the app holding the sign-in's flow id can finish it.

/// The URL scheme, as today's app registers it.
pub const SCHEME: &str = "pingfloyd";

/// The 6 digits of a sign-in link, or `None` for anything else (another host, path, query or extra part).
#[must_use]
pub fn proof_of(url: &str) -> Option<String> {
    if url.len() > 40 {
        return None;
    }
    let rest = url.strip_prefix("pingfloyd://discord")?;
    let rest = rest.strip_prefix('/').unwrap_or(rest);
    let digits = rest.strip_prefix("?proof=")?;
    (digits.len() == 6 && digits.bytes().all(|b| b.is_ascii_digit())).then(|| digits.to_owned())
}

/// The exe a registered command (`"C:\\x\\app.exe" "%1"`) starts: its first quoted part.
fn exe_of(command: &str) -> Option<&str> {
    command.split_once('"')?.1.split_once('"').map(|(exe, _)| exe)
}

/// Whether the scheme should be written, given the command it holds now (`None`: no key). Today's Electron app
/// owns `pingfloyd` and the owner still uses it daily: another exe that still exists keeps the key, unless it is an
/// older Next install (a `PingFloydNext` folder, Velopack's install dir). `exists`: whether a path is a file.
#[must_use]
pub fn should_write(current: Option<&str>, ours: &str, exists: impl Fn(&str) -> bool) -> bool {
    let Some(theirs) = current.and_then(exe_of) else {
        return true;
    };
    if theirs.eq_ignore_ascii_case(ours) {
        return false; // already ours
    }
    let next = theirs
        .split(['\\', '/'])
        .any(|c| c.eq_ignore_ascii_case("PingFloydNext"));
    next || !exists(theirs)
}

/// Makes `pingfloyd://` open this exe (Windows, under HKCU: no admin). Only Velopack's install and update hooks call
/// it (never a plain start: a portable copy would steal today's sign-in link), and it leaves another app's key alone
/// (`should_write`).
pub fn register() {
    #[cfg(windows)]
    register_in(&format!(r"HKCU\Software\Classes\{SCHEME}"));
}

#[cfg(windows)]
fn register_in(key: &str) {
    use std::os::windows::process::CommandExt as _;
    if crate::platform::TEST_COPY.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let Ok(exe) = std::env::current_exe() else { return };
    let command = format!("\"{}\" \"%1\"", exe.display());
    let cmd_key = format!(r"{key}\shell\open\command");
    let have = std::process::Command::new("reg")
        .args(["query", &cmd_key, "/ve"])
        .creation_flags(0x0800_0000) // no console window
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned());
    // the default value's line: `    (Default)    REG_SZ    "<exe>" "%1"`
    let have = have
        .as_deref()
        .and_then(|t| t.lines().find(|l| l.contains("REG_SZ")))
        .and_then(|l| l.split_once("REG_SZ"))
        .map(|(_, c)| c.trim());
    if !should_write(have, &exe.display().to_string(), |p| std::path::Path::new(p).is_file()) {
        return;
    }
    for args in [
        vec!["add", key, "/ve", "/d", "URL:Ping Floyd", "/f"],
        vec!["add", key, "/v", "URL Protocol", "/d", "", "/f"],
        vec!["add", &cmd_key, "/ve", "/d", &command, "/f"],
    ] {
        let _ = std::process::Command::new("reg")
            .args(args)
            .creation_flags(0x0800_0000)
            .output();
    }
}

/// Takes the scheme away again (the uninstall hook).
pub fn unregister() {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        let _ = std::process::Command::new("reg")
            .args(["delete", &format!(r"HKCU\Software\Classes\{SCHEME}"), "/f"])
            .creation_flags(0x0800_0000)
            .output();
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::{proof_of, should_write};

    #[test]
    fn another_apps_key_is_left_alone() {
        let ours = r"C:\Users\a\AppData\Local\PingFloydNext\current\pf-desktop.exe";
        let theirs = r#""C:\Users\a\AppData\Local\Programs\ping-floyd\Ping Floyd.exe" "%1""#;
        let older = r#""D:\old\PingFloydNext\current\pf-desktop.exe" "%1""#;
        let here = format!(r#""{ours}" "%1""#);
        let exists = |_: &str| true;
        assert!(should_write(None, ours, exists), "no key yet");
        assert!(!should_write(Some(&here), ours, exists), "already ours");
        assert!(!should_write(Some(theirs), ours, exists), "today's app still there");
        assert!(should_write(Some(theirs), ours, |_| false), "its exe is gone");
        assert!(should_write(Some(older), ours, exists), "an older Next install");
        assert!(should_write(Some("junk"), ours, exists), "unreadable");
    }

    #[cfg(windows)]
    #[test]
    fn registers_only_under_a_fake_key() {
        let key = format!(r"HKCU\Software\PfTest\link-{}", std::process::id());
        super::register_in(&key);
        let q = std::process::Command::new("reg")
            .args(["query", &format!(r"{key}\shell\open\command"), "/ve"])
            .output()
            .unwrap();
        assert!(String::from_utf8_lossy(&q.stdout).contains("%1"));
        let _ = std::process::Command::new("reg")
            .args(["delete", r"HKCU\Software\PfTest", "/f"])
            .output();
    }

    #[test]
    fn only_the_sign_in_link_gives_a_proof() {
        assert_eq!(proof_of("pingfloyd://discord?proof=123456").as_deref(), Some("123456"));
        assert_eq!(proof_of("pingfloyd://discord/?proof=000123").as_deref(), Some("000123"));
        for bad in [
            "pingfloyd://discord?proof=12345",
            "pingfloyd://discord?proof=1234567",
            "pingfloyd://discord?proof=12345a",
            "pingfloyd://discord?proof=123456&x=1",
            "pingfloyd://other?proof=123456",
            "pingfloyd://discord/x?proof=123456",
            "pingfloyd-next://discord?proof=123456",
            "https://discord?proof=123456",
            "",
        ] {
            assert_eq!(proof_of(bad), None, "{bad}");
        }
    }
}
