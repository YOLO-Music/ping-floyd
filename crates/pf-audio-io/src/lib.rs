//! Audio device backends.
#![allow(unsafe_code)] // FFI crate (ADR-051)

mod backend;
mod error;
#[cfg(target_os = "macos")]
pub mod mac;
#[cfg(windows)]
pub mod windows;

pub use backend::{Backend, DeviceId, DeviceInfo, Stream, StreamStats};
pub use error::Error;
