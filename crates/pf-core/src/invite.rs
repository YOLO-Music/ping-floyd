//! Invite links (renderer/invite.ts): `https://<server>/#join=<room>&inv=<code>` works once, for a week (#545); where the
//! room makes none, `#join=<room>&pw=<password>`. Both ride in the fragment, which is never sent to a server. Only a room
//! server's room name, never an IP or a URL: a link can't point the app at someone's host.

use serde::Serialize;

/// The longest password an invite carries.
pub const PW_MAX: usize = 200;

/// What an invite link holds.
#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct Invite {
    /// The room's name, lowercase.
    pub room: String,
    /// Empty in a link with a code.
    pub password: String,
    /// The one-time code (`JoinRequest::inv`).
    pub code: Option<String>,
}

/// Never the secrets: this may reach a log.
impl std::fmt::Debug for Invite {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Invite({})", self.room)
    }
}

/// A link, its fragment, or text with a link in it; `None` when it isn't a valid invite.
#[must_use]
pub fn invite_of(link: &str) -> Option<Invite> {
    let at = link.find("#join=")?;
    if link.len() > 1000 {
        return None;
    }
    let frag = link[at + 1..].split_whitespace().next()?;
    let (mut room, mut password, mut code) = (String::new(), String::new(), None);
    for pair in frag.split('&') {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        match k {
            "join" => room = decode(v),
            "pw" => password = decode(v),
            "inv" => code = Some(decode(v)),
            _ => {}
        }
    }
    let ok = is_name(&room) && password.chars().count() <= PW_MAX && code.as_deref().is_none_or(is_code);
    ok.then(|| Invite {
        room: room.to_lowercase(),
        password,
        code,
    })
}

pub(crate) fn is_name(room: &str) -> bool {
    (1..=40).contains(&room.len()) && room.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// 22 characters of base64url, as the room server makes them.
fn is_code(code: &str) -> bool {
    code.len() == 22
        && code
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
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

/// The link for a `code` made by the room at `url` (`wss://<server>/room/<name>`); `None` for anything else.
#[must_use]
pub fn code_link(url: &str, code: &str) -> Option<String> {
    let (server, room) = url.rsplit_once("/room/")?;
    (is_name(room) && is_code(code)).then(|| format!("{}/#join={room}&inv={code}", crate::http_url(server)))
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
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const CODE: &str = "Ab-_5678901234567890yZ";

    fn invite(room: &str, password: &str, code: Option<&str>) -> Invite {
        Invite {
            room: room.into(),
            password: password.into(),
            code: code.map(Into::into),
        }
    }

    #[test]
    fn a_link_round_trips_with_a_hard_password() {
        for pw in ["", "plain", "a b&c=d#e%f", "ünï ☃"] {
            let l = invite_link("https://ping.shittydev.com/", "Jam-1", pw);
            assert_eq!(invite_of(&l), Some(invite("jam-1", pw, None)), "{l}");
        }
        assert_eq!(invite_link("https://h", "jam", "a b"), "https://h/#join=jam&pw=a+b");
    }

    #[test]
    fn a_code_link_round_trips_and_never_shows_in_debug() {
        let l = code_link("wss://h.example/room/jam-1", CODE).unwrap();
        assert_eq!(l, format!("https://h.example/#join=jam-1&inv={CODE}"));
        assert_eq!(
            invite_of(&format!("come in: {l} see you")),
            Some(invite("jam-1", "", Some(CODE)))
        );
        assert_eq!(
            code_link("ws://127.0.0.1:8787/room/x", CODE).unwrap(),
            format!("http://127.0.0.1:8787/#join=x&inv={CODE}")
        );
        assert_eq!(format!("{:?}", invite_of(&l).unwrap()), "Invite(jam-1)");
        // a host's address, or a code that would change the link
        assert_eq!(code_link("ws://192.168.1.5:7777", CODE), None);
        for bad in ["", "short", "aaaaaaaaaaaaaaaaaaaa&x", &format!("{CODE}a")] {
            assert_eq!(code_link("wss://h/room/x", bad), None);
            assert!(invite_of(&format!("#join=jam&inv={bad}")).is_none(), "{bad}");
        }
    }

    #[test]
    fn only_a_room_name_is_an_invite() {
        assert_eq!(
            invite_of("see https://x/#join=jam&pw=1 ok"),
            Some(invite("jam", "1", None))
        );
        for bad in [
            "https://x/#join=100.1.2.3&pw=1",
            "https://x/#join=&pw=1",
            "jam",
            &format!("#join=jam&pw={}", "a".repeat(201)),
            "#join=%zz",
        ] {
            assert!(invite_of(bad).is_none(), "{bad}");
        }
    }
}
