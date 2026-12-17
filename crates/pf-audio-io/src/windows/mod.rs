//! The Windows backends: ASIO (the low-latency path for interfaces) and WASAPI (ADR-013).

#[cfg(feature = "asio")]
mod asio;
mod block;
mod format;
mod thread;
mod wasapi;

#[cfg(feature = "asio")]
pub use asio::Asio;
pub use wasapi::{Wasapi, WasapiMode};

#[cfg(test)]
mod tests;

#[cfg(test)]
#[global_allocator]
static ALLOC: assert_no_alloc::AllocDisabler = assert_no_alloc::AllocDisabler;
