//! How many of Your rooms are kept: one limit for the desktop, the web app and the account's union.

/// At most this many, newest first: what fits the account sealed ([`ROOMS_BYTES`]) at about 120 bytes a room.
pub const ROOMS_MAX: usize = 50;
/// The list's most bytes as JSON: the server takes 8,000 base64 characters of `rooms` (`server/accounts.ts`), 6,000 bytes
/// with the cipher's 16. A longer one would be refused whole, so with very long passwords fewer than 50 are kept.
const ROOMS_BYTES: usize = 8000 / 4 * 3 - 16;

/// How many of `rooms` (each its JSON, newest first) are kept. The newest always is.
#[must_use]
pub fn rooms_kept(rooms: &[impl AsRef<str>]) -> usize {
    let mut bytes = 1; // the brackets, less the comma the last has none of
    let fit = rooms.iter().take(ROOMS_MAX).take_while(|r| {
        bytes += r.as_ref().len() + 1;
        bytes <= ROOMS_BYTES
    });
    fit.count().max(1).min(rooms.len())
}

/// What the person is told when rooms (their addresses) went for room for newer ones; `None`: none did.
#[must_use]
pub fn rooms_cut(gone: &[String]) -> Option<String> {
    const NAMED: usize = 5;
    let more = gone.len().saturating_sub(NAMED);
    let names = gone[..gone.len() - more].join(", ");
    let names = if more > 0 {
        format!("{names} and {more} more")
    } else {
        names
    };
    match gone.len() {
        0 => None,
        1 => Some(format!(
            "Your rooms is full, so {names} was dropped with its saved password: it's the one you joined longest ago."
        )),
        _ => Some(format!(
            "Your rooms is full, so these were dropped with their saved passwords, the ones you joined longest ago: {names}."
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::{ROOMS_MAX, rooms_cut, rooms_kept};
    use crate::account::seal;

    #[test]
    fn fifty_rooms_are_kept_and_fewer_when_they_would_not_fit_the_account() {
        let list = |n: usize, pw: usize| -> Vec<String> {
            let room = |i| {
                format!(
                    r#"{{"address":"r{i}","password":"{}","t":1766000000000}}"#,
                    "p".repeat(pw)
                )
            };
            (0..n).map(room).collect()
        };
        assert_eq!(rooms_kept(&list(60, 20)), ROOMS_MAX);
        assert_eq!(rooms_kept(&list(3, 20)), 3);
        assert_eq!(rooms_kept(&list(0, 0)), 0);
        assert_eq!(rooms_kept(&list(2, 9000)), 1, "the room just joined always is");
        // as long as they may be, and sealed: never past the 8,000 characters the server takes
        let long = list(60, 200);
        let n = rooms_kept(&long);
        let sent = |n: usize| {
            let v = seal::seal(
                &seal::sync_key("pw", "c2FsdA"),
                "rooms",
                &format!("[{}]", long[..n].join(",")),
            );
            let v: serde_json::Value = serde_json::from_str(&v.unwrap_or_default()).unwrap_or_default();
            v["ct"].as_str().map_or(0, str::len)
        };
        assert!(n > 10 && sent(n) <= 8000 && sent(n + 1) > 8000, "{n}");
    }

    #[test]
    fn the_dropped_rooms_are_named() {
        assert_eq!(rooms_cut(&[]), None);
        assert!(rooms_cut(&["jam".into()]).is_some_and(|t| t.contains("so jam was")));
        let many: Vec<String> = (0..7).map(|i| format!("r{i}")).collect();
        assert!(rooms_cut(&many).is_some_and(|t| t.ends_with("r0, r1, r2, r3, r4 and 2 more.")));
    }
}
