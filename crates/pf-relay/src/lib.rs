//! The LAN and Tailscale room host: a port of `desktop/host.ts` (rewrite.md §1, parity item 10).
//!
//! One actor task (`room`) owns the room; every socket is a task that parses frames and hands them to it.
//! It listens on every network the host is on, so nothing here may panic on input: sizes are capped, junk is
//! dropped, and a socket's error ends that socket only.
#![allow(clippy::module_name_repetitions)]

pub mod rules;
