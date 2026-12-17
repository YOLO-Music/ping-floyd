//! The Room box (web.md "Room vs address", connect.ts `addressError`): in the browser only a room name joins, on the
//! room server that served the page.

/// A name is a room on the room server; a dot or colon means a friend's hosted server (or an IP address).
fn is_room(address: &str) -> bool {
    !address.contains(['.', ':'])
}

/// The room's WebSocket address on `origin` (the page's own, `http(s)://host`), or the reason it can't be joined here,
/// in today's words.
pub fn room_url(origin: &str, typed: &str) -> Result<String, &'static str> {
    let a = typed.trim();
    if a.is_empty() {
        return Err("Enter a room name.");
    }
    if a.contains("#join=") {
        return Err("That invite link isn't valid: ask for a new one.");
    }
    // an https page may not open ws://, so a friend's hosted server (an IP address) is out of reach here
    if !is_room(a) {
        return Err("In the browser, join by room name. A server on someone's computer needs the desktop app.");
    }
    if a.len() > 40 || !a.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Err("Room names use letters, numbers and dashes (up to 40).");
    }
    let ws = origin.replacen("http", "ws", 1);
    Ok(format!("{ws}/room/{}", a.to_ascii_lowercase()))
}

#[cfg(test)]
mod tests {
    use super::room_url;

    #[test]
    fn a_room_name_joins_the_pages_own_server() {
        assert_eq!(
            room_url("https://ping.example", " Jam-1 ").as_deref(),
            Ok("wss://ping.example/room/jam-1")
        );
        assert_eq!(
            room_url("http://127.0.0.1:8787", "x").as_deref(),
            Ok("ws://127.0.0.1:8787/room/x")
        );
    }

    // parity: web-e2e "an IP address is refused with a clear message"
    #[test]
    fn an_ip_address_is_refused_with_a_clear_message() {
        for typed in ["192.168.1.20", "100.64.0.1:7777", "host.local", "ws://10.0.0.1:7777"] {
            let e = room_url("https://ping.example", typed).unwrap_err();
            assert!(e.contains("desktop app"), "{typed}: {e}");
        }
    }

    #[test]
    fn bad_names_are_refused() {
        assert!(room_url("https://p", "").is_err());
        assert!(room_url("https://p", "a b").is_err());
        assert!(room_url("https://p", &"a".repeat(41)).is_err());
        assert!(room_url("https://p", "x#join=abc").is_err());
    }
}
