//! Session, state, view models and the platform traits (ADR-021, 025, 026).
//!
//! The UI sends [`Command`]s to the `Store` task, which owns all state and publishes [`RoomVm`], [`ChatVm`] and
//! [`PeopleVm`] over `watch` channels, plus one-off [`Event`]s over an `mpsc`. Headless: nothing here draws or plays.

// Field names are the product's own words (parity.md); a doc line per field would only repeat them.
#![allow(missing_docs)]

mod account;
mod command;
mod error;
#[cfg(not(target_arch = "wasm32"))]
mod native;
mod platform;
mod store;
pub mod testing;
mod vm;

pub use account::{
    AccessVm, AccountCommand, AccountCore, AccountEvent, AccountIdentity, AccountVm, DeviceVm, SignedInVm,
    spawn_account,
};
pub use command::{Command, JoinRequest, RoomUrl};
pub use error::Error;
#[cfg(not(target_arch = "wasm32"))]
pub use native::{TokioClock, UreqHttp, WsSocket};
pub use platform::{Clock, Conn, Http, HttpAnswer, Identity, MaybeSend, NoIdentity, Socket, Storage};
pub use store::{Core, spawn, spawn_with};
pub use vm::{ChannelVm, ChatVm, Delivery, Event, MessageVm, OfflineVm, PeopleVm, PersonVm, Phase, Problem, RoomVm};
