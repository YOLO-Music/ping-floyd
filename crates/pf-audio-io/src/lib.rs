//! Audio device backends.
#![allow(unsafe_code)] // FFI crate (ADR-051)

mod backend;
mod error;

pub use backend::{Backend, DeviceId, DeviceInfo, Stream, StreamStats};
pub use error::Error;
