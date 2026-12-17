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

/// Parses a text frame a client sent. `Ok(None)` is a `t` (or jam `do`) we don't know: protocol.md says ignore those.
/// Anything else wrong with a known message is an `Err`. Not JSON, or not an object: an `Err` too.
pub fn parse_client(text: &str) -> Result<Option<ClientMsg>, serde_json::Error> {
    parse(text)
}

/// Parses a text frame a server sent, as `parse_client` does.
pub fn parse_server(text: &str) -> Result<Option<ServerMsg>, serde_json::Error> {
    parse(text)
}

fn parse<T: serde::de::DeserializeOwned>(text: &str) -> Result<Option<T>, serde_json::Error> {
    match serde_json::from_str(text) {
        Ok(m) => Ok(Some(m)),
        // shortcut: matches serde's own wording for an unknown tag; upgrade to a tag peek if serde changes it
        Err(e) if e.to_string().starts_with("unknown variant") => Ok(None),
        Err(e) => Err(e),
    }
}
