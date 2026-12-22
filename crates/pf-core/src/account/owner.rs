//! The ownerKey: who made which messages, songs, takes and events (protocol.md). A random secret, once per install (or the
//! account's); the servers keep only its hash. Our room server's rooms get it as it is, any other host one derived for
//! that host's origin, which can't pass as you anywhere else (`renderer/sync.ts` `roomOwnerKey`).
// shortcut: two hosts at one address (192.168.1.5 on two home networks) get the same key; a host keypair if that matters
use std::sync::Mutex;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use pbkdf2::hmac::{Hmac, KeyInit, Mac};

use super::origin;
use crate::Storage;

/// One at a time: two rooms joined at once on a new install must not make two keys.
static MAKING: Mutex<()> = Mutex::new(());

/// This install's key, made when there is none.
fn own(st: &impl Storage) -> Option<String> {
    let _one = MAKING.lock();
    if let Some(k) = st.get("ownerKey") {
        return Some(k);
    }
    let mut b = [0u8; 24];
    getrandom::fill(&mut b).ok()?;
    let k = URL_SAFE_NO_PAD.encode(b);
    st.set("ownerKey", &k);
    Some(k)
}

/// Whether the room at `url` is on our room server (`server`: any URL of it). Only that one checks who is signed in: a
/// friend's hosted room can say anyone is any account.
#[must_use]
pub fn is_ours(url: &str, server: &str) -> bool {
    let http = |u: &str| {
        let o = origin(u)?;
        Some(
            o.strip_prefix("ws")
                .map_or_else(|| o.clone(), |rest| format!("http{rest}")),
        )
    };
    http(url).is_some_and(|at| Some(at) == http(server))
}

/// The keys as the room at `url` may know them, this install's first; `server`: a URL of our room server.
pub(super) fn keys(st: &impl Storage, url: &str, server: &str) -> Vec<String> {
    let Some(room) = origin(url) else {
        return Vec::new();
    };
    let ours = is_ours(url, server);
    let old: Vec<String> = (st.get("ownerKeysOld"))
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    (own(st).into_iter().chain(old.into_iter().take(2)))
        .filter_map(|k| if ours { Some(k) } else { derived(&k, &room) })
        .collect()
}

fn derived(key: &str, origin: &str) -> Option<String> {
    let mut mac = Hmac::<sha2::Sha256>::new_from_slice(key.as_bytes()).ok()?;
    mac.update(format!("ping-floyd owner key v1:{origin}").as_bytes());
    Some(URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes()))
}

#[cfg(test)]
mod tests {
    use super::keys;
    use crate::Storage;
    use crate::testing::MemStorage;

    /// The values are `renderer/sync.ts` `roomOwnerKey`'s.
    #[test]
    fn our_server_gets_the_key_any_other_host_one_of_its_own() {
        const SERVER: &str = "https://ping.shittydev.com/account";
        let st = MemStorage::default();
        let k = "k".repeat(32);
        st.set("ownerKey", &k);
        for (url, want) in [
            ("WSS://Ping.ShittyDev.com:443/room/band", k.as_str()),
            ("ws://192.168.1.5:7777", "U2dm5BfMiuqYEkmziWsb6WJNwv-arffDJCosElb8C6g"),
            (
                "ws://Host.Example:7777/room/x",
                "0-L0LrpziMSxyQGaAI2EpPyebwzeAPgqnjjD0tzCuFg",
            ),
            ("ws://[::1]:7777", "IMzlEQK2l71lleYQDlnI2XzAQKCp_JnTW7w4duoRFs0"),
            // look-alikes
            (
                "ws://ping.shittydev.com/room/band",
                "85M2QTGuvye2iLcvB_-SsVxzYKjzTP8ga67AlJ1vaBQ",
            ),
            (
                "wss://ping.shittydev.com.evil.example/room/band",
                "sNnmnuj7thJwK8CX7e3EIUq00JOmA63YdgDeBRteFW4",
            ),
            (
                "wss://ping.shittydev.com@evil.example/room/band",
                "IrtEoLzkvARDCwP98EqMRZlQMKQSTSdj4sYIdb9Gmk0",
            ),
            (
                r"wss://evil.example\@ping.shittydev.com/room/band",
                "IrtEoLzkvARDCwP98EqMRZlQMKQSTSdj4sYIdb9Gmk0",
            ),
        ] {
            assert_eq!(keys(&st, url, SERVER), [want], "{url}");
        }
        assert_eq!(keys(&st, "not a url", SERVER), Vec::<String>::new());
        // the older ones go along, derived the same way
        st.set("ownerKeysOld", &format!(r#"["{k}","b","c"]"#));
        let host = keys(&st, "ws://192.168.1.5:7777", SERVER);
        assert_eq!((host.len(), &host[0]), (3, &host[1]));
        // the web app's own server is http(s) beside ws(s)
        assert_eq!(
            keys(&st, "ws://127.0.0.1:87/room/a", "http://127.0.0.1:87/account")[0],
            k
        );
    }

    /// Only the scheme is swapped: a "ws" in the server's name isn't one.
    #[test]
    fn a_server_with_ws_in_its_name_is_still_ours() {
        let st = MemStorage::default();
        st.set("ownerKey", "raw");
        let first = |url: &str, server: &str| keys(&st, url, server).remove(0);
        for server in ["https://news.example/account", "wss://news.example"] {
            assert_eq!(first("wss://news.example/room/a", server), "raw", "{server}");
            assert_ne!(first("wss://nehttp.example/room/a", server), "raw", "{server}");
        }
        assert_eq!(
            first("ws://ws.example:87/room/a", "http://ws.example:87/account"),
            "raw"
        );
        assert_ne!(
            first("wss://news.example/room/a", "https://nehttp.example/account"),
            "raw"
        );
        // the test site is a server of its own, beside the usual one
        let next = "wss://next.shittydev.com/room/a";
        assert_eq!(first(next, "https://next.shittydev.com/account"), "raw");
        assert_ne!(first(next, "https://ping.shittydev.com/account"), "raw");
    }

    #[test]
    fn a_new_install_makes_one_and_keeps_it() {
        let st = MemStorage::default();
        let k = keys(&st, "wss://a.test/room/x", "https://a.test/account");
        assert_eq!((k.len(), k[0].len()), (1, 32));
        assert_eq!(st.get("ownerKey").as_ref(), k.first());
        assert_eq!(keys(&st, "wss://a.test/room/y", "https://a.test/account"), k);
    }
}
