//! The real-time audio engine.
//!
//! This first part is the shared vocabulary the backends (`pf-audio-io`), inserts and the engine
//! agree on; the engine itself lands on top of it.

mod insert;
mod planar;
mod stream;

pub use insert::Insert;
pub use planar::Planar;
pub use stream::{AudioCallback, BufferSize, SampleRate, StreamConfig};

#[cfg(test)]
#[global_allocator]
static ALLOC: assert_no_alloc::AllocDisabler = assert_no_alloc::AllocDisabler;
