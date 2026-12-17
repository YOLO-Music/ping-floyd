//! The LAN and Tailscale room host: a port of `desktop/host.ts` (rewrite.md §1, parity item 10).
//!
//! One actor task (`room`) owns the room; every socket is a task that parses frames and hands them to it.
//! It listens on every network the host is on, so nothing here may panic on input: sizes are capped, junk is
//! dropped, and a socket's error ends that socket only.
// Ported rule by rule from shared/rules.ts: the TypeScript names are the docs, so the pedantic style lints that fight a
// line-for-line port are allowed here.
#![allow(
    missing_docs,
    clippy::module_name_repetitions,
    clippy::too_many_lines,
    clippy::struct_excessive_bools,
    clippy::wildcard_imports,
    clippy::many_single_char_names,
    clippy::implicit_hasher,
    clippy::unnecessary_wraps,
    clippy::needless_pass_by_value,
    clippy::unused_self,
    clippy::map_unwrap_or,
    clippy::doc_markdown,
    clippy::match_wildcard_for_single_variants,
    clippy::single_match_else,
    clippy::cast_possible_wrap,
    clippy::type_complexity
)]

mod jamhttp;
pub mod room;
pub mod rules;
mod server;
mod sounds;
pub mod store;

pub use server::{Options, Relay, StartError, host_port};
