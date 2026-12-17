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

/// Makes `pingfloyd://` open this exe (Windows, under HKCU: no admin). Called by Velopack's install and update hooks and at
/// start; a test copy (`--mute-audio`) never writes the registry.
pub fn register() {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        if crate::platform::TEST_COPY.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        let Ok(exe) = std::env::current_exe() else { return };
        let key = format!(r"HKCU\Software\Classes\{SCHEME}");
        let command = format!("\"{}\" \"%1\"", exe.display());
        let cmd_key = format!(r"{key}\shell\open\command");
        let have = std::process::Command::new("reg")
            .args(["query", &cmd_key, "/ve"])
            .creation_flags(0x0800_0000) // no console window
            .output()
            .map_or_else(|_| String::new(), |o| String::from_utf8_lossy(&o.stdout).into_owned());
        if have.contains(&command) {
            return;
        }
        for args in [
            vec!["add", &key, "/ve", "/d", "URL:Ping Floyd", "/f"],
            vec!["add", &key, "/v", "URL Protocol", "/d", "", "/f"],
            vec!["add", &cmd_key, "/ve", "/d", &command, "/f"],
        ] {
            let _ = std::process::Command::new("reg")
                .args(args)
                .creation_flags(0x0800_0000)
                .output();
        }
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
mod tests {
    use super::proof_of;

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
