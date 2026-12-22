//! The room protocol as Rust types (ADR-011): every message both room servers speak, with the exact wire field names
//! (ADR-023, ADR-040), written from `.claude/notes/protocol.md` and checked against `shared/rules.ts`.
//!
//! `ts-rs` exports every type to `server/gen/` (see `.cargo/config.toml`); CI fails if that folder drifts.
//! Fixtures in `fixtures/` are round-tripped by the tests here and are meant to be read by the server's tests too.
//! No I/O and no dependency on our other crates, so it builds for wasm32.
// The names are the wire's: protocol.md documents each field once, so a doc line per field would only repeat it.
#![allow(missing_docs)]

mod chat;
mod client;
mod http;
mod ids;
mod jam;
mod people;
mod server;
mod signal;

pub use chat::*;
pub use client::*;
pub use http::*;
pub use ids::*;
pub use jam::*;
pub use people::*;
pub use server::*;
pub use signal::*;

#[cfg(test)]
mod tests;

/// `null` and absent differ for a few fields (`comp: null` clears a comp): `None` is absent, `Some(None)` is null.
#[allow(clippy::option_option, clippy::ref_option)] // absent, null and a value are the point
pub(crate) mod double_option {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<T: Serialize, S: Serializer>(v: &Option<Option<T>>, s: S) -> Result<S::Ok, S::Error> {
        match v {
            Some(Some(v)) => s.serialize_some(v),
            _ => s.serialize_none(),
        }
    }

    pub fn deserialize<'de, T: Deserialize<'de>, D: Deserializer<'de>>(d: D) -> Result<Option<Option<T>>, D::Error> {
        Option::<T>::deserialize(d).map(Some)
    }
}

/// Lists that a welcome or a page of messages stands on: an entry we can't read is left out, not the whole message with
/// it (a stored message from a newer server, or a bad one, must not keep people out of a room).
pub(crate) mod readable {
    use std::collections::BTreeMap;

    use serde::{Deserialize, Deserializer, de::IgnoredAny};

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Entry<T> {
        Good(T),
        Bad(IgnoredAny),
    }

    fn good<T>(v: Vec<Entry<T>>) -> Vec<T> {
        v.into_iter()
            .filter_map(|e| match e {
                Entry::Good(t) => Some(t),
                Entry::Bad(_) => None,
            })
            .collect()
    }

    pub fn list<'de, T: Deserialize<'de>, D: Deserializer<'de>>(d: D) -> Result<Vec<T>, D::Error> {
        Vec::deserialize(d).map(good)
    }

    pub fn maybe_list<'de, T: Deserialize<'de>, D: Deserializer<'de>>(d: D) -> Result<Option<Vec<T>>, D::Error> {
        Option::deserialize(d).map(|v| v.map(good))
    }

    pub fn by_channel<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
        d: D,
    ) -> Result<BTreeMap<String, Vec<T>>, D::Error> {
        let m: BTreeMap<String, Vec<Entry<T>>> = Deserialize::deserialize(d)?;
        Ok(m.into_iter().map(|(k, v)| (k, good(v))).collect())
    }
}

/// Every `t` a client sends, and every `jam` `do`. Anything else is a message from a newer app: ignore it.
pub(crate) const CLIENT_T: &[&str] = &[
    "join", "chat", "forward", "react", "edit", "delete", "pin", "vote", "pins", "search", "typing", "read",
    "songNews", "dm", "rename", "avatar", "profile", "status", "leave", "voice", "mic", "clip", "signal", "ring",
    "sound", "time", "click", "play", "sounds", "board", "emoji", "sticker", "event", "gifs", "preview", "grant",
    "invite", "link", "drive", "admin", "jam", "jamDrag",
];
pub(crate) const SERVER_T: &[&str] = &[
    "welcome",
    "members",
    "error",
    "notice",
    "key",
    "peek",
    "offline",
    "moved",
    "open",
    "babytalk",
    "channels",
    "voiceChannels",
    "jams",
    "chat",
    "system",
    "update",
    "dm",
    "pins",
    "search",
    "typing",
    "jamDrag",
    "read",
    "avatar",
    "profile",
    "click",
    "play",
    "time",
    "signal",
    "ring",
    "sound",
    "sounds",
    "board",
    "emoji",
    "stickers",
    "sticker",
    "events",
    "gifs",
    "preview",
    "drive",
    "magic",
    "access",
    "grant",
    "invite",
    "invited",
    "link",
    "jamChat",
    "songNews",
    "jamSong",
    "jamTicket",
    "ee",
    "roomLook",
    "channelRenamed",
];
pub(crate) const JAM_DO: &[&str] = &[
    "open", "new", "dupsong", "edit", "delsong", "duptrack", "addtrack", "track", "deltrack", "order", "clip", "copy",
    "split", "join", "delclip", "dellane", "midi", "marker", "comment", "lock", "unlock", "upload", "riff", "file",
    "uploaded",
];

/// Parses a text frame a client sent. `Ok(None)` is a `t` (or jam `do`) we don't know: protocol.md says ignore those.
/// Anything else wrong with a known message, including an unknown value inside it, is an `Err`. Not JSON, or not an
/// object: an `Err` too.
pub fn parse_client(text: &str) -> Result<Option<ClientMsg>, serde_json::Error> {
    parse(text, CLIENT_T)
}

/// Parses a text frame a server sent, as `parse_client` does. The bare text `pong` (the keepalive answer) is `Ok(None)`.
pub fn parse_server(text: &str) -> Result<Option<ServerMsg>, serde_json::Error> {
    if text == "pong" {
        return Ok(None);
    }
    parse(text, SERVER_T)
}

fn parse<T: serde::de::DeserializeOwned>(text: &str, known: &[&str]) -> Result<Option<T>, serde_json::Error> {
    let v: serde_json::Value = serde_json::from_str(text)?;
    let tag = |k: &str| v.get(k).and_then(|t| t.as_str());
    let unknown_jam = tag("t") == Some("jam") && tag("do").is_some_and(|d| !JAM_DO.contains(&d));
    if tag("t").is_some_and(|t| !known.contains(&t)) || unknown_jam {
        return Ok(None);
    }
    serde_json::from_value(v).map(Some)
}
