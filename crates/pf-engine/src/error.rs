//! What can go wrong starting the engine or its client.

use std::io;

/// A pf-engine error.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The engine was started with arguments it doesn't take.
    #[error("bad arguments: {0}")]
    Args(String),
    /// Shared memory, the pipe or the process couldn't be made.
    #[error(transparent)]
    Io(#[from] io::Error),
}
