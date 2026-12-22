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
    is_next(theirs) || !exists(theirs)
}

/// Whether an exe is an installed Next (a `PingFloydNext` folder, Velopack's install dir).
fn is_next(exe: &str) -> bool {
    exe.split(['\\', '/']).any(|c| c.eq_ignore_ascii_case("PingFloydNext"))
}

/// Whether uninstalling may take the scheme away, given the command it holds now: only when it opens Next. Today's
/// app may own it.
#[must_use]
pub fn should_remove(current: Option<&str>) -> bool {
    current.and_then(exe_of).is_some_and(is_next)
}

/// The HKCU key the scheme lives under.
#[cfg(windows)]
const KEY: &str = r"HKCU\Software\Classes\pingfloyd";

/// The `reg add` argument lists that make `pingfloyd://` open `exe` (the key's default, the `URL Protocol` marker and
/// the open command). Pure, so a test can check the strings without touching the registry.
#[cfg(windows)]
fn reg_adds(key: &str, exe: &str) -> [Vec<String>; 3] {
    let add = |k: String, name: &[&str], data: String| {
        let mut v = vec!["add".to_owned(), k];
        v.extend(name.iter().map(|s| (*s).to_owned()));
        v.extend(["/d".to_owned(), data, "/f".to_owned()]);
        v
    };
    [
        add(key.to_owned(), &["/ve"], "URL:Ping Floyd".to_owned()),
        add(key.to_owned(), &["/v", "URL Protocol"], String::new()),
        add(
            format!(r"{key}\shell\open\command"),
            &["/ve"],
            format!("\"{exe}\" \"%1\""),
        ),
    ]
}

/// The open command the scheme holds now, if any.
#[cfg(windows)]
fn current() -> Option<String> {
    use std::os::windows::process::CommandExt as _;
    let out = std::process::Command::new("reg")
        .args(["query", &format!(r"{KEY}\shell\open\command"), "/ve"])
        .creation_flags(0x0800_0000) // no console window
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    // the default value's line: `    (Default)    REG_SZ    "<exe>" "%1"`
    let text = String::from_utf8_lossy(&out.stdout);
    let (_, command) = text.lines().find_map(|l| l.split_once("REG_SZ"))?;
    Some(command.trim().to_owned())
}

/// Makes `pingfloyd://` open this exe (Windows, under HKCU: no admin). Only Velopack's install and update hooks call
/// it (never a plain start: a portable copy would steal today's sign-in link), and it leaves another app's key alone
/// (`should_write`). A test copy never touches the registry.
pub fn register() {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        if crate::platform::TEST_COPY.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        let Ok(exe) = std::env::current_exe() else { return };
        let exe = exe.display().to_string();
        if !should_write(current().as_deref(), &exe, |p| std::path::Path::new(p).is_file()) {
            return;
        }
        for args in reg_adds(KEY, &exe) {
            let _ = std::process::Command::new("reg")
                .args(args)
                .creation_flags(0x0800_0000)
                .output();
        }
    }
}

/// Takes the scheme away again if it's Next's (the uninstall hook). A test copy never touches the registry.
pub fn unregister() {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        if crate::platform::TEST_COPY.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        if !should_remove(current().as_deref()) {
            return;
        }
        let _ = std::process::Command::new("reg")
            .args(["delete", KEY, "/f"])
            .creation_flags(0x0800_0000)
            .output();
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::{proof_of, should_remove, should_write};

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
        assert!(should_remove(Some(&here)), "uninstalling takes ours away");
        assert!(!should_remove(Some(theirs)), "uninstalling leaves today's app its link");
        assert!(!should_remove(None) && !should_remove(Some("junk")));
    }

    #[test]
    #[cfg(windows)]
    fn the_registry_strings_are_the_scheme_keys() {
        let adds = super::reg_adds(super::KEY, r"C:\x\pf desktop.exe");
        assert_eq!(super::KEY, r"HKCU\Software\Classes\pingfloyd");
        assert_eq!(adds[0], ["add", super::KEY, "/ve", "/d", "URL:Ping Floyd", "/f"]);
        assert_eq!(adds[1], ["add", super::KEY, "/v", "URL Protocol", "/d", "", "/f"]);
        assert_eq!(
            adds[2],
            [
                "add",
                r"HKCU\Software\Classes\pingfloyd\shell\open\command",
                "/ve",
                "/d",
                r#""C:\x\pf desktop.exe" "%1""#,
                "/f"
            ]
        );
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
