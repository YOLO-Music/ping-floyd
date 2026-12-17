//! Invite links: `https://<server>/#join=<room>&pw=<password>` (renderer/invite.ts). The password rides in the fragment, which
//! is never sent to a server. Only a room server's room name, never an IP or a URL: a link can't point the app at someone's host.

/// The longest password an invite carries.
pub const PW_MAX: usize = 200;

/// A link, its fragment, or text with a link in it, as (room, password); `None` when it isn't a valid invite.
#[must_use]
pub fn invite_of(link: &str) -> Option<(String, String)> {
    let at = link.find("#join=")?;
    if link.len() > 1000 {
        return None;
    }
    let frag = link[at + 1..].split_whitespace().next()?;
    let (mut room, mut pw) = (String::new(), String::new());
    for pair in frag.split('&') {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        match k {
            "join" => room = decode(v),
            "pw" => pw = decode(v),
            _ => {}
        }
    }
    let ok = (1..=40).contains(&room.len()) && room.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    (ok && pw.chars().count() <= PW_MAX).then(|| (room.to_lowercase(), pw))
}

/// `origin/#join=<room>&pw=<password>`, form-encoded like `URLSearchParams`.
#[must_use]
pub fn invite_link(origin: &str, room: &str, password: &str) -> String {
    format!(
        "{}/#join={}&pw={}",
        origin.trim_end_matches('/'),
        encode(room),
        encode(password)
    )
}

fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'*' | b'-' | b'.' | b'_' => out.push(b as char),
            b' ' => out.push('+'),
            _ => {
                use std::fmt::Write as _;
                let _ = write!(out, "%{b:02X}");
            }
        }
    }
    out
}

fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if b.get(i + 1..i + 3).is_some_and(|h| h.iter().all(u8::is_ascii_hexdigit)) => {
                let h = std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("00");
                out.push(u8::from_str_radix(h, 16).unwrap_or(b'?'));
                i += 2;
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_round_trips_with_a_hard_password() {
        for pw in ["", "plain", "a b&c=d#e%f", "ünï ☃"] {
            let l = invite_link("https://ping.shittydev.com/", "Jam-1", pw);
            assert_eq!(invite_of(&l), Some(("jam-1".into(), pw.into())), "{l}");
        }
        assert_eq!(invite_link("https://h", "jam", "a b"), "https://h/#join=jam&pw=a+b");
    }

    #[test]
    fn only_a_room_name_is_an_invite() {
        assert_eq!(
            invite_of("see https://x/#join=jam&pw=1 ok"),
            Some(("jam".into(), "1".into()))
        );
        assert_eq!(invite_of("https://x/#join=100.1.2.3&pw=1"), None);
        assert_eq!(invite_of("https://x/#join=&pw=1"), None);
        assert_eq!(invite_of("jam"), None);
        assert_eq!(invite_of(&format!("#join=jam&pw={}", "a".repeat(201))), None);
        assert_eq!(invite_of("#join=%zz"), None);
    }
}
