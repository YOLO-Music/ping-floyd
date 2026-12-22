//! How many of Your rooms, and of the forgotten ones, are kept: one limit for the desktop, the web app and the account's
//! union; and how much of them the account's copy holds.
use serde_json::value::RawValue;

/// Rooms kept on a device, newest first: about what fits the account ([`SEALED_BYTES`]) at 120 bytes a room.
pub const ROOMS_MAX: usize = 50;
/// Forgotten rooms kept, newest first: more than `ROOMS_MAX`, since one that falls off the list lets its room come back.
/// Today's app keeps 30.
pub const ROOMS_GONE_MAX: usize = 100;
/// The most bytes of JSON the server takes in `rooms` or `roomsGone`: 8,000 base64 characters (`server/accounts.ts`),
/// 6,000 bytes with the cipher's 16. It refuses a longer value whole.
const SEALED_BYTES: usize = 8000 / 4 * 3 - 16;

/// The items of a list (newest first) the account has room for, and those that stay on this device.
pub(super) fn fitting(items: &[Box<RawValue>]) -> (Vec<&RawValue>, Vec<&RawValue>) {
    let mut bytes = 1; // the brackets, less the comma the last has none of
    items.iter().map(|r| &**r).partition(|r| {
        let fits = bytes + r.get().len() < SEALED_BYTES;
        if fits {
            bytes += r.get().len() + 1;
        }
        fits
    })
}

/// What the person is told about rooms (their addresses) the account has no room for; `None`: it has them all.
pub(super) fn rooms_unsent(left: &[String]) -> Option<String> {
    (!left.is_empty()).then(|| {
        format!(
            "Your account has no room for all of Your rooms, so these are only on this device: {}.",
            named(left)
        )
    })
}

/// The first few of `rooms`, and how many more.
fn named(rooms: &[String]) -> String {
    const NAMED: usize = 5;
    let more = rooms.len().saturating_sub(NAMED);
    let names = rooms[..rooms.len() - more].join(", ");
    if more > 0 {
        format!("{names} and {more} more")
    } else {
        names
    }
}

/// What the person is told when rooms (their addresses) went for room for newer ones; `None`: none did.
#[must_use]
pub fn rooms_cut(gone: &[String]) -> Option<String> {
    let names = named(gone);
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
    use super::{SEALED_BYTES, fitting, rooms_cut};
    use crate::account::seal;

    #[test]
    fn what_fits_the_account_is_what_the_server_takes_sealed() {
        let room = |i: usize, pw: usize| {
            let r = format!(r#"{{"address":"r{i}","password":"{}"}}"#, "p".repeat(pw));
            serde_json::value::RawValue::from_string(r).unwrap_or_default()
        };
        let sealed = |bytes: usize| {
            let v = seal::seal(&seal::sync_key("pw", "c2FsdA"), "rooms", &"x".repeat(bytes));
            let v: serde_json::Value = serde_json::from_str(&v.unwrap_or_default()).unwrap_or_default();
            v["ct"].as_str().map_or(0, str::len)
        };
        assert_eq!(sealed(SEALED_BYTES), 8000);
        for pw in [1, 85, 200] {
            let list: Vec<_> = (0..200).map(|i| room(i, pw)).collect();
            let (kept, left) = fitting(&list);
            let bytes = |n: usize| list[..n].iter().map(|r| r.get().len() + 1).sum::<usize>() + 1;
            assert_eq!(kept.len() + left.len(), 200);
            assert!(bytes(kept.len()) <= SEALED_BYTES && bytes(kept.len() + 1) > SEALED_BYTES);
        }
        // one that can't go doesn't hold back the others
        let list = [room(0, 9000), room(1, 5)];
        let (kept, left) = fitting(&list);
        assert_eq!((kept.len(), left.len()), (1, 1));
    }

    #[test]
    fn the_dropped_rooms_are_named() {
        assert_eq!(rooms_cut(&[]), None);
        assert!(rooms_cut(&["jam".into()]).is_some_and(|t| t.contains("so jam was")));
        let many: Vec<String> = (0..7).map(|i| format!("r{i}")).collect();
        assert!(rooms_cut(&many).is_some_and(|t| t.ends_with("r0, r1, r2, r3, r4 and 2 more.")));
    }
}
