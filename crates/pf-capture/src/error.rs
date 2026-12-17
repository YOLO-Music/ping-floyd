//! What can go wrong listing or starting a capture.

/// A capture error.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CaptureError {
    /// This OS (or OS version) can't do it, e.g. process loopback before Windows 10 2004.
    #[error("not supported here: {0}")]
    Unsupported(&'static str),
    /// The user or the OS refused (macOS TCC: screen recording, camera, mic).
    #[error("permission denied")]
    PermissionDenied,
    /// The source, camera or MIDI port is gone (window closed, device unplugged).
    #[error("not found")]
    NotFound,
    /// A camera is already open: one at a time (the BRIO lesson, voice-call.md).
    #[error("a camera is already open")]
    CameraBusy,
    /// The OS API failed.
    #[error("the OS capture API failed: {0}")]
    Os(String),
}
